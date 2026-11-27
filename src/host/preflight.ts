import fs from 'node:fs';
import { Fusion, findFusion, isEncrypted, isSuspended, listInventory, readVmxValue, VmrunError, type VmEntry } from './fusion';

// 준비 상태 점검 — MCP 의 `host_status` 와 앱의 점검판이 **같은 이 함수**를 읽는다(둘이 다른 답을 내지 않게).
//
// 줄의 상태는 넷이다:
//   ok      재었고 되어 있다
//   missing 재었고 안 되어 있다 — 풀 길(action)이 있으면 함께 든다
//   unknown **못 쟀다** — 까닭(reason)을 든다. 빈 칸은 "문제 없음" 으로 읽히므로 따로 둔다
//   locked  이 판에서는 풀 수 없다 — 까닭(reason)을 든다
// 글자는 여기 두지 않는다. id·reason 은 부호이고 화면 글은 사전(i18n)이 맡는다.

export type RowState = 'ok' | 'missing' | 'unknown' | 'locked';
export type RowGroup = 'host' | 'credentials' | 'guest_link' | 'agent' | 'guest_setup' | 'browser';

export type RowAction =
  | { kind: 'open_url'; url: string }
  | { kind: 'open_fusion' }
  | { kind: 'start_vm'; vmx: string }
  | { kind: 'create_snapshot'; vmx: string }
  | { kind: 'set_credentials'; which: 'guest' | 'encryption' };

export interface PreflightRow {
  id: string;
  group: RowGroup;
  state: RowState;
  /** 잰 값 그대로(판본·경로·개수). 번역하지 않는다 */
  value?: string;
  /** unknown·locked·missing 의 까닭 부호 */
  reason?: string;
  action?: RowAction;
}

export interface Preflight {
  measuredAt: string;
  elapsedMs: number;
  /** 점검이 본 VM. 보관함에 없거나 여럿이면 null */
  vm: VmEntry | null;
  rows: PreflightRow[];
}

export const FUSION_DOWNLOAD_URL = 'https://www.vmware.com/products/desktop-hypervisor/workstation-and-fusion';

const reasonOf = (e: unknown) => (e instanceof VmrunError ? e.code : 'error');

export async function runPreflight(opts: { fusion?: Fusion; vm?: string; guestIp?: boolean } = {}): Promise<Preflight> {
  const started = Date.now();
  const fusion = opts.fusion ?? new Fusion();
  const rows: PreflightRow[] = [];

  //#region 호스트 — Fusion·vmrun·VM 파일
  const install = await findFusion();
  rows.push(
    install.installed
      ? { id: 'fusion', group: 'host', state: install.version ? 'ok' : 'unknown', value: install.version ?? undefined, ...(install.version ? {} : { reason: 'version_unreadable' }) }
      : { id: 'fusion', group: 'host', state: 'missing', reason: 'not_installed', action: { kind: 'open_url', url: FUSION_DOWNLOAD_URL } },
  );
  rows.push(
    install.vmrunPresent
      ? { id: 'vmrun', group: 'host', state: install.vmrunVersion ? 'ok' : 'unknown', value: install.vmrunVersion ?? undefined, ...(install.vmrunVersion ? {} : { reason: 'version_unreadable' }) }
      : { id: 'vmrun', group: 'host', state: 'missing', reason: install.installed ? 'vmrun_not_in_bundle' : 'not_installed' },
  );

  const library = listInventory();
  let vm: VmEntry | null = null;
  if (opts.vm) {
    vm = library.find((v) => v.vmx === opts.vm || v.displayName === opts.vm) ?? (opts.vm.endsWith('.vmx') ? { vmx: opts.vm, displayName: opts.vm, present: fs.existsSync(opts.vm) } : null);
  } else if (library.length === 1) vm = library[0]!;

  if (library.length === 0 && !vm) rows.push({ id: 'vm', group: 'host', state: 'missing', reason: 'library_empty', ...(install.installed ? { action: { kind: 'open_fusion' } as RowAction } : {}) });
  else if (!vm) rows.push({ id: 'vm', group: 'host', state: 'unknown', reason: 'several_vms_pick_one', value: String(library.length) });
  else if (!vm.present) rows.push({ id: 'vm', group: 'host', state: 'missing', reason: 'file_missing_disk_unmounted', value: vm.vmx });
  else rows.push({ id: 'vm', group: 'host', state: 'ok', value: vm.displayName });
  //#endregion

  const usable = vm !== null && vm.present && install.vmrunPresent;
  const creds = await fusion.credentials();
  const encrypted = usable ? isEncrypted(vm!.vmx) : false;

  //#region 자격증명 — 값이 아니라 있는가와 출처만
  if (!usable) {
    rows.push({ id: 'encryption_password', group: 'credentials', state: 'unknown', reason: 'no_vm' });
  } else if (!encrypted) {
    rows.push({ id: 'encryption_password', group: 'credentials', state: 'ok', reason: 'not_encrypted' });
  } else if (creds.source.encryption === 'none') {
    rows.push({ id: 'encryption_password', group: 'credentials', state: 'missing', reason: 'not_configured', action: { kind: 'set_credentials', which: 'encryption' } });
  } else {
    // ⚠️ 있다는 것만 안다. 맞는지는 아래 스냅샷 줄이 vmrun 을 실제로 불러 보아야 드러난다
    rows.push({ id: 'encryption_password', group: 'credentials', state: 'ok', value: creds.source.encryption });
  }
  rows.push(
    creds.source.guest === 'none'
      ? { id: 'guest_credentials', group: 'credentials', state: 'missing', reason: 'not_configured', action: { kind: 'set_credentials', which: 'guest' } }
      : // 게스트 자격증명이 **맞는지**는 게스트 호출을 해 봐야 안다 — 아래 guest_login 줄이 맡는다
        { id: 'guest_credentials', group: 'credentials', state: 'ok', value: creds.source.guest },
  );
  //#endregion

  //#region 전원·스냅샷
  let running: boolean | null = null;
  const vmPasswordMissing = encrypted && creds.source.encryption === 'none';
  if (!usable) {
    rows.push({ id: 'power', group: 'host', state: 'unknown', reason: 'no_vm' });
    rows.push({ id: 'snapshots', group: 'host', state: 'unknown', reason: 'no_vm' });
  } else {
    try {
      running = await fusion.isRunning(vm!.vmx);
      rows.push(
        running
          ? { id: 'power', group: 'host', state: 'ok', value: 'running' }
          : { id: 'power', group: 'host', state: 'missing', value: isSuspended(vm!.vmx) ? 'suspended' : 'off', action: { kind: 'start_vm', vmx: vm!.vmx } },
      );
    } catch (e) {
      rows.push({ id: 'power', group: 'host', state: 'unknown', reason: reasonOf(e) });
    }
    if (vmPasswordMissing) rows.push({ id: 'snapshots', group: 'host', state: 'unknown', reason: 'vm_password_missing' });
    else {
      try {
        const names = await fusion.snapshots(vm!.vmx);
        rows.push(
          names.length > 0
            ? { id: 'snapshots', group: 'host', state: 'ok', value: String(names.length) }
            : { id: 'snapshots', group: 'host', state: 'missing', reason: 'none_no_way_back', value: '0', action: { kind: 'create_snapshot', vmx: vm!.vmx } },
        );
      } catch (e) {
        rows.push({ id: 'snapshots', group: 'host', state: 'unknown', reason: reasonOf(e) });
      }
    }
  }
  //#endregion

  //#region 게스트 연결 — VM 이 돌아야 잴 수 있다
  const guestBlocked = !usable ? 'no_vm' : running === null ? 'power_unknown' : !running ? 'vm_not_running' : vmPasswordMissing ? 'vm_password_missing' : null;
  if (guestBlocked) {
    const action: RowAction | undefined = guestBlocked === 'vm_not_running' ? { kind: 'start_vm', vmx: vm!.vmx } : undefined;
    rows.push({ id: 'tools', group: 'guest_link', state: 'unknown', reason: guestBlocked, ...(action ? { action } : {}) });
    rows.push({ id: 'guest_ip', group: 'guest_link', state: 'unknown', reason: guestBlocked });
  } else {
    try {
      const state = (await fusion.call(['checkToolsState', vm!.vmx], { timeoutMs: 30_000 })).stdout.trim();
      rows.push({ id: 'tools', group: 'guest_link', state: state === 'running' ? 'ok' : 'missing', value: state, ...(state === 'running' ? {} : { reason: 'tools_not_running' }) });
    } catch (e) {
      rows.push({ id: 'tools', group: 'guest_link', state: 'unknown', reason: reasonOf(e) });
    }
    if (!opts.guestIp) rows.push({ id: 'guest_ip', group: 'guest_link', state: 'unknown', reason: 'not_asked_slow' });
    else {
      try {
        // 실측 17초 — 그래서 묻는 쪽이 고른다
        rows.push({ id: 'guest_ip', group: 'guest_link', state: 'ok', value: (await fusion.call(['getGuestIPAddress', vm!.vmx], { timeoutMs: 45_000 })).stdout.trim() });
      } catch (e) {
        rows.push({ id: 'guest_ip', group: 'guest_link', state: 'unknown', reason: reasonOf(e) });
      }
    }
  }
  rows.push({ id: 'network', group: 'guest_link', state: usable ? 'ok' : 'unknown', ...(usable ? { value: readVmxValue(vm!.vmx, 'ethernet0.connectionType') ?? '?' } : { reason: 'no_vm' }) });
  //#endregion

  //#region 아직 이 판에 없는 것 — "모름" 이 아니라 "이 판에서는 못 한다" 로 낸다
  // ★ 재는 코드가 없는 줄을 ok 로도 unknown 으로도 두지 않는다. unknown 은 "다시 재면 알 수 있다" 로 읽힌다.
  rows.push({ id: 'agent', group: 'agent', state: 'locked', reason: 'not_in_this_build' });
  for (const id of ['guest_login', 'auto_logon', 'uac_secure_desktop', 'display_scale']) rows.push({ id, group: 'guest_setup', state: 'locked', reason: 'needs_agent_not_in_this_build' });
  rows.push({ id: 'sidex_in_guest', group: 'browser', state: 'locked', reason: 'needs_agent_not_in_this_build' });
  //#endregion

  return { measuredAt: new Date().toISOString(), elapsedMs: Date.now() - started, vm, rows };
}

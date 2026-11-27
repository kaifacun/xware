import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { z } from 'zod';
import { run } from './exec';
import { Fusion, findFusion, isEncrypted, isSuspended, listInventory, readVmxValue, VmrunError } from './fusion';
import { journal } from './journal';
import { runPreflight } from './preflight';
import { SNAPSHOT_TIMEOUT_MS, TOOL_ARGS, VM_GUEST_IP_TIMEOUT_MS, VM_POWER_TIMEOUT_MS, VM_SCREENSHOT_TIMEOUT_MS, type HostToolName } from '../shared/protocol';

// 호스트 도구의 처리기. 값은 **재어서** 낸다 — 못 잰 것은 null 과 까닭으로 낸다(빈 칸은 "문제 없음" 으로 읽힌다).

export interface ToolImage {
  mimeType: string;
  base64: string;
}
export interface ToolOutput {
  result: Record<string, unknown>;
  image?: ToolImage;
}
type Args<T extends HostToolName> = z.infer<(typeof TOOL_ARGS)[T]>;

/** 던지지 않고 재어 보는 값 하나: 값이거나, 못 잰 까닭 */
async function measured<T>(fn: () => Promise<T>): Promise<{ value: T } | { value: null; unknown: string }> {
  try {
    return { value: await fn() };
  } catch (e) {
    return { value: null, unknown: e instanceof VmrunError ? `${e.code}: ${e.message}` : String(e) };
  }
}

/** 되돌릴 수 없는 일: 보내기 전에 적고, 끝난 모양을 다시 적는다 */
async function irreversible<T>(tool: string, vmx: string, detail: Record<string, string>, fn: () => Promise<T>): Promise<T> {
  journal({ tool, vmx, detail, outcome: 'sent' });
  try {
    const out = await fn();
    journal({ tool, vmx, detail, outcome: 'ok' });
    return out;
  } catch (e) {
    const unknown = e instanceof VmrunError && e.code === 'vmrun_timeout';
    journal({ tool, vmx, detail, outcome: unknown ? 'unknown' : 'failed', error: e instanceof VmrunError ? e.code : 'error' });
    throw e;
  }
}

export function createHostTools(fusion: Fusion = new Fusion()): { [K in HostToolName]: (args: Args<K>) => Promise<ToolOutput> } {
  return {
    //#region 호스트·VM 상태
    host_status: async () => {
      const install = await findFusion();
      const creds = await fusion.credentials();
      const running = install.vmrunPresent ? await measured(() => fusion.running()) : { value: null, unknown: 'fusion_not_installed' };
      return {
        result: {
          fusion: install,
          vms: listInventory().map((v) => ({ ...v, running: running.value === null ? null : running.value.includes(v.vmx) })),
          ...(running.value === null ? { runningUnknown: (running as { unknown: string }).unknown } : { runningOutsideLibrary: running.value.filter((p) => !listInventory().some((v) => v.vmx === p)) }),
          // 값이 아니라 **있는가와 출처**만 낸다
          credentials: { guest: creds.source.guest, encryption: creds.source.encryption },
          // 앱의 점검판과 같은 함수의 답이다 — 줄마다 state 는 ok·missing·unknown·locked
          preflight: (await runPreflight({ fusion })).rows,
        },
      };
    },

    vm_state: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      const running = await measured(() => fusion.isRunning(vm.vmx));
      const snapshots = await measured(() => fusion.snapshots(vm.vmx));
      const result: Record<string, unknown> = {
        vm,
        running: running.value,
        power: running.value === null ? null : running.value ? 'running' : isSuspended(vm.vmx) ? 'suspended' : 'off',
        encrypted: isEncrypted(vm.vmx),
        snapshots: snapshots.value,
        network: readVmxValue(vm.vmx, 'ethernet0.connectionType'),
        guestOS: readVmxValue(vm.vmx, 'guestOS'),
      };
      if (running.value === null) result.runningUnknown = (running as { unknown: string }).unknown;
      if (snapshots.value === null) result.snapshotsUnknown = (snapshots as { unknown: string }).unknown;
      if (running.value === true) {
        const tools = await measured(async () => (await fusion.call(['checkToolsState', vm.vmx], { timeoutMs: 30_000 })).stdout.trim());
        result.tools = tools.value;
        if (tools.value === null) result.toolsUnknown = (tools as { unknown: string }).unknown;
        if (args.guestIp) {
          const ip = await measured(async () => (await fusion.call(['getGuestIPAddress', vm.vmx], { timeoutMs: VM_GUEST_IP_TIMEOUT_MS })).stdout.trim());
          result.guestIp = ip.value;
          if (ip.value === null) result.guestIpUnknown = (ip as { unknown: string }).unknown;
        }
      }
      return { result };
    },
    //#endregion

    //#region 켜고 끄기
    vm_start: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      if (await fusion.isRunning(vm.vmx)) return { result: { vm, started: false, alreadyRunning: true } };
      const call = await fusion.call(['start', vm.vmx, args.gui ? 'gui' : 'nogui'], { timeoutMs: VM_POWER_TIMEOUT_MS });
      return { result: { vm, started: true, running: await fusion.isRunning(vm.vmx), elapsedMs: call.elapsedMs } };
    },

    vm_stop: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      const call = await irreversible('vm_stop', vm.vmx, { mode: args.mode }, () => fusion.call(['stop', vm.vmx, args.mode], { timeoutMs: VM_POWER_TIMEOUT_MS }));
      return { result: { vm, mode: args.mode, running: await fusion.isRunning(vm.vmx), elapsedMs: call.elapsedMs } };
    },

    vm_suspend: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      const call = await fusion.call(['suspend', vm.vmx], { timeoutMs: VM_POWER_TIMEOUT_MS });
      return { result: { vm, running: await fusion.isRunning(vm.vmx), elapsedMs: call.elapsedMs } };
    },
    //#endregion

    //#region 화면 (느린 길) — 요원이 없을 때의 눈
    vm_screenshot: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'xware-shot-'));
      const png = path.join(dir, 'screen.png');
      const jpg = path.join(dir, 'screen.jpg');
      try {
        // captureScreen 은 게스트 자격증명을 요구한다 (Tools 를 거친다)
        const call = await fusion.call(['captureScreen', vm.vmx, png], { guest: true, timeoutMs: VM_SCREENSHOT_TIMEOUT_MS });
        const size = await run('/usr/bin/sips', ['-g', 'pixelWidth', '-g', 'pixelHeight', png], 10_000);
        const screenWidth = Number(/pixelWidth:\s*(\d+)/.exec(size.stdout)?.[1]);
        const screenHeight = Number(/pixelHeight:\s*(\d+)/.exec(size.stdout)?.[1]);
        if (!Number.isFinite(screenWidth) || !Number.isFinite(screenHeight)) throw new VmrunError('vmrun_failed', 'captureScreen wrote a file that could not be read as an image.');
        const imageWidth = Math.min(args.maxWidth, screenWidth);
        const conv = await run('/usr/bin/sips', ['--resampleWidth', String(imageWidth), '-s', 'format', 'jpeg', '-s', 'formatOptions', '75', png, '--out', jpg], 20_000);
        if (conv.code !== 0) throw new VmrunError('vmrun_failed', `The capture could not be converted: ${conv.stderr.trim()}`);
        const out = await run('/usr/bin/sips', ['-g', 'pixelWidth', '-g', 'pixelHeight', jpg], 10_000);
        const w = Number(/pixelWidth:\s*(\d+)/.exec(out.stdout)?.[1]);
        const h = Number(/pixelHeight:\s*(\d+)/.exec(out.stdout)?.[1]);
        return {
          result: {
            vm,
            // 좌표 공간을 글자로 적는다: 화면은 게스트의 물리 픽셀, 그림은 그것을 줄인 것
            screen: { width: screenWidth, height: screenHeight, space: 'guest physical pixels' },
            image: { width: w, height: h },
            screenPxPerImagePx: screenWidth / w,
            elapsedMs: call.elapsedMs,
          },
          image: { mimeType: 'image/jpeg', base64: fs.readFileSync(jpg).toString('base64') },
        };
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    },
    //#endregion

    //#region 스냅샷
    snapshot_list: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      return { result: { vm, snapshots: await fusion.snapshots(vm.vmx) } };
    },

    snapshot_create: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      const before = await fusion.snapshots(vm.vmx);
      if (before.includes(args.name)) {
        // vmrun 은 같은 이름을 또 만들게 두고, 그러면 되돌릴 때 어느 것인지 가를 수 없다
        return { result: { vm, created: false, reason: 'name_taken', snapshots: before } };
      }
      const call = await fusion.call(['snapshot', vm.vmx, args.name], { timeoutMs: SNAPSHOT_TIMEOUT_MS });
      return { result: { vm, created: true, name: args.name, snapshots: await fusion.snapshots(vm.vmx), elapsedMs: call.elapsedMs } };
    },

    snapshot_revert: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      const call = await irreversible('snapshot_revert', vm.vmx, { name: args.name }, () => fusion.call(['revertToSnapshot', vm.vmx, args.name], { timeoutMs: SNAPSHOT_TIMEOUT_MS }));
      return { result: { vm, reverted: true, name: args.name, running: (await measured(() => fusion.isRunning(vm.vmx))).value, elapsedMs: call.elapsedMs } };
    },

    snapshot_delete: async (args) => {
      const vm = fusion.resolveVm(args.vm);
      const call = await irreversible('snapshot_delete', vm.vmx, { name: args.name }, () => fusion.call(['deleteSnapshot', vm.vmx, args.name], { timeoutMs: SNAPSHOT_TIMEOUT_MS }));
      return { result: { vm, deleted: true, name: args.name, snapshots: await fusion.snapshots(vm.vmx), elapsedMs: call.elapsedMs } };
    },
    //#endregion
  };
}

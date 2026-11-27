import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { run, type ExecResult } from './exec';
import { readCredentials, scrub, type VmCredentials } from './credentials';

// VMware Fusion 과 vmrun — **생사(켜기·끄기·스냅샷·되돌리기)와 첫 심기에만** 쓴다.
// 손짓(클릭·타이핑·화면)은 이 길로 가지 않는다: 호출 하나가 초 단위다
// (실측 2026-11-27: getGuestIPAddress 17초, captureScreen 7.5초, listSnapshots 0.2초).

//#region 설치 찾기
export const FUSION_APP = '/Applications/VMware Fusion.app';
export const VMRUN = path.join(FUSION_APP, 'Contents/Public/vmrun');
const INVENTORY = path.join(os.homedir(), 'Library/Application Support/VMware Fusion/vmInventory');

export interface FusionInstall {
  installed: boolean;
  appPath: string;
  /** Info.plist 의 CFBundleShortVersionString. 못 읽으면 null (모름 ≠ 없음) */
  version: string | null;
  vmrunPath: string;
  vmrunPresent: boolean;
  vmrunVersion: string | null;
}

export async function findFusion(): Promise<FusionInstall> {
  const installed = fs.existsSync(FUSION_APP);
  const vmrunPresent = fs.existsSync(VMRUN);
  let version: string | null = null;
  let vmrunVersion: string | null = null;
  if (installed) {
    const r = await run('/usr/libexec/PlistBuddy', ['-c', 'Print :CFBundleShortVersionString', path.join(FUSION_APP, 'Contents/Info.plist')], 5000);
    if (r.code === 0) version = r.stdout.trim() || null;
  }
  if (vmrunPresent) {
    // 인자 없이 부르면 사용법과 함께 판본을 찍고 0 이 아닌 값으로 끝난다 — 코드는 보지 않는다
    const r = await run(VMRUN, [], 10_000);
    vmrunVersion = /vmrun version ([\d.]+)/.exec(r.stdout + r.stderr)?.[1] ?? null;
  }
  return { installed, appPath: FUSION_APP, version, vmrunPath: VMRUN, vmrunPresent, vmrunVersion };
}
//#endregion

//#region VM 목록 — Fusion 의 보관함 파일을 읽는다
export interface VmEntry {
  vmx: string;
  displayName: string;
  /** vmx 파일이 지금 그 자리에 있는가 (외장 디스크가 빠지면 false) */
  present: boolean;
}

export function parseInventory(text: string): Array<{ vmx: string; displayName: string }> {
  const items = new Map<string, { vmx?: string; displayName?: string }>();
  for (const line of text.split(/\r?\n/)) {
    const m = /^(vmlist\d+)\.(config|DisplayName)\s*=\s*"(.*)"\s*$/.exec(line);
    if (!m) continue;
    const item = items.get(m[1]!) ?? {};
    if (m[2] === 'config') item.vmx = m[3]!;
    else item.displayName = m[3]!;
    items.set(m[1]!, item);
  }
  const out: Array<{ vmx: string; displayName: string }> = [];
  // 폴더 항목은 config 가 빈 글자다 — VM 만 남긴다
  for (const item of items.values()) if (item.vmx) out.push({ vmx: item.vmx, displayName: item.displayName ?? path.basename(item.vmx, '.vmx') });
  return out;
}

export function listInventory(): VmEntry[] {
  let text: string;
  try {
    text = fs.readFileSync(INVENTORY, 'utf8');
  } catch {
    return [];
  }
  return parseInventory(text).map((v) => ({ ...v, present: fs.existsSync(v.vmx) }));
}

export function parseRunning(stdout: string): string[] {
  return stdout
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.endsWith('.vmx'));
}
//#endregion

//#region vmrun 오류를 이름으로 가른다 — 이름이 에이전트의 다음 행동을 고른다
export type VmrunErrorCode =
  | 'fusion_not_installed'
  | 'vm_not_found'
  | 'vm_ambiguous'
  | 'vm_not_running'
  | 'tools_not_running'
  | 'guest_credentials_missing'
  | 'guest_auth_failed'
  | 'vm_password_missing'
  | 'vmrun_timeout'
  | 'vmrun_failed';

export class VmrunError extends Error {
  constructor(
    readonly code: VmrunErrorCode,
    message: string,
    readonly elapsedMs?: number,
  ) {
    super(message);
  }
}

/** vmrun 이 낸 글을 이름으로 옮긴다. 모르는 글은 `vmrun_failed` 로 두고 **글자를 그대로** 싣는다 */
export function classifyVmrun(text: string): VmrunErrorCode {
  const t = text.toLowerCase();
  if (t.includes('not powered on')) return 'vm_not_running';
  if (t.includes('tools are not running')) return 'tools_not_running';
  if (t.includes('invalid user name or password')) return 'guest_auth_failed';
  if (t.includes('cannot open vm')) return 'vm_not_found';
  // ★ 여기 있는 넷만 **실제로 본 글**이다(2026-11-27, 넷째는 문헌의 문구라 본 적은 없다).
  //   틀린 암호·없는 스냅샷이 무슨 글을 내는지는 재지 않았으므로 짐작으로 이름을 붙이지 않는다 —
  //   모르는 글은 `vmrun_failed` 로 두고 vmrun 의 글자를 그대로 싣는다.
  return 'vmrun_failed';
}
//#endregion

//#region 부르기
export interface VmrunCall {
  stdout: string;
  elapsedMs: number;
}

export class Fusion {
  /** 호출마다 다시 읽는다 — 사용자가 앱에서 자격증명을 넣은 뒤에도 도는 서버가 `none` 이라 말하면 안 된다 */
  credentials(): Promise<VmCredentials> {
    return readCredentials();
  }

  /** `vm` 은 vmx 경로이거나 보관함의 표시 이름이다. 비우면 보관함에 하나뿐일 때 그것을 쓴다 */
  resolveVm(vm: string | undefined): VmEntry {
    const all = listInventory();
    if (vm === undefined || vm === '') {
      if (all.length === 1) return this.resolveVm(all[0]!.vmx);
      if (all.length === 0) throw new VmrunError('vm_not_found', 'The Fusion library has no virtual machine. Pass vm as the full path of a .vmx file.');
      throw new VmrunError('vm_ambiguous', `The Fusion library has ${all.length} virtual machines; pass vm as one of: ${all.map((v) => JSON.stringify(v.displayName)).join(', ')}.`);
    }
    if (vm.endsWith('.vmx')) {
      // vmrun 에게 묻기 전에 우리가 안다 — 외장 디스크가 빠진 경우가 실제로 있다
      if (!fs.existsSync(vm)) throw new VmrunError('vm_not_found', `There is no file at ${vm}. If it lives on an external disk, check that the disk is mounted.`);
      return { vmx: vm, displayName: all.find((v) => v.vmx === vm)?.displayName ?? path.basename(vm, '.vmx'), present: true };
    }
    const named = all.filter((v) => v.displayName === vm);
    if (named.length === 1) {
      if (!named[0]!.present) throw new VmrunError('vm_not_found', `${JSON.stringify(vm)} is in the Fusion library but its file is not at ${named[0]!.vmx}. If it lives on an external disk, check that the disk is mounted.`);
      return named[0]!;
    }
    if (named.length > 1) throw new VmrunError('vm_ambiguous', `${named.length} virtual machines are named ${JSON.stringify(vm)}; pass the .vmx path instead.`);
    throw new VmrunError('vm_not_found', `No virtual machine named ${JSON.stringify(vm)} in the Fusion library. Known: ${all.map((v) => JSON.stringify(v.displayName)).join(', ') || 'none'}.`);
  }

  /** 가공하지 않은 호출 — 오류를 던지지 않고 그대로 돌려준다 (점검판이 "모름" 을 가릴 때 쓴다) */
  async raw(args: string[], opts: { guest?: boolean; timeoutMs?: number } = {}): Promise<ExecResult & { missingGuestCredentials?: boolean; missingVmPassword?: boolean }> {
    const creds = await this.credentials();
    const auth = ['-T', 'fusion'];
    if (creds.encryptionPass) auth.push('-vp', creds.encryptionPass);
    // ★ 실측(2026-11-27): 암호화된 VM 에 `-vp` 없이 `listSnapshots` 를 부르면 vmrun 이 **답 없이 멎는다**
    //   (30초 시한까지). 그래서 묻기 전에 vmx 를 읽어 그 자리에서 까닭을 말한다.
    else if (args.some((a) => a.endsWith('.vmx') && isEncrypted(a))) return { code: null, stdout: '', stderr: '', elapsedMs: 0, timedOut: false, missingVmPassword: true };
    if (opts.guest) {
      if (!creds.guestUser || !creds.guestPass) return { code: null, stdout: '', stderr: '', elapsedMs: 0, timedOut: false, missingGuestCredentials: true };
      auth.push('-gu', creds.guestUser, '-gp', creds.guestPass);
    }
    const r = await run(VMRUN, [...auth, ...args], opts.timeoutMs ?? 60_000);
    return { ...r, stdout: scrub(r.stdout, creds), stderr: scrub(r.stderr, creds) };
  }

  async call(args: string[], opts: { guest?: boolean; timeoutMs?: number } = {}): Promise<VmrunCall> {
    const r = await this.raw(args, opts);
    if (r.missingGuestCredentials) {
      throw new VmrunError('guest_credentials_missing', 'No guest user name and password are configured. Set them in the X Ware app, or as XWARE_VM_USER and XWARE_VM_PASS.');
    }
    if (r.missingVmPassword) {
      throw new VmrunError('vm_password_missing', 'This virtual machine is encrypted and no encryption password is configured. Set it in the X Ware app, or as XWARE_VM_ENCRYPTION_PASS.');
    }
    if (r.spawnError) throw new VmrunError('fusion_not_installed', `vmrun could not be started (${r.spawnError}) at ${VMRUN}. Install VMware Fusion.`);
    if (r.timedOut) throw new VmrunError('vmrun_timeout', `vmrun ${args[0]} did not finish within ${opts.timeoutMs ?? 60_000} ms. Whether it took effect is unknown: read vm_state before repeating it.`, r.elapsedMs);
    const text = (r.stdout + r.stderr).trim();
    // vmrun 은 실패를 stdout 의 "Error: …" 로 말한다
    if (r.code !== 0 || /^Error:/m.test(text)) throw new VmrunError(classifyVmrun(text), text.replace(/^Error:\s*/m, '') || `vmrun exited with code ${r.code}`, r.elapsedMs);
    return { stdout: r.stdout, elapsedMs: r.elapsedMs };
  }

  async running(): Promise<string[]> {
    return parseRunning((await this.call(['list'], { timeoutMs: 20_000 })).stdout);
  }

  async isRunning(vmx: string): Promise<boolean> {
    return (await this.running()).includes(vmx);
  }

  async snapshots(vmx: string): Promise<string[]> {
    const out = (await this.call(['listSnapshots', vmx], { timeoutMs: 30_000 })).stdout;
    return out
      .split(/\r?\n/)
      .filter((l) => l !== '' && !/^Total snapshots:/.test(l));
  }
}
//#endregion

/** vmx 의 한 줄 값을 읽는다 (망 종류 따위). 못 읽으면 null */
export function readVmxValue(vmx: string, key: string): string | null {
  try {
    const text = fs.readFileSync(vmx, 'utf8');
    const escaped = key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    return new RegExp(`^${escaped}\\s*=\\s*"(.*)"\\s*$`, 'm').exec(text)?.[1] ?? null;
  } catch {
    return null;
  }
}

/** 암호화된 VM 인가 — vmx 에 열쇠 금고 줄이 있다 */
export function isEncrypted(vmx: string): boolean {
  try {
    return /^encryption\.keySafe\s*=/m.test(fs.readFileSync(vmx, 'utf8'));
  } catch {
    return false;
  }
}

/**
 * 멎어 있는 VM 이 **일시중단**인지 **꺼짐**인지. vmrun 은 둘을 가르지 않지만 vmx 가 안다:
 * 일시중단이면 `checkpoint.vmState` 가 `.vmss` 파일 이름을 든다(실측 2026-11-27).
 * ⚠️ 꺼진 VM 에서 그 줄이 비거나 없는 것은 **아직 직접 보지 못했다** — 그 파일이 실제로 있는지까지 본다.
 */
export function isSuspended(vmx: string): boolean {
  const state = readVmxValue(vmx, 'checkpoint.vmState');
  return !!state && fs.existsSync(path.join(path.dirname(vmx), state));
}

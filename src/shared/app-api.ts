import type { Preflight, RowAction } from '../host/preflight';
import type { Registration } from './register';

// renderer 가 preload 를 거쳐 main 에게 묻는 것 전부 (형만 — 실행 코드는 두지 않는다)

export interface VmDetail {
  vmx: string;
  displayName: string;
  guestOS: string | null;
  network: string | null;
  memoryMb: string | null;
  cpus: string | null;
  encrypted: boolean;
  /** null = 못 쟀다 */
  snapshots: string[] | null;
  snapshotsReason?: string;
}

export interface RegistrationInfo {
  /** 묶어 낸 MCP 서버 파일. 없으면 null (빌드하지 않았다) */
  mcpPath: string | null;
  /** 찾은 node. 없으면 null */
  nodePath: string | null;
  commands: Registration | null;
  tools: string[];
}

export interface ActionResult {
  ok: boolean;
  /** 실패의 까닭 부호와 vmrun 이 한 말 */
  error?: string;
  message?: string;
  elapsedMs?: number;
}

export interface AppApi {
  version: string;
  preflight(opts: { guestIp: boolean }): Promise<Preflight>;
  vmDetail(): Promise<VmDetail | null>;
  registration(): Promise<RegistrationInfo>;
  act(action: RowAction): Promise<ActionResult>;
  saveCredentials(input: { which: 'guest'; user: string; pass: string } | { which: 'encryption'; pass: string }): Promise<ActionResult>;
  copy(text: string): Promise<void>;
}

import { z } from 'zod';

// MCP 도구의 이름·인자 계약을 한 자리에 모은다 (zod 만 의존)
// 도구가 늘면 여기 한 줄, `xware-mcp.ts` 의 설명 한 줄, 처리기 한 줄이 함께 간다 —
// `Record<ToolName, …>` 이 빠뜨린 쪽을 컴파일에서 잡는다.

//#region 호스트 도구 — vmrun 으로 가는 것 (VM 이 꺼져 있어도 답한다)
export const HOST_TOOLS = [
  'host_status',
  'vm_state',
  'vm_start',
  'vm_stop',
  'vm_suspend',
  'vm_screenshot',
  'snapshot_list',
  'snapshot_create',
  'snapshot_revert',
  'snapshot_delete',
] as const;
export type HostToolName = (typeof HOST_TOOLS)[number];
//#endregion

export const TOOLS = [...HOST_TOOLS] as const;
export type ToolName = (typeof TOOLS)[number];

//#region 인자
const vm = z.string().min(1).max(1024).optional().describe('The .vmx path or the display name from host_status. Omit when the Fusion library holds exactly one virtual machine.');
const snapshotName = z
  .string()
  .min(1)
  .max(120)
  // vmrun 은 이름의 `/` 를 스냅샷 나무의 경로 구분자로 읽는다
  .refine((s) => !s.includes('/'), 'A snapshot name cannot contain "/": vmrun reads it as a path in the snapshot tree.');

export const TOOL_ARGS = {
  host_status: z.object({}).strict(),
  vm_state: z.object({ vm, guestIp: z.boolean().default(false).describe('Also ask VMware Tools for the guest IP address. Slow: measured 17 s.') }).strict(),
  vm_start: z.object({ vm, gui: z.boolean().default(true).describe('true shows the VM window in Fusion; false runs it headless.') }).strict(),
  vm_stop: z.object({ vm, mode: z.enum(['soft', 'hard']).default('soft') }).strict(),
  vm_suspend: z.object({ vm }).strict(),
  vm_screenshot: z.object({ vm, maxWidth: z.number().int().min(320).max(4096).default(1280) }).strict(),
  snapshot_list: z.object({ vm }).strict(),
  snapshot_create: z.object({ vm, name: snapshotName }).strict(),
  snapshot_revert: z.object({ vm, name: snapshotName }).strict(),
  snapshot_delete: z.object({ vm, name: snapshotName }).strict(),
} satisfies Record<ToolName, z.ZodType>;
//#endregion

//#region 시한 (ms) — 재어서 잡은 값에는 실측을 적는다
/** 켜기는 재개(suspend 해제)·부팅을 다 품는다. ⚠️ 재개에 걸리는 시간은 아직 재지 않았다 */
export const VM_POWER_TIMEOUT_MS = 180_000;
/** 실측 2026-11-27: captureScreen 7.5초 */
export const VM_SCREENSHOT_TIMEOUT_MS = 45_000;
/** 실측 2026-11-27: getGuestIPAddress 17초 */
export const VM_GUEST_IP_TIMEOUT_MS = 45_000;
/** ⚠️ 스냅샷 만들기·되돌리기에 걸리는 시간은 아직 재지 않았다 (4GB 메모리 저장이 17초였다 — suspend 로그) */
export const SNAPSHOT_TIMEOUT_MS = 300_000;
//#endregion

import { McpServer } from '@modelcontextprotocol/sdk/server/mcp.js';
import { StdioServerTransport } from '@modelcontextprotocol/sdk/server/stdio.js';
import { createHostTools, type ToolOutput } from '../host/host-tools';
import { VmrunError } from '../host/fusion';
import { TOOLS, TOOL_ARGS, type ToolName } from '../shared/protocol';

// 에이전트(Claude Code·Codex 등)가 stdio 로 띄우는 MCP 서버.
// 지금 실린 것은 **호스트 도구**(VM 생사·스냅샷·느린 화면)뿐이다. 바탕화면 손짓(클릭·타이핑·
// 스크롤·끌기·UIA 관찰)은 게스트 요원이 맡으며 아직 실리지 않았다 — `.plan/xware.md` 참조.
// ★ 실리지 않은 것을 안내문에 "된다" 고 적지 않는다. 도구가 서는 날 글도 함께 고친다.

declare const __XWARE_VERSION__: string;
const VERSION = __XWARE_VERSION__;

const INSTRUCTIONS = [
  'X Ware drives a Windows virtual machine that runs in VMware Fusion on this Mac.',
  'This build carries only the host tools: power, snapshots and a slow screenshot. It has NO tool that clicks, types, scrolls or reads the Windows desktop yet, so do not look for one and do not try to stand one up through other means.',
  'Start with host_status: it says whether Fusion is installed, which virtual machines exist, which are running, and whether guest credentials are configured (it never returns the credentials themselves).',
  'Every vmrun call takes seconds (measured: 0.2 s for snapshot_list, 7.5 s for a screenshot, 17 s for the guest IP). That is why these tools are for lifecycle only.',
  'Snapshots are the safety net: take one with snapshot_create before you install or reconfigure anything in the guest, and go back with snapshot_revert if it goes wrong. snapshot_revert throws away everything in the guest since that snapshot, including work that other people or agents did there, and cannot be undone: X Ware records it before sending it and never retries it on its own.',
  'When a call fails, the error code says why and they are not interchangeable: vm_not_running (start it), tools_not_running (VMware Tools is not answering; measured: this is also what you get for some seconds while the VM is suspending, so read vm_state before concluding Tools is missing), guest_credentials_missing (nothing configured), vm_password_missing (the VM is encrypted and no encryption password is configured), vm_not_found (no such VM, or its disk is not mounted), vmrun_timeout (outcome unknown: read vm_state before repeating). Anything else is vmrun_failed and carries the words vmrun printed; a wrong password arrives that way, because X Ware has not measured what vmrun says for it.',
].join(' ');

const TOOL_TEXT: Record<ToolName, { title: string; description: string }> = {
  host_status: {
    title: 'Host status',
    description:
      'Report what is on this Mac: whether VMware Fusion is installed and its version, where vmrun is and its version, the virtual machines in the Fusion library (path, name, whether the .vmx file is present, whether it is running) and where guest credentials come from (env, env_file, keychain or none; never the values). It also carries preflight, the same checklist the X Ware app shows: each row has an id, a state and usually a value or a reason. state ok means measured and fine, missing means measured and not in place, unknown means it could NOT be measured (reason says why, for example vm_not_running), and locked means this build has no way to check or do it. A value that could not be measured is null and comes with a field saying why; null does not mean "no".',
  },
  vm_state: {
    title: 'VM state',
    description:
      'Report one virtual machine: running or not, snapshot names, the network type from its .vmx (nat, hostonly, bridged) and, when it runs, the VMware Tools state. Pass guestIp true to also ask for the guest IP address, which is slow (measured 17 s). power is running, suspended or off: vmrun itself reports a suspended VM as not running, so X Ware reads the difference from the .vmx (a suspended VM resumes with its desktop and open programs; one that is off boots cold). encrypted says whether an encryption password is needed. Anything that could not be measured is null with a matching ...Unknown field.',
  },
  vm_start: {
    title: 'Start VM',
    description:
      'Power on or resume a virtual machine and wait for vmrun to return. alreadyRunning true means nothing was sent. Returning does not mean Windows has finished booting or that anyone is logged in: check with vm_state (tools) and vm_screenshot. How long a resume takes has not been measured.',
  },
  vm_stop: {
    title: 'Stop VM',
    description:
      "Shut a virtual machine down. mode is passed to vmrun as is: 'soft' is vmrun's guest shutdown and 'hard' is its power-off (X Ware has run neither yet, so how each treats unsaved work in the guest is not measured here). Recorded before it is sent. Prefer vm_suspend when you only want it out of the way.",
  },
  vm_suspend: { title: 'Suspend VM', description: 'Suspend a virtual machine to disk. vm_start resumes it where it was. Measured: 28 s for a 4 GB guest.' },
  vm_screenshot: {
    title: 'Screenshot (slow path)',
    description:
      'Capture the guest screen through vmrun and return it as a JPEG no wider than maxWidth. Slow (measured 7.5 s) and it needs guest credentials and VMware Tools. The result carries screen (the real size, in guest physical pixels), image (the size you are looking at) and screenPxPerImagePx: multiply a position you read off the image by that number to get the screen position. What it returns while the session is locked or a UAC prompt is up has not been measured.',
  },
  snapshot_list: { title: 'List snapshots', description: 'List the snapshot names of a virtual machine. Works whether it is running or not. Fast (measured 0.2 s).' },
  snapshot_create: {
    title: 'Create snapshot',
    description:
      'Take a snapshot of a virtual machine in its current state, running or not. If a snapshot with that name already exists nothing is created and the result says created false with reason name_taken, so that a name always means one snapshot. How long it takes has not been measured.',
  },
  snapshot_revert: {
    title: 'Revert to snapshot',
    description:
      'Put a virtual machine back to a snapshot. Everything that happened in the guest after that snapshot is gone, for every user of that VM, and this cannot be undone. Recorded before it is sent and never retried automatically. The result carries running, measured afterwards: read it, and call vm_start if it is false (whether a revert leaves the VM running has not been measured). If the call times out the outcome is unknown: read vm_state rather than reverting again.',
  },
  snapshot_delete: { title: 'Delete snapshot', description: 'Delete a snapshot by name. The current state of the VM is kept; only the way back to that point is removed. Cannot be undone; recorded before it is sent.' },
};

//#region 결과를 MCP 모양으로
function ok(output: ToolOutput) {
  const content: Array<{ type: 'text'; text: string } | { type: 'image'; data: string; mimeType: string }> = [{ type: 'text', text: JSON.stringify(output.result) }];
  if (output.image) content.push({ type: 'image', data: output.image.base64, mimeType: output.image.mimeType });
  return { content };
}

function fail(e: unknown) {
  const body = e instanceof VmrunError ? { error: e.code, message: e.message, ...(e.elapsedMs === undefined ? {} : { elapsedMs: e.elapsedMs }) } : { error: 'internal', message: e instanceof Error ? e.message : String(e) };
  return { isError: true, content: [{ type: 'text' as const, text: JSON.stringify(body) }] };
}
//#endregion

async function main() {
  const server = new McpServer({ name: 'xware', version: VERSION }, { instructions: INSTRUCTIONS });
  const handlers = createHostTools() as Record<ToolName, (args: never) => Promise<ToolOutput>>;
  for (const name of TOOLS) {
    server.registerTool(name, { title: TOOL_TEXT[name].title, description: TOOL_TEXT[name].description, inputSchema: TOOL_ARGS[name].shape }, async (args: unknown) => {
      try {
        // 기본값을 채운다. ⚠️ 모르는 칸은 **거절되지 않는다** — SDK 가 shape 로 먼저 걸러 지운 뒤
        //   넘기므로 `.strict()` 가 볼 것이 없다(실측: `{"bogus":1}` 이 그대로 통과했다)
        const parsed = TOOL_ARGS[name].parse(args ?? {});
        return ok(await handlers[name](parsed as never));
      } catch (e) {
        return fail(e);
      }
    });
  }
  await server.connect(new StdioServerTransport());
}

main().catch((e) => {
  process.stderr.write(`xware-mcp: ${e instanceof Error ? e.message : String(e)}\n`);
  process.exit(1);
});

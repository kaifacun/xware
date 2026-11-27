import fs from 'node:fs';
import path from 'node:path';
import { app, BrowserWindow, clipboard, ipcMain, shell } from 'electron';
import { run } from '../host/exec';
import { saveCredential } from '../host/credentials';
import { Fusion, FUSION_APP, isEncrypted, readVmxValue, VmrunError } from '../host/fusion';
import { journal } from '../host/journal';
import { runPreflight, type RowAction } from '../host/preflight';
import { SNAPSHOT_TIMEOUT_MS, TOOLS, VM_POWER_TIMEOUT_MS } from '../shared/protocol';
import { registrationCommands } from '../shared/register';
import type { ActionResult, RegistrationInfo, VmDetail } from '../shared/app-api';

// 상태 앱의 main. 재는 일·VM 을 건드리는 일은 전부 여기서 하고, renderer 는 그리기만 한다.

const fusion = new Fusion();

//#region 묶음 안의 자리
const here = __dirname; // dist/app
const mcpPath = () => {
  // 묶은 앱에서는 resources/mcp, 개발에서는 dist/mcp
  const candidates = [path.join(process.resourcesPath ?? '', 'mcp/xware-mcp.cjs'), path.resolve(here, '../mcp/xware-mcp.cjs')];
  return candidates.find((p) => fs.existsSync(p)) ?? null;
};

/** 사용자 셸이 아는 node 를 찾는다. ⚠️ 동봉 node 는 아직 없다 — node 가 없는 컴퓨터에서는 null 이다 */
async function findNode(): Promise<string | null> {
  const r = await run('/bin/zsh', ['-lc', 'command -v node'], 8000);
  const found = r.stdout.trim().split('\n').pop() ?? '';
  return r.code === 0 && found.startsWith('/') && fs.existsSync(found) ? found : null;
}
//#endregion

const toResult = (e: unknown): ActionResult =>
  e instanceof VmrunError ? { ok: false, error: e.code, message: e.message, ...(e.elapsedMs === undefined ? {} : { elapsedMs: e.elapsedMs }) } : { ok: false, error: 'internal', message: e instanceof Error ? e.message : String(e) };

//#region 줄의 단추가 하는 일
async function act(action: RowAction): Promise<ActionResult> {
  try {
    switch (action.kind) {
      case 'open_url': {
        // 사전에 적힌 주소만 연다 — renderer 가 준 아무 주소나 열지 않는다
        if (!/^https:\/\/www\.vmware\.com\//.test(action.url)) return { ok: false, error: 'url_not_allowed' };
        await shell.openExternal(action.url);
        return { ok: true };
      }
      case 'open_fusion': {
        const message = await shell.openPath(FUSION_APP);
        return message === '' ? { ok: true } : { ok: false, error: 'open_failed', message };
      }
      case 'start_vm': {
        const vm = fusion.resolveVm(action.vmx);
        const call = await fusion.call(['start', vm.vmx, 'gui'], { timeoutMs: VM_POWER_TIMEOUT_MS });
        return { ok: true, elapsedMs: call.elapsedMs };
      }
      case 'create_snapshot': {
        const vm = fusion.resolveVm(action.vmx);
        const d = new Date();
        const two = (n: number) => String(n).padStart(2, '0');
        const name = `xware-${d.getFullYear()}${two(d.getMonth() + 1)}${two(d.getDate())}-${two(d.getHours())}${two(d.getMinutes())}${two(d.getSeconds())}`;
        journal({ tool: 'app:create_snapshot', vmx: vm.vmx, detail: { name }, outcome: 'sent' });
        const call = await fusion.call(['snapshot', vm.vmx, name], { timeoutMs: SNAPSHOT_TIMEOUT_MS });
        journal({ tool: 'app:create_snapshot', vmx: vm.vmx, detail: { name }, outcome: 'ok' });
        return { ok: true, message: name, elapsedMs: call.elapsedMs };
      }
      case 'set_credentials':
        // 입력 칸은 renderer 가 열고 `xware:save-credentials` 로 온다
        return { ok: false, error: 'needs_input' };
    }
  } catch (e) {
    return toResult(e);
  }
}
//#endregion

function registerIpc() {
  ipcMain.handle('xware:preflight', (_e, opts: { guestIp?: boolean }) => runPreflight({ fusion, guestIp: opts?.guestIp === true }));

  ipcMain.handle('xware:vm-detail', async (): Promise<VmDetail | null> => {
    let vm;
    try {
      vm = fusion.resolveVm(undefined);
    } catch {
      return null;
    }
    let snapshots: string[] | null = null;
    let snapshotsReason: string | undefined;
    try {
      snapshots = await fusion.snapshots(vm.vmx);
    } catch (e) {
      snapshotsReason = e instanceof VmrunError ? e.code : 'error';
    }
    return {
      vmx: vm.vmx,
      displayName: vm.displayName,
      guestOS: readVmxValue(vm.vmx, 'guestOS'),
      network: readVmxValue(vm.vmx, 'ethernet0.connectionType'),
      memoryMb: readVmxValue(vm.vmx, 'memsize'),
      cpus: readVmxValue(vm.vmx, 'numvcpus'),
      encrypted: isEncrypted(vm.vmx),
      snapshots,
      ...(snapshotsReason ? { snapshotsReason } : {}),
    };
  });

  ipcMain.handle('xware:registration', async (): Promise<RegistrationInfo> => {
    const mcp = mcpPath();
    const node = await findNode();
    return { mcpPath: mcp, nodePath: node, commands: mcp && node ? registrationCommands(node, mcp) : null, tools: [...TOOLS] };
  });

  ipcMain.handle('xware:act', (_e, action: RowAction) => act(action));

  ipcMain.handle('xware:save-credentials', async (_e, input: { which: 'guest'; user: string; pass: string } | { which: 'encryption'; pass: string }): Promise<ActionResult> => {
    const pairs: Array<['guest-user' | 'guest-pass' | 'encryption-pass', string]> = input.which === 'guest' ? [['guest-user', input.user], ['guest-pass', input.pass]] : [['encryption-pass', input.pass]];
    for (const [account, value] of pairs) {
      const r = await saveCredential(account, value);
      if (!r.saved) return { ok: false, error: r.reason ?? 'not_saved' };
    }
    return { ok: true };
  });

  ipcMain.handle('xware:copy', (_e, text: string) => clipboard.writeText(String(text)));
}

async function createWindow() {
  const win = new BrowserWindow({
    width: 480,
    height: 820,
    minWidth: 400,
    minHeight: 520,
    title: 'X Ware',
    show: !process.env.XWARE_SHOT,
    webPreferences: { preload: path.join(here, 'preload.cjs'), contextIsolation: true, nodeIntegration: false, sandbox: true },
  });
  // 창 안에서 다른 곳으로 가지 않는다
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.webContents.on('will-navigate', (e) => e.preventDefault());
  await win.loadFile(path.join(here, 'renderer/index.html'), process.env.XWARE_TAB ? { hash: process.env.XWARE_TAB } : undefined);

  //#region 개발용 — 그려진 화면을 파일로 떠서 본다 (XWARE_SHOT=<png 경로>)
  if (process.env.XWARE_SHOT) {
    const deadline = Date.now() + 60_000;
    while (Date.now() < deadline) {
      if (await win.webContents.executeJavaScript('document.body.dataset.ready === "1"')) break;
      await new Promise((r) => setTimeout(r, 200));
    }
    win.showInactive();
    await new Promise((r) => setTimeout(r, 400));
    fs.writeFileSync(process.env.XWARE_SHOT, (await win.webContents.capturePage()).toPNG());
    app.quit();
  }
  //#endregion
}

app.whenReady().then(() => {
  registerIpc();
  void createWindow();
});
app.on('window-all-closed', () => app.quit());

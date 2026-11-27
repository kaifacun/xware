import { execFileSync } from 'node:child_process';
import { describe, expect, it } from 'vitest';
import { registrationCommands, shellQuote } from '../src/shared/register';
import { classifyVmrun, parseInventory, parseRunning } from '../src/host/fusion';

describe('shellQuote', () => {
  // 인용이 맞는지는 글자 모양이 아니라 **진짜 셸이 한 낱말로 되읽는가**로 잰다
  const roundTrip = (s: string) => execFileSync('/bin/sh', ['-c', `printf '%s' ${shellQuote(s)}`], { encoding: 'utf8' });
  it.each(['/Applications/X Ware.app/Contents/Resources/mcp/xware-mcp.cjs', "/tmp/it's here/a b.cjs", '/tmp/$HOME/`id`/"q".cjs', '/plain/path.cjs', '/한글 경로/x.cjs'])('셸이 %s 를 그대로 되읽는다', (s) => {
    expect(roundTrip(s)).toBe(s);
  });

  it('등록 명령의 마지막 두 낱말이 node 와 서버 경로다 (빈칸이 있어도)', () => {
    const node = '/Applications/X Ware.app/Contents/Resources/node/node';
    const mcp = '/Applications/X Ware.app/Contents/Resources/mcp/xware-mcp.cjs';
    const cmd = registrationCommands(node, mcp).claudeCode;
    // `claude` 대신 인자를 줄마다 찍는 함수를 세워 셸이 가른 낱말을 읽는다
    const words = execFileSync('/bin/sh', ['-c', `claude() { for a in "$@"; do printf '%s\\n' "$a"; done; }; ${cmd}`], { encoding: 'utf8' }).trimEnd().split('\n');
    expect(words).toEqual(['mcp', 'add', 'xware', '-s', 'user', '--', node, mcp]);
  });
});

describe('vmrun 글 읽기', () => {
  it('보관함에서 VM 만 꺼낸다', () => {
    const text = 'vmlist1.config = "/V/Win 11.vmwarevm/Win 11.vmx"\nvmlist1.DisplayName = "Win 11"\nvmlist2.config = ""\nvmlist2.DisplayName = "Folder"\nindex.count = "0"\n';
    expect(parseInventory(text)).toEqual([{ vmx: '/V/Win 11.vmwarevm/Win 11.vmx', displayName: 'Win 11' }]);
  });
  it('도는 VM 목록', () => {
    expect(parseRunning('Total running VMs: 1\n/V/a b.vmx\n')).toEqual(['/V/a b.vmx']);
    expect(parseRunning('Total running VMs: 0\n')).toEqual([]);
  });
  it('실제로 본 오류 글만 이름을 얻고 나머지는 vmrun_failed 다', () => {
    expect(classifyVmrun('Error: The virtual machine is not powered on: /V/a.vmx')).toBe('vm_not_running');
    expect(classifyVmrun('Error: VMware Tools are not running in the guest')).toBe('tools_not_running');
    expect(classifyVmrun('Error: Cannot open VM: /nope/x.vmx, The virtual machine cannot be found')).toBe('vm_not_found');
    expect(classifyVmrun('Error: something about a password we never saw')).toBe('vmrun_failed');
  });
});

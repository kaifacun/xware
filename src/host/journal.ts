import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

// 되돌릴 수 없는 일은 **보내기 전에** 적는다. 막지 않고 기록한다 —
// 결과가 불명인 채 끝난 일을 누가 되풀이했는지 뒤에서 읽을 수 있게.
// 인자에는 비밀이 없다(자격증명은 이 층에 오지 않는다). 이름·경로만 적는다.

export const XWARE_DIR = path.join(os.homedir(), 'Library/Application Support/xware');
const JOURNAL = path.join(XWARE_DIR, 'journal.ndjson');

export type JournalOutcome = 'sent' | 'ok' | 'failed' | 'unknown';

export function journal(entry: { tool: string; vmx: string; detail?: Record<string, string>; outcome: JournalOutcome; error?: string }): void {
  try {
    fs.mkdirSync(XWARE_DIR, { recursive: true, mode: 0o700 });
    fs.appendFileSync(JOURNAL, JSON.stringify({ at: new Date().toISOString(), pid: process.pid, ...entry }) + '\n', { mode: 0o600 });
  } catch {
    // 기록을 못 남겼다고 일을 막지는 않는다
  }
}

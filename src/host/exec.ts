import { execFile } from 'node:child_process';

// 호스트 명령 하나를 돌리고 걸린 시간을 함께 돌려준다 (셸을 거치지 않는다 — 인자는 배열 그대로)

export interface ExecResult {
  code: number | null;
  stdout: string;
  stderr: string;
  elapsedMs: number;
  /** 우리 시한에 걸려 죽였다. `code` 가 0 이 아닌 것과 다른 까닭이라 따로 든다 */
  timedOut: boolean;
  /** 실행 파일이 없거나 띄우지 못했다 (ENOENT 등) */
  spawnError?: string;
}

export function run(file: string, args: string[], timeoutMs: number): Promise<ExecResult> {
  const started = Date.now();
  return new Promise((resolve) => {
    execFile(file, args, { timeout: timeoutMs, maxBuffer: 16 * 1024 * 1024, encoding: 'utf8' }, (error, stdout, stderr) => {
      const elapsedMs = Date.now() - started;
      if (!error) return resolve({ code: 0, stdout, stderr, elapsedMs, timedOut: false });
      const e = error as NodeJS.ErrnoException & { killed?: boolean; code?: number | string };
      if (typeof e.code === 'string') return resolve({ code: null, stdout, stderr, elapsedMs, timedOut: false, spawnError: e.code });
      resolve({ code: typeof e.code === 'number' ? e.code : null, stdout, stderr, elapsedMs, timedOut: e.killed === true });
    });
  });
}

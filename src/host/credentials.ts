import fs from 'node:fs';
import { run } from './exec';

// VM 자격증명을 읽는다. 값은 호출 안에서만 쓰이고 결과·기록·오류 글에 실리지 않는다.
//
// 읽는 순서 (앞이 이긴다):
//   1. 환경 변수 XWARE_VM_USER · XWARE_VM_PASS · XWARE_VM_ENCRYPTION_PASS
//   2. XWARE_ENV_FILE 이 가리키는 dotenv 파일의 VM_USER · VM_PASS · VM_ENCRYPTION_PASS (개발 리그용)
//   3. macOS 키체인 — 서비스 `xware`, 계정 `guest-user` · `guest-pass` · `encryption-pass`
//
// ⚠️ vmrun 은 비밀번호를 **명령줄 인자**로만 받는다. 호출이 도는 동안 같은 컴퓨터의
//    `ps` 에 보인다 — vmrun 의 성질이라 우리가 가릴 길이 없다.

export interface VmCredentials {
  guestUser?: string;
  guestPass?: string;
  encryptionPass?: string;
  /** 어디서 읽었는가 — 값이 아니라 출처 이름만 */
  source: { guest: CredentialSource; encryption: CredentialSource };
}
export type CredentialSource = 'env' | 'env_file' | 'keychain' | 'none';

export const KEYCHAIN_SERVICE = 'xware';

function parseDotenv(text: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const eq = line.indexOf('=');
    if (eq <= 0) continue;
    let value = line.slice(eq + 1).trim();
    if ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'"))) value = value.slice(1, -1);
    out[line.slice(0, eq).trim()] = value;
  }
  return out;
}

async function keychain(account: string): Promise<string | undefined> {
  const r = await run('/usr/bin/security', ['find-generic-password', '-s', KEYCHAIN_SERVICE, '-a', account, '-w'], 5000);
  if (r.code !== 0) return undefined;
  const value = r.stdout.replace(/\n$/, '');
  return value === '' ? undefined : value;
}

export async function readCredentials(env: NodeJS.ProcessEnv = process.env): Promise<VmCredentials> {
  let file: Record<string, string> = {};
  if (env.XWARE_ENV_FILE) {
    try {
      file = parseDotenv(fs.readFileSync(env.XWARE_ENV_FILE, 'utf8'));
    } catch {
      // 파일이 없으면 다음 출처로 간다
    }
  }
  const pick = async (envName: string, fileName: string, account: string): Promise<[string | undefined, CredentialSource]> => {
    if (env[envName]) return [env[envName], 'env'];
    if (file[fileName]) return [file[fileName], 'env_file'];
    const k = await keychain(account);
    return k === undefined ? [undefined, 'none'] : [k, 'keychain'];
  };
  const [guestUser, userSource] = await pick('XWARE_VM_USER', 'VM_USER', 'guest-user');
  const [guestPass, passSource] = await pick('XWARE_VM_PASS', 'VM_PASS', 'guest-pass');
  const [encryptionPass, encSource] = await pick('XWARE_VM_ENCRYPTION_PASS', 'VM_ENCRYPTION_PASS', 'encryption-pass');
  const guestComplete = guestUser !== undefined && guestPass !== undefined;
  return {
    guestUser,
    guestPass,
    encryptionPass,
    source: { guest: guestComplete ? (userSource === passSource ? userSource : passSource) : 'none', encryption: encSource },
  };
}

/** 오류 글·기록에 비밀이 실려 나가지 않게 지운다 (vmrun 이 인자를 되읊는 경우를 막는다) */
export function scrub(text: string, creds: VmCredentials): string {
  let out = text;
  for (const secret of [creds.guestPass, creds.encryptionPass]) {
    if (secret && secret.length >= 3) out = out.split(secret).join('<redacted>');
  }
  return out;
}

//#region 키체인에 넣기 — 앱의 입력 칸이 부른다
export type CredentialAccount = 'guest-user' | 'guest-pass' | 'encryption-pass';

/**
 * 키체인에 하나를 넣는다(있으면 바꾼다).
 * ⚠️ `security` 가 값을 명령줄 인자로 받으므로 넣는 순간에는 `ps` 에 보인다 — vmrun 과 같은 성질이다.
 */
export async function saveCredential(account: CredentialAccount, value: string): Promise<{ saved: boolean; reason?: string }> {
  if (value === '') return { saved: false, reason: 'empty' };
  const r = await run('/usr/bin/security', ['add-generic-password', '-U', '-s', KEYCHAIN_SERVICE, '-a', account, '-w', value], 10_000);
  return r.code === 0 ? { saved: true } : { saved: false, reason: `security_exit_${r.code}` };
}
//#endregion

//! VM 자격증명. 값은 호출 안에서만 쓰이고 결과·기록·오류 글에 실리지 않는다.
//!
//! 읽는 순서(앞이 이긴다): 환경 변수 `XWARE_VM_USER`·`XWARE_VM_PASS`·`XWARE_VM_ENCRYPTION_PASS`
//! → `XWARE_ENV_FILE` 이 가리키는 dotenv 의 `VM_USER`·`VM_PASS`·`VM_ENCRYPTION_PASS`
//! → macOS 키체인(서비스 `xware`, 계정 `guest-user`·`guest-pass`·`encryption-pass`).
//!
//! ⚠️ vmrun 은 비밀번호를 **명령줄 인자**로만 받는다 — 호출이 도는 동안 같은 컴퓨터의 `ps` 에 보인다.
//! ⚠️ 지금은 VM 을 가리지 않고 한 벌이다. VM 이 여럿이 되면 계정 이름에 VM 열쇠를 붙여 가른다(아직 안 했다).
use std::collections::HashMap;
use std::process::Command;

#[derive(Default, Clone)]
pub struct Creds {
    pub guest_user: Option<String>,
    pub guest_pass: Option<String>,
    pub encryption_pass: Option<String>,
    /// 값이 아니라 출처 이름만: env · env_file · keychain · none
    pub guest_source: &'static str,
    pub encryption_source: &'static str,
}

fn dotenv(path: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim();
                let v = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')).or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\''))).unwrap_or(v);
                out.insert(k.trim().to_string(), v.to_string());
            }
        }
    }
    out
}

fn keychain(account: &str) -> Option<String> {
    let out = Command::new("/usr/bin/security").args(["find-generic-password", "-s", "xware", "-a", account, "-w"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let v = String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string();
    (!v.is_empty()).then_some(v)
}

pub fn read() -> Creds {
    let file = std::env::var("XWARE_ENV_FILE").map(|p| dotenv(&p)).unwrap_or_default();
    let pick = |env: &str, key: &str, account: &str| -> (Option<String>, &'static str) {
        if let Ok(v) = std::env::var(env) {
            if !v.is_empty() {
                return (Some(v), "env");
            }
        }
        if let Some(v) = file.get(key).filter(|v| !v.is_empty()) {
            return (Some(v.clone()), "env_file");
        }
        match keychain(account) {
            Some(v) => (Some(v), "keychain"),
            None => (None, "none"),
        }
    };
    let (guest_user, _) = pick("XWARE_VM_USER", "VM_USER", "guest-user");
    let (guest_pass, pass_source) = pick("XWARE_VM_PASS", "VM_PASS", "guest-pass");
    let (encryption_pass, encryption_source) = pick("XWARE_VM_ENCRYPTION_PASS", "VM_ENCRYPTION_PASS", "encryption-pass");
    let guest_source = if guest_user.is_some() && guest_pass.is_some() { pass_source } else { "none" };
    Creds { guest_user, guest_pass, encryption_pass, guest_source, encryption_source }
}

/// 오류 글에 비밀이 실려 나가지 않게 지운다
pub fn scrub(text: &str, c: &Creds) -> String {
    let mut out = text.to_string();
    for s in [&c.guest_pass, &c.encryption_pass].into_iter().flatten() {
        if s.len() >= 3 {
            out = out.replace(s.as_str(), "<redacted>");
        }
    }
    out
}

/// 키체인에 적는다(상태 앱의 「저장」). `account` 는 `guest-user`·`guest-pass`·`encryption-pass` 중 하나.
/// ⚠️ `security` 가 값을 명령줄 인자로 받는다 — 도는 짧은 동안 같은 컴퓨터의 `ps` 에 보인다
pub fn save(account: &str, value: &str) -> Result<(), String> {
    if !matches!(account, "guest-user" | "guest-pass" | "encryption-pass") {
        return Err(format!("unknown credential {account:?}"));
    }
    let out = Command::new("/usr/bin/security").args(["add-generic-password", "-U", "-s", "xware", "-a", account, "-w", value]).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

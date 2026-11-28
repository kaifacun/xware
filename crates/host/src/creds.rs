//! VM 자격증명. 값은 호출 안에서만 쓰이고 결과·기록·오류 글에 실리지 않는다.
//!
//! 읽는 순서(앞이 이긴다): 환경 변수 `XWARE_VM_USER`·`XWARE_VM_PASS`·`XWARE_VM_ENCRYPTION_PASS`
//! → `XWARE_ENV_FILE` 이 가리키는 dotenv 의 `VM_USER`·`VM_PASS`·`VM_ENCRYPTION_PASS`
//! → macOS 키체인(서비스 `xware`). 키체인은 **VM 마다 따로** 둔다: 계정 `guest-user@<VM 키>`·`guest-pass@<VM 키>`·`guest-pin@<VM 키>`·
//! `encryption-pass@<VM 키>`(VM 키 = `store::vm_key(vmx)`). 그 VM 의 것이 없으면 `@` 없는 공통 계정(VM 이 하나뿐이던 때 저장한 것)을 읽는다.
//! 환경 변수와 dotenv 는 VM 을 가리지 않는 한 벌이다(개발·시험용).
//!
//! Windows PIN(`XWARE_VM_PIN` · `VM_PIN` · `guest-pin`)은 로그인 화면에서 **치는 데만** 쓴다. vmrun 은 PIN 을 받지 않는다 —
//! Microsoft 계정처럼 PIN 으로만 들어가는 게스트는 비밀번호 없이 PIN 만 두어도 된다.
//!
//! ⚠️ vmrun 은 비밀번호를 **명령줄 인자**로만 받는다 — 호출이 도는 동안 같은 컴퓨터의 `ps` 에 보인다.
use std::collections::HashMap;
use std::process::Command;

#[derive(Default, Clone)]
pub struct Creds {
    pub guest_user: Option<String>,
    pub guest_pass: Option<String>,
    /// 로그인 화면에서 비밀번호 대신 치는 Windows PIN
    pub guest_pin: Option<String>,
    pub encryption_pass: Option<String>,
    /// 값이 아니라 출처 이름만: env · env_file · keychain(이 VM 의 것) · keychain_shared(공통 계정) · none
    pub guest_source: &'static str,
    pub encryption_source: &'static str,
    pub pin_source: &'static str,
}

impl Creds {
    /// vmrun 의 게스트 작업에 넘길 계정이 있는가(사용자 이름과 비밀번호 둘 다)
    pub fn has_account(&self) -> bool {
        self.guest_user.is_some() && self.guest_pass.is_some()
    }
    /// 로그인 화면에서 칠 것: PIN 이 있으면 PIN(Windows 는 PIN 칸을 먼저 보인다), 없으면 비밀번호
    pub fn sign_in_secret(&self) -> Option<(&str, bool)> {
        self.guest_pin.as_deref().map(|p| (p, true)).or(self.guest_pass.as_deref().map(|p| (p, false)))
    }
    /// 계정 값의 지문 — 「이 값은 거절당했다」를 값 없이 적어 두는 데 쓴다. salt 는 VM 마다 다른 비밀(에이전트 토큰 자리의 것과 무관한 임의 값)
    pub fn account_fingerprint(&self, salt: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(salt.as_bytes());
        h.update([0]);
        h.update(self.guest_user.as_deref().unwrap_or("").as_bytes());
        h.update([0]);
        h.update(self.guest_pass.as_deref().unwrap_or("").as_bytes());
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }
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

/// `vmx` 의 자격 증명을 읽는다. `None` 이면 공통 계정만 본다(어느 VM 인지 모르는 자리)
pub fn read(vmx: Option<&str>) -> Creds {
    // 잠깐(2초) 기억해 둔다: 키체인은 값 하나를 읽을 때마다 `security` 를 한 번 띄우는데, 호스트 키보드로 글을 칠 때는
    //   토막마다 이 함수가 불려 그 시간이 타자 시간의 절반을 넘었다(실측). 값은 프로세스 안에만 있고 2초 뒤 버린다
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Option<String>, Creds)>> = std::sync::Mutex::new(None);
    {
        let guard = CACHE.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((at, key, c)) = guard.as_ref() {
            if at.elapsed() < std::time::Duration::from_secs(2) && key.as_deref() == vmx {
                return c.clone();
            }
        }
    }
    let c = read_now(vmx);
    *CACHE.lock().unwrap_or_else(|p| p.into_inner()) = Some((std::time::Instant::now(), vmx.map(|s| s.to_string()), c.clone()));
    c
}

fn read_now(vmx: Option<&str>) -> Creds {
    let vm_key: Option<String> = vmx.map(crate::store::vm_key);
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
        if let Some(v) = vm_key.as_deref().and_then(|k| keychain(&format!("{account}@{k}"))) {
            return (Some(v), "keychain");
        }
        match keychain(account) {
            Some(v) => (Some(v), "keychain_shared"),
            None => (None, "none"),
        }
    };
    let (guest_user, _) = pick("XWARE_VM_USER", "VM_USER", "guest-user");
    let (guest_pass, pass_source) = pick("XWARE_VM_PASS", "VM_PASS", "guest-pass");
    let (encryption_pass, encryption_source) = pick("XWARE_VM_ENCRYPTION_PASS", "VM_ENCRYPTION_PASS", "encryption-pass");
    let (guest_pin, pin_source) = pick("XWARE_VM_PIN", "VM_PIN", "guest-pin");
    let guest_source = if guest_user.is_some() && guest_pass.is_some() { pass_source } else { "none" };
    Creds { guest_user, guest_pass, guest_pin, encryption_pass, guest_source, encryption_source, pin_source }
}

/// 오류 글에 비밀이 실려 나가지 않게 지운다
pub fn scrub(text: &str, c: &Creds) -> String {
    let mut out = text.to_string();
    // PIN 은 짧은 숫자라 지우면 다른 숫자(걸린 시간 등)가 함께 깨진다 — 6자 이상일 때만 지운다. vmrun 에는 PIN 을 넘기지 않는다
    for s in [&c.guest_pass, &c.encryption_pass].into_iter().flatten().chain(c.guest_pin.iter().filter(|p| p.len() >= 6)) {
        if s.len() >= 3 {
            out = out.replace(s.as_str(), "<redacted>");
        }
    }
    out
}

/// 키체인에 적는다(상태 앱의 「저장」). `account` 는 `guest-user`·`guest-pass`·`guest-pin`·`encryption-pass` 중 하나.
/// `vmx` 가 있으면 그 VM 의 것으로(`<account>@<VM 키>`), 없으면 공통 계정으로 적는다.
/// ⚠️ `security` 가 값을 명령줄 인자로 받는다 — 도는 짧은 동안 같은 컴퓨터의 `ps` 에 보인다
pub fn save(vmx: Option<&str>, account: &str, value: &str) -> Result<(), String> {
    if !matches!(account, "guest-user" | "guest-pass" | "guest-pin" | "encryption-pass") {
        return Err(format!("unknown credential {account:?}"));
    }
    let account = match vmx {
        Some(v) => format!("{account}@{}", crate::store::vm_key(v)),
        None => account.to_string(),
    };
    let out = Command::new("/usr/bin/security").args(["add-generic-password", "-U", "-s", "xware", "-a", &account, "-w", value]).output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

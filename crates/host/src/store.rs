//! 맥 쪽에 두는 것들의 자리: `~/Library/Application Support/xware/`
//!
//! ★ VM 마다 제 폴더를 갖는다(`vms/<vmx 경로의 해시>/`). VM 이 여럿이어도 게스트 에이전트 토큰·주소가 섞이지 않는다.
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn root() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join("Library/Application Support/xware")
}

/// FNV-1a 64 — 경로를 폴더 이름으로 접는다(암호용이 아니다)
pub fn vm_key(vmx: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in vmx.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn vm_dir(vmx: &str) -> PathBuf {
    let dir = root().join("vms").join(vm_key(vmx));
    let _ = std::fs::create_dir_all(&dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(root(), std::fs::Permissions::from_mode(0o700));
    }
    // 사람이 폴더를 보고 어느 VM 인지 알 수 있게
    let _ = std::fs::write(dir.join("vmx-path.txt"), vmx);
    dir
}

pub fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).write(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)?.write_all(text.as_bytes())
}

/// 되돌릴 수 없는 일은 **보내기 전에** 적는다. 막지 않고 기록한다
pub fn journal(tool: &str, vmx: &str, detail: &str, outcome: &str) {
    let _ = std::fs::create_dir_all(root());
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let line = serde_json::json!({ "at": secs, "pid": std::process::id(), "tool": tool, "vmx": vmx, "detail": detail, "outcome": outcome });
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(root().join("journal.ndjson")) {
        let _ = writeln!(f, "{line}");
    }
}

//! OTA 업데이트 — Side X 와 같은 방식이다: 공개 저장소의 **서명된 피드**를 읽어 새 판본을 알리고,
//! 사용자가 누르면 내려받아 앱 번들을 통째로 바꾼 뒤 다시 시작한다. 앱은 어떤 비밀도 지니지 않는다.
//!
//! 신뢰 관문(순서대로, 하나라도 실패하면 중단하고 받은 것을 지운다):
//!   1. 피드와 zip 주소는 https. 피드는 64KB, zip 은 512MB 를 넘지 않는다
//!   2. 피드의 ed25519 서명이 소스에 박힌 공개키로 검증된다 — **내려받기 전에**
//!   3. 명세의 판본이 지금보다 높다(되돌리기 거절), platform/arch 가 맞다
//!   4. 내려받은 zip 의 sha256 과 크기가 명세와 같다 — **풀기 전에**
//!   5. 푼 번들이 `codesign --verify --deep --strict` 를 통과하고, 번들 ID 와 판본이 명세와 같다
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{store, Fail, Res};

/// 배포 서명의 공개키(ed25519, base64). 짝이 되는 개인키는 배포 컴퓨터의 파일에만 있다
pub const RELEASE_PUBLIC_KEY_B64: &str = "ldi8S0ku+l6rrPagd13xBGlzElCLvOAkCe0oEd395zs=";
pub const BUNDLE_ID: &str = "dev.xware.app";
const MAX_FEED: u64 = 64 * 1024;
const MAX_ZIP: u64 = 512 * 1024 * 1024;

fn fail(code: &str, message: impl Into<String>) -> Fail {
    Fail::new(code, message)
}

//#region 주소
/// 피드가 놓인 공개 주소의 뿌리. 빌드할 때 `XWARE_UPDATE_FEED_BASE` 로 박는다(없으면 업데이트 기능이 꺼진다).
/// 시험: `XWARE_TEST_UPDATE_FEED_BASE` 가 **이 컴퓨터(loopback)** 를 가리킬 때만 그것을 쓴다 — 서명 검증은 그대로 거친다
pub fn feed_base() -> Option<String> {
    if let Ok(test) = std::env::var("XWARE_TEST_UPDATE_FEED_BASE") {
        if is_loopback(&test) {
            return Some(test.trim_end_matches('/').to_string());
        }
    }
    option_env!("XWARE_UPDATE_FEED_BASE").filter(|s| !s.is_empty()).map(|s| s.trim_end_matches('/').to_string())
}

fn is_loopback(url: &str) -> bool {
    ["http://127.0.0.1:", "http://localhost:", "http://[::1]:"].iter().any(|p| url.starts_with(p))
}

/// https 만 받는다. loopback http 는 시험 주소를 쓰는 중일 때만
fn allowed(url: &str) -> bool {
    url.starts_with("https://") || (is_loopback(url) && std::env::var("XWARE_TEST_UPDATE_FEED_BASE").map(|t| is_loopback(&t)).unwrap_or(false))
}

fn http() -> ureq::Agent {
    // https → http 로 끌려가지 않게: 방향 전환을 따라가지 않는다(공개 저장소의 객체 주소는 전환하지 않는다)
    ureq::AgentBuilder::new().redirects(0).timeout_connect(std::time::Duration::from_secs(10)).timeout(std::time::Duration::from_secs(600)).build()
}
//#endregion

//#region 명세
#[derive(Debug, Clone)]
pub struct Manifest {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub notes: String,
}

/// "x.y.z" → 자리별 숫자. 각 자리 0~9999
pub fn parse_version(v: &str) -> Option<[u32; 3]> {
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let mut out = [0u32; 3];
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() || p.len() > 4 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out[i] = p.parse().ok()?;
    }
    Some(out)
}

/// 피드 본문을 검증해 명세를 꺼낸다. **서명이 맞지 않으면 아무것도 믿지 않는다**
pub fn verify_feed(body: &[u8], public_key_b64: &str) -> Res<Manifest> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let feed: Value = serde_json::from_slice(body).map_err(|_| fail("bad_feed", "The update feed is not valid JSON."))?;
    let payload = feed["payload"].as_str().and_then(|p| b64.decode(p).ok()).ok_or_else(|| fail("bad_feed", "The update feed has no payload."))?;
    let signature = feed["signature"].as_str().and_then(|s| b64.decode(s).ok()).ok_or_else(|| fail("bad_feed", "The update feed has no signature."))?;
    let key_bytes: [u8; 32] = b64.decode(public_key_b64).ok().and_then(|k| k.try_into().ok()).ok_or_else(|| fail("bad_feed", "The built-in release key is malformed."))?;
    let key = VerifyingKey::from_bytes(&key_bytes).map_err(|_| fail("bad_feed", "The built-in release key is malformed."))?;
    let signature = Signature::from_slice(&signature).map_err(|_| fail("bad_signature", "The update feed's signature has the wrong length."))?;
    key.verify(&payload, &signature).map_err(|_| fail("bad_signature", "The update feed is not signed by the X Ware release key. Nothing was downloaded."))?;

    let m: Value = serde_json::from_slice(&payload).map_err(|_| fail("bad_feed", "The signed manifest is not valid JSON."))?;
    let text = |k: &str| m[k].as_str().map(|s| s.to_string()).ok_or_else(|| fail("bad_feed", format!("The signed manifest has no {k}.")));
    let version = text("version")?;
    parse_version(&version).ok_or_else(|| fail("bad_feed", "The signed manifest's version is not x.y.z."))?;
    let sha256 = text("sha256")?;
    if sha256.len() != 64 || !sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(fail("bad_feed", "The signed manifest's sha256 is malformed."));
    }
    let size = m["size"].as_u64().filter(|s| *s > 0 && *s <= MAX_ZIP).ok_or_else(|| fail("bad_feed", "The signed manifest's size is missing or out of range."))?;
    if m["platform"] != "darwin" || m["arch"] != "arm64" {
        return Err(fail("wrong_platform", "That update is not for this kind of Mac (Apple silicon)."));
    }
    let url = text("url")?;
    if !allowed(&url) {
        return Err(fail("insecure_url", "The update's download address is not https."));
    }
    Ok(Manifest { version, url, sha256, size, notes: m["notes"].as_str().unwrap_or("").to_string() })
}

fn fetch_feed() -> Res<Manifest> {
    let base = feed_base().ok_or_else(|| fail("updates_not_configured", "This build has no update address."))?;
    if !allowed(&base) {
        return Err(fail("insecure_url", "The update feed address is not https."));
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let response = http().get(&format!("{base}/feed/darwin-arm64.json?t={secs}")).call().map_err(|e| fail("feed_unreachable", format!("The update feed could not be read: {e}")))?;
    let mut body = Vec::new();
    response.into_reader().take(MAX_FEED + 1).read_to_end(&mut body).map_err(|e| fail("feed_unreachable", e.to_string()))?;
    if body.len() as u64 > MAX_FEED {
        return Err(fail("bad_feed", "The update feed is larger than 64 KB."));
    }
    verify_feed(&body, RELEASE_PUBLIC_KEY_B64)
}
//#endregion

//#region 앱 번들의 자리
/// 지금 실행 파일이 든 `.app`. 번들 밖에서 돌면(개발 빌드) None
pub fn bundle_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    let bundle = exe.parent()?.parent()?.parent()?;
    (bundle.extension().map(|e| e == "app").unwrap_or(false) && bundle.join("Contents/Info.plist").exists()).then(|| bundle.to_path_buf())
}

fn plist_value(bundle: &Path, key: &str) -> Option<String> {
    let out = Command::new("/usr/libexec/PlistBuddy").args(["-c", &format!("Print :{key}")]).arg(bundle.join("Contents/Info.plist")).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// 설치를 막는 사정이 있으면 그 이름과 글
pub fn blocked(bundle: Option<&Path>) -> Option<(&'static str, String)> {
    let Some(bundle) = bundle else {
        return Some(("not_packaged", "This copy is not running from an app bundle, so it cannot update itself.".into()));
    };
    if bundle.to_string_lossy().contains("/AppTranslocation/") {
        return Some(("translocated", "macOS is running this app from a temporary read-only location. Move X Ware.app to the Applications folder, open it from there, and try again.".into()));
    }
    let parent = bundle.parent().unwrap_or(Path::new("/"));
    let probe = parent.join(format!(".xware-write-test-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            None
        }
        Err(_) => Some(("not_writable", format!("X Ware cannot write to {}. Move the app to a folder you can write to (Applications), or update by downloading the new version.", parent.display()))),
    }
}
//#endregion

//#region 확인 · 내려받기 · 바꾸기
/// 새 판본이 있는가. 화면이 그대로 보일 수 있는 모양으로 낸다
pub fn check(current: &str) -> Value {
    let bundle = bundle_path();
    let mut out = json!({ "current": current, "configured": feed_base().is_some() });
    if feed_base().is_none() {
        return out;
    }
    match fetch_feed() {
        Ok(m) => {
            let newer = parse_version(&m.version) > parse_version(current);
            out["latest"] = m.version.clone().into();
            out["available"] = newer.into();
            out["notes"] = m.notes.into();
            out["size"] = m.size.into();
            if newer {
                if let Some((code, message)) = blocked(bundle.as_deref()) {
                    out["blocked"] = json!({ "code": code, "message": message });
                }
            }
        }
        Err(e) => out["error"] = json!({ "code": e.code, "message": e.message }),
    }
    out
}

fn backup_of(bundle: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", bundle.display()))
}

/// 지난 업데이트가 남긴 옛 번들을 치운다. **우리 앱의 번들일 때만** 지운다
pub fn cleanup_backup() {
    let Some(bundle) = bundle_path() else { return };
    let bak = backup_of(&bundle);
    if bak.is_dir() && plist_value(&bak, "CFBundleIdentifier").as_deref() == Some(BUNDLE_ID) {
        let _ = std::fs::remove_dir_all(&bak);
    }
}

/// 새 판본을 내려받아 검증하고, 이 프로세스가 끝나면 번들을 바꾸고 다시 여는 도우미를 띄운다.
/// 성공하면 부른 쪽이 **곧바로 종료해야** 한다(도우미가 종료를 기다린다)
pub fn install(current: &str) -> Res<Value> {
    let bundle = bundle_path();
    if let Some((code, message)) = blocked(bundle.as_deref()) {
        return Err(fail(code, message));
    }
    let bundle = bundle.unwrap();
    let m = fetch_feed()?;
    if parse_version(&m.version) <= parse_version(current) {
        return Err(fail("not_newer", format!("The published version {} is not newer than this one ({current}).", m.version)));
    }
    let name = bundle.file_name().unwrap().to_string_lossy().to_string();
    let parent = bundle.parent().unwrap().to_path_buf();
    // 같은 볼륨에서 한 번에 바꾸려 부모 폴더 안에 푼다
    let stage = parent.join(format!(".{}.{}.tmp", name.trim_end_matches(".app"), m.version));
    let _ = std::fs::remove_dir_all(&stage);
    std::fs::create_dir_all(&stage).map_err(|e| fail("not_writable", e.to_string()))?;
    let result = (|| -> Res<PathBuf> {
        //#region 내려받기 — 크기와 sha256 을 **풀기 전에** 본다
        let zip = stage.join("update.zip");
        let response = http().get(&m.url).call().map_err(|e| fail("download_failed", format!("The update could not be downloaded: {e}")))?;
        let mut reader = response.into_reader().take(m.size + 1);
        let mut file = std::fs::File::create(&zip).map_err(|e| fail("not_writable", e.to_string()))?;
        let (mut hasher, mut got, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 16]);
        loop {
            let n = reader.read(&mut buf).map_err(|e| fail("download_failed", e.to_string()))?;
            if n == 0 {
                break;
            }
            got += n as u64;
            if got > m.size {
                return Err(fail("size_mismatch", "The download is larger than the signed manifest says. It was discarded."));
            }
            hasher.update(&buf[..n]);
            std::io::Write::write_all(&mut file, &buf[..n]).map_err(|e| fail("not_writable", e.to_string()))?;
        }
        drop(file);
        let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != m.size || !digest.eq_ignore_ascii_case(&m.sha256) {
            return Err(fail("hash_mismatch", "The downloaded file does not match the signed manifest. It was discarded."));
        }
        //#endregion
        //#region 풀기와 번들 검사
        let unzip = Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(&zip).arg(&stage).output().map_err(|e| fail("unpack_failed", e.to_string()))?;
        if !unzip.status.success() {
            return Err(fail("unpack_failed", String::from_utf8_lossy(&unzip.stderr).trim().to_string()));
        }
        let _ = std::fs::remove_file(&zip);
        let staged = stage.join(&name);
        if !staged.join("Contents/Info.plist").exists() {
            return Err(fail("unpack_failed", format!("The update does not contain {name}.")));
        }
        let sign = Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&staged).output().map_err(|e| fail("bad_code_signature", e.to_string()))?;
        if !sign.status.success() {
            return Err(fail("bad_code_signature", format!("The downloaded app's code signature does not verify: {}", String::from_utf8_lossy(&sign.stderr).trim())));
        }
        if plist_value(&staged, "CFBundleIdentifier").as_deref() != Some(BUNDLE_ID) || plist_value(&staged, "CFBundleShortVersionString").as_deref() != Some(m.version.as_str()) {
            return Err(fail("wrong_bundle", "The downloaded app is not the X Ware version the manifest names."));
        }
        Ok(staged)
        //#endregion
    })();
    let staged = match result {
        Ok(s) => s,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(e);
        }
    };
    //#region 바꾸기 — 이 프로세스가 끝난 뒤 도우미가 한다. 옛 번들은 새 앱이 뜬 뒤에 새 앱이 지운다
    let bak = backup_of(&bundle);
    if bak.exists() {
        if plist_value(&bak, "CFBundleIdentifier").as_deref() == Some(BUNDLE_ID) {
            let _ = std::fs::remove_dir_all(&bak);
        }
        if bak.exists() {
            let _ = std::fs::remove_dir_all(&stage);
            return Err(fail("backup_in_the_way", format!("{} exists and is not an X Ware backup, so the update did not touch it. Move it away and try again.", bak.display())));
        }
    }
    let q = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
    let script = format!(
        "#!/bin/sh\nwhile kill -0 {pid} 2>/dev/null; do sleep 0.2; done\nmv {bundle} {bak} || exit 1\nif ! mv {staged} {bundle}; then mv {bak} {bundle}; exit 1; fi\nrmdir {stage} 2>/dev/null\nopen {bundle}\n",
        pid = std::process::id(), bundle = q(&bundle), bak = q(&bak), staged = q(&staged), stage = q(&stage)
    );
    let helper = store::root().join("update-helper.sh");
    store::write_private(&helper, &script).map_err(|e| fail("not_writable", e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::process::CommandExt;
        let _ = std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700));
        Command::new("/bin/sh").arg(&helper).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).process_group(0).spawn().map_err(|e| fail("install_failed", e.to_string()))?;
    }
    //#endregion
    Ok(json!({ "installing": m.version, "restarting": true }))
}
//#endregion

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
        assert!(parse_version("1.0.0") > parse_version("0.99.99"));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.x"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
    }

    #[test]
    fn a_feed_that_is_not_signed_by_our_key_is_refused() {
        let b64 = base64::engine::general_purpose::STANDARD;
        let payload = br#"{"version":"9.9.9","url":"https://example.com/a.zip","sha256":"00","size":1,"platform":"darwin","arch":"arm64"}"#;
        let feed = serde_json::json!({ "payload": b64.encode(payload), "signature": b64.encode([7u8; 64]) }).to_string();
        assert_eq!(verify_feed(feed.as_bytes(), RELEASE_PUBLIC_KEY_B64).unwrap_err().code, "bad_signature");
        assert_eq!(verify_feed(b"not json", RELEASE_PUBLIC_KEY_B64).unwrap_err().code, "bad_feed");
    }
}

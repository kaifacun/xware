//! VMware Fusion 과 vmrun — **생사(켜기·끄기·스냅샷·되돌리기)와 에이전트 설치에만** 쓴다.
//! 손짓은 이 길로 가지 않는다: 실측(2026-11-27) `runProgramInGuest` 17초, `getGuestIPAddress` 17초,
//! `captureScreen` 첫 호출 7.5초·그 뒤 0.9초, `listSnapshots` 0.2초.
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::{creds, Fail, Res};

pub const FUSION_APP: &str = "/Applications/VMware Fusion.app";
pub const VMRUN: &str = "/Applications/VMware Fusion.app/Contents/Public/vmrun";

//#region 설치와 VM 목록
#[derive(Debug, Clone)]
pub struct Vm {
    pub vmx: String,
    pub display_name: String,
    /// vmx 파일이 지금 그 자리에 있는가 (외장 디스크가 빠지면 false)
    pub present: bool,
}

pub fn fusion_version() -> Option<String> {
    let out = Command::new("/usr/libexec/PlistBuddy").args(["-c", "Print :CFBundleShortVersionString", &format!("{FUSION_APP}/Contents/Info.plist")]).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|v| !v.is_empty())
}

pub fn vmrun_version() -> Option<String> {
    // 인자 없이 부르면 사용법과 함께 판본을 찍는다 — 종료 코드는 보지 않는다
    let out = Command::new(VMRUN).output().ok()?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    text.lines().find_map(|l| l.trim().strip_prefix("vmrun version ").map(|v| v.trim().to_string()))
}

pub fn parse_inventory(text: &str) -> Vec<(String, String)> {
    let mut items: Vec<(String, Option<String>, Option<String>)> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else { continue };
        let Some((item, field)) = key.trim().split_once('.') else { continue };
        if !item.starts_with("vmlist") {
            continue;
        }
        let value = value.trim().trim_matches('"').to_string();
        let slot = match items.iter().position(|i| i.0 == item) {
            Some(i) => i,
            None => {
                items.push((item.to_string(), None, None));
                items.len() - 1
            }
        };
        match field {
            "config" => items[slot].1 = Some(value),
            "DisplayName" => items[slot].2 = Some(value),
            _ => {}
        }
    }
    // 폴더 항목은 config 가 빈 글자다 — VM 만 남긴다
    items.into_iter().filter_map(|(_, vmx, name)| vmx.filter(|v| !v.is_empty()).map(|v| { let n = name.unwrap_or_else(|| stem(&v)); (v, n) })).collect()
}

fn stem(vmx: &str) -> String {
    Path::new(vmx).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| vmx.to_string())
}

pub fn inventory() -> Vec<Vm> {
    let path = format!("{}/Library/Application Support/VMware Fusion/vmInventory", std::env::var("HOME").unwrap_or_default());
    let text = std::fs::read_to_string(path).unwrap_or_default();
    parse_inventory(&text).into_iter().map(|(vmx, display_name)| Vm { present: Path::new(&vmx).exists(), vmx, display_name }).collect()
}

/// `vm` 은 vmx 경로이거나 보관함의 표시 이름이다. 비우면 보관함에 하나뿐일 때 그것을 쓴다
pub fn resolve_vm(vm: Option<&str>) -> Res<Vm> {
    let all = inventory();
    let names = || all.iter().map(|v| format!("{:?}", v.display_name)).collect::<Vec<_>>().join(", ");
    let missing = |v: &Vm| Fail::new("vm_not_found", format!("There is no file at {}. If it lives on an external disk, check that the disk is mounted.", v.vmx));
    match vm.filter(|v| !v.is_empty()) {
        None => match all.len() {
            1 if all[0].present => Ok(all[0].clone()),
            1 => Err(missing(&all[0])),
            0 => Err(Fail::new("vm_not_found", "The Fusion library has no virtual machine. Pass vm as the full path of a .vmx file.")),
            n => Err(Fail::new("vm_ambiguous", format!("The Fusion library has {n} virtual machines, so say which one: pass vm as one of {}.", names()))),
        },
        Some(v) if v.ends_with(".vmx") => {
            let found = Vm { vmx: v.to_string(), display_name: all.iter().find(|x| x.vmx == v).map(|x| x.display_name.clone()).unwrap_or_else(|| stem(v)), present: Path::new(v).exists() };
            if found.present { Ok(found) } else { Err(missing(&found)) }
        }
        Some(v) => {
            let named: Vec<&Vm> = all.iter().filter(|x| x.display_name == v).collect();
            match named.len() {
                1 if named[0].present => Ok(named[0].clone()),
                1 => Err(missing(named[0])),
                0 => Err(Fail::new("vm_not_found", format!("No virtual machine named {v:?} in the Fusion library. Known: {}.", if all.is_empty() { "none".into() } else { names() }))),
                n => Err(Fail::new("vm_ambiguous", format!("{n} virtual machines are named {v:?}; pass the .vmx path instead."))),
            }
        }
    }
}
//#endregion

//#region vmx 읽기
pub fn vmx_value(vmx: &str, key: &str) -> Option<String> {
    let text = std::fs::read_to_string(vmx).ok()?;
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == key).then(|| v.trim().trim_matches('"').to_string())
    })
}

pub fn is_encrypted(vmx: &str) -> bool {
    vmx_value(vmx, "encryption.keySafe").is_some()
}

/// 멎어 있는 VM 이 일시중단인지 꺼짐인지 — vmrun 은 가르지 않지만 vmx 가 안다(실측):
/// 일시중단이면 `checkpoint.vmState` 가 `.vmss` 파일 이름을 든다. ⚠️ 꺼진 VM 의 그 줄은 직접 보지 못했다
pub fn is_suspended(vmx: &str) -> bool {
    match vmx_value(vmx, "checkpoint.vmState") {
        Some(state) if !state.is_empty() => Path::new(vmx).parent().map(|d| d.join(state).exists()).unwrap_or(false),
        _ => false,
    }
}
//#endregion

//#region 부르기
/// vmrun 이 낸 글을 이름으로 옮긴다. ★ **실제로 본 글만** 이름을 얻는다 — 틀린 암호·없는 스냅샷이
/// 무슨 글을 내는지는 재지 않았으므로 `vmrun_failed` 로 두고 vmrun 의 글자를 그대로 싣는다
pub fn classify(text: &str) -> &'static str {
    let t = text.to_lowercase();
    if t.contains("not powered on") {
        "vm_not_running"
    } else if t.contains("tools are not running") {
        "tools_not_running"
    } else if t.contains("invalid user name or password") {
        "guest_auth_failed"
    } else if t.contains("cannot open vm") {
        "vm_not_found"
    } else {
        "vmrun_failed"
    }
}

pub struct Call {
    pub stdout: String,
    pub elapsed_ms: u64,
}

//#region 거절당한 게스트 계정 — 같은 값으로 다시 묻지 않는다
// ★ 상태 앱은 20초마다 점검한다. 거절당한 계정으로 그때마다 vmrun 을 부르면 Windows 에 로그인 실패가 쌓여
//   계정이 잠길 수 있다. 거절을 (값이 아니라 지문으로) 적어 두고, 값이 바뀔 때까지 게스트 작업을 건너뛴다
fn rejected_marker(vmx: &str) -> std::path::PathBuf {
    crate::store::vm_dir(vmx).join("guest-account-rejected")
}
fn rejection_salt(vmx: &str) -> String {
    let path = crate::store::vm_dir(vmx).join("guest-account-salt");
    if let Ok(s) = std::fs::read_to_string(&path) {
        if !s.trim().is_empty() {
            return s.trim().to_string();
        }
    }
    let salt = xware_proto::auth::nonce();
    let _ = crate::store::write_private(&path, &salt);
    salt
}
/// 지금 설정된 계정이 이 VM 에서 이미 거절당했는가
pub fn account_rejected(vmx: &str) -> bool {
    let c = creds::read(Some(vmx));
    c.has_account() && std::fs::read_to_string(rejected_marker(vmx)).map(|m| m.trim() == c.account_fingerprint(&rejection_salt(vmx))).unwrap_or(false)
}
/// 거절 기록을 지운다 — 사용자가 자격 증명을 다시 저장했을 때(같은 값이어도 다시 시도하게)
pub fn clear_rejections() {
    if let Ok(dirs) = std::fs::read_dir(crate::store::root().join("vms")) {
        for d in dirs.flatten() {
            let _ = std::fs::remove_file(d.path().join("guest-account-rejected"));
            // 틀린 로그인 횟수도 지운다 — 값을 고쳐 저장했으니 다시 쳐 볼 수 있다
            let _ = std::fs::remove_file(d.path().join("sign-in-failures"));
        }
    }
}
/// vmrun 으로 게스트 안의 일을 할 수 있는가: 계정이 있고, 거절당한 적이 없다
pub fn guest_access(vmx: &str) -> bool {
    // 시험 이음새: 게스트 계정이 없는(PIN 만 있는) 구성을 키체인을 건드리지 않고 본다
    if std::env::var("XWARE_TEST_NO_GUEST_ACCOUNT").is_ok() {
        return false;
    }
    creds::read(Some(vmx)).has_account() && !account_rejected(vmx)
}
//#endregion

/// `guest` 면 게스트 계정을 함께 넘긴다(게스트 안의 일). vmx 는 args 안에 있다
pub fn vmrun(args: &[&str], guest: bool, timeout: Duration) -> Res<Call> {
    // 자격 증명은 VM 마다 따로다 — 어느 VM 인지는 인자의 .vmx 로 안다(`list` 처럼 VM 이 없는 호출은 공통 계정)
    let c = creds::read(args.iter().find(|a| a.ends_with(".vmx")).copied());
    let mut cmd = Command::new(VMRUN);
    cmd.args(["-T", "fusion"]);
    match &c.encryption_pass {
        Some(p) => {
            cmd.args(["-vp", p]);
        }
        // ★ 실측: 암호화된 VM 에 `-vp` 없이 물으면 vmrun 이 **답 없이 멎는다**(30초 시한까지). 묻기 전에 말한다
        None if args.iter().any(|a| a.ends_with(".vmx") && is_encrypted(a)) => {
            return Err(Fail::new("vm_password_missing", "This virtual machine is encrypted and no encryption password is configured. Set it in the X Ware app, or as XWARE_VM_ENCRYPTION_PASS."));
        }
        None => {}
    }
    let guest_vmx = if guest { args.iter().find(|a| a.ends_with(".vmx")).copied() } else { None };
    if guest {
        match (&c.guest_user, &c.guest_pass) {
            (Some(u), Some(p)) => {
                if guest_vmx.map(account_rejected).unwrap_or(false) {
                    return Err(Fail::new("guest_auth_failed", "VMware rejected this Windows user name and password earlier, so they were not tried again (repeated failures can lock the account). Guest operations through vmrun stay off until the stored credentials change. A Microsoft account that signs in with a PIN usually cannot be used here: store the Windows PIN instead and X Ware works through the keyboard."));
                }
                cmd.args(["-gu", u, "-gp", p]);
            }
            _ => return Err(Fail::new("guest_credentials_missing", "No guest user name and password are configured. Set them in the X Ware app, or as XWARE_VM_USER and XWARE_VM_PASS.")),
        }
    }
    let started = Instant::now();
    let mut child = cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| Fail::new("fusion_not_installed", format!("vmrun could not be started ({e}) at {VMRUN}. Install VMware Fusion.")))?;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Fail::new("vmrun_timeout", format!("vmrun {} did not finish within {} s. Whether it took effect is unknown: read vm_state before repeating it.", args[0], timeout.as_secs())));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(e) => return Err(Fail::new("vmrun_failed", e.to_string())),
        }
    };
    let (mut out, mut errs) = (String::new(), String::new());
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut errs);
    }
    let text = creds::scrub(format!("{out}{errs}").trim(), &c);
    // vmrun 은 실패를 stdout 의 "Error: …" 로 말한다
    if !status.success() || text.lines().any(|l| l.starts_with("Error:")) {
        let message = text.trim_start_matches("Error:").trim().to_string();
        if classify(&text) == "guest_auth_failed" {
            if let Some(vmx) = guest_vmx {
                let _ = crate::store::write_private(&rejected_marker(vmx), &c.account_fingerprint(&rejection_salt(vmx)));
            }
        }
        return Err(Fail::new(classify(&text), if message.is_empty() { format!("vmrun exited with {status}") } else { message }));
    }
    Ok(Call { stdout: creds::scrub(&out, &c), elapsed_ms: started.elapsed().as_millis() as u64 })
}

pub fn running() -> Res<Vec<String>> {
    Ok(vmrun(&["list"], false, Duration::from_secs(20))?.stdout.lines().map(|l| l.trim().to_string()).filter(|l| l.ends_with(".vmx")).collect())
}

pub fn is_running(vmx: &str) -> Res<bool> {
    Ok(running()?.iter().any(|v| v == vmx))
}

/// 게스트 OS 가 리눅스인가(.vmx 의 guestOS: arm-ubuntu-64 · debian12-64 · other6xlinux-64 …)
pub fn is_linux_guest(vmx: &str) -> bool {
    let os = vmx_value(vmx, "guestOS").unwrap_or_default().to_lowercase();
    ["ubuntu", "linux", "debian", "fedora", "centos", "rhel", "suse", "rocky", "alma"].iter().any(|k| os.contains(k))
}

/// VMware Tools 없이 게스트의 주소를 안다: VMware 의 DHCP 기록에서 이 VM 의 네트워크 카드 주소(MAC)를 찾는다.
/// 같은 MAC 의 기록이 여럿이면 파일에서 나중 것(최근 것)을 쓴다. NAT·호스트 전용 망에서만 통한다
pub fn guest_ip_from_leases(vmx: &str) -> Option<String> {
    let mac = vmx_value(vmx, "ethernet0.generatedAddress").or_else(|| vmx_value(vmx, "ethernet0.address"))?.to_lowercase();
    let mut found = None;
    for entry in std::fs::read_dir("/var/db/vmware").ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("vmnet-dhcpd-") || !name.ends_with(".leases") {
            continue;
        }
        let mut ip = None;
        for line in std::fs::read_to_string(entry.path()).unwrap_or_default().lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("lease ") {
                ip = rest.split_whitespace().next().map(|s| s.to_string());
            } else if line.starts_with("hardware ethernet") && line.to_lowercase().contains(&mac) {
                found = ip.clone();
            }
        }
    }
    found
}

/// VMware Fusion 의 「닫기 전에 확인」(Settings > General > Confirm before closing)이 켜져 있는가.
/// 실측(2026-11-28, Fusion 26.0.1): 꺼져 있으면 VM 창을 닫는 순간 VM 이 일시 중지된다. 켜져 있으면 확인 창에
/// Suspend · Power Off · **Run in Background** 가 나오고, Run in Background 를 고르면 VM 과 에이전트는 계속 돈다.
/// 그 창은 Fusion 의 Virtual Machine Library 에서 VM 을 더블클릭해야 다시 나온다(`open` 으로는 나오지 않았다)
pub fn confirm_on_close() -> bool {
    let home = std::env::var("HOME").unwrap_or_default();
    std::fs::read_to_string(format!("{home}/Library/Preferences/VMware Fusion/preferences")).map(|t| t.lines().any(|l| l.trim().starts_with("pref.vmplayer.confirmOnExit") && l.to_uppercase().contains("TRUE"))).unwrap_or(false)
}

/// 도는 VM 에 Fusion 창이 있는가. 실측(2026-11-28, Fusion 26.0.1): VM 프로세스(vmware-vmx)의 인자가
/// Fusion 앱이 켠 것은 `name=VMware Fusion;`, vmrun 이 창 없이 켠 것은 `name=vmrun;` 이다. 찾지 못하면 None
pub fn has_window(vmx: &str) -> Option<bool> {
    let out = Command::new("/bin/ps").args(["-axo", "command"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("vmware-vmx") && l.trim_end().ends_with(vmx))?;
    Some(line.contains("name=VMware Fusion;"))
}

pub fn snapshots(vmx: &str) -> Res<Vec<String>> {
    Ok(vmrun(&["listSnapshots", vmx], false, Duration::from_secs(30))?.stdout.lines().filter(|l| !l.is_empty() && !l.starts_with("Total snapshots:")).map(|l| l.to_string()).collect())
}
//#endregion

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_keeps_only_vms() {
        let text = "vmlist1.config = \"/V/Win 11.vmwarevm/Win 11.vmx\"\nvmlist1.DisplayName = \"Win 11\"\nvmlist2.config = \"\"\nvmlist2.DisplayName = \"Folder\"\nindex.count = \"0\"\n";
        assert_eq!(parse_inventory(text), vec![("/V/Win 11.vmwarevm/Win 11.vmx".to_string(), "Win 11".to_string())]);
    }

    #[test]
    fn only_seen_errors_get_a_name() {
        assert_eq!(classify("Error: The virtual machine is not powered on: /V/a.vmx"), "vm_not_running");
        assert_eq!(classify("Error: VMware Tools are not running in the guest"), "tools_not_running");
        assert_eq!(classify("Error: Cannot open VM: /nope/x.vmx, The virtual machine cannot be found"), "vm_not_found");
        assert_eq!(classify("Error: something about a password we never saw"), "vmrun_failed");
    }
}

//! VM **바깥**의 눈과 키보드 — `vmcli MKS`. 게스트 안의 무엇도 거치지 않으므로
//! 게스트 에이전트가 못 보고 못 누르는 화면(UAC 보안 바탕화면·잠금 화면·로그인 화면)에 닿는다.
//!
//! 실측(2026-11-27, Fusion 26.0.1):
//!   · `sendKeyEvent <hidcode> <modifier>` 의 hidcode 는 **HID 사용 번호 × 65536** 이다.
//!     `42 0` 은 아무 일도 없었고 `42<<16 0` 이 Backspace 였다. `4<<16 0` 은 글자 하나를 넣었다.
//!   · modifier 는 비트다: 1 = Ctrl(`4<<16 1` 이 「모두 선택」), 2 = Shift, 4 = Alt, 8 = Win.
//!     hidcode 0 에 modifier 만 주면 그 조합 글쇠만 눌렸다 뗀다(`0 4` 가 UAC 창의 접근 글쇠를 띄웠다).
//!   · 한 번 부르는 데 38ms. 누름과 뗌이 한 번에 간다.
//!   · 암호화된 VM 은 비밀번호를 **stdin** 으로 받는다.
//!   · 마우스는 이 길에 없다.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::fusion::{self, Call};
use crate::{creds, Fail, Res};

pub const VMCLI: &str = "/Applications/VMware Fusion.app/Contents/Public/vmcli";

pub const CTRL: u8 = 1;
pub const SHIFT: u8 = 2;
pub const ALT: u8 = 4;
pub const WIN: u8 = 8;

//#region vmcli 부르기
fn vmcli(vmx: &str, args: &[&str], timeout: Duration) -> Res<Call> {
    let c = creds::read(Some(vmx));
    let encrypted = fusion::is_encrypted(vmx);
    if encrypted && c.encryption_pass.is_none() {
        return Err(Fail::new("vm_password_missing", "This virtual machine is encrypted and no encryption password is configured. Set it in the X Ware app, or as XWARE_VM_ENCRYPTION_PASS."));
    }
    let started = Instant::now();
    let mut child = Command::new(VMCLI).arg(vmx).args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| Fail::new("fusion_not_installed", format!("vmcli could not be started ({e}) at {VMCLI}. Install VMware Fusion.")))?;
    if let Some(mut stdin) = child.stdin.take() {
        if let (true, Some(p)) = (encrypted, &c.encryption_pass) {
            let _ = writeln!(stdin, "{p}");
        }
        // 닫아야 vmcli 가 더 기다리지 않는다
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Fail::new("vmcli_timeout", format!("vmcli {} did not finish within {} s. Whether it took effect is unknown: look at vm_screenshot before repeating it.", args.join(" "), timeout.as_secs())));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(Fail::new("vmcli_failed", e.to_string())),
        }
    };
    let (mut out, mut errs) = (String::new(), String::new());
    if let Some(mut s) = child.stdout.take() {
        let _ = s.read_to_string(&mut out);
    }
    if let Some(mut s) = child.stderr.take() {
        let _ = s.read_to_string(&mut errs);
    }
    if !status.success() {
        let text = creds::scrub(format!("{out}{errs}").trim(), &c);
        let code = if text.to_lowercase().contains("not powered on") || text.to_lowercase().contains("not running") { "vm_not_running" } else { "vmcli_failed" };
        return Err(Fail::new(code, if text.is_empty() { format!("vmcli exited with {status}") } else { text }));
    }
    Ok(Call { stdout: creds::scrub(&out, &c), elapsed_ms: started.elapsed().as_millis() as u64 })
}
//#endregion

//#region 화면
/// VM 의 화면을 바깥에서 PNG 로 찍는다(0.9초). 보안 바탕화면·잠금 화면이 그대로 찍힌다
pub fn screenshot(vmx: &str, png: &str) -> Res<Call> {
    vmcli(vmx, &["MKS", "captureScreenshot", png], Duration::from_secs(30))
}
//#endregion

//#region 스냅샷
/// 스냅샷을 만든다(켜진 VM 이면 메모리 상태까지). 실측(2026-11-27): 암호화된 VM 에서 `vmrun snapshot` 은
/// "Authentication for encrypted virtual machine failed" 로 실패했고(다른 vmrun 명령은 같은 비밀번호로 된다),
/// `vmcli Snapshot Take -m` 은 15초에 만들었다(4GB 메모리, 만드는 동안 게스트 에이전트 연결 유지)
pub fn snapshot_take(vmx: &str, name: &str) -> Res<Call> {
    vmcli(vmx, &["Snapshot", "Take", "-m", name], Duration::from_secs(600))
}

/// 이름 → vmcli 의 스냅샷 번호(uid). `Snapshot query` 의 글을 읽는다
pub fn snapshot_uid(vmx: &str, name: &str) -> Res<String> {
    let out = vmcli(vmx, &["Snapshot", "query"], Duration::from_secs(60))?.stdout;
    let mut found: Vec<String> = Vec::new();
    let mut current = false;
    for line in out.lines() {
        let line = line.trim().trim_start_matches("- ").trim();
        if let Some(n) = line.strip_prefix("displayName:") {
            current = n.trim() == name;
        } else if let Some(u) = line.strip_prefix("uid:") {
            if current {
                found.push(u.trim().to_string());
            }
            current = false;
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(Fail::new("snapshot_not_found", format!("This VM has no snapshot named {name:?}. Call snapshot_list."))),
        n => Err(Fail::new("snapshot_ambiguous", format!("{n} snapshots are named {name:?}; X Ware will not guess which one."))),
    }
}

pub fn snapshot_delete(vmx: &str, name: &str) -> Res<Call> {
    let uid = snapshot_uid(vmx, name)?;
    vmcli(vmx, &["Snapshot", "Delete", &uid], Duration::from_secs(900))
}

pub fn snapshot_revert(vmx: &str, name: &str) -> Res<Call> {
    let uid = snapshot_uid(vmx, name)?;
    vmcli(vmx, &["Snapshot", "Revert", &uid], Duration::from_secs(900))
}
//#endregion

//#region 글쇠
/// 글쇠 하나(조합 글쇠와 함께)를 눌렀다 뗀다. `usage` 0 이면 조합 글쇠만
pub fn key(vmx: &str, usage: u8, mods: u8) -> Res<Call> {
    vmcli(vmx, &["MKS", "sendKeyEvent", &((usage as u32) << 16).to_string(), &mods.to_string()], Duration::from_secs(15))
}

/// 글쇠 이름 → HID 사용 번호 (키보드 페이지 0x07)
pub fn usage_for_name(name: &str) -> Option<u8> {
    let n = name.to_lowercase();
    Some(match n.as_str() {
        "enter" | "return" => 40,
        "esc" | "escape" => 41,
        "backspace" => 42,
        "tab" => 43,
        "space" => 44,
        "capslock" => 57,
        "printscreen" => 70,
        "insert" => 73,
        "home" => 74,
        "pageup" | "pgup" => 75,
        "delete" | "del" => 76,
        "end" => 77,
        "pagedown" | "pgdn" => 78,
        "right" => 79,
        "left" => 80,
        "down" => 81,
        "up" => 82,
        _ => {
            if let Some(f) = n.strip_prefix('f').and_then(|d| d.parse::<u8>().ok()).filter(|f| (1..=12).contains(f)) {
                return Some(57 + f);
            }
            let mut chars = n.chars();
            return match (chars.next(), chars.next()) {
                (Some(c), None) => usage_for_char(c).map(|(u, _)| u),
                _ => None,
            };
        }
    })
}

/// 글자 → (HID 사용 번호, Shift 가 필요한가). **미국 자판** 기준이다 — 게스트 자판이 다르면 다른 글자가 나온다
pub fn usage_for_char(c: char) -> Option<(u8, bool)> {
    const PLAIN: &str = "-=[]\\#;'`,./";
    const SHIFTED: &str = "_+{}|~:\"~<>?";
    Some(match c {
        'a'..='z' => (4 + (c as u8 - b'a'), false),
        'A'..='Z' => (4 + (c as u8 - b'A'), true),
        '1'..='9' => (30 + (c as u8 - b'1'), false),
        '0' => (39, false),
        '\n' => (40, false),
        '\t' => (43, false),
        ' ' => (44, false),
        '!' => (30, true),
        '@' => (31, true),
        '#' => (32, true),
        '$' => (33, true),
        '%' => (34, true),
        '^' => (35, true),
        '&' => (36, true),
        '*' => (37, true),
        '(' => (38, true),
        ')' => (39, true),
        '`' => (53, false),
        '~' => (53, true),
        _ => {
            // 45.. : - = [ ] \ (50 은 비미국 #) ; ' ` , . /
            if let Some(i) = PLAIN.find(c).filter(|i| *i != 5 && *i != 8) {
                (45 + i as u8, false)
            } else if let Some(i) = SHIFTED.find(c).filter(|i| *i != 5 && *i != 8) {
                (45 + i as u8, true)
            } else {
                return None;
            }
        }
    })
}

/// "ctrl+alt+delete"·"alt+y"·"enter"·"alt" 같은 글을 (사용 번호, 조합 비트)로 옮긴다
pub fn parse_combo(combo: &str) -> Res<(u8, u8)> {
    let (mut usage, mut mods) = (0u8, 0u8);
    for part in combo.split('+').map(|p| p.trim()).filter(|p| !p.is_empty()) {
        match part.to_lowercase().as_str() {
            "ctrl" | "control" => mods |= CTRL,
            "shift" => mods |= SHIFT,
            "alt" => mods |= ALT,
            "win" | "meta" | "cmd" => mods |= WIN,
            other => {
                if usage != 0 {
                    return Err(Fail::new("bad_args", format!("{combo:?} names more than one key besides modifiers. Send them as separate items.")));
                }
                usage = usage_for_name(other).ok_or_else(|| Fail::new("bad_args", format!("Unknown key {other:?} in {combo:?}. Known: a-z, 0-9, punctuation, enter, esc, backspace, tab, space, delete, insert, home, end, pageup, pagedown, up, down, left, right, f1-f12, capslock, printscreen, with ctrl, shift, alt, win.")))?;
            }
        }
    }
    if usage == 0 && mods == 0 {
        return Err(Fail::new("bad_args", format!("{combo:?} names no key.")));
    }
    Ok((usage, mods))
}

/// 글을 한 글자씩 친다(미국 자판에 있는 글자만). 친 글자 수를 낸다.
/// ★ 못 치는 글자가 하나라도 있으면 **하나도 치기 전에** 거절한다 — 반만 들어간 글을 남기지 않는다
pub fn type_text(vmx: &str, text: &str) -> Res<usize> {
    let keys: Vec<(u8, bool)> = text.chars().map(usage_for_char).collect::<Option<Vec<_>>>().ok_or_else(|| Fail::new("untypable_text", "The text holds a character that is not on a US keyboard (for example Korean or an accented letter). The outside keyboard sends key codes, not characters; nothing was typed."))?;
    // 실측(2026-11-28, Ubuntu 26.04 게스트의 터미널, 214자): 글쇠마다 vmcli 를 한 번씩 부르면 글자당 150ms 쯤 든다(149자에 23초).
    //   `sendKeySequence` 는 글 한 토막을 한 번에 보낸다 — 1글자씩 4.4~5.2초(4/4 일치), 4글자씩 + 20ms 쉼 2.4초(4/4 일치),
    //   8글자 이상은 4번 모두 글자가 빠졌다. 리눅스 게스트는 4글자씩 보내고 사이에 20ms 쉰다(잰 그대로). 줄바꿈·탭은 글쇠로 보낸다
    // 실측(2026-11-28, Windows 11 ARM 게스트의 메모장, 218자): 4글자씩 보내면 세 번 모두 틀렸다 — Shift 가 빠지고(: → ;, A → a) 글자가 사라졌다.
    //   Shift 상태가 같은 글자끼리만 한 토막으로 묶고, Shift 가 바뀌는 자리에서는 더 쉰다. 토막 크기와 쉼은 게스트 OS 마다 잰 값을 쓴다
    let linux = crate::fusion::is_linux_guest(vmx);
    let env_usize = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    // 시험 이음새: XWARE_TEST_TYPE_CHUNK · XWARE_TEST_TYPE_GAP_MS · XWARE_TEST_TYPE_SHIFT_GAP_MS 로 값을 바꿔 잰다
    let chunk = env_usize("XWARE_TEST_TYPE_CHUNK").unwrap_or(if linux { 4 } else { 1 }) as usize;
    // Windows(218자, 한 글자씩): 쉼 25/90ms 20.8초 3/3 · 10/60ms 14.3초 3/3 · 0/40ms 12.1초 4/4 · 0/15ms 10.6초 4/4 · 0/0ms 9.7초 4/4 일치.
    //   2글자·4글자 토막은 Shift 가 같은 글자끼리 묶어도 0/3 이었다. 쉼 0 에 Shift 가 바뀌는 자리만 30ms 로 둔다(걸리는 시간은 거의 vmcli 를 띄우는 시간이다)
    let gap = env_usize("XWARE_TEST_TYPE_GAP_MS").unwrap_or(if linux { 20 } else { 0 });
    let shift_gap = env_usize("XWARE_TEST_TYPE_SHIFT_GAP_MS").unwrap_or(if linux { 20 } else { 30 });
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut last_shift: Option<bool> = None;
    while i < chars.len() {
        let c = chars[i];
        let shift = keys[i].1;
        if i > 0 {
            std::thread::sleep(Duration::from_millis(if last_shift.is_some_and(|l| l != shift) { shift_gap } else { gap }));
        }
        if c == '\n' || c == '\t' {
            key(vmx, if c == '\n' { 40 } else { 43 }, 0)?;
            i += 1;
            last_shift = Some(false);
            continue;
        }
        let mut end = i;
        while end < chars.len() && end - i < chunk.max(1) && chars[end] != '\n' && chars[end] != '\t' && keys[end].1 == shift {
            end += 1;
        }
        let piece: String = chars[i..end].iter().collect();
        if piece.starts_with('-') || piece.len() == 1 && chunk <= 1 {
            // 한 글자는 글쇠 사건으로 보낸다('-' 로 시작하는 토막은 vmcli 가 옵션으로 읽을 수 있다)
            key(vmx, keys[i].0, if shift { SHIFT } else { 0 })?;
            end = i + 1;
        } else {
            vmcli(vmx, &["MKS", "sendKeySequence", &piece], Duration::from_secs(15))?;
        }
        last_shift = Some(shift);
        i = end;
    }
    Ok(keys.len())
}
//#endregion

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chars_map_to_us_layout() {
        assert_eq!(usage_for_char('a'), Some((4, false)));
        assert_eq!(usage_for_char('Z'), Some((29, true)));
        assert_eq!(usage_for_char('1'), Some((30, false)));
        assert_eq!(usage_for_char('0'), Some((39, false)));
        assert_eq!(usage_for_char('-'), Some((45, false)));
        assert_eq!(usage_for_char('_'), Some((45, true)));
        assert_eq!(usage_for_char('\\'), Some((49, false)));
        assert_eq!(usage_for_char(';'), Some((51, false)));
        assert_eq!(usage_for_char('"'), Some((52, true)));
        assert_eq!(usage_for_char(','), Some((54, false)));
        assert_eq!(usage_for_char('?'), Some((56, true)));
        assert_eq!(usage_for_char('~'), Some((53, true)));
        assert_eq!(usage_for_char('#'), Some((32, true)));
        assert_eq!(usage_for_char('한'), None);
    }

    #[test]
    fn combos_parse() {
        assert_eq!(parse_combo("alt+y").unwrap(), (28, ALT));
        assert_eq!(parse_combo("ctrl+alt+delete").unwrap(), (76, CTRL | ALT));
        assert_eq!(parse_combo("alt").unwrap(), (0, ALT));
        assert_eq!(parse_combo("Enter").unwrap(), (40, 0));
        assert_eq!(parse_combo("f4").unwrap(), (61, 0));
        assert!(parse_combo("a+b").is_err());
        assert!(parse_combo("").is_err());
    }
}

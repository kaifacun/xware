//! 윈도우의 손 — GDI 캡처, SendInput, UI Automation(COM).
//!
//! 좌표는 전부 **물리 픽셀**이다. 프로세스를 per-monitor-v2 DPI 인식으로 세워 OS 가 좌표를
//! 배율로 접지 않게 한다. ⚠️ 배율 100% 에서만 재었다(2026-11-27) — 125%·150% 에서는 아직 모른다.

use std::mem::size_of;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows::core::{BOOL, BSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use xware_proto::{Button, ClickArgs, DragArgs, KeyArgs, LaunchArgs, MoveArgs, OpError, Rect, ScrollArgs, TypeArgs, WindowSetArgs};

use super::{win_capture, win_extra, Desktop, Element, Elements, OcrOut, OpResult, Recorder, Win};
use crate::vision::{Frame, Settled};

pub struct WindowsDesktop;

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}
fn win_err(e: windows::core::Error) -> OpError {
    err("os_error", format!("{e}"))
}

impl WindowsDesktop {
    pub fn new() -> Result<Self, OpError> {
        unsafe {
            // 실패해도 간다(이미 정해진 프로세스일 수 있다) — 실제 인식 수준은 `info` 가 재어서 말한다
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        Ok(Self)
    }
}

//#region 화면의 사정
#[derive(Clone, Copy)]
struct Virtual {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

fn virtual_screen() -> Virtual {
    unsafe { Virtual { x: GetSystemMetrics(SM_XVIRTUALSCREEN), y: GetSystemMetrics(SM_YVIRTUALSCREEN), w: GetSystemMetrics(SM_CXVIRTUALSCREEN), h: GetSystemMetrics(SM_CYVIRTUALSCREEN) } }
}

fn cursor() -> Value {
    let mut p = POINT::default();
    unsafe {
        match GetCursorPos(&mut p) {
            Ok(()) => json!({ "x": p.x, "y": p.y }),
            Err(_) => Value::Null,
        }
    }
}

fn elevated() -> Option<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, Some(&mut elevation as *mut _ as *mut _), size_of::<TOKEN_ELEVATION>() as u32, &mut returned).is_ok();
        let _ = CloseHandle(token);
        ok.then_some(elevation.TokenIsElevated != 0)
    }
}

fn text_of(hwnd: HWND, class: bool) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { if class { GetClassNameW(hwnd, &mut buf) } else { GetWindowTextW(hwnd, &mut buf) } };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn process_of(hwnd: HWND) -> (u32, Option<String>) {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let name = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok().and_then(|h| {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
            let _ = CloseHandle(h);
            r.ok().map(|_| {
                let full = String::from_utf16_lossy(&buf[..len as usize]);
                full.rsplit('\\').next().unwrap_or(&full).to_string()
            })
        });
        (pid, name)
    }
}

fn window_json(hwnd: HWND, foreground: HWND) -> Value {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    let (pid, process) = process_of(hwnd);
    json!({
        "window": hwnd.0 as isize as i64,
        "title": text_of(hwnd, false),
        "class": text_of(hwnd, true),
        "pid": pid,
        // 권한이 더 높은 프로세스의 이름은 못 읽는다 — null 은 "모름" 이다
        "process": process,
        "rect": { "x": r.left, "y": r.top, "w": r.right - r.left, "h": r.bottom - r.top },
        "minimized": unsafe { IsIconic(hwnd).as_bool() },
        "foreground": hwnd == foreground,
    })
}

fn win_of(hwnd: HWND) -> Win {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    Win { id: hwnd.0 as isize as i64, title: text_of(hwnd, false), process: process_of(hwnd).1, rect: Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top } }
}

unsafe extern "system" fn collect_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<HWND>);
    if IsWindowVisible(hwnd).as_bool() && GetWindowTextLengthW(hwnd) > 0 {
        list.push(hwnd);
    }
    TRUE
}
//#endregion

//#region 입력 — SendInput
fn mouse_input(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

fn key_input(vk: VIRTUAL_KEY, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } }
}

/// 보낸 수를 돌려준다. 0 이면 OS 가 입력을 받지 않은 것이다(다른 입력에 막혔다)
fn send(inputs: &[INPUT]) -> u32 {
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) }
}

/// 물리 픽셀 좌표를 SendInput 의 0..65535 가상 화면 좌표로 옮긴다
fn move_to(x: i32, y: i32) -> u32 {
    let v = virtual_screen();
    let nx = (((x - v.x) as i64 * 65535) / (v.w.max(2) - 1) as i64) as i32;
    let ny = (((y - v.y) as i64 * 65535) / (v.h.max(2) - 1) as i64) as i32;
    send(&[mouse_input(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, nx, ny, 0)])
}

//#region 권한이 더 높은 창 — 윈도우는 낮은 권한의 프로세스가 넣는 입력을 **말없이 버린다**(UIPI)
/// 맨 앞 창의 프로세스가 관리자 권한으로 도는가. 토큰을 못 열면(권한이 더 높다) 그렇다고 본다
fn foreground_elevated() -> Option<bool> {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        if opened.is_err() {
            return Some(true);
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, Some(&mut elevation as *mut _ as *mut _), size_of::<TOKEN_ELEVATION>() as u32, &mut returned).is_ok();
        let _ = CloseHandle(token);
        ok.then_some(elevation.TokenIsElevated != 0)
    }
}

const BLOCKED_HOW: &str = "The agent runs with normal rights and Windows silently discards input it sends while an administrator window is in front (SendInput still reports success). Looking still works (screenshot, windows, scene with ocr true). To act on that window use the keyboard from outside the VM: vm_key and vm_type (alt+f4 closes it, alt+tab leaves it); there is no mouse on that path.";

/// 커서를 그 점으로 옮기고 **정말 갔는지** 본다. 가지 않았으면 입력이 버려진 것이다 — 보냈다고 답하지 않는다
fn aim(x: i32, y: i32) -> Result<u32, OpError> {
    let sent = move_to(x, y);
    let mut p = POINT::default();
    if unsafe { GetCursorPos(&mut p) }.is_ok() && ((p.x - x).abs() > 3 || (p.y - y).abs() > 3) {
        // 화면 밖 좌표는 가장자리에 붙는다 — 그것은 막힌 것이 아니다
        let v = virtual_screen();
        let inside = x >= v.x && y >= v.y && x < v.x + v.w && y < v.y + v.h;
        if inside {
            return Err(err("input_blocked", format!("The pointer did not move to {x},{y} (it is at {},{}), so nothing was clicked. {}{BLOCKED_HOW}", p.x, p.y, if foreground_elevated() == Some(true) { "The window in front runs as administrator. " } else { "" })));
        }
    }
    Ok(sent)
}

/// 글쇠가 닿을 수 있는가. 닿지 않을 줄 알면서 보내고 "보냈다" 고 답하지 않는다
fn keyboard_reach() -> Result<(), OpError> {
    if foreground_elevated() == Some(true) && elevated() != Some(true) {
        return Err(err("input_blocked", format!("The window in front runs as administrator, so the keys were not sent. {BLOCKED_HOW}")));
    }
    Ok(())
}
//#endregion

fn button_flags(b: Button) -> (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS, VIRTUAL_KEY) {
    match b {
        Button::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, VK_LBUTTON),
        Button::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, VK_RBUTTON),
        Button::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, VK_MBUTTON),
    }
}

fn modifier_vk(name: &str) -> Result<VIRTUAL_KEY, OpError> {
    Ok(match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => VK_CONTROL,
        "shift" => VK_SHIFT,
        "alt" => VK_MENU,
        "win" | "meta" | "super" => VK_LWIN,
        other => return Err(err("unknown_modifier", format!("Unknown modifier {other:?}. Use ctrl, shift, alt or win."))),
    })
}

/// 이름을 가상 키로. 둘째 값은 확장 키인가(화살표·Home 따위는 확장 표시가 있어야 숫자판과 갈린다)
fn key_vk(name: &str) -> Result<(VIRTUAL_KEY, bool), OpError> {
    let lower = name.to_ascii_lowercase();
    let named = match lower.as_str() {
        "enter" | "return" => Some((VK_RETURN, false)),
        "tab" => Some((VK_TAB, false)),
        "escape" | "esc" => Some((VK_ESCAPE, false)),
        "backspace" => Some((VK_BACK, false)),
        "delete" | "del" => Some((VK_DELETE, true)),
        "insert" => Some((VK_INSERT, true)),
        "space" => Some((VK_SPACE, false)),
        "up" => Some((VK_UP, true)),
        "down" => Some((VK_DOWN, true)),
        "left" => Some((VK_LEFT, true)),
        "right" => Some((VK_RIGHT, true)),
        "home" => Some((VK_HOME, true)),
        "end" => Some((VK_END, true)),
        "pageup" => Some((VK_PRIOR, true)),
        "pagedown" => Some((VK_NEXT, true)),
        "win" | "meta" | "super" => Some((VK_LWIN, true)),
        "apps" | "menu" | "contextmenu" => Some((VK_APPS, true)),
        "printscreen" => Some((VK_SNAPSHOT, true)),
        "capslock" => Some((VK_CAPITAL, false)),
        "hangul" | "hanyeong" => Some((VK_HANGUL, false)),
        "hanja" => Some((VK_HANJA, false)),
        "ctrl" | "control" => Some((VK_CONTROL, false)),
        "shift" => Some((VK_SHIFT, false)),
        "alt" => Some((VK_MENU, false)),
        _ => None,
    };
    if let Some(k) = named {
        return Ok(k);
    }
    if let Some(n) = lower.strip_prefix('f').and_then(|s| s.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Ok((VIRTUAL_KEY(VK_F1.0 + n - 1), false));
        }
    }
    let chars: Vec<char> = lower.chars().collect();
    if chars.len() == 1 {
        let c = chars[0];
        if c.is_ascii_alphanumeric() {
            return Ok((VIRTUAL_KEY(c.to_ascii_uppercase() as u16), false));
        }
        // 기호는 지금 자판 배열에게 묻는다
        let packed = unsafe { VkKeyScanW(c as u16) };
        if packed != -1 && (packed >> 8) == 0 {
            return Ok((VIRTUAL_KEY((packed & 0xff) as u16), false));
        }
    }
    Err(err("unknown_key", format!("Unknown key {name:?}. Use a single letter, digit or unshifted symbol, or a name such as enter, tab, escape, backspace, delete, space, up, down, left, right, home, end, pageup, pagedown, f1..f24, win, apps.")))
}

fn vk_event(vk: VIRTUAL_KEY, extended: bool, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    key_input(vk, scan, flags)
}

/// 쥔 조합 키를 **무슨 일이 있어도** 놓는다. 누른 채 남으면 사용자의 다음 글쇠까지 먹는다
struct HeldModifiers(Vec<VIRTUAL_KEY>);
impl HeldModifiers {
    fn press(names: &[String]) -> Result<Self, OpError> {
        let mut vks = Vec::new();
        for n in names {
            let vk = modifier_vk(n)?;
            if !vks.contains(&vk) {
                vks.push(vk);
            }
        }
        for vk in &vks {
            send(&[vk_event(*vk, *vk == VK_LWIN, false)]);
        }
        Ok(Self(vks))
    }
}
impl Drop for HeldModifiers {
    fn drop(&mut self) {
        for vk in self.0.iter().rev() {
            send(&[vk_event(*vk, *vk == VK_LWIN, true)]);
        }
    }
}

/// 쥔 마우스 단추를 놓는 문지기 — 끌기 도중 무엇이 터져도 Drop 이 놓는다
struct HeldButton {
    up: MOUSE_EVENT_FLAGS,
    vk: VIRTUAL_KEY,
    released: bool,
}
impl HeldButton {
    fn release(&mut self) -> &'static str {
        if !self.released {
            self.released = true;
            send(&[mouse_input(self.up, 0, 0, 0)]);
        }
        std::thread::sleep(Duration::from_millis(15));
        // 놓았다고 믿지 않고 OS 에게 묻는다
        let still_down = unsafe { GetAsyncKeyState(self.vk.0 as i32) } as u16 & 0x8000 != 0;
        if still_down {
            "unconfirmed"
        } else {
            "released"
        }
    }
}
impl Drop for HeldButton {
    fn drop(&mut self) {
        if !self.released {
            send(&[mouse_input(self.up, 0, 0, 0)]);
        }
    }
}

fn foreground_json() -> Value {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        Value::Null
    } else {
        window_json(fg, fg)
    }
}
//#endregion

//#region UI Automation
fn role_name(id: i32) -> &'static str {
    const NAMES: [&str; 41] = [
        "button", "calendar", "checkbox", "combobox", "edit", "link", "image", "listitem", "list", "menu", "menubar", "menuitem", "progressbar", "radio", "scrollbar", "slider", "spinner", "statusbar", "tab", "tabitem", "text",
        "toolbar", "tooltip", "tree", "treeitem", "custom", "group", "thumb", "datagrid", "dataitem", "document", "splitbutton", "window", "pane", "header", "headeritem", "table", "titlebar", "separator", "semanticzoom", "appbar",
    ];
    NAMES.get((id - 50000) as usize).copied().unwrap_or("unknown")
}

fn uia() -> Result<IUIAutomation, OpError> {
    unsafe {
        // 스레드마다 한 번. 이미 되어 있으면 S_FALSE 라 무시한다
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).map_err(|e| err("uia_unavailable", format!("UI Automation could not be created: {e}")))
    }
}

/// 초점이 있는 칸의 글을 읽는 손잡이. ★ 게스트 에이전트 **안에서** 견주는 데만 쓰고 글을 밖으로 내보내지 않는다
struct FieldReader {
    text: Option<IUIAutomationTextPattern>,
    value: Option<IUIAutomationValuePattern>,
}
impl FieldReader {
    /// 비밀번호 칸이거나 읽을 길이 없으면 None
    fn focused(automation: &IUIAutomation) -> Option<FieldReader> {
        unsafe {
            let el = automation.GetFocusedElement().ok()?;
            if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                return None;
            }
            let text = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok();
            let value = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok();
            (text.is_some() || value.is_some()).then_some(FieldReader { text, value })
        }
    }
    fn read(&self) -> Option<BSTR> {
        unsafe {
            if let Some(t) = &self.text {
                if let Ok(s) = t.DocumentRange().and_then(|r| r.GetText(-1)) {
                    return Some(s);
                }
            }
            self.value.as_ref()?.CurrentValue().ok()
        }
    }
    /// UTF-16 단위 수
    fn len(&self) -> Option<usize> {
        self.read().map(|s| s.len())
    }
}

/// 지금 초점이 있는 것을 짧게: 역할·이름·글을 받는가·든 글자 수(비밀번호 칸은 수를 내지 않는다).
/// 손짓 결과에 실어, 친 글쇠가 **어디로 갔는지**를 따로 묻지 않아도 알게 한다
fn focus_brief() -> Value {
    let Ok(automation) = uia() else { return Value::Null };
    unsafe {
        let Ok(el) = automation.GetFocusedElement() else { return Value::Null };
        let role = role_name(el.CurrentControlType().map(|c| c.0).unwrap_or(0));
        let password = el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false);
        let editable = el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok().and_then(|p| p.CurrentIsReadOnly().ok()).map(|ro| !ro.as_bool()).unwrap_or(false) || matches!(role, "edit" | "document");
        let chars = if password { None } else { FieldReader::focused(&automation).and_then(|f| f.len()) };
        json!({ "role": role, "name": bstr(el.CurrentName()), "editable": editable, "password": password, "chars": chars })
    }
}

/// 그 점에서 굴릴 수 있는 상자: 그 점의 요소에서 위로 올라가며 스크롤 위치를 드러내는 첫 조상
fn scroll_owner(x: i32, y: i32) -> Option<(IUIAutomationScrollPattern, &'static str, String)> {
    let automation = uia().ok()?;
    unsafe {
        let walker = automation.ControlViewWalker().ok()?;
        let mut el = automation.ElementFromPoint(POINT { x, y }).ok();
        for _ in 0..14 {
            let e = el?;
            if let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId) {
                let can = p.CurrentVerticallyScrollable().map(|b| b.as_bool()).unwrap_or(false) || p.CurrentHorizontallyScrollable().map(|b| b.as_bool()).unwrap_or(false);
                if can {
                    return Some((p, role_name(e.CurrentControlType().map(|c| c.0).unwrap_or(0)), bstr(e.CurrentName())));
                }
            }
            el = walker.GetParentElement(&e).ok();
        }
    }
    None
}

/// (세로 %, 가로 %). 그 방향으로 굴릴 수 없으면 None (UIA 는 -1 을 낸다)
fn scroll_pos(p: &IUIAutomationScrollPattern) -> (Option<f64>, Option<f64>) {
    let fix = |v: windows::core::Result<f64>| v.ok().filter(|v| *v >= 0.0).map(|v| (v * 10.0).round() / 10.0);
    unsafe { (fix(p.CurrentVerticalScrollPercent()), fix(p.CurrentHorizontalScrollPercent())) }
}

fn bstr(r: windows::core::Result<BSTR>) -> String {
    r.map(|b| b.to_string()).unwrap_or_default()
}
//#endregion

impl Desktop for WindowsDesktop {
    fn read_text(&self, frame: &Frame, language: Option<&str>) -> Result<OcrOut, OpError> {
        win_extra::read_text(frame, language)
    }
    fn ocr_languages(&self) -> Vec<String> {
        win_extra::ocr_languages()
    }
    fn clipboard_get(&self) -> Result<Option<String>, OpError> {
        win_extra::clipboard_get()
    }
    fn clipboard_set(&self, text: &str) -> Result<(), OpError> {
        win_extra::clipboard_set(text)
    }
    fn launch(&self, args: LaunchArgs) -> OpResult {
        win_extra::launch(args)
    }
    fn recorder(&self, path: &str, w: i32, h: i32, fps: u32) -> Result<Box<dyn Recorder + Send>, OpError> {
        win_extra::recorder(path, w, h, fps)
    }
    fn info(&self) -> OpResult {
        let v = virtual_screen();
        let (dpi, awareness) = unsafe { (GetDpiForSystem(), GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()).0) };
        Ok(json!({
            "agentVersion": env!("CARGO_PKG_VERSION"),
            "protocol": xware_proto::PROTOCOL_VERSION,
            "os": "windows",
            // 게스트 에이전트 바이너리의 아키텍처다. 게스트 CPU 가 아니다(ARM64 위에서 x86_64 가 에뮬레이션으로 돈다)
            "agentArch": std::env::consts::ARCH,
            "elevated": elevated(),
            "screen": {
                "space": "physical pixels, origin at the top-left of the primary monitor",
                "primary": { "w": unsafe { GetSystemMetrics(SM_CXSCREEN) }, "h": unsafe { GetSystemMetrics(SM_CYSCREEN) } },
                "virtual": { "x": v.x, "y": v.y, "w": v.w, "h": v.h },
                "monitors": unsafe { GetSystemMetrics(SM_CMONITORS) },
                "systemDpi": dpi,
                "scale": dpi as f64 / 96.0,
                // 2 = per-monitor: 좌표가 배율로 접히지 않는다. 0·1 이면 좌표가 물리 픽셀이 아닐 수 있다
                "dpiAwareness": awareness,
            },
            "cursor": cursor(),
            "foreground": foreground_json(),
            "capture": win_capture::eye().backend().0,
        }))
    }

    fn windows(&self) -> OpResult {
        let mut list: Vec<HWND> = Vec::new();
        unsafe {
            EnumWindows(Some(collect_windows), LPARAM(&mut list as *mut _ as isize)).map_err(win_err)?;
        }
        let fg = unsafe { GetForegroundWindow() };
        // EnumWindows 는 앞에서 뒤로(Z 순서) 준다
        Ok(json!({ "windows": list.into_iter().map(|h| window_json(h, fg)).collect::<Vec<_>>(), "order": "front to back" }))
    }

    //#region 눈
    fn screen_rect(&self) -> Rect {
        win_capture::virtual_screen()
    }

    fn grab(&self, r: Rect) -> Result<Frame, OpError> {
        win_capture::eye().grab(r)
    }

    fn settle(&self, quiet_ms: u64, max_ms: u64, since: Instant) -> Settled {
        win_capture::eye().settle(quiet_ms, max_ms, since)
    }

    fn element_chain_at(&self, x: i32, y: i32) -> Vec<(&'static str, String)> {
        let mut chain = Vec::new();
        let Ok(automation) = uia() else { return chain };
        unsafe {
            let Ok(walker) = automation.ControlViewWalker() else { return chain };
            let mut el = automation.ElementFromPoint(POINT { x, y }).ok();
            // 글자·그림 같은 안쪽 조각이 잡히므로 몇 단계 위까지 본다
            for _ in 0..8 {
                let Some(e) = el else { break };
                chain.push((role_name(e.CurrentControlType().map(|c| c.0).unwrap_or(0)), bstr(e.CurrentName())));
                el = walker.GetParentElement(&e).ok();
            }
        }
        chain
    }

    fn capture_backend(&self) -> (String, Option<String>) {
        win_capture::eye().backend()
    }

    fn window(&self, id: Option<i64>) -> Option<Win> {
        let hwnd = match id {
            Some(h) => HWND(h as isize as *mut _),
            None => unsafe { GetForegroundWindow() },
        };
        if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return None;
        }
        Some(win_of(hwnd))
    }

    fn window_list(&self) -> Vec<Win> {
        let mut list: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(collect_windows), LPARAM(&mut list as *mut _ as isize));
        }
        list.into_iter().map(win_of).collect()
    }

    fn elements(&self, window: Option<i64>) -> Result<Elements, OpError> {
        let automation = uia()?;
        let win = self.window(window).ok_or_else(|| err("window_gone", "There is no such window. Call windows for the current list."))?;
        let hwnd = HWND(win.id as isize as *mut _);
        unsafe {
            let root = automation.ElementFromHandle(hwnd).map_err(|e| err("uia_failed", format!("ElementFromHandle: {e}")))?;
            // 속성을 한 번의 프로세스 간 호출로 묶어 온다 — 마디마다 따로 물으면 창 하나에 초가 든다
            let cache = automation.CreateCacheRequest().map_err(win_err)?;
            for p in [UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_BoundingRectanglePropertyId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId, UIA_HasKeyboardFocusPropertyId, UIA_IsPasswordPropertyId, UIA_AutomationIdPropertyId] {
                cache.AddProperty(p).map_err(win_err)?;
            }
            let all = root.FindAllBuildCache(TreeScope_Descendants, &automation.ControlViewCondition().map_err(win_err)?, &cache).map_err(|e| err("uia_failed", format!("FindAllBuildCache: {e}")))?;
            let total = all.Length().map_err(win_err)?;
            let mut items = Vec::with_capacity(total as usize);
            for i in 0..total {
                let Ok(el) = all.GetElement(i) else { continue };
                let r = el.CachedBoundingRectangle().unwrap_or_default();
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                items.push(Element {
                    role: role_name(el.CachedControlType().map(|c| c.0).unwrap_or(0)),
                    name: bstr(el.CachedName()),
                    rect: Rect { x: r.left, y: r.top, w, h },
                    disabled: !el.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(true),
                    focused: el.CachedHasKeyboardFocus().map(|b| b.as_bool()).unwrap_or(false),
                    password: el.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(false),
                    offscreen: el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) || w <= 0 || h <= 0,
                    id: bstr(el.CachedAutomationId()),
                });
            }
            Ok(Elements { window: win, nodes: total as u32, items })
        }
    }

    fn bench(&self) -> OpResult {
        let screen = win_capture::virtual_screen();
        let time = |f: &mut dyn FnMut()| {
            let t = Instant::now();
            f();
            t.elapsed().as_micros() as f64 / 1000.0
        };
        let (backend, why_not) = win_capture::eye().backend();
        // 첫 장은 길을 세우는 값이 섞이므로 버린다
        let _ = win_capture::eye().grab(screen);
        let eye: Vec<f64> = (0..5).map(|_| time(&mut || { let _ = win_capture::eye().grab(screen); })).collect();
        let gdi: Vec<f64> = (0..3).map(|_| time(&mut || { let _ = win_capture::gdi_grab(screen); })).collect();
        let small = Rect { x: screen.x, y: screen.y, w: 400.min(screen.w), h: 300.min(screen.h) };
        let gdi_small: Vec<f64> = (0..3).map(|_| time(&mut || { let _ = win_capture::gdi_grab(small); })).collect();
        let frame = win_capture::gdi_grab(screen)?;
        let other = win_capture::gdi_grab(screen)?;
        let w = 1280.min(frame.w);
        let h = (frame.h as i64 * w as i64 / frame.w as i64) as i32;
        let mut rgb = Vec::new();
        let downscale = time(&mut || rgb = crate::vision::to_rgb(&frame, w, h));
        let mut bytes = 0;
        let encode = time(&mut || {
            let mut out = Vec::new();
            let _ = jpeg_encoder::Encoder::new(&mut out, 72).encode(&rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb);
            bytes = out.len();
        });
        let diff = time(&mut || { let _ = crate::vision::diff_tiles(&frame, &other); });
        Ok(json!({
            "screen": { "w": screen.w, "h": screen.h },
            "agentArch": std::env::consts::ARCH,
            "backend": backend,
            "fasterBackendUnavailableBecause": why_not,
            "ms": {
                "grabFullThroughBackend": eye,
                "grabFullGdi": gdi,
                "grabFullGdiWithCaptureBlt": win_capture::gdi_grab_captureblt_ms(screen),
                "grab400x300Gdi": gdi_small,
                "downscaleTo1280": downscale,
                "jpegEncode1280": encode,
                "diffTwoFullFrames": diff,
            },
            "jpegBytes": bytes,
        }))
    }
    //#endregion

    fn focus(&self) -> OpResult {
        let automation = uia()?;
        unsafe {
            let el = match automation.GetFocusedElement() {
                Ok(el) => el,
                Err(e) => return Ok(json!({ "focused": null, "reason": format!("{e}"), "foreground": foreground_json() })),
            };
            let r = el.CurrentBoundingRectangle().unwrap_or_default();
            let role = role_name(el.CurrentControlType().map(|c| c.0).unwrap_or(0));
            // 값 패턴이 있고 읽기 전용이 아니면 글을 받는 칸이다
            let editable = el
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok()
                .and_then(|p| p.CurrentIsReadOnly().ok())
                .map(|ro| !ro.as_bool())
                .unwrap_or(false)
                || matches!(role, "edit" | "document");
            Ok(json!({
                "focused": {
                    "role": role,
                    "name": bstr(el.CurrentName()),
                    "rect": { "x": r.left, "y": r.top, "w": r.right - r.left, "h": r.bottom - r.top },
                    "editable": editable,
                    "password": el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false),
                    "framework": bstr(el.CurrentFrameworkId()),
                },
                "foreground": foreground_json(),
            }))
        }
    }

    fn pointer_move(&self, args: MoveArgs) -> OpResult {
        let sent = aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(20));
        Ok(json!({ "sent": sent, "cursor": cursor() }))
    }

    fn click(&self, args: ClickArgs) -> OpResult {
        let count = args.count.unwrap_or(1).clamp(1, 3);
        let (down, up, _) = button_flags(args.button);
        let before = unsafe { GetForegroundWindow() };
        let mut sent = aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(30));
        let landed = cursor();
        {
            let _mods = HeldModifiers::press(&args.modifiers)?;
            for i in 0..count {
                if i > 0 {
                    // 더블클릭 문턱(기본 500ms) 안쪽으로 넉넉히
                    std::thread::sleep(Duration::from_millis(60));
                }
                sent += send(&[mouse_input(down, 0, 0, 0)]);
                std::thread::sleep(Duration::from_millis(20));
                sent += send(&[mouse_input(up, 0, 0, 0)]);
            }
        }
        std::thread::sleep(Duration::from_millis(60));
        let after = unsafe { GetForegroundWindow() };
        Ok(json!({
            // 보낸 입력 사건 수. 기대값은 1(움직임) + 2 × count 다 — 모자라면 OS 가 일부를 받지 않았다
            "sent": sent,
            "expected": 1 + 2 * count as u32,
            // 누르기 직전에 커서가 **실제로** 있던 자리. 요청한 점과 다르면 좌표 공간이 어긋난 것이다
            "cursor": landed,
            "focused": focus_brief(),
            "foregroundChanged": before != after,
            "foreground": foreground_json(),
        }))
    }

    fn scroll(&self, args: ScrollArgs) -> OpResult {
        if args.dx == 0 && args.dy == 0 {
            return Err(err("nothing_to_scroll", "Give dy (positive scrolls down) or dx (positive scrolls right), in wheel notches."));
        }
        let mut sent = aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(30));
        let landed = cursor();
        // 굴리기 전에 그 점의 스크롤 상자와 위치를 잰다 — 「보냈다」가 아니라 「무엇이 얼마나 굴렀는가」를 답하려는 것
        let owner = scroll_owner(args.x, args.y);
        let before = owner.as_ref().map(|(p, _, _)| scroll_pos(p));
        // 눈금 하나씩 보낸다 — 한 번에 큰 값을 받지 않는 앱이 있다
        for _ in 0..args.dy.unsigned_abs().min(100) {
            sent += send(&[mouse_input(MOUSEEVENTF_WHEEL, 0, 0, -args.dy.signum() * WHEEL_DELTA as i32)]);
            std::thread::sleep(Duration::from_millis(8));
        }
        for _ in 0..args.dx.unsigned_abs().min(100) {
            sent += send(&[mouse_input(MOUSEEVENTF_HWHEEL, 0, 0, args.dx.signum() * WHEEL_DELTA as i32)]);
            std::thread::sleep(Duration::from_millis(8));
        }
        let mut out = json!({ "sent": sent, "cursor": landed });
        match (owner, before) {
            (Some((p, role, name)), Some(before)) => {
                // ★ 「같은 값 두 번」은 멎음의 증명이 아니다 — 부드러운 스크롤은 보간 도중에도 잠깐 같은 값을 낸다
                //   (실측: 0.12초 같은 값 뒤에 더 움직였다). 값이 SCROLL_QUIET 동안 그대로일 때만 멎었다고 한다
                const SCROLL_QUIET: Duration = Duration::from_millis(350);
                const SCROLL_MAX: Duration = Duration::from_millis(2000);
                let watch = Instant::now();
                let mut after = scroll_pos(&p);
                let mut same_since = Instant::now();
                let mut settled = false;
                while watch.elapsed() < SCROLL_MAX {
                    std::thread::sleep(Duration::from_millis(30));
                    let now = scroll_pos(&p);
                    if now != after {
                        after = now;
                        same_since = Instant::now();
                    } else if same_since.elapsed() >= SCROLL_QUIET {
                        settled = true;
                        break;
                    }
                }
                let moved = after != before;
                out["owner"] = json!({ "kind": "container", "role": role, "name": name, "before": { "verticalPercent": before.0, "horizontalPercent": before.1 }, "after": { "verticalPercent": after.0, "horizontalPercent": after.1 }, "moved": moved });
                out["scrolled"] = if moved { "container" } else { "none" }.into();
                out["settled"] = settled.into();
                if !settled {
                    out["note"] = "The position was still changing when measured, so after is a value in flight.".into();
                } else if !moved {
                    let end = |v: Option<f64>, d: i32| matches!(v, Some(p) if (d > 0 && p >= 99.9) || (d < 0 && p <= 0.1));
                    out["note"] = if end(after.0, args.dy) || end(after.1, args.dx) { "Nothing moved because this container is already at that end." } else { "The container under the pointer did not move. Something else may have taken the wheel (a nested or outer scroller): check after.screenChanged." }.into();
                }
            }
            _ => {
                // ★ 못 잰 것은 안 움직인 것과 다르다
                out["owner"] = json!({ "kind": "unknown", "reason": "Nothing at that point exposes a scroll position through accessibility (custom-drawn content, or a window of a higher-privilege process)." });
                out["scrolled"] = "unknown".into();
                out["note"] = "What scrolled was not measured, which is different from nothing scrolling: read after.screenChanged and after.changed in this result, or look at the screen, before rolling the same spot again.".into();
            }
        }
        Ok(out)
    }

    fn drag(&self, args: DragArgs) -> OpResult {
        let started = Instant::now();
        let steps = args.steps.unwrap_or(12).clamp(1, 200);
        let (down, up, vk) = button_flags(args.button);
        aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(40));
        let grabbed_at = cursor();
        let mods = HeldModifiers::press(&args.modifiers)?;
        send(&[mouse_input(down, 0, 0, 0)]);
        let mut held = HeldButton { up, vk, released: false };
        let press_started = Instant::now();
        // 길게 누르기 문턱: 이 동안에는 **아무것도 보내지 않는다**
        std::thread::sleep(Duration::from_millis(args.press_ms.unwrap_or(0).min(10_000)));
        let press_held_ms = press_started.elapsed().as_millis() as u64;
        for i in 1..=steps {
            let x = args.x + ((args.to_x - args.x) as i64 * i as i64 / steps as i64) as i32;
            let y = args.y + ((args.to_y - args.y) as i64 * i as i64 / steps as i64) as i32;
            move_to(x, y);
            std::thread::sleep(Duration::from_millis(12));
        }
        std::thread::sleep(Duration::from_millis(args.hold_ms.unwrap_or(0).min(10_000)));
        let dropped_at = cursor();
        let cleanup = held.release();
        drop(mods);
        Ok(json!({
            "grabbedAt": grabbed_at,
            "droppedAt": dropped_at,
            "steps": steps,
            "pressHeldMs": press_held_ms,
            // released = OS 가 단추가 올라왔다고 답했다. unconfirmed = 뗌을 보냈으나 아직 눌린 것으로 읽힌다
            "cleanup": cleanup,
            // 놓은 곳이 그것을 **받았는지**는 재지 못한다 — after.changed 와 화면이 말한다
            "accepted": "not measured: the release was sent at droppedAt; whether the target took the drop shows in after.changed or on screen",
            "elapsedMs": started.elapsed().as_millis() as u64,
            "foreground": foreground_json(),
        }))
    }

    fn type_text(&self, args: TypeArgs) -> OpResult {
        keyboard_reach()?;
        let started = Instant::now();
        let focus = self.focus().unwrap_or(Value::Null);
        let automation = uia().ok();
        let reader = automation.as_ref().and_then(FieldReader::focused);
        let length_before = reader.as_ref().and_then(|r| r.len());
        // ★ 실측(2026-11-27): 쉼 2ms 로 누름·뗌을 한 묶음에 보내니 `sent == expected` 인데도 메모장이
        //   글자를 흘리고 뒤섞었다("Ware 게스트 에이전트이" 가 사라지고 "123" 이 줄표가 되었다). 보낸 수는 증명이 아니다.
        let pause = Duration::from_millis(args.delay_ms.unwrap_or(8).min(200));
        let (mut sent, mut expected) = (0u32, 0u32);
        let mut units_typed = 0usize;
        //#region 받는 쪽이 따라오게 한다 — 쉼을 늘리지 않고 **들어갔는지 읽어 보고** 다음 글자로 간다
        // ★ 실측(2026-11-27): 갓 뜬 메모장에 곧바로 치면 5번에 4번 글이 깨졌다. 글자가 빠지는 것이 아니라
        //   **다른 글자로 바뀐다**(" XYZ 456 한글 tes" 가 공백과 t 로). 맞춤법 검사가 도는 순간부터 그랬다 —
        //   받는 창이 바빠 글쇠를 늦게 풀 때 유니코드 글쇠가 엉뚱한 글자로 풀리는 것으로 **보인다**(까닭은 확정하지 못했다).
        //   · 프로그램이 입력을 기다릴 때까지 기다리는 것(WaitForInputIdle)과 창에 빈 메시지를 보내 한 바퀴 돌게 하는 것은
        //     **듣지 않았다**(6번에 1번 온전 — 고치기 전과 같다).
        //   · 그래서 칸을 읽을 수 있으면 글자마다 **칸의 길이가 늘었는지 본 뒤에** 다음 글자를 보낸다.
        //     읽을 수 없는 칸(비밀번호·커스텀 드로잉)에서는 이 길이 없어 쉼(`delayMs`)에만 기댄다.
        let mut confirmed_len = length_before;
        let mut paced = 0u32;
        let mut pace_timeouts = 0u32;
        // 잇따라 세 번 늘지 않으면 이 칸은 길이로 따라갈 수 없는 칸이다(자동 완성·서식) — 쉼으로 물러선다
        let mut misses_in_a_row = 0u32;
        // 돌려주는 값: 0 = 칸을 읽을 수 없다(쉼에 기댄다) · 1 = 들어간 것을 보았다 · 2 = 250ms 안에 들어오지 않았다
        let mut wait_for_units = |units: usize| -> u8 {
            let (Some(r), Some(have)) = (reader.as_ref(), confirmed_len) else { return 0 };
            let want = have + units;
            let t = Instant::now();
            loop {
                match r.len() {
                    // 선택된 글을 덮어 치면 길이가 줄 수도 있다 — 그때는 지금 길이를 새 기준으로 삼는다
                    Some(n) if n >= want => {
                        confirmed_len = Some(n);
                        paced += 1;
                        misses_in_a_row = 0;
                        return 1;
                    }
                    // ★ 길이가 **달라졌으면** 글자는 들어간 것이다 — 선택된 글을 덮어 치면 길이가 준다(실측: "notepad" 가 골라진 칸에
                    //   "abc" 를 치니 8 → 1 이 되어 "늘지 않았다" 로 읽고 a 를 한 번 더 보내 "aabc" 가 되었다). 지금 길이를 새 기준으로 삼는다
                    Some(n) if n != have => {
                        confirmed_len = Some(n);
                        paced += 1;
                        misses_in_a_row = 0;
                        return 1;
                    }
                    // 길이가 그대로인 채 250ms 가 지났다 = 그 글자는 들어오지 않았다
                    Some(n) if t.elapsed() > Duration::from_millis(250) => {
                        pace_timeouts += 1;
                        misses_in_a_row += 1;
                        confirmed_len = if misses_in_a_row >= 3 { None } else { Some(n) };
                        return 2;
                    }
                    None => {
                        confirmed_len = None;
                        return 0;
                    }
                    _ => std::thread::sleep(Duration::from_millis(2)),
                }
            }
        };
        //#endregion
        let mut reading = false;
        let mut retyped = 0u32;
        // ★ 한 호출이 끝없이 치고 있지 않게 한다: 맥 쪽은 답을 기다리다 시한에 걸리고, 그러면 "들어갔는지 모른다" 가 되는데
        //   게스트 에이전트는 계속 치고 있게 된다. 예산이 차면 멈추고 **어디까지 쳤는지**를 말한다
        const BUDGET: Duration = Duration::from_secs(60);
        let mut chars_typed = 0usize;
        let mut stopped_early = false;
        let normalized = args.text.replace("\r\n", "\n");
        let total_chars = normalized.chars().count();
        for ch in normalized.chars() {
            if started.elapsed() > BUDGET {
                stopped_early = true;
                break;
            }
            chars_typed += 1;
            if ch == '\n' {
                // ★ 줄바꿈은 **Enter 글쇠**다. 한 줄 칸에서는 제출이 될 수 있다
                sent += send(&[vk_event(VK_RETURN, false, false)]);
                std::thread::sleep(pause);
                sent += send(&[vk_event(VK_RETURN, false, true)]);
                expected += 2;
            } else if ch == '\t' {
                sent += send(&[vk_event(VK_TAB, false, false)]);
                std::thread::sleep(pause);
                sent += send(&[vk_event(VK_TAB, false, true)]);
                expected += 2;
            } else {
                // 유니코드 주입: 자판 배열·한/영 상태와 무관하게 그 글자가 들어간다
                let mut units = [0u16; 2];
                for unit in ch.encode_utf16(&mut units).iter() {
                    sent += send(&[key_input(VIRTUAL_KEY(0), *unit, KEYEVENTF_UNICODE)]);
                    std::thread::sleep(pause);
                    sent += send(&[key_input(VIRTUAL_KEY(0), *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
                    expected += 2;
                    units_typed += 1;
                }
                let mut seen = wait_for_units(ch.len_utf16());
                if seen == 2 {
                    // ★ 실측: 8번에 1번, 글자 하나가 250ms 가 지나도 칸에 들어오지 않았다(흘려졌다). 들어오지 않은 것을
                    //   **읽어서 안** 것이므로 그 글자를 한 번만 다시 보낸다. 두 번은 하지 않는다 — 늦게 온 것이면 두 번 들어간다
                    for unit in ch.encode_utf16(&mut units).iter() {
                        send(&[key_input(VIRTUAL_KEY(0), *unit, KEYEVENTF_UNICODE)]);
                        std::thread::sleep(pause);
                        send(&[key_input(VIRTUAL_KEY(0), *unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
                    }
                    retyped += 1;
                    seen = wait_for_units(ch.len_utf16());
                }
                reading = seen != 0;
            }
            // 칸에서 확인하며 가는 동안에는 따로 쉬지 않는다 — 확인이 곧 속도 조절이다
            if !reading {
                std::thread::sleep(pause);
            }
        }
        std::thread::sleep(Duration::from_millis(120));
        let text_after = reader.as_ref().and_then(|r| r.read()).map(|b| b.to_string());
        let length_after = text_after.as_ref().map(|t| t.encode_utf16().count());
        // ★ 길이는 증명이 아니다: 깨진 그 실행도 길이는 47 로 **맞았다**(글자가 빠진 것이 아니라 바뀌었다).
        //   그래서 칸의 글에 친 글이 그대로 들어 있는지를 게스트 에이전트 안에서 견주어 참·거짓만 낸다.
        //   줄바꿈·탭이 섞인 글은 앱마다 다르게 담으므로(\r, \r\n, 칸 이동) 견주지 않는다
        let plain = !args.text.contains(['\n', '\r', '\t']);
        let text_found = text_after.as_ref().filter(|_| plain && !args.text.is_empty() && !stopped_early).map(|t| t.contains(args.text.as_str()));
        Ok(json!({
            "sent": sent,
            "expected": expected,
            // 치기 **전에** 글쇠가 가던 자리. editable false 면 글이 칸에 들어가지 않았을 수 있다
            "focusBefore": focus.get("focused").cloned().unwrap_or(Value::Null),
            // ★ 들어갔는지는 보낸 수가 아니라 **칸의 길이**로 본다(UTF-16 단위). null 은 못 읽었다는 뜻이다.
            //   lengthAfter - lengthBefore 가 typedUnits 와 다르면 글자가 흘렀거나, 선택된 글을 덮었거나, 앱이 자동으로 고친 것이다
            "typedUnits": units_typed,
            // 글자마다 칸의 길이가 늘기를 기다렸는가: paced = 그렇게 확인한 글자 수, paceTimeouts = 250ms 안에 늘지 않은 글자 수.
            // 둘 다 0 이면 칸을 읽을 수 없어 쉼에만 기댔다
            "paced": paced,
            "paceTimeouts": pace_timeouts,
            // 들어오지 않은 것을 보고 다시 보낸 글자 수
            "retyped": retyped,
            // 예산(60초)이 차서 멈췄으면 true — typedChars 글자까지 쳤고 나머지는 치지 않았다. 이어서 치려면 나머지를 다시 보낸다
            "stoppedEarly": stopped_early,
            "typedChars": chars_typed,
            "totalChars": total_chars,
            "lengthBefore": length_before,
            "lengthAfter": length_after,
            // true = 칸에 친 글이 그대로 있다. false = 없다(흘렀거나 바뀌었다). null = 견주지 못했다
            "textFound": text_found,
            "elapsedMs": started.elapsed().as_millis() as u64,
        }))
    }

    fn key(&self, args: KeyArgs) -> OpResult {
        keyboard_reach()?;
        let (vk, extended) = key_vk(&args.key)?;
        let count = args.count.unwrap_or(1).clamp(1, 200);
        let mut sent = 0u32;
        {
            let _mods = HeldModifiers::press(&args.modifiers)?;
            for _ in 0..count {
                sent += send(&[vk_event(vk, extended, false)]);
                std::thread::sleep(Duration::from_millis(12));
                sent += send(&[vk_event(vk, extended, true)]);
                std::thread::sleep(Duration::from_millis(12));
            }
        }
        std::thread::sleep(Duration::from_millis(40));
        // 글쇠가 간 자리를 함께 싣는다 — 따로 묻게 두면 묻지 않고, 엉뚱한 칸에 들어간 것이 드러나지 않는다
        Ok(json!({ "sent": sent, "expected": 2 * count, "focused": focus_brief(), "foreground": foreground_json() }))
    }

    fn window_set(&self, args: WindowSetArgs) -> OpResult {
        let hwnd = HWND(args.window as isize as *mut _);
        if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return Err(err("window_gone", "There is no such window. Call windows for the current list."));
        }
        let mut note: Option<&str> = None;
        unsafe {
            match args.action.as_str() {
                "front" => {
                    if IsIconic(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                    }
                    let _ = SetForegroundWindow(hwnd);
                    if GetForegroundWindow() != hwnd {
                        // 윈도우는 입력을 받지 않은 프로세스가 앞 창을 바꾸는 것을 막는다. Alt 를 한 번 누르면
                        // 우리가 "방금 입력을 받은" 쪽이 되어 풀린다(널리 쓰이는 길). 재어서 결과를 말한다
                        send(&[vk_event(VK_MENU, false, false)]);
                        let _ = SetForegroundWindow(hwnd);
                        send(&[vk_event(VK_MENU, false, true)]);
                        std::thread::sleep(Duration::from_millis(60));
                    }
                }
                "move" => {
                    // 내려가 있거나 화면을 가득 채운 창은 먼저 보통 크기로 되돌려야 자리와 크기가 먹는다
                    if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        std::thread::sleep(Duration::from_millis(80));
                    }
                    let mut r = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut r);
                    let (x, y) = (args.x.unwrap_or(r.left), args.y.unwrap_or(r.top));
                    let (w, h) = (args.w.unwrap_or(r.right - r.left), args.h.unwrap_or(r.bottom - r.top));
                    SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE).map_err(|e| err("window_refused", format!("Windows refused to move that window: {e}. A window that runs as administrator cannot be moved by a normal-privilege agent.")))?;
                }
                "minimize" => {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
                "maximize" => {
                    let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                }
                "restore" => {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                "close" => {
                    // 닫기 단추를 누른 것과 같다 — 앱이 "저장할까요" 를 물을 수 있고, 그러면 창은 남는다
                    PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).map_err(|e| err("window_refused", format!("{e}")))?;
                    note = Some("A close request was sent, as if the close button were clicked. The app may ask to save first, in which case the window is still there: read after.");
                }
                other => return Err(err("bad_args", format!("Unknown action {other:?}. Use front, move, minimize, maximize, restore or close."))),
            }
            std::thread::sleep(Duration::from_millis(120));
            let fg = GetForegroundWindow();
            let exists = IsWindow(Some(hwnd)).as_bool();
            let mut out = json!({
                "action": args.action,
                "exists": exists,
                // 한 뒤에 **재어 본** 모양이다 — 청한 값이 아니다(창마다 최소 크기가 있고, 보이지 않는 테두리가 붙는다)
                "window": if exists { window_json(hwnd, fg) } else { Value::Null },
                "maximized": exists && IsZoomed(hwnd).as_bool(),
            });
            if let Some(n) = note {
                out["note"] = n.into();
            }
            Ok(out)
        }
    }
}

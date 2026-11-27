//! 윈도우의 손 — GDI 캡처, SendInput, UI Automation(COM).
//!
//! 좌표는 전부 **물리 픽셀**이다. 프로세스를 per-monitor-v2 DPI 인식으로 세워 OS 가 좌표를
//! 배율로 접지 않게 한다. ⚠️ 배율 100% 에서만 재었다(2026-11-27) — 125%·150% 에서는 아직 모른다.

use std::mem::size_of;
use std::time::{Duration, Instant};

use base64::Engine as _;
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
use xware_proto::{Button, ClickArgs, DragArgs, KeyArgs, MoveArgs, ObserveArgs, OpError, ScreenshotArgs, ScrollArgs, TypeArgs};

use super::{Desktop, OpResult};

pub struct WindowsDesktop;

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}
fn win(e: windows::core::Error) -> OpError {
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

/// 초점이 있는 칸에 든 글. 못 읽으면 None. ★ 요원 **안에서** 견주는 데만 쓰고 밖으로 내보내지 않는다
fn focused_text(automation: &IUIAutomation) -> Option<String> {
    unsafe {
        let el = automation.GetFocusedElement().ok()?;
        if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
            return None;
        }
        if let Ok(p) = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
            if let Ok(t) = p.DocumentRange().and_then(|r| r.GetText(-1)) {
                return Some(t.to_string());
            }
        }
        el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok()?.CurrentValue().ok().map(|v| v.to_string())
    }
}

fn bstr(r: windows::core::Result<BSTR>) -> String {
    r.map(|b| b.to_string()).unwrap_or_default()
}
//#endregion

//#region 캡처 — GDI (⚠️ GPU 길인 DXGI Desktop Duplication 은 아직 없다)
struct Bitmap {
    w: i32,
    h: i32,
    /// 위에서 아래로, BGRA
    bgra: Vec<u8>,
}

fn capture(x: i32, y: i32, w: i32, h: i32) -> Result<Bitmap, OpError> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(err("capture_failed", "GetDC returned no device context. The session may be locked or have no desktop."));
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let blt = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
        let mut bgra = vec![0u8; (w as usize) * (h as usize) * 4];
        let lines = if blt.is_ok() { GetDIBits(mem, bmp, 0, h as u32, Some(bgra.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS) } else { 0 };
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if let Err(e) = blt {
            return Err(err("capture_failed", format!("BitBlt failed: {e}. The session may be locked, or a secure desktop (UAC) is showing.")));
        }
        if lines == 0 {
            return Err(err("capture_failed", "GetDIBits copied no lines."));
        }
        Ok(Bitmap { w, h, bgra })
    }
}

/// 넓이 평균으로 줄여 RGB 로 낸다 (가까운 점 뽑기는 작은 글자를 부순다)
fn downscale_rgb(src: &Bitmap, dw: i32, dh: i32) -> Vec<u8> {
    let (sw, sh) = (src.w as usize, src.h as usize);
    let (dw, dh) = (dw as usize, dh as usize);
    let mut out = vec![0u8; dw * dh * 3];
    for dy in 0..dh {
        let y0 = dy * sh / dh;
        let y1 = (((dy + 1) * sh).div_ceil(dh)).clamp(y0 + 1, sh);
        for dx in 0..dw {
            let x0 = dx * sw / dw;
            let x1 = (((dx + 1) * sw).div_ceil(dw)).clamp(x0 + 1, sw);
            let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
            for sy in y0..y1 {
                let row = sy * sw * 4;
                for sx in x0..x1 {
                    let p = row + sx * 4;
                    b += src.bgra[p] as u32;
                    g += src.bgra[p + 1] as u32;
                    r += src.bgra[p + 2] as u32;
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            let o = (dy * dw + dx) * 3;
            out[o] = (r / n) as u8;
            out[o + 1] = (g / n) as u8;
            out[o + 2] = (b / n) as u8;
        }
    }
    out
}
//#endregion

impl Desktop for WindowsDesktop {
    fn info(&self) -> OpResult {
        let v = virtual_screen();
        let (dpi, awareness) = unsafe { (GetDpiForSystem(), GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()).0) };
        Ok(json!({
            "agentVersion": env!("CARGO_PKG_VERSION"),
            "protocol": xware_proto::PROTOCOL_VERSION,
            "os": "windows",
            // 요원 바이너리의 아키텍처다. 게스트 CPU 가 아니다(ARM64 위에서 x86_64 가 에뮬레이션으로 돈다)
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
            "capture": "gdi",
        }))
    }

    fn windows(&self) -> OpResult {
        let mut list: Vec<HWND> = Vec::new();
        unsafe {
            EnumWindows(Some(collect_windows), LPARAM(&mut list as *mut _ as isize)).map_err(win)?;
        }
        let fg = unsafe { GetForegroundWindow() };
        // EnumWindows 는 앞에서 뒤로(Z 순서) 준다
        Ok(json!({ "windows": list.into_iter().map(|h| window_json(h, fg)).collect::<Vec<_>>(), "order": "front to back" }))
    }

    fn screenshot(&self, args: ScreenshotArgs) -> OpResult {
        let started = Instant::now();
        let v = virtual_screen();
        let (x, y, w, h) = match args.region {
            Some(r) => {
                // 화면 밖으로 나간 만큼은 잘라 낸다 — 잘랐으면 돌려주는 region 이 그것을 말한다
                let x0 = r.x.max(v.x);
                let y0 = r.y.max(v.y);
                let x1 = (r.x + r.w).min(v.x + v.w);
                let y1 = (r.y + r.h).min(v.y + v.h);
                if x1 <= x0 || y1 <= y0 {
                    return Err(err("region_off_screen", format!("The region does not overlap the screen, which is x {}..{} and y {}..{}.", v.x, v.x + v.w, v.y, v.y + v.h)));
                }
                (x0, y0, x1 - x0, y1 - y0)
            }
            None => (v.x, v.y, v.w, v.h),
        };
        let bmp = capture(x, y, w, h)?;
        let captured_ms = started.elapsed().as_millis() as u64;
        // 영역을 찍을 때는 기본으로 줄이지 않는다 — 작은 글자를 읽으려고 찍는 것이다
        let max_width = args.max_width.unwrap_or(if args.region.is_some() { w as u32 } else { 1280 }).clamp(64, 8192) as i32;
        let (iw, ih) = if w > max_width { (max_width, ((h as i64 * max_width as i64) / w as i64).max(1) as i32) } else { (w, h) };
        let rgb = downscale_rgb(&bmp, iw, ih);
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, args.quality.unwrap_or(72).clamp(20, 95))
            .encode(&rgb, iw as u16, ih as u16, jpeg_encoder::ColorType::Rgb)
            .map_err(|e| err("encode_failed", format!("{e}")))?;
        Ok(json!({
            "region": { "x": x, "y": y, "w": w, "h": h },
            "image": { "w": iw, "h": ih, "mimeType": "image/jpeg", "bytes": jpeg.len() },
            // 그림에서 읽은 점 (ix, iy) 의 화면 좌표 = region.x + ix * 이 값
            "screenPxPerImagePx": w as f64 / iw as f64,
            "cursor": cursor(),
            "captureMs": captured_ms,
            "elapsedMs": started.elapsed().as_millis() as u64,
            "data": base64::engine::general_purpose::STANDARD.encode(&jpeg),
        }))
    }

    fn observe(&self, args: ObserveArgs) -> OpResult {
        let started = Instant::now();
        let automation = uia()?;
        let fg = unsafe { GetForegroundWindow() };
        let hwnd = match args.window {
            Some(h) => HWND(h as isize as *mut _),
            None => fg,
        };
        if hwnd.0.is_null() || !unsafe { IsWindow(Some(hwnd)).as_bool() } {
            return Err(err("window_gone", "There is no such window. Call windows for the current list."));
        }
        let max = args.max_elements.unwrap_or(200).clamp(1, 2000);
        let words: Vec<String> = args.query.as_deref().unwrap_or("").split_whitespace().map(|w| w.to_lowercase()).collect();
        unsafe {
            let root = automation.ElementFromHandle(hwnd).map_err(|e| err("uia_failed", format!("ElementFromHandle: {e}")))?;
            // 속성을 한 번의 프로세스 간 호출로 묶어 온다 — 마디마다 따로 물으면 창 하나에 초가 든다
            let cache = automation.CreateCacheRequest().map_err(win)?;
            for p in [UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_BoundingRectanglePropertyId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId, UIA_HasKeyboardFocusPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_IsPasswordPropertyId, UIA_AutomationIdPropertyId] {
                cache.AddProperty(p).map_err(win)?;
            }
            let all = root.FindAllBuildCache(TreeScope_Descendants, &automation.ControlViewCondition().map_err(win)?, &cache).map_err(|e| err("uia_failed", format!("FindAllBuildCache: {e}")))?;
            let total = all.Length().map_err(win)?;
            let mut elements = Vec::new();
            let (mut offscreen, mut unnamed, mut matched) = (0u32, 0u32, 0u32);
            for i in 0..total {
                let Ok(el) = all.GetElement(i) else { continue };
                let r = el.CachedBoundingRectangle().unwrap_or_default();
                let (w, h) = (r.right - r.left, r.bottom - r.top);
                let off = el.CachedIsOffscreen().map(|b| b.as_bool()).unwrap_or(false) || w <= 0 || h <= 0;
                if off && !args.offscreen {
                    offscreen += 1;
                    continue;
                }
                let role = role_name(el.CachedControlType().map(|c| c.0).unwrap_or(0));
                let name = bstr(el.CachedName());
                // 이름 없는 틀(pane·group)은 소음이다 — 수만 센다
                if name.is_empty() && matches!(role, "pane" | "group" | "custom" | "separator" | "thumb" | "unknown" | "image" | "titlebar" | "scrollbar") {
                    unnamed += 1;
                    continue;
                }
                if !words.is_empty() {
                    let hay = format!("{role} {}", name.to_lowercase());
                    if !words.iter().all(|w| hay.contains(w.as_str())) {
                        continue;
                    }
                }
                matched += 1;
                if elements.len() >= max {
                    continue;
                }
                let mut e = json!({
                    "role": role,
                    "name": name,
                    "rect": { "x": r.left, "y": r.top, "w": w, "h": h },
                    // 눌러 볼 한가운데 — 화면 물리 픽셀이라 click 에 그대로 넣는다
                    "center": { "x": r.left + w / 2, "y": r.top + h / 2 },
                });
                let m = e.as_object_mut().unwrap();
                if !el.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(true) {
                    m.insert("disabled".into(), true.into());
                }
                if el.CachedHasKeyboardFocus().map(|b| b.as_bool()).unwrap_or(false) {
                    m.insert("focused".into(), true.into());
                }
                if el.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                    m.insert("password".into(), true.into());
                }
                if off {
                    m.insert("offscreen".into(), true.into());
                }
                let id = bstr(el.CachedAutomationId());
                if !id.is_empty() {
                    m.insert("id".into(), id.into());
                }
                elements.push(e);
            }
            Ok(json!({
                "window": window_json(hwnd, fg),
                "elements": elements,
                "counts": { "nodes": total, "listed": elements.len(), "matched": matched, "offscreenSkipped": offscreen, "unnamedSkipped": unnamed },
                "truncated": (matched as usize) > elements.len(),
                // ★ 재었다(2026-11-27): Chromium·Electron 은 누가 처음 물은 **뒤에야** 나무를 짓는다.
                //   그래서 이 값은 지금 이 순간의 스냅샷이고, 처음 읽은 것은 덜 찼을 수 있다.
                "snapshot": "A listing taken at this instant. Chromium and Electron windows build their tree only after the first query, so a first observe of such a window can be incomplete: observe again if what you see on screen is missing.",
                "elapsedMs": started.elapsed().as_millis() as u64,
            }))
        }
    }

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
        let sent = move_to(args.x, args.y);
        std::thread::sleep(Duration::from_millis(20));
        Ok(json!({ "sent": sent, "cursor": cursor() }))
    }

    fn click(&self, args: ClickArgs) -> OpResult {
        let count = args.count.unwrap_or(1).clamp(1, 3);
        let (down, up, _) = button_flags(args.button);
        let before = unsafe { GetForegroundWindow() };
        let mut sent = move_to(args.x, args.y);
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
            "foregroundChanged": before != after,
            "foreground": foreground_json(),
        }))
    }

    fn scroll(&self, args: ScrollArgs) -> OpResult {
        if args.dx == 0 && args.dy == 0 {
            return Err(err("nothing_to_scroll", "Give dy (positive scrolls down) or dx (positive scrolls right), in wheel notches."));
        }
        let mut sent = move_to(args.x, args.y);
        std::thread::sleep(Duration::from_millis(30));
        let landed = cursor();
        // 눈금 하나씩 보낸다 — 한 번에 큰 값을 받지 않는 앱이 있다
        for _ in 0..args.dy.unsigned_abs().min(100) {
            sent += send(&[mouse_input(MOUSEEVENTF_WHEEL, 0, 0, -args.dy.signum() * WHEEL_DELTA as i32)]);
            std::thread::sleep(Duration::from_millis(8));
        }
        for _ in 0..args.dx.unsigned_abs().min(100) {
            sent += send(&[mouse_input(MOUSEEVENTF_HWHEEL, 0, 0, args.dx.signum() * WHEEL_DELTA as i32)]);
            std::thread::sleep(Duration::from_millis(8));
        }
        // ⚠️ 무엇이 얼마나 굴렀는지는 요원이 알지 못한다 — 화면을 보아 확인한다
        Ok(json!({ "sent": sent, "cursor": landed, "moved": "not measured: take a screenshot or observe to see what scrolled" }))
    }

    fn drag(&self, args: DragArgs) -> OpResult {
        let started = Instant::now();
        let steps = args.steps.unwrap_or(12).clamp(1, 200);
        let (down, up, vk) = button_flags(args.button);
        move_to(args.x, args.y);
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
            "elapsedMs": started.elapsed().as_millis() as u64,
            "foreground": foreground_json(),
        }))
    }

    fn type_text(&self, args: TypeArgs) -> OpResult {
        let started = Instant::now();
        let focus = self.focus().unwrap_or(Value::Null);
        let automation = uia().ok();
        let length_before = automation.as_ref().and_then(focused_text).map(|t| t.encode_utf16().count());
        // ★ 실측(2026-11-27): 쉼 2ms 로 누름·뗌을 한 묶음에 보내니 `sent == expected` 인데도 메모장이
        //   글자를 흘리고 뒤섞었다("Ware 요원이" 가 사라지고 "123" 이 줄표가 되었다). 보낸 수는 증명이 아니다.
        let pause = Duration::from_millis(args.delay_ms.unwrap_or(8).min(200));
        let (mut sent, mut expected) = (0u32, 0u32);
        let mut units_typed = 0usize;
        for ch in args.text.replace("\r\n", "\n").chars() {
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
            }
            std::thread::sleep(pause);
        }
        std::thread::sleep(Duration::from_millis(120));
        let text_after = automation.as_ref().and_then(focused_text);
        let length_after = text_after.as_ref().map(|t| t.encode_utf16().count());
        // ★ 길이는 증명이 아니다: 깨진 그 실행도 길이는 47 로 **맞았다**(글자가 빠진 것이 아니라 바뀌었다).
        //   그래서 칸의 글에 친 글이 그대로 들어 있는지를 요원 안에서 견주어 참·거짓만 낸다.
        //   줄바꿈·탭이 섞인 글은 앱마다 다르게 담으므로(\r, \r\n, 칸 이동) 견주지 않는다
        let plain = !args.text.contains(['\n', '\r', '\t']);
        let text_found = text_after.as_ref().filter(|_| plain && !args.text.is_empty()).map(|t| t.contains(args.text.as_str()));
        Ok(json!({
            "sent": sent,
            "expected": expected,
            // 치기 **전에** 글쇠가 가던 자리. editable false 면 글이 칸에 들어가지 않았을 수 있다
            "focusBefore": focus.get("focused").cloned().unwrap_or(Value::Null),
            // ★ 들어갔는지는 보낸 수가 아니라 **칸의 길이**로 본다(UTF-16 단위). null 은 못 읽었다는 뜻이다.
            //   lengthAfter - lengthBefore 가 typedUnits 와 다르면 글자가 흘렀거나, 선택된 글을 덮었거나, 앱이 자동으로 고친 것이다
            "typedUnits": units_typed,
            "lengthBefore": length_before,
            "lengthAfter": length_after,
            // true = 칸에 친 글이 그대로 있다. false = 없다(흘렀거나 바뀌었다). null = 견주지 못했다
            "textFound": text_found,
            "elapsedMs": started.elapsed().as_millis() as u64,
        }))
    }

    fn key(&self, args: KeyArgs) -> OpResult {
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
        Ok(json!({ "sent": sent, "expected": 2 * count, "foreground": foreground_json() }))
    }
}

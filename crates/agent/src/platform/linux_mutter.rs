//! Wayland 위의 GNOME — Mutter 의 원격 제어 D-Bus 인터페이스로 포인터와 키보드를 넣는다.
//!
//! 실측(2026-11-28, Ubuntu 26.04 · GNOME Shell 50.1 · Wayland): 세션 버스의 `org.gnome.Mutter.RemoteDesktop` 에
//! 세션을 만들고 `org.gnome.Mutter.ScreenCast` 의 모니터 스트림을 묶으면, 권한 창 없이 절대 좌표 포인터·버튼·keysym 글쇠가 들어갔다.
//! 세션은 **만든 D-Bus 연결이 살아 있는 동안만** 산다 — 그래서 에이전트가 연결을 쥐고 있다.
//!
//! 눈은 아직 없다: 화면은 PipeWire 스트림으로만 나오고 그것을 받는 코드를 넣지 않았다. `grab` 은 `capture_failed` 를 내고,
//! 맥 쪽이 그 이름을 보고 호스트에서 찍는다(실측 0.3초). 창 목록·접근성 나무·OCR·클립보드·녹화도 없다.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use xware_proto::{Button, ClickArgs, DragArgs, KeyArgs, LaunchArgs, MoveArgs, OpError, Rect, ScrollArgs, TypeArgs, WindowSetArgs};
use zbus::blocking::Connection;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Value as ZValue};

use super::{Desktop, Elements, OcrOut, OpResult, Recorder, Win};
use crate::vision::{Frame, Settled};

const RD: &str = "org.gnome.Mutter.RemoteDesktop";
const RD_PATH: &str = "/org/gnome/Mutter/RemoteDesktop";
const RD_SESSION: &str = "org.gnome.Mutter.RemoteDesktop.Session";
const SC: &str = "org.gnome.Mutter.ScreenCast";
const SC_PATH: &str = "/org/gnome/Mutter/ScreenCast";
const SC_SESSION: &str = "org.gnome.Mutter.ScreenCast.Session";
const PROPS: &str = "org.freedesktop.DBus.Properties";
// evdev 버튼 번호
const BTN_LEFT: i32 = 272;
const BTN_RIGHT: i32 = 273;
const BTN_MIDDLE: i32 = 274;

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}
fn derr(e: impl std::fmt::Display) -> OpError {
    err("input_failed", format!("The GNOME remote desktop interface refused the request: {e}"))
}

#[derive(Clone)]
struct Session {
    rd: OwnedObjectPath,
    stream: OwnedObjectPath,
}

pub struct MutterDesktop {
    conn: Connection,
    session: Mutex<Option<Session>>,
    size: (i32, i32),
    /// 마지막으로 보낸 포인터 자리 — Mutter 는 지금 자리를 돌려주지 않는다
    cursor: Mutex<(i32, i32)>,
}

impl MutterDesktop {
    pub fn new() -> Result<Self, OpError> {
        let conn = Connection::session().map_err(|e| err("no_session_bus", format!("Could not reach the D-Bus session bus (is this running inside the desktop session?): {e}")))?;
        let me = Self { conn, session: Mutex::new(None), size: screen_size(), cursor: Mutex::new((0, 0)) };
        me.ensure()?;
        Ok(me)
    }

    //#region 세션 — 없거나 죽었으면 새로 만든다
    fn open(&self) -> Result<Session, OpError> {
        let rd: OwnedObjectPath = self.conn.call_method(Some(RD), RD_PATH, Some(RD), "CreateSession", &()).map_err(derr)?.body().deserialize().map_err(derr)?;
        let id: OwnedValue = self.conn.call_method(Some(RD), rd.as_str(), Some(PROPS), "Get", &(RD_SESSION, "SessionId")).map_err(derr)?.body().deserialize().map_err(derr)?;
        let id = String::try_from(id).map_err(derr)?;
        let mut opts: HashMap<&str, ZValue> = HashMap::new();
        opts.insert("remote-desktop-session-id", ZValue::from(id));
        let sc: OwnedObjectPath = self.conn.call_method(Some(SC), SC_PATH, Some(SC), "CreateSession", &(opts,)).map_err(derr)?.body().deserialize().map_err(derr)?;
        // 절대 좌표 포인터는 「어느 화면 위의 좌표인가」를 스트림으로 말한다. 빈 이름 = 주 모니터
        let mut rec: HashMap<&str, ZValue> = HashMap::new();
        rec.insert("cursor-mode", ZValue::from(1u32));
        let stream: OwnedObjectPath = self.conn.call_method(Some(SC), sc.as_str(), Some(SC_SESSION), "RecordMonitor", &("", rec)).map_err(derr)?.body().deserialize().map_err(derr)?;
        self.conn.call_method(Some(RD), rd.as_str(), Some(RD_SESSION), "Start", &()).map_err(derr)?;
        Ok(Session { rd, stream })
    }

    fn ensure(&self) -> Result<Session, OpError> {
        let mut guard = self.session.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_none() {
            *guard = Some(self.open()?);
        }
        Ok(guard.clone().unwrap())
    }

    /// 세션에 한 마디 보낸다. 세션이 죽어 있으면(화면 잠금·다른 원격 세션이 밀어냄) 한 번 새로 만들어 다시 보낸다 —
    /// 죽은 세션에 보낸 것은 들어가지 않았으므로 되풀이해도 두 번 들어가지 않는다
    fn send<B: serde::Serialize + DynamicType>(&self, method: &str, body: impl Fn(&Session) -> B) -> Result<(), OpError> {
        let s = self.ensure()?;
        if self.conn.call_method(Some(RD), s.rd.as_str(), Some(RD_SESSION), method, &body(&s)).is_ok() {
            return Ok(());
        }
        *self.session.lock().unwrap_or_else(|p| p.into_inner()) = None;
        let s = self.ensure()?;
        self.conn.call_method(Some(RD), s.rd.as_str(), Some(RD_SESSION), method, &body(&s)).map(|_| ()).map_err(derr)
    }
    //#endregion

    //#region 낱 동작
    fn aim(&self, x: i32, y: i32) -> Result<(), OpError> {
        self.send("NotifyPointerMotionAbsolute", |s| (s.stream.as_str().to_string(), x as f64, y as f64))?;
        *self.cursor.lock().unwrap_or_else(|p| p.into_inner()) = (x, y);
        Ok(())
    }
    fn button(&self, b: Button, down: bool) -> Result<(), OpError> {
        let code = match b {
            Button::Left => BTN_LEFT,
            Button::Right => BTN_RIGHT,
            Button::Middle => BTN_MIDDLE,
        };
        self.send("NotifyPointerButton", |_| (code, down))
    }
    fn keysym(&self, sym: u32, down: bool) -> Result<(), OpError> {
        self.send("NotifyKeyboardKeysym", |_| (sym, down))
    }
    fn tap(&self, sym: u32, pause: Duration) -> Result<(), OpError> {
        self.keysym(sym, true)?;
        std::thread::sleep(pause);
        let r = self.keysym(sym, false);
        std::thread::sleep(pause);
        r
    }
    fn hold(&self, modifiers: &[String]) -> Result<Vec<u32>, OpError> {
        let mut held = Vec::new();
        for m in modifiers {
            let sym = match m.to_lowercase().as_str() {
                "ctrl" | "control" => 0xffe3,
                "shift" => 0xffe1,
                "alt" => 0xffe9,
                "win" | "super" | "meta" => 0xffeb,
                other => {
                    self.release(held);
                    return Err(err("bad_args", format!("Unknown modifier {other:?}. Use ctrl, shift, alt or win.")));
                }
            };
            if let Err(e) = self.keysym(sym, true) {
                self.release(held);
                return Err(e);
            }
            held.push(sym);
        }
        Ok(held)
    }
    fn release(&self, held: Vec<u32>) {
        for sym in held.into_iter().rev() {
            let _ = self.keysym(sym, false);
        }
    }
    fn cursor(&self) -> Value {
        let (x, y) = *self.cursor.lock().unwrap_or_else(|p| p.into_inner());
        json!({ "x": x, "y": y, "note": "the last position this agent sent; GNOME does not report the pointer back" })
    }
    //#endregion
}

/// 화면 크기. Mutter 에게 묻는 길(DisplayConfig)은 서명이 길어, 커널이 적어 둔 것을 읽는다. 모르면 (0, 0)
fn screen_size() -> (i32, i32) {
    if let Ok(text) = std::fs::read_to_string("/sys/class/graphics/fb0/virtual_size") {
        let mut it = text.trim().split(',').filter_map(|p| p.trim().parse::<i32>().ok());
        if let (Some(w), Some(h)) = (it.next(), it.next()) {
            return (w, h);
        }
    }
    if let Ok(dirs) = std::fs::read_dir("/sys/class/drm") {
        for d in dirs.flatten() {
            if std::fs::read_to_string(d.path().join("status")).map(|s| s.trim() == "connected").unwrap_or(false) {
                if let Some((w, h)) = std::fs::read_to_string(d.path().join("modes")).ok().and_then(|m| m.lines().next().and_then(|l| l.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok()?))))) {
                    return (w, h);
                }
            }
        }
    }
    (0, 0)
}

fn keysym_for_name(name: &str) -> Option<u32> {
    let n = name.to_lowercase();
    Some(match n.as_str() {
        "enter" | "return" => 0xff0d,
        "tab" => 0xff09,
        "escape" | "esc" => 0xff1b,
        "backspace" => 0xff08,
        "delete" | "del" => 0xffff,
        "insert" => 0xff63,
        "space" => 0x20,
        "up" => 0xff52,
        "down" => 0xff54,
        "left" => 0xff51,
        "right" => 0xff53,
        "home" => 0xff50,
        "end" => 0xff57,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "win" | "super" | "meta" => 0xffeb,
        "apps" | "menu" => 0xff67,
        "printscreen" => 0xff61,
        "capslock" => 0xffe5,
        "hangul" => 0xff31,
        "hanja" => 0xff34,
        _ => {
            if let Some(f) = n.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()).filter(|f| (1..=24).contains(f)) {
                return Some(0xffbe + f - 1);
            }
            let mut chars = n.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => c as u32,
                _ => return None,
            }
        }
    })
}

const NO_EYES: &str = "This agent cannot capture the screen on Wayland yet. X Ware takes the picture from the Mac instead (screenshot does this by itself).";

impl Desktop for MutterDesktop {
    fn info(&self) -> OpResult {
        Ok(json!({
            "agentVersion": env!("CARGO_PKG_VERSION"),
            "protocol": xware_proto::PROTOCOL_VERSION,
            "os": "linux",
            "agentArch": std::env::consts::ARCH,
            "session": "wayland (GNOME)",
            "screen": { "space": "pixels of the primary monitor, origin at the top-left", "primary": { "w": self.size.0, "h": self.size.1 }, "virtual": { "x": 0, "y": 0, "w": self.size.0, "h": self.size.1 }, "scale": 1.0 },
            "cursor": self.cursor(),
            "foreground": null,
            "capture": "none (the Mac captures the screen from outside)",
            "input": "GNOME remote desktop interface",
            "missing": ["screen capture inside the guest (screenshot comes from the Mac, about 0.3 s)", "window list and window_set", "accessibility tree (scene and observe return nothing)", "OCR", "clipboard", "recording", "watching the screen after a gesture (after.measured is false)"],
        }))
    }

    fn windows(&self) -> OpResult {
        Ok(json!({ "order": "front to back", "windows": [], "note": "The window list is not available on Wayland: GNOME does not expose other programs' windows to this agent." }))
    }

    fn screen_rect(&self) -> Rect {
        Rect { x: 0, y: 0, w: self.size.0, h: self.size.1 }
    }

    fn grab(&self, _r: Rect) -> Result<Frame, OpError> {
        Err(err("capture_failed", NO_EYES))
    }

    fn settle(&self, _quiet_ms: u64, _max_ms: u64, _since: Instant) -> Settled {
        // 볼 수 없으니 지켜보지 못했다고 말한다 — 「안 바뀌었다」가 아니다
        Settled { settled: false, changed: Vec::new(), ambient: Vec::new(), frames: 0, waited_ms: 0, measured: false, covers_gesture: false }
    }

    fn element_chain_at(&self, _x: i32, _y: i32) -> Vec<(&'static str, String)> {
        Vec::new()
    }

    fn capture_backend(&self) -> (String, Option<String>) {
        ("none".into(), Some(NO_EYES.into()))
    }

    fn window(&self, _id: Option<i64>) -> Option<Win> {
        None
    }

    fn window_list(&self) -> Vec<Win> {
        Vec::new()
    }

    fn elements(&self, _window: Option<i64>) -> Result<Elements, OpError> {
        Err(err("unsupported", "The accessibility tree is not implemented for Linux guests yet. Look at a screenshot and click by coordinates."))
    }

    fn bench(&self) -> OpResult {
        Ok(json!({ "capture": "none", "note": NO_EYES }))
    }

    fn focus(&self) -> OpResult {
        Ok(json!({ "focused": null, "note": "Keyboard focus cannot be read on Linux guests yet." }))
    }

    fn pointer_move(&self, args: MoveArgs) -> OpResult {
        self.aim(args.x, args.y)?;
        Ok(json!({ "cursor": self.cursor() }))
    }

    fn click(&self, args: ClickArgs) -> OpResult {
        self.aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(40));
        let held = self.hold(&args.modifiers)?;
        let count = args.count.unwrap_or(1).clamp(1, 3);
        let mut r = Ok(());
        for _ in 0..count {
            r = self.button(args.button, true);
            std::thread::sleep(Duration::from_millis(25));
            // 누른 것은 반드시 뗀다 — 앞의 것이 실패했어도
            let up = self.button(args.button, false);
            if r.is_ok() {
                r = up;
            }
            if r.is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(45));
        }
        self.release(held);
        r?;
        Ok(json!({ "cursor": self.cursor(), "clicks": count, "foregroundChanged": null, "foreground": null }))
    }

    fn scroll(&self, args: ScrollArgs) -> OpResult {
        if args.dx == 0 && args.dy == 0 {
            return Err(err("nothing_to_scroll", "Give dy (positive scrolls down) or dx (positive scrolls right), in wheel notches."));
        }
        self.aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(30));
        // 축 0 = 세로, 1 = 가로. 한 번에 한 눈금씩 — 한꺼번에 큰 수를 주면 앱이 한 번으로 읽는 일이 있다
        for (axis, n) in [(0u32, args.dy), (1u32, args.dx)] {
            for _ in 0..n.unsigned_abs().min(100) {
                self.send("NotifyPointerAxisDiscrete", |_| (axis, n.signum()))?;
                std::thread::sleep(Duration::from_millis(12));
            }
        }
        Ok(json!({ "cursor": self.cursor(), "dy": args.dy, "dx": args.dx, "scrolled": "unknown", "owner": { "kind": "unknown" } }))
    }

    fn drag(&self, args: DragArgs) -> OpResult {
        let started = Instant::now();
        self.aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(40));
        let held = self.hold(&args.modifiers)?;
        if let Err(e) = self.button(args.button, true) {
            self.release(held);
            return Err(e);
        }
        std::thread::sleep(Duration::from_millis(args.press_ms.unwrap_or(60).min(10_000)));
        let steps = args.steps.unwrap_or(12).clamp(1, 200) as i32;
        let mut moved = Ok(());
        for i in 1..=steps {
            moved = self.aim(args.x + (args.to_x - args.x) * i / steps, args.y + (args.to_y - args.y) * i / steps);
            if moved.is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        std::thread::sleep(Duration::from_millis(args.hold_ms.unwrap_or(40).min(10_000)));
        // 버튼은 무슨 일이 있어도 뗀다
        let up = self.button(args.button, false);
        self.release(held);
        moved?;
        Ok(json!({ "cursor": self.cursor(), "steps": steps, "elapsedMs": started.elapsed().as_millis() as u64, "cleanup": if up.is_ok() { "released" } else { "unconfirmed" }, "accepted": null }))
    }

    fn type_text(&self, args: TypeArgs) -> OpResult {
        let pause = Duration::from_millis(args.delay_ms.unwrap_or(8).clamp(1, 200));
        let mut typed = 0;
        let mut unicode = 0;
        for c in args.text.chars().take(5000) {
            // 줄바꿈·탭은 글쇠로, 라틴-1 은 keysym 그대로
            let sym = match c {
                '\n' => 0xff0d,
                '\t' => 0xff09,
                c if (c as u32) < 0x100 => c as u32,
                c => {
                    // 그 밖의 글자(한글 등): 실측(2026-11-28) — 유니코드 keysym 은 자판 배열에 없어 Mutter 가 버렸다.
                    //   입력기(IBus)의 유니코드 입력으로 넣는다: Ctrl+Shift+U, 16진 코드, 빈칸
                    let held = self.hold(&["ctrl".into(), "shift".into()])?;
                    let r = self.tap(0x75, pause);
                    self.release(held);
                    r?;
                    // 실측: 간격 30ms 로는 잇달아 넣을 때 네 글자 중 하나가 16진 글자 그대로 찍혔다 — 입력기가 상태를 바꿀 틈을 준다
                    std::thread::sleep(Duration::from_millis(90));
                    for d in format!("{:x}", c as u32).chars() {
                        self.tap(d as u32, pause)?;
                    }
                    std::thread::sleep(Duration::from_millis(40));
                    self.tap(0x20, pause)?;
                    std::thread::sleep(Duration::from_millis(160));
                    unicode += 1;
                    typed += 1;
                    continue;
                }
            };
            self.tap(sym, pause)?;
            typed += 1;
        }
        Ok(json!({ "typedChars": typed, "expectedChars": args.text.chars().count(), "textFound": null, "unicodeChars": unicode, "note": if unicode > 0 { "Sent, not confirmed. Characters outside Latin-1 (such as Korean) were entered through the input method's Unicode entry (Ctrl+Shift+U, code, space), which works in GTK and most desktop apps but not everywhere: look at the screen." } else { "Sent, not confirmed: the field's text is not read back on Linux yet. Look at the screen." } }))
    }

    fn key(&self, args: KeyArgs) -> OpResult {
        let sym = keysym_for_name(&args.key).ok_or_else(|| err("bad_args", format!("Unknown key {:?}.", args.key)))?;
        let count = args.count.unwrap_or(1).clamp(1, 200);
        let held = self.hold(&args.modifiers)?;
        let mut r = Ok(());
        for _ in 0..count {
            r = self.tap(sym, Duration::from_millis(12));
            if r.is_err() {
                break;
            }
        }
        self.release(held);
        r?;
        Ok(json!({ "sent": 2 * count, "expected": 2 * count, "focused": null, "foreground": null }))
    }

    fn window_set(&self, _args: WindowSetArgs) -> OpResult {
        Err(err("unsupported", "Arranging windows is not available on Wayland: GNOME does not let this agent move other programs' windows. Use the keyboard (for example win+up to maximize) or drag the title bar."))
    }

    fn read_text(&self, _frame: &Frame, _language: Option<&str>) -> Result<OcrOut, OpError> {
        Err(err("unsupported", "OCR is not implemented for Linux guests yet."))
    }
    fn ocr_languages(&self) -> Vec<String> {
        Vec::new()
    }
    fn clipboard_get(&self) -> Result<Option<String>, OpError> {
        Err(err("unsupported", "Clipboard access is not implemented for Linux guests yet."))
    }
    fn clipboard_set(&self, _text: &str) -> Result<(), OpError> {
        Err(err("unsupported", "Clipboard access is not implemented for Linux guests yet."))
    }

    fn launch(&self, args: LaunchArgs) -> OpResult {
        super::linux::launch(args)
    }

    fn recorder(&self, _path: &str, _w: i32, _h: i32, _fps: u32) -> Result<Box<dyn Recorder + Send>, OpError> {
        Err(err("unsupported", "Screen recording is not implemented for Linux guests yet."))
    }
}

//! 리눅스(X11) 의 손 — XGetImage 캡처, XTEST 입력, EWMH 창 목록.
//!
//! ⚠️ 첫 판이다. **X11 세션에서만** 돈다(Wayland 는 다른 프로그램의 화면·입력을 막는다 — Ubuntu 는
//! 로그인 화면에서 "Ubuntu on Xorg" 를 골라야 한다). 접근성 나무(AT-SPI)·OCR·클립보드·녹화는 아직 없다:
//! 그래서 `scene` 은 번호를 내지 못하고, 스크린샷과 좌표로 간다. 측정은 Docker 안의 Xvfb + openbox 에서만 했다.
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use x11rb::connection::Connection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::protocol::xproto::{AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, ImageFormat, Window};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use xware_proto::{Button, ClickArgs, DragArgs, KeyArgs, LaunchArgs, MoveArgs, OpError, Rect, ScrollArgs, TypeArgs, WindowSetArgs};

use super::{Desktop, Elements, OcrOut, OpResult, Recorder, Win};
use crate::vision::{self, Frame, Motion, Settled};

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}
fn xerr(e: impl std::fmt::Display) -> OpError {
    err("os_error", format!("X11: {e}"))
}

pub struct LinuxDesktop {
    conn: RustConnection,
    root: Window,
    w: i32,
    h: i32,
}

/// 호출을 넘어 이어지는 눈의 기억: 마지막으로 본 장과 칸마다의 움직임 내력
struct Eye {
    last: Option<Frame>,
    motion: Motion,
}
static EYE: Mutex<Option<Eye>> = Mutex::new(None);

// XTEST 사건 종류 (X 프로토콜의 사건 번호)
const KEY_PRESS: u8 = 2;
const KEY_RELEASE: u8 = 3;
const BUTTON_PRESS: u8 = 4;
const BUTTON_RELEASE: u8 = 5;
const MOTION: u8 = 6;

impl LinuxDesktop {
    pub fn new() -> Result<Self, OpError> {
        if std::env::var("WAYLAND_DISPLAY").is_ok() && std::env::var("DISPLAY").is_err() {
            return Err(err("wayland_session", "This desktop session is Wayland, which does not let one program see or drive others. Log out and choose an X11 session (on Ubuntu: \"Ubuntu on Xorg\" from the gear on the sign-in screen)."));
        }
        let (conn, screen) = x11rb::connect(None).map_err(|e| err("no_display", format!("Could not connect to the X display ({e}). The agent must run inside the logged-in desktop session, with DISPLAY set.")))?;
        let s = &conn.setup().roots[screen];
        let (root, w, h) = (s.root, s.width_in_pixels as i32, s.height_in_pixels as i32);
        Ok(Self { conn, root, w, h })
    }

    fn atom(&self, name: &str) -> u32 {
        self.conn.intern_atom(false, name.as_bytes()).ok().and_then(|c| c.reply().ok()).map(|r| r.atom).unwrap_or(0)
    }

    fn prop(&self, win: Window, name: &str) -> Option<Vec<u8>> {
        let r = self.conn.get_property(false, win, self.atom(name), AtomEnum::ANY, 0, 1 << 20).ok()?.reply().ok()?;
        (!r.value.is_empty()).then_some(r.value)
    }
    fn prop_u32(&self, win: Window, name: &str) -> Vec<u32> {
        self.prop(win, name).map(|v| v.chunks_exact(4).map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]])).collect()).unwrap_or_default()
    }

    fn active(&self) -> Option<Window> {
        self.prop_u32(self.root, "_NET_ACTIVE_WINDOW").first().copied().filter(|w| *w != 0)
    }

    fn win(&self, id: Window) -> Option<Win> {
        let g = self.conn.get_geometry(id).ok()?.reply().ok()?;
        let t = self.conn.translate_coordinates(id, self.root, 0, 0).ok()?.reply().ok()?;
        let title = self.prop(id, "_NET_WM_NAME").or_else(|| self.prop(id, "WM_NAME")).map(|v| String::from_utf8_lossy(&v).to_string()).unwrap_or_default();
        let process = self.prop_u32(id, "_NET_WM_PID").first().and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()).map(|s| s.trim().to_string());
        Some(Win { id: id as i64, title, process, rect: Rect { x: t.dst_x as i32, y: t.dst_y as i32, w: g.width as i32, h: g.height as i32 } })
    }

    /// 앞에서 뒤로. 창 관리자가 EWMH 를 지원해야 한다(GNOME·KDE·Xfce·openbox 는 한다)
    fn stacking(&self) -> Vec<Window> {
        let mut list = self.prop_u32(self.root, "_NET_CLIENT_LIST_STACKING");
        if list.is_empty() {
            list = self.prop_u32(self.root, "_NET_CLIENT_LIST");
        }
        list.reverse();
        list
    }

    fn win_json(&self, id: Window) -> Value {
        match self.win(id) {
            Some(w) => json!({ "window": w.id, "title": w.title, "process": w.process, "rect": { "x": w.rect.x, "y": w.rect.y, "w": w.rect.w, "h": w.rect.h }, "foreground": self.active() == Some(id) }),
            None => Value::Null,
        }
    }

    fn pointer(&self) -> (i32, i32) {
        self.conn.query_pointer(self.root).ok().and_then(|c| c.reply().ok()).map(|r| (r.root_x as i32, r.root_y as i32)).unwrap_or((-1, -1))
    }

    fn fake(&self, kind: u8, detail: u8, x: i32, y: i32) -> Result<(), OpError> {
        self.conn.xtest_fake_input(kind, detail, 0, self.root, x as i16, y as i16, 0).map_err(xerr)?;
        self.conn.flush().map_err(xerr)
    }

    /// 커서를 옮기고 **정말 갔는지** 본다
    fn aim(&self, x: i32, y: i32) -> Result<(), OpError> {
        self.fake(MOTION, 0, x, y)?;
        let _ = self.conn.sync();
        let (px, py) = self.pointer();
        let inside = x >= 0 && y >= 0 && x < self.w && y < self.h;
        if inside && ((px - x).abs() > 2 || (py - y).abs() > 2) {
            return Err(err("input_blocked", format!("The pointer did not move to {x},{y} (it is at {px},{py}), so nothing was clicked. The X server ignored the synthetic input (XTEST missing, or another program holds a grab).")));
        }
        Ok(())
    }

    fn button_code(b: Button) -> u8 {
        match b {
            Button::Left => 1,
            Button::Middle => 2,
            Button::Right => 3,
        }
    }

    //#region 글쇠 — 글자를 바로 보낼 길이 X 에는 없다: 빈 글쇠 번호에 그 글자를 잠깐 얹어 누른다(xdotool 의 길)
    fn spare_keycode(&self) -> Result<u8, OpError> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = self.conn.get_keyboard_mapping(min, max - min + 1).map_err(xerr)?.reply().map_err(xerr)?;
        let per = map.keysyms_per_keycode as usize;
        (0..(max - min + 1) as usize).rev().find(|i| map.keysyms[i * per..(i + 1) * per].iter().all(|k| *k == 0)).map(|i| min + i as u8).ok_or_else(|| err("os_error", "The X keyboard map has no free key code to type arbitrary characters with."))
    }

    fn keycode_of(&self, keysym: u32) -> Option<u8> {
        let setup = self.conn.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let map = self.conn.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
        let per = map.keysyms_per_keycode as usize;
        // 첫 칸(조합 글쇠 없이 나오는 것)에 그 글쇠가 있는 번호만
        (0..(max - min + 1) as usize).find(|i| map.keysyms[i * per] == keysym).map(|i| min + i as u8)
    }

    fn tap(&self, code: u8, pause: Duration) -> Result<(), OpError> {
        self.fake(KEY_PRESS, code, 0, 0)?;
        std::thread::sleep(pause);
        self.fake(KEY_RELEASE, code, 0, 0)?;
        std::thread::sleep(pause);
        Ok(())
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
            "ctrl" | "control" => 0xffe3,
            "shift" => 0xffe1,
            "alt" => 0xffe9,
            "printscreen" => 0xff61,
            "capslock" => 0xffe5,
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

    fn hold(&self, modifiers: &[String]) -> Result<Vec<u8>, OpError> {
        let mut held = Vec::new();
        for m in modifiers {
            let code = Self::keysym_for_name(m).and_then(|k| self.keycode_of(k)).ok_or_else(|| err("bad_args", format!("Unknown modifier {m:?}. Use ctrl, shift, alt, win.")))?;
            self.fake(KEY_PRESS, code, 0, 0)?;
            held.push(code);
        }
        Ok(held)
    }
    fn release(&self, held: Vec<u8>) {
        for code in held.into_iter().rev() {
            let _ = self.fake(KEY_RELEASE, code, 0, 0);
        }
    }
    //#endregion

    fn client_message(&self, win: Window, kind: &str, data: [u32; 5]) -> Result<(), OpError> {
        let event = ClientMessageEvent::new(32, win, self.atom(kind), data);
        self.conn.send_event(false, self.root, EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY, event).map_err(xerr)?;
        self.conn.flush().map_err(xerr)
    }
}

impl Desktop for LinuxDesktop {
    fn info(&self) -> OpResult {
        let (x, y) = self.pointer();
        Ok(json!({
            "agentVersion": env!("CARGO_PKG_VERSION"),
            "protocol": xware_proto::PROTOCOL_VERSION,
            "os": "linux",
            "agentArch": std::env::consts::ARCH,
            "session": "x11",
            "screen": { "space": "pixels of the X screen, origin at the top-left", "primary": { "w": self.w, "h": self.h }, "virtual": { "x": 0, "y": 0, "w": self.w, "h": self.h }, "scale": 1.0 },
            "cursor": { "x": x, "y": y },
            "foreground": self.active().map(|w| self.win_json(w)).unwrap_or(Value::Null),
            "capture": "x11-getimage",
            "missing": ["accessibility tree (scene returns no targets)", "OCR", "clipboard", "recording"],
        }))
    }

    fn windows(&self) -> OpResult {
        Ok(json!({ "windows": self.stacking().into_iter().map(|w| self.win_json(w)).filter(|v| !v.is_null()).collect::<Vec<_>>(), "order": "front to back" }))
    }

    fn screen_rect(&self) -> Rect {
        Rect { x: 0, y: 0, w: self.w, h: self.h }
    }

    fn grab(&self, r: Rect) -> Result<Frame, OpError> {
        let img = self.conn.get_image(ImageFormat::Z_PIXMAP, self.root, r.x as i16, r.y as i16, r.w as u16, r.h as u16, !0).map_err(|e| err("capture_failed", e.to_string()))?.reply().map_err(|e| err("capture_failed", format!("XGetImage failed: {e}")))?;
        if img.data.len() < (r.w * r.h * 4) as usize {
            return Err(err("capture_failed", format!("The X server returned {} bytes for a {}x{} area; only 24/32-bit screens are supported.", img.data.len(), r.w, r.h)));
        }
        // 24비트 깊이의 Z 픽스맵은 리틀엔디언에서 B,G,R,X 순이다 — 우리 장의 모양과 같다
        Ok(Frame { x: r.x, y: r.y, w: r.w, h: r.h, bgra: img.data })
    }

    fn settle(&self, quiet_ms: u64, max_ms: u64, since: Instant) -> Settled {
        let started = Instant::now();
        let screen = self.screen_rect();
        let mut guard = EYE.lock().unwrap_or_else(|p| p.into_inner());
        let eye = guard.get_or_insert_with(|| Eye { last: None, motion: Motion::default() });
        // 손짓 전에 본 장이 있어야 「손짓을 보낸 때부터」 를 말할 수 있다
        let covers = eye.last.is_some();
        let (mut frames, mut measured) = (0u32, false);
        loop {
            match self.grab(screen) {
                Ok(frame) => {
                    measured = true;
                    frames += 1;
                    if let Some(prev) = &eye.last {
                        let changed = vision::diff_tiles(prev, &frame);
                        eye.motion.feed(&changed, Instant::now());
                    }
                    eye.last = Some(frame);
                }
                Err(_) => break,
            }
            let (_, _, last_real) = eye.motion.split(since);
            let quiet_since = last_real.unwrap_or(since).max(since);
            if quiet_since.elapsed().as_millis() as u64 >= quiet_ms || started.elapsed().as_millis() as u64 >= max_ms {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let (real, ambient, last_real) = eye.motion.split(since);
        let settled = measured && last_real.map(|t| t.elapsed().as_millis() as u64 >= quiet_ms).unwrap_or(true);
        Settled { settled, changed: real, ambient, frames, waited_ms: started.elapsed().as_millis() as u64, measured, covers_gesture: covers }
    }

    fn element_chain_at(&self, _x: i32, _y: i32) -> Vec<(&'static str, String)> {
        Vec::new()
    }

    fn capture_backend(&self) -> (String, Option<String>) {
        ("x11-getimage".into(), None)
    }

    fn window(&self, id: Option<i64>) -> Option<Win> {
        match id {
            Some(id) => self.win(id as Window),
            None => self.active().and_then(|w| self.win(w)),
        }
    }

    fn window_list(&self) -> Vec<Win> {
        self.stacking().into_iter().filter_map(|w| self.win(w)).collect()
    }

    fn elements(&self, window: Option<i64>) -> Result<Elements, OpError> {
        // 접근성 나무(AT-SPI)를 아직 읽지 않는다 — 빈 목록은 "누를 것이 없다" 가 아니다
        let window = self.window(window).ok_or_else(|| err("window_gone", "There is no such window. Call windows for the current list."))?;
        Ok(Elements { window, nodes: 0, items: Vec::new() })
    }

    fn bench(&self) -> OpResult {
        let screen = self.screen_rect();
        let times: Vec<f64> = (0..5).map(|_| { let t = Instant::now(); let _ = self.grab(screen); t.elapsed().as_micros() as f64 / 1000.0 }).collect();
        Ok(json!({ "screen": { "w": self.w, "h": self.h }, "agentArch": std::env::consts::ARCH, "backend": "x11-getimage", "fullFrameMs": times }))
    }

    fn focus(&self) -> OpResult {
        Ok(json!({ "focused": null, "reason": "The accessibility tree is not read on Linux yet.", "foreground": self.active().map(|w| self.win_json(w)).unwrap_or(Value::Null) }))
    }

    fn pointer_move(&self, args: MoveArgs) -> OpResult {
        self.aim(args.x, args.y)?;
        let (x, y) = self.pointer();
        Ok(json!({ "cursor": { "x": x, "y": y } }))
    }

    fn click(&self, args: ClickArgs) -> OpResult {
        let before = self.active();
        self.aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(30));
        let held = self.hold(&args.modifiers)?;
        let b = Self::button_code(args.button);
        let count = args.count.unwrap_or(1).clamp(1, 3);
        for _ in 0..count {
            self.fake(BUTTON_PRESS, b, 0, 0)?;
            std::thread::sleep(Duration::from_millis(25));
            self.fake(BUTTON_RELEASE, b, 0, 0)?;
            std::thread::sleep(Duration::from_millis(40));
        }
        self.release(held);
        let _ = self.conn.sync();
        let (x, y) = self.pointer();
        let after = self.active();
        Ok(json!({ "cursor": { "x": x, "y": y }, "clicks": count, "foregroundChanged": before != after, "foreground": after.map(|w| self.win_json(w)).unwrap_or(Value::Null) }))
    }

    fn scroll(&self, args: ScrollArgs) -> OpResult {
        if args.dx == 0 && args.dy == 0 {
            return Err(err("nothing_to_scroll", "Give dy (positive scrolls down) or dx (positive scrolls right), in wheel notches."));
        }
        self.aim(args.x, args.y)?;
        // X 의 휠은 단추다: 4 위 · 5 아래 · 6 왼쪽 · 7 오른쪽
        for (n, code) in [(args.dy, if args.dy > 0 { 5 } else { 4 }), (args.dx, if args.dx > 0 { 7 } else { 6 })] {
            for _ in 0..n.unsigned_abs().min(100) {
                self.fake(BUTTON_PRESS, code, 0, 0)?;
                self.fake(BUTTON_RELEASE, code, 0, 0)?;
                std::thread::sleep(Duration::from_millis(8));
            }
        }
        let (x, y) = self.pointer();
        Ok(json!({ "cursor": { "x": x, "y": y }, "owner": { "kind": "unknown", "reason": "Scroll positions are not read on Linux yet." }, "scrolled": "unknown", "note": "What scrolled was not measured: read after.screenChanged in this result." }))
    }

    fn drag(&self, args: DragArgs) -> OpResult {
        let steps = args.steps.unwrap_or(12).clamp(1, 200);
        let b = Self::button_code(args.button);
        self.aim(args.x, args.y)?;
        std::thread::sleep(Duration::from_millis(40));
        let grabbed = self.pointer();
        let held = self.hold(&args.modifiers)?;
        self.fake(BUTTON_PRESS, b, 0, 0)?;
        // 여기서부터는 무슨 일이 있어도 단추를 뗀다
        let moved = (|| -> Result<(), OpError> {
            std::thread::sleep(Duration::from_millis(args.press_ms.unwrap_or(0).min(10_000)));
            for i in 1..=steps {
                let x = args.x + ((args.to_x - args.x) as i64 * i as i64 / steps as i64) as i32;
                let y = args.y + ((args.to_y - args.y) as i64 * i as i64 / steps as i64) as i32;
                self.fake(MOTION, 0, x, y)?;
                std::thread::sleep(Duration::from_millis(12));
            }
            std::thread::sleep(Duration::from_millis(args.hold_ms.unwrap_or(0).min(10_000)));
            Ok(())
        })();
        let _ = self.conn.sync();
        let dropped = self.pointer();
        let up = self.fake(BUTTON_RELEASE, b, 0, 0);
        self.release(held);
        let _ = self.conn.sync();
        let still_down = self.conn.query_pointer(self.root).ok().and_then(|c| c.reply().ok()).map(|r| u16::from(r.mask) & (0x80 << b) != 0);
        moved?;
        up?;
        Ok(json!({
            "grabbedAt": { "x": grabbed.0, "y": grabbed.1 }, "droppedAt": { "x": dropped.0, "y": dropped.1 }, "steps": steps,
            "cleanup": match still_down { Some(false) => "released", _ => "unconfirmed" },
            "accepted": "not measured: the release was sent at droppedAt; whether the target took the drop shows in after.changed or on screen",
        }))
    }

    fn type_text(&self, args: TypeArgs) -> OpResult {
        let spare = self.spare_keycode()?;
        let pause = Duration::from_millis(args.delay_ms.unwrap_or(6).clamp(1, 200));
        let mut typed = 0;
        for c in args.text.chars().take(5000) {
            // 줄바꿈·탭은 글쇠로, 나머지는 유니코드 글쇠 기호로
            let keysym = match c {
                '\n' => 0xff0d,
                '\t' => 0xff09,
                c if (c as u32) < 0x100 => c as u32,
                c => 0x0100_0000 + c as u32,
            };
            // ★ 두 칸(그냥·Shift)에 같은 글자를 얹는다. 한 칸만 주면 X 가 알파벳을 「소문자·대문자 짝」으로 읽어
            //   대문자가 소문자로 나온다(실측: "Hello X Ware" → "hello x ware")
            self.conn.change_keyboard_mapping(1, spare, 2, &[keysym, keysym]).map_err(xerr)?;
            let _ = self.conn.sync();
            self.tap(spare, pause)?;
            typed += 1;
        }
        // 빌린 글쇠 번호를 비워 돌려준다
        let _ = self.conn.change_keyboard_mapping(1, spare, 2, &[0, 0]);
        let _ = self.conn.sync();
        Ok(json!({ "typedChars": typed, "expectedChars": args.text.chars().count(), "textFound": null, "note": "Sent, not confirmed: the field's text is not read back on Linux yet. Look at the screen." }))
    }

    fn key(&self, args: KeyArgs) -> OpResult {
        let keysym = Self::keysym_for_name(&args.key).ok_or_else(|| err("bad_args", format!("Unknown key {:?}.", args.key)))?;
        let count = args.count.unwrap_or(1).clamp(1, 200);
        let (code, borrowed) = match self.keycode_of(keysym) {
            Some(c) => (c, false),
            None => {
                let spare = self.spare_keycode()?;
                self.conn.change_keyboard_mapping(1, spare, 1, &[keysym]).map_err(xerr)?;
                let _ = self.conn.sync();
                (spare, true)
            }
        };
        let held = self.hold(&args.modifiers)?;
        let mut r = Ok(());
        for _ in 0..count {
            r = self.tap(code, Duration::from_millis(12));
            if r.is_err() {
                break;
            }
        }
        self.release(held);
        if borrowed {
            let _ = self.conn.change_keyboard_mapping(1, code, 1, &[0]);
        }
        let _ = self.conn.sync();
        r?;
        Ok(json!({ "sent": 2 * count, "expected": 2 * count, "focused": null, "foreground": self.active().map(|w| self.win_json(w)).unwrap_or(Value::Null) }))
    }

    fn window_set(&self, args: WindowSetArgs) -> OpResult {
        let win = args.window as Window;
        let before = self.win(win).ok_or_else(|| err("window_gone", "There is no such window. Call windows for the current list."))?;
        match args.action.as_str() {
            "front" => self.client_message(win, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0])?,
            "close" => self.client_message(win, "_NET_CLOSE_WINDOW", [0, 2, 0, 0, 0])?,
            "move" => {
                // 무게 중심 0(기본) + x·y·w·h 를 모두 준다(비트 8~11) + 출처 2(도구)
                let r = before.rect;
                self.client_message(win, "_NET_MOVERESIZE_WINDOW", [(0xf << 8) | (2 << 12), args.x.unwrap_or(r.x) as u32, args.y.unwrap_or(r.y) as u32, args.w.unwrap_or(r.w) as u32, args.h.unwrap_or(r.h) as u32])?
            }
            "maximize" | "restore" => {
                let (v, h) = (self.atom("_NET_WM_STATE_MAXIMIZED_VERT"), self.atom("_NET_WM_STATE_MAXIMIZED_HORZ"));
                self.client_message(win, "_NET_WM_STATE", [(args.action == "maximize") as u32, v, h, 2, 0])?;
                if args.action == "restore" {
                    self.conn.map_window(win).map_err(xerr)?;
                    self.client_message(win, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0])?;
                }
            }
            // 3 = IconicState
            "minimize" => self.client_message(win, "WM_CHANGE_STATE", [3, 0, 0, 0, 0])?,
            other => return Err(err("bad_args", format!("Unknown action {other:?}. Use front, move, minimize, maximize, restore or close."))),
        }
        let _ = self.conn.sync();
        std::thread::sleep(Duration::from_millis(120));
        let after = self.win(win);
        Ok(json!({ "action": args.action, "exists": after.is_some(), "window": after.map(|w| json!({ "window": w.id, "title": w.title, "rect": { "x": w.rect.x, "y": w.rect.y, "w": w.rect.w, "h": w.rect.h } })), "foreground": self.active().map(|w| self.win_json(w)).unwrap_or(Value::Null) }))
    }

    fn read_text(&self, _frame: &Frame, _language: Option<&str>) -> Result<OcrOut, OpError> {
        Err(err("ocr_unavailable", "Reading text off the screen is not implemented for Linux guests yet. Take a screenshot and read it yourself."))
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
        launch(args)
    }

    fn recorder(&self, _path: &str, _w: i32, _h: i32, _fps: u32) -> Result<Box<dyn Recorder + Send>, OpError> {
        Err(err("unsupported", "Screen recording is not implemented for Linux guests yet."))
    }
}

/// 프로그램·문서·주소를 연다(X11·Wayland 공통)
pub fn launch(args: LaunchArgs) -> OpResult {
    {
        // 경로·이름이면 그대로 띄우고, 문서·주소면 xdg-open 이 맡는다
        let direct = which(&args.path);
        let mut cmd = match &direct {
            Some(p) => {
                let mut c = std::process::Command::new(p);
                if let Some(a) = &args.args {
                    c.args(split_args(a).map_err(|m| err("bad_args", m))?);
                }
                c
            }
            None => {
                let mut c = std::process::Command::new("xdg-open");
                c.arg(&args.path);
                c
            }
        };
        if let Some(cwd) = &args.cwd {
            cmd.current_dir(cwd);
        }
        let child = cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().map_err(|e| err(if e.kind() == std::io::ErrorKind::NotFound { "not_found" } else { "launch_failed" }, format!("Could not open {:?}: {e}", args.path)))?;
        Ok(json!({ "launched": args.path, "pid": child.id(), "via": if direct.is_some() { "exec" } else { "xdg-open" } }))
    }
}

/// 인자 한 줄을 셸처럼 나눈다: 공백으로 가르되 '…' 와 "…" 안의 공백은 지키고, 따옴표 밖과 "…" 안에서 \\ 는 다음 글자를 그대로 둔다.
/// 따옴표도 역슬래시도 없는 줄은 공백으로만 나눈 것과 같다. 셸을 거치지 않으므로 $변수·별표·파이프는 풀지 않는다
pub fn split_args(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut started = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    cur.push(c);
                }
            }
            Some(_) => match c {
                '"' => quote = None,
                '\\' => match chars.next() {
                    Some(n) if n == '"' || n == '\\' => cur.push(n),
                    Some(n) => {
                        cur.push('\\');
                        cur.push(n);
                    }
                    None => return Err("args ends with a backslash inside a quote.".into()),
                },
                _ => cur.push(c),
            },
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    started = true;
                }
                '\\' => match chars.next() {
                    Some(n) => {
                        cur.push(n);
                        started = true;
                    }
                    None => return Err("args ends with a backslash.".into()),
                },
                c if c.is_whitespace() => {
                    if started {
                        out.push(std::mem::take(&mut cur));
                        started = false;
                    }
                }
                _ => {
                    cur.push(c);
                    started = true;
                }
            },
        }
    }
    if let Some(q) = quote {
        return Err(format!("args has an unclosed {q} quote."));
    }
    if started {
        out.push(cur);
    }
    Ok(out)
}

#[cfg(test)]
mod split_tests {
    use super::split_args;
    #[test]
    fn plain_lines_split_as_before() {
        for line in ["--power-off", "poweroff", "--new-tab https://example.com/a?b=1&c=2", "  -a   -b  ", ""] {
            assert_eq!(split_args(line).unwrap(), line.split_whitespace().map(|s| s.to_string()).collect::<Vec<_>>());
        }
    }
    #[test]
    fn quotes_keep_spaces() {
        assert_eq!(split_args(r#"-c "echo 'a b' > /tmp/x y.txt" last"#).unwrap(), vec!["-c", "echo 'a b' > /tmp/x y.txt", "last"]);
        assert_eq!(split_args(r#"'한글 파일.txt' a\ b "q\"q" """#).unwrap(), vec!["한글 파일.txt", "a b", "q\"q", ""]);
    }
    #[test]
    fn unclosed_quote_is_an_error() {
        assert!(split_args(r#"-c "echo a"#).is_err());
        assert!(split_args("a\\").is_err());
    }
}

/// PATH 에서 실행 파일을 찾는다(경로면 그대로)
fn which(name: &str) -> Option<std::path::PathBuf> {
    let p = std::path::Path::new(name);
    if p.components().count() > 1 {
        return p.is_file().then(|| p.to_path_buf());
    }
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(name)).find(|c| c.is_file()))
}

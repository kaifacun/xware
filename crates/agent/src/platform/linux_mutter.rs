//! Wayland 위의 GNOME — Mutter 의 원격 제어 D-Bus 인터페이스로 포인터와 키보드를 넣는다.
//!
//! 실측(2026-11-28, Ubuntu 26.04 · GNOME Shell 50.1 · Wayland): 세션 버스의 `org.gnome.Mutter.RemoteDesktop` 에
//! 세션을 만들고 `org.gnome.Mutter.ScreenCast` 의 모니터 스트림을 묶으면, 권한 창 없이 절대 좌표 포인터·버튼·keysym 글쇠가 들어갔다.
//! 세션은 **만든 D-Bus 연결이 살아 있는 동안만** 산다 — 그래서 에이전트가 연결을 쥐고 있다.
//!
//! 눈: 화면은 PipeWire 스트림으로만 나온다. 게스트에 `gst-launch-1.0` 과 `pipewiresrc` 가 있으면(우분투 데스크톱 기본) 그것을 자식으로 띄워
//! 날 BGRx 장을 표준 출력으로 받아 최신 장을 쥐고 있는다. 없거나 죽으면 `grab` 은 `capture_failed` 를 내고, 맥 쪽이 호스트에서 찍는다.
//! 창 목록·접근성 나무·OCR·클립보드·녹화는 없다.
use std::collections::HashMap;
use std::io::Read;
use std::sync::{Arc, Mutex};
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
    eyes: Option<Arc<Eyes>>,
    /// 이 세션이 클립보드에 내놓은 글. 다른 프로그램이 붙여 넣으려 할 때 이것을 건넨다
    offered: Arc<Mutex<String>>,
}

/// 화면 스트림을 받는 자식 프로세스와 그것이 낸 최신 장
struct Eyes {
    w: i32,
    h: i32,
    /// (장, 몇 번째 장인가). 화면이 바뀔 때만 새 장이 온다
    latest: Arc<Mutex<Option<(Vec<u8>, u64)>>>,
    alive: Arc<std::sync::atomic::AtomicBool>,
    child: Mutex<std::process::Child>,
}

impl Drop for Eyes {
    fn drop(&mut self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Eyes {
    /// PipeWire 노드의 장을 날 BGRx 로 받아 오는 GStreamer 파이프라인을 띄운다
    fn start(node: u32, w: i32, h: i32) -> Option<Eyes> {
        if w <= 0 || h <= 0 {
            return None;
        }
        let mut command = std::process::Command::new("gst-launch-1.0");
        let mut child = command
            .args(["-q", "pipewiresrc", &format!("path={node}"), "do-timestamp=true", "!", "videoconvert", "!", &format!("video/x-raw,format=BGRx,width={w},height={h}"), "!", "fdsink", "fd=1", "sync=false"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let latest: Arc<Mutex<Option<(Vec<u8>, u64)>>> = Arc::new(Mutex::new(None));
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (l, a) = (latest.clone(), alive.clone());
        let len = (w as usize) * (h as usize) * 4;
        std::thread::spawn(move || {
            let mut n = 0u64;
            loop {
                let mut buf = vec![0u8; len];
                if out.read_exact(&mut buf).is_err() {
                    break;
                }
                n += 1;
                *l.lock().unwrap_or_else(|p| p.into_inner()) = Some((buf, n));
            }
            a.store(false, std::sync::atomic::Ordering::Relaxed);
        });
        Some(Eyes { w, h, latest, alive, child: Mutex::new(child) })
    }

    fn ok(&self) -> bool {
        self.alive.load(std::sync::atomic::Ordering::Relaxed)
    }
}

/// 손짓 사이에 이어지는 눈의 기억: 마지막으로 본 장과, 줄곧 움직이는 곳의 기록
struct Watch {
    last: Option<Frame>,
    motion: crate::vision::Motion,
}
static WATCH: Mutex<Option<Watch>> = Mutex::new(None);

pub struct MutterDesktop {
    conn: Connection,
    session: Mutex<Option<Session>>,
    size: Mutex<(i32, i32)>,
    /// 마지막으로 보낸 포인터 자리 — Mutter 는 지금 자리를 돌려주지 않는다
    cursor: Mutex<(i32, i32)>,
}

impl MutterDesktop {
    pub fn new() -> Result<Self, OpError> {
        // 앞선 에이전트가 남긴 캡처 자식을 치운다(에이전트가 강제로 죽으면 자식이 남는다 — 실측: 업데이트 때마다 하나씩 쌓였다).
        //   「부모가 죽으면 같이 죽기」(PDEATHSIG)는 쓰지 않는다: 자식을 만든 **스레드**가 끝날 때 발동해, 요청 하나가 끝나면 캡처가 죽었다(실측)
        let _ = std::process::Command::new("pkill").args(["-f", "gst-launch-1.0 -q pipewiresrc path=.* fdsink fd=1"]).status();
        let conn = Connection::session().map_err(|e| err("no_session_bus", format!("Could not reach the D-Bus session bus (is this running inside the desktop session?): {e}")))?;
        let me = Self { conn, session: Mutex::new(None), size: Mutex::new(screen_size()), cursor: Mutex::new((0, 0)) };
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
        // 포인터를 그림에 넣지 않는다(0 = hidden). 넣으라(1 = embedded)고 하면 Mutter 가 하드웨어 커서를 끄고 화면에 직접 그리는데,
        //   그 상태에서 가상 포인터를 한 번 움직이면 VMware Fusion 이 실제 마우스를 게스트에 더 보내지 않는다
        //   (실측: USB 인터럽트 0. 사람이 Fusion 창에서 마우스를 쓸 수 없게 된다. 세션을 닫아야 풀렸다)
        let cursor_mode: u32 = std::env::var("XWARE_TEST_CURSOR_MODE").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        rec.insert("cursor-mode", ZValue::from(cursor_mode));
        let stream: OwnedObjectPath = self.conn.call_method(Some(SC), sc.as_str(), Some(SC_SESSION), "RecordMonitor", &("", rec)).map_err(derr)?.body().deserialize().map_err(derr)?;
        //#region 눈 — 스트림이 PipeWire 에 올라오면 알려 주는 신호를 Start 전에 듣기 시작한다
        let (tx, rx) = std::sync::mpsc::channel::<u32>();
        if let Ok(proxy) = zbus::blocking::Proxy::new(&self.conn, SC, stream.as_str().to_string(), "org.gnome.Mutter.ScreenCast.Stream") {
            if let Ok(mut signals) = proxy.receive_signal("PipeWireStreamAdded") {
                std::thread::spawn(move || {
                    if let Some(node) = signals.next().and_then(|m| m.body().deserialize::<u32>().ok()) {
                        let _ = tx.send(node);
                    }
                });
            }
        }
        //#endregion
        self.conn.call_method(Some(RD), rd.as_str(), Some(RD_SESSION), "Start", &()).map_err(derr)?;
        let eyes = rx.recv_timeout(Duration::from_secs(3)).ok().and_then(|node| {
            // 스트림의 크기를 묻는다. 못 알아내면 커널이 적어 둔 화면 크기를 쓴다
            let asked: Option<(i32, i32)> = self.conn.call_method(Some(SC), stream.as_str(), Some(PROPS), "Get", &("org.gnome.Mutter.ScreenCast.Stream", "Parameters")).ok().and_then(|m| m.body().deserialize::<OwnedValue>().ok()).and_then(|v| HashMap::<String, OwnedValue>::try_from(v).ok()).and_then(|mut p| p.remove("size")).and_then(|v| match &*v {
                // (ii) 구조체. 실측: 튜플로 바로 바꾸는 길은 늘 실패해, 부팅 때의 크기(fb0)로 굳어 해상도를 바꾸면 그림이 어긋났다
                ZValue::Structure(st) => match (st.fields().first(), st.fields().get(1)) {
                    (Some(ZValue::I32(w)), Some(ZValue::I32(h))) => Some((*w, *h)),
                    _ => None,
                },
                _ => None,
            });
            let (w, h) = asked.or_else(|| display_size(&self.conn)).filter(|(w, h)| *w > 0 && *h > 0).unwrap_or(*self.size.lock().unwrap_or_else(|p| p.into_inner()));
            let eyes = Eyes::start(node, w, h)?;
            *self.size.lock().unwrap_or_else(|p| p.into_inner()) = (w, h);
            Some(Arc::new(eyes))
        });
        //#region 클립보드 — 세션에 클립보드를 켜고, 「붙여 넣을 내용을 달라」는 신호에 답하는 실을 둔다
        let offered: Arc<Mutex<String>> = Arc::new(Mutex::new(String::new()));
        let empty: HashMap<&str, ZValue> = HashMap::new();
        if self.conn.call_method(Some(RD), rd.as_str(), Some(RD_SESSION), "EnableClipboard", &(empty,)).is_ok() {
            if let Ok(proxy) = zbus::blocking::Proxy::new(&self.conn, RD, rd.as_str().to_string(), RD_SESSION) {
                if let Ok(signals) = proxy.receive_signal("SelectionTransfer") {
                    let (conn, path, text) = (self.conn.clone(), rd.as_str().to_string(), offered.clone());
                    std::thread::spawn(move || {
                        for m in signals {
                            let Ok((_mime, serial)) = m.body().deserialize::<(String, u32)>() else { continue };
                            let wrote = conn.call_method(Some(RD), path.as_str(), Some(RD_SESSION), "SelectionWrite", &(serial,)).ok().and_then(|r| r.body().deserialize::<zbus::zvariant::OwnedFd>().ok()).map(|fd| {
                                use std::io::Write;
                                let mut f = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
                                let body = text.lock().unwrap_or_else(|p| p.into_inner()).clone();
                                f.write_all(body.as_bytes()).is_ok()
                            }).unwrap_or(false);
                            let _ = conn.call_method(Some(RD), path.as_str(), Some(RD_SESSION), "SelectionWriteDone", &(serial, wrote));
                        }
                    });
                }
            }
        }
        //#endregion
        Ok(Session { rd, stream, eyes, offered })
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
    /// 마우스 손짓 앞에서 쓴다: 조합 키를 누르고, 그것이 앱에 닿을 틈을 둔다.
    /// (실측: 틈 없이 곧바로 단추를 누르면 Shift+클릭이 그냥 클릭이 되어 select_text 가 늘 빈 선택이었다. 키 조합(Ctrl+C 등)에는 이 틈이 필요 없다)
    fn hold_for_pointer(&self, modifiers: &[String]) -> Result<Vec<u32>, OpError> {
        let held = self.hold(modifiers)?;
        if !held.is_empty() {
            std::thread::sleep(Duration::from_millis(60));
        }
        Ok(held)
    }
    fn release(&self, held: Vec<u32>) {
        for sym in held.into_iter().rev() {
            let _ = self.keysym(sym, false);
        }
    }
    fn size(&self) -> (i32, i32) {
        *self.size.lock().unwrap_or_else(|p| p.into_inner())
    }
    /// 살아 있는 눈. 세션이 없거나 파이프라인이 죽었으면 None
    fn eyes(&self) -> Option<Arc<Eyes>> {
        self.session.lock().unwrap_or_else(|p| p.into_inner()).as_ref().and_then(|s| s.eyes.clone()).filter(|e| e.ok())
    }
    fn cursor(&self) -> Value {
        let (x, y) = *self.cursor.lock().unwrap_or_else(|p| p.into_inner());
        json!({ "x": x, "y": y, "note": "the last position this agent sent; GNOME does not report the pointer back" })
    }
    //#endregion
}

/// 화면 크기. Mutter 에게 묻는 길(DisplayConfig)은 서명이 길어, 커널이 적어 둔 것을 읽는다. 모르면 (0, 0)
/// 지금 켜져 있는 화면 모드의 크기를 Mutter 에게 묻는다. 커널이 적어 둔 값(fb0·drm modes)은 부팅 때의 것이라
/// 해상도를 바꾼 뒤에는 맞지 않는다(실측: 1600x900 으로 바꿔도 1280x800 을 냈다)
fn display_size(conn: &Connection) -> Option<(i32, i32)> {
    type Props = HashMap<String, OwnedValue>;
    type Mode = (String, i32, i32, f64, f64, Vec<f64>, Props);
    type Monitor = ((String, String, String, String), Vec<Mode>, Props);
    type Logical = (i32, i32, f64, u32, bool, Vec<(String, String, String, String)>, Props);
    const DC: &str = "org.gnome.Mutter.DisplayConfig";
    let reply = conn.call_method(Some(DC), "/org/gnome/Mutter/DisplayConfig", Some(DC), "GetCurrentState", &()).ok()?;
    let (_serial, monitors, _logical, _props): (u32, Vec<Monitor>, Vec<Logical>, Props) = reply.body().deserialize().ok()?;
    monitors.iter().find_map(|(_, modes, _)| modes.iter().find(|m| m.6.get("is-current").map(|v| matches!(&**v, ZValue::Bool(true))).unwrap_or(false)).map(|m| (m.1, m.2)))
}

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

const NO_EYES: &str = "This agent could not start its screen stream (it needs gst-launch-1.0 with the pipewiresrc plugin in the guest). X Ware takes the picture from the Mac instead (screenshot does this by itself).";

impl Desktop for MutterDesktop {
    fn info(&self) -> OpResult {
        Ok(json!({
            "agentVersion": env!("CARGO_PKG_VERSION"),
            "protocol": xware_proto::PROTOCOL_VERSION,
            "os": "linux",
            "agentArch": std::env::consts::ARCH,
            "session": "wayland (GNOME)",
            "screen": { "space": "pixels of the primary monitor, origin at the top-left", "primary": { "w": self.size().0, "h": self.size().1 }, "virtual": { "x": 0, "y": 0, "w": self.size().0, "h": self.size().1 }, "scale": 1.0 },
            "cursor": self.cursor(),
            "foreground": null,
            "capture": if self.eyes().is_some() { "pipewire (gstreamer)" } else { "none (the Mac captures the screen from outside)" },
            "input": "GNOME remote desktop interface",
            "missing": if self.eyes().is_some() { json!(["window list and window_set", "accessibility tree (scene and read_text are answered by OCR on the Mac)", "recording"]) } else { json!(["screen capture inside the guest (gst-launch-1.0 with pipewiresrc was not found or stopped; screenshot comes from the Mac, about 0.3 s)", "window list and window_set", "accessibility tree (scene and observe return nothing)", "OCR", "clipboard", "recording", "watching the screen after a gesture"]) },
        }))
    }

    fn windows(&self) -> OpResult {
        Ok(json!({ "order": "front to back", "windows": [], "note": "The window list is not available on Wayland: GNOME does not expose other programs' windows to this agent." }))
    }

    fn screen_rect(&self) -> Rect {
        Rect { x: 0, y: 0, w: self.size().0, h: self.size().1 }
    }

    fn grab(&self, r: Rect) -> Result<Frame, OpError> {
        let _ = self.ensure();
        // 화면 스트림이 죽었으면(자식 프로세스가 끝났다, 세션이 닫혔다) 세션을 새로 연다 — 다만 30초에 한 번만.
        //   스트림을 세울 수 없는 게스트에서 볼 때마다 3초씩 기다리지 않게
        if self.eyes().is_none() {
            static LAST_TRY: Mutex<Option<Instant>> = Mutex::new(None);
            let mut last = LAST_TRY.lock().unwrap_or_else(|p| p.into_inner());
            if last.map(|t| t.elapsed() > Duration::from_secs(30)).unwrap_or(true) {
                *last = Some(Instant::now());
                *self.session.lock().unwrap_or_else(|p| p.into_inner()) = None;
                let _ = self.ensure();
            }
        }
        let eyes = self.eyes().ok_or_else(|| err("capture_failed", NO_EYES))?;
        // 첫 장은 스트림이 선 뒤 조금 있다가 온다
        let started = Instant::now();
        loop {
            {
                let guard = eyes.latest.lock().unwrap_or_else(|p| p.into_inner());
                if let Some((full, _)) = guard.as_ref() {
                    let r = crate::vision::clip(r, Rect { x: 0, y: 0, w: eyes.w, h: eyes.h }).ok_or_else(|| err("bad_args", "The region is outside the screen."))?;
                    let mut bgra = Vec::with_capacity((r.w * r.h * 4) as usize);
                    for y in r.y..r.y + r.h {
                        let at = ((y * eyes.w + r.x) * 4) as usize;
                        bgra.extend_from_slice(&full[at..at + (r.w * 4) as usize]);
                    }
                    return Ok(Frame { x: r.x, y: r.y, w: r.w, h: r.h, bgra });
                }
            }
            if started.elapsed() > Duration::from_millis(1500) || !eyes.ok() {
                return Err(err("capture_failed", "The screen stream has not delivered a frame yet."));
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn settle(&self, quiet_ms: u64, max_ms: u64, since: Instant) -> Settled {
        let started = Instant::now();
        let screen = self.screen_rect();
        let mut guard = WATCH.lock().unwrap_or_else(|p| p.into_inner());
        let watch = guard.get_or_insert_with(|| Watch { last: None, motion: crate::vision::Motion::default() });
        // 손짓 전에 본 장이 있어야 「손짓을 보낸 때부터」를 말할 수 있다
        let covers = watch.last.is_some();
        let (mut frames, mut measured) = (0u32, false);
        loop {
            match self.grab(screen) {
                Ok(frame) => {
                    measured = true;
                    frames += 1;
                    if let Some(prev) = &watch.last {
                        if prev.w == frame.w && prev.h == frame.h {
                            let changed = crate::vision::diff_tiles(prev, &frame);
                            watch.motion.feed(&changed, Instant::now());
                        }
                    }
                    watch.last = Some(frame);
                }
                // 볼 수 없으면 지켜보지 못했다고 말한다 — 「안 바뀌었다」가 아니다
                Err(_) => break,
            }
            let (_, _, last_real) = watch.motion.split(since);
            let quiet_since = last_real.unwrap_or(since).max(since);
            if quiet_since.elapsed().as_millis() as u64 >= quiet_ms || started.elapsed().as_millis() as u64 >= max_ms {
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let (real, ambient, last_real) = watch.motion.split(since);
        let settled = measured && last_real.map(|t| t.elapsed().as_millis() as u64 >= quiet_ms).unwrap_or(true);
        Settled { settled, changed: real, ambient, frames, waited_ms: started.elapsed().as_millis() as u64, measured, covers_gesture: covers }
    }

    fn element_chain_at(&self, _x: i32, _y: i32) -> Vec<(&'static str, String)> {
        Vec::new()
    }

    fn capture_backend(&self) -> (String, Option<String>) {
        if self.eyes().is_some() { ("pipewire (gstreamer)".into(), None) } else { ("none".into(), Some(NO_EYES.into())) }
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
        if self.eyes().is_none() {
            return Ok(json!({ "capture": "none", "note": NO_EYES }));
        }
        let screen = self.screen_rect();
        let times: Vec<f64> = (0..5).map(|_| { let t = Instant::now(); let _ = self.grab(screen); t.elapsed().as_micros() as f64 / 1000.0 }).collect();
        Ok(json!({ "screen": { "w": screen.w, "h": screen.h }, "agentArch": std::env::consts::ARCH, "backend": "pipewire (gstreamer)", "fullFrameMs": times, "note": "Frames arrive only when the screen changes; a grab copies the latest one." }))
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
        let held = self.hold_for_pointer(&args.modifiers)?;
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
        let held = self.hold_for_pointer(&args.modifiers)?;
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
        let text: String = args.text.chars().take(5000).collect();
        let expected = args.text.chars().count();
        let latin = |c: char| (c as u32) < 0x100;
        // 라틴-1 글자만 있으면 글쇠로 친다
        if text.chars().all(latin) {
            for c in text.chars() {
                self.tap(match c { '\n' => 0xff0d, '\t' => 0xff09, c => c as u32 }, pause)?;
            }
            return Ok(json!({ "typedChars": text.chars().count(), "expectedChars": expected, "textFound": null, "enteredBy": "keys", "note": "Sent, not confirmed: the field's text is not read back on Linux yet. Look at the screen." }));
        }
        //#region 그 밖의 글자(한글 등)가 섞여 있으면 클립보드에 담아 붙여 넣는다
        // 실측(2026-11-28, Ubuntu 26.04): 유니코드 keysym 은 Mutter 가 버렸고, 입력기의 유니코드 입력(Ctrl+Shift+U)은 GTK 편집기에서는 맞았으나
        //   Firefox 의 웹 입력란에서는 글자 하나가 16진 글자로 찍혔다(「한ae00 입력 시험」). 붙여넣기는 같은 칸에 한 글자도 틀리지 않고 들어갔다.
        //   줄바꿈·탭은 글쇠로 보내고(한 줄 입력란에서 Enter 가 제출이 되도록), 그 사이의 토막을 붙여 넣는다. 끝나면 클립보드를 되돌린다
        let before = self.clipboard_get().ok().flatten();
        let mut typed = 0;
        let mut piece = String::new();
        let flush = |piece: &mut String| -> Result<(), OpError> {
            if piece.is_empty() {
                return Ok(());
            }
            self.clipboard_set(piece)?;
            std::thread::sleep(Duration::from_millis(60));
            let held = self.hold(&["ctrl".into()])?;
            let r = self.tap(0x76, Duration::from_millis(12));
            self.release(held);
            r?;
            // 붙여 넣는 쪽이 내용을 받아 갈 틈
            std::thread::sleep(Duration::from_millis(180));
            piece.clear();
            Ok(())
        };
        for c in text.chars() {
            if c == '\n' || c == '\t' {
                flush(&mut piece)?;
                self.tap(if c == '\n' { 0xff0d } else { 0xff09 }, pause)?;
            } else {
                piece.push(c);
            }
            typed += 1;
        }
        flush(&mut piece)?;
        if let Some(b) = before {
            let _ = self.clipboard_set(&b);
        }
        //#endregion
        Ok(json!({ "typedChars": typed, "expectedChars": expected, "textFound": null, "enteredBy": "clipboard paste (Ctrl+V)", "note": "The text holds characters outside Latin-1 (such as Korean), so it was pasted with Ctrl+V and the clipboard was put back afterwards. Sent, not confirmed: look at the screen. A terminal pastes with Ctrl+Shift+V, so there this does not work: type commands in ASCII." }))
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
        let s = self.ensure()?;
        // 글이 아닌 것이 들어 있거나 비어 있으면 Mutter 가 오류를 낸다 — 그때는 None
        for mime in ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"] {
            let Ok(reply) = self.conn.call_method(Some(RD), s.rd.as_str(), Some(RD_SESSION), "SelectionRead", &(mime,)) else { continue };
            let Ok(fd) = reply.body().deserialize::<zbus::zvariant::OwnedFd>() else { continue };
            let mut f = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
            // 받은 파이프는 기다리지 않는 모드다 — 내용이 올 때까지(길어도 2초) 다시 읽는다. 실측: 그냥 읽으면 「잠시 쓸 수 없음」으로 끝났다
            let mut bytes = Vec::new();
            let mut buf = [0u8; 65536];
            let started = Instant::now();
            loop {
                match f.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => bytes.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        if started.elapsed() > Duration::from_secs(2) {
                            if bytes.is_empty() {
                                return Err(err("clipboard_failed", "The clipboard owner did not send its content within 2 s."));
                            }
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => return Err(err("clipboard_failed", e.to_string())),
                }
            }
            return Ok(Some(String::from_utf8_lossy(&bytes).into_owned()));
        }
        Ok(None)
    }
    fn clipboard_set(&self, text: &str) -> Result<(), OpError> {
        let s = self.ensure()?;
        *s.offered.lock().unwrap_or_else(|p| p.into_inner()) = text.to_string();
        let mut opts: HashMap<&str, ZValue> = HashMap::new();
        opts.insert("mime-types", ZValue::from(vec!["text/plain;charset=utf-8", "text/plain", "UTF8_STRING", "STRING"]));
        self.conn.call_method(Some(RD), s.rd.as_str(), Some(RD_SESSION), "SetSelection", &(opts,)).map(|_| ()).map_err(|e| err("clipboard_failed", format!("GNOME did not accept the clipboard content: {e}")))
    }

    fn launch(&self, args: LaunchArgs) -> OpResult {
        super::linux::launch(args)
    }

    fn recorder(&self, _path: &str, _w: i32, _h: i32, _fps: u32) -> Result<Box<dyn Recorder + Send>, OpError> {
        Err(err("unsupported", "Screen recording is not implemented for Linux guests yet."))
    }
}

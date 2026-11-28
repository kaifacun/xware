//! 게스트 안에서 도는 에이전트. **맥의 허브로 전화를 걸고**, 서로 토큰을 증명한 뒤, 온 일을 OS 별 손에 넘긴다.
//!
//! ★ 게스트 에이전트는 듣지 않는다. 재어서 정했다(2026-11-27): 듣는 게스트 에이전트는 윈도우 방화벽의 승인 창을 띄웠고
//!   맥 쪽은 「로컬 네트워크」 권한에 막혔다. 거는 게스트 에이전트는 둘 다 필요 없었다.
//! ★ 이 파일에는 OS 가 없다 — 윈도우든 우분투든 같은 통로·같은 인증·같은 줄 세우기를 쓴다.
#![cfg_attr(windows, windows_subsystem = "windows")]

mod extra;
mod ops;
mod platform;
mod vision;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use xware_proto::{auth, OpError, Request, Response, HELLO_TIMEOUT_MS, MAX_REQUEST_BYTES, PROTOCOL_VERSION};

//#region 기록 — 실행 파일 옆 `agent.log`. 친 글·화면은 적지 않는다(일의 이름과 결과 부호만)
fn dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| PathBuf::from("."))
}
/// 이 실행 파일 내용의 지문(FNV-1a 64). 맥 쪽이 「지금 도는 에이전트가 내가 가진 것과 같은 빌드인가」를 견준다
fn own_fingerprint() -> String {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let bytes = std::env::current_exe().ok().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let mut h: u64 = 0xcbf29ce484222325;
        for b in &bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{h:016x}")
    })
    .clone()
}
fn log(line: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir().join("agent.log")) {
        let _ = writeln!(f, "{secs} {line}");
    }
}
//#endregion

//#region 손의 임자 — 마우스·키보드는 바탕화면에 **하나**다
/// 한 VM 에 세션이 여럿 붙을 수 있다. 보는 일은 누구나 언제든 하지만, 손짓이 두 세션에서
/// 섞이면 둘 다 망가진다(한쪽이 연 메뉴를 다른 쪽 클릭이 닫는다). 그래서 손짓을 보낸 세션이
/// 손을 쥐고, 이만큼 가만히 있으면 저절로 놓는다. 쥔 동안 다른 세션의 손짓은 `desktop_busy` 로
/// **누가 쥐었는지와 함께** 돌려보낸다. 사람(사용자)의 손은 막지 못하고 막지도 않는다.
const LEASE_IDLE: Duration = Duration::from_secs(20);
const INPUT_OPS: &[&str] = &["move", "click", "scroll", "drag", "type", "key", "window_set", "launch"];

#[derive(Default)]
struct Lease(Option<(String, Instant)>);

impl Lease {
    fn holder(&self) -> Option<(&str, Duration)> {
        self.0.as_ref().filter(|(_, at)| at.elapsed() < LEASE_IDLE).map(|(h, at)| (h.as_str(), at.elapsed()))
    }
    fn take(&mut self, session: &str) -> Result<(), OpError> {
        if let Some((holder, idle)) = self.holder() {
            if holder != session {
                let left = (LEASE_IDLE - idle).as_secs() + 1;
                return Err(OpError::new(
                    "desktop_busy",
                    format!("Session {holder:?} is driving this desktop's mouse and keyboard. It frees itself after {}s without input (about {left}s from now), or when that session calls release. Looking (screenshot, observe, windows) is always allowed.", LEASE_IDLE.as_secs()),
                ));
            }
        }
        self.0 = Some((session.to_string(), Instant::now()));
        Ok(())
    }
    fn drop_for(&mut self, session: &str) -> bool {
        let mine = matches!(&self.0, Some((h, _)) if h == session);
        if mine {
            self.0 = None;
        }
        mine
    }
}
//#endregion

fn args<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, OpError> {
    let value = if value.is_null() { json!({}) } else { value };
    serde_json::from_value(value).map_err(|e| OpError::new("bad_args", e.to_string()))
}

/// 손짓의 인자에 `target`(장면의 번호)이 있으면 그 한가운데 좌표로 바꿔 넣는다. `prefix` 는 끌기의 도착점(`to`)용
fn resolve_targets(desktop: &dyn platform::Desktop, store: &ops::SceneStore, a: &mut Value) -> Result<(), OpError> {
    let Some(m) = a.as_object_mut() else { return Ok(()) };
    let scene = m.remove("scene").and_then(|v| v.as_u64());
    for (target_key, x_key, y_key) in [("target", "x", "y"), ("toTarget", "toX", "toY")] {
        if let Some(n) = m.remove(target_key).and_then(|v| v.as_u64()) {
            let scene = scene.ok_or_else(|| OpError::new("bad_args", "A target number needs the scene it came from: pass scene too."))?;
            let (x, y) = ops::resolve_target(desktop, store, scene, n)?;
            m.insert(x_key.into(), x.into());
            m.insert(y_key.into(), y.into());
        }
    }
    Ok(())
}

fn dispatch(desktop: &dyn platform::Desktop, scenes: &Mutex<ops::SceneStore>, op: &str, a: Value) -> Result<Value, OpError> {
    match op {
        "info" => desktop.info(),
        "windows" => desktop.windows(),
        "screenshot" => ops::screenshot(desktop, args(a)?),
        "observe" => ops::observe(desktop, args(a)?),
        "scene" => ops::scene(desktop, &mut scenes.lock().unwrap_or_else(|p| p.into_inner()), args(a)?),
        "wait_for" => ops::wait_for(desktop, args(a)?, None),
        "bench" => desktop.bench(),
        "focus" => desktop.focus(),
        "move" => desktop.pointer_move(args(a)?),
        "click" => desktop.click(args(a)?),
        "scroll" => desktop.scroll(args(a)?),
        "drag" => desktop.drag(args(a)?),
        "type" => desktop.type_text(args(a)?),
        "key" => desktop.key(args(a)?),
        "window_set" => desktop.window_set(args(a)?),
        "launch" => desktop.launch(args(a)?),
        "read_text" => extra::read_text(desktop, args(a)?),
        "clipboard_get" => Ok(match desktop.clipboard_get()? {
            Some(text) => json!({ "text": text, "chars": text.chars().count() }),
            None => json!({ "text": null, "note": "The clipboard holds no text (it is empty or holds a picture or files)." }),
        }),
        "clipboard_set" => {
            let a: xware_proto::ClipboardSetArgs = args(a)?;
            desktop.clipboard_set(&a.text)?;
            Ok(json!({ "set": true, "chars": a.text.chars().count() }))
        }
        "file_write" => extra::file_write(args(a)?),
        "file_read" => extra::file_read(args(a)?),
        "file_list" => extra::file_list(args(a)?),
        "record_stop" => extra::record_stop(),
        "record_status" => extra::record_status(),
        other => Err(OpError::new("unknown_op", format!("This agent has no operation named {other:?}. It knows: {}.", xware_proto::OPS.join(", ")))),
    }
}

fn read_line(reader: &mut BufReader<TcpStream>) -> std::io::Result<Option<String>> {
    let mut line = Vec::new();
    let n = reader.by_ref().take(MAX_REQUEST_BYTES as u64 + 1).read_until(b'\n', &mut line)?;
    if n == 0 {
        return Ok(None);
    }
    if line.len() > MAX_REQUEST_BYTES {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "line too long"));
    }
    Ok(Some(String::from_utf8_lossy(&line).into_owned()))
}

fn write_line(writer: &Mutex<TcpStream>, value: &impl serde::Serialize) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(value).unwrap_or_default();
    line.push(b'\n');
    writer.lock().unwrap_or_else(|p| p.into_inner()).write_all(&line)
}

struct Config {
    hub: String,
    vm: String,
    token: String,
}

/// 한 번의 통화: 걸고, 서로 증명하고, 끊길 때까지 일한다. 끊긴 까닭을 돌려준다
fn session(config: &Config, lease: &Arc<Mutex<Lease>>, gesture: &Arc<Mutex<()>>, scenes: &Arc<Mutex<ops::SceneStore>>) -> Result<(), String> {
    let addr = config.hub.parse().map_err(|e| format!("bad hub address {:?}: {e}", config.hub))?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(4)).map_err(|e| format!("connect: {e}"))?;
    let _ = stream.set_nodelay(true);
    // 줄이 죽었는지 OS 가 알아채게 한다. 실측(2026-11-28): 스냅샷으로 되돌려 재개된 게스트의 에이전트는 죽은 줄을 붙든 채 영영 다시 걸지 않았다
    //   (오가는 것이 없으면 읽기는 끝없이 기다린다). 10초 조용하면 5초마다 확인하게 한다
    let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&socket2::TcpKeepalive::new().with_time(Duration::from_secs(10)).with_interval(Duration::from_secs(5)));
    let writer = Arc::new(Mutex::new(stream.try_clone().map_err(|e| e.to_string())?));
    let mut reader = BufReader::new(stream);

    //#region 서로 증명 — 허브가 토큰을 쥐었음을 보기 전에는 아무 일도 받지 않는다
    let _ = reader.get_ref().set_read_timeout(Some(Duration::from_millis(HELLO_TIMEOUT_MS)));
    let my_nonce = auth::nonce();
    write_line(&writer, &json!({ "hello": "agent", "vm": config.vm, "nonce": my_nonce, "protocol": PROTOCOL_VERSION, "agentVersion": env!("CARGO_PKG_VERSION"), "build": own_fingerprint(), "os": std::env::consts::OS, "arch": std::env::consts::ARCH })).map_err(|e| e.to_string())?;
    let reply: Value = serde_json::from_str(&read_line(&mut reader).map_err(|e| format!("hello: {e}"))?.ok_or("hello: closed")?).map_err(|e| format!("hello: {e}"))?;
    let hub_proof = reply.get("proof").and_then(|v| v.as_str()).unwrap_or("");
    if !auth::verify(&config.token, "hub", &my_nonce, hub_proof) {
        // 토큰을 모르는 상대다. 우리 증명도 보내지 않고 끊는다
        return Err("the peer could not prove it holds the token".into());
    }
    let hub_nonce = reply.get("nonce").and_then(|v| v.as_str()).ok_or("hello: no nonce")?;
    write_line(&writer, &json!({ "proof": auth::proof(&config.token, "agent", hub_nonce) })).map_err(|e| e.to_string())?;
    let _ = reader.get_ref().set_read_timeout(None);
    log(&format!("connected hub={}", config.hub));
    //#endregion

    loop {
        let line = match read_line(&mut reader) {
            Ok(Some(l)) => l,
            Ok(None) => return Err("hub closed the connection".into()),
            Err(e) => return Err(format!("read: {e}")),
        };
        if line.trim().is_empty() {
            continue;
        }
        let request: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let _ = write_line(&writer, &Response { id: 0, ok: false, result: None, error: Some(OpError::new("bad_request", e.to_string())) });
                continue;
            }
        };
        // 일마다 스레드 하나: 긴 끌기가 도는 동안에도 다른 세션이 화면을 볼 수 있다
        let (writer, lease, gesture, scenes) = (writer.clone(), lease.clone(), gesture.clone(), scenes.clone());
        std::thread::spawn(move || {
            let started = Instant::now();
            let (id, op, session) = (request.id, request.op.clone(), request.session.clone());
            let outcome: Result<Value, OpError> = match op.as_str() {
                "shutdown" => {
                    log(&format!("shutdown session={session}"));
                    let _ = write_line(&writer, &Response { id, ok: true, result: Some(json!({ "stopping": true })), error: None });
                    std::process::exit(0);
                }
                "release" => Ok(json!({ "released": lease.lock().unwrap().drop_for(&session) })),
                // 허브가 알린다: 그 세션이 떠났다 — 쥐던 손을 그 자리에서 놓는다
                "session_gone" => Ok(json!({ "released": lease.lock().unwrap().drop_for(&session) })),
                "sessions" => Ok(json!({ "driving": lease.lock().unwrap().holder().map(|(h, idle)| json!({ "session": h, "idleMs": idle.as_millis() as u64 })), "idleReleaseMs": LEASE_IDLE.as_millis() as u64 })),
                _ => {
                    let is_input = INPUT_OPS.contains(&op.as_str());
                    let leased = if is_input { lease.lock().unwrap().take(&session) } else { Ok(()) };
                    leased.and_then(|()| {
                        // 손짓은 한 번에 하나만 — 두 세션의 누름·뗌이 섞이지 않게
                        let _one = is_input.then(|| gesture.lock().unwrap_or_else(|p| p.into_inner()));
                        let mut a = request.args;
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let d = platform::desktop()?;
                            let d = d.as_ref();
                            if !is_input {
                                if op == "record_start" {
                                    return extra::record_start(d, args(a)?, &session, &dir());
                                }
                                return dispatch(d, &scenes, &op, a);
                            }
                            //#region 손짓: 번호를 좌표로 → 하기 → 지켜보고 결과를 함께 낸다
                            resolve_targets(d, &scenes.lock().unwrap_or_else(|p| p.into_inner()), &mut a)?;
                            let opts = ops::AfterOpts::take(&mut a);
                            // `until`: 손짓 뒤에 기다릴 조건. 손짓을 **보내기 전에** 모양을 검사한다(틀린 조건 때문에 손짓만 나가지 않게)
                            let until: Option<xware_proto::WaitArgs> = match a.as_object_mut().and_then(|m| m.remove("until")) {
                                Some(v) => Some(args(v)?),
                                None => None,
                            };
                            let before = d.window_list();
                            let sent_at = Instant::now();
                            let mut result = dispatch(d, &scenes, &op, a)?;
                            if let Some(until) = until {
                                // 손짓은 이미 나갔다 — 기다림이 실패해도 그 사실을 결과에 싣고 간다
                                result["until"] = ops::wait_for(d, until, Some(&before)).unwrap_or_else(|e| json!({ "met": false, "error": e.code, "message": e.message }));
                            }
                            let mut after = ops::after(d, &mut scenes.lock().unwrap_or_else(|p| p.into_inner()), &opts, &before, sent_at);
                            // 그림은 맨 위로 올린다(맥 쪽이 거기서 꺼내 붙인다)
                            if let Some(data) = after.as_object_mut().and_then(|m| m.remove("data")) {
                                result["data"] = data;
                            }
                            result["after"] = after;
                            Ok(result)
                            //#endregion
                        }))
                        .unwrap_or_else(|_| Err(OpError::new("internal", "The agent hit an internal error while doing this. Held buttons and keys were released on the way out.")));
                        if is_input {
                            // 끝난 때부터 다시 센다 (긴 끌기 뒤에 곧바로 뺏기지 않게)
                            lease.lock().unwrap().0 = Some((session.clone(), Instant::now()));
                        }
                        r
                    })
                }
            };
            log(&format!("op={op} session={session} ms={} result={}", started.elapsed().as_millis(), outcome.as_ref().map(|_| "ok").unwrap_or_else(|e| e.code.as_str())));
            let response = match outcome {
                Ok(result) => Response { id, ok: true, result: Some(result), error: None },
                Err(error) => Response { id, ok: false, result: None, error: Some(error) },
            };
            let _ = write_line(&writer, &response);
        });
    }
}

fn main() {
    //#region 설정: 실행 파일 옆 `agent.json` {"hub":"<맥 주소>:<포트>","vm":"<VM 열쇠>"} 와 `agent-token`
    // 심을 때 맥이 써 넣는다 — 맥 주소를 `.1` 로 짐작하지 않는다
    let config = (|| -> Result<Config, String> {
        let text = std::fs::read_to_string(dir().join("agent.json")).map_err(|e| format!("agent.json: {e}"))?;
        let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("agent.json: {e}"))?;
        let field = |k: &str| v.get(k).and_then(|x| x.as_str()).map(|s| s.to_string()).ok_or(format!("agent.json: no {k}"));
        let token = std::fs::read_to_string(dir().join("agent-token")).map_err(|e| format!("agent-token: {e}"))?.trim().to_string();
        // ★ 토큰 없이는 돌지 않는다 — 인증 없는 제어 통로는 세우지 않는다
        if token.len() < 32 {
            return Err("agent-token: too short".into());
        }
        Ok(Config { hub: field("hub")?, vm: field("vm")?, token })
    })();
    let config = match config {
        Ok(c) => c,
        Err(e) => {
            log(&format!("fatal {e}"));
            std::process::exit(2);
        }
    };
    //#endregion
    log(&format!("start version={} arch={} pid={} hub={}", env!("CARGO_PKG_VERSION"), std::env::consts::ARCH, std::process::id(), config.hub));

    let lease = Arc::new(Mutex::new(Lease::default()));
    let gesture = Arc::new(Mutex::new(()));
    let scenes = Arc::new(Mutex::new(ops::SceneStore::default()));
    let mut wait = Duration::from_millis(500);
    let mut last_reason = String::new();
    loop {
        let started = Instant::now();
        let reason = session(&config, &lease, &gesture, &scenes).err().unwrap_or_default();
        // 같은 까닭을 줄줄이 적지 않는다(허브가 꺼져 있으면 몇 초마다 같은 줄이 쌓인다)
        if reason != last_reason {
            log(&format!("disconnected reason={reason}"));
            last_reason = reason;
        }
        // 오래 붙어 있다 끊겼으면 곧바로 다시 건다. 못 붙고 있으면 5초까지 늘린다
        wait = if started.elapsed() > Duration::from_secs(10) { Duration::from_millis(500) } else { (wait * 2).min(Duration::from_secs(5)) };
        std::thread::sleep(wait);
    }
}

//! 허브 — 맥에서 오래 사는 단 하나의 프로세스. 게스트 에이전트들의 전화를 받고(TCP), 세션들의 일을 거기로 나른다(유닉스 소켓).
//!
//! 왜 따로 사는가: MCP 서버는 에이전트 세션마다 하나씩 뜨고 사라진다. 게스트 에이전트가 걸 **한 자리**가 있어야 하고,
//! 여러 세션·여러 VM 이 그 한 자리에서 만난다.
//!
//!   세션 A ─┐                         ┌─ 게스트 에이전트(윈도우 VM)
//!   세션 B ─┼─ hub.sock (0600) ─ 허브 ─┼─ 게스트 에이전트(우분투 VM)   ← 게스트 에이전트가 건다
//!   앱     ─┘                         └─ …
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use xware_proto::{auth, Response, HELLO_TIMEOUT_MS, HUB_PORT};

use crate::store;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// 게스트 에이전트가 답하기를 기다리는 한도. 게스트 에이전트 안의 가장 긴 일(`wait_for` 120초, 손짓 뒤 `until` 120초 + 지켜보기 15초)보다 길어야 한다 —
/// 짧으면 게스트 에이전트는 아직 기다리는데 맥 쪽이 먼저 "결과 불명" 이라 답한다
const AGENT_REPLY: Duration = Duration::from_secs(150);

/// 이 실행 파일의 지문(판본 + 크기 + 내용 해시). 다시 지으면 판본 글자는 그대로라도 지문이 달라져, 묵은 허브를 알아본다.
/// ★ 고친 때(mtime)는 쓰지 않는다 — 같은 파일을 복사해 둔 것(앱 번들 안의 xware-mcp)이 다른 판으로 읽혀,
///   두 자리의 서버가 서로의 허브를 번갈아 내리게 된다
pub fn build_id() -> String {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let bytes = std::env::current_exe().ok().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let mut h: u64 = 0xcbf29ce484222325;
        for b in &bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        format!("{VERSION}-{}-{h:016x}", bytes.len())
    })
    .clone()
}

/// 세션(MCP 서버·앱)과 허브가 주고받는 말의 판. 이 수가 다르면 서로 알아듣지 못한다
pub const HUB_PROTOCOL: u32 = 1;

/// 이 실행 파일을 빌드한 때(유닉스 초). 더 새 빌드가 허브를 맡는다
pub fn build_epoch() -> u64 {
    env!("XWARE_BUILD_EPOCH").parse().unwrap_or(0)
}

pub fn socket_path() -> PathBuf {
    store::root().join("hub.sock")
}

struct Link {
    writer: Mutex<TcpStream>,
    pending: Mutex<HashMap<u64, mpsc::Sender<Response>>>,
    info: Value,
    peer: String,
    since: Instant,
}
type Links = Arc<Mutex<HashMap<String, Arc<Link>>>>;

fn log(line: &str) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(store::root().join("hub.log")) {
        let _ = writeln!(f, "{secs} {line}");
    }
}

//#region 누구의 전화를 받는가 — VM 망에서 온 것만
/// 맥의 VM 망(vmnet 다리) 주소들. `ifconfig` 의 bridge100 이상·vmnet 에 붙은 것만 센다
/// (bridge0 은 썬더볼트 다리라 바깥 망일 수 있다)
pub fn vm_subnets() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let text = std::process::Command::new("/sbin/ifconfig").output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let mut out = Vec::new();
    let mut on_vm_bridge = false;
    for line in text.lines() {
        if !line.starts_with(|c: char| c.is_whitespace()) {
            let name = line.split(':').next().unwrap_or("");
            on_vm_bridge = name.starts_with("vmnet") || name.strip_prefix("bridge").and_then(|n| n.parse::<u32>().ok()).map(|n| n >= 100).unwrap_or(false);
        } else if on_vm_bridge {
            let w: Vec<&str> = line.split_whitespace().collect();
            if w.first() == Some(&"inet") && w.len() >= 4 {
                if let (Ok(ip), Some(mask)) = (w[1].parse::<Ipv4Addr>(), w[3].strip_prefix("0x").and_then(|m| u32::from_str_radix(m, 16).ok())) {
                    out.push((ip, Ipv4Addr::from(mask)));
                }
            }
        }
    }
    out
}

fn from_vm_network(peer: IpAddr) -> bool {
    let IpAddr::V4(p) = peer else { return false };
    vm_subnets().iter().any(|(ip, mask)| u32::from(p) & u32::from(*mask) == u32::from(*ip) & u32::from(*mask))
}

/// 게스트가 걸어야 할 맥 주소: 그 게스트와 같은 망에 있는 맥의 주소
pub fn host_address_for(guest_ip: &str) -> Option<String> {
    let g: Ipv4Addr = guest_ip.parse().ok()?;
    vm_subnets().into_iter().find(|(ip, mask)| u32::from(g) & u32::from(*mask) == u32::from(*ip) & u32::from(*mask)).map(|(ip, _)| format!("{ip}:{HUB_PORT}"))
}
//#endregion

fn read_line(reader: &mut impl BufRead) -> Option<String> {
    let mut line = String::new();
    match reader.take(64 * 1024 * 1024).read_line(&mut line) {
        Ok(n) if n > 0 => Some(line),
        _ => None,
    }
}

//#region 게스트 에이전트 쪽
fn serve_agent(stream: TcpStream, links: Links) {
    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    let Ok(peer_ip) = stream.peer_addr().map(|a| a.ip()) else { return };
    // 시험 이음새: `XWARE_TEST_ALLOW_LOOPBACK_AGENT=1` 이면 이 Mac 자신에서 온 연결도 받는다(Docker 안의 리눅스 에이전트를 재려는 것).
    // 토큰 증명은 그대로 거친다. 평소에는 꺼져 있다
    let loopback_ok = peer_ip.is_loopback() && std::env::var("XWARE_TEST_ALLOW_LOOPBACK_AGENT").as_deref() == Ok("1");
    if !from_vm_network(peer_ip) && !loopback_ok {
        log(&format!("refused peer={peer} reason=not_from_a_vm_network"));
        return;
    }
    let _ = stream.set_nodelay(true);
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    let _ = reader.get_ref().set_read_timeout(Some(Duration::from_millis(HELLO_TIMEOUT_MS)));

    //#region 서로 증명
    let Some(hello) = read_line(&mut reader).and_then(|l| serde_json::from_str::<Value>(&l).ok()) else { return };
    let vm = hello.get("vm").and_then(|v| v.as_str()).unwrap_or("").to_string();
    // 폴더 이름으로 쓰이므로 열쇠 모양만 받는다
    if vm.len() != 16 || !vm.bytes().all(|b| b.is_ascii_hexdigit()) {
        log(&format!("refused peer={peer} reason=bad_vm_key"));
        return;
    }
    let Some(token) = std::fs::read_to_string(store::root().join("vms").join(&vm).join("agent-token")).ok().map(|t| t.trim().to_string()).filter(|t| t.len() >= 32) else {
        log(&format!("refused peer={peer} vm={vm} reason=no_token_for_that_vm"));
        return;
    };
    let agent_nonce = hello.get("nonce").and_then(|v| v.as_str()).unwrap_or("");
    let my_nonce = auth::nonce();
    if writeln!(writer, "{}", json!({ "proof": auth::proof(&token, "hub", agent_nonce), "nonce": my_nonce })).is_err() {
        return;
    }
    let proof = read_line(&mut reader).and_then(|l| serde_json::from_str::<Value>(&l).ok()).and_then(|v| v.get("proof").and_then(|p| p.as_str()).map(|s| s.to_string())).unwrap_or_default();
    if !auth::verify(&token, "agent", &my_nonce, &proof) {
        log(&format!("refused peer={peer} vm={vm} reason=bad_proof"));
        return;
    }
    let _ = reader.get_ref().set_read_timeout(None);
    //#endregion

    let link = Arc::new(Link { writer: Mutex::new(writer), pending: Mutex::new(HashMap::new()), info: hello, peer: peer.clone(), since: Instant::now() });
    // 같은 VM 의 옛 연결은 새 것으로 갈린다(게스트 에이전트가 다시 걸었다는 것은 옛 줄이 죽었다는 뜻이다)
    links.lock().unwrap().insert(vm.clone(), link.clone());
    log(&format!("agent connected vm={vm} peer={peer}"));
    while let Some(line) = read_line(&mut reader) {
        if let Ok(response) = serde_json::from_str::<Response>(&line) {
            if let Some(tx) = link.pending.lock().unwrap().remove(&response.id) {
                let _ = tx.send(response);
            }
        }
    }
    // 끊겼다: 기다리던 일들은 보낸 쪽이 사라지며 "결과 불명" 으로 깨어난다
    link.pending.lock().unwrap().clear();
    let mut all = links.lock().unwrap();
    if all.get(&vm).map(|l| Arc::ptr_eq(l, &link)).unwrap_or(false) {
        all.remove(&vm);
    }
    log(&format!("agent gone vm={vm} peer={peer}"));
}

fn send_to_agent(link: &Link, id: u64, session: &str, op: &str, args: Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(&json!({ "id": id, "session": session, "op": op, "args": args })).unwrap_or_default();
    line.push(b'\n');
    link.writer.lock().unwrap_or_else(|p| p.into_inner()).write_all(&line)
}
//#endregion

//#region 세션 쪽 (유닉스 소켓 — 파일 권한 0600 이 곧 인증이다)
fn serve_client(stream: UnixStream, links: Links, ids: Arc<AtomicU64>, build: Arc<String>) {
    let Ok(mut writer) = stream.try_clone() else { return };
    let mut reader = BufReader::new(stream);
    // 이 연결이 손댄 (VM, 세션) — 끊기면 쥐던 손을 놓게 한다
    let mut touched: Vec<(String, String)> = Vec::new();
    while let Some(line) = read_line(&mut reader) {
        let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let op = req.get("op").and_then(|v| v.as_str()).unwrap_or("");
        let vm = req.get("vm").and_then(|v| v.as_str()).unwrap_or("");
        let session = req.get("session").and_then(|v| v.as_str()).unwrap_or("unnamed");
        let fail = |code: &str, message: String| json!({ "id": id, "ok": false, "error": { "code": code, "message": message } });
        let reply = match op {
            "hub_info" => {
                let agents: Vec<Value> = links.lock().unwrap().iter().map(|(vm, l)| json!({ "vm": vm, "peer": l.peer, "connectedSecs": l.since.elapsed().as_secs(), "os": l.info.get("os"), "arch": l.info.get("arch"), "agentVersion": l.info.get("agentVersion"), "agentBuild": l.info.get("build") })).collect();
                json!({ "id": id, "ok": true, "result": { "version": VERSION, "build": build.as_str(), "epoch": build_epoch(), "hubProtocol": HUB_PROTOCOL, "pid": std::process::id(), "port": HUB_PORT, "agents": agents } })
            }
            "hub_exit" => {
                let _ = writeln!(writer, "{}", json!({ "id": id, "ok": true, "result": { "exiting": true } }));
                log("exit requested");
                let _ = std::fs::remove_file(socket_path());
                std::process::exit(0);
            }
            _ => {
                let link = links.lock().unwrap().get(vm).cloned();
                match link {
                    None => fail("agent_not_connected", String::new()),
                    Some(link) => {
                        if !touched.iter().any(|(v, s)| v == vm && s == session) {
                            touched.push((vm.to_string(), session.to_string()));
                        }
                        let hub_id = ids.fetch_add(1, Ordering::Relaxed);
                        let (tx, rx) = mpsc::channel();
                        link.pending.lock().unwrap().insert(hub_id, tx);
                        match send_to_agent(&link, hub_id, session, op, req.get("args").cloned().unwrap_or(json!({}))) {
                            // 보내지 못했다 = 게스트 에이전트는 이 일을 받지 못했다. 되풀이해도 된다
                            Err(e) => {
                                link.pending.lock().unwrap().remove(&hub_id);
                                fail("agent_not_connected", format!("send failed: {e}"))
                            }
                            Ok(()) => match rx.recv_timeout(AGENT_REPLY) {
                                Ok(r) => json!({ "id": id, "ok": r.ok, "result": r.result, "error": r.error }),
                                // ★ 보낸 **뒤에** 끊겼거나 답이 없다 = 들어갔는지 모른다. 위의 "못 보냈다" 와 이름을 가른다
                                Err(mpsc::RecvTimeoutError::Disconnected) => fail("agent_connection_lost", "The agent's connection dropped after this was sent to it.".into()),
                                Err(mpsc::RecvTimeoutError::Timeout) => {
                                    link.pending.lock().unwrap().remove(&hub_id);
                                    fail("agent_timeout", format!("The agent did not answer within {} s.", AGENT_REPLY.as_secs()))
                                }
                            },
                        }
                    }
                }
            }
        };
        if writeln!(writer, "{reply}").is_err() {
            break;
        }
    }
    for (vm, session) in touched {
        if let Some(link) = links.lock().unwrap().get(&vm).cloned() {
            let _ = send_to_agent(&link, ids.fetch_add(1, Ordering::Relaxed), &session, "session_gone", json!({}));
        }
    }
}
//#endregion

/// 허브로 산다. 돌아오지 않는다. 이미 다른 허브가 살아 있으면 조용히 물러난다
pub fn serve() -> ! {
    let _ = std::fs::create_dir_all(store::root());
    let path = socket_path();
    if UnixStream::connect(&path).is_ok() {
        std::process::exit(0);
    }
    // ★ TCP 를 묶는 것이 곧 자물쇠다 — 둘째 허브는 여기서 실패하고 물러난다
    let tcp = match TcpListener::bind(("0.0.0.0", HUB_PORT)) {
        Ok(l) => l,
        Err(e) => {
            log(&format!("fatal bind port={HUB_PORT} error={e}"));
            std::process::exit(3);
        }
    };
    let _ = std::fs::remove_file(&path);
    let unix = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            log(&format!("fatal bind socket={} error={e}", path.display()));
            std::process::exit(3);
        }
    };
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    log(&format!("hub up version={VERSION} pid={} port={HUB_PORT}", std::process::id()));
    let links: Links = Arc::new(Mutex::new(HashMap::new()));
    let ids = Arc::new(AtomicU64::new(1));
    // 뜰 때의 지문을 쥔다 — 그 뒤에 파일이 갈려도 이 허브는 옛 것이다
    let build = Arc::new(build_id());
    {
        let links = links.clone();
        std::thread::spawn(move || {
            for stream in tcp.incoming().flatten() {
                let links = links.clone();
                std::thread::spawn(move || serve_agent(stream, links));
            }
        });
    }
    for stream in unix.incoming().flatten() {
        let (links, ids, build) = (links.clone(), ids.clone(), build.clone());
        std::thread::spawn(move || serve_client(stream, links, ids, build));
    }
    std::process::exit(0)
}

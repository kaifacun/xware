//! 세션(MCP 서버·앱)이 허브를 거쳐 게스트 에이전트에게 일을 시키는 쪽.
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

use crate::{hub, store, Fail, Res};

pub fn token_path(vmx: &str) -> std::path::PathBuf {
    store::vm_dir(vmx).join("agent-token")
}

pub fn token(vmx: &str) -> Option<String> {
    std::fs::read_to_string(token_path(vmx)).ok().map(|t| t.trim().to_string()).filter(|t| t.len() >= 32)
}

pub struct Hub {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
}

fn dial() -> Option<UnixStream> {
    let s = UnixStream::connect(hub::socket_path()).ok()?;
    // 허브가 게스트 에이전트를 기다리는 한도(150초)보다 길게
    let _ = s.set_read_timeout(Some(Duration::from_secs(170)));
    Some(s)
}

/// 허브를 띄운다 — 우리 실행 파일을 `hub` 모드로, 이 세션보다 오래 살게 떼어서
fn spawn_hub() -> Res<()> {
    let exe = std::env::current_exe().map_err(|e| Fail::new("hub_unavailable", format!("cannot find our own executable: {e}")))?;
    Command::new(exe).arg("hub").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn().map_err(|e| Fail::new("hub_unavailable", format!("could not start the hub: {e}")))?;
    Ok(())
}

impl Hub {
    /// 허브에 붙는다. 없으면 띄우고, 판본이 다르면(다시 지은 뒤의 묵은 허브) 갈아 세운다
    pub fn connect() -> Res<Hub> {
        for attempt in 0..2 {
            let mut stream = dial();
            if stream.is_none() {
                spawn_hub()?;
                for _ in 0..40 {
                    std::thread::sleep(Duration::from_millis(75));
                    stream = dial();
                    if stream.is_some() {
                        break;
                    }
                }
            }
            let Some(stream) = stream else {
                return Err(Fail::new("hub_unavailable", format!("The X Ware hub did not come up. See {}.", store::root().join("hub.log").display())));
            };
            let writer = stream.try_clone().map_err(|e| Fail::new("hub_unavailable", e.to_string()))?;
            let mut hub = Hub { reader: BufReader::new(stream), writer, next_id: 1 };
            let info = hub.raw("", "", "hub_info", json!({}))?;
            if info.get("build").and_then(|v| v.as_str()) == Some(hub::build_id().as_str()) || attempt == 1 {
                return Ok(hub);
            }
            // ★ 한 방향으로만 갈아 세운다: **더 새 빌드만** 묵은 허브를 내린다. 앱을 업데이트한 뒤에도
            //   그 전에 뜬 세션은 옛 실행 파일로 돌고 있다 — 서로의 허브를 번갈아 내리면 둘 다 일을 못 한다.
            //   옛 세션은 새 허브를 그대로 쓴다(말의 판이 같을 때). 판이 다르면 까닭을 말하고 멎는다
            let hub_epoch = info.get("epoch").and_then(|v| v.as_u64()).unwrap_or(0);
            if hub_epoch >= hub::build_epoch() {
                if info.get("hubProtocol").and_then(|v| v.as_u64()).unwrap_or(1) == hub::HUB_PROTOCOL as u64 {
                    return Ok(hub);
                }
                return Err(Fail::new("xware_updated", "X Ware was updated while this session was running, and the new version speaks a different protocol. Restart this agent session (in Claude Code: run /mcp and reconnect xware, or start a new session)."));
            }
            // ⚠️ 묵은 허브를 내리면 거기 붙어 있던 다른 세션의 연결도 끊긴다(그 세션은 다음 호출에서 다시 붙는다)
            let _ = hub.raw("", "", "hub_exit", json!({}));
            std::thread::sleep(Duration::from_millis(300));
        }
        unreachable!()
    }

    pub fn info(&mut self) -> Res<Value> {
        self.raw("", "", "hub_info", json!({}))
    }

    fn raw(&mut self, vm_key: &str, session: &str, op: &str, args: Value) -> Res<Value> {
        let id = self.next_id;
        self.next_id += 1;
        let lost = |e: String| Fail::new("hub_connection_lost", format!("The connection to the X Ware hub broke ({e})."));
        writeln!(self.writer, "{}", json!({ "id": id, "vm": vm_key, "session": session, "op": op, "args": args })).map_err(|e| lost(e.to_string()))?;
        let mut reply = String::new();
        if self.reader.read_line(&mut reply).map_err(|e| lost(e.to_string()))? == 0 {
            return Err(lost("closed".into()));
        }
        let v: Value = serde_json::from_str(&reply).map_err(|e| Fail::new("hub_protocol", e.to_string()))?;
        if v.get("ok").and_then(|o| o.as_bool()) == Some(true) {
            return Ok(v.get("result").cloned().unwrap_or(Value::Null));
        }
        let e = v.get("error").cloned().unwrap_or(Value::Null);
        Err(Fail::new(e.get("code").and_then(|c| c.as_str()).unwrap_or("hub_protocol"), e.get("message").and_then(|m| m.as_str()).unwrap_or("")))
    }

    /// 그 VM 의 게스트 에이전트에게 일을 시킨다
    pub fn call(&mut self, vmx: &str, session: &str, op: &str, args: Value) -> Res<Value> {
        match self.raw(&store::vm_key(vmx), session, op, args) {
            // 까닭이 여럿이고 허브는 가르지 못한다 — 여기서 아는 만큼 가른다
            Err(e) if e.code == "agent_not_connected" => Err(if token(vmx).is_none() {
                Fail::new("agent_not_installed", "No agent has been installed in this virtual machine from this Mac (there is no agent token for it). Call doctor with fix true (it installs and starts the agent), or agent_install. Until then only the host tools (power, snapshots, vm_screenshot) work.")
            } else {
                Fail::new("agent_not_connected", "The agent in this virtual machine is installed but has not called in to this Mac. Either the VM is not running, nobody is logged in to its desktop, the agent was stopped, or it was installed before the Mac's address on the VM network changed. A running agent redials within 5 seconds, so try again shortly; if it stays down call doctor, which finds the cause and with fix true starts the VM, signs in and restarts the agent.")
            }),
            Err(e) if e.code == "agent_connection_lost" || e.code == "agent_timeout" => Err(Fail::new(&e.code, format!("{} Whether the action took effect is unknown and X Ware does not repeat it: look at the screen before sending it again.", e.message))),
            other => other,
        }
    }
}

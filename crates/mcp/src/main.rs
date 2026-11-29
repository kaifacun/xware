//! 에이전트(Claude Code·Codex 등)가 stdio 로 띄우는 MCP 서버. 실행 파일 하나다 — node 가 필요 없다.
//!
//! 두 갈래로 일을 넘긴다:
//!   · 손짓과 눈(클릭·타이핑·화면·관찰) → 게스트 에이전트 (TCP, 빠르다)
//!   · 생사(켜기·끄기·스냅샷)        → vmrun (느리다)
//! 도구는 전부 `vm` 을 받는다 — VM 이 여럿이면 어느 것인지 말해야 하고, 하나뿐이면 비워도 된다.
mod tools;

use std::io::{BufRead, Write};

use serde_json::{json, Value};
use xware_host::agent::Hub;
use xware_host::{fusion, Fail, Res};

const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct Server {
    /// 이 세션의 이름. 게스트 에이전트가 "누가 몰고 있는지" 를 이 이름으로 말한다
    pub session: String,
    /// 허브로 가는 연결 하나 — 어느 VM 의 게스트 에이전트이든 이 줄로 간다
    hub: Option<Hub>,
    /// 이 Mac 이 만든 scene(글자 읽기로 번호를 붙인 것): VM → (scene 번호, 번호별 화면 좌표). 게스트 에이전트가 scene 을 못 내는 게스트(Linux)에서 쓴다
    pub host_scenes: std::collections::HashMap<String, (u64, Vec<(i64, i64)>)>,
}

impl Server {
    pub fn hub(&mut self) -> Res<&mut Hub> {
        if self.hub.is_none() {
            self.hub = Some(Hub::connect()?);
        }
        Ok(self.hub.as_mut().unwrap())
    }

    /// 그 VM 의 게스트 에이전트를 부른다. ★ 허브와의 줄이 죽었으면 버리고 **이 일은 되풀이하지 않는다** —
    /// 들어갔는지 모르는 손짓을 스스로 다시 보내지 않는다. 다음 호출이 새로 붙는다
    pub fn agent_call(&mut self, vmx: &str, op: &str, args: Value) -> Res<Value> {
        let session = self.session.clone();
        let r = self.hub()?.call(vmx, &session, op, args);
        if matches!(&r, Err(e) if e.code == "hub_connection_lost") {
            self.hub = None;
        }
        r
    }
}

pub fn resolve(args: &Value) -> Res<fusion::Vm> {
    fusion::resolve_vm(args.get("vm").and_then(|v| v.as_str()))
}

fn session_name() -> String {
    std::env::var("XWARE_SESSION").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| {
        let cwd = std::env::current_dir().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_else(|| "session".into());
        format!("{cwd}-{}", std::process::id())
    })
}

fn tool_result(outcome: Res<tools::Output>) -> Value {
    match outcome {
        Ok(out) => {
            let mut content = vec![json!({ "type": "text", "text": out.result.to_string() })];
            if let Some((mime, data)) = out.image {
                content.push(json!({ "type": "image", "data": data, "mimeType": mime }));
            }
            json!({ "content": content })
        }
        Err(Fail { code, message }) => json!({ "isError": true, "content": [{ "type": "text", "text": json!({ "error": code, "message": message }).to_string() }] }),
    }
}

fn main() {
    // `xware-mcp hub` — 허브로 산다(세션들이 스스로 띄운다. 사람이 칠 일은 없다)
    if std::env::args().nth(1).as_deref() == Some("hub") {
        xware_host::hub::serve();
    }
    //#region `xware-mcp ocr <그림 파일> [횟수]` — 호스트 글자 읽기를 그림 파일로 재어 본다. `--json <파일> <너비> <높이> <언어,…>` 는 서버가 제 자식으로 부르는 꼴이다
    if std::env::args().nth(1).as_deref() == Some("ocr") {
        let a: Vec<String> = std::env::args().skip(2).collect();
        if a.first().map(|s| s.as_str()) == Some("--json") {
            let bytes = std::fs::read(a.get(1).cloned().unwrap_or_default()).unwrap_or_default();
            let (w, h) = (a.get(2).and_then(|v| v.parse().ok()).unwrap_or(1.0), a.get(3).and_then(|v| v.parse().ok()).unwrap_or(1.0));
            let langs: Vec<&str> = a.get(4).map(|l| l.split(',').collect()).unwrap_or_else(|| vec!["ko-KR", "en-US"]);
            // 다섯째 인자: 읽는 방식(JSON) — {"noCorrection":bool,"customWords":[…]}
            let o: Value = a.get(5).and_then(|t| serde_json::from_str(t).ok()).unwrap_or(Value::Null);
            let options = xware_host::ocr::Options { no_correction: o["noCorrection"].as_bool().unwrap_or(false), custom_words: o["customWords"].as_array().map(|w| w.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default(), find: o["find"].as_str().map(|s| s.to_string()), loose: o["loose"].as_bool().unwrap_or(false), words: o["words"].as_bool().unwrap_or(false) };
            match xware_host::ocr::read_with(&bytes, w, h, &langs, &options) {
                Ok(lines) => println!("{}", json!({ "lines": lines.iter().map(|l| json!([l.text, l.rect.0, l.rect.1, l.rect.2, l.rect.3, l.confidence, l.hits.iter().map(|(r, t)| json!([r.0, r.1, r.2, r.3, t])).collect::<Vec<_>>(), l.words.iter().map(|(r, t)| json!([r.0, r.1, r.2, r.3, t])).collect::<Vec<_>>()])).collect::<Vec<_>>() })),
                Err(e) => println!("{}", json!({ "error": e.code, "message": e.message })),
            }
            return;
        }
        let bytes = std::fs::read(a.first().cloned().unwrap_or_default()).unwrap_or_default();
        let times: usize = a.get(1).and_then(|n| n.parse().ok()).unwrap_or(1);
        for i in 0..times {
            let t = std::time::Instant::now();
            match xware_host::ocr::read(&bytes, 1.0, 1.0, &["ko-KR", "en-US"]) {
                Ok(lines) => println!("{i}: {} lines in {} ms; first: {:?}", lines.len(), t.elapsed().as_millis(), lines.first().map(|l| l.text.clone())),
                Err(e) => println!("{i}: {}: {} ({} ms)", e.code, e.message, t.elapsed().as_millis()),
            }
        }
        return;
    }
    //#endregion
    //#region `xware-mcp doctor [--fix] [--json] [--vm <이름>]` — 사람이 터미널에서 돌리는 점검
    if std::env::args().nth(1).as_deref() == Some("doctor") {
        let flags: Vec<String> = std::env::args().skip(2).collect();
        let mut server = Server { session: session_name(), hub: None, host_scenes: Default::default() };
        // `--vm <이름 또는 .vmx 경로>`: 라이브러리에 VM 이 여럿일 때
        let mut args = json!({ "fix": flags.iter().any(|f| f == "--fix") });
        if let Some(vm) = flags.iter().position(|f| f == "--vm").and_then(|i| flags.get(i + 1)) {
            args["vm"] = vm.clone().into();
        }
        let out = match tools::call(&mut server, "doctor", args) {
            Ok(o) => o.result,
            Err(Fail { code, message }) => {
                eprintln!("doctor could not run: {code}: {message}");
                std::process::exit(2);
            }
        };
        if flags.iter().any(|f| f == "--json") {
            println!("{out}");
        } else {
            println!("X Ware doctor\n");
            for c in out["checks"].as_array().into_iter().flatten() {
                let mark = match c["status"].as_str().unwrap_or("") { "ok" => "✓", "warn" => "!", "fail" => "✗", _ => "·" };
                println!(" {mark} {}  —  {}", c["title"].as_str().unwrap_or(""), c["found"].as_str().unwrap_or(""));
                for step in c["fix"]["steps"].as_array().into_iter().flatten() {
                    println!("       {}", step.as_str().unwrap_or(""));
                }
            }
            for d in out["fixed"].as_array().into_iter().flatten() {
                println!("\n fixed: {} ({})", d["did"].as_str().unwrap_or(""), if d["ok"] == true { "ok" } else { "did not work" });
            }
            println!("\n{}\n→ {}", if out["ready"] == true { "READY" } else { "NOT READY" }, out["next"].as_str().unwrap_or(""));
        }
        std::process::exit(if out["ready"] == true { 0 } else { 1 });
    }
    //#endregion
    //#region `xware-mcp call <도구> ['<json 인자>'] [--image <파일>]` — 에이전트 없이 도구 하나를 손으로 부른다
    let argv: Vec<String> = std::env::args().collect();
    if argv.get(1).map(|s| s.as_str()) == Some("call") {
        let Some(name) = argv.get(2) else {
            eprintln!("usage: xware-mcp call <tool> ['<json args>'] [--image <file>]\ntools: {}", tools::names().join(" "));
            std::process::exit(2);
        };
        if !tools::exists(name) {
            eprintln!("unknown tool {name:?}. tools: {}", tools::names().join(" "));
            std::process::exit(2);
        }
        let args = match argv.get(3).filter(|a| !a.starts_with("--")).map(|a| serde_json::from_str::<Value>(a)) {
            Some(Ok(v)) => v,
            Some(Err(e)) => {
                eprintln!("the arguments are not JSON: {e}");
                std::process::exit(2);
            }
            None => json!({}),
        };
        let image_out = argv.iter().position(|a| a == "--image").and_then(|i| argv.get(i + 1));
        let mut server = Server { session: session_name(), hub: None, host_scenes: Default::default() };
        let started = std::time::Instant::now();
        match tools::call(&mut server, name, args) {
            Ok(out) => {
                println!("{}", out.result);
                if let (Some((_, data)), Some(path)) = (&out.image, image_out) {
                    match tools::unbase64(data).and_then(|b| std::fs::write(path, b).ok()) {
                        Some(()) => eprintln!("image written to {path}"),
                        None => eprintln!("could not write the image to {path}"),
                    }
                }
                eprintln!("{} ms", started.elapsed().as_millis());
            }
            Err(Fail { code, message }) => {
                println!("{}", json!({ "error": code, "message": message }));
                std::process::exit(1);
            }
        }
        return;
    }
    //#endregion
    let mut server = Server { session: session_name(), hub: None, host_scenes: Default::default() };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            let _ = writeln!(stdout, "{}", json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "Parse error" } }));
            let _ = stdout.flush();
            continue;
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or(json!({}));
        let reply: Option<Result<Value, (i64, String)>> = match method {
            "initialize" => Some(Ok(json!({
                // 클라이언트가 말한 판을 그대로 받는다(우리가 쓰는 것은 도구뿐이라 판마다 같다)
                "protocolVersion": params.get("protocolVersion").cloned().unwrap_or(json!("2025-06-18")),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "xware", "version": VERSION },
                "instructions": tools::INSTRUCTIONS,
            }))),
            "ping" => Some(Ok(json!({}))),
            "tools/list" => Some(Ok(json!({ "tools": tools::list() }))),
            "tools/call" => {
                let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                Some(if tools::exists(&name) { Ok(tool_result(tools::call(&mut server, &name, args))) } else { Err((-32602, format!("Unknown tool: {name}"))) })
            }
            // 알림에는 답하지 않는다
            m if m.starts_with("notifications/") => None,
            _ if id.is_none() => None,
            other => Some(Err((-32601, format!("Method not found: {other}")))),
        };
        if let (Some(id), Some(reply)) = (id, reply) {
            let out = match reply {
                Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                Err((code, message)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } }),
            };
            if writeln!(stdout, "{out}").and_then(|_| stdout.flush()).is_err() {
                break;
            }
        }
    }
}

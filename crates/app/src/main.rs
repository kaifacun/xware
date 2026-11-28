//! X Ware 상태 앱. 창 하나에 준비 점검판·VM 상태·MCP 연결 안내를 보인다.
//!
//! ★ 이 앱은 **둘째 허브가 아니다.** 재는 것과 시키는 것은 전부 `xware-mcp call <도구>` 로 간다 —
//!   에이전트가 쓰는 바로 그 실행 파일, 그 코드다. 그래서 앱과 에이전트가 서로 다른 답을 내지 않는다.
//!   화면(ui/)은 프레임워크 없는 HTML 과 약간의 자바스크립트다. node 는 쓰지 않는다.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::Manager;
use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};
use xware_host::{creds, fusion, mks, update};

//#region xware-mcp 찾기와 부르기
fn mcp_path() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    [dir.join("xware-mcp"), dir.join("../release/xware-mcp"), dir.join("../../release/xware-mcp")].into_iter().find(|p| p.exists()).and_then(|p| p.canonicalize().ok())
}

/// 번들에 든(또는 개발 빌드의) 게스트 에이전트들 — 화면의 「구성 요소」에 보인다
fn agent_exes() -> Vec<String> {
    let Some(dir) = mcp_path().and_then(|p| p.parent().map(|d| d.to_path_buf())) else { return Vec::new() };
    [("Windows ARM64", "../Resources/agents/xware-agent-arm64.exe"), ("Windows x64", "../Resources/agents/xware-agent-x64.exe"), ("Windows ARM64", "../aarch64-pc-windows-gnullvm/release/xware-agent.exe"), ("Windows x64", "../x86_64-pc-windows-gnu/release/xware-agent.exe")]
        .into_iter()
        .chain([("Linux ARM64", "../Resources/agents/xware-agent-linux-arm64"), ("Linux ARM64", "../aarch64-unknown-linux-musl/release/xware-agent")])
        .filter(|(_, rel)| dir.join(rel).exists())
        .map(|(arch, _)| arch.to_string())
        .fold(Vec::new(), |mut acc, a| {
            if !acc.contains(&a) {
                acc.push(a);
            }
            acc
        })
}

/// 도구 하나를 부른다. 실패도 값으로 돌려준다({error, message}) — 화면이 까닭을 그대로 보인다
fn call_tool(tool: &str, args: &Value, image: Option<&std::path::Path>) -> Value {
    let Some(mcp) = mcp_path() else {
        return json!({ "error": "mcp_binary_missing", "message": "xware-mcp was not found next to this app. Build it with: cargo build --release -p xware-mcp" });
    };
    let mut cmd = Command::new(mcp);
    cmd.arg("call").arg(tool).arg(args.to_string()).env("XWARE_SESSION", "xware-app");
    if let Some(p) = image {
        cmd.arg("--image").arg(p);
    }
    match cmd.output() {
        Ok(out) => serde_json::from_slice(&out.stdout).unwrap_or_else(|_| json!({ "error": "bad_output", "message": String::from_utf8_lossy(&out.stderr).trim().to_string() })),
        Err(e) => json!({ "error": "spawn_failed", "message": e.to_string() }),
    }
}
//#endregion

//#region 점검 — 줄마다 **잰 것**이다. 짐작으로 초록을 켜지 않는다
fn firewall_state() -> Value {
    match Command::new("/usr/libexec/ApplicationFirewall/socketfilterfw").arg("--getglobalstate").output() {
        Ok(o) => {
            let text = String::from_utf8_lossy(&o.stdout).to_lowercase();
            if text.contains("disabled") {
                json!("off")
            } else if text.contains("enabled") {
                json!("on")
            } else {
                Value::Null
            }
        }
        Err(_) => Value::Null,
    }
}

/// Claude Code 에 **이 앱의 서버가** 등록되어 있는가. 다른 자리의 xware-mcp 가 등록된 것은 「등록됨」이 아니다
/// (앱을 옮기거나 개발 빌드를 등록해 둔 경우 — 그 등록은 이 앱을 따라오지 않는다)
fn mcp_registered() -> Value {
    let home = std::env::var("HOME").unwrap_or_default();
    let mine = mcp_path().map(|p| p.display().to_string());
    let registered = std::fs::read_to_string(format!("{home}/.claude.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v["mcpServers"]["xware"]["command"].as_str().map(|s| s.to_string()));
    json!({ "claude": match (&registered, &mine) { (Some(r), Some(m)) if r == m => "this", (Some(_), _) => "other", _ => "none" }, "claudePath": registered })
}

/// 실행 중인 MCP 서버 가운데 **지금 이 앱의 xware-mcp 파일보다 먼저 시작된 것**의 수.
/// 앱이 업데이트되면 파일은 바뀌지만, AI 클라이언트가 이미 띄워 둔 MCP 서버 프로세스는 이전 버전 그대로 돈다 — 다시 연결해야 새 것이 된다.
/// `hub`·`call`·`doctor` 로 뜬 것은 세지 않는다(허브는 스스로 바뀌고, 나머지는 곧 끝난다). 알 수 없으면 None
fn stale_mcp_servers(mcp: &std::path::Path) -> Option<u64> {
    stale_mcp_pids(mcp).map(|p| p.len() as u64)
}

/// 이전 버전으로 돌고 있는 MCP 서버를 끝낸다(사용자가 버튼을 눌렀을 때만). AI 클라이언트는 다음 연결 때 새 서버를 띄운다
#[tauri::command(async)]
fn stop_stale_mcp() -> Value {
    let Some(mcp) = mcp_path() else { return json!({ "error": "mcp_binary_missing", "message": "xware-mcp was not found." }) };
    let pids = stale_mcp_pids(&mcp).unwrap_or_default();
    let mut stopped = 0;
    for pid in &pids {
        if Command::new("/bin/kill").arg(pid.to_string()).status().map(|s| s.success()).unwrap_or(false) {
            stopped += 1;
        }
    }
    json!({ "found": pids.len(), "stopped": stopped })
}

fn stale_mcp_pids(mcp: &std::path::Path) -> Option<Vec<u32>> {
    // 「이 Mac 에 놓인 때」를 쓴다(ctime). 실측(2026-11-28): 업데이트로 설치된 파일의 수정 시각은 **빌드한 때**라서,
    //   빌드 뒤·설치 전에 뜬 이전 서버를 놓친다. ctime 은 설치한 때다
    use std::os::unix::fs::MetadataExt;
    let placed = std::fs::metadata(mcp).ok()?.ctime();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    let age = (now - placed).max(0) as u64;
    let out = Command::new("/bin/ps").args(["-axo", "pid=,etime=,command="]).output().ok()?;
    let name = mcp.file_name()?.to_string_lossy().to_string();
    let mut stale = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let line = line.trim();
        let Some((pid, rest)) = line.split_once(' ') else { continue };
        let Some((etime, command)) = rest.trim().split_once(' ') else { continue };
        let command = command.trim();
        // 인자 없이 뜬 것만이 MCP 서버다(표준 입출력으로 말한다)
        if !command.ends_with(&name) {
            continue;
        }
        // etime: [[dd-]hh:]mm:ss
        let (days, rest) = etime.split_once('-').map(|(d, r)| (d.parse::<u64>().unwrap_or(0), r)).unwrap_or((0, etime));
        let secs = rest.split(':').fold(0u64, |acc, p| acc * 60 + p.parse::<u64>().unwrap_or(0)) + days * 86400;
        if secs > age {
            if let Ok(pid) = pid.parse::<u32>() {
                stale.push(pid);
            }
        }
    }
    Some(stale)
}

#[tauri::command(async)]
fn preflight() -> Value {
    let mcp = mcp_path();
    let status = call_tool("host_status", &json!({}), None);
    json!({
        "mcpPath": mcp.as_ref().map(|p| p.display().to_string()),
        "agents": agent_exes(),
        "vmcli": std::path::Path::new(mks::VMCLI).exists(),
        "vmrun": std::path::Path::new(fusion::VMRUN).exists(),
        "firewall": firewall_state(),
        "registeredIn": mcp_registered(),
        "fusionConfirmOnClose": fusion::confirm_on_close(),
        "staleMcpServers": mcp.as_ref().and_then(|p| stale_mcp_servers(p)),
        "claudeCli": claude_cli().is_some(),
        "version": env!("CARGO_PKG_VERSION"),
        "status": status,
    })
}

/// VM 하나의 자세한 사정: 전원·스냅샷, 게스트 에이전트가 붙어 있으면 바탕화면의 사정과 손을 쥔 세션
#[tauri::command(async)]
fn vm_detail(vm: String) -> Value {
    let a = json!({ "vm": vm });
    let state = call_tool("vm_state", &a, None);
    let running = state.get("power").and_then(|p| p.as_str()) == Some("running");
    let (desktop, sessions) = if running { (call_tool("desktop_info", &a, None), call_tool("sessions", &a, None)) } else { (Value::Null, Value::Null) };
    json!({ "state": state, "desktop": desktop, "sessions": sessions })
}

/// 화면 한 장(JPEG, base64). 게스트 에이전트가 못 보면 바깥에서 찍은 것이 온다
#[tauri::command(async)]
fn screen(vm: String) -> Value {
    let path = std::env::temp_dir().join(format!("xware-app-{}.jpg", std::process::id()));
    let mut r = call_tool("screenshot", &json!({ "vm": vm, "maxWidth": 900 }), Some(&path));
    // 게스트 에이전트가 아직 없으면(첫 설치 전) 바깥에서 찍는다 — 로그인 화면인지 바탕 화면인지 사람이 볼 수 있어야 한다
    if r.get("error").is_some() {
        r = call_tool("vm_screenshot", &json!({ "vm": vm }), Some(&path));
        if r.get("error").is_none() {
            r["source"] = "host".into();
        }
    }
    if r.get("error").is_none() {
        if let Ok(bytes) = std::fs::read(&path) {
            // 호스트 캡처는 PNG 로 온다 — 형식을 내용으로 판별해 알린다
            r["mime"] = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png" } else { "image/jpeg" }.into();
            r["data"] = b64(&bytes).into();
        }
    }
    let _ = std::fs::remove_file(&path);
    r
}

/// 전체 점검. `fix` 면 자동으로 고칠 수 있는 것을 고친다 — MCP 도구 doctor 그대로다
#[tauri::command(async)]
fn doctor(fix: bool, desktop_showing: Option<bool>, vm: Option<String>) -> Value {
    // desktop_showing: 사람이 화면에서 Windows 바탕 화면을 보고 「키보드로 설치」를 눌렀을 때만 true
    // vm: 라이브러리에 VM 이 여럿일 때 화면에서 고른 것. 없으면 서버가 하나뿐인 VM 을 고른다
    let mut a = json!({ "fix": fix, "desktopShowing": desktop_showing.unwrap_or(false) });
    if let Some(vm) = vm {
        a["vm"] = vm.into();
    }
    call_tool("doctor", &a, None)
}

fn claude_cli() -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    [format!("{home}/.claude/local/claude"), format!("{home}/.local/bin/claude"), "/opt/homebrew/bin/claude".into(), "/usr/local/bin/claude".into()].into_iter().map(PathBuf::from).find(|p| p.exists())
}

/// Claude Code 에 이 MCP 서버를 등록한다(사용자가 버튼을 눌렀을 때만)
#[tauri::command(async)]
fn register_claude() -> Value {
    if mcp_path().map(|p| p.to_string_lossy().contains("/AppTranslocation/")).unwrap_or(false) {
        return json!({ "error": "translocated", "message": "X Ware.app 을 응용 프로그램 폴더로 옮긴 뒤 그곳에서 열어 다시 등록하세요. 지금은 macOS 가 임시 위치에서 실행하고 있어 등록한 경로가 곧 사라집니다." });
    }
    let (Some(cli), Some(mcp)) = (claude_cli(), mcp_path()) else {
        return json!({ "error": "not_found", "message": "Claude Code CLI 또는 xware-mcp 를 찾을 수 없습니다. 아래 명령을 터미널에서 직접 실행하세요." });
    };
    // 이미 등록되어 있으면 add 가 거절하므로(경로가 바뀐 「다시 등록」) 먼저 지운다 — 없어서 실패하는 것은 괜찮다
    let _ = Command::new(&cli).args(["mcp", "remove", "--scope", "user", "xware"]).output();
    match Command::new(&cli).args(["mcp", "add", "--scope", "user", "xware", "--"]).arg(&mcp).output() {
        Ok(o) if o.status.success() => json!({ "registered": true }),
        Ok(o) => json!({ "error": "claude_failed", "message": format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)).trim().to_string() }),
        Err(e) => json!({ "error": "spawn_failed", "message": e.to_string() }),
    }
}

/// 새 버전이 있는지 확인한다(서명된 피드를 읽는다)
#[tauri::command(async)]
fn update_check() -> Value {
    update::check(env!("CARGO_PKG_VERSION"))
}

/// 새 버전을 내려받아 검증하고, 앱을 끝낸 뒤 번들을 바꿔 다시 연다
#[tauri::command(async)]
fn update_install(app: tauri::AppHandle) -> Value {
    match update::install(env!("CARGO_PKG_VERSION")) {
        Ok(v) => {
            // 도우미가 이 프로세스의 종료를 기다린다 — 답을 돌려보낸 뒤 끝낸다
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(600));
                app.exit(0);
            });
            v
        }
        Err(e) => json!({ "error": e.code, "message": e.message }),
    }
}

/// 점검판의 「고치기」 단추들. 여기 적힌 것만 부를 수 있다
#[tauri::command(async)]
fn act(action: String, vm: String) -> Value {
    let a = json!({ "vm": vm });
    match action.as_str() {
        "start" => call_tool("vm_start", &a, None),
        "start_headless" => call_tool("vm_start", &json!({ "vm": vm, "gui": false }), None),
        // 창 표시: 꺼져 있으면 창과 함께 켜고, 창이 있으면 앞으로, 창 없이 돌면 (사용자가 버튼을 두 번 눌러 확인했으므로) 껐다 켠다
        "show_window" => call_tool("vm_show_window", &json!({ "vm": vm, "restart": true }), None),
        // 창이 있으면 앞으로 가져오기만 한다. 창 없이 도는 VM 이면 다시 시작하지 않고 그 사실을 알린다
        "window_front" => call_tool("vm_show_window", &json!({ "vm": vm }), None),
        "stop" => call_tool("vm_stop", &a, None),
        "suspend" => call_tool("vm_suspend", &a, None),
        "install" => call_tool("agent_install", &json!({ "vm": vm, "autostart": true }), None),
        // 사람이 화면에서 바탕 화면을 확인하고 누른 것이다(리눅스 게스트: 터미널에 명령을 친다)
        "install_confirmed" => call_tool("agent_install", &json!({ "vm": vm, "autostart": true, "desktopShowing": true }), None),
        // 사람이 화면을 보고 누른 것이다 — 로그인 화면이라는 확인으로 넘긴다(열린 바탕화면이 보이면 도구가 그래도 거절한다)
        "login" => call_tool("vm_login", &json!({ "vm": vm, "atSignInScreen": true }), None),
        "release" => call_tool("release", &a, None),
        "snapshot" => {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            call_tool("snapshot_create", &json!({ "vm": vm, "name": format!("xware-{secs}") }), None)
        }
        other => json!({ "error": "unknown_action", "message": other }),
    }
}

#[tauri::command(async)]
fn save_credentials(vm: Option<String>, user: String, pass: String, pin: String, encryption: String) -> Value {
    // vm: 설정 화면에서 선택된 VM. 자격 증명은 그 VM 의 것으로 저장한다(VM 이 없을 때만 공통 계정)
    let mut saved = Vec::new();
    for (account, value) in [("guest-user", &user), ("guest-pass", &pass), ("guest-pin", &pin), ("encryption-pass", &encryption)] {
        if value.is_empty() {
            continue;
        }
        if let Err(e) = creds::save(vm.as_deref(), account, value) {
            return json!({ "error": "keychain_failed", "message": e });
        }
        saved.push(account);
    }
    // 다시 저장했으면 「거절당했다」 기록을 지워 한 번 더 시도하게 한다
    if saved.iter().any(|a| matches!(*a, "guest-user" | "guest-pass" | "guest-pin")) {
        xware_host::fusion::clear_rejections();
    }
    let c = creds::read(vm.as_deref());
    json!({ "saved": saved, "guest": c.guest_source, "pin": c.pin_source, "encryption": c.encryption_source })
}

//#region 원격 제어 화면 — 앱 안에서 VM 을 직접 보고 조작한다
// 도구를 프로세스로 부르면(call_tool) 한 번에 수십 ms 가 든다. 화면과 입력은 허브에 줄을 하나씩 잡아 두고 바로 보낸다.
// 화면용과 입력용을 나눈다 — 화면을 받는 동안에도 입력이 기다리지 않게.
static VIEW_HUB: std::sync::Mutex<Option<xware_host::agent::Hub>> = std::sync::Mutex::new(None);
static INPUT_HUB: std::sync::Mutex<Option<xware_host::agent::Hub>> = std::sync::Mutex::new(None);
const VIEW_SESSION: &str = "xware-app";

fn hub_call(slot: &std::sync::Mutex<Option<xware_host::agent::Hub>>, vm: &str, op: &str, args: Value) -> Value {
    let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_none() {
        match xware_host::agent::Hub::connect() {
            Ok(h) => *guard = Some(h),
            Err(e) => return json!({ "error": e.code, "message": e.message }),
        }
    }
    match guard.as_mut().unwrap().call(vm, VIEW_SESSION, op, args) {
        Ok(v) => v,
        Err(e) => {
            // 줄이 죽었으면 버린다 — 다음 호출이 새로 건다. 입력은 되풀이하지 않는다(들어갔는지 모르는 입력을 다시 보내지 않는다)
            if e.code == "hub_connection_lost" {
                *guard = None;
            }
            json!({ "error": e.code, "message": e.message })
        }
    }
}

/// 설정 화면: VM 시작 방식
#[tauri::command]
fn get_settings() -> Value {
    json!({ "startWithWindow": xware_host::store::start_with_window() })
}

#[tauri::command]
fn set_start_with_window(on: bool) -> Value {
    match xware_host::store::set_start_with_window(on) {
        Ok(()) => json!({ "startWithWindow": on }),
        Err(e) => json!({ "error": "store_failed", "message": e.to_string() }),
    }
}

/// 시험 이음새의 기록: XWARE_TEST_SCRIPT 옆의 `<경로>.log` 에 한 줄 적는다. 환경 변수가 없으면 아무 일도 하지 않는다
#[tauri::command]
fn test_log(text: String) {
    use std::io::Write;
    if let Ok(path) = std::env::var("XWARE_TEST_SCRIPT") {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(format!("{path}.log")) {
            let _ = writeln!(f, "{text}");
        }
    }
}

/// 화면 한 장. 게스트 에이전트가 붙어 있으면 그쪽에서(빠르다), 없거나 못 보면 호스트에서 찍는다(느리다, 보기·키보드만)
#[tauri::command(async)]
fn viewer_frame(vm: String, max_width: u32, quality: u8) -> Value {
    let r = hub_call(&VIEW_HUB, &vm, "screenshot", json!({ "maxWidth": max_width.clamp(320, 3840), "quality": quality.clamp(30, 95) }));
    if r.get("error").is_none() {
        return json!({ "source": "agent", "agent": true, "mime": "image/jpeg", "data": r["data"], "region": r["region"], "image": r["image"] });
    }
    let agent_error = r["error"].clone();
    let path = std::env::temp_dir().join(format!("xware-view-{}.png", std::process::id()));
    let h = call_tool("vm_screenshot", &json!({ "vm": vm }), Some(&path));
    if h.get("error").is_some() {
        return json!({ "error": agent_error, "message": r["message"], "hostError": h["error"] });
    }
    let bytes = std::fs::read(&path).unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    // capture_failed: 에이전트는 붙어 있으나 화면을 못 본다(리눅스 Wayland, Windows 의 보안 바탕화면) — 리눅스라면 마우스·키보드는 에이전트로 간다
    let agent_hands = agent_error == "capture_failed" && fusion::is_linux_guest(&vm);
    json!({ "source": "host", "agent": agent_hands, "agentError": agent_error, "mime": if bytes.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png" } else { "image/jpeg" }, "data": b64(&bytes), "image": h["image"], "region": { "x": 0, "y": 0, "w": h["screen"]["w"], "h": h["screen"]["h"] } })
}

/// 입력 하나. 여기 적힌 것만 보낼 수 있다. 화면이 가라앉기를 기다리지 않는다(settleMs 0) — 사람이 화면을 보고 있다
#[tauri::command(async)]
fn viewer_input(vm: String, op: String, mut args: Value) -> Value {
    match op.as_str() {
        "move" => hub_call(&INPUT_HUB, &vm, "move", args),
        "click" | "scroll" | "drag" | "type" | "key" => {
            args["settleMs"] = 0.into();
            hub_call(&INPUT_HUB, &vm, &op, args)
        }
        // 게스트 에이전트가 볼 수 없는 화면(로그인·잠금·UAC)에서는 호스트 키보드로 보낸다. 마우스는 없다
        "host_type" => call_tool("vm_type", &json!({ "vm": vm, "text": args["text"] }), None),
        "host_key" => call_tool("vm_key", &json!({ "vm": vm, "keys": [args["combo"]] }), None),
        // Mac 에서 복사한 글을 게스트에 붙여 넣는다: 게스트 클립보드에 넣고 Ctrl+V. (게스트의 이전 클립보드는 되돌리지 않는다 — 사람이 「복사해서 붙여넣기」를 한 것이므로 클립보드에 그 글이 남는 것이 맞다)
        "paste" => {
            let r = hub_call(&INPUT_HUB, &vm, "clipboard_set", json!({ "text": args["text"] }));
            if r.get("error").is_some() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
            hub_call(&INPUT_HUB, &vm, "key", json!({ "key": "v", "modifiers": ["ctrl"], "settleMs": 0 }))
        }
        // 게스트에서 복사한 글을 Mac 으로 가져온다: Ctrl+C 를 보내고 게스트 클립보드를 읽는다
        "copy" => {
            let r = hub_call(&INPUT_HUB, &vm, "key", json!({ "key": "c", "modifiers": ["ctrl"], "settleMs": 0 }));
            if r.get("error").is_some() {
                return r;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            hub_call(&INPUT_HUB, &vm, "clipboard_get", json!({}))
        }
        "copy_read" => hub_call(&INPUT_HUB, &vm, "clipboard_get", json!({})),
        "release" => hub_call(&INPUT_HUB, &vm, "release", json!({})),
        other => json!({ "error": "unknown_op", "message": other }),
    }
}
//#endregion

fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}
//#endregion

fn main() {
    // `xware-app --check` — 창 없이 점검만 찍는다(시험과 문제 해결용)
    if std::env::args().nth(1).as_deref() == Some("--check") {
        println!("{}", preflight());
        return;
    }
    // `xware-app --update-check` · `--update-install` — 창 없이 업데이트를 확인·설치한다(시험과 스크립트용)
    match std::env::args().nth(1).as_deref() {
        Some("--update-check") => {
            println!("{}", update::check(env!("CARGO_PKG_VERSION")));
            return;
        }
        Some("--update-install") => {
            match update::install(env!("CARGO_PKG_VERSION")) {
                Ok(v) => println!("{v}"),
                Err(e) => {
                    println!("{}", json!({ "error": e.code, "message": e.message }));
                    std::process::exit(1);
                }
            }
            return;
        }
        _ => {}
    }
    // 지난 업데이트가 남긴 옛 번들을 치운다(새 앱이 뜬 뒤에야 지운다 — 뜨지 못했으면 옛 것이 남아 있다)
    update::cleanup_backup();
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![get_settings, set_start_with_window, stop_stale_mcp, test_log, viewer_frame, viewer_input, update_check, update_install, preflight, doctor, register_claude, vm_detail, screen, act, save_credentials, tray_status])
        .setup(|app| {
            tray_setup(app.handle())?;
            //#region 시험 이음새: XWARE_TEST_SCRIPT 가 가리키는 JS 를 창이 뜬 뒤 실행한다(마우스 없이 화면 동작을 재려는 것). 결과는 test_log 로 적는다
            if let Ok(path) = std::env::var("XWARE_TEST_SCRIPT") {
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(6));
                    if let (Some(w), Ok(js)) = (handle.get_webview_window("main"), std::fs::read_to_string(&path)) {
                        let _ = w.eval(js);
                    }
                });
            }
            //#endregion
            Ok(())
        })
        // 닫기 버튼은 창만 숨긴다 — 앱은 메뉴 막대에서 계속 실행된다
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                // 창을 닫아 둔 동안에는 화면을 가져오지 않는다(원격 제어·라이브 화면의 반복 요청을 멈춘다)
                if let Some(w) = window.app_handle().get_webview_window("main") {
                    let _ = w.eval("window.xwareHidden = true;");
                }
                #[cfg(target_os = "macos")]
                let _ = window.app_handle().set_activation_policy(tauri::ActivationPolicy::Accessory);
            }
        })
        .build(tauri::generate_context!())
        .expect("the X Ware window could not be opened")
        .run(|app, event| {
            // Dock 아이콘을 누르거나 앱을 다시 열면 창을 되살린다
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                show_window(app, None);
            }
            let _ = (app, event);
        });
}

//#region 메뉴 막대 아이콘 — 창을 닫아도 남고, 메뉴에서 창 열기·페이지 이동·종료를 한다
struct TrayStatus(tauri::menu::MenuItem<tauri::Wry>);

/// 창을 다시 보이고, page 가 있으면 그 페이지로 간다
fn show_window(app: &tauri::AppHandle, page: Option<&str>) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.eval("window.xwareHidden = false;");
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
        if let Some(page) = page {
            let _ = w.eval(format!("go('{page}'); refresh();"));
        }
    }
}

fn tray_setup(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder};
    let status = MenuItemBuilder::with_id("status", "상태 확인 중…").enabled(false).build(app)?;
    let menu = MenuBuilder::new(app)
        .item(&status)
        .separator()
        .item(&MenuItemBuilder::with_id("open", "X Ware 열기").build(app)?)
        .item(&MenuItemBuilder::with_id("doctor", "진단…").build(app)?)
        .item(&MenuItemBuilder::with_id("vms", "가상 머신…").build(app)?)
        .item(&MenuItemBuilder::with_id("connect", "MCP 연결…").build(app)?)
        .item(&MenuItemBuilder::with_id("settings", "설정…").accelerator("Cmd+,").build(app)?)
        .separator()
        .item(&MenuItemBuilder::with_id("quit", "X Ware 종료").accelerator("Cmd+Q").build(app)?)
        .build()?;
    tauri::tray::TrayIconBuilder::with_id("main")
        .icon(tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .icon_as_template(true)
        .tooltip("X Ware")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => show_window(app, None),
            "quit" => app.exit(0),
            page @ ("doctor" | "vms" | "connect" | "settings") => show_window(app, Some(page)),
            _ => {}
        })
        .build(app)?;
    app.manage(TrayStatus(status));
    Ok(())
}

/// 화면이 점검을 마칠 때마다 메뉴 첫 줄의 상태 문구를 바꾼다
#[tauri::command]
fn tray_status(state: tauri::State<TrayStatus>, text: String) {
    let _ = state.0.set_text(text);
}
//#endregion

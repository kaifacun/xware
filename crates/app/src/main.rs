//! X Ware 상태 앱. 창 하나에 준비 점검판·VM 상태·MCP 연결 안내를 보인다.
//!
//! ★ 이 앱은 **둘째 허브가 아니다.** 재는 것과 시키는 것은 전부 `xware-mcp call <도구>` 로 간다 —
//!   에이전트가 쓰는 바로 그 실행 파일, 그 코드다. 그래서 앱과 에이전트가 서로 다른 답을 내지 않는다.
//!   화면(ui/)은 프레임워크 없는 HTML 과 약간의 자바스크립트다. node 는 쓰지 않는다.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::Command;

use serde_json::{json, Value};
use xware_host::{creds, fusion, mks};

//#region xware-mcp 찾기와 부르기
fn mcp_path() -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    [dir.join("xware-mcp"), dir.join("../release/xware-mcp"), dir.join("../../release/xware-mcp")].into_iter().find(|p| p.exists()).and_then(|p| p.canonicalize().ok())
}

fn agent_exe() -> Option<PathBuf> {
    let dir = mcp_path()?.parent()?.to_path_buf();
    [dir.join("xware-agent.exe"), dir.join("../x86_64-pc-windows-gnu/release/xware-agent.exe")].into_iter().find(|p| p.exists()).and_then(|p| p.canonicalize().ok())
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

/// Claude Code 에 등록되어 있는가: 설정 파일에 우리 서버 실행 파일이 적혀 있는지 본다
fn mcp_registered() -> Value {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut found = Vec::new();
    for file in [format!("{home}/.claude.json"), format!("{home}/.claude/settings.json"), format!("{home}/.codex/config.toml")] {
        if std::fs::read_to_string(&file).map(|t| t.contains("xware-mcp")).unwrap_or(false) {
            found.push(file);
        }
    }
    json!(found)
}

#[tauri::command(async)]
fn preflight() -> Value {
    let mcp = mcp_path();
    let status = call_tool("host_status", &json!({}), None);
    json!({
        "mcpPath": mcp.as_ref().map(|p| p.display().to_string()),
        "agentExe": agent_exe().map(|p| p.display().to_string()),
        "vmcli": std::path::Path::new(mks::VMCLI).exists(),
        "vmrun": std::path::Path::new(fusion::VMRUN).exists(),
        "firewall": firewall_state(),
        "registeredIn": mcp_registered(),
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
    if r.get("error").is_none() {
        if let Ok(bytes) = std::fs::read(&path) {
            r["data"] = b64(&bytes).into();
        }
    }
    let _ = std::fs::remove_file(&path);
    r
}

/// 전체 점검. `fix` 면 자동으로 고칠 수 있는 것을 고친다 — MCP 도구 doctor 그대로다
#[tauri::command(async)]
fn doctor(fix: bool) -> Value {
    call_tool("doctor", &json!({ "fix": fix }), None)
}

fn claude_cli() -> Option<PathBuf> {
    let home = std::env::var("HOME").unwrap_or_default();
    [format!("{home}/.claude/local/claude"), format!("{home}/.local/bin/claude"), "/opt/homebrew/bin/claude".into(), "/usr/local/bin/claude".into()].into_iter().map(PathBuf::from).find(|p| p.exists())
}

/// Claude Code 에 이 MCP 서버를 등록한다(사용자가 버튼을 눌렀을 때만)
#[tauri::command(async)]
fn register_claude() -> Value {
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

/// 점검판의 「고치기」 단추들. 여기 적힌 것만 부를 수 있다
#[tauri::command(async)]
fn act(action: String, vm: String) -> Value {
    let a = json!({ "vm": vm });
    match action.as_str() {
        "start" => call_tool("vm_start", &a, None),
        "suspend" => call_tool("vm_suspend", &a, None),
        "install" => call_tool("agent_install", &json!({ "vm": vm, "autostart": true }), None),
        "login" => call_tool("vm_login", &a, None),
        "release" => call_tool("release", &a, None),
        "snapshot" => {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            call_tool("snapshot_create", &json!({ "vm": vm, "name": format!("xware-{secs}") }), None)
        }
        other => json!({ "error": "unknown_action", "message": other }),
    }
}

#[tauri::command(async)]
fn save_credentials(user: String, pass: String, encryption: String) -> Value {
    let mut saved = Vec::new();
    for (account, value) in [("guest-user", &user), ("guest-pass", &pass), ("encryption-pass", &encryption)] {
        if value.is_empty() {
            continue;
        }
        if let Err(e) = creds::save(account, value) {
            return json!({ "error": "keychain_failed", "message": e });
        }
        saved.push(account);
    }
    let c = creds::read();
    json!({ "saved": saved, "guest": c.guest_source, "encryption": c.encryption_source })
}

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
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![preflight, doctor, register_claude, vm_detail, screen, act, save_credentials])
        .run(tauri::generate_context!())
        .expect("the X Ware window could not be opened");
}

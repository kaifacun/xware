//! stdio MCP 통로를 끝에서 끝까지 잰다 — 진짜 실행 파일을 띄워 JSON-RPC 를 주고받는다.
//! VM 도 허브도 건드리지 않는 것만 부른다(initialize · tools/list · 없는 도구).
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use serde_json::{json, Value};

fn rpc(lines: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xware-mcp")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("spawn xware-mcp");
    let mut stdin = child.stdin.take().unwrap();
    for l in lines {
        writeln!(stdin, "{l}").unwrap();
    }
    drop(stdin);
    let out: Vec<Value> = BufReader::new(child.stdout.take().unwrap()).lines().map(|l| serde_json::from_str(&l.unwrap()).expect("each line is JSON")).collect();
    child.wait().unwrap();
    out
}

#[test]
fn initialize_lists_tools_and_answers_only_requests() {
    let out = rpc(&[
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "0" } } }),
        // 알림에는 답이 없어야 한다
        json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": "no_such_tool", "arguments": {} } }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "no/such/method" }),
    ]);
    assert_eq!(out.len(), 4, "four requests, four answers, none for the notification: {out:?}");
    assert_eq!(out[0]["result"]["serverInfo"]["name"], "xware");
    assert_eq!(out[0]["result"]["protocolVersion"], "2025-06-18");
    assert!(out[0]["result"]["instructions"].as_str().unwrap().len() > 200);

    let tools = out[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    // 사람이 마우스·키보드로 하는 일에는 도구가 빠짐없이 있어야 한다
    for must in ["screenshot", "scene", "click", "hover", "scroll", "drag", "type_text", "press_key", "wait_for", "window_set", "agent_install", "snapshot_revert"] {
        assert!(names.contains(&must), "missing tool {must}");
    }
    for t in tools {
        let name = t["name"].as_str().unwrap();
        assert!(t["description"].as_str().unwrap().len() > 40, "{name} has no real description");
        assert_eq!(t["inputSchema"]["type"], "object", "{name}");
        assert_eq!(t["inputSchema"]["additionalProperties"], false, "{name} must reject unknown arguments");
    }
    // ★ 좌표만으로 되어야 한다: 손짓 도구는 번호(target)를 **요구하지 않는다**
    for gesture in ["click", "hover", "scroll", "drag"] {
        let schema = &tools.iter().find(|t| t["name"] == gesture).unwrap()["inputSchema"];
        assert!(schema["properties"]["x"].is_object() && schema["properties"]["y"].is_object(), "{gesture} takes x and y");
        let required: Vec<&str> = schema["required"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(!required.contains(&"target") && !required.contains(&"scene"), "{gesture} must not require a scene");
    }

    assert_eq!(out[2]["error"]["code"], -32602);
    assert_eq!(out[3]["error"]["code"], -32601);
}

#[test]
fn a_broken_line_gets_a_parse_error_and_the_server_keeps_going() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xware-mcp")).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "this is not json").unwrap();
    writeln!(stdin, "{}", json!({ "jsonrpc": "2.0", "id": 9, "method": "ping" })).unwrap();
    drop(stdin);
    let out: Vec<Value> = BufReader::new(child.stdout.take().unwrap()).lines().map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
    child.wait().unwrap();
    assert_eq!(out[0]["error"]["code"], -32700);
    assert_eq!(out[1]["id"], 9);
}

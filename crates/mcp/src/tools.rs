//! 도구의 이름·설명·인자·처리기를 한 자리에 모은다. 도구가 늘면 `TOOLS` 한 칸과 `call` 한 갈래가 함께 간다.
//!
//! ★ 설명은 에이전트가 읽는 글이다. **못 하는 것과 재지 않은 것까지** 적는다 —
//!   길을 열어 두는 것만으로는 모자라고, 읽는 자리에 그 길이 적혀 있어야 쓰인다.
use std::time::Duration;

use serde_json::{json, Map, Value};
use xware_host::{agent, creds, fusion, store, Fail, Res};

use crate::{resolve, Server};

pub struct Output {
    pub result: Value,
    /// (mime, base64)
    pub image: Option<(String, String)>,
}
fn plain(result: Value) -> Res<Output> {
    Ok(Output { result, image: None })
}

pub const INSTRUCTIONS: &str = "X Ware drives a virtual machine that runs in VMware Fusion on this Mac, the way a person at its keyboard and mouse would. \
Two kinds of tool. Desktop tools (desktop_info, windows, screenshot, observe, focus, click, hover, scroll, drag, type_text, press_key) go to an agent program running inside the guest and are fast (tens to hundreds of milliseconds). \
Host tools (host_status, vm_state, vm_start, vm_stop, vm_suspend, vm_screenshot, snapshot_*) go through vmrun and take seconds; use them for power and snapshots, not for working the desktop. \
Every tool takes vm (a .vmx path or the display name from host_status); omit it when the Fusion library holds exactly one virtual machine. \
ONE COORDINATE SPACE: every x and y is in physical pixels of the guest screen, origin at the top-left of the primary monitor. A screenshot is usually scaled down, so multiply a position you read off the image by screenPxPerImagePx and add region.x / region.y; observe already gives rect and center in screen pixels, ready for click. \
Eyes first, then hands: screenshot shows what is there; observe lists named controls with their centers and is cheaper than an image when the app exposes them. observe is a shortcut, never a requirement: custom-drawn apps (games, some installers) expose little or nothing, and every gesture works from a coordinate alone. \
After a gesture, look again before the next one; the result tells you what was sent, not what the app did with it. \
The guest has one mouse and one keyboard. If another session is driving, a gesture fails with desktop_busy and names that session; looking is always allowed. Call release when you finish so others need not wait out the idle time. \
agent_install plants or updates that agent through vmrun; desktop tools fail with agent_not_installed or agent_not_connected until it has called in. Not available in this build: launching a program by path (open it the way a person would: press_key win, type its name, press enter), reading text by OCR, clipboard access, file transfer, screen recording, GPU capture, and anything on the Windows secure desktop. A UAC consent prompt and the lock screen are on that secure desktop: the agent can neither see nor click them, and what screenshot returns while one is up has not been measured. Only a Windows guest has an agent so far. \
Snapshots are the safety net: snapshot_create before installing or reconfiguring, snapshot_revert to go back. A revert discards everything in the guest since that snapshot, for everyone using that VM, and cannot be undone.";

//#region 인자 스키마 조각
fn vm_prop() -> Value {
    json!({ "type": "string", "description": "The .vmx path or the display name from host_status. Omit when the Fusion library holds exactly one virtual machine." })
}
fn schema(props: Value, required: &[&str]) -> Value {
    let mut p: Map<String, Value> = props.as_object().cloned().unwrap_or_default();
    p.insert("vm".into(), vm_prop());
    json!({ "type": "object", "properties": p, "required": required, "additionalProperties": false })
}
fn xy() -> Value {
    json!({ "x": { "type": "integer", "description": "Screen x in physical pixels." }, "y": { "type": "integer", "description": "Screen y in physical pixels." } })
}
fn merge(a: Value, b: Value) -> Value {
    let mut m = a.as_object().cloned().unwrap_or_default();
    m.extend(b.as_object().cloned().unwrap_or_default());
    Value::Object(m)
}
fn modifiers() -> Value {
    json!({ "modifiers": { "type": "array", "items": { "type": "string", "enum": ["ctrl", "shift", "alt", "win"] }, "description": "Keys held down for the duration and always released afterwards." } })
}
fn button() -> Value {
    json!({ "button": { "type": "string", "enum": ["left", "right", "middle"], "default": "left" } })
}
fn snapshot_name() -> Value {
    json!({ "name": { "type": "string", "minLength": 1, "maxLength": 120, "pattern": "^[^/]+$", "description": "No \"/\": vmrun reads it as a path in the snapshot tree." } })
}
//#endregion

struct Tool {
    name: &'static str,
    title: &'static str,
    description: &'static str,
    schema: fn() -> Value,
}

const TOOLS: &[Tool] = &[
    //#region 눈
    Tool { name: "desktop_info", title: "Desktop info", description: "Ask the agent in the guest about itself and the screen: OS, agent version and architecture, whether it runs elevated, the screen size in physical pixels, the virtual-screen origin, monitor count, DPI scale and awareness, where the cursor is and which window is in front. Call it first on a new VM: it confirms the agent is reachable and tells you the coordinate space. elevated false means gestures aimed at windows that run as administrator may be dropped by Windows without any error (not measured yet which ones).", schema: || schema(json!({}), &[]) },
    Tool { name: "windows", title: "List windows", description: "List the visible top-level windows front to back: window (a handle to pass to observe), title, class, process, rect in screen pixels, minimized and which one is in the foreground. process null means the agent could not read it (usually a process with higher privileges), not that there is none. There is no tool that brings a window to the front: click on it, as a person would.", schema: || schema(json!({}), &[]) },
    Tool {
        name: "screenshot",
        title: "Screenshot",
        description: "Capture the guest screen as a JPEG (measured: 40 to 330 ms for a 2152x1352 screen). Without region it captures the whole screen scaled down to maxWidth (default 1280). With region {x,y,w,h} in screen pixels it captures only that part at full resolution, which is how you read small text. The result carries region (what was really captured, after clipping to the screen), image (the size you are looking at) and screenPxPerImagePx: screen x = region.x + image x * screenPxPerImagePx, and the same for y. The mouse pointer is not drawn in the image; cursor says where it is. Fails with capture_failed when there is no desktop to capture, such as a locked session.",
        schema: || schema(json!({ "region": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer", "minimum": 1 }, "h": { "type": "integer", "minimum": 1 } }, "required": ["x", "y", "w", "h"], "additionalProperties": false }, "maxWidth": { "type": "integer", "minimum": 64, "maximum": 8192 }, "quality": { "type": "integer", "minimum": 20, "maximum": 95, "default": 72 } }), &[]),
    },
    Tool {
        name: "observe",
        title: "Observe a window",
        description: "List the controls a window exposes through UI Automation: role, name, rect and center in screen pixels (pass center straight to click), plus disabled, focused, password, offscreen and id when they apply. It reads the foreground window unless you pass window from the windows tool. query keeps only elements whose role or name contains every word you give. Text content is listed as role text; the value typed into a field is not returned. counts says how many nodes the window had and how many were skipped as offscreen or as unnamed containers; truncated true means more matched than maxElements (default 200). This is a snapshot of one instant, and it is only as good as the app: measured, a Chromium or Electron window returned 19 nodes on its first query and 36 three seconds later because it builds its tree only after someone asks, and a custom-drawn Godot game window exposed 7 nodes with nothing usable. When what you can see is missing here, observe once more, and if it is still missing work from a screenshot and coordinates. Not measured: Explorer, Settings, installers and windows running as administrator.",
        schema: || schema(json!({ "window": { "type": "integer", "description": "A window handle from the windows tool. Omit for the foreground window." }, "query": { "type": "string" }, "maxElements": { "type": "integer", "minimum": 1, "maximum": 2000, "default": 200 }, "offscreen": { "type": "boolean", "default": false, "description": "Also list elements scrolled out of view." } }), &[]),
    },
    Tool { name: "focus", title: "Where the keyboard goes", description: "Report the element that has keyboard focus now (role, name, rect, editable, password, framework) and the foreground window. Use it before typing when you are not sure the caret is in the field you mean. focused null means UI Automation could not say, which is common in custom-drawn apps and does not mean nothing has focus.", schema: || schema(json!({}), &[]) },
    //#endregion
    //#region 손
    Tool {
        name: "click",
        title: "Click",
        description: "Move the pointer to a screen point and click there, exactly as a mouse would: button left, right (context menu) or middle; count 2 for a double-click, 3 for a triple-click; modifiers to ctrl-click or shift-click. It needs nothing but the point. The result carries cursor, the position Windows reported just before the press: if it differs from the point you gave, the coordinate space is off (check desktop_info) and the click went there instead. sent below expected means Windows did not accept some of the events. foregroundChanged tells you whether the click brought another window to the front. What the app did with the click is not known to X Ware: look at the screen. Whatever is at that point gets the click, including Close, Delete and Send buttons, and nothing is retried automatically.",
        schema: || schema(merge(merge(xy(), button()), merge(json!({ "count": { "type": "integer", "minimum": 1, "maximum": 3, "default": 1 } }), modifiers())), &["x", "y"]),
    },
    Tool { name: "hover", title: "Hover", description: "Move the pointer to a screen point without pressing anything, for tooltips and menus that open on hover. The result carries the cursor position Windows reports afterwards.", schema: || schema(xy(), &["x", "y"]) },
    Tool {
        name: "scroll",
        title: "Scroll",
        description: "Put the pointer on a screen point and roll the wheel there, so whatever is under that point scrolls. dy is in wheel notches, positive scrolls down (toward later content), negative up; dx is the horizontal wheel, positive right. One notch is usually three lines. X Ware cannot tell what moved or how far, or whether the end was reached: take a screenshot or observe to see.",
        schema: || schema(merge(xy(), json!({ "dy": { "type": "integer", "minimum": -100, "maximum": 100, "default": 0 }, "dx": { "type": "integer", "minimum": -100, "maximum": 100, "default": 0 } })), &["x", "y"]),
    },
    Tool {
        name: "drag",
        title: "Drag",
        description: "Press at one screen point, move to another and release: move a window by its title bar, resize by an edge, drag a file onto a folder, pull a slider, select text or a range of icons. One call owns the whole gesture, press, moves and release, because a button left held down would wreck every later click on that desktop; there is deliberately no separate mouse-down or mouse-up tool. steps (default 12) is how many moves are sent along a straight line; it is not a speed you can rely on, so read elapsedMs for what happened. pressMs holds the press still before the first move, which is what a control that arms on a long press needs, and holdMs pauses before the release so that something measuring release velocity sees none; both are real pauses of at least that long. The path is straight and has no jitter. cleanup released means Windows reports the button is up again; unconfirmed means the release was sent but the button still reads as down, so the next click may misbehave: look at the screen. The drop point is not checked.",
        schema: || schema(merge(merge(xy(), button()), merge(json!({ "toX": { "type": "integer" }, "toY": { "type": "integer" }, "steps": { "type": "integer", "minimum": 1, "maximum": 200, "default": 12 }, "pressMs": { "type": "integer", "minimum": 0, "maximum": 10000 }, "holdMs": { "type": "integer", "minimum": 0, "maximum": 10000 } }), modifiers())), &["x", "y", "toX", "toY"]),
    },
    Tool {
        name: "type_text",
        title: "Type text",
        description: "Type text into whatever has keyboard focus, as Unicode characters, so Korean, English and symbols arrive as written regardless of the keyboard layout or the Korean/English IME state. It does not click first and does not clear the field: click the field, and press_key a with modifier ctrl then delete if you need to replace what is there. A newline is sent as the Enter key and a tab as the Tab key, so in a one-line field a newline submits the form. Check the result, because neither sent equal to expected nor a matching length is proof the text arrived: measured, at a 2 ms interval Notepad received every event, ended at the right length and still showed scrambled text. textFound is the real check: the agent reads the focused field afterwards and says whether it contains exactly what you typed (true or false; null when the field cannot be read, when the text has a newline or tab, or in a password field). The field's content itself is never returned. focusBefore says where the keys were about to go (editable false means probably not a text field); typedUnits, lengthBefore and lengthAfter are in UTF-16 units. When textFound is false or null, look at the screen. The default 8 ms delayMs typed a mixed Korean and English line correctly in Notepad; raise it if an app drops characters. Not measured: apps that require IME composition, and password fields.",
        schema: || schema(json!({ "text": { "type": "string", "maxLength": 20000 }, "delayMs": { "type": "integer", "minimum": 0, "maximum": 200, "default": 8 } }), &["text"]),
    },
    Tool {
        name: "press_key",
        title: "Press key",
        description: "Press a key or a shortcut on whatever has keyboard focus. key is a single letter, digit or unshifted symbol, or a name: enter, tab, escape, backspace, delete, insert, space, up, down, left, right, home, end, pageup, pagedown, f1 to f24, win, apps (the context-menu key), printscreen, capslock, hangul (the Korean/English toggle), hanja. modifiers are held around it and always released, even if something fails: ctrl+c is key c with modifiers [ctrl], alt+f4 is key f4 with [alt], the Start menu is key win. count repeats the key. Shortcuts act on the focused window, so alt+f4 closes whatever is in front and ctrl+a selects everything in whatever has focus: check focus when it matters. Not possible: ctrl+alt+delete, which Windows reserves for itself.",
        schema: || schema(merge(json!({ "key": { "type": "string" }, "count": { "type": "integer", "minimum": 1, "maximum": 200, "default": 1 } }), modifiers()), &["key"]),
    },
    //#endregion
    //#region 손의 임자
    Tool { name: "sessions", title: "Who is connected", description: "List the sessions connected to this guest's agent, which one you are, and which one is driving the mouse and keyboard right now (with how long it has been idle). A session takes the wheel by sending a gesture and loses it after 20 seconds without one.", schema: || schema(json!({}), &[]) },
    Tool { name: "release", title: "Let go of the mouse and keyboard", description: "Give up the mouse and keyboard so another session can use them at once instead of waiting 20 seconds. released false means you were not the one driving.", schema: || schema(json!({}), &[]) },
    //#endregion
    //#region 요원 심기
    Tool {
        name: "agent_install",
        title: "Install or update the guest agent",
        description: "Plant the X Ware agent in a running Windows guest and start it, or replace the one that is there with this build. It goes through vmrun, so it needs guest credentials, VMware Tools and somebody logged in to the desktop, and it takes about a minute. It writes four files to C:\\xware in the guest (the agent program, a token only this Mac and that guest share, the address of this Mac on the VM network, and a start script), stops an agent that is already running there, and starts the new one on the logged-in desktop. The agent then calls in to this Mac; the guest opens no port and needs no firewall change. The result lists each step with its time and says connected true once the agent has called in. autostart true also adds the agent to that Windows user's own startup programs (the per-user Run key, no administrator rights), so it comes back after a reboot once that user logs in; it is off by default and the result says what was set. Not done here: running the agent as administrator, automatic login, and anything about UAC. Without those the agent cannot work windows that run as administrator or answer a UAC prompt, and after a reboot nothing happens until someone logs in.",
        schema: || schema(json!({ "autostart": { "type": "boolean", "default": false } }), &[]),
    },
    //#endregion
    //#region 호스트
    Tool { name: "host_status", title: "Host status", description: "Report what is on this Mac: whether VMware Fusion is installed and its version, the vmrun version, every virtual machine in the Fusion library (path, name, vmKey, whether its file is present, whether it is running, whether an agent token exists for it), hub (the long-lived X Ware process on this Mac that guest agents call in to, with the agents connected to it right now, each naming its vm by vmKey) and where guest credentials come from (env, env_file, keychain or none; never the values). A value that could not be measured is null and comes with a field saying why; null does not mean no.", schema: || json!({ "type": "object", "properties": {}, "additionalProperties": false }) },
    Tool { name: "vm_state", title: "VM state", description: "Report one virtual machine: power (running, suspended or off; vmrun itself reports a suspended VM as not running, so X Ware reads the difference from the .vmx), whether it is encrypted, its snapshot names, network type and, when it runs, the VMware Tools state. guestIp true also asks for the guest IP address, which is slow (measured 17 s). Anything that could not be measured is null with a matching ...Unknown field.", schema: || schema(json!({ "guestIp": { "type": "boolean", "default": false } }), &[]) },
    Tool { name: "vm_start", title: "Start VM", description: "Power on or resume a virtual machine and wait for vmrun to return. alreadyRunning true means nothing was sent. Returning does not mean Windows has booted, that anyone is logged in or that the agent is up: desktop_info answers once it is. How long a boot or a resume takes has not been measured.", schema: || schema(json!({ "gui": { "type": "boolean", "default": true, "description": "true shows the VM window in Fusion; false runs it headless." } }), &[]) },
    Tool { name: "vm_stop", title: "Stop VM", description: "Shut a virtual machine down. mode is passed to vmrun as is: soft is its guest shutdown and hard is its power-off. X Ware has run neither yet, so how each treats unsaved work in the guest is not measured. Recorded before it is sent. Prefer vm_suspend when you only want it out of the way.", schema: || schema(json!({ "mode": { "type": "string", "enum": ["soft", "hard"], "default": "soft" } }), &[]) },
    Tool { name: "vm_suspend", title: "Suspend VM", description: "Suspend a virtual machine to disk; vm_start resumes it where it was. Measured once: 28 s for a 4 GB guest. X Ware has not sent this itself yet.", schema: || schema(json!({}), &[]) },
    Tool { name: "vm_screenshot", title: "Screenshot through vmrun (slow path)", description: "Capture the guest display through vmrun instead of the agent, as a JPEG no wider than maxWidth. Use it only when the agent cannot answer (not installed, not running, nobody logged in): it is slower (measured 7.5 s on the first call, about 0.9 s after) and needs guest credentials and VMware Tools. Coordinates work the same way: screen position = image position * screenPxPerImagePx. What it shows while the session is locked or a UAC prompt is up has not been measured.", schema: || schema(json!({ "maxWidth": { "type": "integer", "minimum": 320, "maximum": 4096, "default": 1280 } }), &[]) },
    Tool { name: "snapshot_list", title: "List snapshots", description: "List the snapshot names of a virtual machine, running or not. Fast (measured 0.2 s).", schema: || schema(json!({}), &[]) },
    Tool { name: "snapshot_create", title: "Create snapshot", description: "Take a snapshot of a virtual machine in its current state. If the name is already taken nothing is created and the result says created false with reason name_taken, so that a name always means one snapshot. X Ware has not created one yet, so how long it takes is not measured.", schema: || schema(snapshot_name(), &["name"]) },
    Tool { name: "snapshot_revert", title: "Revert to snapshot", description: "Put a virtual machine back to a snapshot. Everything that happened in the guest after it is gone, for every user of that VM, and this cannot be undone. Recorded before it is sent and never retried automatically. The result carries running, measured afterwards: call vm_start if it is false. If the call times out the outcome is unknown: read vm_state rather than reverting again. X Ware has not reverted yet, so its timing and what state it leaves the VM in are not measured.", schema: || schema(snapshot_name(), &["name"]) },
    Tool { name: "snapshot_delete", title: "Delete snapshot", description: "Delete a snapshot by name. The current state of the VM is kept; only the way back to that point is removed. Cannot be undone; recorded before it is sent.", schema: || schema(snapshot_name(), &["name"]) },
    //#endregion
];

pub fn list() -> Vec<Value> {
    TOOLS.iter().map(|t| json!({ "name": t.name, "title": t.title, "description": t.description, "inputSchema": (t.schema)() })).collect()
}
pub fn names() -> Vec<&'static str> {
    TOOLS.iter().map(|t| t.name).collect()
}
pub fn exists(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

//#region 처리기
/// 요원에게 넘길 인자: `vm` 은 맥 쪽 것이라 뺀다
fn without_vm(mut args: Value) -> Value {
    if let Some(m) = args.as_object_mut() {
        m.remove("vm");
    }
    args
}

fn measured<T: Into<Value>>(into: &mut Map<String, Value>, key: &str, r: Res<T>) {
    match r {
        Ok(v) => {
            into.insert(key.into(), v.into());
        }
        Err(e) => {
            into.insert(key.into(), Value::Null);
            into.insert(format!("{key}Unknown"), format!("{}: {}", e.code, e.message).into());
        }
    }
}

fn irreversible<T>(tool: &str, vmx: &str, detail: &str, f: impl FnOnce() -> Res<T>) -> Res<T> {
    store::journal(tool, vmx, detail, "sent");
    let r = f();
    store::journal(tool, vmx, detail, match &r { Ok(_) => "ok", Err(e) if e.code == "vmrun_timeout" => "unknown", Err(_) => "failed" });
    r
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Res<&'a str> {
    args.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()).ok_or_else(|| Fail::new("bad_args", format!("{key} is required.")))
}

fn sips_size(path: &str) -> Option<(u32, u32)> {
    let out = std::process::Command::new("/usr/bin/sips").args(["-g", "pixelWidth", "-g", "pixelHeight", path]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let grab = |k: &str| text.lines().find_map(|l| l.trim().strip_prefix(k).and_then(|v| v.trim().parse::<u32>().ok()));
    Some((grab("pixelWidth:")?, grab("pixelHeight:")?))
}

pub fn call(server: &mut Server, name: &str, args: Value) -> Res<Output> {
    const POWER: Duration = Duration::from_secs(180);
    const SNAPSHOT: Duration = Duration::from_secs(300);
    match name {
        //#region 요원으로 가는 것
        "desktop_info" | "windows" | "observe" | "focus" | "click" | "hover" | "scroll" | "drag" | "type_text" | "press_key" | "sessions" | "release" => {
            let vm = resolve(&args)?;
            let op = match name {
                "desktop_info" => "info",
                "hover" => "move",
                "type_text" => "type",
                "press_key" => "key",
                other => other,
            };
            plain(server.agent_call(&vm.vmx, op, without_vm(args))?)
        }
        "screenshot" => {
            let vm = resolve(&args)?;
            let mut result = server.agent_call(&vm.vmx, "screenshot", without_vm(args))?;
            let data = result.as_object_mut().and_then(|m| m.remove("data")).and_then(|d| d.as_str().map(|s| s.to_string())).ok_or_else(|| Fail::new("agent_protocol", "The agent returned a screenshot without image data."))?;
            Ok(Output { result, image: Some(("image/jpeg".into(), data)) })
        }
        //#endregion

        "agent_install" => install(server, &args),

        //#region vmrun 으로 가는 것
        "host_status" => {
            let c = creds::read();
            let running = fusion::running();
            let vms: Vec<Value> = fusion::inventory()
                .into_iter()
                .map(|v| {
                    json!({
                        "vmx": v.vmx, "displayName": v.display_name, "present": v.present,
                        "running": running.as_ref().ok().map(|r| r.contains(&v.vmx)),
                        "vmKey": store::vm_key(&v.vmx),
                        "agentTokenPresent": agent::token(&v.vmx).is_some(),
                    })
                })
                .collect();
            let mut out = Map::new();
            out.insert("fusion".into(), json!({ "installed": std::path::Path::new(fusion::FUSION_APP).exists(), "version": fusion::fusion_version(), "vmrunPath": fusion::VMRUN, "vmrunVersion": fusion::vmrun_version() }));
            out.insert("vms".into(), vms.into());
            if let Err(e) = &running {
                out.insert("runningUnknown".into(), format!("{}: {}", e.code, e.message).into());
            }
            out.insert("credentials".into(), json!({ "guest": c.guest_source, "encryption": c.encryption_source }));
            out.insert("session".into(), server.session.clone().into());
            // 허브가 지금 쥐고 있는 요원 연결들 — vm 은 위 vmKey 와 맞댄다
            match server.hub().and_then(|h| h.info()) {
                Ok(info) => out.insert("hub".into(), info),
                Err(e) => out.insert("hubUnknown".into(), format!("{}: {}", e.code, e.message).into()),
            };
            plain(Value::Object(out))
        }
        "vm_state" => {
            let vm = resolve(&args)?;
            let mut out = Map::new();
            out.insert("vm".into(), json!({ "vmx": vm.vmx, "displayName": vm.display_name }));
            let running = fusion::is_running(&vm.vmx);
            out.insert("power".into(), match &running { Ok(true) => "running".into(), Ok(false) if fusion::is_suspended(&vm.vmx) => "suspended".into(), Ok(false) => "off".into(), Err(_) => Value::Null });
            if let Err(e) = &running {
                out.insert("powerUnknown".into(), format!("{}: {}", e.code, e.message).into());
            }
            out.insert("encrypted".into(), fusion::is_encrypted(&vm.vmx).into());
            measured(&mut out, "snapshots", fusion::snapshots(&vm.vmx));
            out.insert("network".into(), fusion::vmx_value(&vm.vmx, "ethernet0.connectionType").into());
            out.insert("guestOS".into(), fusion::vmx_value(&vm.vmx, "guestOS").into());
            if matches!(running, Ok(true)) {
                measured(&mut out, "tools", fusion::vmrun(&["checkToolsState", &vm.vmx], false, Duration::from_secs(30)).map(|c| c.stdout.trim().to_string()));
                if args.get("guestIp").and_then(|v| v.as_bool()).unwrap_or(false) {
                    measured(&mut out, "guestIp", fusion::vmrun(&["getGuestIPAddress", &vm.vmx], false, Duration::from_secs(45)).map(|c| c.stdout.trim().to_string()));
                }
            }
            plain(Value::Object(out))
        }
        "vm_start" => {
            let vm = resolve(&args)?;
            if fusion::is_running(&vm.vmx)? {
                return plain(json!({ "started": false, "alreadyRunning": true }));
            }
            let gui = if args.get("gui").and_then(|v| v.as_bool()).unwrap_or(true) { "gui" } else { "nogui" };
            let c = fusion::vmrun(&["start", &vm.vmx, gui], false, POWER)?;
            plain(json!({ "started": true, "running": fusion::is_running(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "vm_stop" => {
            let vm = resolve(&args)?;
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("soft");
            if mode != "soft" && mode != "hard" {
                return Err(Fail::new("bad_args", "mode must be soft or hard."));
            }
            let c = irreversible("vm_stop", &vm.vmx, mode, || fusion::vmrun(&["stop", &vm.vmx, mode], false, POWER))?;
            plain(json!({ "mode": mode, "running": fusion::is_running(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "vm_suspend" => {
            let vm = resolve(&args)?;
            let c = fusion::vmrun(&["suspend", &vm.vmx], false, POWER)?;
            plain(json!({ "running": fusion::is_running(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "vm_screenshot" => {
            let vm = resolve(&args)?;
            let dir = std::env::temp_dir().join(format!("xware-shot-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let (png, jpg) = (dir.join("s.png").to_string_lossy().to_string(), dir.join("s.jpg").to_string_lossy().to_string());
            let outcome = (|| {
                let c = fusion::vmrun(&["captureScreen", &vm.vmx, &png], true, Duration::from_secs(45))?;
                let (sw, sh) = sips_size(&png).ok_or_else(|| Fail::new("vmrun_failed", "captureScreen wrote a file that could not be read as an image."))?;
                let width = args.get("maxWidth").and_then(|v| v.as_u64()).unwrap_or(1280).clamp(320, 4096) as u32;
                let width = width.min(sw);
                let conv = std::process::Command::new("/usr/bin/sips").args(["--resampleWidth", &width.to_string(), "-s", "format", "jpeg", "-s", "formatOptions", "75", &png, "--out", &jpg]).output();
                if !conv.map(|o| o.status.success()).unwrap_or(false) {
                    return Err(Fail::new("vmrun_failed", "The capture could not be converted to JPEG."));
                }
                let (iw, ih) = sips_size(&jpg).unwrap_or((width, 0));
                let bytes = std::fs::read(&jpg).map_err(|e| Fail::new("vmrun_failed", e.to_string()))?;
                Ok(Output {
                    result: json!({ "screen": { "w": sw, "h": sh, "space": "guest physical pixels" }, "image": { "w": iw, "h": ih }, "screenPxPerImagePx": sw as f64 / iw as f64, "elapsedMs": c.elapsed_ms }),
                    image: Some(("image/jpeg".into(), base64(&bytes))),
                })
            })();
            let _ = std::fs::remove_dir_all(&dir);
            outcome
        }
        "snapshot_list" => {
            let vm = resolve(&args)?;
            plain(json!({ "snapshots": fusion::snapshots(&vm.vmx)? }))
        }
        "snapshot_create" => {
            let vm = resolve(&args)?;
            let name = str_arg(&args, "name")?;
            let before = fusion::snapshots(&vm.vmx)?;
            if before.iter().any(|s| s == name) {
                return plain(json!({ "created": false, "reason": "name_taken", "snapshots": before }));
            }
            let c = fusion::vmrun(&["snapshot", &vm.vmx, name], false, SNAPSHOT)?;
            plain(json!({ "created": true, "name": name, "snapshots": fusion::snapshots(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "snapshot_revert" => {
            let vm = resolve(&args)?;
            let name = str_arg(&args, "name")?;
            let c = irreversible("snapshot_revert", &vm.vmx, name, || fusion::vmrun(&["revertToSnapshot", &vm.vmx, name], false, SNAPSHOT))?;
            plain(json!({ "reverted": true, "name": name, "running": fusion::is_running(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "snapshot_delete" => {
            let vm = resolve(&args)?;
            let name = str_arg(&args, "name")?;
            let c = irreversible("snapshot_delete", &vm.vmx, name, || fusion::vmrun(&["deleteSnapshot", &vm.vmx, name], false, SNAPSHOT))?;
            plain(json!({ "deleted": true, "name": name, "snapshots": fusion::snapshots(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        //#endregion
        other => Err(Fail::new("unknown_tool", format!("No tool named {other}."))),
    }
}

//#region 요원 심기 — vmrun 으로 파일 넷을 넣고 바탕화면에서 띄운다
/// 요원 실행 파일을 찾는다: `XWARE_AGENT_EXE` → 우리 실행 파일 옆 → 개발 빌드 자리
fn agent_exe() -> Res<std::path::PathBuf> {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("XWARE_AGENT_EXE") {
        candidates.push(p.into());
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        candidates.push(dir.join("xware-agent.exe"));
        candidates.push(dir.join("../x86_64-pc-windows-gnu/release/xware-agent.exe"));
    }
    candidates.iter().find(|p| p.exists()).cloned().ok_or_else(|| Fail::new("agent_binary_missing", format!("The agent program for Windows was not found. Looked at: {}. Build it with: cargo build --release --target x86_64-pc-windows-gnu -p xware-agent", candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "))))
}

fn install(server: &mut Server, args: &Value) -> Res<Output> {
    const GUEST_DIR: &str = "C:\\xware";
    let vm = resolve(args)?;
    let autostart = args.get("autostart").and_then(|v| v.as_bool()).unwrap_or(false);
    let exe = agent_exe()?;
    let steps: std::cell::RefCell<Vec<Value>> = std::cell::RefCell::new(Vec::new());
    let step = |name: &str, r: Res<fusion::Call>| -> Res<String> {
        match r {
            Ok(c) => {
                steps.borrow_mut().push(json!({ "step": name, "ms": c.elapsed_ms }));
                Ok(c.stdout)
            }
            // 어느 걸음에서 멎었는지를 까닭과 함께 싣는다
            Err(e) => Err(Fail::new(&e.code, format!("agent_install stopped at step {name:?}: {}", e.message))),
        }
    };

    // 게스트가 걸 주소: 그 게스트와 같은 망에 있는 맥의 주소 (`.1` 로 짐작하지 않는다)
    let ip = step("guest ip", fusion::vmrun(&["getGuestIPAddress", &vm.vmx], false, Duration::from_secs(60)))?.trim().to_string();
    let hub_address = xware_host::hub::host_address_for(&ip).ok_or_else(|| Fail::new("no_route_from_guest", format!("The guest is at {ip}, but this Mac has no address on a VM network that contains it, so the agent would have nowhere to call. Bridged networking is not supported yet: use NAT or host-only.")))?;

    // 토큰은 VM 마다 하나. 이미 있으면 그대로 쓴다(바꾸면 도는 요원이 그 자리에서 끊긴다)
    let token_path = agent::token_path(&vm.vmx);
    if agent::token(&vm.vmx).is_none() {
        store::write_private(&token_path, &format!("{}{}", xware_proto::auth::nonce(), xware_proto::auth::nonce())).map_err(|e| Fail::new("store_failed", e.to_string()))?;
    }
    let tmp = std::env::temp_dir().join(format!("xware-install-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| Fail::new("store_failed", e.to_string()))?;
    let config = tmp.join("agent.json");
    let start = tmp.join("start-agent.cmd");
    let write = |p: &std::path::Path, text: String| std::fs::write(p, text).map_err(|e| Fail::new("store_failed", e.to_string()));
    write(&config, json!({ "hub": hub_address, "vm": store::vm_key(&vm.vmx) }).to_string())?;
    // ★ 배치 파일은 CRLF 로, 인자 없이 돌린다 — vmrun 을 거치면 인자 안의 따옴표가 깨진다(실측)
    let run_key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    let mut script = String::from("@echo off\r\n");
    if autostart {
        script += &format!("reg add {run_key} /v XwareAgent /t REG_SZ /d {GUEST_DIR}\\xware-agent.exe /f >nul 2>&1\r\n");
    }
    script += &format!("start \"\" {GUEST_DIR}\\xware-agent.exe\r\n");
    write(&start, script)?;

    let outcome = (|| -> Res<()> {
        // 이미 있으면 vmrun 이 오류를 낸다 — 폴더가 있다는 뜻이라 넘어간다
        if let Err(e) = fusion::vmrun(&["createDirectoryInGuest", &vm.vmx, GUEST_DIR], true, Duration::from_secs(60)) {
            if !e.message.to_lowercase().contains("already exists") {
                return Err(Fail::new(&e.code, format!("agent_install stopped at step \"create folder\": {}", e.message)));
            }
        }
        // 도는 요원은 제 실행 파일을 쥐고 있어 덮어쓸 수 없다 — 먼저 내린다(없으면 실패해도 된다)
        let stopped = server.agent_call(&vm.vmx, "shutdown", json!({})).is_ok();
        steps.borrow_mut().push(json!({ "step": "stop running agent", "wasRunning": stopped }));
        if stopped {
            std::thread::sleep(Duration::from_millis(800));
        }
        let guest = |name: &str| format!("{GUEST_DIR}\\{name}");
        step("copy token", fusion::vmrun(&["CopyFileFromHostToGuest", &vm.vmx, &token_path.to_string_lossy(), &guest("agent-token")], true, Duration::from_secs(60)))?;
        step("copy address", fusion::vmrun(&["CopyFileFromHostToGuest", &vm.vmx, &config.to_string_lossy(), &guest("agent.json")], true, Duration::from_secs(60)))?;
        step("copy start script", fusion::vmrun(&["CopyFileFromHostToGuest", &vm.vmx, &start.to_string_lossy(), &guest("start-agent.cmd")], true, Duration::from_secs(60)))?;
        step("copy agent program", fusion::vmrun(&["CopyFileFromHostToGuest", &vm.vmx, &exe.to_string_lossy(), &guest("xware-agent.exe")], true, Duration::from_secs(120)))?;
        step("start on the desktop", fusion::vmrun(&["runProgramInGuest", &vm.vmx, "-interactive", &guest("start-agent.cmd")], true, Duration::from_secs(90)))?;
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    outcome?;

    // 걸려 왔는가를 **재어서** 말한다 — 띄웠다고 붙은 것이 아니다
    let key = store::vm_key(&vm.vmx);
    let mut connected = false;
    for _ in 0..40 {
        let here = server.hub().and_then(|h| h.info()).ok().and_then(|i| i.get("agents").and_then(|a| a.as_array()).map(|a| a.iter().any(|x| x.get("vm").and_then(|v| v.as_str()) == Some(key.as_str())))).unwrap_or(false);
        if here {
            connected = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    plain(json!({
        "installed": true,
        "connected": connected,
        "guestDir": "C:\\xware",
        "agentCallsInTo": hub_address,
        "autostart": if autostart { "added to this Windows user's startup programs (HKCU Run)" } else { "not set: after a reboot the agent stays down until agent_install runs again" },
        "steps": steps.into_inner(),
        "note": if connected { Value::Null } else { "The agent was started but had not called in after 10 s. Read C:\\xware\\agent.log in the guest, or try desktop_info in a few seconds.".into() },
    }))
}
//#endregion

/// 표준 base64 (의존성 하나를 덜려고 손으로 둔다)
fn base64(bytes: &[u8]) -> String {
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

pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => return None,
        } as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

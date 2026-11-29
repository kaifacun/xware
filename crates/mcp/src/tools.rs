//! 도구의 이름·설명·인자·처리기를 한 자리에 모은다. 도구가 늘면 `TOOLS` 한 칸과 `call` 한 갈래가 함께 간다.
//!
//! ★ 설명은 에이전트가 읽는 글이다. **못 하는 것과 재지 않은 것까지** 적는다 —
//!   길을 열어 두는 것만으로는 모자라고, 읽는 자리에 그 길이 적혀 있어야 쓰인다.
use std::time::Duration;

use serde_json::{json, Map, Value};
use xware_host::{agent, creds, fusion, mks, store, Fail, Res};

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
Two kinds of tool. Desktop tools (desktop_info, windows, scene, screenshot, observe, wait_for, focus, click, hover, scroll, drag, type_text, press_key, window_set) go to an agent program running inside the guest and are fast (tens to hundreds of milliseconds). \
Host tools (host_status, vm_state, vm_start, vm_stop, vm_suspend, vm_screenshot, vm_key, vm_type, vm_login, snapshot_*) work from outside the VM; power and snapshots take seconds. \
FIRST USE OR ANY SETUP ERROR: call doctor. It checks the whole chain (Fusion, the VM, credentials, power, sign-in, the guest agent), fixes what it can with fix true, and returns exact steps for the rest. \
Every tool takes vm (a .vmx path or the display name from host_status); omit it when the Fusion library holds exactly one virtual machine. \
ONE COORDINATE SPACE: every x and y is in physical pixels of the guest screen, origin at the top-left of the primary monitor. A screenshot is usually scaled down, so multiply a position you read off the image by screenPxPerImagePx and add region.x / region.y; observe already gives rect and center in screen pixels, ready for click. \
WORK FAST, one decision per step: (1) call scene to get the numbered targets of the window in front with exact coordinates, and act by number (click with target and scene) instead of estimating positions from a picture, which is slow and error-prone; (2) every gesture already watches the screen until it settles and returns after (what changed, which windows opened, what is in front), so do not take a separate screenshot after each gesture and never insert a fixed delay; pass targets true on a gesture to receive the next scene in the same result, and see true when you need to look at what changed; (3) when a gesture starts something (a program, a dialog, a page) pass until on that gesture so the same call waits for it, with fresh true to insist on a window that was not there before; for anything longer (an install, a download) call wait_for, which returns the moment the condition holds; (4) when you do need a picture, capture the foreground window or a region, not the whole screen. scene and observe read the accessibility tree and are shortcuts, never requirements: custom-drawn apps (games, some installers) expose little or nothing, and every gesture works from a coordinate alone. \
A gesture result tells you what was sent and what changed on screen, not what the app meant by it. \
The guest has one mouse and one keyboard. If another session is driving, a gesture fails with desktop_busy and names that session; looking is always allowed. Call release when you finish so others need not wait out the idle time. \
WHEN A WINDOW EXPOSES LITTLE OR NOTHING (custom-drawn apps, games, icon-only toolbars, any Linux guest): detect looks at the picture and returns numbered targets for text AND for shapes that look operable (icons, input fields, checkboxes, framed buttons) with a marked picture; it is a guess from outlines, so check the number against the picture. text_locate gives the exact box of a piece of visible text and select_text selects it and proves what got selected. ENTERING TEXT: for more than a few words, and for any Korean or other non-Latin text, use paste_text (instant, exact); use type_text for short text and where each keystroke matters. agent_install plants or updates that agent through vmrun; desktop tools fail with agent_not_installed or agent_not_connected until it has called in. When a window exposes nothing to scene (games, custom-drawn apps), use scene with ocr true or read_text: the visible text comes back with exact coordinates. clipboard_set then ctrl+v pastes long text at once; ctrl+c then clipboard_get reads a selection exactly. launch opens a program, document or URL directly; file_put and file_get move files; record_start records the screen. \
THE SECURE DESKTOP: a UAC consent prompt, the lock screen and the sign-in screen are outside the agent: it can neither see nor click them, and a gesture that raises one reports that the screen could not be captured. screenshot then returns a picture taken from outside the VM instead. Look at it, then answer with vm_key (alt+y for Yes, alt+n for No on a UAC prompt; there is no mouse there), or vm_login at the sign-in screen after a reboot. Never answer a prompt you have not looked at. \
LINUX GUESTS (GNOME on Wayland, ARM64): click, hover, scroll, drag, type_text, press_key and launch work as on Windows, and screenshot comes from the agent (fast) with the Mac as a fallback. There is no accessibility tree there, so scene and read_text work differently: X Ware takes a picture of the guest screen and reads its text on the Mac (OCR, Korean and English, about half a second; the very first use after an install or update can take 15 to 20 seconds). scene returns every visible line of text as a numbered target with exact screen coordinates, and click with target and scene presses it, so prefer that to estimating positions from a picture. Each line carries the recognizer's confidence (0 to 1). wait_for text and until text also read the screen by OCR there, and a window title given as window is looked for the same way. There is no window list, so until { fresh: true } (or process) on a gesture such as launch is answered by comparing the screen before and after: met means a large part of the screen changed and then held still, and changed is that box. wait_for process is not available. Things without text (icons, image-only buttons, empty fields) are not in a scene: locate those in a screenshot. clipboard_get and clipboard_set work; type_text enters Korean and other non-Latin text by pasting it (the clipboard is put back), which does not work in a terminal. windows, window_set, observe and recording are not available on Linux. Its agent is installed by typing one command into a terminal (agent_install with desktopShowing true once you have seen the desktop), vm_login types the stored password when you have seen the sign-in screen (atSignInScreen true), and vm_suspend is refused because that guest does not come back from a suspend. Other guest systems have no agent. \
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
/// 손짓 뒤에 게스트 에이전트가 화면을 지켜보고 결과를 함께 내는 것에 대한 인자 (모든 손짓 공통)
fn after_props() -> Value {
    json!({
        "see": { "type": "boolean", "default": false, "description": "Attach a picture of what changed on screen after the gesture (a crop around the change; the foreground window when most of the screen changed; no picture when nothing changed)." },
        "targets": { "type": "boolean", "default": false, "description": "Attach the numbered clickable targets of the window in front after the gesture, with a scene number, exactly as the scene tool gives them." },
        "settleMs": { "type": "integer", "minimum": 0, "maximum": 2000, "default": 150, "description": "The screen counts as settled once nothing has changed for this long. 0 skips watching entirely." },
        "maxWaitMs": { "type": "integer", "minimum": 0, "maximum": 15000, "default": 1500, "description": "Stop watching after this long even if the screen is still changing." },
        "until": { "type": "object", "description": "What this gesture should bring about, awaited in the same call before the result comes back: the same conditions as wait_for (window, process, text, gone, stable, timeoutMs) plus fresh true, which only accepts a window that was not there before the gesture. Use it whenever the gesture starts something: pressing Enter on a program name (until process notepad, fresh true), a shortcut that opens a dialog (until window Save as), a button that closes one (until window Save as, gone true).", "properties": { "window": { "type": "string" }, "process": { "type": "string" }, "text": { "type": "string" }, "gone": { "type": "boolean" }, "stable": { "type": "boolean" }, "fresh": { "type": "boolean" }, "timeoutMs": { "type": "integer", "minimum": 0, "maximum": 120000 } }, "additionalProperties": false }
    })
}
/// 좌표 대신 장면의 번호로 겨누기
fn target_props() -> Value {
    json!({
        "target": { "type": "integer", "minimum": 1, "description": "A target number from the scene tool, instead of x and y. Needs scene." },
        "scene": { "type": "integer", "description": "The scene number the target came from." }
    })
}
fn point() -> Value {
    merge(xy(), target_props())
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
    Tool { name: "doctor", title: "Check and fix the setup", description: "Check everything X Ware needs, in dependency order, and say exactly what is missing and how to fix it: VMware Fusion installed, a virtual machine in the library, credentials stored, the VM running, VMware Tools, someone signed in, the guest agent installed and connected, screen capture working. Call this first on a new machine, and whenever a tool fails with agent_not_connected, agent_not_installed, vm_not_found, guest_credentials_missing or similar. With fix true it also does what it can by itself, in order: starts the VM, signs in at the sign-in screen, installs or restarts the guest agent (with autostart); then it checks again. What only a person can do (installing Fusion, creating the VM, typing a password into the keychain) comes back as numbered steps with exact commands: relay them to the user, and run the ones marked for you. ready true means every desktop tool will work.", schema: || schema(json!({ "fix": { "type": "boolean", "default": false, "description": "Also perform the automatic fixes. Without it nothing is changed." }, "desktopShowing": { "type": "boolean", "default": false, "description": "Only for guests X Ware reaches through the keyboard (a Windows PIN is stored but no user name and password that VMware accepts, typical for a Microsoft account). Set it after vm_screenshot showed the signed-in Windows desktop: with fix true the agent is then installed by typing one command into the Run dialog. Never set it without looking." } }), &[]) },
    //#region 눈
    Tool { name: "desktop_info", title: "Desktop info", description: "Ask the agent in the guest about itself and the screen: OS, agent version and architecture, whether it runs elevated, the screen size in physical pixels, the virtual-screen origin, monitor count, DPI scale and awareness, where the cursor is and which window is in front. Call it first on a new VM: it confirms the agent is reachable and tells you the coordinate space. elevated false means gestures aimed at windows that run as administrator may be dropped by Windows without any error (not measured yet which ones).", schema: || schema(json!({}), &[]) },
    Tool { name: "windows", title: "List windows", description: "List the visible top-level windows front to back: window (a handle to pass to observe), title, class, process, rect in screen pixels, minimized and which one is in the foreground. process null means the agent could not read it (usually a process with higher privileges), not that there is none. Use window_set to bring one to the front, move, resize, minimize, maximize or close it.", schema: || schema(json!({}), &[]) },
    Tool {
        name: "screenshot",
        title: "Screenshot",
        description: "Capture the guest screen as a JPEG. Prefer window foreground over the whole screen: it is the part you are working in, it is faster and it costs far fewer image tokens. Without region or window it captures the whole screen scaled down to maxWidth (default 1280). With region {x,y,w,h} in screen pixels it captures only that part at full resolution, which is how you read small text. The result carries region (what was really captured, after clipping to the screen), image (the size you are looking at) and screenPxPerImagePx: screen x = region.x + image x * screenPxPerImagePx, and the same for y. The mouse pointer is not drawn in the image; cursor says where it is. Fails with capture_failed when there is no desktop to capture, such as a locked session.",
        schema: || schema(json!({ "region": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer", "minimum": 1 }, "h": { "type": "integer", "minimum": 1 } }, "required": ["x", "y", "w", "h"], "additionalProperties": false }, "window": { "description": "Capture one window only: the string foreground, or a window handle from the windows tool.", "anyOf": [{ "type": "string", "enum": ["foreground"] }, { "type": "integer" }] }, "maxWidth": { "type": "integer", "minimum": 64, "maximum": 8192 }, "quality": { "type": "integer", "minimum": 20, "maximum": 95, "default": 72 } }), &[]),
    },
    Tool {
        name: "observe",
        title: "Observe a window",
        description: "List the controls a window exposes through UI Automation: role, name, rect and center in screen pixels (pass center straight to click), plus disabled, focused, password, offscreen and id when they apply. It reads the foreground window unless you pass window from the windows tool. query keeps only elements whose role or name contains every word you give. Text content is listed as role text; the value typed into a field is not returned. counts says how many nodes the window had and how many were skipped as offscreen or as unnamed containers; truncated true means more matched than maxElements (default 200). This is a snapshot of one instant, and it is only as good as the app: measured, a Chromium or Electron window returned 19 nodes on its first query and 36 three seconds later because it builds its tree only after someone asks, and a custom-drawn Godot game window exposed 7 nodes with nothing usable. When what you can see is missing here, observe once more, and if it is still missing work from a screenshot and coordinates. Not measured: Explorer, Settings, installers and windows running as administrator.",
        schema: || schema(json!({ "window": { "type": "integer", "description": "A window handle from the windows tool. Omit for the foreground window." }, "query": { "type": "string" }, "maxElements": { "type": "integer", "minimum": 1, "maximum": 2000, "default": 200 }, "offscreen": { "type": "boolean", "default": false, "description": "Also list elements scrolled out of view." } }), &[]),
    },
    Tool {
        name: "scene",
        title: "Numbered targets of a window",
        description: "The fastest way to know what can be clicked and exactly where. It returns the clickable and typeable controls of the foreground window (or the window you name) as numbered targets, top to bottom and left to right, each with role, name and the exact screen coordinates of its centre (x, y) plus its size, along with the window rectangle, the screen size and a scene number. Then act by number: click with target and scene, no coordinate reading and no arithmetic. Pass marks true to also get a picture of the window with those numbers drawn on it, so you can match what you see to a number. Each target is a row [n, role, name, x, y], with focused or password appended when it applies. A scene goes stale when a newer scene is taken, when the window moves or resizes, or when its content changes (clicking one item in Settings replaces the whole page while the window stays put): before clicking by number the agent checks that the control at that spot still has the role and name the scene recorded, and if not it clicks nothing and fails with scene_stale saying what is there now. So take a new scene after anything that changes the page (any gesture with targets true hands you one). The numbers come from the accessibility tree, so this is only as good as the app: when targets is empty the window exposes nothing (custom-drawn apps and games), which does not mean there is nothing to click; fall back to screenshot and coordinates. Disabled controls and controls scrolled out of view are not listed. Text recognition for such windows is not available yet.",
        schema: || schema(json!({ "exact": { "type": "boolean", "default": false, "description": "Linux guests: read the letters as seen, without dictionary correction. Use for names, codes and numbers." }, "expect": { "type": "array", "items": { "type": "string" }, "description": "Linux guests: words likely to appear (for example the names you are looking for); helps the recognizer choose them. Ignored with exact." }, "verify": { "type": "boolean", "default": false, "description": "Linux guests: read twice (with and without dictionary correction) and add agrees to each line." }, "ocr": { "type": "boolean", "default": false, "description": "Also read the window's picture with OCR and add each line of visible text as a numbered target with role text. Use it when the window exposes few or no controls (games, custom-drawn apps, remote desktops, pictures of text). Costs the OCR time; positions are measured, letters can be wrong." }, "window": { "type": "integer", "description": "A window handle from the windows tool. Omit for the foreground window." }, "query": { "type": "string", "description": "Keep only targets whose role or name contains every word." }, "maxTargets": { "type": "integer", "minimum": 1, "maximum": 300, "default": 60 }, "marks": { "type": "boolean", "default": false } }), &[]),
    },
    Tool {
        name: "wait_for",
        title: "Wait inside the guest",
        description: "Wait, inside the guest, until something is true, and come back the moment it is. Use it instead of guessing a delay: after starting an install, a download, a program or a page. Conditions, all of which must hold: window (a visible window whose title contains this text), process (a visible window owned by this program, such as chrome or chrome.exe), text (a control whose name contains this text, in that window or else the foreground window), and stable (the screen has stopped changing; checked after the others are met). gone true inverts window, process and text: wait until it is no longer there. The agent checks every 100 ms up to timeoutMs (default 10000, at most 120000) and reports met, waitedMs and what it found, including the centre of a matched control, ready to click. met false means the time ran out; the result then names the window in front so you can decide what to do next. text is matched against the accessibility tree, so it cannot see words that are only painted (games, images).",
        schema: || schema(json!({ "window": { "type": "string" }, "process": { "type": "string" }, "text": { "type": "string" }, "gone": { "type": "boolean", "default": false }, "stable": { "type": "boolean", "default": false }, "timeoutMs": { "type": "integer", "minimum": 0, "maximum": 120000, "default": 10000 } }), &[]),
    },
    Tool { name: "agent_bench", title: "Time the capture pipeline", description: "Measure, in the guest, how long each stage of looking takes right now: grabbing the full screen through the active capture path and through plain GDI, a small grab, downscaling, JPEG encoding and comparing two frames. It also says which capture path is active (GPU desktop duplication or GDI) and, if the faster one is not, why. Use it when looking feels slow; it changes nothing.", schema: || schema(json!({}), &[]) },
    Tool { name: "focus", title: "Where the keyboard goes", description: "Report the element that has keyboard focus now (role, name, rect, editable, password, framework) and the foreground window. Use it before typing when you are not sure the caret is in the field you mean. focused null means UI Automation could not say, which is common in custom-drawn apps and does not mean nothing has focus.", schema: || schema(json!({}), &[]) },
    //#endregion
    //#region 손
    Tool {
        name: "click",
        title: "Click",
        description: "The result carries focused: the role, name and character count of whatever has keyboard focus after the click, so a click that did not put focus where you meant shows up at once. Move the pointer to a screen point and click there, exactly as a mouse would: button left, right (context menu) or middle; count 2 for a double-click, 3 for a triple-click; modifiers to ctrl-click or shift-click. It needs nothing but the point. The result carries cursor, the position Windows reported just before the press: if it differs from the point you gave, the coordinate space is off (check desktop_info) and the click went there instead. sent below expected means Windows did not accept some of the events. foregroundChanged tells you whether the click brought another window to the front. What the app did with the click is not known to X Ware: look at the screen. Whatever is at that point gets the click, including Close, Delete and Send buttons, and nothing is retried automatically. AFTER THE GESTURE the agent watches the screen until it stops changing (settleMs of quiet, at most maxWaitMs) and the result carries after: settled, waitedMs, screenChanged, changed (rectangles in screen pixels), opened and closed windows, and foreground. So you usually do not need a separate look, and never a fixed wait: read after first. Pass see true to get a picture of just what changed, and targets true to get the numbered clickable targets of the window now in front. A place that never stops moving (a spinner, a video, a shimmering button) would otherwise keep every gesture waiting, so the agent learns such places and leaves them out of the settled decision: they are listed under ambient, not under changed, and something you clicked inside an ambient rectangle will not show up as a change. settled false means something else was still moving when watching stopped (an animation in progress, a progress bar). settled true only means the screen went quiet, NOT that the app has finished reacting: measured, Notepad took longer than the quiet time to open its Save dialog after Ctrl+S, so the result said settled with no dialog. When a gesture is supposed to open, close or start something, say so with until and the result carries until.met, measured in the same call. Instead of x and y you can pass target with scene from the scene tool.",
        schema: || schema(merge(merge(merge(point(), button()), merge(json!({ "count": { "type": "integer", "minimum": 1, "maximum": 3, "default": 1 } }), modifiers())), after_props()), &[]),
    },
    Tool { name: "hover", title: "Hover", description: "Move the pointer to a screen point without pressing anything, for tooltips and menus that open on hover. The result carries the cursor position Windows reports afterwards. AFTER THE GESTURE the agent watches the screen until it stops changing (settleMs of quiet, at most maxWaitMs) and the result carries after: settled, waitedMs, screenChanged, changed (rectangles in screen pixels), opened and closed windows, and foreground. So you usually do not need a separate look, and never a fixed wait: read after first. Pass see true to get a picture of just what changed, and targets true to get the numbered clickable targets of the window now in front. A place that never stops moving (a spinner, a video, a shimmering button) would otherwise keep every gesture waiting, so the agent learns such places and leaves them out of the settled decision: they are listed under ambient, not under changed, and something you clicked inside an ambient rectangle will not show up as a change. settled false means something else was still moving when watching stopped (an animation in progress, a progress bar). settled true only means the screen went quiet, NOT that the app has finished reacting: measured, Notepad took longer than the quiet time to open its Save dialog after Ctrl+S, so the result said settled with no dialog. When a gesture is supposed to open, close or start something, say so with until and the result carries until.met, measured in the same call. Instead of x and y you can pass target with scene from the scene tool.", schema: || schema(merge(point(), after_props()), &[]) },
    Tool {
        name: "scroll",
        title: "Scroll",
        description: "The result says WHAT moved, measured: owner is the scrollable container under the pointer with its position before and after in percent, and scrolled is container, none, or unknown. unknown means it could not be measured (custom-drawn content exposes no scroll position), which is different from none: then read after.screenChanged instead of rolling the same spot again. Notches are a request, not a distance: the same number of notches does not move the same amount (measured: 6 notches moved 6.1% once and 10.8% another time in the same document), so never do arithmetic on notches; read how far it went from owner before and after. settled true means the position held still for 350 ms; settled false means it was still changing after 2 s, and then after is a value in flight, not the final position. Put the pointer on a screen point and roll the wheel there, so whatever is under that point scrolls. dy is in wheel notches, positive scrolls down (toward later content), negative up; dx is the horizontal wheel, positive right. One notch is usually three lines. X Ware cannot tell how far the content moved or whether the end was reached; after says which rectangles changed, and an empty changed list after a scroll usually means the end. AFTER THE GESTURE the agent watches the screen until it stops changing (settleMs of quiet, at most maxWaitMs) and the result carries after: settled, waitedMs, screenChanged, changed (rectangles in screen pixels), opened and closed windows, and foreground. So you usually do not need a separate look, and never a fixed wait: read after first. Pass see true to get a picture of just what changed, and targets true to get the numbered clickable targets of the window now in front. A place that never stops moving (a spinner, a video, a shimmering button) would otherwise keep every gesture waiting, so the agent learns such places and leaves them out of the settled decision: they are listed under ambient, not under changed, and something you clicked inside an ambient rectangle will not show up as a change. settled false means something else was still moving when watching stopped (an animation in progress, a progress bar). settled true only means the screen went quiet, NOT that the app has finished reacting: measured, Notepad took longer than the quiet time to open its Save dialog after Ctrl+S, so the result said settled with no dialog. When a gesture is supposed to open, close or start something, say so with until and the result carries until.met, measured in the same call. Instead of x and y you can pass target with scene from the scene tool.",
        schema: || schema(merge(merge(point(), json!({ "dy": { "type": "integer", "minimum": -100, "maximum": 100, "default": 0 }, "dx": { "type": "integer", "minimum": -100, "maximum": 100, "default": 0 } })), after_props()), &[]),
    },
    Tool {
        name: "drag",
        title: "Drag",
        description: "Whether the drop target accepted the drop is not measured (accepted says so): read after.changed. cleanup says whether the button came back up (released) or could not be confirmed (unconfirmed). A mouse release commits, so a drag that fails part-way may be partly applied; if the call returns an error before the press (input_blocked, bad modifiers) nothing was pressed. Press at one screen point, move to another and release: move a window by its title bar, resize by an edge, drag a file onto a folder, pull a slider, select text or a range of icons. One call owns the whole gesture, press, moves and release, because a button left held down would wreck every later click on that desktop; there is deliberately no separate mouse-down or mouse-up tool. steps (default 12) is how many moves are sent along a straight line; it is not a speed you can rely on, so read elapsedMs for what happened. pressMs holds the press still before the first move, which is what a control that arms on a long press needs, and holdMs pauses before the release so that something measuring release velocity sees none; both are real pauses of at least that long. The path is straight and has no jitter. cleanup released means Windows reports the button is up again; unconfirmed means the release was sent but the button still reads as down, so the next click may misbehave: look at the screen. The drop point is not checked. toTarget names the drop point by scene number, like target for the grab point. AFTER THE GESTURE the agent watches the screen until it stops changing (settleMs of quiet, at most maxWaitMs) and the result carries after: settled, waitedMs, screenChanged, changed (rectangles in screen pixels), opened and closed windows, and foreground. So you usually do not need a separate look, and never a fixed wait: read after first. Pass see true to get a picture of just what changed, and targets true to get the numbered clickable targets of the window now in front. A place that never stops moving (a spinner, a video, a shimmering button) would otherwise keep every gesture waiting, so the agent learns such places and leaves them out of the settled decision: they are listed under ambient, not under changed, and something you clicked inside an ambient rectangle will not show up as a change. settled false means something else was still moving when watching stopped (an animation in progress, a progress bar). settled true only means the screen went quiet, NOT that the app has finished reacting: measured, Notepad took longer than the quiet time to open its Save dialog after Ctrl+S, so the result said settled with no dialog. When a gesture is supposed to open, close or start something, say so with until and the result carries until.met, measured in the same call. Instead of x and y you can pass target with scene from the scene tool.",
        schema: || schema(merge(merge(merge(point(), button()), merge(json!({ "toX": { "type": "integer" }, "toY": { "type": "integer" }, "toTarget": { "type": "integer", "minimum": 1 }, "steps": { "type": "integer", "minimum": 1, "maximum": 200, "default": 12 }, "pressMs": { "type": "integer", "minimum": 0, "maximum": 10000 }, "holdMs": { "type": "integer", "minimum": 0, "maximum": 10000 } }), modifiers())), after_props()), &[]),
    },
    Tool {
        name: "type_text",
        title: "Type text",
        description: "Type text into whatever has keyboard focus, as Unicode characters, so Korean, English and symbols arrive as written regardless of the keyboard layout or the Korean/English IME state. It does not click first and does not clear the field: click the field, and press_key a with modifier ctrl then delete if you need to replace what is there. A newline is sent as the Enter key and a tab as the Tab key, so in a one-line field a newline submits the form. Check the result, because neither sent equal to expected nor a matching length is proof the text arrived: measured, at a 2 ms interval Notepad received every event, ended at the right length and still showed scrambled text. textFound is the real check: the agent reads the focused field afterwards and says whether it contains exactly what you typed (true or false; null when the field cannot be read, when the text has a newline or tab, or in a password field). The field's content itself is never returned. focusBefore says where the keys were about to go (editable false means probably not a text field); typedUnits, lengthBefore and lengthAfter are in UTF-16 units. When textFound is false or null, look at the screen. Measured: typed straight into a Notepad window that had just opened, 4 runs in 5 arrived scrambled (characters replaced by other characters, not dropped). So when the field can be read, the agent now waits after each character until the field has grown before sending the next one; paced counts the characters confirmed that way and paceTimeouts those that did not show up within 250 ms; such a character is sent once more (retyped) and never a third time. In a field that cannot be read (paced 0) there is only the fixed delayMs between characters: raise it there if text arrives scrambled. Confirming each character makes typing slow (measured 35 to 50 ms a character under emulation), so one call types for at most 60 seconds: if the text is not finished by then the result says stoppedEarly true with typedChars and totalChars, and you send the rest in another call. Keep one call to a few hundred characters. Not measured: apps that require IME composition, and password fields. AFTER THE GESTURE the agent watches the screen until it stops changing (settleMs of quiet, at most maxWaitMs) and the result carries after: settled, waitedMs, screenChanged, changed (rectangles in screen pixels), opened and closed windows, and foreground. So you usually do not need a separate look, and never a fixed wait: read after first. Pass see true to get a picture of just what changed, and targets true to get the numbered clickable targets of the window now in front. A place that never stops moving (a spinner, a video, a shimmering button) would otherwise keep every gesture waiting, so the agent learns such places and leaves them out of the settled decision: they are listed under ambient, not under changed, and something you clicked inside an ambient rectangle will not show up as a change. settled false means something else was still moving when watching stopped (an animation in progress, a progress bar). settled true only means the screen went quiet, NOT that the app has finished reacting: measured, Notepad took longer than the quiet time to open its Save dialog after Ctrl+S, so the result said settled with no dialog. When a gesture is supposed to open, close or start something, say so with until and the result carries until.met, measured in the same call.",
        schema: || schema(merge(json!({ "text": { "type": "string", "maxLength": 5000 }, "delayMs": { "type": "integer", "minimum": 0, "maximum": 200, "default": 8 } }), after_props()), &["text"]),
    },
    Tool {
        name: "press_key",
        title: "Press key",
        description: "The result carries focused: the role, name and character count of whatever had keyboard focus afterwards, so a key that went to the wrong field shows up without a separate focus call. Press a key or a shortcut on whatever has keyboard focus. key is a single letter, digit or unshifted symbol, or a name: enter, tab, escape, backspace, delete, insert, space, up, down, left, right, home, end, pageup, pagedown, f1 to f24, win, apps (the context-menu key), printscreen, capslock, hangul (the Korean/English toggle), hanja. modifiers are held around it and always released, even if something fails: ctrl+c is key c with modifiers [ctrl], alt+f4 is key f4 with [alt], the Start menu is key win. count repeats the key. Shortcuts act on the focused window, so alt+f4 closes whatever is in front and ctrl+a selects everything in whatever has focus: check focus when it matters. Not possible: ctrl+alt+delete, which Windows reserves for itself. AFTER THE GESTURE the agent watches the screen until it stops changing (settleMs of quiet, at most maxWaitMs) and the result carries after: settled, waitedMs, screenChanged, changed (rectangles in screen pixels), opened and closed windows, and foreground. So you usually do not need a separate look, and never a fixed wait: read after first. Pass see true to get a picture of just what changed, and targets true to get the numbered clickable targets of the window now in front. A place that never stops moving (a spinner, a video, a shimmering button) would otherwise keep every gesture waiting, so the agent learns such places and leaves them out of the settled decision: they are listed under ambient, not under changed, and something you clicked inside an ambient rectangle will not show up as a change. settled false means something else was still moving when watching stopped (an animation in progress, a progress bar). settled true only means the screen went quiet, NOT that the app has finished reacting: measured, Notepad took longer than the quiet time to open its Save dialog after Ctrl+S, so the result said settled with no dialog. When a gesture is supposed to open, close or start something, say so with until and the result carries until.met, measured in the same call.",
        schema: || schema(merge(merge(json!({ "key": { "type": "string" }, "count": { "type": "integer", "minimum": 1, "maximum": 200, "default": 1 } }), modifiers()), after_props()), &["key"]),
    },
    //#endregion
    Tool {
        name: "window_set",
        title: "Arrange a window",
        description: "Move, resize, minimize, maximize, restore, close or bring to the front one window, by its handle from the windows tool. action move takes any of x, y, w, h in screen pixels and keeps the others; a minimized or maximized window is restored first. To tile two windows side by side, move each to half the screen (desktop_info gives the screen size; leave room for the taskbar at the bottom). The result carries the window as measured afterwards, which can differ from what you asked: apps have minimum sizes, and Windows 10 and 11 windows carry an invisible border of several pixels, so a window placed at x 0 shows a small gap. front restores a minimized window and brings it forward, and the result's foreground field says whether it really is in front now. close asks the app to close as its close button would, so an app with unsaved work may put up a question instead and stay open. Windows that run as administrator may refuse (window_refused) because the agent runs as a normal user. A person would do the same with the mouse (drag the title bar, drag an edge) or with win+left and win+right, and those still work through drag and press_key.",
        schema: || schema(merge(json!({ "window": { "type": "integer", "description": "A window handle from the windows tool." }, "action": { "type": "string", "enum": ["front", "move", "minimize", "maximize", "restore", "close"] }, "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer", "minimum": 1 }, "h": { "type": "integer", "minimum": 1 } }), after_props()), &["window", "action"]),
    },
    //#region 접근성이 못 닿는 곳과 손 밖의 일
    Tool { name: "read_text", title: "Read text off the screen (OCR)", description: "Read the text visible in a region, a window, or the whole screen with the OCR that ships in Windows, and get each line with the screen coordinates of its centre, ready for click. This is the way into windows that expose nothing through accessibility. With query, only lines containing it come back and x, y point at the matching words themselves. Small areas (under a megapixel) are enlarged before reading. It reads only the languages listed in languages; text in another language comes out wrong or empty. Reading a full 2152x1352 screen takes a few hundred ms.", schema: || schema(json!({ "exact": { "type": "boolean", "default": false, "description": "Linux guests: read the letters as seen, without dictionary correction. Use for names, codes and numbers." }, "expect": { "type": "array", "items": { "type": "string" }, "description": "Linux guests: words likely to appear (for example the names you are looking for); helps the recognizer choose them. Ignored with exact." }, "verify": { "type": "boolean", "default": false, "description": "Linux guests: read twice (with and without dictionary correction) and add agrees to each line." }, "region": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer" }, "h": { "type": "integer" } }, "required": ["x", "y", "w", "h"] }, "window": { "description": "\"foreground\" or a window handle. Not together with region." }, "loose": { "type": "boolean", "default": false, "description": "Also match text that OCR read with one wrong jamo in a Hangul syllable (measured misreads: 장 as 정, 헌 as 현, 액 as 역). One such syllable is allowed in a word of two or three syllables, two from four syllables on; Latin letters and digits must still be equal. When the text is also on screen exactly as asked, only the exact places are returned. A different word that differs by one jamo matches too (한지호 and 한지혜), so check the text that was actually found before acting on it. The result shows the text as it was actually read." }, "query": { "type": "string" }, "language": { "type": "string", "description": "Recognizer language tag such as ko or en-US, one of languages. Omit for the user's language. One language per read: read Korean text with ko." } }), &[]) },
    Tool { name: "clipboard_get", title: "Read the clipboard", description: "Return the text on the guest's clipboard, or null when it holds no text. Pair it with press_key c + ctrl to read a selection exactly, which is more reliable than reading it off a picture. The clipboard may hold something the user copied: read it when the task needs it.", schema: || schema(json!({}), &[]) },
    Tool { name: "detect", title: "Find things to press by looking at the picture", description: "An extra pair of eyes for screens that expose nothing: it looks at a picture of the guest screen on the Mac and returns what LOOKS operable, as numbered targets with exact screen coordinates and sizes, plus (with marks, the default) the picture with those numbers drawn on it. It combines two readings: lines of text (OCR, role text) and shapes found by following outlines (kind input, button, checkbox, icon or box). So it also finds what scene cannot name: icon-only buttons, empty input fields, checkboxes, controls in custom-drawn apps, games, remote screens, and any Linux guest. Then act by number: click with target and scene, exactly as with scene. WHEN TO USE IT: when scene (or observe) gives you what you need, use that instead, because those names come from the app itself and are exact; reach for detect when the thing you want has no text or the window exposes nothing. WHAT IT IS NOT: the shapes come from rules about outlines, not from a trained model. Positions and sizes are measured; kind is a guess from the shape (a framed wide rectangle is called input or button, a small square checkbox, a small blob icon) and can be wrong, and things with no visible outline (flat text buttons, borderless fields) are missed. Decorative pictures can show up as icons. So look at the marked picture to see which number sits on the thing you mean before you click. name is the text found inside the shape, empty when there is none (inside an input it is the placeholder or the current value). label, given for input and checkbox, is the nearest short text beside it (left of or above an input, right of a checkbox), paired by position, so check it against the picture; query matches name or label, so query \"email\" with kinds [\"input\"] finds the field labelled Email. region limits the search, kinds keeps only some kinds, query keeps targets whose name contains the words, text false leaves the text lines out and returns shapes only. The scene number it returns goes stale like any other: call it again after the screen changes.", schema: || schema(json!({ "readShapes": { "type": "boolean", "default": true, "description": "Read the text inside shapes that came out without a name (coloured chips, badges, filled buttons) in a second pass: OCR of the whole screen misses most text on a coloured pill. Costs one more OCR pass when such shapes exist." }, "tidy": { "type": "boolean", "default": true, "description": "Remove icons that OCR read as letters from the front and back of names (C Angular becomes Angular, a bullet before a word goes) and split a line that icons divide into separate items. It acts only where a short token stands apart from the name by a gap wider than the spaces in that line. false gives the lines as OCR read them." }, "region": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer" }, "h": { "type": "integer" } }, "required": ["x", "y", "w", "h"] }, "kinds": { "type": "array", "items": { "type": "string", "enum": ["text", "input", "button", "checkbox", "icon", "box"] } }, "loose": { "type": "boolean", "default": false, "description": "Also match text that OCR read with one wrong jamo in a Hangul syllable (measured misreads: 장 as 정, 헌 as 현, 액 as 역). One such syllable is allowed in a word of two or three syllables, two from four syllables on; Latin letters and digits must still be equal. When the text is also on screen exactly as asked, only the exact places are returned. A different word that differs by one jamo matches too (한지호 and 한지혜), so check the text that was actually found before acting on it. The result shows the text as it was actually read." }, "query": { "type": "string" }, "text": { "type": "boolean", "default": true, "description": "Include lines of text as targets." }, "marks": { "type": "boolean", "default": true, "description": "Attach the picture with the numbers drawn on it." }, "maxTargets": { "type": "integer", "minimum": 1, "maximum": 400, "default": 120 } }), &[]) },
    Tool { name: "text_locate", title: "Find text on screen", description: "Find where a piece of visible text is on the guest screen and get the exact box of just those characters: start (the left edge of the first character) and end (the right edge of the last one) in screen pixels, the box, and the line it was found in. Works in any app and on any guest, because it reads a picture of the screen on the Mac (OCR, Korean and English): it does not need the app to expose anything. Use it before selecting, clicking inside a sentence, or dragging from one word to another. Matching ignores case; give the text as it appears. Several matches come back top to bottom; region narrows the search. OCR can misread, so a text that is on screen can fail to match: try a shorter, plainer piece of it. The boxes come from the recognizer and are close but not pixel-exact.", schema: || schema(json!({ "loose": { "type": "boolean", "default": false, "description": "Also match text that OCR read with one wrong jamo in a Hangul syllable (measured misreads: 장 as 정, 헌 as 현, 액 as 역). One such syllable is allowed in a word of two or three syllables, two from four syllables on; Latin letters and digits must still be equal. When the text is also on screen exactly as asked, only the exact places are returned. A different word that differs by one jamo matches too (한지호 and 한지혜), so check the text that was actually found before acting on it. The result shows the text as it was actually read." }, "query": { "type": "string" }, "region": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer" }, "h": { "type": "integer" } }, "required": ["x", "y", "w", "h"] }, "exact": { "type": "boolean", "default": false, "description": "Read without dictionary correction (names, codes)." } }), &["query"]) },
    Tool { name: "select_text", title: "Select text on screen", description: "Select a piece of visible text the way a person does and prove what got selected. It finds the text (as text_locate does), clicks at its start, shift-clicks at its end, copies the selection and compares it with what you asked for; when it is off by a character or two it fixes the end with Shift+Left or Shift+Right or re-places the start, up to three times, and then puts the clipboard back. The result carries selected (true only when the copied text equals the query, ignoring case and spacing), expected, actual, method and corrections. The selection is left in place, so the next key acts on it (typing replaces it, Delete removes it, Ctrl+C copies it). occurrence picks which match when the text appears more than once (1 is the first, top to bottom). It needs an app where a click places the caret, Shift+click extends the selection and Ctrl+C copies: editors, documents, plain text on a web page. CAUTION: it CLICKS on the text, so on a link, a button, a tab or a menu item that click activates it (a link navigates away) instead of selecting; use it only on text that is not itself clickable. It does not work in a terminal (Ctrl+C interrupts there) or on text that cannot be selected.", schema: || schema(json!({ "loose": { "type": "boolean", "default": false, "description": "Also match text that OCR read with one wrong jamo in a Hangul syllable (measured misreads: 장 as 정, 헌 as 현, 액 as 역). One such syllable is allowed in a word of two or three syllables, two from four syllables on; Latin letters and digits must still be equal. When the text is also on screen exactly as asked, only the exact places are returned. A different word that differs by one jamo matches too (한지호 and 한지혜), so check the text that was actually found before acting on it. The result shows the text as it was actually read." }, "query": { "type": "string" }, "occurrence": { "type": "integer", "minimum": 1, "default": 1 }, "region": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer" }, "h": { "type": "integer" } }, "required": ["x", "y", "w", "h"] }, "exact": { "type": "boolean", "default": false } }), &["query"]) },
    Tool { name: "fill", title: "Fill one or more input fields", description: "Fill form fields in one call: for each field it clicks the field (or moves there with Tab), selects what is in it, and pastes the new text. Use it instead of click + press_key + paste_text per field: a form of ten fields is one call instead of thirty. Each entry of fields names where the field is (x and y, or target with the top-level scene from scene or detect) or, when the field follows the previous one in keyboard order, tab: how many times to press Tab from the previous field instead of clicking. text is what the field should hold afterwards; an empty text clears the field. clear false keeps what is there and pastes at the caret. then presses a key after the field is filled: tab or enter. The text goes in through the clipboard (exact, any language) and the guest clipboard is put back at the end. After each field it reads the field back (select all + copy) and reports per field ok, differs (with what the field holds) or unreadable (a password field, or the focus was not in a text field); verify false skips that and saves about 0.4 s per field. Check the result when you moved with tab, because the number of Tab stops between two fields depends on the buttons and switches between them. It stops at the first field where an input could not be sent and reports how many were filled.", schema: || schema(json!({ "fields": { "type": "array", "minItems": 1, "maxItems": 60, "items": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "target": { "type": "integer" }, "tab": { "type": "integer", "minimum": 1, "maximum": 30, "description": "Reach this field by pressing Tab this many times from the previous one, instead of clicking." }, "text": { "type": "string" }, "clear": { "type": "boolean", "default": true }, "then": { "type": "string", "enum": ["tab", "enter"] } }, "required": ["text"] } }, "scene": { "type": "integer" }, "verify": { "type": "boolean", "default": true, "description": "Read each field back after filling it." }, "stopOnMismatch": { "type": "boolean", "default": false, "description": "Stop at the first field that reads back as differs or unreadable, before its then key and before the next field. Leave it false for forms with a password field or fields that reformat their value." } }), &["fields"]) },
    Tool { name: "paste_text", title: "Paste text", description: "Put text into whatever has keyboard focus by pasting it: the fastest way to enter anything longer than a few words, and exact for Korean and other non-Latin text in any app. One call puts the text on the guest's clipboard, presses the paste shortcut and then puts the previous clipboard text back. It takes a fraction of a second whatever the length (type_text takes tens of milliseconds a character). Use type_text instead when the target reacts to each keystroke (search-as-you-type, games, password fields that refuse pasting) and for short text. terminal true pastes with Ctrl+Shift+V, which Linux terminals need. A newline in the text is pasted as a newline, so in a chat box or a shell it may send or run what you pasted: check where the focus is. Sent, not confirmed: look at the screen.", schema: || schema(merge(json!({ "text": { "type": "string", "maxLength": 200000 }, "terminal": { "type": "boolean", "default": false, "description": "Paste with Ctrl+Shift+V (Linux terminals)." }, "restoreClipboard": { "type": "boolean", "default": true } }), after_props()), &["text"]) },
    Tool { name: "clipboard_set", title: "Set the clipboard", description: "Put text on the guest's clipboard, replacing what was there. Followed by press_key v + ctrl this pastes long or non-Latin text in one step, much faster than type_text.", schema: || schema(json!({ "text": { "type": "string", "maxLength": 200000 } }), &["text"]) },
    Tool { name: "launch", title: "Open a program, document or URL", description: "Open something the way double-clicking it in Explorer would: a program (full path, or a name on PATH such as notepad.exe), a document, a folder, or a URL (opens in the default browser). args is one string of command-line arguments. pid is null when an already running program took it. It is a gesture: it takes until, see and targets like click, so launch with until { process, fresh: true } returns when the new window is up. A program that asks for elevation raises a UAC prompt on the secure desktop: answer it with vm_key.", schema: || schema(merge(json!({ "path": { "type": "string" }, "args": { "type": "string", "description": "One line of arguments. Linux: split at spaces as a shell does, with 'single' and \"double\" quotes keeping spaces and a backslash keeping the next character; no variables, wildcards or pipes (for those launch sh with args -c \"...\"). Windows: passed to the program as it is." }, "cwd": { "type": "string" } }), after_props()), &["path"]) },
    Tool { name: "file_put", title: "Copy a file from the Mac into the guest", description: "Copy one file from this Mac to a path in the guest, through the agent's own connection (faster than vmrun and needs no guest password). Folders on the way are created. An existing file is replaced. The result gives the size measured in the guest.", schema: || schema(json!({ "hostPath": { "type": "string", "description": "Absolute path on the Mac." }, "guestPath": { "type": "string", "description": "Absolute path in the guest, for example C:\\Users\\me\\Desktop\\a.txt." } }), &["hostPath", "guestPath"]) },
    Tool { name: "file_get", title: "Copy a file from the guest to the Mac", description: "Copy one file from the guest to a path on this Mac. An existing file on the Mac is replaced.", schema: || schema(json!({ "guestPath": { "type": "string" }, "hostPath": { "type": "string", "description": "Absolute path on the Mac." } }), &["guestPath", "hostPath"]) },
    Tool { name: "file_list", title: "List a folder in the guest", description: "List the entries of a folder in the guest (name and size, or dir), up to 500, or the size of a single file. Reads with the rights of the logged-in user.", schema: || schema(json!({ "path": { "type": "string" } }), &["path"]) },
    Tool { name: "record_start", title: "Start recording the screen", description: "Record the guest screen (or a region) to an H.264 MP4 file inside the guest. Frames are captured with the GPU path when it is up; encoding uses a hardware encoder only if the guest has one, which record_stop reports (a VMware guest usually has none, so encoding is software). One recording at a time per desktop. It ends at maxSeconds by itself. Defaults: 8 fps, at most 1280 wide, 120 s.", schema: || schema(json!({ "path": { "type": "string", "description": "Where to write the .mp4 in the guest. Omit to write under the agent's folder." }, "region": { "type": "object", "properties": { "x": { "type": "integer" }, "y": { "type": "integer" }, "w": { "type": "integer" }, "h": { "type": "integer" } }, "required": ["x", "y", "w", "h"] }, "fps": { "type": "integer", "minimum": 1, "maximum": 30, "default": 8 }, "maxSeconds": { "type": "integer", "minimum": 1, "maximum": 1800, "default": 120 }, "maxWidth": { "type": "integer", "minimum": 160, "maximum": 3840, "default": 1280 } }), &[]) },
    Tool { name: "record_stop", title: "Stop recording", description: "Finish the recording and report the file: path, bytes, frames, seconds, frames dropped because encoding fell behind, frames that could not be captured (secure desktop), and which encoders the guest has. Bring the file to the Mac with file_get.", schema: || schema(json!({}), &[]) },
    Tool { name: "record_status", title: "Is a recording running", description: "Whether a recording is running, where it writes and who started it.", schema: || schema(json!({}), &[]) },
    //#endregion
    //#region 손의 임자
    Tool { name: "sessions", title: "Who is connected", description: "List the sessions connected to this guest's agent, which one you are, and which one is driving the mouse and keyboard right now (with how long it has been idle). A session takes the wheel by sending a gesture and loses it after 20 seconds without one.", schema: || schema(json!({}), &[]) },
    Tool { name: "release", title: "Let go of the mouse and keyboard", description: "Give up the mouse and keyboard so another session can use them at once instead of waiting 20 seconds. released false means you were not the one driving.", schema: || schema(json!({}), &[]) },
    //#endregion
    //#region 에이전트 설치
    Tool {
        name: "agent_install",
        title: "Install or update the guest agent",
        description: "Plant the X Ware agent in a running Windows guest and start it, or replace the one that is there with this build. With a stored Windows user name and password that VMware accepts it goes through vmrun (needs VMware Tools and somebody logged in to the desktop; about a minute). Without one (for example a Microsoft account that signs in with a PIN) it goes through the keyboard instead: X Ware opens the Run dialog (Win+R) and types one short command, and the guest downloads the same files from a one-time address on this Mac with curl; this needs the signed-in desktop showing (pass desktopShowing true after looking with vm_screenshot, unless an agent is already connected), an English input mode in the guest, and the token then crosses the VM network unencrypted. It writes four files to C:\\xware in the guest (the agent program, a token only this Mac and that guest share, the address of this Mac on the VM network, and a start script), stops an agent that is already running there, and starts the new one on the logged-in desktop. The agent then calls in to this Mac; the guest opens no port and needs no firewall change. The result lists each step with its time and says connected true once the agent has called in. autostart true also adds the agent to that Windows user's own startup programs (the per-user Run key, no administrator rights), so it comes back after a reboot once that user logs in; it is off by default and the result says what was set. Not done here: running the agent as administrator, automatic login, and anything about UAC. Without those the agent cannot work windows that run as administrator or answer a UAC prompt, and after a reboot nothing happens until someone logs in.",
        schema: || schema(json!({ "autostart": { "type": "boolean", "default": false }, "desktopShowing": { "type": "boolean", "default": false, "description": "Keyboard installs only: set after vm_screenshot showed the signed-in Windows desktop." } }), &[]),
    },
    //#endregion
    //#region 호스트
    Tool { name: "host_status", title: "Host status", description: "Report what is on this Mac: whether VMware Fusion is installed and its version, the vmrun version, every virtual machine in the Fusion library (path, name, vmKey, whether its file is present, whether it is running, whether an agent token exists for it), hub (the long-lived X Ware process on this Mac that guest agents call in to, with the agents connected to it right now, each naming its vm by vmKey) and where guest credentials come from (env, env_file, keychain or none; never the values). A value that could not be measured is null and comes with a field saying why; null does not mean no.", schema: || json!({ "type": "object", "properties": {}, "additionalProperties": false }) },
    Tool { name: "vm_state", title: "VM state", description: "Report one virtual machine: power (running, suspended or off; vmrun itself reports a suspended VM as not running, so X Ware reads the difference from the .vmx), whether it is encrypted, its snapshot names, network type and, when it runs, the VMware Tools state. guestIp true also asks for the guest IP address, which is slow (measured 17 s). Anything that could not be measured is null with a matching ...Unknown field.", schema: || schema(json!({ "guestIp": { "type": "boolean", "default": false } }), &[]) },
    Tool { name: "vm_start", title: "Start VM", description: "Power on or resume a virtual machine and wait for vmrun to return. alreadyRunning true means nothing was sent. Returning does not mean Windows has booted, that anyone is logged in or that the agent is up: desktop_info answers once it is. How long a boot or a resume takes has not been measured.", schema: || schema(json!({ "gui": { "type": "boolean", "description": "Omit to follow the start mode the user chose in the X Ware app (default: with a window). true starts it with a window (through the VMware Fusion app when vmrun refuses); false runs it headless. The result's window field says which happened." } }), &[]) },
    Tool { name: "vm_show_window", title: "Show VM window", description: "Give a person the VM's window in VMware Fusion. A VM that is off is started with a window. A running VM that has a window is brought to the front. A running VM without a window cannot get one while it runs (measured), so this fails with restart_required unless restart is true, which shuts the guest down (soft) and starts it again with a window: unsaved work in the guest is lost and the guest stops at the sign-in screen. vm_state reports window true or false for a running VM.", schema: || schema(json!({ "restart": { "type": "boolean", "default": false, "description": "Allow shutting the guest down and starting it again when it runs without a window." } }), &[]) },
    Tool { name: "vm_stop", title: "Stop VM", description: "Shut a virtual machine down. mode is passed to vmrun as is: soft is its guest shutdown and hard is its power-off. X Ware has run neither yet, so how each treats unsaved work in the guest is not measured. Recorded before it is sent. Prefer vm_suspend when you only want it out of the way.", schema: || schema(json!({ "mode": { "type": "string", "enum": ["soft", "hard"], "default": "soft" } }), &[]) },
    Tool { name: "vm_suspend", title: "Suspend VM", description: "Refused on a Linux guest unless force is true: measured, an Ubuntu 26.04 ARM guest did not come back from a suspend (frozen) and had to be powered off. CAUTION, measured: after a suspended VM is resumed, the outside keyboard (vm_key, vm_type, vm_login) no longer reaches the guest until the guest is restarted, so a UAC prompt or a locked screen cannot be handled after a resume. Prefer leaving the VM running. Suspend a virtual machine to disk; vm_start resumes it where it was. Measured once: 28 s for a 4 GB guest. X Ware has not sent this itself yet.", schema: || schema(json!({ "force": { "type": "boolean", "default": false, "description": "Suspend a Linux guest anyway." } }), &[]) },
    Tool { name: "vm_screenshot", title: "Screenshot from outside the VM", description: "Capture the VM's display from the host, without the agent (about 1 s). It shows what the agent cannot see: a UAC prompt on the secure desktop, the lock screen, the sign-in screen, a boot screen. Use the desktop screenshot tool for normal work (it is ten times faster); it falls back to this picture by itself when the agent cannot capture.", schema: || schema(json!({ "maxWidth": { "type": "integer", "minimum": 320, "maximum": 4096, "default": 1280 }, "text": { "type": "boolean", "default": false, "description": "Also read the lines of text in the picture on the Mac (OCR) and return them with their positions: use it on a sign-in, lock or UAC screen to know what it says. The picture then comes at full size." } }), &[]) },
    Tool { name: "vm_key", title: "Press keys from outside the VM", description: "Press keys on the VM's own keyboard from the host, without the agent. This is the only input that reaches a UAC prompt on the secure desktop, the lock screen and the sign-in screen; the agent's click and press_key do not. Each item is one key with optional modifiers, sent in order: \"alt+y\" answers Yes on a UAC prompt (measured) and \"alt+n\" answers No, \"enter\", \"tab\", \"esc\", \"ctrl+alt+delete\", \"win+r\", \"alt\" alone. Look first (vm_screenshot, or the picture a failed screenshot attached): this tool cannot see and reports only that the keys were sent. There is no mouse on this path. About 40 ms per key. WARNING, measured: after a VM has been suspended and resumed, keys sent this way silently do not arrive although the call succeeds, until the guest is restarted; the result warns when X Ware did the resume, but it cannot know about a resume done in the Fusion window, so confirm with a screenshot.", schema: || schema(json!({ "keys": { "type": "array", "minItems": 1, "maxItems": 50, "items": { "type": "string" }, "description": "For example [\"alt+y\"] or [\"tab\", \"tab\", \"enter\"]." }, "pauseMs": { "type": "integer", "minimum": 0, "maximum": 2000, "default": 60, "description": "Pause after each key." } }), &["keys"]) },
    Tool { name: "vm_type", title: "Type text from outside the VM", description: "Type text on the VM's own keyboard from the host, for screens the agent cannot reach (secure desktop, sign-in screen). It sends US-layout key codes, so only characters on a US keyboard work and the guest's layout must be US; anything else is refused before a single key is sent. For normal typing use type_text, which sends real characters and confirms they arrived. Do not pass passwords through this tool: vm_login signs in without the password leaving the Mac's credential store.", schema: || schema(json!({ "text": { "type": "string", "minLength": 1, "maxLength": 500 } }), &["text"]) },
    Tool { name: "vm_login", title: "Sign in at the lock screen", description: "Sign the configured guest user in at the Windows lock or sign-in screen, for example after a reboot. X Ware reads the Windows PIN (if one is stored; that is what a Microsoft account usually signs in with) or else the password from the Mac's credential store and types it from outside the VM; it never appears in a tool argument or result. It types only on evidence that the sign-in screen is showing, so the secret cannot land in an open window: VMware reports the sign-in process, or the connected agent sees the lock screen, or you pass atSignInScreen true after looking with vm_screenshot. Without evidence it is refused with sign_in_unconfirmed, and with an open desktop with not_at_sign_in. Signing in with a PIN has not been measured yet. The user shown on that screen must be the configured one: look with vm_screenshot first. Afterwards it waits for the agent to call in (it does only if agent_install was run with autostart) and reports signedIn and agentConnected as measured. It also unlocks a locked session (measured: 6.5 s). One attempt per call; it does not retry a wrong password. After a suspend and resume the outside keyboard does not reach the guest (measured). Two cases: if X Ware did the resume, this is refused with host_keys_lost before typing; if a person resumed the VM in the Fusion window, X Ware cannot know, the keys are sent into nothing, and the result is signedIn false after the wait (never a false success, because signedIn is measured). Either way restart the guest (vm_stop, vm_start) and call it again.", schema: || schema(json!({ "waitForAgentMs": { "type": "integer", "minimum": 0, "maximum": 120000, "default": 45000 }, "atSignInScreen": { "type": "boolean", "default": false, "description": "Set only after vm_screenshot showed the lock or sign-in screen for the right user. Needed when X Ware cannot tell by itself (error sign_in_unconfirmed)." } }), &[]) },
    Tool { name: "snapshot_list", title: "List snapshots", description: "List the snapshot names of a virtual machine, running or not. Fast (measured 0.2 s).", schema: || schema(json!({}), &[]) },
    Tool { name: "snapshot_create", title: "Create snapshot", description: "Take a snapshot of a virtual machine in its current state. If the name is already taken nothing is created and the result says created false with reason name_taken, so that a name always means one snapshot. A running VM is snapshotted with its memory, so a revert returns to the running desktop; measured at 15 s for a 4 GB guest, and the guest agent stayed connected.", schema: || schema(snapshot_name(), &["name"]) },
    Tool { name: "snapshot_revert", title: "Revert to snapshot", description: "Put a virtual machine back to a snapshot. Everything that happened in the guest after it is gone, for every user of that VM, and this cannot be undone. Recorded before it is sent and never retried automatically. The result carries running, measured afterwards: call vm_start if it is false. If the call times out the outcome is unknown: read vm_state rather than reverting again. Measured on an unencrypted Linux VM: the revert took 0.7 s; a snapshot taken while the VM ran leaves the VM suspended (the result says so and what to do next), and taking that snapshot took almost 10 minutes on an external disk because the memory is saved, so prefer taking snapshots with the VM powered off. Not measured on an encrypted VM.", schema: || schema(snapshot_name(), &["name"]) },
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
/// 게스트 에이전트에게 넘길 인자: `vm` 은 맥 쪽 것이라 뺀다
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

pub fn call(server: &mut Server, name: &str, mut args: Value) -> Res<Output> {
    const POWER: Duration = Duration::from_secs(180);
    const SNAPSHOT: Duration = Duration::from_secs(300);
    match name {
        //#region 게스트 에이전트로 가는 것
        "desktop_info" | "windows" | "screenshot" | "observe" | "scene" | "wait_for" | "agent_bench" | "read_text" | "clipboard_get" | "clipboard_set" | "launch" | "file_list" | "record_start" | "record_stop" | "record_status" | "focus" | "click" | "hover" | "scroll" | "drag" | "type_text" | "press_key" | "window_set" | "sessions" | "release" => {
            let vm = resolve(&args)?;
            //#region Linux 게스트의 눈 — 게스트 안에는 글자 읽기도 접근성 나무도 없다. 화면을 받아 이 Mac 에서 글자를 읽고 번호를 붙인다
            if fusion::is_linux_guest(&vm.vmx) {
                // 번호 찍은 그림을 달라고 하면(marks) 그림을 다루는 detect 가 답한다: 글줄에 더해 윤곽으로 찾은 모양까지 번호를 붙인다
                if name == "scene" && args.get("marks").and_then(|v| v.as_bool()) == Some(true) {
                    return detect_targets(server, &vm, &args);
                }
                if name == "read_text" || name == "scene" {
                    return linux_eyes(server, name, &vm, &args);
                }
                // 글자가 나타나기를(사라지기를) 기다리는 조건: 게스트에는 접근성 나무가 없어 영영 맞지 않는다 — 화면의 글자를 읽어 판단한다
                if name == "wait_for" && args.get("text").is_some() {
                    return plain(linux_wait_text(server, &vm, &args)?);
                }
                // 창 제목은 화면에 보이는 글이다: 제목으로 기다리라는 것은 그 글을 읽으며 기다린다
                if name == "wait_for" && args.get("window").is_some() && args.get("process").is_none() {
                    let mut cond = args.clone();
                    cond["text"] = args["window"].clone();
                    let mut r = linux_wait_text(server, &vm, &cond)?;
                    r["by"] = "OCR on the Mac: the window title was looked for as visible text (GNOME does not expose the window list)".into();
                    return plain(r);
                }
                if name == "wait_for" && args.get("process").is_some() {
                    return Err(Fail::new("unsupported", "On a Linux guest wait_for cannot test a process: GNOME does not expose other programs' windows. Wait for visible text instead (text or window, read by OCR), or for the screen to settle (stable true). To wait for a program you start, put until { fresh: true } on the launch itself: that compares the screen before and after."));
                }
                resolve_host_targets(server, &vm.vmx, &mut args)?;
                //#region 손짓의 until 에 fresh·process·window 가 있으면(창 목록이 없어 게스트 안에서는 판단할 수 없다): 손짓 앞뒤의 화면을 견주어 「새 창이 떴다」를 본다
                if let Some(until) = args.get("until").filter(|u| u.get("text").is_none() && (u.get("fresh").and_then(|v| v.as_bool()) == Some(true) || u.get("process").is_some() || u.get("window").is_some())).cloned() {
                    if let Some(m) = args.as_object_mut() {
                        m.remove("until");
                    }
                    let before = small_look(server, &vm.vmx).ok();
                    let op = match name { "hover" => "move", "type_text" => "type", "press_key" => "key", other => other };
                    let mut result = server.agent_call(&vm.vmx, op, without_vm(args.clone()))?;
                    result["until"] = match (until.get("window").and_then(|v| v.as_str()), before) {
                        // 제목을 주었으면 그 글이 보일 때까지
                        (Some(title), _) => {
                            let mut cond = until.clone();
                            cond["text"] = title.into();
                            let mut r = linux_wait_text(server, &vm, &cond)?;
                            r["by"] = "OCR on the Mac: the window title was looked for as visible text".into();
                            r
                        }
                        (None, Some(b)) => linux_wait_new_window(server, &vm.vmx, &b, until.get("timeoutMs").and_then(|v| v.as_u64()).unwrap_or(10_000).min(120_000)),
                        (None, None) => json!({ "met": null, "note": "The screen could not be captured before the gesture, so there was nothing to compare with. Look with screenshot." }),
                    };
                    return plain(result);
                }
                //#endregion
                // 손짓의 until.text 도 같은 까닭으로 이 Mac 에서 기다린다: 손짓은 그대로 보내고, 끝난 뒤에 글자를 읽으며 기다린다
                if let Some(until) = args.get("until").filter(|u| u.get("text").is_some()).cloned() {
                    if let Some(m) = args.as_object_mut() {
                        m.remove("until");
                    }
                    let op = match name { "hover" => "move", "type_text" => "type", "press_key" => "key", other => other };
                    let mut result = server.agent_call(&vm.vmx, op, without_vm(args.clone()))?;
                    result["until"] = linux_wait_text(server, &vm, &until)?;
                    return plain(result);
                }
            } else {
                // 이 Mac 이 만든 scene(detect)의 번호는 Windows 게스트에서도 여기서 좌표로 푼다
                if args.get("scene").and_then(|v| v.as_u64()).map(|n| n >= 1_000_000).unwrap_or(false) {
                    resolve_host_targets(server, &vm.vmx, &mut args)?;
                }
            }
            //#endregion
            let op = match name {
                "desktop_info" => "info",
                "agent_bench" => "bench",
                "hover" => "move",
                "type_text" => "type",
                "press_key" => "key",
                other => other,
            };
            let mut result = match server.agent_call(&vm.vmx, op, without_vm(args.clone())) {
                // ★ 게스트 에이전트가 못 보는 화면(UAC 보안 바탕화면·잠금 화면)이거나 게스트 에이전트가 없을 때: 「보기」는 바깥에서 찍어서라도 답한다.
                //   모델이 무엇이 떠 있는지 **보고** 답하게 하려는 것이다 — 보지 않고 Yes 를 누르지 않는다
                Err(e) if name == "screenshot" && matches!(e.code.as_str(), "capture_failed" | "agent_not_connected" | "agent_not_installed") => {
                    let mut out = host_shot(&vm.vmx, args.get("maxWidth").and_then(|v| v.as_u64()).unwrap_or(1280)).map_err(|h| Fail::new(&e.code, format!("{} The host capture failed too: {}", e.message, h.message)))?;
                    if let Some(m) = out.result.as_object_mut() {
                        m.insert("agentCould".into(), false.into());
                        m.insert("agentError".into(), e.code.clone().into());
                        m.insert("note".into(), if e.code == "capture_failed" && fusion::is_linux_guest(&vm.vmx) {
                            "This Linux guest's agent cannot capture the screen (Wayland), so the picture was taken from the Mac. It is the WHOLE screen at full size (region, window and maxWidth were ignored): its pixels are the guest's pixels, so use positions read off it directly. The agent's mouse and keyboard work normally."
                        } else if e.code == "capture_failed" {
                            "The agent could not capture, which happens on a secure desktop: a UAC prompt or the lock screen. This picture was taken from outside the VM and is the WHOLE screen (region and window were ignored). The agent's mouse and keyboard do not reach that screen: use vm_key (alt+y / alt+n on a UAC prompt) or vm_login at the sign-in screen."
                        } else {
                            "The agent is not connected, so this picture was taken from outside the VM and is the WHOLE screen. If it shows the sign-in screen use vm_login; if it shows the desktop run agent_install."
                        }.into());
                    }
                    return Ok(out);
                }
                r => r?,
            };
            // 게스트 에이전트가 그림을 실었으면(스크린샷·번호 그린 장면·손짓 뒤의 조각) 꺼내어 그림으로 붙인다
            let image = result.as_object_mut().and_then(|m| m.remove("data")).and_then(|d| d.as_str().map(|s| ("image/jpeg".to_string(), s.to_string())));
            if name == "screenshot" && image.is_none() {
                return Err(Fail::new("agent_protocol", "The agent returned a screenshot without image data."));
            }
            Ok(Output { result, image })
        }
        //#endregion

        "agent_install" => install(server, &args),
        "doctor" => doctor(server, &args),

        //#region 파일 주고받기 — 게스트 에이전트의 줄을 타고 조각으로
        "file_put" => {
            let vm = resolve(&args)?;
            let (host, guest) = (str_arg(&args, "hostPath")?, str_arg(&args, "guestPath")?);
            let bytes = std::fs::read(host).map_err(|e| Fail::new("host_file_failed", format!("reading {host} on the Mac: {e}")))?;
            let started = std::time::Instant::now();
            // 게스트 에이전트가 받는 한 줄은 1MiB 까지다 — base64 로 부풀어도 넘지 않는 크기로 자른다
            const CHUNK: usize = 512 * 1024;
            let mut size = 0;
            let mut chunks = bytes.chunks(CHUNK).peekable();
            let mut first = true;
            while first || chunks.peek().is_some() {
                let part = chunks.next().unwrap_or(&[]);
                let r = server.agent_call(&vm.vmx, "file_write", json!({ "path": guest, "data": base64(part), "append": !first }))?;
                size = r.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                first = false;
            }
            if size != bytes.len() as u64 {
                return Err(Fail::new("file_failed", format!("The guest holds {size} bytes of {guest} but {} were sent.", bytes.len())));
            }
            plain(json!({ "guestPath": guest, "bytes": size, "elapsedMs": started.elapsed().as_millis() as u64 }))
        }
        "file_get" => {
            let vm = resolve(&args)?;
            let (guest, host) = (str_arg(&args, "guestPath")?, str_arg(&args, "hostPath")?);
            let started = std::time::Instant::now();
            let mut all: Vec<u8> = Vec::new();
            loop {
                let r = server.agent_call(&vm.vmx, "file_read", json!({ "path": guest, "offset": all.len(), "maxBytes": 2 * 1024 * 1024 }))?;
                let part = r.get("data").and_then(|d| d.as_str()).and_then(unbase64).ok_or_else(|| Fail::new("agent_protocol", "The agent returned a file chunk without data."))?;
                let got = part.len();
                all.extend(part);
                if r.get("eof").and_then(|v| v.as_bool()).unwrap_or(true) || got == 0 {
                    break;
                }
            }
            if let Some(parent) = std::path::Path::new(host).parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            std::fs::write(host, &all).map_err(|e| Fail::new("host_file_failed", format!("writing {host} on the Mac: {e}")))?;
            plain(json!({ "hostPath": host, "bytes": all.len(), "elapsedMs": started.elapsed().as_millis() as u64 }))
        }
        //#endregion

        //#region vmrun 으로 가는 것
        "host_status" => {
            let c = creds::read(None);
            let running = fusion::running();
            let vms: Vec<Value> = fusion::inventory()
                .into_iter()
                .map(|v| {
                    // 자격 증명은 VM 마다 따로다. 값이 아니라 출처 이름만 싣는다
                    let vc = creds::read(Some(&v.vmx));
                    json!({
                        "vmx": v.vmx, "displayName": v.display_name, "present": v.present,
                        "running": running.as_ref().ok().map(|r| r.contains(&v.vmx)),
                        "vmKey": store::vm_key(&v.vmx),
                        "agentTokenPresent": agent::token(&v.vmx).is_some(),
                        "guestOS": fusion::vmx_value(&v.vmx, "guestOS"),
                        "credentials": { "guest": vc.guest_source, "pin": vc.pin_source, "encryption": vc.encryption_source },
                    })
                })
                .collect();
            let mut out = Map::new();
            out.insert("fusion".into(), json!({ "installed": std::path::Path::new(fusion::FUSION_APP).exists(), "version": fusion::fusion_version(), "vmrunPath": fusion::VMRUN, "vmrunVersion": fusion::vmrun_version() }));
            out.insert("vms".into(), vms.into());
            if let Err(e) = &running {
                out.insert("runningUnknown".into(), format!("{}: {}", e.code, e.message).into());
            }
            out.insert("credentials".into(), json!({ "guest": c.guest_source, "pin": c.pin_source, "encryption": c.encryption_source }));
            out.insert("session".into(), server.session.clone().into());
            // 허브가 지금 쥐고 있는 게스트 에이전트 연결들 — vm 은 위 vmKey 와 맞댄다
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
            // 창이 있는가(도는 VM 만). 알 수 없으면 null
            out.insert("window".into(), if matches!(running, Ok(true)) { fusion::has_window(&vm.vmx).map(Value::from).unwrap_or(Value::Null) } else { Value::Null });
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
            // gui 를 말하지 않으면 사용자가 앱에서 정한 시작 방식을 따른다(기본: 창과 함께)
            start_vm(&vm.vmx, args.get("gui").and_then(|v| v.as_bool()).unwrap_or_else(store::start_with_window))
        }
        "detect" => {
            let vm = resolve(&args)?;
            detect_targets(server, &vm, &args)
        }
        "text_locate" => {
            let vm = resolve(&args)?;
            let started = std::time::Instant::now();
            let found = locate_text(server, &vm, str_arg(&args, "query")?, args.get("region").filter(|r| r.is_object()), args.get("exact").and_then(|v| v.as_bool()).unwrap_or(false), args.get("loose").and_then(|v| v.as_bool()).unwrap_or(false))?;
            plain(json!({ "matches": found.iter().map(|m| m.json()).collect::<Vec<_>>(), "count": found.len(), "readBy": "OCR on the Mac", "elapsedMs": started.elapsed().as_millis() as u64,
                "note": if found.is_empty() { Value::from("Not found. OCR can misread a word: try a shorter, plainer piece of the text, or look with screenshot.") } else { Value::from("start is the left edge of the first character and end the right edge of the last, at the middle height of the line, in screen pixels.") } }))
        }
        "select_text" => {
            let vm = resolve(&args)?;
            plain(select_text(server, &vm, &args)?)
        }
        "fill" => {
            let vm = resolve(&args)?;
            plain(fill_fields(server, &vm, &args)?)
        }
        "paste_text" => {
            let vm = resolve(&args)?;
            let (r, _) = paste_into_guest(server, &vm.vmx, str_arg(&args, "text")?, args.get("terminal").and_then(|v| v.as_bool()).unwrap_or(false), args.get("restoreClipboard").and_then(|v| v.as_bool()).unwrap_or(true), args.get("settleMs").and_then(|v| v.as_u64()))?;
            plain(r)
        }
        "vm_show_window" => {
            let vm = resolve(&args)?;
            if !fusion::is_running(&vm.vmx)? {
                return start_vm(&vm.vmx, true);
            }
            let open = |vmx: &str| std::process::Command::new("/usr/bin/open").args(["-a", fusion::FUSION_APP, vmx]).status().map(|s| s.success()).unwrap_or(false);
            if fusion::has_window(&vm.vmx) == Some(true) {
                return plain(json!({ "window": true, "restarted": false, "broughtToFront": open(&vm.vmx), "note": "Asked VMware Fusion to show this VM. If its window was closed with \"Run in Background\", Fusion does not bring it back this way (measured): open Window > Virtual Machine Library in VMware Fusion and double-click the VM." }));
            }
            // 창 없이 도는 VM 에는 창을 붙일 수 없다(실측: Fusion 을 다시 열어도, vmx 를 열어도 붙지 않았다) — 껐다 켜야 한다
            if !args.get("restart").and_then(|v| v.as_bool()).unwrap_or(false) {
                return Err(Fail::new("restart_required", "This virtual machine runs without a window, and a window cannot be attached to a running one (measured). Pass restart: true to shut the guest down and start it again with a window: unsaved work in the guest is lost, and after the boot it stops at the sign-in screen."));
            }
            store::journal("vm_show_window", &vm.vmx, "restart", "sent");
            call(server, "vm_stop", json!({ "vm": vm.vmx, "mode": "soft" }))?;
            let mut out = start_vm(&vm.vmx, true)?;
            if let Some(m) = out.result.as_object_mut() {
                m.insert("restarted".into(), true.into());
            }
            Ok(out)
        }
        "vm_stop" => {
            let vm = resolve(&args)?;
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("soft");
            if mode != "soft" && mode != "hard" {
                return Err(Fail::new("bad_args", "mode must be soft or hard."));
            }
            //#region 리눅스 게스트의 정상 종료 — VMware Tools 가 없으면 vmrun 의 soft 는 답 없이 멎는다(실측 180초). 에이전트에게 종료를 시킨다
            if mode == "soft" && fusion::is_linux_guest(&vm.vmx) {
                if !fusion::is_running(&vm.vmx)? {
                    return plain(json!({ "mode": mode, "running": false, "alreadyOff": true }));
                }
                if !agent_here_soon(server, &vm.vmx) {
                    return Err(Fail::new("soft_stop_unavailable", "This Linux guest has no connected agent, and without VMware Tools VMware cannot ask it to shut down (vmrun waits without an answer). Shut it down from inside the guest, or call vm_stop with mode hard (a power-off: unsaved work in the guest is lost)."));
                }
                let started = std::time::Instant::now();
                // 실측(2026-11-28, Ubuntu 26.04): `systemctl poweroff` 는 저장하지 않은 문서가 있는 앱이 막으면 아무 일도 하지 않고,
                //   `-i` 는 관리자 인증을 요구해 조용히 실패했다. GNOME 의 종료 요청은 60초 카운트다운 창을 띄운 뒤 끈다
                store::journal("vm_stop", &vm.vmx, "soft (agent: gnome-session-quit --power-off)", "sent");
                let by = match server.agent_call(&vm.vmx, "launch", json!({ "path": "gnome-session-quit", "args": "--power-off" })) {
                    Ok(_) => "gnome-session-quit --power-off (GNOME shows a 60 s countdown, then powers off)",
                    Err(e) if e.code == "not_found" => {
                        server.agent_call(&vm.vmx, "launch", json!({ "path": "systemctl", "args": "poweroff" }))?;
                        "systemctl poweroff"
                    }
                    Err(e) => return Err(e),
                };
                let mut running = true;
                while started.elapsed() < Duration::from_secs(150) {
                    std::thread::sleep(Duration::from_secs(2));
                    if !fusion::is_running(&vm.vmx).unwrap_or(true) {
                        running = false;
                        break;
                    }
                }
                store::journal("vm_stop", &vm.vmx, "soft", if running { "unknown" } else { "ok" });
                return plain(json!({ "mode": mode, "by": format!("guest agent: {by}"), "running": running, "elapsedMs": started.elapsed().as_millis() as u64, "note": if running { Value::from("The guest was asked to shut down but is still running after 150 s: an app may be refusing to quit. Look with screenshot, or use mode hard.") } else { Value::Null } }));
            }
            //#endregion
            let c = irreversible("vm_stop", &vm.vmx, mode, || fusion::vmrun(&["stop", &vm.vmx, mode], false, POWER))?;
            plain(json!({ "mode": mode, "running": fusion::is_running(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "vm_suspend" => {
            let vm = resolve(&args)?;
            // 실측(2026-11-28): Ubuntu 26.04 ARM 게스트는 일시 중지 뒤 재개에서 깨어나지 못했다(두 번: 검은 화면, 멈춘 화면·ping 무응답)
            if fusion::is_linux_guest(&vm.vmx) && args.get("force").and_then(|v| v.as_bool()) != Some(true) {
                return Err(Fail::new("suspend_unsafe", "Suspending this Linux guest is refused: measured on Ubuntu 26.04 (ARM, VMware Fusion 26), a suspended guest did not come back on resume (frozen display, no network) and had to be powered off. Use vm_stop instead, or pass force true to suspend anyway."));
            }
            let c = fusion::vmrun(&["suspend", &vm.vmx], false, POWER)?;
            plain(json!({ "running": fusion::is_running(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "vm_screenshot" => {
            let vm = resolve(&args)?;
            // text: 그림의 글줄을 이 Mac 에서 읽어 함께 싣는다 — 에이전트가 볼 수 없는 화면(로그인·잠금·UAC)에서 무엇이 떠 있는지 글로 알 수 있게.
            //   그 화면에는 바깥에서 마우스를 보낼 길이 없다(재어 확인). 좌표는 키보드로 고를 때의 참고다
            if args.get("text").and_then(|v| v.as_bool()) == Some(true) {
                let mut out = host_shot(&vm.vmx, 8000)?;
                if let Some((_, data)) = &out.image {
                    let (iw, ih) = (out.result["image"]["w"].as_f64().unwrap_or(0.0), out.result["image"]["h"].as_f64().unwrap_or(0.0));
                    let scale = out.result["screenPxPerImagePx"].as_f64().unwrap_or(1.0);
                    let languages = ["ko-KR", "en-US"];
                    let options = xware_host::ocr::Options::default();
                    let lines = match xware_host::ocr::read_base64(data, iw, ih, &languages, &options) {
                        Ok(l) => l,
                        Err(first) => ocr_in_child(data, iw, ih, &languages, &options).map_err(|_| first)?,
                    };
                    out.result["lineColumns"] = json!(["text", "x", "y", "w", "h", "confidence"]);
                    out.result["lines"] = lines.iter().map(|l| json!([l.text, ((l.rect.0 + l.rect.2 / 2.0) * scale).round() as i64, ((l.rect.1 + l.rect.3 / 2.0) * scale).round() as i64, (l.rect.2 * scale).round() as i64, (l.rect.3 * scale).round() as i64, (l.confidence as f64 * 100.0).round() / 100.0])).collect::<Vec<_>>().into();
                    out.result["textNote"] = "Read by OCR on the Mac. On a sign-in, lock or UAC screen nothing can click from outside: use vm_key and vm_type (Tab, Enter, alt+y, alt+n).".into();
                }
                return Ok(out);
            }
            host_shot(&vm.vmx, args.get("maxWidth").and_then(|v| v.as_u64()).unwrap_or(1280))
        }
        "vm_key" => {
            let vm = resolve(&args)?;
            let combos: Vec<(u8, u8)> = args.get("keys").and_then(|v| v.as_array()).ok_or_else(|| Fail::new("bad_args", "keys is required."))?.iter().map(|k| mks::parse_combo(k.as_str().unwrap_or(""))).collect::<Res<Vec<_>>>()?;
            let pause = Duration::from_millis(args.get("pauseMs").and_then(|v| v.as_u64()).unwrap_or(60).min(2000));
            let started = std::time::Instant::now();
            for (i, (usage, mods)) in combos.iter().enumerate() {
                mks::key(&vm.vmx, *usage, *mods).map_err(|e| Fail::new(&e.code, format!("Stopped at key {} of {} (the ones before it were sent): {}", i + 1, combos.len(), e.message)))?;
                std::thread::sleep(pause);
            }
            plain(json!({ "sent": combos.len(), "elapsedMs": started.elapsed().as_millis() as u64, "path": "host keyboard (vmcli)", "note": host_keys_note(&vm.vmx, "Sent, not confirmed: this path cannot see. Look at the screen.") }))
        }
        "vm_type" => {
            let vm = resolve(&args)?;
            let started = std::time::Instant::now();
            let n = mks::type_text(&vm.vmx, str_arg(&args, "text")?)?;
            plain(json!({ "typedKeys": n, "elapsedMs": started.elapsed().as_millis() as u64, "path": "host keyboard (vmcli), US layout", "note": host_keys_note(&vm.vmx, "Sent, not confirmed: this path cannot see. Look at the screen.") }))
        }
        "vm_login" => login(server, &args),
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
            // vmcli 가 먼저다(암호화된 VM 에서 vmrun snapshot 이 인증 오류로 실패했다 — 실측). 안 되면 vmrun
            let c = match mks::snapshot_take(&vm.vmx, name) {
                Ok(c) => c,
                Err(_) => fusion::vmrun(&["snapshot", &vm.vmx, name], false, SNAPSHOT)?,
            };
            plain(json!({ "created": true, "name": name, "snapshots": fusion::snapshots(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        "snapshot_revert" => {
            let vm = resolve(&args)?;
            let name = str_arg(&args, "name")?;
            let c = irreversible("snapshot_revert", &vm.vmx, name, || mks::snapshot_revert(&vm.vmx, name).or_else(|e| if e.code == "snapshot_not_found" || e.code == "snapshot_ambiguous" { Err(e) } else { fusion::vmrun(&["revertToSnapshot", &vm.vmx, name], false, SNAPSHOT) }))?;
            // 실측(2026-11-28, Ubuntu 26.04 ARM): 되돌리기는 0.7초. 켜진 채 찍은 스냅샷이면 VM 은 「일시 중지」로 남고, vm_start 가 그 메모리 상태를 재개한다.
            //   그 리눅스 게스트는 재개에서 깨어나지 못했다(화면 멈춤, ping 무응답) — 전원을 껐다 켜니 디스크는 스냅샷 시점이었다
            let suspended = fusion::is_suspended(&vm.vmx);
            let note = if suspended && fusion::is_linux_guest(&vm.vmx) {
                Value::from("The snapshot was taken while the VM was running, so the VM is now suspended at that moment. On a Linux guest do not resume it: measured on Ubuntu 26.04 (ARM), the resumed guest was frozen (display stuck, no network). Call vm_stop with mode hard, then vm_start: the disk is at the snapshot and the guest boots normally.")
            } else if suspended {
                Value::from("The snapshot was taken while the VM was running, so the VM is now suspended at that moment: vm_start resumes it. After a resume the outside keyboard (vm_key, vm_type, vm_login) does not reach the guest until the guest is restarted.")
            } else {
                Value::Null
            };
            plain(json!({ "reverted": true, "name": name, "running": fusion::is_running(&vm.vmx).ok(), "suspended": suspended, "elapsedMs": c.elapsed_ms, "note": note }))
        }
        "snapshot_delete" => {
            let vm = resolve(&args)?;
            let name = str_arg(&args, "name")?;
            let c = irreversible("snapshot_delete", &vm.vmx, name, || mks::snapshot_delete(&vm.vmx, name).or_else(|e| if e.code == "snapshot_not_found" || e.code == "snapshot_ambiguous" { Err(e) } else { fusion::vmrun(&["deleteSnapshot", &vm.vmx, name], false, SNAPSHOT) }))?;
            plain(json!({ "deleted": true, "name": name, "snapshots": fusion::snapshots(&vm.vmx).ok(), "elapsedMs": c.elapsed_ms }))
        }
        //#endregion
        other => Err(Fail::new("unknown_tool", format!("No tool named {other}."))),
    }
}

//#region doctor — 무엇이 모자란지, 어떻게 채우는지, 할 수 있는 것은 스스로
const KEYCHAIN_HOW: &str = "Passwords must not pass through the AI agent. The user stores them once in the macOS keychain, either in the X Ware app (Credentials) or by typing these in a terminal (each prompts for the value; in Claude Code prefix the line with ! to run it in the session):";

fn check(id: &str, title: &str, status: &str, found: impl Into<String>) -> Value {
    json!({ "id": id, "title": title, "status": status, "found": found.into() })
}
fn with_fix(mut c: Value, who: &str, steps: &[String]) -> Value {
    c["fix"] = json!({ "by": who, "steps": steps });
    c
}

fn doctor(server: &mut Server, args: &Value) -> Res<Output> {
    let fix = args.get("fix").and_then(|v| v.as_bool()).unwrap_or(false);
    let started = std::time::Instant::now();
    let mut did: Vec<Value> = Vec::new();
    let mut checks = doctor_pass(server, args, fix, &mut did);
    // 고친 것이 있으면 처음부터 다시 잰다 — 고쳤다고 된 것이 아니다
    if !did.is_empty() {
        checks = doctor_pass(server, args, false, &mut Vec::new());
    }
    let blocking: Vec<&Value> = checks.iter().filter(|c| c["status"] == "fail").collect();
    let ready = blocking.is_empty() && checks.iter().any(|c| c["id"] == "agent" && c["status"] == "ok");
    let auto: Vec<&str> = checks.iter().filter(|c| c["status"] == "fail" && c["fix"]["by"] == "doctor").filter_map(|c| c["title"].as_str()).collect();
    let next = if ready {
        "Everything is ready. Use scene, click, type_text and the other desktop tools.".to_string()
    } else if !fix && !auto.is_empty() && blocking.first().map(|c| c["fix"]["by"] == "doctor").unwrap_or(false) {
        format!("Call doctor again with fix true: it can do these by itself: {}.", auto.join("; "))
    } else {
        match blocking.first() {
            Some(c) => format!("{}: {}", c["title"].as_str().unwrap_or(""), c["fix"]["steps"].as_array().map(|s| s.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default()),
            None => "No blocking problem was found, but the guest agent is not confirmed. Try desktop_info.".to_string(),
        }
    };
    plain(json!({ "ready": ready, "next": next, "fixed": did, "checks": checks, "elapsedMs": started.elapsed().as_millis() as u64,
        "legend": "status ok / warn (works, with a caveat) / fail (blocks) / skipped (depends on an earlier fail). fix.by is doctor (fix true does it), user (a person must), or agent (you can run the steps)." }))
}

fn doctor_pass(server: &mut Server, args: &Value, fix: bool, did: &mut Vec<Value>) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let skip = |out: &mut Vec<Value>, items: &[(&str, &str)], why: &str| {
        for (id, title) in items {
            out.push(check(id, title, "skipped", why));
        }
    };
    const REST: &[(&str, &str)] = &[("vm", "Virtual machine"), ("credentials", "Credentials"), ("power", "VM running"), ("tools", "VMware Tools in the guest"), ("signin", "Signed in to the guest desktop"), ("agent", "Guest agent connected")];

    //#region 1. VMware Fusion
    // 시험 이음새: `XWARE_TEST_FUSION_APP` 이 있으면 그 경로로 「설치되었는가」를 잰다(Fusion 을 지우지 않고 미설치 화면을 보려는 것).
    // `XWARE_TEST_TOOLS_STATE` 는 VMware Tools 상태를 대신한다. 둘 다 doctor 의 판정에만 닿고 다른 도구는 건드리지 않는다
    let installed = match std::env::var("XWARE_TEST_FUSION_APP") {
        Ok(p) => std::path::Path::new(&p).exists(),
        Err(_) => std::path::Path::new(fusion::FUSION_APP).exists() && std::path::Path::new(fusion::VMRUN).exists(),
    };
    if !installed {
        out.push(with_fix(check("fusion", "VMware Fusion", "fail", "Not installed: /Applications/VMware Fusion.app is missing."), "user", &[
            "1. Install VMware Fusion (free for personal use): download it from https://www.vmware.com/products/desktop-hypervisor/workstation-and-fusion (the download needs a free Broadcom account; there is no Homebrew cask for it).".into(),
            "2. Open VMware Fusion once and accept the license and the macOS permission prompts.".into(),
            "3. Call doctor again.".into(),
        ]));
        skip(&mut out, REST, "Needs VMware Fusion first.");
        return out;
    }
    out.push(check("fusion", "VMware Fusion", "ok", format!("Installed, version {}. vmcli {}.", fusion::fusion_version().unwrap_or_else(|| "unknown".into()), if std::path::Path::new(mks::VMCLI).exists() { "present (UAC and sign-in screens can be handled)" } else { "MISSING (UAC and sign-in screens cannot be handled)" })));
    //#endregion

    //#region 2. 가상 머신
    let all = fusion::inventory();
    let vm = match resolve(args) {
        Ok(vm) => vm,
        Err(e) => {
            let steps: Vec<String> = if all.is_empty() {
                vec![
                    "1. In VMware Fusion choose File > New…, then \"Get Windows from Microsoft\" (Fusion downloads Windows 11 for Arm on Apple silicon), and finish Windows setup.".into(),
                    "2. Give the Windows user a password (an account without one cannot be driven by vmrun).".into(),
                    "3. Install VMware Tools in it: menu Virtual Machine > Install VMware Tools, then run setup inside Windows and restart.".into(),
                    "4. Keep the network on NAT (the default: \"Share with my Mac\").".into(),
                    "5. Call doctor again.".into(),
                ]
            } else if e.code == "vm_ambiguous" {
                vec![format!("Pass vm to doctor and to every tool. The library holds: {}.", all.iter().map(|v| format!("{:?}", v.display_name)).collect::<Vec<_>>().join(", "))]
            } else {
                vec!["If the virtual machine lives on an external disk, connect and mount that disk, then call doctor again.".into()]
            };
            out.push(with_fix(check("vm", "Virtual machine", "fail", e.message), if e.code == "vm_ambiguous" { "agent" } else { "user" }, &steps));
            skip(&mut out, &REST[1..], "Needs a virtual machine first.");
            return out;
        }
    };
    let guest_os = fusion::vmx_value(&vm.vmx, "guestOS").unwrap_or_default();
    let network = fusion::vmx_value(&vm.vmx, "ethernet0.connectionType").unwrap_or_default();
    if fusion::is_linux_guest(&vm.vmx) {
        out.push(check("vm", "Virtual machine", if network == "bridged" { "warn" } else { "ok" }, format!("{:?} ({guest_os}, network {network}). Linux guest: the agent sends the mouse and keyboard through the GNOME remote desktop interface (Wayland) or X11, and the screen is captured from this Mac.", vm.display_name)));
        doctor_linux(server, args, fix, did, &vm, &mut out);
        return out;
    }
    if !guest_os.to_lowercase().contains("windows") {
        let mut c = with_fix(check("vm", "Virtual machine", "fail", format!("{:?} runs {guest_os}, and X Ware has a guest agent for Windows only so far.", vm.display_name)), "user", &["Use a Windows virtual machine for the desktop tools. For this one the host-side tools still work: vm_start, vm_stop, vm_suspend, vm_screenshot, vm_key, vm_type and the snapshot tools.".into()]);
        // 화면이 「고장」이 아니라 「아직 지원하지 않는 게스트」로 말할 수 있게
        c["unsupportedOs"] = true.into();
        out.push(c);
        skip(&mut out, &REST[1..], "No guest agent for this operating system.");
        return out;
    }
    let mut c = check("vm", "Virtual machine", if network == "bridged" { "fail" } else { "ok" }, format!("{:?} ({guest_os}, network {network}{}).", vm.display_name, if fusion::is_encrypted(&vm.vmx) { ", encrypted" } else { "" }));
    if network == "bridged" {
        c = with_fix(c, "user", &["Bridged networking is not supported yet: in VMware Fusion open Virtual Machine > Settings > Network Adapter and choose \"Share with my Mac\" (NAT).".into()]);
    }
    out.push(c);
    //#endregion

    //#region 3. 자격 증명
    let cr = creds::read(Some(&vm.vmx));
    // 필요한 것: (암호화된 VM 이면) 암호화 비밀번호, 그리고 로그인 화면에서 칠 것 하나 — Windows PIN 이나 비밀번호.
    // 사용자 이름+비밀번호가 있고 VMware 가 받아 주면 vmrun 으로 설치·점검한다. 없거나 거절당하면(예: PIN 으로 들어가는
    // Microsoft 계정) 키보드로 한다 — 그래서 PIN 만 있어도 된다
    let mut missing: Vec<String> = Vec::new();
    // 화면이 「무엇이 비었는지」를 정확히 말할 수 있게 이름도 따로 싣는다
    let mut missing_ids: Vec<&str> = Vec::new();
    if fusion::is_encrypted(&vm.vmx) && cr.encryption_pass.is_none() {
        missing_ids.push("encryption");
        missing.push("security add-generic-password -U -s xware -a encryption-pass -w    (the VM's encryption password)".into());
    }
    if cr.guest_pin.is_none() && cr.guest_pass.is_none() {
        missing_ids.push("pin_or_pass");
        missing.push("One of these, whichever the Windows sign-in screen asks for: security add-generic-password -U -s xware -a guest-pin -w    (the Windows PIN; enough for a Microsoft account that signs in with a PIN)   or   security add-generic-password -U -s xware -a guest-pass -w  together with  security add-generic-password -U -s xware -a guest-user -w    (a Windows user name and password)".into());
    } else if cr.guest_pass.is_some() && cr.guest_user.is_none() && cr.guest_pin.is_none() {
        missing_ids.push("user");
        missing.push("security add-generic-password -U -s xware -a guest-user -w    (the Windows user name)".into());
    }
    if !missing.is_empty() {
        let mut steps = vec![KEYCHAIN_HOW.to_string()];
        steps.extend(missing);
        steps.push("Then call doctor again.".into());
        let mut c = check("credentials", "Credentials", "fail", format!("Missing: {}. Guest account source: {}; PIN source: {}; encryption password source: {}.", missing_ids.join(", "), cr.guest_source, cr.pin_source, cr.encryption_source));
        c["missing"] = json!(missing_ids);
        out.push(with_fix(c, "user", &steps));
        skip(&mut out, &REST[2..], "Needs the credentials first.");
        return out;
    }
    let access = fusion::guest_access(&vm.vmx);
    let mut c = check("credentials", "Credentials", "ok", format!("Guest account from {}; PIN from {}; encryption password from {}. Values are never shown. Guest access: {}.", cr.guest_source, cr.pin_source, cr.encryption_source,
        if access { "through VMware with the stored account" } else if fusion::account_rejected(&vm.vmx) { "through the keyboard (VMware rejected the stored user name and password; they are not retried until they change)" } else { "through the keyboard (no Windows user name and password stored)" }));
    c["guestAccess"] = json!(if access { "vmrun" } else { "keyboard" });
    out.push(c);
    //#endregion

    //#region 4. 전원
    let mut running = fusion::is_running(&vm.vmx).unwrap_or(false);
    // 꺼져 있던 것을 우리가 켰으면 지금 화면은 로그인 화면이다(자동 로그인이면 에이전트가 붙는다) — PIN 을 칠 증거로 쓴다
    let mut cold_started = false;
    let was_suspended = fusion::is_suspended(&vm.vmx);
    if !running && fix {
        let r = start_vm(&vm.vmx, store::start_with_window());
        did.push(json!({ "did": "started the virtual machine", "ok": r.is_ok(), "detail": r.as_ref().err().map(|e| e.message.clone()) }));
        running = fusion::is_running(&vm.vmx).unwrap_or(false);
        cold_started = running && !was_suspended;
        if running {
            // 부팅해서 로그인 화면이 설 때까지
            for _ in 0..40 {
                if fusion::vmrun(&["checkToolsState", &vm.vmx], false, Duration::from_secs(20)).map(|c| c.stdout.trim() == "running").unwrap_or(false) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            std::thread::sleep(Duration::from_secs(6));
        }
    }
    if !running {
        out.push(with_fix(check("power", "VM running", "fail", if fusion::is_suspended(&vm.vmx) { "Suspended." } else { "Powered off." }), "doctor", &["doctor with fix true starts it (or call vm_start).".into()]));
        skip(&mut out, &REST[3..], "Needs the VM running first.");
        return out;
    }
    out.push(check("power", "VM running", "ok", "Running."));
    //#endregion

    //#region 5. VMware Tools
    let tools_state = || std::env::var("XWARE_TEST_TOOLS_STATE").unwrap_or_else(|_| fusion::vmrun(&["checkToolsState", &vm.vmx], false, Duration::from_secs(30)).map(|c| c.stdout.trim().to_string()).unwrap_or_else(|e| e.message));
    let tools_forced = std::env::var("XWARE_TEST_TOOLS_STATE").is_ok();
    let mut tools = tools_state();
    // 고치는 중이면 부팅을 기다린다: 방금 켠(또는 다른 곳에서 방금 다시 시작한) 게스트는 Tools 가 뜨기까지 수십 초가 걸린다.
    // 실측(2026-11-28): 창과 함께 다시 시작한 직후의 doctor fix 가 여기서 곧바로 실패로 끝났다
    if fix && !tools_forced {
        for _ in 0..30 {
            if tools == "running" || agent_here(server, &vm.vmx) {
                break;
            }
            std::thread::sleep(Duration::from_secs(3));
            tools = tools_state();
        }
    }
    // 허브가 방금 떴으면 도는 에이전트가 아직 다시 걸지 않았을 수 있다(5초 안에 건다) — 섣불리 「끊겼다」고 하지 않는다
    let mut connected = agent_here(server, &vm.vmx);
    for _ in 0..14 {
        if connected || agent::token(&vm.vmx).is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        connected = agent_here(server, &vm.vmx);
    }
    if tools != "running" && (!connected || tools_forced) {
        out.push(with_fix(check("tools", "VMware Tools in the guest", "fail", format!("State: {tools}. Installing the agent and signing in need VMware Tools.")), "user", &[
            "If Windows is still booting, wait a minute and call doctor again.".into(),
            "Otherwise install VMware Tools: in VMware Fusion choose Virtual Machine > Install VMware Tools, run setup inside Windows, restart the guest.".into(),
        ]));
        skip(&mut out, &REST[4..], "Needs VMware Tools first.");
        return out;
    }
    out.push(check("tools", "VMware Tools in the guest", if tools == "running" { "ok" } else { "warn" }, format!("State: {tools}.")));
    //#endregion

    //#region 6. 로그인과 에이전트
    let mut connected = connected;
    let mut at_sign_in = None;
    let desktop_confirmed = args.get("desktopShowing").and_then(|v| v.as_bool()) == Some(true);
    if !connected {
        // 게스트 계정으로 물을 수 있을 때만 묻는다. 거절당하면 fusion 이 적어 두고 다시 묻지 않는다(20초마다 로그인 실패를 쌓지 않게)
        if fusion::guest_access(&vm.vmx) {
            if let Ok(list) = guest_processes(&vm.vmx) {
                let has = |n: &str| list.iter().any(|p| p.contains(n));
                at_sign_in = Some(has("logonui.exe") || !has("explorer.exe"));
            }
        }
        // 물을 수 없을 때: 우리가 방금 꺼진 VM 을 켰으면 로그인 화면이다
        if fix && !desktop_confirmed && (at_sign_in == Some(true) || (at_sign_in.is_none() && cold_started)) {
            let r = login(server, &json!({ "vm": vm.vmx, "waitForAgentMs": 60000, "atSignInScreen": cold_started }));
            did.push(json!({ "did": "signed in at the Windows sign-in screen", "ok": r.as_ref().map(|o| o.result["signedIn"] == true).unwrap_or(false), "measured": r.as_ref().map(|o| !o.result["signedIn"].is_null()).unwrap_or(true), "detail": r.as_ref().err().map(|e| e.message.clone()) }));
            connected = agent_here(server, &vm.vmx);
            if fusion::guest_access(&vm.vmx) {
                at_sign_in = guest_processes(&vm.vmx).ok().map(|list| list.iter().any(|p| p.contains("logonui.exe")) || !list.iter().any(|p| p.contains("explorer.exe")));
            }
        }
    } else if agent_sees_lock(server, &vm.vmx) == Some(true) {
        // 에이전트는 붙어 있지만 세션이 잠겼다 — 붙어 있다고 쓸 수 있는 것이 아니다
        if fix {
            let r = login(server, &json!({ "vm": vm.vmx, "waitForAgentMs": 30000 }));
            did.push(json!({ "did": "unlocked the Windows session", "ok": r.as_ref().map(|o| o.result["signedIn"] == true).unwrap_or(false), "detail": r.as_ref().err().map(|e| e.message.clone()) }));
        }
        if agent_sees_lock(server, &vm.vmx) == Some(true) {
            out.push(with_fix(check("signin", "Signed in to the guest desktop", "fail", "The Windows session is locked."), "doctor", &["doctor with fix true unlocks it with the stored PIN or password (or call vm_login).".into()]));
            skip(&mut out, &REST[5..], "Needs an unlocked desktop first.");
            return out;
        }
    }
    if at_sign_in == Some(true) && !connected {
        out.push(with_fix(check("signin", "Signed in to the guest desktop", "fail", "Windows is at the lock or sign-in screen; nobody is signed in, so there is no desktop to drive."), "doctor", &["doctor with fix true signs in with the stored PIN or password (or call vm_login). Look with vm_screenshot if it does not work.".into()]));
        skip(&mut out, &REST[5..], "Needs a signed-in desktop first.");
        return out;
    }
    let known = connected || at_sign_in == Some(false);
    out.push(check("signin", "Signed in to the guest desktop", if known { "ok" } else { "warn" }, if known { "A user is signed in." } else { "Could not measure: no Windows account that VMware accepts is stored and no guest agent is connected, so X Ware cannot see whether Windows is at the sign-in screen or the desktop. Look with vm_screenshot." }));

    let keyboard = !fusion::guest_access(&vm.vmx);
    // 키보드로 넣을 때는 바탕화면이 열려 있다는 확인이 있어야 한다(없으면 install 이 치지 않고 거절한다)
    if !connected && fix && (!keyboard || desktop_confirmed) {
        let r = install(server, &json!({ "vm": vm.vmx, "autostart": true, "desktopShowing": desktop_confirmed }));
        did.push(json!({ "did": "installed and started the guest agent (autostart on)", "ok": r.as_ref().map(|o| o.result["connected"] == true).unwrap_or(false), "detail": r.as_ref().err().map(|e| format!("{}: {}", e.code, e.message)) }));
        connected = agent_here(server, &vm.vmx);
    }
    if !connected {
        let have_exe = agent_exe_for(&vm.vmx).is_ok();
        let c = check("agent", "Guest agent connected", "fail", if agent::token(&vm.vmx).is_none() { "The guest agent has never been installed in this VM from this Mac." } else { "The guest agent is installed but has not connected (stopped, or the Mac's address on the VM network changed)." });
        out.push(if have_exe && fusion::guest_access(&vm.vmx) {
            with_fix(c, "doctor", &["doctor with fix true installs and starts it with autostart (or call agent_install).".into()])
        } else if have_exe {
            // 키보드 길: 화면을 본 쪽의 확인이 있어야 친다
            let mut c = with_fix(c, "agent", &[
                "X Ware has no Windows account that VMware accepts, so it works through the keyboard and cannot see the guest screen state by itself. Call vm_screenshot and look.".into(),
                "If it shows the lock or sign-in screen: call vm_login with atSignInScreen true (it types the stored PIN or password), then look again.".into(),
                "If it shows the Windows desktop: call doctor with fix true and desktopShowing true. It opens the Run dialog (Win+R), types one short command, and the guest downloads the agent from this Mac; autostart is set, so later boots need only vm_login.".into(),
            ]);
            c["keyboard"] = json!(true);
            c
        } else {
            with_fix(c, "agent", &["The agent program for Windows is not next to xware-mcp. In the X Ware source folder run: cargo build --release --target x86_64-pc-windows-gnu -p xware-agent   (needs `rustup target add x86_64-pc-windows-gnu` and `brew install mingw-w64`), then call doctor with fix true.".into()])
        });
        return out;
    }
    //#endregion

    //#region 7. 에이전트의 상태 — 붙었다고 다 되는 것은 아니다
    match server.agent_call(&vm.vmx, "info", json!({})) {
        Ok(info) => {
            let capture = info["capture"].as_str().unwrap_or("unknown").to_string();
            let scale = info["screen"]["scale"].as_f64().unwrap_or(0.0);
            out.push(check("agent", "Guest agent connected", "ok", format!("Version {} ({}), screen {}x{} at {}% scale, capture {}.", info["agentVersion"].as_str().unwrap_or("?"), info["agentArch"].as_str().unwrap_or("?"), info["screen"]["primary"]["w"], info["screen"]["primary"]["h"], (scale * 100.0).round(), capture)));
            // 도는 에이전트가 우리가 가진 것과 같은 빌드인가(앱을 업데이트한 뒤에는 게스트의 것이 묵는다)
            let running = server.hub().and_then(|h| h.info()).ok().and_then(|i| i["agents"].as_array().and_then(|a| a.iter().find(|x| x["vm"] == store::vm_key(&vm.vmx).as_str()).map(|x| (x["agentBuild"].as_str().map(|s| s.to_string()), x["arch"].as_str().unwrap_or("").to_string()))));
            let ours = agent_exe_for(&vm.vmx).ok().and_then(|p| file_fingerprint(&p));
            if let (Some((running_build, arch)), Some(ours)) = (running, ours) {
                // 한 번의 점검에서 두 번 넣지 않는다. 그리고 제 빌드를 말하지 못하는 옛 에이전트는 견줄 수 없으니 스스로 갈지 않는다
                //   (갈아도 여전히 말하지 못하면 고칠 때마다 다시 넣게 된다 — 실제로 그랬다)
                let installed_now = did.iter().any(|d| d["did"].as_str().map(|s| s.contains("guest agent")).unwrap_or(false));
                if running_build.is_none() {
                    // 제 빌드를 말하지 못하는 옛 에이전트: 우리가 가진 것을 **한 번** 넣어 본다. 그 빌드를 이미 넣었는데도 말하지 못하면
                    //   (가진 것 자체가 옛 빌드다) 다시 넣지 않는다 — 고칠 때마다 되풀이하지 않게 VM 폴더에 적어 둔다
                    let marker = store::vm_dir(&vm.vmx).join("agent-installed-build");
                    let tried = std::fs::read_to_string(&marker).map(|m| m.trim() == ours).unwrap_or(false);
                    if fix && !installed_now && !tried {
                        let r = install(server, &json!({ "vm": vm.vmx, "autostart": true }));
                        let _ = store::write_private(&marker, &ours);
                        did.push(json!({ "did": "updated the guest agent to the build that ships with this X Ware", "ok": r.as_ref().map(|o| o.result["connected"] == true).unwrap_or(false), "detail": r.as_ref().err().map(|e| format!("{}: {}", e.code, e.message)) }));
                    } else if !installed_now {
                        let mut c = with_fix(check("agentbuild", "Guest agent up to date", "warn", format!("The agent running in the guest ({arch}) does not report which build it is, so it cannot be compared with the one this X Ware ships. It works; call agent_install once if you want to be sure it is the shipped one.")), "agent", &["Optional: call agent_install with autostart true.".into()]);
                        if !tried {
                            c["fix"] = json!({ "by": "doctor", "steps": ["Call doctor with fix true: it installs the agent that ships with this X Ware."] });
                        }
                        out.push(c);
                    }
                } else if running_build.as_deref() != Some(ours.as_str()) && !installed_now {
                    if fix {
                        let r = install(server, &json!({ "vm": vm.vmx, "autostart": true }));
                        did.push(json!({ "did": "updated the guest agent to the build that ships with this X Ware", "ok": r.as_ref().map(|o| o.result["connected"] == true).unwrap_or(false), "detail": r.as_ref().err().map(|e| format!("{}: {}", e.code, e.message)) }));
                    } else {
                        out.push(with_fix(check("agentbuild", "Guest agent up to date", "warn", format!("The agent running in the guest ({arch}) is a different build from the one this X Ware ships. It usually still works, but new tools or fixes may be missing.")), "doctor", &["doctor with fix true reinstalls it (or call agent_install).".into()]));
                    }
                }
            }
            if !capture.contains("dxgi") {
                out.push(check("capture", "Fast screen capture", "warn", format!("Using {capture}, the slower path (about 120-290 ms a full frame instead of 25-65). agent_bench says why the GPU path is down.")));
            }
        }
        Err(e) => out.push(with_fix(check("agent", "Guest agent connected", "fail", format!("Connected but not answering: {}: {}", e.code, e.message)), "doctor", &["doctor with fix true reinstalls and restarts it.".into()])),
    }
    //#endregion

    //#region 8. 막지는 않지만 알아 둘 것
    if host_keys_marker(&vm.vmx).exists() {
        out.push(with_fix(check("hostkeys", "Outside keyboard (UAC, lock screen)", "warn", HOST_KEYS_LOST), "agent", &["When convenient (it closes what is open in the guest; ask the user), restart the guest: vm_stop, vm_start, then vm_login.".into()]));
    }
    let fw = std::process::Command::new("/usr/libexec/ApplicationFirewall/socketfilterfw").arg("--getglobalstate").output().map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase()).unwrap_or_default();
    if fw.contains("enabled") {
        out.push(check("firewall", "macOS firewall", "warn", "On. The agent connects in to this Mac on port 47810; if it ever fails to connect, allow incoming connections for xware-mcp in System Settings > Network > Firewall. (Not measured with the firewall on.)"));
    }
    match fusion::snapshots(&vm.vmx) {
        Ok(list) if list.is_empty() => out.push(with_fix(check("snapshot", "A snapshot to go back to", "warn", "This VM has no snapshot, so a bad install or setting cannot be undone."), "agent", &["Ask the user, then call snapshot_create with a name such as \"baseline\".".into()])),
        _ => {}
    }
    //#endregion
    out
}
//#endregion

//#region 호스트 키 입력이 살아 있는가
/// 실측(2026-11-27, Fusion 26.0.1, 창 없이 켠 VM): **일시 중지했다 재개하면 vmcli 의 키 입력이 게스트에 닿지 않는다.**
/// vmcli 는 성공이라 답하고, VMware Fusion 앱을 열어도 돌아오지 않았다. 게스트를 껐다 켜면 다시 닿는다.
/// 그래서 X Ware 가 재개시킨 VM 에 표시를 남기고, 차갑게 켤 때 지운다. ⚠️ Fusion 창에서 사람이 재개한 경우는 재지 않았다
fn host_keys_marker(vmx: &str) -> std::path::PathBuf {
    store::vm_dir(vmx).join("host-keys-lost-after-resume")
}
const HOST_KEYS_LOST: &str = "This VM was resumed from suspend, and after a resume the outside keyboard (vm_key, vm_type, vm_login) does not reach the guest although VMware reports success (measured). It works again after the guest is restarted: vm_stop, vm_start, vm_login.";
fn host_keys_note(vmx: &str, otherwise: &str) -> Value {
    if host_keys_marker(vmx).exists() { format!("WARNING: {HOST_KEYS_LOST}").into() } else { otherwise.into() }
}
//#endregion

//#region 켜기
/// VM 을 켠다. 실측(2026-11-27): 이 Mac 에서 `start … gui` 는 (Fusion 앱이 꺼져 있든 켜져 있든) "The operation is not supported" 로
/// 곧바로 거절되고, `nogui` 는 VM 을 켜지만 **vmrun 자신은 돌아오지 않는다**(200초 넘게).
/// 실측(2026-11-28): 꺼진 VM 을 Fusion 앱으로 열면(`open -a`) 5초 안에 창과 함께 켜진다(Fusion 이 떠 있을 때. 꺼져 있을 때는 재지 않았다).
/// 그래서 창 있는 켜기가 거절되면 Fusion 앱으로 열고, 그래도 안 켜지면 창 없이 켠다. vmrun 이 끝나기를 기다리지 않고 「도는가」를 재어서 답한다
fn start_vm(vmx: &str, gui: bool) -> Res<Output> {
    let started = std::time::Instant::now();
    if fusion::is_suspended(vmx) {
        let _ = store::write_private(&host_keys_marker(vmx), "resumed");
    } else {
        let _ = std::fs::remove_file(host_keys_marker(vmx));
    }
    let resumed = host_keys_marker(vmx).exists();
    let warning = || if resumed { Value::from(HOST_KEYS_LOST) } else { Value::Null };
    let wait_running = |tries: u32| (0..tries).any(|_| {
        std::thread::sleep(Duration::from_millis(500));
        fusion::is_running(vmx).unwrap_or(false)
    });
    let mut refused = false;
    if gui {
        match fusion::vmrun(&["start", vmx, "gui"], false, Duration::from_secs(180)) {
            Ok(_) => return plain(json!({ "started": true, "running": fusion::is_running(vmx).ok(), "window": true, "startedBy": "vmrun", "resumedFromSuspend": resumed, "warning": warning(), "elapsedMs": started.elapsed().as_millis() as u64 })),
            Err(e) if e.message.to_lowercase().contains("not supported") => refused = true,
            Err(e) => return Err(e),
        }
        //#region vmrun 이 거절하면 Fusion 앱으로 연다
        // `-g`: 사람이 쓰던 앱에서 초점을 빼앗지 않는다. 창은 뒤에 생긴다
        let opened = std::process::Command::new("/usr/bin/open").args(["-g", "-a", fusion::FUSION_APP, vmx]).status().map(|s| s.success()).unwrap_or(false);
        if opened && wait_running(60) {
            return plain(json!({ "started": true, "running": true, "window": true, "startedBy": "fusion app", "resumedFromSuspend": resumed, "warning": warning(), "elapsedMs": started.elapsed().as_millis() as u64,
                "note": format!("Started by opening it in the VMware Fusion app, which shows it in a window (measured; X Ware does not check the window itself). {}", if resumed { "It was resumed from suspend, so the guest is where it was left." } else { "The guest is booting now: after a boot it stops at the sign-in screen, so call vm_login next." }) }));
        }
        //#endregion
    }
    let path = vmx.to_string();
    std::thread::spawn(move || {
        let _ = fusion::vmrun(&["start", &path, "nogui"], false, Duration::from_secs(600));
    });
    if !wait_running(120) {
        return Err(Fail::new("vm_start_failed", "The virtual machine did not come up within 60 s. Open VMware Fusion and start it there to see what it says (a missing disk, a prompt that needs an answer)."));
    }
    plain(json!({ "started": true, "running": true, "window": false, "startedBy": "vmrun", "resumedFromSuspend": resumed, "warning": warning(), "elapsedMs": started.elapsed().as_millis() as u64,
        "note": if refused { Value::from("Started without a window: vmrun refused to start it with one (\"The operation is not supported\") and opening it in the VMware Fusion app did not power it on within 30 s (Fusion may be showing a prompt). The VM works the same, but Fusion may still hold that open request: once seen, it started the VM again right after a later vm_stop, so check vm_state after stopping. The guest is booting now: after a boot it stops at the sign-in screen, so call vm_login next.") } else { Value::Null } }))
}
//#endregion

//#region VM 바깥에서 찍기·로그인
/// VM 화면을 바깥에서 찍는다: vmcli(0.9초)가 먼저, 안 되면 vmrun
fn host_shot(vmx: &str, max_width: u64) -> Res<Output> {
    let dir = std::env::temp_dir().join(format!("xware-shot-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let (png, jpg) = (dir.join("s.png").to_string_lossy().to_string(), dir.join("s.jpg").to_string_lossy().to_string());
    let outcome = (|| {
        let (c, via) = match mks::screenshot(vmx, &png) {
            Ok(c) => (c, "vmcli"),
            Err(_) => (fusion::vmrun(&["captureScreen", vmx, &png], true, Duration::from_secs(45))?, "vmrun"),
        };
        let (sw, sh) = sips_size(&png).ok_or_else(|| Fail::new("host_capture_failed", "The host capture wrote a file that could not be read as an image."))?;
        let width = (max_width.clamp(320, 4096) as u32).min(sw);
        let conv = std::process::Command::new("/usr/bin/sips").args(["--resampleWidth", &width.to_string(), "-s", "format", "jpeg", "-s", "formatOptions", "75", &png, "--out", &jpg]).output();
        if !conv.map(|o| o.status.success()).unwrap_or(false) {
            return Err(Fail::new("host_capture_failed", "The capture could not be converted to JPEG."));
        }
        let (iw, ih) = sips_size(&jpg).unwrap_or((width, 0));
        let bytes = std::fs::read(&jpg).map_err(|e| Fail::new("host_capture_failed", e.to_string()))?;
        Ok(Output {
            result: json!({ "screen": { "w": sw, "h": sh, "space": "guest physical pixels" }, "image": { "w": iw, "h": ih }, "screenPxPerImagePx": sw as f64 / iw as f64, "elapsedMs": c.elapsed_ms, "source": format!("host ({via})") }),
            image: Some(("image/jpeg".into(), base64(&bytes))),
        })
    })();
    let _ = std::fs::remove_dir_all(&dir);
    outcome
}

/// 게스트에서 도는 프로그램 이름들(소문자). vmrun 이라 초 단위로 느리다
fn guest_processes(vmx: &str) -> Res<Vec<String>> {
    let out = fusion::vmrun(&["listProcessesInGuest", vmx], true, Duration::from_secs(60))?.stdout;
    Ok(out.lines().filter_map(|l| l.split("cmd=").nth(1)).map(|c| c.trim().to_lowercase()).collect())
}

fn agent_here(server: &mut Server, vmx: &str) -> bool {
    let key = store::vm_key(vmx);
    server.hub().and_then(|h| h.info()).ok().and_then(|i| i.get("agents").and_then(|a| a.as_array()).map(|a| a.iter().any(|x| x.get("vm").and_then(|v| v.as_str()) == Some(key.as_str())))).unwrap_or(false)
}

/// 에이전트가 붙어 있는가 — 설치된 적이 있으면 잠깐(길어도 7초) 기다려 본다.
/// 허브가 방금 다시 떴으면 도는 에이전트가 아직 걸어 오지 않았을 수 있다(5초 안에 다시 건다). 실측: 그 틈에 「없다」로 읽어 정상 종료를 거절했다
fn agent_here_soon(server: &mut Server, vmx: &str) -> bool {
    for _ in 0..14 {
        if agent_here(server, vmx) {
            return true;
        }
        if agent::token(vmx).is_none() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// 에이전트가 열린 바탕화면을 보고 있는가. 에이전트가 없으면 None.
/// 실측: 잠금 화면의 첫 장(시계가 보이는 가림막)은 에이전트가 **찍을 수 있다** — 그래서 캡처 성공만으로는 모자라고,
/// 맨 앞 창이 잠금 앱(LockApp)이 아닌지도 본다. 비밀번호 칸이 선 뒤에는 캡처가 실패한다
fn desktop_open(server: &mut Server, vmx: &str) -> Option<bool> {
    if !agent_here(server, vmx) {
        return None;
    }
    if agent_sees_lock(server, vmx)? {
        return Some(false);
    }
    Some(server.agent_call(vmx, "screenshot", json!({ "region": { "x": 0, "y": 0, "w": 32, "h": 32 } })).is_ok())
}

/// 붙어 있는 에이전트가 「맨 앞이 잠금 화면」이라고 하는가. 에이전트가 없거나 물을 수 없으면 None
fn agent_sees_lock(server: &mut Server, vmx: &str) -> Option<bool> {
    if !agent_here(server, vmx) {
        return None;
    }
    let info = server.agent_call(vmx, "info", json!({})).ok()?;
    let front = info["foreground"]["process"].as_str().unwrap_or("").to_lowercase();
    Some(front.contains("lockapp") || front.contains("logonui"))
}

/// 잠금·로그인 화면에서 설정된 사용자로 들어간다. PIN 이나 비밀번호는 맥의 자격증명 저장소에서 읽어 바깥 키보드로 친다
fn login(server: &mut Server, args: &Value) -> Res<Output> {
    let vm = resolve(args)?;
    if fusion::is_linux_guest(&vm.vmx) {
        return login_linux(server, args, &vm);
    }
    let c = creds::read(Some(&vm.vmx));
    let (secret, is_pin) = c.sign_in_secret().map(|(s, p)| (s.to_string(), p)).ok_or_else(|| Fail::new("guest_credentials_missing", "No Windows PIN or password is configured. Set one in the X Ware app (Settings), or as XWARE_VM_PIN or XWARE_VM_PASS."))?;
    if secret.chars().any(|ch| mks::usage_for_char(ch).is_none() || ch == '\n' || ch == '\t') {
        return Err(Fail::new("untypable_text", "The configured Windows PIN or password holds a character that is not on a US keyboard, so the outside keyboard cannot type it. Nothing was typed."));
    }
    // ★ 로그인 화면이 아닌데 치면 PIN·비밀번호가 열린 창에 찍힌다 — **로그인 화면이라는 증거가 있을 때만** 친다.
    //   증거 셋: ① vmrun 이 LogonUI 를 본다(게스트 계정이 있을 때만 물을 수 있다) ② 붙어 있는 에이전트가 잠금 화면을 본다
    //   ③ 부르는 쪽이 화면을 보고 확인했다(atSignInScreen). 「에이전트가 안 붙었다」는 증거가 아니다
    let has = |list: &[String], name: &str| list.iter().any(|p| p.contains(name));
    let mut evidence: Option<&str> = None;
    if fusion::guest_access(&vm.vmx) {
        match guest_processes(&vm.vmx) {
            // (잠긴 세션은 explorer 가 살아 있다: explorer 가 있어도 LogonUI 가 있으면 잠금 화면이다 — consent.exe(UAC)와는 다르다)
            Ok(list) if has(&list, "logonui.exe") => evidence = Some("vmrun"),
            Ok(_) => return Err(Fail::new("not_at_sign_in", "The guest is not showing the lock or sign-in screen (LogonUI is not running), so nothing was typed. If a user is already signed in there is nothing to do; look with vm_screenshot.")),
            // 계정이 거절당했다 — vmrun 으로는 알 수 없다. 다른 증거로 넘어간다
            Err(e) if e.code == "guest_auth_failed" => {}
            Err(e) => return Err(e),
        }
    }
    // 에이전트가 열린 바탕화면을 보고 있으면 누가 뭐라 해도 치지 않는다
    if desktop_open(server, &vm.vmx) == Some(true) {
        return Err(Fail::new("not_at_sign_in", "The guest agent sees an open desktop, so a user is signed in and the screen is not locked. Nothing was typed."));
    }
    if evidence.is_none() && agent_sees_lock(server, &vm.vmx) == Some(true) {
        evidence = Some("agent");
    }
    if evidence.is_none() && args.get("atSignInScreen").and_then(|v| v.as_bool()) == Some(true) {
        evidence = Some("caller");
    }
    let Some(evidence) = evidence else {
        return Err(Fail::new("sign_in_unconfirmed", "X Ware cannot tell whether the guest is showing the sign-in screen (no Windows account that VMware accepts is stored, and no guest agent is connected), so nothing was typed: a PIN typed at an open desktop would land in whatever window has the keyboard. Look with vm_screenshot. If it shows the lock or sign-in screen for the right user, call vm_login again with atSignInScreen true."));
    };
    if host_keys_marker(&vm.vmx).exists() {
        return Err(Fail::new("host_keys_lost", format!("{HOST_KEYS_LOST} Nothing was typed.")));
    }
    //#region 잇달아 틀리면 멈춘다 — 틀린 PIN·비밀번호를 되풀이해 치면 계정이 잠긴다(사용 보고: 틀린 값이 두 번 들어갔다)
    let failures_path = store::vm_dir(&vm.vmx).join("sign-in-failures");
    let failures: u32 = std::fs::read_to_string(&failures_path).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
    if failures >= 2 && args.get("force").and_then(|v| v.as_bool()) != Some(true) {
        return Err(Fail::new("sign_in_blocked", format!("The stored {} was typed {failures} times in a row and the sign-in screen was still showing each time, so X Ware is not typing it again: more wrong attempts can lock the account. Check which sign-in method the screen asks for (vm_screenshot) and correct the stored PIN or password in the X Ware app (Settings); saving it clears this block. Pass force true to try once more anyway.", if is_pin { "PIN" } else { "password" })));
    }
    //#endregion
    store::journal("vm_login", &vm.vmx, if is_pin { "pin" } else { "password" }, "sent");
    let started = std::time::Instant::now();
    // 가림막을 걷고(이미 걷혔으면 빈칸 하나가 칸에 들어간다) 칸을 비운 뒤 친다
    mks::key(&vm.vmx, 44, 0)?;
    std::thread::sleep(Duration::from_millis(1800));
    mks::key(&vm.vmx, 4, mks::CTRL)?;
    mks::key(&vm.vmx, 76, 0)?;
    mks::type_text(&vm.vmx, &secret)?;
    // 숫자 PIN 은 마지막 자리에서 스스로 넘어가기도 한다(미측정) — 그때 Enter 를 더 치면 다음 화면에 떨어진다.
    //   그래서 PIN 은 Enter 를 미루고, 들어간 것이 보이지 않을 때만 친다. 비밀번호는 바로 친다
    let mut enter_sent = !is_pin;
    if !is_pin {
        mks::key(&vm.vmx, 40, 0)?;
    }
    let typed_ms = started.elapsed().as_millis() as u64;
    let typed_at = std::time::Instant::now();

    // 들어갔는가를 잰다: 게스트 에이전트가 걸어 오거나, 바탕화면(explorer)이 뜨고 LogonUI 가 사라지거나
    let wait = Duration::from_millis(args.get("waitForAgentMs").and_then(|v| v.as_u64()).unwrap_or(45_000).min(120_000));
    let can_ask = fusion::guest_access(&vm.vmx);
    let has_token = agent::token(&vm.vmx).is_some();
    let mut signed_in = None;
    let mut connected;
    loop {
        // ★ 에이전트가 붙어 있다는 것만으로는 로그인된 것이 아니다 — 잠긴 세션에서도 에이전트는 붙어 있다(실측).
        //   열린 바탕화면을 **볼 수 있을 때** 들어간 것이다
        connected = agent_here(server, &vm.vmx);
        if desktop_open(server, &vm.vmx) == Some(true) {
            signed_in = Some(true);
            break;
        }
        if can_ask && signed_in != Some(true) {
            if let Ok(now) = guest_processes(&vm.vmx) {
                signed_in = Some(has(&now, "explorer.exe") && !has(&now, "logonui.exe"));
            }
        }
        if signed_in == Some(true) && connected {
            break;
        }
        if !enter_sent && signed_in != Some(true) && typed_at.elapsed() > Duration::from_millis(4000) {
            mks::key(&vm.vmx, 40, 0)?;
            enter_sent = true;
        }
        // 잴 길이 없으면(게스트 계정도 에이전트도 없다) 기다려도 알 수 없다 — Enter 까지만 치고 나간다
        let blind = !can_ask && !has_token;
        if started.elapsed() > wait || (signed_in == Some(true) && !has_token) || (blind && enter_sent) {
            // 로그인 직후에는 프로그램 목록을 묻는 데만 10초 넘게 걸린다(실측) — 시한이 다했어도 마지막으로 한 번 더 잰다
            if can_ask && signed_in != Some(true) {
                if let Ok(now) = guest_processes(&vm.vmx) {
                    signed_in = Some(has(&now, "explorer.exe") && !has(&now, "logonui.exe"));
                }
            }
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    store::journal("vm_login", &vm.vmx, "", match signed_in { Some(true) => "ok", Some(false) => "failed", None => "unknown" });
    // 재어서 틀린 것으로 나온 것만 센다. 들어갔으면 지운다
    match signed_in {
        Some(true) => {
            let _ = std::fs::remove_file(&failures_path);
        }
        Some(false) => {
            let _ = store::write_private(&failures_path, &(failures + 1).to_string());
        }
        None => {}
    }
    plain(json!({
        "signedIn": signed_in,
        "failedAttemptsInARow": if signed_in == Some(false) { Value::from(failures + 1) } else { Value::Null },
        "agentConnected": connected,
        "typed": if is_pin { "pin" } else { "password" },
        "signInScreenEvidence": evidence,
        "typedMs": typed_ms,
        "elapsedMs": started.elapsed().as_millis() as u64,
        "note": match (signed_in, connected) {
            (Some(true), true) => Value::Null,
            (Some(true), false) => "The sign-in was accepted, but the guest agent has not connected. Look with vm_screenshot first: after signing in Windows sometimes shows a full-screen setup page (for example \"Protect your files by backing up your PC\") before the desktop, and startup programs wait behind it. Answer it with vm_key (tab or shift+tab to move, enter to choose; check the focus ring in a screenshot between keys). If the desktop is showing, run agent_install (it starts by itself only when installed with autostart true).".into(),
            (Some(false), _) => "The sign-in screen is still showing. Do not repeat blindly (wrong passwords can lock the account): look with vm_screenshot. The user shown may not be the configured one, the guest keyboard layout may not be US, the screen may be asking for a password while a PIN is stored (or the reverse), or the stored value may be wrong.".into(),
            (None, _) => "Could not measure whether the sign-in worked (no Windows account that VMware accepts is stored and no guest agent is installed yet). Look with vm_screenshot.".into(),
        },
    }))
}
//#endregion

//#region 에이전트 설치 — vmrun 으로 파일 넷을 넣고 바탕화면에서 띄운다
/// 게스트 에이전트 실행 파일을 찾는다. 게스트 CPU 에 맞는 것이 먼저다(ARM 게스트에 x64 를 넣으면 에뮬레이션으로 3배 느리다 — 실측).
/// 찾는 순서: `XWARE_AGENT_EXE` → 앱 번들의 `Contents/Resources/agents/` → 실행 파일 옆 → 개발 빌드 자리
pub fn agent_exe_for(vmx: &str) -> Res<std::path::PathBuf> {
    let arm = fusion::vmx_value(vmx, "guestOS").map(|g| g.to_lowercase().starts_with("arm")).unwrap_or(false);
    if fusion::is_linux_guest(vmx) {
        // 리눅스 에이전트는 지금 ARM64 용만 짓는다(Apple silicon 의 Fusion 게스트)
        if !arm {
            return Err(Fail::new("agent_binary_missing", "X Ware ships a Linux guest agent for ARM64 only so far, and this guest is not ARM64."));
        }
        let mut candidates: Vec<std::path::PathBuf> = std::env::var("XWARE_AGENT_EXE").ok().map(|p| vec![p.into()]).unwrap_or_default();
        if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).and_then(|p| p.parent().map(|d| d.to_path_buf())) {
            candidates.push(dir.join("../Resources/agents/xware-agent-linux-arm64"));
            candidates.push(dir.join("../aarch64-unknown-linux-musl/release/xware-agent"));
        }
        return candidates.iter().find(|p| p.exists()).and_then(|p| p.canonicalize().ok()).ok_or_else(|| Fail::new("agent_binary_missing", format!("The Linux guest agent program was not found. Looked at: {}. Reinstall X Ware, or build it: cargo zigbuild --release --target aarch64-unknown-linux-musl -p xware-agent", candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "))));
    }
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("XWARE_AGENT_EXE") {
        candidates.push(p.into());
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok()).and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        let (native, other) = if arm { ("arm64", "x64") } else { ("x64", "arm64") };
        let (native_dev, other_dev) = if arm { ("aarch64-pc-windows-gnullvm", "x86_64-pc-windows-gnu") } else { ("x86_64-pc-windows-gnu", "aarch64-pc-windows-gnullvm") };
        candidates.push(dir.join(format!("../Resources/agents/xware-agent-{native}.exe")));
        candidates.push(dir.join(format!("../{native_dev}/release/xware-agent.exe")));
        // x64 에이전트는 ARM 게스트에서도 에뮬레이션으로 돈다. 그 반대는 돌지 않는다
        if arm {
            candidates.push(dir.join(format!("../Resources/agents/xware-agent-{other}.exe")));
            candidates.push(dir.join(format!("../{other_dev}/release/xware-agent.exe")));
        }
    }
    candidates.iter().find(|p| p.exists()).and_then(|p| p.canonicalize().ok()).ok_or_else(|| Fail::new("agent_binary_missing", format!("The guest agent program for this {} Windows guest was not found. Looked at: {}. Reinstall X Ware, or build it from source (see README).", if arm { "ARM64" } else { "x86-64" }, candidates.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", "))))
}

/// 파일 내용의 지문(FNV-1a 64). 게스트에서 도는 에이전트가 우리가 가진 것과 같은 빌드인지 견줄 때 쓴다
pub fn file_fingerprint(path: &std::path::Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let mut h: u64 = 0xcbf29ce484222325;
    for b in &bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    Some(format!("{h:016x}"))
}

fn install(server: &mut Server, args: &Value) -> Res<Output> {
    const GUEST_DIR: &str = "C:\\xware";
    let vm = resolve(args)?;
    if fusion::is_linux_guest(&vm.vmx) {
        return install_linux(server, args, &vm);
    }
    let autostart = args.get("autostart").and_then(|v| v.as_bool()).unwrap_or(false);
    let exe = agent_exe_for(&vm.vmx)?;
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

    // 토큰은 VM 마다 하나. 이미 있으면 그대로 쓴다(바꾸면 도는 게스트 에이전트가 그 자리에서 끊긴다)
    let token_path = agent::token_path(&vm.vmx);
    let had_token = agent::token(&vm.vmx).is_some();
    if !had_token {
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
        // 로그인 직후의 전체 화면 「설정 마무리」 안내를 끈다(그 사용자의 설정, 관리자 불필요).
        // 실측: 그 안내가 데스크톱과 시작 프로그램을 막아 에이전트가 뜨지 못한 적이 있다
        script += "reg add HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\UserProfileEngagement /v ScoobeSystemSettingEnabled /t REG_DWORD /d 0 /f >nul 2>&1\r\n";
    }
    script += &format!("start \"\" {GUEST_DIR}\\xware-agent.exe\r\n");
    write(&start, script)?;

    // 게스트 계정으로 vmrun 을 쓸 수 있으면 그 길로, 아니면(계정이 없다·거절당했다) 키보드로 넣는다
    let mut by_keyboard = std::env::var("XWARE_TEST_FORCE_KEYBOARD_INSTALL").is_ok() || !fusion::guest_access(&vm.vmx);
    let outcome = if by_keyboard { Ok(()) } else { (|| -> Res<()> {
        // 이미 있으면 vmrun 이 오류를 낸다 — 폴더가 있다는 뜻이라 넘어간다
        if let Err(e) = fusion::vmrun(&["createDirectoryInGuest", &vm.vmx, GUEST_DIR], true, Duration::from_secs(60)) {
            if !e.message.to_lowercase().contains("already exists") {
                return Err(Fail::new(&e.code, format!("agent_install stopped at step \"create folder\": {}", e.message)));
            }
        }
        // 도는 게스트 에이전트는 제 실행 파일을 쥐고 있어 덮어쓸 수 없다 — 먼저 내린다(없으면 실패해도 된다).
        // ★ 허브가 방금 다시 떴으면 도는 게스트 에이전트가 아직 걸어 오지 않았을 수 있다(5초 안에 다시 건다). 그때 "안 돈다" 로 읽으면
        //   내리지 못한 채 덮어쓰다 실패한다(실제로 그랬다) — 토큰이 이미 있었으면 잠깐 기다려 본다
        let key_now = store::vm_key(&vm.vmx);
        for _ in 0..24 {
            let here = server.hub().and_then(|h| h.info()).ok().and_then(|i| i.get("agents").and_then(|a| a.as_array()).map(|a| a.iter().any(|x| x.get("vm").and_then(|v| v.as_str()) == Some(key_now.as_str())))).unwrap_or(false);
            if here || !had_token {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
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
    })() };
    let _ = std::fs::remove_dir_all(&tmp);
    match outcome {
        // 저장된 계정을 VMware 가 받지 않았다(예: PIN 으로 들어가는 Microsoft 계정) — 키보드 길로 넘어간다
        Err(e) if e.code == "guest_auth_failed" => {
            steps.borrow_mut().push(json!({ "step": "vmrun", "rejected": "VMware did not accept the stored Windows user name and password; installing through the keyboard instead" }));
            by_keyboard = true;
        }
        other => other?,
    }
    if by_keyboard {
        // 실행 창에 치려면 바탕화면이 열려 있어야 한다. 증거: 붙어 있는 에이전트가 열린 바탕화면을 본다, 또는 부르는 쪽이 확인했다
        let seen = desktop_open(server, &vm.vmx);
        if seen == Some(false) || (seen.is_none() && args.get("desktopShowing").and_then(|v| v.as_bool()) != Some(true)) {
            return Err(Fail::new("desktop_unconfirmed", "Without a Windows account that VMware accepts, the agent is installed through the keyboard: X Ware opens the Run dialog (Win+R) and types one short command. That needs a signed-in Windows desktop, and X Ware cannot see whether there is one. Look with vm_screenshot: if it shows the lock or sign-in screen call vm_login with atSignInScreen true first; if it shows the desktop, call again with desktopShowing true. Nothing was typed."));
        }
        if host_keys_marker(&vm.vmx).exists() {
            return Err(Fail::new("host_keys_lost", format!("{HOST_KEYS_LOST} Nothing was typed.")));
        }
        // ★ 도는 에이전트를 미리 내리지 않는다 — 치는 것이 빗나가면(입력기, 초점) 에이전트만 잃고 되살릴 길이 없다.
        //   내리는 것은 게스트가 설치 스크립트를 받아 간 **뒤에** 그 스크립트가 한다
        let token = agent::token(&vm.vmx).ok_or_else(|| Fail::new("store_failed", "the agent token could not be read back"))?;
        let config = json!({ "hub": hub_address, "vm": store::vm_key(&vm.vmx) }).to_string();
        // 에이전트가 붙어 있으면 명령을 치지 않고 에이전트에게 시킨다(입력기·초점과 무관하고 17초의 타이핑이 없다)
        let report = keyboard_install(server, seen == Some(true), &vm.vmx, &ip, &hub_address, &exe, &token, &config, autostart)?;
        steps.borrow_mut().extend(report);
    }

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
        "method": if by_keyboard { "one-time download from this Mac, started by the connected agent or by typing into the Run dialog (see steps)" } else { "vmrun" },
        "guestDir": "C:\\xware",
        "agentCallsInTo": hub_address,
        "autostart": if autostart { "added to this Windows user's startup programs (HKCU Run); also turned off the full-screen \"finish setting up your device\" page Windows can show after sign-in (HKCU UserProfileEngagement\\ScoobeSystemSettingEnabled = 0), because it blocks startup programs" } else { "not set: after a reboot the agent stays down until agent_install runs again" },
        "steps": steps.into_inner(),
        "note": if connected { Value::Null } else { "The agent was started but had not called in after 10 s. Read C:\\xware\\agent.log in the guest, or try desktop_info in a few seconds.".into() },
    }))
}
//#endregion

//#region 그림을 보고 누를 것 찾기(detect) — 글줄(OCR)과 윤곽으로 찾은 모양을 한 목록으로 묶어 번호를 붙인다
fn detect_targets(server: &mut Server, vm: &fusion::Vm, args: &Value) -> Res<Output> {
    use xware_host::pixels::{self, Box4};
    let started = std::time::Instant::now();
    let (data, (iw, ih), (rx, ry, rw, rh), source) = linux_frame(server, vm, args.get("region").filter(|r| r.is_object()))?;
    if iw < 2.0 || ih < 2.0 {
        return Err(Fail::new("capture_failed", "The screen picture is empty (the guest display may be off or locked)."));
    }
    let bytes = base64_decode(&data).ok_or_else(|| Fail::new("picture_failed", "the picture could not be decoded"))?;
    let mut picture = pixels::decode(&bytes)?;
    let languages = ["ko-KR", "en-US"];
    let options = xware_host::ocr::Options { words: true, ..Default::default() };
    let mut lines = match xware_host::ocr::read_with(&bytes, picture.w as f64, picture.h as f64, &languages, &options) {
        Ok(l) => l,
        Err(first) => ocr_in_child(&data, picture.w as f64, picture.h as f64, &languages, &options).map_err(|_| first)?,
    };
    //#region 글줄 다듬기 — 글 옆의 아이콘을 글자로 읽어 이름 앞뒤에 붙인 것을 떼고, 아이콘으로 갈린 줄은 나눈다(떼어 낸 자리의 아이콘은 아래에서 모양으로 잡힌다)
    let mut icons_dropped = 0usize;
    if args.get("tidy").and_then(|v| v.as_bool()).unwrap_or(true) {
        let mut tidied = Vec::with_capacity(lines.len());
        for l in &lines {
            for t in xware_host::tidy::tidy(&picture, l) {
                icons_dropped += t.removed;
                tidied.push(xware_host::ocr::Line { text: t.text, rect: t.rect, confidence: t.confidence, hits: Vec::new(), words: t.words });
            }
        }
        lines = tidied;
    }
    //#endregion
    let boxes_of = |lines: &[xware_host::ocr::Line]| -> Vec<Box4> { lines.iter().map(|l| Box4 { x: l.rect.0.round() as i32, y: l.rect.1.round() as i32, w: l.rect.2.round() as i32, h: l.rect.3.round() as i32 }).collect() };
    let mut text_boxes = boxes_of(&lines);
    let mut shapes = pixels::detect(&picture, &text_boxes);
    //#region 라벨과 값이 한 줄로 읽힌 것을 가른다 — 글줄이 입력 칸의 왼쪽 테두리를 가로지르면 테두리 밖은 라벨, 안은 값이다
    //   (실측: 값이 든 칸에서 「이름 홍길동」이 한 줄로 읽혀 칸의 이름이 「이름 홍길동」, 라벨은 빈 채였다)
    let mut split_any = false;
    let mut parted: Vec<xware_host::ocr::Line> = Vec::with_capacity(lines.len());
    for (l, tb) in lines.iter().zip(&text_boxes) {
        let mid = tb.y + tb.h / 2;
        let edge = shapes.iter().filter(|s| (s.kind == "input" || s.kind == "button") && mid >= s.rect.y && mid <= s.rect.y + s.rect.h && s.rect.x > tb.x + 6 && s.rect.x < tb.x + tb.w - 6).map(|s| s.rect.x as f64).next();
        let (Some(edge), true) = (edge, l.words.len() >= 2) else {
            parted.push(xware_host::ocr::Line { text: l.text.clone(), rect: l.rect, confidence: l.confidence, hits: Vec::new(), words: l.words.clone() });
            continue;
        };
        let (outside, inside): (Vec<_>, Vec<_>) = l.words.iter().cloned().partition(|(r, _)| r.0 + r.2 / 2.0 < edge);
        if outside.is_empty() || inside.is_empty() {
            parted.push(xware_host::ocr::Line { text: l.text.clone(), rect: l.rect, confidence: l.confidence, hits: Vec::new(), words: l.words.clone() });
            continue;
        }
        split_any = true;
        let join = |ws: &[((f64, f64, f64, f64), String)]| ws.iter().map(|w| w.1.as_str()).collect::<Vec<_>>().join(" ");
        // 테두리에서 몇 픽셀 띄운다(라벨 상자가 칸에 닿지 않게, 값 상자가 칸 안에 들게)
        parted.push(xware_host::ocr::Line { text: join(&outside), rect: (l.rect.0, l.rect.1, (edge - 4.0 - l.rect.0).max(1.0), l.rect.3), confidence: l.confidence, hits: Vec::new(), words: outside });
        parted.push(xware_host::ocr::Line { text: join(&inside), rect: (edge + 3.0, l.rect.1, (l.rect.0 + l.rect.2 - edge - 3.0).max(1.0), l.rect.3), confidence: l.confidence, hits: Vec::new(), words: inside });
    }
    if split_any {
        lines = parted;
        text_boxes = boxes_of(&lines);
        // 글 상자가 바뀌었으니 모양을 다시 가린다(칸이 글을 품었는지, 글이 왼쪽에 붙었는지가 달라진다)
        shapes = pixels::detect(&picture, &text_boxes);
    }
    //#endregion
    let shapes_ms = started.elapsed().as_millis() as u64;
    //#region 한 목록으로: 모양(안에 든 글을 이름으로) + 글줄(모양 안에 통째로 든 줄은 그 모양이 대신한다)
    struct Item { kind: &'static str, name: String, label: String, b: Box4, score: f64 }
    let mut items: Vec<Item> = Vec::new();
    let mut used = vec![false; lines.len()];
    for s in &shapes {
        let mut name = String::new();
        for (i, t) in text_boxes.iter().enumerate() {
            let whole = s.rect.overlap(t) as f64 >= t.area() as f64 * 0.6;
            // 긴 글줄이 이 모양의 절반 넘게를 덮으면 그 글의 일부가 이름이다(어느 낱말인지는 모른다 — 줄 전체를 싣는다)
            let partly = s.kind != "icon" && s.kind != "checkbox" && s.rect.overlap(t) as f64 >= s.rect.area() as f64 * 0.45;
            // 아이콘을 글자로 읽은 것뿐인 줄(「☆」「#」「A☆」)은 이름에 넣지 않는다 — 입력 칸 안의 아이콘이 이름 끝에 붙던 것
            let junk = s.kind != "icon" && lines[i].text.split_whitespace().all(xware_host::tidy::icon_like) && lines[i].text.chars().count() <= 3 && lines[i].text.chars().any(|c| !c.is_alphanumeric());
            if junk && whole {
                used[i] = true;
            }
            if (whole || partly) && !junk {
                if !name.is_empty() {
                    name.push(' ');
                }
                name.push_str(&lines[i].text);
                // 버튼·입력칸·체크박스가 품은 글은 따로 내지 않는다(같은 것을 두 번 세지 않게)
                if s.kind != "box" && whole {
                    used[i] = true;
                }
            }
        }
        items.push(Item { kind: s.kind, name, label: String::new(), b: s.rect, score: (s.score as f64 * 100.0).round() / 100.0 });
    }
    //#region 이름 없는 모양 안의 글을 따로 읽는다 — 색 바탕 칩 안의 글은 화면째로는 거의 읽히지 않는다(실측: 금색 칩의 흰 글자 273개 중 2개)
    let mut names_from_shapes = 0usize;
    if args.get("readShapes").and_then(|v| v.as_bool()).unwrap_or(true) {
        // 글이 들어갈 만한 모양만: 가로로 긴 것(네모난 아이콘은 뺀다)
        let wanted: Vec<usize> = (0..items.len()).filter(|&i| items[i].name.is_empty() && items[i].kind != "checkbox" && items[i].b.w >= 26 && (14..=48).contains(&items[i].b.h) && items[i].b.w as f64 >= items[i].b.h as f64 * 1.3).take(400).collect();
        let boxes: Vec<Box4> = wanted.iter().map(|&i| items[i].b).collect();
        if let Some((sheet, places)) = pixels::gather_for_reading(&picture, &boxes) {
            let jpeg = pixels::encode_jpeg(&sheet, 92)?;
            // 실패해도 detect 는 그대로 답한다(이름만 빈 채로)
            if let Ok(read) = xware_host::ocr::read_with(&jpeg, sheet.w as f64, sheet.h as f64, &languages, &xware_host::ocr::Options::default()) {
                for l in read {
                    let (cx, cy) = ((l.rect.0 + l.rect.2 / 2.0) as i32, (l.rect.1 + l.rect.3 / 2.0) as i32);
                    let Some(k) = places.iter().position(|c| cx >= c.x && cx < c.x + c.w && cy >= c.y && cy < c.y + c.h) else { continue };
                    let text = l.text.trim();
                    // 아이콘을 글자로 읽은 것은 이름이 아니다: 글자·숫자가 둘 이상 있어야 한다
                    if text.chars().filter(|c| c.is_alphanumeric()).count() < 2 || text.split_whitespace().all(xware_host::tidy::icon_like) {
                        continue;
                    }
                    let it = &mut items[wanted[k]];
                    if !it.name.is_empty() {
                        it.name.push(' ');
                    }
                    it.name.push_str(text);
                    // 글을 품은 테두리·덩어리는 누를 만한 것(칩·배지·단추)으로 부른다
                    if it.kind == "icon" || it.kind == "box" {
                        it.kind = "button";
                    }
                    names_from_shapes += 1;
                }
            }
        }
    }
    //#endregion
    // 글 없이 다른 모양들을 감싸기만 하는 테두리(아이콘 묶음의 알약 모양 바탕)는 대상이 아니다 — 안의 것들과 같은 자리에 겹쳐 나왔다
    let wraps: Vec<bool> = items.iter().map(|it| it.kind == "box" && it.name.is_empty() && items.iter().any(|o| o.kind != "box" && it.b.contains(&o.b) && it.b.area() > o.b.area())).collect();
    let mut keep = wraps.iter().map(|w| !w);
    items.retain(|_| keep.next().unwrap_or(true));
    //#region 라벨 짝짓기: 입력 칸은 왼쪽·위의 글, 체크박스는 오른쪽(없으면 왼쪽)의 글. 다른 모양이 품은 글은 라벨이 아니다
    let free: Vec<(Box4, &str)> = (0..lines.len()).filter(|&i| !used[i] && lines[i].text.chars().count() <= 48 && lines[i].text.chars().filter(|c| c.is_alphanumeric()).count() >= 2).map(|i| (text_boxes[i], lines[i].text.as_str())).collect();
    for it in items.iter_mut() {
        if let Some(label) = label_for(it.kind, it.b, &free) {
            it.label = label;
        }
    }
    //#endregion
    if args.get("text").and_then(|v| v.as_bool()).unwrap_or(true) {
        for (i, l) in lines.iter().enumerate() {
            if !used[i] {
                items.push(Item { kind: "text", name: l.text.clone(), label: String::new(), b: text_boxes[i], score: (l.confidence as f64 * 100.0).round() / 100.0 });
            }
        }
    }
    items.sort_by_key(|it| (it.b.y / 16, it.b.x));
    let kinds: Option<Vec<String>> = args.get("kinds").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect());
    let words: Vec<String> = args.get("query").and_then(|v| v.as_str()).unwrap_or("").to_lowercase().split_whitespace().map(|w| w.to_string()).collect();
    let max = args.get("maxTargets").and_then(|v| v.as_u64()).unwrap_or(120) as usize;
    // 느슨한 찾기는 똑같은 글이 화면에 없을 때만 쓴다(똑같은 것이 있으면 닮은 다른 낱말을 함께 내지 않는다)
    let exact_has = |it: &Item| words.iter().all(|w| it.name.to_lowercase().contains(w) || it.label.to_lowercase().contains(w));
    let loose_query = args.get("loose").and_then(|v| v.as_bool()).unwrap_or(false) && !items.iter().any(|it| kinds.as_ref().map(|k| k.iter().any(|x| x == it.kind)).unwrap_or(true) && exact_has(it));
    let total = items.len();
    items.retain(|it| kinds.as_ref().map(|k| k.iter().any(|x| x == it.kind)).unwrap_or(true) && words.iter().all(|w| it.name.to_lowercase().contains(w) || it.label.to_lowercase().contains(w) || (loose_query && (xware_host::fuzzy::contains(&it.name, w).is_some() || xware_host::fuzzy::contains(&it.label, w).is_some()))));
    //#region 다 싣지 못할 때는 값진 것부터 남긴다 — 위에서부터 자르면 도구 모음의 아이콘이 몫을 다 차지해 본문이 하나도 안 실렸다(실측: 230개 중 60개)
    let cut = items.len() > max;
    if cut {
        let worth = |it: &Item| -> u8 {
            match it.kind {
                // 글이 있는 것과 채우는 것은 한 무리로 두어 위에서부터 고르게 싣는다
                "input" | "checkbox" => 3,
                "button" | "text" if it.name.chars().filter(|c| c.is_alphanumeric()).count() >= 2 => 3,
                "button" | "icon" | "text" => 2,
                _ => 1,
            }
        };
        let mut order: Vec<usize> = (0..items.len()).collect();
        // 같은 값이면 위에서부터(자리 순서가 이미 그렇다)
        order.sort_by_key(|&i| std::cmp::Reverse(worth(&items[i])));
        let mut keep = vec![false; items.len()];
        for &i in order.iter().take(max) {
            keep[i] = true;
        }
        let mut k = keep.iter();
        items.retain(|_| *k.next().unwrap_or(&false));
    }
    //#endregion
    //#endregion
    let (sx, sy) = (rw / iw, rh / ih);
    let mut rows: Vec<Value> = Vec::new();
    let mut points: Vec<(i64, i64)> = Vec::new();
    let mut counts: std::collections::BTreeMap<&str, u32> = Default::default();
    for (i, it) in items.iter().enumerate() {
        let (cx, cy) = it.b.center();
        let (px, py) = ((rx + cx as f64 * sx).round() as i64, (ry + cy as f64 * sy).round() as i64);
        rows.push(json!([i + 1, it.kind, it.name, px, py, (it.b.w as f64 * sx).round() as i64, (it.b.h as f64 * sy).round() as i64, it.score, it.label]));
        points.push((px, py));
        *counts.entry(it.kind).or_default() += 1;
    }
    let id = remember_scene(server, &vm.vmx, points);
    let marks = args.get("marks").and_then(|v| v.as_bool()).unwrap_or(true);
    let mut image = None;
    if marks {
        let scale = if picture.w > 1800 { 3 } else { 2 };
        for (i, it) in items.iter().enumerate() {
            pixels::mark(&mut picture, it.b, i + 1, scale);
        }
        image = Some(("image/jpeg".to_string(), base64(&pixels::encode_jpeg(&picture, 72)?)));
    }
    Ok(Output {
        result: json!({
            "scene": id, "screen": { "x": rx as i64, "y": ry as i64, "w": rw as i64, "h": rh as i64 },
            "image": if marks { json!({ "w": picture.w, "h": picture.h, "screenPxPerImagePx": sx }) } else { Value::Null },
            "targetColumns": ["n", "kind", "name", "x", "y", "w", "h", "score", "label"], "targets": rows,
            "counts": { "found": total, "listed": rows.len(), "byKind": counts, "iconGlyphsRemovedFromText": icons_dropped, "namesReadInsideShapes": names_from_shapes },
            "truncated": if cut { Value::from("More targets were found than maxTargets allows. Kept first, top to bottom: text, inputs, checkboxes and named buttons; then icons; then boxes (so toolbars full of icons do not crowd out the page). Pass region to look at one part, kinds to pick kinds, query to search, or a larger maxTargets.") } else { Value::Null },
            "pictureFrom": source, "elapsedMs": started.elapsed().as_millis() as u64, "lookMs": shapes_ms,
            "note": "x, y are the centre in screen pixels; w, h the size. text targets were read by OCR (score is the recognizer's coarse confidence). The other kinds were found by following outlines in the picture: position and size are measured, kind is a guess from the shape, and score says how clearly the outline frames it. label (input and checkbox only) is the nearest short text beside it: left of or above an input, right of a checkbox. It is paired by position, so it is a guess; name is the text inside the shape (for an input that is its placeholder or its current value, the picture cannot tell which). Match the number to the thing you mean in the marked picture before clicking. Click with target and scene.",
        }),
        image,
    })
}

/// 입력 칸·체크박스 옆의 글을 라벨로 고른다. 위치만 보고 고르므로 어림이다.
fn label_for(kind: &str, b: xware_host::pixels::Box4, texts: &[(xware_host::pixels::Box4, &str)]) -> Option<String> {
    let mut best: Option<(f64, usize)> = None;
    let offer = |best: &mut Option<(f64, usize)>, cost: f64, i: usize| {
        if best.map(|(c, _)| cost < c).unwrap_or(true) {
            *best = Some((cost, i));
        }
    };
    for (i, (t, _)) in texts.iter().enumerate() {
        let line = t.h.max(8) as f64;
        let mid = t.y + t.h / 2;
        let same_row = mid >= b.y && mid <= b.y + b.h;
        match kind {
            "input" => {
                let left_gap = (b.x - (t.x + t.w)) as f64;
                // 왼쪽 라벨은 칸에 가깝다. 멀리 떨어진 큰 글(로고·제목)은 라벨이 아니다(실측: 검색 칸의 라벨이 왼쪽 로고 글로 잡혔다)
                let far = if t.h as f64 > b.h as f64 * 0.42 { line * 3.0 } else { line * 8.0 };
                if same_row && left_gap >= -4.0 && left_gap <= far {
                    offer(&mut best, left_gap.max(0.0), i);
                }
                let above_gap = (b.y - (t.y + t.h)) as f64;
                // 위 라벨은 칸의 왼쪽 끝에서 시작한다(실측: 주소 칸의 라벨이 위에 있는 탭 제목으로 잡혔다)
                let starts_near = t.x >= b.x - t.h && t.x as f64 <= b.x as f64 + (b.w as f64 * 0.12).max(24.0);
                if above_gap >= -2.0 && above_gap <= line * 0.9 && starts_near && t.w as f64 <= b.w as f64 * 1.5 {
                    offer(&mut best, above_gap.max(0.0) * 4.0 + 20.0, i);
                }
            }
            "checkbox" => {
                let right_gap = (t.x - (b.x + b.w)) as f64;
                if same_row && right_gap >= -2.0 && right_gap <= line * 4.5 {
                    offer(&mut best, right_gap.max(0.0), i);
                }
                // 글줄이 체크박스에서 시작한다: 글자 읽기가 네모를 글자로 읽어 줄 앞에 붙인 것이다(실측: 「L 약관에 동의합니다」)
                if same_row && t.x >= b.x - 4 && t.x <= b.x + b.w && t.x + t.w > b.x + b.w + t.h {
                    offer(&mut best, 0.0, i);
                }
                let left_gap = (b.x - (t.x + t.w)) as f64;
                if same_row && left_gap >= -2.0 && left_gap <= line * 2.0 {
                    offer(&mut best, left_gap.max(0.0) + line * 3.0, i);
                }
            }
            _ => return None,
        }
    }
    best.map(|(_, i)| {
        let (t, text) = texts[i];
        // 체크박스를 삼킨 줄이면 맨 앞의 한두 글자(네모를 읽은 것)를 뗀다
        let swallowed = kind == "checkbox" && t.x <= b.x + b.w;
        match text.split_once(char::is_whitespace) {
            Some((first, rest)) if swallowed && xware_host::tidy::icon_like(first) && !rest.trim().is_empty() => rest.trim().to_string(),
            _ => text.to_string(),
        }
    })
}
//#endregion

//#region 글자 위치 찾기와 범위 선택 — 화면의 글을 이 Mac 에서 읽어 글자 구간의 상자를 얻고, 사람처럼 클릭 + Shift+클릭으로 고른 뒤 복사해서 확인한다
struct TextMatch {
    line: String,
    matched: String,
    /// 화면 픽셀: 상자 x, y, w, h
    rect: (i64, i64, i64, i64),
    confidence: f64,
}

impl TextMatch {
    fn mid_y(&self) -> i64 {
        self.rect.1 + self.rect.3 / 2
    }
    fn json(&self) -> Value {
        json!({ "text": self.matched, "line": self.line, "start": { "x": self.rect.0, "y": self.mid_y() }, "end": { "x": self.rect.0 + self.rect.2, "y": self.mid_y() },
            "box": { "x": self.rect.0, "y": self.rect.1, "w": self.rect.2, "h": self.rect.3 }, "lineHeight": self.rect.3, "confidence": self.confidence })
    }
}

fn locate_text(server: &mut Server, vm: &fusion::Vm, query: &str, region: Option<&Value>, exact: bool, loose: bool) -> Res<Vec<TextMatch>> {
    if query.trim().is_empty() {
        return Err(Fail::new("bad_args", "query must not be empty."));
    }
    let (data, (iw, ih), (rx, ry, rw, rh), _) = linux_frame(server, vm, region)?;
    if iw < 2.0 || ih < 2.0 {
        return Err(Fail::new("capture_failed", "The screen picture is empty (the guest display may be off or locked)."));
    }
    let options = xware_host::ocr::Options { no_correction: exact, custom_words: Vec::new(), find: Some(query.to_string()), loose, words: false };
    let languages = ["ko-KR", "en-US"];
    let lines = match xware_host::ocr::read_base64(&data, iw, ih, &languages, &options) {
        Ok(l) => l,
        Err(first) => ocr_in_child(&data, iw, ih, &languages, &options).map_err(|_| first)?,
    };
    let (sx, sy) = (rw / iw, rh / ih);
    let mut out = Vec::new();
    for l in lines {
        for (r, matched) in &l.hits {
            out.push(TextMatch { line: l.text.clone(), matched: matched.clone(), rect: ((rx + r.0 * sx).round() as i64, (ry + r.1 * sy).round() as i64, (r.2 * sx).round() as i64, (r.3 * sy).round() as i64), confidence: (l.confidence as f64 * 100.0).round() / 100.0 });
        }
    }
    // 똑같은 글이 화면에 있으면 닮은 다른 낱말은 내지 않는다(한지호를 찾는데 한지혜가 함께 나오지 않게)
    if loose {
        let want = query.to_lowercase();
        if out.iter().any(|m| m.matched.to_lowercase() == want) {
            out.retain(|m| m.matched.to_lowercase() == want);
        }
    }
    Ok(out)
}

/// 견줄 때는 대소문자와 띄어쓰기의 차이를 보지 않는다
fn squeeze(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect()
}

fn select_text(server: &mut Server, vm: &fusion::Vm, args: &Value) -> Res<Value> {
    let started = std::time::Instant::now();
    let query = str_arg(args, "query")?;
    let nth = args.get("occurrence").and_then(|v| v.as_u64()).unwrap_or(1).max(1) as usize;
    let found = locate_text(server, vm, query, args.get("region").filter(|r| r.is_object()), args.get("exact").and_then(|v| v.as_bool()).unwrap_or(false), args.get("loose").and_then(|v| v.as_bool()).unwrap_or(false))?;
    let Some(m) = found.get(nth - 1) else {
        return Err(Fail::new("text_not_found", if found.is_empty() { "That text was not found on the screen. OCR can misread a word: try a shorter, plainer piece of it, or scroll it into view.".to_string() } else { format!("The text appears {} time(s); there is no occurrence {nth}.", found.len()) }));
    };
    let vmx = vm.vmx.clone();
    let y = m.mid_y();
    let char_w = (m.rect.2 as f64 / m.matched.chars().count().max(1) as f64).max(2.0);
    let before = server.agent_call(&vmx, "clipboard_get", json!({})).ok().and_then(|r| r["text"].as_str().map(|s| s.to_string()));
    let want = squeeze(query);
    // 고른 것을 복사해 읽는다. 앞의 클립보드와 같은 글이 그대로 남아 있는 것을 「복사됨」으로 읽지 않게, 먼저 표식을 넣어 둔다
    let copy = |server: &mut Server| -> Res<String> {
        let marker = format!("xware-select-{}", xware_proto::auth::nonce());
        server.agent_call(&vmx, "clipboard_set", json!({ "text": marker }))?;
        server.agent_call(&vmx, "key", json!({ "key": "c", "modifiers": ["ctrl"], "settleMs": 0 }))?;
        // 길어도 1.5초만 기다린다. 읽기가 실패해도(리눅스: 클립보드 주인이 답하지 않으면 2초 걸린다) 복사가 안 된 것으로 본다
        let waiting = std::time::Instant::now();
        while waiting.elapsed() < Duration::from_millis(1500) {
            std::thread::sleep(Duration::from_millis(80));
            if let Ok(now) = server.agent_call(&vmx, "clipboard_get", json!({})) {
                match now["text"].as_str() {
                    Some(t) if t != marker => return Ok(t.to_string()),
                    _ => {}
                }
            }
        }
        Ok(String::new())
    };
    let place = |server: &mut Server, start_x: i64, end_x: i64| -> Res<()> {
        server.agent_call(&vmx, "click", json!({ "x": start_x, "y": y, "settleMs": 0 }))?;
        std::thread::sleep(Duration::from_millis(120));
        server.agent_call(&vmx, "click", json!({ "x": end_x, "y": y, "modifiers": ["shift"], "settleMs": 0 }))?;
        std::thread::sleep(Duration::from_millis(120));
        Ok(())
    };
    let (mut start_x, end_x) = (m.rect.0, m.rect.0 + m.rect.2);
    place(server, start_x, end_x)?;
    let mut actual = copy(server)?;
    let mut corrections = 0;
    let mut log: Vec<String> = Vec::new();
    // 맞았다 = 글자가 같고(대소문자·안쪽 띄어쓰기는 보지 않는다) 앞뒤에 딸려 온 빈칸이 없다
    let fits = |a: &str| squeeze(a) == want && a.trim() == a;
    // 아무것도 복사되지 않았으면 고를 수 없는 글이다(제목·라벨·버튼) — 자리를 옮겨 가며 더 누르지 않는다
    while !fits(&actual) && !actual.is_empty() && corrections < 3 {
        let got = squeeze(&actual);
        corrections += 1;
        if got == want {
            // 글자는 맞는데 빈칸이 딸려 왔다(실측: 「오후 회의 」, 「 fox」) — 뒤의 것은 Shift+왼쪽으로, 앞의 것은 시작점을 옮겨 뗀다
            let trailing = actual.chars().rev().take_while(|c| c.is_whitespace()).count();
            if trailing > 0 {
                server.agent_call(&vmx, "key", json!({ "key": "left", "modifiers": ["shift"], "count": trailing, "settleMs": 0 }))?;
                log.push(format!("dropped {trailing} trailing space(s)"));
            } else {
                start_x += (char_w * 0.6).round() as i64;
                place(server, start_x, end_x)?;
                log.push(format!("dropped a leading space: start moved to x {start_x}"));
            }
        } else if !got.is_empty() && got.starts_with(&want) {
            // 끝이 넘쳤다 → Shift+왼쪽
            let extra = actual.trim_end().chars().count().saturating_sub(query.trim().chars().count()).max(1);
            server.agent_call(&vmx, "key", json!({ "key": "left", "modifiers": ["shift"], "count": extra, "settleMs": 0 }))?;
            log.push(format!("end shortened by {extra}"));
        } else if !got.is_empty() && want.starts_with(&got) {
            // 끝이 모자랐다 → Shift+오른쪽
            let missing = query.trim().chars().count().saturating_sub(actual.trim().chars().count()).max(1);
            server.agent_call(&vmx, "key", json!({ "key": "right", "modifiers": ["shift"], "count": missing, "settleMs": 0 }))?;
            log.push(format!("end extended by {missing}"));
        } else {
            // 앞이 어긋났다(앞에 글자가 더 붙었거나 빠졌다) → 시작점을 글자 폭만큼 옮겨 다시 고른다
            // 옮기는 폭은 고칠 때마다 반으로 줄인다 — 같은 폭으로 오가면 한 글자를 사이에 두고 넘나들기만 한다(실측: 339 → 330 → 339)
            let lead_extra = got.len() > want.len() && got.ends_with(&want);
            let step = ((char_w * 0.6) / (1u32 << (corrections - 1).min(3)) as f64).round().max(2.0) as i64;
            start_x += if lead_extra { step } else { -step };
            place(server, start_x, end_x)?;
            log.push(format!("start moved to x {start_x}"));
        }
        std::thread::sleep(Duration::from_millis(120));
        actual = copy(server)?;
    }
    // 클립보드를 되돌린다(고른 범위는 그대로 둔다)
    let restored = match &before {
        Some(b) => server.agent_call(&vmx, "clipboard_set", json!({ "text": b })).is_ok(),
        None => server.agent_call(&vmx, "clipboard_set", json!({ "text": "" })).is_ok(),
    };
    let selected = fits(&actual);
    Ok(json!({ "selected": selected, "expected": query, "actual": actual, "method": "click + shift-click, verified by copying", "corrections": corrections, "correctionLog": log,
        "at": m.json(), "occurrences": found.len(), "clipboardRestored": restored, "elapsedMs": started.elapsed().as_millis() as u64,
        "note": if selected { Value::from("The selection is in place: the next key acts on it.") } else if actual.is_empty() { Value::from(if found.len() > nth { format!("Nothing could be copied at occurrence {nth}: that text is probably not selectable there (a title, a label, a button). The text appears {} times on screen: try occurrence {}.", found.len(), nth + 1) } else { "Nothing could be copied: the text may not be selectable here, or the app does not copy with Ctrl+C. Look at the screen.".to_string() }) } else if found.len() > nth { Value::from(format!("The selection does not match what was asked for after the corrections. The text appears {} times on screen and this occurrence may be one that cannot be selected (a window title repeats the first line of a document): try occurrence {}. Do not act on this selection blindly.", found.len(), nth + 1)) } else { Value::from("The selection does not match what was asked for after the corrections. Look at the screen; do not act on it blindly.") } }))
}
//#endregion

//#region 붙여넣기 — 글을 게스트의 클립보드에 넣고 붙여넣기 단축키를 누른 뒤, 클립보드를 되돌린다
/// (결과, 걸린 ms). 글의 길이와 무관하게 한 번에 들어간다
pub fn paste_into_guest(server: &mut Server, vmx: &str, text: &str, terminal: bool, restore: bool, settle_ms: Option<u64>) -> Res<(Value, u64)> {
    let started = std::time::Instant::now();
    let before = if restore { server.agent_call(vmx, "clipboard_get", json!({})).ok().and_then(|r| r["text"].as_str().map(|s| s.to_string())) } else { None };
    server.agent_call(vmx, "clipboard_set", json!({ "text": text }))?;
    std::thread::sleep(Duration::from_millis(60));
    let mut key = json!({ "key": "v", "modifiers": if terminal { json!(["ctrl", "shift"]) } else { json!(["ctrl"]) } });
    if let Some(ms) = settle_ms {
        key["settleMs"] = ms.into();
    }
    let pressed = server.agent_call(vmx, "key", key)?;
    // 붙여 넣는 쪽이 클립보드를 읽어 갈 틈을 준 뒤에 되돌린다
    let mut restored = Value::Null;
    if restore {
        std::thread::sleep(Duration::from_millis(250));
        restored = match &before {
            Some(b) => server.agent_call(vmx, "clipboard_set", json!({ "text": b })).is_ok().into(),
            None => Value::from("nothing to put back (the clipboard held no text)"),
        };
    }
    let ms = started.elapsed().as_millis() as u64;
    Ok((json!({ "pasted": true, "chars": text.chars().count(), "shortcut": if terminal { "ctrl+shift+v" } else { "ctrl+v" }, "clipboardRestored": restored, "elapsedMs": ms, "after": pressed.get("after").cloned().unwrap_or(Value::Null), "note": "Sent, not confirmed: an app can refuse a paste. Look at the screen." }), ms))
}
//#endregion

//#region 입력 칸 여러 개를 한 번에 채운다(fill) — 칸마다 누르기·모두 선택·붙여넣기를 이 Mac 에서 이어 보낸다
fn fill_fields(server: &mut Server, vm: &fusion::Vm, args: &Value) -> Res<Value> {
    let started = std::time::Instant::now();
    let fields = args.get("fields").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    if fields.is_empty() {
        return Err(Fail::new("bad_args", "fields is empty."));
    }
    let vmx = vm.vmx.clone();
    // 게스트 클립보드는 한 번만 기억했다가 끝에 되돌린다(칸마다 되돌리면 칸당 0.3초가 더 든다)
    let before = server.agent_call(&vmx, "clipboard_get", json!({})).ok().and_then(|r| r["text"].as_str().map(|s| s.to_string()));
    // 칸 사이에서는 화면이 가라앉기를 오래 기다리지 않는다(실측: 늘 움직이는 페이지에서 호출마다 1.5초씩 기다려 칸당 2.2초가 들었다)
    let quick = 80u64;
    let mut done = 0usize;
    let mut failed: Option<Value> = None;
    // 기본으로 되읽는다(실측: 포커스가 안 들어간 칸을 모르고 지나가 뒤 칸들이 틀어졌다). 끄면 칸당 약 0.4초가 준다
    let verify = args.get("verify").and_then(|v| v.as_bool()).unwrap_or(true);
    let stop_on_mismatch = args.get("stopOnMismatch").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut checks: Vec<Value> = Vec::new();
    let (mut differs, mut unreadable) = (0usize, 0usize);
    for (i, f) in fields.iter().enumerate() {
        let step = (|| -> Res<()> {
            let text = f.get("text").and_then(|v| v.as_str()).unwrap_or("");
            //#region 칸으로 간다: Tab 으로, 또는 눌러서
            if let Some(n) = f.get("tab").and_then(|v| v.as_u64()) {
                server.agent_call(&vmx, "key", json!({ "key": "tab", "count": n, "settleMs": quick, "maxWaitMs": 300 }))?;
            } else {
                let mut at = json!({ "settleMs": quick, "maxWaitMs": 300 });
                for k in ["x", "y", "target"] {
                    if let Some(v) = f.get(k) {
                        at[k] = v.clone();
                    }
                }
                if at.get("target").is_some() {
                    if let Some(scene) = args.get("scene") {
                        at["scene"] = scene.clone();
                    }
                    // Windows 의 scene 번호는 에이전트가 풀고, 이 Mac 이 만든 번호(detect·Linux scene)는 여기서 좌표로 푼다
                    let host_made = at.get("scene").and_then(|v| v.as_u64()).map(|n| n >= 1_000_000).unwrap_or(false);
                    if host_made || fusion::is_linux_guest(&vmx) {
                        resolve_host_targets(server, &vmx, &mut at)?;
                    }
                } else if at.get("x").is_none() || at.get("y").is_none() {
                    return Err(Fail::new("bad_args", format!("fields[{i}] needs x and y, a target, or tab.")));
                }
                server.agent_call(&vmx, "click", at)?;
            }
            //#endregion
            if f.get("clear").and_then(|v| v.as_bool()).unwrap_or(true) {
                server.agent_call(&vmx, "key", json!({ "key": "a", "modifiers": ["ctrl"], "settleMs": quick, "maxWaitMs": 300 }))?;
                if text.is_empty() {
                    server.agent_call(&vmx, "key", json!({ "key": "delete", "settleMs": quick, "maxWaitMs": 300 }))?;
                }
            }
            if !text.is_empty() {
                server.agent_call(&vmx, "clipboard_set", json!({ "text": text }))?;
                std::thread::sleep(Duration::from_millis(60));
                server.agent_call(&vmx, "key", json!({ "key": "v", "modifiers": ["ctrl"], "settleMs": quick, "maxWaitMs": 300 }))?;
                // 붙여 넣는 쪽이 클립보드를 읽어 갈 틈
                std::thread::sleep(Duration::from_millis(120));
            }
            //#region 되읽기 — 칸을 모두 선택해 복사하고 넣으려던 글과 견준다. then(Enter 일 수 있다)을 누르기 전에 한다
            if verify {
                // 붙여 넣은 글이 클립보드에 그대로 남아 있으므로, 복사가 아무 일도 안 하면 「같다」로 보인다 — 표식을 먼저 넣는다
                let marker = format!("xware-fill-check-{i}-{}", std::process::id());
                server.agent_call(&vmx, "clipboard_set", json!({ "text": marker }))?;
                server.agent_call(&vmx, "key", json!({ "key": "a", "modifiers": ["ctrl"], "settleMs": quick, "maxWaitMs": 300 }))?;
                server.agent_call(&vmx, "key", json!({ "key": "c", "modifiers": ["ctrl"], "settleMs": quick, "maxWaitMs": 300 }))?;
                std::thread::sleep(Duration::from_millis(80));
                let got = server.agent_call(&vmx, "clipboard_get", json!({})).ok().and_then(|r| r["text"].as_str().map(|s| s.to_string())).unwrap_or_default();
                let same = |a: &str, b: &str| a.trim().replace("\r\n", "\n") == b.trim().replace("\r\n", "\n");
                let keeps = f.get("clear").and_then(|v| v.as_bool()) == Some(false);
                // 표식이 그대로면 복사가 아무것도 못 가져온 것(빈 칸, 또는 글 칸이 아닌 곳). 빈 글이 오면 가려진 칸이다(실측: Firefox 의 비밀번호 칸은 클립보드를 비운다)
                let row = if got == marker || got.is_empty() {
                    // 비우려던 칸이면 그것이 곧 맞은 것이다
                    if text.is_empty() { json!([i, "ok"]) } else { unreadable += 1; json!([i, "unreadable"]) }
                } else if same(&got, text) || (keeps && got.contains(text)) {
                    json!([i, "ok"])
                } else {
                    differs += 1;
                    json!([i, "differs", got.chars().take(200).collect::<String>()])
                };
                let bad = row[1] != "ok";
                checks.push(row);
                // 선택을 풀어 캐럿을 끝에 둔다(되읽기 전과 같은 상태). 맞게 든 칸에서만 — 포커스가 칸 밖이면 Ctrl+End 가 페이지를 맨 아래로 굴려 뒤 칸의 좌표가 어긋난다
                if !bad {
                    server.agent_call(&vmx, "key", json!({ "key": "end", "modifiers": ["ctrl"], "settleMs": quick, "maxWaitMs": 300 }))?;
                }
                if bad && stop_on_mismatch {
                    return Err(Fail::new("field_mismatch", "The field does not hold the text asked for (see checks). Stopped before the next field because stopOnMismatch is true."));
                }

            }
            //#endregion
            if let Some(k) = f.get("then").and_then(|v| v.as_str()) {
                server.agent_call(&vmx, "key", json!({ "key": k, "settleMs": quick, "maxWaitMs": 300 }))?;
            }
            Ok(())
        })();
        match step {
            Ok(()) => done += 1,
            Err(e) => {
                failed = Some(json!({ "field": i, "error": e.code, "message": e.message }));
                break;
            }
        }
    }
    let restored = match &before {
        Some(b) => server.agent_call(&vmx, "clipboard_set", json!({ "text": b })).is_ok().into(),
        None => Value::from("nothing to put back (the clipboard held no text)"),
    };
    store::journal("fill", &vmx, &format!("{done}/{} fields", fields.len()), if failed.is_none() { "ok" } else { "partial" });
    let note = if !verify {
        "Nothing here was read back (verify false). When a field was reached with tab, check the form afterwards: a miscounted Tab puts every later text one field off."
    } else if differs + unreadable == 0 {
        "Every field was read back (select all + copy) and holds the text asked for."
    } else {
        "Each field was read back with select all + copy. differs: the field holds something else (third column) - a field that reformats its value (amount, phone, date) differs legitimately, but a whole page of text there means the focus was not in a field, so the text did not go in. unreadable: the copy gave nothing, which is normal for a password field and otherwise means the focus was not in a text field. Look at those fields before going on."
    };
    Ok(json!({ "filled": done, "of": fields.len(), "failed": failed, "verified": verify, "checkColumns": ["field", "result", "holds"], "checks": checks, "counts": { "differs": differs, "unreadable": unreadable },
        "clipboardRestored": restored, "elapsedMs": started.elapsed().as_millis() as u64, "note": note }))
}
//#endregion

//#region 리눅스 게스트의 눈 — 화면의 글자를 이 Mac 에서 읽어(Vision) 자리와 함께 낸다
/// 화면(또는 그 한 구역)을 받아 온다: (base64 그림, 그림 크기, 그 그림이 덮는 화면 구역, 누가 찍었나)
fn linux_frame(server: &mut Server, vm: &fusion::Vm, region: Option<&Value>) -> Res<(String, (f64, f64), (f64, f64, f64, f64), &'static str)> {
    let mut a = json!({ "quality": 92, "maxWidth": 8000 });
    if let Some(r) = region {
        a["region"] = r.clone();
    }
    match server.agent_call(&vm.vmx, "screenshot", a) {
        Ok(r) => {
            let data = r["data"].as_str().unwrap_or_default().to_string();
            let f = |v: &Value| v.as_f64().unwrap_or(0.0);
            Ok((data, (f(&r["image"]["w"]), f(&r["image"]["h"])), (f(&r["region"]["x"]), f(&r["region"]["y"]), f(&r["region"]["w"]), f(&r["region"]["h"])), "guest agent"))
        }
        // 에이전트가 못 찍으면 호스트에서 찍는다(전체 화면, 제 크기)
        Err(e) if matches!(e.code.as_str(), "capture_failed" | "agent_not_connected" | "agent_not_installed") => {
            let out = host_shot(&vm.vmx, 8000)?;
            let (_, data) = out.image.ok_or_else(|| Fail::new("capture_failed", "The host capture returned no picture."))?;
            let f = |v: &Value| v.as_f64().unwrap_or(0.0);
            let (w, h) = (f(&out.result["image"]["w"]), f(&out.result["image"]["h"]));
            let (sw, sh) = (f(&out.result["screen"]["w"]).max(w), f(&out.result["screen"]["h"]).max(h));
            //#region 구역을 달라고 했으면 호스트 그림에서 그 구역만 잘라 준다(실측: 에이전트 캡처가 잠깐 죽은 사이 구역이 무시되어 화면 전체의 글이 돌아왔다)
            if let Some(r) = region {
                let g = |k: &str| r[k].as_f64().unwrap_or(0.0);
                let (kx, ky) = (w / sw.max(1.0), h / sh.max(1.0));
                let cut = xware_host::pixels::Box4 { x: (g("x") * kx).round() as i32, y: (g("y") * ky).round() as i32, w: (g("w") * kx).round() as i32, h: (g("h") * ky).round() as i32 };
                let cropped = base64_decode(&data).and_then(|b| xware_host::pixels::decode(&b).ok()).and_then(|p| xware_host::pixels::crop(&p, cut)).and_then(|p| xware_host::pixels::encode_jpeg(&p, 90).ok().map(|j| (base64(&j), p.w as f64, p.h as f64)));
                if let Some((d, cw, ch)) = cropped {
                    return Ok((d, (cw, ch), (cut.x.max(0) as f64 / kx, cut.y.max(0) as f64 / ky, cw / kx, ch / ky), "host"));
                }
            }
            //#endregion
            Ok((data, (w, h), (0.0, 0.0, sw, sh), "host"))
        }
        Err(e) => Err(e),
    }
}

fn reading_note(exact: bool, verify: bool, expected: usize) -> Value {
    json!({ "dictionaryCorrection": !exact, "expectedWords": expected, "verified": verify,
        "agrees": if verify { Value::from("true when a second reading (with dictionary correction switched the other way) gave exactly the same text at that place; false means the two readings differ, so look at that line in a picture") } else { Value::Null } })
}

/// 글자 읽기를 새 프로세스에서 한다(`xware-mcp ocr --json …`). 그림은 임시 파일로 넘기고 곧 지운다
fn ocr_in_child(data_base64: &str, w: f64, h: f64, languages: &[&str], options: &xware_host::ocr::Options) -> Res<Vec<xware_host::ocr::Line>> {
    let fail = |m: String| Fail::new("ocr_failed", m);
    let bytes = base64_decode(data_base64).ok_or_else(|| fail("the picture could not be decoded".into()))?;
    let path = std::env::temp_dir().join(format!("xware-ocr-{}-{}.img", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)));
    std::fs::write(&path, bytes).map_err(|e| fail(e.to_string()))?;
    let exe = std::env::current_exe().map_err(|e| fail(e.to_string()))?;
    let out = std::process::Command::new(exe).args(["ocr", "--json", &path.to_string_lossy(), &w.to_string(), &h.to_string(), &languages.join(","), &json!({ "noCorrection": options.no_correction, "customWords": options.custom_words, "find": options.find, "loose": options.loose, "words": options.words }).to_string()]).output();
    let _ = std::fs::remove_file(&path);
    let out = out.map_err(|e| fail(e.to_string()))?;
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| fail(format!("the helper process gave no answer: {e}")))?;
    if let Some(code) = v["error"].as_str() {
        return Err(Fail::new(code, v["message"].as_str().unwrap_or("").to_string()));
    }
    Ok(v["lines"].as_array().map(|a| a.iter().map(|r| xware_host::ocr::Line { text: r[0].as_str().unwrap_or("").to_string(), rect: (r[1].as_f64().unwrap_or(0.0), r[2].as_f64().unwrap_or(0.0), r[3].as_f64().unwrap_or(0.0), r[4].as_f64().unwrap_or(0.0)), confidence: r[5].as_f64().unwrap_or(0.0) as f32, hits: r[6].as_array().map(|h| h.iter().map(|x| ((x[0].as_f64().unwrap_or(0.0), x[1].as_f64().unwrap_or(0.0), x[2].as_f64().unwrap_or(0.0), x[3].as_f64().unwrap_or(0.0)), x[4].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default(), words: r[7].as_array().map(|h| h.iter().map(|x| ((x[0].as_f64().unwrap_or(0.0), x[1].as_f64().unwrap_or(0.0), x[2].as_f64().unwrap_or(0.0), x[3].as_f64().unwrap_or(0.0)), x[4].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default() }).collect()).unwrap_or_default())
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u8);
    for b in text.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=') {
        let v = T.iter().position(|t| *t == b)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Linux 게스트의 read_text 와 scene: 화면의 글줄을 읽어 화면 좌표와 함께 낸다. scene 은 번호를 붙여 기억해 두고, click 의 target 이 그 번호를 쓴다
fn linux_eyes(server: &mut Server, name: &str, vm: &fusion::Vm, args: &Value) -> Res<Output> {
    let started = std::time::Instant::now();
    let (data, (iw, ih), (rx, ry, rw, rh), source) = linux_frame(server, vm, args.get("region").filter(|r| r.is_object()))?;
    if iw < 2.0 || ih < 2.0 {
        return Err(Fail::new("capture_failed", "The screen picture is empty (the guest display may be off or locked)."));
    }
    let language = args.get("language").and_then(|v| v.as_str());
    // 언어는 늘 「한국어, 영어」 한 가지 구성으로 읽는다(한국어 모델이 라틴 글자도 읽는다).
    //   실측(2026-11-28): 구성을 바꾸면(en-US 만, 또는 en-US 를 앞에) Vision 이 오류를 냈고(CRImageReaderError 1),
    //   구성이 바뀔 때마다 모델 준비에 15~18초가 다시 들었다. 그래서 부르는 쪽의 language 는 받되 구성은 바꾸지 않는다
    let _ = language;
    let languages: Vec<&str> = vec!["ko-KR", "en-US"];
    //#region 읽는 방식 — exact: 사전 교정을 끈다(이름·코드). expect: 나올 법한 낱말(명단). verify: 교정을 켠 것과 끈 것을 둘 다 읽어 서로 같은지 본다
    let exact = args.get("exact").and_then(|v| v.as_bool()).unwrap_or(false);
    let verify = args.get("verify").and_then(|v| v.as_bool()).unwrap_or(false);
    let expect: Vec<String> = args.get("expect").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).take(500).collect()).unwrap_or_default();
    let options = xware_host::ocr::Options { no_correction: exact, custom_words: expect.clone(), find: None, loose: false, words: false };
    let read_once = |o: &xware_host::ocr::Options| -> Res<Vec<xware_host::ocr::Line>> {
        match xware_host::ocr::read_base64(&data, iw, ih, &languages, o) {
            Ok(l) => Ok(l),
            // 실측(2026-11-28): 새로 설치된 프로그램이 Vision 을 처음 쓸 때(모델 준비에 약 15초) 그 프로세스의 **그다음 읽기들이 곧바로 실패**했다
            //   (CRImageReaderError 1). 새 프로세스에서는 된다 — 그래서 실패하면 제 자식으로 한 번 더 읽는다
            Err(first) => ocr_in_child(&data, iw, ih, &languages, o).map_err(|_| first),
        }
    };
    let lines = read_once(&options)?;
    // 다른 방식으로 한 번 더 읽은 것. 같은 자리의 줄이 같은 글이면 「agrees」
    let second = if verify { Some(read_once(&xware_host::ocr::Options { no_correction: !exact, custom_words: expect.clone(), find: None, loose: false, words: false })?) } else { None };
    let agrees = |l: &xware_host::ocr::Line| -> Option<bool> {
        let other = second.as_ref()?;
        let (cx, cy) = (l.rect.0 + l.rect.2 / 2.0, l.rect.1 + l.rect.3 / 2.0);
        let hit = other.iter().find(|o| cx >= o.rect.0 && cx <= o.rect.0 + o.rect.2 && cy >= o.rect.1 && cy <= o.rect.1 + o.rect.3);
        Some(hit.map(|o| o.text == l.text).unwrap_or(false))
    };
    //#endregion
    let words: Vec<String> = args.get("query").and_then(|v| v.as_str()).unwrap_or("").to_lowercase().split_whitespace().map(|w| w.to_string()).collect();
    // 느슨한 찾기는 똑같은 글이 든 줄이 하나도 없을 때만 쓴다
    let loose_query = args.get("loose").and_then(|v| v.as_bool()).unwrap_or(false) && !lines.iter().any(|l| words.iter().all(|w| l.text.to_lowercase().contains(w)));
    let (sx, sy) = (rw / iw, rh / ih);
    let mut rows: Vec<Value> = Vec::new();
    let mut points: Vec<(i64, i64)> = Vec::new();
    let max = args.get(if name == "scene" { "maxTargets" } else { "maxLines" }).and_then(|v| v.as_u64()).unwrap_or(if name == "scene" { 120 } else { 400 }) as usize;
    let total = lines.len();
    for l in lines {
        let has = |w: &String| l.text.to_lowercase().contains(w) || (loose_query && xware_host::fuzzy::contains(&l.text, w).is_some());
        if !words.iter().all(has) || rows.len() >= max {
            continue;
        }
        let (x, y, w, h) = (rx + l.rect.0 * sx, ry + l.rect.1 * sy, l.rect.2 * sx, l.rect.3 * sy);
        let (cx, cy) = ((x + w / 2.0).round() as i64, (y + h / 2.0).round() as i64);
        if name == "scene" {
            let mut row = vec![json!(rows.len() + 1), json!("text"), json!(l.text), json!(cx), json!(cy), json!((l.confidence as f64 * 100.0).round() / 100.0)];
            if let Some(a) = agrees(&l) {
                row.push(a.into());
            }
            rows.push(Value::Array(row));
            points.push((cx, cy));
        } else {
            let mut row = vec![json!(l.text), json!(cx), json!(cy), json!(w.round() as i64), json!(h.round() as i64), json!((l.confidence as f64 * 100.0).round() / 100.0)];
            if let Some(a) = agrees(&l) {
                row.push(a.into());
            }
            rows.push(Value::Array(row));
        }
    }
    let elapsed = started.elapsed().as_millis() as u64;
    if name == "read_text" {
        return plain(json!({
            "region": { "x": rx as i64, "y": ry as i64, "w": rw as i64, "h": rh as i64 },
            "lineColumns": if verify { json!(["text", "x", "y", "w", "h", "confidence", "agrees"]) } else { json!(["text", "x", "y", "w", "h", "confidence"]) }, "reading": reading_note(exact, verify, expect.len()), "lines": rows, "counts": { "lines": total, "listed": rows.len() },
            "language": languages.join("+"), "readBy": "macOS Vision on this Mac", "pictureFrom": source, "elapsedMs": elapsed,
            "note": "Read by OCR on the Mac from a picture of the guest screen: letters can be wrong (l/I/1, O/0), and an icon next to a word is sometimes read as a stray letter in front of it. confidence is the recognizer's own score and is coarse: it comes in three steps (0.3, 0.5, 1.0), correct Korean lines often get 0.5 and wrong lines sometimes get 1.0 (measured), so it is NOT a filter for names. For names and other text that must be exact: pass exact true (no dictionary correction, which otherwise rewrites words it does not know), pass expect with the names you are looking for, pass verify true to read twice and get agrees per line, and before anything that cannot be undone look at that line with screenshot and a region. x and y are the centre in screen pixels, ready for click.",
        }));
    }
    // scene: 번호를 기억해 둔다. 새 scene 이 앞의 것을 낡게 한다
    let id = remember_scene(server, &vm.vmx, points);
    plain(json!({
        "scene": id, "window": null, "screen": { "x": rx as i64, "y": ry as i64, "w": rw as i64, "h": rh as i64 },
        "targetColumns": if verify { json!(["n", "role", "name", "x", "y", "confidence", "agrees"]) } else { json!(["n", "role", "name", "x", "y", "confidence"]) }, "reading": reading_note(exact, verify, expect.len()), "targets": rows, "counts": { "textLines": total, "listed": rows.len() },
        "ocr": { "language": languages.join("+"), "readBy": "macOS Vision on this Mac", "pictureFrom": source },
        "elapsedMs": elapsed,
        "note": "Linux guest: there is no accessibility tree, so every target is a line of visible text read by OCR (role text). Letters can be wrong, positions are measured. confidence is coarse (0.3, 0.5 or 1.0; correct Korean lines often get 0.5 and wrong lines sometimes get 1.0), so it is not a filter for names: use exact, expect and verify (see read_text), and before an action that cannot be undone look at that line with screenshot and a region. Things without text (icons, image buttons, empty fields) are not listed: find those in a screenshot and click by coordinates. The scene goes stale when the screen changes: take a new one after scrolling or opening something.",
    }))
}

//#region 새 창이 떴는가 — 창 목록이 없는 게스트에서: 손짓 전의 화면과 견주어 넓은 한 구역이 바뀌고 멎었는지를 본다
/// 견주기용 작은 화면 그림(밝기만): (너비, 높이, 밝기들, 화면 너비 / 그림 너비)
fn small_look(server: &mut Server, vmx: &str) -> Res<(usize, usize, Vec<u8>, f64)> {
    let r = server.agent_call(vmx, "screenshot", json!({ "maxWidth": 400, "quality": 70 }))?;
    let bytes = base64_decode(r["data"].as_str().unwrap_or_default()).ok_or_else(|| Fail::new("capture_failed", "the picture could not be decoded"))?;
    let p = xware_host::pixels::decode(&bytes)?;
    let gray = p.rgb.chunks_exact(3).map(|c| ((c[0] as u32 * 30 + c[1] as u32 * 59 + c[2] as u32 * 11) / 100) as u8).collect();
    let scale = r["region"]["w"].as_f64().unwrap_or(p.w as f64) / (p.w.max(1) as f64);
    Ok((p.w, p.h, gray, scale))
}

/// 두 그림에서 달라진 점의 비율(%)과 달라진 곳을 두른 네모(그림 픽셀: x0, y0, x1, y1)
fn look_diff(a: &(usize, usize, Vec<u8>, f64), b: &(usize, usize, Vec<u8>, f64)) -> (f64, Option<(usize, usize, usize, usize)>) {
    if a.0 != b.0 || a.1 != b.1 || a.2.len() != b.2.len() {
        return (100.0, None);
    }
    let (w, h) = (a.0, a.1);
    // JPEG 잡티는 넘긴다
    let changed: Vec<bool> = a.2.iter().zip(&b.2).map(|(p, q)| (*p as i16 - *q as i16).abs() >= 28).collect();
    let n = changed.iter().filter(|c| **c).count();
    // 네모는 가장 많이 바뀐 한 덩어리만 두른다 — 새 창이 뜨면 도크의 아이콘들도 자리를 옮겨, 전부 두르면 화면 끝에서 끝까지가 된다
    let mut cols = vec![0u32; w];
    for (i, c) in changed.iter().enumerate() {
        cols[i % w] += *c as u32;
    }
    // 바뀐 세로줄들을, 바뀌지 않은 세로줄이 너비의 3% 넘게 이어지는 데서 끊어 묶는다
    let gap = (w / 33).max(2);
    let mut runs: Vec<(usize, usize, u32)> = Vec::new();
    let mut quiet = gap;
    for (x, c) in cols.iter().enumerate() {
        if *c == 0 {
            quiet += 1;
            continue;
        }
        match runs.last_mut() {
            Some(r) if quiet < gap => {
                r.1 = x;
                r.2 += c;
            }
            _ => runs.push((x, x, *c)),
        }
        quiet = 0;
    }
    let bx = runs.iter().max_by_key(|r| r.2).and_then(|&(x0, x1, _)| {
        let row_has = |y: usize| (x0..=x1).any(|x| changed[y * w + x]);
        Some((x0, (0..h).find(|&y| row_has(y))?, x1, (0..h).rev().find(|&y| row_has(y))?))
    });
    (n as f64 * 100.0 / a.2.len().max(1) as f64, bx)
}

/// 손짓 뒤: 화면이 `before` 와 넉넉히 달라지고(새 창 하나만큼) 그 뒤로 멎을 때까지 기다린다
fn linux_wait_new_window(server: &mut Server, vmx: &str, before: &(usize, usize, Vec<u8>, f64), timeout_ms: u64) -> Value {
    let started = std::time::Instant::now();
    // 새 창이라 부를 만한 크기: 바뀐 곳을 두른 네모가 화면의 4% 이상이고 그 안의 점이 화면의 1% 이상 달라졌다
    let (mut looks, mut last): (u32, Option<(usize, usize, Vec<u8>, f64)>) = (0, None);
    let mut seen: Option<(f64, (usize, usize, usize, usize))> = None;
    loop {
        std::thread::sleep(Duration::from_millis(200));
        looks += 1;
        let Ok(now) = small_look(server, vmx) else {
            // 화면을 못 받아도 시한은 지킨다
            if started.elapsed().as_millis() as u64 >= timeout_ms {
                return json!({ "met": null, "by": "comparing the screen before and after the gesture", "waitedMs": started.elapsed().as_millis() as u64, "looks": looks, "note": "The screen could not be captured while waiting. Look with screenshot." });
            }
            continue;
        };
        let (percent, bx) = look_diff(before, &now);
        let big = bx.map(|(x0, y0, x1, y1)| ((x1 - x0 + 1) * (y1 - y0 + 1)) as f64 * 100.0 / (now.0 * now.1).max(1) as f64 >= 4.0).unwrap_or(false) && percent >= 1.0;
        if big {
            seen = bx.map(|b| (percent, b));
            // 멎었는가: 바로 앞에 본 것과 같다
            let still = last.as_ref().map(|l| look_diff(l, &now).0 < 0.2).unwrap_or(false);
            if still {
                let (x0, y0, x1, y1) = bx.unwrap_or((0, 0, 0, 0));
                let k = now.3;
                return json!({ "met": true, "by": "comparing the screen before and after the gesture (Linux guests have no window list)", "waitedMs": started.elapsed().as_millis() as u64, "looks": looks,
                    "changedPercent": (percent * 10.0).round() / 10.0,
                    "changed": { "x": (x0 as f64 * k).round() as i64, "y": (y0 as f64 * k).round() as i64, "w": ((x1 - x0 + 1) as f64 * k).round() as i64, "h": ((y1 - y0 + 1) as f64 * k).round() as i64 },
                    "note": "A large part of the screen changed and then held still: most likely the new window, inside the changed box. This does not say WHICH program drew it - read the box with read_text or look with screenshot and a region before acting." });
            }
        }
        last = Some(now);
        if started.elapsed().as_millis() as u64 >= timeout_ms {
            return json!({ "met": false, "by": "comparing the screen before and after the gesture (Linux guests have no window list)", "waitedMs": started.elapsed().as_millis() as u64, "looks": looks,
                "changedPercent": seen.map(|s| (s.0 * 10.0).round() / 10.0),
                "note": if seen.is_some() { "The screen changed but never held still within the time (an animation, a video, a page still loading). Look with screenshot." } else { "Nothing large changed on the screen within the time: the program may not have opened a window, or it opened behind another one. Look with screenshot." } });
        }
    }
}
//#endregion

/// Linux 게스트에서 「이 글자가 보일 때까지(gone 이면 안 보일 때까지)」 기다린다. 화면을 받아 이 Mac 에서 글자를 읽으며 본다
fn linux_wait_text(server: &mut Server, vm: &fusion::Vm, cond: &Value) -> Res<Value> {
    let started = std::time::Instant::now();
    let want = cond.get("text").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    if want.trim().is_empty() {
        return Err(Fail::new("bad_args", "text must not be empty."));
    }
    let gone = cond.get("gone").and_then(|v| v.as_bool()).unwrap_or(false);
    let loose = cond.get("loose").and_then(|v| v.as_bool()).unwrap_or(false);
    let timeout = Duration::from_millis(cond.get("timeoutMs").and_then(|v| v.as_u64()).unwrap_or(10_000).min(120_000));
    let mut looks = 0;
    loop {
        looks += 1;
        let read = linux_eyes(server, "read_text", vm, &json!({}))?.result;
        // 한 줄 안에 그 글이 있는가(공백을 뺀 꼴로도 본다 — 글자 읽기는 띄어쓰기를 다르게 내기도 한다)
        let squeeze = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        let hit = read["lines"].as_array().and_then(|rows| rows.iter().find(|r| {
            let line = r[0].as_str().unwrap_or("").to_lowercase();
            line.contains(&want) || squeeze(&line).contains(&squeeze(&want)) || (loose && xware_host::fuzzy::contains(&line, &want).is_some())
        }).cloned());
        let met = hit.is_some() != gone;
        if met || started.elapsed() >= timeout {
            return Ok(json!({
                "met": met, "waitedMs": started.elapsed().as_millis() as u64, "looks": looks, "by": "OCR on the Mac (Linux guests have no accessibility tree)",
                "found": hit.map(|r| json!({ "text": r[0], "x": r[1], "y": r[2], "confidence": r[5] })).unwrap_or(Value::Null),
                "note": if met { Value::Null } else { Value::from("The time ran out. OCR can misread a word, so a text that is on screen can still fail to match: pass loose true (accepts a Hangul syllable read with one wrong jamo), try a shorter, plainer piece of it, or look with screenshot.") },
            }));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

//#region 이 Mac 이 만든 scene 을 파일에도 둔다 — 호출마다 새 프로세스인 CLI(`xware-mcp call`)에서도 앞 호출의 번호를 쓸 수 있게
/// 오래된 scene 은 버린다: 화면이 그동안 바뀌었을 것이다
const SCENE_KEEP_SECS: u64 = 600;

fn scene_file(vmx: &str) -> std::path::PathBuf {
    store::vm_dir(vmx).join("scene.json")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// 파일에 있는 것: (번호, 점들, 만든 때)
fn stored_scene(vmx: &str) -> Option<(u64, Vec<(i64, i64)>, u64)> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(scene_file(vmx)).ok()?).ok()?;
    let points = v["points"].as_array()?.iter().filter_map(|p| Some((p[0].as_i64()?, p[1].as_i64()?))).collect();
    Some((v["id"].as_u64()?, points, v["at"].as_u64().unwrap_or(0)))
}

/// 새 scene 의 번호를 정하고 기억한다. 번호는 파일의 것보다도 커야 한다 — 새 프로세스가 1_000_001 부터 다시 세면 옛 번호가 다른 점들에 맞아 버린다
fn remember_scene(server: &mut Server, vmx: &str, points: Vec<(i64, i64)>) -> u64 {
    let in_memory = server.host_scenes.get(vmx).map(|(n, _)| *n).unwrap_or(0);
    let on_disk = stored_scene(vmx).map(|(n, _, _)| n).unwrap_or(0);
    let id = in_memory.max(on_disk).max(1_000_000) + 1;
    // 다른 프로세스가 읽다 만 파일을 보지 않게: 옆에 쓰고 이름을 바꾼다
    let path = scene_file(vmx);
    let tmp = path.with_extension(format!("json.{}", std::process::id()));
    if store::write_private(&tmp, &json!({ "id": id, "at": now_secs(), "points": points.iter().map(|(x, y)| json!([x, y])).collect::<Vec<_>>() }).to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
    server.host_scenes.insert(vmx.to_string(), (id, points));
    id
}

/// 파일의 scene 이 이 프로세스가 아는 것보다 새것이면(다른 프로세스가 만들었다) 그것을 쓴다
fn recall_scene(server: &mut Server, vmx: &str) {
    let Some((id, points, at)) = stored_scene(vmx) else { return };
    let known = server.host_scenes.get(vmx).map(|(n, _)| *n).unwrap_or(0);
    if id > known && now_secs().saturating_sub(at) <= SCENE_KEEP_SECS {
        server.host_scenes.insert(vmx.to_string(), (id, points));
    }
}
//#endregion

/// click·hover·scroll·drag 의 target(·toTarget)이 이 Mac 이 만든 scene 의 번호면 좌표로 바꾼다
fn resolve_host_targets(server: &mut Server, vmx: &str, args: &mut Value) -> Res<()> {
    for (target, x, y) in [("target", "x", "y"), ("toTarget", "toX", "toY")] {
        let Some(n) = args.get(target).and_then(|v| v.as_u64()) else { continue };
        let scene = args.get("scene").and_then(|v| v.as_u64());
        recall_scene(server, vmx);
        let Some((id, points)) = server.host_scenes.get(vmx) else {
            return Err(Fail::new("scene_stale", "There is no scene for this guest. Call scene first, then use its target numbers."));
        };
        if scene != Some(*id) {
            return Err(Fail::new("scene_stale", format!("That scene is not the current one (current: {id}). Call scene again and use its numbers.")));
        }
        let Some((px, py)) = points.get(n as usize - 1) else {
            return Err(Fail::new("bad_args", format!("Scene {id} has {} targets; there is no target {n}.", points.len())));
        };
        if let Some(m) = args.as_object_mut() {
            m.insert(x.into(), (*px).into());
            m.insert(y.into(), (*py).into());
            m.remove(target);
        }
    }
    if let Some(m) = args.as_object_mut() {
        if !m.contains_key("target") && !m.contains_key("toTarget") {
            m.remove("scene");
        }
    }
    Ok(())
}
//#endregion

//#region 리눅스 게스트 — 로그인·에이전트 설치·점검. VMware Tools 와 게스트 계정(vmrun) 없이 호스트 키보드로 한다
/// 리눅스 게스트의 주소: VMware Tools 가 있으면 vmrun, 없으면 VMware 의 DHCP 기록
fn linux_guest_ip(vmx: &str) -> Res<String> {
    if let Some(ip) = fusion::guest_ip_from_leases(vmx) {
        return Ok(ip);
    }
    fusion::vmrun(&["getGuestIPAddress", vmx], false, Duration::from_secs(30)).map(|c| c.stdout.trim().to_string()).map_err(|e| Fail::new("guest_ip_unknown", format!("The guest's address could not be found: VMware's DHCP records hold no lease for this VM's network card, and VMware Tools did not answer ({}). The guest needs NAT networking (\"Share with my Mac\") and must have booted far enough to get an address.", e.message)))
}

/// 리눅스 로그인 화면(GDM)에서 저장된 비밀번호를 호스트 키보드로 친다.
/// ★ 화면을 볼 수 없으므로 **부르는 쪽이 로그인 화면임을 확인했을 때만**(atSignInScreen) 친다 — 열린 바탕화면에 치면 비밀번호가 창에 찍힌다
fn login_linux(server: &mut Server, args: &Value, vm: &fusion::Vm) -> Res<Output> {
    let c = creds::read(Some(&vm.vmx));
    let secret = c.guest_pass.clone().ok_or_else(|| Fail::new("guest_credentials_missing", "No password is stored for this Linux guest. Set it in the X Ware app (Settings, with this virtual machine selected)."))?;
    if secret.chars().any(|ch| mks::usage_for_char(ch).is_none() || ch == '\n' || ch == '\t') {
        return Err(Fail::new("untypable_text", "The stored password holds a character that is not on a US keyboard, so the outside keyboard cannot type it. Nothing was typed."));
    }
    if agent_here_soon(server, &vm.vmx) {
        return Err(Fail::new("not_at_sign_in", "The guest agent is connected, so a user is signed in to the desktop. Nothing was typed."));
    }
    if args.get("atSignInScreen").and_then(|v| v.as_bool()) != Some(true) {
        return Err(Fail::new("sign_in_unconfirmed", "X Ware cannot tell whether this Linux guest is showing its sign-in screen, so nothing was typed: a password typed at an open desktop lands in whatever has the keyboard. Look with vm_screenshot: if it shows the sign-in screen with the password field, call vm_login again with atSignInScreen true."));
    }
    if host_keys_marker(&vm.vmx).exists() {
        return Err(Fail::new("host_keys_lost", format!("{HOST_KEYS_LOST} Nothing was typed.")));
    }
    store::journal("vm_login", &vm.vmx, "password", "sent");
    let started = std::time::Instant::now();
    // Shift 한 번으로 꺼진 화면을 깨운다(글자가 들어가지 않는 글쇠). 사용자가 하나뿐이면 GDM 은 비밀번호 칸에서 기다린다
    mks::key(&vm.vmx, 0, mks::SHIFT)?;
    std::thread::sleep(Duration::from_millis(1200));
    mks::type_text(&vm.vmx, &secret)?;
    mks::key(&vm.vmx, 40, 0)?;
    let typed_ms = started.elapsed().as_millis() as u64;
    // 들어갔는지는 에이전트가 걸어 오는 것으로만 안다(자동 시작이 설치되어 있을 때)
    let wait = Duration::from_millis(args.get("waitForAgentMs").and_then(|v| v.as_u64()).unwrap_or(45_000).min(120_000));
    let has_token = agent::token(&vm.vmx).is_some();
    let mut connected = false;
    while has_token && started.elapsed() < wait {
        if agent_here(server, &vm.vmx) {
            connected = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    store::journal("vm_login", &vm.vmx, "", if connected { "ok" } else { "unknown" });
    plain(json!({ "typed": true, "typedMs": typed_ms, "signedIn": if connected { Value::from(true) } else { Value::Null }, "agentConnected": connected, "evidence": "caller",
        "note": if connected { Value::Null } else { Value::from(if has_token { "The password was typed and Enter pressed, but the guest agent has not called in, so whether the sign-in worked is not known. Look with vm_screenshot." } else { "The password was typed and Enter pressed. No agent is installed in this guest yet, so X Ware cannot confirm the sign-in: look with vm_screenshot, then call agent_install with desktopShowing true." }) } }))
}

/// 리눅스 게스트에 에이전트를 넣는다: 터미널을 열고(Ctrl+Alt+T) 짧은 명령 하나를 쳐서, 게스트가 이 Mac 의 일회용 주소에서 내려받게 한다.
/// 사용자 권한만 쓴다(~/.local/share/xware, 자동 시작은 ~/.config/autostart). sudo 는 쓰지 않는다
fn install_linux(server: &mut Server, args: &Value, vm: &fusion::Vm) -> Res<Output> {
    use std::io::{Read, Write};
    let autostart = args.get("autostart").and_then(|v| v.as_bool()).unwrap_or(false);
    let exe = agent_exe_for(&vm.vmx)?;
    if !fusion::is_running(&vm.vmx)? {
        return Err(Fail::new("vm_not_running", "The virtual machine is not running. Call vm_start (or doctor with fix true) first."));
    }
    // 터미널에 치려면 바탕화면이 열려 있어야 한다. 증거: 에이전트가 붙어 있다(=사용자 세션이 있다), 또는 부르는 쪽이 확인했다
    let connected_before = agent_here_soon(server, &vm.vmx);
    if !connected_before && args.get("desktopShowing").and_then(|v| v.as_bool()) != Some(true) {
        return Err(Fail::new("desktop_unconfirmed", "On a Linux guest the agent is installed through the keyboard: X Ware opens a terminal (Ctrl+Alt+T) and types one short command. That needs a signed-in desktop, and X Ware cannot see whether there is one. Look with vm_screenshot: if it shows the desktop, call agent_install again with desktopShowing true; if it shows the sign-in screen, call vm_login with atSignInScreen true first. Nothing was typed."));
    }
    if host_keys_marker(&vm.vmx).exists() {
        return Err(Fail::new("host_keys_lost", format!("{HOST_KEYS_LOST} Nothing was typed.")));
    }
    let guest_ip = linux_guest_ip(&vm.vmx)?;
    let hub_address = xware_host::hub::host_address_for(&guest_ip).ok_or_else(|| Fail::new("no_route_from_guest", format!("The guest is at {guest_ip}, but this Mac has no address on a VM network that contains it, so the agent would have nowhere to call. Use NAT networking (\"Share with my Mac\").")))?;
    let token_path = agent::token_path(&vm.vmx);
    if agent::token(&vm.vmx).is_none() {
        store::write_private(&token_path, &format!("{}{}", xware_proto::auth::nonce(), xware_proto::auth::nonce())).map_err(|e| Fail::new("store_failed", e.to_string()))?;
    }
    let token = agent::token(&vm.vmx).ok_or_else(|| Fail::new("store_failed", "the agent token could not be read back"))?;
    let config = json!({ "hub": hub_address, "vm": store::vm_key(&vm.vmx) }).to_string();
    // 허브가 떠 있어야 에이전트가 걸 곳이 있다
    server.hub()?;

    //#region 일회용 내려받기 주소
    let host_ip = hub_address.rsplit_once(':').map(|(h, _)| h).unwrap_or(&hub_address).to_string();
    let listener = std::net::TcpListener::bind((host_ip.as_str(), 0)).map_err(|e| Fail::new("install_server_failed", format!("could not open a one-time download port on {host_ip}: {e}")))?;
    listener.set_nonblocking(true).map_err(|e| Fail::new("install_server_failed", e.to_string()))?;
    let port = listener.local_addr().map_err(|e| Fail::new("install_server_failed", e.to_string()))?.port();
    let key = &xware_proto::auth::nonce()[..24];
    let base = format!("http://{host_ip}:{port}/{key}");
    let agent_bytes = std::fs::read(&exe).map_err(|e| Fail::new("agent_binary_missing", e.to_string()))?;
    // 게스트에서 도는 셸 스크립트. wget 이 없으면 curl 로 받는다. 먼저 다 받아 놓고(.new) 그 다음에 도는 에이전트를 내린다
    let mut script = format!("#!/bin/sh\nB={base}\nD=\"$HOME/.local/share/xware\"\nget() {{ wget -qO \"$2\" \"$1\" 2>/dev/null || curl -sfo \"$2\" \"$1\"; }}\nmkdir -p \"$D\" || {{ get $B/failed /dev/null; exit 1; }}\n");
    script += "for n in agent-token agent.json xware-agent; do get $B/$n \"$D/$n.new\" || { get $B/failed /dev/null; exit 1; }; done\n";
    script += "pkill -x xware-agent 2>/dev/null; sleep 1\nfor n in agent-token agent.json xware-agent; do mv -f \"$D/$n.new\" \"$D/$n\"; done\nchmod 700 \"$D/xware-agent\"; chmod 600 \"$D/agent-token\"\n";
    if autostart {
        script += "mkdir -p \"$HOME/.config/autostart\"\nprintf '[Desktop Entry]\\nType=Application\\nName=X Ware agent\\nExec=%s/xware-agent\\nX-GNOME-Autostart-enabled=true\\nNoDisplay=true\\n' \"$D\" > \"$HOME/.config/autostart/xware-agent.desktop\"\n";
    }
    if autostart {
        // 자동화용 게스트는 화면이 꺼지며 잠기면 손을 쓸 수 없다(실측: 5분 뒤 잠겨, 친 명령이 비밀번호 칸에 들어갔다) — 이 사용자의 화면 꺼짐·자동 잠금을 끈다
        script += "gsettings set org.gnome.desktop.session idle-delay 0 2>/dev/null\ngsettings set org.gnome.desktop.screensaver lock-enabled false 2>/dev/null\n";
    }
    // 터미널이 닫혀도 살아 있게 제 세션으로 띄운다
    script += "setsid nohup \"$D/xware-agent\" >/dev/null 2>&1 < /dev/null &\nget $B/done /dev/null\n";
    //#endregion

    let mut steps: Vec<Value> = Vec::new();
    let started = std::time::Instant::now();
    store::journal("agent_install", &vm.vmx, "keyboard (linux)", "sent");
    // 터미널을 열고 한 줄을 친다. 끝의 exit 로 터미널을 닫는다
    mks::key(&vm.vmx, 23, mks::CTRL | mks::ALT)?;
    std::thread::sleep(Duration::from_millis(3500));
    let line = format!("(wget -qO- {base}/xw.sh || curl -s {base}/xw.sh) | sh; exit");
    let typed = mks::type_text(&vm.vmx, &line)?;
    mks::key(&vm.vmx, 40, 0)?;
    steps.push(json!({ "step": "opened a terminal (Ctrl+Alt+T) and typed the command", "keys": typed, "ms": started.elapsed().as_millis() as u64 }));

    //#region 게스트가 가지러 오기를 기다린다 — 가지러 온 것이 증거다
    let entered = std::time::Instant::now();
    let (mut fetched, mut done, mut failed) = (Vec::<String>::new(), false, false);
    while !done && !failed {
        let limit = if fetched.is_empty() { Duration::from_secs(25) } else { Duration::from_secs(120) };
        if entered.elapsed() > limit {
            break;
        }
        let (mut stream, peer) = match listener.accept() {
            Ok(x) => x,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if peer.ip().to_string() != guest_ip {
            continue;
        }
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
        let mut buf = [0u8; 2048];
        let n = stream.read(&mut buf).unwrap_or(0);
        let request = String::from_utf8_lossy(&buf[..n]);
        let path = request.split_whitespace().nth(1).unwrap_or("");
        let name = path.strip_prefix(&format!("/{key}/")).unwrap_or("");
        let body: Option<&[u8]> = match name {
            "xw.sh" => Some(script.as_bytes()),
            "agent-token" => Some(token.as_bytes()),
            "agent.json" => Some(config.as_bytes()),
            "xware-agent" => Some(&agent_bytes),
            "done" => {
                done = true;
                Some(b"ok")
            }
            "failed" => {
                failed = true;
                Some(b"ok")
            }
            _ => None,
        };
        match body {
            Some(b) => {
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes());
                let _ = stream.write_all(b);
                fetched.push(name.to_string());
            }
            None => {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    }
    //#endregion
    steps.push(json!({ "step": "guest downloaded", "files": fetched, "ms": started.elapsed().as_millis() as u64 }));
    if fetched.is_empty() {
        store::journal("agent_install", &vm.vmx, "keyboard (linux)", "failed");
        return Err(Fail::new("keyboard_install_no_fetch", "The command was typed, but the guest never came to download the agent. Usual causes: the guest was not showing a signed-in desktop, the terminal shortcut (Ctrl+Alt+T) is not set, the keyboard layout is not US/English, or the guest cannot reach this Mac. Look with vm_screenshot to see what was typed where."));
    }
    if failed || !done {
        store::journal("agent_install", &vm.vmx, "keyboard (linux)", "failed");
        return Err(Fail::new("keyboard_install_failed", format!("The guest started the installation but did not finish it (downloaded: {}). Look with vm_screenshot.", fetched.join(", "))));
    }
    store::journal("agent_install", &vm.vmx, "keyboard (linux)", "ok");
    let mut connected = false;
    for _ in 0..60 {
        if agent_here(server, &vm.vmx) {
            connected = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    plain(json!({
        "installed": true, "connected": connected, "method": "one-time download from this Mac, started by typing one command into a terminal",
        "guestDir": "~/.local/share/xware", "agentCallsInTo": hub_address,
        "autostart": if autostart { "added to this user's startup programs (~/.config/autostart/xware-agent.desktop); also turned off this user's screen blanking and automatic screen lock (gsettings: org.gnome.desktop.session idle-delay 0, org.gnome.desktop.screensaver lock-enabled false), because a locked screen stops every tool" } else { "not set: after a reboot the agent must be started again" },
        "steps": steps,
        "note": if connected { Value::Null } else { "The agent was started but had not called in after 15 s. Read ~/.local/share/xware/agent.log in the guest.".into() },
    }))
}

/// 리눅스 게스트의 점검. Windows 와 달리 VMware Tools 와 게스트 계정(vmrun)을 쓰지 않는다 — 화면은 이 Mac 이 찍고, 로그인·설치는 호스트 키보드로 한다
fn doctor_linux(server: &mut Server, args: &Value, fix: bool, did: &mut Vec<Value>, vm: &fusion::Vm, out: &mut Vec<Value>) {
    const AFTER: &[(&str, &str)] = &[("power", "VM running"), ("tools", "VMware Tools in the guest"), ("signin", "Signed in to the guest desktop"), ("agent", "Guest agent connected")];
    let skip = |out: &mut Vec<Value>, from: usize, why: &str| {
        for (id, title) in &AFTER[from..] {
            out.push(check(id, title, "skipped", why));
        }
    };
    //#region 자격 증명 — 암호화된 VM 이면 그 비밀번호만 꼭 필요하다. 게스트 비밀번호는 로그인 화면에서 칠 때만 쓴다
    let cr = creds::read(Some(&vm.vmx));
    if fusion::is_encrypted(&vm.vmx) && cr.encryption_pass.is_none() {
        let mut c = check("credentials", "Credentials", "fail", "Missing: the VM encryption password.");
        c["missing"] = json!(["encryption"]);
        out.push(with_fix(c, "user", &["Open the X Ware app, select this virtual machine in Settings and store the VM encryption password.".into()]));
        skip(out, 0, "Needs the encryption password first.");
        return;
    }
    let mut c = check("credentials", "Credentials", "ok", if cr.guest_pass.is_some() { format!("Guest password from {} (typed only at the sign-in screen). Values are never shown.", cr.guest_source) } else { "No guest password is stored. That is fine if the guest signs in automatically; otherwise X Ware cannot sign in for you.".to_string() });
    c["guestAccess"] = "keyboard".into();
    out.push(c);
    //#endregion

    //#region 전원
    let mut running = fusion::is_running(&vm.vmx).unwrap_or(false);
    let mut cold_started = false;
    let was_suspended = fusion::is_suspended(&vm.vmx);
    if !running && fix {
        let r = start_vm(&vm.vmx, store::start_with_window());
        did.push(json!({ "did": "started the virtual machine", "ok": r.is_ok(), "detail": r.as_ref().err().map(|e| e.message.clone()) }));
        running = fusion::is_running(&vm.vmx).unwrap_or(false);
        cold_started = running && !was_suspended;
    }
    if !running {
        out.push(with_fix(check("power", "VM running", "fail", if was_suspended { "Suspended." } else { "Powered off." }), "doctor", &["Call doctor with fix true, or vm_start.".into()]));
        skip(out, 1, "Needs a running virtual machine first.");
        return;
    }
    out.push(check("power", "VM running", "ok", "Running."));
    out.push(check("tools", "VMware Tools in the guest", "ok", "Not needed for a Linux guest: X Ware does not use VMware Tools there."));
    //#endregion

    //#region 로그인과 에이전트
    let has_token = agent::token(&vm.vmx).is_some();
    let mut connected = agent_here(server, &vm.vmx);
    // 자동 시작이 설치된 게스트는 로그인되면 에이전트가 스스로 건다. 방금 켰으면 부팅을 기다린다(실측 없이 넉넉히 90초), 아니면 허브가 방금 떴을 때를 위해 잠깐
    let wait = if cold_started && has_token { 180 } else if has_token { 14 } else { 0 };
    for _ in 0..wait {
        if connected {
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
        connected = agent_here(server, &vm.vmx);
    }
    let desktop_confirmed = args.get("desktopShowing").and_then(|v| v.as_bool()) == Some(true);
    if !connected && fix {
        // ★ 「에이전트가 걸어 오지 않았다」는 로그인 화면이라는 증거가 아니다 — 추정으로 비밀번호를 치지 않는다.
        //   로그인은 사람이나 모델이 화면을 보고 vm_login(atSignInScreen)으로 한다
        // 사람이 바탕화면이 보인다고 확인해 주었으면 설치한다
        if !connected && desktop_confirmed {
            let r = install(server, &json!({ "vm": vm.vmx, "autostart": true, "desktopShowing": true }));
            did.push(json!({ "did": "installed the guest agent through a terminal", "ok": r.as_ref().map(|o| o.result["connected"] == true).unwrap_or(false), "detail": r.as_ref().err().map(|e| format!("{}: {}", e.code, e.message)) }));
            connected = agent_here(server, &vm.vmx);
        }
    }
    if !connected {
        out.push(check("signin", "Signed in to the guest desktop", "warn", "Not known: without a connected agent X Ware cannot see whether this Linux guest shows its sign-in screen or a desktop. Look with vm_screenshot."));
        let mut c = check("agent", "Guest agent connected", "fail", if has_token { "The agent is installed but has not called in. Either nobody is signed in to the desktop, or the agent is not running." } else { "No agent has been installed in this guest from this Mac." });
        c["keyboard"] = true.into();
        c["linux"] = true.into();
        out.push(with_fix(c, "agent", &[
            "Look at the guest with vm_screenshot.".into(),
            "If it shows the sign-in screen: call vm_login with atSignInScreen true (it types the stored password), then look again.".into(),
            "If it shows the desktop: call doctor with fix true and desktopShowing true (or agent_install with desktopShowing true). X Ware opens a terminal with Ctrl+Alt+T and types one command; the guest keyboard layout must be English (US).".into(),
        ]));
        return;
    }
    out.push(check("signin", "Signed in to the guest desktop", "ok", "A user is signed in (the agent runs inside the desktop session)."));
    let info = server.agent_call(&vm.vmx, "info", json!({})).ok();
    let found = info.as_ref().map(|i| format!("Version {} ({}), session {}, screen {}x{}. Input through {}; the screen is captured from this Mac.", i["agentVersion"].as_str().unwrap_or("?"), i["agentArch"].as_str().unwrap_or("?"), i["session"].as_str().unwrap_or("?"), i["screen"]["primary"]["w"], i["screen"]["primary"]["h"], i["input"].as_str().unwrap_or("X11"))).unwrap_or_else(|| "Connected.".into());
    out.push(check("agent", "Guest agent connected", "ok", found));
    //#region 게스트에서 도는 에이전트가 이 X Ware 가 가진 것과 같은 빌드인가 — 앱을 업데이트해도 게스트의 에이전트는 그대로다
    let shipped = agent_exe_for(&vm.vmx).ok().and_then(|p| file_fingerprint(&p));
    let running_build = info.as_ref().and_then(|i| i["build"].as_str().map(|s| s.to_string())).or_else(|| server.hub().and_then(|h| h.info()).ok().and_then(|i| i["agents"].as_array().and_then(|a| a.iter().find(|x| x["vm"].as_str() == Some(store::vm_key(&vm.vmx).as_str())).and_then(|x| x["agentBuild"].as_str().map(|s| s.to_string())))));
    if let (Some(shipped), Some(running_build)) = (shipped, running_build) {
        if shipped != running_build {
            let mut updated = false;
            if fix {
                let r = install(server, &json!({ "vm": vm.vmx, "autostart": true }));
                updated = r.as_ref().map(|o| o.result["connected"] == true).unwrap_or(false);
                did.push(json!({ "did": "updated the guest agent through a terminal", "ok": updated, "detail": r.as_ref().err().map(|e| format!("{}: {}", e.code, e.message)) }));
            }
            if !updated {
                out.push(with_fix(check("agentbuild", "Guest agent is the shipped build", "warn", "The agent running in the guest is a different build from the one this X Ware ships (X Ware was updated, the guest's agent was not)."), "doctor", &["Call doctor with fix true, or agent_install: X Ware opens a terminal in the guest and types one command (about 25 s; do not use the guest keyboard meanwhile).".into()]));
            }
        }
    }
    //#endregion
    if host_keys_marker(&vm.vmx).exists() {
        out.push(check("hostkeys", "Outside keyboard", "warn", HOST_KEYS_LOST));
    }
    //#endregion
}
//#endregion

//#region 키보드 설치 — 게스트 계정 없이: 실행 창에 짧은 명령 하나를 치고, 게스트가 이 맥에서 내려받게 한다
/// 한 번만 쓰는 주소로 파일 넷을 내준다. 친 글에는 토큰이 없다(일회용 열쇠뿐). 게스트의 주소에서 온 것만 받는다.
/// ⚠️ 토큰은 VM 망 위를 평문 HTTP 로 지난다 — vmrun 복사보다 약하다(같은 VM 망의 다른 게스트가 엿볼 수 있다)
#[allow(clippy::too_many_arguments)]
fn keyboard_install(server: &mut Server, via_agent: bool, vmx: &str, guest_ip: &str, hub_address: &str, exe: &std::path::Path, token: &str, config: &str, autostart: bool) -> Res<Vec<Value>> {
    use std::io::{Read, Write};
    let host_ip = hub_address.rsplit_once(':').map(|(h, _)| h).unwrap_or(hub_address);
    let listener = std::net::TcpListener::bind((host_ip, 0)).map_err(|e| Fail::new("install_server_failed", format!("could not open a one-time download port on {host_ip}: {e}")))?;
    listener.set_nonblocking(true).map_err(|e| Fail::new("install_server_failed", e.to_string()))?;
    let port = listener.local_addr().map_err(|e| Fail::new("install_server_failed", e.to_string()))?.port();
    let key = &xware_proto::auth::nonce()[..24];
    let base = format!("http://{host_ip}:{port}/{key}");
    let agent_bytes = std::fs::read(exe).map_err(|e| Fail::new("agent_binary_missing", e.to_string()))?;

    // 게스트에서 도는 배치 파일(CRLF). curl.exe 는 Windows 10 1803 부터 들어 있다
    let dir = "C:\\xware";
    let mut script = String::from("@echo off\r\ntitle X Ware - installing the guest agent\r\n");
    script += &format!("set B={base}\r\nif not exist {dir} mkdir {dir}\r\n");
    // ★ 먼저 다 받아 놓고(.new) 그 다음에 도는 에이전트를 내린다 — 받다가 실패하면 도는 에이전트는 그대로 남는다
    for name in ["agent-token", "agent.json", "xware-agent.exe"] {
        script += &format!("curl -sf %B%/{name} -o {dir}\\{name}.new || goto fail\r\n");
    }
    script += "taskkill /f /im xware-agent.exe >nul 2>&1\r\nping -n 2 127.0.0.1 >nul\r\n";
    for name in ["agent-token", "agent.json", "xware-agent.exe"] {
        script += &format!("move /y {dir}\\{name}.new {dir}\\{name} >nul || goto fail\r\n");
    }
    if autostart {
        script += &format!("reg add HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run /v XwareAgent /t REG_SZ /d {dir}\\xware-agent.exe /f >nul 2>&1\r\n");
        script += "reg add HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\UserProfileEngagement /v ScoobeSystemSettingEnabled /t REG_DWORD /d 0 /f >nul 2>&1\r\n";
    }
    script += &format!("start \"\" {dir}\\xware-agent.exe\r\ncurl -s %B%/done >nul\r\n(goto) 2>nul & del \"%~f0\"\r\n");
    script += ":fail\r\ncurl -s %B%/failed >nul\r\n(goto) 2>nul & del \"%~f0\"\r\n";

    let mut report: Vec<Value> = Vec::new();
    let started = std::time::Instant::now();
    store::journal("agent_install", vmx, "keyboard", "sent");
    //#region 명령을 게스트에 넣는다 — 붙어 있는 에이전트에게 시키거나, 실행 창을 열고 친다
    let command = format!("/c \"cd /d %TEMP% && curl -sO {base}/xw.cmd && xw.cmd\"");
    // 에이전트가 띄운 cmd 는 에이전트의 콘솔에 매여 있어, 스크립트가 에이전트를 내리는 순간 함께 죽는다(실측: xw.cmd 만 받고 멎었다).
    //   `start` 로 제 콘솔 창을 가진 cmd 를 따로 띄운다
    let detached = format!("/c start \"X Ware\" cmd {command}");
    let mut typed_it = !via_agent;
    if via_agent {
        match server.agent_call(vmx, "launch", json!({ "path": "cmd.exe", "args": detached })) {
            Ok(_) => report.push(json!({ "step": "asked the connected agent to run the command", "ms": started.elapsed().as_millis() as u64 })),
            // 에이전트가 못 하면(끊겼다, 입력이 막혔다) 치는 길로 내려간다
            Err(e) => {
                report.push(json!({ "step": "asked the connected agent to run the command", "failed": format!("{}: {}", e.code, e.message) }));
                typed_it = true;
            }
        }
    }
    if typed_it {
        mks::key(vmx, 21, mks::WIN)?;
        std::thread::sleep(Duration::from_millis(1200));
        mks::key(vmx, 4, mks::CTRL)?;
        let typed = mks::type_text(vmx, &format!("cmd {command}"))?;
        mks::key(vmx, 40, 0)?;
        report.push(json!({ "step": "typed the command into the Run dialog", "keys": typed, "ms": started.elapsed().as_millis() as u64 }));
    }
    //#endregion

    //#region 게스트가 가지러 오기를 기다린다 — 쳤다고 된 것이 아니다. 가지러 온 것이 증거다
    let entered = std::time::Instant::now();
    let (mut fetched, mut done, mut failed) = (Vec::<String>::new(), false, false);
    while !done && !failed {
        let limit = if fetched.is_empty() { Duration::from_secs(25) } else { Duration::from_secs(150) };
        if entered.elapsed() > limit {
            break;
        }
        let (mut stream, peer) = match listener.accept() {
            Ok(x) => x,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
        };
        if peer.ip().to_string() != guest_ip {
            continue;
        }
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
        let mut buf = [0u8; 2048];
        let n = stream.read(&mut buf).unwrap_or(0);
        let line = String::from_utf8_lossy(&buf[..n]);
        let path = line.split_whitespace().nth(1).unwrap_or("");
        let name = path.strip_prefix(&format!("/{key}/")).unwrap_or("");
        let body: Option<&[u8]> = match name {
            "xw.cmd" => Some(script.as_bytes()),
            "agent-token" => Some(token.as_bytes()),
            "agent.json" => Some(config.as_bytes()),
            "xware-agent.exe" => Some(&agent_bytes),
            "done" => {
                done = true;
                Some(b"ok")
            }
            "failed" => {
                failed = true;
                Some(b"ok")
            }
            _ => None,
        };
        match body {
            Some(b) => {
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).as_bytes());
                let _ = stream.write_all(b);
                fetched.push(name.to_string());
            }
            None => {
                let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    }
    //#endregion
    report.push(json!({ "step": "guest downloaded", "files": fetched, "ms": started.elapsed().as_millis() as u64 }));
    if fetched.is_empty() {
        // 실행 창이나 오류 창이 남아 있으면 닫는다(친 경우에만 — 에이전트에게 시킨 경우엔 열린 창이 없다)
        if typed_it {
            let _ = mks::key(vmx, 41, 0);
        }
        store::journal("agent_install", vmx, "keyboard", "no_fetch");
        return Err(Fail::new("keyboard_install_no_fetch", format!("The command was sent to the guest, but the guest never came to this Mac ({host_ip}:{port}) for the files within 25 s, so the agent is not installed. Escape was sent to close a leftover dialog. Look with vm_screenshot. Usual causes: Windows was at the sign-in screen or another window took the keys; a Korean or other input method was on, so the letters came out wrong (switch the guest to English input and retry); the macOS firewall blocked the incoming connection to xware-mcp; or the guest network is not NAT.")));
    }
    if !done {
        store::journal("agent_install", vmx, "keyboard", "failed");
        return Err(Fail::new("keyboard_install_failed", format!("The guest started the install script but did not finish it (downloaded: {}). {} Look with vm_screenshot, and at C:\\xware in the guest.", fetched.join(", "), if failed { "A download inside the guest failed." } else { "It did not report back within 150 s." })));
    }
    store::journal("agent_install", vmx, "keyboard", "ok");
    Ok(report)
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

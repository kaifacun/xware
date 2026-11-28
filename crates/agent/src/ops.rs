//! 보기와 기다리기 — OS 가 없다. `Desktop` 이 준 날것(장·창·요소)을 에이전트가 **바로 쓸 수 있는 모양**으로 만든다.
//!
//! 과녁은 "한 걸음에 모델 한 턴" 이다. 그래서
//!   · 손짓이 제 결과를 들고 온다(`after`) — 멎었는가, 어디가 바뀌었는가, 무슨 창이 떴는가
//!   · 기다림은 게스트 에이전트 안에서 한다(`wait_for`) — 밖에서 어림한 `sleep` 을 없앤다
//!   · 좌표를 읽게 하지 않는다(`scene`) — 누를 수 있는 곳에 번호와 한가운데 좌표를 붙여 준다
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use xware_proto::{ObserveArgs, OpError, Rect, SceneArgs, ScreenshotArgs, WaitArgs};

use crate::platform::{Desktop, Element, Win};
use crate::vision;

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}

fn rect_json(r: Rect) -> Value {
    json!({ "x": r.x, "y": r.y, "w": r.w, "h": r.h })
}

pub fn win_json(w: &Win) -> Value {
    json!({ "window": w.id, "title": w.title, "process": w.process, "rect": rect_json(w.rect) })
}

//#region 스크린샷
pub fn screenshot(d: &dyn Desktop, args: ScreenshotArgs) -> Result<Value, OpError> {
    let started = Instant::now();
    let screen = d.screen_rect();
    let mut window = None;
    let (want, default_width) = match (&args.region, &args.window) {
        (Some(_), Some(_)) => return Err(err("bad_args", "Give region or window, not both.")),
        // 영역은 작은 글자를 읽으려고 찍는다 — 기본으로 줄이지 않는다
        (Some(r), None) => (*r, r.w.max(1) as u32),
        (None, Some(w)) => {
            let id = match w {
                Value::String(s) if s == "foreground" => None,
                Value::Number(n) => n.as_i64(),
                _ => return Err(err("bad_args", "window is \"foreground\" or a window handle from the windows tool.")),
            };
            let found = d.window(id).ok_or_else(|| err("window_gone", "There is no such window. Call windows for the current list."))?;
            let rect = found.rect;
            window = Some(found);
            (rect, 1280)
        }
        (None, None) => (screen, 1280),
    };
    // 화면 밖으로 나간 만큼은 잘라 낸다 — 잘랐으면 돌려주는 region 이 그것을 말한다
    let r = vision::clip(want, screen).ok_or_else(|| err("region_off_screen", format!("That area does not overlap the screen, which is x {}..{} and y {}..{}. A minimized window has no area on screen.", screen.x, screen.x + screen.w, screen.y, screen.y + screen.h)))?;
    let frame = d.grab(r)?;
    let captured_ms = started.elapsed().as_millis() as u64;
    let jpg = vision::jpeg(&frame, args.max_width.unwrap_or(default_width).clamp(64, 8192) as i32, args.quality.unwrap_or(72))?;
    let mut out = json!({
        "region": rect_json(r),
        "image": { "w": jpg.w, "h": jpg.h, "mimeType": "image/jpeg", "bytes": jpg.bytes },
        // 그림에서 읽은 점 (ix, iy) 의 화면 좌표 = region.x + ix * 이 값, region.y + iy * 이 값
        "screenPxPerImagePx": r.w as f64 / jpg.w as f64,
        "backend": d.capture_backend().0,
        "captureMs": captured_ms,
        "elapsedMs": started.elapsed().as_millis() as u64,
        "data": jpg.base64,
    });
    if let Some(w) = window {
        out["window"] = win_json(&w);
    }
    Ok(out)
}
//#endregion

//#region 요소 목록 (observe) — 창이 드러낸 것을 다 본다
fn is_noise(e: &Element) -> bool {
    e.name.is_empty() && matches!(e.role, "pane" | "group" | "custom" | "separator" | "thumb" | "unknown" | "image" | "titlebar" | "scrollbar")
}

fn matches(e: &Element, words: &[String]) -> bool {
    if words.is_empty() {
        return true;
    }
    let hay = format!("{} {}", e.role, e.name.to_lowercase());
    words.iter().all(|w| hay.contains(w.as_str()))
}

fn element_json(e: &Element) -> Value {
    let mut m = Map::new();
    m.insert("role".into(), e.role.into());
    m.insert("name".into(), e.name.clone().into());
    m.insert("rect".into(), rect_json(e.rect));
    // 눌러 볼 한가운데 — 화면 물리 픽셀이라 click 에 그대로 넣는다
    m.insert("center".into(), json!({ "x": e.rect.x + e.rect.w / 2, "y": e.rect.y + e.rect.h / 2 }));
    for (key, on) in [("disabled", e.disabled), ("focused", e.focused), ("password", e.password), ("offscreen", e.offscreen)] {
        if on {
            m.insert(key.into(), true.into());
        }
    }
    if !e.id.is_empty() {
        m.insert("id".into(), e.id.clone().into());
    }
    Value::Object(m)
}

const SNAPSHOT_NOTE: &str = "A listing taken at this instant. Chromium and Electron windows build their tree only after the first query, so a first look at such a window can be incomplete: ask again if what you see on screen is missing.";

pub fn observe(d: &dyn Desktop, args: ObserveArgs) -> Result<Value, OpError> {
    let started = Instant::now();
    let all = d.elements(args.window)?;
    let max = args.max_elements.unwrap_or(200).clamp(1, 2000);
    let words: Vec<String> = args.query.as_deref().unwrap_or("").split_whitespace().map(|w| w.to_lowercase()).collect();
    let (mut offscreen, mut unnamed, mut matched) = (0u32, 0u32, 0u32);
    let mut elements = Vec::new();
    for e in &all.items {
        if e.offscreen && !args.offscreen {
            offscreen += 1;
            continue;
        }
        if is_noise(e) {
            unnamed += 1;
            continue;
        }
        if !matches(e, &words) {
            continue;
        }
        matched += 1;
        if elements.len() < max {
            elements.push(element_json(e));
        }
    }
    Ok(json!({
        "window": win_json(&all.window),
        "elements": elements,
        "counts": { "nodes": all.nodes, "listed": elements.len(), "matched": matched, "offscreenSkipped": offscreen, "unnamedSkipped": unnamed },
        "truncated": (matched as usize) > elements.len(),
        "snapshot": SNAPSHOT_NOTE,
        "elapsedMs": started.elapsed().as_millis() as u64,
    }))
}
//#endregion

//#region 장면 — 번호 붙은 과녁. "7번을 눌러라" 로 끝나게 한다
/// 마지막으로 내준 장면. 번호로 누를 때 이것과 맞대어 낡았는지 본다
pub struct Scene {
    pub id: u64,
    pub window: i64,
    pub rect: Rect,
    /// 과녁마다 (한가운데 x, y, 역할, 이름) — 번호로 누를 때 그 자리에 아직 그것이 있는지 본다
    pub targets: Vec<(i32, i32, &'static str, String)>,
    /// 글자 읽기로 얻은 과녁의 네모(번호 - 1 → 네모). 누르기 전에 그 자리를 다시 읽어 견준다
    pub read: std::collections::HashMap<usize, Rect>,
}

#[derive(Default)]
pub struct SceneStore {
    pub seq: u64,
    pub last: Option<Scene>,
}

/// 사람이 누르거나 글을 넣는 것들
fn actionable(e: &Element) -> bool {
    matches!(e.role, "button" | "checkbox" | "combobox" | "edit" | "link" | "listitem" | "menuitem" | "radio" | "tabitem" | "treeitem" | "slider" | "spinner" | "splitbutton" | "dataitem" | "headeritem" | "document")
}

pub fn scene(d: &dyn Desktop, store: &mut SceneStore, args: SceneArgs) -> Result<Value, OpError> {
    let started = Instant::now();
    let all = d.elements(args.window)?;
    let screen = d.screen_rect();
    let max = args.max_targets.unwrap_or(60).clamp(1, 300);
    let words: Vec<String> = args.query.as_deref().unwrap_or("").split_whitespace().map(|w| w.to_lowercase()).collect();
    // 화면에 보이고, 누를 수 있고, 켜져 있는 것. 위에서 아래로·왼쪽에서 오른쪽으로 번호를 준다(눈이 읽는 순서)
    let mut picked: Vec<&Element> = all.items.iter().filter(|e| !e.offscreen && actionable(e) && !e.disabled && vision::clip(e.rect, screen).is_some() && matches(e, &words)).collect();
    picked.sort_by_key(|e| (e.rect.y / 12, e.rect.x));
    let total = picked.len();
    picked.truncate(max);

    store.seq += 1;
    let id = store.seq;
    let centers: Vec<(i32, i32)> = picked.iter().map(|e| (e.rect.x + e.rect.w / 2, e.rect.y + e.rect.h / 2)).collect();
    // ★ 한 줄에 하나, 짧게: [번호, 역할, 이름, x, y] (+ "focused"·"password"). x·y 는 한가운데의 화면 좌표다.
    //   모델이 읽는 글자 수가 곧 값이다 — 열 이름을 줄마다 되풀이하지 않는다
    let mut targets: Vec<Value> = picked.iter().zip(&centers).enumerate().map(|(i, (e, c))| {
        let mut row = vec![json!(i + 1), json!(e.role), json!(e.name), json!(c.0), json!(c.1)];
        if e.focused {
            row.push("focused".into());
        }
        if e.password {
            row.push("password".into());
        }
        Value::Array(row)
    }).collect();
    let mut kept: Vec<(i32, i32, &'static str, String)> = picked.iter().zip(&centers).map(|(e, c)| (c.0, c.1, e.role, e.name.clone())).collect();
    let mut rects: Vec<Rect> = picked.iter().map(|e| e.rect).collect();
    //#region 글자 읽기로 채우기 — 접근성이 드러내지 않은 글줄을 과녁으로 더한다
    let mut read = std::collections::HashMap::new();
    let mut ocr_note = None;
    if args.ocr {
        match vision::clip(all.window.rect, screen).ok_or_else(|| err("region_off_screen", "window is off screen")).and_then(|r| crate::extra::lines_in(d, r, None)) {
            Ok((lines, language)) => {
                let mut added = 0;
                for line in lines {
                    let (cx, cy) = (line.rect.x + line.rect.w / 2, line.rect.y + line.rect.h / 2);
                    // 접근성이 이미 같은 이름으로 낸 자리는 되풀이하지 않는다
                    let dup = picked.iter().any(|e| cx >= e.rect.x && cx < e.rect.x + e.rect.w && cy >= e.rect.y && cy < e.rect.y + e.rect.h && e.name.to_lowercase().contains(&line.text.to_lowercase()));
                    if dup || !words.iter().all(|w| line.text.to_lowercase().contains(w)) || targets.len() >= max + 120 {
                        continue;
                    }
                    read.insert(targets.len(), line.rect);
                    targets.push(json!([targets.len() + 1, "text", line.text, cx, cy]));
                    kept.push((cx, cy, "text", line.text));
                    rects.push(line.rect);
                    added += 1;
                }
                ocr_note = Some(json!({ "added": added, "language": language, "note": "Targets with role text were read from the picture by OCR: their letters can be wrong, but their positions are measured." }));
            }
            Err(e) => ocr_note = Some(json!({ "added": 0, "error": e.code, "message": e.message })),
        }
    }
    //#endregion
    store.last = Some(Scene { id, window: all.window.id, rect: all.window.rect, targets: kept, read });

    let mut out = json!({
        "scene": id,
        "window": win_json(&all.window),
        "screen": rect_json(screen),
        "targetColumns": ["n", "role", "name", "x", "y"],
        "targets": targets,
        "counts": { "nodes": all.nodes, "actionable": total, "listed": targets.len() },
        "truncated": total > targets.len(),
        "elapsedMs": started.elapsed().as_millis() as u64,
    });
    if let Some(n) = ocr_note {
        out["ocr"] = n;
    }
    if targets.is_empty() {
        // ★ 빈 목록은 "누를 것이 없다" 가 아니다 — 이 앱이 접근성으로 드러낸 것이 없다는 뜻이다
        out["note"] = "This window exposes nothing clickable through accessibility (custom-drawn apps and games usually do not). That does not mean there is nothing to click: call scene again with ocr true to get the visible text as numbered targets, or take a screenshot and aim by coordinate.".into();
    }
    if args.marks {
        if let Some(r) = vision::clip(all.window.rect, screen) {
            let mut frame = d.grab(r)?;
            // 줄인 그림에서도 읽히게: 그림이 줄어드는 배율만큼 숫자를 키운다
            let scale = ((r.w as f64 / 1280.0).ceil() as i32 * 2).clamp(2, 6);
            for (i, rect) in rects.iter().enumerate() {
                vision::mark(&mut frame, *rect, i + 1, scale);
            }
            let jpg = vision::jpeg(&frame, 1280, 72)?;
            out["region"] = rect_json(r);
            out["image"] = json!({ "w": jpg.w, "h": jpg.h, "mimeType": "image/jpeg", "bytes": jpg.bytes });
            out["screenPxPerImagePx"] = (r.w as f64 / jpg.w as f64).into();
            out["data"] = jpg.base64.into();
        }
    }
    out["elapsedMs"] = (started.elapsed().as_millis() as u64).into();
    Ok(out)
}

/// 번호를 좌표로 바꾼다. 장면이 낡았으면 그렇다고 말한다 — 낡은 번호로 엉뚱한 곳을 누르지 않는다
pub fn resolve_target(d: &dyn Desktop, store: &SceneStore, scene: u64, n: u64) -> Result<(i32, i32), OpError> {
    let Some(last) = &store.last else {
        return Err(err("scene_stale", "No scene has been taken yet. Call scene first, or pass x and y."));
    };
    if last.id != scene {
        return Err(err("scene_stale", format!("Scene {scene} is not the latest one ({}). Target numbers belong to the scene they came from: call scene again, or pass x and y.", last.id)));
    }
    match d.window(Some(last.window)) {
        None => return Err(err("scene_stale", "The window that scene described is gone. Call scene again.")),
        Some(w) if w.rect.x != last.rect.x || w.rect.y != last.rect.y || w.rect.w != last.rect.w || w.rect.h != last.rect.h => {
            return Err(err("scene_stale", "The window has moved or been resized since that scene, so its positions are wrong now. Call scene again."));
        }
        Some(_) => {}
    }
    let (x, y, role, name) = last.targets.get((n as usize).wrapping_sub(1)).cloned().ok_or_else(|| err("bad_args", format!("Scene {scene} has targets 1 to {}; there is no target {n}.", last.targets.len())))?;
    // ★ 창이 그 자리에 그대로 있어도 **안의 내용**은 바뀌었을 수 있다(설정에서 항목 하나를 누르면 오른쪽이 통째로 바뀐다).
    //   그 점에 지금 있는 것이 그때의 그것인지 본다. 안쪽 조각(글자·그림)이 잡히므로 조상까지 본다
    if let Some(rect) = last.read.get(&((n as usize).wrapping_sub(1))) {
        // 글자 읽기로 얻은 과녁: 그 자리를 다시 읽어 같은 글이 아직 있는지 본다(조금 넓혀서 — 좁으면 읽기가 흔들린다)
        let wide = vision::clip(Rect { x: rect.x - 12, y: rect.y - 8, w: rect.w + 24, h: rect.h + 16 }, d.screen_rect()).unwrap_or(*rect);
        let now: String = crate::extra::lines_in(d, wide, None).map(|(lines, _)| lines.into_iter().map(|l| l.text).collect::<Vec<_>>().join(" ")).unwrap_or_default();
        let squash = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
        if !squash(&now).contains(&squash(&name)) {
            return Err(err("scene_stale", format!("Target {n} was the text {name:?}, but that spot now reads {now:?}: the screen changed after scene {scene} was taken. Nothing was clicked. Call scene again.")));
        }
        return Ok((x, y));
    }
    let chain = d.element_chain_at(x, y);
    if !chain.is_empty() && !chain.iter().any(|(r, nm)| *r == role && *nm == name) {
        let now = chain.iter().find(|(_, nm)| !nm.is_empty()).or(chain.first()).map(|(r, nm)| format!("{r} {nm:?}")).unwrap_or_default();
        return Err(err("scene_stale", format!("Target {n} was {role} {name:?}, but what is at that spot now is {now}: the window's content changed after scene {scene} was taken. Nothing was clicked. Call scene again.")));
    }
    Ok((x, y))
}
//#endregion

//#region 하고 나서 보기 — 손짓이 제 결과를 들고 온다
pub struct AfterOpts {
    /// 화면이 이만큼 가만히 있으면 멎은 것으로 본다. 0 이면 지켜보지 않는다
    pub quiet_ms: u64,
    pub max_ms: u64,
    /// 바뀐 곳의 그림을 붙인다
    pub see: bool,
    /// 앞 창의 번호 붙은 과녁 목록을 붙인다
    pub targets: bool,
}

impl AfterOpts {
    /// 손짓 인자에서 꺼내고 지운다(손짓 자신의 인자 검사에 걸리지 않게)
    pub fn take(args: &mut Value) -> AfterOpts {
        let mut take = |k: &str| args.as_object_mut().and_then(|m| m.remove(k));
        AfterOpts {
            quiet_ms: take("settleMs").and_then(|v| v.as_u64()).unwrap_or(150).min(2000),
            max_ms: take("maxWaitMs").and_then(|v| v.as_u64()).unwrap_or(1500).min(15_000),
            see: take("see").and_then(|v| v.as_bool()).unwrap_or(false),
            targets: take("targets").and_then(|v| v.as_bool()).unwrap_or(false),
        }
    }
}

/// 같은 이름의 창이 줄줄이 실리지 않게 묶는다(`Pop-upHost` 15개가 그대로 실렸었다)
fn grouped(items: Vec<Value>) -> Vec<Value> {
    let mut out: Vec<(Value, u32)> = Vec::new();
    for v in items {
        match out.iter_mut().find(|(o, _)| o.get("title") == v.get("title") && o.get("process") == v.get("process")) {
            Some((_, n)) => *n += 1,
            None => out.push((v, 1)),
        }
    }
    out.into_iter().map(|(mut v, n)| { if n > 1 { v["count"] = n.into(); } v }).collect()
}

/// `since` 는 손짓을 보내기 직전의 때다 — 그 뒤로 바뀐 것을 전부 센다
pub fn after(d: &dyn Desktop, store: &mut SceneStore, opts: &AfterOpts, before: &[Win], since: Instant) -> Value {
    let mut out = Map::new();
    if opts.quiet_ms == 0 {
        out.insert("watched".into(), false.into());
        return Value::Object(out);
    }
    let settled = d.settle(opts.quiet_ms, opts.max_ms, since);
    let screen = d.screen_rect();
    if !settled.measured {
        // 못 본 것을 "안 바뀌었다" 로 내지 않는다
        out.insert("watched".into(), false.into());
        out.insert("reason".into(), if cfg!(target_os = "linux") { "This Linux agent cannot capture the screen, so what the gesture caused was not watched: unknown, not nothing. Call screenshot to look (the picture is taken from the Mac)." } else { "The screen could not be captured after this gesture, so what it caused is unknown, not nothing. This happens when the gesture brought up a UAC prompt or the lock screen: those live on a separate secure desktop the agent cannot see. vm_screenshot shows it." }.into());
        return Value::Object(out);
    }
    let changed = vision::merge(settled.changed.iter().filter_map(|r| vision::clip(*r, screen)).collect(), 24, 6);
    let bounds = vision::bounds(&changed);
    out.insert("settled".into(), settled.settled.into());
    out.insert("waitedMs".into(), settled.waited_ms.into());
    if changed.is_empty() && !settled.covers_gesture {
        // 느린 캡처 길에서는 손짓이 도는 동안 바뀐 것을 모른다 — "없다" 고 하지 않는다
        out.insert("screenChanged".into(), Value::Null);
        out.insert("screenChangedUnknown".into(), "The fast capture path was not available for this gesture (it drops out for a few seconds after a UAC prompt or a display change), so changes that happened while the gesture was being sent were not seen. Nothing changed after it finished.".into());
    } else {
        out.insert("screenChanged".into(), (!changed.is_empty()).into());
    }
    out.insert("changed".into(), changed.iter().map(|r| rect_json(*r)).collect::<Vec<_>>().into());
    if !settled.ambient.is_empty() {
        // 줄곧 움직이는 곳은 멎음 판정에서 뺐다 — 뺐다는 것과 어디인지를 말한다
        out.insert("ambient".into(), vision::merge(settled.ambient.iter().filter_map(|r| vision::clip(*r, screen)).collect(), 24, 4).iter().map(|r| rect_json(*r)).collect::<Vec<_>>().into());
    }
    if !settled.settled {
        out.insert("note".into(), format!("The screen was still changing after {} ms (a video, an animation or a progress bar). What you get here is a moment in flight.", opts.max_ms).into());
    }

    //#region 창이 뜨고 사라진 것
    let now = d.window_list();
    let opened: Vec<Value> = now.iter().filter(|w| !before.iter().any(|b| b.id == w.id)).map(win_json).collect();
    let closed: Vec<Value> = before.iter().filter(|b| !now.iter().any(|w| w.id == b.id)).map(|b| json!({ "title": b.title, "process": b.process })).collect();
    if !opened.is_empty() {
        out.insert("opened".into(), grouped(opened).into());
    }
    if !closed.is_empty() {
        out.insert("closed".into(), grouped(closed).into());
    }
    let foreground = d.window(None);
    out.insert("foreground".into(), foreground.as_ref().map(win_json).unwrap_or(Value::Null));
    //#endregion

    if opts.targets {
        match scene(d, store, SceneArgs { window: None, query: None, max_targets: Some(40), marks: false, ocr: false }) {
            Ok(s) => {
                out.insert("scene".into(), s["scene"].clone());
                out.insert("targets".into(), s["targets"].clone());
                if let Some(n) = s.get("note") {
                    out.insert("targetsNote".into(), n.clone());
                }
            }
            Err(e) => {
                out.insert("targetsSkipped".into(), format!("{}: {}", e.code, e.message).into());
            }
        }
    }

    if opts.see {
        // 바뀐 곳만 붙인다. 화면의 절반 넘게 바뀌었으면 조각이 뜻이 없다 — 앞 창을 준다
        let area = |r: Rect| r.w as i64 * r.h as i64;
        let pick = match bounds {
            None => None,
            Some(b) if area(b) * 2 > area(screen) => foreground.as_ref().and_then(|w| vision::clip(w.rect, screen)).or(Some(screen)),
            // 둘레를 조금 붙인다(무엇의 일부인지 알아보게)
            Some(b) => vision::clip(Rect { x: b.x - 24, y: b.y - 24, w: b.w + 48, h: b.h + 48 }, screen),
        };
        match pick.map(|r| d.grab(r).and_then(|f| vision::jpeg(&f, 1280, 72).map(|j| (r, j)))) {
            Some(Ok((r, jpg))) => {
                out.insert("imageRegion".into(), rect_json(r));
                out.insert("image".into(), json!({ "w": jpg.w, "h": jpg.h, "mimeType": "image/jpeg", "bytes": jpg.bytes }));
                out.insert("screenPxPerImagePx".into(), (r.w as f64 / jpg.w as f64).into());
                out.insert("data".into(), jpg.base64.into());
            }
            Some(Err(e)) => {
                out.insert("imageSkipped".into(), format!("{}: {}", e.code, e.message).into());
            }
            // 바뀐 것이 없으면 그림도 없다 — 그것만으로 "아무 일도 없었다" 를 안다
            None => {
                out.insert("imageSkipped".into(), "nothing on screen changed".into());
            }
        }
    }
    Value::Object(out)
}
//#endregion

//#region 게스트 에이전트 안에서 기다리기
/// `before` 는 손짓 전의 창들이다 — `fresh` 가 그것과 견주어 새 창만 친다
pub fn wait_for(d: &dyn Desktop, args: WaitArgs, before: Option<&[Win]>) -> Result<Value, OpError> {
    if args.window.is_none() && args.process.is_none() && args.text.is_none() && !args.stable {
        return Err(err("bad_args", "Give at least one of window, process, text or stable."));
    }
    if args.fresh && before.is_none() {
        return Err(err("bad_args", "fresh only works inside a gesture's until, where the agent knows which windows were there before. In a separate wait_for the new window may already be up."));
    }
    let started = Instant::now();
    let timeout = Duration::from_millis(args.timeout_ms.unwrap_or(10_000).min(120_000));
    let lower = |s: &Option<String>| s.as_ref().map(|t| t.to_lowercase());
    let (want_window, want_process, want_text) = (lower(&args.window), lower(&args.process), lower(&args.text));
    let mut polls = 0u32;
    let mut found = Map::new();
    let mut met = false;
    loop {
        polls += 1;
        found.clear();
        // 창·프로세스: 둘 다 주면 **같은 창**이 둘을 채워야 한다
        let mut ok = true;
        let mut target: Option<Win> = None;
        if want_window.is_some() || want_process.is_some() {
            target = d.window_list().into_iter().find(|w| {
                (!args.fresh || !before.unwrap_or(&[]).iter().any(|b| b.id == w.id))
                    && want_window.as_ref().map(|t| w.title.to_lowercase().contains(t.as_str())).unwrap_or(true) && want_process.as_ref().map(|p| w.process.as_ref().map(|n| n.to_lowercase().trim_end_matches(".exe") == p.trim_end_matches(".exe")).unwrap_or(false)).unwrap_or(true)
            });
            ok = target.is_some();
            if let Some(w) = &target {
                found.insert("window".into(), win_json(w));
            }
        }
        if ok {
            if let Some(text) = &want_text {
                // 글자는 위에서 찾은 창에서, 없으면 앞 창에서 찾는다
                let hit = d.elements(target.as_ref().map(|w| w.id)).ok().and_then(|all| all.items.into_iter().find(|e| !e.offscreen && e.name.to_lowercase().contains(text.as_str())));
                ok = hit.is_some();
                if let Some(e) = hit {
                    found.insert("element".into(), element_json(&e));
                }
            }
        }
        // gone 이 아니면 ok 일 때, gone 이면 ok 가 아닐 때 채워진 것이다
        if ok != args.gone {
            met = true;
            break;
        }
        if started.elapsed() >= timeout {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut out = Map::new();
    if args.gone {
        found.clear();
    }
    // 화면이 멎기를 기다린다 — 다른 조건이 있으면 그것이 채워진 **뒤에**
    let has_other = want_window.is_some() || want_process.is_some() || want_text.is_some();
    if args.stable && (met || !has_other) {
        let left = timeout.saturating_sub(started.elapsed()).as_millis() as u64;
        let s = d.settle(300, left.max(300), Instant::now());
        out.insert("stable".into(), if s.measured { s.settled.into() } else { Value::Null });
        met = (met || !has_other) && s.measured && s.settled;
    }
    out.insert("met".into(), met.into());
    out.insert("waitedMs".into(), (started.elapsed().as_millis() as u64).into());
    out.insert("polls".into(), polls.into());
    out.extend(found);
    if !met {
        // 시한이 찼을 때 지금 무엇이 앞에 있는지 — 다음 판단의 실마리
        out.insert("foreground".into(), d.window(None).as_ref().map(win_json).unwrap_or(Value::Null));
    }
    Ok(Value::Object(out))
}
//#endregion

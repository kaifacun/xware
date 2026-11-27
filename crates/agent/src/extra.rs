//! 손짓과 보기 바깥의 일들 — 글자 읽기, 파일 주고받기, 녹화. OS 가 없다(`Desktop` 과 std 만 쓴다).
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{json, Value};
use xware_proto::{FileListArgs, FileReadArgs, FileWriteArgs, OpError, ReadTextArgs, RecordArgs, Rect};

use crate::platform::{self, Desktop, TextLine};
use crate::vision::{self, Frame};

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}

//#region 글자 읽기
/// 작은 글자는 키워서 읽힌다: 장을 정수배로 늘린다(가장 가까운 점 — 글자의 모서리를 흐리지 않는다)
pub fn upscale(src: &Frame, k: i32) -> Frame {
    let (w, h) = (src.w * k, src.h * k);
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        let sy = (y / k) as usize;
        let row = &src.bgra[sy * src.w as usize * 4..(sy + 1) * src.w as usize * 4];
        let out = &mut bgra[(y * w * 4) as usize..((y + 1) * w * 4) as usize];
        for x in 0..w as usize {
            let sx = x / k as usize;
            out[x * 4..x * 4 + 4].copy_from_slice(&row[sx * 4..sx * 4 + 4]);
        }
    }
    Frame { x: src.x, y: src.y, w, h, bgra }
}

/// 그 네모의 글줄들. 좁은 영역은 두 배로 키워 읽고 좌표를 되돌린다
pub fn lines_in(d: &dyn Desktop, r: Rect, language: Option<&str>) -> Result<(Vec<TextLine>, String), OpError> {
    let frame = d.grab(r)?;
    // 화면 전체를 키우면 느리기만 하다 — 100만 화소 아래일 때만 키운다
    let k = if (r.w as i64) * (r.h as i64) <= 1_000_000 { 2 } else { 1 };
    if k == 1 {
        let out = d.read_text(&frame, language)?;
        return Ok((out.lines, out.language));
    }
    let big = upscale(&frame, k);
    let mut out = d.read_text(&big, language)?;
    let back = |q: Rect| Rect { x: r.x + (q.x - r.x) / k, y: r.y + (q.y - r.y) / k, w: q.w / k, h: q.h / k };
    for line in &mut out.lines {
        line.rect = back(line.rect);
        for word in &mut line.words {
            word.1 = back(word.1);
        }
    }
    Ok((out.lines, out.language))
}

pub fn read_text(d: &dyn Desktop, args: ReadTextArgs) -> Result<Value, OpError> {
    let started = Instant::now();
    let screen = d.screen_rect();
    let want = match (&args.region, &args.window) {
        (Some(_), Some(_)) => return Err(err("bad_args", "Give region or window, not both.")),
        (Some(r), None) => *r,
        (None, Some(w)) => {
            let id = match w {
                Value::String(s) if s == "foreground" => None,
                Value::Number(n) => n.as_i64(),
                _ => return Err(err("bad_args", "window is \"foreground\" or a window handle from the windows tool.")),
            };
            d.window(id).ok_or_else(|| err("window_gone", "There is no such window. Call windows for the current list."))?.rect
        }
        (None, None) => screen,
    };
    let r = vision::clip(want, screen).ok_or_else(|| err("region_off_screen", "That area does not overlap the screen."))?;
    let (lines, language) = lines_in(d, r, args.language.as_deref())?;
    let query = args.query.as_deref().map(|q| q.to_lowercase()).filter(|q| !q.is_empty());
    let total = lines.len();
    // 한 줄에 하나, 짧게: [글, 한가운데 x, y, 너비, 높이]. query 가 있으면 그 글이 든 **낱말 묶음**의 자리를 낸다
    let mut rows = Vec::new();
    for line in &lines {
        match &query {
            None => rows.push(json!([line.text, line.rect.x + line.rect.w / 2, line.rect.y + line.rect.h / 2, line.rect.w, line.rect.h])),
            Some(q) => {
                if let Some(hit) = find_words(line, q) {
                    rows.push(json!([line.text, hit.x + hit.w / 2, hit.y + hit.h / 2, hit.w, hit.h]));
                }
            }
        }
    }
    Ok(json!({
        "region": { "x": r.x, "y": r.y, "w": r.w, "h": r.h },
        "lineColumns": ["text", "x", "y", "w", "h"],
        "lines": rows,
        "counts": { "lines": total, "listed": rows.len() },
        "language": language,
        "languages": d.ocr_languages(),
        "elapsedMs": started.elapsed().as_millis() as u64,
        "note": "Read by OCR: letters can be wrong (l/I/1, O/0) and text in a language the recognizer does not have comes out as garbage or nothing. x and y are the centre in screen pixels, ready for click.",
    }))
}

/// 줄 안에서 그 글이 걸친 낱말들의 네모. 낱말 경계에 딱 맞지 않아도 걸친 낱말 전부를 싼다
pub fn find_words(line: &TextLine, query_lower: &str) -> Option<Rect> {
    // 낱말들을 빈칸 하나로 이어 붙인 글에서 찾는다(읽기 엔진이 낸 줄 글과 같다 — CJK 는 빈칸 없이 붙여서도 찾는다)
    for joiner in [" ", ""] {
        let mut spans = Vec::new();
        let mut joined = String::new();
        for (i, (text, _)) in line.words.iter().enumerate() {
            if i > 0 {
                joined.push_str(joiner);
            }
            let start = joined.len();
            joined.push_str(&text.to_lowercase());
            spans.push((start, joined.len()));
        }
        if let Some(at) = joined.find(query_lower) {
            let end = at + query_lower.len();
            let hit: Vec<Rect> = spans.iter().zip(&line.words).filter(|((s, e), _)| *s < end && *e > at).map(|(_, (_, r))| *r).collect();
            return vision::bounds(&hit);
        }
    }
    None
}
//#endregion

//#region 파일 주고받기 — 게스트 에이전트의 줄을 타고 조각으로 (vmrun 보다 빠르고 로그인 계정이 필요 없다)
pub fn file_write(args: FileWriteArgs) -> Result<Value, OpError> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(args.data.as_bytes()).map_err(|e| err("bad_args", format!("data is not base64: {e}")))?;
    let path = PathBuf::from(&args.path);
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| err("file_failed", format!("creating {}: {e}", parent.display())))?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).write(true).append(args.append).truncate(!args.append).open(&path).map_err(|e| err("file_failed", format!("opening {}: {e}", args.path)))?;
    file.write_all(&bytes).map_err(|e| err("file_failed", format!("writing {}: {e}", args.path)))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    Ok(json!({ "path": args.path, "wrote": bytes.len(), "size": size }))
}

pub fn file_read(args: FileReadArgs) -> Result<Value, OpError> {
    let mut file = std::fs::File::open(&args.path).map_err(|e| err(if e.kind() == std::io::ErrorKind::NotFound { "not_found" } else { "file_failed" }, format!("opening {}: {e}", args.path)))?;
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let want = args.max_bytes.unwrap_or(512 * 1024).clamp(1, 4 * 1024 * 1024) as usize;
    file.seek(SeekFrom::Start(args.offset)).map_err(|e| err("file_failed", e.to_string()))?;
    let mut buf = vec![0u8; want];
    let mut got = 0;
    while got < want {
        match file.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) => return Err(err("file_failed", format!("reading {}: {e}", args.path))),
        }
    }
    buf.truncate(got);
    Ok(json!({ "path": args.path, "size": size, "offset": args.offset, "bytes": got, "eof": args.offset + got as u64 >= size, "data": base64::engine::general_purpose::STANDARD.encode(&buf) }))
}

pub fn file_list(args: FileListArgs) -> Result<Value, OpError> {
    let meta = std::fs::metadata(&args.path).map_err(|e| err(if e.kind() == std::io::ErrorKind::NotFound { "not_found" } else { "file_failed" }, format!("{}: {e}", args.path)))?;
    if !meta.is_dir() {
        return Ok(json!({ "path": args.path, "isDir": false, "size": meta.len() }));
    }
    let mut entries = Vec::new();
    let mut total = 0;
    for entry in std::fs::read_dir(&args.path).map_err(|e| err("file_failed", format!("{}: {e}", args.path)))?.flatten() {
        total += 1;
        if entries.len() < 500 {
            let m = entry.metadata().ok();
            let is_dir = m.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            entries.push(json!([entry.file_name().to_string_lossy(), if is_dir { Value::from("dir") } else { m.map(|m| m.len()).into() }]));
        }
    }
    Ok(json!({ "path": args.path, "isDir": true, "entryColumns": ["name", "size or \"dir\""], "entries": entries, "truncated": total > entries.len() }))
}
//#endregion

//#region 녹화 — 스레드 하나가 정해진 박자로 화면을 잡아 영상에 넣는다
struct Recording {
    stop: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<Result<Value, OpError>>,
    path: String,
    started: Instant,
    session: String,
}

static RECORDING: Mutex<Option<Recording>> = Mutex::new(None);

/// 장을 영상 크기로 줄여 BGRA 로 낸다(크기가 같으면 그대로)
fn fit(frame: &Frame, w: i32, h: i32) -> Vec<u8> {
    if frame.w == w && frame.h == h {
        return frame.bgra.clone();
    }
    let rgb = vision::to_rgb(frame, w, h);
    let mut out = vec![0u8; (w * h * 4) as usize];
    for (i, px) in rgb.chunks_exact(3).enumerate() {
        out[i * 4] = px[2];
        out[i * 4 + 1] = px[1];
        out[i * 4 + 2] = px[0];
        out[i * 4 + 3] = 255;
    }
    out
}

pub fn record_start(d: &dyn Desktop, args: RecordArgs, session: &str, agent_dir: &std::path::Path) -> Result<Value, OpError> {
    let mut slot = RECORDING.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(r) = slot.as_ref() {
        if !r.thread.is_finished() {
            return Err(err("already_recording", format!("A recording to {} is running (started by session {:?} {} s ago). Call record_stop first; there is one recorder per desktop.", r.path, r.session, r.started.elapsed().as_secs())));
        }
    }
    let screen = d.screen_rect();
    let region = vision::clip(args.region.unwrap_or(screen), screen).ok_or_else(|| err("region_off_screen", "That area does not overlap the screen."))?;
    let fps = args.fps.unwrap_or(8).clamp(1, 30);
    let max = Duration::from_secs(args.max_seconds.unwrap_or(120).clamp(1, 1800));
    let max_width = args.max_width.unwrap_or(1280).clamp(160, 3840);
    let (w, h) = if region.w > max_width { (max_width, (region.h as i64 * max_width as i64 / region.w as i64) as i32) } else { (region.w, region.h) };
    let path = match args.path {
        Some(p) => p,
        None => {
            let dir = agent_dir.join("recordings");
            std::fs::create_dir_all(&dir).map_err(|e| err("file_failed", e.to_string()))?;
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            dir.join(format!("rec-{secs}.mp4")).to_string_lossy().to_string()
        }
    };
    // 영상 쓰기를 여기서 세워 본다 — 못 세우면 「시작했다」고 답하지 않는다
    let mut recorder = d.recorder(&path, w, h, fps)?;
    let (vw, vh) = recorder.size();
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let thread = std::thread::spawn(move || -> Result<Value, OpError> {
        let d = platform::desktop()?;
        let tick = Duration::from_nanos(1_000_000_000 / fps as u64);
        let started = Instant::now();
        let (mut n, mut dropped, mut failed) = (0u64, 0u64, 0u64);
        let mut last: Option<Vec<u8>> = None;
        let mut why_stopped = "stopped";
        loop {
            if flag.load(Ordering::Relaxed) {
                break;
            }
            if started.elapsed() >= max {
                why_stopped = "maxSeconds reached";
                break;
            }
            // 못 잡은 박자(보안 바탕화면 등)는 앞 장을 되풀이해 영상의 시간을 지킨다
            match d.grab(region) {
                Ok(frame) => last = Some(fit(&frame, vw, vh)),
                Err(_) => failed += 1,
            }
            if let Some(bgra) = &last {
                recorder.frame(bgra, (n as i64) * (10_000_000 / fps as i64))?;
            }
            n += 1;
            // 다음 박자까지 쉰다. 부호화가 박자보다 느리면 밀린 박자를 건너뛴다(영상이 실제 시간보다 길어지지 않게)
            let due = tick * n as u32;
            let now = started.elapsed();
            if now < due {
                std::thread::sleep(due - now);
            } else {
                let behind = ((now - due).as_nanos() / tick.as_nanos()) as u64;
                dropped += behind;
                n += behind;
            }
        }
        let mut out = recorder.finish()?;
        out["fps"] = fps.into();
        out["region"] = json!({ "x": region.x, "y": region.y, "w": region.w, "h": region.h });
        out["droppedFrames"] = dropped.into();
        out["uncapturedFrames"] = failed.into();
        out["ended"] = why_stopped.into();
        Ok(out)
    });
    *slot = Some(Recording { stop, thread, path: path.clone(), started: Instant::now(), session: session.to_string() });
    Ok(json!({ "recording": true, "path": path, "fps": fps, "video": { "w": vw, "h": vh }, "maxSeconds": max.as_secs(), "note": "Recording in the guest. Call record_stop to finish the file (it also ends by itself at maxSeconds), then file_get to bring it to the Mac." }))
}

pub fn record_stop() -> Result<Value, OpError> {
    let taken = RECORDING.lock().unwrap_or_else(|p| p.into_inner()).take();
    let Some(r) = taken else { return Err(err("not_recording", "No recording is running.")) };
    r.stop.store(true, Ordering::Relaxed);
    r.thread.join().unwrap_or_else(|_| Err(err("record_failed", "The recorder crashed; the file may be unreadable.")))
}

pub fn record_status() -> Result<Value, OpError> {
    let slot = RECORDING.lock().unwrap_or_else(|p| p.into_inner());
    Ok(match slot.as_ref() {
        Some(r) => json!({ "recording": !r.thread.is_finished(), "path": r.path, "seconds": r.started.elapsed().as_secs(), "session": r.session, "note": if r.thread.is_finished() { Value::from("It ended by itself; call record_stop to get its summary.") } else { Value::Null } }),
        None => json!({ "recording": false }),
    })
}
//#endregion

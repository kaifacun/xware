//! 윈도우의 나머지 손 — 글자 읽기(OCR), 클립보드, 열기, 녹화(Media Foundation).
use std::time::Instant;

use serde_json::{json, Value};
use windows::core::{w, GUID, HRESULT, HSTRING, PCWSTR};
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Threading::GetProcessId;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use xware_proto::{LaunchArgs, OpError, Rect};

use super::{OcrOut, Recorder, TextLine};
use crate::vision::Frame;

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}

fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

//#region 글자 읽기 — Windows.Media.Ocr (윈도우에 든 것, 내려받을 것이 없다)
pub fn ocr_languages() -> Vec<String> {
    com();
    let mut out = Vec::new();
    if let Ok(list) = OcrEngine::AvailableRecognizerLanguages() {
        for lang in list {
            if let Ok(tag) = lang.LanguageTag() {
                out.push(tag.to_string());
            }
        }
    }
    out
}

pub fn read_text(frame: &Frame, want: Option<&str>) -> Result<OcrOut, OpError> {
    com();
    let fail = |what: &str, e: windows::core::Error| err("ocr_failed", format!("{what}: {e}"));
    let max = OcrEngine::MaxImageDimension().unwrap_or(10_000) as i32;
    if frame.w > max || frame.h > max {
        return Err(err("ocr_failed", format!("The area is {}x{}, and the recognizer takes at most {max} pixels a side.", frame.w, frame.h)));
    }
    let engine = match want {
        Some(tag) => windows::Globalization::Language::CreateLanguage(&HSTRING::from(tag)).and_then(|l| OcrEngine::TryCreateFromLanguage(&l)).map_err(|e| err("ocr_unavailable", format!("Windows has no text recognizer for {tag:?} ({e}). Installed: {:?}.", ocr_languages()))),
        None => OcrEngine::TryCreateFromUserProfileLanguages().map_err(|e| err("ocr_unavailable", format!("Windows has no text recognizer for this user's languages ({e}). Installed recognizer languages: {:?}. Add one in Settings > Time & language > Language & region (the language's optional feature \"Optical character recognition\").", ocr_languages()))),
    }?;
    let language = engine.RecognizerLanguage().and_then(|l| l.LanguageTag()).map(|t| t.to_string()).unwrap_or_default();
    let writer = DataWriter::new().map_err(|e| fail("buffer", e))?;
    writer.WriteBytes(&frame.bgra).map_err(|e| fail("buffer", e))?;
    let buffer = writer.DetachBuffer().map_err(|e| fail("buffer", e))?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buffer, BitmapPixelFormat::Bgra8, frame.w, frame.h, BitmapAlphaMode::Ignore).map_err(|e| fail("bitmap", e))?;
    let result = engine.RecognizeAsync(&bitmap).map_err(|e| fail("recognize", e))?.get().map_err(|e| fail("recognize", e))?;
    let mut lines = Vec::new();
    for line in result.Lines().map_err(|e| fail("lines", e))? {
        let mut words = Vec::new();
        for word in line.Words().map_err(|e| fail("words", e))? {
            let (Ok(text), Ok(r)) = (word.Text(), word.BoundingRect()) else { continue };
            words.push((text.to_string(), Rect { x: frame.x + r.X.round() as i32, y: frame.y + r.Y.round() as i32, w: r.Width.round() as i32, h: r.Height.round() as i32 }));
        }
        if words.is_empty() {
            continue;
        }
        let (x0, y0) = (words.iter().map(|w| w.1.x).min().unwrap(), words.iter().map(|w| w.1.y).min().unwrap());
        let (x1, y1) = (words.iter().map(|w| w.1.x + w.1.w).max().unwrap(), words.iter().map(|w| w.1.y + w.1.h).max().unwrap());
        lines.push(TextLine { text: line.Text().map(|t| t.to_string()).unwrap_or_default(), rect: Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }, words });
    }
    Ok(OcrOut { lines, language })
}
//#endregion

//#region 클립보드 (글만)
const CF_UNICODETEXT: u32 = 13;

struct Clipboard;
impl Clipboard {
    fn open() -> Result<Self, OpError> {
        // 다른 프로그램이 쥐고 있으면 잠깐 뒤에 열린다
        for _ in 0..10 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        Err(err("clipboard_busy", "Another program is holding the clipboard open. Try again."))
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

pub fn clipboard_get() -> Result<Option<String>, OpError> {
    let _c = Clipboard::open()?;
    unsafe {
        let Ok(handle) = GetClipboardData(CF_UNICODETEXT) else { return Ok(None) };
        let global = HGLOBAL(handle.0);
        let p = GlobalLock(global) as *const u16;
        if p.is_null() {
            return Ok(None);
        }
        let max = GlobalSize(global) / 2;
        let mut len = 0;
        while len < max && *p.add(len) != 0 {
            len += 1;
        }
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        let _ = GlobalUnlock(global);
        Ok(Some(text))
    }
}

pub fn clipboard_set(text: &str) -> Result<(), OpError> {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let _c = Clipboard::open()?;
    unsafe {
        EmptyClipboard().map_err(|e| err("os_error", format!("EmptyClipboard: {e}")))?;
        let global = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2).map_err(|e| err("os_error", format!("GlobalAlloc: {e}")))?;
        let p = GlobalLock(global) as *mut u16;
        if p.is_null() {
            return Err(err("os_error", "GlobalLock failed"));
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        let _ = GlobalUnlock(global);
        // 넘긴 뒤에는 클립보드가 그 메모리의 임자다
        SetClipboardData(CF_UNICODETEXT, Some(HANDLE(global.0))).map_err(|e| err("os_error", format!("SetClipboardData: {e}")))?;
    }
    Ok(())
}
//#endregion

//#region 열기 — 탐색기에서 두 번 누른 것과 같다 (ShellExecute "open")
pub fn launch(args: LaunchArgs) -> Result<Value, OpError> {
    // ★ 권한 상승을 묻는 프로그램이면 ShellExecute 는 **UAC 창에 답이 올 때까지 돌아오지 않는다**(실측: 123초 뒤 저절로 취소).
    //   그 창은 게스트 에이전트가 못 누르므로 여기서 기다리면 아무도 답할 수 없다 — 딴 스레드에서 열고, 곧 돌아오지 않으면 그렇다고 답한다
    let path = args.path.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(launch_blocking(args));
    });
    match rx.recv_timeout(std::time::Duration::from_millis(2500)) {
        Ok(r) => r,
        Err(_) => Ok(json!({ "launched": path, "pid": null, "pending": true, "note": "Windows has not finished opening this after 2.5 s. The usual cause is a UAC consent prompt on the secure desktop waiting for an answer: take a screenshot (it falls back to a picture from outside the VM), then answer with vm_key alt+y or alt+n. Unanswered, Windows cancels it after about two minutes." })),
    }
}

fn launch_blocking(args: LaunchArgs) -> Result<Value, OpError> {
    com();
    let file = HSTRING::from(args.path.as_str());
    let params = args.args.as_deref().map(HSTRING::from);
    let cwd = args.cwd.as_deref().map(HSTRING::from);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("open"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: params.as_ref().map(|p| PCWSTR(p.as_ptr())).unwrap_or(PCWSTR::null()),
        lpDirectory: cwd.as_ref().map(|p| PCWSTR(p.as_ptr())).unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
        let code = if e.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) || e.code() == HRESULT::from_win32(ERROR_PATH_NOT_FOUND.0) { "not_found" } else if e.code() == HRESULT::from_win32(ERROR_CANCELLED.0) { "elevation_refused" } else { "launch_failed" };
        err(code, format!("Windows could not open {:?}: {e}", args.path))
    })?;
    // 이미 도는 프로그램이 받아 갔으면(탐색기·브라우저 탭) 새 프로세스가 없다 — 그것은 실패가 아니다
    let pid = if info.hProcess.is_invalid() {
        None
    } else {
        let pid = unsafe { GetProcessId(info.hProcess) };
        unsafe {
            let _ = CloseHandle(info.hProcess);
        }
        Some(pid)
    };
    Ok(json!({ "launched": args.path, "pid": pid, "note": if pid.is_none() { Value::from("No new process: an already running program took it (normal for folders, URLs and documents).") } else { Value::Null } }))
}
//#endregion

//#region 녹화 — Media Foundation 으로 H.264 MP4. 하드웨어 인코더가 있으면 쓰게 열어 둔다
/// 이 게스트에 있는 하드웨어 H.264 인코더의 이름들 (없으면 빈 목록 = 소프트웨어로 부호화한다)
pub fn hardware_encoders() -> Vec<String> {
    com();
    let mut names = Vec::new();
    unsafe {
        if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_err() {
            return names;
        }
        let out_type = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
        let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut count = 0u32;
        if MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, None, Some(&out_type), &mut list, &mut count).is_ok() && !list.is_null() {
            for i in 0..count as usize {
                if let Some(activate) = (*list.add(i)).take() {
                    let mut buf = [0u16; 256];
                    let mut len = 0u32;
                    if activate.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut buf, Some(&mut len)).is_ok() {
                        names.push(String::from_utf16_lossy(&buf[..len as usize]));
                    }
                }
            }
            CoTaskMemFree(Some(list as *const _));
        }
        let _ = MFShutdown();
    }
    names
}

pub struct MfRecorder {
    writer: IMFSinkWriter,
    stream: u32,
    w: u32,
    h: u32,
    frame_100ns: i64,
    frames: u64,
    path: String,
    started: Instant,
    hardware: Vec<String>,
}
// 녹화 스레드 하나만 쥔다. MTA 의 COM 객체라 스레드를 건너도 된다
unsafe impl Send for MfRecorder {}

fn set_u64(t: &IMFMediaType, key: &GUID, hi: u32, lo: u32) -> windows::core::Result<()> {
    unsafe { t.SetUINT64(key, ((hi as u64) << 32) | lo as u64) }
}

pub fn recorder(path: &str, w: i32, h: i32, fps: u32) -> Result<Box<dyn Recorder + Send>, OpError> {
    com();
    // H.264 는 짝수 크기만 받는다
    let (w, h) = ((w as u32) & !1, (h as u32) & !1);
    let hardware = hardware_encoders();
    let make = || -> windows::core::Result<(IMFSinkWriter, u32)> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2)?;
            let attrs = attrs.unwrap();
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let writer = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &attrs)?;
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            // 화면 글자가 뭉개지지 않을 만큼: 픽셀당 0.1 비트 × fps, 1~12 Mbps
            let bitrate = ((w as u64 * h as u64 * fps as u64) / 10).clamp(1_000_000, 12_000_000) as u32;
            out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            set_u64(&out, &MF_MT_FRAME_SIZE, w, h)?;
            set_u64(&out, &MF_MT_FRAME_RATE, fps, 1)?;
            set_u64(&out, &MF_MT_PIXEL_ASPECT_RATIO, 1, 1)?;
            let stream = writer.AddStream(&out)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            // 양수 보폭 = 위에서 아래로 (우리 장이 그렇게 놓여 있다)
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
            set_u64(&input, &MF_MT_FRAME_SIZE, w, h)?;
            set_u64(&input, &MF_MT_FRAME_RATE, fps, 1)?;
            set_u64(&input, &MF_MT_PIXEL_ASPECT_RATIO, 1, 1)?;
            writer.SetInputMediaType(stream, &input, None)?;
            writer.BeginWriting()?;
            Ok((writer, stream))
        }
    };
    let (writer, stream) = make().map_err(|e| err("record_failed", format!("The video writer could not be set up ({e}). Check that the folder of {path:?} exists and is writable.")))?;
    Ok(Box::new(MfRecorder { writer, stream, w, h, frame_100ns: 10_000_000 / fps as i64, frames: 0, path: path.to_string(), started: Instant::now(), hardware }))
}

impl Recorder for MfRecorder {
    fn size(&self) -> (i32, i32) {
        (self.w as i32, self.h as i32)
    }

    fn frame(&mut self, bgra: &[u8], at_100ns: i64) -> Result<(), OpError> {
        let bytes = (self.w * self.h * 4) as usize;
        if bgra.len() < bytes {
            return Err(err("record_failed", "frame smaller than the video"));
        }
        let put = || -> windows::core::Result<()> {
            unsafe {
                let buffer = MFCreateMemoryBuffer(bytes as u32)?;
                let mut p = std::ptr::null_mut();
                buffer.Lock(&mut p, None, None)?;
                std::ptr::copy_nonoverlapping(bgra.as_ptr(), p, bytes);
                buffer.Unlock()?;
                buffer.SetCurrentLength(bytes as u32)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&buffer)?;
                sample.SetSampleTime(at_100ns)?;
                sample.SetSampleDuration(self.frame_100ns)?;
                self.writer.WriteSample(self.stream, &sample)
            }
        };
        put().map_err(|e| err("record_failed", format!("writing a frame failed: {e}")))?;
        self.frames += 1;
        Ok(())
    }

    fn finish(self: Box<Self>) -> Result<Value, OpError> {
        unsafe { self.writer.Finalize() }.map_err(|e| err("record_failed", format!("closing the video failed: {e}")))?;
        let size = std::fs::metadata(&self.path).map(|m| m.len()).ok();
        Ok(json!({
            "path": self.path, "bytes": size, "frames": self.frames, "seconds": self.started.elapsed().as_secs_f64(),
            "video": { "w": self.w, "h": self.h, "codec": "H.264 (MP4)" },
            "hardwareEncoders": self.hardware,
            "encoder": if self.hardware.is_empty() { "software: this guest lists no hardware H.264 encoder" } else { "hardware transforms were allowed; Media Foundation chose among the encoders listed" },
        }))
    }
}
//#endregion

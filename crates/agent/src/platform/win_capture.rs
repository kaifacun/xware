//! 윈도우의 눈 — 화면을 쥐고 있는 스레드 하나.
//!
//! 길이 둘이다:
//!   · **DXGI Desktop Duplication (GPU)** — 화면이 바뀔 때만 새 장이 오고, 바뀐 네모를 OS 가 알려 준다.
//!     "멎었는가" 가 곧 "새 장이 안 온다" 이고, 찍기는 쥐고 있는 장에서 베끼는 일이다.
//!   · **GDI BitBlt** — 어디서나 된다. DXGI 가 서지 않을 때의 길이고, 바뀐 곳은 칸마다 견주어 찾는다.
//! 어느 길로 서 있는지는 `backend()` 가 말한다 — 짐작으로 적지 않는다.

use std::mem::size_of;
use std::sync::mpsc::{channel, Sender};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use xware_proto::{OpError, Rect};

use crate::vision::{Frame, Motion, Settled};

fn err(code: &str, message: impl Into<String>) -> OpError {
    OpError::new(code, message)
}

pub fn virtual_screen() -> Rect {
    unsafe { Rect { x: GetSystemMetrics(SM_XVIRTUALSCREEN), y: GetSystemMetrics(SM_YVIRTUALSCREEN), w: GetSystemMetrics(SM_CXVIRTUALSCREEN), h: GetSystemMetrics(SM_CYVIRTUALSCREEN) } }
}

//#region GDI
pub fn gdi_grab(r: Rect) -> Result<Frame, OpError> {
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() {
            return Err(err("capture_failed", "GetDC returned no device context. The session may be locked or have no desktop."));
        }
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, r.w, r.h);
        let old = SelectObject(mem, bmp.into());
        // CAPTUREBLT 는 넣지 않는다. ⚠️ 그것이 느림의 까닭인지는 **가르지 못했다**(bench 가 서로 다른 것을 재었다) —
        //   이 길은 DXGI 가 서지 않을 때만 쓰인다. 실측(2026-11-27, 2152x1352): 전체 화면 GDI 118~292ms, DXGI 24~66ms
        let blt = BitBlt(mem, 0, 0, r.w, r.h, Some(screen), r.x, r.y, SRCCOPY);
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: r.w, biHeight: -r.h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
        let mut bgra = vec![0u8; (r.w as usize) * (r.h as usize) * 4];
        let lines = if blt.is_ok() { GetDIBits(mem, bmp, 0, r.h as u32, Some(bgra.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS) } else { 0 };
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if let Err(e) = blt {
            return Err(err("capture_failed", format!("BitBlt failed: {e}. The session may be locked, or a secure desktop (a UAC prompt) is showing.")));
        }
        if lines == 0 {
            return Err(err("capture_failed", "GetDIBits copied no lines."));
        }
        Ok(Frame { x: r.x, y: r.y, w: r.w, h: r.h, bgra })
    }
}

/// bench 용: CAPTUREBLT 를 켠 채 잡는 데 걸리는 시간(ms)
pub fn gdi_grab_captureblt_ms(r: Rect) -> Option<u64> {
    unsafe {
        let t = Instant::now();
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, r.w, r.h);
        let old = SelectObject(mem, bmp.into());
        let ok = BitBlt(mem, 0, 0, r.w, r.h, Some(screen), r.x, r.y, SRCCOPY | CAPTUREBLT).is_ok();
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        ok.then(|| t.elapsed().as_millis() as u64)
    }
}
//#endregion

//#region DXGI Desktop Duplication
struct Dxgi {
    context: ID3D11DeviceContext,
    device: ID3D11Device,
    dup: IDXGIOutputDuplication,
    staging: ID3D11Texture2D,
    w: i32,
    h: i32,
    /// 쥐고 있는 마지막 장 (BGRA, 위에서 아래로)
    frame: Vec<u8>,
    have_frame: bool,
}

impl Dxgi {
    fn new() -> Result<Dxgi, String> {
        unsafe {
            // 모니터가 여럿이면 출력 하나로는 가상 화면을 못 덮는다 — 그때는 GDI 로 간다
            if GetSystemMetrics(SM_CMONITORS) != 1 {
                return Err("more than one monitor (only a single output is duplicated)".into());
            }
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context)).map_err(|e| format!("D3D11CreateDevice: {e}"))?;
            let (device, context) = (device.ok_or("no device")?, context.ok_or("no context")?);
            let adapter = device.cast::<IDXGIDevice>().map_err(|e| e.to_string())?.GetAdapter().map_err(|e| format!("GetAdapter: {e}"))?;
            let output = adapter.EnumOutputs(0).map_err(|e| format!("EnumOutputs: {e}"))?;
            let dup = output.cast::<IDXGIOutput1>().map_err(|e| e.to_string())?.DuplicateOutput(&device).map_err(|e| format!("DuplicateOutput: {e}"))?;
            let desc = dup.GetDesc();
            let (w, h) = (desc.ModeDesc.Width as i32, desc.ModeDesc.Height as i32);
            let staging_desc = D3D11_TEXTURE2D_DESC {
                Width: w as u32,
                Height: h as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
            };
            let mut staging = None;
            device.CreateTexture2D(&staging_desc, None, Some(&mut staging)).map_err(|e| format!("CreateTexture2D: {e}"))?;
            Ok(Dxgi { context, device, dup, staging: staging.ok_or("no staging texture")?, w, h, frame: vec![0u8; (w as usize) * (h as usize) * 4], have_frame: false })
        }
    }

    /// 새 장이 있으면 받아 쥔다. `Ok(Some(바뀐 네모들))` = 새 장이 왔다, `Ok(None)` = 그 시간 안에 화면이 바뀌지 않았다
    fn pump(&mut self, timeout_ms: u32) -> Result<Option<Vec<Rect>>, String> {
        unsafe {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            match self.dup.AcquireNextFrame(timeout_ms, &mut info, &mut resource) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
                Err(e) => return Err(format!("AcquireNextFrame: {e}")),
            }
            let result = (|| -> Result<Option<Vec<Rect>>, String> {
                // 커서만 움직인 장은 화면이 바뀐 것이 아니다
                if info.LastPresentTime == 0 && self.have_frame {
                    return Ok(None);
                }
                let texture: ID3D11Texture2D = resource.as_ref().ok_or("no frame resource")?.cast().map_err(|e| e.to_string())?;
                self.context.CopyResource(&self.staging, &texture);
                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context.Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).map_err(|e| format!("Map: {e}"))?;
                let row = (self.w as usize) * 4;
                for y in 0..self.h as usize {
                    let src = std::slice::from_raw_parts((mapped.pData as *const u8).add(y * mapped.RowPitch as usize), row);
                    self.frame[y * row..(y + 1) * row].copy_from_slice(src);
                }
                self.context.Unmap(&self.staging, 0);
                let first = !self.have_frame;
                self.have_frame = true;
                //#region 바뀐 네모 — OS 가 준다 (옮겨진 네모는 도착 자리를 바뀐 곳으로 센다)
                let mut rects: Vec<Rect> = Vec::new();
                if first {
                    rects.push(Rect { x: 0, y: 0, w: self.w, h: self.h });
                } else if info.TotalMetadataBufferSize > 0 {
                    let mut need = 0u32;
                    let mut dirty = vec![RECT::default(); (info.TotalMetadataBufferSize as usize / size_of::<RECT>()).max(1)];
                    if self.dup.GetFrameDirtyRects((dirty.len() * size_of::<RECT>()) as u32, dirty.as_mut_ptr(), &mut need).is_ok() {
                        for r in &dirty[..(need as usize / size_of::<RECT>()).min(dirty.len())] {
                            rects.push(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
                        }
                    }
                    let mut moves = vec![DXGI_OUTDUPL_MOVE_RECT::default(); (info.TotalMetadataBufferSize as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()).max(1)];
                    if self.dup.GetFrameMoveRects((moves.len() * size_of::<DXGI_OUTDUPL_MOVE_RECT>()) as u32, moves.as_mut_ptr(), &mut need).is_ok() {
                        for m in &moves[..(need as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()).min(moves.len())] {
                            let r = m.DestinationRect;
                            rects.push(Rect { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top });
                        }
                    }
                }
                //#endregion
                Ok(Some(rects))
            })();
            let _ = self.dup.ReleaseFrame();
            result
        }
    }

    fn copy(&self, r: Rect) -> Frame {
        let mut bgra = vec![0u8; (r.w as usize) * (r.h as usize) * 4];
        let row = (r.w as usize) * 4;
        for y in 0..r.h as usize {
            let s = ((r.y as usize + y) * self.w as usize + r.x as usize) * 4;
            bgra[y * row..(y + 1) * row].copy_from_slice(&self.frame[s..s + row]);
        }
        Frame { x: r.x, y: r.y, w: r.w, h: r.h, bgra }
    }
}
//#endregion

//#region 눈 스레드 — DXGI 물건들은 한 스레드에 산다
enum Req {
    Grab(Rect, Sender<Result<Frame, OpError>>),
    Settle { quiet_ms: u64, max_ms: u64, since: Instant, reply: Sender<Settled> },
    Backend(Sender<(String, Option<String>)>),
}

pub struct Eye(Sender<Req>);

static EYE: OnceLock<Eye> = OnceLock::new();

pub fn eye() -> &'static Eye {
    EYE.get_or_init(|| {
        let (tx, rx) = channel::<Req>();
        std::thread::spawn(move || {
            // 서지 않으면 까닭을 쥐고 GDI 로 간다
            let (mut dxgi, mut why_not) = match Dxgi::new() {
                Ok(d) => (Some(d), None),
                Err(e) => (None, Some(e)),
            };
            // 화면 전환(UAC·해상도 바뀜) 뒤에는 복제가 끊긴다 — 한 번 다시 세워 본다
            let mut revive = |dxgi: &mut Option<Dxgi>, why: &mut Option<String>, e: String| match Dxgi::new() {
                Ok(d) => *dxgi = Some(d),
                Err(e2) => {
                    *dxgi = None;
                    *why = Some(format!("{e}; then {e2}"));
                }
            };
            // 칸마다의 움직임 내력 — 호출을 넘어 산다(줄곧 움직이는 곳을 한 번 배우면 다음 손짓은 바로 멎는다)
            let mut motion = Motion::default();
            let mut last_try = Instant::now();
            loop {
                //#region 일이 없을 때 — 가끔 장을 받아 움직임 내력을 잇는다
                // 모델이 생각하는 몇 초 동안 내력이 끊기면 줄곧 움직이는 곳을 손짓마다 처음부터 다시 배워야 한다(재어 보니 그랬다)
                let req = match rx.recv_timeout(Duration::from_millis(250)) {
                    Ok(r) => r,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        match dxgi.as_mut() {
                            Some(d) => match d.pump(0) {
                                Ok(Some(rects)) => motion.feed(&rects, Instant::now()),
                                Ok(None) => {}
                                Err(e) => {
                                    dxgi = None;
                                    why_not = Some(e);
                                    last_try = Instant::now();
                                }
                            },
                            // ★ GPU 길은 화면이 보안 바탕화면(UAC)으로 넘어가면 끊긴다. 한 번 다시 세우다 말면
                            //   그 뒤로 영영 느린 길에 남는다 — 몇 초마다 다시 세워 본다
                            None if last_try.elapsed() > Duration::from_secs(3) => {
                                last_try = Instant::now();
                                match Dxgi::new() {
                                    Ok(d) => {
                                        dxgi = Some(d);
                                        why_not = None;
                                    }
                                    Err(e) => why_not = Some(e),
                                }
                            }
                            None => {}
                        }
                        continue;
                    }
                };
                //#endregion
                match req {
                    Req::Backend(reply) => {
                        let _ = reply.send((if dxgi.is_some() { "dxgi-desktop-duplication".into() } else { "gdi".into() }, why_not.clone()));
                    }
                    Req::Grab(r, reply) => {
                        let mut out = None;
                        if let Some(d) = dxgi.as_mut() {
                            // 밀린 장을 다 받아 쥔 뒤 거기서 베낀다
                            let mut failed = None;
                            loop {
                                match d.pump(0) {
                                    // 찍느라 받은 장의 바뀐 곳도 내력에 남긴다 — 찍기가 손짓의 결과를 삼키지 않게
                                    Ok(Some(rects)) => {
                                        motion.feed(&rects, Instant::now());
                                        continue;
                                    }
                                    Ok(None) => break,
                                    Err(e) => {
                                        failed = Some(e);
                                        break;
                                    }
                                }
                            }
                            match failed {
                                None if d.have_frame && r.x >= 0 && r.y >= 0 && r.x + r.w <= d.w && r.y + r.h <= d.h => out = Some(Ok(d.copy(r))),
                                None => {}
                                Some(e) => revive(&mut dxgi, &mut why_not, e),
                            }
                        }
                        let _ = reply.send(out.unwrap_or_else(|| gdi_grab(r)));
                    }
                    Req::Settle { quiet_ms, max_ms, since, reply } => {
                        let started = Instant::now();
                        let mut frames = 0u32;
                        let mut settled = false;
                        let mut measured = true;
                        let covers_gesture = dxgi.is_some();
                        // 멎음 = **참으로 바뀐** 마지막 때로부터 quiet_ms 가 지났다(줄곧 움직이는 칸은 세지 않는다)
                        let quiet_left = |motion: &Motion| {
                            let last = motion.split(since).2.unwrap_or(since);
                            quiet_ms.saturating_sub(last.elapsed().as_millis() as u64)
                        };
                        if let Some(d) = dxgi.as_mut() {
                            let mut failed = None;
                            // ★ 먼저 밀린 장을 다 받는다. 손짓 자체가 조용한 시간보다 오래 걸렸으면(글쇠 조합은 150ms 를 넘는다)
                            //   한 번도 보지 않고 "멎었고 바뀐 것 없다" 고 답하게 된다 — UAC 창을 띄운 손짓에 그렇게 답했었다(실측)
                            loop {
                                match d.pump(0) {
                                    Ok(Some(rects)) => {
                                        frames += 1;
                                        motion.feed(&rects, Instant::now());
                                    }
                                    Ok(None) => break,
                                    Err(e) => {
                                        failed = Some(e);
                                        break;
                                    }
                                }
                            }
                            while failed.is_none() {
                                let left = max_ms.saturating_sub(started.elapsed().as_millis() as u64);
                                let need = quiet_left(&motion);
                                if need == 0 {
                                    settled = true;
                                    break;
                                }
                                if left == 0 {
                                    break;
                                }
                                // 새 장이 오거나, 조용한 시간이 다 차거나
                                match d.pump(need.min(left).max(1) as u32) {
                                    Ok(Some(rects)) => {
                                        frames += 1;
                                        motion.feed(&rects, Instant::now());
                                    }
                                    Ok(None) => {}
                                    Err(e) => {
                                        failed = Some(e);
                                        break;
                                    }
                                }
                            }
                            if let Some(e) = failed {
                                measured = false;
                                revive(&mut dxgi, &mut why_not, e);
                            }
                        } else {
                            // GDI: 전체 화면을 거듭 찍어 칸마다 견준다
                            let screen = virtual_screen();
                            let mut prev = gdi_grab(screen).ok();
                            measured = prev.is_some();
                            while measured {
                                // 이 길은 지켜보기 시작한 뒤만 안다 — 적어도 조용한 시간만큼은 실제로 보고 나서 멎었다고 한다
                                if quiet_left(&motion) == 0 && started.elapsed().as_millis() as u64 >= quiet_ms {
                                    settled = true;
                                    break;
                                }
                                if started.elapsed().as_millis() as u64 >= max_ms {
                                    break;
                                }
                                std::thread::sleep(Duration::from_millis(30));
                                let Ok(next) = gdi_grab(screen) else {
                                    measured = false;
                                    break;
                                };
                                frames += 1;
                                motion.feed(&crate::vision::diff_tiles(prev.as_ref().unwrap(), &next), Instant::now());
                                prev = Some(next);
                            }
                        }
                        let (changed, ambient, _) = motion.split(since);
                        let _ = reply.send(Settled { settled, changed, ambient, frames, waited_ms: started.elapsed().as_millis() as u64, measured, covers_gesture });
                    }
                }
            }
        });
        Eye(tx)
    })
}

impl Eye {
    pub fn grab(&self, r: Rect) -> Result<Frame, OpError> {
        let (tx, rx) = channel();
        self.0.send(Req::Grab(r, tx)).map_err(|_| err("capture_failed", "the capture thread is gone"))?;
        rx.recv().map_err(|_| err("capture_failed", "the capture thread is gone"))?
    }
    pub fn settle(&self, quiet_ms: u64, max_ms: u64, since: Instant) -> Settled {
        let (tx, rx) = channel();
        let none = Settled { settled: false, changed: Vec::new(), ambient: Vec::new(), frames: 0, waited_ms: 0, measured: false, covers_gesture: false };
        if self.0.send(Req::Settle { quiet_ms, max_ms, since, reply: tx }).is_err() {
            return none;
        }
        rx.recv().unwrap_or(none)
    }
    /// (지금 선 길, DXGI 가 서지 않았으면 그 까닭)
    pub fn backend(&self) -> (String, Option<String>) {
        let (tx, rx) = channel();
        if self.0.send(Req::Backend(tx)).is_err() {
            return ("none".into(), None);
        }
        rx.recv().unwrap_or(("none".into(), None))
    }
}
//#endregion

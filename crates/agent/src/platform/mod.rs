//! OS 별 손. 게스트 에이전트의 나머지(통로·인증·규약)는 이 trait 너머를 모른다.
//!
//! ★ 새 게스트 OS 를 더하는 법: 이 trait 을 구현한 모듈 하나를 더하고 아래 `desktop()` 에 한 줄.
//!   규약(`xware-proto`)과 맥 쪽은 **손대지 않는다.** 리눅스라면 X11 은 XTest·XGetImage·AT-SPI,
//!   Wayland 는 uinput·포털·AT-SPI 가 될 것이다(⚠️ 지은 적 없는 짐작이다 — 재어서 정한다).

use serde_json::Value;
use xware_proto::{ClickArgs, DragArgs, KeyArgs, LaunchArgs, MoveArgs, OpError, Rect, ScrollArgs, TypeArgs, WindowSetArgs};

use crate::vision::{Frame, Settled};

pub type OpResult = Result<Value, OpError>;

/// 창 하나
#[derive(Clone)]
pub struct Win {
    pub id: i64,
    pub title: String,
    /// 못 읽었으면 None (권한이 더 높은 프로세스) — "없다" 가 아니다
    pub process: Option<String>,
    pub rect: Rect,
}

/// 접근성 나무의 요소 하나. 좌표는 화면 물리 픽셀
pub struct Element {
    pub role: &'static str,
    pub name: String,
    pub rect: Rect,
    pub disabled: bool,
    pub focused: bool,
    pub password: bool,
    pub offscreen: bool,
    pub id: String,
}

pub struct Elements {
    pub window: Win,
    /// 나무의 마디 수(거르기 전)
    pub nodes: u32,
    pub items: Vec<Element>,
}

/// 화면에서 읽어 낸 글 한 줄. 좌표는 화면 물리 픽셀
pub struct TextLine {
    pub text: String,
    pub rect: Rect,
    pub words: Vec<(String, Rect)>,
}

pub struct OcrOut {
    pub lines: Vec<TextLine>,
    /// 읽는 데 쓴 언어 (예: en-US)
    pub language: String,
}

/// 영상 파일 하나를 쓰는 손. 장을 받아 부호화한다
pub trait Recorder {
    /// 영상의 크기 — 넣는 장은 정확히 이 크기의 BGRA 여야 한다
    fn size(&self) -> (i32, i32);
    fn frame(&mut self, bgra: &[u8], at_100ns: i64) -> Result<(), OpError>;
    fn finish(self: Box<Self>) -> OpResult;
}

pub trait Desktop {
    /// 게스트 에이전트와 화면의 사정: OS·화면 크기·배율·권한. 좌표 공간을 **재어서** 싣는다
    fn info(&self) -> OpResult;
    fn windows(&self) -> OpResult;
    //#region 눈 — 날것만 낸다. 줄이기·견주기·번호 붙이기는 OS 와 무관한 `ops` 가 한다
    fn screen_rect(&self) -> Rect;
    fn grab(&self, r: Rect) -> Result<Frame, OpError>;
    /// 화면이 `quiet_ms` 동안 가만히 있을 때까지(길어도 `max_ms`) 지켜보고, **`since` 뒤로** 바뀐 곳을 낸다.
    /// `since` 는 손짓을 보낸 때다 — 그 사이 다른 기다림이 장을 먼저 받아 갔어도 바뀐 곳을 잃지 않는다
    fn settle(&self, quiet_ms: u64, max_ms: u64, since: std::time::Instant) -> Settled;
    /// 그 점에 있는 요소와 그 조상들의 (역할, 이름) — 안쪽에서 바깥으로. 번호가 아직 그 요소를 가리키는지 볼 때 쓴다
    fn element_chain_at(&self, x: i32, y: i32) -> Vec<(&'static str, String)>;
    /// (지금 선 캡처 길, 더 빠른 길이 서지 않았으면 그 까닭)
    fn capture_backend(&self) -> (String, Option<String>);
    /// 창 하나. None 이면 맨 앞 창
    fn window(&self, id: Option<i64>) -> Option<Win>;
    /// 보이는 맨 위 창들, 앞에서 뒤로
    fn window_list(&self) -> Vec<Win>;
    /// 접근성 나무. 빠른 전단계일 뿐 손짓의 전제 조건이 아니다
    fn elements(&self, window: Option<i64>) -> Result<Elements, OpError>;
    /// 캡처의 단계별 시간을 잰다
    fn bench(&self) -> OpResult;
    //#endregion
    /// 지금 글쇠가 가는 자리
    fn focus(&self) -> OpResult;
    fn pointer_move(&self, args: MoveArgs) -> OpResult;
    fn click(&self, args: ClickArgs) -> OpResult;
    fn scroll(&self, args: ScrollArgs) -> OpResult;
    fn drag(&self, args: DragArgs) -> OpResult;
    fn type_text(&self, args: TypeArgs) -> OpResult;
    fn key(&self, args: KeyArgs) -> OpResult;
    /// 창을 옮기고·키우고·내리고·앞으로 가져오고·닫는다. 한 뒤의 모양을 **재어서** 낸다
    fn window_set(&self, args: WindowSetArgs) -> OpResult;
    //#region 접근성이 못 닿는 곳과 손 밖의 일
    /// 장의 글자를 읽는다(OCR). 줄과 낱말의 자리를 화면 좌표로 낸다
    fn read_text(&self, frame: &Frame, language: Option<&str>) -> Result<OcrOut, OpError>;
    /// 글자 읽기가 아는 언어들
    fn ocr_languages(&self) -> Vec<String>;
    /// 클립보드의 글. 글이 아닌 것이 들어 있으면 None
    fn clipboard_get(&self) -> Result<Option<String>, OpError>;
    fn clipboard_set(&self, text: &str) -> Result<(), OpError>;
    /// 프로그램·문서·주소를 연다
    fn launch(&self, args: LaunchArgs) -> OpResult;
    /// 영상 파일을 쓰기 시작한다
    fn recorder(&self, path: &str, w: i32, h: i32, fps: u32) -> Result<Box<dyn Recorder + Send>, OpError>;
    //#endregion
}

#[cfg(windows)]
mod win_capture;
#[cfg(windows)]
mod win_extra;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub fn desktop() -> Result<std::sync::Arc<dyn Desktop>, OpError> {
    Ok(std::sync::Arc::new(windows::WindowsDesktop::new()?))
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod linux_mutter;

/// 리눅스: Wayland 세션이면 GNOME 의 원격 제어 인터페이스로, 아니면 X11 로
#[cfg(target_os = "linux")]
pub fn desktop() -> Result<std::sync::Arc<dyn Desktop>, OpError> {
    let wayland = std::env::var("XDG_SESSION_TYPE").map(|s| s == "wayland").unwrap_or(false) || std::env::var_os("WAYLAND_DISPLAY").is_some();
    if wayland {
        // ★ 하나를 만들어 계속 쓴다. 이 손은 GNOME 의 원격 제어 세션·화면 스트림·그것을 받는 자식 프로세스를 쥐고 있다.
        //   실측(2026-11-28): 요청마다 새로 만들었더니(수천 번) 화면 스트림이 서지 않게 되어 요청 하나에 3초씩 걸렸다
        static ONE: std::sync::Mutex<Option<std::sync::Arc<linux_mutter::MutterDesktop>>> = std::sync::Mutex::new(None);
        let mut guard = ONE.lock().unwrap_or_else(|p| p.into_inner());
        if guard.is_none() {
            *guard = Some(std::sync::Arc::new(linux_mutter::MutterDesktop::new()?));
        }
        return Ok(guard.clone().unwrap());
    }
    Ok(std::sync::Arc::new(linux::LinuxDesktop::new()?))
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn desktop() -> Result<std::sync::Arc<dyn Desktop>, OpError> {
    Err(OpError::new("unsupported_os", format!("xware-agent has no desktop backend for {} yet", std::env::consts::OS)))
}

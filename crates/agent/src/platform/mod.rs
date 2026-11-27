//! OS 별 손. 요원의 나머지(통로·인증·규약)는 이 trait 너머를 모른다.
//!
//! ★ 새 게스트 OS 를 더하는 법: 이 trait 을 구현한 모듈 하나를 더하고 아래 `desktop()` 에 한 줄.
//!   규약(`xware-proto`)과 맥 쪽은 **손대지 않는다.** 리눅스라면 X11 은 XTest·XGetImage·AT-SPI,
//!   Wayland 는 uinput·포털·AT-SPI 가 될 것이다(⚠️ 지은 적 없는 짐작이다 — 재어서 정한다).

use serde_json::Value;
use xware_proto::{ClickArgs, DragArgs, KeyArgs, MoveArgs, OpError, Rect, ScrollArgs, TypeArgs, WindowSetArgs};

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

pub trait Desktop {
    /// 요원과 화면의 사정: OS·화면 크기·배율·권한. 좌표 공간을 **재어서** 싣는다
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
}

#[cfg(windows)]
mod win_capture;
#[cfg(windows)]
mod windows;

#[cfg(windows)]
pub fn desktop() -> Result<Box<dyn Desktop>, OpError> {
    Ok(Box::new(windows::WindowsDesktop::new()?))
}

#[cfg(not(windows))]
pub fn desktop() -> Result<Box<dyn Desktop>, OpError> {
    Err(OpError::new("unsupported_os", format!("xware-agent has no desktop backend for {} yet", std::env::consts::OS)))
}

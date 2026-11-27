//! OS 별 손. 요원의 나머지(통로·인증·규약)는 이 trait 너머를 모른다.
//!
//! ★ 새 게스트 OS 를 더하는 법: 이 trait 을 구현한 모듈 하나를 더하고 아래 `desktop()` 에 한 줄.
//!   규약(`xware-proto`)과 맥 쪽은 **손대지 않는다.** 리눅스라면 X11 은 XTest·XGetImage·AT-SPI,
//!   Wayland 는 uinput·포털·AT-SPI 가 될 것이다(⚠️ 지은 적 없는 짐작이다 — 재어서 정한다).

use serde_json::Value;
use xware_proto::{ClickArgs, DragArgs, KeyArgs, MoveArgs, ObserveArgs, OpError, ScreenshotArgs, ScrollArgs, TypeArgs};

pub type OpResult = Result<Value, OpError>;

pub trait Desktop {
    /// 요원과 화면의 사정: OS·화면 크기·배율·권한. 좌표 공간을 **재어서** 싣는다
    fn info(&self) -> OpResult;
    fn windows(&self) -> OpResult;
    fn screenshot(&self, args: ScreenshotArgs) -> OpResult;
    /// 접근성 나무. 빠른 전단계일 뿐 손짓의 전제 조건이 아니다
    fn observe(&self, args: ObserveArgs) -> OpResult;
    /// 지금 글쇠가 가는 자리
    fn focus(&self) -> OpResult;
    fn pointer_move(&self, args: MoveArgs) -> OpResult;
    fn click(&self, args: ClickArgs) -> OpResult;
    fn scroll(&self, args: ScrollArgs) -> OpResult;
    fn drag(&self, args: DragArgs) -> OpResult;
    fn type_text(&self, args: TypeArgs) -> OpResult;
    fn key(&self, args: KeyArgs) -> OpResult;
}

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

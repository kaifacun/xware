//! 맥 쪽 공용. MCP 서버와 상태 앱이 **같은 이 코드**로 재고 부른다(둘이 다른 답을 내지 않게).
pub mod agent;
pub mod creds;
pub mod fusion;
pub mod fuzzy;
pub mod tidy;
pub mod hub;
pub mod mks;
pub mod ocr;
pub mod pixels;
pub mod store;
pub mod update;

/// 실패의 이름과 글. 이름이 부른 쪽의 다음 행동을 고른다
#[derive(Debug, Clone)]
pub struct Fail {
    pub code: String,
    pub message: String,
}
impl Fail {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into() }
    }
}
pub type Res<T> = Result<T, Fail>;

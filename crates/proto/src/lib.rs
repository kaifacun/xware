//! 맥 쪽과 게스트 에이전트 사이의 규약.
//!
//! ★ 이 크레이트에는 **윈도우도 리눅스도 없다.** 게스트가 무엇이든 같은 말로 묻고 답한다 —
//!   게스트 에이전트의 OS 별 손(`xware-agent` 의 `platform`)만 갈아 끼우면 우분투도 같은 도구로 몬다.
//!
//! 통로: **게스트 에이전트가 맥의 허브로 전화를 건다**(TCP, NDJSON — 한 줄에 JSON 하나).
//!   재어서 정했다(2026-11-27): 맥→게스트는 윈도우 방화벽의 승인 창과 맥의 「로컬 네트워크」 권한
//!   둘에 막혔고, 게스트→맥은 아무 승인 없이 통했다.
//!
//! 인증은 **서로** 한다(`auth`): 게스트 에이전트는 제가 건 상대가 토큰을 쥔 허브임을 확인하기 전에는
//!   어떤 일도 받지 않고, 토큰 자체는 줄 위에 실리지 않는다(HMAC 도전-응답).
//!
//! ★ 좌표 공간은 **하나**다: 게스트 화면의 **물리 픽셀**, 원점은 가상 화면의 왼쪽 위가 아니라
//!   **주 모니터의 왼쪽 위**(OS 가 쓰는 그대로 — 왼쪽 모니터는 음수가 된다).
//!   줄인 그림을 줄 때는 `screenPxPerImagePx` 를 함께 싣는다.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: u32 = 1;
/// 허브가 게스트 에이전트의 전화를 받는 포트 (맥 쪽)
pub const HUB_PORT: u16 = 47810;
/// 한 줄의 최대 길이 (요청). 응답은 그림을 실으므로 제한하지 않는다
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
pub const HELLO_TIMEOUT_MS: u64 = 5000;

//#region 봉투
#[derive(Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    /// 이 일을 시킨 세션의 이름. 연결 하나가 모든 세션을 나르므로 일마다 싣는다
    #[serde(default)]
    pub session: String,
    pub op: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<OpError>,
}

/// 실패의 이름이 부른 쪽의 다음 행동을 고른다 — 까닭이 다르면 이름도 다르게 둔다
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpError {
    pub code: String,
    pub message: String,
}

impl OpError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_string(), message: message.into() }
    }
}

//#endregion

//#region 서로 인증 — 토큰을 보내지 않고 쥐고 있음을 증명한다
pub mod auth {
    use hmac::{Hmac, Mac};
    use sha2::Sha256;

    pub fn nonce() -> String {
        let mut b = [0u8; 24];
        getrandom::getrandom(&mut b).expect("os random");
        hex(&b)
    }

    pub fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// `role` 을 섞어 한쪽의 증명을 다른 쪽 것으로 되돌려 쓰지 못하게 한다
    pub fn proof(token: &str, role: &str, nonce: &str) -> String {
        let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).expect("hmac key");
        mac.update(role.as_bytes());
        mac.update(b"|");
        mac.update(nonce.as_bytes());
        hex(&mac.finalize().into_bytes())
    }

    pub fn verify(token: &str, role: &str, nonce: &str, given: &str) -> bool {
        let want = proof(token, role, nonce);
        want.len() == given.len() && want.bytes().zip(given.bytes()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn proof_is_bound_to_role_nonce_and_token() {
            let p = proof("t0ken", "hub", "abc");
            assert!(verify("t0ken", "hub", "abc", &p));
            assert!(!verify("t0ken", "agent", "abc", &p));
            assert!(!verify("t0ken", "hub", "abd", &p));
            assert!(!verify("other", "hub", "abc", &p));
            assert_ne!(nonce(), nonce());
        }
    }
}
//#endregion

//#region 손짓의 인자 — 전부 좌표만으로 된다 (관찰 결과를 전제로 삼지 않는다)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenshotArgs {
    pub region: Option<Rect>,
    /// 창 하나만 찍는다: `"foreground"` 또는 `windows` 가 준 손잡이
    pub window: Option<Value>,
    pub max_width: Option<u32>,
    pub quality: Option<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClickArgs {
    pub x: i32,
    pub y: i32,
    #[serde(default)]
    pub button: Button,
    /// 1 = 한 번, 2 = 더블클릭, 3 = 세 번
    pub count: Option<u8>,
    /// 누르는 동안 쥐고 있을 조합 키 (`ctrl`·`shift`·`alt`·`win`)
    #[serde(default)]
    pub modifiers: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveArgs {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScrollArgs {
    pub x: i32,
    pub y: i32,
    /// 휠 눈금. 양수 = 내용이 아래로(아래쪽을 본다), 음수 = 위로
    #[serde(default)]
    pub dy: i32,
    /// 가로 휠 눈금. 양수 = 오른쪽
    #[serde(default)]
    pub dx: i32,
}

/// 끌기는 **한 요청이 누름·움직임·뗌을 통째로 가진다.** 누름과 뗌을 따로 내지 않는다 —
/// 사이가 끊기면 단추가 눌린 채 남고, 그것은 바탕화면 전체의 다음 입력을 망친다.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DragArgs {
    pub x: i32,
    pub y: i32,
    pub to_x: i32,
    pub to_y: i32,
    #[serde(default)]
    pub button: Button,
    pub steps: Option<u32>,
    /// 누른 뒤 첫 걸음 전에 멈추는 시간 (길게 누르기 문턱)
    pub press_ms: Option<u64>,
    /// 떼기 전에 멈추는 시간
    pub hold_ms: Option<u64>,
    #[serde(default)]
    pub modifiers: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TypeArgs {
    pub text: String,
    /// 글쇠 사건 사이의 쉼(ms). 너무 빠르면 앱이 글자를 **흘린다** — 실측으로 기본값을 잡았다
    pub delay_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyArgs {
    pub key: String,
    #[serde(default)]
    pub modifiers: Vec<String>,
    pub count: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObserveArgs {
    /// 볼 창. 비우면 맨 앞 창
    pub window: Option<i64>,
    pub max_elements: Option<usize>,
    /// 띄어 쓴 낱말이 **전부** 역할·이름에 들어 있는 것만
    pub query: Option<String>,
    /// 화면 밖 요소도 싣는다
    #[serde(default)]
    pub offscreen: bool,
}
//#endregion

/// 창 하나를 옮기고, 크기를 바꾸고, 내리고, 키우고, 앞으로 가져오고, 닫는다
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowSetArgs {
    pub window: i64,
    /// `front` · `move` · `minimize` · `maximize` · `restore` · `close`
    pub action: String,
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub w: Option<i32>,
    pub h: Option<i32>,
}

/// 번호 붙은 과녁 목록 — "어디에 무엇이 있고 누르려면 좌표가 무엇인가"
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SceneArgs {
    pub window: Option<i64>,
    pub query: Option<String>,
    pub max_targets: Option<usize>,
    /// 창 그림 위에 번호를 그려 함께 준다
    #[serde(default)]
    pub marks: bool,
    /// 화면의 글자를 읽어(OCR) 글줄도 과녁으로 싣는다 — 접근성으로 드러난 것이 없는 창을 위한 길
    #[serde(default)]
    pub ocr: bool,
}

/// 화면의 글자를 읽는다(OCR). 접근성 나무가 비어 있는 창(게임·직접 그리는 앱·원격 화면)에서 쓴다
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadTextArgs {
    pub region: Option<Rect>,
    /// `"foreground"` 이거나 창 손잡이. region 과 함께 주지 않는다. 둘 다 없으면 화면 전체
    pub window: Option<serde_json::Value>,
    /// 이 글이 든 줄만 (대소문자 무시)
    pub query: Option<String>,
    /// 읽을 언어(예: "ko", "en-US"). 비우면 사용자 언어. 한 번에 한 언어만 읽는다
    pub language: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardSetArgs {
    pub text: String,
}

/// 프로그램·문서·주소를 연다 (탐색기에서 두 번 누른 것과 같다)
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchArgs {
    /// 실행 파일·문서·폴더의 경로, PATH 에 있는 이름, 또는 URL
    pub path: String,
    /// 프로그램에 넘길 인자 한 줄
    pub args: Option<String>,
    pub cwd: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileWriteArgs {
    pub path: String,
    /// base64
    pub data: String,
    /// 이어 붙인다(큰 파일을 조각으로 보낼 때 둘째 조각부터)
    #[serde(default)]
    pub append: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileReadArgs {
    pub path: String,
    #[serde(default)]
    pub offset: u64,
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileListArgs {
    pub path: String,
}

/// 화면을 영상 파일로 녹화한다(게스트 안에 쓴다)
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordArgs {
    /// 게스트 안의 파일 경로(.mp4). 비우면 게스트 에이전트 폴더 아래에 이름을 지어 쓴다
    pub path: Option<String>,
    pub region: Option<Rect>,
    pub fps: Option<u32>,
    pub max_seconds: Option<u64>,
    pub max_width: Option<i32>,
}

/// 게스트 에이전트 안에서 기다린다. 준 조건이 **전부** 참이 될 때까지
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WaitArgs {
    /// 제목에 이 글이 든 창이 있다
    pub window: Option<String>,
    /// 이 이름의 프로세스가 창을 갖고 있다
    pub process: Option<String>,
    /// 앞 창(또는 위에서 찾은 창)에 이 글이 든 요소가 있다
    pub text: Option<String>,
    /// 위 조건을 뒤집는다: 사라질 때까지
    #[serde(default)]
    pub gone: bool,
    /// 화면이 멎을 때까지
    #[serde(default)]
    pub stable: bool,
    /// 손짓의 `until` 로 쓸 때: 손짓 **전에는 없던** 창이어야 한다(이미 떠 있던 같은 프로그램의 창에 속지 않게)
    #[serde(default)]
    pub fresh: bool,
    pub timeout_ms: Option<u64>,
}

/// 게스트 에이전트가 아는 일의 이름. 맥 쪽이 이 목록으로 도구를 세운다
pub const OPS: &[&str] = &["info", "windows", "screenshot", "observe", "focus", "move", "click", "scroll", "drag", "type", "key", "scene", "wait_for", "window_set", "bench", "read_text", "clipboard_get", "clipboard_set", "launch", "file_write", "file_read", "file_list", "record_start", "record_stop", "record_status", "sessions", "release", "session_gone", "shutdown"];

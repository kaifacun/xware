//! 윈도우용 게스트 에이전트 실행 파일에 아이콘을 넣는다(탐색기·작업 관리자에서 X Ware 로 보이게).
fn main() {
    println!("cargo:rerun-if-changed=agent.rc");
    println!("cargo:rerun-if-changed=../../assets/icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // 실패해도 빌드는 간다 — 아이콘이 없을 뿐이다(windres 가 없는 컴퓨터)
        let _ = embed_resource::compile("agent.rc", embed_resource::NONE);
    }
}

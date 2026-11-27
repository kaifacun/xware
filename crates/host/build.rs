//! 빌드한 때를 실행 파일에 넣는다. 허브가 「누가 더 새 빌드인가」를 견줄 때 쓴다.
fn main() {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    println!("cargo:rustc-env=XWARE_BUILD_EPOCH={secs}");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=../proto/src");
    println!("cargo:rerun-if-env-changed=XWARE_UPDATE_FEED_BASE");
}

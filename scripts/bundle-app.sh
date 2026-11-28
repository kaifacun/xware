#!/bin/sh
# X Ware.app 을 만든다: 상태 앱 + MCP 서버 + Windows 게스트 에이전트(ARM64·x64)를 한 꾸러미로 묶고 서명한다.
#
#   scripts/bundle-app.sh                    전부 빌드하고 묶는다
#   scripts/bundle-app.sh --skip-arm64-build ARM64 에이전트는 이미 빌드된 것을 쓴다
#   scripts/bundle-app.sh --allow-stale      에이전트 exe 가 소스보다 오래돼도 묶는다(시험용)
#
# 결과: target/release/bundle/X Ware.app, release/XWare-<판본>-arm64.zip, release/XWare-<판본>-arm64.dmg
# 서명: .env.release 의 XWARE_SIGN_IDENTITY (없으면 임시 서명 '-')
# 업데이트 주소: .env.release 의 XWARE_UPDATE_FEED_BASE (없으면 이 빌드는 업데이트를 확인하지 않는다)
set -e
cd "$(dirname "$0")/.."
SKIP_ARM64=0; ALLOW_STALE=0
for a in "$@"; do case "$a" in --skip-arm64-build) SKIP_ARM64=1;; --allow-stale) ALLOW_STALE=1;; *) echo "unknown option $a"; exit 2;; esac; done

#region 설정 — 비밀은 여기서 읽지 않는다(서명 신원 이름과 공개 주소뿐)
if [ -f .env.release ]; then
  XWARE_SIGN_IDENTITY=$(grep -E '^XWARE_SIGN_IDENTITY=' .env.release | head -1 | cut -d= -f2-)
  [ -z "$XWARE_UPDATE_FEED_BASE" ] && XWARE_UPDATE_FEED_BASE=$(grep -E '^XWARE_UPDATE_FEED_BASE=' .env.release | head -1 | cut -d= -f2-)
fi
IDENTITY="${XWARE_SIGN_IDENTITY:--}"
export XWARE_UPDATE_FEED_BASE
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
#endregion

#region 빌드
cargo build --release -p xware-mcp -p xware-app
cargo build --release --target x86_64-pc-windows-gnu -p xware-agent
ARM64_EXE=target/aarch64-pc-windows-gnullvm/release/xware-agent.exe
if [ "$SKIP_ARM64" = 0 ]; then
  MINGW=$(ls -d "$HOME"/.cache/xware-toolchain/llvm-mingw-*/bin 2>/dev/null | tail -1)
  PATH="${MINGW:+$MINGW:}$PATH" CARGO_TARGET_AARCH64_PC_WINDOWS_GNULLVM_LINKER=aarch64-w64-mingw32-clang \
    cargo build --release --target aarch64-pc-windows-gnullvm -p xware-agent
fi
# 리눅스 게스트(ARM64) 에이전트 — cargo-zigbuild 로 정적 실행 파일을 만든다
LINUX_EXE=target/aarch64-unknown-linux-musl/release/xware-agent
cargo zigbuild --release --target aarch64-unknown-linux-musl -p xware-agent
# 낡은 에이전트를 묶지 않는다: exe 가 에이전트 소스보다 오래됐으면 멈춘다
for exe in "$ARM64_EXE" target/x86_64-pc-windows-gnu/release/xware-agent.exe "$LINUX_EXE"; do
  [ -f "$exe" ] || { echo "missing $exe — build it first (see README)"; exit 1; }
  if [ -n "$(find crates/agent/src crates/proto/src -newer "$exe" -name '*.rs' | head -1)" ]; then
    if [ "$ALLOW_STALE" = 1 ]; then echo "WARNING: $exe is older than the agent source (bundled anyway: --allow-stale)";
    else echo "$exe is older than the agent source. Rebuild it, or pass --allow-stale for a test bundle."; exit 1; fi
  fi
done
#endregion

#region 묶기 — 실행 파일은 Contents/MacOS, Windows 용 exe 는 Contents/Resources (서명이 깨지지 않는 자리)
APP="target/release/bundle/X Ware.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/agents"
cp target/release/xware-app target/release/xware-mcp "$APP/Contents/MacOS/"
cp "$ARM64_EXE" "$APP/Contents/Resources/agents/xware-agent-arm64.exe"
cp target/x86_64-pc-windows-gnu/release/xware-agent.exe "$APP/Contents/Resources/agents/xware-agent-x64.exe"
cp "$LINUX_EXE" "$APP/Contents/Resources/agents/xware-agent-linux-arm64"
cp assets/icons/icon.icns "$APP/Contents/Resources/icon.icns"
cat > "$APP/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>X Ware</string>
  <key>CFBundleDisplayName</key><string>X Ware</string>
  <key>CFBundleIdentifier</key><string>dev.xware.app</string>
  <key>CFBundleExecutable</key><string>xware-app</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>X Ware receives the connection from the agent inside your virtual machine.</string>
</dict></plist>
P
#endregion

#region 서명 — 안쪽부터. 실패를 삼키지 않는다(서명 없는 앱은 업데이트 관문에서 전부 거절된다)
if [ "$IDENTITY" = "-" ]; then OPTS="--force --sign -"; else OPTS="--force --options runtime --timestamp --sign"; fi
if [ "$IDENTITY" = "-" ]; then
  codesign $OPTS "$APP/Contents/MacOS/xware-mcp"
  codesign $OPTS "$APP/Contents/MacOS/xware-app"
  codesign $OPTS "$APP"
else
  codesign $OPTS "$IDENTITY" "$APP/Contents/MacOS/xware-mcp"
  codesign $OPTS "$IDENTITY" "$APP/Contents/MacOS/xware-app"
  codesign $OPTS "$IDENTITY" "$APP"
fi
codesign --verify --deep --strict "$APP"
#endregion

#region 옮길 꾸러미: zip(업데이트용) 과 dmg(처음 설치용)
mkdir -p release
ZIP="release/XWare-$VERSION-arm64.zip"; DMG="release/XWare-$VERSION-arm64.dmg"
rm -f "$ZIP" "$DMG"
ditto -c -k --keepParent "$APP" "$ZIP"
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "X Ware" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
rm -rf "$STAGE"
[ "$IDENTITY" = "-" ] || codesign --force --sign "$IDENTITY" "$DMG"
#endregion

echo "version: $VERSION"
echo "signed with: $( [ "$IDENTITY" = "-" ] && echo 'ad-hoc (no identity configured)' || echo 'the identity in .env.release' )"
echo "updates: $( [ -n "$XWARE_UPDATE_FEED_BASE" ] && echo "$XWARE_UPDATE_FEED_BASE" || echo 'not configured (this build will not check for updates)' )"
echo "built: $(pwd)/$APP"
echo "zip: $(pwd)/$ZIP"
echo "dmg: $(pwd)/$DMG"

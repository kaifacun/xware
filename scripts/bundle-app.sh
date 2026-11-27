#!/bin/sh
# X Ware.app 을 묶는다: 상태 앱 + MCP 서버 + 윈도우용 게스트 에이전트를 한 꾸러미에.
# 쓰는 법: scripts/bundle-app.sh   (결과: target/release/bundle/X Ware.app)
set -e
cd "$(dirname "$0")/.."
cargo build --release -p xware-mcp -p xware-app
cargo build --release --target x86_64-pc-windows-gnu -p xware-agent
APP="target/release/bundle/X Ware.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/xware-app target/release/xware-mcp "$APP/Contents/MacOS/"
cp target/x86_64-pc-windows-gnu/release/xware-agent.exe "$APP/Contents/MacOS/"
cp assets/icons/icon.icns "$APP/Contents/Resources/icon.icns"
cat > "$APP/Contents/Info.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>X Ware</string>
  <key>CFBundleDisplayName</key><string>X Ware</string>
  <key>CFBundleIdentifier</key><string>dev.xware.app</string>
  <key>CFBundleExecutable</key><string>xware-app</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>0.1.0</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
echo "built: $(pwd)/$APP"
echo "MCP server inside it: $(pwd)/$APP/Contents/MacOS/xware-mcp"

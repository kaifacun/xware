#!/bin/sh
# 새 판본을 빌드·서명하고 공개 저장소에 올린다(OTA). Side X 와 같은 구조다:
#   (공개 주소 = <SUPABASE_URL>/storage/v1/object/public/<버킷>/<폴더>, 폴더 기본값 xware — Side X 와 같은 버킷의 다른 폴더)
#   <공개 주소>/feed/darwin-arm64.json      서명된 피드 (앱이 읽는다)
#   <공개 주소>/<판본>/XWare-<판본>-arm64.zip   업데이트 꾸러미
#   <공개 주소>/<판본>/XWare-<판본>-arm64.dmg   처음 설치용
#
#   scripts/release.sh [patch|minor] [--dry-run] [--notes "알림 글"] [--allow-dirty] [bundle-app.sh 옵션…]
#     patch|minor   Cargo.toml 의 판본을 한 자리 올린 뒤 배포한다(없으면 지금 판본 그대로)
#     --dry-run     빌드·서명·검사·피드 서명까지만 하고 올리지 않는다
#
# 비밀 다루는 법: 비밀(.env.release 의 SUPABASE_SERVICE_KEY, 개인키 파일)은 명령줄 인자로 넘기지 않고 화면에 찍지 않는다.
set -e
cd "$(dirname "$0")/.."
BUMP=""; DRY=0; NOTES=""; DIRTY=0; PASS=""
while [ $# -gt 0 ]; do case "$1" in
  patch|minor) BUMP=$1;; --dry-run) DRY=1;; --allow-dirty) DIRTY=1;; --notes) shift; NOTES=$1;;
  --skip-arm64-build|--allow-stale) PASS="$PASS $1";; *) echo "unknown option $1"; exit 2;; esac; shift; done
val() { grep -E "^$1=" .env.release | head -1 | cut -d= -f2-; }

#region 관문 — 올리기 전에 막는다
[ -f .env.release ] || { echo ".env.release 가 없습니다. 이 컴퓨터는 배포 컴퓨터가 아닙니다 (.env.release.example 참고)."; exit 1; }
KEY_FILE=$(val XWARE_RELEASE_KEY_FILE); KEY_FILE=${KEY_FILE:-.release-key}
[ -f "$KEY_FILE" ] || { echo "업데이트 서명 개인키($KEY_FILE)가 없습니다. 새로 만들면 이미 설치된 앱들이 업데이트를 받지 못합니다 — 원래 키를 가져오십시오."; exit 1; }
if [ "$DIRTY" = 0 ] && [ -n "$(git status --porcelain)" ]; then echo "커밋하지 않은 변경이 있습니다. 커밋한 뒤 다시 실행하십시오 (--allow-dirty 로 넘길 수 있습니다)."; exit 1; fi
if [ -n "$(val XWARE_SIGN_IDENTITY)" ]; then
  security show-keychain-info "$HOME/Library/Keychains/login.keychain-db" >/dev/null 2>&1 || { echo "로그인 키체인에 접근할 수 없습니다. 먼저: security unlock-keychain ~/Library/Keychains/login.keychain-db"; exit 1; }
fi
SUPABASE_URL=$(val SUPABASE_URL); BUCKET=$(val SUPABASE_RELEASE_BUCKET)
# 버킷 안의 폴더. Side X 와 버킷을 함께 쓰므로 기본은 xware 다.
# ★ Side X 의 배포는 버킷 뿌리의 낱 파일과 「뿌리 폴더 바로 아래의 파일」을 묵은 것으로 보고 지운다(scripts/publish.mjs pruneOld).
#   우리 파일은 전부 <폴더>/feed/… 와 <폴더>/<판본>/… — 두 단계 아래라 그 정리에 걸리지 않는다. <폴더>/ 바로 아래에는 파일을 두지 않는다
PREFIX=$(val SUPABASE_RELEASE_PREFIX); PREFIX=${PREFIX:-xware}
FEED_BASE=$(val XWARE_UPDATE_FEED_BASE)
[ -z "$FEED_BASE" ] && [ -n "$SUPABASE_URL" ] && [ -n "$BUCKET" ] && FEED_BASE="$SUPABASE_URL/storage/v1/object/public/$BUCKET/$PREFIX"
[ -n "$FEED_BASE" ] || { echo ".env.release 에 XWARE_UPDATE_FEED_BASE (또는 SUPABASE_URL 과 SUPABASE_RELEASE_BUCKET) 가 필요합니다."; exit 1; }
if [ "$DRY" = 0 ]; then
  [ -n "$SUPABASE_URL" ] && [ -n "$BUCKET" ] && [ -n "$(val SUPABASE_SERVICE_KEY)" ] || { echo "올리려면 .env.release 에 SUPABASE_URL · SUPABASE_RELEASE_BUCKET · SUPABASE_SERVICE_KEY 가 필요합니다."; exit 1; }
fi
#endregion

#region 판본 올리기 (청했을 때만)
if [ -n "$BUMP" ]; then
  OLD=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
  NEW=$(echo "$OLD" | awk -F. -v b="$BUMP" '{ if (b=="minor") printf "%d.%d.0", $1, $2+1; else printf "%d.%d.%d", $1, $2, $3+1 }')
  sed -i '' "s/^version = \"$OLD\"/version = \"$NEW\"/" Cargo.toml
  echo "판본: $OLD → $NEW"
fi
VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
#endregion

#region 빌드와 서명
XWARE_UPDATE_FEED_BASE="$FEED_BASE" scripts/bundle-app.sh $PASS
cargo build --release -p xware-release
APP="target/release/bundle/X Ware.app"; ZIP="release/XWare-$VERSION-arm64.zip"; DMG="release/XWare-$VERSION-arm64.dmg"
#endregion

#region 공증 (프로필이 있을 때만) — 없으면 내려받은 앱을 처음 열 때 macOS 가 막는다
PROFILE=$(val XWARE_NOTARY_PROFILE)
if [ -n "$PROFILE" ]; then
  xcrun notarytool submit "$ZIP" --keychain-profile "$PROFILE" --wait
  xcrun stapler staple "$APP"
  # 공증표를 붙이면 번들이 바뀐다 — 꾸러미를 다시 만든다
  rm -f "$ZIP" "$DMG"
  ditto -c -k --keepParent "$APP" "$ZIP"
  STAGE=$(mktemp -d); cp -R "$APP" "$STAGE/"; ln -s /Applications "$STAGE/Applications"
  hdiutil create -quiet -volname "X Ware" -srcfolder "$STAGE" -ov -format UDZO "$DMG"; rm -rf "$STAGE"
  codesign --force --sign "$(val XWARE_SIGN_IDENTITY)" "$DMG"
  xcrun notarytool submit "$DMG" --keychain-profile "$PROFILE" --wait
  xcrun stapler staple "$DMG"
  NOTARIZED="예"
else
  NOTARIZED="아니오 (.env.release 에 XWARE_NOTARY_PROFILE 없음 — 내려받은 앱은 처음 열 때 우클릭 > 열기가 필요하다)"
fi
#endregion

#region 설치 관문 — 올라갈 zip 을 앱이 받는 순서 그대로 검사한다(풀기 → 서명 → 번들 ID → 판본)
CHECK=$(mktemp -d)
ditto -x -k "$ZIP" "$CHECK"
codesign --verify --deep --strict "$CHECK/X Ware.app"
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$CHECK/X Ware.app/Contents/Info.plist")" = "dev.xware.app" ]
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$CHECK/X Ware.app/Contents/Info.plist")" = "$VERSION" ]
[ -f "$CHECK/X Ware.app/Contents/Resources/agents/xware-agent-arm64.exe" ] && [ -f "$CHECK/X Ware.app/Contents/Resources/agents/xware-agent-x64.exe" ] && [ -f "$CHECK/X Ware.app/Contents/Resources/agents/xware-agent-linux-arm64" ]
rm -rf "$CHECK"
echo "설치 관문 통과: $VERSION"
#endregion

#region 피드 서명
FEED=release/darwin-arm64.json
target/release/xware-release manifest "$KEY_FILE" "$ZIP" "$VERSION" "$FEED_BASE/$VERSION/XWare-$VERSION-arm64.zip" "$FEED" "$NOTES"
#endregion

if [ "$DRY" = 1 ]; then
  echo "dry-run: 올리지 않았습니다. 공증: $NOTARIZED"
  echo "  $ZIP"; echo "  $DMG"; echo "  $FEED (→ $FEED_BASE/feed/darwin-arm64.json)"
  exit 0
fi

#region 올리기 — 피드는 **맨 마지막**에 (피드가 먼저 올라가면 앱이 아직 없는 zip 을 받으러 간다)
upload() { # <로컬 파일> <버킷 안 경로> <content-type>
  printf 'header = "Authorization: Bearer %s"\nheader = "x-upsert: true"\nheader = "Content-Type: %s"\n' "$(val SUPABASE_SERVICE_KEY)" "$3" \
    | curl -fsS -K - -X POST --data-binary "@$1" "$SUPABASE_URL/storage/v1/object/$BUCKET/$2" >/dev/null
  echo "올림: $2"
}
upload "$ZIP" "$PREFIX/$VERSION/XWare-$VERSION-arm64.zip" application/zip
upload "$DMG" "$PREFIX/$VERSION/XWare-$VERSION-arm64.dmg" application/x-apple-diskimage
upload "$FEED" "$PREFIX/feed/darwin-arm64.json" application/json
#endregion

echo "배포 완료: $VERSION (공증: $NOTARIZED)"
echo "피드: $FEED_BASE/feed/darwin-arm64.json"
echo "처음 설치용: $FEED_BASE/$VERSION/XWare-$VERSION-arm64.dmg"
[ -n "$BUMP" ] && echo "판본을 올렸습니다. 커밋하십시오: git add Cargo.toml Cargo.lock && git commit -m \"chore(release): $VERSION\""

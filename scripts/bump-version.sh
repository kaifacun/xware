#!/bin/sh
# 버전을 한 자리 올린다: x.y.z 의 z 를 +1, 99 를 넘으면 y 를 올리고 z 는 0 (y 도 99 를 넘으면 x).
# 버전의 기준은 Cargo.toml 의 [workspace.package] version 한 곳이다. Cargo.lock 의 xware-* 항목도 함께 맞춘다.
# 커밋할 때마다 .githooks/pre-commit 이 이 스크립트를 실행한다(처음 한 번: git config core.hooksPath .githooks).
#
#   scripts/bump-version.sh          올리고 새 버전을 출력한다
#   scripts/bump-version.sh --show   올리지 않고 지금 버전만 출력한다
set -e
cd "$(dirname "$0")/.."
OLD=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
[ "$1" = "--show" ] && { echo "$OLD"; exit 0; }
NEW=$(echo "$OLD" | awk -F. '{ x=$1; y=$2; z=$3+1; if (z>99) { z=0; y++ } if (y>99) { y=0; x++ } printf "%d.%d.%d", x, y, z }')
sed -i '' "s/^version = \"$OLD\"/version = \"$NEW\"/" Cargo.toml
#region Cargo.lock — 이 작업 공간의 패키지(xware-*)만 고친다. 같은 버전 번호를 쓰는 다른 패키지는 건드리지 않는다
if [ -f Cargo.lock ]; then
  awk -v old="$OLD" -v new="$NEW" '
    /^name = "xware-/ { ours = 1; print; next }
    ours && /^version = / { sub("\"" old "\"", "\"" new "\""); ours = 0 }
    { print }' Cargo.lock > Cargo.lock.tmp && mv Cargo.lock.tmp Cargo.lock
fi
#endregion
echo "$NEW"

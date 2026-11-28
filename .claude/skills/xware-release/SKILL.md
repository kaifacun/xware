---
name: xware-release
description: X Ware 를 Supabase 공개 버킷으로 배포한다(OTA 업데이트). "배포해줘"·"릴리즈해줘"·"올려줘"·/xware-release 일 때 쓴다. 이 컴퓨터가 배포 컴퓨터이면 되묻지 않고 직접 실행한다.
---

# X Ware 배포 (OTA)

"배포해줘" 는 그 자체로 승인이다. 아래 확인이 모두 통과하면 다시 묻지 않고 실행한다.
사용자가 "내가 실행할게" 라고 하면 그때만 명령을 넘긴다.

모든 명령은 저장소 루트(`Cargo.toml` 이 있는 폴더)에서 실행한다.

## 1. 먼저 확인 (한 번에)

```sh
git status --porcelain                 # 비어 있어야 한다 (아니면 release.sh 가 거절한다)
ls -l .env.release .release-key        # 둘 중 하나라도 없으면 이 컴퓨터는 배포 컴퓨터가 아니다
awk -F= '/^(SUPABASE_|XWARE_)/{print $1, (length($2)>0?"set":"EMPTY")}' .env.release   # 값은 출력하지 않는다
scripts/bump-version.sh --show         # 지금 버전 (커밋할 때마다 자동으로 오른다)
git config core.hooksPath              # .githooks 여야 한다 (아니면: git config core.hooksPath .githooks)
security show-keychain-info ~/Library/Keychains/login.keychain-db   # 코드 서명에 필요
```

- `.env.release` 나 `.release-key` 가 **없으면 배포하지 않는다.** 사용자에게 그 사실만 알린다.
  **키를 새로 만들지 않는다** — 다른 키로 배포하면 이미 설치된 앱들이 업데이트를 받지 못한다.
  다른 컴퓨터에서 배포하려면 이 두 파일을 기존 배포 컴퓨터에서 같은 자리로 복사해 온다(둘 다 `.gitignore` 에 있다).
- `SUPABASE_URL`·`SUPABASE_SERVICE_KEY`·`SUPABASE_RELEASE_BUCKET` 이 비어 있으면 채워 달라고 한다. **값을 지어내지 않는다.**
- 키체인 확인이 실패하면 실행하지 말고 사용자에게
  `! security unlock-keychain ~/Library/Keychains/login.keychain-db` 를 요청한다.
- 비밀(서비스 키, `.release-key` 내용)은 로그·커밋·보고 어디에도 출력하지 않는다. 키 **이름**만 말한다.

## 2. Windows ARM64 에이전트가 최신인지 확인

```sh
E=target/aarch64-pc-windows-gnullvm/release/xware-agent.exe
find crates/agent/src crates/proto/src -newer "$E" -name '*.rs'
```

- 출력이 없으면 최신이다 → `--skip-arm64-build` 만 붙인다.
- 출력이 있으면 ARM64 에이전트가 소스보다 오래됐다. 이 빌드(llvm-mingw 도구 체인)는 **Claude 가 실행하지 않는다**(권한 분류기가 거절한다. 우회하지 않는다).
  사용자에게 아래 명령을 요청한 뒤 다시 확인한다.
  ```sh
  ! scripts/bundle-app.sh
  ```
- 사용자가 "그대로 올려" 라고 하면 `--skip-arm64-build --allow-stale` 로 진행하고, 무엇이 빠지는지(위 `find` 가 낸 파일의 변경 내용)를 보고에 적는다.

Linux 에이전트는 `scripts/bundle-app.sh` 가 매번 새로 빌드한다. `cargo-zigbuild` 와 `rustup target add aarch64-unknown-linux-musl` 이 필요하다(없으면 스크립트가 그 자리에서 멈춘다).

## 3. 실행

실행 중인 X Ware 앱을 먼저 종료한다(번들을 다시 만들기 때문).

```sh
osascript -e 'tell application "X Ware" to quit'
scripts/release.sh --notes "<사용자에게 보일 변경 요약 한 줄>" --skip-arm64-build
```

- **버전 인자(`patch`·`minor`)를 붙이지 않는다.** 버전은 커밋할 때마다 `.githooks/pre-commit` 이 한 자리씩 올린다
  (x.y.z 의 z 를 +1, 99 를 넘으면 y 가 오르고 z 는 0). 배포는 지금 커밋의 버전을 그대로 올린다.
- 지금 버전이 이미 배포된 버전과 같으면(마지막 배포 뒤 커밋이 없으면) 올릴 것이 없다. 사용자에게 그렇게 알린다.
  배포된 버전: `"target/release/bundle/X Ware.app/Contents/MacOS/xware-app" --update-check` 의 `latest`.
- `--notes` 는 앱의 업데이트 알림에 그대로 보인다. 마지막 배포 이후 커밋(`git log <마지막 chore(release) 커밋>..HEAD --oneline`)을 사용자 관점의 한 줄로 요약한다.
- `--dry-run` 은 사용자가 먼저 시험해 보자고 할 때만 쓴다.

### 스크립트가 하는 일

| 단계 | 내용 |
|---|---|
| 확인 | `.env.release`·서명 키·커밋되지 않은 변경·키체인·주소를 확인하고, 문제가 있으면 올리기 전에 멈춘다 |
| 버전 | `Cargo.toml` 의 `version` 을 읽는다(올리지 않는다) |
| 빌드 | `scripts/bundle-app.sh` — 앱·MCP 서버·Windows 에이전트를 묶고 코드 서명한다. 업데이트 주소가 앱에 들어간다 |
| 공증 | `XWARE_NOTARY_PROFILE` 이 있을 때만 |
| 검사 | 올라갈 zip 을 앱이 설치할 때와 같은 순서로 검사한다(압축 해제 → 코드 서명 → 번들 ID → 버전 → 에이전트 포함 여부) |
| 서명 | `.release-key` 로 피드(`release/darwin-arm64.json`)에 서명한다 |
| 업로드 | `<폴더>/<버전>/` 에 zip·dmg, **마지막에** `<폴더>/feed/darwin-arm64.json` |

출력에 **`설치 관문 통과:`** 와 **`배포 완료:`** 줄이 모두 있어야 성공이다. 없으면 배포했다고 보고하지 않는다.

Side X 와 같은 버킷을 쓴다. X Ware 파일은 `xware/` 폴더 아래(`xware/feed/…`, `xware/<버전>/…`)에만 둔다.
이전 버전 파일은 지우지 않는다.

## 4. 배포 뒤 확인 (필수)

새로 만든 앱이 피드를 읽고 자신을 최신으로 보는지 확인한다.

```sh
"target/release/bundle/X Ware.app/Contents/MacOS/xware-app" --update-check
# 기대: {"available":false,"configured":true,"current":"<새 버전>","latest":"<새 버전>",…}
```

이전 버전에서 실제로 업데이트되는지까지 확인하려면(`release/` 에 직전 버전 zip 이 남아 있을 때):

```sh
T=$(mktemp -d); ditto -x -k release/XWare-<직전 버전>-arm64.zip "$T"
"$T/X Ware.app/Contents/MacOS/xware-app" --update-check      # available: true, latest: <새 버전>
"$T/X Ware.app/Contents/MacOS/xware-app" --update-install    # 설치 후 다시 시작한다
/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$T/X Ware.app/Contents/Info.plist"   # <새 버전>
pkill -f "$T/X Ware.app"; rm -rf "$T"
```

⚠️ 직전 버전 zip 이 업데이트 주소 없이 만들어진 것이면(`configured: false`) 이 확인은 할 수 없다. 그 사실을 보고에 적는다.

## 5. 마무리

```sh
open -g "target/release/bundle/X Ware.app"
```

- 배포 자체로는 커밋할 것이 없다(버전은 이미 커밋에 들어 있다). 버전만 올리는 커밋을 따로 만들지 않는다.
- **푸시하지 않는다.** 푸시는 사용자가 한다.
- 보고에 적을 것: 올라간 버전, 피드 주소, 처음 설치용 dmg 주소, 공증 여부, 4번 확인 결과, ARM64 에이전트가 최신인지.

## 문제가 생겼을 때

- **업로드가 중간에 실패**: 피드는 마지막에 올라가므로 앱들은 아직 이전 버전을 본다.   같은 명령을 다시 실행하면 같은 버전으로 다시 올린다.
- **코드 서명 실패**(`errSecInternalComponent`, `User interaction is not allowed`): 키체인이 잠겨 있다. 1번의 unlock 명령을 사용자에게 요청한다.
- **`… is older than the agent source`**: 2번으로 돌아간다.
- **업데이트 확인이 `feed_unreachable`**: 피드 주소를 `curl -I` 로 확인한다. 버킷이 공개인지, `SUPABASE_RELEASE_PREFIX` 가 맞는지 본다.
- **공증 없음**: 내려받은 dmg 의 앱은 처음 열 때 우클릭 > 열기가 필요하다. 보고에 적는다.

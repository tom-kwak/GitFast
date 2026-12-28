# 릴리스

0. `develop`을 `gf Dev`로 설치해 실제로 써 봅니다(아래 "릴리스 전에 써 보기").
1. `Cargo.toml`의 workspace 버전을 올리고 `Cargo.lock`도 갱신합니다.
2. `docs/release-notes/<version>.md`를 씁니다(영어).
3. **전체 UI 스윕을 로컬에서 돌립니다**: `tools/sweep/run.sh --all`(merge 전의 빠른 스윕과 달리 겹치는 버튼도 모두 누릅니다). 릴리스할 `develop`의 커밋에서 돌리고, 하나라도 실패하면 릴리스하지 않습니다. release workflow는 스윕을 돌리지 않으므로 이 단계가 유일한 확인입니다.
4. 릴리스 변경을 `develop`에서 `main`으로 merge합니다.
5. merge 커밋에 workspace 버전으로 태그를 달고, `main`과 태그를 함께 푸시합니다.

```bash
git tag release-0.0.16 main
git push --atomic origin main release-0.0.16
```

[release workflow](../.github/workflows/release.yml)가 태그된 커밋을 검증(fmt·clippy·test)하고, macOS·Windows 패키지를 릴리스 노트와 함께 게시합니다. 버전에 `-rc.1` 같은 접미사를 붙이면 별도 설치 스크립트를 가진 프리릴리스가 됩니다.

앱 안 업데이트(`crates/gf-update`, `gf-app/src/platform/update.rs`)는 릴리스의 파일 이름(`gf-macos-arm64.dmg`, `gf-macos-x86_64.dmg`, `gf-windows-x64.zip`)과 옆의 `.sha256`, zip 안의 `VERSION` 파일, `.dmg` 안의 `gf.app`에 기대므로 이것을 바꾸면 앱도 같이 고칩니다. 프리릴리스는 알리지 않습니다(GitHub `releases/latest`가 빼므로).

사용자에게 보이는 기능이 바뀌었으면 README의 기능·성능 섹션도 같은 릴리스에서 고칩니다. 수치에는 출처와 측정 조건을 붙입니다(AGENTS.md "문서 갱신").

## 릴리스 전에 써 보기 (macOS)

`scripts/install-dev.sh`가 현재 워크트리를 릴리스 프로필로 빌드해 `~/Applications/gf Dev.app`에 설치하고 엽니다. 정식 `gf.app`과 함께 쓸 수 있도록 번들 ID, 아이콘, 설정 폴더(`~/Library/Application Support/dev.gf.gf-dev`)가 다릅니다. 어느 커밋인지는 Finder의 정보 가져오기에 나오는 버전으로 봅니다.

- 설정 폴더는 `Info.plist`의 `LSEnvironment`가 `GF_HOME`으로 넘깁니다. `gf Dev` 안의 터미널도 물려받으므로 거기서 `cargo run -p gf-app`을 하면 같은 설정을 씁니다.
- 첫 설치 때 정식 앱의 `settings.toml`을 복사하고 업데이트 자동 확인을 끕니다. 앱 안 업데이트는 실행 중인 번들을 교체하므로, `gf Dev`에서 업데이트하면 정식 릴리스로 바뀝니다. 다시 설치하면 돌아옵니다.
- AI 에이전트 설정(`~/.claude` 등)은 정식 앱과 공유합니다. `gf Dev`에서 `[ Connect ]`·`[ Update ]`를 누르면 새로 넣는 hook과 MCP 서버가 Dev의 파일을 가리킵니다. 되돌리려면 정식 앱에서 `[ Disconnect ]` 후 `[ Connect ]`를 누릅니다.

## 앱 아이콘

아이콘 파일(`gf.icns`, `gf Dev`용 `gf-dev.icns`, `gf.ico`, `gf-icon-64.rgba`, 사이트의 `gf-icon.png`, welcome 화면의 `assets/logo/*.svg`)은 `swift tools/icon/make-icons.swift`가 한 번에 만듭니다. 파일을 직접 고치지 않습니다. macOS의 판은 표준인 1024 중 824를 지키고(더 키우면 Dock에서 혼자 큽니다), Windows는 여백 없이 채웁니다.

## 웹사이트

`main`에 `website/` 변경이 들어오면 함께 게시됩니다. 스크린샷과 배포는 [WEBSITE.md](WEBSITE.md)에 있습니다.

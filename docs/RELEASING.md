# 릴리스

1. `Cargo.toml`의 workspace 버전을 올리고 `Cargo.lock`도 갱신합니다.
2. `docs/release-notes/<version>.md`를 씁니다(영어).
3. **전체 UI 스윕을 로컬에서 돌립니다**: `tools/sweep/run.sh --all`(`cargo test -p gf-app -- --ignored sweep_`와 같습니다). 릴리스할 `develop`의 커밋에서 돌리고, 하나라도 실패하면 릴리스하지 않습니다. release workflow는 스윕을 돌리지 않으므로 이 단계가 유일한 확인입니다.
4. 릴리스 변경을 `develop`에서 `main`으로 merge합니다.
5. merge 커밋에 workspace 버전으로 태그를 달고, `main`과 태그를 함께 푸시합니다.

```bash
git tag release-0.0.16 main
git push --atomic origin main release-0.0.16
```

[release workflow](../.github/workflows/release.yml)가 태그된 커밋을 검증(fmt·clippy·test)하고, macOS·Windows 패키지를 릴리스 노트와 함께 게시합니다. 버전에 `-rc.1` 같은 접미사를 붙이면 별도 설치 스크립트를 가진 프리릴리스가 됩니다.

앱 안 업데이트(`crates/gf-update`, `gf-app/src/platform/update.rs`)는 릴리스의 파일 이름(`gf-macos-arm64.dmg`, `gf-macos-x86_64.dmg`, `gf-windows-x64.zip`)과 옆의 `.sha256`, zip 안의 `VERSION` 파일, `.dmg` 안의 `gf.app`에 기대므로 이것을 바꾸면 앱도 같이 고칩니다. 프리릴리스는 알리지 않습니다(GitHub `releases/latest`가 빼므로).

사용자에게 보이는 기능이 바뀌었으면 README의 기능·성능 섹션도 같은 릴리스에서 고칩니다. 수치에는 출처와 측정 조건을 붙입니다(AGENTS.md "문서 갱신").

## 웹사이트

`website/`는 정적 사이트입니다. `main`에 `website/` 변경이 들어오면 [Website workflow](../.github/workflows/pages.yml)가 GitHub Pages(`https://tom-kwak.github.io/GitFast/`)에 게시합니다. 그래서 사이트는 릴리스 merge와 함께 바뀝니다. `website/demo/`(스크린샷용 데모 저장소 스크립트)는 게시하지 않습니다.

- 처음 한 번: 저장소 Settings → Pages → Source를 **GitHub Actions**로 둡니다.
- `main`을 다시 게시하려면 Actions → Website → Run workflow를 누릅니다.
- 로컬에서 보려면 `python3 -m http.server 8765 --directory website`를 띄웁니다.
- 스크린샷을 다시 찍을 때는 `website/demo/make-demo.sh <폴더>`로 데모 저장소를 만들고, 앱을 Mono Dark(`modern-dark`) 테마로 띄워 찍습니다. README의 스크린샷(`docs/assets/`)도 같은 것을 씁니다.

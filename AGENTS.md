# gf — 에이전트 안내

gf(Git Fast)는 Rust + iced 0.14로 만든 Git GUI 클라이언트입니다. macOS와 Windows를 지원하고, Linux는 예정입니다.
쓰기와 실행은 시스템 `git` CLI로 하고, 빠르고 결과가 같은 조회와 ref 편집은 gix로 합니다.

이 파일은 모든 에이전트(Claude Code, Codex 등)가 읽는 단일 원본입니다. `CLAUDE.md`는 이 파일을 불러오기만 합니다.

## 읽을 문서

| 언제 | 문서 |
|---|---|
| 모든 작업 전 | [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md): 완료 기준, 구조, 피처 추가, UI·키보드·OS·성능 규칙, 테스트. 화면을 설계할 때는 특히 §4-2 디자인 방향, §4-3 상호작용 원칙 |
| 기존 기능을 고칠 때 | [docs/FEATURES.md](docs/FEATURES.md)에서 **그 기능의 절만**: 워크트리 패널, diff, 충돌 해결기, 검색, 터미널, 에디터, Jira, 로그인, 업데이트의 결정과 함정 |
| 다음에 무엇을 만들지 볼 때 | [PLAN.md](PLAN.md) §8 마일스톤 |
| git 명령을 추가·변경할 때 | [docs/GIX_MIGRATION.md](docs/GIX_MIGRATION.md): 명령별 백엔드(gix/CLI) 표와 계약 테스트 |
| AI 에이전트 연동을 다룰 때 | [docs/AI_INTEGRATION.md](docs/AI_INTEGRATION.md): 제공자 표, hook 브리지, 상태 전이의 함정, 세션 이어가기 |
| 로컬에 데이터를 저장하거나 저장 구조를 바꿀 때 | [docs/LOCAL_STORE.md](docs/LOCAL_STORE.md): 무엇을 어디에 저장하는지, 키·컬렉션·호환 규칙 |
| 메모리를 잴 때 | [tools/mem-bench/README.md](tools/mem-bench/README.md), 다른 Git GUI와 비교는 [tools/gui-bench/README.md](tools/gui-bench/README.md) |
| 웹사이트(`website/`)·스크린샷을 다룰 때 | [docs/WEBSITE.md](docs/WEBSITE.md): 고칠 때 지킬 것, 포지셔닝, 스크린샷 촬영 절차, 배포 |
| 릴리스할 때 | [docs/RELEASING.md](docs/RELEASING.md), `docs/release-notes/<version>.md` |

문서와 코드가 다르면 **코드가 기준**입니다. 다른 점을 발견하면 같은 작업에서 문서를 고칩니다.

## 반드시 지킬 규칙

- **완료 기준**: `cargo fmt` · `cargo clippy --workspace --all-targets -- -D warnings` · `cargo test --workspace`가 모두 통과해야 합니다. 새 로직에는 테스트를 붙입니다.
- **무거운 명령은 한 번에 하나만**(macOS): 여러 워크트리가 함께 쓰는 PC라서, `cargo test --workspace`, `cargo clippy --workspace …`, `tools/sweep/run.sh`는 앞에 `lockf -k /tmp/gf-heavy.lock`을 붙여 실행합니다(예: `lockf -k /tmp/gf-heavy.lock tools/sweep/run.sh`). 다른 실행이 있으면 끝날 때까지 기다리므로 백그라운드로 실행합니다. 테스트 하나만 다시 돌릴 때는 붙이지 않습니다.
- **화면 확인**: 앱을 띄워 보지 않은 UI 변경은 결과 보고에 "화면 미확인"이라고 적습니다.
- **확인 다이얼로그**: 삭제·변경 작업은 공통 확인 다이얼로그 `App::confirm(Confirm::delete | Confirm::change)`를 거칩니다. 예외: 결과를 화면에 미리 보여 주고 ⌘Z로 되돌릴 수 있는 작업(충돌 해결기의 `save & stage`, 파일 보기와 Settings 역할의 `save`)과 사용자가 쓴 글을 PR/MR로 보내는 것(댓글·리뷰)은 확인 없이 실행합니다.
- **색**: 테마 토큰(`Tokens`)으로만 지정합니다. 색 상수를 직접 쓰지 않습니다.
- **툴바**: git 주요 명령만 둡니다. Find in Files는 `+` 메뉴로 여는 Files 탭의 헤더에, refresh는 상태줄 맨 오른쪽에 둡니다. 패널 토글은 그 패널 헤더에 둡니다.
- **성능**(DEVELOPMENT.md §7)
  - 새로고침은 `request_parts`/`request_touched`로 요청만 합니다.
  - `view()`에서 목록 전체를 훑지 않습니다.
  - UI 스레드에서 git이나 큰 파일 I/O를 하지 않습니다.
- **운영체제별 코드**: gf-app 안에서는 `gf-app/src/platform/`에, 하위 크레이트에서는 `gf_core::tool_path`에 둡니다. 피처 코드에서 `cfg!`를 쓰지 않습니다(DEVELOPMENT.md §4-1).
- **단축키 문구**: mac 글리프(`⌘⇧Z`)로 쓰고 `widgets::mono`/`dim`으로 그립니다. Windows에서는 자동으로 `Ctrl+Shift+Z`가 됩니다.

## 작업 흐름

- **브랜치**: `develop`에서 `feature/<이름>`을 따서 작업하고 `develop`에 merge합니다. `main`은 릴리스용입니다. `release-<version>` 태그가 릴리스를 만듭니다.
- **커밋은 사용자가 요청할 때만** 합니다. 푸시도 같습니다.
  - UI 스윕은 커밋마다 돌리지 않습니다. 화면의 기능이나 상호작용을 바꾼 브랜치를 `develop`에 merge하기 직전에 `tools/sweep/run.sh`를 한 번 돌리고, 실패하면 merge하지 않습니다. 모든 클릭을 다시 하는 전체 스윕(`tools/sweep/run.sh --all`)은 릴리스 전에 로컬에서 돌립니다(CI는 스윕을 돌리지 않습니다: [docs/RELEASING.md](docs/RELEASING.md)).
- **커밋 메시지**: 영어로 씁니다. 첫 줄은 사용자가 보는 동작을 설명하는 짧은 명령문입니다.
  - 예: `Hold back large diffs until asked, and refuse ones past 32 MiB`
  - 영역 접두어는 선택입니다: `gf-git: …`, `history: …`, `fix(tags): …`
  - 본문에는 무엇을 왜 바꿨는지 적습니다.
  - `Co-Authored-By`나 "Generated with …" 같은 에이전트 표기는 붙이지 않습니다. 작성자는 사용자 한 명입니다.
- **언어**
  - 사용자에게 하는 말과 `docs/`·`PLAN.md`·이 파일은 한국어로 씁니다.
  - 코드, 주석, 커밋 메시지, README, 릴리스 노트는 영어로 씁니다.
- **문서 갱신**: 동작을 바꾸면 같은 작업에서 관련 문서를 고칩니다.
  - 문서의 독자는 AI 에이전트입니다. 코드를 읽으면 알 수 있는 동작 묘사, 완료된 단계, 작업 기록은 쓰지 않습니다. 규칙, 결정의 이유, 함정, 볼 위치만 짧게 적습니다.
  - git 명령의 백엔드 → GIX_MIGRATION.md §2 표
  - 규칙·구조 → DEVELOPMENT.md
  - 기능의 결정·함정 → FEATURES.md(에이전트 연동은 AI_INTEGRATION.md)
  - 사용자에게 보이는 기능 → 릴리스할 때 README(측정값·기능 섹션)와 release notes. README에는 사실만 쓰고, 수치에는 출처와 측정 조건을 붙입니다

## 툴체인

- macOS: `export PATH="/opt/homebrew/opt/rustup/bin:$PATH"`
- Windows: rustup 기본 경로(`%USERPROFILE%\.cargo\bin`). Git Bash에서는 `export PATH="$HOME/.cargo/bin:$PATH"`
- 앱을 다른 설정과 섞이지 않게 띄우려면 `GF_HOME=<임시 폴더> cargo run -p gf-app`을 씁니다.
- macOS에서 릴리스 전 빌드를 정식 앱 옆에 설치해 쓰려면 `scripts/install-dev.sh`를 씁니다([docs/RELEASING.md](docs/RELEASING.md)).

# gf 개발 지침서 (피처 단위 개발)

사람이든 AI든 이 문서만 읽고 피처 하나를 끝까지 구현할 수 있도록 쓴 문서입니다.
작업 흐름(브랜치, 커밋 메시지, 언어)은 [AGENTS.md](../AGENTS.md), 제품 방향과 마일스톤은 [PLAN.md](../PLAN.md)를 따릅니다. 문서끼리 또는 문서와 코드가 다르면 **실제 코드가 기준**입니다.

---

## 0. 작업 시작 전 체크리스트

1. `PLAN.md`에서 §2 아키텍처 원칙, §4-1 터미널 스타일, §4-2 상호작용 원칙을 읽습니다.
2. 이 문서의 §2 구조, §3 피처 템플릿, §7 성능 규칙을 읽습니다.
3. 비슷한 기존 피처를 하나 골라 그대로 따라 합니다.
   - 상태가 있는 목록 → `features/changes`
   - 순수 뷰 → `features/op_banner`
   - 메뉴 → `features/context_menu`
   - 우클릭 메뉴와 확인 작업이 많은 패널 → `features/worktrees` + `app/worktree_ops.rs`
4. 툴체인 경로를 잡습니다([AGENTS.md](../AGENTS.md) "툴체인").

## 1. 완료 및 커밋 기준

```bash
cargo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- 새 로직(상태 변경, 파서, git 연산)에는 반드시 테스트를 붙입니다(§8).
- 화면의 기능이나 상호작용을 바꾼 브랜치는 `develop`에 merge하기 직전에 UI 스윕(`tools/sweep/run.sh`)을 한 번 돌립니다. 커밋마다 돌리지 않습니다.
  문구, 색상, 간격처럼 동작에 영향이 없는 사소한 변경은 건너뜁니다.
  `tools/sweep/run.sh`는 바뀐 파일(develop 기준, 커밋 전후 모두)에 해당하는 스윕만 돌리고, 규칙에 없는 파일(앱 코어·위젯·다른 크레이트)이 있으면 14개를 전부 돌립니다(`--list`는 고르기만). 스윕마다 프로세스를 나눠 코어의 70%만큼 동시에 돌립니다(`GF_SWEEP_JOBS`로 바꿈).
  이때는 `GF_SWEEP_QUICK=1`이라, 자기 화면의 버튼은 모두 누르고 거기서 열린 창·메뉴에서는 기준 스윕(`sweep_beyond`의 `like`)도 보여 주는 버튼을 건너뜁니다. `--all`은 건너뛰지 않고 전부 누르며, CI는 스윕을 돌리지 않으므로 릴리스 전에 로컬에서 돌립니다([RELEASING.md](RELEASING.md)).
  새 스윕이 다른 스윕을 기준으로 삼으면 `run.sh`의 `beyond`에도 적습니다(기준 스윕을 함께 돌리도록).
  일반 UI 테스트는 `app/ui_sweep.rs`에, 앱 드라이버는 `ui_sweep/harness.rs`에, 스윕은 `ui_sweep/sweeps.rs`에 둡니다. `ui_sweep.rs`만 바뀌면 스윕을 돌리지 않습니다.
  화면에 보이는 모든 글자를 헤드리스로 클릭(왼쪽·오른쪽)해, 눌러도 화면·저장소·포커스·클립보드
  어느 것도 바뀌지 않는 "조용한" 버튼을 찾습니다(`app/ui_sweep/sweeps.rs`). 이미 고른 것을 다시 고르는
  클릭만 예외입니다. 할 일이 없는 버튼은 비활성(`on_press_maybe(None)`)으로 그립니다.
  `GF_SWEEP_DEPTH=2`로 열린 화면에서 열리는 화면까지 훑습니다(약 10분).
  `GF_SWEEP_PROFILE=1`이면 스윕마다 끝날 때 단계별 시간(fixture 복사, boot, open, 화면 재진입,
  렌더링, 상태·저장소 비교, press 등)을 출력합니다(`app/ui_sweep/profile.rs`). 출력을 보려면
  `-- --ignored --nocapture sweep_history`처럼 `--nocapture`를 붙입니다.
  스윕은 화면을 `app/ui_sweep/sim.rs`로 그립니다. 클릭 전후 비교용 프레임은 1배율로 그립니다(2배율과 같은 판정이 나오는 것을 6개 스윕의 476번 클릭으로 확인했고, 그리는 비용이 4분의 1입니다). 렌더러를 테스트 스레드당 하나만 만들고, `Ui`마다
  위젯 상태를 유지합니다(실제 앱처럼 글자 shaping을 한 번만 합니다). `press`(클릭 미리보기)는 위젯
  상태를 따로 둬서 다음 실제 클릭이 더블클릭으로 잡히지 않게 합니다. 준비 단계가 있는 스윕은
  `Ui::open_prepared`로 준비된 저장소를 한 번만 만들고 이후에는 복사해 씁니다.
- 화면을 디스플레이 없이 보려면 `GF_SHOT_DIR=<폴더> cargo test -p gf-app -- --ignored shots_of_each_look`를 씁니다. 고정 프리셋 5개로 히스토리·커밋 선택·작업 트리·설정 화면을 2× RGBA(`<이름>-<가로>x<세로>.rgba`)로 저장합니다(`Ui::shoot`). PNG로 바꿔 보면 배치와 색을 확인할 수 있습니다. `GF_SHOT_REPO=<저장소>`를 주면 그 저장소의 히스토리(복잡한 그래프)도 찍습니다. `shots_of_worktrees`는 대표 테마 3개에서 워크트리 패널을 케이스별(메인만, 작업 중·detached·잠김·폴더 삭제, 선택, 연결된 워크트리 탭)로 찍습니다. `shots_of_studio`는 Studio의 메뉴·다이얼로그·창과 목록·편집기(되돌리기 목록, 탭 목록, 탭 전환기, 리베이스 편집기, 충돌 해결기)를 찍습니다. `shots_of_agent_logos`는 에이전트 셋의 제품 마크를 셸 목록·카드·메뉴·Settings → AGENTS에서 찍습니다.
- UI는 테스트로 확인할 수 없는 부분(배치, 색, 실제 키 입력)이 있습니다. 앱을 띄워 확인하지 않았다면 결과 보고에 **"화면 미확인"**을 명시합니다.
- 웰컴 화면의 빈 목록, 찾을 수 없는 폴더와 스크롤이 필요한 목록은 `GF_SHOT_DIR=<폴더> cargo test -p gf-app -- --ignored shots_of_welcome`로 캡처합니다.
- 커밋은 사용자가 요청할 때만 합니다.

---

## 2. 구조

### 2.1 크레이트 (UI와 코어 완전 분리)

| 크레이트 | 역할 | 규칙 |
|---|---|---|
| `gf-core` | 도메인 모델(`model::{Commit, Oid, Branch, StatusEntry, FileDiff…}`), `GfError`/`Result`, 이벤트 버스(`CoreEvent`, `EventBus`) | UI 의존성 금지 |
| `gf-git` | git 백엔드. `backend/`는 영역별 인터페이스(trait)와 `CliBackend`, `backend/gix_*.rs`는 gix 구현, `ops/*.rs`는 영역별 타입·파서·CLI 구현, `routes.rs`는 명령별 백엔드 선택, `cli/`는 실행기(`GitRunner`)와 porcelain 파서 | 명령별 백엔드는 [GIX_MIGRATION.md](GIX_MIGRATION.md) 표를 따릅니다. 모든 명령은 CLI 구현을 가집니다 |
| `gf-hosting` | 공통 계정 모델, 제공자 식별과 토큰 설정 인터페이스, 토큰 주인을 묻는 API 호출(`api`) | 개별 제공자 크레이트나 UI에 의존하지 않습니다. HTTP는 gix가 이미 쓰는 reqwest(native-tls)를 씁니다 |
| `gf-hosting-{github,gitlab}` | 호스트 판별, 토큰 생성 주소와 권한, 사용자 API 주소 등 제공자별 정책 | `gf-hosting`의 인터페이스를 구현합니다. 새 제공자는 `gf-app/src/hosting.rs`에서 등록합니다 |
| `gf-agent` | AI 코딩 에이전트 연동([AI_INTEGRATION.md](AI_INTEGRATION.md)). 제공자 표(`provider`), hook 입력 해석(`event`), 세션 상태(`session`), 에이전트 설정 파일에 hook 넣기·빼기(`install`), gf ↔ hook 브리지 로컬 소켓(`transport`)과 브리지 바이너리 `gf-agent-hook` | 브리지는 항상 exit 0, 출력 없음(에이전트가 hook의 종료 코드와 출력을 지시로 읽음). UI 의존 금지 |
| `gf-update` | 새 릴리스 확인(GitHub `releases/latest`, `release-<version>` 태그), 버전 비교, 패키지 다운로드와 `.sha256` 확인 | 설치는 하지 않습니다. 운영체제별 설치·다시 시작은 `gf-app/src/platform/update.rs`에 둡니다 |
| `gf-config` | 설정(`Settings`), 경로(`AppPaths`), 호스팅 계정 메타데이터와 저장소별 Jira 링크 설정 | serde + toml. Git 호스팅 토큰은 Git credential helper가 보관합니다 |
| `gf-watch` | 파일 감시 → `CoreEvent` | |
| `gf-test-support` | 테스트용 임시 저장소 | |
| `gf-macos-quit` | macOS의 `terminate:`(메뉴 Quit·⌘Q, Dock, 로그아웃)를 보류하게 하는 `applicationShouldTerminate:` 추가 | 워크스페이스는 `unsafe_code = "forbid"`라 이 코드만 따로 둡니다. 다른 것은 넣지 않습니다. `gf-app/src/platform/quit.rs`가 부릅니다 |
| `gf-app` | iced 0.14 앱(바이너리) | 코어를 부르기만 하고 git 로직을 넣지 않습니다 |
| `gf-commands`, `gf-flow`, `gf-auth` | M5~M7용 자리(현재 비어 있음) | 사용 시작 시 루트 `Cargo.toml`의 주석을 풉니다 |

### 2.2 gf-app 내부

```
src/
├─ main.rs           모듈 선언
├─ feature.rs        Feature trait, Update<M, O>, Cx   ← 피처 계약
├─ nav.rs            키보드 패널 이동(Pane, Nav, step/reveal)
├─ repo_tab.rs       저장소 탭별 상태(RepoTab, Snapshot)
├─ repo_tab/refresh.rs  탭의 대기·진행 중인 스냅샷 로드 상태
├─ paged.rs          페이지 단위로 늘어나는 공유 목록(Paged: 히스토리 커밋·그래프 행)
├─ keymap.rs         옮길 수 있는 전역 ⌘ 단축키(Settings → KEYS): 키 조합 해석, 예약 키, 바뀐 키로 단축키 문구 다시 쓰기(`relabel`, `platform::keys::local`이 부름)
├─ undo.rs           undo/redo 기록(Step, History — worktree별 git dir의 gf/undo.json에 저장, 파일 사본은 worktree별 ref로 보존)
├─ git_actions.rs    git 실행 헬퍼
├─ badges.rs         커밋별 브랜치·태그 배지(로드할 때 한 번 계산)
├─ logging.rs        tracing 설정(stderr + 날짜별 로그 파일)
├─ platform/         운영체제별 차이를 모두 모은 곳(§4-1)
│  ├─ mod.rs         홈 폴더, 경로 구분자, 파일 관리자(reveal), 브라우저, 창 설정
│  ├─ quit.rs        시스템의 종료 요청(macOS 메뉴·Dock·로그아웃)을 앱에 전달
│  ├─ update.rs      받은 릴리스를 실행 중인 gf 자리에 설치(macOS: .dmg의 gf.app과 교체, Windows: zip을 풀고 쓰던 파일은 `.old`로), 종료 후 새 gf 실행
│  ├─ editors.rs     외부 에디터: 설치된 에디터 찾기(macOS 번들 ID, Windows 레지스트리), 열기, 사용자 명령(`%TARGET_PATH%`)
│  └─ keys.rs        단축키 표기: macOS `⌘⇧K` → 그 외 `Ctrl+Shift+K`
├─ app/              루트 App (메시지 라우팅, 화면 조합, 피처 간 조정)
│  ├─ mod.rs         App 상태, Message, update와 구독 등록
│  ├─ events.rs      iced의 키, 입력기, 창 이벤트를 App 메시지로 변환(전역 키 → KeyInput)
│  ├─ layout.rs      창의 패널과 오버레이 배치, 구분선 드래그와 크기 저장
│  ├─ repo_tabs.rs   저장소 탭 열기·전환·정렬·닫기, 최근 목록과 세션 복원
│  ├─ agent_sessions.rs  에이전트 세션 기록(`agent-sessions.json`)과 이어가기([AI_INTEGRATION.md](AI_INTEGRATION.md) §11)
│  ├─ permission_watch.rs  권한 대기 중 hook이 알리지 않는 거절 확인(Claude 대화 기록, Copilot `events.jsonl`)
│  ├─ prompt_commands.rs  프롬프트 입력, 내장 명령, 직접 입력한 git 명령 실행과 결과 처리
│  ├─ outputs.rs     피처 Output 처리(on_history, on_sidebar …)
│  ├─ checkout.rs    브랜치 전환 대상과 연결 워크트리 확인, 충돌 경로 조회, 전환 확인창
│  ├─ ops.rs         git 작업 실행·완료 처리, undo 기록(Record → op_recorded)
│  ├─ advanced.rs    merge/rebase/cherry-pick/bisect
│  ├─ undoing.rs     ⌘Z/⌘⇧Z: 가드 확인 → (확인창) → 복원, undo 목록
│  ├─ dialogs.rs     공통 확인 다이얼로그(Confirm, Purpose)
│  ├─ update.rs      새 버전: 시작 5초 뒤에 확인하고, 그 뒤로는 GitHub가 마지막으로 답한 때(`[updates] last_check`, 벽시계)부터 7일이 지나면 확인(1시간마다 봄. Mac이 잠자도 늦어지지 않음)(Settings → VERSION, `[updates] check`. 같은 섹션의 `Check for updates`는 설정과 상관없이 바로 확인하고, 옆에 마지막 결과(`✓ up to date`·`✗ could not check`·`↑ gf x.y.z is out`)를 남김), 상태줄 `↑ gf x.y.z` → 확인창(릴리스 노트 제목) → 다운로드·설치 → `↻ restart`. 설치 중 종료는 확인을 거침. 모든 종료는 `App::exit`를 거쳐 새 gf를 띄움. 임시 폴더 이름에는 프로세스 ID를 붙이고, Windows는 업데이트가 만든 `.old`만(`.gf-old-files`에 적은 것) 지움. 릴리스로 설치하지 않은 사본은 릴리스 페이지를 엶
│  ├─ quit.rs        종료: ⌘Q·`:quit`·창 닫기·시스템 Quit을 모아, 터미널 프로그램이나 git 작업(fetch/pull/push, clone, 브랜치 전환·삭제, 로그의 쓰기 명령)이 실행 중이면 확인. clone은 취소하고 정리한 뒤 종료. 저장소 탭 닫기의 확인은 repo_tabs.rs
│  ├─ drag.rs        브랜치·커밋을 체크아웃한 브랜치에 끌어 놓기. 행의 이동 거리는 같은 좌표계로 재고, 마우스를 놓거나 창을 벗어나는 이벤트는 전역에서 받음. 놓으면 merge·rebase·cherry-pick 메뉴(각각 기존 확인을 거침)
│  ├─ focus.rs       앞에 표시할 모달 판정, 키 라우팅, 포커스 복원, 패널 테두리
│  ├─ worktree_ops.rs  worktrees 패널의 Output 처리(열기, 열린 탭으로 전환, 제거, merge into base, update from base …)
│  ├─ branch_delete.rs 여러 ref를 골라 한 번에 삭제
│  ├─ reveal.rs      blame 등에서 커밋을 히스토리에서 찾아 선택·스크롤
│  ├─ find_in_files.rs  Find in Files(⌘⇧F) 창 열기·닫기, 탭의 저장소로 검색 실행, 고른 줄을 파일 보기로 열고 Esc로 결과에 돌아오기
│  ├─ settings.rs    설정 화면(섹션별) → 공유 설정, 서버별 HTTPS 계정(ACCOUNTS: 사용자별 토큰 보관 상태·새로 확인)과 인증 실패 시 로그인 후 재실행
│  ├─ identity.rs    커밋할 이름·이메일: 탭을 열 때(없으면 창에 돌아올 때도) 확인하고, 없으면 커밋 박스가 경고와 [ Set name & email ](`git config --global`)을 보여 줌
│  ├─ clone.rs       웰컴 화면과 open 창의 URL clone(`repos.clone_root` 또는 `~/gf-workspace` 아래에 경로 제안 → 백그라운드 clone → 탭으로 열기)
│  ├─ ui_sweep.rs    UI 테스트. ui_sweep/에 헤드리스 앱 드라이버(harness의 `Ui`)와 UI 스윕(sweeps)(§1, §8)
│  └─ regression_tests.rs, keyboard_tests.rs   실제 App으로 돌리는 회귀 테스트
├─ features/<name>/mod.rs   피처 하나 = 폴더 하나
├─ widgets/          재사용 위젯(virtual_list, pointer, reorder(끌어서 순서 바꾸기: 탭은 가로, 워크트리 카드는 세로), drag(끌기 시작만 알리는 행 래퍼), blink(진행 중 표시 깜빡임), graph_canvas, format …)
├─ theme/            색·폰트 토큰(Tokens), 모양(look.rs), 스타일 함수(style.rs), 프리셋(presets/: 팔레트와 모양의 조합)
└─ highlight/        syntect 구문 강조
```

---

## 3. 피처 템플릿

### 3.1 규칙

- 피처는 **다른 피처를 직접 건드리지 않습니다.** 피처 밖의 일(git 실행, 다른 피처 변경, 다이얼로그)은 `Output`으로 요청하고 App이 처리합니다.
- 상태가 있으면 `Feature`를 구현합니다. 상태가 없으면 `pub fn view(...)` 함수만 둡니다.
- 비동기 작업은 `Update::task(Task)`로 돌려줍니다. UI 스레드에서 git이나 파일 I/O를 하지 않습니다.

Find in Files(⌘⇧F, `:find`)는 작업 트리 전체의 파일 내용을 찾는 창입니다(`features/find_in_files`). 검색은 `git grep`(`Repository::grep`)이 하고, 입력이 150ms 멈추면 시작하며, 새 검색어·옵션·파일 마스크가 이전 검색을 취소합니다. 같은 조건의 파일 목록(`Repository::searched_files`)도 동시에 읽어, 경로가 검색어와 맞는 파일을 내용과 상관없이 맨 위 FILES 묶음에 보여 줍니다(파일 이름 일치가 폴더 이름 일치보다 위, 최대 50개, 열 수 없는 항목(디스크에서 지워진 추적 파일, 서브모듈, 폴더 링크)은 제외). FILES의 파일은 파일 보기를 처음부터 엽니다. 결과는 탭마다 보관하고 응답은 `RepoId`와 검색 세대로 확인합니다. 한 줄 안의 일치 위치는 git이 주지 않으므로 같은 조건의 Rust 정규식으로 워커에서 다시 계산하고, 정규식이 Rust 문법과 맞지 않으면 git의 `--column` 위치만 표시합니다. 고른 줄은 `code_view::Reveal`로 파일 보기를 그 줄에서 열고, 정규식이 아니면 같은 검색어를 파일 안 찾기에 넣어 그 줄의 일치를 고릅니다. 파일 보기에서 Esc를 누르면 결과 창으로 돌아갑니다(`App::find_return`). 옵션 키 ⌥⌘C/W/R은 창 안에서만 듣습니다. macOS 밖에서 AltGr로 문자를 입력하면 Ctrl+Alt로 들어오므로, 문자를 만든 입력은 ⌘⌥ 조합으로 보지 않습니다(`platform::keys::types_with_alt_gr`). 창을 다시 그리면(다시 열기, 파일 보기에서 돌아오기) 목록 위젯이 맨 위에서 시작하므로 저장해 둔 위치로 다시 스크롤하고(`State::reshown`), 새 결과가 오면 맨 위로 올립니다. 결과는 2,000줄에서 멈춥니다(`gf_git::GREP_LIMIT`).

히스토리 Find는 파일과 커밋 모드에서 같은 검색창과 목록 키를 씁니다. 파일 검색은 기준 커밋의 트리를 조회합니다. 커밋 검색은 현재 그래프 범위를 사용하며 `app/history_search.rs`가 저장소·검색 모드·범위·요청 세대를 확인합니다. 검색어, 모드, 범위를 바꿀 때 기존 커밋 조회는 취소합니다. 선택한 커밋이 화면에 로드되기 전이면 현재 범위의 이력을 늘려 그 위치를 표시합니다. 검색 규칙과 화면 예시는 [히스토리 검색 설계안](HISTORY_SEARCH.md)에 있습니다.

diff 로딩을 바꿀 때는 `features/diff_view/loading.rs`에서 요청 생성과 결과 수락 조건을 함께 확인합니다. App은 `RepoId`와 패널 역할로 결과를 전달합니다. 같은 파일을 다시 읽어도 최신 요청만 본문을 교체하며, 추가 구문 강조는 계산에 사용한 diff에만 붙입니다. `cargo test -p gf-app features::diff_view`로 응답 순서, 선택·복사, 부분 stage를 검증합니다.

파일 변경 보기(`features/code_view`)는 인라인과 좌우 비교 모두 코드·줄 번호·변경 기호를 고정폭으로 표시합니다. 추가·삭제 줄에 옅은 배경을 깔고, 짝이 맞는 교체 줄은 공통 앞뒤 문자를 뺀 구간을 더 진한 배경으로 표시합니다. 이 구간은 파일을 읽을 때 계산하며 텍스트를 검색하거나 선택하면 해당 강조가 위에 그려집니다. `GF_SHOT_DIR=<폴더> cargo test -p gf-app full_file_comparison_draws_change_blocks`로 두 형태의 렌더링을 확인할 수 있습니다.

파일 보기의 blame 열(⌥⌘B, 헤더의 Blame)은 `code_view/blame.rs`에 있습니다. 작업 트리 파일과 리비전에서만 켜지고, 스테이지 버전(git blame에 index가 없음)과 변경 비교에서는 숨깁니다. 처음 켤 때 `Output::LoadBlame`으로 앱이 탭의 저장소에서 `Repository::blame`을 돌리고, 결과는 그 열람 동안 보관해 다시 켜도 돌리지 않습니다. blame 줄 수가 읽어 둔 파일과 다르면 그사이 파일이 바뀐 것이므로 그리지 않고 다시 열라고 알립니다. 커밋 칸 그리기(`blame_view::info`)와 마우스를 올렸을 때의 설명(`blame_view::hover`)은 blame 패널과 같이 씁니다. 커밋을 누르면 파일 보기를 닫고 히스토리에서 그 커밋을 고릅니다(`jump_to_commit`).

파일 변경 보기의 드래그와 ⌘A는 표시 순서대로 줄을 선택합니다. 인라인은 삭제·추가 줄을 한 번에 선택할 수 있고, 선택 범위의 변경 기호는 ASCII `-`·`+`로 복사합니다. 좌우 비교는 활성 열에서 선택한 파일 원문을 복사하며, 변경 기호와 줄 번호는 화면에 표시합니다. 원래 줄바꿈을 사용하고, 인라인에서 개행 없이 끝난 이전 줄 뒤에 새 줄이 표시되면 두 줄 사이에 줄바꿈을 넣습니다.

충돌 해결기는 `features/conflict_view`에 있습니다. 충돌 파일을 선택하면 작업 트리 위에 창 크기에 맞춘 넓은 다이얼로그가 열립니다. 왼쪽과 오른쪽에는 양쪽 버전의 전체 파일을, 가운데에는 Git이 워킹 트리에서 자동으로 합친 문맥과 사용자가 선택한 충돌 블록의 결과를 표시합니다. 세 열은 세로 스크롤 하나(`virtual_column`)를 함께 쓰므로 어긋나지 않습니다. 가로 이동은 열마다 따로입니다. 셀은 `widgets::shift`로 코드만 옮기고 줄 번호는 고정합니다. 목록을 감싼 `pan_columns`가 포인터 아래 열의 가로 휠을 받고, 열 아래 가로 스크롤바와 위치를 맞춥니다. 충돌 블록에는 제목 행이 따로 없습니다. `Layout`은 행마다 블록 번호를 두고, 블록의 행 범위(`blocks`)를 만듭니다. 충돌 구간은 배경색으로 구분합니다. 미해결은 warning, 고른 쪽은 accent 톤입니다. Git이 충돌 없이 합친 한쪽 변경은 added(초록) 톤이고 헤더에 개수가 나옵니다. 한쪽에 줄이 없는 칸은 옅게 채웁니다. 블록 첫 행의 양옆 거터(결과 쪽)에 있는 `»`·`«`로 그쪽을 적용합니다. 이미 다른 쪽을 골랐으면 그 뒤에 덧붙이고(ours + theirs), 들어간 쪽은 `✓`로 바뀝니다. 가운데 거터에는 상태(`○`/`✓`, 클릭하면 선택), `✎` 편집, `⋯` 나머지 선택(편집·되돌리기·BASE)이 있습니다. 파일 전체를 한쪽으로 고르는 `accept <branch>`는 아래쪽에 늘 보입니다. 누르면 바로 stage하지 않고, 그쪽 파일 전체를 가운데 Result에 보여 줍니다(`FileEdit::take`). `save & stage`가 `take_side`(`git checkout --ours/--theirs` 후 stage)로 가져옵니다. 결과를 바꾸는 전체 편집과 accept는 이전 결과를 쌓아 두므로 ⌘Z나 `undo result edit`가 한 단계씩 되돌립니다. 지울 쪽(삭제)은 보여 줄 내용이 없어 바로 확인창으로 갑니다. 선택은 파일 안에서 한 줄로 기록되어 ⌘Z가 마지막 선택(전체 편집이면 그 편집)을 되돌리고 ⌘⇧Z가 다시 적용합니다. 바뀐 블록으로 이동합니다. `⋯`의 `undo`는 그 블록의 마지막 선택만 되돌립니다. 직접 편집 중에는 ⌘Z가 편집기 몫입니다. 편집기는 가운데 열 위에 겹쳐 열립니다. 블록 편집기는 그 블록 자리에, `edit result`는 맨 위부터 놓입니다. 편집기 한 줄은 비교 한 행과 높이가 같습니다. 줄이 늘면 빈 행(`Layout::with_room`, 전체 편집은 `with_tail`)을 더 확보하므로 편집기가 따로 스크롤하지 않습니다. 편집기 위의 휠은 `shift::wheel`이 받아 비교 목록을 스크롤하거나 가운데 열을 가로로 옮깁니다. 입력하면 커서가 보이도록 목록과 가운데 열이 따라갑니다. ↑/↓, PageUp/PageDown, Home/End로 목록을 스크롤합니다. 적용하거나 취소하면 같은 영역에 비교 결과가 다시 표시됩니다. 아직 해결하지 않은 블록은 Git 마커가 포함된 채 열리며 마커를 모두 제거해야 편집을 적용할 수 있습니다. `undo result edit`로 전체 편집 전의 블록별 선택으로 돌아갑니다. 블록 간 이동과 블록 안 차이 탐색은 별개입니다. 파일을 오갈 때 탭에서 초안을 보관하며, × 또는 Esc로 닫으면 작업 트리로 돌아갑니다. 직접 편집 중에는 Esc가 먼저 편집을 취소합니다. App은 저장소·경로·요청 번호가 맞을 때만 읽기 결과를 사용하고, 저장은 확인창 없이 `gf-git`의 워킹 트리·인덱스 검증과 해당 경로 stage로 이어집니다. 결과를 화면에서 보고 누르는 데다 ⌘Z로 되돌릴 수 있기 때문입니다. 미리보기가 없는 경우(블록 없는 파일의 `whole file`, 삭제 받아들이기)는 확인창을 거칩니다. 저장이 끝나면 해결기는 다음 충돌 파일을 엽니다(`on_op_done`). 남은 충돌이 없고 머지·리베이스·체리픽·리버트가 진행 중이면 `continue merge` 같은 버튼과 ⏎로 배너의 continue와 같은 작업을 실행하고 해결기를 닫습니다(`finish_label`).

### 3.2 코드 뼈대

```rust
//! 한두 문단: 이 피처가 무엇을 보여주고 무엇을 하는지.

use iced::Element;

use crate::feature::{Cx, Feature, Update};
use crate::theme::Tokens;
use crate::widgets;

#[derive(Debug, Default)]
pub struct State { /* 선택, 스크롤(ScrollPos), 접힘 … */ }

#[derive(Debug, Clone)]
pub enum Message { /* 사용자 입력 */ }

#[derive(Debug, Clone)]
pub enum Output { /* App에 요청할 것 */ }

impl Feature for State {
    type Message = Message;
    type Output = Output;

    fn update(&mut self, message: Message) -> Update<Message, Output> {
        match message { /* 상태 변경 → Update::none() / ::output(..) / ::task(..) */ }
    }

    fn view<'a>(&'a self, cx: Cx<'a>) -> Element<'a, Message> {
        let t = cx.tokens;          // 색·크기는 반드시 토큰에서
        let Some(snap) = cx.snapshot else {
            return widgets::panel_with_action(t, "TITLE".into(), space(), widgets::empty_hint(t, "loading…"));
        };
        todo!()
    }
}

#[cfg(test)]
mod tests { /* update/nav 단위 테스트 */ }
```

- update에 스냅샷이 필요하면 `update_with(msg, Option<&Snapshot>)`를 따로 둡니다(예: `history`, `sidebar`).

### 3.3 App에 연결하기 (순서대로)

1. `features/mod.rs`에 `pub mod <name>;`을 추가합니다.
2. 상태 필드를 둡니다. 저장소마다 다르면 `RepoTab`에, 앱 전체에 하나면 `App`에 둡니다.
3. `app/mod.rs`의 `Message`에 `<Name>(<name>::Message)` variant를 추가하고 `update`에서 라우팅합니다.
   - 기존 `Message::Changes(m)` arm을 그대로 복사하면 됩니다: `update` → `task.map(Message::X)` → output이 있으면 `self.on_x(o)`.
4. `app/outputs.rs`에 `on_<name>(Output)`을 만듭니다. 여기서 필요한 git 작업·다이얼로그·피처 갱신을 호출합니다. 여러 메시지에 걸쳐 진행되는 흐름은 `app/checkout.rs`처럼 해당 작업의 모듈에 모읍니다.
5. `view`(또는 `main_area`)에 배치하고 `.map(Message::X)`로 감쌉니다.
6. 키보드로 조작하는 패널이면 §5를 따릅니다.

### 3.4 저장소 탭의 내장 터미널

상태줄 오른쪽의 `▣ terminal` 토글이나 F12(macOS는 ⌘T도)로 셸을 엽니다. 기본은 메인 영역의 `Terminal` 탭이고, 하단 패널로 옮겨 두었으면 커맨드 로그 자리에 엽니다(아래 `⛶`·⇧F12 문단). ⌘T는 macOS에서만 씁니다. Windows의 Ctrl+T는 셸(readline, fzf)에 양보합니다. 판단은 `platform::keys::terminal_key`, 버튼 표시는 `platform::keys::TERMINAL`에 있습니다. WORKTREES에서 행의 `open in gf terminal`이나 `t`를 선택하면 해당 워크트리 탭으로 이동해 셸을 엽니다. 열린 탭과 셸(보이는 셸)은 재사용합니다. Settings → Tools에는 대상이 gf 내장 터미널로 표시되며 이전 설정 파일의 외부 터미널 앱 이름은 무시합니다. `:terminal`은 현재 탭의 셸을 엽니다. 같은 키를 다시 누르면 셸 패널을 숨기고 키보드를 원래 패널에 돌려줍니다. 프롬프트는 열지 않습니다(`App::hide_terminal`). 셸 패널 헤더에는 커맨드 로그 버튼을 두지 않습니다. 로그는 ⌘J나 상태줄의 `≡ log`로 엽니다. 터미널 상단 경계를 위아래로 끌어 높이를 조절하고, 두 번 클릭해 기본 높이로 복원합니다. 높이는 탭 간 공유하며 드래그를 끝낼 때 저장합니다. 셸은 다른 패널처럼 포커스를 잡습니다. 셸 패널을 클릭하거나 셸을 열면 키보드가 셸로 가고 패널에 강조 테두리가 생기며, 다른 패널의 테두리는 사라집니다. 셸 밖을 누르면 포커스가 다시 그쪽으로 갑니다(`App::terminal_has_focus`, `widgets::press`). History의 Find는 패널 안의 입력이라 셸을 막지 않습니다. 셸이 포커스를 가진 동안에는 셸에서 브랜치를 바꿔도 Find가 입력을 가져가지 않습니다. 화면 전체를 덮는 창(다이얼로그, 메뉴, 설정, 충돌 해결기 등)이 열려 있으면 셸은 입력을 받지 않습니다(`App::terminal_accepts_input`). 셸은 처음 열 때 해당 탭의 워크트리(베어 저장소는 Git 디렉터리)에서 시작합니다. 패널을 숨기거나 탭을 바꾸면 세션을 유지하고, 탭을 닫으면 PTY를 정리합니다.

터미널 패널은 VS Code 터미널을 따릅니다. 셸이 둘 이상이면 셸 오른쪽에 목록(`terminal/list.rs`)이 나타나고, 하나뿐이면 목록 없이 패널 제목에 그 셸의 이름을 적습니다(`TERMINAL · zsh`, VS Code의 `tabs.hideCondition: singleTerminal`). 목록은 숨기지 않고 좁힐 수 있습니다. 목록이 있을 때 패널 헤더 맨 앞의 `›`가 목록을 5칸(`list::NARROW_COLUMNS`)으로 좁히고, `‹`가 되돌립니다. 좁힌 줄에는 그룹 트리, 상태 표시(`❯ ● ? ✓`), 그리고 새 출력 `•`(없으면 저장소 밖 `≠`)만 남습니다. 그래서 숨은 셸의 권한 대기나 새 출력은 계속 보입니다. 이름과 툴팁 내용은 줄에 마우스를 올리면 보이고(`list::narrow_hint`), 분할·닫기 버튼은 헤더나 우클릭 메뉴를 씁니다. 완전히 숨기지 않는 이유가 이것입니다. 좁힌 상태는 `settings.toml`의 `[appearance] terminal_list_narrow`에 저장하고 모든 탭이 공유합니다. 새 셸의 시작 크기도 이 폭을 뺍니다(`Launch::narrow_list`). 목록은 셸마다 한 줄이고, 많으면 스크롤합니다. 이름은 실행 중인 프로그램, 없으면 셸 프로그램 이름입니다(VS Code의 `${process}`). 앞의 표시는 `❯`(프롬프트에서 대기), `●`(프로그램 실행 중, Windows처럼 알 수 없으면 흐린 `●`), `✕`(셸 종료, 0이 아니면 빨강과 `zsh · exit 3`)입니다. 셸이 정한 타이틀(OSC 0/2, 보통 폴더)은 줄에 마우스를 올리면 보입니다. 줄을 클릭하면 그 셸을 보여 주고, 줄 끝의 `×`는 그 셸을 닫습니다. 줄을 오른쪽 클릭하면 그 셸의 메뉴가 뜹니다. 보이지 않는 셸이면 show·clear·close, 보이는 셸이면 clear·redraw·close입니다(`terminals::shell_list_menu`). 패널 헤더의 `[ + ⌘⇧T ]`(Windows는 Ctrl+Shift+T)로 같은 폴더에서 셸을 하나 더 열고, 그 옆 `×`는 보이는 셸을 닫습니다. 맨 앞의 `↻`(우클릭 메뉴의 redraw)는 패널 높이를 그대로 둔 채 셸 안의 프로그램이 화면 전체를 다시 그리게 합니다. Claude Code·Codex 같은 TUI의 화면이 어긋났을 때 씁니다. 격자는 그대로 두고 PTY에만 한 줄 작은 크기를 알렸다가 0.1초 뒤 원래 크기를 다시 알립니다(`BackendCommand::RedrawStart`/`RedrawEnd`). 같은 크기의 SIGWINCH만 보내면 Node 기반 프로그램은 크기가 바뀌지 않았다고 보고 다시 그리지 않기 때문입니다. ⌘⇧↑/↓로 위·아래 셸로 옮깁니다. 이 키들은 셸에 포커스가 있어도 gf가 받습니다(`platform::keys::terminal_key`). ⌘⇧T는 키 반복을 무시해서, 누르고 있어도 셸은 하나만 열립니다(`Shortcut::repeats`). ⌘⇧↑/↓는 누르고 있으면 계속 옮깁니다. 탭당 셸 개수에는 상한을 두지 않습니다.

셸은 VS Code의 터미널 그룹처럼 좌우로 나눌 수 있습니다. ⌘\(Windows는 VS Code처럼 Ctrl+Shift+5. Git Bash에서 Ctrl+\는 SIGQUIT이라 피함), 패널 헤더의 `◫`, 목록 줄의 `◫`, 셸 우클릭 메뉴의 split이 그 셸 오른쪽에 새 셸을 엽니다. 새 셸은 원래 셸의 현재 폴더에서 시작합니다(VS Code의 `splitCwd: inherited`). 폴더를 모르거나(Windows) 그 폴더가 없어졌으면 탭의 워크트리에서 시작합니다. 어디서 시작하든 셸의 `root`는 탭의 워크트리라서 제목의 폴더 표시와 `≠` 판정은 그대로입니다. 나뉜 셸들은 한 그룹(`Session::group`, 처음 셸의 id)이고 `State::sessions`에서 붙어 있으며, 그 순서가 왼쪽부터의 배치입니다. 새 셸은 나눈 셸 바로 뒤에 들어가고 그룹의 폭은 모두 같아집니다. 목록은 그룹을 `┌ ├ └`로 묶어 그립니다(`list::tree`). 목록에서 줄을 고르거나 ⌘⇧↑/↓로 옮기면 그 셸의 그룹 전체가 보입니다. ⌘⇧T로 연 셸은 그룹 없이 혼자 섭니다. 키보드는 고른 셸(`selected`) 하나가 받습니다. 다른 셸을 클릭하거나(`widgets::press::on_press_first`로 `Select`) ⌘⌥←/→(Windows는 Windows Terminal처럼 Alt+←/→)로 옮기며, 끝에서 처음으로 돌아갑니다(`State::step_pane`). 우클릭 메뉴는 클릭한 셸에 대한 것이고, 메뉴를 열면 그 셸이 키보드를 받습니다(`Message::Menu(id)`). 셸 사이 경계(`widgets::splitter`)를 끌어 폭을 나누고, 두 번 클릭하면 같은 폭으로 돌아갑니다. 폭은 `FillPortion` 비율(`Session::share`)이고, 끄는 동안 양쪽 모두 12칸(`MIN_PANE_COLS`)보다 좁아지지 않습니다(`resized_shares`). 셸을 닫으면 같은 그룹의 오른쪽, 없으면 왼쪽 셸이 키보드를 받고 남은 셸이 폭을 나눠 가집니다. 보이는 그룹의 셸은 모두 그리기용 화면 복사본을 유지하고, 출력을 프레임 간격(`pace::SHOWN`)으로 받으며, `•` 표시를 붙이지 않습니다(`State::beside`). 그 밖의 셸은 전처럼 복사본을 버립니다. 새 셸은 나뉜 뒤의 폭으로 시작합니다(`State::next_layout`가 그룹 폭을 셸 수로 나눔). 분할 상태는 저장하지 않습니다(셸 자체를 저장하지 않으므로). 위아래 분할, 끌어서 그룹 옮기기, Unsplit/Join은 아직 없습니다.

닫을 때는 목록의 상태가 아니라 그 순간의 PTY를 다시 읽습니다(`Session::current_job`). 출력 없이 막 시작한 프로그램은 목록에 아직 안 잡혔을 수 있기 때문입니다. 셸이 프롬프트에서 대기 중일 때만 바로 닫고, 프로그램이 실행 중이거나 알 수 없으면(Windows의 ConPTY는 foreground를 알려 주지 않습니다) `Confirm::delete`로 먼저 묻습니다. 셸이 스스로 끝나면(`exit`, ⌃D) 종료 코드와 상관없이 그 줄이 사라지고, 마지막 셸이면 패널을 닫고 원래 패널로 돌아갑니다(`exit`는 직전 명령의 실패 코드를 그대로 돌려주므로 코드로 가르지 않습니다). 포커스는 끝난 셸이 키를 받고 있었을 때만 옮깁니다. 보이지 않는 셸이나 다른 입력칸(History Find 등)을 쓰는 중에 끝난 셸은 포커스를 건드리지 않습니다(`shell_exits_leave_history_find_focused`). 셸을 시작하지 못하면 그 이유와 `Retry`를 보여 줍니다. 실행 중인 프로그램은 PTY의 foreground 프로세스 그룹(`tcgetpgrp`)으로 알아내고(`vendor/iced_term`의 `Foreground`), 출력이 올 때와 출력 뒤 2초 동안 0.4초마다 다시 확인합니다(소리 없이 시작한 프로그램도 잡히게). 보이지 않는 셸에 새 출력이 오면 이름을 강조하고 끝에 `•`를 붙이며, 그 셸을 열면 지웁니다. 셸이 하나일 때 패널 제목은 셸의 현재 폴더도 보여 줍니다(`─ TERMINAL · zsh · crates/gf-app`, 저장소 맨 위에서는 저장소 이름). 그 폴더가 탭의 저장소 밖이면 `≠ ~/x (other repo)`나 `≠ ~/x (no repo)`를 `warning` 색으로 그립니다. 서브모듈이나 안에 둔 다른 worktree처럼 저장소 안이라도 아래에 `.git`이 있으면 다른 저장소로 봅니다(거기서 친 `git`은 탭의 저장소에 적용되지 않으므로). 셸이 여러 개면 목록의 그 줄 이름 뒤에 `≠`를 붙이고 툴팁에 폴더를 보여 줍니다. 폴더는 셸이 foreground일 때 출력이 오면 셸 pid로 읽습니다(`Terminal::cwd`, macOS `proc_pidinfo`, Linux `/proc/<pid>/cwd`). 폴더가 바뀌면 `.git`을 찾는 판정(`terminal::locate`)을 `spawn_blocking`으로 돌리고, 답이 오기 전에 셸이 또 옮겼으면 그 답은 버립니다. Windows는 셸의 폴더를 알 수 없어 표시하지 않습니다(`the_terminal_title_follows_the_shell_out_of_the_repository`).

새 셸은 지금 보이는 셸의 크기로 시작합니다(목록이 새로 생기면 그 폭을 뺍니다, `BackendSettings::layout`). iced_term 위젯은 이벤트를 받을 때 크기를 알리므로, 이렇게 하지 않으면 셸과 바로 실행한 프로그램(pager 등)이 80×50 기준으로 그려집니다. 위젯 크기를 아직 모를 때 글꼴만 바뀌면 격자를 줄이지 않습니다(전에는 기본 80×50px을 글자 크기로 나눠 11칸×3줄이 되어 프롬프트가 뭉개졌습니다). 칸 수와 그리기는 반올림하지 않은 글자 폭(예: 7.83px)으로 계산해 글자와 칸이 끝까지 맞습니다. 크기가 그대로면 PTY에 다시 알리지 않습니다. 크기가 바뀌었는지는 위젯 상태가 아니라 셸이 마지막으로 맞춘 크기(`Terminal::layout_size`)와 비교해 판단합니다. iced는 다른 탭이나 다른 셸의 터미널이 같은 자리에 오면 위젯 상태를 그대로 넘겨주므로, 위젯 상태로만 비교하면 다른 탭에서 바꾼 높이를 놓칩니다. 이 경우 셸의 마지막 줄이 패널 밖으로 넘쳐 상태줄을 덮었습니다(`a_shell_takes_the_height_set_in_another_tab_when_shown`).

외부 에디터 연동은 GitHub Desktop의 External editor를 따릅니다(`app/editor.rs`, `platform/editors.rs`). 시작할 때 백그라운드에서 설치된 에디터를 찾습니다. macOS는 `/Applications`·`~/Applications`(JetBrains Toolbox, Setapp 포함)의 `.app`을 읽어 `Info.plist`의 번들 ID로, Windows는 레지스트리 Uninstall 항목의 `DisplayName`·`Publisher`로 알아보고 실행 파일 위치를 `InstallLocation`·`DisplayIcon`·`UninstallString`에서 얻습니다. 목록 순서(VS Code, Cursor, Zed, Windsurf, JetBrains …)가 우선순위이고, 아무것도 고르지 않으면(`[editor] app = ""`) 처음 찾은 에디터를 씁니다. Settings → TOOLS → OPEN IN의 `editor`는 드롭다운입니다(`[ Visual Studio Code ▾ ]`, `widgets::dropdown`). 목록은 `automatic`, 찾은 에디터마다 한 줄(오른쪽에 경로), `custom command…` 순이고, 고르면 바로 저장합니다(`App::on_editor_setting`). `custom command…`는 명령 입력 대화상자를 띄웁니다. 명령에서는 `%TARGET_PATH%`가 경로로 바뀌고, 없으면 경로를 맨 뒤에 붙입니다. 드롭다운을 열 때마다 에디터를 다시 찾습니다. 에디터의 위치는 설정 화면에 늘 보이지 않습니다. 드롭다운의 `change location…`(오른쪽에 지금 위치)으로 다른 위치를 줄 수 있고(`[editor] path`), 직접 준 위치일 때만 editor 줄 아래에 `at <경로>`로 보입니다. 경로는 저장 전에 있는지 확인합니다. gf가 찾지 못한 알려진 에디터도 이렇게 위치를 주면 씁니다(목록에서 고른 이름과 대소문자까지 같을 때만 그 에디터로 봅니다. `cursor`는 명령, `Cursor`는 에디터). 경로는 그 에디터의 것이라, 다른 에디터를 고르면 지웁니다. `automatic`에서 경로를 주면 그때의 에디터로 고정합니다. `:editor <이름|명령|auto>`도 같은 설정을 바꿉니다. ⌘⇧A(GitHub Desktop과 같은 키, Settings → KEYS에서 옮길 수 있음)는 현재 탭의 작업 트리를, 변경 파일·diff 파일 메뉴의 `x`는 그 파일을, WORKTREES의 `x`는 그 트리를 엽니다. 메뉴 항목은 `context_menu::OPEN_IN_EDITOR`로 만들고, 메뉴를 열 때 `App::name_editor_items`가 에디터 이름을 넣습니다("open in Zed"). macOS는 `open -a <앱>`으로, Windows는 실행 파일을 직접 실행합니다. 열기에 실패하거나 에디터가 없으면 GitHub Desktop처럼 설정으로 보냅니다. gf는 Settings → TOOLS를 열고 드롭다운을 펼친 채, 그 위에 이유를 빨간 줄로 보여 줍니다(`App::show_editor_setting`). 드롭다운 목록은 오버레이라서 UI 테스트의 `click`이 글자를 찾지 못합니다. 테스트에서는 `settings_view::Message::PickEditor`를 직접 보냅니다. 예전 `[worktrees] editor`는 읽을 때 `[editor] app`으로 옮기고, 예전 기본값 `code`는 '고르지 않음'으로 봅니다.

터미널은 기본으로 메인 영역의 `Terminal` 탭에 열립니다(`[appearance] terminal_in_tab`의 기본값 `true`, 키가 없는 설정 파일도 같음). 이 값이 저장된 뒤로는 사용자가 마지막으로 옮긴 자리를 따릅니다. 터미널 헤더의 확대 버튼(`⛶`) 또는 ⇧F12는 하단 패널의 셸 목록을 메인 영역의 `Working Tree` 오른쪽 `Terminal` 탭으로 옮기고 바로 선택합니다. 복원 버튼(`❐`) 또는 ⇧F12로 하단 패널에 되돌립니다. 배치는 모든 저장소 탭이 함께 씁니다. 한 탭에서 옮기면 `settings.toml`의 `[appearance] terminal_in_tab`에 저장하고, 다른 탭도 따라갑니다(`App::set_terminal_mode`, `terminal::State::set_mode`). 다른 탭에서 보이던 터미널은 새 위치로 옮겨 갑니다. 메인 영역의 `Terminal` 탭 뒤에 남아 있던 터미널은 패널로 돌아갈 때 숨깁니다. 사용자가 보던 화면을 덮지 않기 위해서이고, 셸은 계속 실행되며 F12로 다시 엽니다. 터미널을 연 적 없는 탭은 F12를 누르면 저장된 위치에 엽니다. `History`나 `Working Tree`를 선택하면 터미널 탭은 뒤에 남고 셸은 계속 실행됩니다. F12(macOS에서는 ⌘T도)로 터미널 탭을 표시하거나 직전 Git 화면으로 돌아갑니다. 옮길 때 셸을 다시 시작하지 않으며, PTY 크기는 표시 영역에 맞춥니다. 마지막 셸이 종료되면 터미널 탭도 사라집니다.

셸 안의 키는 macOS 터미널(Terminal.app, iTerm2) 관례를 따릅니다(`vendor/iced_term/src/bindings.rs`). ⌘C/⌘V는 복사·붙여넣기, ⌘K는 스크롤백과 커서 줄 위의 화면을 지우고 프롬프트 줄을 맨 위로 올립니다(셸에 아무것도 보내지 않고, 전체 화면 프로그램에서는 스크롤백만 지웁니다). Windows에서는 Windows Terminal처럼 Ctrl+Shift+C/V/K가 복사·붙여넣기·지우기이고, Ctrl+C/V/K는 셸에 제어 문자(`^C` 인터럽트 등)로 갑니다. 메뉴와 도움말의 문구는 `platform::keys::TERMINAL_COPY`/`TERMINAL_PASTE`/`TERMINAL_CLEAR`/`TERMINAL_MOVEMENT`에서 가져옵니다. ⇧Enter는 Enter(`CR`)와 다르게 `ESC CR`을 보내고, 프로그램이 kitty 키보드 프로토콜을 켜면 `CSI 13;2u`를 보냅니다. 이 프로토콜 요청을 받도록 Alacritty 설정의 `kitty_keyboard`를 켭니다(기본값 false면 요청을 무시합니다). 지금 kitty 형식으로 보내는 키는 ⇧Enter뿐이고 나머지는 기존 시퀀스를 보냅니다. ⌘←/→는 줄 처음·끝(`^A`/`^E`), ⌘⌫는 줄 지우기(`^U`), ⌥←/→는 단어 이동(`ESC b`/`ESC f`), ⌥⌦는 다음 단어 지우기(`ESC d`), Ctrl+화살표는 `CSI 1;5x`입니다. 매핑에 없는 ⌘ 조합은 셸에 글자를 넣지 않고 gf에 넘깁니다. ⌥+글자는 기본으로 자판의 문자(`∫`)를 넣고, Settings → TOOLS → TERMINAL의 `option key`를 켜면(`terminal.option_as_meta`) Meta로 `ESC`+키를 보냅니다(한글 입력기에서도 키 위치로). 셸을 오른쪽 클릭하면 copy(선택이 있을 때)·paste·clear·redraw 메뉴가 뜹니다. 마우스를 직접 받는 프로그램(vim, htop)이 실행 중이면 메뉴를 띄우지 않습니다. 테스트는 `shell_keys_paste_and_the_right_click_menu`가 키마다 셸로 가는 바이트를 확인합니다.

`RepoTab`이 터미널 상태(셸 목록)를 소유하고, App은 세션 ID로 출력과 종료 이벤트를 해당 셸에 전달합니다. 셸마다 보관하는 스크롤백은 Settings → TOOLS → TERMINAL의 `scrollback`(`settings.toml`의 `[terminal] scrollback`, 기본 1000줄, 100~100,000)으로 정합니다. 바꾸면 열린 셸에도 바로 적용하고, 줄이면 오래된 줄부터 버립니다(`Terminal::set_scrollback`). 파일에 범위 밖 값이 있으면 `TerminalSettings::scrollback_lines`가 범위 안으로 맞춥니다. iced_term은 그리기용으로 지금 보이는 화면의 셀만 복사해 둡니다(`RenderableContent`, 줄 수 × 칸 수). 스크롤백 크기와 상관없이 키 입력과 출력마다 드는 복사량이 같습니다. 위치는 원래 grid의 좌표를 그대로 써서 스크롤한 상태에서도 선택·링크 범위와 맞습니다. 링크를 열 때는 이 복사본이 아니라 원래 grid에서 URL을 다시 찾으므로, 화면 밖으로 이어진 줄도 읽습니다. 보이지 않는 셸은 이 복사본을 버리고(`Terminal::release_snapshot`), 다시 보일 때 바로 새로 복사합니다(`Terminal::refresh`). 셸이 끝나거나 닫혀 채널이 닫히면 구독 스트림도 끝납니다(panic하거나 계속 돌지 않음). 셸 출력의 `Wakeup`은 App에 바로 넘기지 않고 구독 스트림에서 합칩니다(`terminal/pace.rs`). iced는 메시지마다 창 전체를 다시 만들고 그리므로, 출력이 많은 프로그램(에이전트, 빌드)이 보내는 초당 수백 개의 `Wakeup`을 그대로 넘기면 셸을 숨겨도 초당 ~90번 다시 그렸습니다(CPU 22%). 첫 `Wakeup`은 바로 보내고(타이핑이 늦지 않게), 그 뒤로 간격 안에 온 것은 간격이 지나면 하나로 보냅니다. 간격은 앞 탭에서 보이는 셸이 한 프레임(16ms), 나머지 셸은 0.5초입니다(`App::pace_shells`가 메시지마다 `terminal::State::pace`로 정함). 숨은 셸에 필요한 건 출력 표시(`•`)와 실행 중인 프로그램 확인뿐이라 0.5초면 됩니다. 다른 이벤트(제목, 종료, OSC 52 복사, 프로그램에 보내는 응답)는 기다리던 `Wakeup` 뒤에 바로 보냅니다. 보이는 셸의 `Wakeup`은 받은 메시지에서 바로 그립니다(`PaintTerminal`을 기다려 한 번 더 다시 그리지 않음). 수정 전후 바이너리로 같은 작업을 3번씩 잰 결과(M5, 120Hz, 창 1280×852): 색 있는 화면을 9초간 다시 그리는 작업에서 셸이 보일 때 초당 재빌드 116→55번(gf CPU 20→16%), 숨겼을 때 102→4.5번(18→2.9%)입니다. 3만 줄 출력은 2.29초→0.28초로 끝납니다. 전에는 iced_term이 `Wakeup`을 `blocking_send`로 크기 100인 채널에 넣는데 App이 메시지 하나씩 받아 가서, 채널이 차면 PTY 읽기가 멈췄기 때문입니다(지금은 스트림이 바로 비웁니다). 셸을 닫으면 alacritty는 PTY 읽기를 멈춘 뒤 셸이 끝나기를 기다립니다. 그런데 macOS에서는 읽히지 않은 출력이 남은 셸이 tty가 비워지기를 기다리며 종료하지 못합니다(bash가 `E` 상태로 멈춤). 그래서 닫을 때 PTY 마스터의 복사본을 별도 스레드에서 끝까지 읽어 버립니다(`Watch::drain_on_close`, `closing_a_running_shell_ends_its_event_stream`). 휠과 트랙패드는 같은 방향으로 스크롤합니다. 셸 오른쪽의 스크롤 막대(`terminal/scrollbar.rs`)가 출력 기록에서 지금 보는 위치를 보여 줍니다. 막대를 끌거나 빈 곳을 클릭해 이동합니다. 기록이 없을 때(새 셸, 전체 화면 프로그램)는 빈칸으로 자리만 지켜 셸 폭과 PTY 크기를 유지합니다. 마우스 보고를 켠 대화형 프로그램에는 포인터가 놓인 셀의 휠 이벤트를 보내고, 일반 셸에서는 출력 기록을 이동합니다. 셸에 포커스가 없을 때도 포인터가 놓인 셀을 따라가서, 셸에 포커스를 주는 클릭도 실제로 클릭한 셀로 보고합니다. 전에는 포커스가 있을 때 마지막으로 지난 셀로 보고해서, 마우스를 받는 프로그램(Claude Code)이 그 셀부터 클릭한 곳까지를 드래그 선택으로 보고 선택한 글을 클립보드에 덮어썼습니다(gf에서 복사한 글 대신 화면 조각이 붙여넣어짐). 드래그는 프로그램이 드래그(1002)나 모든 움직임(1003) 보고를 켰을 때 프로그램에 보내고, 클릭만(1000) 켰을 때는 보내지 않으며 셸 자체 선택도 늘리지 않습니다(`handle_pointer_event`, `the_focusing_click_is_reported_where_it_lands`). ⌘C·⌘V·Ctrl 단축키는 입력된 글자가 아니라 키 위치로 찾으므로 한글 입력 중에도 동작하고, 셸이 처리한 ⌘C는 diff 복사(전역 ⌘C)로 넘어가지 않습니다. 이 처리는 `vendor/iced_term`의 0.8.0 패치에 있습니다. 셸의 파일·ref 변경은 기존 저장소 감시기가 반영합니다. gf 버튼으로 실행한 작업은 기존 커맨드 로그와 undo 경로를 사용하며, 셸이 직접 실행한 명령은 셸 기록에 남습니다.

셸에서 AI 에이전트(Claude Code·Codex·GitHub Copilot CLI)가 돌고 그 에이전트에 gf의 hook이 설치돼 있으면(Settings → AGENTS), 셸 목록과 제목이 에이전트를 따릅니다([AI_INTEGRATION.md](AI_INTEGRATION.md) §4). gf는 셸마다 `GF_AGENT_SOCKET`·`GF_TERMINAL_ID`를 넣고, hook 이벤트를 그 셸의 `agent`(`gf_agent::Session`)에 넘깁니다(`App::on_agent_event`, `State::agent_event`). 이름은 첫 글자를 대문자로 쓴 제공자 키(`Claude ·2`: 실행 중인 서브 에이전트 2개), 표시는 카드와 같은 `◐` 작업 중(깜빡임)·`?` 권한 대기(warning)·`○` 프롬프트 대기·`✓` 안 본 완료이고(`list::agent_state`로 고른 `AgentState`를 `agent_glyph`가 그림), 툴팁에 지금 도구와 서브 에이전트를 줄마다 보여 줍니다. 셸이 하나면 제목이 `TERMINAL · Claude · asks to run Bash rm x`가 됩니다. 권한을 기다리는 에이전트가 있는 탭은 이름 앞에 `?`가 붙습니다(`State::asking`). 셸이 프롬프트로 돌아오거나 `SessionEnd`가 오면 에이전트 상태를 지웁니다. 사용자가 Esc로 턴을 멈추면 에이전트가 턴 종료 hook을 보내지 않으므로, 작업 중인 에이전트가 hook도 화면 출력도 없이 10초(`AGENT_QUIET`) 지나면 프롬프트 대기로 돌립니다(`State::end_quiet_turns`, 작업 중인 에이전트가 있을 때만 2초마다 확인). 일하는 동안에는 스피너·경과 시간이 매초 화면을 바꾸므로 긴 도구 실행과 구분됩니다. 같은 턴의 이벤트가 다시 오면 작업 중으로 돌아갑니다. 메인 턴이 끝난 뒤에도 백그라운드 서브 에이전트가 돌고 있으면 메인 에이전트는 작업 중으로 남고(`Session::after_turn`), 그 사이 조용한 한도는 90초(`AGENT_QUIET_SUBAGENTS`)입니다. 한도가 지나 대기로 돌아간 뒤에도 서브 에이전트의 이벤트가 다시 오면 작업 중으로 돌아가고, 마지막 서브 에이전트가 멈추면 숨은 셸에 "끝남" 표시가 붙습니다. `Interrupt`·`StopFailure` 같은 턴 중단(`EventKind::TurnAborted`)은 서브 에이전트의 `SubagentStop` 없이 오므로 실행 중 표시를 모두 지웁니다. 에이전트가 막 시작했거나 `/clear`로 새 세션이 시작된 것은 턴 종료로 세지 않습니다. 같은 에이전트는 WORKTREES 카드에도 나옵니다: 일하는 트리의 카드에 에이전트 줄이 하나 더 생기고(에이전트가 있는 동안은 목록의 모든 카드가 한 줄 커짐, `State::row_height`), 권한 대기·작업 중·안 본 완료면 테두리가 생깁니다(`features/worktrees/agents.rs`, `style::card_button`의 `mark`). `a`가 그 셸로 갑니다. 턴이 무엇을 바꿨는지는 셸의 `Turn`(프롬프트와 답 때의 작업 트리 tree)이 들고, `v`가 `DiffSource::Turn`으로 보여 줍니다([AI_INTEGRATION.md](AI_INTEGRATION.md) §9).

셸이 bracketed paste 모드를 요청하면 클립보드 텍스트를 붙여넣기 시작·종료 시퀀스로 감싸 PTY에 전달합니다. 복사는 Alacritty의 선택 영역을 사용해 실제 줄바꿈과 결합 문자를 보존합니다. 선택한 텍스트가 있을 때만 클립보드를 갱신합니다. 셸 안의 프로그램이 OSC 52로 복사를 요청하면(`ESC ] 52 ; c ; <base64> BEL`) 그 텍스트를 시스템 클립보드에 씁니다(`terminal::copy_request`). Claude Code는 마우스로 고른 출력을 이 방법으로 복사하면서 `pbcopy`도 기다리지 않고 띄우므로, 이 요청을 버리면 `pbcopy`가 끝나기 전에 누른 ⌘V가 이전 클립보드 내용을 붙여 넣습니다. 지금 화면에 보이는 셸의 요청만 받고, 숨은 셸의 요청과 선택 버퍼(`p`·`s`)는 무시합니다. 프로그램이 클립보드를 읽어 가는 요청(`52;c;?`)은 Alacritty 기본값(`Osc52::OnlyCopy`)대로 받지 않습니다(`programs_may_copy_to_the_clipboard_but_not_read_it`).

---

## 4. UI 규칙 (위반 시 리뷰 반려)

저장소 화면 배치(`app/layout.rs`)는 아래 기준을 따릅니다.

- History는 표시할 diff나 blame이 없으면 메인 영역 전체를 씁니다. 상세 영역을 열면 기본 비율은 목록 60%, 상세 40%이고 저장된 비율이 있으면 그 값을 우선합니다. 가로 구분선을 두 번 클릭하면 기본값으로 돌아갑니다. 첫 선택 뒤에는 줄어든 목록의 실제 높이로 선택 행을 다시 표시합니다.
- 창이 좁아지면 Refs/Worktrees와 파일 목록의 표시 폭을 제한합니다(`Splitters::column_limits`). 글꼴 크기와 두 패널의 최소 폭을 고려해 diff에 가능한 한 창 너비의 절반 또는 64글자 너비 중 작은 쪽을 남깁니다. 창 크기만 바꿀 때 저장한 폭과 사이드바 열림 상태는 유지합니다.
- diff 헤더 한 줄에 경로, 추가·삭제 수, 파일 이동과 보기 도구를 둡니다. 선택한 텍스트가 있으면 같은 높이에서 복사·부분 스테이징 도구를 보여 줍니다. 이름 변경과 모드 변경 등은 본문에 별도로 남깁니다.
- 워크트리 패널은 메인 워크트리 카드를 맨 위에 고정하고, 연결된 워크트리는 구분선 아래 목록으로 나눕니다. 목록만 스크롤되고, 드래그와 ⇧↑/⇧↓는 연결된 카드끼리만 됩니다. 메인이 base라는 오해를 주지 않도록 트리 선으로 잇지 않습니다. 새 워크트리 폴더(`worktrees_home`) 밖에 있는 워크트리만 둘째 줄 끝에 경로를 보여 줍니다. 이 폴더는 메인 트리 옆의 `<repo>-worktrees`입니다. 서브모듈은 부모 저장소에 추적되지 않는 파일로 잡히지 않도록 가장 바깥 부모 옆의 `<parent>-<서브모듈 경로>-worktrees`를 씁니다.
- New worktree 창에서 새 브랜치의 시작점은 `HEAD`와 `another branch` 중에 고릅니다. 어느 브랜치에 있든 기본값은 `HEAD`입니다. `another branch`를 고르면 로컬·원격 브랜치 목록이 열리고, 입력하면 좁혀집니다(base가 맨 위). 원격 브랜치에서 시작하면 `--no-track`으로 만들어 push가 그 브랜치로 가지 않게 합니다. 이미 있는 브랜치가 적힌 상태에서도 시작점을 고를 수 있습니다. 시작점은 새 브랜치에만 뜻이 있으므로, 고르면 이름 칸을 비우고 새 이름을 받습니다. 선택지에 딸린 입력칸은 `Dialog::for_option`으로 만듭니다.
- REFS의 브랜치 행 오른쪽 끝에는 WORKTREES 탭과 같은 `⌂` 버튼이 있습니다(`widgets/trailing.rs`). 워크트리가 있는 브랜치는 현재 브랜치까지 항상 브랜치 색으로 보이고, 누르면 패널이 WORKTREES 탭으로 바뀌면서 카드를 클릭한 것처럼 그 워크트리의 저장소 탭으로 갑니다(없으면 새로 열고, 현재 브랜치면 자기 카드만 보여 줍니다. 더블클릭의 두 번째 누름은 바뀐 화면의 카드에 떨어지므로 무시합니다). 나머지는 마우스를 올리거나 선택한 행에만 흐리게 보이고, 누르면 그 브랜치를 채운 New worktree 창을 엽니다(새 이름을 적으면 `HEAD`가 아니라 그 브랜치에서 시작). 가로로 스크롤해도 보이는 오른쪽 끝에 머뭅니다. 마우스 올림은 위젯 안에서만 처리하고 메시지를 보내지 않습니다.
- 연결된 워크트리의 탭에서 브랜치를 떠날 때(다른 브랜치로 전환, 새 브랜치를 만들며 전환, 커밋 체크아웃)는 변경이 없어도 한 번 묻습니다(`App::leaves_worktree_branch`). "don't ask again" 키는 `checkout`과 별개인 `worktree-checkout`입니다. 새 브랜치 확인은 전환하지 않고 만드는 선택지가 있어 항상 묻습니다(`Confirm::always`). base 전환 확인과 변경 처리(stash·가져가기) 확인은 이미 묻는 창이므로 창을 더 띄우지 않습니다. 메인 워크트리와 detached HEAD는 해당하지 않습니다.
- 워크트리 카드는 이름·상태, 변경·겹침 경고, 기준 브랜치와의 차이를 세 줄로 보여 줍니다. 선택한 카드와 기준 브랜치 카드는 셋째 줄에 원격 동기화 상태와 최근 커밋을 보여 줍니다. 셋째 줄에 마우스를 올리면 상세 정보를 볼 수 있습니다. 에이전트가 있으면 모든 카드에 한 줄을 더 확보해 목록과 드래그 위치를 맞춥니다.

1. **모양은 Look이 정합니다** (PLAN.md §4-1)
   - 테마는 색 구성과 모양(`theme::Look`)의 조합입니다. 기본 테마 Studio는 시스템 밝기를 따르며 Studio Dark, Studio Light와 함께 `Look::STUDIO`(Inter 글꼴, 선 아이콘, 회색 컨트롤)를 씁니다. Mono 계열(예전 이름 Modern, 코드와 설정 키는 `modern*`)은 `Look::MODERN`(고정폭 글꼴, 둥근 모서리, 옅게 채운 버튼, 알약 배지, 선 아이콘)을 씁니다. Classic 계열은 `Look::TERMINAL`(직각, 그림자 없음, `[ OK ]` 버튼)을 씁니다.
   - 피처 코드는 글꼴·모서리·그림자·괄호를 직접 정하지 않습니다.
     - 글자는 `widgets::mono` / `dim` / `colored`로 씁니다. 이 글자들은 Look에 따라 고정폭이거나 Inter(`theme/font.rs`, 파일은 `assets/fonts/`)이므로 **공백으로 열을 맞추지 않습니다**. 코드·해시·줄 번호·명령 출력처럼 항상 고정폭이어야 하는 글자는 `widgets::code`를 씁니다. 입력창에는 `.font(widgets::text_font(t))`를 붙입니다. 글자를 폭에 맞춰 자를 때는 평균이 아니라 실제 글자 폭 `t.letter_cols(c)`로 재고(`format::truncate_measured`), 문자 아이콘 하나가 들어갈 칸은 `t.glyph_width()`로 잡습니다.
     - 아이콘은 터미널 모양의 문자로 적고(`⇣ pull`, `▾`) `widgets::label`(버튼 문구) / `icon_text`(이름이 든 글자, `⎇ main`) / `glyph`(문자 하나)로 그립니다. Mono와 Studio에서는 `widgets/icon.rs`의 선 아이콘으로 바뀌고, 표에 없는 문자는 그대로 나옵니다.
     - 버튼 문구는 Studio에서 첫 글자가 대문자가 됩니다(`t.action()`). 브랜치·서버처럼 **이름으로 시작하는 버튼은 `widgets::named_button`**을 써서 원문을 지킵니다.
     - 여백은 `t.pad(y, x)`로 줍니다. 인자는 터미널 모양의 값이고 Look이 여유를 더합니다. 창·다이얼로그 제목은 `widgets::window_title`, 다이얼로그 본문 줄은 `widgets::box_line`을 씁니다.
     - 패널·섹션 제목은 대문자로 적고 `widgets::panel_title`에 넘깁니다(`widgets::panel*`은 자동). 장식 없는 제목은 `t.title()`을 씁니다. 목록 행 높이는 `t.row(배율)`로 정해 modern에서 넉넉해지게 합니다.
     - 글자와 글자 사이 간격은 `.spacing(t.gap(6.0))`으로 줍니다. 터미널 모양에서는 공백 한 칸이던 자리가 가변폭 글꼴에서 붙어 보이지 않게 Look이 더합니다. 높이가 정해진 행은 `t.pad_x(x)`(좌우만), 창 안쪽 여백은 `t.window_pad()`를 씁니다.
     - 목록의 가로 스크롤 폭은 글자 수가 아니라 `TextWidth`로 모읍니다(`TextWidth::of(글자)`, 고정폭 칸은 `TextWidth::cols(n)`). 데이터가 바뀔 때 한 번 재고, `view()`에서는 `t.text_width(폭)`으로 픽셀로 바꾸기만 합니다.
     - 세로로 늘어선 행 앞의 한 글자(상태 `A`/`M`, 선택 표시)는 `widgets::code`나 고정된 폭의 칸(`widgets::current_mark`)에 둡니다. 가변폭이면 뒤의 이름이 행마다 어긋납니다. 일부 글자만 강조한 이름은 `widgets::marked_name`으로 그립니다(글자마다 위젯을 만들지 않습니다).
     - 테두리가 둥근 상자 안에 상자를 둘 때는 안쪽이 모서리를 덮지 않게 합니다. 패널 안의 띠는 `style::inset`, 테두리 바로 안에 들어가는 내용은 `t.ring_room()`(포커스 링은 `t.focus_room()`)만큼 띄웁니다.
     - 창 안의 목록이 짧을 때 창도 짧아야 하면 `widgets::scroll` 대신 `widgets::scroll_up_to(내용, 최대 높이)`를 씁니다.
     - 버튼은 `widgets::text_button` / `danger_button` / `icon_button`을 씁니다. 화면의 주 동작 하나(`Commit`, 다이얼로그 확인)는 `primary_button`, diff 줄 안의 버튼은 `inline_button`입니다. 상황에 따라 의미 색을 지정할 텍스트 버튼은 `widgets::text_button_with_color`, 툴바·탭 바·상태줄 버튼은 `widgets::toolbar_button`을 씁니다. ref 배지는 `widgets::badge`, 이름 옆 짧은 상태 표시(`EDITING now`, `locked`)는 `widgets::status_tag`(경과 시간은 알약 밖에 따로 넘김), 사이드바 패널은 `widgets::side_panel`을 씁니다.
   - 떠 있는 상자는 `style::modal`(다이얼로그·피커) / `floating_panel`(설정 창), 배너는 `style::banner`, 포커스 테두리는 `style::focus_ring`으로 그립니다. 테두리를 직접 만들 때는 `style::box_border` / `control_border`를 씁니다. `Border { radius: 0.0, .. }`를 직접 쓰지 않습니다.
   - 패널은 `widgets::panel_with_action` / `accent_panel`로 만듭니다(헤더 컨트롤이 없으면 `space()`). 접어서 내용만큼만 차지하는 패널은 `panel_fit_with_action`을 씁니다(예: details를 닫은 커밋 박스). 터미널 모양에서는 직각 상자, modern에서는 둥근 카드입니다.
   - 작업 트리 파일 행은 모든 테마에서 상태 문자와 stage 체크박스 사이에 6px 이상을 확보합니다. 트리 보기의 상태 칸은 `M`이 들어가도록 글자 크기만큼 확보하고 폴더 들여쓰기도 이 칸에 맞춥니다.
   - 테마는 `presets/mod.rs`의 `PRESETS`와 `CHOICES`에 등록합니다. `CHOICES`는 설정 파일에 쓰는 키, 명령 이름, 화면 표시 이름을 한곳에 둡니다. Classic 팔레트는 `presets/palettes.rs`에, Mono 팔레트는 `presets/modern.rs`에, Studio 팔레트는 `presets/studio.rs`에 둡니다. 새 모양은 `theme/look.rs`에 추가합니다. 시스템 모드를 따르는 키는 `FOLLOW_SYSTEM`에, 이전 설정 키와 없앤 테마의 별칭은 `gf_config::canonical_theme_name`에 등록합니다.
   - Settings → Appearance의 테마 카드는 각 테마의 토큰으로 저장소 화면을 축소해서 그립니다. 시스템을 따르는 카드는 이름 옆에 `auto`를 붙이고 현재 OS 밝기로 보여 줍니다. 카드 클릭과 좌우 방향키는 테마를 즉시 적용하고 저장합니다.
2. **색은 토큰만** 씁니다. 색 상수를 직접 쓰지 않습니다.
   - 예외: 에이전트 제품 마크(`widgets::agent_logo`)는 브랜드 색 그대로 그립니다. 색을 바꾸면 브랜드 마크가 아니게 되기 때문입니다([AI_INTEGRATION.md](AI_INTEGRATION.md) §4 "제품 마크").
   - 의미 색: `t.added()`, `t.removed()`, `t.warning()`, `t.error()`, `t.accent()`, `t.branch()`, `t.tag()`, `t.head()`, `t.dim`
   - 파일 상태 글자 색은 반드시 `widgets::change_color(t, code)`로 정합니다. 워킹트리와 히스토리가 같은 색이어야 합니다.
   - 기본 배경·표면의 보조 문구와 추가 상태, diff 선택 글자, `modern-light`와 Studio 계열에서 채워진 상태의 버튼은 4.5:1 이상의 대비를 테스트합니다.
3. **긴 목록은 `widgets::virtual_list::virtual_list`**를 씁니다.
   - 줄 높이는 함수 하나(`row_height(t)`)로 정의해 뷰와 키보드 이동이 같은 값을 씁니다.
   - 스크롤 id는 `const` 하나로 둡니다.
   - 파일 내용을 보여 주는 목록(diff, 파일 보기, blame)은 행을 `widgets::pin::pin(row, code_x, t.bg)`로 감싸서 줄 번호·변경 기호·blame 칸이 가로 스크롤에도 제자리에 있게 합니다. 행은 평소대로 그려지고, 스크롤된 만큼 앞쪽 `code_x` 폭을 왼쪽 끝에 한 번 더 그립니다. 그 띠 위의 포인터는 원래 칸으로 전달되고(띠 위에서 뜨는 tooltip도 포인터 옆에 뜹니다), 드래그 중에는 화면에 보이는 첫 코드 칸으로 전달되어 선택이 가려진 줄 앞부분으로 튀지 않습니다. 고정할 칸이 목록 폭의 절반을 넘으면(`pin::pinned_width`) 고정하지 않고 코드와 함께 스크롤해서, 좁은 창에서도 코드가 보입니다. 찾기로 일치 항목을 드러낼 때(`file_search::reveal_match`)는 고정된 폭을 뺀 나머지에 보이도록 스크롤합니다. 충돌 해결기는 `widgets::shift`로 코드만 옮깁니다.
4. **빈 상태는 안내로** 채웁니다: `widgets::empty_hint(t, "무엇을 하면 채워지는지")`.
5. **단축키는 발견 가능하게** 합니다. 툴팁(`widgets::tip`)과 `:help`(`app/prompt_commands.rs`의 help 줄)에 적습니다.
   - 문구에는 **mac 글리프로** 씁니다(`⌘⇧Z`, `⌃⇥`, `⏎`). 화면에 그릴 때 `widgets::mono`/`dim`이 `platform::keys::local`을 거쳐 macOS 밖에서는 `Ctrl+Shift+Z`로 바꿉니다. `text()`를 직접 부르지 말고 이 헬퍼를 씁니다.
   - 문구의 단축키는 **기본 키로** 씁니다. 사용자가 Settings → KEYS에서 옮긴 단축키는 같은 헬퍼가 새 키로 바꿔 그립니다(`keymap::relabel`). 새 전역 ⌘ 단축키는 `keymap::ACTIONS`(옮길 수 있음) 또는 `keymap::reserved`(고정)에 넣습니다. 고정 단축키는 `app/events.rs`의 `shortcut()`이, 옮길 수 있는 단축키는 `App::on_key_press`가 키맵으로 찾습니다.
6. **툴바에는 git 주요 명령만** 두고 refresh는 맨 오른쪽에 둡니다. 패널 토글은 그 패널 안에 둡니다.
7. **삭제·변경은 공통 확인 다이얼로그를 거칩니다.**
   - `App::confirm(Confirm::delete(..) | Confirm::change(key, ..))`를 쓰고, 실행할 작업은 `dialogs::Purpose`에 variant로 추가합니다.
   - `delete`(빨강, 클릭 필수): discard, 브랜치·태그·stash 삭제, force push.
   - `change`(노랑, "다시 묻지 않기" 가능): checkout, pull/push, stash apply, amend 등.
   - 일반 Pull은 fast-forward만 바로 실행합니다. 브랜치가 갈라졌거나 로컬 파일과 겹치면 확인을 받은 뒤 통합합니다. 일반 Push는 바로 실행하고, 알려진 거절 가능성과 원격 ref를 강제로 변경하는 설정은 확인을 거칩니다.
   - 확인 없이 실행: stage/unstage, 사용자가 프롬프트에 직접 입력한 명령.
8. **우클릭/액션 메뉴**는 `features/context_menu`를 재사용합니다.
   - `Menu { title, entries: vec![Entry::item(key, label, hint, msg), Entry::Separator, Entry::caution(..)] }`를 `Output`으로 넘깁니다.
   - App은 `open_menu(menu.map(Message::X))`로 엽니다.
   - 위험한 작업(`Entry::caution`: delete, discard, reset, squash 등)은 구분선 아래 **맨 마지막 그룹**에만 둡니다. 나중에 항목을 덧붙일 때(Jira 등)는 `Menu::add_group`을 써서 이 그룹 위에 넣습니다. 메뉴 테스트에서 `menu.caution_last()`로 확인합니다.
   - 같은 동작은 어느 메뉴에서나 같은 글자를 씁니다: `y` copy, `x` open in editor, `f` reveal in Finder/Explorer, `c` clear selection, `d` delete·discard·remove. 패널에 한 글자 단축키가 있으면 메뉴의 글자와 같게 둡니다(WORKTREES는 `every_menu_letter_is_also_the_panels_key`가 확인). 항목 이름은 소문자로 시작합니다(`copy`, `select all`, `open PROJ-1 in Jira`). 고유명사(Jira, Finder)는 그대로 씁니다.
   - 메뉴 밖에서도 같은 일을 하는 키가 있으면 `Entry::item(..).shortcut("⌘C")`로 붙입니다. 행 오른쪽의 단축키 열에 흐리게 보이고, `platform::keys::local`을 거쳐 Windows 표기와 사용자가 옮긴 키를 따릅니다. hint는 단축키 없이 결과만 말합니다. 메뉴 밖에서 실제로 그 키가 듣는 항목에만 붙입니다(예: 파일 여러 개 선택의 clear selection은 Esc가 듣지만, 브랜치·커밋 여러 개 선택에서는 듣지 않습니다).
   - 우클릭 메뉴가 있는 곳: 목록의 각 행(브랜치·태그·스태시·커밋·파일·워크트리 등), 저장소 탭(copy path·reveal·open in editor / close·close others·close tabs to the right. 실행 중인 프로그램이 있는 탭들은 한 번의 확인으로 묻습니다, `repo_tabs::close_tabs`), 사이드바 섹션 헤더(그 섹션의 `+` 동작, REMOTES는 fetch all remotes), REMOTES의 원격 폴더(`origin/`: fetch origin·copy name), 터미널 셸 목록의 줄, 셸 화면, diff·파일 내용의 텍스트.
   - 열린 메뉴는 `opaque` 대신 자기 레이어(`context_menu/layer.rs`)에 그립니다. 메뉴 밖을 왼쪽 클릭하면 닫기만 합니다. 메뉴 밖을 오른쪽 클릭하면 메뉴를 닫고 그 클릭을 아래 행에 넘겨서, 그 행의 메뉴가 바로 열립니다(macOS·Windows 기본 메뉴와 같음). 항목에서 마우스가 나가면 강조를 지웁니다.
9. **긴 작업은 비동기**로 처리합니다. 진행 표시는 스피너와 상태줄, 결과는 명령 로그와 flash에 남깁니다. 몇 분씩 이어지는 상태(에이전트 작업 중)는 스피너 대신 `widgets::blink(색, |색| 요소)`나 `widgets::blinking_glyph`로 깜빡입니다. 0.6초마다 창을 다시 그리기만 하고 앱 메시지와 `view()` 재빌드가 없습니다. 안쪽 요소는 이벤트를 받지 않으므로 버튼을 감싸지 말고 버튼 안에 넣습니다.
10. **안내 문구**(다이얼로그·툴팁·메뉴 힌트·빈 상태)는 처음 보는 사람이 한 번에 이해하게 씁니다.
    - **화면에 보이는 이름만** 씁니다: 브랜치 이름, 폴더 경로(`widgets::format::tilde`). "main tree", "linked" 같은 내부 용어는 쓰지 않습니다. `main` 브랜치와 헷갈리는 말도 피합니다.
    - **같은 것은 같은 말로** 부릅니다: 작업 트리 하나는 *worktree*, 그 디렉터리는 *folder*, 작업이 돌아갈 브랜치는 *base*입니다. *tree*만 따로 쓰지 않습니다.
    - **다이얼로그 본문은 2줄 이내**로 씁니다. 1줄은 무슨 일인지, 2줄은 결과(사라지는 것·남는 것)입니다. 그 경우에만 해당하는 경고(예: 커밋하지 않은 변경 N개)는 한 줄 더 붙일 수 있습니다. 버튼이 답이 되도록 질문을 반복하지 않습니다.
    - **버튼은 하는 동작**으로 씁니다(`Remove`, `View detached`, `Open that worktree`). 체크박스는 켰을 때 하는 일을 씁니다.
    - **개수는 `widgets::format::count`**로 씁니다(`1 commit`, `3 commits`). `(s)`를 붙이지 않습니다.
    - 툴팁·메뉴 힌트는 소문자로 시작하는 짧은 구로, 그 동작의 결과를 말합니다(`delete its folder; the branch stays`).

---

### 4-1. 운영체제별 차이 (macOS · Windows)

- 운영체제마다 달라지는 동작은 **gf-app 안에서는 `gf-app/src/platform/`에, 하위 크레이트(gf-git, gf-watch …)에서는 `gf_core::tool_path`에** 둡니다. 예외로 gf ↔ 에이전트 hook 브리지의 소켓(Unix 소켓 / named pipe)은 `gf_agent::transport`에 둡니다(브리지가 gf-core 없이 작게 빌드되도록). 피처 코드(`features/`, `app/`, `widgets/`)에서 `cfg!(target_os = …)`·`cfg!(windows)`를 쓰지 않고 `platform::`의 함수를 부릅니다.
  - 홈 폴더 `platform::home_dir()`(`HOME`을 직접 읽지 않음), 입력 경로 구분자 `is_path_sep`, 경로처럼 보이는 입력 `looks_like_path`
  - 파일 관리자 `reveal`·`FILE_MANAGER`("reveal in {FILE_MANAGER}"), 브라우저 `open_url`, 창 설정 `window_settings`, 글꼴 `mono_font`
  - 외부 에디터 `platform::editors`(`detect`는 막히는 호출이라 백그라운드에서, `open`은 폴더·파일 모두)
  - 단축키 표기 `platform::keys::local`. `widgets::mono`/`dim`은 자동으로 거치지만, `text_input` placeholder처럼 이 헬퍼를 지나지 않는 문구는 직접 변환합니다.
- git·도구 실행 환경은 `gf_core::tool_path`에 있습니다. Finder·Dock에서 띄운 앱은 셸의 PATH를 받지 못하므로, `tool_path()`는 물려받은 PATH 뒤에 로그인 셸(`$SHELL -ilc`, 5초 제한)이 더하는 폴더(nvm, `~/.local/bin` 등)와 `/opt/homebrew/bin`·`/usr/local/bin`을 붙입니다. 처음 부를 때 셸을 실행하므로 `main`에서 `tool_path::warm()`으로 백그라운드에서 미리 계산합니다. Settings → AGENTS의 설치 여부(`found`)와 상태줄 agent 버튼도 이 PATH로 찾습니다. git을 동기로 부를 때는 `tool_path::git_command()`(설정의 git 경로 + 확장 PATH + Windows 콘솔 창 숨김)를 씁니다. 새 서브프로세스를 만들면 `hide_console`을 거칩니다.
  - 예외: tokio `Command`를 쓰는 gf-git runner는 `hide_console`(std 전용)을 쓸 수 없어 `#[cfg(windows)]`로 `CREATE_NO_WINDOW`를 직접 넣고, gf-test-support는 테스트 헬퍼라 `cfg`를 직접 씁니다.
- 저장소 안 경로를 화면에 쓸 때는 `widgets::format::repo_path`(항상 `/`)를 씁니다. `Path::join` 결과의 `display()`는 Windows에서 `\`가 섞입니다.
- 테스트도 두 OS에서 돌아야 합니다: `/tmp` 같은 고정 경로 대신 `tempfile`을 쓰고, 플랫폼 전용 테스트에는 `#[cfg(...)]`와 이유 주석을 붙입니다. CI는 macOS와 Windows에서 돕니다. `develop` 푸시와 PR에서 돌고, `main` 푸시에서는 돌지 않습니다(main에는 develop merge만 들어갑니다). CI는 테스트를 `cargo nextest run --profile ci`로 돌립니다([.config/nextest.toml](../.config/nextest.toml)). 테스트마다 프로세스가 따로라서, 3분이 지나도 끝나지 않는 테스트는 죽이고 두 번까지 다시 돌립니다. 다시 돌려서 통과한 테스트는 FLAKY로 표시됩니다. Windows에서는 2분이 넘은 테스트의 자식 프로세스와 스레드 스택을 `scripts/ci-hang-dump.ps1`이 기록하고, 테스트가 끝나면 "Hung tests" 단계가 그 기록을 출력합니다. job은 45분이 지나면 멈춥니다. CI는 빌드 시간을 줄이려고 debug info를 줄 번호만 남깁니다(`CARGO_PROFILE_DEV_DEBUG=line-tables-only`). 로컬 빌드는 의존성만 줄 번호로 남기고(`Cargo.toml`의 `[profile.dev.package."*"]`, `target/` 크기를 줄입니다), gf 자체 크레이트는 디버그 정보를 모두 남깁니다. 의존성 안쪽 변수까지 봐야 하면 그때만 `cargo --config 'profile.dev.package."*".debug=true' run -p gf-app`으로 켭니다. 로컬에서는 지금처럼 `cargo test --workspace`를 씁니다. UI 스윕은 macOS에서만 돕니다. 이미 같은 코드(`*.md`·`docs/` 제외)로 통과한 검사는 `scripts/ci-verified.sh`가 판정해서 다시 돌리지 않습니다(release.yml의 CI·스윕). 같은 코드로 CI가 아직 돌고 있으면 release.yml은 다시 돌리지 않고 그 실행이 끝나기를 기다립니다. UI 스윕과 패키징은 릴리스 태그를 만들 때만 돕니다.
- Windows에서 알아둘 차이
  - 실행 비트는 항상 `false`로 기록되고, undo의 심볼릭 링크 복원은 `Unsupported`입니다.
  - `GIT_EDITOR`·`GIT_SEQUENCE_EDITOR`는 Git for Windows의 내장 sh로 실행됩니다. 에디터 명령을 바꾸면 백슬래시·한글·공백 경로에서 interactive rebase(reword/squash)를 확인합니다.
  - 폴더를 실제 경로로 바꿀 때는 `std::fs::canonicalize` 대신 `platform::canonicalize`를 씁니다. Windows의 `\\?\` 접두어를 지워서 git·탭의 경로와 같아집니다(하위 크레이트는 `gf_core::tool_path::without_verbatim`, 테스트는 `gf_test_support::without_verbatim_prefix`). `Repository::common_dir()`은 접두어가 남은 경로이고 설정 파일의 키로도 쓰므로 git에 넘기지 않습니다. 메인 워크트리의 위치는 `Repository::main_tree()`로 묻습니다.
- Windows 개발 환경: Visual Studio Build Tools 2022(C++ 데스크톱 개발, onig 빌드에 필요), rustup stable, Git for Windows. 저장소는 짧은 경로에 두고 `core.longpaths true`, `core.autocrlf false`를 켭니다(줄끝은 `.gitattributes`가 정합니다).

### Jira 티켓 링크

Settings → Integrations에서 현재 저장소의 HTTPS Jira 사이트 URL과 프로젝트 키를 저장하면 링크가 켜집니다. Jira Cloud(`https://team.atlassian.net`)와 자체 서버를 지원하며, 자체 서버는 컨텍스트 경로(`https://company.com/jira`)를 둘 수 있습니다. 이슈·보드 페이지 주소(`browse`·`projects`·`secure` 경로, Cloud는 모든 경로)는 사이트 주소로 받지 않습니다. 기본값은 꺼짐입니다. 설정은 Git 공통 디렉터리(`Repository::common_dir()`)를 기준으로 연결된 워크트리에서 공유합니다. `Disable Jira links`를 확인하면 해당 저장소의 링크 설정이 삭제됩니다.

브랜치 이름과 커밋 제목·본문에 설정된 프로젝트의 키가 있으면 우클릭 또는 패널 액션 메뉴에서 Jira 티켓을 열 수 있습니다. 키 앞뒤는 ASCII 영문·숫자만 붙은 것으로 보므로 `fix_PROJ-12`, `PROJ-123_login`, `PROJ-123을`도 인식합니다. 여러 키는 처음 나온 순서로 표시하고 중복은 제거합니다. 메뉴에는 5개까지 보이고 나머지는 `more Jira issues`(`n`)에서 10개씩 봅니다(컨텍스트 메뉴는 스크롤되지 않습니다). 키는 메뉴를 열 때만 찾습니다. `settings.toml`을 직접 고쳐 항목이 빠지거나 틀려도 나머지 설정은 그대로 읽고, Settings → Integrations와 티켓 열기에서 무엇이 틀렸는지 알립니다. 소문자 프로젝트 키는 대문자로 읽습니다. 티켓 URL은 기본 브라우저에서 열고 Jira 로그인도 브라우저에서 합니다.

## 5. 키보드 (패널 포커스 모델)

- **키를 받는 순서**(`app/focus.rs`): 열린 메뉴 → 다이얼로그 → 포커스된 텍스트 입력창 → 활성 패널(`Pane`) → App 기본 동작.
  - App 기본 동작: `←/→/Enter` 패널 이동, `⇥` 패널 순환, `/` 프롬프트.
  - `⌃⇥` 탭 전환 중 확인창이 열리면 탭 선택을 취소합니다. `⌃`를 놓아도 현재 탭에서 확인창을 계속 사용합니다.
- **새 패널을 키보드로 조작하게 하려면** 아래 순서로 연결합니다.
  1. `nav::Pane`에 variant를 추가하고 `App::panes()`에 화면 순서대로 넣습니다.
  2. 피처에 `pub fn nav(&self, nav: Nav, …, t: &Tokens) -> Option<Moved<Message>>`를 구현합니다.
     - 쓰지 않는 키는 `None`을 돌려줍니다(App이 처리).
     - 키는 썼지만 할 일이 없으면 `Some(Moved::stay())`를 돌려줍니다.
     - 이동에는 `nav::step(current, len, key, nav::page(scroll, h))`를 씁니다.
     - 선택이 보이게 하려면 `Moved::message(msg).with_task(nav::reveal(LIST_ID, scroll, row, h))`를 씁니다.
  3. `focus.rs`의 `nav_pane`에 arm을 추가합니다.
  4. `view`에서 `focus::pane_frame(t, Pane::X, active, element)`로 감쌉니다.
  5. 클릭으로도 활성 패널이 바뀌도록, 해당 피처의 선택 메시지에서 `self.focus_pane(Pane::X)`를 호출합니다.
- **텍스트 입력창에 id를 줘야 하는 경우**: `.id(CONST)`를 주면 `pointer.field_at_key()`로 포커스를 구분할 수 있습니다. 예: `REFS_FILTER_ID`.
- **글자 키**는 물리 키 기준(`to_latin`)으로 처리해서 한글 입력 상태에서도 동작해야 합니다.
- **프롬프트로 포커스를 돌릴 때**는 직접 `operation::focus(PROMPT_ID)`를 부르지 말고 `self.restore_focus()`를 씁니다. 사용자가 프롬프트에 입력하던 중일 때만 돌아갑니다.

---

## 6. git 연산 추가 (gf-git)

1. 인터페이스: `crates/gf-git/src/backend/mod.rs`의 해당 영역 trait(예: `BranchOps`)에 메서드를 추가합니다. 새 영역이면 trait를 새로 만들고 `ops/<topic>.rs`를 `ops/mod.rs`에 등록합니다.
   - 형태: `fn x(&self, …) -> impl Future<Output = Result<T>> + Send;`
2. CLI 구현: `ops/<topic>.rs`의 `impl XxxOps for CliBackend`에 `async fn x`로 구현합니다.
   - **읽기**: `self.read(self.command([...]))` → 바이트를 받아 파서에 넘깁니다.
   - **쓰기**: `self.exec(self.command([...]).arg(..))`
   - 사용자 입력이 ref 자리에 들어가면 그 앞에 `--end-of-options`를 붙입니다.
   - 같은 파일의 보조 함수는 `impl CliBackend { … }`에 둡니다.
3. 연결: `crates/gf-git/src/routes.rs`에 `Repository`의 `pub async fn x`를 추가해 백엔드를 고릅니다(기본은 `XxxOps::x(&self.cli, …)`). gix 구현을 추가할 때는 [GIX_MIGRATION.md](GIX_MIGRATION.md) §4를 따릅니다.
4. 파서는 순수 함수 `pub fn parse_x(out: &[u8]) -> Result<…>`로 만들고, 실제 git 출력 예시로 단위 테스트합니다(예: `ops/worktree.rs`).
5. 실제 저장소가 필요한 시나리오는 `crates/gf-git/tests/*.rs`에 `gf-test-support`의 임시 저장소로 테스트합니다(예: `advanced_ops.rs`).
6. 새 모델 타입이 여러 크레이트에서 쓰이면 `gf-core::model`에 둡니다.
7. git의 stderr 문구로 분기할 때는 영어 원문으로 매칭합니다. `GitRunner`가 `LANGUAGE=en`으로 git을 실행하므로, 사용자 로케일이 한국어여도 git 메시지는 번역되지 않습니다(`GIT_MESSAGE_LANGUAGE`).

## 7. 성능 규칙 (가볍고 빠르게 — 위반 시 리뷰 반려)

gf는 성능이 가장 중요합니다. 새 코드는 아래 규칙을 지킵니다. 규칙마다 기준이 되는 기존 코드가 있으니 그대로 따라 합니다.

1. **새로고침은 요청만 합니다.**
   - 저장소 데이터를 다시 읽을 때는 `App::request_parts(id, Parts::…)`를 부릅니다.
   - 감시기가 바뀐 파일을 알 때는 `App::request_touched(id, parts, Touched::paths(..))`를 부릅니다.
   - `load_snapshot`을 직접 부르지 않습니다. 실제 로드는 매 메시지 뒤에 도는 `App::load_due`가 정합니다(`app/ops.rs`).
     - 탭당 로드는 하나만 돕니다.
     - 화면에 보이는 탭이 먼저 읽습니다. 복원된 다른 탭은 하나씩 첫 로드를 합니다.
     - 세션 복원은 저장된 활성 탭을 Git이 찾은 작업 디렉터리로 선택합니다. 앞선 탭을 열지 못해 목록의 위치가 바뀌어도 같은 저장소를 선택합니다. 저장된 활성 탭을 열지 못하면 마지막으로 복원된 탭을 표시합니다.
     - 백그라운드 탭은 파일·index 변경을 탭이 보일 때까지 미룹니다. refs·config 변경은 바로 읽습니다(탭에 브랜치 이름이 보이므로).
     - 탭의 새로고침 상태는 대기 중인 요청과 진행 중인 요청을 따로 보관합니다. 로드 중 들어온 파일 변경은 다음 로드에 넘깁니다.
     - 같은 저장소의 다른 워크트리 탭은 refs·워크트리 목록을 공유합니다. 한 탭에서 refs가 바뀌면(작업 완료, 감시기의 `RefsChanged`) `App::request_shared_refs`가 다른 트리 탭의 새로고침 상태에 공유 refs 변경을 표시하고, 그 탭이 앞으로 올 때 refs를 읽습니다. 백그라운드 탭의 이름은 자기 HEAD라서 미뤄도 됩니다(`Repository::common_dir`로 같은 저장소를 판별).
     - 연결된 워크트리 탭의 감시기는 자기 git dir에 더해 공통 디렉터리 전체를 재귀로 봅니다. 그 트리에서 한 커밋도 브랜치 ref는 공통 디렉터리에 쓰기 때문입니다(자기 git dir에는 index만 바뀝니다). 메인 탭이 `.git` 전체를 보는 것과 같은 범위이고, `classify`가 `refs/`·`reftable/`·`packed-refs`·`HEAD`·다른 트리의 `worktrees/<이름>/{gitdir,locked,HEAD}`만 `SharedRefsChanged`로, `config`는 `ConfigChanged`로 보고 나머지(`objects/`, 메인 트리의 index 등)는 버립니다. linked인지는 경로 비교가 아니라 `Repository::is_linked_worktree`로 정합니다(`common_dir`은 canonicalize된 경로라 Windows에서 `\\?\` 접두어가 붙어 git dir과 모양이 다릅니다). 공통 디렉터리 감시가 실패해도 경고만 남기고 자기 트리는 계속 봅니다. 앱은 `SharedRefsChanged`를 위와 같이 공유 refs 변경으로 표시합니다(보이는 탭은 바로 읽습니다).
     - 안전망: HEAD(커밋이나 브랜치)가 바뀐 로드가 refs나 submodules를 읽지 않았으면 빠진 것을 이어서 읽습니다(`parts_behind_head`). 상태만 읽은 새로고침(감시기가 refs 이벤트를 놓친 경우)과 linked 트리의 공유 refs 로드가 여기에 해당합니다.
   - WORKTREES의 `EDITING`은 미커밋 변경이 있는 워크트리에서 최근 2분 안에 파일이 수정됐거나 연속 조회 사이에 경로별 Git 상태가 바뀌었을 때 표시합니다. 첫 조회와 2분 이상 끊겼다가 재개한 조회에서는 파일 수정 시각만 근거로 사용합니다. 같은 상태를 다시 읽어도 활동 시각은 갱신하지 않습니다.
2. **필요한 부분만 다시 읽습니다.**
   - 바뀐 것에 맞는 `Parts`만 요청합니다. 히스토리는 `history_key`가 같으면 다시 읽지 않습니다.
   - 열린 작업 트리 diff는 그 파일이 바뀌었을 때만(`Touched::includes`) 다시 읽습니다.
   - 같은 데이터를 다시 읽는 반복 작업에는 캐시를 둡니다. 키는 내용이 같음을 보장하는 값(크기+수정 시각, `Arc` 동일성)으로 정합니다. 예: untracked 줄 수(`count_files`), ignore 판정(`gf_watch::IgnoreCache`).
3. **`view()`에서는 화면에 보이는 것만 계산합니다.** iced는 메시지마다 화면 전체를 다시 만듭니다(스피너 동작 중에는 초당 10번).
   - 목록 전체를 훑는 계산은 로드할 때 백그라운드에서 끝내 데이터에 담습니다. 예: `Snapshot.badges`, `LoadedDiff::new`(줄 너비·하이라이트).
   - 그럴 수 없으면 `widgets::memo::Memo`에 담습니다.
   - 긴 목록은 `virtual_list`로 그립니다.
   - 페이지로 늘어나는 목록은 `Vec`에 이어 붙여 복사하지 않고 `paged::Paged`에 페이지를 덧붙입니다. 히스토리를 8만 커밋까지 스크롤할 때 페이지마다 전체를 복사했더니, macOS 할당자가 버린 큰 블록을 쥐고 있어 실제 메모리(phys_footprint)가 905MB까지 올랐습니다(지금 193MB).
   - 수십만 개가 될 수 있는 작은 조각(diff 줄, 하이라이트 토큰)마다 `String`을 두지 않습니다. 텍스트는 버퍼 하나에 두고 조각에는 범위나 길이만 둡니다. 예: `Hunk`의 줄은 hunk 버퍼의 범위이고 `Hunk::content`·`Hunk::iter`로 읽습니다. `highlight::Spans`는 토큰의 색과 길이만 갖고, 그 줄 텍스트와 함께 `Spans::iter(line)`으로 읽습니다. 10MB 파일을 통째로 바꾼 diff가 88.9→32.9MB, 7천 줄 파일의 하이라이트가 3.0→0.43MB가 됐습니다. 하이라이트하지 않는 파일에는 줄마다 빈 칸을 만들지 않습니다(`diff_view::highlight_file`).
   - 크기에 끝이 없는 출력은 상한을 둡니다. 예: diff는 `gf_git::DIFF_LIMIT`(32 MiB)를 넘으면 읽지 않고(`RunOptions::max_stdout`), 2만 줄이나 1 MiB를 넘는 파일은 ⏎를 누를 때까지 그리지 않습니다(`diff_view`의 `LARGE_DIFF_*`).
4. **canvas는 캐시합니다.** `canvas::Cache`를 쓰고, 내용으로 키를 잡습니다. virtual list는 스크롤할 때 위젯을 다른 행에 재사용하므로 위젯 기준 키는 틀립니다. 예: `widgets/graph_canvas.rs`의 `RowCache`.
5. **UI 스레드에서 git·큰 파일 I/O를 하지 않습니다.**
   - git 실행은 `Task::perform`으로 합니다.
   - 파일을 훑는 작업은 `tokio::task::spawn_blocking`으로 합니다.
   - 웰컴 화면에서 최근 폴더의 존재 여부는 시작할 때, 마지막 탭을 닫을 때, 창에 포커스가 돌아올 때 백그라운드에서 확인합니다. 저장소를 열지 못했을 때도 다시 확인하며, 화면은 마지막으로 요청한 확인 결과를 사용합니다.
6. **git 프로세스 수를 줄입니다.**
   - 빠르고 결과가 같으면 gix를 씁니다([GIX_MIGRATION.md](GIX_MIGRATION.md)).
   - 독립된 읽기는 `tokio::join!` / `join_all`로 동시에 실행합니다. 다른 읽기의 결과가 필요한 읽기는 기다리는 단계를 최소로 나눕니다. 예: `Snapshot::load`는 submodule을 나머지와 나란히 읽고, 나머지는 서로 독립인 읽기 → HEAD·refs에 의존하는 읽기(미푸시 커밋, 히스토리, untracked 줄 수) 두 라운드로 읽습니다. git.git에서 탭 열기가 138→62ms, 작업 후 새로고침이 90→58ms가 됐습니다.
   - 반복 이벤트(감시기)마다 프로세스를 띄우지 않습니다.
   - 초당 수십~수백 번 오는 이벤트(셸 출력)는 App 메시지로 만들기 전에 합칩니다. 메시지 하나가 창 전체의 재빌드와 다시 그리기 한 번입니다. 예: `terminal/pace.rs`.
7. **측정합니다.**
   - 로드 시간은 `RUST_LOG=gf=debug`의 `snapshot loaded` 줄에서 봅니다.
   - gix와 CLI 비교는 `tests/gix_bench.rs`로 합니다.
   - 메모리(탭 여러 개, 큰 diff, 깊은 히스토리)는 [tools/mem-bench](../tools/mem-bench/README.md)로 잽니다. macOS에서는 `rss`·`heap` 외에 `footprint -p <pid>`의 phys_footprint도 봅니다. 할당자가 반납하지 않은 블록은 힙에는 안 잡히고 여기에만 보입니다.
   - 다른 Git GUI(GitHub Desktop 등)와의 메모리 비교는 [tools/gui-bench](../tools/gui-bench/README.md)로 잽니다(macOS, 사람이 직접 조작).
   - 테마별 프레임 시간(view, layout, draw, 히스토리 스크롤)은 `GF_SHOT_REPO=<저장소> cargo test --release -p gf-app -- --ignored --nocapture times_of_a_frame`으로 잽니다. GPU가 그리는 시간은 들어 있지 않습니다.
   - 최적화는 결과가 같다는 테스트와 함께 넣습니다.

## 8. 테스트 작성법

- **gf-app 피처**: UI 없이 `State::update` / `nav`를 호출하고 `Update.output` 또는 `Moved.message`를 `matches!`로 검사합니다.
  - 토큰이 필요하면 `crate::theme::preset("dark")`를 씁니다.
- **App 전체(회귀 테스트)**: `ui_sweep::Ui`로 실제 `App`을 창 없이 띄워 사용자처럼 조작하고 git 결과를 확인합니다.
  - `Ui::open_with(|repo| …)`로 fixture 저장소를 준비하고, `ui.click("label")`·`ui.send(Message::…)`로 조작하고, `ui.shows(..)`·`ui.flash()`로 확인합니다.
  - 클릭이 저장소를 바꿨는지(`Effects::repo_changed()`)는 `ui.watch_repo()`를 먼저 부른 테스트와 스윕에서만 확인합니다. 클릭마다 git을 8번 실행하는 비용이라 기본으로는 꺼져 있고, 부르지 않고 읽으면 테스트가 panic합니다.
  - 저장소를 바꾸는 동작은 `app/regression_tests.rs`, 키 라우팅은 `app/keyboard_tests.rs`(`Message::KeyInput`)에 둡니다. 기존 기능을 바꾸기 전에 지금 동작을 고정하는 테스트를 먼저 추가합니다.
- **gf-git**: 파서는 실제 git 출력으로 단위 테스트하고, 시나리오는 `crates/gf-git/tests/`에서 `gf-test-support`의 `TestRepo`로 테스트합니다. gix 구현은 `tests/gix_contract.rs`에서 CLI와 결과가 같은지 비교합니다. 커밋이 수백 개 필요하면 `commit_all`을 반복하지 말고 `TestRepo::commit_many`로 `git fast-import` 한 번에 만듭니다(Windows는 git 프로세스를 띄우는 비용이 큽니다).
- **서버 연동(로그인·clone·push·fetch)**: 평소에는 `credential.helper = store --file=<임시 파일>`과 `url.<로컬 경로>.insteadOf`로 네트워크 없이 테스트합니다(`ui_sweep.rs`의 `with_store_helper`, `example_server`). 개발자의 키체인은 건드리지 않습니다.
  - 실제 GitLab으로 확인하려면 `app/ui_sweep/gitlab_e2e.rs`를 씁니다(`--ignored`). 비공개 프로젝트 `<user>/gf-demo`와 큰 `<user>/gf-big`(~150MB)이 필요합니다.
  - 실행: `GF_GITLAB_URL=http://localhost:8929 GF_GITLAB_USER=root GF_GITLAB_TOKEN=<PAT> cargo test -p gf-app gitlab_e2e -- --ignored --test-threads=1`
- **경로 비교**: `p.as_path() == Path::new("x")`처럼 씁니다. clippy `cmp_owned`를 피하기 위해서입니다.
- **테스트 이름**은 동작을 문장으로 씁니다. 예: `arrows_skip_headers_and_space_stages`.

## 9. 코드 스타일

- 모듈 맨 위에 `//!` 문서 주석으로 목적을 적습니다. 공개 항목에는 `///`로 "왜"를 적습니다.
- `unwrap()`은 테스트 외에 쓰지 않습니다(workspace lint). 실패 가능한 곳은 `?` 또는 `expect("이유")`를 씁니다.
- 오류의 종류로 분기할 때는 문구가 아니라 `GfError` 변형으로 판단합니다(예: `matches!(e, GfError::Cancelled)`). `GfError`는 `Clone`이므로 `Message`에 `Result<_, GfError>`로 그대로 실을 수 있습니다. `to_string()`은 화면에 보여 줄 때만 합니다.
- 파일 I/O 오류에는 경로를 붙입니다: `std::fs::write(&p, b).at(&p)?`(`gf_core::IoResultExt`). 경로 없는 `?`는 `Permission denied`만 남아 어느 파일인지 알 수 없습니다.
- 한 줄 최대 100자(`rustfmt.toml`)입니다.
- 파일이 커지면(약 800줄 이상) 역할별 하위 모듈로 나눕니다. 예: `app/`가 `outputs.rs`, `advanced.rs`, `focus.rs`로 나뉘어 있습니다.

## 10. AI에게 작업을 맡길 때 프롬프트 형식

```
작업: <피처/수정 한 줄>
참고: AGENTS.md, docs/DEVELOPMENT.md(§7 성능 규칙 포함), PLAN.md §<번호>, 비슷한 기존 피처 <경로>
범위: <건드릴 파일/크레이트>, 범위 밖은 수정 금지
완료 기준: §1 명령 3개 통과 + 새 로직 테스트 + 화면 확인 여부 보고
금지: 커밋/푸시, 확인 다이얼로그 생략, 토큰 외 색상
```

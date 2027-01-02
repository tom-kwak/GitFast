# gf 개발 지침

모든 작업 전에 읽습니다. 작업 흐름은 [AGENTS.md](../AGENTS.md), 남은 계획은 [PLAN.md](../PLAN.md), 기능별 결정과 함정은 [FEATURES.md](FEATURES.md)에 있습니다.
절 번호(§4-1, §4-2, §4-3, §7)는 코드 주석이 참조하므로 바꾸지 않습니다.

## 1. 완료 기준

```bash
cargo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

- 새 로직(상태 변경, 파서, git 연산)에는 테스트를 붙입니다(§8).
- 화면의 기능이나 상호작용을 바꾼 브랜치는 `develop`에 merge하기 직전에 `tools/sweep/run.sh`를 한 번 돌립니다. 문구·색·간격만 바꿨으면 건너뜁니다. 선택 규칙과 옵션은 [tools/sweep/README.md](../tools/sweep/README.md)에 있습니다.
- 스윕은 눌러도 화면·저장소·포커스·클립보드가 하나도 바뀌지 않는 버튼을 실패로 봅니다. 할 일이 없는 버튼은 `on_press_maybe(None)`으로 비활성화합니다.
- 화면은 디스플레이 없이 `GF_SHOT_DIR=<폴더> cargo test -p gf-app -- --ignored <이름>`으로 찍습니다. 결과는 2× RGBA(`<이름>-<가로>x<세로>.rgba`)라 PNG로 바꿔서 봅니다.
  - `shots_of_each_look`: 히스토리·작업 트리·설정을 테마별로. `GF_SHOT_REPO=<저장소>`를 주면 그 저장소의 히스토리도 찍습니다.
  - 나머지는 `grep 'fn shots_' crates/gf-app/src/app/ui_sweep.rs`로 찾습니다.
- 배치, 색, 실제 키 입력은 테스트로 다 확인할 수 없습니다. 앱을 띄워 확인하지 않은 UI 변경은 보고에 **"화면 미확인"** 이라고 적습니다.

## 2. 구조

### 2.1 크레이트

| 크레이트 | 역할 | 규칙 |
|---|---|---|
| `gf-core` | 도메인 모델, `GfError`/`Result`, 이벤트 버스, `tool_path` | UI 의존 금지 |
| `gf-git` | git 백엔드: `backend/`(trait, CLI·gix 구현), `ops/`(타입·파서·CLI 구현), `routes.rs`(명령별 백엔드 선택), `cli/`(`GitRunner`) | [GIX_MIGRATION.md](GIX_MIGRATION.md). 모든 명령은 CLI 구현을 가집니다 |
| `gf-hosting` | 공통 계약 `Hosting`·`HostingAccount`(`host`)와 모델(`model`), HTTP 계층(`http`), 원격 URL → 프로젝트·계정(`remote`), 토큰 주인 조회(`api`) | 개별 제공자·UI에 의존하지 않습니다. [FEATURES.md](FEATURES.md) "호스팅 API" |
| `gf-hosting-{github,gitlab}` | 공통 계약의 구현, 호스트 판별, 토큰 주소·권한 | `gf-app/src/hosting.rs`에서 등록합니다. 피처 코드는 제공자 종류로 분기하지 않습니다 |
| `gf-agent` | AI 에이전트 hook 해석, 세션 상태, 설치, 브리지 `gf-agent-hook`, 에이전트 사이의 메시지와 MCP 서버 `gf-agent-mcp` | [AI_INTEGRATION.md](AI_INTEGRATION.md). UI 의존 금지. 브리지는 항상 exit 0, 출력 없음 |
| `gf-update` | 새 릴리스 확인·다운로드·SHA-256 확인 | 설치는 `gf-app/src/platform/update.rs`가 합니다 |
| `gf-config` | 사용자가 고르는 설정(`settings.toml`), 경로, 계정 메타데이터, Jira 설정 | 토큰을 저장하지 않습니다(git credential helper가 보관) |
| `gf-store` | 여러 gf가 함께 쓰는 로컬 DB(redb): 타입 있는 컬렉션과 트랜잭션 | [LOCAL_STORE.md](LOCAL_STORE.md). UI·`gf-agent` 의존 금지. 백엔드 타입을 밖으로 내보내지 않습니다 |
| `gf-watch` | 파일 감시 → `CoreEvent` | |
| `gf-test-support` | 테스트용 임시 저장소 `TestRepo` | |
| `gf-macos-quit` | macOS `applicationShouldTerminate:` | 워크스페이스가 `unsafe_code = "forbid"`라 따로 둔 크레이트입니다. 다른 코드를 넣지 않습니다 |
| `gf-macos-menu` | macOS 메뉴 막대(NSMenu) | 같은 이유로 따로 둔 크레이트입니다. 메뉴 내용은 넣지 않습니다(`features/menu_bar`에 있음) |
| `gf-macos-notify` | macOS 알림 센터 배너 | 같은 이유로 따로 둔 크레이트입니다. 무엇을 알릴지는 `gf-app/src/app/agent_notices.rs`에 있음 |
| `gf-macos-runloop` | macOS UI 스레드가 붙잡힌 시간 | 같은 이유로 따로 둔 크레이트입니다. 기준과 로그는 `gf-app/src/app/stall.rs`에 있음 |
| `gf-app` | iced 앱(바이너리) | git 로직을 넣지 않습니다 |
| `gf-commands`, `gf-flow`, `gf-auth` | M5·M6·M7용 빈 자리 | 쓰기 시작할 때 루트 `Cargo.toml`의 주석을 풉니다 |

git 실행은 모두 `GitRunner`를 거칩니다(로그, 취소, 진행률, 에러 진단). 새 git 영역, 피처, 호스팅 제공자는 각각 `XxxOps`, `Feature`, `HostingProvider` trait으로 추가합니다.

`vendor/iced_term`과 `vendor/iced_winit`은 패치한 사본이고 `winit`도 패치 버전입니다. 이유는 루트 `Cargo.toml`의 `[patch.crates-io]` 주석에 있습니다. `iced_term`의 테스트는 `--workspace`에 들어가지 않으므로 고치면 `cargo test -p iced_term`도 돌립니다(`iced_winit`도 같습니다). 입력기가 조합 중인 글자는 `text_input`·터미널·충돌 해결기 모두 `iced_winit`의 `Preedit`이 그리고, 코드 에디터만 직접 그립니다.

### 2.2 gf-app

파일의 역할은 각 파일 맨 위 `//!` 주석에 있습니다. 어디를 볼지 정할 때 쓰는 지도입니다.

| 위치 | 내용 |
|---|---|
| `feature.rs` | 피처 계약: `Feature`, `Update<M, O>`, `Cx` |
| `app/mod.rs` | `App` 상태, `Message`, update, 구독 |
| `app/outputs.rs` | 피처 `Output` 처리(`on_history` …) |
| `app/ops.rs`, `app/undoing.rs`, `undo.rs` | git 작업 실행·완료, 로드 예약(`load_due`), undo 기록과 복원 |
| `app/dialogs.rs` | 공통 확인 다이얼로그(`Confirm`, `Purpose`) |
| `app/focus.rs`, `app/events.rs`, `nav.rs`, `keymap.rs` | 키 라우팅·포커스, iced 이벤트 변환, 패널 이동, 옮길 수 있는 단축키 |
| `app/layout.rs` | 패널·오버레이 배치, 구분선 |
| `app/<작업>.rs` | 여러 메시지에 걸친 흐름(checkout, clone, advanced, worktree_ops, terminals, agents, editor …) |
| `repo_tab.rs`, `repo_tab/refresh.rs`, `paged.rs` | 저장소 탭 상태, `Snapshot`, 새로고침 상태, 페이지 목록 |
| `store/` | 저장소 컬렉션 선언, 저장용 타입, 앱 타입과의 변환([LOCAL_STORE.md](LOCAL_STORE.md)) |
| `app_state.rs`, `app/persist.rs`, `app/writer.rs` | 앱이 기억하는 상태(`AppState`), 시작 때 읽기와 변경 모으기, DB를 읽고 쓰는 전용 스레드 |
| `features/<name>/` | 피처 하나 = 폴더 하나 |
| `widgets/`, `theme/`, `highlight/` | 재사용 위젯, 토큰·Look·프리셋, 구문 강조 |
| `platform/` | 운영체제별 코드(§4-1) |
| `app/ui_sweep.rs`, `app/regression_tests.rs`, `app/keyboard_tests.rs` | 실제 `App`으로 돌리는 테스트(§8) |

모든 종료는 `App::exit`를 거칩니다(실행 중인 작업 확인, 업데이트 후 재시작).

## 3. 피처 추가

- 피처는 **다른 피처를 직접 건드리지 않습니다.** git 실행, 다른 피처 변경, 다이얼로그는 `Output`으로 요청하고 App이 처리합니다.
- 상태가 있으면 `Feature`를 구현하고, 없으면 `pub fn view(...)`만 둡니다. update에 스냅샷이 필요하면 `update_with(msg, Option<&Snapshot>)`를 따로 둡니다(예: `history`).
- 비동기 작업은 `Update::task(Task)`로 돌려줍니다.
- 비슷한 피처를 골라 구조를 따릅니다: 상태가 있는 목록 `changes`, 순수 뷰 `op_banner`, 메뉴 `context_menu`, 메뉴와 확인이 많은 패널 `worktrees` + `app/worktree_ops.rs`.

연결 순서:

1. `features/mod.rs`에 모듈을 추가합니다.
2. 상태를 둡니다: 저장소마다 다르면 `RepoTab`, 앱에 하나면 `App`. 재시작 뒤에도 남길 것은 [LOCAL_STORE.md](LOCAL_STORE.md) §1에서 위치를 고릅니다.
3. `app/mod.rs`의 `Message`에 variant를 추가하고 `Message::Changes(m)` arm처럼 라우팅합니다.
4. `app/outputs.rs`에 `on_<name>(Output)`을 만듭니다. 여러 메시지에 걸친 흐름은 `app/`에 모듈을 따로 둡니다.
5. `view`에 배치하고 `.map(Message::X)`로 감쌉니다.
6. 키보드로 조작하면 §5를 따릅니다.

## 4. UI 규칙

1. **모양은 Look이 정합니다.** 모든 테마의 모양은 `theme::Look::STUDIO`이고, 테마는 색만, 모서리(`Tokens::with_corners`)는 설정이 따로 정합니다. 피처 코드는 글꼴·모서리·그림자·괄호를 직접 정하지 않습니다.

   | 할 일 | 쓰는 것 |
   |---|---|
   | 일반 글자 | `widgets::mono` / `dim` / `colored`. 가변폭이므로 **공백으로 열을 맞추지 않습니다** |
   | 항상 고정폭인 글자(코드, 해시, 줄 번호, 명령 출력, 행 앞의 상태 문자) | `widgets::code` |
   | 입력창 글꼴 | `.font(widgets::text_font())` |
   | 여러 줄 입력칸 | `widgets::text_area`(되돌리기, 단어·줄 지우기 포함). iced `text_editor`를 직접 쓰지 않습니다 |
   | 한 줄 입력칸 | `text_input`을 `widgets::withhold`로 감쌉니다. 감싸지 않으면 ⌘Z가 `z`를 입력합니다 |
   | 문자 아이콘(`⇣ pull`, `▾`) | `widgets::label` / `icon_text` / `glyph`. 선 아이콘으로 그립니다(`widgets/icon.rs`) |
   | 버튼 | 화면의 주 동작 하나는 `primary_button`, 다이얼로그·카드·배너의 동작은 `text_button`(secondary), 바·패널 헤더·목록 행의 동작은 `ghost_button`, 파괴 동작은 `danger_button`, diff 줄 안은 `inline_button`(ghost), 아이콘만 있으면 `icon_button`(24px, `Tokens::icon_button_side`) |
   | 이름으로 시작하는 버튼(브랜치, 서버) | `named_button`. 다른 버튼은 첫 글자가 대문자가 됩니다 |
   | 높이 | 버튼·입력·탭·패널 헤더는 `Tokens::control_height`(28/compact 26), 한 줄 목록 행은 `row_height`(26/24). 여러 줄 행만 `t.row(배율)`. 상태줄 안의 버튼은 줄이 커지지 않게 `inline_button` |
   | 켜고 끄기·고르기 | 폼·필터의 선택은 `check`, 설정의 즉시 적용은 `switch`, 2–4개 중 하나는 `segmented`, 화면 전환 탭은 `style::view_tab` + `underlined`, 켜 두는 옵션(검색 옵션, blame)은 `toggle_button`. `■`/`□` 글자를 라벨에 붙이지 않습니다. 저장소·파일처럼 닫는 문서 탭은 `style::tab`/`segment_button` |
   | 설정 페이지의 항목 | `features/settings_view/parts.rs`의 `card`·`setting`(제목·설명 왼쪽, 컨트롤 오른쪽), 켜고 끄기는 `switch`, 몇 가지 중 하나는 `segments`. 상태를 `On`/`Off` 버튼 라벨로 쓰지 않습니다. 설명 글은 `widgets::dim`이 아니라 `parts::desc`(더 진하고 줄 간격이 넓음). 행을 추가·개명하면 설정 검색의 `search.rs` `entries`도 고칩니다. 문구는 내부 용어(hook, MCP, scrollback) 대신 사용자에게 일어나는 일로 씁니다 |
   | 끌 수 있는 확인창 | 새 `Confirm::change` 키는 `app/dialogs.rs` `confirm_label`에 이름을 넣습니다(Settings와 `:confirm`이 보여 줌) |
   | 배지·상태 태그 | `badge` / `status_tag` / `name_tag`. 섹션·패널이 담은 개수는 `count_badge`/`counted_title`(제목에 `(n)`을 붙이지 않음. 트리의 폴더 행은 `(n)` 그대로). 로컬 변경 개수는 `change_count`(라이트 테마의 `warning()`은 글자용이라 채우면 갈색이므로 전용 토큰을 씀) |
   | 패널 | `panel_with_action` / `panel_with_header` / `panel_fit_with_action` / `side_panel`. 머리글이 없는 상자는 `boxed`(패널 여백) / `card`(가장자리까지), 화면 상단 알림 줄은 `banner(t, Tone, ..)` |
   | 제목 | `panel_title`(대문자로 적어 넘김), `window_title`, `t.title()` |
   | 떠 있는 상자·테두리 | `style::modal` / `floating_panel` / `banner` / `focus_ring` / `box_border` / `control_border`. `Border { radius: 0.0, .. }`를 직접 쓰지 않습니다 |
   | 여백·간격·행 높이 | `t.pad(y, x)`, `t.pad_x(x)`, `t.gap(n)`, `t.window_pad()`, `t.row(배율)`. 인자는 Look의 여분(`extra_padding`, `extra_gap`)을 더하기 전 값입니다 |
   | 간격·여백 숫자 | `theme::space`(`XXS` 2 … `XXXL` 32). 0·1 말고는 숫자를 직접 쓰면 테스트가 실패합니다 |
   | 입력칸·제목 | `t.field_pad()`, `t.inline_field_pad()`, `t.control_outline()`, `t.title_size()`, `t.heading_size()` |
   | 색 추가·변경 | `theme`의 대비 테스트(글자 4.5:1, 입력칸 윤곽·포커스 링 3:1)를 여섯 테마가 통과해야 합니다 |
   | 둥근 상자 안의 상자 | `style::inset`, `t.ring_room()`, `t.focus_room()`으로 모서리를 덮지 않게 합니다 |
   | 글자 폭 계산 | `t.letter_cols(c)`, `t.glyph_width()`, `format::truncate_measured`. 가로 스크롤 폭은 데이터가 바뀔 때 `TextWidth`로 재고 `view()`에서는 `t.text_width(폭)`만 부릅니다 |
   | 내용만큼만 높은 창 안의 목록 | `widgets::scroll_up_to(내용, 최대 높이)`. 키로 고르는 목록이면 `vertical_scroll(내용).id(…)`와 `nav::reveal_piece` |

   새 테마는 `presets/mod.rs`의 `PRESETS`·`CHOICES`에 등록합니다. 시스템 밝기를 따르는 키는 `FOLLOW_SYSTEM`에 둡니다.
2. **색은 토큰만** 씁니다. 파일 상태 글자는 `widgets::change_color(t, code)`로 정합니다. 예외는 에이전트 제품 마크(`widgets::agent_logo`)와 welcome 화면의 gf 로고(`welcome/logo.rs`)뿐이며 브랜드 색 그대로 그립니다. 본문·보조 문구의 대비 4.5:1은 테스트가 확인합니다.
3. **긴 목록은 `virtual_list`** 를 씁니다. 줄 높이는 함수 하나(`row_height(t)`)로 정의해 뷰와 키보드 이동이 같이 쓰고, 스크롤 id는 `const`로 둡니다. 파일 내용을 보여 주는 행은 `widgets::pin::pin`으로 줄 번호를 고정합니다.
4. **빈 상태는 안내로** 채웁니다: `widgets::empty_hint(t, "무엇을 하면 채워지는지")`.
5. **단축키는 발견 가능하게** 툴팁(`widgets::tip`)과 `:help`(`app/prompt_commands.rs`)에 적습니다.
   - 문구에는 **mac 글리프와 기본 키**를 씁니다(`⌘⇧Z`). `widgets::mono`/`dim`이 다른 운영체제 표기와 사용자가 옮긴 키로 바꿔 그립니다. `text()`를 직접 부르면 바뀌지 않습니다.
   - 새 전역 ⌘ 단축키는 `keymap::ACTIONS`(옮길 수 있음)나 `keymap::reserved`(고정)에 넣습니다.
6. **툴바에는 git 주요 명령만** 둡니다. Find in Files는 ⌘⇧F와, 메인 영역의 `+` 메뉴(`app/new_menu.rs`)로 여는 Files 탭 헤더의 `⌕` 버튼에 있습니다. refresh는 감시기가 대신해 누를 일이 드물어 상태줄 맨 오른쪽에 `↻`로 둡니다. 패널 토글은 그 패널 안에 둡니다.
   - 두 줄 모두 오른쪽 끝 버튼의 자리를 먼저 잡고 나머지를 잘라, 창이 좁아도 줄 높이와 버튼 위치가 그대로입니다.
   - 화면 버튼이나 `+` 메뉴에 있는 동작은 앱 메뉴(`features/menu_bar`)에 다시 넣지 않습니다. 규칙은 [FEATURES.md](FEATURES.md) "앱 메뉴"에 있습니다.
7. **삭제·변경은 `App::confirm`을 거칩니다.** 실행할 작업은 `dialogs::Purpose` variant로 추가합니다. `delete`·`change`의 구분과 확인하지 않는 경우는 §4-3의 5번에 있습니다.
8. **메뉴는 `features/context_menu`** 를 재사용합니다.
   - 데이터를 지우는 항목은 `Entry::delete`(빨강, 확인창과 같은 색), 기록을 다시 쓰거나 되돌리기 번거로운 항목은 `Entry::caution`(노랑)입니다. 둘 다 구분선 아래 맨 마지막 그룹에만 둡니다. 나중에 덧붙이는 항목은 `Menu::add_group`으로 그 위에 넣고, 테스트에서 `menu.caution_last()`를 확인합니다.
   - 같은 동작은 같은 글자를 씁니다: `y` copy, `x` open in editor, `f` reveal, `c` clear selection, `d` delete·discard·remove. 패널의 한 글자 단축키와 메뉴 글자도 같게 둡니다.
   - 항목 이름은 소문자로 시작합니다(고유명사 제외). 메뉴 밖에서도 되는 키는 `.shortcut("⌘C")`로 붙입니다.
9. **긴 작업은 비동기**로 처리하고 결과는 명령 로그와 flash에 남깁니다. 몇 분씩 이어지는 상태는 `spinner_frame(tick)` 대신 `widgets::spinner`를 씁니다(스스로 다시 그려 `view()`를 다시 만들지 않음). 이벤트를 받지 않으므로 버튼 안에 넣습니다.
10. **안내 문구**
    - 화면에 보이는 이름만 씁니다. "main tree", "linked" 같은 내부 용어는 쓰지 않습니다.
    - 용어: 작업 트리는 *worktree*, 그 디렉터리는 *folder*, 돌아갈 브랜치는 *base*.
    - 다이얼로그 본문은 2줄 이내입니다(무슨 일인지, 결과). 해당하는 경우에만 경고를 한 줄 더합니다.
    - 버튼은 동작으로 씁니다(`Remove`, `View detached`).
    - 개수는 `widgets::format::count`(`1 commit`, `3 commits`), 저장소 안 경로는 `format::repo_path`(항상 `/`), 폴더는 `format::tilde`를 씁니다.
    - 툴팁·메뉴 힌트는 소문자로 시작하는 짧은 구로 결과를 말합니다(`delete its folder; the branch stays`).

### 4-1. 운영체제별 차이

- 운영체제별 코드는 gf-app에서는 `src/platform/`, 하위 크레이트에서는 `gf_core::tool_path`에 둡니다. 예외는 `gf_agent::transport`(브리지를 작게 빌드), tokio `Command`를 쓰는 gf-git runner, gf-test-support입니다. `features/`·`app/`·`widgets/`의 제품 코드에는 `cfg!`를 쓰지 않습니다.
- `HOME`을 직접 읽지 않고 `platform::home_dir()`을 씁니다. `text_input` placeholder처럼 `widgets::mono`를 지나지 않는 단축키 문구는 `platform::keys::local`로 직접 바꿉니다.
- **서브프로세스**: Finder·Dock에서 띄운 앱은 셸의 PATH를 받지 못합니다. `tool_path()`가 로그인 셸의 PATH를 더하므로, git을 동기로 부를 때는 `tool_path::git_command()`를 쓰고 새 서브프로세스는 `hide_console`을 거칩니다(Windows 콘솔 창 숨김).
- **실제 경로**: `std::fs::canonicalize` 대신 `platform::canonicalize`(하위 크레이트는 `tool_path::without_verbatim`)를 씁니다. Windows의 `\\?\` 접두어가 남으면 git·탭의 경로와 달라집니다. `Repository::common_dir()`은 접두어가 남은 경로이므로 git에 넘기지 않습니다. 메인 워크트리의 위치는 `Repository::main_tree()`로 묻습니다.
- **Windows**: 실행 비트는 항상 `false`이고, undo의 심볼릭 링크 복원은 `Unsupported`입니다. `GIT_EDITOR`·`GIT_SEQUENCE_EDITOR`는 Git for Windows의 sh가 실행하므로, 에디터 명령을 바꾸면 백슬래시·한글·공백 경로에서 reword/squash를 확인합니다.
- **테스트**는 macOS와 Windows에서 돌아야 합니다. 고정 경로 대신 `tempfile`을 쓰고, 플랫폼 전용 테스트에는 `#[cfg(...)]`와 이유를 적습니다.
- **CI**(`.github/workflows/ci.yml`)는 PR과 `develop` 푸시에서 macOS·Windows로 fmt·clippy·nextest를 돌립니다. 스윕은 돌리지 않습니다. 3분이 넘은 테스트는 죽이고 두 번까지 다시 돌립니다(통과하면 FLAKY). Windows에서 멈춘 테스트의 스택은 "Hung tests" 단계에 나옵니다.
- **문서 CI**(`.github/workflows/docs.yml`)는 `*.md`·`docs/`·`website/`가 바뀌면 `python3 scripts/check-docs.py`로 상대 링크·이미지·앵커와 사이트의 `?v=N` 일치만 확인합니다. 문서만 바뀌면 위 CI는 돌지 않습니다. 외부 링크는 확인하지 않습니다.
- **Windows 개발 환경**: Visual Studio Build Tools 2022(C++), Git for Windows, 짧은 저장소 경로, `core.longpaths true`, `core.autocrlf false`.

### 4-2. 디자인 방향

터미널에 익숙한 키보드 조작을 쓰되 모양은 데스크톱 앱에 가깝습니다: Inter 글꼴(코드·diff·해시·로그·프롬프트는 고정폭), 회색 컨트롤, 선 아이콘, 강조색은 주 동작과 포커스에만. 컴포넌트 설계의 기준은 [design-system/](design-system/README.md)입니다.

| 색 테마(System/Dark/Light) | 설정 키 | 기본 모서리 |
|---|---|---|
| Default(기본) | `studio*` | 둥근 |
| Indigo | `modern*` | 둥근 |
| Warm | `system`, `dark`, `light` | 각진 |

- 밀도(`appearance.density`: comfortable 기본, compact)는 테마와 무관하게 높이와 여백만 바꿉니다.
- 설정 키는 예전 이름 그대로입니다(저장된 설정 호환). `appearance.corners`가 없으면 위의 기본 모서리를 씁니다.
- 접미사 없는 이름은 OS 밝기를 따릅니다.
- 상태색의 의미는 모든 테마에서 같습니다: 추가=green, 삭제=red, 브랜치=cyan, 태그=yellow, HEAD=magenta.
- 고정폭 글꼴은 macOS 시스템 고정폭, Windows Cascadia Mono → Consolas입니다.
- 하단 프롬프트(`gf ❯`)는 기본으로 숨기고 ⌘L·`/`나 명령 로그(⌘J)로 엽니다.
- 저장소 탭은 프로젝트마다 하나이고, 프로젝트 이름과 그 탭이 보여 줄 워크트리의 브랜치를 표시합니다([FEATURES.md](FEATURES.md#저장소-탭)).

### 4-3. 상호작용 원칙

터미널 느낌이지만 사용성은 일반 GUI 이상이어야 합니다.

1. **마우스와 키보드 모두 1급**: 모든 동작을 클릭으로도, 단축키·명령줄로도 할 수 있습니다.
2. **발견 가능성**: 단축키를 버튼 라벨·툴팁·상태줄에 표시하고 `:help`에 적습니다.
3. **빈 상태를 안내로**: 무엇을 하면 채워지는지 한 줄로 알립니다.
4. **즉각적인 피드백**: 실행 중에는 스피너·진행률, 결과는 상태줄과 명령 로그에. 오류는 git 원문과 다음 행동을 함께 보입니다. 비활성 버튼의 이유와 오류 해결 방법은 호버에만 두지 않습니다.
5. **안전장치**: 삭제·변경은 `App::confirm(Confirm::…)`(`app/dialogs.rs`)을 거칩니다.
   - `Confirm::delete`(빨강): 데이터를 지우는 작업(discard, 브랜치·태그·stash 삭제, force push). 클릭 필수(Enter 불가), 건너뛰기 불가.
   - `Confirm::change`(노랑): 작업 트리·HEAD·원격을 바꾸는 작업(checkout, stash apply/pop, amend, 태그 push). 무엇이 바뀌고 되돌릴 수 있는지 적습니다. "다시 묻지 않기"가 있고 `:confirm reset`으로 되돌립니다.
   - 이번에 잃을 것이 없으면 `.skip_if(..)`로 묻지 않습니다(여전히 `confirm`을 거침). 예: HEAD가 브랜치에 있고 진행 중인 작업과 변경이 없을 때의 로컬 브랜치 checkout. 원격 브랜치 checkout은 브랜치를 새로 만들므로 항상 확인합니다.
   - Pull은 fast-forward면 바로 실행하고, 갈라졌거나 로컬 파일과 겹치면 확인합니다. Push는 바로 실행하고, 거절이 예상되거나 원격 ref를 강제로 바꾸는 설정이면 확인합니다.
   - 확인하지 않음: stage/unstage, 사용자가 프롬프트에 직접 입력한 git 명령, 결과를 미리 보여 주고 ⌘Z로 되돌릴 수 있는 작업(충돌 해결기의 `save & stage`, 파일 보기와 Settings 역할의 `save`), 사용자가 직접 쓴 글을 PR/MR로 보내는 것(댓글·리뷰).
6. **상태 유지**: 탭 전환·새로고침 후에도 선택, 스크롤, 접힘을 유지하고 재시작하면 탭과 열려 있던 에이전트를 복원합니다.
7. **큰 클릭 영역**: 행 전체를 클릭할 수 있고 hover를 표시합니다.
8. **익숙한 관례**: 플랫폼 단축키, git 용어 그대로, 색 의미 일관.
9. **폴더 드래그&드롭으로 열기**, 경로 입력에서 `~` 확장(Windows는 `C:\x`, `\\server\share`도).

## 5. 키보드

- **키를 받는 순서**(`app/focus.rs`): 열린 메뉴 → 다이얼로그 → 포커스된 입력창 → 활성 패널(`Pane`) → App 기본 동작(`←/→/Enter` 패널 이동, `⇥` 순환, `/` 프롬프트). 터미널에 포커스가 있을 때는 [FEATURES.md](FEATURES.md) "내장 터미널"을 봅니다.
- **새 패널 연결**
  1. `nav::Pane`에 variant를 추가하고 `App::panes()`에 화면 순서대로 넣습니다.
  2. 피처에 `nav(&self, nav: Nav, …) -> Option<Moved<Message>>`를 구현합니다. 쓰지 않는 키는 `None`, 썼지만 할 일이 없으면 `Some(Moved::stay())`입니다. 이동은 `nav::step`, 선택 보이기는 `nav::reveal`을 씁니다.
  3. `focus.rs`의 `nav_pane`에 arm을 추가합니다.
  4. `view`에서 `focus::pane_frame(t, Pane::X, active, element)`로 감쌉니다.
  5. 피처의 선택 메시지에서 `self.focus_pane(Pane::X)`를 부릅니다(클릭으로 활성화).
- 글자 키는 물리 키 기준(`to_latin`)으로 처리합니다. 한글 입력 상태에서도 동작해야 합니다.
- 입력창에 `.id(CONST)`를 주면 `pointer.field_at_key()`로 포커스를 구분할 수 있습니다.
- 프롬프트로 포커스를 돌릴 때는 `self.restore_focus()`를 씁니다. `operation::focus(PROMPT_ID)`를 직접 부르지 않습니다.

## 6. git 연산 추가 (gf-git)

1. `backend/mod.rs`의 해당 영역 trait에 메서드를 추가합니다: `fn x(&self, …) -> impl Future<Output = Result<T>> + Send;`
2. `ops/<topic>.rs`의 `impl XxxOps for CliBackend`에 구현합니다. 읽기는 `self.read(self.command([...]))`, 쓰기는 `self.exec(...)`입니다. 사용자 입력이 ref 자리에 들어가면 앞에 `--end-of-options`를 붙입니다.
3. `routes.rs`에 `Repository::x`를 추가해 백엔드를 고릅니다. gix 구현은 [GIX_MIGRATION.md](GIX_MIGRATION.md) §4를 따릅니다.
4. 파서는 순수 함수로 만들고 실제 git 출력으로 단위 테스트합니다. 시나리오 테스트는 `crates/gf-git/tests/`에 둡니다.
5. 여러 크레이트가 쓰는 타입은 `gf-core::model`에 둡니다.
6. git의 stderr로 분기할 때는 영어 원문으로 매칭합니다(`GitRunner`가 `LANGUAGE=en`으로 실행).

## 7. 성능 규칙

성능이 최우선입니다. 이름이 나온 기존 코드를 기준으로 삼습니다.

1. **새로고침은 요청만 합니다.** `App::request_parts(id, Parts::…)`, 바뀐 파일을 알면 `App::request_touched(id, parts, Touched::paths(..))`를 부릅니다. `load_snapshot`을 직접 부르지 않습니다. 실제 로드는 `App::load_due`가 정합니다.
   - 탭당 로드는 하나이고 보이는 탭이 먼저입니다. 로드 중 들어온 변경은 다음 로드로 넘어갑니다.
   - 백그라운드 탭은 파일·index 변경을 미루고 refs·config 변경은 바로 읽습니다(탭에 브랜치 이름이 보이므로).
   - 같은 저장소의 다른 워크트리 탭은 refs를 공유합니다(`App::request_shared_refs`). 연결된 워크트리 탭의 감시기는 공통 디렉터리도 봅니다. 브랜치 ref가 거기에 쓰이기 때문입니다(`SharedRefsChanged`).
   - 연결된 워크트리인지는 `Repository::is_linked_worktree`로 묻습니다. 경로를 비교하면 Windows에서 틀립니다.
   - 안전망: HEAD가 바뀐 로드가 refs나 submodules를 읽지 않았으면 이어서 읽습니다(`parts_behind_head`).
2. **필요한 부분만 다시 읽습니다.** 히스토리는 `history_key`가 같으면, 열린 diff는 `Touched::includes`가 아니면 다시 읽지 않습니다. 캐시 키는 내용이 같음을 보장하는 값(크기+수정 시각, `Arc` 동일성)으로 정합니다.
3. **`view()`에서는 보이는 것만 계산합니다.** iced는 메시지마다 화면 전체를 다시 만듭니다.
   - 목록 전체를 훑는 계산은 백그라운드 로드에서 끝내 데이터에 담습니다(`Snapshot.badges`, `LoadedDiff::new`). 안 되면 `widgets::memo::Memo`를 씁니다.
   - 페이지로 늘어나는 목록은 `paged::Paged`에 덧붙입니다. `Vec`을 복사하면 macOS 할당자가 큰 블록을 쥐고 있습니다(8만 커밋 스크롤에서 905MB → 193MB).
   - 수십만 개가 될 수 있는 조각마다 `String`을 두지 않습니다. 버퍼 하나와 범위·길이로 표현합니다(`Hunk`, `highlight::Spans`).
   - 크기에 끝이 없는 출력에는 상한을 둡니다(`gf_git::DIFF_LIMIT`, `LARGE_DIFF_LINES`, `RunOptions::max_stdout`).
4. **canvas는 내용을 키로 캐시합니다**(`graph_canvas.rs`의 `RowCache`). virtual list가 위젯을 다른 행에 재사용하므로 위젯 기준 키는 틀립니다.
5. **UI 스레드에서 git·파일 I/O를 하지 않습니다.** git은 `Task::perform`, 파일을 훑는 작업은 `spawn_blocking`으로 합니다.
6. **git 프로세스 수를 줄입니다.** 결과가 같고 빠르면 gix를 쓰고, 독립된 읽기는 `tokio::join!`으로 동시에 돌립니다(`Snapshot::load`는 두 라운드). 감시기 이벤트마다 프로세스를 띄우지 않습니다. 초당 수십 번 오는 이벤트는 App 메시지로 만들기 전에 합칩니다(`terminal/pace.rs`).
7. **측정합니다.** 최적화는 결과가 같다는 테스트와 함께 넣습니다.

   | 대상 | 방법 |
   |---|---|
   | 멈춤(재현되지 않을 때) | 로그의 `gf::stall`: 50ms 넘게 걸린 `update`·`view`와 그 메시지 이름. `the UI thread was held`는 그 밖(레이아웃, 그리기, GPU 대기, 시스템 부하)이고 macOS에서만 남습니다. `app_ms`가 작으면 gf의 update·view가 원인이 아닙니다 |
   | 로드 시간 | `RUST_LOG=gf=debug`의 `snapshot loaded` |
   | gix와 CLI | `crates/gf-git/tests/gix_bench.rs`(GIX_MIGRATION.md §5) |
   | 메모리 | [tools/mem-bench](../tools/mem-bench/README.md), 다른 GUI와 비교는 [tools/gui-bench](../tools/gui-bench/README.md). macOS에서는 `footprint -p <pid>`도 봅니다 |
   | 프레임 시간(GPU 제외) | `GF_SHOT_REPO=<저장소> cargo test --release -p gf-app -- --ignored --nocapture times_of_a_frame` |

## 8. 테스트

- **피처**: UI 없이 `State::update`/`nav`를 부르고 `Update.output`·`Moved.message`를 `matches!`로 검사합니다. 토큰은 `crate::theme::preset("dark")`입니다.
- **App 전체**: `ui_sweep::Ui`로 실제 `App`을 창 없이 조작합니다(`Ui::open_with`, `ui.click("label")`, `ui.send(Message::…)`, `ui.shows(..)`, `ui.flash()`).
  - 저장소를 바꾸는 동작은 `regression_tests.rs`, 키 라우팅은 `keyboard_tests.rs`에 둡니다. 기존 기능을 바꾸기 전에 지금 동작을 고정하는 테스트를 먼저 추가합니다.
  - `Effects::repo_changed()`를 읽으려면 `ui.watch_repo()`를 먼저 부릅니다. 안 부르면 panic합니다.
  - 드롭다운 목록은 오버레이라 `click`이 글자를 찾지 못합니다. 메시지를 직접 보냅니다.
- **스윕**: `ui_sweep/sweeps.rs`에 두고, 다른 스윕을 기준으로 삼으면(`sweep_beyond`) `tools/sweep/run.sh`의 `beyond`에도 적습니다. `GF_SWEEP_DEPTH=2`는 열린 화면에서 열리는 화면까지 훑고, `GF_SWEEP_PROFILE=1`은 단계별 시간을 출력합니다(`--nocapture`).
- **gf-git**: 커밋이 수백 개 필요하면 `TestRepo::commit_many`를 씁니다. gix 구현은 `tests/gix_contract.rs`에서 CLI와 비교합니다.
- **서버 연동**: `credential.helper = store --file=<임시 파일>`과 `url.<로컬 경로>.insteadOf`로 네트워크 없이 테스트합니다(`with_store_helper`, `example_server`). 개발자의 키체인과 에이전트 설정을 건드리지 않습니다. 실제 GitLab 테스트의 준비와 실행은 `ui_sweep/gitlab_e2e.rs`에 있습니다.
- **호스팅 API**: 제공자는 `gf_hosting::testing::FakeServer`로 테스트합니다. 공통 동작을 바꾸면 두 제공자에 같은 시나리오를 돌리는 `gf-hosting/tests/contract.rs`에 넣습니다. 문서와 실제 응답이 다를 수 있으므로 GitLab 쪽을 바꾸면 `gf-hosting-gitlab/tests/live.rs`를 실제 서버에 돌립니다(실행 방법은 파일 맨 위). 막 띄운 서버는 첫 요청이 1분 넘게 걸리므로 먼저 프로젝트를 하나 만들어 보고, `--test-threads=3`을 씁니다.
- **프로세스 비용**: nextest는 테스트마다 프로세스를 새로 띄우므로 프로세스당 한 번 하는 일도 테스트 수만큼 듭니다. 그래서 `.cargo/config.toml`의 `GF_NO_LOGIN_SHELL`로 로그인 셸을 부르지 않습니다. 환경 변수를 비우고 git을 띄우는 테스트는 `PATH`를 `gf_test_support::git_path()`로 줍니다(macOS의 `/usr/bin/git`은 환경이 비면 명령마다 Xcode를 다시 찾습니다).
- 테스트 이름은 동작을 문장으로 씁니다(`shell_exits_leave_history_find_focused`).

## 9. 코드 스타일

- 모듈 맨 위에 `//!`로 목적을, 공개 항목에 `///`로 "왜"를 적습니다.
- `unwrap()`은 테스트에서만 씁니다. 그 밖에는 `?`나 `expect("이유")`를 씁니다.
- 오류 분기는 문구가 아니라 `GfError` 변형으로 합니다. `GfError`는 `Clone`이라 `Message`에 그대로 싣고, `to_string()`은 화면에 보일 때만 합니다.
- 파일 I/O 오류에는 경로를 붙입니다: `std::fs::write(&p, b).at(&p)?`(`gf_core::IoResultExt`).
- 파일이 약 800줄을 넘으면 역할별 하위 모듈로 나눕니다.

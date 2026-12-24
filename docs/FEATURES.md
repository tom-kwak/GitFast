# 기능별 결정과 함정

해당 기능을 고칠 때 그 절만 읽습니다. 코드만 보고는 알기 어려운 결정, 이유, 깨뜨리기 쉬운 동작만 적습니다. 화면의 세부 동작은 코드와 테스트가 기준입니다.

| 절 | 코드 |
|---|---|
| [화면 배치](#화면-배치) | `app/layout.rs` |
| [워크트리 패널](#워크트리-패널) | `features/worktrees`, `app/worktree_ops.rs` |
| [diff·파일 보기·blame](#diff파일-보기blame) | `features/diff_view`, `features/code_view`, `features/blame_view` |
| [충돌 해결기](#충돌-해결기) | `features/conflict_view` |
| [히스토리와 히스토리 검색](#히스토리와-히스토리-검색) | `features/history`, `app/history_search.rs`, `app/reveal.rs` |
| [Find in Files](#find-in-files) | `features/find_in_files`, `app/find_in_files.rs` |
| [내장 터미널](#내장-터미널) | `features/terminal`, `app/terminals.rs`, `vendor/iced_term` |
| [외부 에디터](#외부-에디터) | `app/editor.rs`, `platform/editors.rs` |
| [Jira 링크](#jira-링크) | `app/jira.rs`, `gf-config/src/jira.rs` |
| [계정과 로그인](#계정과-로그인) | `app/settings.rs`, `gf-git/src/ops/credential.rs` |
| [호스팅 API](#호스팅-api) | `gf-hosting`, `gf-hosting-{github,gitlab}` |
| [PR·MR 화면](#prmr-화면) | `features/change_requests`, `app/change_requests.rs`, `gf-git/src/ops/incoming.rs` |
| [앱 업데이트](#앱-업데이트) | `app/update.rs`, `platform/update.rs`, `gf-update` |

에이전트 연동은 [AI_INTEGRATION.md](AI_INTEGRATION.md)에 있습니다.

## 화면 배치

- History는 표시할 diff나 blame이 없으면 메인 영역 전체를 씁니다. 상세 영역의 기본 비율은 60:40이고 저장된 비율이 우선입니다. 구분선을 두 번 클릭하면 기본값으로 돌아갑니다.
- 창이 좁아지면 `Splitters::column_limits`가 사이드 패널의 **표시 폭만** 줄입니다. 저장한 폭과 열림 상태는 바꾸지 않습니다.
- 메인 영역의 탭은 History와 Working Tree만 항상 있고 닫을 수 없습니다. 나머지는 `+` 메뉴(⌘N, `app/new_menu.rs`)로 열고 `×`로 닫습니다. 메뉴의 에이전트는 `provider::ALL`에서 만들며 설치하지 않은 것도 보입니다(고르면 Settings → AGENTS). 이름을 직접 적지 않습니다.
- 상태줄은 항목을 적게 두고 다른 곳에 있는 정보를 반복하지 않습니다. 오른쪽 활동 칸은 하나만 보입니다: clone 진행 > 작업 중 > 최근 결과. 결과는 5초 뒤 사라지고 오류는 Esc나 클릭까지 남습니다.

## 워크트리 패널

- 메인 워크트리 카드는 맨 위에 고정하고 연결된 워크트리만 스크롤·정렬합니다. 메인이 base라는 오해를 주지 않도록 트리 선으로 잇지 않습니다.
- 새 워크트리 폴더(`worktrees_home`)는 메인 트리 옆의 `<repo>-worktrees`입니다. 서브모듈은 부모 저장소에 미추적 파일로 잡히지 않게 가장 바깥 부모 옆의 `<parent>-<서브모듈 경로>-worktrees`를 씁니다.
- 연결된 워크트리의 탭에서 브랜치를 떠날 때는 변경이 없어도 한 번 묻습니다(`App::leaves_worktree_branch`). "다시 묻지 않기" 키는 `checkout`과 별개인 `worktree-checkout`입니다. 새 브랜치 확인은 전환하지 않고 만드는 선택지가 있어 항상 묻습니다(`Confirm::always`).
- `EDITING`은 미커밋 변경이 있고, 최근 2분 안에 파일이 수정됐거나 연속 조회 사이에 경로별 Git 상태가 바뀌었을 때 표시합니다. 첫 조회와 2분 넘게 끊긴 뒤의 조회는 파일 수정 시각만 봅니다.
- 카드는 모두 같은 높이입니다(목록과 드래그 위치 계산). 에이전트가 있으면 모든 카드가 한 줄 커집니다(`State::row_height`).
- 겹침 경고의 비교 규칙은 [GIX_MIGRATION.md](GIX_MIGRATION.md) §2 `worktree_status`·`both_changed`에 있습니다.

## diff·파일 보기·blame

- diff 로딩을 바꿀 때는 `features/diff_view/loading.rs`의 요청 생성과 결과 수락 조건을 함께 봅니다. App은 `RepoId`와 패널 역할로 결과를 전달하고, 최신 요청만 본문을 교체합니다. 늦게 온 구문 강조는 계산에 쓴 diff에만 붙입니다.
- 2만 줄이나 1 MiB를 넘는 diff는 ⏎를 누를 때까지 그리지 않고, `DIFF_LIMIT`(32 MiB)를 넘으면 읽지 않습니다.
- 인라인 비교의 복사는 ASCII `-`·`+`를 붙이고, 좌우 비교의 복사는 활성 열의 원문만 담습니다. 원래 줄바꿈을 유지합니다.
- blame 열(⌥⌘B)은 작업 트리 파일과 리비전에서만 켜집니다. git blame에는 index가 없어서 스테이지 버전에서는 숨깁니다. blame 줄 수가 읽어 둔 파일과 다르면 그사이 파일이 바뀐 것이므로 그리지 않습니다.
- `pin`으로 고정한 폭이 목록의 절반을 넘으면 고정하지 않습니다(`pin::pinned_width`). 찾기로 일치를 드러낼 때는 고정된 폭을 빼고 스크롤합니다(`file_search::reveal_match`).

## 충돌 해결기

- 세 열(ours, result, theirs)은 세로 스크롤 하나를 같이 쓰고 가로는 열마다 따로 움직입니다(`widgets::shift`). 편집기는 가운데 열 위에 겹쳐 열리고 한 줄 높이가 비교 한 행과 같습니다. 줄이 늘면 빈 행을 확보하므로(`Layout::with_room`, `with_tail`) 편집기가 따로 스크롤하지 않습니다.
- 한쪽을 고른 뒤 다른 쪽을 누르면 뒤에 덧붙입니다(ours + theirs).
- `accept <branch>`는 바로 stage하지 않고 결과 열에 그쪽 파일 전체를 보여 줍니다(`FileEdit::take`). `save & stage`가 `take_side`로 가져옵니다.
- `save & stage`는 **확인창 없이** 실행합니다. 결과를 보고 누르고 ⌘Z로 되돌릴 수 있기 때문입니다. 미리보기가 없는 경우(블록 없는 파일의 `whole file`, 삭제 받아들이기)는 확인합니다.
- ⌘Z/⌘⇧Z는 선택과 전체 편집을 한 줄의 기록으로 되돌립니다. 직접 편집 중에는 ⌘Z와 Esc가 편집기 몫입니다.
- 직접 편집에 Git 마커가 남아 있으면 적용할 수 없습니다.
- 읽기 결과는 저장소·경로·요청 번호가 맞을 때만 씁니다. 저장은 `gf-git`이 워킹 트리와 인덱스를 검증한 뒤 해당 경로만 stage합니다.
- 저장하면 다음 충돌 파일을 엽니다. 남은 충돌이 없으면 진행 중인 merge·rebase를 이어 가는 버튼이 됩니다(`finish_label`).

## 히스토리와 히스토리 검색

- 50행보다 먼 부모로 가는 선은 긋지 않고 `↓부모해시`·`↑자식해시`로 끊습니다. 끊지 않으면 git.git 같은 저장소에서 레인이 수백 개가 됩니다.
- Find(⌘F)는 Files와 Commits 두 모드가 입력창과 목록 키를 같이 씁니다(⇥로 전환).
  - Files는 현재 그래프 범위가 아니라 기준 커밋(전체 브랜치에서는 HEAD)의 트리를 찾습니다.
  - Commits는 현재 그래프의 범위 전체를 찾습니다. 로드한 행 수와 관계없고, 범위 밖의 해시를 입력해도 범위를 바꾸지 않습니다.
- 커밋 검색: 메시지는 제목·본문의 대소문자 무시 고정 문자열(정규식 아님)이고, 16진수 4자리 이상이면 해시 접두어도 찾습니다. 해시 일치가 먼저이고 중복은 한 행입니다. 최대 100건(`COMMIT_SEARCH_LIMIT`)입니다.
- 입력이 150ms 멈추면 조회합니다. 저장소·모드·범위·요청 세대가 모두 맞는 응답만 반영하고, 검색어·모드·범위가 바뀌면 이전 조회를 취소합니다. 새 응답 전에는 이전 행의 클릭과 ⏎를 막습니다.
- 후보를 화살표로 옮길 때는 diff를 읽지 않습니다. 확정할 때 한 번 읽습니다.
- 고른 커밋이 아직 로드되지 않았으면 현재 범위의 이력을 늘려 찾습니다(`app/reveal.rs`). 취소하면 열기 전의 선택과 스크롤로 돌아갑니다.

## Find in Files

- ⌘⇧F, `:find`. 내용은 `git grep`, 이름은 `Repository::searched_files`가 동시에 찾습니다. 파일 이름 일치는 최대 50개, 결과는 2,000줄(`GREP_LIMIT`)까지입니다.
- git은 한 줄 안의 일치 위치를 하나만 주므로 같은 조건의 Rust 정규식으로 워커에서 다시 계산합니다. Rust 문법과 맞지 않는 정규식은 git의 `--column` 위치만 표시합니다.
- 응답은 `RepoId`와 검색 세대로 확인합니다. 결과는 탭마다 보관하고, 파일 보기에서 Esc를 누르면 결과로 돌아옵니다(`App::find_return`).
- 목록 위젯은 다시 그려지면 맨 위에서 시작하므로 저장한 위치로 스크롤합니다(`State::reshown`).
- macOS 밖에서는 AltGr이 Ctrl+Alt로 들어옵니다. 문자를 만든 입력을 ⌘⌥ 조합으로 보지 않습니다(`platform::keys::types_with_alt_gr`).

## 내장 터미널

동작의 기준은 VS Code 터미널(목록, 그룹 분할)이고, 셸 안의 키는 macOS 터미널과 Windows Terminal 관례입니다.

**배치와 포커스**

- 기본 위치는 메인 영역의 `Terminal` 탭입니다. ⇧F12나 헤더 버튼으로 하단 패널과 오가고, 위치는 모든 저장소 탭이 공유합니다(`[appearance] terminal_in_tab`). 옮겨도 셸을 다시 시작하지 않습니다.
- F12(macOS는 ⌘T도)로 열고 닫습니다. Windows의 Ctrl+T, Ctrl+C/V/K, Ctrl+\는 셸에 양보합니다. 판단은 `platform::keys::terminal_key`에 있습니다.
- 셸이 포커스를 가지면 키는 셸로 갑니다(`App::terminal_has_focus`). 화면을 덮는 창이 열려 있으면 받지 않습니다(`App::terminal_accepts_input`).
- 패널을 숨기거나 탭을 바꿔도 셸은 유지되고, 저장소 탭을 닫으면 PTY를 정리합니다. 셸과 분할 상태는 저장하지 않습니다.

**셸 목록과 분할**

- 목록은 숨기지 않고 좁히기만 합니다(`terminal_list_narrow`). 숨은 셸의 권한 대기와 새 출력이 계속 보여야 하기 때문입니다.
- 새 셸(⌘⇧T)은 그룹 없이 서고, 분할(⌘\, Windows는 Ctrl+Shift+5)은 원래 셸의 현재 폴더에서 시작합니다. 폴더를 모르면 탭의 워크트리입니다. 위아래 분할은 없습니다.
- 셸의 폴더가 탭의 저장소 밖이면 `≠`를 표시합니다. 아래에 `.git`이 있는 서브모듈·중첩 워크트리도 다른 저장소로 봅니다. Windows는 셸의 폴더와 실행 중인 프로그램을 알 수 없습니다.

**닫기와 종료**

- `Terminal` 탭의 `×`는 숨기지 않고 셸을 모두 닫습니다. 숨기기는 F12입니다. 실행 중인 프로그램이 있거나 알 수 없으면(Windows) 확인합니다. 저장소 탭 닫기와 gf 종료는 알 수 없는 셸을 세지 않습니다(`State::running`).
- 닫을 때는 목록의 상태가 아니라 그 순간의 PTY를 다시 읽습니다(`Session::current_job`). 막 시작한 프로그램은 목록에 없을 수 있습니다. 프롬프트에서 대기 중이 아니거나 알 수 없으면 확인합니다.
- 셸이 스스로 끝나면 종료 코드와 관계없이 줄을 없앱니다(`exit`는 직전 명령의 코드를 돌려줌). 포커스는 끝난 셸이 키를 받고 있었을 때만 옮깁니다.
- macOS에서는 읽지 않은 출력이 남은 셸이 종료하지 못합니다. 그래서 닫을 때 PTY 마스터의 복사본을 별도 스레드에서 끝까지 읽습니다(`Watch::drain_on_close`).

**크기**

- 새 셸은 보이는 셸의 크기로 시작합니다. 그러지 않으면 바로 실행한 프로그램이 80×50 기준으로 그립니다.
- 크기 변화는 위젯 상태가 아니라 `Terminal::layout_size`와 비교합니다. iced는 다른 셸이 같은 자리에 오면 위젯 상태를 넘겨주므로 다른 탭에서 바꾼 높이를 놓칩니다.
- `redraw`(↻)는 PTY에 한 줄 작은 크기를 알렸다가 되돌립니다. 같은 크기의 SIGWINCH는 Node 기반 TUI가 무시합니다.

**성능**

- 셸의 `Wakeup`은 `terminal/pace.rs`가 합칩니다(보이는 셸 16ms, 숨은 셸 0.5초). 그대로 App에 넘기면 셸을 숨겨도 초당 약 90번 창을 다시 만듭니다. 구독 스트림이 채널을 바로 비워야 PTY 읽기가 막히지 않습니다.
- 그리기용 복사본은 보이는 화면의 셀만 담고, 숨은 셸은 버립니다(`Terminal::release_snapshot`). 링크는 복사본이 아니라 원래 grid에서 찾습니다.
- 스크롤백 기본은 1000줄(`[terminal] scrollback`)이고 열린 셸에도 바로 적용합니다.

**입력과 복사** (`vendor/iced_term`)

- 단축키는 물리 키 위치로 찾습니다(한글 입력 중에도 동작). 셸이 처리한 ⌘C는 전역 diff 복사로 넘어가지 않습니다. 매핑에 없는 ⌘ 조합은 gf에 넘깁니다.
- ⇧Enter는 `ESC CR`, kitty 키보드 프로토콜을 켠 프로그램에는 `CSI 13;2u`를 보냅니다. Alacritty 설정의 `kitty_keyboard`를 켜 두어야 합니다.
- 포커스를 주는 클릭도 실제 클릭한 셀로 보고합니다. 마지막으로 지난 셀을 보고하면 Claude Code가 드래그 선택으로 보고 클립보드를 덮어씁니다(`the_focusing_click_is_reported_where_it_lands`).
- OSC 52 복사는 화면에 보이는 셸의 요청만 받고, 클립보드 읽기 요청은 받지 않습니다.
- 한글·한자·가나·기호에는 기울임체를 요청하지 않습니다(`cell_font`). 해당 글꼴에 기울임체가 없어 □가 나옵니다.
- 셸에서 실행한 명령은 명령 로그와 undo에 남지 않습니다. 파일·ref 변경은 저장소 감시기가 반영합니다.

## 외부 에디터

- 설치된 에디터를 백그라운드에서 찾습니다(macOS 번들 ID, Windows 레지스트리 Uninstall 항목). 목록 순서가 우선순위이고 `[editor] app = ""`이면 처음 찾은 것을 씁니다.
- `[editor] path`는 고른 에디터의 위치라서 다른 에디터를 고르면 지웁니다. 이름은 대소문자까지 같아야 에디터로 봅니다(`Cursor`는 에디터, `cursor`는 명령).
- 사용자 명령에서는 `%TARGET_PATH%`가 경로로 바뀌고, 없으면 맨 뒤에 붙입니다.
- 메뉴 항목은 `context_menu::OPEN_IN_EDITOR`로 만들고 메뉴를 열 때 이름을 넣습니다(`App::name_editor_items`). 열기에 실패하면 Settings → TOOLS를 열어 이유를 보여 줍니다(`App::show_editor_setting`).
- 예전 `[worktrees] editor`는 읽을 때 옮기고, 예전 기본값 `code`는 고르지 않은 것으로 봅니다.

## Jira 링크

- 저장소별 설정이고 기본은 꺼짐입니다. 키는 `Repository::common_dir()`이라 연결된 워크트리가 공유합니다. Cloud와 자체 서버(컨텍스트 경로 포함)를 지원합니다.
- 티켓 키는 메뉴를 열 때만 브랜치 이름과 커밋 메시지에서 찾습니다. 앞뒤에 ASCII 영문·숫자가 붙은 경우만 제외하므로 `fix_PROJ-12`, `PROJ-123을`도 인식합니다.
- 메뉴에는 5개까지, 나머지는 `more Jira issues`에서 10개씩 봅니다(컨텍스트 메뉴는 스크롤되지 않음).
- `settings.toml`의 항목이 틀려도 나머지 설정은 읽고, 무엇이 틀렸는지 Settings와 티켓 열기에서 알립니다.

## 계정과 로그인

- 토큰은 Git credential helper가 보관하고 설정에는 서버와 사용자명만 둡니다. 어떤 자격 증명을 쓸지는 Git이 정합니다. 계정을 고정하려면 URL별 `credential.username`이나 원격 URL의 사용자명을 씁니다.
- 로그인할 때 후보 토큰만 받는 일회용 helper로 `ls-remote --heads`를 시도합니다. 거절되어도 기존 토큰이 남습니다. 공개 저장소는 토큰 없이 읽히므로 성공해도 "도달했다"고만 표시합니다.
- 서비스 API로 토큰 주인을 묻습니다(GitHub `/user`, GitLab `/api/v4/user`). 401이면 저장하지 않습니다. GitLab의 403은 저장소 권한만 있는 유효한 토큰입니다.
- HTTPS 인증 실패로 끝난 작업은 로그인 창을 띄우고, 로그인하면 같은 작업을 다시 실행합니다. 브랜치 삭제는 다시 실행하지 않습니다. SSH 키 거부는 일반 실패입니다.
- credential helper가 없으면 플랫폼 helper를 `--global`로 설정할지 확인하고, 승인하면 로그인을 이어서 저장합니다.
- 인증 대상 서버를 바꾸면 입력한 토큰을 지웁니다. clone URL에 토큰을 넣지 않습니다.

## 호스팅 API

층을 나눈 원칙은 [PLAN.md](../PLAN.md) §7.1, 두 API의 차이는 §7.5에 있습니다.

- 리다이렉트는 `http.rs`가 직접 따라갑니다. reqwest에 맡기면 GitLab의 `PRIVATE-TOKEN` 헤더가 다른 서버(job 로그 저장소)로 넘어갑니다.
- 여러 번 호출하는 일은 첫 호출 뒤의 실패를 `Done.problems`로 돌려줍니다. 전체를 다시 실행하면 PR이 둘 생기거나 댓글이 겹칩니다.
- 한 호스트에 계정이 여럿이면 고르지 않고 `AccountChoice::Several`로 묻게 합니다. URL이 저장되지 않은 사용자를 가리키면 다른 계정이 있어도 `Missing`입니다.
- GitLab은 409를 "이미 MR이 있음"에도 씁니다. 공통 계층은 409를 `Outdated`로 보므로 그런 호출은 `not_outdated`를 거칩니다.
- GitLab의 CI job은 commit status의 링크로 알 수 없습니다. 문서와 달리 19.5는 `target_url`에 `null`을 줍니다. 파이프라인의 job 목록과 ID를 비교합니다.
- GitLab 머지는 `squash: false`를 무시합니다. MR에 squash가 켜져 있으면 먼저 끕니다.
- GitLab "변경 요청"은 19.7부터 지원합니다. 그전에는 웹에서 쓰던 임시 댓글을 모두 게시해야만 됩니다.
- GitHub 스레드의 새 줄은 모두 `DiffLine::Added`로 옵니다(추가된 줄과 그대로인 줄을 구분해 주지 않음). diff에 놓을 때는 새 줄 번호로 맞춥니다.
- 하위 경로에 설치한 GitLab(`https://host/gitlab/…`)은 주소만으로 그룹과 구분할 수 없어 지원하지 않습니다.
- 머지된 요청의 diff는 base 브랜치 끝이 아니라 `ChangeDetail::base_sha`에서 시작합니다. 끝과 비교하면 머지 뒤에는 비어 버립니다.

## PR·MR 화면

- 탭은 `+` 메뉴나 ⌘⇧P로 열었고(`RepoTab::requests_open`) 원격의 프로젝트에 맞는 로그인이 있을 때만 있습니다(`App::request_link`). 로그인 없이 열면 helper의 답을 기다렸다가(`App::go_on_to_requests`) 있으면 화면을, 없으면 로그인 창을 띄웁니다. 원격이 없거나 GitHub·GitLab이 아니면 로그인해도 소용없으므로 안내만 합니다. gf에 저장된 계정을 먼저 보고, 없으면 Git의 credential helper에 있는 로그인을 씁니다. helper에는 서버마다 한 번만 묻고, 찾은 로그인을 gf 계정으로 저장하지 않습니다. 원격은 `upstream`, `origin`, 나머지 순서로 봅니다. 원격이나 계정이 바뀔 때만 다시 계산합니다. `~/.ssh/config`의 호스트 별칭은 풀지 않으므로 탭이 없습니다.
- 탭을 처음 열기 전에는 서버에 묻지 않습니다.
- 목록 행에는 CI 상태가 없습니다. 두 서비스 모두 요청마다 따로 물어야 합니다.
- 프로젝트 자신의 열린 요청은 같은 이름의 로컬 브랜치로, 포크이거나 닫힌 요청은 `pr/12`·`mr/12`로 받습니다. 포크의 브랜치 이름은 `main`일 수 있습니다.
- 같은 이름의 로컬 브랜치가 이미 있으면 옮기지 않습니다. 사용자의 커밋이 있을 수 있습니다. `pr/12`는 앞으로만 옮기고, 서버와 갈라졌으면 그대로 두고 그 브랜치로 계속할지 묻습니다(`Brought::Diverged`).
- 다시 읽기가 실패하면 이전 내용을 두고 오류를 함께 보입니다. head나 base가 바뀌었는지를 이전 내용과 비교해서 diff를 버리기 때문입니다. 댓글과 checks도 각각 같습니다(`Picked::outdated`).
- **새 PR/MR, 편집(제목·본문·리뷰어·라벨 등), 머지는 gf에서 하지 않고 서비스 페이지를 엽니다**(`+ new`, `↗`, 사용자 결정). 옵션과 규칙이 그쪽에 있습니다. 계약의 `create_change`·`merge`는 화면에서 부르지 않고, `edit_change`는 닫기와 다시 열기에만 씁니다. 새 요청 페이지는 브랜치를 push한 프로젝트(포크면 포크)의 것을 엽니다(`published`). `git switch -c topic origin/main`은 upstream이 `origin/main`이므로 upstream 이름만 믿지 않습니다.
- 댓글·답글·리뷰·스레드 해결은 확인 없이 보냅니다. 닫기, draft 전환, 승인 취소, job 재실행, 서비스마다 다른 job 작업은 확인합니다(`write::State::question`, job 작업은 `Risk`).
- 쓰기는 한 번에 하나이고 자동으로 다시 보내지 않습니다. 응답만 끊기고 도착했을 수 있습니다. 성공이든 실패든 서버 상태를 다시 읽습니다. 쓰던 글은 서버가 받을 때까지 남고, 계정이 바뀌거나 로그인이 잠시 없어져도 같은 프로젝트면 남습니다(`State::written_for`). 일부만 성공하면 거절된 것만 남깁니다(`Problem::unsent`). 전부 남기면 다시 보낼 때 이미 올라간 댓글이 겹칩니다.
- 본문, 리뷰 상태, 댓글·리뷰는 overview 하나에 이어서 보입니다. 따로 탭으로 나누면 하나를 읽는 데 계속 오가야 합니다. 입력창은 `c`를 누르기 전에는 한 줄입니다. CI 상태는 checks 탭에만 표시합니다.
- overview는 DESCRIPTION과 COMMENTS AND REVIEWS 두 패널로 나눕니다. 스레드 하나가 카드 하나이고, 댓글마다 아바타 글자와 굵은 이름을 두고 답글은 들여씁니다. 이름과 글이 붙으면 구분되지 않습니다. 답글과 댓글 칸은 닫혀 있어도 입력칸처럼 보입니다(`closed_box`). 글자만 있으면 누를 곳으로 보이지 않습니다.
- UI 글꼴은 Regular와 SemiBold만 있으므로 Markdown의 굵은 글씨는 SemiBold로, 기울임은 보통으로 그립니다(`shipped`). 그러지 않으면 다른 글꼴로 바뀝니다.
- GitHub의 일반 댓글에는 스레드가 없습니다(`Thread::takes_answers`가 `false`). 답글은 원문을 인용한 새 댓글로 보냅니다.
- 보낸 답글은 서버를 다시 읽기 전에 먼저 보이고(`show_sent`), 댓글이나 줄 댓글을 보내면 대화 끝으로 스크롤합니다(`Picked::to_end`).
- Esc는 가장 안쪽에 열린 것 하나만 닫고(`State::escape`) 쓰던 글은 남깁니다.
- 본문, 댓글, 인용한 코드는 드래그로 선택해 ⌘C로 복사합니다(`widgets/select_area.rs`). 여러 댓글에 걸쳐 선택할 수 있고, 작성자, 줄 번호, `+`/`-`는 복사에서 빠집니다. 이 화면에 글을 새로 그릴 때 `text`가 아니라 `passage`를 써야 선택됩니다. 복사 버튼은 두지 않습니다(사용자 결정).
- 헤더의 동작은 제목 오른쪽 끝의 아이콘 둘(`↗` 서비스 페이지, `⋯` 나머지 전부)입니다. 편집과 머지도 `↗`로 합니다. `⋯`(`others`)에는 체크아웃이 맨 위에 있고 `↗`와 겹치는 것은 넣지 않습니다. 새 워크트리와 링크 복사는 사용자가 불필요하다고 해서 뺐습니다. 서버에서 하는 rebase(GitLab)와 update branch(GitHub)도 뺐습니다. 서버 브랜치만 바뀌어 로컬과 갈라지고, 로컬에서 같은 일을 할 수 있습니다. 목록 행의 우클릭 메뉴(`menu`)는 옆에 버튼이 없으므로 `↗`까지 넣습니다. 아직 읽지 않은 요청이면 승인 취소는 빠지고, 체크아웃은 읽은 뒤 이어서 합니다(`Picked::once_read`).
- 줄 댓글에는 항상 그 코드를 함께 보입니다(`change_requests/code.rs`). diff에서 찾고, 없으면 서버가 준 hunk(`Thread::hunk`, GitHub만)를 씁니다. GitLab은 코드를 주지 않아서 overview에서 diff가 필요하면 커밋을 fetch합니다. GitHub는 바뀌지 않은 줄도 `Added`로 부르므로 새 쪽 번호로만 찾습니다. 이름이 바뀐 파일은 지워진 줄도 새 경로로 부릅니다(`locate`).
- 줄 댓글은 diff의 해당 줄(범위면 마지막 줄) 밑에 펼칩니다: 스레드, 보내지 않은 댓글, 열린 입력창 순서입니다(`ChangeRequests::note`). 위치는 diff를 읽을 때 한 번 계산합니다(`take_notes`). 해결된 스레드는 overview와 diff 모두 한 줄로 접습니다. diff에 없는 줄의 댓글은 overview에만 보입니다.
  - 댓글 높이는 그려 봐야 알 수 있어 sensor가 `Message::NoteHeight`로 알려 줍니다. 줄은 댓글 사이 구간마다 따로 가상화하고(`virtual_list_between`), 댓글은 화면 밖이어도 모두 만듭니다. 그래서 줄 번호 × 줄 높이로 스크롤 위치를 계산하면 틀립니다. 댓글로 이동할 때는 `nav::reveal_piece`를 씁니다.
- 스크롤 위치는 위젯에도 있습니다. 상태의 `ScrollPos`만 바꾸면 화면과 어긋나 목록이 빈 채로 그려집니다(긴 파일을 내려 본 뒤 다른 파일을 고를 때). diff 파일을 바꿀 때는 `scroll_to_top`을 씁니다. 화면에서 사라졌던 목록은 맨 위에서 다시 시작하므로, 탭을 오갈 때는 `restore_scroll`로 되돌립니다.
- 줄 댓글은 모았다가 리뷰와 함께 보냅니다. 읽은 head를 같이 기억하고 그사이 push가 있으면 보내지 않습니다. 공백 무시 중에는 서버의 diff와 줄 종류가 달라 막습니다.
- clone 창의 저장소 검색은 저장된 계정에만, 주소가 아닌 글자를 입력했을 때만 묻습니다. GitHub는 최근 저장소부터 몇 쪽만 보므로, 다 보지 못했으면 없다고 하지 않습니다(`clone::Found`).
- 본문과 댓글은 남이 쓴 글입니다. 링크는 `http(s)`만 열고, 이미지는 읽어 오지 않습니다(읽은 사람이 이미지 서버에 드러남).

## 앱 업데이트

- 시작 5초 뒤 확인하고, 마지막으로 GitHub가 답한 때(`[updates] last_check`)부터 7일이 지나면 다시 확인합니다. 벽시계로 재므로 잠자기에도 늦어지지 않습니다.
- 릴리스로 설치하지 않은 사본은 설치 대신 릴리스 페이지를 엽니다.
- Windows는 쓰던 파일을 `.old`로 바꾸고, 업데이트가 만든 것(`.gf-old-files`에 적은 것)만 지웁니다.
- 릴리스 파일 이름에 기대는 부분은 [RELEASING.md](RELEASING.md)에 있습니다.

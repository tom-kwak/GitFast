# gf — 제품 계획

> 대상: macOS · Windows 데스크톱 앱(현재), Linux(예정)
> 언어: Rust (전 계층) · UI: iced 0.14
>
> 이 문서는 **제품 방향과 남은 계획**을 담습니다. 구조와 코딩 규칙은 [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md), 작업 흐름은 [AGENTS.md](AGENTS.md)를 봅니다. 코드가 참조하는 절 번호(§4-1, §4-2, §10)는 바꾸지 않습니다.

---

## 1. 기술 선택

| 영역 | 선택 | 상태 | 이유 |
|---|---|---|---|
| UI | iced 0.14 (wgpu) | 사용 중 | 순수 Rust, 크로스플랫폼, Elm 구조(State/Message/update/view)라 피처를 모듈로 나누기 좋음. 그래프·diff는 canvas와 자체 위젯 |
| git 쓰기·실행 | 시스템 `git` CLI | 사용 중 | hooks, credential helper, LFS, 서명, `.gitconfig`가 사용자의 터미널과 같게 동작 |
| git 조회·ref 편집 | gix (gitoxide) | 사용 중 | 프로세스 없이 빠르게. 결과가 같을 때만 쓰고 안 되면 CLI로 폴백([docs/GIX_MIGRATION.md](docs/GIX_MIGRATION.md)) |
| 비동기 | tokio | 사용 중 | git 프로세스와 파일 I/O를 UI 스레드에서 분리 |
| 파일 감시 | notify | 사용 중 | 작업 트리가 바뀌면 필요한 부분만 다시 읽음 |
| 설정 | serde + toml, directories | 사용 중 | OS별 표준 경로(`GF_HOME`으로 한 폴더에 모을 수 있음) |
| 구문 강조 | syntect(Oniguruma) + two-face | 사용 중 | VS Code와 같은 TextMate 문법. `<config>/syntaxes/`의 `*.tmLanguage.json`·`*.sublime-syntax`를 자동 로드 |
| 로깅 | tracing | 사용 중 | 실행한 git 명령과 출력은 명령 로그 패널에 표시 |
| 패키징 | `scripts/package-macos.sh`(아키텍처별 .dmg: arm64·x86_64), `scripts/package-windows.ps1`(.zip) | 사용 중 | 설치는 `install.sh` / `install.ps1`, 릴리스는 `release.yml` |
| HTTP | reqwest (rustls) | M7 예정 | GitLab/GitHub API |
| 자격 증명 | git credential helper | 사용 중 | 설정 → ACCOUNTS에서 HTTPS 토큰으로 로그인하면 `git credential approve`로 사용자의 helper(macOS Keychain / Windows Credential Manager)에 저장. gf는 토큰을 보관하지 않고 계정 메타데이터만 설정에 둠. API용 keyring은 M7에서 필요하면 검토 |
| 내장 터미널 | iced_term + alacritty_terminal | 사용 중 | 구조화 UI로 못 하는 명령의 마지막 폴백 |

---

## 2. 아키텍처 원칙

1. **UI와 코어 완전 분리**: 코어 크레이트(gf-core, gf-git, gf-config, gf-watch)는 UI에 의존하지 않습니다. gf-app은 코어를 부르기만 합니다.
2. **trait 기반 확장 지점**: git 백엔드(영역별 `XxxOps`), 피처(`Feature`), 이후 호스팅 프로바이더를 trait으로 정의합니다. 새 기능은 새 파일/폴더 하나와 연결 몇 줄로 끝납니다.
3. **모든 실행은 하나의 Runner를 거침**: `GitRunner`가 로그, 취소, 진행률, 에러 진단을 한 곳에서 처리합니다. gix로 한 쓰기도 명령 로그에 남깁니다.
4. **명령 = 데이터 (M5)**: 모든 git 명령을 `CommandSpec`(이름, 옵션, 인자, 위험도)으로 기술해 폼·팔레트·단축키·커스텀 액션이 같은 스펙을 공유합니다.
5. **플랫폼 의존 코드는 한 곳에**: gf-app은 `src/platform/`, 하위 크레이트는 `gf_core::tool_path`. 피처 코드에는 `cfg!`가 없습니다.
6. **성능이 최우선**: 바뀐 것만 다시 읽고, 보이는 것만 그립니다(DEVELOPMENT.md §7).

---

## 3. 워크스페이스

크레이트 역할과 gf-app 내부 구조는 [DEVELOPMENT.md §2](docs/DEVELOPMENT.md)에 있습니다.
`gf-commands`(M5), `gf-flow`(M6), `gf-auth`(M7)는 빈 자리만 있습니다. 호스팅 계정 모델과 제공자 인터페이스는 `gf-hosting`에, 호스트 판별과 토큰 설정 정책은 제공자별 크레이트에 둡니다.

---

## 4. "모든 git 명령" 지원 전략 (3단 구조)

| 단계 | 대상 | 방식 | 상태 |
|---|---|---|---|
| 1. 전용 UI | 일상 명령(status, add, commit, branch, switch, merge, rebase, cherry-pick, stash, tag, fetch/pull/push, reset, revert, log, diff, blame, submodule, worktree, lfs, bisect, reflog 등) | 피처별 전용 화면 | 대부분 완료(M3·M4) |
| 2. 스펙 기반 자동 폼 | 나머지 서브커맨드(gc, fsck, archive, bundle, notes, rerere, sparse-checkout, maintenance, range-diff …) | `CommandSpec`으로 옵션 폼 생성 → 커맨드 팔레트에서 실행 | M5 |
| 3. 폴백 | 스펙에 없는 조합, alias, 플러그인 명령 | `gf ❯` 프롬프트에 직접 입력(지금 동작), 워크트리별 내장 터미널 | 일부 완료 |

- 실행 결과는 항상 **명령 로그**에 실제 git 명령 그대로 남깁니다.
- 위험한 명령(reset --hard, push --force, clean -fd, branch -D 등)은 확인 다이얼로그를 거치고, 가능한 작업은 undo로 되돌릴 수 있게 합니다.

---

## 4-1. 디자인 방향: 터미널 스타일

앱 전체에서 터미널에 익숙한 키보드 조작을 쓰고, Studio를 뺀 모든 테마는 고정폭 글꼴을 씁니다. 기본 Studio 테마는 시스템의 밝기 설정을 따릅니다.

- **Mono 모양**: Mono, Mono Dark, Mono Light에 적용합니다(예전 이름은 Modern, Dark, Light이고 설정 키는 `modern*` 그대로). 제목은 문장형(`Working tree`, `─ ` 없음)으로 씁니다. 패널은 옅은 테두리의 둥근 카드, 사이드바는 surface 색 카드, 행은 1.15배 높이, 버튼은 옅게 채운 모양(`Open ⌘O`, 툴바는 호버할 때만 채움), ref 배지는 알약, 떠 있는 상자는 그림자를 씁니다. `⇣ ≡ ▾ ×` 같은 문자 아이콘 대신 선 아이콘을 그립니다(Studio도 같음).

- **Studio 모양**: Studio, Studio Dark, Studio Light에 적용합니다. 터미널보다 데스크톱 앱(Claude Desktop, Orca)에 가깝게 보이려는 사용자를 위한 테마입니다.
  - 글자는 앱에 넣은 Inter로 쓰고, 코드·diff·해시·명령 로그·프롬프트는 고정폭을 유지합니다.
  - 버튼과 메뉴 문구는 대문자로 시작합니다(브랜치 등 이름은 그대로).
  - 창 바탕·막대·사이드바는 한 면이고 본문 패널만 둥근 카드입니다. 컨트롤은 회색이며, 강조색(클레이)은 주 동작 버튼(`Commit`)과 입력 포커스 등에만 씁니다.

- **폰트**: Studio를 뺀 테마는 전 화면 고정폭 단일 폰트(macOS 시스템 고정폭, Windows Cascadia Mono → Consolas)입니다. 크기는 모든 테마에서 본문 13, 보조 글자 12가 기본입니다.
- **색상과 선택**: Mono는 OS에 따라 Mono Dark와 Mono Light 사이를 전환합니다. 두 테마는 중성 회색과 흰색 바탕에 인디고를 강조색으로 씁니다. Classic Dark와 Classic Light는 따뜻한 차콜·크림 바탕에 테라코타를 강조색으로 쓰고, Classic System은 OS에 따라 둘 사이를 전환합니다. Studio Dark와 Studio Light는 따뜻한 회색·종이색 바탕을 쓰고, Studio는 OS에 따라 둘 사이를 전환합니다. Dracula도 고를 수 있습니다. Settings → Appearance에서 테마별 저장소 화면을 축소해 보고 선택합니다. 상태색은 ANSI 기반입니다(추가=green, 삭제=red, 브랜치=cyan, 태그=yellow, HEAD=magenta).
- **Classic·Dracula 레이아웃**: 직각 패널을 1px 선으로 구분하고, 여백을 줄여 정보를 촘촘하게 배치합니다.
- **커밋 그래프**: `● │ ├─ ╮ ╯` 같은 문자 기반
  - 50행보다 먼 부모로 가는 선은 긋지 않고 화살표로 끊습니다. 행에는 `↓부모해시`, 부모 쪽에는 `↑자식해시`를 표시합니다(두 개까지, 나머지는 `↑+N`). 오래된 커밋에서 갈라진 topic이 많은 저장소(git.git)에서도 레인이 몇 개로 유지됩니다(끊지 않으면 수백 개).
  - `↓부모해시`·`↑자식해시`를 누르면 그 커밋으로, `↑+N`을 누르면 접힌 자식 중 가장 가까운 것부터 차례로 이동합니다. 부모가 아직 로드되지 않았으면 메인 히스토리는 그 행까지 불러오고(blame에서 커밋을 찾을 때와 같음), 브랜치 보기에서는 스크롤해서 더 불러오라고 알립니다.
- **예외 — 파일 트리 폴더 아이콘**: 글자 한 칸 크기의 선 폴더(열림/닫힘)를 canvas로 그립니다. 글자처럼 테마 토큰(`t.folder()`) 색과 글꼴 크기를 따릅니다(`widgets/file_tree.rs`)
- **입력**: 하단 프롬프트(`gf ❯ `)는 웰컴 화면에서도 기본으로 숨깁니다. ⌘L·`/`로 열거나 명령 로그(⌘J)를 펼치면 보입니다. 명령 로그가 닫힌 상태에서 Esc를 누르거나 다른 패널로 이동하면 다시 숨깁니다. 저장소를 열면 상태줄 오른쪽에 `▣ terminal`·`≡ log` 토글이 표시됩니다. gf 셸에서 AI 에이전트가 일하거나 사용자를 기다리면 그 왼쪽에 상태 버튼(`◐ claude` 작업 중, `? codex` 권한 대기, `✓` 안 본 완료)이 나타나고, 누르면 그 셸로 이동합니다. 에이전트 시작은 WORKTREES 카드의 버튼(`✦ claude`, 여럿이면 `✦ agent ▾`)이나 `a`·`s`로 합니다. 연결된 에이전트가 없고 설치만 된 CLI가 있으면 AGENTS 화면을 한 번 볼 때까지 `✦ connect agent`가 그 화면으로 안내합니다. `▣ terminal` 또는 F12(macOS는 ⌘T도)로 현재 탭의 셸을 열고, 같은 키로 닫습니다. 한 탭에 셸을 여러 개 열 수 있고(⌘⇧T), 둘 이상이면 VS Code처럼 셸 오른쪽 목록에 이름과 실행 상태를 보여 줍니다. ⌘\(Windows는 Ctrl+Shift+5)나 `◫`로 셸을 좌우로 나누고, ⌘⌥←/→(Windows는 Alt+←/→)로 나뉜 셸 사이를 옮깁니다. Windows의 Ctrl+T는 셸에 양보합니다. 키보드 우선이지만 마우스도 1급(§4-2)
- **상태 표시**: 상태줄은 한눈에 볼 것만 둡니다. VS Code 상태바 가이드라인처럼 항목을 적게 두고, 다른 곳에 있는 정보는 반복하지 않습니다(`features/status_line`).
  - 왼쪽: `⎇ 브랜치 │ N changes`(없으면 `✓ clean`). 충돌이 있으면 `✗ N conflicts`를 따로 표시합니다. upstream과 ↑↓는 툴팁에 두고(툴바 pull/push 버튼에도 개수가 있음), 변경 수를 누르면 working tree를 엽니다.
  - 오른쪽 활동 칸은 한 번에 하나만 보여 줍니다. 우선순위는 clone 진행 > 브랜치 전환·작업 중 > 최근 결과(flash)입니다. 결과는 5초 뒤 사라집니다. 오류는 Esc나 클릭까지 남고, 클릭하면 명령 로그를 엽니다. 되돌릴 수 있는 작업의 결과 옆에는 `↶ undo ⌘Z`와 undo 기록 `▾`가 붙고, undo 직후에는 `↷ redo`가 붙습니다.
  - 맨 오른쪽: 저장소를 열면 패널 토글과 단축키 툴팁을 보여 줍니다. 웰컴 화면에는 열기와 도움말 단축키를 표시합니다.
  - 창이 좁으면 결과 문구를 먼저 줄이고, 12자도 남지 않으면 숨깁니다.
- **상단 탭**: 모든 탭에 프로젝트 이름과 현재 브랜치명(`gf ⎇ main`)을 표시합니다. 연결된 워크트리 탭은 원본 프로젝트 이름을 씁니다(`gf ⎇ feature/example`). detached HEAD 상태에서는 짧은 커밋 ID를 표시합니다.
- **버튼·다이얼로그**: `[ OK ]` `[ Cancel ]` 같은 텍스트 버튼, TUI 박스 스타일 다이얼로그. Settings와 Open Repository 창은 헤더의 `×` 또는 Esc로 닫습니다. Open Repository는 창 바깥의 어두운 배경을 눌러도 닫힙니다.
- 색·폰트 토큰은 `gf-app/src/theme/`에 모으고, 모든 위젯은 토큰만 참조합니다

## 4-2. 사용자 상호작용 원칙 (모든 UI 작업에 적용)

터미널 "느낌"이지만 사용성은 일반 GUI 이상이어야 합니다.

1. **마우스와 키보드 모두 1급**: 모든 동작은 클릭으로도, 단축키·명령줄로도 할 수 있습니다
2. **발견 가능성**: 단축키를 버튼 라벨·툴팁·상태줄에 함께 표시합니다(`[ Open ⌘O ]`, Windows는 `Ctrl+O`). `:help`로 전체 목록, 명령줄은 자동완성·히스토리(↑/↓)
3. **빈 상태를 안내로**: 웰컴 화면은 로고와 폴더 열기·Clone 버튼을 가운데에 배치하고, 최근 저장소를 그 아래 카드에 보여 줍니다. 행 사이에 구분선을 두고 목록이 길어지면 카드 안에서 스크롤해 저장된 최근 항목을 모두 볼 수 있습니다. 폴더는 창으로 끌어 놓아 열 수도 있습니다. 찾을 수 없는 폴더는 이름 옆에 `Missing`을 표시하며 행 끝의 `×`로 최근 목록에서 지울 수 있습니다. 카드 아래에는 프로젝트 GitHub와 피드백·도움말 이메일 링크를 표시합니다. 빈 최근 목록에는 무엇을 하면 채워지는지 한 줄로 안내합니다.
4. **즉각적인 피드백**: 실행 중에는 스피너·진행률, 완료·실패는 상태줄과 명령 로그에 바로. 오류는 git 원문 + 다음 행동 제안
5. **안전장치(공통 확인 다이얼로그)**: 삭제·변경 작업은 반드시 `App::confirm(Confirm::…)`로 확인합니다(`gf-app/src/app/dialogs.rs`). 새 기능도 같은 헬퍼를 씁니다
   - `Confirm::delete`(빨강 ⚠): 데이터를 지우는 작업(discard, 브랜치·태그·stash 삭제, force push). Enter로 실행 불가, 클릭 필수, 건너뛰기 불가
   - `Confirm::change`(노랑 ?): 작업 트리·HEAD·원격을 바꾸는 작업(checkout, stash apply/pop, 통합이 필요한 pull, 태그 push, amend). 무엇이 바뀌는지와 되돌릴 수 있는지 적고, "다시 묻지 않기"를 고를 수 있음(`:confirm reset`으로 복원)
   - 잃을 것이 없을 때는 `Confirm::change(..).skip_if(..)`로 묻지 않고 바로 실행합니다(여전히 `App::confirm`을 거침). 예: 로컬 브랜치 checkout은 HEAD가 브랜치에 있고, merge·rebase·bisect 중이 아니고, 변경(ignored 제외)이 없으면 바로 전환(⌘Z로 복귀). 원격 브랜치 checkout은 로컬 브랜치를 새로 만드므로 항상 확인
   - 일반 Pull은 fast-forward만 바로 실행하고, 갈라졌거나 로컬 파일과 겹치면 확인 후 통합합니다. 일반 Push는 바로 실행하고, 거절 가능성이 알려졌거나 원격 ref를 강제로 바꾸는 설정이면 확인합니다
   - 확인 없이 실행: stage/unstage(hunk·줄 포함)처럼 자주 쓰고 바로 되돌릴 수 있는 작업, 사용자가 명령줄에 직접 입력한 git 명령
6. **포커스·상태 유지**: 탭 전환·새로고침 후에도 선택, 스크롤, 접힘 상태 유지. 재시작하면 열린 탭 복원
7. **큰 클릭 영역과 hover 표시**: 행 전체 클릭, hover 시 배경 강조. 촘촘해도 오클릭이 없게
8. **익숙한 관례**: 플랫폼 단축키(⌘O/⌘W/⌘1–9, Windows는 Ctrl), git 용어 그대로, 색 의미 일관(초록=추가, 빨강=삭제)
9. **폴더 드래그&드롭으로 저장소 열기**, 경로 입력에서 `~` 확장(Windows는 `C:\x`, `\\server\share`도)

---

## 5. 아직 없는 기능 후보

상용 툴(SourceTree, GitKraken, Fork, Tower, Sublime Merge, SmartGit)을 참고한 목록 중 아직 구현하지 않은 것입니다. 이미 있는 기능은 [README](README.md)와 릴리스 노트에 있습니다.

- **보기**: 이미지 diff, 저장소 그룹(워크스페이스)
- **편집**: 커밋 템플릿·Conventional Commits 도우미·Co-author, 외부 머지툴 연동, 체크아웃하지 않은 브랜치로의 드래그&드롭(지금은 체크아웃한 브랜치에만 놓을 수 있음)
- **Find in Files(⌘⇧F)의 다음 단계**: 다른 브랜치·커밋에서 찾기, 창 안 미리보기, 바꾸기, 외부 에디터를 그 줄에서 열기, 파일 안 찾기에도 대소문자·단어·정규식 옵션
- **편의**: 커맨드 팔레트(⌘⇧P), 패널 안 단축키(한 글자 키) 커스터마이즈, 자동 fetch와 원격 변경 배지, 커스텀 액션(사용자 스크립트를 메뉴·단축키에 등록), 한국어/영어 UI

---

## 6. Git Flow (M6)

- git-flow CLI 없이 순수 git 명령 조합으로 구현합니다.
- 설정은 `git config gitflow.*` 키를 **git-flow-avh와 같게** 저장해 터미널에서 git-flow를 쓰는 팀원과 호환합니다.
- 기능
  - `init`: master/develop 이름, prefix(feature/ release/ hotfix/ support/ bugfix/), 버전 태그 prefix
  - feature / bugfix / release / hotfix / support: start · finish · publish · track · delete
  - finish 옵션: squash, no-ff, keep branch, 태그 메시지, push 여부
  - 사이드바에 진행 중인 feature/release/hotfix 그룹
- 전략은 `trait BranchingModel`로 추상화해 GitHub Flow, trunk-based 등을 나중에 추가할 수 있게 합니다.

---

## 7. Git 서버 연동 (M7)

### 7.1 공통 trait
`HostingProvider`는 현재 제공자 종류, 호스트 판별, 토큰 발급 주소와 요구 권한을 제공합니다. 앱은 제공자 구현을 등록하고 설정의 호스트별 선택을 우선 적용합니다. Git HTTPS 인증과 읽기 접근 확인은 `gf-git`이 수행합니다.

호스팅 API를 추가할 때 저장소, PR·MR, 파이프라인 기능에 필요한 인터페이스를 정의합니다.

```rust
trait RepoApi        { list_repos, search_repos, get_repo, clone_urls(ssh/https) }
trait MergeRequestApi{ list, get, create, update, merge, close, approve/unapprove,
                       diffs, discussions/notes(라인 코멘트 포함), resolve_thread, assign_reviewers }
trait PipelineApi    { list_for_ref, get, jobs, retry, cancel }
```
- 지원하지 않는 기능은 `Unsupported`를 돌려주고, UI는 해당 메뉴를 비활성화합니다(Capabilities 플래그).

### 7.2 계정
- Personal Access Token(1차), OAuth Device Flow(2차)
- self-hosted GitLab: base URL, 사내 CA 인증서 옵션
- ✅ 설정 → ACCOUNTS: 서버·사용자·토큰으로 HTTPS 로그인을 저장합니다. 같은 서버에서 사용자명이 다른 계정을 각각 관리합니다. 토큰은 Git credential helper가 보관하며, 설정 파일에는 서버와 사용자명만 남깁니다. Git은 원격 URL과 credential 설정에 따라 사용할 자격 증명을 결정합니다. 특정 계정이 필요한 저장소는 Git의 URL별 `credential.username`이나 원격 URL의 사용자명으로 지정할 수 있습니다. 한 서버에 계정이 여럿이면 원격 URL에 사용자가 없을 때 Git이 쓰는 계정을 helper에 물어 "Git's default login"으로 표시하고, 나머지 계정에는 고르는 방법을 툴팁으로 안내합니다.
  - 계정별로 저장된 토큰의 유무를 표시합니다. [ Refresh ]를 누르면 같은 서버에 열린 저장소를 읽어 보고 토큰으로 인증된 경우에만 Connected를 표시합니다. 인증 없이 접근 가능한 공개 저장소와 확인할 원격이 없는 서버는 Token saved로 표시합니다. 토큰 갱신과 삭제는 사용자명별로 합니다. 삭제 확인에는 터미널의 Git에도 영향을 줄 수 있고 서버의 토큰은 계속 활성 상태라는 점을 표시합니다.
  - 서버별로 열린 저장소를 표시합니다. 두 곳부터는 첫 저장소와 나머지 개수만 표시하고 툴팁에 하나씩 줄을 나눠 표시합니다. 여러 원격이나 워크트리가 있는 저장소는 한 번만 셉니다. SSH 원격과 gf에 등록된 계정이 없는 HTTP(S) 원격은 각각 표시합니다. 계정이 없는 서버에 Git이 이미 로그인(터미널·다른 앱에서 저장)을 갖고 있으면 그 사용자를 표시하고 [ Add to gf ]로 계정에 올립니다. 서비스(GitHub·GitLab, 그 밖은 other)는 호스트로 추측하며 설정의 계정 태그에서 바꿀 수 있습니다. [ Get token ↗ ]은 로그인 입력창에서 토큰 생성 페이지를 엽니다.
  - 로그인 창의 Server URL에는 `https://git.example.com` 같은 주소나 `github.com` 같은 호스트를 입력합니다. 스킴이 없으면 https로 봅니다. 열린 원격과 주요 서비스 주소를 고를 수 있으며, 주소가 정해지면 그 아래에 서비스(GitHub·GitLab·other)를 이름으로 추측해 골라 두고, 이름이 틀리면 바로 바꿀 수 있습니다. 주소가 정해지면 토큰 입력 안내를 표시합니다. 인증 대상 서버를 바꾸면 입력했던 토큰을 지웁니다.
  - 로그인할 때 확인할 주소가 있으면 `git ls-remote --heads`로 읽기 접근을 시도합니다. 거절된 작업을 다시 실행하는 로그인은 그 작업의 주소(clone URL 등)를, 아니면 같은 서버의 열린 원격을 씁니다. 후보 토큰만 받는 일회용 helper를 사용하므로 거절되면 기존 토큰이 보존됩니다. 공개 저장소는 토큰 없이 도달할 수 있으므로 성공 시 저장소 도달 여부만 표시합니다. 다른 서버 오류가 나면 토큰을 저장하고 접근을 확인하지 못했다고 표시합니다.
  - 계정과 열린 원격의 서버마다 Git credential helper를 확인하고(URL별 설정이 있을 수 있음), helper가 없는 서버를 모두 경고에 적습니다. 이때 플랫폼 helper(macOS Keychain, Git Credential Manager)를 `--global`로 설정하는 버튼을 표시합니다. 적용 전에 확인합니다. helper가 없어 로그인을 저장하지 못하면 그 자리에서 같은 확인을 띄우고, 승인하면 helper를 설정한 뒤 그 로그인을 이어서 저장합니다. 거절하면 이유와 함께 로그인 창으로 돌아갑니다.
- ✅ 설정 화면: 왼쪽 섹션 목록(ACCOUNTS·APPEARANCE·TOOLS·AGENTS·CONFIRMATIONS·KEYS·INTEGRATIONS·VERSION, ↑/↓·⌘1–⌘8). git을 못 찾으면 모든 섹션 위에 경고를 보입니다. APPEARANCE는 테마(←/→)·글꼴 크기, TOOLS는 git 실행 파일(경로를 고르면 `--version`으로 실행되는지 확인한 뒤 저장, 재시작 후 적용)과 기본 clone 폴더, 외부 에디터(설치된 에디터를 찾아 이름으로 고르거나 명령 입력, ⌘⇧A), 터미널 스크롤백 줄 수(기본 1000, 열린 셸에도 바로 적용), CONFIRMATIONS는 "다시 묻지 않기"로 건너뛴 확인을 항목별로 되돌립니다. VERSION은 현재 버전, `Check for updates`와 마지막 확인 결과, 자동 확인 켜기·끄기를 보입니다. KEYS는 전역 ⌘ 단축키(열기·탭 목록·탭 닫기·새로고침·에디터로 열기·프롬프트·명령 로그·커밋 목록·refs 패널·worktrees·작업 트리·찾기·파일 내용 찾기·파일 보기 blame·설정)를 다른 키로 옮깁니다. [ Change ] 뒤에 누른 ⌘ 조합을 받고, 플랫폼 관례 키(⌘C·⌘A·⌘Z·⌘Q·⌘1–9)와 짝을 이루는 키(⌘G·⌘[·⌘])나 다른 단축키가 쓰는 키는 거절합니다. 바꾼 키만 `settings.toml`의 `[keys]`에 저장하고(`refresh = "⌘⇧R"`), 화면의 단축키 문구도 새 키로 그립니다(`keymap::relabel`)
- ✅ 서버에 접속하는 작업이 HTTPS 인증 실패로 끝나면 실패 알림 대신 그 서버로 채운 로그인 다이얼로그를 띄우고, 로그인하면 같은 작업을 다시 실행합니다: fetch·pull·push(publish·force push 포함)·태그 push·submodule update·LFS pull·프롬프트의 git 명령·clone. 브랜치 삭제(원격 포함)는 로그인만 받고 다시 실행하지 않습니다. SSH 키 거부는 기존 실패 알림
- ✅ 서비스 API로 토큰 확인: 로그인할 때와 [ Refresh ] 때 GitHub(`/user`)·GitLab(`/api/v4/user`)에 토큰 주인을 묻습니다. 401이면 저장하지 않고, 열린 저장소가 없어도 "Token accepted"로 표시합니다. GitHub은 사용자명을 비워 두면 토큰 주인으로 채우고, classic 토큰에 `repo` 권한이 없으면 경고합니다. GitLab은 저장소 권한만 있는 토큰이 사용자를 못 읽으므로(403) 토큰이 유효하다고만 보고 사용자명은 입력받습니다. API에 닿지 못하면 이전처럼 저장소 읽기로만 확인합니다
- 남음: OAuth Device Flow
- TODO: Bitbucket·Gitea(Codeberg·Forgejo)·Azure DevOps 서비스 지원. 지금은 GitHub·GitLab만 지원하고 나머지 서버는 other로 다룹니다(토큰 안내와 [ Get token ↗ ] 없음). 0.0.17까지 있던 `gf-hosting-{bitbucket,gitea,azure}` 크레이트는 git 기록에서 되살릴 수 있습니다. 예전에 이 서비스로 골라 둔 호스트 설정은 이름으로 다시 추측합니다

### 7.3 Clone
- ✅ 웰컴 화면의 `Clone repository…`에서 URL(`https://…`, `git@host:path`)과 대상 폴더를 입력합니다. open 창(⌘O)에 URL을 입력해서 같은 Clone 대화상자를 열 수도 있습니다. 백그라운드에서 clone한 뒤 탭으로 엽니다(`app/clone.rs`). 진행률은 상태 줄에 보이고 Esc·`[ cancel ]`로 취소하며, 실패·취소 시 clone이 만든 폴더를 지웁니다. 남음: 연결된 계정의 저장소 검색, 브랜치·depth·submodule 옵션
- Settings → TOOLS → CLONE의 Default workspace에서 기본 경로를 설정합니다. clone 창은 이 경로 아래에 URL에서 가져온 저장소 이름을 붙여 제안합니다. 설정을 비워 두면 `~/gf-workspace/<저장소 이름>`을 사용합니다. 주소를 편집하면 제안 경로가 갱신되고, 직접 입력한 경로는 유지합니다.
- URL 입력 또는 연결된 계정의 저장소 검색 → 선택
- SSH/HTTPS, 대상 경로, 브랜치, depth, 재귀 submodule, LFS
- 진행률(`--progress`) 표시, 취소 가능
- HTTPS 토큰은 ACCOUNTS 로그인으로 credential helper에 저장된 것을 git이 그대로 씁니다(URL에 토큰을 넣지 않음)

### 7.4 GitLab MR (1차 완성 대상)
- 목록: 내가 만든 / 리뷰 요청 / 전체, 상태·라벨·작성자 필터
- 생성: 현재 브랜치 → 대상 브랜치, 템플릿, 리뷰어·담당자·라벨·마일스톤, draft, 머지 후 브랜치 삭제/squash
- 상세: 설명, 커밋, 변경 파일 diff(앱 diff 뷰 재사용), 파이프라인 상태
- 리뷰: 라인 코멘트, 스레드 답글/해결, approve
- 머지: merge / squash / rebase, 파이프라인 성공 시 머지
- MR 브랜치 로컬 체크아웃

### 7.5 GitHub
- 1차: 계정 연결, 저장소 목록, clone
- PR은 `MergeRequestApi` 구현만 추가하면 UI가 그대로 동작하게 설계합니다

---

## 8. 마일스톤

| 단계 | 목표 | 상태 |
|---|---|---|
| **M0 기반** | 워크스페이스, gf-core, tracing, 테스트 fixture, CI | ✅ |
| **M1 Git 코어** | Runner(취소·진행률·로그), porcelain 파서, gix 조회 | ✅ |
| **M2 앱 셸** | iced 창, Feature trait, 저장소 탭, 사이드바, 명령 로그, 테마 | ✅ |
| **M3 일상 작업** | hunk·줄 stage, 커밋, diff, 커밋 그래프, 브랜치/태그/stash, fetch/pull/push, 파일 감시 | ✅ |
| **M4 고급 작업** | merge/rebase/cherry-pick + 충돌 해결, interactive rebase, blame/파일 히스토리, undo, submodule/worktree/LFS, bisect, worktrees 패널 | ✅ |
| **M5 전 명령 지원** | CommandSpec, 자동 폼, 커맨드 팔레트, 내장 터미널, 커스텀 액션 | 다음 |
| **M6 Git Flow** | init 다이얼로그, start/finish/publish, Flow 사이드바 | |
| **M7 호스팅** | gf-auth, gf-hosting, GitLab(repo/MR/pipeline), Clone 다이얼로그, GitHub repo/clone | |
| **M8 macOS 배포** | 아키텍처별 .dmg, `install.sh`, 태그 기반 릴리스 워크플로, 앱 안 업데이트(새 버전 알림 → 다운로드·SHA-256 확인 → 교체 → 다시 시작, macOS·Windows) ✅ · 남음: 코드 서명·공증, ko/en | 일부 |
| **M9 크로스플랫폼** | Windows x64(0.0.8부터, zip + `install.ps1`, CI 매트릭스) ✅ · 남음: Windows 실기 점검(한글 IME, DPI·다중 모니터), 코드 서명·MSI·winget, Linux | 일부 |
| **M10 AI 에이전트 연동** | 내장 터미널에서 직접 실행한 Claude Code·Codex·GitHub Copilot CLI의 hook을 받아 WORKTREES·탭·터미널에 상태를 표시하고 최근 턴에 변경된 파일을 표시합니다([docs/AI_INTEGRATION.md](docs/AI_INTEGRATION.md)) | P0 조사 · P1 터미널 연동 · P2 파일 표시 완료. 다음: 설정 파일을 고치지 않는 세션 주입(AI_INTEGRATION.md §6.1, 실험과 셸별 PATH 문제로 보류) |

M6(Flow), M7(호스팅), M10(AI 에이전트)은 서로 독립이라 병렬로 진행할 수 있습니다.

---

## 9. 테스트·품질

- **gf-git**: 임시 저장소(`gf-test-support::TestRepo`)로 시나리오 테스트(충돌, rebase, submodule, undo 등). 파서는 실제 git 출력으로 단위 테스트. gix 구현은 CLI와 결과를 비교하는 계약 테스트(`tests/gix_contract.rs`)
- **gf-app**: update 로직은 UI 없이 단위 테스트. 실제 App을 창 없이 조작하는 회귀 테스트와 UI 스윕(모든 버튼이 무언가를 하는지)
- **성능 기준**: 10만 커밋 저장소에서 그래프 첫 화면 < 500ms, status 갱신 < 200ms. 메모리는 `tools/mem-bench`로 측정
- **CI 게이트**: macOS·Windows에서 `cargo fmt --check`, `clippy -D warnings`, `cargo test`. `main`으로 가는 PR과 릴리스는 UI 스윕까지. 의존성 라이선스·취약점은 `cargo deny`

---

## 10. 결정이 필요한 항목

1. 앱 이름 / 번들 ID: 현재 가칭 `gf`(설정 경로 `dev.gf.gf`)
2. ~~라이선스~~: 결정됨. Apache-2.0(저작권자 tom-kwak). `LICENSE`·`NOTICE`, 의존성 허용 목록은 `deny.toml`

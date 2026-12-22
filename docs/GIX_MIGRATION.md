# gix · CLI 백엔드 선택

git 명령을 **영역별 인터페이스(trait)** 로 정의하고, 명령마다 **gix 구현** 또는 **git CLI 구현**을 골라 호출합니다.
gix가 지원하지 않거나 git과 동작이 달라지는 명령은 git CLI를 그대로 씁니다.

- 대상 버전: **gix 0.90** (2026-11 기준 최신). `0.x`라 마이너 버전마다 깨질 수 있으므로 `0.90` 계열로 고정하고, 올릴 때는 §5 계약 테스트를 통과해야 합니다.
- **stable 기능만** 사용합니다.
  - `unstable` 기능 플래그를 켜지 않습니다.
  - README 성숙도 등급에서 "안정화 후보"(gix-ref, gix-config, gix-hash, gix-actor)와 "usable"(gix-object, gix-diff, gix-status, gix-worktree 등)만 씁니다.
  - "very early"(gix-blame)와 "idea"(gix-rebase, gix-sequencer, gix-lfs)는 쓰지 않습니다.
- gix는 아직 **hook을 실행하지 않고**, **GPG 서명**도 지원하지 않습니다. 이 둘이 걸리는 쓰기(commit, checkout, push 등)는 CLI에 남깁니다.

## 1. 구조

```
gf-git/src/
├─ backend/
│  ├─ mod.rs          영역별 trait(인터페이스) — BranchOps, LogOps, StatusOps …
│  ├─ cli.rs          CliBackend: 시스템 git 실행(command/read/exec 헬퍼)
│  ├─ gix_backend.rs  GixBackend: gix 조회 구현(log·ref·reflog·stash·worktree·rebase). 지원하지 않는 메서드는 Err(Unsupported)
│  ├─ gix_status.rs   GixBackend: status, numstat
│  ├─ gix_refs.rs     GixBackend: 브랜치·경량 태그 ref 편집
│  ├─ gix_worktree.rs GixBackend: worktree_status, default_base, pull_rebases
│  ├─ gix_undo.rs     GixBackend: undo capture
│  └─ gix_fetch.rs    GixBackend: fetch --prune (기능 `gix-fetch`, 설정으로 켤 때만)
├─ ops/*.rs      영역별 타입·파서와 `impl XxxOps for CliBackend` (CLI 구현)
├─ routes.rs     Repository → 명령별 백엔드 선택표(이 파일만 보면 누가 처리하는지 압니다)
└─ repository.rs Repository: UI가 쓰는 진입점(open, handle, run …)
```

- **trait 정의:** ops 파일 하나가 trait 하나입니다. 메서드는 `fn x(&self, …) -> impl Future<Output = Result<T>> + Send`(RPITIT) 형태입니다.
  - dyn이 아니라 정적 디스패치이고, iced `Task::perform`이 요구하는 `Send`를 보장합니다.
  - 구현에서는 `async fn`으로 씁니다.
- **`Repository`는 공개 메서드 이름을 그대로 유지합니다.** 그래서 gf-app은 바뀌지 않습니다.
  - `routes.rs`에서 각 메서드가 어느 백엔드를 부를지 정합니다.
  - gix 우선 명령은 `gix_then_cli!(self, XxxOps::x(…))`로 씁니다. gix가 `Unsupported`를 돌려주거나 실패하면 CLI로 다시 시도합니다(실패는 `tracing::warn`).
  - GixBackend는 저장소 `config` 파일이 바뀌면 gix 핸들을 다시 엽니다. 그래서 CLI로 바꾼 remote·upstream 설정이 바로 반영됩니다.
  - 판단이 애매한 경우(URL 재작성 `insteadOf`, 서명된 태그, 여러 URL 등)는 결과가 달라질 위험을 지지 않고 `Unsupported`로 CLI에 넘깁니다.
- **명령 로그:** gix로 실행한 쓰기도 `GitRunner::report_in_process`로 명령 로그에 남깁니다(예: `gix branch feature/x`, 출력 `Created branch feature/x at abc1234.`).
- **에러:** gix 에러는 `GfError::Gix`로 구분합니다. gix의 오류를 원인 사슬(`source()`)째 보존하므로, CLI로 넘어갈 때 남기는 경고 로그에 원인까지 남습니다.
  - `gix_backend::err`는 gix 오류를 감쌉니다. gix 오류 없이 gf가 결과에서 찾아낸 실패는 `fail`(`GfError::Other`)로 만듭니다.
  - 실패 다이얼로그(`diagnose`)는 같은 실패를 CLI로 재시도했을 때 나오는 stderr로 분류합니다.
- **끄는 방법:** 환경변수 `GF_GIT_BACKEND=cli` 또는 Cargo 기능 `gix` 끄기(`--no-default-features`)로 언제든 CLI만 쓸 수 있습니다.
- **gix fetch 켜기:** 기본은 꺼져 있습니다. 프롬프트에서 `:gix-fetch on`(설정 `git.gix_fetch = true`), 끄려면 `:gix-fetch off`.

## 2. 명령별 백엔드

| 영역(trait) | 명령 | 백엔드 | 근거 |
|---|---|---|---|
| LogOps | log: 기본 순서, `--first-parent`, 범위(`a..b`, `^a`), `--all`, skip/max-count | **gix** ✅ | `--all`은 `HIDDEN_REFS`(`refs/stash`, `refs/prefetch/`, `refs/original/`, `refs/notes/`)를 뺍니다. CLI는 `--exclude`로, gix는 ref 목록에서 거릅니다 |
| | log: `--topo-order`·`--date-order` | **gix** ✅ (commit-graph가 있을 때만) | commit-graph가 있으면 gix가 빠르고(3배), 없으면 git이 3배 빠릅니다. 단, git.git(8.3만 커밋, commit-graph 있음)에서는 gix가 더 느립니다(§5). shallow 저장소는 CLI |
| | log: 경로 필터, `--follow`, `--author`, `--grep`, `-S`, `--no-merges`, `a...b` | CLI | gix가 `Unsupported` 반환 |
| | head_exists | **gix** ✅ | |
| RefOps / RemoteOps | branches(upstream·ahead/behind·gone 포함), tags, remotes, unpushed_count, unpushed | **gix** ✅ | gix-ref·config 안정화 후보. 서명된 태그, `insteadOf`, URL이 여러 개인 remote는 CLI |
| | 히스토리 커밋 검색(메시지·해시) | CLI | 메시지는 대소문자 무시 고정 문자열 grep, 해시는 같은 범위의 rev-list에서 접두어를 비교합니다. 해시 일치를 먼저 보여주고 중복을 제거합니다 |
| ReflogOps | reflog, head_oid | **gix** ✅ | |
| | reset, undo_to | CLI | 고수준 reset 없음 |
| StashOps | stashes(목록) | **gix** ✅ | `refs/stash` reflog |
| | push/apply/pop/drop | CLI | |
| WorktreeOps | 목록 | **gix** ✅ | unborn 브랜치의 worktree는 CLI. 연결된 트리에서 읽어도 main 트리가 맨 앞(git과 같음) |
| | worktree_status, default_base | **gix** ✅ | 그 트리를 gix로 따로 엽니다. CLI는 트리 하나에 git을 6~12번 실행했습니다(status·log·reflog·config·rev-list·merge-base). status는 `--untracked-files=all`처럼 미추적 파일을 개별 경로로 읽습니다. `diff.ignoreSubmodules` 설정, unborn 브랜치, intent-to-add 항목은 CLI. `touched`(겹침 경고)는 merge_base 트리 ↔ HEAD 트리의 미반영 변경 경로와 현재 status의 파일 경로를 합칩니다. CLI는 base보다 앞선 커밋이 있을 때 `diff --name-only --no-renames`로 커밋의 변경 경로를 읽습니다. `squashed`인 경우에는 현재 status의 변경만 비교합니다. `uncommitted`는 현재 status의 파일 경로만 담습니다. 앱은 경로가 일치하는 파일을 백그라운드에서 후보로 모아 `both_changed`로 거른 뒤 세고, 조회에 실패한 워크트리는 해당 비교에서 제외합니다. 한 워크트리의 base가 다른 워크트리에 checkout되어 있으면, 그 쌍은 `touched` 대신 base 워크트리가 갈라진 뒤 바꾼 파일(`changed_between(merge_base, base HEAD)` + base의 `uncommitted`)과 비교하고, 경고는 base가 아닌 쪽에만 띄웁니다(`features/worktrees/overlap.rs`). base 워크트리가 rebase·bisect로 detached인 동안에는 `held`(돌아갈 브랜치와 그 커밋. `rebase-merge`·`rebase-apply`의 `head-name`, `BISECT_START`에서 읽음)로 base를 찾고, HEAD 대신 그 브랜치의 커밋과 비교합니다. 한 번의 조회에서 `changed_between`은 (merge_base, base HEAD) 쌍마다 한 번만 읽습니다. 같은 커밋에서 갈라진 워크트리가 여럿이어도 diff는 한 번이고, 경로 목록도 `Arc<[PathBuf]>` 하나를 같이 씁니다. 파일 개수 상한을 두지 않고 CLI 출력은 32 MiB로 제한합니다. `ahead_of_base`는 머지 커밋을 빼고 셉니다(CLI: `rev-list --count --no-merges`, 앞선 커밋이 있을 때만). `work_in_base`는 브랜치 reflog에서 이 브랜치가 직접 만든 커밋(commit·cherry-pick·revert, 커밋을 싣고 간 rebase) 중 하나라도 base에 들어갔는지 봅니다(최근 64개, CLI: 커밋마다 `merge-base --is-ancestor`). `squashed`는 base가 앞서 있고 앞선 커밋도 있을 때, 그 커밋들이 바꾼 파일의 트리 항목을 비교합니다. 내용이 다른 파일은 세 버전 모두 같은 모드의 일반 텍스트 파일이고 각 blob이 1 MiB 이하일 때만 줄 단위로 비교합니다. 공통 조상의 같은 줄 범위를 같은 내용으로 바꾼 변경이 base에 모두 있으면 squash로 판정합니다. base에서 바로 옆 줄을 더 고쳐 두 변경이 diff hunk 하나로 합쳐졌으면, 두 변경 모두 줄 수가 그대로일 때만 hunk 안의 같은 위치를 비교합니다. 줄 수가 바뀌면 위치를 맞출 수 없으므로 미병합으로 봅니다(`contains_text_changes`, gix와 CLI가 같이 씀). CLI는 `diff --raw -z --no-abbrev --no-renames`로 경로·모드·객체 ID를 읽고 필요한 blob만 `cat-file --batch`로 읽습니다 |
| | changed_between | **gix** ✅ | 두 커밋 트리 사이에 바뀐 경로(정렬, 이름 변경은 양쪽 경로). CLI는 `diff --name-only -z --no-renames`(32 MiB 제한). 워크트리 겹침 경고에서 base 워크트리가 갈라진 뒤 바꾼 파일을 읽을 때 씁니다 |
| | both_changed | **gix** ✅ | 워크트리 쌍마다 후보 경로 중 실제로 충돌할 수 있는 것만 남깁니다. 두 HEAD의 merge-base 뒤로 양쪽이 모두 바꿨고(커밋 또는 미커밋), 현재 내용이 서로 다른 파일입니다. 한쪽이 다른 쪽의 커밋을 이미 가졌거나 양쪽 내용이 같으면 뺍니다. 커밋된 내용은 트리의 객체 ID로, 미커밋 파일은 git 필터(줄 끝, LFS)를 거친 해시로 비교합니다. 해시는 메모리에서만 계산하고 객체를 디스크에 쓰지 않습니다. 1 MiB보다 큰 파일, 일반 파일이 아닌 것, 트리마다 500개를 넘는 미커밋 파일은 읽지 않고 다른 것으로 봅니다. CLI는 `merge-base`·`ls-tree -r -t -z`·`hash-object --stdin-paths`. 둘 다 실패하면 앱은 경로만 비교한 결과를 씁니다 |
| | pull_rebases | **gix** ✅ | 그 트리를 열어 `branch.<b>.rebase`, 없으면 `pull.rebase`를 읽습니다. git의 false 값(`false`·`no`·`off`·`0`)만 merge이고 `merges`·`interactive`는 rebase입니다. worktree의 "update from base" 기본값에만 씁니다 |
| | work_base (`Repository` 조합) | **gix** ✅ | default_base + 현재 트리의 worktree_status를 그대로 씁니다. 추측한 base(`base_guessed`)는 돌려주지 않습니다. linked 트리에서 base로 switch할 때만 읽습니다 |
| | snapshot_tree (`Repository`) | CLI | 에이전트 턴의 앞뒤 작업 트리를 tree 객체로 남깁니다(AI_INTEGRATION.md §9). 트리의 인덱스를 임시 파일에 복사하고 `GIT_INDEX_FILE`로 `add --all` → `write-tree`를 실행하므로 사용자의 인덱스·HEAD·파일은 바뀌지 않습니다. 인덱스 복사로 stat 캐시를 이어 받아 바뀐 파일만 해시합니다. 객체를 쓰는 작업이라 gix로 옮기지 않습니다. 받은 폴더가 하위 폴더여도 `rev-parse --show-toplevel`로 찾은 트리 최상위에서 실행합니다. 그 트리의 `--git-common-dir`이 탭 저장소와 다르면(서브모듈) 오류로 끝냅니다. 미추적 파일(`ls-files --others --exclude-standard`, 트리 전체)이 `MAX_SAVED_FILES`(5000)개나 `MAX_SAVED_BYTES`(64 MiB)를 넘으면 스냅샷을 만들지 않습니다. 인덱스 복사는 파일이 없을 때만 빈 인덱스로 대신하고, 다른 실패는 오류로 끝냅니다(stat 캐시 없이 전체를 다시 해시하지 않도록). 명령 로그에는 백그라운드로 남습니다 |
| | branch_work | CLI | 브랜치(로컬·원격)와 워크트리 메뉴의 "branch work history"에서만 읽습니다. base는 워크트리와 같은 순서로 찾고(`branch.<b>.gf-base`·`gh-merge-base` → 로컬 브랜치의 reflog 생성 기록 → 추측, `base_of`에 tip으로 브랜치 ref를 넘김), 원격 브랜치는 같은 원격의 base(`origin/<base>`)가 있으면 그것과 비교합니다. base가 추측이면 기본 브랜치와 흔한 base 후보 가운데 브랜치 줄기가 가장 먼저 닿는 줄기의 브랜치를 고릅니다(합쳐진 브랜치는 앞섬/뒤처짐 수로는 구별이 안 됩니다). `rev-list --first-parent`로 브랜치 줄기와 base 줄기를 읽어 브랜치 줄기에서 처음 base 줄기에 닿는 커밋(`meets`)을 찾습니다. 히스토리는 `meets..<ref>`를 `--first-parent --no-merges`로 읽습니다(`log`의 `no_merges`는 gix가 CLI로 넘김). base 브랜치(기본 base, `develop`·`trunk` 같은 흔한 base 이름. 다른 브랜치가 base로 기록한 브랜치는 아님: 쌓은 브랜치도 자기 작업이 있음)이거나, base가 없거나(기록된 base가 지워짐 포함) 어느 base 줄기와도 만나지 않으면 `base: None`(빈 목록). 줄기 출력이 읽기 한도를 넘거나 읽지 못하면 오류(전체 브랜치를 작업으로 보이지 않음). 커밋 검색과 위치 찾기(`log_position`)도 같은 `--first-parent --no-merges`로 걷습니다, 브랜치가 아니면 `None` |
| | add, remove, prune, lock/unlock | CLI | |
| | copy_included (`.worktreeinclude`) | CLI | 설정(`worktrees.copy_included`, 기본 켬)이 켜져 있으면 새 worktree를 만든 다음 별도 작업으로 실행합니다. 무시된 파일을 훑느라 몇 초 걸릴 수 있어서, worktree 추가와 탭 열기는 이 작업을 기다리지 않습니다. 패턴 해석은 git에 맡깁니다: `ls-files -z --others --ignored --exclude-from=.worktreeinclude`로 고른 파일 중 `check-ignore -z --stdin`이 무시한다고 한 것만 복사합니다. 복사는 프로세스 안에서 하고(일반 파일만, 이미 있는 파일은 두고, 링크 폴더를 지나지 않음) 결과는 `report_in_process`로 명령 로그에 남깁니다(실패한 파일은 별도 항목). 한 파일이라도 복사하지 못하면 작업이 실패로 끝나 알림에 뜹니다 |
| SubmoduleOps | 목록: submodule이 없을 때 | **gix** ✅ | `git submodule status`는 index의 gitlink를 나열하므로, gitlink가 없으면 프로세스 없이 빈 목록입니다(`.gitmodules`만 남은 경우·커밋 없는 저장소 포함). 셸 스크립트라 git을 8번 띄워 약 50ms가 걸렸고, 저장소를 열 때와 refs를 새로 읽을 때마다 실행됐습니다. bare 저장소는 CLI(git의 오류를 그대로) |
| | 목록: submodule이 있을 때(상태 포함), update/sync | CLI | 목록의 `(describe)`가 git의 describe 단계(태그 → `--tags` → `--contains` → `--all`)와 같아야 해서 CLI 유지 |
| RebaseOps | rebase_plan, squash_preview | **gix** ✅ | 두 백엔드가 같은 로직(`rebase_interactive::plan/preview`)을 공유하고 log·unpushed만 각자 구현 |
| | rebase_interactive, squash | CLI | gix-sequencer 없음 |
| StateOps | state | 파일 검사(백엔드 무관) | |
| StatusOps | status | **gix** ✅ | 3~7배. submodule은 `--ignore-submodules=none`과 같게(새 커밋·수정·untracked → 수정됨). intent-to-add 항목은 CLI |
| DiffOps | numstat | **gix** ✅ | 4~10배. gix diff 파이프라인(필터·바이너리 판정 git과 동일). submodule은 git 규칙대로(다른 커밋 `1 1`, 같은 커밋의 수정 `0 0`, untracked만 있으면 제외). 외부 diff 드라이버, 충돌 중 경로는 CLI |
| | diff(hunk) | CLI | hunk 위치가 git xdiff 휴리스틱과 정확히 같아야 하고, 파일 하나를 클릭할 때 한 번 실행되는 명령이라 이득이 작습니다 |
| BlameOps | blame | CLI | gix-blame "very early" |
| BranchOps | create(체크아웃 없이), delete | **gix** ✅ | ref 트랜잭션. reflog 메시지까지 git과 동일(`branch: Created from main`). 아래 경우는 CLI |
| | ↳ CLI로 보내는 경우 | CLI | `reference-transaction` hook 있음, remote 추적 브랜치에서 생성(git이 upstream 설정), `branch.autoSetupMerge`가 기본값 아님, 삭제할 브랜치에 `branch.<name>.*` 설정 있음(git이 함께 지움), 어느 worktree에서든 사용 중, `-d`인데 병합 안 됨 |
| | rename, switch, checkout_detached, delete_remote_branch, check_branch_name | CLI | reflog·설정 이동, worktree 갱신, push |
| TagOps | 경량 태그 생성·삭제 | **gix** ✅ | `git tag`처럼 대상 객체를 벗기지 않고 가리킴(태그의 태그) |
| | 주석 태그, push_tag | CLI | |
| CommitOps | commit, head_message | CLI | hook, 서명 |
| IndexOps / ConflictOps | stage, unstage, discard, apply_patch, 충돌 원본 조회와 해결 | CLI | 해결기는 충돌 인덱스 항목과 blob을 조회합니다. 결과는 워킹 트리와 인덱스 항목을 확인하고 쓴 뒤 해당 경로만 stage합니다. |
| IntegrateOps | merge, rebase, cherry-pick, revert, continue/skip/abort | CLI | sequencer 없음 |
| SyncOps | fetch(`--prune`, 한 remote 또는 `--all`) | **gix** ✅ (설정을 켰을 때만, 기본 CLI) | 진행률·취소·명령 로그 지원. 아래 차이 참고 |
| | ↳ CLI로 보내는 경우 | CLI | shallow 저장소, submodule 있음(git은 필요 시 submodule도 fetch), `src/*:dst/*` 외 refspec, `--all`에서 제외 설정된 remote, 등록되지 않은 URL, `followRemoteHEAD=always`, gix 오류(인증 실패 등) |
| | pull, push | CLI | 고수준 push 없음 |
| UndoOps | capture | **gix** ✅ | 기록되는 쓰기 작업마다 전후로 실행합니다. HEAD·index(`ls-files -s`처럼 리터럴 경로)·작업 트리 파일(`hash-object -w --no-filters`와 같은 blob)·ref·stash·config 섹션(`--local`, include 없음). SHA-256 저장소, sparse index, 평범하지 않은 경로(`..`, 절대 경로), symbolic ref, 구식 섹션 헤더(`[a.b]`), 값이 없거나 빈 config 키는 CLI |
| | stash_paths, restore, published_leaving | CLI | 쓰기, 또는 자주 불리지 않음 |
| | pin_saved_files(`for-each-ref`, `mktree`, `update-ref`) | CLI | 쓰기. undo 사본을 worktree마다 자기 ref(`refs/gf/undo-copies/main`, `…/worktrees/<이름>`)로 `git gc`에서 지킵니다. `refs/worktree/*`는 쓰지 않습니다. 다른 worktree에서 돌린 `git gc`가 보지 않아 사본을 지우고, 깨진 ref가 `git gc`와 `git log --all`을 실패시킵니다(git 2.50.1에서 확인). 0.7.0까지 함께 쓰던 `refs/gf/undo`는 처음 pin할 때 undo 기록이 있는 worktree에 나눠 주고 지웁니다 |
| BisectOps / LfsOps | 전부 | CLI | 미구현 |
| (ops::grep) | Find in Files의 텍스트 검색(`grep -z -n --column -I --untracked --exclude-standard`, `-i`·`-w`·`-F`/`-E`, pathspec) | CLI | 작업 트리의 추적 파일과 ignore되지 않은 미추적 파일을 찾고 바이너리는 건너뜁니다. bare 저장소는 `HEAD` 트리를 찾습니다. `RunOptions::line_limit`으로 2001줄째에서 git을 멈추고 줄마다 4 KiB만 남깁니다(압축된 파일의 긴 줄). 종료 코드 1은 stderr에 경고가 있어도 일치 없음입니다. gix에는 grep이 없습니다 |
| (ops::grep) `searched_files` | Find in Files의 이름 일치용 파일 목록(`ls-files -z --cached --others --exclude-standard`, bare는 `grep -l -z -e '' HEAD`, pathspec) | CLI | grep이 찾는 파일과 같은 범위를 같은 pathspec으로 얻습니다. bare에서 `ls-tree`를 쓰지 않는 이유는 pathspec 마법(`:!x`)과 glob을 받지 않기 때문입니다(빈 파일은 빠집니다). grep과 동시에 돌리고, `RunOptions::line_limit`(구분 바이트 `\0`)으로 20만 개에서 끊습니다. 실패해도 내용 결과는 그대로 보여 줍니다 |
| MaintenanceOps | commit-graph 작성(없을 때만) | CLI | 저장소 파일을 쓰는 작업이라 git이 만든 것과 같아야 함 |
| `GitRunner::run` | 프롬프트의 임의 git 명령 | CLI | `app/prompt_commands.rs`에서 직접 실행합니다. 로그인 후 다시 실행할 때는 처음 요청의 작업 디렉터리를 사용합니다. |
| (ops::identity) | 커밋할 이름·이메일 확인(`-c user.useConfigOnly=true var GIT_AUTHOR_IDENT`/`GIT_COMMITTER_IDENT`, `config --get user.name`/`user.email`), 전역 설정(`config --global user.name`/`user.email`) | CLI | 저장소에서 실행. `useConfigOnly`로 git이 로그인 이름·호스트로 추측하지 못하게 해, 설정이나 `GIT_AUTHOR_*`·`GIT_COMMITTER_*` 환경 변수가 있을 때만 알려진 것으로 봄. 전역 설정은 저장소 밖에서 실행 |
| (ops::credential) | 로그인 저장·삭제(`credential approve`/`reject`), 저장 토큰 조회(`credential fill`, 프롬프트 없이), 후보·저장 토큰으로 읽기 접근 시도(`ls-remote --heads`, 일회용 helper), helper 확인·설정(`config --get-urlmatch`/`--global credential.helper`) | CLI | 저장소 없이 실행. 계정 상태 확인은 일회용 helper의 인증 승인 여부를 보고, 사용자의 credential helper에 있는 토큰은 그대로 둠 |

## 3. 단계

| 단계 | 내용 | 완료 기준 |
|---|---|---|
| **P0** 인터페이스 분리 ✅ | `backend/` trait와 `CliBackend`를 만들고, ops 구현을 `impl XxxOps for CliBackend`로 옮깁니다. `routes.rs`가 전부 CLI로 보냅니다(log는 기존 gix 경로 유지) | 동작 변화 없음, 기존 테스트 전부 통과 |
| **P1** gix 조회 A ✅ | refs, remotes, reflog, stash 목록, worktree 목록, head, topo log, unpushed, rebase_plan, squash_preview | `tests/gix_contract.rs` 계약 테스트 통과(ahead/behind/gone upstream, 로컬 upstream, 경량·주석 태그, 여러 remote, stash, 잠긴 worktree, detached·unborn HEAD, 설정 변경 반영) |
| **P2** gix 조회 B ✅ | status, numstat (diff hunk는 CLI 유지) | 계약 테스트 통과(스테이징·워킹트리·이름변경+수정·권한 변경·줄끝 개행 변경·바이너리·중첩 untracked·충돌·detached·upstream), 벤치마크에서 이득 확인 |
| **P2b** submodule ✅ | submodule이 있는 저장소의 status·numstat (submodule 목록은 CLI 유지) | 계약 테스트 통과(깨끗함·다른 커밋·내용 수정·untracked·스테이징된 새 커밋·새로 추가·미초기화), 실제 저장소 3곳에서 벤치마크 결과 일치 |
| **P3** gix ref 쓰기 ✅ | 브랜치 생성·삭제, 경량 태그 생성·삭제 (이름변경은 reflog·설정 이동 때문에 CLI 유지) | 같은 저장소 두 벌에 CLI와 gix로 각각 적용해 ref·reflog·설정이 같은지 비교하는 계약 테스트 8건 통과, git이 해야 하는 경우는 CLI로 넘어가는지 확인, 명령 로그 기록 확인 |
| **P4** 선택 기능 ✅ | fetch를 gix로(설정 `git.gix_fetch`, `:gix-fetch on`) | 같은 원격 변경을 두 clone에 CLI·gix로 각각 fetch해 ref가 같은지 비교(새 커밋·새 브랜치·prune·강제 갱신·태그 자동 추적·도달 불가 태그 제외·remote HEAD 생성·`--all`), 객체 연결성 검사, 취소·대체 경로 테스트. 실제 HTTPS·SSH 원격과 인증 도우미로는 아직 확인하지 않음 |
| **P5** 조회 C ✅ | worktree_status, default_base, undo capture. 저장소 열기는 `rev-parse` 2번 → 1번(CLI 유지: 경로 표기가 git과 같아야 함) | 계약 테스트 통과(주 트리·연결 트리·base 기록/생성 기록/추측·detached·충돌·origin/HEAD 없음·ff/머지 커밋으로 base만 받은 트리·squash로 반영된 트리, capture의 index·파일·심볼릭 링크·실행 비트·주석 태그·stash·config·충돌 stage·unborn·submodule). 새 테스트는 gix가 `Unsupported`로 빠지면 실패하는 `served`로 확인 |
| 보류 | commit, checkout, reset, merge 계열, stash 쓰기, push/pull, blame, bisect, LFS | gix의 해당 crate가 "usable" 이상이 되면 다시 검토 |
| 보류 | clone | 2026-11-24 측정(gix 0.90, git 2.50.1, 같은 결과 확인): `file://`로 git 소스 저장소(커밋 8.3만·파일 4,876개) 9.0초 → 4.45초. git `index-pack`이 받은 뒤 델타를 푸는 약 4초가 사라짐. 로컬 GitLab HTTP의 델타 없는 150MB 저장소는 4.5초로 같음. 보류 이유: submodule을 받지 않고 hook을 실행하지 않음, `http://`에는 토큰을 보내지 않음(빌드 기능 `http-client-insecure-credentials` 필요), 로그인 재시도가 git 오류 문구에 맞춰져 있음, checkout 중 중단이 `Ok`로 돌아옴, pack을 gf 프로세스 안에서 풂. 이를 피하려면 gix 우선·git 대체 경로가 필요해 구조가 복잡해짐 |

### gix fetch가 git과 다른 점 (P4)

- `--prune`은 gix에 없어서 직접 구현했습니다: fetch 후 각 refspec 대상(`refs/remotes/<name>/`) 아래에서 원격에 더 이상 없는 ref를 ref 트랜잭션으로 지웁니다.
- git 2.48+처럼 없는 `refs/remotes/<name>/HEAD`를 원격 HEAD로 만듭니다. 설치된 git이 2.48 미만이면 만들지 않습니다(같은 결과를 위해 `git --version`을 한 번 확인).
- `FETCH_HEAD`를 쓰지 않고, `gc --auto`를 실행하지 않으며, remote 추적 ref의 reflog 메시지가 git과 다릅니다. pull은 CLI가 다시 fetch하므로 영향이 없습니다.
- HTTPS는 시스템 TLS(macOS Security.framework), SSH는 `ssh` 프로그램, 자격 증명은 git과 같은 credential helper를 씁니다. 실패하면 CLI가 다시 fetch합니다.

## 4. 새 명령을 추가할 때

1. 해당 영역 trait(`backend/mod.rs`)에 메서드를 추가합니다.
2. `ops/<영역>.rs`의 `impl XxxOps for CliBackend`에 CLI 구현을 추가합니다. 모든 명령은 CLI 구현을 반드시 가집니다.
3. gix로 처리할 수 있으면 GixBackend에도 구현하고 §5 계약 테스트를 추가합니다.
4. `routes.rs`에 `Repository` 메서드를 추가하고 백엔드를 고릅니다. 위 §2 표도 갱신합니다.

## 5. 검증

### 벤치마크 (P2b 시점, `tests/gix_bench.rs`, 5회 중 최소값)

벤치마크는 두 백엔드의 결과가 다르면 `MISMATCH`를 출력합니다. 아래 저장소에서는 모두 일치했습니다.

```bash
GF_BENCH_REPO=/path/to/repo cargo test -p gf-git --release --test gix_bench -- --ignored --nocapture
```

| 명령 | 4만 커밋·submodule 있음 | oh-my-zsh(shallow) | gf | git.git(8.3만 커밋, macOS) |
|---|---|---|---|---|
| status | 44.4 → 13.5ms | 14.8 → 4.9ms | 8.5 → 1.2ms | 17.7 → 6.2ms |
| numstat(unstaged) | 28.9 → 5.5ms | 8.9 → 1.3ms | 13.8 → 3.2ms | 11.3 → 3.0ms |
| log topo 1000 | 16.7 → 5.6ms | CLI (shallow) | CLI (commit-graph 없음) | 17.8 → **30.5ms** |
| branches | 8.0 → 1.1ms | 7.9 → 0.18ms | 6.7 → 0.04ms | 7.6 → 0.55ms |
| unpushed_count | 13.1 → 0.5ms | 13.5 → 1.6ms | 13.2 → 0.17ms | 13.6 → **37.3ms** |
| stashes | 5.9 → 0.01ms | 6.0 → 0.01ms | 6.2 → 0.02ms | 6.2 → 0.01ms |

git.git 열은 2026-11에 잰 값입니다. 이 저장소에서는 gix의 topo walk와 `unpushed_count`가 CLI보다 느립니다. 원인(walk 초기화 비용으로 추정, 한 페이지에 약 30ms가 고정으로 듭니다)을 확인하기 전까지 라우팅은 그대로 둡니다.

- 계약 테스트는 `crates/gf-git/tests/gix_contract.rs`에 있습니다. 새 gix 구현을 추가하면 여기에 `same(&repo, "이름", |b| async move { call!(b, XxxOps::x(…)) })` 한 줄을 추가합니다.

- **계약 테스트:** 같은 `TestRepo` fixture에서 gix와 CLI 결과가 같은지 비교합니다(`assert_eq!(gix, cli)`). fixture는 다음 경우를 포함합니다.
  - merge가 있는 저장소, 이름 변경, 바이너리 파일
  - submodule, worktree, detached HEAD, unborn 브랜치
  - 충돌 상태, 비ASCII 경로
- **CI:** 기본 빌드와 `--no-default-features`(CLI만) 둘 다 테스트합니다.
- **벤치마크:** 큰 저장소에서 비교해 **더 빠르고 결과가 같을 때만** gix로 바꿉니다.
- **캐시 무효화:** 파일 감시기가 `.git/config`나 packed-refs 변경을 알리면 gix 핸들을 다시 엽니다.

참고: [crate-status.md](https://github.com/GitoxideLabs/gitoxide/blob/main/crate-status.md), [STABILITY.md](https://github.com/GitoxideLabs/gitoxide/blob/main/STABILITY.md)

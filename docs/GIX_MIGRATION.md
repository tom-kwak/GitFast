# gix · CLI 백엔드 선택

git 명령은 영역별 trait(`XxxOps`)로 정의하고, 명령마다 gix나 git CLI 구현을 골라 부릅니다. 결과가 같고 더 빠를 때만 gix를 씁니다.

- gix는 **0.90 계열로 고정**합니다. `0.x`는 마이너 버전마다 깨질 수 있으므로 올릴 때는 §5 계약 테스트를 통과해야 합니다.
- `unstable` 기능 플래그를 켜지 않고, "very early"(gix-blame)와 "idea"(gix-rebase, gix-sequencer, gix-lfs) 등급의 crate를 쓰지 않습니다([crate-status.md](https://github.com/GitoxideLabs/gitoxide/blob/main/crate-status.md)).
- gix는 hook 실행과 GPG 서명을 지원하지 않습니다. 이 둘이 걸리는 쓰기(commit, checkout, push 등)는 CLI에 남깁니다.

## 1. 구조

- `backend/mod.rs`: trait. 메서드는 `fn x(&self, …) -> impl Future<Output = Result<T>> + Send`이고 구현은 `async fn`으로 씁니다.
- `backend/gix_*.rs`: `GixBackend`. `ops/*.rs`: 타입·파서와 `impl XxxOps for CliBackend`. `routes.rs`: `Repository`의 메서드별 백엔드 선택.
- **폴백**: gix 우선 명령은 `gix_then_cli!(self, XxxOps::x(…))`입니다. gix가 `Unsupported`를 돌려주거나 실패하면 CLI로 다시 시도합니다. 결과가 달라질 수 있는 애매한 경우(`insteadOf`, 서명된 태그 등)는 추측하지 않고 `Unsupported`를 돌려줍니다.
- **설정 변경**: 저장소 `config`가 바뀌면 gix 핸들을 다시 엽니다. CLI로 바꾼 remote·upstream이 바로 반영됩니다.
- **명령 로그**: gix로 한 쓰기도 `GitRunner::report_in_process`로 남깁니다.
- **에러**: gix 오류는 `gix_backend::err`로 감싸 원인 사슬을 보존하고, gf가 결과에서 찾아낸 실패는 `fail`로 만듭니다. 실패 다이얼로그는 CLI로 재시도했을 때의 stderr로 분류합니다.
- **끄기**: 환경 변수 `GF_GIT_BACKEND=cli` 또는 `--no-default-features`.
- **gix fetch**: 기본은 꺼짐. 프롬프트의 `:gix-fetch on`(설정 `git.gix_fetch`)으로 켭니다.

## 2. 명령별 백엔드

`routes.rs`와 함께 고칩니다. 긴 규칙은 표 아래에 있습니다.

| 영역(trait) | 명령 | 백엔드 | 근거 |
|---|---|---|---|
| LogOps | log: 기본 순서, `--first-parent`, 범위(`a..b`, `^a`), `--all`, skip/max-count | **gix** ✅ | `--all`은 `HIDDEN_REFS`(`refs/stash`, `refs/prefetch/`, `refs/original/`, `refs/notes/`)를 뺍니다. CLI는 `--exclude`로, gix는 ref 목록에서 거릅니다 |
| | log: `--topo-order`·`--date-order` | **gix** ✅ (commit-graph가 있을 때만) | commit-graph가 있으면 gix가 빠르고(3배), 없으면 git이 3배 빠릅니다. 단, git.git(8.3만 커밋, commit-graph 있음)에서는 gix가 더 느립니다(§5). shallow 저장소는 CLI |
| | log: 경로 필터, `--follow`, `--author`, `--grep`, `-S`, `--no-merges`, `a...b` | CLI | gix가 `Unsupported` 반환 |
| | head_exists | **gix** ✅ | |
| RefOps / RemoteOps | branches(upstream·ahead/behind·gone 포함), tags, remotes, unpushed_count, unpushed, unpushed_recent | **gix** ✅ | gix-ref·config 안정화 후보. 서명된 태그, `insteadOf`, URL이 여러 개인 remote는 CLI |
| | 히스토리 커밋 검색(메시지·해시) | CLI | 메시지는 대소문자 무시 고정 문자열 grep, 해시는 같은 범위의 rev-list에서 접두어를 비교합니다. 해시 일치를 먼저 보여주고 중복을 제거합니다 |
| ReflogOps | reflog, head_oid | **gix** ✅ | |
| | reset, undo_to | CLI | 고수준 reset 없음 |
| StashOps | stashes(목록) | **gix** ✅ | `refs/stash` reflog |
| | push/apply/pop/drop | CLI | |
| WorktreeOps | 목록 | **gix** ✅ | unborn 브랜치의 worktree는 CLI. 연결된 트리에서 읽어도 main 트리가 맨 앞(git과 같음) |
| | worktree_status, default_base | **gix** ✅ | 그 트리를 gix로 따로 엽니다(CLI는 트리마다 git 6~12번). `diff.ignoreSubmodules` 설정, unborn 브랜치, intent-to-add 항목은 CLI. 규칙은 아래 "worktree_status" |
| | changed_between | **gix** ✅ | 두 커밋이나 tree 사이에 바뀐 경로(이름 변경은 양쪽 경로) |
| | both_changed | **gix** ✅ | 아래 "겹침 경고". 둘 다 실패하면 앱은 경로만 비교한 결과를 씁니다 |
| | pull_rebases | **gix** ✅ | 그 트리를 열어 `branch.<b>.rebase`, 없으면 `pull.rebase`를 읽습니다. git의 false 값(`false`·`no`·`off`·`0`)만 merge이고 `merges`·`interactive`는 rebase입니다. worktree의 "update from base" 기본값에만 씁니다 |
| | work_base (`Repository` 조합) | **gix** ✅ | default_base + 현재 트리의 worktree_status를 그대로 씁니다. 추측한 base(`base_guessed`)는 돌려주지 않습니다. linked 트리에서 base로 switch할 때만 읽습니다 |
| | snapshot_tree | CLI | 에이전트 턴의 작업 트리를 tree 객체로 남깁니다(AI_INTEGRATION.md §9). 아래 "snapshot_tree" |
| | branch_now, try_merge | CLI | 에이전트의 `check_merge`(AI_INTEGRATION.md §12.9). git 2.38 이상(`into`에 쓸 워크트리가 없으면 2.41). 아래 "try_merge" |
| | branch_work | CLI | "branch work history". 아래 "branch_work" |
| | add, remove, prune, lock/unlock | CLI | |
| | copy_included (`.worktreeinclude`) | CLI | 설정 `worktrees.copy_included`(기본 켬). 무시된 파일을 훑느라 몇 초 걸릴 수 있어 worktree를 만든 뒤 별도 작업으로 실행합니다. 패턴 해석은 git에 맡기고(`ls-files --exclude-from`, `check-ignore`), 복사는 프로세스 안에서 일반 파일만, 이미 있는 파일은 두고 합니다 |
| SubmoduleOps | 목록: submodule이 없을 때 | **gix** ✅ | index에 gitlink가 없으면 프로세스 없이 빈 목록입니다(`git submodule status`는 약 50ms). bare 저장소는 CLI |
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
| IndexOps / ConflictOps | stage, unstage, discard, apply_patch, 충돌 원본 조회와 해결, 충돌 되살리기 | CLI | 해결기는 충돌 인덱스 항목과 blob을 조회합니다. 충돌은 `ls-files --resolve-undo`의 항목을 `update-index --index-info`로 되돌린 뒤 `checkout --merge`(한쪽이 지웠으면 `--ours`/`--theirs`)로 되살립니다. `checkout --merge`만으로는 수정/삭제 충돌을 되살릴 수 없습니다. 결과는 워킹 트리와 인덱스 항목을 확인하고 쓴 뒤 해당 경로만 stage합니다. |
| FileOps | save_file | 파일 I/O | git을 쓰지 않습니다. 디스크 내용이 읽은 때와 같으면 임시 파일로 바꿔치기하고 index는 그대로 둡니다 |
| FileOps | create_file | 파일 I/O | git을 쓰지 않습니다. 빈 파일과 없는 폴더를 만들고, 있는 것은 덮어쓰지 않으며 `.git`은 거절합니다 |
| FileOps | create_folder | 파일 I/O | create_file과 같은 검사로 빈 폴더를 만듭니다 |
| IntegrateOps | merge, rebase, cherry-pick, revert, continue/skip/abort | CLI | sequencer 없음 |
| SyncOps | fetch(`--prune`, 한 remote 또는 `--all`) | **gix** ✅ (설정을 켰을 때만, 기본 CLI) | 진행률·취소·명령 로그 지원. 아래 차이 참고 |
| | ↳ CLI로 보내는 경우 | CLI | shallow 저장소, submodule 있음(git은 필요 시 submodule도 fetch), `src/*:dst/*` 외 refspec, `--all`에서 제외 설정된 remote, 등록되지 않은 URL, `followRemoteHEAD=always`, gix 오류(인증 실패 등) |
| | pull, push | CLI | 고수준 push 없음 |
| UndoOps | capture | **gix** ✅ | 기록되는 쓰기 작업마다 전후로 실행합니다. HEAD·index(`ls-files -s`처럼 리터럴 경로)·작업 트리 파일(`hash-object -w --no-filters`와 같은 blob)·ref·stash·config 섹션(`--local`, include 없음). SHA-256 저장소, sparse index, 평범하지 않은 경로(`..`, 절대 경로), symbolic ref, 구식 섹션 헤더(`[a.b]`), 값이 없거나 빈 config 키는 CLI |
| | stash_paths, restore, published_leaving | CLI | 쓰기, 또는 자주 불리지 않음 |
| | pin_saved_files | CLI | undo 사본을 worktree별 ref(`refs/gf/undo-copies/…`)로 `git gc`에서 지킵니다. `refs/worktree/*`는 쓰지 않습니다. 다른 worktree의 `git gc`가 보지 못해 사본을 지우고, 깨진 ref가 `git gc`와 `git log --all`을 실패시킵니다(git 2.50.1) |
| BisectOps / LfsOps | 전부 | CLI | gix 구현 없음 |
| (ops::grep) | Find in Files의 텍스트 검색 | CLI | gix에는 grep이 없습니다. 추적 파일과 ignore되지 않은 미추적 파일을 찾고, bare 저장소는 `HEAD` 트리를 찾습니다. 2001줄째에서 git을 멈추고 줄마다 4 KiB만 남깁니다. 찾는 대로 넘깁니다(`RunOptions::lines`). 스레드는 4개입니다: 기본값(코어 수)은 macOS에서 파일을 열 때 서로 기다려 더 느립니다. 종료 코드 1은 stderr에 경고가 있어도 일치 없음입니다 |
| | `untracked_folders` | CLI | Files 탭의 빈 폴더. `ls-files --others --exclude-standard --directory`의 `/`로 끝나는 줄 |
| | `ignored_files` · `is_ignored` | CLI | Files 탭의 ignore 파일 표시와, ignore 파일 저장 때 undo 복사본을 남기지 않는 판단. `ls-files --others --ignored --directory`로 통째로 무시된 폴더는 한 줄만 받습니다 |
| | `searched_files` | CLI | Find in Files의 이름 검색과 Files 탭. grep과 같은 범위의 파일 목록(20만 개까지, 넘으면 `FileList::truncated`). bare에서 `ls-tree` 대신 `grep -l`을 쓰는 이유는 `ls-tree`가 pathspec 마법(`:!x`)과 glob을 받지 않기 때문입니다 |
| MaintenanceOps | commit-graph 작성(없을 때만) | CLI | 저장소 파일을 쓰는 작업이라 git이 만든 것과 같아야 함 |
| `GitRunner::run` | 프롬프트의 임의 git 명령 | CLI | `app/prompt_commands.rs`에서 직접 실행합니다. 로그인 후 다시 실행할 때는 처음 요청의 작업 디렉터리를 사용합니다. |
| (ops::incoming) | PR·MR의 커밋과 브랜치 가져오기, merge-base | CLI | `--no-write-fetch-head`로 `FETCH_HEAD`(마지막 fetch 시각)를 건드리지 않습니다. 커밋이 이미 있으면 fetch하지 않습니다. 로컬 브랜치가 있으면 `ls-remote`로 서버의 커밋을 먼저 비교합니다. fetch의 non-fast-forward 거부는 종료 코드로 구분되지 않습니다 |
| (ops::identity) | 커밋할 이름·이메일 확인, 전역 설정 | CLI | `user.useConfigOnly=true`로 git이 로그인 이름·호스트로 추측하지 못하게 합니다 |
| (ops::credential) | 로그인 저장·삭제·조회, 읽기 접근 시도, helper 확인·설정 | CLI | 저장소 없이 실행. 접근 시도는 일회용 helper를 써서 사용자의 토큰을 바꾸지 않습니다(FEATURES.md "계정과 로그인") |

### worktree_status

- `touched`(겹침 경고의 후보)는 merge-base 트리 ↔ HEAD 트리의 변경 경로와 현재 status의 경로를 합칩니다. `squashed`면 현재 status만 봅니다. `uncommitted`는 현재 status의 경로입니다.
- `ahead_of_base`는 머지 커밋을 빼고 셉니다.
- `work_in_base`는 브랜치 reflog에서 이 브랜치가 직접 만든 커밋(최근 64개) 중 하나라도 base에 들어갔는지 봅니다.
- `squashed`는 앞선 커밋들이 바꾼 파일이 base에 같은 내용으로 있는지 봅니다. 내용이 다르면 1 MiB 이하의 일반 텍스트만 줄 단위로 비교합니다(`contains_text_changes`, gix와 CLI가 같이 씀). 위치를 맞출 수 없으면 미병합으로 봅니다.

### 겹침 경고 (`both_changed`, `features/worktrees/overlap.rs`)

- 경로가 겹치는 후보 중 두 HEAD의 merge-base 뒤로 **양쪽이 모두 바꿨고 현재 내용이 다른** 파일만 남깁니다. 미커밋 파일은 git 필터를 거친 해시로 비교하며 객체를 디스크에 쓰지 않습니다.
- 1 MiB보다 큰 파일, 일반 파일이 아닌 것, 트리마다 500개를 넘는 미커밋 파일은 읽지 않고 다른 것으로 봅니다.
- 한 워크트리의 base가 다른 워크트리에 checkout되어 있으면, base가 갈라진 뒤 바꾼 파일(`changed_between` + `uncommitted`)과 비교하고 경고는 base가 아닌 쪽에만 띄웁니다. base 워크트리가 rebase·bisect로 detached인 동안에는 `held`(돌아갈 브랜치)로 찾습니다.

### snapshot_tree

- 인덱스를 임시 파일에 복사하고 `GIT_INDEX_FILE`로 `add --all` → `write-tree`를 실행합니다. 사용자의 인덱스·HEAD·파일은 바뀌지 않고, stat 캐시를 이어 받아 바뀐 파일만 해시합니다.
- 하위 폴더를 받아도 트리 최상위에서 실행합니다. `--git-common-dir`이 탭 저장소와 다르면(서브모듈) 오류입니다.
- 미추적 파일이 `MAX_SAVED_FILES`(5000)개나 `MAX_SAVED_BYTES`(64 MiB)를 넘으면 만들지 않습니다.

### try_merge (`ops/merge_check.rs`)

- `git merge-tree --write-tree <커밋> <커밋>`으로 합쳐 봅니다. ref·인덱스·파일은 바뀌지 않고 참조 없는 객체만 남습니다. **충돌 여부는 종료 코드로만** 판단합니다(0 없음, 1 충돌). 충돌인데 파일 목록이 빌 수 있습니다. 128이면 `merge-base`로 공통 히스토리가 없는지 확인하고, 129(옵션을 모르는 git)는 `Unsupported`입니다.
- 미커밋 작업은 `snapshot_tree`의 트리를 브랜치 끝을 부모로 하는 커밋으로 감싸서 넣습니다(`branch_now`). 트리와 `--merge-base`를 넘기지 않는 이유: merge-base가 여러 개인 히스토리에서 하나만 고르면 `git merge`와 결과가 달라집니다. 이름을 고정하고 날짜는 브랜치 끝의 것을 써서 같은 작업은 같은 커밋이 됩니다. 1970년으로 고정하면 commit-graph가 없을 때 merge-base를 찾느라 히스토리 전체를 훑습니다(커밋 30만 개에서 0.58초, 끝의 날짜면 0.01초 미만).
- **속성(`.gitattributes`)은 `into`의 것을 씁니다.** `git merge`는 실행한 트리의 속성을 따르므로(`merge=union`이면 충돌이 없음), 탭의 폴더에서 실행하면 그 탭의 브랜치에 따라 답이 달라집니다. `into`의 트리에서 실행하고, 작업을 모두 담은 트리가 없으면 `--attr-source=<into 커밋>`(2.41)을 씁니다. 환경 변수 `GIT_ATTR_SOURCE`는 옛 git이 조용히 무시하므로 쓰지 않습니다. 브랜치끼리도 `into`의 속성을 씁니다: 둘은 `into`에서 만나고, 나중에 합치는 쪽이 거기서 충돌합니다.
- **브랜치는 `for-each-ref`가 적은 이름으로 찾습니다.** 대소문자를 가리지 않는 파일 시스템에서 `show-ref --verify`와 `rev-parse`는 `Feature/A`로 `feature/a`를 찾아 주는데, 그 이름으로는 워크트리를 못 찾아 미커밋 작업이 빠집니다. 반대로 `git worktree add <폴더> Feature/A`로 만든 트리는 `feature/a`를 `Feature/A`로 적으므로 그 트리는 `feature/a`의 것으로 봅니다.
- 스냅샷에는 무시된 파일과 서브모듈 안의 미커밋 변경이 없습니다. "미커밋 변경이 없다"고 말하지 않습니다.
- 트리에서 merge·rebase가 진행 중이거나 풀지 않은 충돌이 있으면 브랜치 끝만 씁니다(`Taken::Unfinished`). 파일의 충돌 표시를 작업 내용으로 합치면 "충돌 없음"이 나올 수 있습니다.
- "겹침 경고"와 합치지 않습니다. 경고는 새로고침마다 도는 후보 계산이라 객체를 쓰지 않고, 같은 파일의 다른 줄을 고친 것도 알립니다.

### add_worktree, set_branch_base

- git은 `config.lock`을 기다리지 않고 바로 실패합니다. 설정 쓰기는 `CliBackend::write_config`로 하면 약 1.3초 동안 다시 시도합니다. 새 `git config` 쓰기도 이것을 씁니다.
- 워크트리는 만들었는데 base를 적지 못하면 `GfError::BaseNotKept`입니다. 부르는 쪽은 실패가 아니라 "만들어짐, 기록 없음"으로 다룹니다.

### branch_work

- base는 `branch.<b>.gf-base`·`gh-merge-base` → reflog 생성 기록 → 추측 순으로 찾습니다(`base_of`). 추측은 브랜치 줄기(`--first-parent`)가 가장 먼저 닿는 줄기의 브랜치를 고릅니다. 합쳐진 브랜치는 앞섬/뒤처짐 수로 구별되지 않기 때문입니다.
- 히스토리는 `meets..<ref>`를 `--first-parent --no-merges`로 읽습니다. 검색과 `log_position`도 같은 조건으로 걷습니다.
- base 브랜치이거나 base를 찾지 못하면 `base: None`(빈 목록)입니다. 줄기를 끝까지 읽지 못하면 오류로 끝냅니다. 전체 브랜치를 작업으로 보이지 않기 위해서입니다.

## 3. gix로 옮기지 않은 것

- commit, checkout, reset, merge 계열, stash 쓰기, push/pull, blame, bisect, LFS: gix의 해당 crate가 "usable" 이상이 되면 다시 검토합니다.
- diff hunk: 위치가 git xdiff와 정확히 같아야 하고 클릭마다 한 번이라 이득이 작습니다.
- clone(2026-11-24, gix 0.90): git.git은 9.0초 → 4.45초로 빨랐지만 보류했습니다. submodule을 받지 않고 hook을 실행하지 않으며, `http://`에 토큰을 보내지 않고, 로그인 재시도가 git 오류 문구에 맞춰져 있고, checkout 중 중단이 `Ok`로 돌아옵니다.

### gix fetch가 git과 다른 점

- `--prune`은 gix에 없어서 직접 구현했습니다: fetch 후 각 refspec 대상(`refs/remotes/<name>/`) 아래에서 원격에 더 이상 없는 ref를 ref 트랜잭션으로 지웁니다.
- git 2.48+처럼 없는 `refs/remotes/<name>/HEAD`를 원격 HEAD로 만듭니다. 설치된 git이 2.48 미만이면 만들지 않습니다(같은 결과를 위해 `git --version`을 한 번 확인).
- `FETCH_HEAD`를 쓰지 않고, `gc --auto`를 실행하지 않으며, remote 추적 ref의 reflog 메시지가 git과 다릅니다. pull은 CLI가 다시 fetch하므로 영향이 없습니다.
- HTTPS는 시스템 TLS(macOS Security.framework), SSH는 `ssh` 프로그램, 자격 증명은 git과 같은 credential helper를 씁니다. 실패하면 CLI가 다시 fetch합니다.

## 4. 새 명령을 추가할 때

1. DEVELOPMENT.md §6대로 trait 메서드와 CLI 구현을 추가합니다. 모든 명령은 CLI 구현을 가집니다.
2. gix로 처리할 수 있으면 `GixBackend`에 구현하고 `tests/gix_contract.rs`에 `same(&repo, "이름", |b| async move { call!(b, XxxOps::x(…)) })`를 추가합니다. gix가 `Unsupported`로 빠지는지는 `served`로 확인합니다.
3. fixture에는 merge, 이름 변경, 바이너리, submodule, worktree, detached·unborn HEAD, 충돌, 비ASCII 경로를 넣습니다.
4. 큰 저장소에서 벤치마크해 더 빠르고 결과가 같을 때만 `routes.rs`에서 gix를 고릅니다.
5. §2 표를 고칩니다.

## 5. 검증

CI는 기본 기능으로만 테스트합니다. `--no-default-features`(CLI만) 빌드는 CI가 확인하지 않으므로 백엔드 구조를 바꾸면 로컬에서 돌립니다.

벤치마크는 두 백엔드의 결과가 다르면 `MISMATCH`를 출력합니다.

```bash
GF_BENCH_REPO=/path/to/repo cargo test -p gf-git --release --test gix_bench -- --ignored --nocapture
```

CLI → gix, 5회 중 최소값입니다.

| 명령 | 4만 커밋·submodule 있음 | oh-my-zsh(shallow) | gf | git.git(8.3만 커밋, macOS) |
|---|---|---|---|---|
| status | 44.4 → 13.5ms | 14.8 → 4.9ms | 8.5 → 1.2ms | 17.7 → 6.2ms |
| numstat(unstaged) | 28.9 → 5.5ms | 8.9 → 1.3ms | 13.8 → 3.2ms | 11.3 → 3.0ms |
| log topo 1000 | 16.7 → 5.6ms | CLI (shallow) | CLI (commit-graph 없음) | 17.8 → **30.5ms** |
| branches | 8.0 → 1.1ms | 7.9 → 0.18ms | 6.7 → 0.04ms | 7.6 → 0.55ms |
| unpushed_count | 13.1 → 0.5ms | 13.5 → 1.6ms | 13.2 → 0.17ms | 13.6 → **37.3ms** |
| stashes | 5.9 → 0.01ms | 6.0 → 0.01ms | 6.2 → 0.02ms | 6.2 → 0.01ms |

git.git 열은 2026-11에 잰 값입니다. 이 저장소에서는 gix의 topo walk와 `unpushed_count`가 CLI보다 느립니다. 원인(walk 초기화 비용으로 추정, 한 페이지에 약 30ms가 고정으로 듭니다)을 확인하기 전까지 라우팅은 그대로 둡니다.

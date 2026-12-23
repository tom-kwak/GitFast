# gf — 제품 방향과 남은 계획

macOS·Windows용 Git GUI(Linux 예정), Rust + iced 0.14. 구조, 코딩 규칙, 디자인·상호작용 원칙은 [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md), 있는 기능은 [README](README.md)를 봅니다.
절 번호(§7.2, §10)는 코드 주석이 참조하므로 바꾸지 않습니다.

## 1. 기술 선택의 이유

| 영역 | 선택 | 이유 |
|---|---|---|
| UI | iced 0.14 (wgpu) | 순수 Rust, 크로스플랫폼, Elm 구조라 피처를 모듈로 나누기 좋음 |
| git 쓰기·실행 | 시스템 `git` CLI | hooks, credential helper, LFS, 서명, `.gitconfig`가 사용자의 터미널과 같게 동작 |
| git 조회·ref 편집 | gix | 프로세스 없이 빠름. 결과가 같을 때만([docs/GIX_MIGRATION.md](docs/GIX_MIGRATION.md)) |
| 구문 강조 | syntect + two-face | VS Code와 같은 TextMate 문법. `<config>/syntaxes/`의 사용자 문법을 자동 로드 |
| HTTP | reqwest (native-tls) | gix가 이미 빌드하는 클라이언트를 같이 씀 |
| 자격 증명 | git credential helper | gf는 토큰을 보관하지 않음 |
| 내장 터미널 | iced_term(패치) + alacritty_terminal | 구조화 UI로 못 하는 명령의 폴백 |

## 4. "모든 git 명령" 지원 전략

| 단계 | 대상 | 상태 |
|---|---|---|
| 1. 전용 UI | 일상 명령 | 대부분 완료 |
| 2. 스펙 기반 자동 폼(`CommandSpec`) | gc, fsck, archive, bundle, notes, rerere, sparse-checkout, maintenance, range-diff … | M5 |
| 3. 폴백 | alias, 플러그인, 스펙에 없는 조합 | 완료: `gf ❯` 프롬프트, 내장 터미널 |

`CommandSpec`은 명령의 이름, 옵션, 인자, 위험도를 데이터로 기술해 폼·팔레트·단축키·커스텀 액션이 공유하게 합니다.

## 5. 아직 없는 기능 후보

- **보기**: 이미지 diff, 저장소 그룹
- **편집**: 커밋 템플릿·Conventional Commits 도우미·Co-author, 외부 머지툴, 체크아웃하지 않은 브랜치로의 드래그&드롭
- **커밋 흐름**: 커밋 입력을 작업 영역 아래의 공통 행으로 옮기는 배치(지금은 파일 목록 아래), 본문 펼침에 묶이지 않은 `Amend last commit…`, diff 제목에 출처(커밋 ID, Unstaged/Staged) 표시. 사용자 비교를 거쳐 정할 가설입니다
- **Find in Files**: 다른 브랜치·커밋에서 찾기, 창 안 미리보기, 바꾸기, 외부 에디터를 그 줄에서 열기
- **편의**: 커맨드 팔레트(⌘⇧P), 패널 안 단축키 커스터마이즈, 자동 fetch, 커스텀 액션, 한국어/영어 UI

## 6. Git Flow (M6)

- git-flow CLI 없이 순수 git 명령 조합으로 구현합니다.
- 설정은 `git config gitflow.*` 키를 **git-flow-avh와 같게** 저장해 터미널에서 git-flow를 쓰는 팀원과 호환합니다.
- 기능
  - `init`: master/develop 이름, prefix(feature/ release/ hotfix/ support/ bugfix/), 버전 태그 prefix
  - feature / bugfix / release / hotfix / support: start · finish · publish · track · delete
  - finish 옵션: squash, no-ff, keep branch, 태그 메시지, push 여부
  - 사이드바에 진행 중인 feature/release/hotfix 그룹
- 전략은 `trait BranchingModel`로 추상화해 GitHub Flow, trunk-based 등을 나중에 추가할 수 있게 합니다.

## 7. Git 서버 연동 (M7)

### 7.1 있는 것과 만들 것

`HostingProvider`는 제공자 종류, 호스트 판별, 토큰 발급 주소와 권한을 제공합니다. 저장소·MR·파이프라인 API는 아직 없습니다. 추가할 때 `RepoApi`, `MergeRequestApi`, `PipelineApi`로 나누고, 지원하지 않는 기능은 `Unsupported`를 돌려줘 UI가 메뉴를 비활성화하게 합니다.

### 7.2 계정과 clone

HTTPS 토큰 로그인(여러 계정, self-hosted 포함), 토큰 확인, 인증 실패 시 로그인 후 재실행, URL clone은 있습니다. 동작과 결정은 [docs/FEATURES.md](docs/FEATURES.md) "계정과 로그인"에 있습니다.

남음:

- OAuth Device Flow
- clone: 연결된 계정의 저장소 검색, 브랜치·depth·submodule 옵션
- Bitbucket·Gitea(Codeberg·Forgejo)·Azure DevOps. 지금은 other로 다룹니다. 0.0.17까지 있던 `gf-hosting-{bitbucket,gitea,azure}` 크레이트를 git 기록에서 되살릴 수 있습니다

### 7.4 GitLab MR (1차 대상)

- 목록: 내가 만든 / 리뷰 요청 / 전체, 상태·라벨·작성자 필터
- 생성: 대상 브랜치, 템플릿, 리뷰어·담당자·라벨·마일스톤, draft, 머지 후 브랜치 삭제/squash
- 상세·리뷰: diff(앱 diff 뷰 재사용), 파이프라인 상태, 라인 코멘트, 스레드 답글/해결, approve
- 머지: merge / squash / rebase, 파이프라인 성공 시 머지. MR 브랜치 로컬 체크아웃

### 7.5 GitHub

저장소 목록부터. PR은 `MergeRequestApi` 구현만 추가하면 UI가 그대로 동작하게 설계합니다.

## 8. 마일스톤

M0~M4(기반, git 코어, 앱 셸, 일상 작업, 고급 작업)는 끝났습니다. M6, M7, M10은 서로 독립입니다.

| 단계 | 남은 일 |
|---|---|
| **M5 전 명령 지원** (다음) | CommandSpec, 자동 폼, 커맨드 팔레트, 커스텀 액션. 내장 터미널은 완료 |
| **M6 Git Flow** | §6 전부 |
| **M7 호스팅** | §7의 남은 것. 계정과 URL clone은 완료 |
| **M8 macOS 배포** | 코드 서명·공증, 한국어/영어 UI. 패키지, 설치 스크립트, 앱 안 업데이트는 완료 |
| **M9 크로스플랫폼** | Windows 실기 점검(한글 IME, DPI·다중 모니터), 코드 서명·MSI·winget, Linux. Windows x64는 0.0.8부터 배포 |
| **M10 AI 에이전트** | 터미널 연동, 턴 변경 보기, 세션 이어가기는 완료. 보류와 남은 확인은 [docs/AI_INTEGRATION.md](docs/AI_INTEGRATION.md) §6 |

## 9. 성능 목표

10만 커밋 저장소에서 그래프 첫 화면 < 500ms, status 갱신 < 200ms. 재는 방법은 DEVELOPMENT.md §7의 7번에 있습니다.

## 10. 결정이 필요한 항목

- 앱 이름과 번들 ID: 현재 가칭 `gf`(설정 경로 `dev.gf.gf`)

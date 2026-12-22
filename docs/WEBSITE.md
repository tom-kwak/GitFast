# 웹사이트

> 이 문서는 `website/`(소개·문서·다운로드 페이지)의 구조, 결정한 것, 스크린샷 만드는 법, 남은 일을 담습니다. 배포 절차의 요약은 [RELEASING.md](RELEASING.md) "웹사이트" 절에 있습니다.

---

## 1. 현재 상태 (2026-12-06)

- 브랜치 `feature/website`(`develop`에서 분기), 커밋 3개. **push·merge 안 함.**

| 커밋 | 내용 |
|---|---|
| `4298cef` | `website/` 추가: 랜딩·문서·다운로드 페이지, 스크린샷, `demo/make-demo.sh` |
| `4decb73` | README 개편(Git GUI 중심), `docs/assets` 스크린샷 교체. `worktrees-agent.png`·`screenshot.png` 삭제 |
| `3ac1401` | `.github/workflows/pages.yml` 추가. `website/`만 바뀐 변경은 CI·release를 돌리지 않음. RELEASING.md에 웹사이트 절 |

- 커밋하지 않은 것: `.claude/launch.json`(로컬 미리보기 서버, 아래 §5).
- 데모 저장소는 `target/site-demo/`에 남아 있습니다(`target/`은 git 무시).
- 화면 확인: 로컬 서버에서 데스크톱 1440×900, 모바일 375×812로 세 페이지를 보고 가로 넘침이 없는 것을 확인했습니다. 라이트 모드(`prefers-color-scheme: light`)는 화면으로 보지 않았습니다. GitHub에 렌더링된 README와 Pages 배포도 아직 확인하지 않았습니다.

## 2. 포지셔닝 (사용자 결정)

gf는 **최고 성능으로 동작하는 일반 Git GUI**이면서 **워크트리 병렬 개발을 처음부터 끝까지 지원**합니다. 이 두 축이 메시지의 전부입니다.

1. **빠른 Git GUI**: gitoxide로 읽기를 프로세스 안에서 하고(git CLI 대비 3×–590×), 쓰기는 사용자의 `git`으로 합니다. 계정·클라우드·AI가 필요 없습니다.
2. **병렬 워크트리**: 브랜치마다 워크트리·탭·터미널을 따로 두고, 한 패널에서 전부의 상태를 봅니다. 흐름은 네 단계입니다: 만들기(`n`, refs 패널의 `w`) → 나란히 작업(탭, `t` 터미널, `e` 편집기) → 한눈에 보기(상태, 겹침 경고) → 되돌려 합치기(`c` 비교, `u` 갱신, `m` merge 후 정리).
3. AI 에이전트는 **워크트리 안의 선택 기능**입니다. 독립 섹션이나 메뉴 항목으로 내세우지 않고, 워크트리 섹션 안에 "An agent in each, if you like"로 둡니다(`#agents` 앵커는 유지).

랜딩(`index.html`), 문서, README가 이 순서를 따릅니다.

- 랜딩: 히어로("Fast Git. Parallel worktrees.", 오른쪽에 워크트리 패널을 글자로 그린 장식, worktrees 스크린샷) → 성능 비교 → A complete Git client(history 스크린샷) → 기능 목록 → Parallel development(4단계 → 패널 설명 + working-tree 스크린샷 → 에이전트 + agents 스크린샷) → 키보드 → 설치
- 메뉴(세 페이지 공통): Performance · Git · Worktrees · Docs · GitHub · Download
- README: 소개(두 축) + worktrees 스크린샷 → bullet(Fast, Parallel worktrees, …) → Install → Performance → Features(Rewriting history에 history 스크린샷) → Parallel worktrees(4단계, 패널) → An agent in each worktree → Shortcuts …

## 3. 구조

```
website/
├─ index.html      랜딩
├─ docs.html       문서(왼쪽 목차, 스크롤에 따라 현재 절 강조)
├─ download.html   macOS·Windows 카드, 설치 명령 복사, FAQ
├─ site.css        공통 스타일
├─ site.js         설치 명령 복사·OS 감지·스크롤 표시·목차 강조
├─ assets/         아이콘과 스크린샷(PNG, 3024×1898)
└─ demo/make-demo.sh   스크린샷용 데모 저장소 생성(사이트에는 게시하지 않음)
```

- 빌드 도구 없음. HTML·CSS·JS를 직접 씁니다. 언어는 영어(README와 같음).
- **헤더·푸터는 세 파일에 복사되어 있습니다.** 메뉴를 바꾸면 세 파일을 같이 고칩니다.
- **캐시 무효화**: HTML이 `site.css?v=7`, `site.js?v=3`으로 부릅니다. CSS·JS를 고치면 숫자를 올립니다(세 파일 모두).

### 3.1 디자인

- [web-design-engineer 스킬](https://github.com/ConardLi/garden-skills#web-design-engineer)의 절차와 금지 목록(AI 기본 그라데이션, 이모지 아이콘, 가짜 수치·후기, 카드 남발 등)을 따랐습니다. 계열은 Modern Tool(Linear·Raycast)이고, 색은 앱 자체 토큰을 씁니다.
- 색: `crates/gf-app/src/theme/presets/modern.rs`의 Modern Dark/Light 값을 CSS 변수로 옮겼습니다(`--bg #16171b`, `--accent #8b95ff` …). OS 설정이 라이트면 Modern Light 값으로 바뀝니다. 앱의 "색은 토큰으로만" 규칙과 같은 방식입니다.
- 글꼴: Google Fonts의 Geist(본문)·Geist Mono(제목·코드). 앱이 전 화면 고정폭이므로 제목은 고정폭입니다.
- 히어로 오른쪽의 텍스트 커밋 그래프는 장식입니다(앱이 그래프를 문자로 그리는 것을 보여 줌). 브랜치 이름은 데모 저장소와 같습니다.
- 수치는 README와 같은 출처만 씁니다: `crates/gf-git/tests/gix_bench.rs`(git CLI 대비 읽기 시간), `tools/mem-bench`(메모리). 측정 조건을 같이 적습니다.

### 3.2 다운로드 = 설치 명령 복사

파일을 내려받게 하지 않고 설치 스크립트 명령을 복사하게 합니다(사용자 결정).

| 플랫폼 | 명령 |
|---|---|
| macOS, Windows Git Bash | `curl -fsSL https://github.com/tom-kwak/GitFast/releases/latest/download/install.sh \| bash` |
| Windows PowerShell | `irm https://github.com/tom-kwak/GitFast/releases/latest/download/install.ps1 \| iex` |

- 명령 문자열은 `site.js`의 `COMMANDS` 한 곳에만 있습니다. HTML의 `.install-line`은 비어 있고 JS가 채웁니다.
- `data-install` 상자는 탭으로 OS를 고르고, 고른 값은 `localStorage("gf-os")`에 남습니다. 처음에는 User-Agent로 Windows면 PowerShell을 고릅니다.
- `.install-line[data-cmd]`는 탭 없이 한 명령만 보여 줍니다(다운로드 페이지).
- 페이지 어디서든 `c` 키로 화면에 보이는 첫 설치 명령을 복사합니다.
- 다운로드 페이지는 감지한 OS 카드(`data-platform`)를 강조합니다.

## 4. 스크린샷 만드는 법

README(`docs/assets/`)와 사이트(`website/assets/`)가 같은 파일을 씁니다.

| 파일 | 화면 | 쓰는 곳 |
|---|---|---|
| `history.png` | 메인 탭, Refs 패널, 커밋 actions 메뉴 열림 | 랜딩 Git 절, README Rewriting history, docs History |
| `working-tree.png` | 메인 탭 Working tree, `cart.ts` diff, 커밋 요약 입력 | 랜딩 워크트리 절(한 워크트리 탭 안), README Everyday Git, docs |
| `worktrees.png` | Worktrees 패널 6개(READY·EDITING·CONFLICT·UNCOMMITTED·MERGED), 탭 3개, history | 랜딩 히어로, README 맨 위, docs Parallel worktrees |
| `agents.png` | checkout·dark-mode·search 워크트리에 Claude 하나씩. checkout 탭(터미널 전체 높이)에서 권한 승인 대기 `?`, 패널에 dark-mode `✓ 완료`, search `◐ working` | 랜딩 에이전트 절, README, docs AI agents |
| `themes.png` | Settings → Appearance 창(Studio Dark). 앱을 띄우지 않고 `GF_SHOT_DIR=<폴더> cargo test -p gf-app -- --ignored shots_of_each_look`가 만든 `studio-dark-settings-*.rgba`를 PNG로 바꿔 설정 창만 잘라 씁니다 | README, docs |

### 4.1 앱을 띄우지 않고 찍기 (`worktrees.png`·`history.png`·`working-tree.png`)

```bash
bash website/demo/make-demo.sh "$PWD/target/site-demo"
GF_SHOT_DIR=<폴더> GF_SHOT_REPO="$PWD/target/site-demo/shopfront" \
  cargo test -p gf-app -- --ignored shots_for_the_website
ffmpeg -f rawvideo -pix_fmt rgba -s 2560x1640 -i <폴더>/worktrees-2560x1640.rgba -frames:v 1 worktrees.png
```

Studio Dark로 그리며 창 제목 표시줄은 없습니다. `EDITING`은 2분 안에 바뀐 파일이 있어야 보이므로 데모를 만든 직후에 찍습니다. 새 PNG는 `docs/assets/`와 `website/assets/`에 똑같이 넣습니다.

### 4.2 앱 창을 찍기 (`agents.png`)

1. 데모 저장소: `bash website/demo/make-demo.sh <폴더>` → `<폴더>/shopfront`와 `<폴더>/shopfront-worktrees/{checkout,dark-mode,search,pricing,cart-total}`. pricing은 merge 충돌 중, dark-mode·search는 같은 파일을 고친 상태로 만들어집니다.
   - **Claude Code를 띄울 거면 폴더를 신뢰된 위치에 둡니다.** 이번에는 `target/site-demo`에 만들었습니다. 그래도 처음 `claude` 실행 때 폴더 신뢰 질문이 뜨면 **사용자가 직접** 승인해야 합니다(에이전트는 승인하지 않음).
   - `EDITING`은 2분 안에 바뀐 파일이 있어야 보입니다. 찍기 직전에 해당 워크트리 파일을 `touch`합니다.
2. 앱: 릴리스 빌드(`cargo build --release -p gf-app`)를 `/Applications/gf.app`을 복사한 번들에 넣고 번들 ID를 바꿔(`io.github.tom-kwak.gf.shots`) 실제 gf와 섞이지 않게 합니다. `open -n --env GF_HOME=<임시 폴더> <번들>`로 띄웁니다.
   - `<GF_HOME>/config/settings.toml`: `[appearance] theme = "studio-dark"`, `[repos] open = [저장소, 워크트리…]`, `active = N`으로 탭을 미리 엽니다.
3. 창 크기: 제목 표시줄을 더블클릭해 화면을 채웁니다(macOS zoom). **macOS 전체 화면(초록 버튼)은 쓰지 않습니다**: 창이 다른 Space로 가서 `screencapture -l`이 실패하고 백그라운드 조작도 막힙니다.
4. 캡처: `screencapture -x -o -l <CGWindowID> out.png`(그림자·커서 없음, 3024×1898). 창 ID는 computer-use의 `app_list_windows` 등으로 얻습니다.
5. 에이전트 화면: 워크트리 탭에서 `t` → 셸에서 `claude` → 영어로 작은 작업을 줍니다(예: "Add a dark mode toggle button to the header…"). 작업 중 몇 초 간격으로 여러 장 찍어 카드가 `◐ working`인 것을 고릅니다. `agents.png`는 워크트리 셋에서 Claude를 하나씩 띄우고, 하나는 Claude 안에서 shift+tab으로 manual 모드로 바꿔 권한을 묻게 해서(`?`) 찍었습니다. 권한 요청은 승인하지 않고 둡니다. 사용자의 Claude Code에는 gf hook이 이미 설치되어 있어 카드 상태가 실제로 나옵니다.

### 4.3 찍지 않은 것과 이유

- **Settings → Agents**: 사용자의 로컬 Codex·Gemini 설정 경고가 그대로 보여서 공개 화면에서 뺐습니다.
- **충돌 해결기**: 데모의 `pricing.ts`가 5줄이라 화면 대부분이 비었습니다. 찍으려면 `make-demo.sh`에서 충돌 파일을 길게(양쪽에 여러 블록) 만들어야 합니다.

## 5. 미리보기와 배포

- 로컬: `python3 -m http.server 8765 --directory website` 후 `http://localhost:8765`. `file://`로 열면 JS·이미지가 안 될 수 있습니다. Claude 데스크톱 앱에서는 `.claude/launch.json`의 `website` 구성(커밋 안 함)으로 띄웠습니다.
- 배포: `.github/workflows/pages.yml`. `main`에 `website/**` 변경이 push되면(또는 Actions → Website → Run workflow) `website/`에서 `demo/`를 뺀 것을 GitHub Pages에 게시합니다. 주소 `https://tom-kwak.github.io/GitFast/`. 링크가 모두 상대 경로라 하위 경로에서 동작합니다.
- **한 번 필요한 설정**: 저장소 Settings → Pages → Source = **GitHub Actions**. 안 하면 배포 단계가 실패합니다.
- `ci.yml`·`release.yml`은 `website/**`만 바뀐 push를 무시합니다.

## 6. 남은 일

우선순위 순입니다.

0. **`agents.png`를 Studio Dark로 다시 찍기**(§4.2): 아직 Mono Dark 화면입니다. 실제 Claude Code 세션과 화면 녹화 권한이 필요합니다.

1. **Pages 켜기**(사용자, 저장소 설정) → `feature/website`를 `develop`에 merge → `main` merge 때 첫 배포. 배포 뒤 실제 주소에서 세 페이지와 복사 버튼을 확인합니다.
2. **README에 사이트 링크** 추가(배포 확인 뒤). 소개 아래나 배지 줄.
3. **이미지 최적화**: PNG 3024px, 장당 400~750KB(사이트 합계 약 3.7MB). 1600~2000px로 줄이거나 WebP/AVIF를 `<picture>`로 함께 제공합니다. README는 GitHub가 축소해 보여 주므로 그대로 둬도 됩니다.
4. **공유 메타데이터**: `og:title`, `og:description`, `og:image`(1200×630 이미지 새로 만들기), `twitter:card`, canonical URL. 지금은 `<title>`과 `description`만 있습니다.
5. **라이트 모드 확인**: CSS는 Modern Light 값으로 바뀌지만 스크린샷은 다크뿐입니다. 라이트에서 어색하면 스크린샷 주변 그림자·배경을 조정합니다.
6. **충돌 해결기 스크린샷**(§4.3)을 찍어 docs Conflicts 절과 README Rewriting history에 넣기.
7. 헤더·푸터 중복(§3): 페이지가 늘면 작은 빌드 스크립트나 JS include로 합칠지 결정합니다. 지금 세 장이면 복사가 더 단순합니다.
8. 기능이 바뀌는 릴리스마다 `docs.html`의 내용도 README와 함께 고칩니다(AGENTS.md "문서 갱신"에 사이트 추가 검토).

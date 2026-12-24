# 웹사이트

`website/`는 소개·문서·다운로드 페이지입니다. 빌드 도구 없이 HTML·CSS·JS를 직접 쓰고 언어는 영어입니다. `https://tom-kwak.github.io/GitFast/`에 배포됩니다.
절 번호 §4는 코드 주석이 참조하므로 바꾸지 않습니다.

## 1. 고칠 때 지킬 것

- **헤더·푸터는 세 파일(`index.html`, `docs.html`, `download.html`)에 복사되어 있습니다.** 메뉴를 바꾸면 모두 고칩니다.
- **캐시 무효화**: CSS·JS를 고치면 세 파일의 `site.css?v=N`, `site.js?v=N` 숫자를 올립니다.
- 설치 명령 문자열은 `site.js`의 `COMMANDS` 한 곳에만 둡니다. HTML의 `.install-line`은 JS가 채웁니다.
- 링크는 상대 경로로 씁니다(GitHub Pages의 하위 경로에서 동작).
- 기능이 바뀌는 릴리스에서는 README와 함께 `docs.html`도 고칩니다.
- 수치는 README와 같은 출처(`gix_bench`, `tools/mem-bench`)만 쓰고 측정 조건을 적습니다.

## 2. 포지셔닝 (사용자 결정)

랜딩, 문서, README가 이 순서를 따릅니다.

1. **빠른 Git GUI**: 읽기는 gitoxide로 프로세스 안에서, 쓰기는 사용자의 `git`으로 합니다. 계정·클라우드·AI가 필요 없습니다.
2. **병렬 워크트리**: 브랜치마다 워크트리·탭·터미널을 따로 두고 한 패널에서 봅니다. 흐름은 만들기 → 나란히 작업 → 한눈에 보기 → 되돌려 합치기입니다.
3. AI 에이전트는 **워크트리 안의 선택 기능**입니다. 독립 섹션이나 메뉴로 내세우지 않습니다(`#agents` 앵커는 유지).

다운로드는 파일이 아니라 설치 스크립트 명령을 복사하게 합니다.

## 3. 디자인

- 색은 `crates/gf-app/src/theme/presets/modern.rs`의 Mono Dark/Light 값을 `site.css`의 CSS 변수로 옮긴 것입니다. OS 밝기를 따릅니다.
- 글꼴은 Geist(본문)와 Geist Mono(제목·코드)입니다.
- AI 기본 그라데이션, 이모지 아이콘, 가짜 수치·후기, 카드 남발을 피합니다.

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
   - **Claude Code를 띄울 거면 폴더를 신뢰된 위치에 둡니다.** `target/site-demo`를 씁니다. 처음 `claude` 실행 때 폴더 신뢰 질문이 뜨면 **사용자가 직접** 승인해야 합니다(에이전트는 승인하지 않음).
   - `EDITING`은 2분 안에 바뀐 파일이 있어야 보입니다. 찍기 직전에 해당 워크트리 파일을 `touch`합니다.
2. 앱: 릴리스 빌드(`cargo build --release -p gf-app`)를 `/Applications/gf.app`을 복사한 번들에 넣고 번들 ID를 바꿔(`io.github.tom-kwak.gf.shots`) 실제 gf와 섞이지 않게 합니다. `open -n --env GF_HOME=<임시 폴더> <번들>`로 띄웁니다.
   - `<GF_HOME>/config/settings.toml`: `[appearance] theme = "studio-dark"`, `[repos] open = [저장소, 워크트리…]`, `active = N`으로 탭을 미리 엽니다.
3. 창 크기: 제목 표시줄을 더블클릭해 화면을 채웁니다(macOS zoom). **macOS 전체 화면(초록 버튼)은 쓰지 않습니다**: 창이 다른 Space로 가서 `screencapture -l`이 실패하고 백그라운드 조작도 막힙니다.
4. 캡처: `screencapture -x -o -l <CGWindowID> out.png`(그림자·커서 없음, 3024×1898).
5. 에이전트 화면: 워크트리 탭에서 `t` → 셸에서 `claude` → 영어로 작은 작업을 줍니다(예: "Add a dark mode toggle button to the header…"). 작업 중 몇 초 간격으로 여러 장 찍어 카드가 `◐ working`인 것을 고릅니다. `agents.png`는 워크트리 셋에서 Claude를 하나씩 띄우고, 하나는 Claude 안에서 shift+tab으로 manual 모드로 바꿔 권한을 묻게 해서(`?`) 찍었습니다. 권한 요청은 승인하지 않고 둡니다. 카드 상태가 나오려면 Settings → AGENTS에서 Claude를 연결해 둬야 합니다.

### 4.3 찍지 않은 것

- **Settings → Agents**: 로컬 설정 경고가 그대로 보여 공개 화면에서 뺐습니다.
- **충돌 해결기**: 데모의 `pricing.ts`가 5줄이라 화면이 비어 보입니다. 찍으려면 `make-demo.sh`의 충돌 파일을 길게 만듭니다.

## 5. 미리보기와 배포

- 로컬: `python3 -m http.server 8765 --directory website`. `file://`로 열면 JS·이미지가 안 될 수 있습니다.
- 배포: `main`에 `website/**` 변경이 들어오면 `.github/workflows/pages.yml`이 `demo/`를 빼고 게시합니다. 그래서 사이트는 릴리스 merge와 함께 바뀝니다. 다시 게시하려면 Actions → Website → Run workflow를 누릅니다.

## 6. 남은 일

1. `agents.png`를 Studio Dark로 다시 찍기(§4.2). 아직 Mono Dark입니다. 실제 Claude Code 세션과 화면 녹화 권한이 필요합니다.
2. 이미지 최적화(1600~2000px 또는 WebP/AVIF).
3. 공유 메타데이터: `og:*`, `twitter:card`, canonical URL.
4. 라이트 모드 화면 확인.
5. 충돌 해결기 스크린샷(§4.3).

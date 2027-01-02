# 웹사이트

`website/`는 소개·문서·다운로드 페이지입니다. 빌드 도구 없이 HTML·CSS·JS를 직접 쓰고 언어는 영어입니다. `https://tom-kwak.github.io/GitFast/`에 배포됩니다.
절 번호 §4는 코드 주석이 참조하므로 바꾸지 않습니다.

## 1. 고칠 때 지킬 것

- **헤더·푸터는 세 파일(`index.html`, `docs.html`, `download.html`)에 복사되어 있습니다.** 메뉴를 바꾸면 모두 고칩니다.
- **캐시 무효화**: CSS·JS를 고치면 세 파일의 `site.css?v=N`, `site.js?v=N` 숫자를 올립니다.
- 설치 명령 문자열은 `site.js`의 `COMMANDS` 한 곳에만 둡니다. HTML의 `.install-line`은 JS가 채웁니다.
- 링크는 상대 경로로 씁니다(GitHub Pages의 하위 경로에서 동작).
- README는 랜딩과 같은 순서와 문구를 씁니다(사용자 결정 2026-12-25). 세부 목록은 `<details>`로 접습니다. 한쪽을 바꾸면 다른 쪽도 맞춥니다. 단, README에는 단축키를 적지 않습니다(사용자 결정 2026-12-26). 단축키는 `docs.html`에 둡니다.
- 기능이 바뀌는 릴리스에서는 README와 함께 `docs.html`도 고칩니다.
- 수치는 README와 같은 출처(`gix_bench`, `tools/mem-bench`)만 쓰고 측정 조건을 적습니다.

## 2. 포지셔닝 (사용자 결정)

gf는 **완전한 Git 클라이언트이면서, 병렬 워크트리 개발에 특화된 Git 기반 에이전틱 개발 앱**입니다(사용자 결정 2026-12-26). 히어로의 메시지는 "Agentic development in parallel worktrees"이고, 바로 아래 문장에서 "a complete Git client"임을 밝힙니다. 첫 스크린샷은 `agents`이고 `#agents` 섹션에 있습니다. 그 아래는 이 순서입니다.

1. **오케스트레이션**(`#orchestration`): 에이전트 하나가 일을 나눠 다른 에이전트를 띄우고 결과를 받습니다. 히어로 바로 다음에 두고 히어로 문장에서도 말합니다(사용자 결정 2026-12-28). 묻지 않고 띄운다는 것과 권한이 사용자의 CLI 설정을 따른다는 것을 함께 적습니다.
2. **워크트리별 멀티 에이전트**(`#agents`): 워크트리마다 에이전트를 하나씩 두고 모든 상태를 한곳에서 보고 골라 갑니다.
3. **병렬 워크트리**(`#worktrees`): 브랜치마다 워크트리·탭·터미널을 따로 두고 한 패널에서 봅니다. 흐름은 만들기 → 나란히 작업 → 한눈에 보기 → 되돌려 합치기입니다.
4. **완전한 Git 클라이언트**(`#git`): 일상적인 Git 작업을 모두 합니다. 계정·클라우드·AI가 필요 없음을 밝힙니다.
5. **속도**(`#speed`): 읽기는 gitoxide로 프로세스 안에서, 쓰기는 사용자의 `git`으로 합니다. 앞세우지 않고 뒷받침하는 근거로 둡니다.

다운로드는 파일이 아니라 설치 스크립트 명령을 복사하게 합니다.

## 3. 디자인

- 색은 앱 기본 테마 Default의 Dark/Light(`crates/gf-app/src/theme/presets/studio.rs`)에 맞춘 `site.css`의 CSS 변수입니다. OS 밝기를 따릅니다.
- 현대적인 인상을 우선합니다(사용자 결정 2026-12-25). 제목과 수치는 Geist, 코드와 키는 Geist Mono입니다. 도트 서체와 터미널 풍 장식은 쓰지 않습니다.
- 히어로의 그림은 그래프의 브랜치마다 붙은 에이전트 카드입니다. 카드의 줄(브랜치와 배지, base, 세로선 옆의 에이전트 두 줄: 상태·작업 이름·나이와 로고·지금 하는 일), 상태 표시(스피너 `?` `✓`)와 색은 앱의 카드와, 선과 점은 History의 그래프와 같아야 합니다. `prefers-reduced-motion`이면 움직이지 않습니다.
- 오케스트레이션의 그림도 같은 카드입니다. 띄운 에이전트의 브랜치는 리더의 브랜치에서 갈라지고, 카드의 base도 리더의 브랜치입니다(앱의 기본 동작).
- 내용은 처음부터 보이게 둡니다. 스크롤해야 나타나는 효과를 넣지 않습니다. JS가 없으면 화면 탭의 스크린샷이 모두 펼쳐집니다.
- AI 기본 그라데이션, 이모지 아이콘, 가짜 수치·후기, 카드 남발을 피합니다.

## 4. 스크린샷 만드는 법

README는 `docs/assets/`의 PNG(`<이름>.png`, `<이름>-light.png`)를 GitHub 테마에 맞춰, 사이트는 `website/assets/`의 AVIF(`<이름>.avif`, `<이름>-light.avif`)를 OS 밝기에 맞춰 씁니다. 사이트의 같은 이름 PNG는 AVIF를 못 읽는 브라우저용입니다.

| 파일 | 화면 |
|---|---|
| `worktrees` | Worktrees 패널 6개, 탭 3개, history |
| `history` | Refs 패널, 커밋 actions 메뉴 열림 |
| `working-tree` | `cart.ts` diff, 커밋 요약 입력 |
| `files` | Files 탭, `pricing.ts` 편집 |
| `conflict` | 충돌 해결기, `pricing.ts`의 충돌 둘 |
| `agents` | checkout 터미널에서 Claude Code가 `npm test` 권한을 묻고(`?`), 상태줄의 에이전트 목록을 열어 고르는 중. dark-mode `✓`, search 스피너 |
| `agent-recap` | `agents`의 이어지는 화면: dark-mode 카드의 작업 줄에 마우스를 올려 요약(작업·답변·단계와 바뀐 파일 수)을 보임. `agents`와 함께 찍힘 |
| `themes.png` | Settings → Appearance(Default Dark). `GF_SHOT_DIR=<폴더> cargo test -p gf-app -- --ignored shots_of_each_look`의 `studio-dark-settings-*`에서 설정 창만 자름(`crop=2060:1352:250:144`) |
| `og.png`, `docs/assets/hero*.png` | 공유 미리보기 1200×630과 README 배너(2배율, 다크/라이트). 히어로의 제목과 카드를 헤드리스 Chrome으로 찍음 |
| `docs/assets/orchestration*.png` | README의 오케스트레이션 그림(2배율, 다크/라이트). 사이트의 `.team`만 헤드리스 Chrome으로 찍음. 그림을 고치면 다시 찍습니다 |

앱을 띄우지 않고 한 번에 찍습니다.

```bash
bash website/demo/make-demo.sh "$PWD/target/site-demo"
GF_SHOT_DIR=<폴더> GF_SHOT_REPO="$PWD/target/site-demo/shopfront" \
  cargo test -p gf-app -- --ignored shots_for_the_website
ffmpeg -f rawvideo -pix_fmt rgba -s 2560x1640 -i <폴더>/worktrees-2560x1640.rgba -frames:v 1 worktrees.png
ffmpeg -i worktrees.png -c:v libsvtav1 -crf 26 -preset 5 -pix_fmt yuv420p10le -frames:v 1 worktrees.avif
```

- `EDITING`은 2분 안에 바뀐 파일이 있어야 보이므로 데모를 만든 직후에 찍습니다.
- `agents`는 `GF_SHOT_AGENT`를 줄 때만 찍습니다. 그 명령을 checkout 셸에 입력하고 화면에 `Do you want to proceed?`가 나올 때까지 기다립니다(`{theme}`은 `dark`/`light`로 바뀝니다). **터미널 내용은 지어내지 않고 실제 세션을 씁니다.** 카드 상태만 테스트가 hook 이벤트로 넣습니다.
  - 데모는 이미 신뢰한 폴더 안(`target/site-demo`)에 둡니다. 신뢰 질문이 뜨면 사용자가 직접 승인합니다. 신뢰는 데모 저장소의 경로마다 따로라, 다른 워크트리의 `target/`에 만들면 다시 묻고 촬영이 60초 뒤 실패합니다.
  - `claude --permission-mode default --setting-sources project --strict-mcp-config --settings '{"theme":"{theme}"}' "…, then run npm test."`처럼 개인 설정 없이 띄웁니다. 프롬프트에는 두 파일만 Read로 읽고, 영어로 답하고, `npm test`를 그대로 실행하라고 적습니다. 아니면 다른 명령의 승인을 먼저 묻거나 사용자의 언어로 답해 카드와 어긋납니다. 배너의 요금제와 경로가 공개되지 않게, 프롬프트를 열다섯 줄쯤으로 써서 배너를 화면 밖으로 밀어냅니다. 찍은 뒤 꼭 확인합니다.
- Settings → Connections는 로컬 설정 경고가 그대로 보이므로 공개 화면에 쓰지 않습니다.

## 5. 미리보기와 배포

- 로컬: `python3 -m http.server 8765 --directory website`. `file://`로 열면 JS·이미지가 안 될 수 있습니다.
- 배포: `main`에 `website/**` 변경이 들어오면 `.github/workflows/pages.yml`이 `demo/`를 빼고 게시합니다. 그래서 사이트는 릴리스 merge와 함께 바뀝니다. 다시 게시하려면 Actions → Website → Run workflow를 누릅니다.

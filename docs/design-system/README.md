# gf 디자인 시스템 (초안)

앱에 적용한 것과 남은 것은 [CHANGES.md](CHANGES.md), 점검 결과는 [REVIEW.md](REVIEW.md)에 있습니다.

- 카탈로그: [index.html](index.html)을 브라우저로 엽니다. 빌드가 필요 없습니다.
- 색 값: `tokens.js`는 테마 소스에서 만듭니다. 팔레트를 바꾸면 `python3 docs/design-system/tokens.py`를 다시 실행합니다.

## 1. 원칙

1. **기능이 먼저입니다.** §2의 동작을 하나라도 잃는 모양 변경은 하지 않습니다.
2. **컴포넌트는 의미 토큰만** 참조합니다. 원시 색과 숫자는 토큰 정의에만 있습니다.
3. **네 축은 독립**입니다: 색 테마, 모양(rounded/square), 밀도(comfortable/compact), 글자 크기. 컴포넌트에 테마 이름으로 분기하는 코드를 두지 않습니다.
4. **같은 역할은 같은 컴포넌트**입니다. 화면마다 여백이나 색을 새로 고르지 않습니다.

## 2. 지켜야 할 동작

- 모든 동작을 마우스와 키보드 양쪽으로 할 수 있고, 단축키가 화면에 보입니다.
- 데이터를 지우는 확인창은 클릭만 받습니다(Enter 불가). 그 밖의 변경 확인창은 Enter를 받습니다. Esc는 항상 취소입니다.
- 코드, diff, 해시, 명령 출력, 터미널은 항상 고정폭입니다.
- 긴 목록은 가상화합니다. 따라서 한 목록의 행 높이는 하나입니다.
- 새로고침과 화면 전환 뒤에도 선택, 스크롤, 접힘이 남습니다.
- 창이 좁아도 바의 높이와 오른쪽 끝 버튼 위치가 그대로입니다.
- git 상태는 색만으로 전하지 않습니다(M/A/D 글자, +/−, 라벨을 함께 씁니다).
- 사용자가 고른 테마와 글자 크기(9–32)가 유지됩니다.

## 3. 토큰

### 색(의미)

| 토큰 | 쓰는 곳 | 지금의 팔레트 값 |
|---|---|---|
| `canvas` / `surface` / `overlay` | 본문 / 바·사이드바·카드 / 떠 있는 상자 | `bg` / `surface` / `bg`에 `fg` 4% |
| `text` / `text-muted` / `text-disabled` | 글자 | `fg` / `dim` / `dim`을 흐리게 |
| `border` / `control-border` | 구분선 / 입력칸·체크박스 윤곽(3:1 이상) | `border` / `border`를 `dim` 쪽으로 섞음 |
| `fill`, `hover`, `pressed`, `selected` | 컨트롤과 행의 상태 | `fg` 7%, 6%, 12% / `selection` |
| `accent`, `on-accent`, `focus` | 주 동작, 포커스 | `accent`, `bg`, `accent` |
| `success` `warning` `danger` `info` (+`-soft`) | 상태. `-soft`는 배경 | green, yellow, red, blue |
| `ref-head` `ref-branch` `ref-remote` `ref-tag` | git ref | magenta, cyan, blue, yellow |
| `diff-add` `diff-del` (+`-strong`) | diff 줄 / 줄 안 변경분 | green, red를 `bg`에 섞음 |

대비: 글자는 놓이는 모든 배경(본문, 바, 선택 행, diff 줄, 배지) 위 4.5 이상, 컨트롤 윤곽과 포커스 링은 3 이상. 앱은 `theme` 테스트가 여섯 테마를 검사합니다.

### 간격

`space-1..8` = 2, 4, 6, 8, 12, 16, 24, 32 (`theme::space`의 `XXS`…`XXXL`, 6은 `S`). 전체 화면 여백 48(`PAGE`)과 선 두께 0·1을 빼고 이 밖의 값은 쓰지 않으며, 테스트가 숫자 간격을 막습니다.

### 글자

| 토큰 | 크기(기본 13) | 쓰는 곳 |
|---|---|---|
| `sm` | −1 (12) | 보조 설명, 단축키, 배지 |
| `md` | 기본 (13) | 본문, 컨트롤 |
| `lg` | +2 (15) | 다이얼로그·섹션 제목 |
| `xl` | +7 (20) | 페이지 제목 |

굵기는 400과 600 두 가지입니다.

### 모양과 높이

| 토큰 | rounded | square |
|---|---|---|
| `radius-sm` / `md` / `lg` | 6 / 8 / 12 | 0 |

| 토큰 | comfortable | compact |
|---|---|---|
| `control-h` (버튼, 입력, 탭) | 글자+15 (28) | 글자+13 (26) |
| `control-h-sm` (줄 안 버튼, 아이콘) | 글자+11 (24) | 글자+11 (24) |
| `row-h` (목록) | 글자+13 (26) | 글자+11 (24) |

## 4. 컴포넌트

| 컴포넌트 | 언제 | 변형·상태 | 키보드 |
|---|---|---|---|
| Button | 동작 | primary(화면에 하나), secondary, ghost(바·헤더·줄 안), danger; default/hover/pressed/disabled/busy | Enter, Space |
| Icon button | 행·헤더의 짧은 동작 | 툴팁과 접근성 라벨 필수. 못 쓸 때도 자리 유지 | Enter, Space |
| Text field / Textarea | 입력 | 포커스, 오류(아래에 이유), disabled | Esc, Enter, ⌘⏎ |
| Select | 목록에서 하나 | 닫힘/열림 | ↑↓ Enter Esc |
| Tabs | 내용 전환 | 개수 배지 | ←→ |
| Segmented | 2–4개 중 하나, 즉시 적용 | | ←→ |
| Radio | 설명이 붙는 선택지 | | ↑↓ |
| Checkbox | 여러 개, staging | checked/mixed/off | Space |
| Switch | 설정 on/off | 상태 글자를 함께 | Space |
| List / Tree row | 항목 | hover, selected; 행 동작은 hover·선택 때 | ↑↓, Space, ⇧F10 |
| Badge | 짧은 상태·ref | neutral/info/success/warning/danger/ref | — |
| Banner | 화면 상단의 진행 중 상태 | 색 = 심각도, 동작 버튼 포함 | Tab |
| Toast / 상태줄 | 끝난 일 | 실패는 banner로(사라지면 안 됨) | — |
| Progress / Spinner | 진행 중 | 취소할 수 있으면 버튼 | — |
| Tooltip | 보조 설명 | 350ms 지연. 오류·비활성 이유는 툴팁에만 두지 않음 | 포커스 시 표시 |
| Menu | 항목의 동작들 | 주의·삭제는 아래에 모음 | ↑↓ Enter Esc |
| Dialog | 확인·입력 | confirm, danger | §2 |
| Panel / Bar / Split | 배치 | 포커스 링 | 분할선 ←→ |
| Empty state | 빈 목록 | 한 줄 안내 + 가능하면 버튼 | — |
| Diff, 충돌 해결, 워크트리 카드, 설정 행, 명령 로그 | 위 컴포넌트의 조합 | 카탈로그 "git 패턴" | |

## 5. 확인 필요

임의로 정한 것입니다.

- 컨트롤 높이와 밀도 두 단계.
- square 모양에서 `[ OK ]` 괄호 라벨과 대문자 제목을 버리는 것. 지금 Classic 테마의 개성이라, 남기려면 Button의 장식 옵션으로 넣어야 합니다.
- 파일 상태 M은 노랑(`warning`), 편집기 여백의 변경 표시는 파랑(`info`)인 지금 관례를 유지하는 것.

# 디자인 시스템 적용을 위한 변경 목록

2027-01-02 기준(`22c5759`). 수치는 `crates/gf-app/src`를 텍스트 검색한 값이라 몇 건의 오차가 있을 수 있습니다. "화면"은 headless 스크린샷(`shots_*` 테스트)에서 본 것입니다.

## A. 적용 전에 흩어져 있던 곳

| # | 항목 | 지금 | 바꿀 것 | 근거 |
|---|---|---|---|---|
| A1 | 간격 | `.spacing(숫자)` 275건, 값 0·1·2·3·4·5·6·8·10·12·14 | `space-1..7` 상수 | 전역. `settings_view`(39), `change_requests/view.rs`(37)가 가장 많음 |
| A2 | 여백 | `t.pad(y, x)` 83건에 28조합, 그 밖에 `[4, 6]` 같은 직접 값 | 컴포넌트가 여백을 갖고 피처 코드는 고르지 않음 | 전역 |
| A3 | 입력칸 | 여백이 (1,4) (2,4) (3,3) (3,5) (4,4) (4,6) (5,8). 사이드바 필터만 `small` 글자. 화면에서 높이가 다름 | `widgets::field` 하나, `control-h` | `sidebar`, `files`, `terminal/find`, `tab_list`, `change_requests`, `settings_view`, `dialog` 등 |
| A4 | 높이 | `t.row()` 배율 1.35–2.0, 그 밖에 `font_size * 1.3/1.5/1.6/1.8/1.9` | `control-h`, `control-h-sm`, `row-h` | `diff_view`, `code_view`, `conflict_view`, `dialog`, `new_session`, `tabs` |
| A5 | 제목 크기 | `+1`, `×1.15`, `×1.25`, `×1.3`, `×1.4`, `×1.8` | `lg`, `xl` (welcome 로고 제목은 예외) | `settings_view/parts.rs`, `change_requests/view.rs`, `widgets::window_title` |
| A6 | 버튼 강조 | 화면: 패널 헤더의 "Details & amend"는 채움, "All branches"·"Find in history"는 투명. diff의 Stage/Discard와 "Manage roles…"는 채움 | 바·헤더·줄 안은 ghost, 다이얼로그의 보조 동작은 secondary | `commit_box`, `history`, `diff_view`, `new_session` |
| A7 | 켜고 끄기 | 화면: 체크 아이콘이 든 버튼("All branches", "Open it in a tab"), 설정은 switch, staging은 checkbox | 설정 = Switch, 폼·필터 = Checkbox | `history`, `dialog` |
| A8 | 여럿 중 하나 | 스타일 함수 5개: `tab`, `tab_part`, `code_tab`, `mode_toggle`, 설정 `segments` | Tabs, Segmented 2개 | `theme/style.rs` |
| A9 | 개수 표시 | 화면: "Changes (3)", "Branches (2)"는 괄호, "Working tree ③"은 배지 | 배지로 통일(**확인 필요**) | `sidebar`, `changes`, `history` |
| A10 | 포커스 표시 | 화면: 패널은 회색 링, 입력칸은 accent 테두리 | `focus` 하나 | `style::focus_ring` |
| A11 | 컨테이너 스타일 | 위젯 밖에서 `container(` 251건, `.style(` 153건, 직접 만든 `button(` 24개 파일 | Panel, Card, Banner, Row 위젯으로 감쌈 | 전역 |
| A12 | 패널 제목 중복 | 화면: "Refs" 탭 바로 아래에 "Refs" 제목 | 제목 줄 제거 검토(**확인 필요**, 접기 버튼 자리가 필요) | `sidebar` |

이미 잘 되어 있는 것: 색(테마 밖 색 상수는 `select_area.rs` 2건), 본문 글자 크기, 모서리(`Look`에서 결정), 빈 상태(`empty_hint` 45곳).

따로 볼 것: `widgets/mod.rs`의 `file_entry` 설명 주석이 `change_color` 위에 붙어 있습니다.

## B. 적용 상태

| 항목 | 상태 |
|---|---|
| 대비: 팔레트 15색 조정, 입력칸 윤곽·포커스 링 3:1 | 적용. `theme` 테스트가 검사 |
| A1 간격 척도 (`theme::space`), 숫자 간격 금지 테스트 | 적용. 3·5 → 4, 10 → 8, 14 → 12 |
| A2 `t.pad(y, x)` 조합 | 남음. 입력칸만 `field_pad`/`inline_field_pad`로 통일 |
| A3 입력칸 여백 | 적용 |
| A5 제목 크기 | 적용(`title_size`, `heading_size`, `display_size`). markdown 제목 단계는 그대로 |
| 이름: `code_tab` → `segment_button`, `widgets::segment` → `status_item` | 적용 |
| A6 버튼 강조(primary·secondary·ghost·danger) | 적용 |
| A7 켜고 끄기, A8 탭·segmented | 적용. 저장소 탭과 파일 탭(닫는 문서 탭)은 채운 모양 그대로 |
| A4 행 높이 | 적용(`control_height`, `row_height`). 여러 줄 행·코드 줄은 `t.row()` 그대로 |
| A9 개수 표시 | 적용(`count_badge`). 트리의 폴더 행 `(n)`은 그대로 |
| A11 컨테이너 | `boxed`·`card`·`banner` 적용. Row와 직접 만든 `button(`은 남음 |
| A10, A12 | 남음. 화면 구성이 바뀜 |
| `widgets::mono` → `body` | 남음. 다른 워크트리와 충돌이 크므로 한가할 때 따로 |
| 아이콘 버튼 24px | 적용 |
| 테마 이름 Default·Indigo·Warm, 색과 모서리(둥근/각진) 분리 | 적용. 설정 키는 그대로. `[ OK ]` 괄호와 대문자 제목은 없어짐 |
| 밀도(comfortable/compact) | 적용. Settings → Appearance |
| 안 쓰는 `Look::MODERN`·`TERMINAL`과 플래그 제거 | 적용 |

## C. 문서

`docs/DEVELOPMENT.md` §4 표에 간격·입력칸·제목 토큰과 대비 규칙을 적었습니다.

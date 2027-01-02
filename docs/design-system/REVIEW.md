# 검토 결과 (design-system-ops)

2027-01-02, `22c5759` 기준. `token-compliance`, `token-audit`, `theme-audit`, `component-audit`, `component-api-validator`, `naming-audit`, `accessibility-per-component`의 점검 항목을 앱 코드와 초안 카탈로그에 적용했습니다. 사용 횟수는 정규식으로 센 값입니다.

## 가장 큰 문제

1. **컨트롤 대비 (🔴).** 입력칸 테두리가 여섯 테마 모두 1.27–1.90:1입니다(기준 3:1). 패널 포커스 링은 Studio Dark 2.33, Studio Light 1.80, Mono 2.30–2.88입니다.
2. **보조 글자 대비 (🔴).** 선택된 행과 diff 배경 위의 `dim`, 추가/삭제 수, ref 배지 일부가 4.04–4.45:1입니다(기준 4.5). 라이트 테마에 몰려 있습니다.
3. **켜고 끄기·선택 위젯이 설정 안에 갇혀 있음 (🟠).** `switch`, `segments`, `card`가 `settings_view/parts.rs`의 `pub(super)`라서 다른 화면은 각자 만듭니다. 라디오는 위젯 없이 글자 `(•)`로 그립니다(`dialog/mod.rs`).
4. **`widgets::mono`가 고정폭이 아님 (🟠).** Studio에서는 Inter로 그립니다. 고정폭은 `widgets::code`입니다.

## token-compliance

| 항목 | 건수 | 심각도 | 위치 |
|---|---|---|---|
| 색 상수 | 0 (대조: 같은 검색이 `theme/presets`에서 발견) | — | 남은 것은 `theme/`의 그림자·modal shade와 `select_area.rs`의 테스트 |
| 간격 숫자 | `.spacing` 275, `.padding` 직접 값 61 | 🟡 | `change_requests/view.rs` 42, `settings_view/mod.rs` 40, `widgets/mod.rs` 18 |
| 글자 크기 배수 | 제목 `×1.15/1.25/1.3/1.4/1.8` | 🟠 (토큰 없음) | `change_requests/view.rs`, `settings_view/parts.rs`, `welcome` |
| 토큰 계층 건너뜀 | 0 | — | 기능 코드는 `Tokens` 역할을 씁니다 |

## theme-audit

- 누락: 없음. `Tokens` 구조체라 컴파일러가 강제합니다.
- 일관성: 위 "가장 큰 문제" 1, 2.
- `Tokens::control`은 "색이 accent와 같으면 회색"으로 판단합니다. 같은 값의 다른 의미 색이 생기면 함께 회색이 됩니다(⚪).

## component-audit

| 묶음 | 함수 | 판단 |
|---|---|---|
| Panel | `panel_with_action`, `panel_with_header`, `panel_fit_with_action`, `side_panel`, `accent_panel`, `accent_panel_with_action` | 6개. 머리글 조립이 반복됩니다 |
| Button | `text_button`(96), `toolbar_button`(14), `primary_button`(13), `danger_button`(10), `named_button`(6), `text_button_with_color`(4), `inline_button`(2+2), `icon_button`(40+19) | 역할이 다릅니다. 유지 |
| Tooltip | `tip`(96), `tip_top`(14), `tip_right`(2), `tip_at_cursor`(2), `details_*`(3) | 위치만 다름. 유지 |
| 없음 | 입력칸(`text_input`을 16곳에서 직접 꾸밈), switch/segments/card의 공용 버전, radio | 추가 |

## component-api-validator

- `on_press`: `text_button`류는 `Option<M>`, `icon_button`·`list_row`·`inline_button`은 `M`이고 `_maybe`가 따로 있습니다 (🟡).
- 설명 문구 타입이 `String`(`tip`), `impl Into<String>`(`icon_button`), `&str`(`collapsed_bar`)로 다릅니다 (🟡).
- `accent_panel_with_action`만 `Element`를 받고 다른 패널은 `impl Into<Element>`입니다 (⚪).

## naming-audit

| 이름 | 문제 | 제안 | 심각도 |
|---|---|---|---|
| `widgets::mono` (85곳 이상) | 고정폭이 아님 | `body` | 🔴 |
| `style::code_tab` | 설정의 segmented도 씀 | `segment_button` | 🟠 |
| `widgets::segment` | `segments`(선택 컨트롤)와 혼동 | `status_item` | 🟡 |
| `badge`/`status_tag`/`name_tag`/`change_count` | 배지 이름 4가지 | `badge_*` | ⚪ |
| 설정 키 `modern`(표시 Mono), `system`(표시 Classic) | 저장 설정 호환을 위한 결정 | 그대로 | — |

## accessibility-per-component

| 기준 | 결과 | 근거 |
|---|---|---|
| 스크린 리더 | ❌ 노출 없음 | `Cargo.lock`에 accesskit이 없습니다. iced 0.14의 한계라 이 작업 범위 밖입니다 |
| Tab 포커스 이동(버튼·체크박스) | ⚠️ 미확인 | iced 0.14의 `button`·`checkbox`는 포커스를 받지 않습니다. gf는 단축키와 방향키로 대신합니다 |
| 대상 크기 24px (2.5.8) | ⚠️ | 아이콘 버튼 여백 `[1, 5]`로 높이 약 19px(코드에서 계산) |
| 대비 | ❌ | 위 참조 |

## 초안 카탈로그에서 찾은 것 (재작성에 반영)

- 입력칸 테두리 대비 미달. 처음 검사는 글자 색만 봤습니다.
- 작은 버튼 22px(compact 20), 체크박스 16px.
- listbox 항목 안의 체크박스·버튼(중첩 컨트롤 5곳), `aria-expanded` 없는 그룹, 이름 없는 진행 막대와 명령 입력칸, `prefers-reduced-motion`·`forced-colors` 미대응.
- 색 토큰 `--text`와 글자 크기 `--text-md`가 같은 접두어. `ref-remote`, `ref-tag` 없음.
- 간격 6을 없애자고 했지만, 지금 가장 많이 쓰는 값이고 가로 스크롤 폭 계산에 들어가므로 척도에 남깁니다.

**Scope**
- **Inspected:** `crates/gf-app/src` 전체 검색, `theme/`, `widgets/mod.rs`, headless 스크린샷 일부, 카탈로그(headless Chrome)
- **Not inspected:** 보조 기술 실사용, Windows, 터미널 안의 색
- **"없음"의 확인:** 색 검색은 프리셋에서 검출되는 것을 대조했습니다
- **Assumptions:** 대비는 불투명 색의 sRGB 계산입니다

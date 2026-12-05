# AI 에이전트 연동 계획

> 상태: P0 완료(§7), P1 구현(§8). 특정 AI 전용이 아니라 **공통 기능 + 제공자(provider)** 구조로 만듭니다.
> 조사 시점: 2026-12. 외부 도구의 이벤트 이름과 필드는 각 문서 기준이며, 구현 전에 P0에서 다시 확인합니다.

---

## 1. 목표

gf는 이미 AI 코딩 에이전트가 일하는 자리입니다. 사용자는 워크트리마다 gf 내장 터미널에서 Claude Code·Codex 같은 TUI를 띄웁니다(DEVELOPMENT.md §3.4의 `↻` Redraw도 이 용도입니다). 지금 gf가 아는 것은 "셸에서 무언가 실행 중(`●`)"과 "워크트리 파일이 바뀌는 중(`EDITING`)"뿐입니다.

이 계획은 다음 질문에 gf가 답하게 만듭니다.

1. **어느 워크트리에서 어떤 에이전트가 무엇을 하고 있나** (서브 에이전트 포함, 실행 중 / 권한 대기 / 끝남)
2. **이 변경은 어느 에이전트의 어느 턴이 만들었나**, 그리고 그 턴만 되돌릴 수 있나
3. **에이전트에게 git 작업을 맡길 수 있나** (커밋 메시지, 충돌 해결 제안, 새 워크트리에서 작업 시작)

에디터(Zed 등)가 이미 하는 "AI 채팅 패널"을 다시 만드는 것은 목표가 아닙니다. gf만 할 수 있는 것은 **에이전트 활동과 git 상태(워크트리, 변경, 커밋, undo)를 잇는 일**입니다.

## 2. 조사 결과: 공개된 연동 방법

| | Claude Code | Codex CLI | Gemini CLI | 공통점 |
|---|---|---|---|---|
| Hooks | ✅ `settings.json` | ✅ `hooks.json` / `config.toml [hooks]` | ✅ `settings.json` `hooks` | stdin JSON에 `session_id`, `transcript_path`, `cwd`, `hook_event_name` |
| 서브 에이전트 이벤트 | `SubagentStart`/`SubagentStop` (`agent_id`, `agent_type`) | `SubagentStart`/`SubagentStop` (`agent_id`, `agent_type`) | 없음(서브 에이전트는 실험 기능) | |
| 도구 호출 이벤트 | `PreToolUse`/`PostToolUse` (`tool_name`, `tool_input`, `tool_response`, 서브 에이전트 안이면 `agent_id`) | `PreToolUse`/`PostToolUse`/`PermissionRequest` | `BeforeTool`/`AfterTool` | |
| 턴 종료 | `Stop` (`last_assistant_message`) | `Stop` | `AfterAgent` | |
| ACP | 어댑터 `claude-agent-acp`(Agent SDK 기반) | 어댑터 `codex-acp` | 기본 내장 `gemini --acp` | JSON-RPC 2.0 over stdio |
| 자체 임베드 API | Agent SDK, `-p --output-format stream-json` | `codex app-server`(JSON-RPC), `exec --json` | — | 제공자마다 다름 |
| OpenTelemetry | ✅ (`agent_id`, `parent_agent_id`) | ✅ | ✅ | 무거움(OTLP 수신기 필요) |
| 대화 기록 파일 | 있음, **형식 비공개** | 형식 비공개 | 위치 미확인 | 쓰지 않음 |

**ACP(Agent Client Protocol)** 는 에디터와 에이전트 사이의 표준 프로토콜입니다(LSP와 비슷합니다). 에이전트를 자식 프로세스로 띄우고 stdio로 JSON-RPC를 주고받습니다.
- 클라이언트가 받는 것: `session/update` (`agent_message_chunk`, `tool_call`, `tool_call_update`, `plan`, `subagent_update`, `usage_update` …), `session/request_permission`
- 클라이언트가 대신 해 주는 것(선택): `fs/read_text_file`, `fs/write_text_file`, `terminal/*`
- 지원 에이전트: Claude(어댑터), Codex(어댑터), Gemini, GitHub Copilot CLI, OpenCode, Cursor, Kiro, Qwen Code 등
- 지원 클라이언트: Zed, JetBrains, Neovim, Emacs 등
- 공식 Rust 크레이트: `agent-client-protocol` (Zed가 사용)

**결론**: 범용 연동의 축은 두 개입니다.
- **관찰(Observe)**: 사용자가 터미널에서 에이전트 TUI를 직접 쓰고, gf는 **hooks**로 이벤트를 받아 보여 줍니다. 세 에이전트 모두 hooks의 모양이 거의 같아서 제공자별 차이는 이벤트 이름과 필드 변환 정도입니다.
- **구동(Drive)**: gf가 **ACP**로 에이전트를 직접 띄우고 대화합니다. 하나의 ACP 클라이언트로 십여 개 에이전트를 지원합니다.

대화 기록 파일(jsonl)과 OpenTelemetry는 쓰지 않습니다. 앞의 것은 공개 형식이 아니고, 뒤의 것은 gf가 OTLP 수신기가 되어야 해서 무겁습니다.

## 3. 구조

P0에서 본 세 CLI의 hook 입력은 모양이 같고 이름만 다릅니다. 그래서 hooks 제공자는 크레이트나 trait이 아니라 **이름 표**(`Provider`)입니다. 새 hooks 에이전트는 표 한 줄로 추가합니다. ACP 에이전트(P3)는 `gf-agent-acp`가 맡습니다.

```
crates/
├─ gf-agent            공통 모델과 제공자 (UI 의존 금지)
│   ├─ transport.rs    gf ↔ 브리지 로컬 소켓. 에이전트 쪽 운영체제별 코드는 여기에만 둠
│   ├─ bin/gf-agent-hook.rs
│   │                  hook 브리지. 에이전트가 hook으로 부르면 stdin을 gf로 넘기고 바로 끝남
│   ├─ provider.rs     Provider 표: 키, 이름, 프로그램 이름, 이벤트 이름, 도구 이름(파일 쓰기·패치·서브 에이전트)
│   ├─ event.rs        hook JSON → AgentEvent (모르는 이벤트는 None)
│   ├─ session.rs      Session: 활동(작업 중 / 권한 대기 / 프롬프트 대기 / 끝), 지금 도구, 서브 에이전트(최대 32)
│   └─ install.rs      에이전트 설정 파일에 hook 넣기·빼기(JSON 키 순서, TOML 주석 유지)
└─ gf-agent-acp        (P3) ACP 클라이언트(agent-client-protocol 크레이트), Drive 모드

crates/gf-app/src/
├─ app/agents.rs       소켓 구독, 이벤트 → 셸, TOOLS → AGENTS 설치·제거
└─ features/terminal/  셸마다 `agent: Option<gf_agent::Session>`, 목록·제목·탭 표시
```

### 3.1 제공자

```rust
pub struct Provider {
    pub key: &'static str,            // hook 명령과 설정의 키: gf-agent-hook claude
    pub name: &'static str,           // Claude Code
    pub programs: &'static [&'static str],
    pub events: Events,               // 의미별 이벤트 이름: tool_start = ["PreToolUse"] …
    pub tools: Tools,                 // writes(경로를 입력에 적는 도구), patches(apply_patch), spawns(서브 에이전트)
}
```

| | 프롬프트 | 도구 시작/끝 | 권한 | 서브 에이전트 | 턴 끝 | 설정 파일 |
|---|---|---|---|---|---|---|
| claude | `UserPromptSubmit` | `PreToolUse` / `PostToolUse` | `PermissionRequest`, `Notification`(`permission`) | `SubagentStart/Stop`, 도구 `Agent` | `Stop` | `$CLAUDE_CONFIG_DIR` 또는 `~/.claude/settings.json` |
| codex | `UserPromptSubmit` | `PreToolUse` / `PostToolUse` | `PermissionRequest` | `SubagentStart/Stop`, 도구 `collaborationspawn_agent` | `Stop` | `$CODEX_HOME` 또는 `~/.codex/config.toml`의 `[hooks]` |
| gemini | `BeforeAgent` | `BeforeTool` / `AfterTool` | `Notification`(`permission`) | 없음 | `AfterAgent` | `~/.gemini/settings.json` |

Codex의 `hooks.json`은 인증 없이 확인할 수 없어(hook 전에 멈춤) P0에서 확인한 `config.toml [hooks]`에 넣습니다. Gemini는 matcher를 정규식으로 읽으므로 gf 항목에 matcher를 넣지 않습니다(`*`는 잘못된 정규식).

### 3.2 공통 이벤트

```rust
pub struct AgentEvent {
    pub session: String,                  // session_id
    pub subagent: Option<SubagentRef>,    // agent_id, agent_type (서브 에이전트 안에서 일어난 일)
    pub cwd: Option<PathBuf>,
    pub kind: EventKind,
}
pub enum EventKind {
    SessionStarted, PromptSubmitted,
    ToolStarted(Tool), ToolFinished(Tool),   // Tool { name, summary: "Edit src/x.rs", files, spawns }
    PermissionAsked(Option<Tool>),
    SubagentStarted, SubagentStopped { message },
    TurnEnded { message }, SessionEnded,
}
```

`files`는 쓰기 도구의 입력 경로와 `apply_patch`의 `*** Update File:` 줄에서 뽑습니다. Bash처럼 경로를 알 수 없는 도구는 비워 두고, 실제 변경은 기존 저장소 감시기(gf-watch)가 잡습니다. 요약은 80자, 에이전트 메시지는 600자에서 자릅니다.

### 3.3 Observe 경로: hook 브리지

```
에이전트 ──hook──▶ gf-agent-hook <provider>
                    │ GF_AGENT_SOCKET 없음 → 바로 exit 0 (gf 밖에서 쓰는 에이전트에 영향 없음)
                    │ 있음 → stdin + GF_TERMINAL_ID를 로컬 소켓으로 보내고 exit 0
                      ▼
                  gf(bus.rs) → provider.parse_hook → AgentSession 갱신 → UI
```

- gf 내장 터미널은 셸을 띄울 때 `GF_AGENT_SOCKET`과 `GF_TERMINAL_ID`를 환경 변수로 넣습니다. 그래서 이벤트가 **정확히 어느 탭의 어느 셸**에서 왔는지 압니다. 다른 터미널 앱에서 띄운 에이전트는 `cwd`로 워크트리 탭을 찾습니다(선택 기능).
- hook은 에이전트를 막을 수 있으므로 브리지는 **절대 막지 않습니다**. 항상 exit 0, 출력 없음, 소켓 연결은 50ms 안에 포기. 프로세스 시작이 빨라야 하므로 iced 없는 별도 바이너리로 만들고 의존성을 최소로 둡니다.
- 소켓: macOS·Linux는 Unix 도메인 소켓, Windows는 named pipe(`gf_agent::transport`). 연결 하나에 이벤트 하나를 보냅니다: 머리 줄 `gf-agent/1 <provider> <terminal|->` 다음에 hook JSON 원문. 4 MiB를 넘거나 1초 안에 다 오지 않은 연결은 버립니다.
- hook 명령은 셸을 거치지 않는 절대 경로입니다(§7의 결정 2). gf는 시작할 때 브리지를 데이터 폴더(`<data>/bin/gf-agent-hook`)에 복사해 두고, 설정에는 그 경로를 넣습니다. 앱을 옮기거나 업데이트해도 경로가 그대로입니다.
- hook 설치는 사용자의 에이전트 설정 파일(`~/.claude/settings.json` 등)을 바꾸므로 `Confirm::change`로 확인하고, 어떤 파일의 어떤 키를 바꾸는지 보여 줍니다. 제거 버튼도 둡니다. 설치는 한 번이면 되고, gf 밖에서는 브리지가 아무 일도 하지 않습니다.

### 3.4 Drive 경로: ACP

- gf가 `acp_command`로 에이전트를 자식 프로세스로 띄웁니다. 실행은 tokio 태스크에서 하고 UI 스레드는 이벤트만 받습니다.
- `session/update`를 같은 `AgentEvent`로 바꿉니다. Observe와 Drive가 **같은 상태 기계와 같은 화면**을 씁니다.
- `session/request_permission` → gf 다이얼로그. 파일 삭제나 셸 명령처럼 위험한 도구는 `Confirm::delete`, 나머지는 `Confirm::change` 모양을 따릅니다.
- **`fs/write_text_file`을 gf가 대신 처리**합니다(ACP의 선택 기능). 에이전트의 파일 쓰기가 gf를 거치므로, 쓰기 전 내용을 undo 기록에 남기고 diff 뷰로 보여 줄 수 있습니다. 에디터가 아닌 Git GUI가 이 기능을 갖는 것이 gf의 차별점입니다.
- `terminal/*` 요청은 gf 내장 터미널의 새 셸로 엽니다. 사용자가 에이전트의 명령 출력을 그대로 봅니다.

## 4. 화면과 git 연결

PLAN.md §4-1(터미널 스타일), §4-2(상호작용 원칙)를 따릅니다. 툴바에는 넣지 않습니다(git 명령 전용).

| 위치 | 표시 | 단계 |
|---|---|---|
| 터미널 셸 목록(`terminal/list.rs`) | ✅ 셸 이름 대신 제공자 키(`claude`). 표시: `●` 작업 중(accent), `?` 권한 대기(warning), `❯` 프롬프트 대기(accent). 실행 중인 서브 에이전트 수 `claude ·3`. 툴팁: 지금 하는 일, 턴이 끝났으면 마지막 메시지 첫 줄, 서브 에이전트마다 `↳ explorer · Read x` / `↳ … · done · 답` | P1 |
| 셸 하나일 때 패널 제목 | ✅ `TERMINAL · claude · Edit src/x.rs`, `… · asks to run Bash rm x`, `… · waiting for a prompt` | P1 |
| 보이지 않는 탭·셸 | ✅ 권한 대기면 탭 이름 앞에 `?`(warning)와 툴팁 문구, 보이지 않는 셸은 기존 `•` 표시 | P1 |
| Settings → TOOLS → AGENTS(맨 아래) | ✅ 에이전트마다 `● reports to gf` / `hook not installed` / `<이름> not found`, `[ Install ]`·`[ Remove ]`(둘 다 `Confirm::change`). 아래 줄에 설정 파일, Codex는 `/hooks`에서 신뢰 안내 | P1 |
| 에이전트 패널(터미널 옆) | 세션 → 서브 에이전트 트리, 경과 시간. P1에서는 툴팁으로 대신했고, 패널은 P2에서 WORKTREES 연동과 함께 만듭니다 | P2 |
| WORKTREES 카드 | ✅ gf 셸의 에이전트가 일하는 워크트리(에이전트 `cwd`를 담은 가장 깊은 트리) 카드에 에이전트 줄이 하나 더 생깁니다. 배치는 에이전트 세션 목록들(Orca 사이드바, Claude Code agent view, Conductor)의 공통 형태를 따릅니다: 왼쪽 끝(트리 표식 `●`/`◉` 열)에 상태 기호, 그 옆에 하는 일 한 줄, 오른쪽에 에이전트 이름 태그와 그 상태로 지낸 시간(`CLAUDE 2m`). 태그는 트리 줄의 `EDITING`과 같은 `status_tag`로 그려서(Modern은 알약, Terminal은 대문자 글자) 흐린 글자 한 줄만으로는 AI 줄인지 알기 어려운 문제를 막고, 상태 색을 따릅니다. 로고는 상표와 터미널 스타일 때문에 쓰지 않습니다. 기호는 모양으로도 구분합니다: `◐` 작업 중(accent, 글자 흐리게), `?` 권한 대기(warning, 요청한 도구 `Bash rm x`), `✓` 안 본 완료(success, 답 첫 줄을 밝게), `○` 대기(흐리게, 마지막 답). 제공자 전체 이름과 서브 에이전트는 툴팁에 둡니다. 테두리는 볼 필요가 있는 카드에만: 권한 대기 warning 2px, 안 본 완료 success 1px(Orca가 "needs you"·"done"만 칠하는 것과 같은 원칙). 목록이 한 높이를 쓰므로 어느 트리에든 에이전트가 있으면 모든 카드가 한 줄 커지고(base 트리는 원래 있던 빈 줄을 먼저 씁니다), 에이전트가 없는 카드는 그 줄이 빕니다. 한 트리에 여럿이면 권한 대기 > 완료 > 작업 중 > 대기 순으로 하나를 보이고 오른쪽에 `+N`. "완료"는 그 셸을 보거나 카드를 고르면 사라집니다(셸 목록도 `✓`). `a`·메뉴 "show agent"로 그 셸로 이동 | P1 |
| 변경 목록(changes) | 에이전트가 건드린 파일에 표시(`◆`), 필터 "이 턴의 변경만" | P2 |
| undo 목록 | 에이전트 턴마다 체크포인트: 턴 시작 시 `git stash create`로 작업 트리를 커밋 객체로 남기고 `refs/gf/agent/<session>/<turn>`에 고정. "이 턴 되돌리기"는 `Confirm::change` 후 복원 | P2 |
| 프롬프트 명령 | `:agent` 패널 토글, `:agent new <provider> [task]` 새 워크트리 + 에이전트 시작 | P2/P3 |
| 커밋 박스 | `✦ message` 버튼: staged diff로 커밋 메시지 제안(입력칸에 넣기만, 커밋은 사용자가) | P4 |
| 충돌 해결기 | 충돌 hunk에 "제안 받기": 결과를 미리 보여 주고 `save & stage`와 같은 ⌘Z 규칙 | P4 |

### 4.1 성능·개인정보 규칙

- 이벤트는 세션마다 최근 N건(기본 500)만 링 버퍼로 보관합니다. `view()`는 보이는 세션만 그립니다(DEVELOPMENT.md §7).
- 이벤트에는 프롬프트와 코드가 들어 있습니다. **메모리에만 두고 디스크·로그 파일에 쓰지 않습니다.** tracing에는 이벤트 종류와 세션 ID만 남깁니다.
- 에이전트 파일 변경에 따른 새로고침은 기존처럼 감시기 → `request_touched`가 맡습니다. hook 이벤트로 따로 새로고침을 요청하지 않습니다(중복 로드 방지). 체크포인트용 `git stash create`만 턴 시작 이벤트에서 실행합니다.
- 체크포인트 ref는 세션이 끝나고 일정 기간이 지나면 정리합니다(`refs/gf/` 아래만).

## 5. 단계

| 단계 | 내용 | 완료 기준 |
|---|---|---|
| **P0 확인** | ① 세 CLI의 hooks 필드를 실제로 찍어 픽스처로 저장(`tests/fixtures/hooks/<provider>/*.json`). ② 설정 파일을 건드리지 않고 세션 단위로 hook을 넣는 방법이 있는지 확인(Claude `--settings`, Codex `-c` 등). ③ 브리지 바이너리의 hook 1회 오버헤드 측정(목표 < 10ms). ④ `agent-client-protocol` 크레이트 버전과 라이선스(`deny.toml`) 확인 | 픽스처와 측정값을 이 문서에 기록 |
| **P1 Observe** | `gf-agent`, `gf-agent-hook`, Claude·Codex·Gemini 제공자(parse_hook), 소켓 수신, 셸 목록 상태 표시, 에이전트 패널, 권한 대기 알림, Settings → AGENTS(감지된 CLI, hook 설치/제거) | 파서 단위 테스트(픽스처), 브리지 통합 테스트, UI 테스트 |
| **P2 git 연결** | 건드린 파일 표시, 턴 체크포인트와 되돌리기, WORKTREES 연동, `:agent new`(워크트리 만들고 셸에서 에이전트 실행) | TestRepo 시나리오 테스트(체크포인트 → 변경 → 되돌리기) |
| **P3 Drive(ACP)** | `gf-agent-acp`, 에이전트 패널에서 프롬프트 입력, 권한 다이얼로그, `fs/write_text_file` 중개와 diff 미리보기, `terminal/*` → 내장 터미널 | 가짜 ACP 에이전트로 계약 테스트 |
| **P4 git 작업 맡기기** | 커밋 메시지 제안, 충돌 해결 제안, 커밋 설명. ACP 세션에 일회성 프롬프트로 보냄(API 키를 gf가 따로 다루지 않음) | 응답을 고정한 가짜 에이전트로 테스트 |

P1만으로도 "어느 워크트리에서 어떤 에이전트가 권한을 기다리나"가 보이므로, 여러 워크트리에서 에이전트를 병렬로 돌리는 사용자에게 바로 쓸모가 있습니다.

## 6. 결정

| 항목 | 결정 |
|---|---|
| 1. P4의 모델 호출 경로 | ACP 에이전트로만 부릅니다. gf는 API 키를 다루지 않습니다. 필요해지면 `ModelProvider`를 따로 추가합니다 |
| 2. hook 설치 방식 | **전역 설정에 한 번 설치**합니다. 사용자가 셸에 직접 친 `claude`에는 gf가 플래그를 붙일 수 없어서, 세션마다 넣는 방식은 Observe에 쓸 수 없습니다(§7). 브리지는 gf 밖에서 아무 일도 하지 않으므로(약 3ms) 셸 조건문 없이 절대 경로로 넣습니다 |
| 3. 에이전트 패널 위치 | 터미널 패널 안, 셸 목록 옆 |
| 4. 마일스톤 | PLAN.md §8의 M10. M5~M7과 독립이라 병렬로 진행할 수 있습니다 |

## 7. P0 결과 (2026-12-05, macOS)

픽스처: `crates/gf-agent/tests/fixtures/hooks/<provider>/`. 각 CLI에 "파일 하나 쓰기, 서브 에이전트 하나 띄우기"를 시켜 받은 hook 입력 원본이며, 개인 경로는 `/Users/me`, 작업 폴더는 `/work/repo`로 바꿨습니다.

| | Claude Code 2.1.337 | Codex CLI 0.173.0 | Gemini CLI 0.55.1 |
|---|---|---|---|
| 받은 이벤트 | SessionStart, UserPromptSubmit, Pre/PostToolUse, SubagentStart/Stop, Stop, SessionEnd | 같은 이름, 같은 순서 | SessionStart, SessionEnd만(아래) |
| 공통 필드 | `session_id`, `transcript_path`, `cwd`, `hook_event_name`, `permission_mode`, `prompt_id` | `session_id`, `transcript_path`, `cwd`, `hook_event_name`, `permission_mode`, `turn_id`, `model` | `session_id`, `transcript_path`, `cwd`, `hook_event_name`, `timestamp` |
| 서브 에이전트 생성 도구 | `Agent` | `collaborationspawn_agent`(기다림은 `collaborationwait_agent`) | — |
| 서브 에이전트 안의 도구 호출 | `agent_id`, `agent_type` 붙음 | `agent_id`, `agent_type` 붙음 | — |
| `agent_id` 모양 | 17자 hex | UUID | — |
| 파일 쓰기 | `Write`의 `tool_input.file_path` | **Bash로 씀**(`printf … > codex.txt`). 경로를 알 수 없으므로 감시기에 맡김 | — |
| 세션마다 hook 넣기 | `--settings '<json>'` | `-c 'hooks.<Event>=[…]'` + 신뢰(`--dangerously-bypass-hook-trust` 또는 `/hooks`에서 승인) | 환경 변수 `GEMINI_CLI_SYSTEM_SETTINGS_PATH` |

- **권한 대기 이벤트는 아직 받지 못했습니다.** Claude의 `PermissionRequest`·`Notification`은 대화형 TUI에서 실제로 권한을 물을 때만 나옵니다. 시험한 명령이 허용 경로라 묻지 않고 실행됐습니다. Codex `PermissionRequest`도 같습니다. P1 첫 작업으로 사람이 직접 띄워 받습니다.
- **Gemini**: 이 계정의 무료 티어가 끝나 모델 호출이 거절됐습니다(`IneligibleTierError`, Antigravity로 이전 안내). 그래서 도구 호출 이벤트는 받지 못했습니다. 후속 CLI `agy` 1.2.2의 `--help`에는 hooks와 ACP 옵션이 없습니다. P1에서 Gemini는 문서 기준 이벤트 이름(`BeforeTool`/`AfterTool`/`AfterAgent`)으로 구현하고, `agy`는 프로세스 이름 감지만 합니다.
- **브리지 오버헤드**: release 바이너리 340 KB. 842바이트 이벤트를 200번씩 보낸 평균입니다(이 Mac, 프로세스 시작 포함).

  | 경우 | 1회 |
  |---|---|
  | `/usr/bin/true` (기준) | 1.5 ms |
  | 브리지, gf 밖(환경 변수 없음) | 3.4~5.1 ms |
  | 브리지, gf가 꺼짐(소켓 없음) | 3.4 ms |
  | 브리지, gf가 받는 중 | 2.8 ms |
  | `sh -c` 조건문 + 브리지 | 3.5~7.6 ms |

  목표(10ms 미만)를 만족합니다. 셸 조건문은 이득이 없어 쓰지 않습니다(결정 2).
- **ACP 크레이트**: `agent-client-protocol` 5.6.1(2026-11-25), Apache-2.0. `deny.toml` 허용 목록 안입니다.

## 8. P1 결과 (2026-12-05)

- 셸을 띄울 때 `GF_AGENT_SOCKET`(이 gf의 소켓, `<임시 폴더>/gf-<pid>.sock`, Linux는 `$XDG_RUNTIME_DIR`)과 `GF_TERMINAL_ID`(셸 id)를 넣습니다. gf는 시작할 때 소켓을 열고(`app/agents.rs`의 구독), 이벤트를 그 id의 셸에 넘깁니다. 다른 gf나 gf 밖에서 온 이벤트, 모르는 제공자는 버립니다. 로그에는 이벤트 종류만 남깁니다.
- 셸이 프롬프트로 돌아오면(에이전트가 죽었어도) 에이전트 상태를 지웁니다. `SessionEnd`에서도 지웁니다. 같은 셸에서 세션 id가 바뀌면(`/clear`, 다른 에이전트) 새 세션으로 바꿉니다.
- 설치: `[ Install ]` → 확인 → 앱 옆의 `gf-agent-hook`을 데이터 폴더 `bin/`에 복사(임시 파일 → 이름 바꾸기) → 설정 파일에 절대 경로로 넣음(공백이 있으면 따옴표, Claude·Codex 모두 확인). 처음 바꿀 때의 파일을 `<파일>.gf-backup`으로 남기고, 새 파일은 임시 파일에서 이름을 바꿔 통째로 교체합니다. 이전에 넣은 gf 항목은 지우고 다시 넣습니다. `[ Remove ]`는 gf 항목만 지우고, 비게 된 목록·`hooks` 키도 지웁니다.
- 배포: `package-macos.sh`·`package-windows.ps1`가 `gf-agent-hook`을 함께 빌드해 `gf` 옆에 둡니다. 개발 빌드는 `cargo build -p gf-agent`로 따로 만들어야 하고, 없으면 설치가 그 이유를 보여 줍니다.
- 테스트는 사용자 홈을 읽지도 쓰지도 않습니다(`agents::Home`이 `cfg(test)`에서 비어 있고, UI 테스트는 임시 홈을 줌). UI 스윕이 `[ Install ]`을 눌러도 개발자의 설정은 바뀌지 않습니다.

남은 일:
- **권한 대기 이벤트 실측**: Claude `PermissionRequest`/`Notification`, Codex `PermissionRequest`의 실제 입력을 받아 픽스처로 추가합니다(사람이 TUI에서 권한 질문을 띄워야 함).
- gf가 업데이트되면 데이터 폴더의 브리지 복사본을 새것으로 바꾸기(지금은 다시 Install할 때만 바뀜. 프로토콜 `gf-agent/1`이 같으면 옛 복사본도 동작).
- Windows에서 named pipe와 `.cmd`로 설치된 CLI 감지 실기 확인.

WORKTREES 카드(P1 이후 추가): 셸마다 "보이지 않을 때 턴이 끝남"(`done`)을 따로 들고, 앱이 메시지마다 모든 탭의 셸 에이전트를 모아 각 탭의 WORKTREES에 넘깁니다(`App::refresh_agent_cards` → `worktrees::State::set_agents`, 바뀌었을 때만 카드 배정을 다시 계산). `view()`는 미리 계산한 배정만 읽습니다.

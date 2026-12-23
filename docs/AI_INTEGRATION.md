# AI 에이전트 연동 계획

> 상태: P0 조사(§7), P1 터미널 연동(§8) 완료. P2 변경 파일 표시는 철회하고, 턴 단위 변경 보기(§9)로 대신합니다. GitHub Copilot CLI 추가(§10).
> 조사 시점: 2026-12. 외부 도구의 이벤트 이름과 필드는 각 문서 기준이며, 구현 전에 P0에서 다시 확인합니다.

---

## 1. 목표

워크트리의 gf 내장 터미널에서 Claude Code, Codex, GitHub Copilot CLI 중 하나를 직접 실행합니다. gf는 hook으로 어느 워크트리에서 작업하는지, 어떤 도구를 실행 중인지, 응답이나 권한 결정을 기다리는지 보여 줍니다. 권한 요청에는 에이전트가 실행 중인 터미널에서 응답합니다.

1. **Settings → AGENTS**에서 원하는 CLI의 **Install**을 누릅니다.
2. 워크트리의 내장 터미널을 열고 `claude`, `codex`, `copilot` 중 하나를 실행합니다. 워크트리 카드의 에이전트 버튼(`s`)은 그 트리의 탭에서 새 셸을 열어 바로 시작하고, 탭이 없으면 먼저 엽니다(`App::agents_after_open`). **New worktree** 다이얼로그는 에이전트를 시작하지 않습니다. Codex에서 gf hook의 신뢰를 요청하면 Codex의 `/hooks`에서 확인합니다.
3. **WORKTREES**에서 상태를 확인합니다. 카드에 포커스가 있을 때 `a` 또는 메뉴의 **show agent**로 해당 터미널을 엽니다. 연결된 에이전트가 있으면 카드마다 시작 버튼(`✦ claude`, 여럿이면 `✦ agent ▾`)이 있어 그 워크트리에서 바로 시작합니다(아래 §4 WORKTREES 카드).

## 2. 조사 결과: 공개된 연동 방법

| | Claude Code | Codex CLI | 공통점 |
|---|---|---|---|
| Hooks | ✅ `settings.json` | ✅ `hooks.json` / `config.toml [hooks]` | stdin JSON에 `session_id`, `transcript_path`, `cwd`, `hook_event_name` |
| 서브 에이전트 이벤트 | `SubagentStart`/`SubagentStop` (`agent_id`, `agent_type`) | `SubagentStart`/`SubagentStop` (`agent_id`, `agent_type`) | |
| 도구 호출 이벤트 | `PreToolUse`/`PostToolUse` (`tool_name`, `tool_input`, `tool_response`, 서브 에이전트 안이면 `agent_id`) | `PreToolUse`/`PostToolUse`/`PermissionRequest` | |
| 턴 종료 | `Stop` (`last_assistant_message`) | `Stop` | |
| 대화 기록 파일 | 있음, 형식 비공개 | 형식 비공개 | Claude의 권한 거절을 확인할 때(§8)와 gf 밖에서 실행한 세션을 찾을 때(§11)만 읽습니다 |

두 CLI의 hook은 제공자별 이벤트 이름과 필드를 공통 모델로 변환합니다. GitHub Copilot CLI는 Claude Code 이벤트 이름으로 등록한 hook에 Claude Code 필드를 보내므로 같은 모델로 읽습니다(§10).

## 3. 구조

P0에서 본 두 CLI의 hook 입력은 모양이 같고 이름만 다릅니다. 그래서 hooks 제공자는 크레이트나 trait이 아니라 **이름 표**(`Provider`)입니다. 새 hooks 에이전트는 표 한 줄로 추가합니다.

```
crates/
└─ gf-agent            공통 모델과 제공자 (UI 의존 금지)
    ├─ transport.rs    gf ↔ 브리지 로컬 소켓. 에이전트 쪽 운영체제별 코드는 여기에만 둠
    ├─ bin/gf-agent-hook.rs
                       hook 브리지. 에이전트가 hook으로 부르면 stdin을 gf로 넘기고 바로 끝남
    ├─ provider.rs     Provider 표: 키, 이름, 프로그램 이름, 이벤트 이름, 도구 이름(파일 쓰기·패치·서브 에이전트)
    ├─ event.rs        hook JSON → AgentEvent (모르는 이벤트는 None)
    ├─ session.rs      Session: 활동(작업 중 / 권한 대기 / 프롬프트 대기 / 끝), 지금 도구, 서브 에이전트(최대 32)
    ├─ title.rs        터미널 타이틀(OSC 0/2) → 작업 이름 (§11)
    ├─ history.rs      본 세션 기록(`agent-sessions.json`) (§11)
    ├─ outside.rs      gf 밖에서 실행한 세션 찾기(에이전트의 대화 기록 파일) (§11)
    └─ install.rs      에이전트 설정 파일에 hook 넣기·빼기(JSON 키 순서, TOML 주석 유지)

crates/gf-app/src/
├─ app/agents.rs       소켓 구독, 이벤트 → 셸, AGENTS 설치·제거
├─ app/agent_sessions.rs     세션 기록 읽기·저장, 이어가기 (§11)
├─ app/permission_watch.rs   권한 요청 중 hook이 알리지 않는 거절 확인(Claude 대화 기록, Copilot events.jsonl)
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
    pub resume: &'static str,         // 세션을 이어가는 명령의 앞부분: "claude --resume "
    pub project_in_title: bool,       // 타이틀 끝에 " | 프로젝트"가 붙음 (Codex)
    pub idle_titles: &'static [&'static str], // 작업 이름이 아닌 타이틀: "Claude Code"
    pub shared_server: bool,          // hook이 터미널들이 함께 쓰는 서버에서 실행됨 (Codex, §3.4)
    pub background_env: Option<&'static str>, // 백그라운드 세션에만 있는 환경 변수 (Claude, §3.5)
    pub busy_marks: Option<(char, char)>,     // 작업 중 타이틀 앞에서 도는 기호의 범위
    pub newer_events: &'static [(&'static str, Version)], // 구버전이 모르는 이벤트와 그 버전 (§3.5)
}
```

| | 프롬프트 | 도구 시작/끝 | 권한 | 서브 에이전트 | 턴 끝·중단 | 설정 파일 |
|---|---|---|---|---|---|---|
| claude | `UserPromptSubmit` | `PreToolUse` / `PostToolUse`, 실패 `PostToolUseFailure`·`PermissionDenied` | `PermissionRequest`, `Notification`(`permission`, 입력 대기는 §3.5) | `SubagentStart/Stop`, 도구 `Agent` | `Stop`, 중단 `StopFailure`·`Interrupt` | `$CLAUDE_CONFIG_DIR` 또는 `~/.claude/settings.json` |
| codex | `UserPromptSubmit` | `PreToolUse` / `PostToolUse` | `PermissionRequest` | `SubagentStart/Stop`, 도구 `collaborationspawn_agent` | `Stop`, 중단 `Interrupt` | `$CODEX_HOME` 또는 `~/.codex/config.toml`의 `[hooks]` |
| copilot | `UserPromptSubmit` | `PreToolUse` / `PostToolUse`, 실패 `PostToolUseFailure` | `Notification`(`permission_prompt`) | 시작은 서브 에이전트의 `UserPromptSubmit`, 끝 `SubagentStop`, 도구 `Agent` | `Stop` | gf 전용 파일 `$COPILOT_HOME/hooks/gf.json`(기본 `~/.copilot`) |

Codex의 `hooks.json`은 인증 없이 확인할 수 없어(hook 전에 멈춤) P0에서 확인한 `config.toml [hooks]`에 넣습니다.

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
    ToolStarted(Tool), ToolFinished(Tool),   // Tool { name, summary: "Edit src/x.rs", files, spawns, question }
    PermissionAsked(Option<Tool>),
    InputAsked(Option<String>),              // 권한이 아닌 입력 대기 창 (알림 문구)
    SubagentStarted, SubagentStopped { message },
    TurnEnded { message }, SessionEnded,
}
```

`files`는 쓰기 도구의 입력 경로와 `apply_patch`의 `*** Update File:` 줄에서 뽑습니다. Bash처럼 경로를 알 수 없는 도구는 비워 두고, 실제 변경은 기존 저장소 감시기(gf-watch)가 잡습니다. 요약은 80자, 에이전트 메시지는 600자에서 자릅니다.

### 3.3 Observe 경로: hook 브리지

```
에이전트 ──hook──▶ gf-agent-hook <provider>
                    │ GF_AGENT_SOCKET 없음 → stdin을 소비하고 exit 0
                    │ 있음 → stdin + GF_TERMINAL_ID를 로컬 소켓으로 보내고 exit 0
                      ▼
                  gf(app/agents.rs) → event::parse → Session 갱신 → UI
```

- gf 내장 터미널은 셸을 띄울 때 `GF_AGENT_SOCKET`과 `GF_TERMINAL_ID`를 환경 변수로 넣습니다. 이벤트는 이 셸 id에 따라 전달되며(Codex는 예외, §3.4), WORKTREES 카드는 에이전트가 보낸 `cwd`를 사용합니다.
- 브리지는 항상 exit 0으로 끝나고 출력하지 않습니다. Unix에서는 비동기 소켓 연결과 쓰기를 합쳐 최대 50ms 기다립니다. Windows에서는 named pipe가 없으면 바로 종료하고, 모든 인스턴스가 사용 중(`ERROR_PIPE_BUSY`)이면 같은 50ms 안에서 다시 엽니다. 프로세스 시작이 빨라야 하므로 iced 없는 별도 바이너리로 만들고 의존성을 최소로 둡니다.
- 소켓: macOS·Linux는 Unix 도메인 소켓, Windows는 named pipe(`gf_agent::transport`). 연결 하나에 이벤트 하나를 보냅니다: 머리 줄 `gf-agent/3 <provider> <terminal|-> <브리지 시작 시각, Unix ns> <JSON 바이트 수>` 다음에 hook JSON 원문. 시각은 순서를 되찾는 데 씁니다: gf는 연결을 동시에 읽으므로 큰 이벤트(도구 출력)가 그다음에 보낸 작은 이벤트(Stop)보다 늦게 도착할 수 있고, 세션은 마지막 턴 경계(프롬프트, 턴 끝, 세션 시작·끝)보다 먼저 보낸 이벤트를 버립니다. 이전 gf가 둔 브리지 사본이 보내는 `gf-agent/2`(시각 없음)도 받되 순서 검사는 하지 않습니다. 같은 세션의 `SessionStart`가 턴 중에 다시 오면(Claude Code의 컨텍스트 압축·resume) 턴과 서브에이전트를 그대로 둡니다. 받은 JSON 길이가 머리 줄의 바이트 수와 다르면(브리지가 시간 초과나 종료로 중간에 끊긴 경우) 버립니다. 4 MiB를 넘거나 1초 안에 다 오지 않은 연결도 버립니다. Windows pipe는 쓰기를 큐에 넣는 즉시 성공을 돌려주므로, 브리지는 큐가 다 나갈 때까지 기다린 뒤 종료합니다. gf는 별도 태스크에서 연결을 계속 받고 연결마다 따로 읽으므로(동시에 최대 16개) 느린 연결 하나가 다른 hook을 막지 않습니다. accept나 pipe 생성이 실패하면(파일 디스크립터 부족 등) 100ms 뒤 다시 시도하고, 수신을 끝내지 않습니다.
- hook 명령에는 브리지의 절대 경로를 넣습니다(§6). gf는 사용자가 설치할 때 브리지를 데이터 폴더(`<data>/bin/gf-agent-hook`)에 복사하고, 설정에 그 경로를 넣습니다. CLI는 hook을 sh, cmd, PowerShell 중 하나로 실행하는데, 공백이 든 경로는 세 셸 모두에서 통하게 감쌀 방법이 없습니다(PowerShell은 따옴표로 감싼 경로를 실행하지 않습니다). 그래서 Windows에서 경로에 공백이 있으면 8.3 짧은 이름을 넣고, 볼륨에 짧은 이름이 없을 때만 따옴표로 감쌉니다(`platform::hook_path`). 앱을 옮기거나 업데이트해도 경로가 그대로입니다. 시작할 때 기존 복사본과 동봉본의 내용이 다르면 백그라운드에서 교체합니다. 교체에 실패하면 기존 파일을 보존하고 다음 시작 때 다시 시도합니다.
- hook 설치는 사용자의 에이전트 설정 파일(`~/.claude/settings.json` 등)을 바꾸므로 `Confirm::change`로 확인하고, 어떤 파일의 어떤 키를 바꾸는지 보여 줍니다. 제거 버튼도 둡니다. 설치는 한 번이면 되고, gf 밖에서는 브리지가 아무 일도 하지 않습니다(Codex 이벤트는 실행 중인 gf로 가고, gf가 자기 셸의 세션이 아니면 버립니다).

### 3.4 Codex 공유 서버 (2026-12-23, macOS, Codex 0.179.0)

Codex는 기본값(`daemon_auto_start`)으로 백그라운드 서버(`codex app-server`) 하나를 띄우고 모든 터미널의 세션을 거기서 실행합니다. hook도 이 서버가 실행하므로 `GF_AGENT_SOCKET`·`GF_TERMINAL_ID`는 **서버를 처음 띄운 셸의 값**입니다. 그 gf가 종료되면 이벤트가 없는 소켓으로 가고, 살아 있어도 다른 셸 번호를 가리킵니다. TUI가 끝나도 `SessionEnd`가 바로 오지 않습니다. hook의 `session_id`와 `cwd`는 정확하고, `codex --no-daemon`에서는 환경 변수도 맞습니다. 그래서 `Provider::shared_server`인 제공자는 다음과 같이 다룹니다.

- **소켓 찾기**: gf는 소켓을 연 뒤 경로를 `<data>/agent-endpoints/<pid>`에 적습니다(`transport::publish`). 브리지(`<data>/bin/gf-agent-hook`)는 환경 변수의 소켓에 보낸 뒤, 이 폴더에 적힌 나머지 gf에도 셸 번호 없이 동시에 보냅니다(`send_published`). gf가 도는 동안 `<pid>.lock`을 잠가 두므로, ⌘Q나 비정상 종료로 남은 파일은 잠금이 풀린 것을 보고 다음 gf나 브리지가 소켓과 함께 지웁니다. 서버를 다시 띄울 필요는 없습니다. `GF_HOME`이 다른 gf는 폴더가 달라 서로 찾지 못합니다.
- **셸 찾기**(`terminal::State::claim`): 셸 번호를 쓰지 않습니다. 그 세션을 이미 보이는 셸, 이어가려고 연 셸이나 Ctrl+Z로 멈추기 전에 보이던 셸(`fg`) 순으로 고릅니다. 처음 보는 세션은 `SessionStart`·`UserPromptSubmit`일 때만 추정합니다.
  - Codex가 도는 셸이어야 합니다. 프로그램 이름이 `node`(npm)이거나 알 수 없으면(Windows) 타이틀이 `cwd`의 폴더를 가리켜야 합니다. Codex는 타이틀에 저장소 이름을, 저장소 밖이면 폴더 이름을 씁니다.
  - 폴더가 `cwd`와 같거나, 타이틀로 하위 폴더(`cd x && codex`) 또는 `codex -C`임을 알 수 있어야 합니다.
  - hook 실행 전 30초 안에 Return을 눌렀어야 합니다. Return 하나는 프롬프트 하나에만 쓰고, 일하는 중인 세션은 바꾸지 않습니다. 후보가 여럿이면 타이틀이 작업 중인 셸 중 먼저 누른 것, 없으면 가장 최근에 누른 것입니다.
  - 맞는 셸이 없으면(gf 밖의 세션) 버립니다. 같은 폴더의 gf 셸에서 쉬는 Codex에 막 Return을 눌렀다면 밖의 세션이 붙을 수 있습니다.
- **타이틀 대비책**: hook이 아직 오지 않은 Codex도 타이틀에 도는 점자 기호와 작업 이름이 있으면(`⠹ Fix it | gf`) 카드가 작업 중으로 깜빡입니다(`title::busy`). hook 신뢰 전에도 동작합니다.
- **중복 hook**: Codex는 Claude Code 설정을 가져올 때 gf의 Claude hook도 `hooks.json`에 복사합니다. 그러면 같은 이벤트가 `claude`로도 와서, 번호가 가리키는 셸의 Claude를 덮어쓸 수 있습니다. `event::parse`는 Codex 입력(`turn_id`, `rollout-*.jsonl`)이 다른 제공자 이름으로 오면 버립니다. `hooks.json`은 고치지 않습니다: 항목 순서가 바뀌면 다른 도구 hook의 신뢰 기록(`hooks.json:<event>:<순서>`)이 어긋납니다.

### 3.5 Claude Code에서 확인한 것 (2026-12-23, macOS, 2.1.356)

격리한 `CLAUDE_CONFIG_DIR`과 모의 API 서버로 실제 CLI를 돌려 hook을 기록했습니다.

- **중단**: Esc, 권한 창의 Esc와 No는 바로 `Interrupt`를 보냅니다(`reason`은 `stop` 또는 `permission_denied`). 뒤따르는 `Stop`이나 `PostToolUseFailure`는 없었습니다. `TurnAborted`로 읽어 바로 프롬프트 대기로 바꿉니다. `Interrupt`가 없는 버전에서는 10초 조용함(`AGENT_QUIET`)과 대화 기록 확인(`permission_watch.rs`)이 계속 맡습니다.
- **버전별 이벤트**: `Interrupt`는 2.1.330에 없고 2.1.337에 있습니다. 모르는 버전은 나머지 hook을 실행하지만, **시작할 때마다 설정 경고 창을 띄웁니다**(2.1.300에서 확인). 그래서 설치할 때 `claude --version`을 읽어 그 버전이 아는 이벤트만 넣습니다(`Provider::newer_events`, `install::events`). 버전을 읽지 못하면 넣지 않습니다.
- **예전 hook 갱신**: gf가 읽는 이벤트가 설정에 빠져 있으면 `HookState::Outdated`입니다. 버전에 달린 이벤트만 빠졌을 때만 CLI를 실행해 버전을 확인합니다. 설정 파일은 저절로 바꾸지 않습니다. 상태줄에 `✦ update agent hook`, Settings → AGENTS에 `⚠ on · hook of an older gf`와 `[ Update ]`를 보이고 `Confirm::change`를 거칩니다.
- **입력 대기**: `AskUserQuestion`은 `PermissionRequest`로 오며(권한 확인을 끈 모드에서도) 도구 이름 대신 질문을 보입니다(`asks: Which one?`, `Ask::Question`). `Notification`의 `agent_needs_input`, `elicitation_dialog`, `elicitation_url_dialog`도 입력 대기로 읽습니다. 쉬는 중에 온 알림은 풀어 줄 이벤트가 없으므로 턴 중에만 받습니다. `elicitation_*`은 문서만 보고 넣었습니다.
- **시작 없는 `SubagentStop`**: 턴이 끝날 때 Claude 내부용 에이전트가 `agent_type`이 빈 `SubagentStop`만 보냅니다. 처음 보는 id이고 종류가 없으면 버립니다.
- **백그라운드 세션**(`claude --bg`, `/bg`): 별도 supervisor가 실행하므로 hook의 `GF_TERMINAL_ID`는 supervisor를 처음 띄운 셸을 가리킵니다. 이런 세션에는 `CLAUDE_JOB_DIR`이 있으므로 브리지가 보내지 않습니다. `claude attach`로 연 셸은 hook이 없어, 타이틀의 `◐`/`◑`로 작업 중을 보입니다. 권한 대기는 보이지 않습니다.

## 4. 화면과 git 연결

PLAN.md §4-1(터미널 스타일), §4-2(상호작용 원칙)를 따릅니다. 툴바에는 넣지 않습니다(git 명령 전용).

| 위치 | 표시 | 단계 |
|---|---|---|
| 터미널 셸 목록(`terminal/list.rs`) | ✅ 셸 이름 대신 제품 마크와 첫 글자를 대문자로 쓴 제공자 키(`✺ Claude`, 아래 "제품 마크"). 표시는 WORKTREES 카드·상태줄과 같은 기호·색입니다: `◐` 작업 중(accent), `?` 권한 대기(warning), `○` 프롬프트 대기(흐리게), `✓` 안 본 완료(success). 셸의 `●`(프로그램 실행)·`❯`(프롬프트)와 겹치지 않아 에이전트가 일반 프로그램이나 빈 프롬프트로 보이지 않습니다. 실행 중인 서브 에이전트 수 `Claude ·3`. 툴팁: 지금 하는 일, 턴이 끝났으면 마지막 메시지 첫 줄, 이번(끝났으면 지난) 턴의 메인 에이전트 도구 호출 수와 최근 5개(`this turn · 7 steps`, 더 있으면 `…`, `gf_agent::Session::steps`, 다음 프롬프트에서 비움), 서브 에이전트마다 `↳ explorer · Read x` / `↳ … · done · 답` | P1 |
| 셸 하나일 때 패널 제목 | ✅ `TERMINAL · Claude · Edit src/x.rs`, `… · asks to run Bash rm x`, `… · waiting for a prompt`. 작업 타이틀을 알면 이름 뒤에 넣음(`TERMINAL · Claude · Fix the login · Edit src/x.rs`, §11) | P1 |
| 보이지 않는 탭·셸 | ✅ 권한 대기면 탭 이름 앞에 `?`(warning)와 툴팁 문구, 보이지 않는 셸은 기존 `•` 표시 | P1 |
| 상태줄 `▣ terminal` 왼쪽 | ✅ 상태 알림 전용입니다. 모든 탭의 gf 셸에서 도는 에이전트 중 가장 급한 하나를 WORKTREES 카드와 같은 기호·색으로 보입니다: `?` 권한 대기(warning), `✓` 안 본 완료(success), `◐` 작업 중(accent, 여럿이면 `Claude ·2`). 누르면 그 셸로 이동하고(`terminal::Message::ShowAgent`), 툴팁에 지금 하는 일을 적습니다. 모두 프롬프트에서 쉬거나 에이전트가 없으면 버튼이 없습니다. 에이전트 시작은 WORKTREES 카드가 맡습니다(예전의 `✦ claude`·`✦ agent ▾` 시작 버튼과 `Start agent` 메뉴는 카드 버튼과 겹쳐 뺐습니다). 연결된 에이전트가 하나도 없고 PATH에 설치된 CLI가 있으면 처음 쓰는 사용자가 기능을 알 수 있도록 `✦ connect agent`를 보이고, 누르면 Settings → AGENTS를 엽니다(`Message::ConnectAgents`). 연결은 그 화면의 `[ Enable ]`과 `Confirm::change`를 그대로 거칩니다. AGENTS 화면을 한 번 보면(어느 경로로든) `[terminal] agents_seen`을 저장하고 이 제안은 다시 나오지 않습니다. 예전 gf가 넣은 hook이 있으면 일하는 에이전트가 없을 때 `✦ update agent hook`을 갱신할 때까지 보입니다(§3.5). 연결 여부는 시작할 때와 Settings에서 연결·해제할 때 읽습니다(`probe_agent_hooks`). 작업 중 `◐`는 0.6초마다 밝게·흐리게 번갈아 깜빡입니다(카드·셸 목록도 같음, `worktrees::agent_glyph` → `widgets::blink`). 에이전트가 몇 분씩 일하므로 초당 10번 도는 스피너는 쓰지 않습니다. 깜빡임은 메시지와 `view()` 재빌드 없이 바뀔 때만 창을 다시 그리고, 기호가 화면에 없으면 멈춥니다 | P1 |
| Settings → AGENTS | ✅ 에이전트마다 제품 마크와 키, `● on · reports to gf` / `○ off` / `off · <이름> not found`, `⚠ on · hook of an older gf`(§3.5), `[ Enable ]`·`[ Update ]`·`[ Disable ]`(모두 `Confirm::change`, 예전 gf hook은 `[ Remove ]`). 아래 줄에 설정 파일, Codex는 `/hooks`에서 신뢰 안내 | P1 |
| WORKTREES 카드 | ✅ gf 셸의 에이전트가 일하는 워크트리(에이전트 `cwd`를 담은 가장 깊은 트리) 카드에 에이전트 줄이 하나 더 생깁니다. 배치는 에이전트 세션 목록들(Orca 사이드바, Claude Code agent view, Conductor)의 공통 형태를 따릅니다: 왼쪽 끝(트리 표식 `●`/`◉` 열)에 상태 기호, 그 옆에 하는 일 한 줄, 오른쪽에 제품 마크, 에이전트 이름 태그와 그 상태로 지낸 시간(`✺ Claude 2m`). 태그는 트리 줄의 `EDITING`과 같은 모양의 `widgets::name_tag`로 그려서(Mono·Studio는 알약, Terminal은 색 글자. 이름은 상태 단어와 달리 모든 테마에서 첫 글자만 대문자) 흐린 글자 한 줄만으로는 AI 줄인지 알기 어려운 문제를 막고, 상태 색을 따릅니다. 기호는 모양으로도 구분합니다: `◐` 작업 중(accent, 글자 흐리게), `?` 권한 대기(warning, 요청한 도구 `Bash rm x`), `✓` 안 본 완료(success, 답 첫 줄을 밝게), `○` 대기(흐리게, 작업 타이틀, 없으면 마지막 답). 도구를 쓰지 않는 작업 중에도 타이틀을 보입니다(§11). **hook 전 표시**: Codex는 실행만 해서는 hook을 보내지 않고 첫 프롬프트에서 `SessionStart`를 보냅니다(2026-12-20 Codex 0.179.0으로 확인, Copilot은 미확인). 그동안 셸을 차지한 프로그램 이름이 연결된(`connected_agents`) 제공자의 `programs`이면 그 카드에 `○ ready`를 보이고(연결 안 된 에이전트는 hook이 오지 않아 계속 ready로 남으므로 보이지 않습니다)(`Session::quiet_agent_card`), 첫 이벤트가 오면 실제 세션으로 바뀌며, 셸이 프롬프트로 돌아오면 사라집니다. 제공자 전체 이름과 서브 에이전트는 툴팁에 둡니다. 테두리는 볼 필요가 있는 카드에만: 권한 대기 warning 2px, 안 본 완료 success 1px(Orca가 "needs you"·"done"만 칠하는 것과 같은 원칙). 목록이 한 높이를 쓰므로 어느 트리에든 에이전트가 있으면 모든 카드가 한 줄 커지고(base 트리는 원래 있던 빈 줄을 먼저 씁니다), 에이전트가 없는 카드는 그 줄이 빕니다. 한 트리에 여럿이면 권한 대기 > 완료 > 작업 중 > 대기 순으로 하나를 보이고 오른쪽에 `+N`. "완료"는 그 셸을 보거나 카드를 고르면 사라집니다(셸 목록도 `✓`). `a`·메뉴 "show agent"로 그 셸로 이동. **시작 버튼**: 연결된 에이전트(`connected_agents`)가 하나라도 있으면 모든 카드에 에이전트 줄이 생기고, 에이전트가 없는 카드는 그 줄 오른쪽에 `✦ claude`(여럿이면 `✦ agent ▾`, 숫자로 고르는 메뉴)를, 있는 카드는 태그 옆에 `+`를 둡니다. 누르면 그 카드를 고르고 그 워크트리의 탭(없으면 열고, `agents_after_open`)에서 새 셸로 시작합니다. 평소에는 흐리게, 고른 카드에서만 accent로 그립니다. 키: 에이전트가 없는 카드의 `a`, 언제나 `s`, 메뉴 "start … here". 시프트 글자는 패널로 오지 않아(`events::nav_key`) `⇧A` 대신 `s`를 씁니다 | P1 |

**제품 마크.** 에이전트 이름 앞에는 그 제품의 마크(Claude, OpenAI, GitHub Copilot)를 글자 높이로 그립니다(`widgets::agent_logo`). 키 글자만으로는 어떤 에이전트인지 바로 알기 어려워서 넣었습니다. 이름은 그대로 둡니다. 마크는 Simple Icons(CC0)의 SVG이고 `crates/gf-app/assets/agents/`에 있습니다. 상표는 각 회사의 것이며 출처와 고지는 같은 폴더의 `NOTICE.md`에 적었습니다. 색은 브랜드 색 그대로 둡니다(Claude `#D97757`). 검은 마크(OpenAI, Copilot)는 어두운 테마에서 브랜드가 주는 흰색 판을 씁니다. 그래서 이 마크들은 "색은 토큰만" 규칙의 예외입니다(DEVELOPMENT.md §4 2). SVG 핸들은 처음 한 번만 만듭니다(핸들 id가 바이트 해시라 매 프레임 만들면 매번 해시합니다). 마크가 없는 제공자(더 이상 따르지 않는 Gemini)는 글자만 보입니다. 화면은 `GF_SHOT_DIR=<폴더> cargo test -p gf-app -- --ignored shots_of_agent_logos`로 찍어 볼 수 있습니다.

### 4.1 gf가 뒤에 있을 때

gf 창에 포커스가 없을 때 에이전트가 권한을 요청하면(다른 상태에서 `Asking`으로 바뀔 때) iced의 `window::request_user_attention(Critical)`을 보냅니다. macOS는 gf가 앞으로 올 때까지 Dock 아이콘이 튀고, Windows는 창과 작업 표시줄 버튼이 깜빡입니다. 턴이 끝나면(`Working` → `Waiting`) `Informational`을 보냅니다(macOS는 한 번 튐, Windows는 포커스까지 작업 표시줄 깜빡임). 판단은 `app/agents.rs`의 `attention`이 합니다. 의존성과 권한 요청이 필요 없고 운영체제 차이는 winit이 맡으므로 `platform/`에 코드가 없습니다. 알림 센터 배너(내용·클릭 동작)는 앱 서명과 알림 권한이 필요해 다음 단계로 둡니다.

### 4.2 성능·개인정보 규칙

- 각 셸의 세션에는 현재 활동, 마지막 답변 요약, 최대 32개 서브 에이전트, 최근 도구 요약 5개(`MAX_STEPS`)를 보관합니다. WORKTREES의 `view()`는 미리 계산한 카드 배정을 읽습니다(DEVELOPMENT.md §7).
- 이벤트에는 프롬프트와 코드가 들어 있습니다. **메모리에만 두고 디스크·로그 파일에 쓰지 않습니다.** 예외는 에이전트가 스스로 붙인 세션 타이틀입니다(§11). tracing에는 제공자, 셸 ID와 이벤트 종류만 남깁니다.
- 에이전트 파일 변경에 따른 새로고침은 기존처럼 감시기 → `request_touched`가 맡습니다. hook 이벤트는 변경 행에 표시를 추가하며, 새로고침을 요청하지 않습니다.

## 5. 단계

| 단계 | 내용 | 확인 |
|---|---|---|
| **P0 조사** | 실제 hook 입력과 설치 방식 확인, 브리지 1회 오버헤드 측정 | §7의 픽스처와 측정값 |
| **P1 터미널 연동** | 제공자 표, hook 브리지, 설치·제거, WORKTREES·탭·터미널 상태와 권한 대기 | 파서 픽스처, 브리지 통합 테스트, 앱 테스트 |
| **P2 변경 파일 표시** | (철회) 최근 턴의 변경 파일 표시·필터. 감시 비용과 쓸모가 맞지 않아 제거했습니다 | — |

## 6. hook 설치 방식

사용자 CLI 설정에 한 번 설치합니다. 내장 터미널에서 실행한 CLI가 hook을 호출하면 브리지는 환경 변수의 소켓과 셸 id를 사용합니다. gf 밖에서는 전달할 소켓이 없으므로 바로 종료합니다. 설정 파일에는 브리지의 절대 경로를 넣습니다.

### 6.1 TODO: 설정 파일을 고치지 않는 세션 주입

사용자 설정 파일(`settings.json`, `config.toml`)을 수정하는 점이 부담이 될 수 있습니다. Orca 등 비슷한 도구도 설정 파일에 hook을 등록하므로 업계 관행이지만, gf는 내장 터미널에서 실행할 때만 hook을 붙이는 방식으로 바꿀 수 있습니다. 이벤트를 받아 처리하는 경로(브리지 → 소켓 → `event::parse` → `Session` → UI)는 그대로 둡니다. 바뀌는 것은 hook을 등록하는 방법뿐입니다.

| | 주입 방법 | 난이도 |
|---|---|---|
| Claude | `claude --settings '<json>'` | 쉬움. 사용자 hook과 합쳐지는지 먼저 검증 |
| Codex | `-c 'hooks.<Event>=[…]'` | 어려움. hook 신뢰 승인이 남아 Install을 병행 |

- **방식**: 내장 터미널이 `claude`/`codex`를 감싸 플래그나 환경 변수를 붙입니다. 래퍼는 PATH shim(`<data>/shims/<이름>`)을 권장합니다. 셸 함수는 셸마다 따로 만들어야 합니다. 운영체제·셸별 코드는 `platform/`에 둡니다.
- **바뀌는 곳**: AGENTS의 `[ Install ]`·`[ Remove ]`와 `Confirm::change`가 주입 대상 제공자에서는 사라지고 상태 표시만 남습니다. `install.rs`의 백업·원자적 교체는 주입 대상에서 필요 없고, 항목 JSON 생성부는 재사용합니다.
- **잃는 것**: 래퍼를 거치지 않는 실행(절대 경로, 스크립트 안)은 상태가 보이지 않습니다.
- **PATH shim이 밀려나는 문제(확인 2026-12-13)**: gf는 셸을 띄울 때 환경 변수만 넣고(`platform/mod.rs`의 `cmd.env`), 그 뒤 셸이 rc 파일을 읽습니다. `.zshrc`가 PATH 앞에 폴더를 붙이면(nvm이 그렇게 합니다) shim이 뒤로 밀려, gf 터미널에서 `claude`를 직접 쳐도 shim을 거치지 않습니다. `alias claude=…`도 같습니다. 지금의 Install 방식은 hook이 CLI 설정에 있으므로 실행 경로와 상관없이 신호를 받습니다.
  - 막으려면 rc를 읽은 **뒤에** shim을 PATH 맨 앞에 다시 두어야 합니다: zsh는 `ZDOTDIR`로 gf의 `.zshrc`를 먼저 읽히고 그 안에서 사용자 rc를 `source`한 뒤 PATH를 고칩니다. bash는 `--rcfile`, fish·PowerShell은 각자 방식이 필요합니다(모두 `platform/`).
  - 남은 우회(절대 경로, alias, 스크립트)를 감지하려면, 에이전트 프로세스가 떴는데 hook이 오지 않을 때 "이 실행은 gf에 보이지 않습니다" 같은 안내가 필요합니다.
- **마이그레이션**: 이미 Install한 사용자는 같은 이벤트가 두 번 옵니다. 기존 항목을 제거하도록 안내하거나 같은 세션의 중복 이벤트를 걸러야 합니다.
- **순서**: ① Claude `--settings` 합침 실험(사용자 hook과 합쳐지는지, 덮어쓰는지) → ② 셸별 rc 뒤 PATH 재설정(zsh부터), nvm 환경에서 shim이 잡히는지 확인 → ③ Claude 주입을 기본값으로 → ④ Codex는 신뢰 문제를 확인할 때까지 Install 유지. ①이나 ②가 막히면 Install 방식을 유지합니다(2026-12-13 보류: 지금은 상태줄의 `connect agent`로 한 번만 연결하면 됩니다).
- **다른 IDE와 비교(조사 2026-12)**: VS Code·JetBrains의 IDE 서버 접속(`CLAUDE_CODE_SSE_PORT`, lock 파일)은 열린 파일·diff 전달용이라 에이전트 상태 이벤트를 주지 않습니다. Zed의 ACP는 에이전트를 서브프로세스로 띄우는 채팅 패널 방식이라 터미널 직접 실행과 맞지 않습니다. 둘 다 이 과제의 대안이 아닙니다.

## 7. P0 결과 (2026-12-05, macOS)

픽스처: `crates/gf-agent/tests/fixtures/hooks/<provider>/`. 각 CLI에 "파일 하나 쓰기, 서브 에이전트 하나 띄우기"를 시켜 받은 hook 입력 원본이며, 개인 경로는 `/Users/me`, 작업 폴더는 `/work/repo`로 바꿨습니다.

| | Claude Code 2.1.337 | Codex CLI 0.173.0 |
|---|---|---|
| 받은 이벤트 | SessionStart, UserPromptSubmit, Pre/PostToolUse, SubagentStart/Stop, Stop, SessionEnd | 같은 이름, 같은 순서 |
| 공통 필드 | `session_id`, `transcript_path`, `cwd`, `hook_event_name`, `permission_mode`, `prompt_id` | `session_id`, `transcript_path`, `cwd`, `hook_event_name`, `permission_mode`, `turn_id`, `model` |
| 서브 에이전트 생성 도구 | `Agent` | `collaborationspawn_agent`(기다림은 `collaborationwait_agent`) |
| 서브 에이전트 안의 도구 호출 | `agent_id`, `agent_type` 붙음 | `agent_id`, `agent_type` 붙음 |
| `agent_id` 모양 | 17자 hex | UUID |
| 파일 쓰기 | `Write`의 `tool_input.file_path` | **Bash로 씀**(`printf … > codex.txt`). 경로를 알 수 없으므로 감시기에 맡김 |
| 세션마다 hook 넣기 | `--settings '<json>'` | `-c 'hooks.<Event>=[…]'` + 신뢰(`--dangerously-bypass-hook-trust` 또는 `/hooks`에서 승인) |

- **권한 대기 이벤트는 P0에서 받지 못했습니다.** 시험한 명령이 허용 경로라 질문 없이 실행됐습니다. Claude의 대화형 TUI에서 후속으로 확인한 순서는 §8에 기록했습니다.
- **Gemini CLI·Antigravity**: Gemini CLI는 무료 티어가 끝나 이 계정에서 도구 호출 이벤트를 받지 못했고, 후속 CLI `agy` 1.2.2의 `--help`에는 hooks와 ACP 옵션이 없습니다. hook으로 상태를 받을 수 없어 gf는 지원하지 않습니다(Settings → AGENTS에도 없음). 다만 0.3.x에서 연결해 `~/.gemini/settings.json`에 남은 gf hook이 있으면 AGENTS에 "old gf hook" 줄이 나타나고 Remove로 지울 수 있습니다(`provider::LEGACY`, 제거 전용). `agy`가 hooks를 지원하면 이름 표(`Provider`) 한 줄로 추가합니다.
- **브리지 오버헤드**: release 바이너리 340 KB. 842바이트 이벤트를 200번씩 보낸 평균입니다(이 Mac, 프로세스 시작 포함).

  | 경우 | 1회 |
  |---|---|
  | `/usr/bin/true` (기준) | 1.5 ms |
  | 브리지, gf 밖(환경 변수 없음) | 3.4~5.1 ms |
  | 브리지, gf가 꺼짐(소켓 없음) | 3.4 ms |
  | 브리지, gf가 받는 중 | 2.8 ms |
  | `sh -c` 조건문 + 브리지 | 3.5~7.6 ms |

  목표(10ms 미만)를 만족합니다. 셸 조건문은 이득이 없어 쓰지 않습니다(§6).

## 8. P1 결과 (2026-12-05)

- 셸을 띄울 때 `GF_AGENT_SOCKET`(이 gf의 소켓)과 `GF_TERMINAL_ID`(셸 id)를 넣습니다. 소켓 이름은 `gf-<pid>-<임의 64비트>.sock`(Windows는 `\\.\pipe\gf-agent-<pid>-<임의 64비트>`)이라 다른 사용자가 미리 만들어 둘 수 없습니다. 폴더는 사용자 전용입니다: macOS는 사용자별 임시 폴더, Linux는 `$XDG_RUNTIME_DIR`, 없으면 gf 데이터 폴더의 `run/`(공유 `/tmp`는 쓰지 않음). gf는 그 폴더를 0700으로 만들거나 맞추고, 맞출 수 없으면 소켓을 열지 않습니다. Windows는 첫 인스턴스로만 pipe를 만들어 이미 있는 이름이면 실패합니다. gf는 시작할 때 소켓을 열고(`app/agents.rs`의 구독), 연 뒤에 띄운 셸에만 `GF_AGENT_SOCKET`을 넣습니다. 이벤트는 그 id의 셸에 넘깁니다. 다른 gf나 gf 밖에서 온 이벤트, 모르는 제공자는 버립니다. 로그에는 이벤트 종류만 남깁니다.
- 셸이 프롬프트로 돌아오면(에이전트가 죽었어도) 에이전트 상태를 지웁니다. `SessionEnd`에서도 지웁니다. 같은 셸에서 세션 id가 바뀌면(`/clear`, 다른 에이전트) 새 세션으로 바꿉니다.
- 설치: `[ Install ]` → 확인 → 앱 옆의 `gf-agent-hook`을 데이터 폴더 `bin/`에 복사(임시 파일 → 이름 바꾸기) → 설정 파일에 절대 경로로 넣음. hook은 셸(sh, Windows의 Git Bash, cmd, PowerShell)이 실행하므로 Windows 경로는 `/`로 바꾸고(모든 셸이 읽고 sh가 이스케이프로 보지 않음), sh가 나누거나 펼칠 글자(공백, `$` 등)가 있을 때만 따옴표로 감쌉니다(PowerShell은 따옴표 문자열을 실행하지 않음). Windows에서 공백이 든 경로는 먼저 8.3 짧은 이름으로 바꿔 따옴표가 필요 없게 합니다(§3.3). 처음 바꿀 때의 파일을 `<파일>.gf-backup`으로 남기고, 새 파일은 같은 폴더의 임시 파일(처음부터 0600)에 쓴 뒤 원래 파일의 권한을 주고 이름을 바꿔 통째로 교체합니다. 백업도 같은 권한을 받습니다. 설정 파일이 심볼릭 링크(dotfiles)면 링크가 가리키는 파일을 고치고 링크는 그대로 둡니다. 링크 대상을 읽을 수 없으면 고치지 않습니다. 이전에 넣은 gf 항목은 지우고 다시 넣습니다. `[ Remove ]`는 gf 항목만 지우고, 비게 된 목록·`hooks` 키도 지웁니다.
- 배포: `package-macos.sh`·`package-windows.ps1`가 `gf-agent-hook`을 함께 빌드해 `gf` 옆에 둡니다. 개발 빌드는 `cargo build -p gf-agent`로 따로 만들어야 하고, 없으면 설치가 그 이유를 보여 줍니다.
- 테스트는 사용자 홈을 읽지도 쓰지도 않습니다(`agents::Home`이 `cfg(test)`에서 비어 있고, UI 테스트는 임시 홈을 줌). UI 스윕이 `[ Install ]`을 눌러도 개발자의 설정은 바뀌지 않습니다.
- **Claude 권한 대기**: macOS에서 Claude Code 2.1.337을 실제 TUI로 실행하고, 로컬 테스트 서버가 `Write` 도구 호출을 돌려주도록 했습니다. `PreToolUse` → `PermissionRequest` → 약 6초 뒤 `Notification(permission_prompt)` 순서였습니다. 승인하면 `PostToolUse`와 `Stop`이 왔습니다. `PermissionRequest`에는 도구와 입력이 있고, `Notification`에는 도구 정보가 없습니다. 캡처 입력은 `crates/gf-agent/tests/fixtures/claude-permission/`에 두었습니다. 테스트에서는 앞선 `PreToolUse`가 빠져도 알림이 이미 받은 요청의 도구명을 보존하는지 확인합니다. 같은 조건에서 `No` 또는 Esc로 닫았을 때는 도구 종료나 `Stop` hook이 오지 않았습니다. 두 경우 모두 Claude의 JSONL 대화 기록에 실행 전 사용자 거절이 남았습니다. gf는 권한 요청이 표시되는 동안 해당 파일의 끝 256 KiB를 400ms 간격으로 확인하고, 같은 세션·프롬프트의 구조화된 거절 항목을 찾으면 대기 표시를 해제합니다. 기록 형식이 다르거나 파일을 쓸 수 없는 경우에는 후속 hook으로 상태가 갱신됩니다. gf는 대화 기록을 복사하거나 로그에 남기지 않습니다.
- **Codex 권한 대기**: macOS의 Codex CLI 0.174.0 TUI에 로컬 테스트 응답으로 권한이 필요한 명령을 요청했습니다. `PreToolUse` → `PermissionRequest`가 오고 Ctrl+C로 취소하면 `Interrupt`가 왔습니다. `crates/gf-agent/tests/fixtures/codex-permission/`의 입력을 재생해 취소 시 대기 표시가 해제되는지 검증합니다. Settings의 Codex 행은 `config.toml`과 같은 폴더의 `hooks.json` 양쪽에서 gf hook이 발견되면 추가 파일을 표시합니다. gf가 터미널의 실행 프로그램을 확인할 수 있으면 그 CLI와 제공자 이름이 다른 hook은 표시 상태에 반영하지 않습니다.
- **전송 제한 확인**: 읽지 않는 테스트 수신기에 4 MiB 이벤트를 보내면 타임아웃으로 끝나는지 검증합니다. macOS에서 842바이트 이벤트를 로컬 수신기에 보낸 시간은 release 빌드의 프로세스 시작을 포함해 평균 2.47ms였습니다. 기존 설치본과 번갈아 각 100회 측정했고, 기존 설치본은 평균 2.32ms였습니다.

2026-12-06에 macOS 앱을 임시 설정과 저장소로 실행해 화면에서 확인했습니다. 실제 Claude Code 2.1.337에서 **No**와 **Esc**로 각각 쓰기 요청을 거절하자 WORKTREES와 탭의 `?`가 사라지고 터미널 제목이 프롬프트 대기로 돌아왔습니다. 두 파일 모두 생성되지 않았습니다.
터미널 연동만 남긴 빌드에서도 Claude Code를 내장 터미널에서 직접 실행해 WORKTREES의 대기 → 작업 중 → 권한 대기 표시와 Esc 거절 후 대기 복귀를 확인했습니다.

공개 `PermissionDenied` hook은 자동 모드의 분류기가 도구를 거절할 때만 실행됩니다. [Claude Code hooks 문서](https://code.claude.com/docs/en/hooks#permissiondenied)

macOS에서 `x86_64-pc-windows-msvc` 타깃으로 앱과 테스트를 포함한 워크스페이스 전체를 교차 검사했습니다. Windows 패키지의 내장 터미널에서 직접 실행한 CLI의 hook이 named pipe를 거쳐 WORKTREES까지 도달하는 실기 검증은 남아 있습니다.

WORKTREES 카드(P1 이후 추가): 셸마다 "보이지 않을 때 턴이 끝남"(`done`)을 따로 들고, 앱이 메시지마다 모든 탭의 셸 에이전트를 모아 각 탭의 WORKTREES에 넘깁니다(`App::refresh_agent_cards` → `worktrees::State::set_agents`, 바뀌었을 때만 카드 배정을 다시 계산). `view()`는 미리 계산한 배정만 읽습니다.

## 9. 마지막 턴이 바꾼 것

### 9.1 철회한 P2

변경 파일에 `◆`를 붙이고 `a`로 걸러 보던 기능은 뺐습니다. 에이전트가 일하는 동안 감시기가 보고하는 경로를 따로 모으는 비용에 비해 쓸모가 작았습니다. 워크트리 카드의 에이전트 상태(§8)는 그대로입니다.

### 9.2 턴 스냅샷

카드에는 `N uncommitted`만 있어서 에이전트가 이번 턴에 바꾼 것과 그 전부터 있던 사용자 변경을 나눌 수 없었습니다. Codex 앱 리뷰 창의 "last turn" 범위와 같은 것을, 감시기를 쓰지 않고 턴마다 git 호출 몇 번으로 만듭니다.

- **시작**: 메인 에이전트가 받아들인 프롬프트(`Session::prompts`가 늘었을 때. 서브 에이전트 것과, 늦게 도착해 세션이 버린 것은 아님)에서 셸의 턴 번호를 올리고(`terminal::State::begin_turn`), 에이전트 폴더를 담은 작업 트리 전체를 백그라운드에서 tree 객체로 남깁니다(`Repository::snapshot_tree`, GIX_MIGRATION.md §2). 이 폴더는 턴에 고정되어, 에이전트가 턴 중에 다른 워크트리로 옮겨도 끝 스냅샷은 같은 트리에서 찍습니다.
- **끝**: 카드 상태가 작업 중·권한 대기에서 대기·완료로 바뀌면(`app/agents.rs`의 `turns_ended`: `Stop`, 조용한 턴 종료, 중단 모두) 같은 방법으로 한 번 더 남깁니다. 결과는 턴 번호와 함께 돌아오고, 그 사이 새 프롬프트가 왔으면 버립니다. 한 턴이 두 번 끝날 수 있어서(조용해서 끝난 것으로 본 뒤 재개하고 `Stop`) 끝 스냅샷마다 순번을 붙이고, 늦게 돌아온 이전 순번은 버립니다.
- **범위**: 스냅샷은 에이전트 폴더가 하위 폴더여도 그 작업 트리의 최상위에서 찍고, 미추적 파일 크기 검사도 트리 전체를 봅니다(`git add --all`은 어디서 실행해도 트리 전체를 담습니다). 에이전트 폴더가 탭의 저장소가 아닌 곳(서브모듈, 중첩 저장소)이면 tree가 탭 저장소에 없으므로 스냅샷을 만들지 않습니다.
- **보기**: 두 tree가 있고 서로 다르면 카드의 에이전트(`AgentCard::turn`)가 그것을 들고 있고, 툴팁에 `v: view what its last turn changed`가 붙습니다. 카드에서 `v`나 메뉴의 "view agent's last turn"이 `DiffSource::Turn`(`git diff <tree> <tree>`, 라벨 `claude · last turn`, 양쪽 `Before`/`After`)을 커밋 diff 자리에 엽니다. 변경이 없는 턴에는 항목이 나오지 않습니다. 양쪽이 커밋이 아니라 tree라서 파일 메뉴에 blame과 file history는 없고, view file은 있습니다.
- **한계**: 한 워크트리에서 사용자가 에이전트와 동시에 고친 파일은 턴의 변경에 섞입니다. 미추적 파일이 많거나 크면 스냅샷을 만들지 않습니다. 시작 스냅샷은 hook을 받은 뒤 백그라운드에서 찍고 hook은 gf를 기다리지 않으므로, 스냅샷이 오래 걸리는 큰 저장소에서는 에이전트의 첫 편집이 시작 tree에 먼저 들어가 턴의 변경에서 빠질 수 있습니다. 막으려면 프롬프트 hook이 스냅샷을 기다리게 하거나(에이전트가 그만큼 늦게 시작) 이전 턴의 끝 tree와 비교해야 합니다(그 사이 사용자 변경이 섞임). 아직 둘 다 하지 않았습니다. 스냅샷 blob은 참조가 없어 `git gc`가 정리합니다. 이벤트 내용과 마찬가지로 tree id는 메모리에만 둡니다.

## 10. GitHub Copilot CLI (2026-12-08, macOS, Copilot CLI 1.0.118~1.0.122)

픽스처: `crates/gf-agent/tests/fixtures/hooks/copilot/`, `copilot-permission/`. 두 번의 `copilot -p` 실행(파일 쓰기와 서브 에이전트)과 가상 터미널로 띄운 TUI에서 받은 입력을 합쳤고, 경로는 `/work/repo`, `/Users/me`로 바꿨습니다.

- **이벤트 이름과 필드**: `copilot help hooks` 기준으로 Claude Code 이벤트 이름(`PreToolUse`, `Stop` …)으로 등록하면 Copilot 이벤트에 맞춰 실행되고, 입력도 Claude Code 필드(`hook_event_name`, `session_id`, `tool_name`, `tool_input`, `agent_id`)로 옵니다. 도구 이름도 Claude 이름으로 바뀝니다(`bash` → `Bash`, `apply_patch` → `Edit`, `task` → `Agent`). 그래서 제공자 표 한 줄(`provider::COPILOT`)로 추가했습니다.
- **예외 필드**: `PermissionRequest`·`SubagentStart`는 Claude 이름으로 등록해도 camelCase(`sessionId`, `toolName`)로 오고 `hook_event_name`이 없습니다. `Notification`은 `hook_event_name`은 있지만 `sessionId`가 camelCase입니다. 파서는 `session_id`가 없으면 `sessionId`를 읽고, `agent_id`·`agent_type`·`notification_type`도 camelCase를 함께 읽습니다. 이벤트 이름이 없는 두 이벤트는 설치하지 않습니다.
- **권한 대기**: `PermissionRequest`는 `--allow-all-tools`로 자동 승인되는 도구에도 옵니다. 그대로 쓰면 편집마다 `?`가 깜빡이고 숨은 셸에 "안 본 출력"이 남으므로, 실제로 물어볼 때만 오는 `Notification(permission_prompt)`을 씁니다. 이 알림에는 도구가 없어서, 앞선 `PreToolUse`의 도구(`Bash touch x`)를 보여 줍니다. TUI 순서: `PreToolUse` → `PermissionRequest` → `Notification`, 승인하면 `PostToolUse`와 `Stop`.
- **Esc 취소**: hook이 오지 않습니다(`Stop`도 없음). 세션 기록 `$COPILOT_HOME/session-state/<session>/events.jsonl`에 `abort`, `permission.completed`(`result.kind: "cancelled"`), `assistant.turn_end`가 남습니다. 승인은 `"approved"`입니다. gf는 알림을 받은 동안 Claude와 같은 방식(끝 256 KiB, 400ms 간격)으로 이 파일을 확인하고, 마지막 `permission.requested`가 거절(`cancelled`이나 `denied`로 시작하는 kind)로 끝났고 그 `permission.completed`의 `timestamp`가 알림을 받은 시각 이후이면 대기 표시를 해제합니다(`app/permission_watch.rs`). 알림에는 요청 id가 없고 요청이 기록되기 전에 올 수 있어서, 알림 전에 끝난 이전 요청의 거절은 무시합니다. 그 밖의 kind(`approved`, 세션 승인 등)는 다음 hook까지 상태를 그대로 둡니다. 알림에는 기록 경로가 없어 gf가 아는 `COPILOT_HOME`으로 경로를 만듭니다.
- **서브 에이전트**: 서브 에이전트는 자기 id를 `session_id`로 쓰는 별도 세션처럼 보고합니다(`agent_id`가 같고 `parent_agent_id`가 부모 세션). 파서는 이 경우 세션을 부모로 바꾸고, 터미널은 서브 에이전트 이벤트를 세션 id와 관계없이 셸의 에이전트에 붙입니다(중첩 서브 에이전트). 서브 에이전트는 `SubagentStart` 대신 자기 `UserPromptSubmit`으로 시작을 알리고, 끝날 때 자기 `Stop`과 부모 세션의 `SubagentStop`(`last_assistant_message`)을 보냅니다. 서브 에이전트의 `Stop`은 메인 턴을 끝내지 않습니다.
- **설치**: 사용자 설정(`~/.copilot/settings.json`)은 Copilot이 직접 고쳐 쓰는 파일이라 건드리지 않습니다. Copilot이 모든 저장소에서 읽는 hook 폴더에 gf 전용 파일 `hooks/gf.json`을 씁니다(`{"version": 1, "hooks": {"<Event>": [{"type": "command", "command": …}]}}`, `install::Format::HookFile`). Copilot은 `matcher`를 정규식으로 읽으므로 넣지 않습니다(없으면 모든 도구). 사용자 폴더의 hook은 폴더 신뢰 없이 실행됩니다. Remove는 gf 항목을 지우고, 남는 것이 없으면 파일을 지웁니다. 백업은 만들지 않습니다.
- **중복**: Copilot은 저장소의 `.claude/settings.json` hook도 읽지만 사용자 `~/.claude/settings.json`은 읽지 않습니다. gf의 Claude hook은 사용자 설정에 들어가므로 Copilot에서 두 번 오지 않습니다.
- **Settings → AGENTS 정리**: 제공자별 안내(Codex `/hooks` 신뢰)와 "다른 파일에도 gf hook이 있음" 경고를 UI의 `key == "codex"` 분기에서 `install::Target::after_install`·`also_loaded`로 옮겼습니다. 확인 다이얼로그는 gf 전용 파일이면 "설정을 건드리지 않음, Remove는 파일 삭제"로 안내합니다.
- **남은 확인**: TUI에서 "No"로 거절했을 때의 `result.kind`, Windows(PowerShell로 hook 실행)에서의 실기 검증.

## 11. 세션 타이틀과 이어가기 (2026-12-22, macOS)

**타이틀.** 에이전트가 터미널 타이틀(OSC 0/2)로 알리는 작업 이름을 씁니다. 대화 기록 파일의 타이틀은 형식이 비공개라 gf 밖에서 실행한 세션에만 씁니다(아래 "외부 세션"). `gf_agent::title::task`가 상태 기호와 프로젝트 이름을 떼고, 작업 이름이 아니면 버립니다(그동안 앞 타이틀을 유지).

| 에이전트 | 프롬프트 전 | 작업 중 | 완료 후 |
|---|---|---|---|
| Claude Code 2.1.355 | `✳ Claude Code` | `◐ Git rebase explained` | `✳ Git rebase explained` |
| Codex 0.179.0 | `gf` | `⠧ <프롬프트 앞부분>... \| gf` | `Explain git rebase \| gf` |
| Copilot CLI | `GitHub Copilot` | 미확인 | 미확인 |

Codex의 `[ ! ] Action Required`는 실행 파일 안의 문자열로만 확인했습니다.

**기록.** 메인 에이전트가 프롬프트를 받으면 제공자, 세션 ID, 타이틀, 처음 본 `cwd`, 대화 기록 경로, 시각을 데이터 폴더의 `agent-sessions.json`에 남깁니다(최근 200개). 시작만 하고 프롬프트가 없던 세션은 남기지 않습니다. 타이틀이 오기 전에는 첫 프롬프트의 첫 줄을 이름으로 쓰지만 메모리에만 두며, 파일에는 이름 없이 저장합니다. Codex는 요약 전에 프롬프트 앞부분을 타이틀로 보내므로 그동안은 그 값이 파일에 들어갑니다. 읽기와 쓰기는 UI 스레드 밖에서 하고, 대화 기록 파일이 없어진 세션은 읽을 때 뺍니다. 작업 이름은 에이전트가 셸을 잡고 있을 때 온 타이틀만 받습니다(프롬프트로 돌아온 셸도 타이틀을 정합니다).

**파일 쓰기.** gf를 여러 개 띄워도 같은 파일을 쓰므로, 목록 전체가 아니라 이 gf가 바꾼 것(`history::Change`)만 씁니다. `agent-sessions.lock`을 잠그고 파일을 다시 읽어 바꾼 것을 적용한 뒤 통째로 바꿔 씁니다. 형식이 맞지 않는 파일은 `agent-sessions.unreadable-<시각>.json`으로 옮겨 두고 새로 쓰며, 읽지 못한 파일(I/O 오류)은 그대로 두고 다음에 쓸 때 다시 시도합니다.

**외부 세션.** 다른 터미널이나 에이전트의 데스크톱 앱에서 실행한 세션도 같은 메뉴에 최근순으로 나오고, 시각 앞에 `external`이 붙습니다(`gf_agent::outside`). 에이전트의 대화 기록 파일을 읽기만 하며, 연결된 에이전트만 찾습니다.

| 에이전트 | 파일 | `cwd` | 타이틀 |
|---|---|---|---|
| Claude Code | `projects/<cwd의 영숫자 외 문자를 -로 바꾼 이름>/<id>.jsonl` | 각 줄의 `cwd` 중 폴더 이름과 맞는 것(`--resume`이 그 폴더에서만 찾음) | 끝 128 KiB의 `custom-title`, `ai-title` |
| Codex | `sessions/<년>/<월>/<일>/rollout-<시각>-<id>.jsonl` | 첫 줄 | `session_index.jsonl` |
| Copilot | `session-state/<id>/`의 `workspace.yaml`, `events.jsonl` | `workspace.yaml` | `workspace.yaml`의 `name` |

- 형식은 2026-12-22에 macOS의 실제 파일로 확인했습니다. 비공개 형식이라 바뀔 수 있으므로, 예상과 다른 파일은 목록에서 뺍니다. 타이틀이 없으면 첫 프롬프트의 첫 줄을 쓰고 디스크에는 남기지 않습니다. gf 기록에 있는 세션도 함께 찾아, 이름 없이 저장된 것은 여기서 찾은 이름을 메모리에만 채우고 마지막 사용 시각도 맞춥니다.
- 프롬프트가 없던 세션, 서브 에이전트, 프로그램이 실행한 세션(`claude -p`, `codex exec`)은 뺍니다.
- 앱 시작 뒤, 연결된 에이전트나 워크트리가 바뀔 때, gf 창이 포커스를 받을 때 UI 스레드 밖에서 찾습니다. Claude는 폴더마다 최근 30개, Codex와 Copilot은 전체에서 최근 500개까지 찾습니다. 뺀 세션과 gf 기록에 있는 세션은 이 개수에 넣지 않으며, 대신 살펴보는 파일을 폴더마다 500개, 전체 2000개로 제한합니다. 바뀌지 않은 Claude·Codex 파일은 다시 읽지 않습니다.
- 이어간 뒤 gf에서 첫 프롬프트를 보내면 위의 기록에 들어가고 `external` 표시가 없어집니다. `external`은 "gf 기록에 없다"는 뜻이라, 이 기록이 생기기 전이나 200개에서 밀려난 세션은 gf에서 실행했어도 이렇게 나옵니다.

**이어가기.** 세션은 `cwd`를 담은 가장 깊은 워크트리 카드에 속하고, 연결된 에이전트의 것만 보입니다.

- 연결된 에이전트가 하나면 `✦ claude`는 지금처럼 바로 시작하고, 기록이 있을 때 옆에 `▾`가 생깁니다. 여럿이면 `✦ agent ▾` 메뉴에 함께 나옵니다. `r`이나 카드 메뉴의 `agent sessions…`도 같은 메뉴를 엽니다. 최근 10개를 보이고, 지우면 더 오래된 세션이 올라옵니다.
- 줄 끝의 `×`(키보드는 고른 줄에서 `⌘⌫`)는 그 세션을 gf 목록에서 뺍니다. 외부 세션으로 다시 나오지 않게 `agent-sessions.json`의 `hidden`에 ID를 남기고(최근 1000개), gf에서 다시 프롬프트를 받으면 지웁니다. 에이전트의 대화는 지우지 않으므로 `Confirm::change`로 묻고 다시 묻지 않게 할 수 있습니다. 뺀 뒤에는 남은 목록을 같은 자리에 다시 보입니다.
- 고르면 새 셸을 세션의 `cwd`에서 열고(없어졌으면 워크트리) `claude --resume <id>`, `codex resume <id>`, `copilot --resume=<id>`를 입력합니다. Claude는 세션을 폴더별로 찾으므로 `cwd`가 중요합니다. gf 셸에서 아직 실행 중이거나, 이어가기를 입력했지만 셸 시작 파일이 도느라 에이전트가 아직 안 떴으면(15초까지) 그 셸을 보여 줍니다. gf 밖에서 실행 중인지는 알 수 없습니다. 그래서 gf 밖에서 쓴 지 10분이 안 된 세션은 먼저 `Confirm::change`로 묻습니다. gf 기록에 있는 세션도 대화 기록 파일이 gf가 마지막으로 본 시각(`seen`: 프롬프트, 응답 끝, 셸을 떠남)보다 10초 넘게 뒤에 바뀌었으면 밖에서 쓴 것으로 봅니다.
- ID는 셸에 입력되므로 영문, 숫자, `-`, `_`만 받습니다(`provider::valid_session`).
- Claude와 Codex는 이어간 뒤에도 세션 ID가 같은 것을 확인했습니다. Copilot은 확인하지 않았습니다.

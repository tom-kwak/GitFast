//! Runs the real `gf-agent-hook` binary the way an agent runs a hook.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use gf_agent::call::{Call, Reply, Tool};
use gf_agent::transport::{self, Envelope, Incoming, Listener, SOCKET_ENV, TERMINAL_ENV};

const PAYLOAD: &[u8] = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Write"}"#;

fn envelope(incoming: Incoming) -> Envelope {
    match incoming {
        Incoming::Event(envelope) => envelope,
        Incoming::Call(call, _) => panic!("{call:?}"),
    }
}

fn run_hook(env: &[(&str, &std::ffi::OsStr)]) -> Output {
    run_bridge(env!("CARGO_BIN_EXE_gf-agent-hook").as_ref(), "claude", env)
}

fn run_bridge(bridge: &Path, provider: &str, env: &[(&str, &std::ffi::OsStr)]) -> Output {
    let mut command = Command::new(bridge);
    command
        .arg(provider)
        .env_remove(SOCKET_ENV)
        .env_remove(TERMINAL_ENV)
        .env_remove("CLAUDE_JOB_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("spawn hook");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(PAYLOAD)
        .expect("write stdin");
    child.wait_with_output().expect("hook output")
}

fn assert_silent_success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stdout.is_empty() && output.stderr.is_empty(),
        "{output:?}"
    );
}

#[test]
fn outside_gf_the_hook_does_nothing() {
    assert_silent_success(&run_hook(&[]));
}

#[test]
fn with_gf_gone_the_hook_still_succeeds_at_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let gone = transport::endpoint(dir.path(), u32::MAX - 1);
    let start = Instant::now();
    assert_silent_success(&run_hook(&[(SOCKET_ENV, gone.as_os_str())]));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn inside_gf_the_event_reaches_gf_with_its_shell() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = transport::endpoint(dir.path(), u32::MAX - 2);
    let mut listener = Listener::bind(&path).expect("bind");
    let hook = tokio::task::spawn_blocking(move || {
        run_hook(&[
            (SOCKET_ENV, path.as_os_str()),
            (TERMINAL_ENV, "t-7".as_ref()),
        ])
    });
    let got = tokio::time::timeout(Duration::from_secs(10), listener.next())
        .await
        .expect("in time")
        .map(envelope)
        .expect("event");
    assert_silent_success(&hook.await.expect("hook task"));
    assert_eq!(got.provider, "claude");
    assert_eq!(got.terminal.as_deref(), Some("t-7"));
    assert_eq!(got.payload, PAYLOAD);
}

/// Codex's background server outlives the gf whose shell started it, and
/// its hooks keep naming that gf.
#[tokio::test]
async fn a_shared_servers_event_reaches_the_gf_that_runs_now() {
    let data = tempfile::tempdir().expect("tempdir");
    let bin = data.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    let source = Path::new(env!("CARGO_BIN_EXE_gf-agent-hook"));
    let bridge = bin.join(source.file_name().expect("name"));
    std::fs::copy(source, &bridge).expect("place the bridge");

    let run = data.path().join("run");
    let gone = transport::endpoint(&run, u32::MAX - 3);
    let live = transport::endpoint(&run, u32::MAX - 4);
    let mut listener = Listener::bind(&live).expect("bind");
    let dir = transport::published_dir(data.path());
    let _running = transport::publish(&dir, 2, &live).expect("publish");
    // One ended without taking its files away; one runs but refuses.
    let end_badly = || {
        std::fs::write(dir.join("1"), gone.to_string_lossy().as_bytes()).expect("endpoint");
        std::fs::write(dir.join("1.lock"), "").expect("lock");
    };
    end_badly();
    let busy = transport::publish(&dir, 3, &transport::endpoint(&run, 3)).expect("publish");
    assert!(!dir.join("1").exists(), "cleared as another gf starts");
    end_badly();

    let hook = |provider: &'static str, endpoint: &Path| {
        let (bridge, endpoint) = (bridge.clone(), endpoint.to_owned());
        tokio::task::spawn_blocking(move || {
            let env = [
                (SOCKET_ENV, endpoint.as_os_str()),
                (TERMINAL_ENV, "1".as_ref()),
            ];
            assert_silent_success(&run_bridge(&bridge, provider, &env));
        })
    };
    hook("codex", &gone).await.expect("hook");
    let got = tokio::time::timeout(Duration::from_secs(10), listener.next())
        .await
        .expect("in time")
        .map(envelope)
        .expect("event");
    assert_eq!((got.provider.as_str(), got.terminal), ("codex", None));
    assert!(!dir.join("1").exists() && !dir.join("1.lock").exists());
    assert!(dir.join("2").exists() && dir.join("3").exists());
    drop(busy);
    assert!(!dir.join("3").exists() && !dir.join("3.lock").exists());

    // The gf it names is told once, with the shell; an agent that runs its
    // own hooks reaches only the gf it names.
    hook("claude", &gone).await.expect("hook");
    hook("codex", &live).await.expect("hook");
    let got = tokio::time::timeout(Duration::from_secs(10), listener.next())
        .await
        .expect("in time")
        .map(envelope)
        .expect("event");
    assert_eq!(
        (got.provider.as_str(), got.terminal.as_deref()),
        ("codex", Some("1"))
    );
    let more = tokio::time::timeout(Duration::from_millis(200), listener.next()).await;
    assert!(more.is_err(), "{more:?}");
}

/// `agy --server` runs hooks in a background server, which has no terminal
/// but the environment of the shell that started it.
#[cfg(unix)]
#[tokio::test]
async fn an_event_from_outside_any_terminal_reaches_no_shell() {
    let dir = tempfile::tempdir().expect("tempdir");
    let endpoint = transport::endpoint(dir.path(), u32::MAX - 6);
    let mut listener = Listener::bind(&endpoint).expect("bind");
    for provider in ["antigravity", "copilot"] {
        // A session of its own has no terminal.
        let status = tokio::process::Command::new("perl")
            .args(["-MPOSIX", "-e", "setsid(); exec @ARGV or die"])
            .args([env!("CARGO_BIN_EXE_gf-agent-hook"), provider])
            .env(SOCKET_ENV, &endpoint)
            .env(TERMINAL_ENV, "1")
            .stdin(std::process::Stdio::null())
            .status()
            .await
            .expect("perl");
        assert!(status.success());
    }
    let got = tokio::time::timeout(Duration::from_secs(10), listener.next())
        .await
        .expect("in time")
        .expect("event");
    let Incoming::Event(got) = got else {
        panic!("an event");
    };
    assert_eq!(got.provider, "copilot", "the other one asks for a terminal");
}

/// `claude --bg` runs under a supervisor that keeps the environment of the
/// shell it was first started from.
#[tokio::test]
async fn a_background_sessions_event_reaches_no_shell() {
    let dir = tempfile::tempdir().expect("tempdir");
    let endpoint = transport::endpoint(dir.path(), u32::MAX - 5);
    let mut listener = Listener::bind(&endpoint).expect("bind");
    let hook = |terminal: &'static str, job: &'static str| {
        let endpoint = endpoint.clone();
        tokio::task::spawn_blocking(move || {
            assert_silent_success(&run_hook(&[
                (SOCKET_ENV, endpoint.as_os_str()),
                (TERMINAL_ENV, terminal.as_ref()),
                ("CLAUDE_JOB_DIR", job.as_ref()),
            ]));
        })
    };
    hook("1", "/home/me/.claude/jobs/03942d25")
        .await
        .expect("hook");
    hook("2", "").await.expect("hook");
    let got = tokio::time::timeout(Duration::from_secs(10), listener.next())
        .await
        .expect("in time")
        .map(envelope)
        .expect("event");
    assert_eq!(
        got.terminal.as_deref(),
        Some("2"),
        "only the one in a shell"
    );
}

/// Runs `gf-agent-mcp` with `messages` on its stdin, one per line, and
/// returns what it answers.
fn run_server(
    server: &Path,
    provider: &str,
    env: &[(&str, &std::ffi::OsStr)],
    messages: &[serde_json::Value],
) -> Vec<serde_json::Value> {
    let mut command = Command::new(server);
    command
        .arg(provider)
        .env_remove(SOCKET_ENV)
        .env_remove(TERMINAL_ENV)
        .env_remove("CLAUDE_JOB_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    for (key, value) in env {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("spawn server");
    let mut stdin = child.stdin.take().expect("stdin");
    for message in messages {
        writeln!(stdin, "{message}").expect("write stdin");
    }
    drop(stdin);
    let output = child.wait_with_output().expect("server output");
    assert!(output.status.success(), "ends with its input: {output:?}");
    String::from_utf8(output.stdout)
        .expect("UTF-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .collect()
}

fn list_tools() -> serde_json::Value {
    serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
}

fn list_agents(meta: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "list_agents", "arguments": {}, "_meta": meta},
    })
}

/// Answers the next call with `reply`.
async fn answer_call(listener: &mut Listener, reply: Reply) -> Call {
    let got = tokio::time::timeout(Duration::from_secs(10), listener.next()).await;
    let Ok(Some(Incoming::Call(call, replier))) = got else {
        panic!("no call: {got:?}");
    };
    replier.reply(reply);
    call
}

#[test]
fn outside_gf_the_server_has_no_tools() {
    let server = Path::new(env!("CARGO_BIN_EXE_gf-agent-mcp"));
    let messages = [list_tools(), list_agents(serde_json::json!({}))];
    let answers = run_server(server, "claude", &[], &messages);
    assert_eq!(answers[0]["result"]["tools"], serde_json::json!([]));
    assert_eq!(answers[1]["result"]["isError"], true);
}

#[tokio::test]
async fn a_tool_call_reaches_gf_and_its_reply_the_agent() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = transport::endpoint(dir.path(), u32::MAX - 6);
    let mut listener = Listener::bind(&path).expect("bind");
    let agent = tokio::task::spawn_blocking(move || {
        run_server(
            Path::new(env!("CARGO_BIN_EXE_gf-agent-mcp")),
            "claude",
            &[(SOCKET_ENV, path.as_os_str()), (TERMINAL_ENV, "7".as_ref())],
            &[
                list_tools(),
                list_agents(serde_json::json!({"claudecode/toolUseId": "t1"})),
            ],
        )
    });
    let call = answer_call(&mut listener, Reply::Done("안녕\n".into())).await;
    assert_eq!(call.tool, Tool::ListAgents);
    assert_eq!(call.caller.terminal.as_deref(), Some("7"));
    assert_eq!(call.caller.call.as_deref(), Some("t1"));
    let answers = agent.await.expect("agent");
    assert_eq!(
        answers[0]["result"]["tools"].as_array().map(Vec::len),
        Some(gf_agent::mcp::TOOLS.len())
    );
    assert_eq!(answers[1]["result"]["content"][0]["text"], "안녕\n");
}

/// The gf named by the environment of Codex's background server may not be
/// the one whose shell the session is in.
#[tokio::test]
async fn a_shared_servers_call_finds_the_gf_that_has_the_session() {
    let data = tempfile::tempdir().expect("tempdir");
    let bin = data.path().join("bin");
    std::fs::create_dir(&bin).expect("bin");
    let source = Path::new(env!("CARGO_BIN_EXE_gf-agent-mcp"));
    let server = bin.join(source.file_name().expect("name"));
    std::fs::copy(source, &server).expect("place the server");
    let run = data.path().join("run");
    let dir = transport::published_dir(data.path());
    let other = transport::endpoint(&run, u32::MAX - 7);
    let mut elsewhere = Listener::bind(&other).expect("bind");
    let _elsewhere = transport::publish(&dir, 1, &other).expect("publish");
    let own = transport::endpoint(&run, u32::MAX - 8);
    let mut here = Listener::bind(&own).expect("bind");
    let _here = transport::publish(&dir, 2, &own).expect("publish");

    let agent = tokio::task::spawn_blocking(move || {
        let meta = serde_json::json!({"sessionId": "s", "threadId": "s", "callId": "c"});
        let env = [
            (SOCKET_ENV, other.as_os_str()),
            (TERMINAL_ENV, "1".as_ref()),
        ];
        run_server(&server, "codex", &env, &[list_agents(meta)])
    });
    // Asked in any order.
    let ((), call) = tokio::join!(
        async {
            let next = tokio::time::timeout(Duration::from_secs(1), elsewhere.next()).await;
            if let Ok(Some(Incoming::Call(_, replier))) = next {
                replier.reply(Reply::NotHere);
            }
        },
        answer_call(&mut here, Reply::Done("read".into())),
    );
    assert_eq!(
        (call.caller.session.as_deref(), call.caller.terminal),
        (Some("s"), None)
    );
    let answers = agent.await.expect("agent");
    assert_eq!(answers[0]["result"]["content"][0]["text"], "read");
}

/// Codex set up by one gf and run in the terminal of another (gf Dev).
#[tokio::test]
async fn a_shared_servers_call_reaches_the_gf_of_its_shell() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = transport::endpoint(dir.path(), u32::MAX - 9);
    let mut listener = Listener::bind(&path).expect("bind");
    let agent = tokio::task::spawn_blocking(move || {
        let meta = serde_json::json!({"sessionId": "s", "threadId": "s", "callId": "c"});
        run_server(
            Path::new(env!("CARGO_BIN_EXE_gf-agent-mcp")),
            "codex",
            &[(SOCKET_ENV, path.as_os_str())],
            &[list_tools(), list_agents(meta)],
        )
    });
    let call = answer_call(&mut listener, Reply::Done("read".into())).await;
    assert_eq!(call.caller.session.as_deref(), Some("s"));
    let answers = agent.await.expect("agent");
    let tools = answers[0]["result"]["tools"].as_array().map(Vec::len);
    assert_eq!(tools, Some(gf_agent::mcp::TOOLS.len()));
    assert_eq!(answers[1]["result"]["content"][0]["text"], "read");
}

/// Runs the bridge as the status line that `place` puts into Claude Code's
/// settings, the way the agent does.
#[cfg(unix)]
fn draw_line(before: &str, endpoint: Option<&Path>) -> Output {
    use gf_agent::{install, provider, status_line};
    let home = tempfile::tempdir().expect("home");
    let target = install::target(&provider::CLAUDE, home.path(), |_| None).expect("target");
    std::fs::create_dir_all(target.home()).expect("dir");
    let settings = serde_json::json!({"statusLine": {"type": "command", "command": before}});
    std::fs::write(&target.file, settings.to_string()).expect("settings");
    let bridge = Path::new(env!("CARGO_BIN_EXE_gf-agent-hook"));
    status_line::place(&target, bridge).expect("place");
    let text = std::fs::read_to_string(&target.file).expect("settings");
    let settings: serde_json::Value = serde_json::from_str(&text).expect("json");
    let mut command = Command::new("/bin/sh");
    command
        .args([
            "-c",
            settings["statusLine"]["command"].as_str().expect("command"),
        ])
        .env(
            "LINE",
            settings["statusLine"]["command"].as_str().expect("command"),
        )
        .env_remove(SOCKET_ENV)
        .env_remove("GF_STATUS_LINES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(endpoint) = endpoint {
        command.env(SOCKET_ENV, endpoint);
    }
    let mut child = command.spawn().expect("spawn");
    let mut input = child.stdin.take().expect("stdin");
    input.write_all(STATUS).expect("write");
    drop(input);
    child.wait_with_output().expect("output")
}

#[cfg(unix)]
const STATUS: &[u8] =
    br#"{"cwd":"/w","rate_limits":{"five_hour":{"used_percentage":39,"resets_at":9}}}"#;

#[cfg(unix)]
#[test]
fn a_status_line_shows_what_it_did_before_gf() {
    // Its input, output, errors and exit code; gf is gone, or never was.
    let before = "printf '%s|' \"it's $(cat)\"; echo oops >&2; exit 3";
    let dir = tempfile::tempdir().expect("tempdir");
    let gone = transport::endpoint(dir.path(), u32::MAX - 20);
    for endpoint in [None, Some(&*gone)] {
        let output = draw_line(before, endpoint);
        let shown = format!("it's {}|", String::from_utf8_lossy(STATUS));
        assert_eq!(String::from_utf8_lossy(&output.stdout), shown);
        assert_eq!(output.stderr, b"oops\n");
        assert_eq!(output.status.code(), Some(3));
    }
    // One that does not read its input.
    assert_eq!(draw_line("echo hi", None).stdout, b"hi\n");
}

#[cfg(unix)]
#[test]
fn a_status_line_that_runs_gf_again_ends() {
    let start = Instant::now();
    let output = draw_line("echo once; /bin/sh -c \"$LINE\"", None);
    assert_eq!(output.stdout, b"once\n");
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[cfg(unix)]
#[tokio::test]
async fn a_status_line_tells_gf_the_limits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = transport::endpoint(dir.path(), u32::MAX - 21);
    let mut listener = Listener::bind(&path).expect("bind");
    let line = tokio::task::spawn_blocking(move || draw_line("echo hi", Some(&path)));
    let got = tokio::time::timeout(Duration::from_secs(10), listener.next())
        .await
        .expect("in time")
        .map(envelope)
        .expect("limits");
    assert_eq!(line.await.expect("line").stdout, b"hi\n");
    assert_eq!(got.provider, format!("claude{}", transport::LIMITS));
    let told = gf_agent::limits::told("claude", &got.payload, 1);
    let Some((_, gf_agent::limits::Told::Limits(limits))) = told else {
        panic!("{told:?}");
    };
    assert_eq!(limits.windows[0].name, "5h");
}

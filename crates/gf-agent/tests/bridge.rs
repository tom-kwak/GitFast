//! Runs the real `gf-agent-hook` binary the way an agent runs a hook.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use gf_agent::transport::{self, Listener, SOCKET_ENV, TERMINAL_ENV};

const PAYLOAD: &[u8] = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Write"}"#;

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
        .expect("event");
    assert_eq!(
        got.terminal.as_deref(),
        Some("2"),
        "only the one in a shell"
    );
}

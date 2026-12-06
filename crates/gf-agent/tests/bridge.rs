//! Runs the real `gf-agent-hook` binary the way an agent runs a hook.

use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

use gf_agent::transport::{self, Listener, SOCKET_ENV, TERMINAL_ENV};

const PAYLOAD: &[u8] = br#"{"session_id":"s","hook_event_name":"PreToolUse","tool_name":"Write"}"#;

fn run_hook(env: &[(&str, &std::ffi::OsStr)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gf-agent-hook"));
    command
        .arg("claude")
        .env_remove(SOCKET_ENV)
        .env_remove(TERMINAL_ENV)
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

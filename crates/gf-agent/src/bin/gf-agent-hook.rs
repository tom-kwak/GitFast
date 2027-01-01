//! The hook gf installs into AI coding agents: `gf-agent-hook <provider>`.
//!
//! It forwards the hook's JSON from stdin to the gf whose shell started the
//! agent, and does nothing outside gf. An agent whose sessions share a
//! background server (Codex) runs its hooks there, with the environment of
//! whatever shell started the server: its events go to every running gf,
//! which drops those of sessions not in its shells. A session in the
//! background (`claude --bg`, `agy --server`) is in no shell: its events go
//! nowhere. It
//! always exits 0 and prints nothing, because an agent reads a hook's exit
//! code and output as instructions (exit 2 blocks a tool call).
//!
//! As `gf-agent-hook <provider> --status-line [<command>]` it stands before
//! the agent's status line ([`gf_agent::status_line`]): it passes on the
//! limits of the plan, and is that command for the agent otherwise, with its
//! output and exit code.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use gf_agent::transport::{self, Envelope, LIMITS, MAX_EVENT, SOCKET_ENV, TERMINAL_ENV};
use gf_agent::{limits, provider, status_line};

/// The commands the bridges above this one run as a status line.
const LINES_ENV: &str = "GF_STATUS_LINES";

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    if let (Some(provider), Some(status_line::ARGUMENT)) =
        (arguments.next(), arguments.next().as_deref())
    {
        return draw_line(&provider, arguments.next().as_deref());
    }
    forward();
    ExitCode::SUCCESS
}

fn forward() {
    // Before reading: the agent runs its hooks one after another, so their
    // start times keep the events' order.
    let sent = transport::now();
    let mut payload = Vec::new();
    // Read everything even when not forwarding, so the agent never writes
    // into a closed pipe.
    let read = io::stdin()
        .take(MAX_EVENT as u64 + 1)
        .read_to_end(&mut payload);
    if read.is_err() || payload.len() > MAX_EVENT {
        let _ = io::copy(&mut io::stdin(), &mut io::sink());
        return;
    }
    let Some(provider) = std::env::args().nth(1).filter(|p| Envelope::valid_name(p)) else {
        return;
    };
    let known = provider::find(&provider);
    // The shell named here only started the background sessions' supervisor.
    if known
        .and_then(|p| p.background_env)
        .and_then(std::env::var_os)
        .is_some_and(|v| !v.is_empty())
    {
        return;
    }
    if known.is_some_and(|p| p.needs_terminal) && !in_terminal() {
        return;
    }
    let endpoint = std::env::var_os(SOCKET_ENV).map(PathBuf::from);
    let published = known
        .filter(|p| p.shared_server)
        .and_then(|_| transport::published_beside(&std::env::current_exe().ok()?));
    if endpoint.is_none() && published.is_none() {
        return;
    }
    let terminal = std::env::var(TERMINAL_ENV)
        .ok()
        .filter(|t| Envelope::valid_name(t));
    let mut envelope = Envelope {
        provider,
        terminal,
        sent: Some(sent),
        payload,
    };
    // Not told twice below; one too slow to take it in time may have it. A
    // gf that is gone is tried again there, so that its file goes too.
    let told = endpoint.filter(|endpoint| {
        transport::send(endpoint, &envelope)
            .map_or_else(|e| e.kind() == io::ErrorKind::TimedOut, |()| true)
    });
    if let Some(dir) = published {
        // The shell's number means nothing to another gf.
        envelope.terminal = None;
        transport::send_published(&dir, told.as_deref(), &envelope);
    }
}

/// Passes the limits in the input on to gf, and runs the command in `word`
/// with the same input.
fn draw_line(provider: &str, word: Option<&str>) -> ExitCode {
    let mut payload = Vec::new();
    let _ = io::stdin().read_to_end(&mut payload);
    let above = std::env::var(LINES_ENV).ok();
    // An app that runs the bridge was itself run by one: that one told.
    if above.is_none() {
        tell_limits(provider, &payload);
    }
    let Some(command) = word
        .and_then(status_line::unpacked)
        .filter(|_| transport::runs_shell_lines())
    else {
        return ExitCode::SUCCESS;
    };
    // Two apps can each have found the other's command and run it.
    let mut hash = DefaultHasher::new();
    command.hash(&mut hash);
    let mark = format!("{:016x}", hash.finish());
    let above = above.unwrap_or_default();
    if above.contains(&mark) {
        return ExitCode::SUCCESS;
    }
    let run = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .env(LINES_ENV, above + &mark)
        .stdin(Stdio::piped())
        .spawn();
    let Ok(mut run) = run else {
        return ExitCode::FAILURE;
    };
    if let Some(mut input) = run.stdin.take() {
        // One that does not read it closes its end.
        let _ = input.write_all(&payload);
    }
    let code = run.wait().ok().and_then(|status| status.code());
    ExitCode::from(code.and_then(|code| u8::try_from(code).ok()).unwrap_or(1))
}

fn tell_limits(provider: &str, payload: &[u8]) {
    let Some(endpoint) = std::env::var_os(SOCKET_ENV).map(PathBuf::from) else {
        return;
    };
    let Some(payload) = limits::told_part(provider, payload) else {
        return;
    };
    let envelope = Envelope {
        provider: format!("{provider}{LIMITS}"),
        // They are the account's, whatever shell tells them.
        terminal: None,
        sent: Some(transport::now()),
        payload,
    };
    let _ = transport::send(&endpoint, &envelope);
}

/// Whether this process has a terminal: what a background server runs has
/// none. Taken to be so where the system does not tell.
fn in_terminal() -> bool {
    !cfg!(unix) || std::fs::File::open("/dev/tty").is_ok()
}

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

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::ExitCode;

use gf_agent::provider;
use gf_agent::transport::{self, Envelope, MAX_EVENT, SOCKET_ENV, TERMINAL_ENV};

fn main() -> ExitCode {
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
        .and_then(|_| published_beside_bridge());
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

/// Whether this process has a terminal: what a background server runs has
/// none. Taken to be so where the system does not tell.
fn in_terminal() -> bool {
    !cfg!(unix) || std::fs::File::open("/dev/tty").is_ok()
}

/// Where running gfs publish their sockets: this file is
/// `<data>/bin/gf-agent-hook`.
fn published_beside_bridge() -> Option<PathBuf> {
    let bridge = std::env::current_exe().ok()?;
    let dir = transport::published_dir(bridge.parent()?.parent()?);
    dir.is_dir().then_some(dir)
}

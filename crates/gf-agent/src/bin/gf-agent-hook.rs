//! The hook gf installs into AI coding agents: `gf-agent-hook <provider>`.
//!
//! It forwards the hook's JSON from stdin to the gf whose shell started the
//! agent, and does nothing outside gf. It always exits 0 and prints nothing,
//! because an agent reads a hook's exit code and output as instructions
//! (exit 2 blocks a tool call).

use std::io::{self, Read};
use std::process::ExitCode;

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
    let Some(endpoint) = std::env::var_os(SOCKET_ENV) else {
        return;
    };
    let Some(provider) = std::env::args().nth(1).filter(|p| Envelope::valid_name(p)) else {
        return;
    };
    let terminal = std::env::var(TERMINAL_ENV)
        .ok()
        .filter(|t| Envelope::valid_name(t));
    let _ = transport::send(
        endpoint.as_ref(),
        &Envelope {
            provider,
            terminal,
            sent: Some(sent),
            payload,
        },
    );
}

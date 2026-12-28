//! The MCP server gf registers with AI coding agents: `gf-agent-mcp
//! <provider>`. It hands the calls of the agent's tools to gf over the
//! socket `gf-agent-hook` uses, and has no tools outside gf.
//!
//! An agent whose sessions share a background server (Codex) starts it there,
//! with the environment of whatever shell started that server: each running
//! gf is asked whether the session is in one of its shells.
//!
//! It is a program of its own, not a mode of the hook: it runs for as long
//! as the agent does, and Windows does not replace a running program, which
//! would hold back updates of the hook.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use gf_agent::call::{Call, Reply};
use gf_agent::mcp::Server;
use gf_agent::provider;
use gf_agent::transport::{self, Envelope, SOCKET_ENV, TERMINAL_ENV};

fn main() -> ExitCode {
    let Some(provider) = std::env::args().nth(1).as_deref().and_then(provider::find) else {
        eprintln!("usage: gf-agent-mcp <claude|codex|copilot|antigravity>");
        return ExitCode::from(2);
    };
    let server = Server {
        provider,
        terminal: std::env::var(TERMINAL_ENV)
            .ok()
            .filter(|t| Envelope::valid_name(t)),
    };
    let mut out = io::stdout().lock();
    // Until the agent closes its end.
    for line in io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let answer = server.answer(
            &line,
            || !endpoints(&server).is_empty(),
            |c| ask(&server, c),
        );
        if let Some(answer) = answer
            && writeln!(out, "{answer}")
                .and_then(|()| out.flush())
                .is_err()
        {
            break;
        }
    }
    ExitCode::SUCCESS
}

/// The gfs the agent may run in.
fn endpoints(server: &Server) -> Vec<PathBuf> {
    // A session in the background is in no shell; its environment is that of
    // the shell that started its supervisor.
    let background = server.provider.background_env.and_then(std::env::var_os);
    if background.is_some_and(|v| !v.is_empty()) {
        return Vec::new();
    }
    let own = std::env::var_os(SOCKET_ENV).map(PathBuf::from);
    if server.provider.shared_server {
        // As the hook does: the gf of its own shell may be another one than
        // the gf that registered this server, and is not published here.
        let published = std::env::current_exe()
            .ok()
            .and_then(|program| transport::published_beside(&program))
            .map(|dir| transport::published_endpoints(&dir))
            .unwrap_or_default();
        let others = published.into_iter().filter(|p| Some(p) != own.as_ref());
        return own.iter().cloned().chain(others).collect();
    }
    own.filter(|_| server.terminal.is_some())
        .into_iter()
        .collect()
}

fn ask(server: &Server, call: &Call) -> Reply {
    let mut slow = false;
    for endpoint in endpoints(server) {
        match transport::call(&endpoint, call) {
            Ok(Reply::NotHere) => {}
            Ok(reply) => return reply,
            // One that ended without taking its file away refuses at once.
            Err(error) => slow |= error.kind() == io::ErrorKind::TimedOut,
        }
    }
    if slow {
        Reply::Refused(
            "gf did not answer in time. It may have taken the call: do not repeat it now.".into(),
        )
    } else {
        Reply::NotHere
    }
}

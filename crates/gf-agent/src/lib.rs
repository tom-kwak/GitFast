//! AI coding agent integration (docs/AI_INTEGRATION.md).
//!
//! Agents such as Claude Code, Codex, GitHub Copilot CLI and Antigravity CLI run
//! hooks on their events. gf installs `gf-agent-hook` as that hook; it forwards each event
//! over a local socket ([`transport`]) to the gf that started the terminal,
//! which reads it ([`event`]) into what the agent is doing ([`session`]).
//! Sessions are remembered ([`history`]) by the title the agent gives them
//! ([`title`]), to be continued later, and those started elsewhere are found
//! in the agents' own files ([`outside`]).

pub mod event;
pub mod history;
pub mod install;
pub mod outside;
pub mod provider;
pub mod session;
pub mod title;
pub mod transport;

pub use event::{AgentEvent, EventKind, SubagentRef, Tool};
pub use provider::Provider;
pub use session::{Activity, Ask, MAX_STEPS, Session, Subagent};

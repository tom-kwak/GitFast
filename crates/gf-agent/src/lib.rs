//! AI coding agent integration (docs/AI_INTEGRATION.md).
//!
//! Agents such as Claude Code, Codex, GitHub Copilot CLI and Antigravity CLI run
//! hooks on their events. gf installs `gf-agent-hook` as that hook; it forwards each event
//! over a local socket ([`transport`]) to the gf that started the terminal,
//! which reads it ([`event`]) into what the agent is doing ([`session`]).
//! Sessions are remembered ([`history`]) by the title the agent gives them
//! ([`title`]), to be continued later, and those started elsewhere are found
//! in the agents' own files ([`outside`]). Those files also tell how long a
//! session worked and what it cost ([`usage`]). How much of a plan's limits is
//! left is read from what the agents tell, or asked for ([`limits`],
//! [`status_line`]).
//!
//! A session may be started with a role ([`role`]), and with a model and an
//! effort that another agent chose ([`model`]).
//!
//! `gf-agent-mcp` is the way back: an MCP server through which the agents ask
//! gf ([`call`]) to pass messages between them ([`mail`]).

pub mod call;
pub mod event;
pub mod guide;
pub mod history;
pub mod install;
pub mod limits;
pub mod mail;
pub mod mcp;
pub mod model;
pub mod outside;
pub mod provider;
pub mod register;
pub mod role;
pub mod session;
pub mod status_line;
pub mod title;
pub mod transport;
pub mod usage;

pub use event::{Abort, AgentEvent, EventKind, Failure, SubagentRef, Tool};
pub use provider::Provider;
pub use session::{Activity, Ask, MAX_STEPS, Session, Subagent};

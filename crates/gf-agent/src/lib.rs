//! AI coding agent integration (docs/AI_INTEGRATION.md).
//!
//! Agents such as Claude Code, Codex and Gemini CLI run hooks on their
//! events. gf installs `gf-agent-hook` as that hook; it forwards each event
//! over a local socket ([`transport`]) to the gf that started the terminal.

pub mod transport;

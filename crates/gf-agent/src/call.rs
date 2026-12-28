//! What an agent asks gf for through `gf-agent-mcp`, and gf's reply
//! (docs/AI_INTEGRATION.md §12). [`crate::transport`] carries both over the
//! socket the hook events come in on.

use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

/// Who asks. gf finds its shell from this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Caller {
    /// The provider key the server was registered with.
    pub provider: String,
    /// The gf shell the agent runs in; `None` for one whose environment
    /// does not tell (`Provider::shared_server`).
    pub terminal: Option<String>,
    /// Its session, when the agent says so with each call. With a shell,
    /// the session has to run there.
    pub session: Option<String>,
    /// The id of the tool call, the same as in the agent's hooks.
    pub call: Option<String>,
    /// The agent said that a subagent asks.
    pub subagent: bool,
}

/// What it asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tool {
    ListAgents,
    SendMessage {
        to: String,
        text: String,
        reply_to: Option<u64>,
        /// Stop the turn that agent is on for it.
        // An agent that is open may still run the server of an older gf.
        #[serde(default)]
        interrupt: bool,
    },
    /// Start another agent in the tree of a branch, made when there is none.
    StartAgent {
        branch: String,
        /// As the caller names it: `codex`.
        agent: String,
        task: String,
        /// The branch a new one starts from; the caller's own when `None`.
        from: Option<String>,
        /// The name of a role ([`crate::role`]).
        role: Option<String>,
        /// As its CLI names it ([`crate::model`]); the user's own setting
        /// when `None`, as for `effort`.
        model: Option<String>,
        effort: Option<String>,
    },
    /// End an agent that the caller started.
    StopAgent {
        /// Its address.
        agent: String,
    },
    /// Tell which of these branches would conflict when merged.
    CheckMerge {
        branches: Vec<String>,
        /// What they are to be merged into; the caller's own when `None`.
        into: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub caller: Caller,
    pub tool: Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Reply {
    /// The tool's result.
    Done(String),
    /// Why not, in words for the agent.
    Refused(String),
    /// The agent runs in none of this gf's shells: another gf may have it.
    NotHere,
}

/// Where a reply goes. gf's messages are cloned, a reply is given once: the
/// first one counts. Dropping it unanswered ends the call.
#[derive(Debug, Clone)]
pub struct Replier(Arc<Mutex<Option<oneshot::Sender<Reply>>>>);

impl Replier {
    /// A replier, and where its reply arrives.
    pub fn new() -> (Self, oneshot::Receiver<Reply>) {
        let (sender, receiver) = oneshot::channel();
        (Self(Arc::new(Mutex::new(Some(sender)))), receiver)
    }

    pub fn reply(&self, reply: Reply) {
        let sender = self.0.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(sender) = sender {
            // The agent may have given up waiting.
            let _ = sender.send(reply);
        }
    }
}

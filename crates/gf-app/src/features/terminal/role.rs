//! The role of the agent in a shell: whose it is, as agents come and go in
//! the same shell (docs/AI_INTEGRATION.md §13).

use std::time::Instant;

use gf_agent::role::Assigned;

/// A role gf has to type to its agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unsent {
    pub text: String,
    pub since: Instant,
    /// The user was told that the agent has not taken it.
    pub told: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    /// The provider key of the agent started with it.
    agent: &'static str,
    assigned: Assigned,
    /// The agent has it as a message of its conversation, so another session
    /// (`/clear`) does not have it. Else it is the program's: every session
    /// there has it.
    as_message: bool,
    /// What gf has still to type.
    unsent: Option<Unsent>,
    /// The session that has it, once the agent named one.
    session: Option<String>,
    /// The agent was seen at work in the shell.
    ran: bool,
    /// The shell went back to its prompt since.
    left: bool,
}

impl Role {
    /// Of an agent about to start. `as_message`: gf gives it in a prompt;
    /// `unsent`: that gf has still to type.
    pub fn new(
        agent: &'static str,
        assigned: Assigned,
        as_message: bool,
        unsent: Option<String>,
    ) -> Self {
        Self {
            agent,
            assigned,
            as_message,
            unsent: unsent.map(|text| Unsent {
                text,
                since: Instant::now(),
                told: false,
            }),
            session: None,
            ran: false,
            left: false,
        }
    }

    pub(super) fn is_for(&self, agent: &str) -> bool {
        self.agent == agent
    }

    /// The agent's program holds the shell.
    pub(super) fn runs(&mut self, agent: &str) {
        self.ran |= self.agent == agent;
    }

    /// The shell is at its prompt: an agent started there by hand later has
    /// no role. A program of the shell's startup files may come and go before
    /// ours does.
    pub(super) fn at_shell(&mut self) {
        self.left |= self.ran;
    }

    /// An event of the agent `session`, in the shell this role is of.
    pub(super) fn heard(&mut self, agent: &str, session: &str) {
        if self.agent != agent {
            return;
        }
        self.ran = true;
        match &self.session {
            // Suspended (Ctrl+Z) and back.
            Some(own) if own == session => self.left = false,
            _ if self.left => {}
            // A new session of the same program.
            Some(_) if self.as_message => {}
            _ => self.session = Some(session.to_owned()),
        }
    }

    /// Whether the agent `agent` in `session` (`None`: not named yet) has it.
    fn holds(&self, agent: &str, session: Option<&str>) -> bool {
        self.agent == agent
            && match (&self.session, session) {
                (Some(own), Some(other)) => own == other,
                _ => !self.left,
            }
    }

    /// What the agent's card says of it.
    pub(super) fn label(&self, agent: &str, session: Option<&str>) -> Option<String> {
        self.holds(agent, session).then(|| {
            let name = self.assigned.label();
            if self.unsent.is_some() {
                format!("{name} · not given yet")
            } else {
                name.to_owned()
            }
        })
    }

    /// The role to remember with `session`.
    pub(super) fn of_session(&self, agent: &str, session: &str) -> Option<&Assigned> {
        (self.agent == agent && self.session.as_deref() == Some(session)).then_some(&self.assigned)
    }

    pub(super) fn name(&self) -> &str {
        self.assigned.label()
    }

    pub(super) fn unsent(&self) -> Option<&Unsent> {
        self.unsent.as_ref()
    }

    pub(super) fn sent(&mut self) {
        self.unsent = None;
    }

    pub(super) fn tell(&mut self) {
        if let Some(unsent) = &mut self.unsent {
            unsent.told = true;
        }
    }

    /// Its agent ended before gf could type it.
    pub(super) fn missed(&self) -> bool {
        self.left && self.unsent.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(as_message: bool) -> Role {
        Role::new("claude", Assigned::written("x"), as_message, None)
    }

    #[test]
    fn a_role_of_the_program_goes_on_in_a_new_session() {
        let mut role = role(false);
        assert_eq!(role.label("claude", None).as_deref(), Some("custom role"));
        assert_eq!(role.label("codex", None), None);
        role.heard("claude", "a");
        role.heard("claude", "b");
        assert!(role.of_session("claude", "b").is_some());
        assert_eq!(role.label("claude", Some("a")), None);
    }

    #[test]
    fn a_typed_role_stays_with_its_conversation() {
        let mut role = role(true);
        role.heard("claude", "a");
        role.heard("claude", "b");
        assert!(role.of_session("claude", "a").is_some());
        assert_eq!(role.label("claude", Some("b")), None);
    }

    #[test]
    fn a_role_not_typed_in_time_is_missed() {
        let text = Some("<gf-role>x</gf-role>".to_owned());
        let mut role = Role::new("antigravity", Assigned::written("x"), true, text);
        assert_eq!(
            role.label("antigravity", None).as_deref(),
            Some("custom role · not given yet")
        );
        role.at_shell();
        assert!(!role.missed(), "the agent has not started yet");
        role.runs("antigravity");
        role.at_shell();
        assert!(role.missed());
        role.sent();
        assert!(!role.missed());
    }

    #[test]
    fn an_agent_started_by_hand_afterwards_has_none() {
        let mut role = role(false);
        // The startup files of the shell.
        role.at_shell();
        role.runs("claude");
        role.heard("claude", "a");
        role.at_shell();
        role.runs("claude");
        assert_eq!(role.label("claude", None), None);
        role.heard("claude", "b");
        assert_eq!(role.label("claude", Some("b")), None);
        // `fg`: the same one is back.
        assert!(role.label("claude", Some("a")).is_some());
        role.heard("claude", "a");
        assert!(role.label("claude", None).is_some());
    }
}

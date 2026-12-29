//! What one agent in one shell is doing, built from its events.

use std::time::Instant;

use crate::event::{Abort, AgentEvent, EventKind, Tool};
use crate::provider::Provider;

/// Subagents kept per session; the oldest finished ones go first.
const MAX_SUBAGENTS: usize = 32;

/// Tool calls of subagents remembered ([`Session::is_subagents_call`]).
const MAX_SUBAGENT_CALLS: usize = 32;

/// The main agent's latest tool calls kept per turn ([`Session::steps`]).
pub const MAX_STEPS: usize = 5;

/// What the agent is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activity {
    /// Working on a prompt.
    Working,
    /// Waiting for the user's answer.
    Asking(Ask),
    /// Done with its turn; waiting for a prompt.
    Waiting,
    /// The session ended.
    Ended,
}

/// What an agent waits for the user to answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// Whether it may run this tool.
    Tool(String),
    /// A question of its own, or what a dialog says.
    Question(String),
}

impl Ask {
    /// The tool or the question.
    pub fn text(&self) -> &str {
        match self {
            Self::Tool(text) | Self::Question(text) => text,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Subagent {
    pub id: String,
    pub kind: Option<String>,
    pub running: bool,
    /// The tool it runs now.
    pub tool: Option<String>,
    /// What it answered when it stopped.
    pub message: Option<String>,
}

/// One agent session.
#[derive(Debug, Clone)]
pub struct Session {
    pub provider: &'static Provider,
    pub id: String,
    pub activity: Activity,
    /// The main agent's running tool.
    pub tool: Option<String>,
    /// What it said at the end of its last turn, or the error that ended it
    /// ([`Self::failed`]).
    pub message: Option<String>,
    /// Its last turn failed.
    pub failed: bool,
    /// What the user asked last. A prompt they did not write (a background
    /// task that ended) leaves it.
    pub prompt: Option<String>,
    pub subagents: Vec<Subagent>,
    /// When the activity last changed.
    pub since: Instant,
    /// The folder it works in, from its last event that said.
    pub cwd: Option<std::path::PathBuf>,
    /// The main agent's latest tool calls in its current or last turn,
    /// oldest first (at most [`MAX_STEPS`]): how the turn went, at a glance.
    steps: std::collections::VecDeque<String>,
    /// How many tool calls the main agent made in that turn.
    step_count: usize,
    /// Between the main agent's prompt and the end of its turn. Subagents
    /// can go on after it (in the background).
    in_turn: bool,
    /// The turn waits for what runs in the background
    /// ([`EventKind::TurnPaused`]).
    paused: bool,
    /// Its hooks said that it is at its prompt with nothing open: it
    /// answered, or just started. Not so when the user cut it short, nor
    /// when gf only took it for stopped ([`Self::interrupted`]): a dialog
    /// may be open then.
    settled: bool,
    /// Its hooks said that its last turn is over, however that ended, or that
    /// it just started ([`Self::said_over`]).
    said_over: bool,
    /// See [`Self::left_running`].
    left_running: Vec<String>,
    /// The latest tool calls its subagents made.
    subagent_calls: std::collections::VecDeque<String>,
    /// When the last turn boundary (prompt, end of turn, session start or
    /// end) was sent: an event sent before it arrived late and is dropped.
    boundary: Option<u64>,
    /// How many prompts the main agent took in.
    prompts: u64,
    /// When it took in the last one.
    prompted: Option<Instant>,
}

impl Session {
    /// A session from its first event seen (it may have started before gf
    /// listened, so any event starts one).
    pub fn new(provider: &'static Provider, event: &AgentEvent, now: Instant) -> Self {
        let mut session = Self {
            provider,
            id: event.session.clone(),
            activity: Activity::Waiting,
            tool: None,
            message: None,
            failed: false,
            prompt: None,
            subagents: Vec::new(),
            since: now,
            cwd: None,
            steps: std::collections::VecDeque::new(),
            step_count: 0,
            in_turn: false,
            paused: false,
            settled: false,
            said_over: false,
            left_running: Vec::new(),
            subagent_calls: std::collections::VecDeque::new(),
            boundary: None,
            prompts: 0,
            prompted: None,
        };
        session.apply(event, now);
        session
    }

    /// How many prompts the main agent took in: a new one starts a turn,
    /// a late one it dropped does not count.
    pub fn prompts(&self) -> u64 {
        self.prompts
    }

    /// When the current or last turn began; `None` when gf did not see it.
    pub fn prompted(&self) -> Option<Instant> {
        self.prompted
    }

    /// Takes in an event of this session. Returns whether anything shown
    /// changed.
    pub fn apply(&mut self, event: &AgentEvent, now: Instant) -> bool {
        // gf reads the bridge's connections side by side, so a large event
        // (a tool's output) can arrive after the end of the turn it was in.
        if let (Some(sent), Some(boundary)) = (event.sent, self.boundary)
            && sent < boundary
        {
            return false;
        }
        if Self::is_boundary(event) {
            self.boundary = event.sent.or(self.boundary);
        }
        let before = self.activity.clone();
        if event.subagent.is_none() && Self::is_boundary(event) {
            self.left_running.clone_from(&event.background);
        }
        // It goes on by itself, with the prompt it had: not a new turn.
        let goes_on = self.paused
            && event.subagent.is_none()
            && event.kind == EventKind::PromptSubmitted
            && event.prompt == self.prompt;
        // Not by what comes in between: a prompt for the user may be a
        // subagent's.
        if event.kind == EventKind::SessionEnded {
            self.paused = false;
        } else if event.subagent.is_none() {
            match event.kind {
                EventKind::TurnPaused => self.paused = true,
                EventKind::PromptSubmitted
                | EventKind::TurnEnded { .. }
                | EventKind::TurnAborted(_) => self.paused = false,
                _ => {}
            }
        }
        if event.subagent.is_some()
            && let Some(call) = &event.call
            && !self.subagent_calls.contains(call)
        {
            if self.subagent_calls.len() == MAX_SUBAGENT_CALLS {
                self.subagent_calls.pop_front();
            }
            self.subagent_calls.push_back(call.clone());
        }
        if event.subagent.is_none()
            && let Some(cwd) = &event.cwd
        {
            self.cwd = Some(cwd.clone());
        }
        let changed = match (&event.kind, &event.subagent) {
            // The same session starting again mid-turn: Claude Code compacts
            // its context or resumes, and the turn goes on.
            (EventKind::SessionStarted, _)
                if self.activity != Activity::Ended
                    && (self.in_turn || self.running_subagents() > 0) =>
            {
                false
            }
            (EventKind::SessionStarted, _) => {
                self.subagents.clear();
                self.clear_steps();
                self.tool = None;
                self.in_turn = false;
                self.settled = true;
                self.said_over = true;
                self.set(Activity::Waiting)
            }
            // Copilot hands a subagent its task as a prompt.
            (EventKind::PromptSubmitted, Some(sub)) => {
                let s = self.subagent(&sub.id, sub.kind.as_deref());
                s.running = true;
                s.message = None;
                self.subagent_resumed()
            }
            (EventKind::PromptSubmitted, None) if goes_on => self.resume(),
            (EventKind::PromptSubmitted, None) => {
                self.prompts += 1;
                self.prompted = Some(now);
                self.subagents.retain(|s| s.running);
                self.clear_steps();
                self.message = None;
                self.failed = false;
                if event.prompt.is_some() {
                    self.prompt.clone_from(&event.prompt);
                }
                self.in_turn = true;
                self.settled = false;
                self.said_over = false;
                self.set(Activity::Working)
            }
            (EventKind::ToolStarted(tool), Some(sub)) => {
                let s = self.subagent(&sub.id, sub.kind.as_deref());
                s.running = true;
                s.tool = Some(tool.summary.clone());
                self.subagent_resumed()
            }
            (EventKind::ToolStarted(tool), None) => {
                self.tool = Some(tool.summary.clone());
                self.step(&tool.summary);
                self.resume()
            }
            (EventKind::ToolFinished(_) | EventKind::ToolFailed(_), Some(sub)) => {
                self.subagent(&sub.id, sub.kind.as_deref()).tool = None;
                self.subagent_resumed()
            }
            (EventKind::ToolFinished(_) | EventKind::ToolFailed(_), None) => {
                self.tool = None;
                self.resume()
            }
            (EventKind::PermissionAsked(tool), _) => {
                // A later notice can omit the tool named by the request.
                if tool.is_none() && matches!(self.activity, Activity::Asking(_)) {
                    return false;
                }
                let ask = match tool.as_ref() {
                    Some(Tool {
                        question: Some(question),
                        ..
                    }) => Ask::Question(question.clone()),
                    Some(tool) => Ask::Tool(tool.summary.clone()),
                    None => Ask::Tool(self.tool.clone().unwrap_or_else(|| "a tool".to_owned())),
                };
                self.set(Activity::Asking(ask))
            }
            // Only within a turn: the events that go on with it tell that
            // the user answered, and nothing would at rest.
            (EventKind::InputAsked(message), _) => {
                // One told by a hook may be a notice of the prompt already
                // up; one the agent reports itself took its place.
                if !self.in_turn
                    || (matches!(self.activity, Activity::Asking(_))
                        && !self.provider.reports_status)
                {
                    return false;
                }
                let what = message.clone().unwrap_or_else(|| "your input".to_owned());
                self.set(Activity::Asking(Ask::Question(what)))
            }
            (EventKind::Answered, _) => {
                matches!(self.activity, Activity::Asking(_)) && self.subagent_resumed()
            }
            (EventKind::SubagentStarted, Some(sub)) => {
                let s = self.subagent(&sub.id, sub.kind.as_deref());
                s.running = true;
                self.subagent_resumed()
            }
            // Claude Code ends a helper of its own after a turn: one that
            // never started, of no kind.
            (EventKind::SubagentStopped { .. }, Some(sub))
                if sub.kind.is_none() && !self.subagents.iter().any(|s| s.id == sub.id) =>
            {
                false
            }
            (EventKind::SubagentStopped { message }, Some(sub)) => {
                let s = self.subagent(&sub.id, sub.kind.as_deref());
                s.running = false;
                s.tool = None;
                s.message = message.clone();
                // The last subagent of an ended turn was what kept it working.
                if !self.in_turn && self.running_subagents() == 0 {
                    self.set(Activity::Waiting);
                }
                true
            }
            (EventKind::SubagentStarted | EventKind::SubagentStopped { .. }, None) => false,
            // A subagent's own turn (Copilot): its SubagentStop follows.
            (
                EventKind::TurnEnded { .. } | EventKind::TurnAborted(_) | EventKind::TurnPaused,
                Some(_),
            ) => false,
            (EventKind::TurnPaused, None) => {
                self.tool = None;
                self.resume()
            }
            (EventKind::TurnEnded { message }, None) => {
                self.tool = None;
                // Told twice, the answer stays from the one that has it.
                if message.is_some() || self.in_turn {
                    self.message.clone_from(message);
                    self.failed = false;
                }
                self.in_turn = false;
                self.settled = true;
                self.said_over = true;
                // Subagents running in the background keep it working.
                self.set(self.after_turn())
            }
            (EventKind::TurnAborted(why), None) => {
                // The provider stops what ran in the background without a
                // SubagentStop of its own: none of it is running any more.
                self.tool = None;
                (self.failed, self.message) = match why {
                    Abort::Failed(failure) => {
                        let told = failure.text.as_ref().or(failure.kind.as_ref());
                        (true, told.cloned())
                    }
                    Abort::ByUser | Abort::Unknown => (false, None),
                };
                self.in_turn = false;
                self.settled = false;
                self.said_over = true;
                self.stop_subagents();
                self.set(Activity::Waiting)
            }
            (EventKind::SessionEnded, _) => {
                self.tool = None;
                self.in_turn = false;
                self.stop_subagents();
                self.set(Activity::Ended)
            }
        };
        if self.activity != before {
            self.since = now;
        }
        changed
    }

    /// Whether `event` opens or closes a turn of the main agent.
    fn is_boundary(event: &AgentEvent) -> bool {
        match event.kind {
            EventKind::SessionStarted | EventKind::SessionEnded => true,
            EventKind::PromptSubmitted
            | EventKind::TurnEnded { .. }
            | EventKind::TurnAborted(_) => event.subagent.is_none(),
            _ => false,
        }
    }

    /// Keeps asking what it asked `before` this event: it does not tell that
    /// the user answered (another tool or a subagent went on meanwhile).
    pub fn still_asks(&mut self, before: Ask, since: Instant) {
        self.activity = Activity::Asking(before);
        self.since = since;
    }

    /// Clears a permission wait when the provider records the user's rejection.
    pub fn permission_rejected(&mut self, now: Instant) -> bool {
        if !matches!(self.activity, Activity::Asking(_)) {
            return false;
        }
        self.tool = None;
        self.settled = false;
        self.said_over = false;
        self.since = now;
        self.set(Activity::Waiting)
    }

    /// Ends a turn the agent left without saying so: not every agent and
    /// version has a hook for an interrupt (Esc). Returns whether it was
    /// working.
    pub fn interrupted(&mut self, now: Instant) -> bool {
        if self.activity != Activity::Working {
            return false;
        }
        self.tool = None;
        self.in_turn = false;
        self.settled = false;
        self.said_over = false;
        self.stop_subagents();
        self.since = now;
        self.set(Activity::Waiting)
    }

    /// Whether a prompt can be typed into it without answering something
    /// else: its hooks said it is at rest, at its own prompt.
    pub fn takes_prompt(&self) -> bool {
        self.activity == Activity::Waiting && self.settled && !self.in_turn
    }

    /// Whether its hooks said that no turn of its own is open. Not so when gf
    /// only took it for stopped, as it was silent.
    pub fn said_over(&self) -> bool {
        self.said_over && !self.in_turn
    }

    /// What it had running in the background as its last turn ended, in its own
    /// words. gf is not told when that is done. Empty in a turn, and when
    /// the agent does not tell.
    pub fn left_running(&self) -> &[String] {
        if self.in_turn {
            &[]
        } else {
            &self.left_running
        }
    }

    /// Whether its own turn is over and only what it runs in the background
    /// goes on: it is at its prompt all the same.
    pub fn only_helpers_work(&self) -> bool {
        self.activity == Activity::Working && self.settled && !self.in_turn
    }

    /// Whether a subagent, not the main agent, made this tool call.
    pub fn is_subagents_call(&self, call: &str) -> bool {
        self.subagent_calls.iter().any(|c| c == call)
    }

    /// The name of the main agent's running tool (`Bash`), without what it
    /// acts on.
    pub fn tool_name(&self) -> Option<&str> {
        // Names have no spaces: see `Tool::summary`.
        self.tool.as_deref()?.split_whitespace().next()
    }

    /// Whether the turn is open (the agent's own tools or its prompt), as
    /// opposed to working on only because a subagent runs.
    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    /// The main agent's latest tool calls in its current or last turn,
    /// oldest first, and how many it made in all.
    pub fn steps(&self) -> (impl Iterator<Item = &str>, usize) {
        (self.steps.iter().map(String::as_str), self.step_count)
    }

    fn step(&mut self, summary: &str) {
        self.step_count += 1;
        if self.steps.len() == MAX_STEPS {
            self.steps.pop_front();
        }
        self.steps.push_back(summary.to_owned());
    }

    fn clear_steps(&mut self) {
        self.steps.clear();
        self.step_count = 0;
    }

    fn stop_subagents(&mut self) {
        for s in &mut self.subagents {
            s.running = false;
            s.tool = None;
        }
    }

    pub fn running_subagents(&self) -> usize {
        self.subagents.iter().filter(|s| s.running).count()
    }

    /// One line: what it does now.
    pub fn status(&self) -> String {
        match &self.activity {
            Activity::Working => self
                .tool
                .clone()
                .or_else(|| {
                    self.subagents
                        .iter()
                        .filter(|s| s.running)
                        .find_map(|s| s.tool.clone())
                })
                .unwrap_or_else(|| "working".to_owned()),
            Activity::Asking(Ask::Tool(tool)) => format!("asks to run {tool}"),
            Activity::Asking(Ask::Question(question)) => format!("asks: {question}"),
            Activity::Waiting => "waiting for a prompt".to_owned(),
            Activity::Ended => "ended".to_owned(),
        }
    }

    /// What the agent does when its turn has ended: it works on while a
    /// subagent runs.
    fn after_turn(&self) -> Activity {
        if self.running_subagents() > 0 {
            Activity::Working
        } else {
            Activity::Waiting
        }
    }

    fn set(&mut self, activity: Activity) -> bool {
        let changed = self.activity != activity;
        self.activity = activity;
        changed
    }

    /// The main agent ran a tool: it works (a permission prompt was
    /// answered, or its turn began before gf listened).
    fn resume(&mut self) -> bool {
        self.in_turn = true;
        self.settled = false;
        self.said_over = false;
        if matches!(self.activity, Activity::Asking(_) | Activity::Waiting) {
            self.set(Activity::Working);
        }
        true
    }

    /// A subagent started or ran a tool: a permission prompt was answered,
    /// but the main agent works only if its turn is still open. After the
    /// turn, a subagent that works on makes it work again even from Waiting
    /// (gf gave up on it after a long silence, see `interrupted`).
    fn subagent_resumed(&mut self) -> bool {
        if matches!(self.activity, Activity::Asking(_)) {
            let back = if self.in_turn {
                Activity::Working
            } else {
                self.after_turn()
            };
            self.set(back);
        } else if self.activity == Activity::Waiting && !self.in_turn {
            self.set(self.after_turn());
        }
        true
    }

    fn subagent(&mut self, id: &str, kind: Option<&str>) -> &mut Subagent {
        let i = match self.subagents.iter().position(|s| s.id == id) {
            Some(i) => i,
            None => {
                if self.subagents.len() >= MAX_SUBAGENTS
                    && let Some(old) = self.subagents.iter().position(|s| !s.running)
                {
                    self.subagents.remove(old);
                }
                self.subagents.push(Subagent {
                    id: id.to_owned(),
                    kind: None,
                    running: false,
                    tool: None,
                    message: None,
                });
                self.subagents.len() - 1
            }
        };
        let s = &mut self.subagents[i];
        if s.kind.is_none() {
            s.kind = kind.map(str::to_owned);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{SubagentRef, Tool};
    use crate::provider::CLAUDE;

    fn ev(kind: EventKind, sub: Option<&str>) -> AgentEvent {
        AgentEvent {
            session: "s".into(),
            subagent: sub.map(|id| SubagentRef {
                id: id.into(),
                kind: Some("explorer".into()),
            }),
            cwd: None,
            kind,
            prompt: None,
            messages: None,
            call: None,
            same_program: None,
            background: Vec::new(),
            sent: None,
        }
    }

    fn at(mut event: AgentEvent, sent: u64) -> AgentEvent {
        event.sent = Some(sent);
        event
    }

    fn tool(summary: &str) -> Tool {
        Tool {
            name: summary.split(' ').next().unwrap_or_default().into(),
            summary: summary.into(),
            files: Vec::new(),
            spawns: false,
            question: None,
        }
    }

    #[test]
    fn a_paused_turn_goes_on_after_a_prompt_for_the_user() {
        let agy = &crate::provider::ANTIGRAVITY;
        let now = Instant::now();
        let prompt = |text: &str| AgentEvent {
            prompt: Some(text.into()),
            ..ev(EventKind::PromptSubmitted, None)
        };
        let mut s = Session::new(agy, &prompt("fix it"), now);
        s.apply(
            &ev(EventKind::ToolStarted(tool("invoke_subagent x")), None),
            now,
        );
        s.apply(&ev(EventKind::SubagentStarted, Some("a")), now);
        s.apply(&ev(EventKind::TurnPaused, None), now);
        // The subagent's, but the agent reports it without saying whose.
        s.apply(
            &ev(EventKind::PermissionAsked(Some(tool("Bash x"))), None),
            now,
        );
        s.apply(&ev(EventKind::Answered, None), now);
        s.apply(&prompt("fix it"), now);
        assert_eq!((s.prompts(), s.steps().1), (1, 1), "the same turn");
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        s.apply(&prompt("fix it"), now);
        assert_eq!(s.prompts(), 2, "asked again");
    }

    #[test]
    fn a_turn_keeps_its_latest_steps_until_the_next_prompt() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        let steps = |s: &Session| {
            let (steps, count) = s.steps();
            (steps.map(str::to_owned).collect::<Vec<_>>(), count)
        };
        for i in 0..7 {
            s.apply(
                &ev(EventKind::ToolStarted(tool(&format!("Read {i}"))), None),
                now,
            );
        }
        // A subagent's tools are its own, not the main agent's steps.
        s.apply(&ev(EventKind::ToolStarted(tool("Grep x")), Some("a1")), now);
        let (kept, count) = steps(&s);
        assert_eq!(count, 7);
        assert_eq!(kept.len(), MAX_STEPS);
        assert_eq!(kept.first().map(String::as_str), Some("Read 2"));
        assert_eq!(kept.last().map(String::as_str), Some("Read 6"));
        // The ended turn keeps them; the next prompt starts over.
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        assert_eq!(steps(&s).1, 7);
        s.apply(&ev(EventKind::PromptSubmitted, None), now);
        assert_eq!(steps(&s), (Vec::new(), 0));
    }

    #[test]
    fn the_last_request_is_the_users_not_an_agents_notice() {
        let now = Instant::now();
        let ask = |text: Option<&str>, sub| AgentEvent {
            prompt: text.map(str::to_owned),
            ..ev(EventKind::PromptSubmitted, sub)
        };
        let mut s = Session::new(&CLAUDE, &ask(Some("fix totals"), None), now);
        assert_eq!(s.prompt.as_deref(), Some("fix totals"));
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        // A background task that ended starts a turn of its own.
        s.apply(&ask(None, None), now);
        assert_eq!(s.prompt.as_deref(), Some("fix totals"));
        // A task the agent hands a subagent (Copilot).
        s.apply(&ask(Some("read a file"), Some("a1")), now);
        assert_eq!(s.prompt.as_deref(), Some("fix totals"));
        s.apply(&ask(Some("add tests"), None), now);
        assert_eq!(s.prompt.as_deref(), Some("add tests"));
    }

    #[test]
    fn a_permission_prompt_lasts_until_the_tool_runs() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::ToolStarted(tool("Bash rm x")), None), now);
        s.apply(&ev(EventKind::PermissionAsked(None), None), now);
        assert_eq!(s.activity, Activity::Asking(Ask::Tool("Bash rm x".into())));
        assert_eq!(s.status(), "asks to run Bash rm x");
        s.apply(&ev(EventKind::ToolFinished(tool("Bash rm x")), None), now);
        assert_eq!(s.activity, Activity::Working);
    }

    #[test]
    fn subagents_are_tracked_apart_from_the_main_agent() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("a1")), now);
        s.apply(&ev(EventKind::ToolStarted(tool("Read x")), Some("a1")), now);
        assert_eq!(s.running_subagents(), 1);
        assert_eq!(s.subagents[0].tool.as_deref(), Some("Read x"));
        assert_eq!(s.tool, None);
        s.apply(
            &ev(
                EventKind::SubagentStopped {
                    message: Some("hello".into()),
                },
                Some("a1"),
            ),
            now,
        );
        assert_eq!(s.running_subagents(), 0);
        assert_eq!(s.subagents[0].message.as_deref(), Some("hello"));
        assert_eq!(s.subagents[0].kind.as_deref(), Some("explorer"));
    }

    #[test]
    fn a_new_prompt_forgets_finished_subagents_but_keeps_running_ones() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("done")), now);
        s.apply(
            &ev(EventKind::SubagentStopped { message: None }, Some("done")),
            now,
        );
        s.apply(&ev(EventKind::SubagentStarted, Some("bg")), now);
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        s.apply(&ev(EventKind::PromptSubmitted, None), now);
        let ids: Vec<_> = s.subagents.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, ["bg"]);
    }

    #[test]
    fn a_subagent_working_after_the_turn_keeps_the_agent_working() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("bg")), now);
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        assert_eq!(s.activity, Activity::Working);
        s.apply(&ev(EventKind::ToolStarted(tool("Read x")), Some("bg")), now);
        assert_eq!(s.activity, Activity::Working);
        assert_eq!(s.status(), "Read x");
        s.apply(&ev(EventKind::PermissionAsked(None), Some("bg")), now);
        s.apply(
            &ev(EventKind::ToolFinished(tool("Read x")), Some("bg")),
            now,
        );
        assert_eq!(s.activity, Activity::Working);
        s.apply(
            &ev(EventKind::SubagentStopped { message: None }, Some("bg")),
            now,
        );
        assert_eq!(s.activity, Activity::Waiting);
    }

    #[test]
    fn an_aborted_turn_does_not_wait_on_subagents_that_never_reported() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("lost")), now);
        s.apply(&ev(EventKind::TurnAborted(Abort::ByUser), None), now);
        assert_eq!(s.running_subagents(), 0);
        assert_eq!(s.activity, Activity::Waiting);
    }

    #[test]
    fn a_failed_turn_keeps_its_error_until_the_next_one() {
        let now = Instant::now();
        let prompt = ev(EventKind::PromptSubmitted, None);
        let mut s = Session::new(&CLAUDE, &prompt, now);
        let why = crate::Failure::new(Some("rate_limit"), Some("resets 1:26am"));
        s.apply(&ev(EventKind::TurnAborted(Abort::Failed(why)), None), now);
        assert_eq!(
            (s.failed, s.message.as_deref()),
            (true, Some("resets 1:26am"))
        );
        s.apply(&prompt, now);
        assert_eq!((s.failed, s.message.as_deref()), (false, None));
    }

    #[test]
    fn a_subagent_working_on_after_a_quiet_spell_makes_the_agent_work_again() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("bg")), now);
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        assert!(s.interrupted(now));
        assert_eq!(s.activity, Activity::Waiting);
        s.apply(
            &ev(EventKind::ToolStarted(tool("Bash ls")), Some("bg")),
            now,
        );
        assert_eq!(s.activity, Activity::Working);
        assert_eq!(s.running_subagents(), 1);
        s.apply(
            &ev(EventKind::SubagentStopped { message: None }, Some("bg")),
            now,
        );
        assert_eq!(s.activity, Activity::Waiting);
    }

    #[test]
    fn an_interrupt_stops_the_subagents_too() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("a1")), now);
        assert!(s.interrupted(now));
        assert_eq!(s.running_subagents(), 0);
        assert_eq!(s.activity, Activity::Waiting);
    }

    #[test]
    fn a_subagent_answer_in_the_turn_resumes_the_agent() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(
            &ev(
                EventKind::PermissionAsked(Some(tool("Bash ls"))),
                Some("a1"),
            ),
            now,
        );
        assert_eq!(s.activity, Activity::Asking(Ask::Tool("Bash ls".into())));
        s.apply(
            &ev(EventKind::ToolStarted(tool("Bash ls")), Some("a1")),
            now,
        );
        assert_eq!(s.activity, Activity::Working);
    }

    #[test]
    fn an_interrupted_turn_waits_for_a_prompt() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(
            &ev(EventKind::ToolStarted(tool("Bash cargo test")), None),
            now,
        );
        assert!(s.interrupted(now));
        assert_eq!(s.activity, Activity::Waiting);
        assert_eq!(s.tool, None);
        assert!(!s.interrupted(now));
    }

    #[test]
    fn subagents_are_capped_dropping_finished_ones_first() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("keep")), now);
        for i in 0..MAX_SUBAGENTS + 5 {
            let id = format!("a{i}");
            s.apply(&ev(EventKind::SubagentStarted, Some(&id)), now);
            s.apply(
                &ev(EventKind::SubagentStopped { message: None }, Some(&id)),
                now,
            );
        }
        assert_eq!(s.subagents.len(), MAX_SUBAGENTS);
        assert!(s.subagents.iter().any(|x| x.id == "keep" && x.running));
    }

    #[test]
    fn compacting_mid_turn_keeps_the_turn_and_its_subagents() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::SessionStarted, None), now);
        s.apply(&ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("bg")), now);
        assert!(!s.apply(&ev(EventKind::SessionStarted, None), now));
        assert_eq!(s.activity, Activity::Working);
        assert_eq!(s.running_subagents(), 1);
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        assert_eq!(s.activity, Activity::Working, "the subagent still runs");
    }

    #[test]
    fn a_session_starting_again_after_its_turn_starts_afresh() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("a1")), now);
        s.apply(&ev(EventKind::SessionEnded, None), now);
        assert_eq!(s.activity, Activity::Ended);
        s.apply(&ev(EventKind::SessionStarted, None), now);
        assert_eq!(s.activity, Activity::Waiting);
        assert!(s.subagents.is_empty());
    }

    #[test]
    fn a_late_prompt_does_not_count() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &at(ev(EventKind::PromptSubmitted, None), 1), now);
        assert_eq!(s.prompts(), 1);
        s.apply(
            &at(ev(EventKind::TurnEnded { message: None }, None), 4),
            now,
        );
        s.apply(&at(ev(EventKind::PromptSubmitted, None), 3), now);
        assert_eq!(s.prompts(), 1);
        s.apply(&at(ev(EventKind::PromptSubmitted, None), 5), now);
        assert_eq!(s.prompts(), 2);
    }

    #[test]
    fn an_event_that_arrives_after_its_turn_ended_is_dropped() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &at(ev(EventKind::PromptSubmitted, None), 1), now);
        s.apply(
            &at(ev(EventKind::ToolStarted(tool("Read x")), None), 2),
            now,
        );
        s.apply(
            &at(ev(EventKind::TurnEnded { message: None }, None), 4),
            now,
        );
        // The tool's end, sent before the turn's, read after it.
        assert!(!s.apply(
            &at(ev(EventKind::ToolFinished(tool("Read x")), None), 3),
            now
        ));
        assert_eq!(s.activity, Activity::Waiting);
        // A late subagent event (sent before the end) is dropped too; one
        // sent after it still counts.
        s.apply(&at(ev(EventKind::SubagentStarted, Some("bg")), 3), now);
        assert_eq!(s.running_subagents(), 0);
        s.apply(&at(ev(EventKind::SubagentStarted, Some("bg")), 5), now);
        assert_eq!(s.running_subagents(), 1);
        // Events with no time (an older bridge) are taken as they come.
        s.apply(&ev(EventKind::PromptSubmitted, None), now);
        assert_eq!(s.activity, Activity::Working);
    }

    #[test]
    fn a_helper_that_never_started_is_no_subagent() {
        let now = Instant::now();
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&ev(EventKind::TurnEnded { message: None }, None), now);
        let stop = || EventKind::SubagentStopped { message: None };
        let mut helper = ev(stop(), Some("h"));
        helper.subagent.as_mut().expect("subagent").kind = None;
        assert!(!s.apply(&helper, now));
        assert!(s.subagents.is_empty());
        // One of a kind counts, as does one seen before.
        assert!(s.apply(&ev(stop(), Some("a")), now));
        assert_eq!(s.subagents.len(), 1);
    }

    #[test]
    fn a_question_and_a_dialog_wait_for_the_user() {
        let now = Instant::now();
        let dialog = || {
            ev(
                EventKind::InputAsked(Some("Pick a repository".into())),
                None,
            )
        };
        let mut s = Session::new(&CLAUDE, &ev(EventKind::SessionStarted, None), now);
        assert!(!s.apply(&dialog(), now), "nothing would take it back");
        assert_eq!(s.activity, Activity::Waiting);
        s.apply(&ev(EventKind::PromptSubmitted, None), now);
        s.apply(&dialog(), now);
        assert_eq!(s.status(), "asks: Pick a repository");

        let question = Tool {
            question: Some("Which one?".into()),
            ..tool("AskUserQuestion Which one?")
        };
        s.apply(&ev(EventKind::ToolStarted(question.clone()), None), now);
        assert_eq!(s.activity, Activity::Working);
        s.apply(
            &ev(EventKind::PermissionAsked(Some(question.clone())), None),
            now,
        );
        assert_eq!(s.status(), "asks: Which one?");
        // The notices that follow say less.
        assert!(!s.apply(&ev(EventKind::PermissionAsked(None), None), now));
        assert!(!s.apply(&dialog(), now));
        assert_eq!(s.status(), "asks: Which one?");
        s.apply(&ev(EventKind::ToolFinished(question), None), now);
        assert_eq!(s.activity, Activity::Working);
    }

    #[test]
    fn a_prompt_is_taken_only_where_the_hooks_say_it_is_safe() {
        let now = Instant::now();
        let ended = || ev(EventKind::TurnEnded { message: None }, None);
        let prompt = || ev(EventKind::PromptSubmitted, None);
        // First seen in the middle of something: not known.
        let mut s = Session::new(&CLAUDE, &ev(EventKind::InputAsked(None), None), now);
        assert!(!s.takes_prompt());
        s.apply(&ev(EventKind::SessionStarted, None), now);
        assert!(s.takes_prompt(), "just started");
        s.apply(&prompt(), now);
        assert!(!s.takes_prompt(), "at work");
        s.apply(&ev(EventKind::PermissionAsked(None), None), now);
        assert!(!s.takes_prompt(), "Return would allow the tool");
        s.apply(&ended(), now);
        assert!(s.takes_prompt(), "answered");
        // Cut short by the user, or only taken for stopped.
        s.apply(&prompt(), now);
        s.apply(&ev(EventKind::TurnAborted(Abort::ByUser), None), now);
        assert_eq!((&s.activity, s.takes_prompt()), (&Activity::Waiting, false));
        s.apply(&prompt(), now);
        s.interrupted(now);
        assert_eq!((&s.activity, s.takes_prompt()), (&Activity::Waiting, false));
        // It was at work after all, and says when it is done.
        s.apply(&ev(EventKind::ToolStarted(tool("Read a")), None), now);
        s.apply(&ended(), now);
        assert!(s.takes_prompt());
        // A subagent in the background keeps it working.
        s.apply(&prompt(), now);
        s.apply(&ev(EventKind::SubagentStarted, Some("a1")), now);
        s.apply(&ended(), now);
        assert!(!s.takes_prompt());
        let stopped = EventKind::SubagentStopped { message: None };
        s.apply(&ev(stopped, Some("a1")), now);
        assert!(s.takes_prompt());
    }

    #[test]
    fn a_subagents_tool_calls_are_told_from_the_main_agents() {
        let now = Instant::now();
        let call = |id: &str, sub| {
            let mut event = ev(EventKind::ToolStarted(tool("list_agents")), sub);
            event.call = Some(id.into());
            event
        };
        let mut s = Session::new(&CLAUDE, &ev(EventKind::PromptSubmitted, None), now);
        s.apply(&call("main", None), now);
        s.apply(&call("sub", Some("a1")), now);
        assert!(!s.is_subagents_call("main") && s.is_subagents_call("sub"));
        for i in 0..MAX_SUBAGENT_CALLS {
            s.apply(&call(&i.to_string(), Some("a1")), now);
        }
        assert!(!s.is_subagents_call("sub"), "the oldest goes");
    }
}

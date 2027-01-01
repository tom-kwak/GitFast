//! Agents that other agents start (`start_agent`, docs/AI_INTEGRATION.md
//! §12.7): gf makes the branch's worktree when there is none, opens its tab
//! behind the one on screen, runs the agent in a shell there, gives it its
//! task as a message, and hands what it says at the end of its turn back to
//! the agent that asked. That one can also end it (`stop_agent`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gf_agent::Provider;
use gf_agent::call::{Replier, Reply};
use gf_agent::mail::{self, AgentId, Kind, MAX_TEXT, Mail, Refusal, Sent};
use gf_agent::model::{Choice, Ready};
use gf_agent::role::{self, Assigned, TakenBy};
use gf_agent::{Abort, EventKind};
use gf_core::GfError;
use gf_core::model::Oid;
use gf_git::{Repository, Worktree};
use iced::Task;

pub(super) mod watch;

use super::agent_notices::Call;
use super::dialogs::{existing_branches, full_start, worktree_folder_name, worktrees_home};
use super::{App, OpenView, terminals};
use crate::features::command_log::NoteKind;
use crate::features::terminal::{self, Job, TurnStart};
use crate::platform::shell::{self, Shell};
use crate::widgets::format::{count, repo_path, truncate, truncate_front};

/// Agents one agent may have at work at a time. Each uses the user's tokens.
pub(super) const LIMIT: usize = 3;

/// How long a result is held back for those of the leader's other agents.
const BATCH: Duration = Duration::from_secs(600);

/// How long an agent's program has to show up in its shell.
const SHOWS_UP: Duration = Duration::from_secs(30);

/// How long its first prompt may take before the user is told: a new folder
/// may have to be trusted first, which only they can do.
const TAKES_TASK: Duration = Duration::from_secs(20);

/// How long after its task gf may hear nothing from an agent before the user
/// and the one that asked are told: without its hooks gf does not see that it
/// is done.
const TELLS: Duration = Duration::from_secs(30);

/// Between interrupting an agent and closing its shell. Codex works in a
/// server of its own: without the interrupt it goes on after its shell is
/// gone (0.180.0).
const INTERRUPTED: Duration = Duration::from_secs(1);

/// How long a message that was to go in at once may wait before its sender is
/// told that it does.
const STOPS: Duration = Duration::from_secs(15);

/// How long after gf sent the key that stops a turn its end may be told: it
/// comes at once, through a program that the agent starts.
const KEY_LANDS: Duration = Duration::from_secs(3);

/// How long a report may be held back by what git has to say for it.
const GIT_TELLS: Duration = Duration::from_secs(5);

/// The changed files a report names.
const FILES_NAMED: usize = 3;

/// Longest path among them, in characters.
const PATH_CHARS: usize = 60;

/// Longest part of its task that others see of what an agent works on.
const TASK_CHARS: usize = 80;

/// What an agent asked for.
#[derive(Debug, Clone)]
pub(super) struct Wanted {
    pub branch: String,
    pub agent: String,
    pub task: String,
    pub from: Option<String>,
    /// The name of the role it starts with.
    pub role: Option<String>,
    /// `None`, as for the effort: the user's own setting.
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// The tree an agent gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    path: PathBuf,
    /// How it is made; `None` for one that is there.
    make: Option<Make>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Make {
    new_branch: bool,
    /// A full ref name or a commit; `None` for a branch that exists.
    start: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Where the agent of start `.0` goes and what it is started with, or why
    /// it does not start; the caller waits for the answer.
    Planned(u64, Result<(Plan, Box<Ready>), String>, Replier),
    /// Its worktree is made, or why not.
    Made(u64, PathBuf, Result<Made, String>),
    /// What an agent said last, and whether it changed files.
    Reported(Box<Report>, Option<String>, Changes),
    /// The agent in this shell was stopped, and interrupted before.
    Close(u64),
}

/// What a worktree that was made for an agent lacks.
#[derive(Debug, Clone, Default)]
pub struct Made {
    /// The files of `.worktreeinclude` that are not there.
    missing: Vec<String>,
    /// Why gf did not record the branch it goes back into.
    no_base: Option<String>,
}

/// How far an agent is.
#[derive(Debug, PartialEq, Eq)]
enum Stage {
    /// Its worktree is looked for or made.
    Tree,
    /// The tab of this tree is being opened.
    Tab(PathBuf),
    /// In this shell. `seen`: its program showed up there.
    Shell { id: u64, seen: bool },
}

/// What became of the work its leader gave it last, and whose turn it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// It waits until the agent is there.
    Given,
    /// Typed into its shell: the end of its turn is told to the leader.
    Taken,
    /// The leader has its answer. A turn that the agent starts by itself (a
    /// background task is done) goes on with the work.
    Answered,
    /// Its turns are the user's, or of a message that is none of the work.
    Aside,
}

impl Work {
    /// Whether the leader still waits for an answer.
    fn pending(self) -> bool {
        matches!(self, Self::Given | Self::Taken)
    }
}

/// An agent that a started one wrote to for its work.
#[derive(Debug)]
struct Peer {
    id: AgentId,
    /// It was sent something that is no answer, and has written nothing
    /// since. It may still not answer: gf cannot tell a question.
    owes: bool,
}

/// The turn of an agent that gf stopped to give it a message of its leader's.
#[derive(Debug)]
struct Stopped {
    end: End,
    /// The messages its tasks came in, once the next are typed though its end
    /// was not told.
    tasks: Option<Vec<u64>>,
}

/// How a turn that gf stopped ended, as far as gf was told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Unheard,
    /// By the key: its leader hears nothing of it.
    ByKey,
    /// By itself, or it failed: its leader heard of that.
    Reported,
}

/// What a message that is to stop the turn of a started agent finds there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Turn {
    /// The agent in this shell is on a turn.
    On(u64),
    /// That was stopped already and is about to end.
    Stopping,
    /// The one of the agent in this shell is over, but not what it runs in
    /// the background.
    Helpers(u64),
    /// It is on none.
    Over,
}

#[derive(Debug)]
struct Start {
    number: u64,
    /// Who asked, and the shell it runs in: its session may change (`/clear`)
    /// and still have these.
    leader: AgentId,
    leader_shell: u64,
    leader_address: String,
    provider: &'static Provider,
    branch: String,
    role: Option<Assigned>,
    choice: Choice,
    /// What the command line needs for the choice and the role; a role that
    /// goes with the task is not in it.
    ready: Box<Ready>,
    /// `None` once it is sent.
    task: Option<String>,
    stage: Stage,
    /// When it came to its stage.
    since: Instant,
    work: Work,
    /// The messages that the tasks of its last turn came in.
    tasks: Vec<u64>,
    /// The same before the message that was typed last. `None`: its leader
    /// was to hear nothing of the turn it was on.
    tasks_before: Option<Vec<u64>>,
    /// The first line of the last one, until the user gave it a prompt of their own.
    works_on: Option<String>,
    /// Whose messages it needs for its work: the turn that one of them starts
    /// is told to the leader too.
    peers: Vec<Peer>,
    /// The user gave it a prompt of their own.
    with_user: bool,
    /// It may need the user before it takes its first task: until it took
    /// that, or they were told.
    watched: bool,
    /// When it got something to work on, until its hooks tell of it.
    unheard: Option<Instant>,
    /// Its turn that gf stopped, until its next prompt.
    stopped: Option<Stopped>,
    /// Since when a message of its leader's was to go in at once, until one
    /// does or its leader is told that it waits.
    promised: Option<Instant>,
    /// When gf sent the key that stops its turn, until a turn is told as
    /// stopped or it takes in the next messages.
    key: Option<Instant>,
    /// Where the first turn began that was stopped and that no report told
    /// of (`None`: gf does not know): the next one tells what changed since.
    unreported: Option<Option<TurnStart>>,
    /// The next message goes in while its helpers work on the tasks it has.
    helpers: bool,
}

impl Start {
    fn shell(&self) -> Option<u64> {
        match self.stage {
            Stage::Shell { id, .. } => Some(id),
            Stage::Tree | Stage::Tab(_) => None,
        }
    }

    /// `Codex`, or `Codex as Reviewer (model x, effort low)`.
    fn who(&self) -> String {
        let mut who = self.provider.badge.to_owned();
        if let Some(role) = &self.role {
            who.push_str(&format!(" as {}", role.label()));
        }
        if let Some(choice) = self.choice.label() {
            who.push_str(&format!(" ({choice})"));
        }
        who
    }

    /// `Codex in fix/payment`.
    fn label(&self) -> String {
        format!("{} in {}", self.provider.badge, self.branch)
    }
}

/// The agents that agents started, for as long as they run.
#[derive(Debug, Default)]
pub(super) struct Starts {
    all: Vec<Start>,
    numbers: u64,
    /// The reports that are still being put together: the shell of the
    /// leader that gets each, and the agent it is of.
    telling: Vec<(u64, AgentId)>,
    /// What tests run in the place of an agent's program.
    #[cfg(test)]
    pub(super) stand_in: Option<String>,
}

impl Starts {
    /// As if they all had started a minute ago.
    // The tests that use it run their agents on a PTY.
    #[cfg(all(test, unix))]
    pub(super) fn started_long_ago(&mut self) {
        for start in &mut self.all {
            let minute = Duration::from_secs(60);
            start.since -= minute;
            start.unheard = start.unheard.map(|at| at - minute);
            start.promised = start.promised.map(|at| at - minute);
        }
    }

    /// Whether one is on its way: something has to look after it though the
    /// app has nothing to do.
    pub(super) fn any_pending(&self) -> bool {
        self.all.iter().any(|s| s.work.pending())
    }

    /// Who started the agent in `shell`.
    pub(super) fn leader_of(&self, shell: u64) -> Option<&str> {
        self.of_shell(shell).map(|s| s.leader_address.as_str())
    }

    /// Whether an agent started the one in `shell`.
    pub(super) fn started(&self, shell: u64) -> bool {
        self.of_shell(shell).is_some()
    }

    fn of_shell(&self, shell: u64) -> Option<&Start> {
        self.all.iter().find(|s| s.shell() == Some(shell))
    }

    fn get_mut(&mut self, number: u64) -> Option<&mut Start> {
        self.all.iter_mut().find(|s| s.number == number)
    }

    fn take(&mut self, number: u64) -> Option<Start> {
        let at = self.all.iter().position(|s| s.number == number)?;
        Some(self.all.remove(at))
    }

    fn in_shell(&mut self, shell: u64) -> Option<&mut Start> {
        self.all.iter_mut().find(|s| s.shell() == Some(shell))
    }

    /// The task of the agent in `shell`, in a line.
    pub(super) fn task_of(&self, shell: u64) -> Option<&str> {
        self.of_shell(shell)?.works_on.as_deref()
    }

    /// The agent in `shell` wrote to `to`, as an answer to its message
    /// `reply_to` if any: when it is at work, what that one writes back
    /// belongs to the work.
    pub(super) fn wrote(&mut self, shell: u64, to: &AgentId, reply_to: Option<u64>) {
        let Some(start) = self.in_shell(shell) else {
            return;
        };
        // Its leader's answer is a task.
        if start.work != Work::Taken || start.leader == *to {
            return;
        }
        match start.peers.iter_mut().find(|peer| peer.id == *to) {
            // An answer leaves an earlier question open.
            Some(peer) => peer.owes |= reply_to.is_none(),
            None => start.peers.push(Peer {
                id: to.clone(),
                owes: reply_to.is_none(),
            }),
        }
    }

    /// `mails` were typed into `shell`: the agent there works on its task
    /// (again) when they hold one, or something it needs for it.
    pub(super) fn got(&mut self, shell: u64, mails: &[Mail]) {
        let Some(start) = self.in_shell(shell) else {
            return;
        };
        start.promised = None;
        start.tasks_before =
            matches!(start.work, Work::Taken | Work::Answered).then(|| start.tasks.clone());
        // Not every agent tells of the end of a turn that was stopped. What
        // it still says of that one is no answer to these.
        if let Some(stopped) = &mut start.stopped
            && start.work == Work::Taken
        {
            stopped.tasks = Some(std::mem::take(&mut start.tasks));
            start.work = Work::Given;
        }
        let helpers = std::mem::take(&mut start.helpers);
        let peers = &start.peers;
        let wrote = |mail: &Mail| {
            peers
                .iter()
                .any(|peer| Some(&peer.id) == mail.sender.as_ref())
        };
        // Unless its turn, or what it runs in the background, goes on with
        // the tasks it had.
        if start.work != Work::Taken
            && !helpers
            && mails.iter().any(|mail| mail.kind == Kind::Task)
            && !mails.iter().any(wrote)
        {
            start.tasks.clear();
        }
        let mut for_work = false;
        let mut from_agent = false;
        for mail in mails {
            let Some(sender) = &mail.sender else {
                continue;
            };
            from_agent = true;
            let peer = start.peers.iter_mut().find(|peer| peer.id == *sender);
            if mail.kind == Kind::Task {
                // Its session may be another one by now.
                start.leader.clone_from(sender);
                start.tasks.push(mail.number);
                let line = mail.text.trim().lines().next().unwrap_or_default();
                start.works_on = Some(truncate(line, TASK_CHARS));
            } else if let Some(peer) = peer {
                peer.owes = false;
            } else {
                continue;
            }
            start.work = Work::Taken;
            start.unheard = Some(Instant::now());
            for_work = true;
        }
        // gf's own notices leave it as it was.
        if from_agent && !for_work && start.work == Work::Answered {
            start.work = Work::Aside;
        }
    }

    /// The agent known as `before` is `now` ([`gf_agent::mail::Post::named`]).
    pub(super) fn named(&mut self, before: &AgentId, now: &AgentId) {
        let peers = self.all.iter_mut().flat_map(|start| &mut start.peers);
        for peer in peers.filter(|peer| peer.id == *before) {
            peer.id = now.clone();
        }
    }

    /// The hooks of the agent in `shell` reach gf.
    pub(super) fn heard(&mut self, shell: u64) {
        if let Some(start) = self.in_shell(shell) {
            start.unheard = None;
        }
    }

    /// The user gave the agent in `shell` a prompt of their own.
    pub(super) fn user_spoke(&mut self, shell: u64) {
        if let Some(start) = self.in_shell(shell) {
            start.works_on = None;
            start.with_user = true;
            if start.work == Work::Answered {
                start.work = Work::Aside;
            }
        }
    }

    /// Whether the user need not be called for `kind` of the agent in
    /// `shell`: its leader stopped it to have it go on with something else.
    /// That it failed is for them all the same.
    pub(super) fn no_news(&self, shell: u64, kind: &EventKind) -> bool {
        let stopped = matches!(kind, EventKind::TurnAborted(Abort::ByUser | Abort::Unknown));
        stopped && self.of_shell(shell).is_some_and(|s| s.stopped.is_some())
    }

    /// gf stopped the turn of the agent in `shell` for its leader.
    pub(super) fn stopped(&mut self, shell: u64) {
        if let Some(start) = self.in_shell(shell) {
            start.promised = Some(Instant::now());
            start.key = start.promised;
            start.stopped.get_or_insert(Stopped {
                end: End::Unheard,
                tasks: None,
            });
        }
    }

    /// The agent in `shell` takes in its next prompt: what gf hears from now
    /// on is of that. `ours`: gf typed that. `start`: where the turn before it
    /// began.
    pub(super) fn goes_on(&mut self, shell: u64, ours: bool, start: Option<TurnStart>) {
        let Some(at) = self.in_shell(shell) else {
            return;
        };
        if ours {
            at.key = None;
        }
        if at.stopped.take().is_some_and(|s| s.end != End::Reported) {
            at.unreported.get_or_insert(start);
        }
    }

    /// The agent in `shell` took in a prompt. After its answer, one that is
    /// nobody else's ([`Self::user_spoke`], [`Self::got`]) is more of the work.
    pub(super) fn prompted(&mut self, shell: u64) {
        if let Some(start) = self.in_shell(shell)
            && start.work == Work::Answered
        {
            start.work = Work::Taken;
        }
    }
}

impl App {
    /// The agents an agent can start: connected, and able to take a message.
    pub(super) fn startable(&self) -> impl Iterator<Item = &'static Provider> + '_ {
        self.settings_page
            .connected_agents()
            .filter(|p| self.settings_page.exchanges_messages(p.key))
    }

    /// Whether the agent in `shell` may start others. One that was started
    /// may not: they would go on without end.
    pub(super) fn may_start_agents(&self, shell: u64) -> bool {
        self.agent_starts.of_shell(shell).is_none()
    }

    /// The shell of the agent at `address`, when the one in `leader` started
    /// it.
    pub(super) fn started_at(&self, leader: u64, address: &str) -> Option<u64> {
        let started = self.agent_starts.all.iter();
        started
            .filter(|s| s.leader_shell == leader)
            .filter_map(Start::shell)
            .find(|shell| {
                let agent = self.agent_in(*shell);
                agent.is_some_and(|id| self.messages.goes_by(&id, address))
            })
    }

    /// `start_agent`: takes it on, or tells why not. The rest of the answer
    /// follows once the tree is found.
    pub(super) fn start_wanted(
        &mut self,
        shell: u64,
        leader: &AgentId,
        wanted: Wanted,
        replier: &Replier,
    ) -> Task<super::Message> {
        match self.check_start(shell, leader, &wanted) {
            Ok(Checked {
                repo,
                provider,
                ways,
                role,
                choice,
            }) => {
                let branch = short_branch(&wanted.branch);
                self.agent_starts.numbers += 1;
                let number = self.agent_starts.numbers;
                let address = self.messages.address(leader).unwrap_or_default();
                self.agent_starts.all.push(Start {
                    number,
                    leader: leader.clone(),
                    leader_shell: shell,
                    leader_address: address,
                    provider,
                    branch: branch.clone(),
                    role: role.clone(),
                    choice: choice.clone(),
                    ready: Box::default(),
                    task: Some(wanted.task),
                    stage: Stage::Tree,
                    since: Instant::now(),
                    work: Work::Given,
                    tasks: Vec::new(),
                    tasks_before: None,
                    works_on: None,
                    peers: Vec::new(),
                    with_user: false,
                    watched: true,
                    unheard: None,
                    stopped: None,
                    promised: None,
                    key: None,
                    unreported: None,
                    helpers: false,
                });
                let replier = replier.clone();
                // Without a way of the CLI's own, the role goes with the task.
                let role = role.filter(|_| self.role_taken_by(provider) != TakenBy::Message);
                let (by, folders) = (self.role_taken_by(provider), self.role_folders());
                Task::future(async move {
                    let planned = async {
                        let plan = plan(&repo, &branch, ways).await?;
                        let what = if role.is_some() { "role" } else { "effort" };
                        // Before the worktree is made: without its role or
                        // its effort the agent is not started.
                        let ready = tokio::task::spawn_blocking(move || {
                            choice.prepare(role.as_ref().map(|role| (by, role)), &folders)
                        })
                        .await
                        .map_err(|e| e.to_string())
                        .and_then(|made| made.map_err(|e| e.to_string()))
                        .map_err(|e| format!("The {what} could not be prepared: {e}"))?;
                        Ok((plan, Box::new(ready)))
                    };
                    let planned = planned.await;
                    super::Message::AgentStart(Message::Planned(number, planned, replier))
                })
            }
            Err(why) => {
                replier.reply(Reply::Refused(why));
                Task::none()
            }
        }
    }

    /// What a message to `address` that is to stop the turn there finds, or
    /// why the agent in `leader` may not do that.
    pub(super) fn turn_to_stop(&self, leader: u64, address: &str) -> Result<Turn, String> {
        let address = address.trim();
        let shell = self.started_at(leader, address).ok_or_else(|| {
            format!(
                "You started no agent {address}: you can interrupt only your own. Without \
                 `interrupt`, it gets the message as soon as it is free."
            )
        })?;
        let mut tabs = self.tabs.iter();
        let (Some(start), Some(tab)) = (
            self.agent_starts.of_shell(shell),
            tabs.find(|tab| tab.terminal.owns(shell)),
        ) else {
            return Err(format!("{address} has just ended."));
        };
        if tab.terminal.blocked(shell) {
            return Err(format!(
                "{address} waits for the user's answer, which an interruption would give in \
                 their place. Without `interrupt`, it gets the message as soon as it is free."
            ));
        }
        // gf may take one that is silent for one that waits.
        let stopping = tab.terminal.stopping(shell);
        if tab.terminal.agent_activity(shell) != Some(gf_agent::Activity::Working) && !stopping {
            return Ok(Turn::Over);
        }
        if tab.terminal.only_helpers_work(shell) {
            return Ok(Turn::Helpers(shell));
        }
        if start.with_user || tab.terminal.user_writes(shell) {
            return Err(format!(
                "The user works with {address} too: its turn is theirs to stop. Without \
                 `interrupt`, it gets the message as soon as it is free."
            ));
        }
        // A second key right after the first does something else
        // (`Provider::stop_key`).
        Ok(if stopping && start.promised.is_some() {
            Turn::Stopping
        } else {
            Turn::On(shell)
        })
    }

    /// Gives the agent in `shell`, whose own turn is over, the next message
    /// while its helpers work.
    pub(super) fn let_in(&mut self, shell: u64) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.terminal.owns(shell)) {
            tab.terminal.let_in(shell);
        }
        if let Some(start) = self.agent_starts.in_shell(shell) {
            start.helpers = true;
        }
    }

    /// Stops the turn of the agent in `shell`, which the one of `leader`
    /// started, for a message that waits for it.
    pub(super) fn stop_turn(&mut self, shell: u64, leader: &AgentId) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.terminal.owns(shell)) else {
            return;
        };
        tab.terminal.stop_turn(shell);
        self.agent_starts.stopped(shell);
        if let Some(start) = self.agent_starts.of_shell(shell) {
            let label = start.label();
            let by = badge(leader);
            self.flash(NoteKind::Info, format!("{by} interrupted {label}"));
        }
    }

    /// Tells the leaders whose message was to go in at once and still waits,
    /// and why.
    fn tell_of_broken_promises(&mut self) {
        let late = self.agent_starts.all.iter().filter_map(|start| {
            let late = start.promised.is_some_and(|at| at.elapsed() > STOPS);
            start.shell().filter(|_| late)
        });
        for shell in late.collect::<Vec<_>>() {
            let why = self.holds_back(shell);
            let mut agents = self.agent_in(shell).into_iter();
            let waits = agents.any(|agent| self.messages.waiting(&agent) > 0);
            let mut tabs = self.tabs.iter();
            let stopping = tabs.any(|tab| tab.terminal.stopping(shell));
            let Some(start) = self.agent_starts.in_shell(shell) else {
                continue;
            };
            start.promised = None;
            if !waits {
                continue;
            }
            let label = start.label();
            let why = why.map_or_else(String::new, |why| format!(" ({why})"));
            let told = if stopping {
                format!(
                    "Your message still waits for {label}: gf has not seen it stop its \
                     turn{why}. It gets the message when gf hears of the end, and that may never \
                     come. Send it a message with `interrupt`: that stops it once more, and gets \
                     through also when the turn ended without a word. Or end it with stop_agent."
                )
            } else {
                format!(
                    "Your message still waits for {label}{why}. The turn it was on is over, and \
                     it gets the message as soon as it is free."
                )
            };
            let leader = start.leader.clone();
            self.messages.notify(&leader, &told);
        }
    }

    /// `stop_agent`: ends the agent at `address`, which the one in `shell`
    /// started, and tells what became of it, or why not.
    pub(super) fn stop_started(
        &mut self,
        shell: u64,
        leader: &AgentId,
        address: &str,
    ) -> Result<(String, Task<super::Message>), String> {
        let address = address.trim();
        let stopped = self.started_at(shell, address).ok_or_else(|| {
            format!(
                "You started no agent {address}: you can stop only your own. list_agents tells \
                 the addresses; one that is just starting has none yet."
            )
        })?;
        let mut tabs = self.tabs.iter();
        let drafts = tabs.any(|tab| tab.terminal.has_draft(stopped));
        let with_user = |start: &Start| start.with_user || drafts;
        if self.agent_starts.of_shell(stopped).is_some_and(with_user) {
            return Err(format!(
                "The user works with {address} too. Ask them whether they still need it: they \
                 can close its shell."
            ));
        }
        let Some(agent) = self.agent_in(stopped) else {
            return Err(format!("{address} has just ended."));
        };
        let at = self.agent_starts.all.iter();
        let mut at = at.map(|start| (start.shell(), start.number));
        let number = at.find_map(|(shell, number)| (shell == Some(stopped)).then_some(number));
        // Out first: what its interrupted turn says is no answer.
        let Some(start) = number.and_then(|number| self.agent_starts.take(number)) else {
            return Err(format!("{address} has just ended."));
        };
        let unread = self.messages.take_back(leader, &agent);
        let label = start.label();
        let by = badge(leader);
        self.flash(NoteKind::Info, format!("{by} stopped {label}"));
        let mut told = format!(
            "{label} is stopped. Its worktree stays with all it did there, also what is not \
             committed."
        );
        if unread > 0 {
            told.push_str(&format!(" It had not read {unread} of your messages."));
        }
        let mut tabs = self.tabs.iter_mut();
        let tab = tabs.find(|tab| tab.terminal.owns(stopped));
        let session = tab.as_ref().and_then(|tab| tab.terminal.session(stopped));
        let session = session.and_then(|s| s.agent());
        let left_running = session.map_or(0, |s| s.left_running().len());
        let busy = tab.filter(|tab| {
            let activity = tab.terminal.agent_activity(stopped);
            matches!(
                activity,
                Some(gf_agent::Activity::Working | gf_agent::Activity::Asking(_))
            )
        });
        let Some(tab) = busy else {
            if left_running > 0 {
                told.push_str(&format!(
                    " {} of it still ran as its last turn ended: whether that goes on, gf \
                     cannot tell.",
                    count(left_running as u64, "background task")
                ));
            }
            return Ok((told, self.close_terminal(stopped)));
        };
        told.push_str(
            " It was at work: the work may be half done, and a command it was running may still \
             go on until it ends.",
        );
        tab.terminal.stop_for_good(stopped);
        let close = Task::perform(tokio::time::sleep(INTERRUPTED), move |()| {
            super::Message::AgentStart(Message::Close(stopped))
        });
        Ok((told, close))
    }

    fn check_start(
        &self,
        shell: u64,
        leader: &AgentId,
        wanted: &Wanted,
    ) -> Result<Checked, String> {
        if !self.may_start_agents(shell) {
            return Err(
                "Another agent started you: you cannot start more. Ask it to, or tell it what \
                 you need."
                    .into(),
            );
        }
        let name = wanted.agent.trim().to_ascii_lowercase();
        let named = |p: &&'static Provider| {
            p.key == name || p.badge.to_ascii_lowercase() == name || p.programs.contains(&&*name)
        };
        let provider = self.startable().find(named).ok_or_else(|| {
            let able: Vec<_> = self.startable().map(|p| p.key).collect();
            format!(
                "gf cannot start `{}`. It can start: {}. The user enables others in gf's \
                 Settings → Connections.",
                wanted.agent.trim(),
                able.join(", ")
            )
        })?;
        if wanted.task.trim().is_empty() {
            return Err("The task is empty.".into());
        }
        if wanted.task.len() > MAX_TEXT {
            return Err(format!(
                "The task is longer than {} KiB. Write it to a file that is committed and name \
                 that.",
                MAX_TEXT >> 10
            ));
        }
        let choice = Choice::new(provider, wanted.model.as_deref(), wanted.effort.as_deref())?;
        if shell::command(Shell::of_terminal(), "", &choice.args()).is_none() {
            return Err(
                "gf does not know how to write this `model` for the user's shell. Take a name of \
                 letters, digits and - _ . : / only, or leave it out."
                    .into(),
            );
        }
        let role = wanted.role.as_deref().map(|name| {
            let roles = self.roles();
            role::named(&roles, name)
                .map(Assigned::from)
                .ok_or_else(|| {
                    let names: Vec<_> = roles.iter().map(|r| r.name.as_str()).collect();
                    format!(
                        "There is no role `{}`. The roles are: {}. Leave `role` out to start \
                     without one.",
                        name.trim(),
                        names.join(", ")
                    )
                })
        });
        let role = role.transpose()?;
        // It shares a prompt with the task then.
        if let Some(role) = &role
            && self.role_taken_by(provider) == TakenBy::Message
            && wanted.task.len() + role.instructions.len() > MAX_TEXT
        {
            return Err(format!(
                "The task and the role are longer than {} KiB together, which {} gets in one \
                 prompt. Shorten the task.",
                MAX_TEXT >> 10,
                provider.badge
            ));
        }
        let branch = short_branch(&wanted.branch);
        let own = || {
            let all = self.agent_starts.all.iter();
            all.filter(|s| s.leader_shell == shell)
        };
        if own().any(|s| s.branch == branch && s.provider == provider) {
            return Err(format!(
                "You started {} in {branch} already. Write to it with send_message; list_agents \
                 tells its address.",
                provider.badge
            ));
        }
        if own().count() >= LIMIT {
            let running: Vec<_> = own().map(Start::label).collect();
            return Err(format!(
                "You have {LIMIT} agents, the most gf lets you start: {}. Give one of them more \
                 to do, or end one that you need no more with stop_agent.",
                running.join(", ")
            ));
        }
        let place = self
            .messages
            .present(leader)
            .ok_or("gf does not know the repository you work in.")?;
        let tab = self
            .tabs
            .iter()
            .find(|tab| tab.repo.common_dir() == place.repository)
            .ok_or("The tab of your repository was closed in gf.")?;
        let snapshot = tab
            .snapshot
            .as_ref()
            .ok_or("gf is still reading the repository. Try again in a moment.")?;
        let starts: Vec<String> = snapshot
            .branches
            .iter()
            .map(|b| b.name.as_str().to_owned())
            .collect();
        let from =
            match &wanted.from {
                Some(from) => Some(full_start(&starts, from.trim()).ok_or_else(|| {
                    format!("There is no branch `{}` to start from.", from.trim())
                })?),
                None => None,
            };
        let ways = Ways {
            home: worktrees_home(&tab.repo),
            exists: existing_branches(&snapshot.branches).contains(&branch),
            from,
            leader_folder: self.folder_of(leader).unwrap_or_default(),
        };
        Ok(Checked {
            repo: tab.repo.clone(),
            provider,
            ways,
            role,
            choice,
        })
    }

    pub(super) fn on_agent_start(&mut self, message: Message) -> Task<super::Message> {
        match message {
            Message::Planned(number, planned, replier) => {
                self.start_planned(number, planned, &replier)
            }
            Message::Made(number, path, result) => self.tree_made(number, path, result),
            Message::Reported(report, answer, changes) => {
                self.hand_back(&report, answer, changes);
                Task::none()
            }
            Message::Close(shell) => self.close_terminal(shell),
        }
    }

    fn start_planned(
        &mut self,
        number: u64,
        planned: Result<(Plan, Box<Ready>), String>,
        replier: &Replier,
    ) -> Task<super::Message> {
        let (plan, ready) = match planned {
            Ok(planned) => planned,
            Err(why) => {
                self.agent_starts.take(number);
                replier.reply(Reply::Refused(why));
                return Task::none();
            }
        };
        let Some(start) = self.agent_starts.get_mut(number) else {
            return Task::none();
        };
        start.ready = ready;
        let agent = start.who();
        let branch = start.branch.clone();
        let place = if plan.make.is_some() {
            "a new worktree of"
        } else {
            "the worktree of"
        };
        replier.reply(Reply::Done(format!(
            "gf starts {agent} in {place} {branch} and gives it the task. What it says at the \
             end of its turn arrives as a new prompt, and so does it when something goes \
             wrong. Do not wait or poll: go on, or end your turn."
        )));
        let leader = start.leader.clone();
        let Some(Make { new_branch, start }) = plan.make else {
            return self.open_behind(number, plan.path);
        };
        let Some(repo) = self.repository_of(&leader) else {
            return self.start_failed(number, "the tab of the repository was closed");
        };
        let include = self.settings.worktrees.copy_included;
        let path = plan.path;
        Task::future(async move {
            let added = repo
                .add_worktree(&path, &branch, new_branch, start.as_deref())
                .await;
            let no_base = match added {
                Ok(()) => None,
                Err(e @ GfError::BaseNotKept { .. }) => Some(e.to_string()),
                Err(e) => {
                    let failed = Message::Made(number, path, Err(e.to_string()));
                    return super::Message::AgentStart(failed);
                }
            };
            // Before the agent runs: it may need them (`.env`).
            let missing = if include {
                match repo.copy_included(&path).await {
                    Ok(copy) => copy.failure_lines(),
                    Err(e) => vec![e.to_string()],
                }
            } else {
                Vec::new()
            };
            let made = Made { missing, no_base };
            super::Message::AgentStart(Message::Made(number, path, Ok(made)))
        })
    }

    /// A repository's handle, from any of its open tabs.
    fn repository_of(&self, id: &AgentId) -> Option<Repository> {
        let common_dir = &self.messages.present(id)?.repository;
        let mut tabs = self.tabs.iter();
        let tab = tabs.find(|tab| tab.repo.common_dir() == common_dir)?;
        Some(tab.repo.clone())
    }

    fn tree_made(
        &mut self,
        number: u64,
        path: PathBuf,
        result: Result<Made, String>,
    ) -> Task<super::Message> {
        match result {
            Err(why) => self.start_failed(number, &format!("its worktree was not made: {why}")),
            Ok(Made { missing, no_base }) => {
                if let Some(why) = no_base
                    && let Some(start) = self.agent_starts.get_mut(number)
                {
                    let (leader, branch) = (start.leader.clone(), start.branch.clone());
                    self.note_no_base(&branch, &why);
                    // It may be the one that merges the branch.
                    self.messages.notify(&leader, &format!("{branch}: {why}."));
                }
                if !missing.is_empty() {
                    let title = format!("copy {} files failed", gf_git::INCLUDE_FILE);
                    self.log.note(NoteKind::Error, title, missing);
                }
                // The new card.
                let ids: Vec<_> = self.tabs.iter().map(|tab| tab.repo.id()).collect();
                let cards: Vec<_> = ids
                    .into_iter()
                    .map(|id| self.request_worktrees(id))
                    .collect();
                let open = self.open_behind(number, path);
                Task::batch(cards.into_iter().chain([open]))
            }
        }
    }

    /// Runs the agent in the tab of the tree at `path`, opened first when
    /// there is none.
    fn open_behind(&mut self, number: u64, path: PathBuf) -> Task<super::Message> {
        if let Some(index) = self.tab_index(&path) {
            return self.run_started(number, index);
        }
        if let Some(start) = self.agent_starts.get_mut(number) {
            start.stage = Stage::Tab(path.clone());
            start.since = Instant::now();
        }
        self.open_repository(path, OpenView::Behind)
    }

    /// The tab that was opened behind the active one, for the agents that
    /// wait for the tree at `path`.
    pub(super) fn opened_behind(
        &mut self,
        path: &Path,
        result: Result<Box<Repository>, String>,
    ) -> Task<super::Message> {
        let waiting: Vec<u64> = self
            .agent_starts
            .all
            .iter()
            .filter(|s| matches!(&s.stage, Stage::Tab(at) if at == path))
            .map(|s| s.number)
            .collect();
        match result {
            Ok(repo) => {
                let (index, opened) = self.add_tab_behind(*repo);
                let run: Vec<_> = waiting
                    .into_iter()
                    .map(|number| self.run_started(number, index))
                    .collect();
                Task::batch(run.into_iter().chain([opened]))
            }
            Err(why) => {
                let why = format!("its worktree could not be opened: {why}");
                let failed: Vec<_> = waiting
                    .into_iter()
                    .map(|number| self.start_failed(number, &why))
                    .collect();
                Task::batch(failed)
            }
        }
    }

    /// Runs the agent in a new shell of tab `index`, without going there.
    fn run_started(&mut self, number: u64, index: usize) -> Task<super::Message> {
        let Some(start) = self.agent_starts.get_mut(number) else {
            return Task::none();
        };
        let (provider, ready, assigned) = (
            start.provider,
            std::mem::take(&mut *start.ready),
            start.role.clone(),
        );
        let Some(program) = self.agent_program(provider) else {
            return Task::none();
        };
        let Some(program) = shell::command(Shell::of_terminal(), &program, &ready.args) else {
            return self.start_failed(number, "gf cannot write its options for the shell");
        };
        let (line, role) = match (ready.role, assigned) {
            (Some(prepared), _) => self.role_line(provider, &program, &prepared),
            // It gets the role with its task.
            (None, Some(assigned)) => {
                let assigned = Assigned {
                    given: Some(TakenBy::Message),
                    ..assigned
                };
                let role = terminal::Role::new(provider.key, assigned, true, None);
                (program, Some(role))
            }
            (None, None) => (program, None),
        };
        let socket = self
            .agent_socket_ready
            .then_some(self.agent_socket.as_path());
        let started = self.tabs.get_mut(index).and_then(|tab| {
            let launch = terminals::launch(
                &tab.repo,
                &self.tokens,
                &self.settings,
                &self.state.layout,
                socket,
                &self.paths,
            );
            let first = !tab.terminal.has_shells();
            if let Some(role) = role {
                tab.terminal.give_role(role);
            }
            let started = tab.terminal.spawn_behind(&launch, &line)?;
            // Whoever goes to a tree made for an agent finds it there, as
            // after starting one by hand.
            if first && index != self.active {
                tab.terminal.show(launch.in_tab);
            }
            Some(started)
        });
        let Some(id) = started else {
            return self.start_failed(number, "its shell did not start");
        };
        if let Some(start) = self.agent_starts.get_mut(number) {
            start.stage = Stage::Shell { id, seen: false };
            start.since = Instant::now();
            let leader = badge(&start.leader);
            let what = format!("{} in {}", start.who(), start.branch);
            self.flash(NoteKind::Info, format!("{leader} started {what}"));
        }
        Task::none()
    }

    /// Gives up on a start: the user and the agent that asked are told.
    fn start_failed(&mut self, number: u64, why: &str) -> Task<super::Message> {
        if let Some(start) = self.agent_starts.take(number) {
            let label = start.label();
            self.log.note(
                NoteKind::Error,
                format!("{label} not started"),
                vec![why.into()],
            );
            self.flash(NoteKind::Error, format!("✗ {label} not started: {why}"));
            self.messages.notify(
                &start.leader,
                &format!(
                    "{label} was not started: {why}. A worktree that was made stays; the user \
                     removes it."
                ),
            );
        }
        Task::none()
    }

    /// After each message of the app: gives the started agents their task
    /// once they are there, and sees which of them ended.
    pub(super) fn settle_agent_starts(&mut self) -> Task<super::Message> {
        if self.agent_starts.all.is_empty() {
            return Task::none();
        }
        let running: Vec<(u64, u64)> = self
            .agent_starts
            .all
            .iter()
            .filter_map(|s| Some((s.number, s.shell()?)))
            .collect();
        let steps: Vec<_> = running
            .into_iter()
            .map(|(number, shell)| self.settle_start(number, shell))
            .collect();
        self.tell_of_broken_promises();
        Task::batch(steps)
    }

    fn settle_start(&mut self, number: u64, shell: u64) -> Task<super::Message> {
        let agent = self.agent_in(shell);
        let job = self
            .tabs
            .iter()
            .find_map(|tab| tab.terminal.session(shell))
            .map(terminal::Session::job);
        let Some(start) = self.agent_starts.get_mut(number) else {
            return Task::none();
        };
        let Stage::Shell { seen, .. } = &mut start.stage else {
            return Task::none();
        };
        let Some(agent) = agent.filter(|id| id.agent == start.provider.key) else {
            return match job {
                // Back at the shell's prompt, or closed.
                None | Some(Job::Idle) if *seen => self.start_ended(number),
                None => self.start_failed(number, "its shell was closed"),
                Some(_) if !*seen && start.since.elapsed() > SHOWS_UP => {
                    self.start_failed(number, "gf did not see it run in its shell")
                }
                Some(_) => Task::none(),
            };
        };
        if !*seen {
            *seen = true;
            start.since = Instant::now();
        }
        let (leader, since, provider) = (start.leader.clone(), start.since, start.provider);
        let role = start.role.clone();
        // A role with no way of the CLI's own goes with the first task.
        let typed = role.filter(|_| self.role_taken_by(provider) == TakenBy::Message);
        let Some(start) = self.agent_starts.get_mut(number) else {
            return Task::none();
        };
        if start.task.is_some()
            && let Some(address) = self.messages.address(&agent)
            && let Some(task) = self
                .agent_starts
                .get_mut(number)
                .and_then(|s| s.task.take())
        {
            match self.messages.hand(&leader, &address, &task, typed) {
                Ok(Sent::Taken(_)) => {}
                // The team wrote its messages: the user decides first.
                Ok(Sent::AwaitsUser(_)) => {
                    let leader_shell = self
                        .agent_starts
                        .get_mut(number)
                        .map(|start| start.leader_shell);
                    self.flash(
                        NoteKind::Info,
                        format!("{address} gets its task once you let the agents go on"),
                    );
                    if let Some(at) = leader_shell {
                        return self.call_back(at, leader.agent, Call::Writes);
                    }
                }
                Err(refusal) => {
                    // The one that asked is gone, or its session is another now.
                    tracing::debug!(%refusal, "a started agent got no task");
                    if let Some(start) = self.agent_starts.get_mut(number) {
                        start.work = Work::Aside;
                    }
                    self.flash(
                        NoteKind::Error,
                        format!(
                            "{} in {address} has no task: who asked for it is gone",
                            provider.badge
                        ),
                    );
                }
            }
        }
        // Not its fault that it has no task while the user is asked.
        let asked = self.messages.asks_about(&leader.session);
        if let Some(start) = self.agent_starts.get_mut(number)
            && asked
            && start.work == Work::Given
        {
            start.since = Instant::now();
        }
        // Typed, but a dialog came before its Return: not taken either.
        let held = |tab: &crate::repo_tab::RepoTab| tab.terminal.holds_message(shell);
        let held = self.tabs.iter().any(held);
        let Some(start) = self.agent_starts.get_mut(number) else {
            return Task::none();
        };
        if held {
            start.unheard = start.unheard.map(|_| Instant::now());
        } else if start.work != Work::Given {
            start.watched = false;
        }
        let label = start.label();
        let why = if start.watched && since.elapsed() > TAKES_TASK {
            start.watched = false;
            self.messages.told_of(shell);
            "has not taken its task: see what its shell asks"
        } else if start.unheard.is_some_and(|at| at.elapsed() > TELLS) {
            start.unheard = None;
            self.messages.told_of(shell);
            self.messages.notify(
                &leader,
                &format!(
                    "{label} was given your message, but gf hears nothing from it. Its answer may \
                     not come back to you: gf told the user, who has to look at its shell. What it \
                     does is in its worktree."
                ),
            );
            "does not report to gf: see whether its shell asks, or its hooks are off"
        } else {
            return Task::none();
        };
        self.flash(NoteKind::Error, format!("{label} {why}"));
        let asks = gf_agent::Ask::Question("its shell".to_owned());
        self.call_back(shell, provider.key, Call::Asks(asks))
    }

    /// A started agent is gone.
    fn start_ended(&mut self, number: u64) -> Task<super::Message> {
        let Some(start) = self.agent_starts.take(number) else {
            return Task::none();
        };
        let label = start.label();
        let awaits = self.awaited_by(&start);
        let what = if start.work.pending() {
            "ended before it finished your task".to_owned()
        } else if !awaits.is_empty() {
            // The leader was told that it would go on.
            let others = awaits.join(" or ");
            format!("ended. An answer from {others} does not reach it any more")
        } else {
            return Task::none();
        };
        self.messages.notify(
            &start.leader,
            &format!("{label} {what}. What it did is in its worktree."),
        );
        Task::none()
    }

    /// The user stopped the messages while `task` for the agent `to` waited
    /// for them: it never gets it, so the one that gave it is told.
    pub(super) fn task_dropped(&mut self, to: &AgentId, task: &Mail) {
        let shell = self.shell_of(to);
        if let Some(start) = shell.and_then(|shell| self.agent_starts.in_shell(shell)) {
            start.watched = false;
            if start.work == Work::Given {
                start.work = Work::Aside;
            }
        }
        if let Some(sender) = &task.sender {
            let address = self.messages.address(to);
            let address = address.unwrap_or_else(|| to.agent.to_owned());
            self.messages.notify(
                sender,
                &format!(
                    "The user stopped the messages between you and {address}: your task in \
                     message {} was dropped, and it does not have it. Do not wait for its \
                     result.",
                    task.number
                ),
            );
        }
    }

    /// Whether the results for the agent in `leader`, the oldest of them held
    /// since `since` and from the agents `from`, wait for more: each prompt
    /// makes it read all it has again, so those of agents that work side by
    /// side go in one. What an agent does after its result holds that back
    /// no longer.
    pub(super) fn waits_for_results(&self, leader: u64, since: Instant, from: &[&AgentId]) -> bool {
        if since.elapsed() >= BATCH {
            return false;
        }
        let mut all = self.agent_starts.all.iter();
        let mut telling = self.agent_starts.telling.iter();
        telling.any(|(to, id)| *to == leader && !from.contains(&id))
            || all.any(|start| {
                let there = || start.shell().and_then(|shell| self.agent_in(shell));
                start.leader_shell == leader
                    && start.work.pending()
                    && !self.needs_user(start)
                    && !there().is_some_and(|id| from.contains(&&id))
            })
    }

    /// Whether `start` gets nowhere without the user, so that nothing is to
    /// wait for it.
    fn needs_user(&self, start: &Start) -> bool {
        let Some(shell) = start.shell() else {
            return false;
        };
        let mut tabs = self.tabs.iter();
        let asks = tabs
            .find(|tab| tab.terminal.owns(shell))
            .is_some_and(|tab| {
                let activity = tab.terminal.agent_activity(shell);
                tab.terminal.blocked(shell)
                    || matches!(activity, Some(gf_agent::Activity::Asking(_)))
            });
        // It has not taken its task: a dialog of its start, or the user is
        // asked whether it gets it.
        let stuck = start.work == Work::Given
            && (start.since.elapsed() > TAKES_TASK
                || self.messages.asks_about(&start.leader.session));
        asks || stuck
    }

    /// The addresses of the agents that `start` wrote to for its work and
    /// that may still answer.
    fn awaited_by(&self, start: &Start) -> Vec<String> {
        let owing = start.peers.iter().filter(|peer| peer.owes);
        owing
            .filter_map(|peer| self.messages.address(&peer.id))
            .collect()
    }

    /// The turn of a started agent on its work is over: hands its last answer
    /// to the agent that asked. Also when it wrote to that one itself: gf
    /// cannot tell whether that was all.
    pub(super) fn started_turn_over(
        &mut self,
        shell: u64,
        kind: &EventKind,
        payload: &[u8],
    ) -> Task<super::Message> {
        let (cut_short, answer) = match kind {
            EventKind::TurnEnded { message } => {
                let whole = gf_agent::event::last_answer(payload);
                (None, whole.or_else(|| message.clone()))
            }
            // What the hook of a failed turn has in the answer's place is the
            // error.
            EventKind::TurnAborted(why) => (Some(why.clone()), None),
            _ => return Task::none(),
        };
        let Some(agent) = self.agent_in(shell) else {
            return Task::none();
        };
        // A turn that began by itself (what ran in the background is done)
        // while a message was typed: that one is no part of it.
        let mut tabs = self.tabs.iter();
        let typed = tabs.any(|tab| tab.terminal.holds_message(shell));
        let Some(start) = self.agent_starts.in_shell(shell) else {
            return Task::none();
        };
        let mut earlier = None;
        let by_key = matches!(cut_short, Some(Abort::ByUser | Abort::Unknown));
        // The turn it was meant for had just ended by itself, and it met the
        // one that what ran in the background began.
        if by_key && start.key.take().is_some_and(|at| at.elapsed() < KEY_LANDS) {
            let before = &start.tasks_before;
            start.stopped.get_or_insert_with(|| Stopped {
                end: End::Unheard,
                tasks: typed.then(|| before.clone().unwrap_or_default()),
            });
        }
        if let Some(stopped) = &mut start.stopped {
            // Told once. What comes now is no word of the next turn: that
            // begins with a prompt.
            if stopped.end != End::Unheard {
                return Task::none();
            }
            if by_key {
                // The next turn, on the message this one was stopped for,
                // tells.
                stopped.end = End::ByKey;
                if start.work == Work::Taken && stopped.tasks.is_none() {
                    start.work = Work::Given;
                }
                return Task::none();
            }
            stopped.end = End::Reported;
            earlier = stopped.tasks.take();
        } else if typed && start.work == Work::Taken {
            earlier = start.tasks_before.clone();
            if earlier.is_none() {
                return Task::none();
            }
        }
        // Not a turn before its task, nor one for the user.
        if start.work != Work::Taken {
            return Task::none();
        }
        let since = start.unreported.take();
        let tasks = earlier.unwrap_or_else(|| {
            start.work = Work::Answered;
            start.tasks.clone()
        });
        let Some(start) = self.agent_starts.of_shell(shell) else {
            return Task::none();
        };
        let mut tabs = self.tabs.iter();
        let session = tabs.find_map(|tab| tab.terminal.session(shell)?.agent());
        let left_running = session.map_or_else(Vec::new, |s| s.left_running().to_vec());
        let leader_shell = start.leader_shell;
        let report = Report {
            leader_shell,
            from: agent,
            to: start.leader.clone(),
            tasks,
            since_stopped: since.is_some(),
            label: start.label(),
            branch: start.branch.clone(),
            maybe_cut: start.provider.answer_limit().is_some(),
            left_running,
            awaits: self.awaited_by(start),
            cut_short,
        };
        let log = (answer.is_none() && report.cut_short.is_none())
            .then(|| gf_agent::event::answer_log(start.provider, payload))
            .flatten();
        let mut tabs = self.tabs.iter();
        let before = tabs.find(|tab| tab.terminal.owns(shell)).and_then(|tab| {
            let began = since.unwrap_or_else(|| tab.terminal.turn_start(shell));
            Some((tab.repo.clone(), began?))
        });
        // Until it is there, the results before it wait for it.
        let telling = (leader_shell, report.from.clone());
        self.agent_starts.telling.push(telling);
        Task::future(async move {
            let said = async {
                match log {
                    Some(log) => answer_in(&log).await,
                    None => answer,
                }
            };
            let changed = async {
                match before {
                    Some((repo, began)) => {
                        let told = changes(&repo, &began);
                        // The leader waits: an answer without them is better
                        // than a late one.
                        let told = tokio::time::timeout(GIT_TELLS, told).await;
                        told.unwrap_or(Changes::Unknown)
                    }
                    None => Changes::Unknown,
                }
            };
            let (answer, changes) = tokio::join!(said, changed);
            super::Message::AgentStart(Message::Reported(Box::new(report), answer, changes))
        })
    }

    /// Sends the leader what its agent said at the end of its turn.
    fn hand_back(&mut self, report: &Report, answer: Option<String>, changes: Changes) {
        let telling = &mut self.agent_starts.telling;
        let this = |(to, id): &(u64, AgentId)| *to == report.leader_shell && *id == report.from;
        if let Some(at) = telling.iter().position(this) {
            telling.swap_remove(at);
        }
        let answer = answer.as_deref();
        let Some(address) = self.messages.address(&report.to) else {
            return;
        };
        let text = report.text(answer, &changes, false, MAX_TEXT);
        // A turn that failed or was stopped is news at once.
        let may_wait = report.cut_short.is_none();
        let task = report.tasks.last().copied();
        let sent = self
            .messages
            .report(&report.from, &address, &text, task, may_wait);
        match sent {
            Ok(()) => {}
            Err(Refusal::Stopped(_)) => self.flash(
                NoteKind::Info,
                format!(
                    "{}: its turn is over, but {address} is not told, as you stopped the two",
                    report.label
                ),
            ),
            Err(refusal) => {
                // It ended right after its turn.
                tracing::debug!(%refusal, "a started agent's answer goes as a notice");
                self.messages
                    .notify(&report.to, &report.last_words(answer, &changes));
            }
        }
    }
}

/// What an agent's turn left changed in its worktree, whoever changed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Changes {
    Made(Files),
    None,
    /// There is no snapshot to tell it by, or git took too long.
    Unknown,
}

/// The files that differ between two moments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Files {
    count: usize,
    /// The first of them.
    named: Vec<String>,
    /// How many of them are not as in the last commit; `None` when that is
    /// not known.
    uncommitted: Option<usize>,
    /// How many of them are as in the last commit though no commit since
    /// changed them: what they were is thrown away or put away. `None` when
    /// that is not known.
    undone: Option<usize>,
}

/// What became of the tree of a turn since that `began`.
async fn changes(repo: &Repository, began: &TurnStart) -> Changes {
    let folder = &began.folder;
    let (now, paths) = match changed_since(repo, folder, &began.tree).await {
        Ok(Some((_, paths))) if paths.is_empty() => return Changes::None,
        Ok(Some(changed)) => changed,
        Ok(None) => return Changes::Unknown,
        Err(error) => {
            tracing::debug!(%error, "whether a started agent changed files is not known");
            return Changes::Unknown;
        }
    };
    let differ = async |from: Option<&Oid>, to: Option<&Oid>| {
        let paths = repo.changed_between(from?, to?).await.ok()?;
        Some(paths.into_iter().collect::<HashSet<_>>())
    };
    let head = head_of(repo, folder).await;
    let left = differ(head.as_ref(), Some(&now)).await;
    let committed = if head.is_some() && head == began.head {
        Some(HashSet::new())
    } else {
        differ(began.head.as_ref(), head.as_ref()).await
    };
    let how_many = |of: &dyn Fn(&PathBuf) -> bool| paths.iter().filter(|path| of(path)).count();
    let uncommitted = left
        .as_ref()
        .map(|left| how_many(&|path| left.contains(path)));
    let undone = left.zip(committed).map(|(left, committed)| {
        how_many(&|path| !left.contains(path) && !committed.contains(path))
    });
    let name = |path: &PathBuf| {
        let path = repo_path(path).replace(char::is_control, "?");
        truncate_front(&path, PATH_CHARS)
    };
    Changes::Made(Files {
        count: paths.len(),
        named: paths.iter().take(FILES_NAMED).map(name).collect(),
        uncommitted,
        undone,
    })
}

/// The tree that holds `folder` as it is now, and the files in it that are
/// not as in the tree `before`; `None` when gf takes no snapshot of it.
async fn changed_since(
    repo: &Repository,
    folder: &Path,
    before: &Oid,
) -> gf_core::Result<Option<(Oid, Vec<PathBuf>)>> {
    let Some(now) = repo.snapshot_tree(folder).await? else {
        return Ok(None);
    };
    let paths = if now == *before {
        Vec::new()
    } else {
        repo.changed_between(before, &now).await?
    };
    Ok(Some((now, paths)))
}

/// The last commit in the tree that holds `folder`.
pub(super) async fn head_of(repo: &Repository, folder: &Path) -> Option<Oid> {
    let trees = repo.worktrees().await.ok()?;
    tree_holding(&trees, folder).await?.head.clone()
}

/// The deepest of `trees` that holds `folder`.
pub(super) async fn tree_holding<'a>(trees: &'a [Worktree], folder: &Path) -> Option<&'a Worktree> {
    // As git writes the paths of the trees.
    let real = tokio::fs::canonicalize(folder).await.ok();
    let real = real.map(gf_core::tool_path::without_verbatim);
    let real = real.as_deref().unwrap_or(folder);
    trees
        .iter()
        .filter(|t| real.starts_with(&t.path) || folder.starts_with(&t.path))
        .max_by_key(|t| t.path.components().count())
}

/// `Codex`, for whoever reads the status line.
fn badge(id: &AgentId) -> &'static str {
    gf_agent::provider::find(id.agent).map_or(id.agent, |p| p.badge)
}

/// Whose turn is over, and who is told.
#[derive(Debug, Clone)]
pub struct Report {
    /// The shell of the agent that gets it.
    leader_shell: u64,
    from: AgentId,
    to: AgentId,
    /// The messages its tasks came in.
    tasks: Vec<u64>,
    label: String,
    branch: String,
    /// What changed is told since the turn that its leader stopped began, as
    /// nothing told of that one.
    since_stopped: bool,
    /// Why the turn did not get to its end; `None`: it did.
    cut_short: Option<Abort>,
    /// Its agent tells gf only the start of a long answer, and not whether
    /// that is all (Antigravity CLI's status report: 2 KiB).
    maybe_cut: bool,
    /// What it had running in the background as the turn ended, in its words.
    left_running: Vec<String>,
    /// The addresses of those that may still answer it.
    awaits: Vec<String>,
}

/// Background tasks a report names at most.
const TASKS_NAMED: usize = 3;

impl Report {
    /// What gf tells the leader when the agent has ended meanwhile.
    fn last_words(&self, answer: Option<&str>, changes: &Changes) -> String {
        let before = format!("{} ended. It said:\n\n", self.label);
        let room = MAX_TEXT.saturating_sub(before.len());
        before + &self.text(answer, changes, true, room)
    }

    /// What gf saw of the turn's changes, in two lines at most. Not "I
    /// changed": the user or another agent may have.
    fn seen(&self, changes: &Changes) -> String {
        let branch = &self.branch;
        let when = if self.since_stopped {
            "since the turn you interrupted began,"
        } else {
            "in this turn"
        };
        let files = match changes {
            Changes::None => {
                return format!("gf sees no file changed {}.", when.trim_end_matches(','));
            }
            Changes::Unknown => {
                return format!(
                    "gf cannot tell which files changed {when} on {branch}, nor whether \
                     they are committed: see there."
                );
            }
            Changes::Made(files) => files,
        };
        let mut line = format!(
            "gf sees {} changed {when} on {branch}: {}",
            count(files.count as u64, "file"),
            files.named.join(", ")
        );
        let more = files.count.saturating_sub(files.named.len());
        if more > 0 {
            line.push_str(&format!(" and {more} more"));
        }
        let undone = "as in the last commit again: undone, or put away (git stash)";
        let committed = match (files.uncommitted, files.undone) {
            (Some(left), _) if left == files.count => {
                "Not committed: only in the folder of its worktree.".to_owned()
            }
            (Some(0), Some(0)) => "Committed.".to_owned(),
            (Some(left), Some(0)) => format!("{left} of them not committed."),
            (Some(0), Some(back)) if back == files.count => {
                format!("In no new commit, but {undone}.")
            }
            (Some(0), Some(back)) => format!("{back} of them {undone}. The others are committed."),
            (Some(left), Some(back)) => {
                format!("{left} of them not committed, and {back} {undone}.")
            }
            (Some(left @ 1..), None) => {
                format!("{left} of them not committed. Of the others gf cannot tell.")
            }
            _ => "gf cannot tell whether they are committed.".to_owned(),
        };
        format!("{line}.\n{committed}")
    }

    /// What the leader is told, in the agent's name and in at most `max`
    /// bytes. `gone`: the agent has ended, so nothing more can come of it.
    fn text(&self, answer: Option<&str>, changes: &Changes, gone: bool, max: usize) -> String {
        let work = match self.tasks.as_slice() {
            [first @ .., last] if !first.is_empty() => {
                let first: Vec<_> = first.iter().map(u64::to_string).collect();
                format!("the tasks in your messages {} and {last}", first.join(", "))
            }
            _ => "your task".to_owned(),
        };
        let mut text = match &self.cut_short {
            None => format!("My turn on {work} is over."),
            Some(Abort::ByUser) => format!("The user stopped my turn on {work}."),
            Some(Abort::Unknown) => format!(
                "My turn on {work} was cut short, and the work may be half done. gf cannot tell \
                 why: the user may have stopped it, or it failed."
            ),
            Some(Abort::Failed(failure)) => {
                let kind = failure.kind.as_ref();
                let kind = kind.map_or_else(String::new, |kind| format!(" ({kind})"));
                let error = match &failure.text {
                    Some(text) => format!("The error{kind}: {text}\n\n"),
                    None if kind.is_empty() => "gf was not told why. ".to_owned(),
                    None => format!("gf was told no more than the kind of error{kind}. "),
                };
                format!(
                    "My turn on {work} failed; the user did not stop it. {error}The work may be \
                     half done."
                )
            }
        };
        if matches!(self.cut_short, Some(Abort::Failed(_))) && !gone {
            // Claude Code goes on after a usage limit, unless the user said no.
            text.push_str(
                " gf does not try again. You can have me go on with send_message, once what \
                 failed can work again. If I go on by myself, as I may when a usage limit lifts, \
                 you hear from me again.",
            );
        }
        if !self.left_running.is_empty() {
            let named: Vec<_> = self.left_running.iter().take(TASKS_NAMED).collect();
            let named = named.iter().map(|task| format!("“{task}”"));
            let more = self.left_running.len().saturating_sub(TASKS_NAMED);
            let more = (more > 0).then(|| format!("{more} more"));
            let named: Vec<_> = named.chain(more).collect();
            text.push_str(&format!(
                " What I started in the background still ran then: {}.",
                named.join(", ")
            ));
            if !gone {
                // Not "when": it may never end, as a server does not.
                text.push_str(
                    " So this may not be the end of the work: if I go on by myself once that is \
                     done, you hear from me again.",
                );
            }
        }
        if !self.awaits.is_empty() && !gone {
            // Not "when": it may have needed no answer.
            let others = self.awaits.join(" or ");
            text.push_str(&format!(
                " If {others} answers, I go on and you hear from me again."
            ));
        }
        let ask = if gone {
            "I have ended: nobody can be asked for the rest."
        } else {
            "Ask me for the rest with send_message."
        };
        text.push_str("\n\n");
        text.push_str(&self.seen(changes));
        if let Some(answer) = answer {
            text.push_str("\n\nWhat I said last");
            if self.maybe_cut {
                text.push_str(&format!(
                    " (gf gets only the start of a long answer, and cannot tell whether this is \
                     all. {ask})"
                ));
            }
            text.push_str(":\n\n");
            text.push_str(answer);
        } else if self.cut_short.is_none() {
            // Asked for no more than that, it would say it where gf cannot
            // read it once more.
            text.push_str("\n\ngf could not read what I said at the end, if anything. ");
            text.push_str(if gone {
                "I have ended: what I did is in my worktree."
            } else {
                "Ask me with send_message to send it to you with send_message, or see what I did \
                 in my worktree."
            });
        }
        // What gf says comes first and is short: this cuts the answer.
        let cut = mail::cut(&text, max, |missing, _| {
            format!(
                "\n\n(Cut here: the last {missing} characters of my answer did not fit into one \
                 message. {ask})"
            )
        });
        cut.into_owned()
    }
}

/// The end of a session's log that its last answer is looked for in.
const LOG_END: u64 = 1 << 20;

/// The last answer in the log of a Copilot session. Its hook may run before
/// the log is written: waits a moment for the end of the turn.
async fn answer_in(log: &Path) -> Option<String> {
    let mut answer = None;
    for _ in 0..15 {
        match log_end(log).await {
            Ok(end) => {
                let logged = gf_agent::event::logged_answer(&end);
                answer = logged.answer;
                if logged.complete {
                    break;
                }
            }
            Err(e) => tracing::debug!(%e, "an agent's log was not read"),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    answer
}

async fn log_end(log: &Path) -> std::io::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut file = tokio::fs::File::open(log).await?;
    let size = file.metadata().await?.len();
    let from = size.saturating_sub(LOG_END);
    file.seek(std::io::SeekFrom::Start(from)).await?;
    let mut end = Vec::new();
    file.take(LOG_END).read_to_end(&mut end).await?;
    Ok(end)
}

/// A start that can be taken on.
struct Checked {
    repo: Repository,
    provider: &'static Provider,
    ways: Ways,
    role: Option<Assigned>,
    choice: Choice,
}

/// What a tree for a branch can be made from.
#[derive(Debug)]
struct Ways {
    /// The folder new worktrees go in.
    home: PathBuf,
    /// The branch is there, here or on a remote.
    exists: bool,
    from: Option<String>,
    leader_folder: PathBuf,
}

/// `fix/x` for `refs/heads/fix/x`.
fn short_branch(name: &str) -> String {
    let name = name.trim();
    name.strip_prefix("refs/heads/").unwrap_or(name).to_owned()
}

/// Finds the tree of `branch`, or how to make it.
async fn plan(repo: &Repository, branch: &str, ways: Ways) -> Result<Plan, String> {
    let trees = repo.worktrees().await.map_err(|e| e.to_string())?;
    if let Some(tree) = trees.iter().find(|t| t.branch.as_deref() == Some(branch)) {
        if tree.prunable {
            return Err(format!(
                "The folder of {branch}'s worktree is gone. The user can prune it in gf."
            ));
        }
        return Ok(Plan {
            path: tree.path.clone(),
            make: None,
        });
    }
    if let Some(why) = repo
        .check_branch_name(branch)
        .await
        .map_err(|e| e.to_string())?
    {
        return Err(why);
    }
    let folder = worktree_folder_name(branch);
    if folder.is_empty() {
        return Err(format!("`{branch}` gives no folder name."));
    }
    let path = ways.home.join(folder);
    if tokio::fs::symlink_metadata(&path).await.is_ok() {
        return Err(format!(
            "The folder for {branch}'s worktree is there already: {}. Take another branch name.",
            path.display()
        ));
    }
    let start = if ways.exists {
        None
    } else if ways.from.is_some() {
        ways.from
    } else {
        // Where the one that asks is.
        let own = tree_holding(&trees, &ways.leader_folder).await;
        let own = own.ok_or("gf cannot tell which branch you are on: say it with `from`.")?;
        match (&own.branch, &own.head) {
            (Some(branch), Some(_)) => Some(format!("refs/heads/{branch}")),
            (None, Some(head)) => Some(head.to_string()),
            (_, None) => return Err("There is no commit yet to start a branch from.".into()),
        }
    };
    Ok(Plan {
        path,
        make: Some(Make {
            new_branch: !ways.exists,
            start,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gf_agent::Failure;

    fn report(cut_short: Option<Abort>) -> Report {
        let id = |agent, session: &str| AgentId {
            agent,
            session: session.into(),
        };
        Report {
            leader_shell: 1,
            from: id("codex", "x"),
            to: id("claude", "c"),
            tasks: vec![1],
            label: "Codex in fix/a".into(),
            branch: "fix/a".into(),
            since_stopped: false,
            cut_short,
            maybe_cut: false,
            left_running: Vec::new(),
            awaits: Vec::new(),
        }
    }

    fn made() -> Changes {
        Changes::Made(Files {
            count: 1,
            named: vec!["a.rs".into()],
            uncommitted: Some(0),
            undone: Some(0),
        })
    }

    #[test]
    fn the_guide_tells_the_limit_there_is() {
        let told = format!("You can have {LIMIT} agents at a time.");
        assert!(gf_agent::guide::read(Some("lead")).contains(&told));
    }

    #[test]
    fn a_long_answer_fills_the_message_and_says_what_is_missing() {
        let report = report(None);
        // It fits to the byte.
        let head = report.text(Some(""), &made(), false, MAX_TEXT).len();
        let fits = "x".repeat(MAX_TEXT - head);
        let text = report.text(Some(&fits), &made(), false, MAX_TEXT);
        assert_eq!(text.len(), MAX_TEXT);
        assert!(text.ends_with('x'));

        let long = "가".repeat(9000);
        let text = report.text(Some(&long), &made(), false, MAX_TEXT);
        // No more is lost than a letter and the digits of a longer count.
        assert!((MAX_TEXT - 8..=MAX_TEXT).contains(&text.len()));
        let missing = 9000 - text.matches('가').count();
        assert!(
            text.contains(&format!("the last {missing} characters")),
            "{missing}"
        );
        assert!(text.contains("Ask me for the rest with send_message."));
    }

    #[test]
    fn the_last_words_of_an_agent_that_ended_fit_and_offer_nothing_more() {
        let mut report = report(None);
        report.awaits = vec!["claude@main".into()];
        let words = report.last_words(Some(&"가".repeat(9000)), &Changes::None);
        assert!((MAX_TEXT - 8..=MAX_TEXT).contains(&words.len()));
        assert!(words.starts_with("Codex in fix/a ended."));
        for offer in ["send_message", "you hear from me again"] {
            assert!(!words.contains(offer), "{offer}");
        }
        report.cut_short = Some(Abort::Failed(Failure::default()));
        assert!(
            !report
                .last_words(None, &Changes::None)
                .contains("send_message")
        );
    }

    #[test]
    fn a_turn_cut_short_is_told_by_what_is_known_of_it() {
        let told = |why| report(Some(why)).text(None, &Changes::None, false, MAX_TEXT);
        assert_eq!(
            told(Abort::ByUser),
            "The user stopped my turn on your task.\n\ngf sees no file changed in this turn."
        );
        let unknown = told(Abort::Unknown);
        assert!(unknown.contains("cannot tell why"), "{unknown}");
        let failed = |kind, text| told(Abort::Failed(Failure::new(kind, text)));
        let limit = failed(Some("rate_limit"), Some("Your limit resets 1:26am"));
        assert!(
            limit.contains("The error (rate_limit): Your limit resets 1:26am"),
            "{limit}"
        );
        assert!(limit.contains("may be half done"), "{limit}");
        assert!(limit.contains("go on with send_message"), "{limit}");
        assert!(failed(Some("unknown"), None).contains("kind of error (unknown)"));
        assert!(failed(None, None).contains("not told why"));
    }

    #[test]
    fn an_answer_that_may_be_only_its_start_is_told_as_that() {
        let mut report = report(None);
        report.maybe_cut = true;
        let text = report.text(Some("Fixed it."), &Changes::None, false, MAX_TEXT);
        assert!(text.contains("only the start of a long answer"), "{text}");
        assert!(text.ends_with("Fixed it."), "{text}");
    }

    #[test]
    fn an_answer_that_gf_could_not_read_is_told_with_the_way_to_it() {
        let text = report(None).text(None, &made(), false, MAX_TEXT);
        assert!(text.contains("gf could not read what I said"), "{text}");
        assert!(text.contains("to send it to you with send_message"));
        let gone = report(None).last_words(None, &made());
        assert!(gone.contains("gf could not read what I said"), "{gone}");
        assert!(!gone.contains("send_message"), "{gone}");
        // One cut short has none.
        let stopped = report(Some(Abort::ByUser)).text(None, &made(), false, MAX_TEXT);
        assert!(!stopped.contains("could not read"), "{stopped}");
    }

    #[test]
    fn what_changed_is_told_in_two_short_lines_before_the_answer() {
        let told = |count, uncommitted, undone| {
            let files = Files {
                count,
                named: ["a.rs", "b.rs", "c.rs"][..count.min(3)]
                    .iter()
                    .map(|&name| name.into())
                    .collect(),
                uncommitted,
                undone,
            };
            let changes = Changes::Made(files);
            let text = report(None).text(Some("Fixed it."), &changes, false, MAX_TEXT);
            let start = "My turn on your task is over.\n\n";
            let end = "\n\nWhat I said last:\n\nFixed it.";
            let seen = text.strip_prefix(start).and_then(|t| t.strip_suffix(end));
            seen.unwrap_or_else(|| panic!("{text}")).to_owned()
        };
        assert_eq!(
            told(1, Some(0), Some(0)),
            "gf sees 1 file changed in this turn on fix/a: a.rs.\nCommitted."
        );
        assert_eq!(
            told(5, Some(2), Some(0)),
            "gf sees 5 files changed in this turn on fix/a: a.rs, b.rs, c.rs and 2 more.\n2 of \
             them not committed."
        );
        let state = |uncommitted, undone| {
            let told = told(3, uncommitted, undone);
            told.split_once('\n').expect("two lines").1.to_owned()
        };
        let not = "Not committed: only in the folder of its worktree.";
        assert_eq!(state(Some(3), Some(0)), not);
        assert_eq!(state(Some(3), None), not);
        let cannot = "gf cannot tell whether they are committed.";
        assert_eq!(state(None, None), cannot);
        assert_eq!(state(Some(0), None), cannot);
        let again = "as in the last commit again: undone, or put away (git stash)";
        assert_eq!(
            state(Some(0), Some(3)),
            format!("In no new commit, but {again}.")
        );
        assert_eq!(
            state(Some(0), Some(1)),
            format!("1 of them {again}. The others are committed.")
        );
        assert_eq!(
            state(Some(1), Some(1)),
            format!("1 of them not committed, and 1 {again}.")
        );
        assert_eq!(
            state(Some(1), None),
            "1 of them not committed. Of the others gf cannot tell."
        );

        let unknown = report(None).text(None, &Changes::Unknown, false, MAX_TEXT);
        assert!(unknown.contains("gf cannot tell which files changed"));
        assert!(!unknown.contains("Committed"), "no guess: {unknown}");
    }

    fn git(dir: &Path, args: &[&str]) {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(dir)
            .output()
            .expect("git");
        assert!(done.status.success(), "{args:?}: {done:?}");
    }

    #[tokio::test]
    async fn the_files_of_a_turn_are_told_apart_by_whether_they_are_committed() {
        let dir = tempfile::tempdir().expect("dir");
        let root = dir.path();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("write");
        git(root, &["init", "-q", "-b", "main"]);
        write("old", "1");
        git(root, &["add", "."]);
        git(root, &["commit", "-qm", "one"]);
        // Not of this turn: it was there before.
        write("before", "1");
        // In a linked tree, though the handle is the main one's.
        let tree = root.join("tree");
        git(root, &["worktree", "add", "-q", "-b", "fix", "tree"]);
        let repo = Repository::open(root, gf_git::GitRunner::new()).await;
        let repo = repo.expect("a repository");
        let begin = async || TurnStart {
            folder: tree.clone(),
            tree: (repo.snapshot_tree(&tree).await.expect("snapshot")).expect("a tree"),
            head: head_of(&repo, &tree).await,
        };
        let start = begin().await;
        let told = async || changes(&repo, &start).await;
        assert_eq!(told().await, Changes::None);

        let made = |named: &[&str], uncommitted| {
            Changes::Made(Files {
                count: named.len(),
                named: named.iter().map(|&name| name.into()).collect(),
                uncommitted: Some(uncommitted),
                undone: Some(0),
            })
        };
        std::fs::write(tree.join("old"), "2").expect("write");
        std::fs::write(tree.join("new"), "1").expect("write");
        assert_eq!(told().await, made(&["new", "old"], 2));
        git(&tree, &["commit", "-qam", "two"]);
        assert_eq!(told().await, made(&["new", "old"], 1));
        git(&tree, &["add", "."]);
        git(&tree, &["commit", "-qm", "three"]);
        assert_eq!(told().await, made(&["new", "old"], 0));

        // What an earlier turn left is put away: that is no commit.
        std::fs::write(tree.join("old"), "3").expect("write");
        std::fs::write(tree.join("draft"), "1").expect("write");
        let start = begin().await;
        git(&tree, &["stash", "-u"]);
        let undone = |uncommitted, undone| {
            Changes::Made(Files {
                count: 2,
                named: vec!["draft".into(), "old".into()],
                uncommitted: Some(uncommitted),
                undone: Some(undone),
            })
        };
        assert_eq!(changes(&repo, &start).await, undone(0, 2));
        std::fs::write(tree.join("draft"), "2").expect("write");
        assert_eq!(changes(&repo, &start).await, undone(1, 1));
        git(&tree, &["add", "."]);
        git(&tree, &["commit", "-qm", "four"]);
        assert_eq!(changes(&repo, &start).await, undone(0, 1));

        // An agent that moved into another repository in there (a submodule).
        let inner = tree.join("vendor");
        std::fs::create_dir(&inner).expect("folder");
        git(&inner, &["init", "-q"]);
        for name in ["one", "two"] {
            std::fs::write(tree.join(name), "1").expect("write");
        }
        git(&tree, &["add", "one", "two"]);
        let outer = repo.worktree_status(&tree, None).await.expect("status");
        let count = watch::uncommitted_from(&repo, &inner).await;
        assert_eq!(count, Ok(outer.uncommitted.len()));
        assert!(outer.uncommitted.len() >= 2);
    }
}

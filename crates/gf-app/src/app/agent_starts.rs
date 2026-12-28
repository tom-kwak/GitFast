//! Agents that other agents start (`start_agent`, docs/AI_INTEGRATION.md
//! §12.7): gf makes the branch's worktree when there is none, opens its tab
//! behind the one on screen, runs the agent in a shell there, gives it its
//! task as a message, and hands what it says at the end of its turn back to
//! the agent that asked. That one can also end it (`stop_agent`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gf_agent::EventKind;
use gf_agent::Provider;
use gf_agent::call::{Replier, Reply};
use gf_agent::mail::{AgentId, Kind, MAX_TEXT, Mail, Refusal};
use gf_agent::role::{self, Assigned, Prepared, TakenBy};
use gf_core::model::Oid;
use gf_git::Repository;
use iced::Task;

use super::agent_notices::Call;
use super::dialogs::{existing_branches, full_start, worktree_folder_name, worktrees_home};
use super::{App, OpenView, terminals};
use crate::features::command_log::NoteKind;
use crate::features::terminal::{self, Job};
use crate::widgets::format::truncate;

/// Agents one agent may have at work at a time. Each uses the user's tokens.
const LIMIT: usize = 3;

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
    /// Where the agent of start `.0` goes and what its role needs, or why
    /// it does not start; the caller waits for the answer.
    Planned(u64, Result<(Plan, Option<Box<Prepared>>), String>, Replier),
    /// Its worktree is made; which files of `.worktreeinclude` are missing
    /// there.
    Made(u64, PathBuf, Result<Vec<String>, String>),
    /// What an agent said last, and whether it changed files.
    Reported(Report, Option<String>, Changes),
    /// The agent in this shell was stopped, and interrupted before.
    Close(u64),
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
    /// What the command line needs for the role; `None` without one, or when
    /// it goes with the task.
    prepared: Option<Box<Prepared>>,
    /// `None` once it is sent.
    task: Option<String>,
    stage: Stage,
    /// When it came to its stage.
    since: Instant,
    work: Work,
    /// The messages that the tasks of its last turn came in.
    tasks: Vec<u64>,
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
}

impl Start {
    fn shell(&self) -> Option<u64> {
        match self.stage {
            Stage::Shell { id, .. } => Some(id),
            Stage::Tree | Stage::Tab(_) => None,
        }
    }

    /// `Codex`, or `Codex as Reviewer`.
    fn who(&self) -> String {
        let badge = self.provider.badge;
        self.role.as_ref().map_or_else(
            || badge.to_owned(),
            |role| format!("{badge} as {}", role.label()),
        )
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
        let peers = &start.peers;
        let wrote = |mail: &Mail| {
            peers
                .iter()
                .any(|peer| Some(&peer.id) == mail.sender.as_ref())
        };
        // Unless its turn goes on with the tasks it had.
        if start.work != Work::Taken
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
            Ok((repo, provider, ways, role)) => {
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
                    prepared: None,
                    task: Some(wanted.task),
                    stage: Stage::Tree,
                    since: Instant::now(),
                    work: Work::Given,
                    tasks: Vec::new(),
                    works_on: None,
                    peers: Vec::new(),
                    with_user: false,
                    watched: true,
                    unheard: None,
                });
                let replier = replier.clone();
                // Without a way of the CLI's own, the role goes with the task.
                let role = role.filter(|_| self.role_taken_by(provider) != TakenBy::Message);
                let (by, folders) = (self.role_taken_by(provider), self.role_folders());
                Task::future(async move {
                    let planned = async {
                        let plan = plan(&repo, &branch, ways).await?;
                        let Some(role) = role else {
                            return Ok((plan, None));
                        };
                        // Before the worktree is made: without its role the
                        // agent is not started.
                        let prepared =
                            tokio::task::spawn_blocking(move || role::prepare(by, &role, &folders))
                                .await
                                .map_err(|e| e.to_string())
                                .and_then(|made| made.map_err(|e| e.to_string()))
                                .map_err(|e| format!("The role could not be prepared: {e}"))?;
                        Ok((plan, Some(Box::new(prepared))))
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
        let by = gf_agent::provider::find(leader.agent).map_or(leader.agent, |p| p.badge);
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
        let busy = tab.filter(|tab| {
            let activity = tab.terminal.agent_activity(stopped);
            matches!(
                activity,
                Some(gf_agent::Activity::Working | gf_agent::Activity::Asking(_))
            )
        });
        let Some(tab) = busy else {
            return Ok((told, self.close_terminal(stopped)));
        };
        told.push_str(
            " It was at work: the work may be half done, and a command it was running may still \
             go on until it ends.",
        );
        let escape = iced_term::BackendCommand::Write(b"\x1b".to_vec());
        tab.terminal.update(stopped, escape);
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
    ) -> Result<(Repository, &'static Provider, Ways, Option<Assigned>), String> {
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
                 Settings → AGENTS.",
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
        Ok((tab.repo.clone(), provider, ways, role))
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
        planned: Result<(Plan, Option<Box<Prepared>>), String>,
        replier: &Replier,
    ) -> Task<super::Message> {
        let (plan, prepared) = match planned {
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
        start.prepared = prepared;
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
            let made = repo
                .add_worktree(&path, &branch, new_branch, start.as_deref())
                .await
                .map_err(|e| e.to_string());
            // Before the agent runs: it may need them (`.env`).
            let result = match made {
                Ok(()) if include => Ok(match repo.copy_included(&path).await {
                    Ok(copy) => copy.failure_lines(),
                    Err(e) => vec![e.to_string()],
                }),
                Ok(()) => Ok(Vec::new()),
                Err(e) => Err(e),
            };
            super::Message::AgentStart(Message::Made(number, path, result))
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
        result: Result<Vec<String>, String>,
    ) -> Task<super::Message> {
        match result {
            Err(why) => self.start_failed(number, &format!("its worktree was not made: {why}")),
            Ok(missing) => {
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
        let (provider, prepared, assigned) =
            (start.provider, start.prepared.take(), start.role.clone());
        let Some(program) = self.agent_program(provider) else {
            return Task::none();
        };
        let (line, role) = match (prepared, assigned) {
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
            let key = start.leader.agent;
            let leader = gf_agent::provider::find(key).map_or(key, |p| p.badge);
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
            && let Err(refusal) = self.messages.hand(&leader, &address, &task, typed)
        {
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
            "has not taken its task: see what its shell asks"
        } else if start.unheard.is_some_and(|at| at.elapsed() > TELLS) {
            start.unheard = None;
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
        let (end, short) = match kind {
            EventKind::TurnEnded { message } => (End::Over, message),
            EventKind::TurnAborted { message } => (End::Stopped, message),
            _ => return Task::none(),
        };
        let Some(agent) = self.agent_in(shell) else {
            return Task::none();
        };
        let Some(start) = self.agent_starts.in_shell(shell) else {
            return Task::none();
        };
        // Not a turn before its task, nor one for the user.
        if start.work != Work::Taken {
            return Task::none();
        }
        start.work = Work::Answered;
        let Some(start) = self.agent_starts.of_shell(shell) else {
            return Task::none();
        };
        let report = Report {
            from: agent,
            to: start.leader.clone(),
            tasks: start.tasks.clone(),
            label: start.label(),
            branch: start.branch.clone(),
            end,
            awaits: self.awaited_by(start),
        };
        let answer = gf_agent::event::last_answer(payload).or_else(|| short.clone());
        let log = answer
            .is_none()
            .then(|| gf_agent::event::answer_log(start.provider, payload))
            .flatten();
        let mut tabs = self.tabs.iter();
        let before = tabs
            .find(|tab| tab.terminal.owns(shell))
            .and_then(|tab| Some((tab.repo.clone(), tab.terminal.turn_start(shell)?)));
        Task::future(async move {
            let said = async {
                match log {
                    Some(log) => answer_in(&log).await,
                    None => answer,
                }
            };
            let changed = async {
                match before {
                    Some((repo, (folder, tree))) => changes(&repo, &folder, &tree).await,
                    None => Changes::Unknown,
                }
            };
            let (answer, changes) = tokio::join!(said, changed);
            super::Message::AgentStart(Message::Reported(report, answer, changes))
        })
    }

    /// Sends the leader what its agent said at the end of its turn.
    fn hand_back(&mut self, report: &Report, answer: Option<String>, changes: Changes) {
        let work = match report.tasks.as_slice() {
            [first @ .., last] if !first.is_empty() => {
                let first: Vec<_> = first.iter().map(u64::to_string).collect();
                format!("the tasks in your messages {} and {last}", first.join(", "))
            }
            _ => "your task".to_owned(),
        };
        let mut text = match report.end {
            End::Over => format!("My turn on {work} is over."),
            End::Stopped => format!("The user stopped my turn on {work}."),
        };
        match changes {
            Changes::Made => {
                text.push_str(&format!(" My changes are on {}.", report.branch));
            }
            Changes::Unknown => {
                text.push_str(&format!(
                    " What I changed, if anything, is on {}.",
                    report.branch
                ));
            }
            Changes::None => {}
        }
        if !report.awaits.is_empty() {
            // Not "when": it may have needed no answer.
            let others = report.awaits.join(" or ");
            text.push_str(&format!(
                " If {others} answers, I go on and you hear from me again."
            ));
        }
        if let Some(answer) = answer {
            text.push_str(&format!(" What I said last:\n\n{answer}"));
        }
        let Some(address) = self.messages.address(&report.to) else {
            return;
        };
        let sent =
            self.messages
                .report(&report.from, &address, &text, report.tasks.last().copied());
        match sent {
            Ok(()) => {}
            Err(Refusal::Stopped(_)) => self.flash(
                NoteKind::Info,
                format!(
                    "{} is done: {address} is not told, as you stopped the two",
                    report.label
                ),
            ),
            Err(refusal) => {
                // It ended right after its turn.
                tracing::debug!(%refusal, "a started agent's answer goes as a notice");
                let text = format!("{} ended. It said:\n\n{text}", report.label);
                self.messages.notify(&report.to, &text);
            }
        }
    }
}

/// Whether an agent's turn changed files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changes {
    Made,
    None,
    /// There is no snapshot to tell it by.
    Unknown,
}

/// What became of the tree that holds `folder` since it was `before`.
async fn changes(repo: &Repository, folder: &Path, before: &Oid) -> Changes {
    match repo.snapshot_tree(folder).await {
        Ok(Some(now)) if now == *before => Changes::None,
        Ok(Some(_)) => Changes::Made,
        Ok(None) => Changes::Unknown,
        Err(error) => {
            tracing::debug!(%error, "whether a started agent changed files is not known");
            Changes::Unknown
        }
    }
}

/// How the turn of a started agent ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Over,
    Stopped,
}

/// Whose turn is over, and who is told.
#[derive(Debug, Clone)]
pub struct Report {
    from: AgentId,
    to: AgentId,
    /// The messages its tasks came in.
    tasks: Vec<u64>,
    label: String,
    branch: String,
    end: End,
    /// The addresses of those that may still answer it.
    awaits: Vec<String>,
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
        let folder = &ways.leader_folder;
        let real = tokio::fs::canonicalize(folder).await;
        let real = real.as_ref().unwrap_or(folder);
        let own = trees
            .iter()
            .filter(|t| real.starts_with(&t.path) || folder.starts_with(&t.path))
            .max_by_key(|t| t.path.components().count());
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

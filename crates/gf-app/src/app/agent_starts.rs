//! Agents that other agents start (`start_agent`, docs/AI_INTEGRATION.md
//! §12.7): gf makes the branch's worktree when there is none, opens its tab
//! behind the one on screen, runs the agent in a shell there, gives it its
//! task as a message, and hands what it says at the end of its turn back to
//! the agent that asked.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gf_agent::EventKind;
use gf_agent::Provider;
use gf_agent::call::{Replier, Reply};
use gf_agent::mail::{AgentId, MAX_TEXT};
use gf_git::Repository;
use iced::Task;

use super::agent_notices::Call;
use super::dialogs::{existing_branches, full_start, worktree_folder_name, worktrees_home};
use super::{App, OpenView, terminals};
use crate::features::command_log::NoteKind;
use crate::features::terminal::Job;

/// Agents one agent may have at work at a time. Each uses the user's tokens.
const LIMIT: usize = 3;

/// How long an agent's program has to show up in its shell.
const SHOWS_UP: Duration = Duration::from_secs(30);

/// How long its first prompt may take before the user is told: a new folder
/// may have to be trusted first, which only they can do.
const TAKES_TASK: Duration = Duration::from_secs(20);

/// What an agent asked for.
#[derive(Debug, Clone)]
pub(super) struct Wanted {
    pub branch: String,
    pub agent: String,
    pub task: String,
    pub from: Option<String>,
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
    /// Where the agent of start `.0` goes, or why nowhere; the caller waits
    /// for the answer.
    Planned(u64, Result<Plan, String>, Replier),
    /// Its worktree is made; which files of `.worktreeinclude` are missing
    /// there.
    Made(u64, PathBuf, Result<Vec<String>, String>),
    /// What an agent said last, read from the log of its session.
    Reported(Report, Option<String>),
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

/// What became of the work its leader gave it last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// It waits until the agent is free.
    Given,
    Taken,
    /// The leader has its answer.
    Answered,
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
    /// `None` once it is sent.
    task: Option<String>,
    stage: Stage,
    /// When it came to its stage.
    since: Instant,
    work: Work,
    /// It may need the user before it takes its first task: until it took
    /// that, or they were told.
    watched: bool,
}

impl Start {
    fn shell(&self) -> Option<u64> {
        match self.stage {
            Stage::Shell { id, .. } => Some(id),
            Stage::Tree | Stage::Tab(_) => None,
        }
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
    #[cfg(test)]
    pub(super) fn started_long_ago(&mut self) {
        for start in &mut self.all {
            start.since -= Duration::from_secs(60);
        }
    }

    /// Whether one is on its way: something has to look after it though the
    /// app has nothing to do.
    pub(super) fn any_pending(&self) -> bool {
        self.all.iter().any(|s| s.work != Work::Answered)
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

    /// The agent in `leader` gave the one it started in `shell` more work:
    /// it waits for an answer again.
    pub(super) fn more_work(&mut self, leader: u64, shell: u64) {
        for start in &mut self.all {
            if start.leader_shell == leader
                && start.shell() == Some(shell)
                && start.work == Work::Answered
            {
                start.work = Work::Given;
            }
        }
    }

    /// The agent in `shell` wrote to `to` itself: when that is its leader,
    /// it has its answer.
    pub(super) fn wrote(&mut self, shell: u64, to: &AgentId) {
        for start in &mut self.all {
            if start.shell() == Some(shell) && start.leader == *to && start.work == Work::Taken {
                start.work = Work::Answered;
            }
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
            Ok((repo, provider, ways)) => {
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
                    task: Some(wanted.task),
                    stage: Stage::Tree,
                    since: Instant::now(),
                    work: Work::Given,
                    watched: true,
                });
                let replier = replier.clone();
                Task::future(async move {
                    let plan = plan(&repo, &branch, ways).await;
                    super::Message::AgentStart(Message::Planned(number, plan, replier))
                })
            }
            Err(why) => {
                replier.reply(Reply::Refused(why));
                Task::none()
            }
        }
    }

    fn check_start(
        &self,
        shell: u64,
        leader: &AgentId,
        wanted: &Wanted,
    ) -> Result<(Repository, &'static Provider, Ways), String> {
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
                "You have {LIMIT} agents at work, the most gf lets you start: {}. Give one of \
                 them more to do, or ask the user to close one.",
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
        Ok((tab.repo.clone(), provider, ways))
    }

    pub(super) fn on_agent_start(&mut self, message: Message) -> Task<super::Message> {
        match message {
            Message::Planned(number, plan, replier) => self.start_planned(number, plan, &replier),
            Message::Made(number, path, result) => self.tree_made(number, path, result),
            Message::Reported(report, answer) => {
                self.hand_back(&report, answer);
                Task::none()
            }
        }
    }

    fn start_planned(
        &mut self,
        number: u64,
        plan: Result<Plan, String>,
        replier: &Replier,
    ) -> Task<super::Message> {
        let plan = match plan {
            Ok(plan) => plan,
            Err(why) => {
                self.agent_starts.take(number);
                replier.reply(Reply::Refused(why));
                return Task::none();
            }
        };
        let Some(start) = self.agent_starts.get_mut(number) else {
            return Task::none();
        };
        let agent = start.provider.badge;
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

    /// Runs the agent in a new shell of tab `index`, without showing it.
    fn run_started(&mut self, number: u64, index: usize) -> Task<super::Message> {
        let Some(program) = self
            .agent_starts
            .get_mut(number)
            .and_then(|s| s.provider.programs.first())
        else {
            return Task::none();
        };
        #[cfg(not(test))]
        let line = *program;
        #[cfg(test)]
        let line = self.agent_starts.stand_in.as_deref().unwrap_or(program);
        let socket = self
            .agent_socket_ready
            .then_some(self.agent_socket.as_path());
        let started = self.tabs.get_mut(index).and_then(|tab| {
            let launch = terminals::launch(&tab.repo, &self.tokens, &self.settings, socket);
            tab.terminal.spawn_behind(&launch, line)
        });
        let Some(id) = started else {
            return self.start_failed(number, "its shell did not start");
        };
        if let Some(start) = self.agent_starts.get_mut(number) {
            start.stage = Stage::Shell { id, seen: false };
            start.since = Instant::now();
            let key = start.leader.agent;
            let leader = gf_agent::provider::find(key).map_or(key, |p| p.badge);
            let label = start.label();
            self.flash(NoteKind::Info, format!("{leader} started {label}"));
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
            .map(crate::features::terminal::Session::job);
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
        if start.task.is_some()
            && let Some(address) = self.messages.address(&agent)
            && let Some(task) = self
                .agent_starts
                .get_mut(number)
                .and_then(|s| s.task.take())
            && let Err(refusal) = self.messages.hand(&leader, &address, &task)
        {
            // The one that asked is gone, or its session is another now.
            tracing::debug!(%refusal, "a started agent got no task");
            if let Some(start) = self.agent_starts.get_mut(number) {
                start.work = Work::Answered;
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
        let pending = self.messages.waiting(&agent) > 0 || self.tabs.iter().any(held);
        let Some(start) = self.agent_starts.get_mut(number) else {
            return Task::none();
        };
        if start.work == Work::Given && start.task.is_none() && !pending {
            start.work = Work::Taken;
            start.watched = false;
        }
        if !start.watched || !pending || since.elapsed() <= TAKES_TASK {
            return Task::none();
        }
        start.watched = false;
        let label = start.label();
        self.flash(
            NoteKind::Error,
            format!("{label} has not taken its task: see what its shell asks"),
        );
        let asks = gf_agent::Ask::Question("its shell".to_owned());
        self.call_back(shell, provider.key, Call::Asks(asks))
    }

    /// A started agent is gone.
    fn start_ended(&mut self, number: u64) -> Task<super::Message> {
        if let Some(start) = self.agent_starts.take(number)
            && start.work != Work::Answered
        {
            self.messages.notify(
                &start.leader,
                &format!(
                    "{} ended before it finished your task. What it did is in its worktree.",
                    start.label()
                ),
            );
        }
        Task::none()
    }

    /// The turn of a started agent on its work is over: hands its last answer
    /// to the agent that asked, unless it wrote to that one itself.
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
        let more = self.messages.waiting(&agent) > 0;
        let Some(start) = self
            .agent_starts
            .all
            .iter_mut()
            // Not a turn before its task.
            .find(|s| s.shell() == Some(shell) && s.work != Work::Given)
        else {
            return Task::none();
        };
        let done = start.work;
        start.work = if more { Work::Given } else { Work::Answered };
        if done == Work::Answered {
            return Task::none();
        }
        let report = Report {
            from: agent,
            to: start.leader.clone(),
            label: start.label(),
            branch: start.branch.clone(),
            end,
        };
        let answer = gf_agent::event::last_answer(payload).or_else(|| short.clone());
        if answer.is_none()
            && let Some(log) = gf_agent::event::answer_log(start.provider, payload)
        {
            return Task::future(async move {
                let answer = answer_in(&log).await;
                super::Message::AgentStart(Message::Reported(report, answer))
            });
        }
        self.hand_back(&report, answer);
        Task::none()
    }

    /// Sends the leader what its agent said at the end of its turn.
    fn hand_back(&mut self, report: &Report, answer: Option<String>) {
        let outcome = match report.end {
            End::Over => "My turn on your task is over.",
            End::Stopped => "The user stopped my turn on your task.",
        };
        let answer = answer.map_or_else(String::new, |a| format!(" What I said last:\n\n{a}"));
        let text = format!("{outcome} My changes are on {}.{answer}", report.branch);
        let Some(address) = self.messages.address(&report.to) else {
            return;
        };
        if let Err(refusal) = self.messages.send(&report.from, &address, &text) {
            // It ended right after its turn.
            tracing::debug!(%refusal, "a started agent's answer goes as a notice");
            let text = format!("{} ended. It said:\n\n{text}", report.label);
            self.messages.notify(&report.to, &text);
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
    label: String,
    branch: String,
    end: End,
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

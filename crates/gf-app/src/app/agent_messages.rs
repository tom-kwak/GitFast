//! Messages between the agents in gf's shells (docs/AI_INTEGRATION.md §12):
//! answers what `gf-agent-mcp` asks, types each message into the shell of the
//! agent it is for as soon as that one is free, and asks the user when two of
//! them go on for long.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gf_agent::call::{Call, Caller, Replier, Reply, Tool};
use gf_agent::mail::{self, AgentId, Answer, Delivery, Kind, Mail, Post, Present, Question, Sent};
use iced::Task;

use super::App;
use super::agent_notices;
use super::agent_starts::watch::{self, Seen};
use super::agent_starts::{Turn, Wanted};
use crate::features::command_log::NoteKind;
use crate::features::context_menu::{Entry, Menu};
use crate::features::status_line;
use crate::features::terminal;
use crate::features::worktrees::{AgentCard, AgentState};
use crate::widgets::format::{age, capitalized, truncate};

/// Roles `list_agents` names at most: the reply goes into the caller's
/// context.
const ROLES_LISTED: usize = 30;

/// Between a message and its Return. An agent takes both at once for one
/// paste and submits nothing; this was enough for 16 KB in all four.
pub(super) fn return_pause(message: &str) -> Duration {
    Duration::from_millis(150 + 20 * (message.len() as u64 >> 10))
}

/// When a Return that would have answered something else is tried again.
const RETURN_AGAIN: Duration = Duration::from_secs(1);

/// A turn shorter than this has just begun: its length says nothing.
const A_WHILE: Duration = Duration::from_secs(10);

/// How long an agent at rest may say nothing of a message that gf typed before
/// its sender is told. Claude Code keeps one that comes while it compacts, or
/// runs a `!command`, and takes it in after that: a command of 117 s with a
/// long answer took it 136 s.
const SAYS_TAKEN: Duration = Duration::from_secs(300);

/// Longest part of a message the question to the user shows.
const PREVIEW_CHARS: usize = 60;

#[derive(Debug, Clone)]
pub enum Message {
    /// List what the user has to decide.
    Menu,
    /// The user's answer about a pair of agents.
    Answer(u64, Answer),
    /// See whether an agent that a message waits for is free now.
    Look,
    /// The Return after a message in this shell.
    Submit(u64),
    /// The git dir of the repository a folder is in.
    Repository(PathBuf, Option<PathBuf>),
    /// What git told for the agent that lists the others.
    Trees(u64, AgentId, Found, Replier),
}

/// What `list_agents` needs git for.
#[derive(Debug, Clone)]
pub struct Found {
    /// The branches with a worktree, or what to say in their place.
    branches: Result<Vec<String>, &'static str>,
    seen: Seen,
}

/// The repository an agent's folder is in.
#[derive(Debug)]
enum Holder {
    /// Being looked up, off the UI thread.
    Asked,
    /// Its [`gf_git::common_dir_of`].
    Found(Option<PathBuf>),
}

/// Messages that gf typed, until the hook of a prompt says that the agent has
/// them. A dialog may have taken the keys, which no agent tells.
#[derive(Debug)]
struct Typed {
    shell: u64,
    to: AgentId,
    mails: Vec<Mail>,
    /// Since when the agent could have said so.
    since: Instant,
}

/// The app's side of the messages.
#[derive(Debug, Default)]
pub(super) struct Messages {
    post: Post,
    typed: Vec<Typed>,
    /// Of the folders the agents work in now.
    holders: HashMap<PathBuf, Holder>,
}

impl Messages {
    /// How many messages wait until the agent is free.
    pub(super) fn waiting(&self, id: &AgentId) -> usize {
        self.post.waiting(id)
    }

    /// The agent's place, while it can be written to.
    pub(super) fn present(&self, id: &AgentId) -> Option<&Present> {
        self.post.present(id)
    }

    /// Whether `address` is that of agent `id`.
    pub(super) fn goes_by(&self, id: &AgentId, address: &str) -> bool {
        self.post.goes_by(id, address)
    }

    /// Gives a started agent its task, and the role it could not be started
    /// with (`role`).
    pub(super) fn hand(
        &mut self,
        from: &AgentId,
        to: &str,
        text: &str,
        role: Option<gf_agent::role::Assigned>,
    ) -> Result<Sent, mail::Refusal> {
        let sent = match role {
            Some(role) => self.post.hand_as(from, to, text, role),
            None => self.post.hand(from, to, text, None),
        };
        sent.map(|(_, sent)| sent)
    }

    /// Tells an agent what came of its message `task`. `may_wait`: it may be
    /// held back to go with the results of others.
    pub(super) fn report(
        &mut self,
        from: &AgentId,
        to: &str,
        text: &str,
        task: Option<u64>,
        may_wait: bool,
    ) -> Result<(), mail::Refusal> {
        let (to, sent) = self.post.report(from, to, text, task)?;
        if may_wait && let Sent::Taken(number) = sent {
            self.post.let_wait(&to, number);
        }
        Ok(())
    }

    /// Takes back what `from` sent to `to` and that one has not read.
    pub(super) fn take_back(&mut self, from: &AgentId, to: &AgentId) -> usize {
        self.post.take_back(from, to)
    }

    /// Tells an agent something in gf's own name.
    pub(super) fn notify(&mut self, id: &AgentId, text: &str) {
        self.post.notify(id, text);
    }

    /// Takes out what waits for an agent, as it would be typed.
    // The tests that use it run their agents on macOS.
    #[cfg(all(test, target_os = "macos"))]
    pub(super) fn read(&mut self, id: &AgentId) -> Option<String> {
        self.post.deliver(id).map(|delivery| delivery.text)
    }

    /// What was typed so far was typed long ago.
    #[cfg(all(test, unix))]
    pub(super) fn typed_long_ago(&mut self) {
        for typed in &mut self.typed {
            typed.since -= SAYS_TAKEN;
        }
    }

    /// The agent in `shell` took in a prompt with these messages of gf's;
    /// `None` when it does not tell which.
    pub(super) fn taken(&mut self, shell: u64, numbers: Option<&[u64]>) {
        let of_prompt = |typed: &mut Typed| {
            typed.shell == shell
                && numbers.is_none_or(|n| typed.mails.iter().any(|m| n.contains(&m.number)))
        };
        for typed in self.typed.extract_if(.., of_prompt) {
            tracing::info!(shell, messages = ?typed.numbers(), "the agent took them");
        }
    }

    /// What was typed into `shell` is told of otherwise.
    pub(super) fn told_of(&mut self, shell: u64) {
        self.typed.retain(|typed| typed.shell != shell);
    }

    /// Tells the sender of each of these messages, or the one that did not get
    /// it when the sender is gone, that it may be lost. gf does not type it
    /// again: the agent may have it all the same.
    fn may_be_lost(&mut self, typed: &Typed, to: &str) {
        for mail in &typed.mails {
            let Some(sender) = &mail.sender else {
                continue;
            };
            let Mail { number, from, .. } = mail;
            if self.post.present(sender).is_some() {
                let what = match mail.kind {
                    Kind::Report => " (what you said at the end of your turn)",
                    Kind::Message | Kind::Task => "",
                };
                self.post.notify(
                    sender,
                    &format!(
                        "Your message {number} to {to} may be lost{what}. gf typed it, but {to} \
                         did not say that it took it: a dialog may have been open there. gf does \
                         not type it again, as {to} may have it all the same. If it still \
                         matters, send it again with send_message, and say in it that it may \
                         have come before."
                    ),
                );
            } else {
                self.post.notify(
                    &typed.to,
                    &format!(
                        "Message {number} from {from} may not have reached you: gf typed it, but \
                         saw no prompt with it. {from} is not there any more to send it again. \
                         If you did not get it, look at what that agent left in its worktree."
                    ),
                );
            }
        }
    }

    /// Whether a message waits for any agent, or for its word that it has it.
    pub(super) fn any_waits(&self) -> bool {
        !self.typed.is_empty() || self.post.awaited().next().is_some()
    }

    /// The name other agents write to this one by.
    pub(super) fn address(&self, id: &AgentId) -> Option<String> {
        self.post.address(id).map(str::to_owned)
    }

    /// The user gave this agent a prompt of their own.
    pub(super) fn user_spoke(&mut self, agent: &'static str, session: &str) {
        self.post.user_spoke(&AgentId {
            agent,
            session: session.to_owned(),
        });
    }

    /// Whether the user has to decide about what this session sent.
    pub(super) fn asks_about(&self, session: &str) -> bool {
        self.post.questions().any(|q| q.sender.session == session)
    }
}

impl Typed {
    fn numbers(&self) -> Vec<u64> {
        self.mails.iter().map(|mail| mail.number).collect()
    }
}

/// Whom messages to the agent on this card are to.
pub(super) fn card_id(card: &AgentCard) -> AgentId {
    match &card.session {
        Some(session) => AgentId {
            agent: card.key,
            session: session.clone(),
        },
        None => AgentId::fresh(card.key, card.shell),
    }
}

/// `Codex` for `codex@main`.
fn agent_of(address: &str) -> String {
    capitalized(address.split('@').next().unwrap_or(address))
}

impl App {
    /// Answers an agent that asks gf through `gf-agent-mcp`.
    pub(super) fn on_agent_call(&mut self, call: &Call, replier: &Replier) -> Task<super::Message> {
        let Some((shell, id, subagent)) = self.caller(&call.caller) else {
            replier.reply(Reply::NotHere);
            return Task::none();
        };
        // The answer would come to the main agent, which knows nothing of it.
        if subagent {
            replier.reply(Reply::Refused(
                "Only the main agent exchanges messages. Put it into your report instead.".into(),
            ));
            return Task::none();
        }
        self.roll_agents();
        let mut task = Task::none();
        let reply = match &call.tool {
            Tool::ListAgents => return self.list_agents(shell, id, replier.clone()),
            Tool::StartAgent {
                branch,
                agent,
                task,
                from,
                role,
                model,
                effort,
            } => {
                let wanted = Wanted {
                    branch: branch.clone(),
                    agent: agent.clone(),
                    task: task.clone(),
                    from: from.clone(),
                    role: role.clone(),
                    model: model.clone(),
                    effort: effort.clone(),
                };
                return self.start_wanted(shell, &id, wanted, replier);
            }
            Tool::CheckMerge { branches, into } => {
                return self.check_merge(shell, id, branches, into.as_deref(), replier.clone());
            }
            Tool::StopAgent { agent } => match self.stop_started(shell, &id, agent) {
                Ok((told, closing)) => {
                    task = closing;
                    Reply::Done(told)
                }
                Err(why) => Reply::Refused(why),
            },
            Tool::SendMessage {
                to,
                text,
                reply_to,
                interrupt,
            } => {
                // Before anything is sent: a refused call leaves no message.
                let turn = if *interrupt {
                    self.turn_to_stop(shell, to)
                } else {
                    Ok(Turn::Over)
                };
                match turn {
                    Ok(turn) => {
                        let (reply, call) = self.send_from(shell, &id, to, text, *reply_to, turn);
                        task = call;
                        reply
                    }
                    Err(why) => Reply::Refused(why),
                }
            }
        };
        replier.reply(reply);
        task
    }

    /// Sends a message of agent `id`, in `shell`, to the one at `to`, whose
    /// turn is stopped for it unless it is [`Turn::Over`].
    fn send_from(
        &mut self,
        shell: u64,
        id: &AgentId,
        to: &str,
        text: &str,
        reply_to: Option<u64>,
        turn: Turn,
    ) -> (Reply, Task<super::Message>) {
        let own = self.started_at(shell, to).is_some();
        let post = &mut self.messages.post;
        let sent = if own {
            post.hand(id, to, text, reply_to)
        } else {
            post.send(id, to, text, reply_to)
        };
        let (to_id, sent) = match sent {
            Ok(sent) => sent,
            Err(refusal) => return (Reply::Refused(refusal.to_string()), Task::none()),
        };
        self.agent_starts.wrote(shell, &to_id, reply_to);
        if let Sent::Taken(number) = sent
            && turn != Turn::Over
        {
            self.messages.post.hurry(&to_id, number);
        }
        let mut task = Task::none();
        let reply = match sent {
            // Its turn goes on: the message may never come.
            Sent::AwaitsUser(_) => {
                self.flash(
                    NoteKind::Info,
                    format!("{to} gets no more messages until you let the agents go on"),
                );
                task = self.call_back(shell, id.agent, agent_notices::Call::Writes);
                self.sent_reply(id, &to_id, to, sent)
            }
            Sent::Taken(number) if matches!(turn, Turn::On(_) | Turn::Stopping) => {
                if let Turn::On(at) = turn {
                    self.stop_turn(at, id);
                }
                format!(
                    "Message {number} goes to {to} now: gf stops the turn it is on, and nothing \
                     comes back of that one. The work of that turn may be half done, and a \
                     command it had started may still go on until it ends. Should the turn not \
                     stop, gf tells you, and {to} gets the message when it ends."
                )
            }
            Sent::Taken(_) => {
                let mut goes_on = "";
                if let Turn::Helpers(at) = turn {
                    self.let_in(at);
                    goes_on = " It was on no turn of its own, only waiting for what it runs in \
                               the background: that goes on.";
                }
                self.sent_reply(id, &to_id, to, sent) + goes_on
            }
        };
        (Reply::Done(reply), task)
    }

    /// The shell and session of the agent that asks, and whether a subagent
    /// of it does; `None` when it is in none of gf's shells.
    fn caller(&self, caller: &Caller) -> Option<(u64, AgentId, bool)> {
        let provider = gf_agent::provider::find(&caller.provider)?;
        let shell: Option<u64> = if provider.shared_server {
            None
        } else {
            Some(caller.terminal.as_deref()?.parse().ok()?)
        };
        self.tabs
            .iter()
            .flat_map(|tab| tab.terminal.agents())
            .find(|(id, agent, _)| {
                let named = caller.session.as_ref();
                agent.provider == provider
                    && (shell.is_some() || named.is_some())
                    && shell.is_none_or(|shell| *id == shell)
                    && named.is_none_or(|session| *session == agent.id)
            })
            .map(|(shell, agent, _)| {
                let by_subagent = |call: &String| agent.is_subagents_call(call);
                let id = AgentId {
                    agent: provider.key,
                    session: agent.id.clone(),
                };
                let subagent = caller.subagent || caller.call.as_ref().is_some_and(by_subagent);
                (shell, id, subagent)
            })
    }

    /// The agents in gf's shells, with the folder each works in.
    fn agents(&self) -> impl Iterator<Item = (u64, AgentId, PathBuf)> {
        self.tabs.iter().flat_map(|tab| {
            let known = tab.terminal.agents().map(|(shell, agent, folder)| {
                let id = AgentId {
                    agent: agent.provider.key,
                    session: agent.id.clone(),
                };
                (shell, id, folder)
            });
            let fresh = tab.terminal.fresh_agents();
            known.chain(
                fresh.map(|(shell, p, folder)| (shell, AgentId::fresh(p.key, shell), folder)),
            )
        })
    }

    /// The agent in `shell`.
    pub(super) fn agent_in(&self, shell: u64) -> Option<AgentId> {
        let mut agents = self.agents();
        agents.find(|(at, ..)| *at == shell).map(|(_, id, _)| id)
    }

    /// The folder the agent works in.
    pub(super) fn folder_of(&self, id: &AgentId) -> Option<PathBuf> {
        let mut agents = self.agents();
        agents.find(|(_, agent, _)| agent == id).map(|(.., at)| at)
    }

    /// Tells the messages which agents are there now: those that can read
    /// them, in a repository gf has open.
    pub(super) fn roll_agents(&mut self) {
        let agents: Vec<_> = self.agents().collect();
        for (shell, id, _) in &agents {
            let before = AgentId::fresh(id.agent, *shell);
            self.messages.post.named(&before, id);
            let typed = self.messages.typed.iter_mut();
            for mail in typed.flat_map(|typed| &mut typed.mails) {
                if mail.sender.as_ref() == Some(&before) {
                    mail.sender = Some(id.clone());
                }
            }
            self.agent_starts.named(&before, id);
        }
        let present: Vec<Present> = agents
            .into_iter()
            .filter(|(_, id, _)| self.settings_page.exchanges_messages(id.agent))
            .filter_map(|(_, id, folder)| {
                let Some(Holder::Found(git_dir)) = self.messages.holders.get(&folder) else {
                    // One that changed its folder keeps its place meanwhile.
                    return self.messages.post.present(&id).cloned();
                };
                let (repository, place) = self.tree_holding(&folder, git_dir.as_deref())?;
                Some(Present {
                    id,
                    repository,
                    place,
                })
            })
            .collect();
        self.messages.post.roll(present);
    }

    /// The repository `folder` is in, told by the git dir its trees share,
    /// and the branch there: from the open tabs, and from the cards of
    /// their other trees (which are not read while the panel is hidden).
    ///
    /// `git_dir` is that of the repository the folder itself is in: a
    /// submodule or a clone inside a tree is another one. `None` when there
    /// is no `.git` to tell it by.
    fn tree_holding(&self, folder: &Path, git_dir: Option<&Path>) -> Option<(PathBuf, String)> {
        let tabs = || {
            let same =
                |tab: &&super::RepoTab| git_dir.is_none_or(|dir| tab.repo.common_dir() == dir);
            self.tabs.iter().filter(same)
        };
        let cards = tabs().filter_map(|tab| {
            let (depth, name) = tab.worktrees.tree_holding(folder)?;
            Some((depth, tab, name))
        });
        let own = tabs().filter_map(|tab| {
            let root = tab.repo.cwd();
            folder.starts_with(root).then(|| {
                let name = tab.head_label().unwrap_or_else(|| {
                    let name = root.file_name().unwrap_or_default();
                    name.to_string_lossy().into_owned()
                });
                (root.components().count(), tab, name)
            })
        });
        // The deepest, as trees nest; of equals the last, so a tab's own.
        cards
            .chain(own)
            .max_by_key(|(depth, ..)| *depth)
            .map(|(_, tab, name)| (tab.repo.common_dir().to_owned(), name))
    }

    /// After each message of the app: looks up which repositories the agents
    /// are in, as they start and change their folder.
    pub(super) fn follow_agent_repositories(&mut self) -> Task<super::Message> {
        let folders: HashSet<PathBuf> = self.agents().map(|(.., folder)| folder).collect();
        let holders = &mut self.messages.holders;
        holders.retain(|folder, _| folders.contains(folder));
        let new = folders.into_iter().filter(|folder| {
            let new = !holders.contains_key(folder);
            if new {
                holders.insert(folder.clone(), Holder::Asked);
            }
            new
        });
        Task::batch(new.map(|folder| {
            Task::future(async move {
                let git_dir = gf_git::common_dir_of(&folder).await;
                super::Message::AgentMail(Message::Repository(folder, git_dir))
            })
        }))
    }

    /// Answers `list_agents` once the worktrees are read (the cards are not
    /// while their panel is hidden), and the files of the caller's own agents.
    fn list_agents(&self, shell: u64, id: AgentId, replier: Replier) -> Task<super::Message> {
        let repo = self.messages.post.present(&id).and_then(|place| {
            let mut tabs = self.tabs.iter();
            let tab = tabs.find(|tab| tab.repo.common_dir() == place.repository)?;
            Some(tab.repo.clone())
        });
        let looks = self.looks_of(shell);
        Task::future(async move {
            let branches = async {
                let trees = repo.ok_or(watch::UNKNOWN)?;
                let trees = tokio::time::timeout(watch::GIT_ANSWERS, trees.worktrees()).await;
                let trees = trees.map_err(|_| watch::SLOW)?;
                let trees = trees.map_err(|_| watch::UNKNOWN)?;
                let there = trees.into_iter().filter(|tree| !tree.prunable);
                Ok(there.filter_map(|tree| tree.branch).collect())
            };
            let seen = watch::look(looks, watch::GIT_ANSWERS);
            let (branches, seen) = tokio::join!(branches, seen);
            let found = Found { branches, seen };
            super::Message::AgentMail(Message::Trees(shell, id, found, replier))
        })
    }

    /// The other agents `id` can write to, for it to read, and where it can
    /// start more.
    fn agent_list(&self, shell: u64, id: &AgentId, found: &Found) -> String {
        let post = &self.messages.post;
        let Some(own) = post.address(id) else {
            return mail::Refusal::NotHere.to_string();
        };
        let agents: Vec<_> = post
            .others(id)
            .map(|(other, address)| {
                let card = self.agent_cards.iter().find(|c| card_id(c) == *other);
                // A started agent's title stays that of its first task.
                let task = card.and_then(|c| {
                    let given = self.agent_starts.task_of(c.shell);
                    given.or(c.task.as_deref())
                });
                let mut entry = serde_json::json!({
                    "address": address,
                    "works_on": task,
                    "state": match card.map(|c| c.state) {
                        Some(AgentState::Working) => "at work",
                        Some(AgentState::Asking) => "waits for the user's permission",
                        _ => "idle",
                    },
                });
                if let Some(own) = self.started_at(shell, address) {
                    self.add_watched(&mut entry, own, &found.seen);
                }
                entry
            })
            .collect();
        let mut list = serde_json::json!({
            "you": own,
            "agents": agents,
            "branches_with_a_worktree": match &found.branches {
                Ok(branches) => serde_json::json!(branches),
                Err(why) => serde_json::json!(why),
            },
        });
        // It cannot tell otherwise that an answer is there.
        let waiting = post.waiting(id);
        if waiting > 0 {
            let writes = self
                .tabs
                .iter()
                .any(|tab| tab.terminal.owns(shell) && tab.terminal.has_draft(shell));
            let until = if writes {
                "the user has sent or deleted the text in your input"
            } else if self.holds_results(shell, id) {
                "the results of your other agents are in too"
            } else {
                "your turn is over"
            };
            list["messages_wait_for_you"] =
                format!("{waiting}: gf types them in once {until}").into();
        }
        if self.may_start_agents(shell) {
            list["can_start"] = self.startable().map(|p| p.key).collect();
            list["roles"] = self
                .roles()
                .iter()
                .take(ROLES_LISTED)
                .map(|r| {
                    serde_json::json!({
                        "name": r.name,
                        "summary": gf_agent::role::summary(&r.instructions),
                    })
                })
                .collect();
        }
        list.to_string()
    }

    /// What the sender is told of a message of `from` to `id`, at `to`.
    fn sent_reply(&self, from: &AgentId, id: &AgentId, to: &str, sent: Sent) -> String {
        match sent {
            Sent::AwaitsUser(number) => {
                let sent = if self.messages.post.in_team(from, id) {
                    format!("the agents of this work sent {} messages", mail::TEAM_LIMIT)
                } else {
                    format!("you and {to} sent {} messages", mail::LIMIT)
                };
                format!(
                    "Message {number} waits: {sent} without the user. gf asks the user whether \
                     to go on, and delivers it if they agree. Do not send it again. An answer to \
                     it means that they agreed: go on then."
                )
            }
            Sent::Taken(number) => {
                let shell = self.shell_of(id);
                let when = if shell.is_some_and(|s| self.takes_message(s)) {
                    "now".to_owned()
                } else {
                    let why = shell.and_then(|s| self.holds_back(s));
                    let why = why.map_or_else(String::new, |why| format!(": {why}"));
                    format!("as soon as it is free{why}")
                };
                let mut reply = format!("Message {number} goes to {to} {when}.");
                if id.agent == "antigravity" && id.fresh_in().is_some() {
                    reply.push_str(
                        " It was just started and has gf's tools only from its second prompt on: \
                         it cannot answer this one.",
                    );
                }
                reply
            }
        }
    }

    /// Why the agent in `shell` takes no message now, in a clause for other
    /// agents (`it has been at work for 4m`). `None` when it takes one, and
    /// when gf cannot tell why it does not.
    pub(super) fn holds_back(&self, shell: u64) -> Option<String> {
        use gf_agent::{Activity, Ask};
        let mut tabs = self.tabs.iter();
        let terminal = &tabs.find(|tab| tab.terminal.owns(shell))?.terminal;
        if terminal.takes_message(shell) {
            return None;
        }
        let now = Instant::now();
        // Without hooks, what it reports of itself.
        let (activity, turn) = match terminal.agent_activity(shell) {
            Some(activity) => (Some(activity), terminal.agent_turn_age(shell, now)),
            None => match terminal.reported(shell, now) {
                Some((_, activity, turn)) => (Some(activity), turn),
                None => (None, None),
            },
        };
        let writes = "the user has text in its input";
        let writing = terminal.has_draft(shell);
        let why = match activity {
            Some(Activity::Asking(Ask::Tool(_))) => "it waits for the user's permission".into(),
            Some(Activity::Asking(Ask::Question(_))) => "it waits for the user's answer".into(),
            _ if terminal.blocked(shell) => "it waits for the user".into(),
            Some(Activity::Working) if terminal.waits_for_helpers(shell) && !writing => {
                "what it runs in the background is still at work".into()
            }
            Some(Activity::Working) if !terminal.only_helpers_work(shell) => {
                let turn = turn.filter(|turn| *turn >= A_WHILE);
                let mut why = turn.map_or_else(
                    || "it is at work".to_owned(),
                    |turn| format!("it has been at work for {}", age(turn)),
                );
                if writing {
                    why.push_str(&format!(", and {writes}"));
                }
                why
            }
            _ if terminal.stopping(shell) => "gf waits for its turn to stop".into(),
            _ if writing => writes.into(),
            _ if terminal.gets_message(shell) => "it is just getting another message".into(),
            _ if terminal.agent_prompts(shell).is_none_or(|(_, n)| n == 0) => {
                "it has not taken its first prompt yet".into()
            }
            _ => return None,
        };
        Some(why)
    }

    pub(super) fn shell_of(&self, id: &AgentId) -> Option<u64> {
        self.agents()
            .find(|(_, agent, _)| agent == id)
            .map(|(shell, ..)| shell)
    }

    fn takes_message(&self, shell: u64) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.terminal.owns(shell) && tab.terminal.takes_message(shell))
    }

    /// After each message of the app: gives the agents that are free what
    /// waits for them.
    pub(super) fn settle_agent_messages(&mut self) -> Task<super::Message> {
        self.tell_of_lost_messages();
        let free: Vec<(u64, AgentId)> = self
            .messages
            .post
            .awaited()
            .filter_map(|id| Some((self.shell_of(id)?, id)))
            .filter(|(shell, _)| self.takes_message(*shell))
            .filter(|(shell, id)| !self.holds_results(*shell, id))
            .map(|(shell, id)| (shell, id.clone()))
            .collect();
        Task::batch(
            free.into_iter()
                .map(|(shell, id)| self.type_messages(shell, &id)),
        )
    }

    /// Whether all that waits for the agent in `shell` are results that wait
    /// for more.
    fn holds_results(&self, shell: u64, id: &AgentId) -> bool {
        let held = self.messages.post.held(id);
        held.is_some_and(|(since, from)| self.waits_for_results(shell, since, &from))
    }

    /// Tells of the messages that gf typed and whose agent, though it rests,
    /// did not say that it has them.
    fn tell_of_lost_messages(&mut self) {
        let tabs = &self.tabs;
        let may_come = |shell: u64| {
            tabs.iter()
                .filter(|tab| tab.terminal.owns(shell))
                .any(|tab| {
                    let terminal = &tab.terminal;
                    // It goes with what the user writes behind it, or when the
                    // turn is over.
                    terminal.holds_message(shell)
                        || terminal.has_draft(shell)
                        || terminal.in_turn(shell)
                })
        };
        let lost = |typed: &mut Typed| {
            if may_come(typed.shell) {
                typed.since = Instant::now();
            }
            typed.since.elapsed() >= SAYS_TAKEN
        };
        let lost: Vec<Typed> = self.messages.typed.extract_if(.., lost).collect();
        for typed in lost {
            let numbers = typed.numbers();
            tracing::warn!(shell = typed.shell, messages = ?numbers, "the agent did not say that it took them");
            let to = self.messages.address(&typed.to);
            let to = to.unwrap_or_else(|| typed.to.agent.to_owned());
            self.messages.may_be_lost(&typed, &to);
            let numbers: Vec<_> = numbers.iter().map(u64::to_string).collect();
            self.flash(
                NoteKind::Error,
                format!(
                    "{to} did not say that it took message {}: see whether its shell asks something",
                    numbers.join(", ")
                ),
            );
        }
    }

    /// Types what waits for the agent into its shell; the Return follows.
    fn type_messages(&mut self, shell: u64, to: &AgentId) -> Task<super::Message> {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.terminal.owns(shell)) else {
            return Task::none();
        };
        let Some(Delivery { text, mails }) = self.messages.post.deliver(to) else {
            return Task::none();
        };
        self.agent_starts.got(shell, &mails);
        let typed = Typed {
            shell,
            to: to.clone(),
            mails,
            since: Instant::now(),
        };
        tracing::info!(agent = to.agent, shell, messages = ?typed.numbers(), "typed its messages");
        // Before its first event it is not known whether its hooks reach gf.
        let provider = gf_agent::provider::find(to.agent);
        if to.fresh_in().is_none() && provider.is_some_and(|p| !p.events.prompt.is_empty()) {
            self.messages.typed.push(typed);
        }
        let pause = return_pause(&text);
        tab.terminal.type_message(shell, text);
        submit_after(pause, shell)
    }

    pub(super) fn on_agent_mail(&mut self, message: Message) -> Task<super::Message> {
        match message {
            Message::Menu => self.open_message_menu(),
            Message::Answer(pair, answer) => {
                for (to, mail) in self.messages.post.answer(pair, answer) {
                    if mail.kind == Kind::Task {
                        self.task_dropped(&to, &mail);
                    }
                }
                self.flash(
                    NoteKind::Info,
                    match answer {
                        Answer::GoOn => "the agents go on",
                        Answer::Stop => "stopped: the message is dropped",
                    },
                );
                if self.messages.post.questions().next().is_some() {
                    self.open_message_menu()
                } else {
                    Task::none()
                }
            }
            // `settle_agent_messages` does it after each message.
            Message::Look => Task::none(),
            Message::Trees(shell, id, found, replier) => {
                self.roll_agents();
                replier.reply(Reply::Done(self.agent_list(shell, &id, &found)));
                Task::none()
            }
            Message::Repository(folder, git_dir) => {
                if let Some(holder) = self.messages.holders.get_mut(&folder) {
                    *holder = Holder::Found(git_dir);
                    self.refresh_agent_cards();
                }
                Task::none()
            }
            Message::Submit(shell) => {
                let tab = self.tabs.iter_mut().find(|t| t.terminal.owns(shell));
                if tab.is_some_and(|tab| tab.terminal.submit_message(shell)) {
                    submit_after(RETURN_AGAIN, shell)
                } else {
                    Task::none()
                }
            }
        }
    }

    /// Asks the user about two agents that went on for long.
    pub(super) fn open_message_menu(&mut self) -> Task<super::Message> {
        let Some(question) = self.messages.post.questions().next() else {
            self.flash(NoteKind::Info, "no agents wait for you to let them go on");
            return Task::none();
        };
        let sender = self.shell_of(&question.sender);
        self.open_menu(menu(&question, sender))
    }

    /// The status line's button for that question.
    pub(super) fn message_button(&self) -> Option<status_line::AgentButton<super::Message>> {
        let q = self.messages.post.questions().next()?;
        Some(status_line::AgentButton {
            state: Some(AgentState::Asking),
            logo: Some(q.sender.agent),
            label: format!("{} → {}: go on?", agent_of(&q.from), agent_of(&q.to)),
            used: None,
            list: true,
            hint: format!(
                "{} — let them go on or stop them (also `:messages`)",
                title(&q)
            ),
            on: super::Message::AgentMail(Message::Menu),
        })
    }
}

pub(super) fn submit_after(pause: Duration, shell: u64) -> Task<super::Message> {
    Task::perform(tokio::time::sleep(pause), move |()| {
        super::Message::AgentMail(Message::Submit(shell))
    })
}

/// What the user is asked, in a line.
fn title(q: &Question) -> String {
    let others = if q.team {
        " and the agents they work with"
    } else {
        ""
    };
    format!(
        "{} and {}{others} sent {} messages without you",
        q.from,
        q.to,
        q.limit()
    )
}

/// `sender`: the shell of the agent whose message waits.
fn menu(q: &Question, sender: Option<u64>) -> Menu<super::Message> {
    let answer = |answer| super::Message::AgentMail(Message::Answer(q.pair, answer));
    let line = q.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let more = match q.waiting {
        0 | 1 => String::new(),
        n => format!(" (+{})", n - 1),
    };
    let show = sender.map(|shell| super::Message::Terminals(terminal::Message::ShowAgent(shell)));
    Menu {
        title: title(q),
        entries: vec![
            // What it wrote; choosing it goes to where it was written.
            Entry::item(
                'w',
                format!("“{}”{more}", truncate(&line, PREVIEW_CHARS)),
                "show the shell of the agent that wrote it",
                show.clone().unwrap_or(super::Message::AgentMenu),
            )
            .logo(q.sender.agent)
            .enabled(show.is_some()),
            Entry::Separator,
            Entry::item(
                'a',
                "let them go on",
                format!(
                    "gf asks again after {} messages in which you had no part",
                    q.limit()
                ),
                answer(Answer::GoOn),
            ),
            Entry::caution(
                'd',
                "stop them",
                "drops the message; they can write again once you gave one of them a prompt",
                answer(Answer::Stop),
            ),
        ],
    }
}

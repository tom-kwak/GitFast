//! How much of each agent's plan is used, for the status line. While an agent
//! is in use it is told on the side (`gf_agent::limits`). Once that is old,
//! the agent's program is asked in the background, by one gf of all that run
//! (`store::agent_limits`), and only while the window is in front with such
//! an agent open in it.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use gf_agent::Provider;
use gf_agent::limits::{self, Limits, Question, Told, Window};
use iced::Task;

use super::agent_sessions::now;
use super::agents::find_program;
use super::{App, Message};
use crate::features::worktrees::AgentCard;
use crate::store::agent_limits::{FRESH_SECS, stale};
use crate::widgets::{Used, format};

/// How long an agent may take to answer.
const ANSWER_WAIT: Duration = Duration::from_secs(30);

/// The limits as told last, by the agent's key.
#[derive(Debug, Default)]
pub(super) struct Known {
    told: BTreeMap<&'static str, Limits>,
    /// The agents open in gf when this was last looked at.
    open: Vec<&'static str>,
    /// When those of each agent were last stored.
    stored: BTreeMap<&'static str, u64>,
    /// The sessions (agent, session) that no plan pays for: the limits of the
    /// agent are not theirs.
    by_use: HashSet<(&'static str, String)>,
}

impl App {
    /// `session` of `agent` told how it is paid for.
    pub(super) fn take_told(&mut self, agent: &str, session: Option<String>, told: Told) {
        let Some(key) = gf_agent::provider::find(agent).map(|p| p.key) else {
            return;
        };
        let by_use = &mut self.limits.by_use;
        match told {
            Told::Limits(limits) => {
                if let Some(session) = session {
                    by_use.remove(&(key, session));
                }
                self.take_limits(key, limits);
            }
            Told::ByUse => by_use.extend(session.map(|session| (key, session))),
        }
    }

    fn paid_by_use(&self, card: &AgentCard) -> bool {
        let session = card.session.clone();
        session.is_some_and(|session| self.limits.by_use.contains(&(card.key, session)))
    }

    /// `agent` told its limits.
    pub(super) fn take_limits(&mut self, agent: &str, limits: Limits) {
        let Some(agent) = gf_agent::provider::find(agent).map(|p| p.key) else {
            return;
        };
        let known = &mut self.limits;
        let before = known.told.get(agent);
        if before.is_some_and(|l| l.at > limits.at) {
            return;
        }
        // A status line tells several times a second, mostly the same. The
        // time counts too: other gfs ask once it is old.
        let same = before.is_some_and(|l| l.windows == limits.windows);
        let stored = known.stored.get(agent).copied().unwrap_or_default();
        if !same || stored + FRESH_SECS / 5 <= limits.at {
            known.stored.insert(agent, limits.at);
            self.state.tell_limits(agent, limits.clone());
        }
        known.told.insert(agent, limits);
    }

    /// The agents open in gf's shells that a plan may pay for, each kind once.
    fn agent_kinds(&self) -> Vec<&'static str> {
        let cards = self.agent_cards.iter();
        let of_plan = cards.filter(|card| !self.paid_by_use(card));
        let mut kinds: Vec<_> = of_plan.map(|card| card.key).collect();
        kinds.sort_unstable();
        kinds.dedup();
        kinds
    }

    /// After each message: another agent is open than before.
    pub(super) fn follow_agent_kinds(&mut self) -> Task<Message> {
        if self.agent_cards.is_empty() && self.limits.open.is_empty() {
            return Task::none();
        }
        let open = self.agent_kinds();
        if open == self.limits.open {
            return Task::none();
        }
        self.limits.open = open;
        self.look_at_limits()
    }

    /// Whether to look from time to time.
    pub(super) fn watches_limits(&self) -> bool {
        self.window_focused && !self.agent_cards.is_empty()
    }

    /// Sees in the database whether another gf knows better than this one,
    /// or an agent is to be asked.
    pub(super) fn look_at_limits(&mut self) -> Task<Message> {
        // Without a home folder (tests) the agents here are not the user's.
        if !self.watches_limits() || self.agent_home.dir.is_none() {
            return Task::none();
        }
        let now = now();
        let mut looks = Vec::new();
        for agent in self.agent_kinds() {
            let old = self.limits.told.get(agent).is_none_or(|l| stale(l, now));
            if old && limits::question(agent).is_some() {
                let looked = self.writer.look_at_limits(agent, now);
                looks.push(Task::perform(looked, move |looked| {
                    let (stored, ask) = looked.unwrap_or_default();
                    Message::LimitsLooked(agent, stored, ask)
                }));
            }
        }
        Task::batch(looks)
    }

    pub(super) fn on_limits_looked(
        &mut self,
        agent: &'static str,
        stored: Option<Limits>,
        ask: bool,
    ) -> Task<Message> {
        if let Some(stored) = stored {
            let told = &mut self.limits.told;
            if told.get(agent).is_none_or(|l| l.at < stored.at) {
                self.limits.stored.insert(agent, stored.at);
                told.insert(agent, stored);
            }
        }
        let provider = gf_agent::provider::find(agent).filter(|_| ask);
        let Some((provider, question)) = provider.zip(limits::question(agent)) else {
            return Task::none();
        };
        let path = self.agent_home.path.clone();
        let claude = self.agent_home.claude_file();
        let (reply, answer) = tokio::sync::oneshot::channel();
        // No `spawn_blocking`: gf would wait for it as it quits.
        std::thread::spawn(move || {
            let answer = ask_agent(provider, &path, &question, claude.as_deref());
            if answer.is_none() {
                tracing::debug!(agent, "the agent did not tell its limits");
            }
            let _ = reply.send(answer);
        });
        Task::perform(answer, move |answer| {
            Message::LimitsAnswered(agent, answer.unwrap_or_default())
        })
    }

    /// What the agent of `card` used: of the limit of the shortest span, the
    /// share; for an API-key session, the tokens of its session.
    pub(super) fn used(&self, card: &AgentCard, now: u64) -> Option<Used> {
        match reading(
            session_tokens(card),
            self.limits.told.get(card.key),
            self.paid_by_use(card),
            now,
        )? {
            Reading::Share(window) => Some(Used::Share((window.used / 100.0) as f32)),
            Reading::Tokens(tokens) => Some(Used::Tokens(tokens)),
        }
    }

    /// The same in words, with all the limits, for the tooltip.
    pub(super) fn used_text(&self, card: &AgentCard, now: u64) -> Option<String> {
        let name = gf_agent::provider::find(card.key)?.name;
        let limits = self.limits.told.get(card.key);
        match reading(session_tokens(card), limits, self.paid_by_use(card), now)? {
            Reading::Share(_) => about(name, limits?, now),
            Reading::Tokens(tokens) => {
                let tokens = format::amount(tokens);
                Some(format!("{name} · {tokens} tokens in this session"))
            }
        }
    }
}

enum Reading<'a> {
    Share(&'a Window),
    Tokens(u64),
}

fn reading<'a>(
    tokens: Option<u64>,
    limits: Option<&'a Limits>,
    paid_by_use: bool,
    now: u64,
) -> Option<Reading<'a>> {
    if paid_by_use {
        tokens.map(Reading::Tokens)
    } else {
        limits?.nearest(now).map(Reading::Share)
    }
}

fn session_tokens(card: &AgentCard) -> Option<u64> {
    let tokens = card.usage.as_ref()?.tokens;
    (tokens > 0).then_some(tokens)
}

/// What is used in whole percents, and not all before it is.
fn share(window: &Window) -> String {
    let used = if window.used < 100.0 {
        window.used.round().clamp(0.0, 99.0)
    } else {
        100.0
    };
    format!("{used}% used")
}

/// All the limits of agent `name`, for the tooltip.
fn about(name: &str, limits: &Limits, now: u64) -> Option<String> {
    let mut lines: Vec<String> = limits
        .current(now)
        .map(|window| {
            let of = window.of.as_ref().map(|of| format!(" {of}"));
            let resets = window.resets.map(|at| {
                let left = Duration::from_secs(at.saturating_sub(now));
                format!(" · resets in {}", left_text(left))
            });
            format!(
                "{}{} {}{}",
                window.name,
                of.unwrap_or_default(),
                share(window),
                resets.unwrap_or_default()
            )
        })
        .collect();
    if lines.is_empty() {
        return None;
    }
    let ago = Duration::from_secs(now.saturating_sub(limits.at));
    let ago = if ago < Duration::from_secs(60) {
        "just now".to_owned()
    } else {
        format!("{} ago", format::span(ago))
    };
    lines.insert(0, format!("{name} usage limits · {ago}"));
    Some(lines.join("\n"))
}

/// `4d 3h`, or as [`format::span`] within a day.
fn left_text(left: Duration) -> String {
    let hours = left.as_secs() / 3600;
    if hours < 24 {
        format::span(left)
    } else {
        format!("{}d {}h", hours / 24, hours % 24)
    }
}

/// Runs the program of `provider` to ask for its limits (blocking).
/// `claude_file`: where Claude Code keeps what it answered.
fn ask_agent(
    provider: &Provider,
    path: &OsStr,
    question: &Question,
    claude_file: Option<&Path>,
) -> Option<Limits> {
    let program = provider
        .programs
        .iter()
        .find_map(|program| find_program(program, path))?;
    let asked = now();
    let answer = converse(&program, path, question, |line| {
        limits::answered(provider.key, line, now())
    });
    if provider.key != "claude" {
        return answer;
    }
    let text = std::fs::read_to_string(claude_file?).ok()?;
    // It did not ask its server when what it has is from just now.
    limits::claude_file(&text).filter(|l| l.at + FRESH_SECS >= asked)
}

/// Runs `program` until `read` takes one of the lines it writes, it ends, or
/// it takes too long.
fn converse(
    program: &Path,
    path: &OsStr,
    question: &Question,
    read: impl Fn(&str) -> Option<Limits>,
) -> Option<Limits> {
    let mut command = Command::new(program);
    command
        .args(&question.arguments)
        .env("PATH", path)
        // Not the folder gf was started in: an agent reads the settings of
        // the project it runs in.
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // gf itself may run in an agent's shell.
    for name in [
        gf_agent::transport::SOCKET_ENV,
        gf_agent::transport::TERMINAL_ENV,
    ] {
        command.env_remove(name);
    }
    gf_core::tool_path::set_agent_vars(&mut command);
    gf_core::tool_path::hide_console(&mut command);
    let mut child = command.spawn().ok()?;
    let mut input = child.stdin.take();
    if question.input.is_empty() {
        input = None;
    } else if let Some(input) = &mut input {
        let _ = input.write_all(question.input.as_bytes());
    }
    let (sender, lines) = mpsc::channel();
    let output = child.stdout.take()?;
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let end = Instant::now() + ANSWER_WAIT;
    let mut answer = None;
    while answer.is_none()
        && let Ok(line) = lines.recv_timeout(end.saturating_duration_since(Instant::now()))
    {
        answer = read(&line);
    }
    drop(input);
    // One that wrote its last line may have a file to write still.
    while answer.is_none() && Instant::now() < end && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
    answer
}

impl super::agents::Home {
    /// Where Claude Code keeps what it knows of its account.
    fn claude_file(&self) -> Option<PathBuf> {
        let moved: Option<OsString> = self
            .env
            .then(|| gf_core::tool_path::agent_var("CLAUDE_CONFIG_DIR"))
            .flatten()
            .filter(|dir| !dir.is_empty());
        let dir = moved.map(PathBuf::from).or_else(|| self.dir.clone())?;
        Some(dir.join(".claude.json"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(used: f64, resets: u64) -> Window {
        Window {
            name: "5h".into(),
            of: None,
            used,
            resets: Some(resets),
        }
    }

    #[test]
    fn a_tooltip_tells_every_limit_and_how_old_it_is() {
        let mut week = window(99.7, 200_000);
        week.name = "7d".into();
        week.of = Some("gemini".into());
        let limits = Limits {
            windows: vec![window(39.4, 12_000), week],
            at: 1_000,
        };
        assert_eq!(
            about("Claude", &limits, 1_200).as_deref(),
            Some(
                "Claude usage limits · 3m ago\n\
                 5h 39% used · resets in 3h00m\n\
                 7d gemini 99% used · resets in 2d 7h"
            )
        );
        assert_eq!(about("Claude", &limits, 300_000), None);
        assert_eq!(share(&window(104.0, 1)), "100% used");
    }

    #[test]
    fn expired_limits_are_not_replaced_with_session_tokens() {
        let limits = Limits {
            windows: vec![window(40.0, 100)],
            at: 1,
        };
        assert!(reading(Some(1_000), Some(&limits), false, 100).is_none());
    }

    #[test]
    fn tokens_are_shown_only_when_the_session_is_paid_by_use() {
        assert!(matches!(
            reading(Some(1_000), None, true, 0),
            Some(Reading::Tokens(1_000))
        ));
        assert!(reading(Some(1_000), None, false, 0).is_none());
    }

    /// An agent's program that answers as `script` does.
    #[cfg(unix)]
    fn program(dir: &Path, name: &str, script: &str) -> OsString {
        use std::os::unix::fs::PermissionsExt;
        let file = dir.join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).expect("script");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let system = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&system));
        std::env::join_paths(dirs).expect("path")
    }

    #[cfg(unix)]
    #[test]
    fn an_agent_is_asked_without_waiting_for_its_end() {
        let dir = tempfile::tempdir().expect("dir");
        let ask = |key: &str, path: &OsStr, file: Option<&Path>| {
            let provider = gf_agent::provider::find(key).expect("provider");
            let question = limits::question(key).expect("question");
            ask_agent(provider, path, &question, file)
        };
        let start = Instant::now();
        // It goes on until its input ends.
        let codex = r#"read a; read b; read c
echo '{"id":1,"result":{}}'
case "$c" in *rateLimits*) echo '{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":7,"windowDurationMins":300}}}}';; esac
exec cat >/dev/null"#;
        let path = program(dir.path(), "codex", codex);
        let limits = ask("codex", &path, None).expect("answer");
        assert_eq!(limits.windows[0].used, 7.0);

        // Claude Code writes it into its file.
        let file = dir.path().join(".claude.json");
        let claude = format!(
            r#"echo prose; echo "{{\"cachedUsageUtilization\":{{\"fetchedAtMs\":$(date +%s)000,\"utilization\":{{\"five_hour\":{{\"utilization\":39}}}}}}}}" > '{}'"#,
            file.display()
        );
        let path = program(dir.path(), "claude", &claude);
        let limits = ask("claude", &path, Some(&file)).expect("answer");
        assert_eq!(limits.windows[0].used, 39.0);
        // What it kept from long ago is no answer.
        let path = program(dir.path(), "claude", "exit 1");
        let old = r#"{"cachedUsageUtilization":{"fetchedAtMs":5000,"utilization":{"five_hour":{"utilization":1}}}}"#;
        std::fs::write(&file, old).expect("old");
        assert_eq!(ask("claude", &path, Some(&file)), None);
        assert!(start.elapsed() < ANSWER_WAIT);
    }
}

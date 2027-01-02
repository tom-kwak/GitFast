//! Interprets the app's prompt output and runs user-typed Git commands.

use std::path::{Path, PathBuf};

use gf_core::model::RepoId;
use gf_git::GitCommand;
use iced::Task;
use iced::widget::operation;

use super::dialogs::Purpose;
use super::settings::Retry;
use super::{App, Message, Shortcut};
use crate::feature::{Feature, Update};
use crate::features::command_log::NoteKind;
use crate::features::prompt::parse::{BUILTINS, PromptCommand};
use crate::features::prompt::{self, PROMPT_ID};
use crate::git_actions;
use crate::theme;
use crate::widgets::format::truncate;

/// A user-typed command with the working directory and log context chosen at submission.
#[derive(Debug, Clone)]
pub struct GitInvocation {
    args: Vec<String>,
    cwd: PathBuf,
    repo: Option<RepoId>,
}

impl GitInvocation {
    /// Captures the execution context before another tab can become active.
    pub(super) fn new(args: Vec<String>, cwd: PathBuf, repo: Option<RepoId>) -> Self {
        Self { args, cwd, repo }
    }

    /// Lets sign-in check the same URL when it was typed as an argument.
    pub(super) fn args(&self) -> &[String] {
        &self.args
    }
}

impl App {
    /// Applies a prompt input, surfacing parse errors and dispatching valid commands.
    pub(super) fn on_prompt(&mut self, m: prompt::Message) -> Task<Message> {
        // Keys belong to the open menu or window.
        if self.menu.is_some()
            || self.settings_open
            || self.new_session.is_some()
            || self.code_dialog.is_some()
            || self.dialog.is_some()
        {
            return Task::none();
        }
        // ⌘O must open a folder, not type "o" into the prompt.
        if matches!(m, prompt::Message::Input(_)) && self.modifiers.command() {
            return Task::none();
        }
        if matches!(m, prompt::Message::Input(_) | prompt::Message::Submit) {
            self.typing = true;
        }
        let Update { task, output } = self.prompt.update(m);
        let task = task.map(Message::Prompt);
        match output {
            Some(prompt::Output::Run {
                cmd,
                converted_from,
            }) => {
                if let Some(original) = converted_from {
                    self.log.note(
                        NoteKind::Info,
                        format!("'{original}' was typed with the Korean input method"),
                        vec!["converted to the English keys you pressed".into()],
                    );
                }
                Task::batch([task, self.run_prompt_command(cmd)])
            }
            Some(prompt::Output::Invalid { line, error }) => {
                self.log.note(NoteKind::Error, line, vec![error.clone()]);
                self.flash(NoteKind::Error, error);
                task
            }
            None => task,
        }
    }

    pub(super) fn run_prompt_command(&mut self, cmd: PromptCommand) -> Task<Message> {
        match cmd {
            // On the welcome screen the recent list is numbered: `2⏎` opens #2.
            PromptCommand::Git(args) if self.tabs.is_empty() && is_number(&args) => {
                let n: usize = args[0].parse().unwrap_or(0);
                match self.state.recent.get(n.wrapping_sub(1)).cloned() {
                    Some(path) => self.update(Message::Open(path)),
                    None => {
                        self.flash(NoteKind::Error, format!("no recent repository #{n}"));
                        Task::none()
                    }
                }
            }
            PromptCommand::Git(args) => match crate::git_actions::commit_in_box(&args) {
                Some(amend) if self.active_tab().is_some() => self.commit_from_prompt(amend),
                _ => self.run_git_from_prompt(args),
            },
            PromptCommand::Open(None) => self.open_picker(),
            PromptCommand::Open(Some(path)) => self.update(Message::Open(path)),
            PromptCommand::CloseTab => self.close_tab(self.active),
            PromptCommand::SelectTab(i) => {
                let open = self.projects().len();
                if i >= open {
                    self.flash(NoteKind::Error, format!("no tab {} — {open} open", i + 1));
                }
                self.select_project(i)
            }
            PromptCommand::Refresh => self.refresh_active(),
            PromptCommand::Settings => self.toggle_settings(),
            PromptCommand::Theme(name) => {
                match name {
                    Some(n) => match theme::choice(&n) {
                        Some(theme) => self.set_theme(theme),
                        None => self.flash(
                            NoteKind::Error,
                            format!(
                                "unknown theme {n} — try: {}",
                                theme::CHOICES
                                    .iter()
                                    .map(|choice| choice.command)
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        ),
                    },
                    None => self.cycle_theme(false),
                }
                Task::none()
            }
            PromptCommand::ToggleLog => self.on_shortcut(Shortcut::ToggleLog),
            PromptCommand::ToggleRefs => self.on_shortcut(Shortcut::ToggleRefs),
            PromptCommand::ToggleHistory => self.on_shortcut(Shortcut::ToggleHistory),
            PromptCommand::Requests => self.show_requests(),
            PromptCommand::Agents => {
                self.menu_by_key = true;
                let open = self.open_agent_menu();
                self.menu_by_key = false;
                open
            }
            PromptCommand::ConnectAgents => self.look_and_ask_to_connect(),
            PromptCommand::Messages => {
                self.menu_by_key = true;
                let open = self.open_message_menu();
                self.menu_by_key = false;
                open
            }
            PromptCommand::ToggleLocal => self.on_shortcut(Shortcut::ToggleLocal),
            PromptCommand::ClearLog => {
                self.log.clear();
                Task::none()
            }
            PromptCommand::Help => {
                let mut lines: Vec<String> =
                    vec!["Type any git command (the `git` prefix is optional): status, log -5, switch dev …".into()];
                lines.extend(
                    BUILTINS
                        .iter()
                        .map(|(name, help)| format!("{name:<10} {help}")),
                );
                lines.push(
                    "prompt: ↑/↓ history · ⇥ complete · ⌘⏎ commit · Esc leave the prompt".into(),
                );
                lines.push(
                    "panels: ↑/↓ PgUp/PgDn Home/End move · ←/→ ⇥ switch panel · / prompt".into(),
                );
                lines.push(
                    "  history ⇧↑/↓ range · history / files . actions · working tree Space stage · d discard · diff n/p hunk · ⏎ shows a large diff"
                        .into(),
                );
                lines.push(format!(
                    "{} switches between the command log and this tab’s shell",
                    crate::platform::keys::TERMINAL
                ));
                lines.push(format!(
                    "terminal: ⇧F12 move between panel and tab · ⌘⇧T another shell · {} split \
                     · {} shell left/right in a split · ⌘⇧↑/↓ previous/next shell \
                     · × closes a shell · exit removes it",
                    crate::platform::keys::TERMINAL_SPLIT,
                    crate::platform::keys::TERMINAL_PANE,
                ));
                if self.menus_in_window {
                    lines.push(
                        "menus: F10, or Alt and a menu's first letter · ←/→ the menu beside · Esc closes"
                            .into(),
                    );
                }
                use crate::platform::keys::{
                    TERMINAL_CLEAR, TERMINAL_COPY, TERMINAL_FIND, TERMINAL_FIND_NEWER,
                    TERMINAL_FIND_OLDER, TERMINAL_MOVEMENT, TERMINAL_PASTE,
                };
                lines.push(format!(
                    "in a shell: {TERMINAL_COPY} copy · {TERMINAL_PASTE} paste · {TERMINAL_CLEAR} clear · ⇧Enter new line · {TERMINAL_MOVEMENT} · right-click menu"
                ));
                lines.push(format!(
                    "in a shell: {TERMINAL_FIND} find · Enter / {TERMINAL_FIND_OLDER} previous (up) · ⇧Enter / {TERMINAL_FIND_NEWER} next · ⌥⌘C/W/R case/word/regex · Esc closes, the match stays selected"
                ));
                lines.push("main area: drag a tab opened from + (or ⌘⌥[ / ⌘⌥]) to move it".into());
                lines.push("refs: ⌘-click marks branches · ⇧-click or ⇧↑/↓ selects a range · . then d reviews deletion".into());
                lines.push(
                    "file lists: T switches list / tree · ↑/↓ skip open folders · - folds the current folder · Enter unfolds".into(),
                );
                lines.push("⌘F find in history: commits by message or hash, files to see their history · ↑/↓ move · ⇥ commits / files · Enter opens · Esc closes".into());
                lines.push("diff f shows the entire file (diff view) · w ignores whitespace changes · working tree e opens the file in the Files tab · . then v opens the full file in the Files tab, b its blame · diff view s inline / side by side · code view ⌘A select all · ⌘C copy · Esc close".into());
                lines.push("working tree ⌘-click / ⇧-click / ⇧↑/↓ selects several files · ⌘A all · right-click, Space or d acts on all · Esc clears".into());
                lines.push("file viewer ⌘F find · Enter / ⌘G next · ⇧Enter / ⌘⇧G previous · Esc closes search".into());
                lines.push("file viewer ⌥⌘B blame beside the lines · click a commit to find it in the history".into());
                lines.push("file viewer click the text or e to edit a working tree file · ⌘S save · ⌘Z / ⌘⇧Z undo/redo · ⇥ / ⇧⇥ indent · Esc back to viewing".into());
                lines.push("files tab click the text or Enter to type · e from an older version to the current file · Esc back to the list, edits stay · images are previewed".into());
                lines.push("⌘⇧F find in files · ↑/↓ matches · Enter opens the line (Esc comes back) · ⌘⏎ editor · ⌥⌘C/W/R case/word/regex · ⇥ file mask · Esc closes".into());
                lines.push("conflict resolver: 1/2/3 use ours/theirs/both · [/] previous/next conflict · p/n previous/next difference · j next unresolved · e edit block · b show its base · f edit result · ⌘Z / ⌘⇧Z undo/redo a choice · ⏎ continue once all are staged · ↑/↓ PgUp/PgDn scroll · Esc closes".into());
                lines.push(
                    "click a ref for its history · click diff lines to stage just those".into(),
                );
                self.log.note(NoteKind::Info, "help", lines);
                self.state.layout.show_command_log = true;
                operation::focus(PROMPT_ID)
            }
            PromptCommand::Confirms { reset: true } => {
                let n = self.settings.confirm.skip.len();
                self.settings.confirm.skip.clear();
                self.save_settings();
                self.flash(NoteKind::Info, format!("gf asks again for all {n} actions"));
                Task::none()
            }
            PromptCommand::Confirms { reset: false } => {
                let lines = if self.settings.confirm.skip.is_empty() {
                    vec!["every change asks for confirmation (nothing skipped)".into()]
                } else {
                    let mut l = vec![format!(
                        "not asking before: {}",
                        self.settings
                            .confirm
                            .skip
                            .iter()
                            .map(|key| super::confirm_label(key))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )];
                    l.push("`:confirm reset` to be asked again; deletions always ask".into());
                    l
                };
                self.log.note(NoteKind::Info, "confirmations", lines);
                self.state.layout.show_command_log = true;
                Task::none()
            }
            PromptCommand::Worktrees => self.on_shortcut(Shortcut::RefsMode),
            PromptCommand::FindInFiles(text) => self.open_find_in_files(text),
            PromptCommand::Editor(cmd) => {
                if let Some(cmd) = cmd {
                    // `:editor auto` goes back to the first editor found.
                    let auto = cmd.trim().eq_ignore_ascii_case("auto");
                    self.settings.editor.app = if auto { String::new() } else { cmd };
                    self.settings.editor.path = None;
                    self.save_settings();
                }
                let text = self.editor_summary();
                self.flash(NoteKind::Info, text);
                Task::none()
            }
            PromptCommand::Terminal => {
                if self.active_tab().is_none() {
                    self.flash(NoteKind::Info, "open a repository to start its terminal");
                    Task::none()
                } else {
                    self.open_terminal()
                }
            }
            PromptCommand::GixFetch(on) => {
                if let Some(on) = on {
                    self.settings.git.gix_fetch = on;
                    self.save_settings();
                    for tab in &mut self.tabs {
                        tab.repo = tab.repo.clone().with_gix_fetch(on);
                    }
                }
                let text = if self.settings.git.gix_fetch {
                    "fetch uses gix (git when gix can't) — `:gix-fetch off` to use git"
                } else {
                    "fetch uses git — `:gix-fetch on` to fetch in-process with gix"
                };
                self.flash(NoteKind::Info, text);
                Task::none()
            }
            PromptCommand::Undo { list: false } => self.undo_steps(false, 1),
            PromptCommand::Undo { list: true } => self.toggle_undo_list(),
            PromptCommand::Redo => self.undo_steps(true, 1),
            PromptCommand::Pwd => {
                let text = self.active_tab().map_or_else(
                    || "no repository open".to_owned(),
                    |t| t.repo.cwd().display().to_string(),
                );
                self.log.note(NoteKind::Info, "pwd", vec![text]);
                self.state.layout.show_command_log = true;
                Task::none()
            }
            PromptCommand::Quit => self.request_quit(),
        }
    }

    fn run_git_from_prompt(&mut self, args: Vec<String>) -> Task<Message> {
        let tab = self.active_tab();
        let creates_repo = git_actions::creates_repository(&args);
        if tab.is_none() && !creates_repo && !is_global_command(&args) {
            self.flash(
                NoteKind::Error,
                "no repository open — ⌘O to open one, or `clone <url>`",
            );
            return Task::none();
        }
        // clone/init run next to the current repository (or in $HOME) and
        // open the result; everything else runs in the active repository.
        let (cwd, repo) = match tab {
            Some(tab) if !creates_repo => (tab.repo.cwd().to_path_buf(), Some(tab.repo.id())),
            Some(tab) => (
                tab.repo
                    .cwd()
                    .parent()
                    .map_or_else(home_dir, Path::to_path_buf),
                None,
            ),
            None => (home_dir(), None),
        };
        self.run_prompt_git(GitInvocation::new(args, cwd, repo))
    }

    /// Runs or retries the invocation in the directory where the user submitted it.
    pub(super) fn run_prompt_git(&mut self, invocation: GitInvocation) -> Task<Message> {
        let mut cmd = GitCommand::new(&invocation.args)
            .current_dir(&invocation.cwd)
            .echo_stdout();
        if let Some(id) = invocation.repo {
            cmd = cmd.repo(id);
        }
        let runner = self.runner.clone();
        if !self.state.layout.show_command_log {
            self.flash(NoteKind::Info, "running… output in the command log (⌘J)");
        }
        Task::perform(
            async move {
                runner
                    .run(&cmd)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            },
            move |result| Message::GitFinished {
                invocation: invocation.clone(),
                result,
            },
        )
    }

    /// Reports the result and refreshes the originating repository, even after a tab switch.
    pub(super) fn on_prompt_git_finished(
        &mut self,
        invocation: GitInvocation,
        result: Result<(), String>,
    ) -> Task<Message> {
        let repo = invocation.repo;
        let title = format!("git {}", invocation.args.join(" "));
        let mut tasks = Vec::new();
        match result {
            Ok(()) => {
                self.flash(NoteKind::Info, format!("✓ {}", truncate(&title, 50)));
                if let Some(dir) =
                    git_actions::created_repository(&invocation.args, &invocation.cwd)
                {
                    tasks.push(self.update(Message::Open(dir)));
                }
            }
            Err(e) => {
                if let Some(hint) = git_actions::hint_for_error(&invocation.args, &e) {
                    self.log.note(
                        NoteKind::Info,
                        "what to do next",
                        vec![format!("hint: {hint}")],
                    );
                }
                self.flash(
                    NoteKind::Error,
                    format!("✗ {} — see log", truncate(&title, 40)),
                );
                // An HTTPS server wants a login: ask, then run it again.
                if git_actions::needs_login(&e) && git_actions::auth_server(&e).is_some() {
                    let retry = Retry {
                        label: title.clone(),
                        purpose: Purpose::RunGit(invocation),
                        values: Vec::new(),
                    };
                    tasks.push(self.ask_login_for(&title, &e, Some(retry)));
                } else {
                    tasks.push(self.show_failure(&title, &e));
                }
            }
        }
        if let Some(id) = repo {
            tasks.push(self.request_refresh(id));
        }
        Task::batch(tasks)
    }
}

fn is_number(args: &[String]) -> bool {
    matches!(args, [one] if !one.is_empty() && one.bytes().all(|b| b.is_ascii_digit()))
}

fn home_dir() -> PathBuf {
    crate::platform::home_dir().unwrap_or_else(|| PathBuf::from("/"))
}

/// Commands that make sense without a repository.
fn is_global_command(args: &[String]) -> bool {
    matches!(
        args.first().map(String::as_str),
        Some("--version" | "version" | "help" | "config" | "ls-remote")
    )
}

//! What an agent says it works on: the title it gives its terminal
//! (OSC 0/2), without the state mark and the names around it.

use std::borrow::Cow;

use crate::provider::Provider;

/// Longest title kept, in characters.
const MAX_CHARS: usize = 120;

/// The task named in the terminal title `raw`; `None` when it names none
/// (the agent's own name, a folder, a call for the user).
///
/// - Claude Code: `✳ Fix the login error`, `✳ Claude Code` before a prompt.
/// - Codex: `⠹ Fix the login error | gf`, `gf` before a prompt,
///   `[ ! ] Action Required | gf` while it asks.
/// - Copilot: `Fix the login error - GitHub Copilot`, `GitHub Copilot`
///   before a prompt.
pub fn task(provider: &Provider, raw: &str) -> Option<String> {
    // It names its task in its status; its title is the user's to script.
    if provider.reports_status {
        return None;
    }
    let mut title = unmarked(raw);
    if provider.project_in_title {
        title = title.rsplit_once(" | ")?.0;
        if title.contains("Action Required") {
            return None;
        }
    }
    // The shell's own title for the command it runs: `claude --resume …`.
    let command = title.split_whitespace().next()?;
    if provider.programs.contains(&command) || provider.idle_titles.contains(&title) {
        return None;
    }
    let named = provider
        .idle_titles
        .iter()
        .find_map(|own| title.strip_suffix(own)?.strip_suffix(" - "));
    clip(named.unwrap_or(title))
}

/// The task an agent names in its status report ([`Provider::reports_status`]).
pub fn reported(title: &str) -> Option<String> {
    clip(title)
}

/// `raw` without a mark that spins or tells the state: one symbol, then a
/// space.
fn unmarked(raw: &str) -> &str {
    let title = raw.trim();
    match title.split_once(' ') {
        Some((mark, rest))
            if mark.chars().count() == 1
                && !mark.chars().all(|c| c.is_alphanumeric() || c.is_ascii()) =>
        {
            rest.trim_start()
        }
        _ => title,
    }
}

/// The project named in the terminal title `raw`, by its folder's name:
/// `gf` in `⠹ Fix the login error | gf` and, before a prompt, in `gf`.
pub fn project<'a>(provider: &Provider, raw: &'a str) -> Option<&'a str> {
    let title = unmarked(raw);
    provider
        .project_in_title
        .then(|| {
            title
                .rsplit_once(" | ")
                .map_or(title, |(_, project)| project)
        })
        .filter(|p| !p.is_empty())
}

/// Whether the title `raw` says the agent is at work: a mark turns before
/// its name (`⠹ Fix the login error | gf`, `◐ Claude Code`). Codex with only
/// its project there starts up (`⠹ gf`).
pub fn busy(provider: &Provider, raw: &str) -> bool {
    provider.busy_marks.is_some_and(|(first, last)| {
        raw.trim_start()
            .starts_with(|c| (first..=last).contains(&c))
    }) && (task(provider, raw).is_some() || provider.idle_titles.contains(&unmarked(raw)))
}

/// A prompt as the name of its session, until the agent gives it one.
/// `None` for what the user did not write as a task (`/clear`, a notice in
/// tags).
pub fn from_prompt(prompt: &str) -> Option<String> {
    let prompt = by_user(prompt)?;
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.starts_with('/') {
        return None;
    }
    clip(line)
}

/// Tags the agents put around what they send themselves in the place of a
/// prompt; one ending in `*` stands for all that start so. Only known ones: a
/// user's prompt may start with a tag too (`<Button> is misaligned`).
const NOTICE_TAGS: &[&str] = &[
    // gf itself: a message of another agent, the role it types
    crate::mail::TAG,
    crate::role::TAG,
    // Claude Code
    "bash-*",
    "channel",
    "command-*",
    "cross-session-message",
    "ide_*",
    "local-command-*",
    "system-reminder",
    "task-notification",
    "teammate-message",
    "user-prompt-submit-hook",
    // Codex
    "environment_context",
    "skill",
    "subagent_notification",
    "turn_aborted",
    "user_instructions",
    "user_shell_command",
    // Copilot
    "system_notification",
];

/// What Claude Code (2.1.358) types itself, without a tag, once a usage limit
/// that stopped it has lifted: it goes on with what it was asked before. The
/// starts of the two texts it has for that.
const LIMIT_LIFTED: [&str; 2] = [
    "Your claude.ai usage limit has reset. Continue the task",
    "Your claude.ai usage is available again before the usage-limit reset. Continue the task",
];

/// The name of the tag `prompt` starts with.
fn first_tag(prompt: &str) -> Option<&str> {
    let rest = prompt.trim_start().strip_prefix('<')?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')));
    Some(&rest[..end.unwrap_or(rest.len())])
}

/// Whether `prompt` starts with one of [`NOTICE_TAGS`], or is one
/// of [`LIMIT_LIFTED`].
fn is_notice(prompt: &str) -> bool {
    if LIMIT_LIFTED.iter().any(|text| prompt.starts_with(text)) {
        return true;
    }
    let Some(tag) = first_tag(prompt) else {
        return false;
    };
    NOTICE_TAGS
        .iter()
        .any(|known| match known.strip_suffix('*') {
            Some(start) => tag.starts_with(start),
            None => tag == *known,
        })
}

/// What Claude Code (2.1.358) puts before and after each text pasted into a
/// prompt: `<pasted_content id="88b0">` … `</pasted_content id="88b0">`.
const PASTE_MARKS: [&str; 2] = ["<pasted_content id=\"", "</pasted_content id=\""];

/// `prompt` without the [`PASTE_MARKS`].
fn without_paste_marks(prompt: &str) -> Cow<'_, str> {
    let mut left = Cow::Borrowed(prompt);
    for mark in PASTE_MARKS {
        let mut from = 0;
        while let Some(start) = left[from..].find(mark).map(|at| from + at) {
            let id = start + mark.len();
            from = match left[id..].find("\">") {
                Some(end)
                    if left[id..id + end]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric()) =>
                {
                    left.to_mut().replace_range(start..id + end + 2, "");
                    start
                }
                _ => id,
            };
        }
    }
    left
}

/// A prompt as the user wrote it; `None` for one the agent wrote itself, or
/// gf. gf pastes its messages, so they may come with the marks of a paste.
/// Behind those any other tag is the user's: they pasted it.
fn by_user(prompt: &str) -> Option<Cow<'_, str>> {
    if is_notice(prompt) {
        return None;
    }
    let text = without_paste_marks(prompt);
    (first_tag(&text) != Some(crate::mail::TAG)).then_some(text)
}

/// Longest request kept from a prompt, in characters.
const ASKED_CHARS: usize = 300;

/// What the user asked in a prompt, as one line. `None` for a prompt the
/// agent wrote itself: a notice in tags, such as the end of a background
/// task.
pub fn asked(prompt: &str) -> Option<String> {
    let line = by_user(prompt)?
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!line.is_empty()).then(|| crate::event::clip(&line, ASKED_CHARS))
}

/// One line without control characters and line separators (which are not
/// among them), at most [`MAX_CHARS`] long.
pub(crate) fn clip(text: &str) -> Option<String> {
    let text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '\u{2028}' | '\u{2029}' => ' ',
            c => c,
        })
        .collect();
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= MAX_CHARS {
        return Some(text.to_owned());
    }
    let mut cut: String = text.chars().take(MAX_CHARS - 1).collect();
    cut.push('…');
    Some(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{CLAUDE, CODEX, COPILOT};

    #[test]
    fn a_request_is_one_line_of_what_the_user_wrote() {
        let ask = |p: &str| asked(p);
        assert_eq!(
            ask("  add tests\n\n for  totals\n").as_deref(),
            Some("add tests for totals")
        );
        // A command is the user's too; a notice in tags is the agent's.
        assert_eq!(
            ask("/code-review high").as_deref(),
            Some("/code-review high")
        );
        assert_eq!(ask("<task-notification>\ndone"), None);
        // Claude Code's own, word for word.
        for why in [
            "usage limit has reset",
            "usage is available again before the usage-limit reset",
        ] {
            let lifted = format!(
                "Your claude.ai {why}. Continue the task you were working on when the limit was \
                 reached; do not repeat work that is already complete."
            );
            assert_eq!(ask(&lifted), None, "{lifted}");
        }
        assert!(ask("Your claude.ai usage limit has reset. Now fix it").is_some());
        assert_eq!(ask(" \n"), None);
        let long = ask(&"가".repeat(400)).expect("a request");
        assert_eq!(long.chars().count(), ASKED_CHARS);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn a_prompt_that_starts_with_markup_is_the_users() {
        for prompt in [
            "<Button> is misaligned on mobile",
            "<div class=\"x\"> overflows",
            "<app-header> loses its shadow",
            "< 3 results breaks the pager",
        ] {
            assert_eq!(asked(prompt).as_deref(), Some(prompt));
            assert_eq!(from_prompt(prompt).as_deref(), Some(prompt));
        }
        for notice in [
            "<task-notification>\n<task-id>1",
            "\n<system-reminder>x",
            "<command-name>/clear",
            "<local-command-stdout></local-command-stdout>",
            "<teammate-message teammate_id=\"a\">x",
            "<environment_context>\n  <cwd>/w",
        ] {
            assert_eq!(asked(notice), None, "{notice}");
            assert_eq!(from_prompt(notice), None, "{notice}");
        }
    }

    /// As Claude Code 2.1.358 hands it to its hooks. Taken for the user's, a
    /// message would start the count of messages anew each time.
    #[test]
    fn a_message_gf_pasted_is_not_the_users_but_other_pastes_are() {
        let pasted = |text: &str| {
            format!("\n\n<pasted_content id=\"88b0\">\n{text}\n</pasted_content id=\"88b0\">\n")
        };
        let message = "<gf-message from=\"claude@x\" number=\"1\">\nhi\n</gf-message>";
        for prompt in [message.to_owned(), pasted(message)] {
            assert_eq!(asked(&prompt), None, "{prompt}");
            assert_eq!(from_prompt(&prompt), None, "{prompt}");
        }

        let report = pasted("Two tests\nfail.") + "\nLook at it";
        assert_eq!(
            asked(&report).as_deref(),
            Some("Two tests fail. Look at it")
        );
        assert_eq!(from_prompt(&report).as_deref(), Some("Two tests"));
        let log = pasted("<system-reminder> is in my log");
        assert_eq!(
            asked(&log).as_deref(),
            Some("<system-reminder> is in my log")
        );
        // Not the marks, but the user's words.
        for own in [
            "<pasted_content> breaks",
            "<pasted_content id=\"a b\"> breaks",
        ] {
            assert_eq!(asked(own).as_deref(), Some(own));
        }
    }

    /// Left in, they split the line into paragraphs, and the renderer panics
    /// when those differ in direction.
    #[test]
    fn names_and_requests_have_no_paragraph_separators() {
        for sep in [
            '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}', '\u{2029}',
        ] {
            let prompt = format!("שלום{sep}hello");
            assert_eq!(asked(&prompt).as_deref(), Some("שלום hello"));
            let name = from_prompt(&prompt).expect("a name");
            assert!(!name.contains(sep), "{sep:?}");
        }
    }

    // Titles as the CLIs sent them (Claude Code 2.1.355, Codex 0.179.0).
    #[test]
    fn a_title_loses_its_mark_and_project() {
        let task = |p, raw| task(p, raw);
        for raw in ["✳ Git rebase explained", "◐ Git rebase explained"] {
            assert_eq!(task(&CLAUDE, raw).as_deref(), Some("Git rebase explained"));
        }
        for raw in ["Explain git rebase | gf", "⠹ Explain git rebase | gf"] {
            assert_eq!(task(&CODEX, raw).as_deref(), Some("Explain git rebase"));
        }
        assert_eq!(
            task(&CLAUDE, "✳ 로그인 오류 수정").as_deref(),
            Some("로그인 오류 수정")
        );
        // Copilot CLI 1.0.129.
        assert_eq!(
            task(&COPILOT, "Introduction to Git - GitHub Copilot").as_deref(),
            Some("Introduction to Git")
        );
        assert_eq!(
            task(&CLAUDE, "A plan | with a bar").as_deref(),
            Some("A plan | with a bar")
        );
    }

    #[test]
    fn a_title_that_names_no_task_is_none() {
        for (p, raw) in [
            (&CLAUDE, "Claude Code"),
            (&CLAUDE, "✳ Claude Code"),
            (&CLAUDE, "claude --resume 22fefaa4"),
            (&CLAUDE, ""),
            (&CODEX, "gf"),
            (&CODEX, "⠹ gf"),
            (&CODEX, "[ ! ] Action Required | gf"),
            (&COPILOT, "GitHub Copilot"),
        ] {
            assert_eq!(task(p, raw), None, "{raw}");
        }
    }

    #[test]
    fn a_title_names_its_project() {
        for raw in [
            "gf",
            "⠹ gf",
            "⠹ Fix a | b | gf",
            "[ ! ] Action Required | gf",
        ] {
            assert_eq!(project(&CODEX, raw), Some("gf"), "{raw}");
        }
        assert_eq!(project(&CODEX, ""), None);
        assert_eq!(project(&CLAUDE, "✳ A plan | gf"), None);
    }

    #[test]
    fn a_turning_mark_before_a_task_is_work() {
        assert!(busy(&CODEX, "⠹ Explain git rebase | gf"));
        assert!(!busy(&CODEX, "Explain git rebase | gf"));
        assert!(!busy(&CODEX, "⠹ gf"), "starting up");
        assert!(!busy(&CODEX, "[ ! ] Action Required | gf"));
        // Claude Code 2.1.356, also before it has named the task.
        assert!(busy(&CLAUDE, "◐ Git rebase explained"));
        assert!(busy(&CLAUDE, "◑ Claude Code"));
        assert!(!busy(&CLAUDE, "✳ Git rebase explained"));
        assert!(!busy(&CLAUDE, "✳ Claude Code"));
        assert!(!busy(&COPILOT, "◐ GitHub Copilot"));
    }

    #[test]
    fn a_prompt_names_a_session_by_its_first_line() {
        assert_eq!(
            from_prompt("\n  Fix the login\nmore").as_deref(),
            Some("Fix the login")
        );
        assert_eq!(from_prompt("/clear"), None);
        assert_eq!(from_prompt("<task-notification>"), None);
        assert_eq!(from_prompt(" \n"), None);
        let long = from_prompt(&"가".repeat(500)).expect("a name");
        assert_eq!(long.chars().count(), MAX_CHARS);
        assert!(long.ends_with('…'));
    }
}

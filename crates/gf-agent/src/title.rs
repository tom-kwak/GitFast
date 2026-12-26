//! What an agent says it works on: the title it gives its terminal
//! (OSC 0/2), without the state mark and the names around it.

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
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty())?;
    if line.starts_with(['/', '<']) {
        return None;
    }
    clip(line)
}

/// Longest request kept from a prompt, in characters.
const ASKED_CHARS: usize = 300;

/// What the user asked in a prompt, as one line. `None` for a prompt the
/// agent wrote itself: a notice in tags, such as the end of a background
/// task.
pub fn asked(prompt: &str) -> Option<String> {
    if prompt.trim_start().starts_with('<') {
        return None;
    }
    let line = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then(|| crate::event::clip(&line, ASKED_CHARS))
}

/// One line without control characters, at most [`MAX_CHARS`] long.
pub(crate) fn clip(text: &str) -> Option<String> {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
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
        assert_eq!(ask(" \n"), None);
        let long = ask(&"가".repeat(400)).expect("a request");
        assert_eq!(long.chars().count(), ASKED_CHARS);
        assert!(long.ends_with('…'));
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

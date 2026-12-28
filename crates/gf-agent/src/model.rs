//! The model and the effort an agent is started with, when another agent
//! asked for them (docs/AI_INTEGRATION.md §12.7). Both are words from that
//! agent that end up in a shell line: they are checked before anything is
//! made for the start.

use std::io;

use crate::provider::{EffortBy, Provider};
use crate::role::{self, Assigned, Folders, Prepared, TakenBy};

/// Longest name of a model. Those of cloud providers (ARNs) exceed 100.
const MAX_MODEL: usize = 200;

/// A model and an effort that a CLI can be given. Without either the agent
/// follows the user's own settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    provider: &'static Provider,
    model: Option<String>,
    effort: Option<&'static str>,
}

/// What starts an agent, once its files are written.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ready {
    /// Added to the agent's command line, before what its role adds.
    pub args: Vec<String>,
    /// What its role needs; `None` without one.
    pub role: Option<Prepared>,
}

impl Choice {
    /// `model` and `effort` for `provider`; a blank one counts as left out.
    /// Whether there is such a model is the CLI's to say: names change.
    ///
    /// # Errors
    ///
    /// Why the CLI cannot be given one of them, for the agent that asked.
    pub fn new(
        provider: &'static Provider,
        model: Option<&str>,
        effort: Option<&str>,
    ) -> Result<Self, String> {
        let given = |text: Option<&str>| {
            let text = text.map(str::trim).filter(|text| !text.is_empty());
            text.map(str::to_owned)
        };
        let model = given(model);
        if let Some(model) = &model {
            if provider.model.is_none() {
                return Err(format!(
                    "gf cannot choose a model for {}. Leave `model` out.",
                    provider.name
                ));
            }
            if !valid_model(model) {
                return Err(
                    "`model` is no name of a model: it starts with a letter or a digit, and has \
                     only letters, digits and - _ . : / @ [ ] after it. Leave it out for the \
                     user's own setting."
                        .into(),
                );
            }
        }
        let effort = given(effort).map(|asked| {
            let known = provider.effort.as_ref().ok_or_else(|| {
                format!(
                    "gf cannot choose an effort for {}. Leave `effort` out.",
                    provider.name
                )
            })?;
            let mut levels = known.levels.iter().copied();
            levels
                .find(|level| level.eq_ignore_ascii_case(&asked))
                .ok_or_else(|| {
                    format!(
                        "{} has no such `effort`. It takes: {}. Leave it out for the user's own \
                         setting.",
                        provider.name,
                        known.levels.join(", ")
                    )
                })
        });
        Ok(Self {
            provider,
            model,
            effort: effort.transpose()?,
        })
    }

    /// `model opus, effort low`; `None` when neither was asked for.
    pub fn label(&self) -> Option<String> {
        let model = self.model.as_ref().map(|model| format!("model {model}"));
        let effort = self.effort.map(|effort| format!("effort {effort}"));
        let parts: Vec<_> = model.into_iter().chain(effort).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// The options that name them on the command line. An effort that the
    /// CLI reads from a profile is not among them: [`Self::prepare`].
    pub fn args(&self) -> Vec<String> {
        let mut args = Vec::new();
        if let (Some(option), Some(model)) = (self.provider.model, &self.model) {
            args.extend([option.to_owned(), model.clone()]);
        }
        if let (Some(EffortBy::Option(option)), Some(effort)) = (self.effort_by(), self.effort) {
            args.extend([option.to_owned(), effort.to_owned()]);
        }
        args
    }

    fn effort_by(&self) -> Option<EffortBy> {
        self.provider.effort.as_ref().map(|effort| effort.by)
    }

    /// Writes what the agent needs to start this way and with `role`, which
    /// it takes as told. Blocking.
    ///
    /// # Errors
    ///
    /// As [`role::prepare`]. The agent must not be started without it then.
    pub fn prepare(
        &self,
        role: Option<(TakenBy, &Assigned)>,
        folders: &Folders,
    ) -> io::Result<Ready> {
        let mut args = self.args();
        let in_profile = self
            .effort
            .filter(|_| self.effort_by() == Some(EffortBy::Profile));
        let role = match (role, in_profile) {
            // The CLI takes one profile: the role's holds both.
            (Some((by @ TakenBy::Profile, role)), effort) => {
                Some(role::prepare_at(by, role, effort, folders)?)
            }
            (role, effort) => {
                if let Some(effort) = effort {
                    args.extend(role::effort_profile(effort, folders)?);
                }
                role.map(|(by, role)| role::prepare(by, role, folders))
                    .transpose()?
            }
        };
        Ok(Ready { args, role })
    }
}

/// Whether `name` may be put on a command line as a model's: it can be no
/// option, and nothing in it ends the quotes of a shell.
fn valid_model(name: &str) -> bool {
    name.len() <= MAX_MODEL
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:/@[]".contains(c))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::provider::{ALL, ANTIGRAVITY, CLAUDE, CODEX, COPILOT, LEGACY_GEMINI};

    fn folders(dir: &Path) -> Folders {
        Folders {
            data: dir.join("data"),
            codex: Some(dir.join("codex")),
        }
    }

    #[test]
    fn each_cli_is_told_in_its_own_options() {
        let args = |provider| {
            let choice = Choice::new(provider, Some(" some-model "), Some("HIGH"));
            choice.expect("a choice").args().join(" ")
        };
        assert_eq!(args(&CLAUDE), "--model some-model --effort high");
        assert_eq!(args(&COPILOT), "--model some-model --reasoning-effort high");
        assert_eq!(args(&ANTIGRAVITY), "--model some-model --effort high");
        // Its effort goes in a profile.
        assert_eq!(args(&CODEX), "-m some-model");
    }

    #[test]
    fn left_out_or_blank_adds_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        for provider in ALL {
            for blank in [None, Some(""), Some("  ")] {
                let choice = Choice::new(provider, blank, blank).expect("a choice");
                assert_eq!(choice.label(), None);
                let ready = choice.prepare(None, &folders(dir.path())).expect("ready");
                assert_eq!(ready, Ready::default());
            }
        }
        assert!(!dir.path().join("codex").exists(), "no file is written");
    }

    #[test]
    fn a_model_is_a_name_and_nothing_else() {
        for good in [
            "opus",
            "opus[1m]",
            "gpt-5.6-sol",
            "openai/gpt-oss-20b",
            "claude-opus@20260101",
            "arn:aws:bedrock:us-east-1:1:application-inference-profile/a_b",
        ] {
            assert!(Choice::new(&CLAUDE, Some(good), None).is_ok(), "{good}");
        }
        let long = "x".repeat(MAX_MODEL + 1);
        for bad in [
            "-m",
            "--dangerously-skip-permissions",
            "[1m]",
            "a b",
            "a;b",
            "a'b",
            "a\u{2019}b",
            "a\"b",
            "$(x)",
            "a`b",
            "a\\b",
            "a\nb",
            "a\rb",
            "a*",
            "모델",
            &long,
        ] {
            let refused = Choice::new(&CLAUDE, Some(bad), None).expect_err(bad);
            assert!(refused.contains("`model`"), "{refused}");
        }
    }

    #[test]
    fn an_effort_is_one_the_cli_has() {
        // Claude Code would ignore it and go on (2.1.358).
        let refused = Choice::new(&CLAUDE, None, Some("minimal")).expect_err("not Claude's");
        assert!(
            refused.contains("low, medium, high, xhigh, max"),
            "{refused}"
        );
        assert!(Choice::new(&COPILOT, None, Some("minimal")).is_ok());
        assert!(Choice::new(&CLAUDE, None, Some("--effort")).is_err());
    }

    #[test]
    fn a_cli_that_cannot_be_told_is_not_started_without() {
        for (model, effort) in [(Some("x"), None), (None, Some("low"))] {
            let refused = Choice::new(&LEGACY_GEMINI, model, effort).expect_err("no way");
            assert!(refused.contains("out."), "{refused}");
        }
    }

    #[test]
    fn what_was_asked_for_is_said() {
        let label = |model, effort| {
            let choice = Choice::new(&CLAUDE, model, effort).expect("a choice");
            choice.label().expect("a label")
        };
        assert_eq!(label(Some("opus"), Some("low")), "model opus, effort low");
        assert_eq!(label(None, Some("low")), "effort low");
    }

    #[test]
    fn codex_gets_its_effort_and_its_role_in_one_profile() {
        let dir = tempfile::tempdir().expect("dir");
        let folders = folders(dir.path());
        let read = |name: &str| {
            let file = dir.path().join(format!("codex/{name}.config.toml"));
            std::fs::read_to_string(file).expect("a profile")
        };
        let choice = Choice::new(&CODEX, Some("m"), Some("high")).expect("a choice");

        let ready = choice.prepare(None, &folders).expect("ready");
        assert_eq!(ready.args, ["-m", "m", "-p", "gf-effort-high"]);
        assert_eq!(ready.role, None);
        assert_eq!(
            read("gf-effort-high"),
            "model_reasoning_effort = \"high\"\n"
        );

        let role = Assigned::written("Speak Dutch.");
        let by_profile = Some((TakenBy::Profile, &role));
        let ready = choice.prepare(by_profile, &folders).expect("ready");
        assert_eq!(ready.args, ["-m", "m"]);
        let given = ready.role.expect("a role").give.args;
        assert!(given[0] == "-p" && given.len() == 2, "{given:?}");
        let both = read(&given[1]);
        assert!(both.contains("model_reasoning_effort = \"high\"") && both.contains("Dutch"));
        // The role by itself is another profile: no effort gets into it.
        let alone = role::prepare(TakenBy::Profile, &role, &folders).expect("prepared");
        assert_ne!(alone.give.args[1], given[1]);
        assert!(!read(&alone.give.args[1]).contains("effort"));

        // The role goes with the task: the effort still has its profile.
        let typed = Some((TakenBy::Message, &role));
        let ready = choice.prepare(typed, &folders).expect("ready");
        assert_eq!(ready.args, ["-m", "m", "-p", "gf-effort-high"]);
    }
}

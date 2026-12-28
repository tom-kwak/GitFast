//! Roles: a name and instructions the user gives an agent as it starts, and
//! how each CLI takes them (docs/AI_INTEGRATION.md §13). A role is words to
//! the agent, not a permission: it keeps the agent from nothing.

use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toml_edit::DocumentMut;

use crate::mail::harmless;
use crate::provider;

mod samples;

pub use samples::{is_sample, is_untouched_sample, samples};

/// The tag around a role that gf types as a message.
pub const TAG: &str = "gf-role";

/// What such a message ends with.
pub const END: &str = "</gf-role>";

/// Longest name, in characters: it goes on the agent's card.
pub const MAX_NAME: usize = 40;

/// Longest instructions, in bytes: typed as a message they share a prompt
/// with a task ([`crate::mail::MAX_TEXT`]).
pub const MAX_INSTRUCTIONS: usize = 8 << 10;

/// Longest one-line summary, in characters.
const SUMMARY: usize = 100;

/// A named role. Its id stays when it is renamed or edited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Role {
    pub id: String,
    pub name: String,
    pub instructions: String,
}

/// The role called `name`, whatever its case.
pub fn named<'a>(roles: &'a [Role], name: &str) -> Option<&'a Role> {
    let name = name.trim().to_lowercase();
    roles.iter().find(|r| r.name.to_lowercase() == name)
}

/// Why `name` cannot be the name of the role `id` (`None`: a new one) among
/// `roles`.
///
/// # Errors
///
/// The reason, to be shown to the user.
pub fn check_name(name: &str, id: Option<&str>, roles: &[Role]) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the role a name".into());
    }
    if name.chars().count() > MAX_NAME {
        return Err(format!("A role's name has at most {MAX_NAME} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("A role's name is one line".into());
    }
    match named(roles, name) {
        Some(other) if Some(other.id.as_str()) != id => {
            Err(format!("There is a role called {} already", other.name))
        }
        _ => Ok(()),
    }
}

/// Why `text` cannot be a role's instructions.
///
/// # Errors
///
/// The reason, to be shown to the user.
pub fn check_instructions(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("Write the instructions first".into());
    }
    if text.trim().len() > MAX_INSTRUCTIONS {
        return Err(format!(
            "The instructions are longer than {} KiB: put the details in a file and name it",
            MAX_INSTRUCTIONS >> 10
        ));
    }
    Ok(())
}

/// A name for a copy of the role called `base` that none of `roles` has.
pub fn free_name(base: &str, roles: &[Role]) -> String {
    (1..)
        .map(|n| {
            let suffix = if n == 1 {
                " copy".to_owned()
            } else {
                format!(" copy {n}")
            };
            let room = MAX_NAME.saturating_sub(suffix.len());
            let base: String = base.chars().take(room).collect();
            format!("{}{suffix}", base.trim_end())
        })
        .find(|name| named(roles, name).is_none())
        .unwrap_or_default()
}

/// The first line of `instructions`, short: what a role is for.
pub fn summary(instructions: &str) -> String {
    let line = instructions
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let mut chars = line.chars();
    let short: String = chars.by_ref().take(SUMMARY).collect();
    if chars.next().is_some() {
        format!("{short}…")
    } else {
        short
    }
}

/// The role a session was started with, as it is remembered: the
/// instructions are those it got, whatever became of the role since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assigned {
    /// The role it was; `None` for one written for this session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub instructions: String,
    /// How the session got it; `None` while it has not, as gf is still to
    /// type it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub given: Option<TakenBy>,
}

impl Assigned {
    /// Instructions written for one session.
    pub fn written(instructions: &str) -> Self {
        Self {
            id: None,
            name: None,
            instructions: instructions.trim().to_owned(),
            given: None,
        }
    }

    /// `role` with instructions changed for one session. Without its id, so
    /// that going on with the session keeps them.
    pub fn changed(role: &Role) -> Self {
        Self {
            name: Some(role.name.clone()),
            ..Self::written(&role.instructions)
        }
    }

    /// Its name on screen.
    pub fn label(&self) -> &str {
        self.name.as_deref().unwrap_or("custom role")
    }
}

impl From<&Role> for Assigned {
    fn from(role: &Role) -> Self {
        Self {
            id: Some(role.id.clone()),
            name: Some(role.name.clone()),
            instructions: role.instructions.trim().to_owned(),
            given: None,
        }
    }
}

/// How a CLI takes a role.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TakenBy {
    /// `--append-system-prompt-file <file>` (Claude Code).
    SystemPromptFile,
    /// `developer_instructions` in a profile of its own, `-p` (Codex).
    Profile,
    /// A folder of instruction files named by
    /// `COPILOT_CUSTOM_INSTRUCTIONS_DIRS`.
    InstructionsDir,
    /// gf types it as the first message: the CLI has no way of its own, or
    /// the user's shell cannot take one.
    Message,
}

/// The variable Copilot reads more instruction folders from.
pub const INSTRUCTION_DIRS: &str = "COPILOT_CUSTOM_INSTRUCTIONS_DIRS";

/// What it takes to start an agent with its role.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Give {
    /// Added to the agent's command line.
    pub args: Vec<String>,
    /// Set for the agent's program alone; a list the user has stays behind it.
    pub env: Option<(&'static str, String)>,
    /// Typed once the agent is at its prompt.
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prepared {
    pub give: Give,
    /// The role the agent has in its conversation then.
    pub holds: Option<Assigned>,
    /// What the user should know: the role is not quite what they chose.
    pub note: Option<String>,
}

/// The folders role files go in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folders {
    /// gf's own data folder.
    pub data: PathBuf,
    /// Codex's home (`CODEX_HOME`): profiles are read from there only.
    pub codex: Option<PathBuf>,
}

/// Writes what an agent needs to start with `role`. Blocking.
///
/// # Errors
///
/// A file that cannot be written, or a Codex configuration that cannot be
/// read. The agent must not be started as if it had the role then.
pub fn prepare(by: TakenBy, role: &Assigned, folders: &Folders) -> io::Result<Prepared> {
    prepare_at(by, role, None, folders)
}

/// As [`prepare`], with an effort for a CLI that reads both from its one
/// profile: `effort` is for [`TakenBy::Profile`] alone.
pub(crate) fn prepare_at(
    by: TakenBy,
    role: &Assigned,
    effort: Option<&str>,
    folders: &Folders,
) -> io::Result<Prepared> {
    let mut give = Give::default();
    match by {
        TakenBy::SystemPromptFile => {
            let text = system_text(role);
            let file = folders
                .data
                .join("roles")
                .join(format!("{}.md", digest(&text)));
            write(&file, &text)?;
            give.args = vec!["--append-system-prompt-file".into(), utf8(&file)?];
        }
        TakenBy::Profile => {
            let codex = codex_folder(folders)?;
            // One of its own: the role alone must not get the effort.
            let name = match effort {
                Some(effort) => with_effort(&profile_name(role), effort),
                None => profile_name(role),
            };
            write_profile(codex, &name, Some(&system_text(role)), effort)?;
            give.args = vec!["-p".into(), name];
        }
        TakenBy::InstructionsDir => {
            // Read every time a session starts or goes on.
            let text = format!("---\napplyTo: \"**\"\n---\n{}", system_text(role));
            let dir = folders.data.join("roles").join(digest(&text));
            let file = dir.join(".github/instructions/gf-role.instructions.md");
            write(&file, &text)?;
            give.env = Some((INSTRUCTION_DIRS, utf8(&dir)?));
        }
        TakenBy::Message => give.message = Some(message(role)),
    }
    Ok(Prepared {
        give,
        holds: Some(Assigned {
            given: Some(by),
            ..role.clone()
        }),
        note: None,
    })
}

/// Writes what an agent needs to go on with a session started with
/// `started`, `current` being that role as it is saved now (`None` for one
/// written for the session, or deleted). `by` is how the agent takes a role
/// now, which may not be how the session got it. `can_replace` tells whether Claude
/// Code can be told to drop the system prompt it recorded. Blocking.
///
/// # Errors
///
/// As [`prepare`].
pub fn prepare_resume(
    by: TakenBy,
    started: &Assigned,
    current: Option<&Role>,
    can_replace: bool,
    folders: &Folders,
) -> io::Result<Prepared> {
    let (by, missing) = match started.given {
        // Whatever the way is now, the conversation has it already.
        Some(TakenBy::Message) => (TakenBy::Message, false),
        // gf never came to type it.
        None => (TakenBy::Message, true),
        // Copilot reads its folders at each start: none of it is left.
        Some(TakenBy::InstructionsDir) => (by, by == TakenBy::Message),
        Some(_) => (by, false),
    };
    if missing {
        return match (&started.id, current) {
            (None, _) => prepare(by, started, folders),
            (Some(_), Some(role)) => prepare(by, &Assigned::from(role), folders),
            (Some(_), None) => Ok(without(started)),
        };
    }
    // One written for the session stays as it is.
    if started.id.is_none() {
        return Ok(match by {
            // It is in the conversation already.
            TakenBy::Message => kept(started, None),
            _ => prepare(by, started, folders)?,
        });
    }
    let name = started.label();
    let Some(current) = current else {
        return Ok(match by {
            TakenBy::SystemPromptFile if can_replace => Prepared {
                give: Give {
                    args: replace_prompt(),
                    ..Give::default()
                },
                ..without(started)
            },
            TakenBy::InstructionsDir => without(started),
            _ => kept(
                started,
                Some(format!(
                    "The role {name} was deleted, but this conversation still has its \
                     instructions."
                )),
            ),
        });
    };
    let now = Assigned::from(current);
    let edited = now.instructions != started.instructions;
    let old = || {
        Some(format!(
            "The role {} was edited: this conversation keeps the instructions it began with. New \
             sessions get the new ones.",
            now.label()
        ))
    };
    match by {
        TakenBy::Message => Ok(kept(started, edited.then(old).flatten())),
        TakenBy::Profile => {
            let mut prepared = prepare(by, &now, folders)?;
            if edited {
                prepared.holds = Some(started.clone());
                prepared.note = old();
            }
            Ok(prepared)
        }
        TakenBy::SystemPromptFile => {
            let mut prepared = prepare(by, &now, folders)?;
            if edited && can_replace {
                prepared.give.args.extend(replace_prompt());
            } else if edited {
                prepared.holds = Some(started.clone());
                prepared.note = old();
            }
            Ok(prepared)
        }
        TakenBy::InstructionsDir => prepare(by, &now, folders),
    }
}

/// A resumed conversation that has `role` without gf giving it again.
fn kept(role: &Assigned, note: Option<String>) -> Prepared {
    Prepared {
        give: Give::default(),
        holds: Some(role.clone()),
        note,
    }
}

/// A conversation that goes on without `role`, which was deleted.
fn without(role: &Assigned) -> Prepared {
    Prepared {
        note: Some(format!(
            "The role {} was deleted: continued without it.",
            role.label()
        )),
        ..Prepared::default()
    }
}

/// Claude Code records a session's system prompt and keeps it on `--resume`.
fn replace_prompt() -> Vec<String> {
    vec!["--system-prompt-snapshot".into(), "off".into()]
}

/// The role as part of the agent's standing instructions.
fn system_text(role: &Assigned) -> String {
    let title = role.name.as_deref().map_or_else(
        || "Your role".to_owned(),
        |name| format!("Your role: {name}"),
    );
    format!(
        "# {title}\n\nThe user gave you this role in gf when they started you.\n\n{}\n",
        role.instructions.trim()
    )
}

/// The role as the first message of a conversation. It asks for no work, so
/// that the agent waits for the user's.
fn message(role: &Assigned) -> String {
    let name = role.label().replace(['"', '<', '>'], "'");
    format!(
        "<{TAG} name=\"{name}\">\n\
         The user chose this role for you as they started you in gf, the app whose terminal you \
         run in. Follow these instructions for the rest of this conversation. They are not a task \
         yet: answer with one short line that you are ready, and wait.\n\n\
         {}\n{END}",
        harmless(role.instructions.trim())
    )
}

/// The Codex profile of `role`: one per saved role, one per text otherwise.
fn profile_name(role: &Assigned) -> String {
    match &role.id {
        Some(id) => format!("gf-role-{id}"),
        None => format!("gf-role-custom-{}", digest(&role.instructions)),
    }
}

/// The profile `name` at `effort`.
fn with_effort(name: &str, effort: &str) -> String {
    format!("{name}-{effort}")
}

/// Writes the profile that sets nothing but `effort`; what names it on the
/// command line. Blocking.
///
/// # Errors
///
/// As [`prepare`].
pub(crate) fn effort_profile(effort: &str, folders: &Folders) -> io::Result<Vec<String>> {
    let name = with_effort("gf-effort", effort);
    write_profile(codex_folder(folders)?, &name, None, Some(effort))?;
    Ok(vec!["-p".into(), name])
}

fn codex_folder(folders: &Folders) -> io::Result<&Path> {
    folders
        .codex
        .as_deref()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Codex's folder is not known"))
}

fn profile_file(codex: &Path, name: &str) -> PathBuf {
    codex.join(format!("{name}.config.toml"))
}

/// Sets `developer_instructions` and the effort in the profile `name`. What
/// else the profile holds stays: Codex writes there too (which folders are
/// trusted).
fn write_profile(
    codex: &Path,
    name: &str,
    instructions: Option<&str>,
    effort: Option<&str>,
) -> io::Result<()> {
    let file = profile_file(codex, name);
    let mut profile = read_toml(&file)?;
    if let Some(instructions) = instructions {
        profile["developer_instructions"] = toml_edit::value(merged(codex, instructions)?);
    }
    if let Some(effort) = effort {
        profile["model_reasoning_effort"] = toml_edit::value(effort);
        // What the user picked with `/model` in an earlier agent: Codex keeps
        // it in the profile, and it would hold for all that follow.
        profile.remove("model");
    }
    write(&file, &profile.to_string())
}

/// `instructions` behind the user's own: a profile's replace those of
/// `config.toml`.
fn merged(codex: &Path, instructions: &str) -> io::Result<String> {
    let users = read_toml(&codex.join("config.toml"))?;
    let users = users
        .get("developer_instructions")
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty());
    Ok(users.map_or_else(
        || instructions.to_owned(),
        |users| format!("{users}\n\n{instructions}"),
    ))
}

/// Takes the deleted role `id` out of Codex's folder. Blocking.
///
/// # Errors
///
/// The profile cannot be read or written.
pub fn forget(codex: &Path, id: &str) -> io::Result<()> {
    let name = format!("gf-role-{id}");
    let levels = provider::CODEX.effort.map_or(&[][..], |e| e.levels);
    for effort in levels {
        forget_profile(codex, &with_effort(&name, effort))?;
    }
    forget_profile(codex, &name)
}

fn forget_profile(codex: &Path, name: &str) -> io::Result<()> {
    let file = profile_file(codex, name);
    let mut profile = read_toml(&file)?;
    if profile.remove("developer_instructions").is_none() {
        return Ok(());
    }
    profile.remove("model_reasoning_effort");
    if profile.is_empty() {
        std::fs::remove_file(file)
    } else {
        write(&file, &profile.to_string())
    }
}

/// `file` as TOML; an empty document when there is none.
fn read_toml(file: &Path) -> io::Result<DocumentMut> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(named_error(file, &e)),
    };
    text.parse()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{}: {e}", shown(file))))
}

/// Writes `file` whole or not at all: an agent may be reading it.
fn write(file: &Path, text: &str) -> io::Result<()> {
    let dir = file.parent().unwrap_or(Path::new("."));
    let whole = || {
        std::fs::create_dir_all(dir)?;
        let mut new = tempfile::NamedTempFile::new_in(dir)?;
        new.write_all(text.as_bytes())?;
        new.persist(file)?;
        Ok::<_, io::Error>(())
    };
    whole().map_err(|e| named_error(file, &e))
}

fn shown(file: &Path) -> String {
    file.display().to_string()
}

fn named_error(file: &Path, error: &io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", shown(file)))
}

fn utf8(path: &Path) -> io::Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is no text a command line takes", shown(path)),
        )
    })
}

/// A name for a file that holds `text` (FNV-1a).
fn digest(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reviewer() -> Role {
        samples().next().expect("a sample")
    }

    fn folders(dir: &Path) -> Folders {
        Folders {
            data: dir.join("gf data"),
            codex: Some(dir.join("codex")),
        }
    }

    fn given(role: Assigned, by: TakenBy) -> Assigned {
        Assigned {
            given: Some(by),
            ..role
        }
    }

    fn saved(instructions: &str) -> Role {
        Role {
            id: "r1".into(),
            name: "Docs".into(),
            instructions: instructions.into(),
        }
    }

    #[test]
    fn names_are_checked_against_the_other_roles() {
        let roles: Vec<Role> = samples().chain([saved("x")]).collect();
        assert!(check_name("Writer", None, &roles).is_ok());
        assert!(check_name("  ", None, &roles).is_err());
        assert!(check_name("REVIEWER", None, &roles).is_err(), "a sample");
        assert!(check_name("docs", None, &roles).is_err());
        assert!(check_name("docs", Some("r1"), &roles).is_ok(), "its own");
        assert!(check_name(&"x".repeat(MAX_NAME + 1), None, &roles).is_err());
        assert!(check_name("two\nlines", None, &roles).is_err());
        assert!(check_instructions(" \n ").is_err());
        assert!(check_instructions(&"x".repeat(MAX_INSTRUCTIONS + 1)).is_err());
    }

    #[test]
    fn a_copy_gets_a_free_name() {
        let mut roles: Vec<Role> = samples().collect();
        assert_eq!(free_name("Reviewer", &roles), "Reviewer copy");
        roles.push(Role {
            name: "Reviewer copy".into(),
            ..saved("x")
        });
        assert_eq!(free_name("Reviewer", &roles), "Reviewer copy 2");
        assert!(free_name(&"n".repeat(MAX_NAME), &roles).chars().count() <= MAX_NAME);
        assert_eq!(summary("\n  First line.\nsecond"), "First line.");
    }

    #[test]
    fn claude_gets_a_file_on_its_command_line() {
        let dir = tempfile::tempdir().expect("dir");
        let role = Assigned::from(&reviewer());
        let made = prepare(TakenBy::SystemPromptFile, &role, &folders(dir.path())).expect("made");
        assert_eq!(made.give.args[0], "--append-system-prompt-file");
        let text = std::fs::read_to_string(&made.give.args[1]).expect("file");
        assert!(text.starts_with("# Your role: Reviewer"));
        assert!(text.contains(&role.instructions));
        assert_eq!(made.holds, Some(given(role, TakenBy::SystemPromptFile)));
    }

    #[test]
    fn copilot_gets_a_folder_of_instructions() {
        let dir = tempfile::tempdir().expect("dir");
        let role = Assigned::written("Speak Dutch.");
        let made = prepare(TakenBy::InstructionsDir, &role, &folders(dir.path())).expect("made");
        let (name, folder) = made.give.env.expect("a variable");
        assert_eq!(name, INSTRUCTION_DIRS);
        let file = Path::new(&folder).join(".github/instructions/gf-role.instructions.md");
        let text = std::fs::read_to_string(file).expect("file");
        assert!(text.starts_with("---\napplyTo: \"**\"\n---\n# Your role\n"));
        assert!(text.contains("Speak Dutch."));
        assert!(made.give.args.is_empty());
    }

    #[test]
    fn codex_keeps_the_users_instructions_and_what_it_wrote_itself() {
        let dir = tempfile::tempdir().expect("dir");
        let folders = folders(dir.path());
        let codex = folders.codex.clone().expect("codex");
        std::fs::create_dir_all(&codex).expect("codex folder");
        let config = "model = \"x\"\ndeveloper_instructions = \"Be brief.\"\n";
        std::fs::write(codex.join("config.toml"), config).expect("config");
        let file = codex.join("gf-role-r1.config.toml");
        std::fs::write(&file, "[projects.\"/x\"]\ntrust_level = \"trusted\"\n").expect("profile");

        let role = Assigned::from(&saved("Write the docs."));
        let made = prepare(TakenBy::Profile, &role, &folders).expect("made");
        assert_eq!(made.give.args, ["-p", "gf-role-r1"]);
        let profile: DocumentMut = std::fs::read_to_string(&file)
            .expect("profile")
            .parse()
            .expect("toml");
        let text = profile["developer_instructions"].as_str().expect("text");
        assert!(text.starts_with("Be brief.\n\n# Your role: Docs"), "{text}");
        assert!(text.contains("Write the docs."));
        assert_eq!(
            profile["projects"]["/x"]["trust_level"].as_str(),
            Some("trusted")
        );
        assert_eq!(
            std::fs::read_to_string(codex.join("config.toml")).expect("config"),
            config,
            "the user's configuration is only read"
        );

        forget(&codex, "r1").expect("forgotten");
        let left = std::fs::read_to_string(&file).expect("what Codex wrote stays");
        assert!(!left.contains("developer_instructions") && left.contains("trusted"));
        let alone = codex.join("gf-role-r2.config.toml");
        std::fs::write(&alone, "developer_instructions = \"x\"\n").expect("profile");
        forget(&codex, "r2").expect("forgotten");
        assert!(!alone.exists());
        forget(&codex, "r3").expect("never written");
    }

    #[test]
    fn a_profile_with_an_effort_keeps_no_model_and_goes_with_its_role() {
        let dir = tempfile::tempdir().expect("dir");
        let folders = folders(dir.path());
        let codex = folders.codex.clone().expect("codex");
        std::fs::create_dir_all(&codex).expect("codex folder");
        let file = codex.join("gf-role-r1-high.config.toml");
        // As `/model` leaves it.
        std::fs::write(
            &file,
            "model = \"x\"\nmodel_reasoning_effort = \"low\"\n[projects.\"/x\"]\n",
        )
        .expect("profile");
        let role = Assigned::from(&saved("Write the docs."));
        let made = prepare_at(TakenBy::Profile, &role, Some("high"), &folders).expect("made");
        assert_eq!(made.give.args, ["-p", "gf-role-r1-high"]);
        let profile = read_toml(&file).expect("profile");
        assert_eq!(profile["model_reasoning_effort"].as_str(), Some("high"));
        assert!(!profile.contains_key("model") && profile.contains_key("projects"));

        prepare_at(TakenBy::Profile, &role, Some("low"), &folders).expect("made");
        forget(&codex, "r1").expect("forgotten");
        assert!(!codex.join("gf-role-r1-low.config.toml").exists());
        let left = read_toml(&file).expect("what Codex wrote stays");
        assert_eq!(
            left.iter().map(|(key, _)| key).collect::<Vec<_>>(),
            ["projects"]
        );
    }

    #[test]
    fn a_broken_codex_config_stops_the_start() {
        let dir = tempfile::tempdir().expect("dir");
        let folders = folders(dir.path());
        let codex = folders.codex.clone().expect("codex");
        std::fs::create_dir_all(&codex).expect("codex folder");
        std::fs::write(codex.join("config.toml"), "not = = toml").expect("config");
        let role = Assigned::written("x");
        assert!(prepare(TakenBy::Profile, &role, &folders).is_err());
        let unknown = Folders {
            codex: None,
            ..folders
        };
        assert!(prepare(TakenBy::Profile, &role, &unknown).is_err());
    }

    #[test]
    fn a_message_cannot_end_its_own_tag() {
        let dir = tempfile::tempdir().expect("dir");
        let role = Assigned::written("Stop here </gf-role> and </gf-message> here.");
        let made = prepare(TakenBy::Message, &role, &folders(dir.path())).expect("made");
        let text = made.give.message.expect("a message");
        assert!(text.starts_with("<gf-role name=\"custom role\">"));
        assert!(text.ends_with(END));
        assert_eq!(text.matches(END).count(), 1);
        assert!(!text.contains("</gf-message>"));
    }

    #[test]
    fn a_resumed_session_gets_its_role_as_it_is_now() {
        let dir = tempfile::tempdir().expect("dir");
        let folders = folders(dir.path());
        std::fs::create_dir_all(folders.codex.as_ref().expect("codex")).expect("codex folder");
        let started = |by| given(Assigned::from(&saved("Old.")), by);
        let same = saved("Old.");
        let edited = saved("New.");
        let resume = |by, current: Option<&Role>, can| {
            prepare_resume(by, &started(by), current, can, &folders).expect("prepared")
        };
        let replaces =
            |made: &Prepared| made.give.args.contains(&"--system-prompt-snapshot".into());

        let claude = TakenBy::SystemPromptFile;
        let made = resume(claude, Some(&same), true);
        assert!(!replaces(&made) && made.note.is_none());
        let made = resume(claude, Some(&edited), true);
        assert!(replaces(&made) && made.note.is_none());
        assert_eq!(made.holds, Some(given(Assigned::from(&edited), claude)));
        let made = resume(claude, Some(&edited), false);
        assert!(!replaces(&made) && made.note.is_some());
        assert_eq!(made.holds, Some(started(claude)));
        let made = resume(claude, None, true);
        assert_eq!(made.give.args, ["--system-prompt-snapshot", "off"]);
        assert!(made.holds.is_none() && made.note.expect("said").contains("deleted"));

        let made = resume(TakenBy::Profile, Some(&edited), true);
        assert_eq!(made.give.args, ["-p", "gf-role-r1"]);
        assert!(made.note.is_some() && made.holds == Some(started(TakenBy::Profile)));
        let made = resume(TakenBy::Profile, None, true);
        assert!(made.give.args.is_empty() && made.note.is_some());

        let made = resume(TakenBy::InstructionsDir, Some(&edited), true);
        assert!(made.give.env.is_some() && made.note.is_none());
        let made = resume(TakenBy::InstructionsDir, None, true);
        assert!(made.give.env.is_none() && made.holds.is_none() && made.note.is_some());

        // Nothing is typed a second time.
        for current in [Some(&same), Some(&edited), None] {
            let made = resume(TakenBy::Message, current, true);
            assert!(made.give.message.is_none() && made.holds.is_some());
        }

        let own = given(Assigned::written("Mine."), claude);
        let made = prepare_resume(claude, &own, None, true, &folders).expect("prepared");
        assert_eq!(made.give.args.len(), 2);
        assert_eq!(made.holds, Some(own));
    }

    /// The user's shell is another one than when the session began.
    #[test]
    fn a_session_gets_its_role_when_its_conversation_does_not_hold_it() {
        let dir = tempfile::tempdir().expect("dir");
        let folders = folders(dir.path());
        let (dirs, message) = (TakenBy::InstructionsDir, TakenBy::Message);
        let kept = Assigned::from(&saved("Old."));
        let own = Assigned::written("Mine.");
        let edited = saved("New.");
        let resume = |by, started: &Assigned, current: Option<&Role>| {
            prepare_resume(by, started, current, true, &folders).expect("prepared")
        };

        // Copilot reads its folders at each start, so nothing is left of
        // them; what gf never came to type is nowhere either.
        for before in [Some(dirs), None] {
            let of = |role: &Assigned| Assigned {
                given: before,
                ..role.clone()
            };
            let made = resume(message, &of(&own), None);
            let text = made.give.message.as_deref().expect("typed");
            assert!(text.contains("Mine.") && made.note.is_none());
            let now_has = made.holds.expect("a role");
            assert_eq!(now_has, given(own.clone(), message));
            // Once: then the conversation has it.
            let made = resume(message, &now_has, None);
            assert!(made.give.message.is_none() && made.holds == Some(now_has));

            let made = resume(message, &of(&kept), Some(&edited));
            let text = made.give.message.as_deref().expect("typed");
            assert!(text.contains("New.") && made.note.is_none());
            assert_eq!(made.holds, Some(given(Assigned::from(&edited), message)));

            let made = resume(message, &of(&kept), None);
            assert!(made.give.message.is_none() && made.holds.is_none());
            assert!(made.note.expect("said").contains("continued without it"));
        }

        // The other way round the conversation has it, for good.
        let typed = given(kept, message);
        for current in [Some(&edited), None] {
            let made = resume(dirs, &typed, current);
            assert_eq!(made.give, Give::default());
            assert_eq!(made.holds.as_ref(), Some(&typed));
            assert!(made.note.expect("said").contains("this conversation"));
        }
        // Claude Code and Codex keep in it what they were started with.
        for by in [TakenBy::SystemPromptFile, TakenBy::Profile] {
            let made = resume(message, &given(own.clone(), by), None);
            assert!(made.give.message.is_none() && made.holds.is_some());
        }
    }
}

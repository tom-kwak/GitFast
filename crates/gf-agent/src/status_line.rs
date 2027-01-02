//! gf's place before an agent's status line. Claude Code and Antigravity CLI
//! hand the limits of the plan only to the command that draws it, and there
//! is room for one. gf puts `gf-agent-hook` there with the command it found
//! as an argument: the bridge passes the limits on to gf and runs that
//! command with the same input, so the line shows what it did before.
//!
//! The command is kept in the settings file itself and not in gf's folder:
//! taking gf out puts it back whichever gf does it, and nothing is lost with
//! gf's data. When another app takes the place, gf leaves it there: two apps
//! that each take it back would never end.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::install::{self, Target};
use crate::transport;

/// The bridge's argument for running as a status line.
pub const ARGUMENT: &str = "--status-line";
/// Before the command that was there.
const THEN: &str = "then:";

/// Who has an agent's status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineState {
    /// gf's bridge.
    Placed,
    Free,
    /// A command of the user's or another app's, which gf would run.
    Taken,
    /// gf has no use for it, or cannot change it.
    Unavailable,
}

impl LineState {
    /// gf could put itself there.
    pub fn open(self) -> bool {
        matches!(self, Self::Free | Self::Taken)
    }
}

/// The settings file with the status line of `target`'s agent; `None` for
/// one whose status line has nothing for gf.
pub fn file(target: &Target) -> Option<PathBuf> {
    match target.provider.key {
        "claude" => Some(target.file.clone()),
        "antigravity" => Some(target.home().join("settings.json")),
        _ => None,
    }
}

/// Reads who has the status line of `target`'s agent (blocking).
pub fn state(target: &Target) -> LineState {
    let Some(file) = file(target) else {
        return LineState::Unavailable;
    };
    match std::fs::read_to_string(file) {
        // A line whose bridge is gone draws nothing: gf's to put back.
        Ok(text) => match state_in(&text, transport::runs_shell_lines()) {
            LineState::Placed if !bridge_there(&text) => LineState::Free,
            state => state,
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => LineState::Free,
        Err(_) => LineState::Unavailable,
    }
}

fn bridge_there(text: &str) -> bool {
    let root = install::parse_json(text).unwrap_or_default();
    let command = root.pointer("/statusLine/command").and_then(Value::as_str);
    command.is_some_and(install::program_there)
}

fn state_in(text: &str, runs_others: bool) -> LineState {
    let Ok(root) = install::parse_json(text) else {
        return LineState::Unavailable;
    };
    let Some(line) = root.get("statusLine").filter(|line| !line.is_null()) else {
        return LineState::Free;
    };
    match line.get("command").and_then(Value::as_str) {
        Some(command) if original(command).is_some() => LineState::Placed,
        Some(_) if runs_others => LineState::Taken,
        _ => LineState::Unavailable,
    }
}

/// Puts `bridge` before the status line of `target`'s agent (blocking).
/// Nothing changes where gf cannot be.
pub fn place(target: &Target, bridge: &Path) -> io::Result<()> {
    match (file(target), state(target)) {
        (Some(file), LineState::Free | LineState::Taken) => {
            install::edit(&file, |text| placed(text, target, bridge))
        }
        _ => Ok(()),
    }
}

fn placed(text: &str, target: &Target, bridge: &Path) -> io::Result<String> {
    let mut root = install::parse_json(text)?;
    let line = root
        .as_object_mut()
        .ok_or_else(|| install::invalid("not a JSON object"))?
        .entry("statusLine")
        .or_insert(Value::Null);
    let mut command = format!("{} {ARGUMENT}", install::command(bridge, target.provider));
    if let Some(there) = line.get("command").and_then(Value::as_str) {
        // One of gf's is replaced, around the same command; the rest of
        // the line stays as the user has it.
        let before = original(there).unwrap_or_else(|| Some(there.to_owned()));
        if let Some(before) = before {
            command.push(' ');
            command.push_str(&packed(&before));
        }
        line["command"] = command.into();
    } else {
        *line = json!({"type": "command", "command": command});
        if target.provider.key == "antigravity" {
            // Else gf's empty line takes the place of the agent's own.
            line["stack_with_default"] = true.into();
        }
    }
    install::write_json(&root)
}

/// Takes gf out of the status line of `target`'s agent (blocking).
pub fn take_out(target: &Target) -> io::Result<()> {
    match file(target) {
        // Not created for this.
        Some(file) if state(target) != LineState::Unavailable => install::edit(&file, taken_out),
        _ => Ok(()),
    }
}

fn taken_out(text: &str) -> io::Result<String> {
    let mut root = install::parse_json(text)?;
    let command = root.pointer("/statusLine/command").and_then(Value::as_str);
    match command.and_then(original) {
        None => return Ok(text.to_owned()),
        Some(Some(before)) => root["statusLine"]["command"] = before.into(),
        Some(None) => {
            root.as_object_mut()
                .map(|root: &mut Map<_, _>| root.shift_remove("statusLine"));
        }
    }
    install::write_json(&root)
}

/// Of a command that is gf's, the one it runs after it. One of another app
/// that has gf's inside it is not gf's.
fn original(command: &str) -> Option<Option<String>> {
    if !install::is_ours(command) {
        return None;
    }
    // The first: the command after it may have the same text in it.
    let (_, rest) = command.split_once(ARGUMENT)?;
    match rest.trim() {
        "" => Some(None),
        word => Some(Some(unpacked(word)?)),
    }
}

/// `command` as one word that no shell reads anything into: other bytes than
/// letters, digits and `._/-` as `=` and two hexadecimal digits.
fn packed(command: &str) -> String {
    let mut word = THEN.to_owned();
    for byte in command.bytes() {
        if byte.is_ascii_alphanumeric() || b"._/-".contains(&byte) {
            word.push(char::from(byte));
        } else {
            word.push_str(&format!("={byte:02X}"));
        }
    }
    word
}

/// The command in a word made by `packed`.
pub fn unpacked(word: &str) -> Option<String> {
    let mut rest = word.strip_prefix(THEN)?.bytes();
    let mut command = Vec::new();
    while let Some(byte) = rest.next() {
        command.push(if byte == b'=' {
            let digit = |byte: u8| char::from(byte).to_digit(16);
            u8::try_from(digit(rest.next()?)? * 16 + digit(rest.next()?)?).ok()?
        } else {
            byte
        });
    }
    String::from_utf8(command).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::install::BRIDGE;
    use crate::provider::{self, Provider};

    fn target(home: &Path, provider: &'static Provider) -> Target {
        install::target(provider, home, |_| None).expect("target")
    }

    fn shipped(home: &Path, folder: &str) -> PathBuf {
        let path = home.join(folder).join(BRIDGE);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        std::fs::write(&path, "bridge").expect("bridge");
        path
    }

    #[test]
    fn a_line_whose_bridge_is_gone_is_placed_again_around_the_same_command() {
        if !transport::runs_shell_lines() {
            return;
        }
        let home = tempfile::tempdir().expect("home");
        let target = target(home.path(), &provider::CLAUDE);
        let file = file(&target).expect("file");
        std::fs::create_dir_all(file.parent().expect("dir")).expect("dir");
        let before = install::write_json(&json!({
            "statusLine": {"type": "command", "command": "my-line"},
        }))
        .expect("json");
        std::fs::write(&file, &before).expect("write");
        let old = shipped(home.path(), "old");
        place(&target, &old).expect("place");
        std::fs::remove_file(&old).expect("gone");
        assert_eq!(state(&target), LineState::Free);
        place(&target, &shipped(home.path(), "new")).expect("place again");
        assert_eq!(state(&target), LineState::Placed);
        take_out(&target).expect("take out");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), before);
    }

    #[test]
    fn a_line_under_the_short_windows_name_is_gfs() {
        let line = "C:/Users/JANEDO~1/gf/bin/GF-AGE~1.EXE claude --status-line";
        assert_eq!(original(line), Some(None));
    }

    #[test]
    fn repairing_gfs_own_line_keeps_its_other_keys() {
        let home = tempfile::tempdir().expect("home");
        let target = target(home.path(), &provider::ANTIGRAVITY);
        let file = file(&target).expect("file");
        place(&target, &shipped(home.path(), "old")).expect("place");
        let text = std::fs::read_to_string(&file).expect("read");
        let mut root: Value = serde_json::from_str(&text).expect("json");
        root["statusLine"]["padding"] = 0.into();
        root["statusLine"]["stack_with_default"] = false.into();
        std::fs::write(&file, root.to_string()).expect("write");
        std::fs::remove_file(home.path().join("old").join(BRIDGE)).expect("gone");
        place(&target, &shipped(home.path(), "new")).expect("repair");
        let text = std::fs::read_to_string(&file).expect("read");
        let root: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(root["statusLine"]["padding"], 0);
        assert_eq!(root["statusLine"]["stack_with_default"], false);
        assert_eq!(state(&target), LineState::Placed);
    }

    #[test]
    fn a_line_the_shell_expands_is_taken_to_be_there() {
        assert!(bridge_there(
            r#"{"statusLine": {"command": "~/gf/gf-agent-hook claude --status-line"}}"#
        ));
    }

    #[test]
    fn a_line_that_was_there_comes_back_as_it_was() {
        let home = tempfile::tempdir().expect("home");
        let target = target(home.path(), &provider::CLAUDE);
        let file = file(&target).expect("file");
        std::fs::create_dir_all(file.parent().expect("dir")).expect("dir");
        let command = "if [ -n \"${A-}\" ]; then 'x y' | é; fi --status-line";
        let before = install::write_json(&json!({
            "model": "opus",
            "statusLine": {"type": "command", "command": command, "padding": 1},
            "hooks": {},
        }))
        .expect("json");
        std::fs::write(&file, &before).expect("write");
        if !transport::runs_shell_lines() {
            assert_eq!(state(&target), LineState::Unavailable);
            return;
        }
        assert_eq!(state(&target), LineState::Taken);
        let bridge = &shipped(home.path(), "gf data");
        place(&target, bridge).expect("place");
        assert_eq!(state(&target), LineState::Placed);
        let text = std::fs::read_to_string(&file).expect("read");
        let root: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(root["statusLine"]["padding"], 1);
        // gf's hooks are another matter.
        assert_eq!(install::find(&text, target.format).expect("find"), None);
        // Not before itself.
        place(&target, bridge).expect("again");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), text);
        take_out(&target).expect("take out");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), before);
    }

    #[test]
    fn a_line_of_gfs_own_goes_with_it() {
        let home = tempfile::tempdir().expect("home");
        let bridge = &shipped(home.path(), "gf");
        for (provider, stacked) in [
            (&provider::CLAUDE, Value::Null),
            (&provider::ANTIGRAVITY, Value::Bool(true)),
        ] {
            let target = target(home.path(), provider);
            let file = file(&target).expect("file");
            take_out(&target).expect("nothing to take out");
            assert!(!file.exists());
            assert_eq!(state(&target), LineState::Free);
            place(&target, bridge).expect("place");
            let text = std::fs::read_to_string(&file).expect("read");
            let root: Value = serde_json::from_str(&text).expect("json");
            assert_eq!(root["statusLine"]["stack_with_default"], stacked);
            take_out(&target).expect("take out");
            assert_eq!(std::fs::read_to_string(&file).expect("read"), "{}\n");
        }
        let codex = target(home.path(), &provider::CODEX);
        assert_eq!(state(&codex), LineState::Unavailable);
    }

    #[test]
    fn another_app_that_took_the_place_keeps_it() {
        let state = |command: &str| {
            let text = json!({"statusLine": {"command": command}}).to_string();
            state_in(&text, true)
        };
        assert_eq!(
            state("/gf/bin/gf-agent-hook claude --status-line"),
            LineState::Placed
        );
        let around = "other.sh '/gf/bin/gf-agent-hook claude --status-line'";
        assert_eq!(state(around), LineState::Taken);
        let text = json!({"statusLine": {"command": around}}).to_string();
        assert_eq!(taken_out(&text).expect("text"), text);
        assert_eq!(state_in("{ broken", true), LineState::Unavailable);
    }
}

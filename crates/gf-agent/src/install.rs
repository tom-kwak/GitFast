//! Putting `gf-agent-hook` into an agent's own settings, and taking it out
//! (docs/AI_INTEGRATION.md §3.3, decision 2).
//!
//! The hook goes into the user's settings once, as an absolute path with no
//! shell around it; outside gf the bridge does nothing. gf's entries are
//! the ones whose command runs `gf-agent-hook`, so the user's own hooks are
//! left as they are. Edits keep the rest of the file: key order in JSON,
//! comments and layout in TOML.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::provider::Provider;

/// The bridge's file name, without the platform's suffix (`.exe`).
pub const BRIDGE: &str = "gf-agent-hook";

/// How an agent's settings file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `{"hooks": {"<Event>": [{"matcher": …, "hooks": [{"type": "command", "command": …}]}]}}`
    /// (Claude Code, Gemini CLI).
    Json,
    /// The same shape under `[hooks]` in `config.toml` (Codex).
    Toml,
}

/// Where a provider keeps its hooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub provider: &'static Provider,
    pub file: PathBuf,
    pub format: Format,
}

/// Whether gf's hook is in a settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookState {
    /// No settings file yet.
    NoFile,
    Absent,
    /// Installed, running this bridge.
    Installed(String),
}

/// The settings file of `provider` for the user with home folder `home`;
/// `env` reads environment variables that move it.
pub fn target(
    provider: &'static Provider,
    home: &Path,
    env: impl Fn(&str) -> Option<OsString>,
) -> Option<Target> {
    let dir = |var: &str, default: &str| {
        env(var)
            .filter(|v| !v.is_empty())
            .map_or_else(|| home.join(default), PathBuf::from)
    };
    let (file, format) = match provider.key {
        "claude" => (
            dir("CLAUDE_CONFIG_DIR", ".claude").join("settings.json"),
            Format::Json,
        ),
        "codex" => (
            dir("CODEX_HOME", ".codex").join("config.toml"),
            Format::Toml,
        ),
        "gemini" => (home.join(".gemini").join("settings.json"), Format::Json),
        _ => return None,
    };
    Some(Target {
        provider,
        file,
        format,
    })
}

/// The hook command: the bridge's absolute path (quoted when it has a
/// space) and the provider.
pub fn command(bridge: &Path, provider: &Provider) -> String {
    let path = bridge.to_string_lossy();
    if path.contains(' ') {
        format!("\"{path}\" {}", provider.key)
    } else {
        format!("{path} {}", provider.key)
    }
}

/// Every event the provider's hooks report that gf reads.
pub fn events(provider: &Provider) -> Vec<&'static str> {
    let e = &provider.events;
    let mut names: Vec<&'static str> = [
        e.session_start,
        e.prompt,
        e.tool_start,
        e.tool_end,
        e.permission,
        e.notification,
        e.subagent_start,
        e.subagent_stop,
        e.turn_end,
        e.session_end,
    ]
    .concat();
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(*n));
    names
}

/// The matcher of gf's entries: all tools. Gemini reads matchers as
/// regular expressions, where `*` is not valid; its entries go without
/// one (all events).
fn matcher(provider: &Provider) -> Option<&'static str> {
    (provider.key != "gemini").then_some("*")
}

fn is_ours(command: &str) -> bool {
    command.contains(BRIDGE)
}

/// Whether gf's hook is in `text`, and its command.
pub fn find(text: &str, format: Format) -> io::Result<Option<String>> {
    let mut found = None;
    match format {
        Format::Json => {
            let root = parse_json(text)?;
            if let Some(hooks) = root.get("hooks").and_then(Value::as_object) {
                for group in hooks.values().filter_map(Value::as_array).flatten() {
                    for hook in group
                        .get("hooks")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        if let Some(c) = hook.get("command").and_then(Value::as_str)
                            && is_ours(c)
                        {
                            found = Some(c.to_owned());
                        }
                    }
                }
            }
        }
        Format::Toml => {
            let doc = parse_toml(text)?;
            if let Some(hooks) = doc.get("hooks").and_then(|h| h.as_table_like()) {
                for (_, groups) in hooks.iter() {
                    for_each_toml_hook(groups, &mut |c| {
                        if is_ours(c) {
                            found = Some(c.to_owned());
                        }
                    });
                }
            }
        }
    }
    Ok(found)
}

/// `text` with gf's hook for `provider` running `bridge`, replacing an
/// older one.
pub fn install(
    text: &str,
    format: Format,
    provider: &Provider,
    bridge: &Path,
) -> io::Result<String> {
    let removed = remove(text, format)?;
    let command = command(bridge, provider);
    match format {
        Format::Json => {
            let mut root = parse_json(&removed)?;
            let obj = root
                .as_object_mut()
                .ok_or_else(|| invalid("not a JSON object"))?;
            let hooks = obj
                .entry("hooks")
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or_else(|| invalid("`hooks` is not an object"))?;
            for event in events(provider) {
                let groups = hooks
                    .entry(event)
                    .or_insert_with(|| Value::Array(Vec::new()))
                    .as_array_mut()
                    .ok_or_else(|| invalid(&format!("`hooks.{event}` is not a list")))?;
                let mut group = json!({"hooks": [{"type": "command", "command": command}]});
                if let Some(m) = matcher(provider) {
                    group["matcher"] = json!(m);
                }
                groups.push(group);
            }
            write_json(&root)
        }
        Format::Toml => {
            use toml_edit::{Array, InlineTable, Item, Table, Value as TValue};
            let mut doc = parse_toml(&removed)?;
            if !doc.contains_key("hooks") {
                let mut table = Table::new();
                table.set_implicit(false);
                doc.insert("hooks", Item::Table(table));
            }
            let hooks = doc["hooks"]
                .as_table_like_mut()
                .ok_or_else(|| invalid("`hooks` is not a table"))?;
            for event in events(provider) {
                let mut hook = InlineTable::new();
                hook.insert("type", "command".into());
                hook.insert("command", command.as_str().into());
                let mut list = Array::new();
                list.push(TValue::InlineTable(hook));
                let mut group = InlineTable::new();
                if let Some(m) = matcher(provider) {
                    group.insert("matcher", m.into());
                }
                group.insert("hooks", TValue::Array(list));
                match hooks.get_mut(event) {
                    None => {
                        let mut groups = Array::new();
                        groups.push(TValue::InlineTable(group));
                        hooks.insert(event, Item::Value(TValue::Array(groups)));
                    }
                    Some(Item::Value(TValue::Array(groups))) => {
                        groups.push(TValue::InlineTable(group));
                    }
                    Some(Item::ArrayOfTables(groups)) => {
                        groups.push(group.into_table());
                    }
                    Some(_) => return Err(invalid(&format!("`hooks.{event}` is not a list"))),
                }
            }
            Ok(doc.to_string())
        }
    }
}

/// `text` without gf's hooks. The user's hooks stay; lists and tables left
/// empty by the removal go.
pub fn remove(text: &str, format: Format) -> io::Result<String> {
    match format {
        Format::Json => {
            let mut root = parse_json(text)?;
            let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
                return Ok(text.to_owned());
            };
            let before = hooks.clone();
            for groups in hooks.values_mut().filter_map(Value::as_array_mut) {
                for group in groups.iter_mut() {
                    if let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                        list.retain(|h| {
                            !h.get("command")
                                .and_then(Value::as_str)
                                .is_some_and(is_ours)
                        });
                    }
                }
                groups.retain(|g| {
                    g.get("hooks")
                        .and_then(Value::as_array)
                        .is_none_or(|list| !list.is_empty())
                });
            }
            hooks.retain(|_, groups| groups.as_array().is_none_or(|g| !g.is_empty()));
            if *hooks == before {
                return Ok(text.to_owned());
            }
            if hooks.is_empty()
                && let Some(obj) = root.as_object_mut()
            {
                obj.remove("hooks");
            }
            write_json(&root)
        }
        Format::Toml => {
            use toml_edit::{Item, Value as TValue};
            let mut doc = parse_toml(text)?;
            let Some(hooks) = doc.get_mut("hooks").and_then(|h| h.as_table_like_mut()) else {
                return Ok(text.to_owned());
            };
            let mut changed = false;
            let events: Vec<String> = hooks.iter().map(|(k, _)| k.to_owned()).collect();
            for event in events {
                let Some(item) = hooks.get_mut(&event) else {
                    continue;
                };
                // (gf's groups were taken out, the list is left empty)
                let (removed, empty) = match item {
                    Item::Value(TValue::Array(groups)) => {
                        let before = groups.len();
                        groups.retain(|g| {
                            !g.as_inline_table()
                                .is_some_and(|t| toml_group_is_ours(t.get("hooks")))
                        });
                        (groups.len() != before, groups.is_empty())
                    }
                    Item::ArrayOfTables(groups) => {
                        let before = groups.len();
                        groups.retain(|t| !toml_item_group_is_ours(t.get("hooks")));
                        (groups.len() != before, groups.is_empty())
                    }
                    _ => (false, false),
                };
                changed |= removed;
                if removed && empty {
                    hooks.remove(&event);
                }
            }
            if !changed {
                return Ok(text.to_owned());
            }
            if hooks.is_empty() {
                doc.remove("hooks");
            }
            Ok(doc.to_string())
        }
    }
}

/// Whether a TOML group's hooks are all gf's (inline form).
fn toml_group_is_ours(hooks: Option<&toml_edit::Value>) -> bool {
    hooks
        .and_then(toml_edit::Value::as_array)
        .is_some_and(|list| {
            !list.is_empty()
                && list.iter().all(|h| {
                    h.as_inline_table()
                        .and_then(|t| t.get("command"))
                        .and_then(toml_edit::Value::as_str)
                        .is_some_and(is_ours)
                })
        })
}

/// Whether a TOML group's hooks are all gf's (table form).
fn toml_item_group_is_ours(hooks: Option<&toml_edit::Item>) -> bool {
    match hooks {
        Some(toml_edit::Item::Value(v)) => toml_group_is_ours(Some(v)),
        Some(toml_edit::Item::ArrayOfTables(list)) => {
            !list.is_empty()
                && list.iter().all(|t| {
                    t.get("command")
                        .and_then(toml_edit::Item::as_str)
                        .is_some_and(is_ours)
                })
        }
        _ => false,
    }
}

fn for_each_toml_hook(groups: &toml_edit::Item, f: &mut impl FnMut(&str)) {
    let mut from_hooks = |hooks: Option<&toml_edit::Item>| match hooks {
        Some(toml_edit::Item::Value(toml_edit::Value::Array(list))) => {
            for h in list {
                if let Some(c) = h
                    .as_inline_table()
                    .and_then(|t| t.get("command"))
                    .and_then(toml_edit::Value::as_str)
                {
                    f(c);
                }
            }
        }
        Some(toml_edit::Item::ArrayOfTables(list)) => {
            for t in list {
                if let Some(c) = t.get("command").and_then(toml_edit::Item::as_str) {
                    f(c);
                }
            }
        }
        _ => {}
    };
    match groups {
        toml_edit::Item::Value(toml_edit::Value::Array(list)) => {
            for g in list {
                if let Some(t) = g.as_inline_table() {
                    let hooks = t.get("hooks").cloned().map(toml_edit::Item::Value);
                    from_hooks(hooks.as_ref());
                }
            }
        }
        toml_edit::Item::ArrayOfTables(list) => {
            for t in list {
                from_hooks(t.get("hooks"));
            }
        }
        _ => {}
    }
}

fn parse_json(text: &str) -> io::Result<Value> {
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let value: Value = serde_json::from_str(text).map_err(|e| invalid(&e.to_string()))?;
    if !value.is_object() {
        return Err(invalid("not a JSON object"));
    }
    Ok(value)
}

fn write_json(value: &Value) -> io::Result<String> {
    let mut text = serde_json::to_string_pretty(value).map_err(|e| invalid(&e.to_string()))?;
    text.push('\n');
    Ok(text)
}

fn parse_toml(text: &str) -> io::Result<toml_edit::DocumentMut> {
    text.parse()
        .map_err(|e: toml_edit::TomlError| invalid(&e.to_string()))
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

/// Reads whether gf's hook is installed (blocking: run off the UI thread).
pub fn state(target: &Target) -> io::Result<HookState> {
    match std::fs::read_to_string(&target.file) {
        Ok(text) => Ok(match find(&text, target.format)? {
            Some(command) => HookState::Installed(command),
            None => HookState::Absent,
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(HookState::NoFile),
        Err(e) => Err(e),
    }
}

/// What to do to a settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Install, running the bridge at this path.
    Install(PathBuf),
    Remove,
}

/// Changes the settings file (blocking). The file as it was before gf's
/// first change is kept beside it (`settings.json.gf-backup`); the new one
/// replaces it whole, so an agent never reads half a file.
pub fn apply(target: &Target, change: &Change) -> io::Result<()> {
    let text = match std::fs::read_to_string(&target.file) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let old = text.as_deref().unwrap_or_default();
    let new = match change {
        Change::Install(bridge) => install(old, target.format, target.provider, bridge)?,
        Change::Remove => remove(old, target.format)?,
    };
    if text.as_deref() == Some(new.as_str()) || (text.is_none() && *change == Change::Remove) {
        return Ok(());
    }
    let dir = target
        .file
        .parent()
        .ok_or_else(|| invalid("settings file has no folder"))?;
    std::fs::create_dir_all(dir)?;
    if let Some(text) = &text {
        let backup = backup_path(&target.file);
        if !backup.exists() {
            std::fs::write(&backup, text)?;
        }
    }
    let temp = target.file.with_extension("gf-tmp");
    std::fs::write(&temp, new)?;
    std::fs::rename(&temp, &target.file)
}

/// Where the file as it was before gf first changed it is kept.
pub fn backup_path(file: &Path) -> PathBuf {
    let mut name = file.file_name().map(OsString::from).unwrap_or_default();
    name.push(".gf-backup");
    file.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{CLAUDE, CODEX, GEMINI};

    const BRIDGE_PATH: &str = "/Users/me/Library/Application Support/gf/bin/gf-agent-hook";

    fn bridge() -> PathBuf {
        PathBuf::from(BRIDGE_PATH)
    }

    #[test]
    fn settings_files_follow_the_agents_own_variables() {
        let home = Path::new("/home/me");
        let none = |_: &str| None;
        let t = target(&CLAUDE, home, none).expect("claude");
        assert_eq!(t.file, home.join(".claude/settings.json"));
        let moved = target(&CODEX, home, |v| {
            (v == "CODEX_HOME").then(|| "/x/codex".into())
        })
        .expect("codex");
        assert_eq!(moved.file, PathBuf::from("/x/codex/config.toml"));
        assert_eq!(moved.format, Format::Toml);
        assert_eq!(
            target(&GEMINI, home, none).expect("gemini").file,
            home.join(".gemini/settings.json")
        );
    }

    #[test]
    fn a_path_with_spaces_is_quoted() {
        assert_eq!(
            command(&bridge(), &CLAUDE),
            format!("\"{BRIDGE_PATH}\" claude")
        );
        assert_eq!(
            command(Path::new("/opt/gf/gf-agent-hook"), &CODEX),
            "/opt/gf/gf-agent-hook codex"
        );
    }

    #[test]
    fn json_keeps_the_users_settings_and_hooks() {
        let user = r#"{
  "model": "opus",
  "hooks": {
    "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "my-check"}]}]
  },
  "theme": "dark"
}"#;
        let installed = install(user, Format::Json, &CLAUDE, &bridge()).expect("install");
        let v: Value = serde_json::from_str(&installed).expect("json");
        let keys: Vec<_> = v.as_object().expect("object").keys().cloned().collect();
        assert_eq!(keys, ["model", "hooks", "theme"], "order kept");
        let pre = v["hooks"]["PreToolUse"].as_array().expect("list");
        assert_eq!(pre.len(), 2);
        assert_eq!(pre[0]["hooks"][0]["command"], "my-check");
        assert_eq!(pre[1]["matcher"], "*");
        for event in events(&CLAUDE) {
            assert!(v["hooks"][event].is_array(), "{event}");
        }
        assert_eq!(
            find(&installed, Format::Json).expect("read"),
            Some(command(&bridge(), &CLAUDE))
        );

        // Installing again replaces gf's entries instead of adding more.
        let again = install(
            &installed,
            Format::Json,
            &CLAUDE,
            Path::new("/new/gf-agent-hook"),
        )
        .expect("again");
        let v: Value = serde_json::from_str(&again).expect("json");
        assert_eq!(v["hooks"]["PreToolUse"].as_array().expect("list").len(), 2);
        assert_eq!(
            find(&again, Format::Json).expect("read").as_deref(),
            Some("/new/gf-agent-hook claude")
        );

        // Removing leaves the user's file as it was, apart from layout.
        let removed = remove(&again, Format::Json).expect("remove");
        assert_eq!(
            serde_json::from_str::<Value>(&removed).expect("json"),
            serde_json::from_str::<Value>(user).expect("json")
        );
        assert_eq!(find(&removed, Format::Json).expect("read"), None);
    }

    #[test]
    fn json_without_hooks_loses_the_key_again_and_untouched_files_stay_byte_for_byte() {
        let user = "{\n  \"model\": \"opus\"\n}\n";
        let installed = install(user, Format::Json, &GEMINI, &bridge()).expect("install");
        let v: Value = serde_json::from_str(&installed).expect("json");
        assert!(
            v["hooks"]["BeforeTool"][0].get("matcher").is_none(),
            "no regex for gemini"
        );
        let removed = remove(&installed, Format::Json).expect("remove");
        assert_eq!(removed, user);
        let odd = "{ \"model\":\"opus\" }";
        assert_eq!(
            remove(odd, Format::Json).expect("remove"),
            odd,
            "nothing to take out"
        );
        assert!(install("[1]", Format::Json, &CLAUDE, &bridge()).is_err());
        assert!(install("{bad", Format::Json, &CLAUDE, &bridge()).is_err());
    }

    #[test]
    fn toml_keeps_comments_and_the_users_hooks() {
        let user = r#"# my codex settings
model = "gpt-6" # fast

[[hooks.PreToolUse]]
matcher = "Bash"
[[hooks.PreToolUse.hooks]]
type = "command"
command = "my-check"

[sandbox]
mode = "workspace-write"
"#;
        let installed = install(user, Format::Toml, &CODEX, &bridge()).expect("install");
        assert!(installed.contains("# my codex settings"));
        assert!(installed.contains("model = \"gpt-6\" # fast"));
        let doc: toml_edit::DocumentMut = installed.parse().expect("toml");
        let pre = doc["hooks"]["PreToolUse"]
            .as_array_of_tables()
            .expect("tables");
        assert_eq!(pre.len(), 2);
        assert_eq!(
            find(&installed, Format::Toml).expect("read"),
            Some(command(&bridge(), &CODEX))
        );
        for event in events(&CODEX) {
            assert!(doc["hooks"].get(event).is_some(), "{event}");
        }
        let removed = remove(&installed, Format::Toml).expect("remove");
        assert!(removed.contains("command = \"my-check\""));
        assert_eq!(find(&removed, Format::Toml).expect("read"), None);
        let doc: toml_edit::DocumentMut = removed.parse().expect("toml");
        assert_eq!(
            doc["hooks"].as_table_like().expect("hooks").len(),
            1,
            "only the user's event is left"
        );
    }

    #[test]
    fn toml_without_hooks_gets_a_table_and_loses_it_again() {
        let user = "model = \"gpt-6\"\n";
        let installed = install(user, Format::Toml, &CODEX, &bridge()).expect("install");
        let doc: toml_edit::DocumentMut = installed.parse().expect("toml");
        assert_eq!(
            doc["hooks"]["Stop"][0]["hooks"][0]["command"].as_str(),
            Some(command(&bridge(), &CODEX).as_str())
        );
        let removed = remove(&installed, Format::Toml).expect("remove");
        assert_eq!(removed.trim(), user.trim());
    }

    #[test]
    fn applying_keeps_a_backup_of_the_first_version_and_writes_whole_files() {
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&CLAUDE, dir.path(), |_| None).expect("claude");
        assert_eq!(state(&t).expect("state"), HookState::NoFile);
        apply(&t, &Change::Remove).expect("nothing to remove");
        assert!(!t.file.exists());

        apply(&t, &Change::Install(bridge())).expect("install");
        assert!(matches!(state(&t).expect("state"), HookState::Installed(_)));
        assert!(!backup_path(&t.file).exists(), "there was no file to keep");

        std::fs::write(&t.file, "{\"model\": \"opus\"}").expect("user file");
        apply(&t, &Change::Install(bridge())).expect("install");
        apply(&t, &Change::Remove).expect("remove");
        assert_eq!(state(&t).expect("state"), HookState::Absent);
        assert_eq!(
            std::fs::read_to_string(backup_path(&t.file)).expect("backup"),
            "{\"model\": \"opus\"}"
        );
        assert!(!t.file.with_extension("gf-tmp").exists());
    }
}

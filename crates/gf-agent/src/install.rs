//! Putting `gf-agent-hook` into an agent's own settings, and taking it out
//! (docs/AI_INTEGRATION.md §3.3).
//!
//! The hook goes into the user's settings once, as an absolute path with no
//! shell around it; outside gf the bridge does nothing. gf's entries are
//! the ones whose command runs `gf-agent-hook`, so the user's own hooks are
//! left as they are. Edits keep the rest of the file: key order in JSON,
//! comments and layout in TOML. Where the agent reads a folder of hook
//! files (Copilot), gf writes a file of its own there instead and leaves the
//! user's settings alone.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::provider::{Provider, Version};

/// The bridge's file name, without the platform's suffix (`.exe`).
pub const BRIDGE: &str = "gf-agent-hook";

/// How an agent's settings file is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// `{"hooks": {"<Event>": [{"matcher": …, "hooks": [{"type": "command", "command": …}]}]}}`
    /// (Claude Code).
    Json,
    /// The same shape under `[hooks]` in `config.toml` (Codex).
    Toml,
    /// A hook file gf owns: `{"version": 1, "hooks": {"<Event>": [{"type":
    /// "command", "command": …}]}}` (Copilot's `hooks/*.json`). Removing
    /// gf's hooks removes the file.
    HookFile,
    /// Hooks by name: `{"gf": {"<Event>": [{"type": "command", "command":
    /// …}]}}`, those of tools in groups with a matcher as in [`Format::Json`]
    /// (Antigravity's `hooks.json`).
    Named,
}

/// Where a provider keeps its hooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub provider: &'static Provider,
    pub file: PathBuf,
    pub format: Format,
}

impl Target {
    /// The file is gf's own: nothing of the user's to keep or back up.
    pub fn owned(&self) -> bool {
        self.format == Format::HookFile
    }

    /// What the user does once after installing, when the agent asks.
    pub fn after_install(&self) -> Option<&'static str> {
        match self.provider.key {
            "codex" => Some("Codex asks once to trust it (/hooks)"),
            _ => None,
        }
    }

    /// Another file the agent also loads hooks from, where a gf hook would
    /// report every event twice (Codex reads `hooks.json` beside
    /// `config.toml`).
    pub fn also_loaded(&self) -> Option<(PathBuf, Format)> {
        match self.provider.key {
            "codex" => Some((self.file.with_file_name("hooks.json"), Format::Json)),
            _ => None,
        }
    }
}

impl Target {
    /// The agent's own folder (`~/.claude`), where it also keeps its
    /// conversations.
    pub fn home(&self) -> PathBuf {
        let dir = self.file.parent().unwrap_or(Path::new(""));
        match self.format {
            // One file of several in `hooks`.
            Format::HookFile => dir.parent().unwrap_or(dir).to_owned(),
            // `config` is shared with the app and the IDE.
            Format::Named => dir.with_file_name("antigravity-cli"),
            Format::Json | Format::Toml => dir.to_owned(),
        }
    }
}

/// Whether gf's hook is in a settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookState {
    /// No settings file yet.
    NoFile,
    Absent,
    /// Installed, running this bridge.
    Installed(String),
    /// Installed by a gf that did not read all the events this one does:
    /// installing again adds them. Or a matcher keeps some tools from it.
    Outdated(String),
    /// A hook of gf's cannot report: its program is gone, or it names
    /// another agent. Installing again replaces it.
    Broken(String),
    /// Installed, and the settings turn every hook off (`disableAllHooks`):
    /// the user's choice, which installing again leaves.
    Disabled(String),
}

impl HookState {
    /// Whether the agent reports to gf.
    pub fn installed(&self) -> bool {
        matches!(
            self,
            Self::Installed(_) | Self::Outdated(_) | Self::Broken(_) | Self::Disabled(_)
        )
    }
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
        "copilot" => (
            dir("COPILOT_HOME", ".copilot")
                .join("hooks")
                .join("gf.json"),
            Format::HookFile,
        ),
        // Not `antigravity-cli/settings.json`: hooks there are not loaded.
        "antigravity" => (
            home.join(".gemini").join("config").join("hooks.json"),
            Format::Named,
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

/// The hook command: the bridge's absolute path and the provider.
pub fn command(bridge: &Path, provider: &Provider) -> String {
    command_line(
        &bridge.to_string_lossy(),
        std::path::MAIN_SEPARATOR,
        provider.key,
    )
}

/// Agents run hooks through a shell: sh (Git Bash on Windows), cmd or
/// PowerShell. Windows paths take `/`, which all of them accept and sh does
/// not read as escapes; a path stays bare unless sh would split or expand
/// it, as PowerShell does not run a quoted string. gf hands Windows paths
/// with spaces over by their short name, so they stay bare there too.
fn command_line(path: &str, separator: char, key: &str) -> String {
    let path = if separator == '\\' {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    let special = |c: char| c.is_whitespace() || "\"'\\$`&|;<>()[]{}*?#!".contains(c);
    if !path.chars().any(special) {
        return format!("{path} {key}");
    }
    let mut quoted = String::from('"');
    for c in path.chars() {
        if matches!(c, '"' | '\\' | '$' | '`') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    format!("{quoted}\" {key}")
}

/// The program that a hook command of gf's ([`command`]) runs.
pub fn program(command: &str) -> Option<PathBuf> {
    // One the user quoted by hand.
    if let Some(quoted) = command.strip_prefix('\'') {
        return quoted.split_once('\'').map(|(path, _)| PathBuf::from(path));
    }
    let Some(quoted) = command.strip_prefix('"') else {
        return command.split_whitespace().next().map(PathBuf::from);
    };
    let mut path = String::new();
    let mut chars = quoted.chars();
    loop {
        match chars.next()? {
            '"' => return Some(PathBuf::from(path)),
            // Only what a shell escapes there: a Windows path keeps its own.
            '\\' => match chars.next()? {
                c @ ('\\' | '"' | '$' | '`') => path.push(c),
                c => path.extend(['\\', c]),
            },
            c => path.push(c),
        }
    }
}

/// Every event the provider's hooks report that gf reads, without those its
/// `version` does not know (`None`: a version that cannot be told).
pub fn events(provider: &Provider, version: Option<Version>) -> Vec<&'static str> {
    let mut names = all_events(provider);
    names.retain(|name| {
        provider
            .newer_events
            .iter()
            .find(|(newer, _)| newer == name)
            .is_none_or(|(_, since)| version.is_some_and(|v| v >= *since))
    });
    names
}

fn all_events(provider: &Provider) -> Vec<&'static str> {
    let e = &provider.events;
    let mut names: Vec<&'static str> = [
        e.session_start,
        e.prompt,
        e.tool_start,
        e.tool_end,
        e.tool_failure,
        e.permission,
        e.notification,
        e.subagent_start,
        e.subagent_stop,
        e.turn_end,
        e.turn_abort,
        e.session_end,
    ]
    .concat();
    let mut seen = std::collections::HashSet::new();
    names.retain(|n| seen.insert(*n));
    names
}

/// The matcher of gf's entries: all tools.
const MATCHER: &str = "*";
/// The name of gf's hook in [`Format::Named`].
const NAME: &str = "gf";

/// The command runs gf's bridge: one that only mentions it is the user's.
pub(crate) fn is_ours(command: &str) -> bool {
    let Some(program) = program(command) else {
        return false;
    };
    let program = program.to_string_lossy();
    let name = program.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = name.to_ascii_lowercase();
    // `GF-AGE~1.EXE`: the short name a Windows path with spaces is given by.
    name.strip_suffix(".exe").unwrap_or(&name) == BRIDGE || name.starts_with("gf-age~")
}

/// A hook command of gf's reports for `provider`: its program is there and
/// is told that name.
fn runs(command: &str, provider: &Provider) -> bool {
    command.split_whitespace().next_back() == Some(provider.key) && program_there(command)
}

/// The program of a hook command of gf's is there to run. A path the shell
/// expands (`$HOME`, `~`) is not for gf to judge.
pub(crate) fn program_there(command: &str) -> bool {
    command.trim_start_matches('"').starts_with(['$', '~'])
        || program(command).is_some_and(|program| program.is_file())
}

/// A matcher of gf's entries that leaves tools out.
fn narrows(matcher: Option<&str>) -> bool {
    matcher.is_some_and(|m| !["", MATCHER, ".*"].contains(&m))
}

/// Whether gf's hook is in `text`, and its command.
pub fn find(text: &str, format: Format) -> io::Result<Option<String>> {
    Ok(hooked(text, format)?.pop().map(|(_, command)| command))
}

/// Whether a gf hook in `text`, a file Codex loads beside its settings,
/// reports events a second time. One under Claude's name, which Codex's
/// import of Claude Code's settings leaves, does not: Codex's events sent
/// under it are dropped ([`crate::event::parse`]).
pub fn repeats(text: &str, format: Format) -> io::Result<bool> {
    Ok(hooked(text, format)?
        .iter()
        .any(|(_, command)| !command.trim_end().ends_with(" claude")))
}

/// gf's hooks in `text`: the event and the command of each.
fn hooked(text: &str, format: Format) -> io::Result<Vec<(String, String)>> {
    let mut found = Vec::new();
    match format {
        Format::Json | Format::HookFile => {
            let root = parse_json(text)?;
            let events = root.get("hooks").and_then(Value::as_object);
            for (event, entries) in events.into_iter().flatten() {
                let entries = entries.as_array().into_iter().flatten();
                let mut add = |command: Option<&str>| {
                    found.extend(command.map(|c| (event.clone(), c.to_owned())));
                };
                if format == Format::HookFile {
                    entries.for_each(|hook| add(file_hook_command(hook)));
                    continue;
                }
                for hook in entries
                    .filter_map(|group| group.get("hooks").and_then(Value::as_array))
                    .flatten()
                {
                    add(hook
                        .get("command")
                        .and_then(Value::as_str)
                        .filter(|c| is_ours(c)));
                }
            }
        }
        Format::Named => {
            let root = parse_json(text)?;
            for hook in root.as_object().into_iter().flat_map(Map::values) {
                // Turned off in the agent's own `/hooks`: it does not run.
                if hook.get("enabled").and_then(Value::as_bool) == Some(false) {
                    continue;
                }
                for (event, entries) in hook.as_object().into_iter().flatten() {
                    for entry in entries.as_array().into_iter().flatten() {
                        let group = entry.get("hooks").and_then(Value::as_array);
                        let ours = group
                            .into_iter()
                            .flatten()
                            .chain([entry])
                            .filter_map(our_command);
                        found.extend(ours.map(|c| (event.clone(), c.to_owned())));
                    }
                }
            }
        }
        Format::Toml => {
            let doc = parse_toml(text)?;
            if let Some(hooks) = doc.get("hooks").and_then(|h| h.as_table_like()) {
                for (event, groups) in hooks.iter() {
                    for_each_toml_hook(groups, &mut |c| {
                        if is_ours(c) {
                            found.push((event.to_owned(), c.to_owned()));
                        }
                    });
                }
            }
        }
    }
    Ok(found)
}

/// Whether a matcher keeps some tools from a hook of gf's.
fn narrowed(text: &str, format: Format) -> io::Result<bool> {
    let ours = |hooks: Option<&Value>| {
        let hooks = hooks.and_then(Value::as_array).into_iter().flatten();
        hooks.filter_map(our_command).next().is_some()
    };
    let narrow = |group: &Value| {
        narrows(group.get("matcher").and_then(Value::as_str)) && ours(group.get("hooks"))
    };
    Ok(match format {
        // No matchers: Copilot's entries are the commands.
        Format::HookFile => false,
        Format::Json => {
            let root = parse_json(text)?;
            let events = root.get("hooks").and_then(Value::as_object);
            let mut groups = events.into_iter().flat_map(Map::values);
            groups.any(|g| g.as_array().is_some_and(|g| g.iter().any(narrow)))
        }
        Format::Named => {
            let root = parse_json(text)?;
            let hooks = root.as_object().into_iter().flat_map(Map::values);
            let mut events = hooks
                .filter(|hook| hook.get("enabled") != Some(&Value::Bool(false)))
                .filter_map(Value::as_object)
                .flat_map(Map::values);
            events.any(|g| g.as_array().is_some_and(|g| g.iter().any(narrow)))
        }
        Format::Toml => {
            let doc = parse_toml(text)?;
            let hooks = doc.get("hooks").and_then(|h| h.as_table_like());
            hooks.is_some_and(|hooks| hooks.iter().any(|(_, groups)| narrowed_toml(groups)))
        }
    })
}

/// [`narrowed`] for the groups of one event in `config.toml`.
fn narrowed_toml(groups: &toml_edit::Item) -> bool {
    use toml_edit::{Item, Value as TValue};
    let groups: Vec<toml_edit::Table> = match groups {
        Item::Value(TValue::Array(list)) => list
            .iter()
            .filter_map(TValue::as_inline_table)
            .map(|t| t.clone().into_table())
            .collect(),
        Item::ArrayOfTables(list) => list.iter().cloned().collect(),
        _ => Vec::new(),
    };
    groups.into_iter().any(|group| {
        let matcher = group.get("matcher").and_then(toml_edit::Item::as_str);
        if !narrows(matcher) {
            return false;
        }
        let mut ours = false;
        let mut one = toml_edit::ArrayOfTables::new();
        one.push(group);
        for_each_toml_hook(&toml_edit::Item::ArrayOfTables(one), &mut |c| {
            ours |= is_ours(c);
        });
        ours
    })
}

/// Whether the settings turn every hook off (Claude Code, Copilot).
fn turned_off(text: &str, format: Format) -> io::Result<bool> {
    Ok(matches!(format, Format::Json | Format::HookFile)
        && parse_json(text)?.get("disableAllHooks") == Some(&Value::Bool(true)))
}

/// `text` with gf's hook for `provider` running `bridge`, replacing an
/// older one. `version`: see [`events`].
pub fn install(
    text: &str,
    format: Format,
    provider: &Provider,
    bridge: &Path,
    version: Option<Version>,
) -> io::Result<String> {
    let removed = remove(text, format)?;
    let command = command(bridge, provider);
    match format {
        Format::Json => {
            let mut root = parse_json(&removed)?;
            let obj = root
                .as_object_mut()
                .ok_or_else(|| invalid("not a JSON object"))?;
            let hooks = or_empty(obj, "hooks", Value::Object(Map::new()))
                .as_object_mut()
                .ok_or_else(|| invalid("`hooks` is not an object"))?;
            for event in events(provider, version) {
                let groups = or_empty(hooks, event, Value::Array(Vec::new()))
                    .as_array_mut()
                    .ok_or_else(|| invalid(&format!("`hooks.{event}` is not a list")))?;
                let group = json!({
                    "matcher": MATCHER,
                    "hooks": [{"type": "command", "command": command}],
                });
                groups.push(group);
            }
            write_json(&root)
        }
        Format::HookFile => {
            let mut root = parse_json(&removed)?;
            let obj = root
                .as_object_mut()
                .ok_or_else(|| invalid("not a JSON object"))?;
            obj.entry("version").or_insert(json!(1));
            let hooks = or_empty(obj, "hooks", Value::Object(Map::new()))
                .as_object_mut()
                .ok_or_else(|| invalid("`hooks` is not an object"))?;
            for event in events(provider, version) {
                // No matcher: Copilot reads it as a regular expression, and
                // without one a hook runs for every tool.
                or_empty(hooks, event, Value::Array(Vec::new()))
                    .as_array_mut()
                    .ok_or_else(|| invalid(&format!("`hooks.{event}` is not a list")))?
                    .push(json!({"type": "command", "command": command}));
            }
            write_json(&root)
        }
        Format::Named => {
            let mut root = parse_json(&removed)?;
            let hook = root
                .as_object_mut()
                .ok_or_else(|| invalid("not a JSON object"))?
                .entry(NAME)
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or_else(|| invalid("`gf` is not an object"))?;
            hook.remove("enabled");
            let of_tools = [provider.events.tool_start, provider.events.tool_end].concat();
            for event in events(provider, version) {
                let run = json!({"type": "command", "command": command});
                hook.entry(event)
                    .or_insert_with(|| Value::Array(Vec::new()))
                    .as_array_mut()
                    .ok_or_else(|| invalid(&format!("`gf.{event}` is not a list")))?
                    .push(if of_tools.contains(&event) {
                        json!({"matcher": MATCHER, "hooks": [run]})
                    } else {
                        run
                    });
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
            for event in events(provider, version) {
                let mut hook = InlineTable::new();
                hook.insert("type", "command".into());
                hook.insert("command", command.as_str().into());
                let mut list = Array::new();
                list.push(TValue::InlineTable(hook));
                let mut group = InlineTable::new();
                group.insert("matcher", MATCHER.into());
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

/// The value under `key`: `empty` when it is missing or `null`.
pub(crate) fn or_empty<'a>(
    object: &'a mut Map<String, Value>,
    key: &str,
    empty: Value,
) -> &'a mut Value {
    let value = object.entry(key).or_insert(Value::Null);
    if value.is_null() {
        *value = empty;
    }
    value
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
        Format::HookFile => {
            let mut root = parse_json(text)?;
            let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else {
                return Ok(text.to_owned());
            };
            let before = hooks.clone();
            for list in hooks.values_mut().filter_map(Value::as_array_mut) {
                list.retain(|h| file_hook_command(h).is_none());
            }
            hooks.retain(|_, list| list.as_array().is_none_or(|l| !l.is_empty()));
            if *hooks == before {
                return Ok(text.to_owned());
            }
            let obj = root
                .as_object_mut()
                .ok_or_else(|| invalid("not a JSON object"))?;
            if obj["hooks"].as_object().is_some_and(Map::is_empty) {
                obj.remove("hooks");
            }
            // Only gf's file around gf's hooks: nothing left to keep.
            if obj.keys().all(|k| k == "version") {
                return Ok(String::new());
            }
            write_json(&root)
        }
        Format::Named => {
            let mut root = parse_json(text)?;
            let Some(hooks) = root.as_object_mut() else {
                return Ok(text.to_owned());
            };
            let before = hooks.clone();
            hooks.retain(|_, hook| {
                let Some(events) = hook.as_object_mut() else {
                    return true;
                };
                let whole = events.clone();
                events.retain(|_, entries| {
                    let Some(entries) = entries.as_array_mut() else {
                        return true;
                    };
                    let had = !entries.is_empty();
                    entries.retain_mut(|entry| {
                        let Some(group) = entry.get_mut("hooks").and_then(Value::as_array_mut)
                        else {
                            return our_command(entry).is_none();
                        };
                        let had = !group.is_empty();
                        group.retain(|h| our_command(h).is_none());
                        !had || !group.is_empty()
                    });
                    !had || !entries.is_empty()
                });
                // One that only ran gf's hooks goes with them.
                *events == whole || events.keys().any(|key| key != "enabled")
            });
            if *hooks == before {
                return Ok(text.to_owned());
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
                // gf's hooks come out of every group, also one the user
                // shares with theirs; groups left without hooks go.
                let (removed, empty) = match item {
                    Item::Value(TValue::Array(groups)) => {
                        let mut removed = false;
                        for group in groups.iter_mut() {
                            if let Some(list) = group
                                .as_inline_table_mut()
                                .and_then(|t| t.get_mut("hooks"))
                                .and_then(TValue::as_array_mut)
                            {
                                removed |= strip_toml_hooks(list);
                            }
                        }
                        if removed {
                            groups.retain(|g| {
                                !g.as_inline_table()
                                    .and_then(|t| t.get("hooks"))
                                    .and_then(TValue::as_array)
                                    .is_some_and(toml_edit::Array::is_empty)
                            });
                        }
                        (removed, groups.is_empty())
                    }
                    Item::ArrayOfTables(groups) => {
                        let mut removed = false;
                        for group in groups.iter_mut() {
                            match group.get_mut("hooks") {
                                Some(Item::Value(TValue::Array(list))) => {
                                    removed |= strip_toml_hooks(list);
                                }
                                Some(Item::ArrayOfTables(list)) => {
                                    let before = list.len();
                                    list.retain(|h| {
                                        !h.get("command")
                                            .and_then(Item::as_str)
                                            .is_some_and(is_ours)
                                    });
                                    removed |= list.len() != before;
                                }
                                _ => {}
                            }
                        }
                        if removed {
                            groups.retain(|g| match g.get("hooks") {
                                Some(Item::Value(TValue::Array(list))) => !list.is_empty(),
                                Some(Item::ArrayOfTables(list)) => !list.is_empty(),
                                _ => true,
                            });
                        }
                        (removed, groups.is_empty())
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

/// A hook's command when it runs gf's bridge.
fn our_command(hook: &Value) -> Option<&str> {
    hook.get("command")
        .and_then(Value::as_str)
        .filter(|c| is_ours(c))
}

/// The command of a hook file's entry when it runs gf's bridge (`command`,
/// or the per-shell `bash`/`powershell`).
fn file_hook_command(hook: &Value) -> Option<&str> {
    ["command", "bash", "powershell"]
        .iter()
        .filter_map(|k| hook.get(*k).and_then(Value::as_str))
        .find(|c| is_ours(c))
}

/// Takes gf's hooks out of a TOML group's inline list. Returns whether
/// any were there.
fn strip_toml_hooks(list: &mut toml_edit::Array) -> bool {
    let before = list.len();
    list.retain(|h| {
        !h.as_inline_table()
            .and_then(|t| t.get("command"))
            .and_then(toml_edit::Value::as_str)
            .is_some_and(is_ours)
    });
    list.len() != before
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

pub(crate) fn parse_json(text: &str) -> io::Result<Value> {
    // Some Windows editors put a byte order mark first.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let value: Value = serde_json::from_str(text).map_err(|e| invalid(&e.to_string()))?;
    if !value.is_object() {
        return Err(invalid("not a JSON object"));
    }
    Ok(value)
}

pub(crate) fn write_json(value: &Value) -> io::Result<String> {
    let mut text = serde_json::to_string_pretty(value).map_err(|e| invalid(&e.to_string()))?;
    text.push('\n');
    Ok(text)
}

pub(crate) fn parse_toml(text: &str) -> io::Result<toml_edit::DocumentMut> {
    text.parse()
        .map_err(|e: toml_edit::TomlError| invalid(&e.to_string()))
}

pub(crate) fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

/// Reads whether gf's hook is installed (blocking: run off the UI thread).
/// `version` finds the agent's; it is asked only when an event is missing
/// that some versions do not know.
pub fn state(target: &Target, version: impl FnOnce() -> Option<Version>) -> io::Result<HookState> {
    let text = match std::fs::read_to_string(&target.file) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(HookState::NoFile),
        Err(e) => return Err(e),
    };
    let hooks = hooked(&text, target.format)?;
    let Some((_, command)) = hooks.last() else {
        return Ok(HookState::Absent);
    };
    let missing = |events: Vec<&str>| {
        events
            .iter()
            .any(|event| !hooks.iter().any(|(hooked, _)| hooked == event))
    };
    if let Some((_, broken)) = hooks.iter().find(|(_, c)| !runs(c, target.provider)) {
        return Ok(HookState::Broken(broken.clone()));
    }
    let outdated = narrowed(&text, target.format)?
        || missing(all_events(target.provider)) && missing(events(target.provider, version()));
    Ok(if outdated {
        HookState::Outdated(command.clone())
    } else if turned_off(&text, target.format)? {
        HookState::Disabled(command.clone())
    } else {
        HookState::Installed(command.clone())
    })
}

/// What to do to a settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// Install, running the bridge at this path, for this version of the
    /// agent (see [`events`]).
    Install(PathBuf, Option<Version>),
    Remove,
}

/// Changes the settings file (blocking). The file as it was before gf's
/// first change is kept beside it (`settings.json.gf-backup`), unless it is
/// gf's own, which goes when its hooks do; the new one
/// replaces it whole, so an agent never reads half a file. Both keep the
/// file's permissions (it may hold tokens), and a settings file that is a
/// link (dotfiles) stays one: the file it points to is changed. Removing
/// gf's own file through a link removes only the link.
pub fn apply(target: &Target, change: &Change) -> io::Result<()> {
    rewrite(&target.file, target.owned(), |old| match change {
        Change::Install(bridge, version) => {
            install(old, target.format, target.provider, bridge, *version)
        }
        Change::Remove => remove(old, target.format),
    })
}

/// Changes a settings file of the user's the way [`apply`] does.
pub(crate) fn edit(file: &Path, change: impl FnOnce(&str) -> io::Result<String>) -> io::Result<()> {
    rewrite(file, false, change)
}

/// Puts what `change` makes of the text of `path` in its place. `owned`: the
/// file is gf's.
fn rewrite(
    path: &Path,
    owned: bool,
    change: impl FnOnce(&str) -> io::Result<String>,
) -> io::Result<()> {
    let file = real_path(path)?;
    let (text, permissions) = match std::fs::read_to_string(&file) {
        Ok(text) => (Some(text), Some(std::fs::metadata(&file)?.permissions())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (None, None),
        Err(e) => return Err(e),
    };
    let new = change(text.as_deref().unwrap_or_default())?;
    if text.as_deref().unwrap_or_default() == new {
        return Ok(());
    }
    // gf's own file goes; when it is a link, only the link does, and the
    // file it points to (in a dotfiles folder) is left alone.
    if owned && new.is_empty() {
        return std::fs::remove_file(path);
    }
    let dir = file
        .parent()
        .ok_or_else(|| invalid("settings file has no folder"))?;
    std::fs::create_dir_all(dir)?;
    if let Some(text) = text.as_ref().filter(|_| !owned) {
        let backup = backup_path(path);
        if !backup.exists() {
            replace(&backup, text, permissions.as_ref())?;
        }
    }
    replace(&file, &new, permissions.as_ref())
}

/// The file a settings path names: itself, or where its link points.
fn real_path(file: &Path) -> io::Result<PathBuf> {
    match std::fs::symlink_metadata(file) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(file).map_err(|e| {
            io::Error::new(
                e.kind(),
                format!(
                    "{} links to a file that cannot be read: {e}",
                    file.display()
                ),
            )
        }),
        _ => Ok(file.to_owned()),
    }
}

/// Writes `file` whole through a temporary file beside it. The temporary
/// file is private from the start and takes `permissions` before it
/// becomes `file`; a new file stays private to the user.
fn replace(file: &Path, text: &str, permissions: Option<&std::fs::Permissions>) -> io::Result<()> {
    use std::io::Write;
    let dir = file
        .parent()
        .ok_or_else(|| invalid("settings file has no folder"))?;
    let mut temp = tempfile::Builder::new()
        .prefix(".gf-")
        .suffix(".tmp")
        .tempfile_in(dir)?;
    temp.write_all(text.as_bytes())?;
    if let Some(permissions) = permissions {
        temp.as_file().set_permissions(permissions.clone())?;
    }
    temp.as_file().sync_all()?;
    temp.persist(file).map_err(|e| e.error)?;
    Ok(())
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
    use crate::provider::{ANTIGRAVITY, CLAUDE, CODEX, COPILOT};

    const BRIDGE_PATH: &str = "/Users/me/Library/Application Support/gf/bin/gf-agent-hook";

    fn bridge() -> PathBuf {
        PathBuf::from(BRIDGE_PATH)
    }

    /// A bridge that is there, as an installed one is.
    fn shipped(dir: &Path) -> PathBuf {
        let path = dir.join("gf data").join(BRIDGE);
        std::fs::create_dir_all(path.parent().expect("folder")).expect("folder");
        std::fs::write(&path, "bridge").expect("bridge");
        path
    }

    #[test]
    fn a_hook_that_cannot_report_is_broken_until_installed_again() {
        let dir = tempfile::tempdir().expect("dir");
        let bridge = shipped(dir.path());
        for provider in [&CLAUDE, &CODEX, &COPILOT, &ANTIGRAVITY] {
            let t = target(provider, dir.path(), |_| None).expect("target");
            let state = || super::state(&t, || Some((9, 0, 0))).expect("state");
            let install = || apply(&t, &Change::Install(bridge.clone(), Some((9, 0, 0))));
            install().expect("install");
            assert!(matches!(state(), HookState::Installed(_)), "{:?}", state());
            let good = std::fs::read_to_string(&t.file).expect("settings");
            // The program is gone, or told it is another agent.
            let gone = good.replace("gf data", "gone");
            let other = good.replace(&format!(" {}", provider.key), " other");
            let other = other.replace(&format!("\\\" {}", provider.key), "\\\" other");
            for broken in [gone, other] {
                assert_ne!(broken, good);
                std::fs::write(&t.file, broken).expect("write");
                assert!(matches!(state(), HookState::Broken(_)), "{:?}", state());
                install().expect("repair");
                assert!(matches!(state(), HookState::Installed(_)), "{:?}", state());
            }
        }
    }

    #[test]
    fn a_matcher_that_leaves_tools_out_is_outdated() {
        let dir = tempfile::tempdir().expect("dir");
        let bridge = shipped(dir.path());
        for provider in [&CLAUDE, &CODEX, &ANTIGRAVITY] {
            let t = target(provider, dir.path(), |_| None).expect("target");
            let state = || super::state(&t, || Some((9, 0, 0))).expect("state");
            let install = || apply(&t, &Change::Install(bridge.clone(), Some((9, 0, 0))));
            install().expect("install");
            let text = std::fs::read_to_string(&t.file).expect("settings");
            std::fs::write(&t.file, text.replace("\"*\"", "\"Bash\"")).expect("write");
            assert!(matches!(state(), HookState::Outdated(_)), "{:?}", state());
            install().expect("again");
            assert!(matches!(state(), HookState::Installed(_)), "{:?}", state());
        }
    }

    #[test]
    fn a_matcher_for_every_tool_is_not_narrow() {
        assert!(!narrows(Some("*")) && !narrows(Some(".*")) && !narrows(None));
        assert!(narrows(Some("Bash")));
    }

    #[test]
    fn hooks_turned_off_in_the_settings_are_told() {
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&CLAUDE, dir.path(), |_| None).expect("claude");
        apply(&t, &Change::Install(shipped(dir.path()), None)).expect("install");
        let text = std::fs::read_to_string(&t.file).expect("settings");
        let off = text.replacen('{', "{\"disableAllHooks\": true,", 1);
        std::fs::write(&t.file, off).expect("write");
        let state = state(&t, || None).expect("state");
        assert!(matches!(state, HookState::Disabled(_)), "{state:?}");
        assert!(state.installed());
    }

    #[test]
    fn a_command_that_only_names_the_bridge_is_the_users() {
        let user = r#"{"hooks": {"Stop": [{"hooks": [
            {"type": "command", "command": "echo gf-agent-hook >> log"},
            {"type": "command", "command": "/p/not-gf-agent-hook claude"}]}]}}"#;
        assert_eq!(find(user, Format::Json).expect("read"), None);
        assert_eq!(remove(user, Format::Json).expect("remove"), user);
        for ours in [
            "C:/gf/gf-agent-hook.exe claude",
            "C:/Users/JANEDO~1/gf/bin/GF-AGE~1.EXE claude",
            "\"/a b/gf-agent-hook\" claude",
            "'/p/gf-agent-hook' claude",
            r#""C:\Users\John Doe\gf\gf-agent-hook.exe" claude"#,
        ] {
            assert!(is_ours(ours), "{ours}");
        }
        for expanded in [
            "$HOME/gf/gf-agent-hook claude",
            "\"$HOME/a b/gf-agent-hook\" claude",
            "~/gf/gf-agent-hook claude",
        ] {
            assert!(runs(expanded, &CLAUDE), "{expanded}");
        }
    }

    #[test]
    fn null_and_a_byte_order_mark_do_not_stop_installing() {
        for text in [
            r#"{"hooks": null}"#,
            r#"{"hooks": {"Stop": null}}"#,
            "\u{feff}{}",
        ] {
            let installed = install(text, Format::Json, &CLAUDE, &bridge(), None).expect(text);
            assert!(find(&installed, Format::Json).expect("read").is_some());
        }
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
        let copilot = target(&COPILOT, home, |v| {
            (v == "COPILOT_HOME").then(|| "/x/copilot".into())
        })
        .expect("copilot");
        assert_eq!(copilot.file, PathBuf::from("/x/copilot/hooks/gf.json"));
        assert!(copilot.owned());
        assert!(!t.owned());
    }

    #[test]
    fn a_copilot_hook_file_has_every_event_without_a_matcher() {
        let installed = install("", Format::HookFile, &COPILOT, &bridge(), None).expect("install");
        let root: Value = serde_json::from_str(&installed).expect("json");
        assert_eq!(root["version"], 1);
        let command = command(&bridge(), &COPILOT);
        for event in events(&COPILOT, None) {
            assert_eq!(
                root["hooks"][event],
                json!([{"type": "command", "command": command}]),
                "{event}"
            );
        }
        assert!(root["hooks"].get("PermissionRequest").is_none());
        assert_eq!(
            find(&installed, Format::HookFile).expect("read"),
            Some(command.clone())
        );
        // Installing again replaces gf's hooks rather than adding more.
        let again =
            install(&installed, Format::HookFile, &COPILOT, &bridge(), None).expect("again");
        assert_eq!(again, installed);
        assert_eq!(remove(&installed, Format::HookFile).expect("remove"), "");
    }

    #[test]
    fn a_hook_file_keeps_hooks_someone_added_to_it() {
        let user =
            r#"{"version": 1, "hooks": {"Stop": [{"type": "command", "bash": "say done"}]}}"#;
        let installed =
            install(user, Format::HookFile, &COPILOT, &bridge(), None).expect("install");
        let removed = remove(&installed, Format::HookFile).expect("remove");
        let root: Value = serde_json::from_str(&removed).expect("json");
        assert_eq!(
            root["hooks"],
            json!({"Stop": [{"type": "command", "bash": "say done"}]})
        );
        let theirs = r#"{"hooks": {"Stop": [{"bash": "/p/gf-agent-hook copilot"}]}}"#;
        assert!(find(theirs, Format::HookFile).expect("read").is_some());
    }

    #[test]
    fn removing_gf_hooks_removes_gfs_own_file() {
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&COPILOT, dir.path(), |_| None).expect("copilot");
        apply(&t, &Change::Install(shipped(dir.path()), None)).expect("install");
        assert!(matches!(
            state(&t, || None).expect("state"),
            HookState::Installed(_)
        ));
        apply(&t, &Change::Install(shipped(dir.path()), None)).expect("install again");
        assert!(
            !backup_path(&t.file).exists(),
            "gf's own file is not backed up"
        );
        apply(&t, &Change::Remove).expect("remove");
        assert!(!t.file.exists());
        assert_eq!(state(&t, || None).expect("state"), HookState::NoFile);
        assert!(t.file.parent().expect("hooks folder").is_dir());
    }

    #[test]
    fn paths_a_shell_would_split_are_quoted() {
        assert_eq!(
            command(&bridge(), &CLAUDE),
            format!("\"{BRIDGE_PATH}\" claude")
        );
        assert_eq!(
            command(Path::new("/opt/gf/gf-agent-hook"), &CODEX),
            "/opt/gf/gf-agent-hook codex"
        );
        assert_eq!(
            command_line("/home/a$b/gf-agent-hook", '/', "claude"),
            "\"/home/a\\$b/gf-agent-hook\" claude"
        );
    }

    #[test]
    fn windows_paths_use_slashes_every_shell_reads() {
        assert_eq!(
            command_line(
                r"C:\Users\me\AppData\Roaming\gf\bin\gf-agent-hook.exe",
                '\\',
                "claude"
            ),
            "C:/Users/me/AppData/Roaming/gf/bin/gf-agent-hook.exe claude"
        );
        assert_eq!(
            command_line(r"C:\Users\Kim Lee\gf\gf-agent-hook.exe", '\\', "codex"),
            "\"C:/Users/Kim Lee/gf/gf-agent-hook.exe\" codex"
        );
    }

    #[test]
    fn a_command_tells_the_program_it_runs() {
        for path in ["/opt/gf/gf-agent-hook", "/home/a$b \"c\\/gf-agent-hook"] {
            let command = command(Path::new(path), &CODEX);
            assert_eq!(program(&command), Some(PathBuf::from(path)), "{command}");
        }
        assert_eq!((program(""), program("\"/half")), (None, None));
    }

    #[cfg(unix)]
    #[test]
    fn a_private_settings_file_stays_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&CLAUDE, dir.path(), |_| None).expect("claude");
        std::fs::create_dir_all(t.file.parent().expect("folder")).expect("folder");
        std::fs::write(&t.file, "{\"env\":{\"TOKEN\":\"secret\"}}\n").expect("settings");
        std::fs::set_permissions(&t.file, std::fs::Permissions::from_mode(0o600)).expect("chmod");
        apply(&t, &Change::Install(bridge(), None)).expect("install");
        apply(&t, &Change::Remove).expect("remove");
        for file in [&t.file, &backup_path(&t.file)] {
            let mode = std::fs::metadata(file).expect("file").permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", file.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_settings_file_stays_a_link() {
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&CLAUDE, dir.path(), |_| None).expect("claude");
        let dotfiles = dir.path().join("dotfiles");
        std::fs::create_dir_all(&dotfiles).expect("dotfiles");
        let real = dotfiles.join("settings.json");
        std::fs::write(&real, "{}\n").expect("settings");
        std::fs::create_dir_all(t.file.parent().expect("folder")).expect("folder");
        std::os::unix::fs::symlink(&real, &t.file).expect("link");
        apply(&t, &Change::Install(bridge(), None)).expect("install");
        let meta = std::fs::symlink_metadata(&t.file).expect("link");
        assert!(meta.file_type().is_symlink());
        assert!(
            std::fs::read_to_string(&real)
                .expect("real")
                .contains(BRIDGE)
        );
        std::fs::remove_file(&real).expect("break the link");
        assert!(apply(&t, &Change::Remove).is_err());
        assert!(
            std::fs::symlink_metadata(&t.file)
                .expect("still there")
                .file_type()
                .is_symlink()
        );
    }

    #[cfg(unix)]
    #[test]
    fn removing_gfs_own_linked_file_removes_only_the_link() {
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&COPILOT, dir.path(), |_| None).expect("copilot");
        let dotfiles = dir.path().join("dotfiles");
        std::fs::create_dir_all(&dotfiles).expect("dotfiles");
        let real = dotfiles.join("gf.json");
        std::fs::write(&real, "{}\n").expect("hook file");
        std::fs::create_dir_all(t.file.parent().expect("folder")).expect("folder");
        std::os::unix::fs::symlink(&real, &t.file).expect("link");
        apply(&t, &Change::Install(bridge(), None)).expect("install");
        apply(&t, &Change::Remove).expect("remove");
        assert!(
            std::fs::symlink_metadata(&t.file).is_err(),
            "the link is gone"
        );
        assert!(real.exists(), "the dotfiles file stays");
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
        let installed = install(user, Format::Json, &CLAUDE, &bridge(), None).expect("install");
        let v: Value = serde_json::from_str(&installed).expect("json");
        let keys: Vec<_> = v.as_object().expect("object").keys().cloned().collect();
        assert_eq!(keys, ["model", "hooks", "theme"], "order kept");
        let pre = v["hooks"]["PreToolUse"].as_array().expect("list");
        assert_eq!(pre.len(), 2);
        assert_eq!(pre[0]["hooks"][0]["command"], "my-check");
        assert_eq!(pre[1]["matcher"], "*");
        for event in events(&CLAUDE, None) {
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
            None,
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
        let installed = install(user, Format::Json, &CLAUDE, &bridge(), None).expect("install");
        let removed = remove(&installed, Format::Json).expect("remove");
        assert_eq!(removed, user);
        let odd = "{ \"model\":\"opus\" }";
        assert_eq!(
            remove(odd, Format::Json).expect("remove"),
            odd,
            "nothing to take out"
        );
        assert!(install("[1]", Format::Json, &CLAUDE, &bridge(), None).is_err());
        assert!(install("{bad", Format::Json, &CLAUDE, &bridge(), None).is_err());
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
        let installed = install(user, Format::Toml, &CODEX, &bridge(), None).expect("install");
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
        for event in events(&CODEX, None) {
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
    fn toml_removal_takes_gfs_hook_out_of_a_group_it_shares_with_the_users() {
        let gf = command(&bridge(), &CODEX).replace('"', "\\\"");
        for user in [
            format!(
                "[[hooks.Stop]]\n[[hooks.Stop.hooks]]\ntype = \"command\"\ncommand = \"notify\"\n\
                 [[hooks.Stop.hooks]]\ntype = \"command\"\ncommand = \"{gf}\"\n"
            ),
            format!(
                "[hooks]\nStop = [{{ hooks = [{{ type = \"command\", command = \"notify\" }}, \
                 {{ type = \"command\", command = \"{gf}\" }}] }}]\n"
            ),
        ] {
            assert!(find(&user, Format::Toml).expect("read").is_some(), "{user}");
            let removed = remove(&user, Format::Toml).expect("remove");
            assert_eq!(
                find(&removed, Format::Toml).expect("read"),
                None,
                "{removed}"
            );
            assert!(removed.contains("notify"), "{removed}");
            // Installing again leaves one gf hook per event.
            let installed = install(&user, Format::Toml, &CODEX, &bridge(), None).expect("install");
            assert_eq!(
                installed.matches("gf-agent-hook").count(),
                events(&CODEX, None).len()
            );
        }
    }

    #[test]
    fn toml_without_hooks_gets_a_table_and_loses_it_again() {
        let user = "model = \"gpt-6\"\n";
        let installed = install(user, Format::Toml, &CODEX, &bridge(), None).expect("install");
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
        assert_eq!(state(&t, || None).expect("state"), HookState::NoFile);
        apply(&t, &Change::Remove).expect("nothing to remove");
        assert!(!t.file.exists());

        apply(&t, &Change::Install(shipped(dir.path()), None)).expect("install");
        assert!(matches!(
            state(&t, || None).expect("state"),
            HookState::Installed(_)
        ));
        assert!(!backup_path(&t.file).exists(), "there was no file to keep");

        std::fs::write(&t.file, "{\"model\": \"opus\"}").expect("user file");
        apply(&t, &Change::Install(shipped(dir.path()), None)).expect("install");
        apply(&t, &Change::Remove).expect("remove");
        assert_eq!(state(&t, || None).expect("state"), HookState::Absent);
        assert_eq!(
            std::fs::read_to_string(backup_path(&t.file)).expect("backup"),
            "{\"model\": \"opus\"}"
        );
        assert!(!t.file.with_extension("gf-tmp").exists());
    }

    #[test]
    fn hooks_of_an_older_gf_are_outdated_until_installed_again() {
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&CLAUDE, dir.path(), |_| None).expect("claude");
        let new = Some((2, 1, 356));
        let state = |version| state(&t, || version).expect("state");
        // Without `Interrupt`, as gf 0.7.1 left them.
        apply(&t, &Change::Install(shipped(dir.path()), None)).expect("install");
        assert!(matches!(state(new), HookState::Outdated(_)));
        assert!(state(new).installed());
        // An agent that does not know the event, or may not, lacks nothing.
        assert!(matches!(state(Some((2, 1, 200))), HookState::Installed(_)));
        assert!(matches!(state(None), HookState::Installed(_)));
        apply(&t, &Change::Install(shipped(dir.path()), new)).expect("install again");
        assert!(matches!(state(new), HookState::Installed(_)));
        // Any other event missing is told without the version.
        let text = std::fs::read_to_string(&t.file).expect("settings");
        std::fs::write(&t.file, text.replace("\"SubagentStop\"", "\"Setup\"")).expect("edit");
        assert!(matches!(state(None), HookState::Outdated(_)));

        for provider in [&CODEX, &COPILOT] {
            let t = target(provider, dir.path(), |_| None).expect("target");
            apply(&t, &Change::Install(shipped(dir.path()), None)).expect("install");
            let state = super::state(&t, || panic!("no event depends on it"));
            assert!(matches!(state, Ok(HookState::Installed(_))), "{state:?}");
        }
    }

    #[test]
    fn antigravity_hooks_go_under_a_name_beside_the_users() {
        let dir = tempfile::tempdir().expect("dir");
        let t = target(&ANTIGRAVITY, dir.path(), |_| None).expect("antigravity");
        assert_eq!(t.file, dir.path().join(".gemini/config/hooks.json"));
        assert_eq!(t.home(), dir.path().join(".gemini/antigravity-cli"));
        let user = r#"{
  "lint": {
    "enabled": false,
    "PostToolUse": [{"matcher": "edit_file", "hooks": [{"command": "./lint.sh"}]}],
    "Stop": [{"type": "command", "command": "say done"}]
  }
}"#;
        let version = Some((1, 6, 4));
        let install = |text: &str, version| {
            super::install(text, Format::Named, &ANTIGRAVITY, &bridge(), version).expect("install")
        };
        let installed = install(user, version);
        let root: Value = serde_json::from_str(&installed).expect("JSON");
        assert_eq!(root["lint"]["Stop"][0]["command"], "say done");
        let gf = &root["gf"];
        let command = command(&bridge(), &ANTIGRAVITY);
        for event in ["SessionStart", "PreInvocation", "Stop"] {
            assert_eq!(gf[event][0]["command"], command.as_str(), "{event}");
        }
        for event in ["PreToolUse", "PostToolUse"] {
            assert_eq!(gf[event][0]["matcher"], "*", "{event}");
            assert_eq!(gf[event][0]["hooks"][0]["command"], command.as_str());
        }
        assert_eq!(
            find(&installed, Format::Named).expect("read"),
            Some(command)
        );
        assert_eq!(install(&installed, version), installed, "only once");

        let removed = remove(&installed, Format::Named).expect("remove");
        let left: Value = serde_json::from_str(&removed).expect("JSON");
        assert_eq!(left, serde_json::from_str::<Value>(user).expect("JSON"));
        assert_eq!(remove(user, Format::Named).expect("remove"), user);
        // Turned off in the agent, it does not report.
        let off = installed.replace("\"gf\": {", "\"gf\": {\n    \"enabled\": false,");
        assert_eq!(find(&off, Format::Named).expect("read"), None);
        assert_eq!(install(&off, version), installed);

        // A version that could take the bridge's silence for a denial.
        for old in [None, Some((1, 5, 29))] {
            assert!(!install("", old).contains("PreToolUse"));
        }
    }

    #[test]
    fn an_agent_gets_only_the_events_its_version_knows() {
        let has = |version, event| events(&CLAUDE, version).contains(&event);
        // Claude Code 2.1.300 to 2.1.330 ask about it at every start.
        assert!(!has(Some((2, 1, 330)), "Interrupt"));
        assert!(has(Some((2, 1, 330)), "PermissionDenied"));
        assert!(has(Some((2, 1, 337)), "Interrupt"));
        assert!(has(Some((2, 1, 337)), "StopFailure"));
        assert!(!has(None, "Interrupt") && has(None, "Stop"));
        assert!(events(&CODEX, None).contains(&"Interrupt"));
    }
}

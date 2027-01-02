//! Registering `gf-agent-mcp` with an agent, and allowing its tools, so that
//! the agents in gf's shells can write to each other
//! (docs/AI_INTEGRATION.md §12.6). The user agrees to both when they enable an
//! agent: neither gf nor the agent asks again for each message.
//!
//! gf's entry is the server named `gf` that runs `gf-agent-mcp`; another
//! server of that name is the user's and stays.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::install::{self, invalid, parse_json, parse_toml, write_json};
use crate::mcp::{NAME, SERVER};
use crate::provider::Provider;
use crate::transport::{SOCKET_ENV, TERMINAL_ENV};

/// Allows all of gf's tools in Claude Code's settings.
const CLAUDE_RULE: &str = "mcp__gf__*";
/// The same in Antigravity CLI's.
const ANTIGRAVITY_RULE: &str = "mcp(gf/*)";

/// How an agent takes MCP servers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Way {
    /// `[mcp_servers.gf]` in `config.toml` (Codex).
    Toml,
    /// `{"mcpServers": {"gf": …}}` in a file for just that (Copilot,
    /// Antigravity).
    Json,
    /// The same key, in a file the agent itself rewrites all the time: only
    /// its own `mcp add` and `mcp remove` change it safely (Claude Code).
    Itself,
}

/// A rule under `permissions.allow` of an agent's settings: its tools are
/// not allowed where its servers are.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Allow {
    settings: PathBuf,
    rule: &'static str,
    /// A rule of the user's that allows them too.
    wider: &'static str,
}

/// Where an agent keeps its MCP servers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registry {
    pub provider: &'static Provider,
    pub file: PathBuf,
    way: Way,
    allow: Option<Allow>,
}

/// Whether an agent has gf's server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerState {
    Absent,
    /// Registered, as this program.
    Registered(String),
    /// Registered so, but its tools are not allowed: the agent asks about
    /// each.
    Unallowed(String),
    /// Another server has the name `gf`.
    Taken,
}

impl ServerState {
    pub fn registered(&self) -> bool {
        self.program().is_some()
    }

    /// gf's server as it is registered.
    pub fn program(&self) -> Option<&Path> {
        match self {
            Self::Registered(program) | Self::Unallowed(program) => Some(Path::new(program)),
            Self::Absent | Self::Taken => None,
        }
    }
}

/// The registry of `provider` for the user with home folder `home`; `env`
/// reads environment variables that move it.
pub fn registry(
    provider: &'static Provider,
    home: &Path,
    env: impl Fn(&str) -> Option<OsString>,
) -> Option<Registry> {
    let moved = |var: &str| env(var).filter(|v| !v.is_empty()).map(PathBuf::from);
    let settings = install::target(provider, home, &env)?;
    let (file, way, allow) = match provider.key {
        "claude" => (
            moved("CLAUDE_CONFIG_DIR")
                .unwrap_or_else(|| home.to_owned())
                .join(".claude.json"),
            Way::Itself,
            Some(Allow {
                settings: settings.file,
                rule: CLAUDE_RULE,
                wider: "mcp__gf",
            }),
        ),
        "codex" => (settings.file, Way::Toml, None),
        "copilot" => (settings.home().join("mcp-config.json"), Way::Json, None),
        // Shared with the Antigravity app and IDE, where gf's server finds
        // no gf to ask; the rules are the CLI's own.
        "antigravity" => (
            settings.file.with_file_name("mcp_config.json"),
            Way::Json,
            Some(Allow {
                settings: settings.home().join("settings.json"),
                rule: ANTIGRAVITY_RULE,
                wider: "mcp(*)",
            }),
        ),
        _ => return None,
    };
    Some(Registry {
        provider,
        file,
        way,
        allow,
    })
}

impl Registry {
    /// The files a change goes to.
    pub fn files(&self) -> Vec<&Path> {
        let allow = self.allow.as_ref().map(|allow| allow.settings.as_path());
        std::iter::once(self.file.as_path()).chain(allow).collect()
    }

    /// Whether the agent's own program makes the change: it has to be there.
    pub fn by_agent(&self) -> bool {
        self.way == Way::Itself
    }

    /// Reads whether gf's server is registered (blocking).
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be read or is not what the agent takes.
    pub fn state(&self) -> io::Result<ServerState> {
        let text = match std::fs::read_to_string(&self.file) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ServerState::Absent),
            Err(e) => return Err(e),
        };
        Ok(match self.state_in(&text)? {
            ServerState::Registered(program) if !self.allowed() => ServerState::Unallowed(program),
            state => state,
        })
    }

    /// Whether the agent's settings allow the tools. Not when they cannot be
    /// read: setting it up again says why.
    fn allowed(&self) -> bool {
        self.allow.as_ref().is_none_or(|allow| {
            std::fs::read_to_string(&allow.settings)
                .and_then(|text| allow.is_in(&text))
                .unwrap_or(false)
        })
    }

    fn state_in(&self, text: &str) -> io::Result<ServerState> {
        // `None`: no such server. One without a command (a URL) is not gf's.
        let command = match self.way {
            Way::Toml => parse_toml(text)?
                .get("mcp_servers")
                .and_then(|servers| servers.get(NAME))
                .map(|server| {
                    let command = server.get("command").and_then(toml_edit::Item::as_str);
                    command.unwrap_or_default().to_owned()
                }),
            Way::Json | Way::Itself => parse_json(text)?["mcpServers"].get(NAME).map(|server| {
                let command = server["command"].as_str();
                command.unwrap_or_default().to_owned()
            }),
        };
        Ok(match command {
            None => ServerState::Absent,
            Some(command) if command.contains(SERVER) => ServerState::Registered(command),
            Some(_) => ServerState::Taken,
        })
    }

    /// Registers the server at `server` and allows its tools (blocking).
    /// `run` runs the agent's program with arguments.
    ///
    /// # Errors
    ///
    /// Fails when another server is called `gf`, or a file or the agent's
    /// program does.
    pub fn register(
        &self,
        server: &Path,
        run: impl Fn(&[OsString]) -> io::Result<()>,
    ) -> io::Result<()> {
        let state = self.state()?;
        if state == ServerState::Taken {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "{} has another MCP server named `{NAME}`",
                    self.provider.name
                ),
            ));
        }
        // The same one stays as it is, with what the user set for it.
        if state.program() != Some(server) {
            match self.way {
                Way::Toml => install::edit(&self.file, |text| self.toml_with(text, server))?,
                Way::Json => install::edit(&self.file, |text| self.json_with(text, server))?,
                Way::Itself => {
                    // `mcp add` does not replace one.
                    if state.registered() {
                        run(&remove_arguments())?;
                    }
                    run(&self.add_arguments(server))?;
                }
            }
        }
        self.allow.as_ref().map_or(Ok(()), |allow| {
            install::edit(&allow.settings, |text| allow.with(text))
        })
    }

    /// Takes the server and the leave for its tools out again (blocking).
    ///
    /// # Errors
    ///
    /// Fails when a file or the agent's program does.
    pub fn unregister(&self, run: impl Fn(&[OsString]) -> io::Result<()>) -> io::Result<()> {
        let state = self.state()?;
        // The user's own server of that name stays, and the leave for its
        // tools with it.
        if state == ServerState::Taken {
            return Ok(());
        }
        let removed = if state.registered() {
            match self.way {
                Way::Toml => install::edit(&self.file, toml_without),
                Way::Json => install::edit(&self.file, json_without),
                Way::Itself => match run(&remove_arguments()) {
                    // The agent is gone: nothing else writes its file now.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {
                        install::edit(&self.file, json_without)
                    }
                    done => done,
                },
            }
        } else {
            Ok(())
        };
        // The one is taken out though the other fails.
        let disallowed = self.allow.as_ref().map_or(Ok(()), |allow| {
            install::edit(&allow.settings, |text| allow.without(text))
        });
        removed.and(disallowed)
    }

    fn add_arguments(&self, server: &Path) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = ["mcp", "add", "--scope", "user", NAME, "--"]
            .map(OsString::from)
            .into();
        arguments.push(server.into());
        arguments.push(self.provider.key.into());
        arguments
    }

    fn toml_with(&self, text: &str, server: &Path) -> io::Result<String> {
        use toml_edit::{Array, Item, Table, value};
        let mut doc = parse_toml(text)?;
        if !doc.contains_key("mcp_servers") {
            // Only `[mcp_servers.gf]` is written, without its parent.
            let mut servers = Table::new();
            servers.set_implicit(true);
            doc.insert("mcp_servers", Item::Table(servers));
        }
        let servers = doc["mcp_servers"]
            .as_table_like_mut()
            .ok_or_else(|| invalid("`mcp_servers` is not a table"))?;
        let mut entry = Table::new();
        entry.insert("command", value(server.to_string_lossy().as_ref()));
        entry.insert("args", value(Array::from_iter([self.provider.key])));
        // Codex hands on no others.
        entry.insert(
            "env_vars",
            value(Array::from_iter([SOCKET_ENV, TERMINAL_ENV])),
        );
        entry.insert("default_tools_approval_mode", value("approve"));
        servers.insert(NAME, Item::Table(entry));
        Ok(doc.to_string())
    }

    fn json_with(&self, text: &str, server: &Path) -> io::Result<String> {
        let mut root = parse_json(text)?;
        let mut entry = json!({
            "command": server.to_string_lossy(),
            "args": [self.provider.key],
        });
        // Copilot's own; `tools` means something else to Antigravity.
        if self.provider.key == "copilot" {
            entry["type"] = json!("local");
            entry["tools"] = json!(["*"]);
        }
        object(&mut root, "mcpServers")?.insert(NAME.to_owned(), entry);
        write_json(&root)
    }
}

fn remove_arguments() -> Vec<OsString> {
    ["mcp", "remove", "--scope", "user", NAME]
        .map(OsString::from)
        .into()
}

/// The object under `key` of `root`; a new one when it is missing.
fn object<'a>(root: &'a mut Value, key: &str) -> io::Result<&'a mut Map<String, Value>> {
    let root = root
        .as_object_mut()
        .ok_or_else(|| invalid("not a JSON object"))?;
    install::or_empty(root, key, Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| invalid(&format!("`{key}` is not an object")))
}

fn toml_without(text: &str) -> io::Result<String> {
    let mut doc = parse_toml(text)?;
    if let Some(servers) = doc
        .get_mut("mcp_servers")
        .and_then(|servers| servers.as_table_like_mut())
    {
        servers.remove(NAME);
        if servers.is_empty() {
            doc.remove("mcp_servers");
        }
    }
    Ok(doc.to_string())
}

/// Leaves `mcpServers` in, also when it is empty: Copilot (1.0.129) refuses a
/// file without it.
fn json_without(text: &str) -> io::Result<String> {
    let mut root = parse_json(text)?;
    object(&mut root, "mcpServers")?.shift_remove(NAME);
    write_json(&root)
}

impl Allow {
    fn is_in(&self, text: &str) -> io::Result<bool> {
        Ok(parse_json(text)?
            .pointer("/permissions/allow")
            .and_then(Value::as_array)
            .is_some_and(|allowed| allowed.iter().any(|rule| self.covered_by(rule))))
    }

    fn covered_by(&self, rule: &Value) -> bool {
        rule == self.rule || rule == self.wider
    }

    fn with(&self, text: &str) -> io::Result<String> {
        let mut root = parse_json(text)?;
        let permissions = object(&mut root, "permissions")?;
        let allowed = install::or_empty(permissions, "allow", json!([]))
            .as_array_mut()
            .ok_or_else(|| invalid("`permissions.allow` is not a list"))?;
        if allowed.iter().any(|rule| self.covered_by(rule)) {
            return Ok(text.to_owned());
        }
        allowed.push(json!(self.rule));
        write_json(&root)
    }

    fn without(&self, text: &str) -> io::Result<String> {
        let mut root = parse_json(text)?;
        let Some(permissions) = root.get_mut("permissions").and_then(Value::as_object_mut) else {
            return Ok(text.to_owned());
        };
        let Some(allowed) = permissions.get_mut("allow").and_then(Value::as_array_mut) else {
            return Ok(text.to_owned());
        };
        let before = allowed.len();
        allowed.retain(|rule| rule != self.rule);
        if allowed.len() == before {
            return Ok(text.to_owned());
        }
        if allowed.is_empty() {
            permissions.shift_remove("allow");
        }
        if permissions.is_empty()
            && let Some(root) = root.as_object_mut()
        {
            root.shift_remove("permissions");
        }
        write_json(&root)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::provider::{ANTIGRAVITY, CLAUDE, CODEX, COPILOT};

    const PATH: &str = "/Users/me/Library/Application Support/gf/bin/gf-agent-mcp";

    fn of(provider: &'static Provider, home: &Path) -> Registry {
        registry(provider, home, |_| None).expect("a registry")
    }

    fn nothing_runs(arguments: &[OsString]) -> io::Result<()> {
        panic!("ran {arguments:?}")
    }

    #[test]
    fn every_followed_agent_has_a_registry() {
        for provider in crate::provider::ALL {
            of(provider, Path::new("/home/me"));
        }
    }

    #[test]
    fn registries_follow_the_agents_own_variables() {
        let home = Path::new("/home/me");
        assert_eq!(of(&CLAUDE, home).file, home.join(".claude.json"));
        assert_eq!(
            of(&COPILOT, home).file,
            home.join(".copilot/mcp-config.json")
        );
        let moved = registry(&CLAUDE, home, |var| {
            (var == "CLAUDE_CONFIG_DIR").then(|| "/cfg".into())
        })
        .expect("a registry");
        assert_eq!(
            moved.files(),
            [
                Path::new("/cfg/.claude.json"),
                Path::new("/cfg/settings.json")
            ]
        );
    }

    #[test]
    fn codex_keeps_the_users_config_around_gfs_server() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = of(&CODEX, dir.path());
        std::fs::create_dir(dir.path().join(".codex")).expect("folder");
        let before = "# mine\nmodel = \"x\"\n\n[mcp_servers.other]\ncommand = \"o\" # keep\n";
        std::fs::write(&registry.file, before).expect("write");
        assert_eq!(registry.state().expect("state"), ServerState::Absent);
        registry
            .register(Path::new(PATH), nothing_runs)
            .expect("registered");
        assert_eq!(
            registry.state().expect("state"),
            ServerState::Registered(PATH.into())
        );
        let text = std::fs::read_to_string(&registry.file).expect("read");
        assert!(text.starts_with(before), "{text}");
        for line in [
            "[mcp_servers.gf]",
            r#"args = ["codex"]"#,
            r#"env_vars = ["GF_AGENT_SOCKET", "GF_TERMINAL_ID"]"#,
            r#"default_tools_approval_mode = "approve""#,
        ] {
            assert!(text.contains(line), "{line} in {text}");
        }
        registry.unregister(nothing_runs).expect("unregistered");
        let text = std::fs::read_to_string(&registry.file).expect("read");
        assert_eq!(text, before);
    }

    #[test]
    fn copilots_file_is_made_and_other_servers_stay() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = of(&COPILOT, dir.path());
        registry
            .register(Path::new(PATH), nothing_runs)
            .expect("registered");
        assert!(registry.state().expect("state").registered());
        let other = r#"{"mcpServers": {"other": {"command": "o"}}}"#;
        let with = registry.json_with(other, Path::new(PATH)).expect("added");
        let without = json_without(&with).expect("removed");
        assert_eq!(parse_json(&without).ok(), parse_json(other).ok());
        // Of a file gf made, what Copilot still reads.
        registry.unregister(nothing_runs).expect("unregistered");
        let left = std::fs::read_to_string(&registry.file).expect("read");
        assert_eq!(parse_json(&left).ok(), Some(json!({"mcpServers": {}})));
    }

    #[test]
    fn antigravity_keeps_its_servers_and_its_rules_apart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = of(&ANTIGRAVITY, dir.path());
        let gemini = dir.path().join(".gemini");
        let settings = gemini.join("antigravity-cli/settings.json");
        assert_eq!(registry.file, gemini.join("config/mcp_config.json"));
        assert_eq!(registry.files(), [&registry.file, &settings]);
        let write = |file: &Path, value: &Value| {
            std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
            std::fs::write(file, value.to_string()).expect("write");
        };
        let read = |file: &Path| parse_json(&std::fs::read_to_string(file).expect("read")).ok();
        let servers = json!({"mcpServers": {"other": {"command": "o"}}});
        let rules = json!({"model": "x", "permissions": {"allow": ["command(git)"], "deny": []}});
        write(&registry.file, &servers);
        write(&settings, &rules);
        for _ in 0..2 {
            registry
                .register(Path::new(PATH), nothing_runs)
                .expect("registered");
        }
        let with = read(&registry.file).expect("JSON");
        // Only what Antigravity documents for a server.
        assert_eq!(
            with["mcpServers"]["gf"],
            json!({"command": PATH, "args": ["antigravity"]})
        );
        assert_eq!(
            read(&settings).expect("JSON")["permissions"]["allow"],
            json!(["command(git)", "mcp(gf/*)"])
        );
        registry.unregister(nothing_runs).expect("unregistered");
        assert_eq!(
            (read(&registry.file), read(&settings)),
            (Some(servers), Some(rules))
        );
    }

    #[test]
    fn claude_registers_it_itself_and_its_settings_allow_the_tools() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = of(&CLAUDE, dir.path());
        let settings = dir.path().join(".claude/settings.json");
        std::fs::create_dir(dir.path().join(".claude")).expect("folder");
        let before = json!({"permissions": {"allow": ["Bash(ls)"]}, "model": "x"});
        std::fs::write(&settings, before.to_string()).expect("write");
        let read = || parse_json(&std::fs::read_to_string(&settings).expect("read")).expect("JSON");
        let ran = RefCell::new(Vec::new());
        let run = |arguments: &[OsString]| {
            let words: Vec<_> = arguments.iter().map(|a| a.to_string_lossy()).collect();
            ran.borrow_mut().push(words.join(" "));
            Ok(())
        };
        let has = |command: &str| {
            let servers = json!({"mcpServers": {"gf": {"command": command}}});
            std::fs::write(&registry.file, servers.to_string()).expect("write");
        };
        registry.register(Path::new(PATH), run).expect("registered");
        let add = format!("mcp add --scope user gf -- {PATH} claude");
        let remove = "mcp remove --scope user gf";
        assert_eq!(ran.take(), [add.as_str()]);
        assert_eq!(
            read()["permissions"]["allow"],
            json!(["Bash(ls)", CLAUDE_RULE])
        );
        // Again: the same one stays, one elsewhere is replaced.
        has(PATH);
        registry.register(Path::new(PATH), run).expect("registered");
        assert!(ran.take().is_empty());
        has("/old/gf-agent-mcp");
        registry.register(Path::new(PATH), run).expect("registered");
        assert_eq!(ran.take(), [remove, add.as_str()]);
        assert_eq!(
            read()["permissions"]["allow"],
            json!(["Bash(ls)", CLAUDE_RULE])
        );
        registry.unregister(run).expect("unregistered");
        assert_eq!(ran.take(), [remove]);
        assert_eq!(read(), before);
    }

    #[test]
    fn a_missing_leave_shows_and_is_added_without_touching_the_server() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = of(&ANTIGRAVITY, dir.path());
        let settings = registry.files()[1].to_owned();
        std::fs::create_dir_all(settings.parent().expect("folder")).expect("folder");
        std::fs::write(&settings, "{ // mine\n}").expect("write");
        let register = || registry.register(Path::new(PATH), nothing_runs);
        assert!(register().is_err());
        let unallowed = ServerState::Unallowed(PATH.into());
        assert_eq!(registry.state().expect("state"), unallowed);
        assert!(unallowed.registered());

        std::fs::write(&settings, "{}").expect("write");
        // What the user set for the server stays.
        let entry = json!({"mcpServers": {"gf": {"command": PATH, "timeoutSeconds": 9}}});
        std::fs::write(&registry.file, entry.to_string()).expect("write");
        assert_eq!(registry.state().expect("state"), unallowed);
        register().expect("registered");
        let registered = ServerState::Registered(PATH.into());
        assert_eq!(registry.state().expect("state"), registered);
        let text = std::fs::read_to_string(&registry.file).expect("read");
        assert_eq!(text, entry.to_string());
        // A wider rule of the user's does as well.
        let wider = json!({"permissions": {"allow": ["mcp(*)"]}}).to_string();
        std::fs::write(&settings, &wider).expect("write");
        assert_eq!(registry.state().expect("state"), registered);
        register().expect("nothing to add");
        assert_eq!(std::fs::read_to_string(&settings).expect("read"), wider);
    }

    #[test]
    fn the_leave_for_the_users_own_server_stays() {
        let dir = tempfile::tempdir().expect("tempdir");
        for (provider, rule) in [(&CLAUDE, CLAUDE_RULE), (&ANTIGRAVITY, ANTIGRAVITY_RULE)] {
            let registry = of(provider, dir.path());
            let theirs = json!({"mcpServers": {"gf": {"command": "/mine"}}}).to_string();
            let allowed = json!({"permissions": {"allow": [rule]}}).to_string();
            for (file, text) in registry.files().into_iter().zip([&theirs, &allowed]) {
                std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
                std::fs::write(file, text).expect("write");
            }
            registry.unregister(nothing_runs).expect("nothing to do");
            for (file, text) in registry.files().into_iter().zip([&theirs, &allowed]) {
                assert_eq!(&std::fs::read_to_string(file).expect("read"), text);
            }
        }
    }

    #[test]
    fn it_goes_out_of_a_claude_that_fails_or_is_gone() {
        for (kind, stays) in [
            (io::ErrorKind::NotFound, false),
            (io::ErrorKind::Other, true),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let registry = of(&CLAUDE, dir.path());
            let servers = json!({"mcpServers": {"gf": {"command": PATH}, "x": {}}, "n": 1});
            std::fs::write(&registry.file, servers.to_string()).expect("write");
            registry
                .register(Path::new(PATH), nothing_runs)
                .expect("allowed");
            let done = registry.unregister(|_| Err(io::Error::from(kind)));
            assert_eq!(done.is_err(), stays, "{kind}");
            let read = |file: &Path| {
                parse_json(&std::fs::read_to_string(file).expect("read")).expect("JSON")
            };
            let left = read(&registry.file);
            assert_eq!(left["mcpServers"].get("gf").is_some(), stays, "{kind}");
            assert_eq!(
                (&left["mcpServers"]["x"], &left["n"]),
                (&json!({}), &json!(1))
            );
            let settings = read(registry.files()[1]).to_string();
            assert!(!settings.contains(CLAUDE_RULE), "{kind}: {settings}");
        }
    }

    #[test]
    fn a_failing_agent_program_allows_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = of(&CLAUDE, dir.path());
        let failed = registry.register(Path::new(PATH), |_| Err(invalid("no")));
        assert!(failed.is_err());
        assert!(!dir.path().join(".claude").exists());
    }

    #[test]
    fn the_users_own_server_of_that_name_stays() {
        let dir = tempfile::tempdir().expect("tempdir");
        let registry = of(&CODEX, dir.path());
        std::fs::create_dir(dir.path().join(".codex")).expect("folder");
        let theirs = "[mcp_servers.gf]\nurl = \"https://example.com\"\n";
        std::fs::write(&registry.file, theirs).expect("write");
        assert_eq!(registry.state().expect("state"), ServerState::Taken);
        assert!(registry.register(Path::new(PATH), nothing_runs).is_err());
        registry.unregister(nothing_runs).expect("nothing to do");
        let text = std::fs::read_to_string(&registry.file).expect("read");
        assert_eq!(text, theirs);
    }

    #[test]
    fn null_lists_of_servers_and_rules_are_filled() {
        let home = tempfile::tempdir().expect("home");
        let registry = of(&ANTIGRAVITY, home.path());
        let server = Path::new("/gf/bin/gf-agent-mcp");
        for file in registry.files() {
            std::fs::create_dir_all(file.parent().expect("dir")).expect("dir");
        }
        std::fs::write(&registry.file, r#"{"mcpServers": null}"#).expect("write");
        let allow = registry.files()[1].to_owned();
        std::fs::write(&allow, r#"{"permissions": {"allow": null}}"#).expect("write");
        registry.register(server, nothing_runs).expect("register");
        let state = registry.state().expect("state");
        assert!(matches!(state, ServerState::Registered(_)), "{state:?}");
    }
}

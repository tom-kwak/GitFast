//! External editors, as GitHub Desktop finds and starts them: a list of
//! known editors looked up where each system registers installed apps
//! (bundle identifiers on macOS, the uninstall entries of the Windows
//! registry), so the user picks one by name instead of typing a command.
//! A command line (`code -n`, `subl %TARGET_PATH%`) still works for
//! anything else.
//!
//! [`detect`] is blocking (it reads app folders or the registry): run it
//! off the UI thread.

use std::path::{Path, PathBuf};

/// Replaced by the folder or file to open in a custom command, as in
/// GitHub Desktop; without it the path goes last.
pub const TARGET_PATH: &str = "%TARGET_PATH%";

/// An editor gf knows how to find.
struct Known {
    /// Shown in menus ("open in Visual Studio Code") and saved in the
    /// settings.
    name: &'static str,
    /// macOS bundle identifiers, any version.
    mac: &'static [&'static str],
    /// How the Windows registry lists it; `None`: not on Windows.
    win: Option<Win>,
}

/// An uninstall entry of the Windows registry and where its program is.
struct Win {
    /// `DisplayName` starts with one of these.
    display: &'static [&'static str],
    /// `Publisher` is one of these.
    publishers: &'static [&'static str],
    /// The program, relative to `InstallLocation` (or, for `..`-led
    /// paths, to the folder of `UninstallString`); empty: `DisplayIcon`
    /// names it.
    exe: &'static [&'static str],
}

const JETBRAINS: &[&str] = &["JetBrains s.r.o."];
const MICROSOFT: &[&str] = &["Microsoft Corporation"];

/// Every editor gf looks for, most used first: with none chosen, the
/// first one found opens.
const KNOWN: &[Known] = &[
    Known {
        name: "Visual Studio Code",
        mac: &["com.microsoft.VSCode"],
        win: Some(Win {
            display: &["Microsoft Visual Studio Code"],
            publishers: MICROSOFT,
            exe: &["Code.exe"],
        }),
    },
    Known {
        name: "Cursor",
        mac: &["com.todesktop.230313mzl4w4u92"],
        win: Some(Win {
            display: &["Cursor"],
            publishers: &["Cursor AI, Inc.", "Anysphere"],
            exe: &[],
        }),
    },
    Known {
        name: "Zed",
        mac: &["dev.zed.Zed"],
        win: Some(Win {
            display: &["Zed"],
            publishers: &["Zed Industries"],
            exe: &[],
        }),
    },
    Known {
        name: "Windsurf",
        mac: &["com.exafunction.windsurf"],
        win: Some(Win {
            display: &["Windsurf"],
            publishers: &["Codeium"],
            exe: &[],
        }),
    },
    Known {
        name: "Visual Studio Code (Insiders)",
        mac: &["com.microsoft.VSCodeInsiders"],
        win: Some(Win {
            display: &["Microsoft Visual Studio Code Insiders"],
            publishers: MICROSOFT,
            exe: &["Code - Insiders.exe"],
        }),
    },
    Known {
        name: "VSCodium",
        mac: &["com.vscodium", "com.visualstudio.code.oss"],
        win: Some(Win {
            display: &["VSCodium"],
            publishers: &["VSCodium", "Microsoft Corporation"],
            exe: &["VSCodium.exe"],
        }),
    },
    Known {
        name: "IntelliJ IDEA",
        mac: &["com.jetbrains.intellij"],
        win: Some(Win {
            display: &["IntelliJ IDEA "],
            publishers: JETBRAINS,
            exe: &["bin/idea64.exe", "bin/idea.exe"],
        }),
    },
    Known {
        name: "IntelliJ IDEA Community Edition",
        mac: &["com.jetbrains.intellij.ce"],
        win: Some(Win {
            display: &["IntelliJ IDEA Community Edition "],
            publishers: JETBRAINS,
            exe: &["bin/idea64.exe", "bin/idea.exe"],
        }),
    },
    Known {
        name: "RustRover",
        mac: &["com.jetbrains.RustRover"],
        win: Some(Win {
            display: &["RustRover "],
            publishers: JETBRAINS,
            exe: &["bin/rustrover64.exe", "bin/rustrover.exe"],
        }),
    },
    Known {
        name: "WebStorm",
        mac: &["com.jetbrains.WebStorm"],
        win: Some(Win {
            display: &["WebStorm"],
            publishers: JETBRAINS,
            exe: &["bin/webstorm64.exe", "bin/webstorm.exe"],
        }),
    },
    Known {
        name: "PyCharm",
        mac: &["com.jetbrains.PyCharm"],
        win: Some(Win {
            display: &["PyCharm "],
            publishers: JETBRAINS,
            exe: &["bin/pycharm64.exe", "bin/pycharm.exe"],
        }),
    },
    Known {
        name: "PyCharm Community Edition",
        mac: &["com.jetbrains.pycharm.ce"],
        win: Some(Win {
            display: &["PyCharm Community Edition"],
            publishers: JETBRAINS,
            exe: &["bin/pycharm64.exe", "bin/pycharm.exe"],
        }),
    },
    Known {
        name: "GoLand",
        mac: &["com.jetbrains.goland"],
        win: Some(Win {
            display: &["GoLand "],
            publishers: JETBRAINS,
            exe: &["bin/goland64.exe", "bin/goland.exe"],
        }),
    },
    Known {
        name: "CLion",
        mac: &["com.jetbrains.CLion"],
        win: Some(Win {
            display: &["CLion "],
            publishers: JETBRAINS,
            exe: &["bin/clion64.exe", "bin/clion.exe"],
        }),
    },
    Known {
        name: "PhpStorm",
        mac: &["com.jetbrains.PhpStorm"],
        win: Some(Win {
            display: &["PhpStorm"],
            publishers: JETBRAINS,
            exe: &["bin/phpstorm64.exe", "bin/phpstorm.exe"],
        }),
    },
    Known {
        name: "RubyMine",
        mac: &["com.jetbrains.RubyMine"],
        win: Some(Win {
            display: &["RubyMine "],
            publishers: JETBRAINS,
            exe: &["bin/rubymine64.exe", "bin/rubymine.exe"],
        }),
    },
    Known {
        name: "Rider",
        mac: &["com.jetbrains.rider"],
        win: Some(Win {
            display: &["JetBrains Rider"],
            publishers: JETBRAINS,
            exe: &["bin/rider64.exe", "bin/rider.exe"],
        }),
    },
    Known {
        name: "DataSpell",
        mac: &["com.jetbrains.DataSpell"],
        win: Some(Win {
            display: &["DataSpell "],
            publishers: JETBRAINS,
            exe: &["bin/dataspell64.exe", "bin/dataspell.exe"],
        }),
    },
    Known {
        name: "Fleet",
        mac: &["Fleet.app"],
        win: Some(Win {
            display: &["Fleet "],
            publishers: JETBRAINS,
            exe: &[],
        }),
    },
    Known {
        name: "Android Studio",
        mac: &["com.google.android.studio"],
        win: Some(Win {
            display: &["Android Studio"],
            publishers: &["Google LLC"],
            exe: &["../bin/studio64.exe", "../bin/studio.exe"],
        }),
    },
    Known {
        name: "Xcode",
        mac: &["com.apple.dt.Xcode"],
        win: None,
    },
    Known {
        name: "Sublime Text",
        mac: &["com.sublimetext.4", "com.sublimetext.3"],
        win: Some(Win {
            display: &["Sublime Text"],
            publishers: &["Sublime HQ Pty Ltd"],
            exe: &["subl.exe"],
        }),
    },
    Known {
        name: "Nova",
        mac: &["com.panic.Nova"],
        win: None,
    },
    Known {
        name: "BBEdit",
        mac: &["com.barebones.bbedit"],
        win: None,
    },
    Known {
        name: "MacVim",
        mac: &["org.vim.MacVim"],
        win: None,
    },
    Known {
        name: "Emacs",
        mac: &["org.gnu.Emacs"],
        win: None,
    },
    Known {
        name: "Notepad++",
        mac: &[],
        win: Some(Win {
            display: &["Notepad++"],
            publishers: &["Notepad++ Team"],
            exe: &[],
        }),
    },
];

/// An editor found installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    /// The `.app` bundle on macOS, the program elsewhere.
    pub path: PathBuf,
}

/// What opening a path in the chosen editor runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Editor {
    /// One of the editors found installed.
    App(Found),
    /// A command line typed in the settings: program and arguments.
    Command(String),
}

impl Editor {
    /// What menus call it: "open in {label}".
    pub fn label(&self) -> String {
        match self {
            Self::App(found) => found.name.clone(),
            Self::Command(cmd) => cmd
                .split_whitespace()
                .next()
                .map(|program| {
                    Path::new(program)
                        .file_stem()
                        .map_or_else(|| program.to_owned(), |s| s.to_string_lossy().into())
                })
                .unwrap_or_default(),
        }
    }
}

/// The editor the setting `choice` means: an installed editor by name
/// (any case), a command line, or, when empty, the first editor found.
/// `path` puts the named editor elsewhere than where it was found, or
/// somewhere gf did not look. `None` only when nothing is chosen and
/// nothing was found.
pub fn resolve(choice: &str, found: &[Found], path: Option<&Path>) -> Option<Editor> {
    let choice = choice.trim();
    let moved = |f: Found| Found {
        path: path.map_or(f.path, Path::to_path_buf),
        name: f.name,
    };
    if choice.is_empty() {
        return found.first().cloned().map(moved).map(Editor::App);
    }
    if let Some(f) = found.iter().find(|f| f.name.eq_ignore_ascii_case(choice)) {
        return Some(Editor::App(moved(f.clone())));
    }
    // A known editor gf did not find, where the user says it is.
    if let (Some(known), Some(path)) = (known_name(choice), path) {
        return Some(Editor::App(Found {
            name: known.to_owned(),
            path: path.to_path_buf(),
        }));
    }
    Some(Editor::Command(choice.to_owned()))
}

/// The name gf lists `name` under, if it is an editor gf knows.
pub fn known_name(name: &str) -> Option<&'static str> {
    KNOWN
        .iter()
        .find(|k| k.name.eq_ignore_ascii_case(name.trim()))
        .map(|k| k.name)
}

/// What a path to `name` looks like here, for an empty field.
pub fn path_example(name: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("/Applications/{name}.app")
    } else if cfg!(windows) {
        format!(r"C:\Program Files\{name}\{name}.exe")
    } else {
        format!("/usr/bin/{}", name.to_lowercase().replace(' ', "-"))
    }
}

/// The editors installed here, in [`KNOWN`] order. Blocking.
pub fn detect() -> Vec<Found> {
    if cfg!(test) {
        return Vec::new();
    }
    detect_here()
}

/// Splits a command line into words; `"…"` and `'…'` keep spaces.
pub fn split_command(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for c in command.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                started = true;
            }
            (None, c) if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            (None, c) => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// The arguments of `words` (program first) for opening `target`: it
/// replaces [`TARGET_PATH`], or goes last when no argument holds it.
pub fn command_args(words: &[String], target: &Path) -> Vec<std::ffi::OsString> {
    let args = words.get(1..).unwrap_or_default();
    let target_text = target.to_string_lossy();
    let mut out: Vec<std::ffi::OsString> = args
        .iter()
        .map(|a| {
            if a == TARGET_PATH {
                target.as_os_str().to_owned()
            } else {
                a.replace(TARGET_PATH, &target_text).into()
            }
        })
        .collect();
    if !args.iter().any(|a| a.contains(TARGET_PATH)) {
        out.push(target.as_os_str().to_owned());
    }
    out
}

/// Opens `target` (a folder or a file) in `editor`. Does not wait for it.
pub fn open(editor: &Editor, target: &Path) -> std::io::Result<()> {
    std::fs::metadata(target)?;
    match editor {
        Editor::App(found) => {
            if !found.path.exists() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("{} is no longer at {}", found.name, found.path.display()),
                ));
            }
            super::spawn_detached(app_command(&found.path, target))
        }
        Editor::Command(command) => open_with_command(command, target),
    }
}

/// `open -a` starts the bundle as Finder would (one instance, focused).
#[cfg(target_os = "macos")]
fn app_command(app: &Path, target: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new("open");
    cmd.arg("-a").arg(app).arg(target);
    cmd
}

#[cfg(not(target_os = "macos"))]
fn app_command(app: &Path, target: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(app);
    cmd.arg(target);
    cmd
}

fn open_with_command(command: &str, target: &Path) -> std::io::Result<()> {
    let words = split_command(command);
    let Some(program) = words.first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "no editor command",
        ));
    };
    let args = command_args(&words, target);
    if cfg!(windows) {
        // Editor launchers are often `.cmd` scripts there, which only cmd
        // starts.
        let mut cmd = std::process::Command::new("cmd");
        cmd.arg("/C").arg(program).args(&args);
        gf_core::tool_path::hide_console(&mut cmd);
        return super::spawn_detached(cmd);
    }
    let mut cmd = std::process::Command::new(program);
    cmd.args(&args);
    match super::spawn_detached(cmd) {
        // Apps started from Finder often lack the editor's shell command:
        // ask macOS for an application of that name instead.
        Err(e) if cfg!(target_os = "macos") && e.kind() == std::io::ErrorKind::NotFound => {
            let mut open = std::process::Command::new("open");
            open.arg("-a").arg(program).arg(target);
            super::spawn_detached(open)
        }
        other => other,
    }
}

/// Folders apps are installed in, searched one level deep (and one more
/// for folders of apps, like JetBrains Toolbox's).
#[cfg(target_os = "macos")]
fn detect_here() -> Vec<Found> {
    let mut roots = vec![
        PathBuf::from("/Applications"),
        PathBuf::from("/Applications/Setapp"),
    ];
    if let Some(home) = super::home_dir() {
        roots.push(home.join("Applications"));
        roots.push(home.join("Applications/JetBrains Toolbox"));
    }
    let mut bundles: Vec<(String, PathBuf)> = Vec::new();
    for root in &roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "app") {
                if let Some(id) = bundle_id(&path) {
                    bundles.push((id, path));
                }
            } else if path.is_dir() {
                // `/Applications/Visual Studio Code/…app` and the like.
                for inner in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                    let inner = inner.path();
                    if inner.extension().is_some_and(|e| e == "app")
                        && let Some(id) = bundle_id(&inner)
                    {
                        bundles.push((id, inner));
                    }
                }
            }
        }
    }
    match_bundles(&bundles)
}

#[cfg(target_os = "macos")]
fn bundle_id(app: &Path) -> Option<String> {
    let info = plist::Value::from_file(app.join("Contents/Info.plist")).ok()?;
    info.as_dictionary()?
        .get("CFBundleIdentifier")?
        .as_string()
        .map(str::to_owned)
}

/// The known editors among `(bundle id, .app)` pairs, in [`KNOWN`] order,
/// each once. Fleet registers no stable id: its bundle name is matched.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn match_bundles(bundles: &[(String, PathBuf)]) -> Vec<Found> {
    KNOWN
        .iter()
        .filter_map(|known| {
            let path = known.mac.iter().find_map(|id| {
                bundles.iter().find_map(|(bundle, path)| {
                    let named = path.file_name().is_some_and(|n| n == *id);
                    (bundle == id || named).then(|| path.clone())
                })
            })?;
            Some(Found {
                name: known.name.to_owned(),
                path,
            })
        })
        .collect()
}

#[cfg(windows)]
fn detect_here() -> Vec<Found> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
    const WOW64: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    let mut entries = Vec::new();
    for (hive, key) in [
        (HKEY_CURRENT_USER, UNINSTALL),
        (HKEY_LOCAL_MACHINE, UNINSTALL),
        (HKEY_LOCAL_MACHINE, WOW64),
    ] {
        let Ok(parent) = RegKey::predef(hive).open_subkey(key) else {
            continue;
        };
        for name in parent.enum_keys().flatten() {
            let Ok(app) = parent.open_subkey(&name) else {
                continue;
            };
            let get = |v: &str| app.get_value::<String, _>(v).unwrap_or_default();
            entries.push(Entry {
                display: get("DisplayName"),
                publisher: get("Publisher"),
                install: get("InstallLocation"),
                uninstall: get("UninstallString"),
                icon: get("DisplayIcon"),
            });
        }
    }
    match_entries(&entries, |p| p.is_file())
}

#[cfg(not(any(target_os = "macos", windows)))]
fn detect_here() -> Vec<Found> {
    Vec::new()
}

/// An uninstall entry of the Windows registry.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Default)]
struct Entry {
    display: String,
    publisher: String,
    install: String,
    uninstall: String,
    icon: String,
}

/// The known editors among uninstall `entries` whose program `exists`,
/// in [`KNOWN`] order, each once.
#[cfg_attr(not(windows), allow(dead_code))]
fn match_entries(entries: &[Entry], exists: impl Fn(&Path) -> bool) -> Vec<Found> {
    KNOWN
        .iter()
        .filter_map(|known| {
            let win = known.win.as_ref()?;
            let path = entries
                .iter()
                .filter(|e| {
                    win.display.iter().any(|d| e.display.starts_with(d))
                        && win.publishers.contains(&e.publisher.as_str())
                })
                .flat_map(|e| program_candidates(win, e))
                .find(|p| exists(p))?;
            Some(Found {
                name: known.name.to_owned(),
                path,
            })
        })
        .collect()
}

/// Where an entry's program may be, best first.
#[cfg_attr(not(windows), allow(dead_code))]
fn program_candidates(win: &Win, entry: &Entry) -> Vec<PathBuf> {
    if win.exe.is_empty() {
        // `"C:\…\app.exe",0`: the icon is the program.
        let icon = entry.icon.split(',').next().unwrap_or_default();
        let icon = icon.replace('"', "");
        return (!icon.trim().is_empty())
            .then(|| PathBuf::from(icon.trim()))
            .into_iter()
            .collect();
    }
    // Split by hand: the registry's `\` is no separator outside Windows,
    // where the tests run too.
    let uninstaller_dir = || {
        let path = entry.uninstall.replace('"', "");
        let path = path.trim();
        path.rfind(['\\', '/']).map(|i| PathBuf::from(&path[..i]))
    };
    win.exe
        .iter()
        .filter_map(|rel| {
            let (base, rel) = match rel.strip_prefix("../") {
                Some(rest) => (uninstaller_dir()?, rest),
                None if entry.install.trim().is_empty() => return None,
                None => (PathBuf::from(entry.install.trim()), *rel),
            };
            Some(rel.split('/').fold(base, |p, part| p.join(part)))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str) -> Found {
        Found {
            name: name.into(),
            path: PathBuf::from(format!("/Applications/{name}.app")),
        }
    }

    /// What this machine has: `cargo test -p gf-app -- --ignored
    /// editors_installed_here --nocapture`.
    #[test]
    #[ignore = "reads this machine's apps"]
    fn editors_installed_here() {
        for found in detect_here() {
            println!("{:<32} {}", found.name, found.path.display());
        }
    }

    #[test]
    fn nothing_chosen_opens_the_first_editor_found() {
        let found = [found("Cursor"), found("Zed")];
        assert_eq!(
            resolve("", &found, None),
            Some(Editor::App(found[0].clone()))
        );
        assert_eq!(resolve("  ", &[], None), None);
    }

    #[test]
    fn a_choice_is_an_installed_editor_or_else_a_command() {
        let found = [found("Visual Studio Code"), found("Zed")];
        assert_eq!(
            resolve("zed", &found, None),
            Some(Editor::App(found[1].clone()))
        );
        assert_eq!(
            resolve("code -n", &found, None),
            Some(Editor::Command("code -n".into()))
        );
        // A known editor that is not installed stays a name: opening it
        // fails with a message instead of opening something else.
        assert_eq!(
            resolve("Nova", &found, None),
            Some(Editor::Command("Nova".into()))
        );
        assert_eq!(known_name("nova"), Some("Nova"));
        assert_eq!(known_name("code -n"), None);
    }

    #[test]
    fn a_path_moves_the_chosen_editor_or_names_one_not_found() {
        let found = [found("Visual Studio Code")];
        let elsewhere = Path::new("/Volumes/Tools/Visual Studio Code.app");
        assert_eq!(
            resolve("visual studio code", &found, Some(elsewhere)),
            Some(Editor::App(Found {
                name: "Visual Studio Code".into(),
                path: elsewhere.into(),
            }))
        );
        let nova = Path::new("/Users/me/Apps/Nova.app");
        assert_eq!(
            resolve("nova", &found, Some(nova)),
            Some(Editor::App(Found {
                name: "Nova".into(),
                path: nova.into(),
            }))
        );
        // A command keeps its own program.
        assert_eq!(
            resolve("code -n", &found, Some(nova)),
            Some(Editor::Command("code -n".into()))
        );
    }

    #[test]
    fn labels_name_the_editor_or_the_program() {
        assert_eq!(Editor::App(found("Zed")).label(), "Zed");
        assert_eq!(Editor::Command("code -n".into()).label(), "code");
        assert_eq!(
            Editor::Command("/usr/local/bin/subl %TARGET_PATH%".into()).label(),
            "subl"
        );
    }

    #[test]
    fn commands_keep_quoted_words_and_put_the_target_in_place() {
        let words = split_command(r#""/Apps/My Editor/bin/ed" --wait '%TARGET_PATH%' -x"#);
        assert_eq!(
            words,
            ["/Apps/My Editor/bin/ed", "--wait", "%TARGET_PATH%", "-x"]
        );
        let target = Path::new("/repo dir");
        assert_eq!(command_args(&words, target), ["--wait", "/repo dir", "-x"]);
        assert_eq!(
            command_args(&split_command("ed --goto=%TARGET_PATH%:1"), target),
            ["--goto=/repo dir:1"]
        );
        assert_eq!(
            command_args(&split_command("code -n"), target),
            ["-n", "/repo dir"]
        );
        assert_eq!(split_command("ed ''"), ["ed", ""]);
        assert!(split_command("   ").is_empty());
    }

    #[test]
    fn mac_bundles_match_by_identifier_in_list_order() {
        let bundles = vec![
            (
                "dev.zed.Zed".to_owned(),
                PathBuf::from("/Applications/Zed.app"),
            ),
            (
                "com.example.other".to_owned(),
                PathBuf::from("/Applications/Other.app"),
            ),
            (
                "com.microsoft.VSCode".to_owned(),
                PathBuf::from("/Applications/Visual Studio Code.app"),
            ),
            (
                "x".to_owned(),
                PathBuf::from("/Users/me/Applications/Fleet.app"),
            ),
        ];
        let names: Vec<_> = match_bundles(&bundles)
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert_eq!(names, ["Visual Studio Code", "Zed", "Fleet"]);
    }

    #[test]
    fn windows_entries_match_by_name_and_publisher() {
        let entries = [
            Entry {
                display: "Microsoft Visual Studio Code (User)".into(),
                publisher: "Microsoft Corporation".into(),
                install: r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\".into(),
                ..Entry::default()
            },
            Entry {
                display: "Cursor (User)".into(),
                publisher: "Anysphere".into(),
                icon: r#""C:\Users\me\AppData\Local\Programs\cursor\Cursor.exe",0"#.into(),
                ..Entry::default()
            },
            Entry {
                display: "Zed".into(),
                publisher: "Someone else".into(),
                icon: r"C:\zed.exe".into(),
                ..Entry::default()
            },
            Entry {
                display: "Android Studio".into(),
                publisher: "Google LLC".into(),
                uninstall: r#""C:\Program Files\Android\Android Studio\uninstall.exe""#.into(),
                ..Entry::default()
            },
        ];
        let found = match_entries(&entries, |p| !p.to_string_lossy().ends_with("studio64.exe"));
        let names: Vec<_> = found.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["Visual Studio Code", "Cursor", "Android Studio"]);
        assert!(found[0].path.ends_with("Code.exe"));
        assert_eq!(
            found[1].path,
            PathBuf::from(r"C:\Users\me\AppData\Local\Programs\cursor\Cursor.exe")
        );
        assert!(found[2].path.to_string_lossy().ends_with("studio.exe"));
    }
}

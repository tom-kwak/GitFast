//! Everything that differs between operating systems, in one place.
//!
//! Features call these functions instead of writing `cfg!(target_os = …)`
//! themselves, so supporting a platform means reading this folder only.
//! macOS behaviour is the reference: on macOS every function here returns
//! what gf did before platform support existed.
//!
//! - [`keys`]: shortcut labels (`⌘⇧K` on macOS, `Ctrl+Shift+K` elsewhere)
//! - [`menu`]: the app's menus in the system's menu bar, where there is one
//! - [`home_dir`], [`is_path_sep`]: user paths
//! - [`FILE_MANAGER`], [`reveal`]: showing a file in the file manager
//! - [`looks_like_path`]: typed text that names a folder (`C:\x` on Windows)
//! - [`mono_font`], [`window_settings`]: the font, the main window (icon)
//! - [`open_url`], [`GIT_DOWNLOAD_URL`]: the browser, where to get git
//! - [`editors`]: finding installed editors and opening folders and files in them
//! - [`notify`]: banners in the system's notification center
//! - [`quit`]: the system's own ways to quit (macOS menu, Dock, logout)
//! - [`terminal_shell`], [`terminal_locale`], [`terminal_images`]: the shell in the terminal
//!   panel, its locale and whether it shows images
//! - [`update`]: installing a downloaded release over the running gf, and restarting

pub mod editors;
pub mod keys;
pub mod menu;
pub mod notify;
pub mod quit;
pub mod run_loop;
pub mod shell;
pub mod shell_integration;
pub mod update;

use std::path::{Path, PathBuf};

/// The file manager's name, for menu items ("reveal in Finder").
pub const FILE_MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "File Explorer"
} else {
    "file manager"
};

/// The menu bar's item that shows the repository's folder there.
pub const REVEAL_FOLDER: &str = if cfg!(target_os = "macos") {
    "reveal in Finder"
} else if cfg!(windows) {
    "reveal in File Explorer"
} else {
    "reveal in file manager"
};

/// The user's home folder: `HOME`, or `USERPROFILE` on Windows (which
/// usually has no `HOME`).
pub fn home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty());
    #[cfg(windows)]
    let home = home.or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()));
    home.map(PathBuf::from)
}

/// The fixed-width font gf draws everything in.
///
/// `Font::MONOSPACE` is the system's monospace family: Menlo on macOS, but
/// Courier New on Windows (thin and hard to read). Windows gets Cascadia
/// Mono (Windows 11, Windows Terminal), else Consolas (every Windows).
///
/// macOS names Menlo: asked for the family, a line with Japanese or Chinese
/// letters is laid out infinitely wide.
pub fn mono_font() -> iced::Font {
    #[cfg(target_os = "macos")]
    {
        iced::Font::with_name("Menlo")
    }
    #[cfg(windows)]
    {
        static FONT: std::sync::OnceLock<iced::Font> = std::sync::OnceLock::new();
        *FONT.get_or_init(|| {
            let fonts = std::env::var_os("WINDIR")
                .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
                .join("Fonts");
            let user_fonts = std::env::var_os("LOCALAPPDATA")
                .map(|d| PathBuf::from(d).join(r"Microsoft\Windows\Fonts"));
            let has_cascadia = std::iter::once(fonts)
                .chain(user_fonts)
                .any(|dir| dir.join("CascadiaMono.ttf").exists());
            iced::Font::with_name(if has_cascadia {
                "Cascadia Mono"
            } else {
                "Consolas"
            })
        })
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    iced::Font::MONOSPACE
}

pub const INITIAL_WINDOW_HEIGHT: f32 = 820.0;
pub const INITIAL_WINDOW_WIDTH: f32 = 1280.0;

/// The main window: size, position, and on Windows/Linux the window and
/// taskbar icon (macOS takes it from the .app bundle).
pub fn window_settings() -> iced::window::Settings {
    let icon = if cfg!(target_os = "macos") {
        None
    } else {
        iced::window::icon::from_rgba(
            include_bytes!("../../assets/gf-icon-64.rgba").to_vec(),
            64,
            64,
        )
        .ok()
    };
    iced::window::Settings {
        size: iced::Size::new(INITIAL_WINDOW_WIDTH, INITIAL_WINDOW_HEIGHT),
        position: iced::window::Position::Centered,
        icon,
        // The app closes it itself, after asking (see `App::request_quit`).
        exit_on_close_request: false,
        ..iced::window::Settings::default()
    }
}

/// Whether `c` separates folders in a path the user typed. Windows takes
/// both `\` and `/`.
pub fn is_path_sep(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

/// `path` with symlinks resolved, in the form git and the tabs use: on
/// Windows without the `\\?\` prefix `std::fs::canonicalize` adds (which
/// would never equal `C:\x`). Blocking: call it off the UI thread.
pub fn canonicalize(path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).ok()?;
    Some(gf_core::tool_path::without_verbatim(real))
}

/// Whether typed text is a path rather than a name to search for:
/// `/x`, `~`, and on Windows also `C:\x`, `C:/x` and `\\server\share`.
pub fn looks_like_path(query: &str) -> bool {
    if query.starts_with('/') || query.starts_with('~') {
        return true;
    }
    if !cfg!(windows) {
        return false;
    }
    let mut chars = query.chars();
    query.starts_with('\\')
        || matches!(
            (chars.next(), chars.next(), chars.next()),
            (Some(d), Some(':'), None | Some('\\' | '/')) if d.is_ascii_alphabetic()
        )
}

/// Whether the system mounts disks as the folders in `dir`: one missing
/// there may only be unmounted. Windows gives each disk a root of its own.
pub fn holds_mounts(dir: &Path) -> bool {
    if cfg!(target_os = "macos") {
        dir == Path::new("/Volumes")
    } else if cfg!(windows) {
        false
    } else {
        // `/media/<disk>`, or `/media/<user>/<disk>`.
        let media = ["/media", "/run/media"].map(Path::new);
        dir == Path::new("/mnt")
            || media.contains(&dir)
            || dir.parent().is_some_and(|above| media.contains(&above))
    }
}

/// Where to get git for this platform.
pub const GIT_DOWNLOAD_URL: &str = if cfg!(windows) {
    "https://git-scm.com/download/win"
} else if cfg!(target_os = "macos") {
    "https://git-scm.com/download/mac"
} else {
    "https://git-scm.com/download/linux"
};

/// A typical full path of git here, shown where one is asked for.
pub const GIT_PATH_EXAMPLE: &str = if cfg!(windows) {
    r"C:\Program Files\Git\cmd\git.exe"
} else if cfg!(target_os = "macos") {
    "/opt/homebrew/bin/git"
} else {
    "/usr/bin/git"
};

/// Opens a URL with its default system handler without waiting for it.
pub fn open_url(url: &str) -> std::io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    let mut cmd = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        // `explorer <url>` hands it to the registered handler without a console.
        std::process::Command::new("explorer")
    } else {
        std::process::Command::new("xdg-open")
    };
    let mut child = cmd.arg(url).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// The credential helper to offer when git has none, so logins are
/// kept: (`credential.helper` value, what the user knows it as). Linux
/// has no helper every system ships.
pub const CREDENTIAL_HELPER: Option<(&str, &str)> = if cfg!(target_os = "macos") {
    Some(("osxkeychain", "macOS Keychain"))
} else if cfg!(windows) {
    Some(("manager", "Git Credential Manager"))
} else {
    None
};

/// Starts `cmd` without waiting, reaping it in the background.
fn spawn_detached(mut cmd: std::process::Command) -> std::io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    cmd.env("PATH", gf_core::tool_path::tool_path())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Shows `path` selected in the file manager. Does not wait for it.
pub fn reveal(path: &Path) -> std::io::Result<()> {
    // Historical paths may have been removed from the working tree.
    std::fs::symlink_metadata(path)?;
    if cfg!(test) {
        return Ok(());
    }
    let mut child = reveal_command(path).spawn()?;
    // Reaped in the background so it never lingers as a zombie. Explorer
    // exits with 1 even when it worked, so the exit code is not checked.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(target_os = "macos")]
fn reveal_command(path: &Path) -> std::process::Command {
    let mut c = std::process::Command::new("open");
    c.arg("-R").arg(path);
    c
}

#[cfg(windows)]
fn reveal_command(path: &Path) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let mut c = std::process::Command::new("explorer");
    c.raw_arg(explorer_select_arg(path));
    c
}

/// `/select,"C:\a b\x,y.txt"`. Explorer splits its own arguments at commas
/// and does not undo the quoting Rust would add around the whole argument,
/// so the path is quoted by hand (a Windows path cannot contain `"`).
/// Explorer only understands `\`, and paths from git use `/`.
#[cfg(any(windows, test))]
fn explorer_select_arg(path: &Path) -> std::ffi::OsString {
    let native: PathBuf = path.components().collect();
    let mut arg = std::ffi::OsString::from("/select,\"");
    arg.push(native.as_os_str());
    arg.push("\"");
    arg
}

#[cfg(not(any(target_os = "macos", windows)))]
fn reveal_command(path: &Path) -> std::process::Command {
    let mut c = std::process::Command::new("xdg-open");
    c.arg(path.parent().unwrap_or(path));
    c
}

/// Interactive shell for a terminal opened from the desktop app.
/// The terminal shell's program name, as the terminal list shows it
/// (`zsh`, `powershell`).
pub fn shell_name() -> String {
    let shell = terminal_shell();
    let name = Path::new(&shell)
        .file_stem()
        .map_or_else(|| shell.clone(), |n| n.to_string_lossy().into_owned());
    if name.is_empty() {
        "shell".to_owned()
    } else {
        name
    }
}

/// A locale to give the shell when gf's own environment has none.
///
/// An app started from the Dock or Finder gets no `LANG`, and a shell
/// without one reads each byte of UTF-8 as its own character: Korean
/// typed or printed in it comes out as escaped bytes. Terminal.app and
/// iTerm2 set a UTF-8 locale for the same reason. A locale the user set
/// is kept. Windows shells do not use these variables.
pub fn terminal_locale() -> Option<(&'static str, &'static str)> {
    if cfg!(windows) {
        return None;
    }
    let var = |name| std::env::var(name).ok();
    missing_locale(var("LC_ALL"), var("LC_CTYPE"), var("LANG"))
}

/// Tells Claude Code that the shell shows images. It draws thumbnails only
/// in terminals it knows by name, and gf is not one of them
/// (docs/FEATURES.md, the built-in terminal). Not on Windows, whose console
/// host stands between the program and gf: whether it lets images through is
/// not known, and Claude Code would leave holes instead of its text.
pub fn terminal_images() -> Option<(&'static str, &'static str)> {
    (!cfg!(windows)).then_some(("CLAUDE_CODE_FORCE_TERMINAL_IMAGES", "1"))
}

fn missing_locale(
    lc_all: Option<String>,
    lc_ctype: Option<String>,
    lang: Option<String>,
) -> Option<(&'static str, &'static str)> {
    let set = [lc_all, lc_ctype, lang]
        .into_iter()
        .flatten()
        .any(|v| !v.is_empty());
    (!set).then_some(("LANG", "en_US.UTF-8"))
}

/// The folder for gf's agent socket (`gf_agent::transport::endpoint`):
/// private to the user. macOS gives each user their own temporary folder;
/// Linux has the session's runtime folder, else a folder in gf's data (never
/// the shared `/tmp`). Windows pipes ignore it.
pub fn agent_socket_dir(data_dir: &std::path::Path) -> std::path::PathBuf {
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|d| !d.is_empty())
            .map_or_else(|| data_dir.join("run"), std::path::PathBuf::from)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = data_dir;
        std::env::temp_dir()
    }
}

/// `path` as an agent's hook command can name it bare. Agents run hooks
/// through sh, cmd or PowerShell, and no quoting suits all three:
/// PowerShell does not run a quoted path. So on Windows a path with spaces
/// (a user folder like `C:\Users\Jane Doe`) is given by its 8.3 short
/// name, when the volume keeps them. Otherwise `path` itself, which
/// `gf_agent::install` quotes. Blocking: it may run `cmd`.
pub fn hook_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if path.to_string_lossy().contains(char::is_whitespace)
            && let Some(short) = short_path(path)
        {
            return short;
        }
    }
    path.to_owned()
}

/// The 8.3 name of an existing `path`, from `cmd`'s `%~s` (gf forbids the
/// unsafe code a direct `GetShortPathNameW` call needs). Used only when it
/// names the same file and has no spaces; `None` otherwise.
#[cfg(windows)]
fn short_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::process::CommandExt;
    let text = path.to_str()?;
    // `%` and `"` would be read by cmd itself (`"` cannot be in a Windows
    // path anyway).
    if text.contains(['%', '"']) {
        return None;
    }
    let mut cmd = std::process::Command::new("cmd");
    cmd.raw_arg(format!(r#"/d /c for %I in ("{text}") do @echo %~sI"#));
    gf_core::tool_path::hide_console(&mut cmd);
    let output = cmd.output().ok()?;
    if !output.status.success() {
        return None;
    }
    // cmd prints in the console's code page; a short name that came out
    // wrong fails the checks below.
    let short = PathBuf::from(String::from_utf8(output.stdout).ok()?.trim());
    let same = |a: &Path, b: &Path| {
        std::fs::canonicalize(a).ok().is_some_and(|a| {
            std::fs::canonicalize(b).ok().is_some_and(|b| {
                a.to_string_lossy()
                    .eq_ignore_ascii_case(&b.to_string_lossy())
            })
        })
    };
    (!short.as_os_str().is_empty()
        && !short.to_string_lossy().contains(char::is_whitespace)
        && same(&short, path))
    .then_some(short)
}

pub fn terminal_shell() -> String {
    #[cfg(windows)]
    {
        "powershell.exe".into()
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disks_are_mounted_in_the_systems_own_folders() {
        let holds = |dir: &str| holds_mounts(Path::new(dir));
        let linux = !cfg!(any(target_os = "macos", windows));
        assert_eq!(holds("/Volumes"), cfg!(target_os = "macos"));
        assert_eq!(holds("/mnt"), linux);
        assert_eq!(holds("/media/me"), linux);
        // A folder on a mounted disk, and one on the system's.
        assert!(!holds("/Volumes/disk"));
        assert!(!holds("/media/me/disk"));
        assert!(!holds("/home/me/work"));
    }

    #[test]
    fn a_hook_path_without_spaces_is_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("gf-agent-hook");
        std::fs::write(&file, b"").expect("file");
        assert_eq!(hook_path(&file), file);
    }

    /// Elsewhere the path is kept as it is: gf_agent quotes it for sh.
    #[cfg(not(windows))]
    #[test]
    fn a_hook_path_with_spaces_is_kept_off_windows() {
        let file = Path::new("/home/Jane Doe/gf-agent-hook");
        assert_eq!(hook_path(file), file);
    }

    /// The 8.3 name when the volume keeps them, else the path as it is.
    #[cfg(windows)]
    #[test]
    fn a_hook_path_with_spaces_is_one_every_shell_runs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join("Jane Doe (x)");
        std::fs::create_dir(&folder).expect("folder");
        let file = folder.join("gf-agent-hook.exe");
        std::fs::write(&file, b"").expect("file");
        let got = hook_path(&file);
        if got != file {
            assert!(!got.to_string_lossy().contains(' '), "{}", got.display());
            assert_eq!(
                std::fs::canonicalize(&got).expect("short"),
                std::fs::canonicalize(&file).expect("long")
            );
        }
    }

    #[test]
    fn shell_gets_a_utf8_locale_only_when_none_is_set() {
        let s = |v: &str| Some(v.to_owned());
        assert_eq!(
            missing_locale(None, None, None),
            Some(("LANG", "en_US.UTF-8"))
        );
        assert_eq!(
            missing_locale(None, None, s("")),
            Some(("LANG", "en_US.UTF-8"))
        );
        assert_eq!(missing_locale(None, None, s("ko_KR.UTF-8")), None);
        assert_eq!(missing_locale(None, s("UTF-8"), None), None);
        assert_eq!(
            missing_locale(s("C"), None, None),
            None,
            "the user's choice"
        );
    }

    #[test]
    fn path_separators() {
        assert!(is_path_sep('/'));
        assert_eq!(is_path_sep('\\'), cfg!(windows));
        assert!(!is_path_sep('a'));
    }

    #[test]
    fn paths_are_told_from_names() {
        assert!(looks_like_path("/Users"));
        assert!(looks_like_path("~/work"));
        assert!(!looks_like_path("gf"));
        assert!(!looks_like_path("a:b"));
        assert_eq!(looks_like_path(r"C:\src"), cfg!(windows));
        assert_eq!(looks_like_path("c:/src"), cfg!(windows));
        assert_eq!(looks_like_path("D:"), cfg!(windows));
        assert_eq!(looks_like_path(r"\\server\share"), cfg!(windows));
    }

    #[test]
    fn explorer_gets_the_path_quoted_after_select() {
        let arg = explorer_select_arg(Path::new("C:/작업 폴더/a,b.txt"));
        if cfg!(windows) {
            assert_eq!(arg, r#"/select,"C:\작업 폴더\a,b.txt""#);
        } else {
            assert_eq!(arg, r#"/select,"C:/작업 폴더/a,b.txt""#);
        }
    }

    #[test]
    fn file_manager_name() {
        #[cfg(target_os = "macos")]
        assert_eq!(FILE_MANAGER, "Finder");
        #[cfg(windows)]
        assert_eq!(FILE_MANAGER, "File Explorer");
    }
}

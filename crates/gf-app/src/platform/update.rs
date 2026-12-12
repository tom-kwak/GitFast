//! Putting a downloaded release in place of the running gf, and starting
//! the new one once this one has quit.
//!
//! - macOS: gf runs from `gf.app`. The release's `.dmg` is mounted, its
//!   `gf.app` copied beside the running one, and the two swapped by
//!   renaming. The running process keeps its files open and goes on until
//!   it quits.
//! - Windows: gf runs from a folder holding `gf.exe` and the `VERSION`
//!   file the release's `.zip` carries. The zip is unpacked into that
//!   folder's `.gf-update-<pid>`. Each file in use is renamed to `<name>.old`
//!   (Windows allows renaming a running program, not replacing it) and
//!   the new one moved into its place. The `.old` files it made are
//!   listed in `.gf-old-files` and go at the next start ([`clean_up`]).
//! - A copy not installed from a release (`cargo run`, Linux) has no
//!   [`Target`]: the app offers the release page instead.
//!
//! [`gf_update`] downloads the package and checks it. This module only
//! installs it.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What a release replaces: the copy of gf that is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The release file to download (`gf-macos-arm64.dmg`).
    pub asset: &'static str,
    /// What is replaced: the `.app` bundle on macOS, the folder holding
    /// `gf.exe` on Windows.
    pub place: PathBuf,
}

/// The copy of gf that is running, when it was installed from a release.
pub fn target() -> Option<Target> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(target_os = "macos") {
        let asset = if cfg!(target_arch = "aarch64") {
            "gf-macos-arm64.dmg"
        } else {
            "gf-macos-x86_64.dmg"
        };
        bundle_of(&exe).map(|place| Target { asset, place })
    } else if cfg!(windows) {
        packaged_folder(&exe).map(|place| Target {
            asset: "gf-windows-x64.zip",
            place,
        })
    } else {
        None
    }
}

/// `…/gf.app` for `…/gf.app/Contents/MacOS/gf`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let bundle = exe.parent()?.parent()?.parent()?;
    let is_app = bundle.extension().is_some_and(|e| e == "app")
        && exe.parent()?.file_name()? == "MacOS"
        && exe.parent()?.parent()?.file_name()? == "Contents";
    is_app.then(|| bundle.to_path_buf())
}

/// The folder of `gf.exe` when it holds the `VERSION` file every release
/// zip has (a build under `target/` does not).
#[cfg_attr(not(windows), allow(dead_code))]
fn packaged_folder(exe: &Path) -> Option<PathBuf> {
    let folder = exe.parent()?;
    folder
        .join("VERSION")
        .is_file()
        .then(|| folder.to_path_buf())
}

/// What starts the installed gf again: the bundle, or `gf.exe`.
pub fn launcher(target: &Target) -> PathBuf {
    if cfg!(windows) {
        target.place.join("gf.exe")
    } else {
        target.place.clone()
    }
}

/// Installs the checked `package` over `target`. Blocking: run it off the
/// UI thread. `work` is an empty folder it may use (the mount point).
pub fn install(package: &Path, target: &Target, work: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        install_dmg(package, &target.place, work)
    } else if cfg!(windows) {
        install_zip(package, &target.place)
    } else {
        Err(io::Error::other("gf cannot update itself on this system"))
    }
}

/// Mounts the `.dmg`, copies its `gf.app` beside `bundle`, and swaps them.
fn install_dmg(dmg: &Path, bundle: &Path, work: &Path) -> io::Result<()> {
    let parent = bundle
        .parent()
        .ok_or_else(|| io::Error::other("gf.app is in no folder"))?;
    let mount = work.join("mount");
    std::fs::create_dir_all(&mount)?;
    run(Command::new("/usr/bin/hdiutil")
        .args(["attach", "-quiet", "-nobrowse", "-readonly", "-noautoopen"])
        .arg("-mountpoint")
        .arg(&mount)
        .arg(dmg))?;
    let staged = parent.join(own(STAGED_APP));
    let copied = (|| {
        let app = mount.join("gf.app");
        if !app.is_dir() {
            return Err(io::Error::other("the download holds no gf.app"));
        }
        remove_if_there(&staged)?;
        run(Command::new("/usr/bin/ditto").arg(&app).arg(&staged))
    })();
    if run(Command::new("/usr/bin/hdiutil")
        .args(["detach", "-quiet"])
        .arg(&mount))
    .is_err()
    {
        let _ = run(Command::new("/usr/bin/hdiutil")
            .args(["detach", "-quiet", "-force"])
            .arg(&mount));
    }
    if let Err(e) = copied {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(e);
    }
    // Downloaded by gf, not a browser, so not quarantined; cleared anyway
    // so the unnotarized build always opens.
    let _ = run(Command::new("/usr/bin/xattr")
        .args(["-dr", "com.apple.quarantine"])
        .arg(&staged));
    swap_in(&staged, bundle, &parent.join(own(OLD_APP)))
}

/// The new `gf.app` while it is copied, beside the running one.
const STAGED_APP: &str = ".gf-update-{pid}.app";
/// The running `gf.app` once replaced, until it is deleted.
const OLD_APP: &str = ".gf-old-{pid}.app";
/// Where the zip is unpacked, inside the install folder (renames stay on
/// one volume).
const STAGED_FOLDER: &str = ".gf-update-{pid}";
/// What the names above start with, for [`clean_up`].
const LEFTOVER_PREFIXES: [&str; 2] = [".gf-update-", ".gf-old-"];
/// A leftover younger than this may belong to another gf installing now.
const LEFTOVER_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// `name` for this process: another gf updating at the same time uses
/// other folders.
fn own(name: &str) -> String {
    name.replace("{pid}", &std::process::id().to_string())
}

/// Puts the folder `new` where `current` is, by renaming `current` to
/// `old` first; puts `current` back if that fails. `old` is then deleted
/// (left for [`clean_up`] if it cannot be).
fn swap_in(new: &Path, current: &Path, old: &Path) -> io::Result<()> {
    remove_if_there(old)?;
    std::fs::rename(current, old)?;
    if let Err(e) = std::fs::rename(new, current) {
        let _ = std::fs::rename(old, current);
        return Err(e);
    }
    let _ = std::fs::remove_dir_all(old);
    Ok(())
}

/// Unpacks the zip into the folder's `.gf-update` and moves its files in.
fn install_zip(zip: &Path, folder: &Path) -> io::Result<()> {
    let stage = folder.join(own(STAGED_FOLDER));
    remove_if_there(&stage)?;
    std::fs::create_dir_all(&stage)?;
    // Windows 10 1803 and later ship bsdtar, which reads zip files.
    let tar = std::env::var_os("SystemRoot")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join(r"System32\tar.exe");
    let mut unpack = Command::new(tar);
    unpack.arg("-xf").arg(zip).arg("-C").arg(&stage);
    gf_core::tool_path::hide_console(&mut unpack);
    let result = run(&mut unpack).and_then(|()| replace_files(&stage, folder));
    let _ = std::fs::remove_dir_all(&stage);
    result
}

/// Moves every file in `stage` into `folder`. A file there already is
/// renamed to `<name>.old` first, which works even while it runs, and
/// that name is written down in [`OLD_FILES`] for [`clean_up`]. On a
/// failure the files already replaced are put back.
fn replace_files(stage: &Path, folder: &Path) -> io::Result<()> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(stage)?
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect();
    if !files
        .iter()
        .any(|f| f.file_name().is_some_and(|n| n == "VERSION"))
    {
        return Err(io::Error::other("the download is not a gf release"));
    }
    files.sort();
    // (the file replaced, where it went), to put back on failure.
    let mut moved: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let result = (|| {
        for new in &files {
            let Some(name) = new.file_name() else {
                continue;
            };
            let dest = folder.join(name);
            let old = if dest.exists() {
                let old = free_old_name(&dest);
                std::fs::rename(&dest, &old)?;
                Some(old)
            } else {
                None
            };
            moved.push((dest.clone(), old));
            std::fs::rename(new, &dest)?;
        }
        Ok(())
    })();
    if result.is_ok() {
        let olds: Vec<PathBuf> = moved.iter().filter_map(|(_, old)| old.clone()).collect();
        note_old_files(folder, &olds);
    }
    if result.is_err() {
        for (dest, old) in moved.into_iter().rev() {
            match old {
                Some(old) => {
                    let _ = std::fs::remove_file(&dest);
                    let _ = std::fs::rename(&old, &dest);
                }
                None => {
                    let _ = std::fs::remove_file(&dest);
                }
            }
        }
    }
    result
}

/// `gf.exe.old`, or `gf.exe.1.old` … when that name is taken (an earlier
/// one still in use, or a file that is not gf's).
fn free_old_name(file: &Path) -> PathBuf {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let mut n = 0;
    loop {
        let candidate = if n == 0 {
            file.with_file_name(format!("{name}.old"))
        } else {
            file.with_file_name(format!("{name}.{n}.old"))
        };
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

/// The list of `.old` files an update made, in the install folder (one
/// name per line). Only these are deleted: the folder may hold the
/// user's own files.
const OLD_FILES: &str = ".gf-old-files";

/// Adds `olds` to [`OLD_FILES`].
fn note_old_files(folder: &Path, olds: &[PathBuf]) {
    if olds.is_empty() {
        return;
    }
    let ledger = folder.join(OLD_FILES);
    let mut names = std::fs::read_to_string(&ledger).unwrap_or_default();
    for old in olds {
        if let Some(name) = old.file_name() {
            names.push_str(&name.to_string_lossy());
            names.push('\n');
        }
    }
    let _ = std::fs::write(&ledger, names);
}

/// Deletes what an earlier update left beside the running copy: the
/// replaced files on Windows, a half-copied or replaced `gf.app` on
/// macOS. Blocking, quiet about failures.
pub fn clean_up() {
    let Some(target) = target() else {
        return;
    };
    if cfg!(windows) {
        clean_leftovers(&target.place, LEFTOVER_AGE);
        clean_old_files(&target.place);
    } else if let Some(parent) = target.place.parent() {
        clean_leftovers(parent, LEFTOVER_AGE);
    }
}

/// Deletes the staging folders in `dir` that were last changed more than
/// `age` ago: younger ones may be another gf's install in progress.
fn clean_leftovers(dir: &Path, age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !LEFTOVER_PREFIXES.iter().any(|p| name.starts_with(p)) || name == OLD_FILES {
            continue;
        }
        let old_enough = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|elapsed| elapsed >= age);
        if old_enough {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Deletes the files [`OLD_FILES`] lists; those still in use stay listed.
fn clean_old_files(folder: &Path) {
    let ledger = folder.join(OLD_FILES);
    let Ok(names) = std::fs::read_to_string(&ledger) else {
        return;
    };
    let kept: String = names
        .lines()
        .map(str::trim)
        // A bare name in this folder, never a path elsewhere.
        .filter(|name| !name.is_empty() && Path::new(name).file_name() == Some(name.as_ref()))
        .filter(|name| {
            let path = folder.join(name);
            path.exists() && std::fs::remove_file(&path).is_err()
        })
        .map(|name| format!("{name}\n"))
        .collect();
    if kept.is_empty() {
        let _ = std::fs::remove_file(&ledger);
    } else {
        let _ = std::fs::write(&ledger, kept);
    }
}

/// Starts the installed gf once this process (`pid`) has exited. Called
/// just before gf quits; does nothing in tests.
pub fn relaunch(target: &Target, pid: u32) -> io::Result<()> {
    let launcher = launcher(target);
    let cmd = if cfg!(windows) {
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden"])
            .arg("-Command")
            .arg(format!(
                "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; Start-Process -FilePath {}",
                powershell_quote(&launcher)
            ));
        gf_core::tool_path::hide_console(&mut cmd);
        cmd
    } else {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec /usr/bin/open "$2""#)
            .arg("sh")
            .arg(pid.to_string())
            .arg(&launcher);
        cmd
    };
    super::spawn_detached(cmd)
}

/// `'C:\it''s\gf.exe'`: a single-quoted PowerShell string.
#[cfg_attr(not(windows), allow(dead_code))]
fn powershell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "''"))
}

/// Runs `cmd`; its error output becomes the error.
fn run(cmd: &mut Command) -> io::Result<()> {
    let out = cmd.output()?;
    if out.status.success() {
        return Ok(());
    }
    let program = Path::new(cmd.get_program())
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let said = String::from_utf8_lossy(&out.stderr).trim().to_owned();
    Err(io::Error::other(if said.is_empty() {
        format!("{program} failed ({})", out.status)
    } else {
        format!("{program}: {said}")
    }))
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_is_found_from_its_executable() {
        assert_eq!(
            bundle_of(Path::new("/Applications/gf.app/Contents/MacOS/gf")),
            Some(PathBuf::from("/Applications/gf.app"))
        );
        assert_eq!(bundle_of(Path::new("/repo/target/debug/gf")), None);
        assert_eq!(bundle_of(Path::new("/x/gf.app/Other/MacOS/gf")), None);
    }

    #[test]
    fn only_a_released_folder_is_replaced() {
        let dir = tempfile::tempdir().expect("dir");
        let exe = dir.path().join("gf.exe");
        assert_eq!(packaged_folder(&exe), None, "a build has no VERSION");
        std::fs::write(dir.path().join("VERSION"), "0.5.0").expect("write");
        assert_eq!(packaged_folder(&exe), Some(dir.path().to_path_buf()));
    }

    #[test]
    fn swapping_puts_the_new_folder_in_place_and_drops_the_old() {
        let dir = tempfile::tempdir().expect("dir");
        let (new, current, old) = (
            dir.path().join(STAGED_APP),
            dir.path().join("gf.app"),
            dir.path().join(OLD_APP),
        );
        std::fs::create_dir_all(&new).expect("new");
        std::fs::write(new.join("v"), "new").expect("write");
        std::fs::create_dir_all(&current).expect("current");
        std::fs::write(current.join("v"), "old").expect("write");
        swap_in(&new, &current, &old).expect("swaps");
        assert_eq!(
            std::fs::read_to_string(current.join("v")).expect("read"),
            "new"
        );
        assert!(!new.exists() && !old.exists());

        // Nothing to put in place: the running copy stays.
        let err = swap_in(&new, &current, &old);
        assert!(err.is_err());
        assert_eq!(
            std::fs::read_to_string(current.join("v")).expect("read"),
            "new"
        );
    }

    #[test]
    fn released_files_replace_the_running_ones_which_stay_as_old() {
        let dir = tempfile::tempdir().expect("dir");
        let (folder, stage) = (dir.path().join("gf"), dir.path().join("stage"));
        std::fs::create_dir_all(&folder).expect("folder");
        std::fs::create_dir_all(&stage).expect("stage");
        std::fs::write(folder.join("gf.exe"), "old exe").expect("write");
        // The user's own files, in a folder gf shares.
        std::fs::write(folder.join("gf.exe.old"), "not gf's").expect("write");
        std::fs::write(folder.join("backup.old"), "mine").expect("write");
        std::fs::write(stage.join("gf.exe"), "new exe").expect("write");
        std::fs::write(stage.join("VERSION"), "0.6.0").expect("write");

        replace_files(&stage, &folder).expect("replaces");
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).expect("read");
        assert_eq!(read("gf.exe"), "new exe");
        assert_eq!(read("gf.exe.1.old"), "old exe", "a free name");
        assert_eq!(read("gf.exe.old"), "not gf's");
        assert_eq!(read("VERSION"), "0.6.0");

        clean_old_files(&folder);
        assert!(!folder.join("gf.exe.1.old").exists(), "gf's own is deleted");
        assert!(!folder.join(OLD_FILES).exists());
        assert_eq!(read("gf.exe.old"), "not gf's", "files gf did not make stay");
        assert_eq!(read("backup.old"), "mine");
        assert!(folder.join("gf.exe").exists());
    }

    #[test]
    fn the_old_files_list_names_only_files_in_the_folder() {
        let dir = tempfile::tempdir().expect("dir");
        let outside = dir.path().join("outside.txt");
        std::fs::write(&outside, "keep").expect("write");
        let folder = dir.path().join("gf");
        std::fs::create_dir_all(&folder).expect("folder");
        std::fs::write(
            folder.join(OLD_FILES),
            format!("{}\n../outside.txt\n", outside.display()),
        )
        .expect("write");
        clean_old_files(&folder);
        assert!(outside.exists());
    }

    #[test]
    fn only_old_leftovers_are_cleaned_as_others_may_be_installing() {
        let dir = tempfile::tempdir().expect("dir");
        for name in [".gf-update-1.app", ".gf-old-2.app", ".gf-update-3", "mine"] {
            std::fs::create_dir_all(dir.path().join(name)).expect("dir");
        }
        std::fs::write(dir.path().join(OLD_FILES), "x\n").expect("write");
        clean_leftovers(dir.path(), LEFTOVER_AGE);
        assert!(dir.path().join(".gf-update-1.app").exists(), "too young");

        clean_leftovers(dir.path(), std::time::Duration::ZERO);
        assert!(!dir.path().join(".gf-update-1.app").exists());
        assert!(!dir.path().join(".gf-old-2.app").exists());
        assert!(!dir.path().join(".gf-update-3").exists());
        assert!(dir.path().join("mine").exists());
        assert!(dir.path().join(OLD_FILES).exists(), "the list stays");
    }

    #[test]
    fn each_gf_stages_under_its_own_names() {
        let pid = std::process::id().to_string();
        assert_eq!(own(STAGED_APP), format!(".gf-update-{pid}.app"));
        assert!(
            LEFTOVER_PREFIXES
                .iter()
                .all(|p| own(OLD_APP).starts_with(p) || own(STAGED_APP).starts_with(p))
        );
    }

    #[test]
    fn a_zip_that_is_not_a_release_changes_nothing() {
        let dir = tempfile::tempdir().expect("dir");
        let (folder, stage) = (dir.path().join("gf"), dir.path().join("stage"));
        std::fs::create_dir_all(&folder).expect("folder");
        std::fs::create_dir_all(&stage).expect("stage");
        std::fs::write(folder.join("gf.exe"), "old exe").expect("write");
        std::fs::write(stage.join("gf.exe"), "something").expect("write");
        assert!(replace_files(&stage, &folder).is_err());
        assert_eq!(
            std::fs::read_to_string(folder.join("gf.exe")).expect("read"),
            "old exe"
        );
    }

    #[test]
    fn a_path_is_quoted_for_powershell() {
        assert_eq!(
            powershell_quote(Path::new(r"C:\it's\gf.exe")),
            r"'C:\it''s\gf.exe'"
        );
    }

    /// Mounts a real `.dmg` and swaps its `gf.app` in. Ignored: it needs
    /// `hdiutil`, which CI Macs now and then refuse ("Resource busy").
    /// `cargo test -p gf-app -- --ignored a_dmg_release_replaces_the_bundle`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "creates and mounts a disk image"]
    fn a_dmg_release_replaces_the_bundle() {
        let dir = tempfile::tempdir().expect("dir");
        let source = dir.path().join("source");
        std::fs::create_dir_all(source.join("gf.app/Contents/MacOS")).expect("app");
        std::fs::write(source.join("gf.app/Contents/MacOS/gf"), "new").expect("write");
        let dmg = dir.path().join("gf.dmg");
        run(Command::new("/usr/bin/hdiutil")
            .args([
                "create",
                "-quiet",
                "-fs",
                "HFS+",
                "-format",
                "UDZO",
                "-srcfolder",
            ])
            .arg(&source)
            .arg(&dmg))
        .expect("hdiutil create");

        let apps = dir.path().join("Applications");
        let bundle = apps.join("gf.app");
        std::fs::create_dir_all(bundle.join("Contents/MacOS")).expect("installed");
        std::fs::write(bundle.join("Contents/MacOS/gf"), "old").expect("write");
        let work = dir.path().join("work");
        install_dmg(&dmg, &bundle, &work).expect("installs");

        let exe = std::fs::read_to_string(bundle.join("Contents/MacOS/gf")).expect("read");
        assert_eq!(exe, "new");
        assert!(!apps.join(own(STAGED_APP)).exists() && !apps.join(own(OLD_APP)).exists());
        assert!(
            std::fs::read_dir(work.join("mount"))
                .expect("mount")
                .next()
                .is_none(),
            "the image is detached"
        );
    }
}

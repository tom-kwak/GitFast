//! Clicks every button gf shows and checks that each one does something.
//!
//! The real view is laid out headless (`iced_test`), every visible piece of
//! text is clicked (left and right button) and the messages it produces
//! run through [`App::update`] with their tasks, like the runtime would.
//! A click that produces a message but changes nothing (app state, the
//! repository, focus, clipboard) is a button that "silently does nothing".
//!
//! Screens with their own buttons (dialogs, menus, the open window, ...)
//! are reached by clicking from the base screens, then swept the same way.
//!
//! `tools/sweep/run.sh` runs them; see its README.

use std::collections::{BTreeMap, HashSet, VecDeque};

use iced_test::core::mouse;

use super::super::*;
use super::harness::*;
use super::profile;

/// What kind of click a message is, to try a few of many alike rows (a
/// commit, a file, a branch) but every distinct button.
fn kind(m: &str) -> String {
    let row_like = ["Oid(", "Ref(", "\"", "Point {"];
    if !row_like.iter().any(|p| m.contains(p)) {
        return m.to_owned();
    }
    let mut depth = 0;
    let mut end = m.len();
    for (i, c) in m.char_indices() {
        if c == '(' || c == '{' || c == ' ' {
            depth += 1;
            if depth == 2 {
                end = i;
                break;
            }
        }
    }
    m[..end].to_owned()
}

/// Picking what is already picked (the shown tab, the mode or pane in
/// use, the chosen option) rightly changes nothing.
fn reselect(messages: &[String]) -> bool {
    let picks = [
        "Tabs(Select(",
        "CodeView(",
        "FocusPane(",
        "Dialog(Choose(",
        "History(Select(",
        "Sidebar(Select(",
        // The tab's own tree is the selected card until another is
        // picked; a click on it also starts a double-click (open).
        "Worktrees(Click(",
        "Worktrees(Select(",
        "CommitDiff(SelectFile(",
        "LocalDiff(SelectFile(",
        "CodeDialog(Pressed(",
        "Settings(Section(",
        "Settings(AgentTab(",
        "Settings(Role(Pick(",
        "TerminalFocus(true)",
        // The cursor goes there; the frames compared have no focus, so
        // they do not draw it.
        "Conflict(Act(Press ",
    ];
    // A press in the shell that has the keys: the window gives them back
    // and the shell takes them again (a reselect of the shell).
    let retaken = messages.iter().any(|m| m == "TerminalFocus(true)");
    let mut clicked = messages
        .iter()
        .filter(|m| !layout_message(m) && !(retaken && m.as_str() == "TerminalFocus(false)"));
    match (clicked.next(), clicked.next()) {
        (Some(m), None) => picks.iter().any(|p| m.starts_with(p)),
        _ => false,
    }
}

/// A shown terminal takes its size on layout (again on each event here, as
/// the frames drawn to compare clicks drop what it sends): not what the
/// click did.
fn layout_message(message: &str) -> bool {
    message.starts_with("Terminal(BackendCall(") && message.contains(", Resize(")
}

/// One click that did nothing.
#[derive(Debug)]
pub(super) struct Silent {
    pub screen: String,
    pub label: String,
    pub button: &'static str,
    pub messages: Vec<String>,
}

/// How to get to a screen from the base one: the clicks, by label.
type Path = Vec<(String, mouse::Button)>;

struct Screen {
    name: String,
    path: Path,
    /// The last click of `path`, by kind and button.
    opened_by: Option<(String, &'static str)>,
    /// Labels the screen it was reached from already had: only the new
    /// ones are tried (the rest were, there).
    known: Option<HashSet<String>>,
}

/// How many screens deep from the base screen clicks are followed: one
/// by default (the dialogs and menus the base screen opens),
/// `GF_SWEEP_DEPTH=2` for what those open too (about ten minutes).
fn depth() -> usize {
    std::env::var("GF_SWEEP_DEPTH")
        .ok()
        .and_then(|d| d.parse().ok())
        .unwrap_or(1)
}

/// Whether to leave what another sweep clicks to it ([`sweep_beyond`]).
/// `tools/sweep/run.sh` sets it, except with `--all`.
fn quick() -> bool {
    std::env::var("GF_SWEEP_QUICK").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// A spot that reacts to a click: what it sends, by kind, and its label
/// unless it is one of many alike rows.
type Spot = (String, String, &'static str);

/// What a click sends, by [`kind`], and whether it is one of many alike
/// rows; `None` when the spot does not react.
fn reaction(messages: &[Message]) -> Option<(Vec<String>, bool)> {
    let sent: Vec<String> = messages
        .iter()
        .map(short)
        .filter(|m| !layout_message(m))
        .collect();
    let kinds: Vec<String> = sent.iter().map(|m| kind(m)).collect();
    let row = kinds != sent;
    (!kinds.is_empty()).then_some((kinds, row))
}

fn spot(label: &str, kinds: &[String], row: bool, button: &'static str) -> Spot {
    let label = if row { "" } else { label.trim() };
    (kinds.join(" "), label.to_owned(), button)
}

const BUTTONS: [(mouse::Button, &str); 2] = [
    (mouse::Button::Left, "click"),
    (mouse::Button::Right, "right-click"),
];

/// Every spot of the window that reacts.
fn spots(ui: &Ui) -> HashSet<Spot> {
    let mut found = HashSet::new();
    for target in ui.targets() {
        for (button, button_name) in BUTTONS {
            if let Some((kinds, row)) = reaction(&ui.press(target.at, button)) {
                found.insert(spot(&target.label, &kinds, row, button_name));
            }
        }
    }
    found
}

/// The spots of the screen that `click` opens in the sweep starting at
/// `like`. That sweep tries one row of a kind, the first: another row's
/// menu may have entries it never clicks.
async fn offered_by<F, Fut>(like: &F, click: &(String, &'static str)) -> HashSet<Spot>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Ui>,
{
    let Some(ui) = reach(like, &Vec::new(), false).await else {
        return HashSet::new();
    };
    for target in ui.targets() {
        for (button, button_name) in BUTTONS {
            let same = reaction(&ui.press(target.at, button))
                .is_some_and(|(kinds, _)| (kinds.join(" "), button_name) == *click);
            if same {
                let path = vec![(target.label, button)];
                let opened = reach(like, &path, false).await;
                return opened.map_or_else(HashSet::new, |ui| spots(&ui));
            }
        }
    }
    HashSet::new()
}

/// Sweeps the screen `build` gives, all of it.
async fn sweep<F, Fut>(name: &str, build: F) -> Vec<Silent>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Ui>,
{
    sweep_beyond(name, None::<fn() -> Fut>, build).await
}

/// Sweeps the screen `build` gives and the screens its clicks lead to
/// (dialogs, menus, a selected commit's files, ...). Returns the clicks
/// that did nothing.
///
/// `like` is the start of another sweep that shares most of its buttons.
/// With [`quick`], everything on this sweep's own screen is still clicked,
/// but in the dialogs and menus it opens, what the same click offers in
/// `like` too is left to that sweep (most clicks were such repeats).
/// `tools/sweep/run.sh` runs that other sweep along.
async fn sweep_beyond<L, LFut, F, Fut>(name: &str, like: Option<L>, build: F) -> Vec<Silent>
where
    L: Fn() -> LFut,
    LFut: std::future::Future<Output = Ui>,
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Ui>,
{
    let started = std::time::Instant::now();
    let _ = profile::take();
    let mut silent = Vec::new();
    let mut screens = VecDeque::from([Screen {
        name: name.to_owned(),
        path: Vec::new(),
        opened_by: None,
        known: None,
    }]);
    let mut seen_screens = HashSet::new();
    let mut tried = HashSet::new();
    let mut first = true;
    while let Some(screen) = screens.pop_front() {
        let Some(base) = reach(&build, &screen.path, std::mem::take(&mut first)).await else {
            continue;
        };
        let shared = match (&like, &screen.opened_by) {
            (Some(like), Some(click)) if quick() && screen.path.len() == 1 => {
                offered_by(like, click).await
            }
            _ => HashSet::new(),
        };
        let plan_started = std::time::Instant::now();
        let targets = base.targets();
        let labels: HashSet<String> = targets.iter().map(|t| t.label.clone()).collect();
        // Which spots react at all, a couple per kind of message.
        let mut by_kind: BTreeMap<(String, &'static str), usize> = BTreeMap::new();
        let mut plan = Vec::new();
        for target in &targets {
            if screen
                .known
                .as_ref()
                .is_some_and(|k| k.contains(&target.label))
            {
                continue;
            }
            for (button, button_name) in BUTTONS {
                let Some((k, row)) = reaction(&base.press(target.at, button)) else {
                    continue;
                };
                if shared.contains(&spot(&target.label, &k, row, button_name)) {
                    continue;
                }
                // A right-click past an open menu closes it and does what it
                // does on the screen below, which that screen's sweep tries:
                // one such click stands for all of them.
                let passes_through = k.len() > 1 && k[0] == "Menu(Close)";
                let key = if passes_through {
                    ("Menu(Close) · the screen below".to_owned(), button_name)
                } else {
                    (k.join(" "), button_name)
                };
                let n = by_kind.entry(key.clone()).or_default();
                *n += 1;
                // One row of a kind (a commit, a file), every button; once
                // overall when it does not depend on the screen.
                if *n > 1 || (screen.known.is_some() && tried.contains(&key)) {
                    continue;
                }
                plan.push((target.clone(), button, button_name, key));
            }
        }
        let modal_before = modal(&base.app);
        profile::record("plan", plan_started.elapsed());
        profile::time("drop", || drop(base));
        for (target, button, button_name, key) in plan {
            let _ = tried.insert(key.clone());
            let Some(mut ui) = reach(&build, &screen.path, false).await else {
                continue;
            };
            let fx = profile::time_async("click", ui.click_at(&target, button)).await;
            let quiet = fx.silent() && !fx.change_reselected && !reselect(&fx.messages);
            println!(
                "{} › {button_name} {:?} → {}{}",
                screen.name,
                target.label.trim(),
                fx.messages.join(" · "),
                if quiet { "  [SILENT]" } else { "" }
            );
            if quiet {
                silent.push(Silent {
                    screen: screen.name.clone(),
                    label: target.label.clone(),
                    button: button_name,
                    messages: fx.messages.clone(),
                });
            }
            // Another tab is another screen, swept by its own test.
            let elsewhere = [
                "Welcome(OpenRecent",
                "Tabs(Select",
                "Tabs(Close",
                "TabList(Pick",
                "TabList(CloseTab",
                "Picker(Pick",
            ];
            'follow: {
                if screen.path.len() >= depth()
                    || !(fx.state_changed || fx.repo_changed())
                    || elsewhere.iter().any(|e| fx.messages[0].starts_with(e))
                {
                    break 'follow;
                }
                // Follow clicks that show new buttons: a dialog or menu, or
                // what a selection brings up.
                ui.settle();
                let opened = modal(&ui.app);
                let new_labels = ui.targets().iter().any(|t| !labels.contains(&t.label));
                if !(new_labels || opened != modal_before) {
                    break 'follow;
                }
                let id = format!("{opened:?} {}", key.0);
                if seen_screens.insert(id) {
                    let mut path = screen.path.clone();
                    path.push((target.label.clone(), button));
                    screens.push_back(Screen {
                        name: format!("{} › {button_name} {:?}", screen.name, target.label.trim()),
                        path,
                        opened_by: Some(key.clone()),
                        known: (opened == modal_before).then(|| labels.clone()),
                    });
                }
            }
            // The temp folders go with it.
            profile::time("drop", || drop(ui));
        }
    }
    if profile::enabled() {
        println!(
            "{}",
            profile::report(name, started.elapsed(), &profile::take())
        );
    }
    silent
}

/// The base screen, then the clicks along `path`; `first` for the sweep's
/// first build.
async fn reach<F, Fut>(build: &F, path: &Path, first: bool) -> Option<Ui>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Ui>,
{
    // Only the first build is measured (it checks what `build` asserts
    // about its clicks); later ones only get back to the same screen.
    REACHING.set(!first);
    let ui = profile::time_async("reach", async {
        let mut ui = profile::time_async("reach › build", build()).await;
        ui.settle();
        profile::time_async("reach › path", async {
            for (label, button) in path {
                let targets = ui.targets();
                let target = targets.iter().find(|t| &t.label == label)?.clone();
                let _ = ui.click_at(&target, *button).await;
                ui.settle();
            }
            Some(())
        })
        .await?;
        Some(ui)
    })
    .await;
    REACHING.set(false);
    let mut ui = ui?;
    // The click the sweep makes next is checked.
    ui.measure = true;
    ui.watch_repo = true;
    Some(ui)
}

pub(super) fn report(silent: &[Silent]) -> String {
    silent
        .iter()
        .map(|s| {
            format!(
                "{} › {} {:?}\n    {}",
                s.screen,
                s.button,
                s.label.trim(),
                s.messages.join("\n    ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Where the working tree sweep starts.
async fn plain_working_tree() -> Ui {
    working_tree(Ui::open().await).await
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_welcome() {
    let silent = sweep("welcome", Ui::welcome).await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_history() {
    let silent = sweep("history", Ui::open).await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_working_tree() {
    let silent = sweep_beyond("working tree", Some(Ui::open), || async {
        let mut ui = Ui::open().await;
        let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
        ui
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_merge_conflict() {
    let silent = sweep_beyond("merge conflict", Some(plain_working_tree), || async {
        working_tree(
            Ui::open_prepared("merged", |r| {
                diverged(r);
                let _ = r.git_output(&["merge", "feature"]);
            })
            .await,
        )
        .await
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_rebase_stopped() {
    let silent = sweep_beyond("rebase stopped", Some(plain_working_tree), || async {
        working_tree(
            Ui::open_prepared("rebase stopped", |r| {
                diverged(r);
                let _ = r.git_output(&["rebase", "feature"]);
            })
            .await,
        )
        .await
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_bisect() {
    let silent = sweep_beyond("bisect", Some(Ui::open), || async {
        Ui::open_prepared("bisecting", |r| {
            r.git(&["reset", "-q", "--hard"]);
            r.git(&["clean", "-qfd"]);
            r.git(&["bisect", "start", "HEAD", "HEAD~2"]);
        })
        .await
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_two_tabs_and_undo() {
    let silent = sweep_beyond("two tabs, undo", Some(Ui::open), || async {
        let mut ui = Ui::open().await;
        // A second tab, then back to the first.
        let other = Fixture::new();
        let path = other.repo.path().to_path_buf();
        ui.others.push(other);
        let _ = ui.send(Message::Open(path)).await;
        let _ = ui.send(Message::Tabs(tabs::Message::Select(0))).await;
        let _ = ui
            .send(Message::Changes(changes::Message::Stage("a.txt".into())))
            .await;
        assert!(ui.app.tabs.len() == 2, "two tabs");
        ui
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_find_in_files() {
    let silent = sweep("find in files", find_in_files_shown).await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_file_editor() {
    let silent = sweep("file editor", file_edited).await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_files_tab() {
    let silent = sweep_beyond("files tab", Some(Ui::open), files_shown).await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_file_diff() {
    let silent = sweep_beyond("a.txt diff", Some(plain_working_tree), a_txt_shown).await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_selected_lines() {
    let silent = sweep_beyond("selected lines", Some(a_txt_shown), drag_selected).await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_rebase_editor() {
    let silent = sweep("rebase editor", || async {
        let mut ui = Ui::open_prepared("clean", |r| {
            r.git(&["reset", "-q", "--hard"]);
            r.git(&["clean", "-qfd"]);
        })
        .await;
        let _ = ui.right_click("first").await;
        let _ = ui.click("rebase -i from here").await;
        assert!(ui.app.rebase_editor().is_some(), "the rebase editor opens");
        ui
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_left_changes() {
    let silent = sweep_beyond("left changes", Some(Ui::open), || async {
        let ui = Ui::open_prepared("left on main", |r| {
            r.git(&["reset", "-q", "--hard"]);
            r.git(&["clean", "-qfd"]);
            r.write("a.txt", "left behind\n");
            r.git(&["stash", "push", "-q", "-m", "gf: left on main"]);
        })
        .await;
        assert!(
            ui.shows("left on main") || ui.shows("left"),
            "the banner shows"
        );
        ui
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_conflict_resolver() {
    let silent = sweep("conflict resolver", || async {
        let mut ui = working_tree(
            Ui::open_prepared("merged", |r| {
                diverged(r);
                let _ = r.git_output(&["merge", "feature"]);
            })
            .await,
        )
        .await;
        let _ = ui
            .send(Message::Changes(changes::Message::Select(
                "a.txt".into(),
                changes::Group::Conflicts,
            )))
            .await;
        // One conflict resolved: Apply can run.
        let _ = ui
            .send(Message::Conflict(
                crate::features::conflict_view::Message::AcceptOnly(0, gf_git::Side::Ours),
            ))
            .await;
        ui
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
#[ignore = "UI sweep, minutes: cargo test -p gf-app -- --ignored sweep_"]
async fn sweep_rebase_resolved() {
    let silent = sweep_beyond("rebase resolved", Some(plain_working_tree), || async {
        working_tree(
            Ui::open_prepared("rebase resolved", |r| {
                diverged(r);
                let _ = r.git_output(&["rebase", "feature"]);
                r.write("a.txt", "resolved\n");
                r.git(&["add", "a.txt"]);
            })
            .await,
        )
        .await
    })
    .await;
    assert!(
        silent.is_empty(),
        "clicks that did nothing:\n{}",
        report(&silent)
    );
}

#[tokio::test]
async fn a_menu_differs_from_the_plain_one_only_in_its_own_entries() {
    let bisecting = || {
        Ui::open_prepared("bisecting", |r| {
            r.git(&["reset", "-q", "--hard"]);
            r.git(&["clean", "-qfd"]);
            r.git(&["bisect", "start", "HEAD", "HEAD~2"]);
        })
    };
    let menu = vec![("+".to_owned(), mouse::Button::Left)];
    let plain = spots(&reach(&Ui::open, &menu, false).await.expect("a dialog"));
    let own = spots(&reach(&bisecting, &menu, false).await.expect("a dialog"));
    let label = |(_, label, _): &Spot| label.clone();
    // The same dialog: nothing of it is left to click.
    let dialog = |s: &&Spot| s.0.starts_with("Dialog(");
    assert!(plain.iter().filter(dialog).count() > 2);
    let left: Vec<_> = own.difference(&plain).filter(dialog).map(label).collect();
    assert!(left.is_empty(), "{left:?}");
    // The screen itself is another one.
    let base = Vec::new();
    let plain = spots(&reach(&Ui::open, &base, false).await.expect("open"));
    let own = spots(&reach(&bisecting, &base, false).await.expect("open"));
    assert!(
        own.difference(&plain)
            .any(|s| s.0.starts_with("Banner(") || s.0.contains("Bisect")),
        "{:?}",
        own.difference(&plain).collect::<Vec<_>>()
    );
}

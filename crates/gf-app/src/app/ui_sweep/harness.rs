//! gf without a window, driven like a user would: [`Ui`] lays the real
//! view out headless (`iced_test`), clicks what it shows and runs the
//! messages through [`App::update`] with their tasks, like the runtime
//! would. The UI tests and the sweeps (`super::sweeps`) both use it.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use gf_test_support::TestRepo;
use iced::futures::StreamExt;
use iced_test::core::{Point, Size, mouse};
use iced_test::runtime::{self, Action};
use iced_test::selector::Candidate;

use super::super::*;
use super::{profile, sim};

pub(super) const WINDOW: Size = Size::new(1280.0, 820.0);

/// Longest a single task may take before it counts as still running.
pub(super) const TASK_TIMEOUT: Duration = Duration::from_secs(20);

/// A repository with something in every list: commits on two branches, a
/// tag, a stash, a remote with a pushed branch, and staged, modified and
/// untracked files.
pub(in crate::app) struct Fixture {
    pub repo: TestRepo,
}

impl Fixture {
    /// A fresh copy of the fixture (built once, then copied: tests click
    /// hundreds of times, each from a fresh repository).
    pub fn new() -> Self {
        static TEMPLATE: std::sync::OnceLock<Fixture> = std::sync::OnceLock::new();
        let template = TEMPLATE.get_or_init(Self::build);
        Self {
            repo: profile::time("fixture copy", || template.repo.duplicate()),
        }
    }

    /// A fresh copy of the fixture after `setup` changed it: `setup` runs
    /// once per `key`, then its result is copied (a sweep gets back to its
    /// screen hundreds of times, and a merge or rebase each time added up).
    /// `key` names what `setup` does: the same key, the same setup.
    pub fn prepared(key: &'static str, setup: fn(&TestRepo)) -> Self {
        static TEMPLATES: std::sync::Mutex<BTreeMap<&'static str, Fixture>> =
            std::sync::Mutex::new(BTreeMap::new());
        let mut templates = TEMPLATES.lock().unwrap_or_else(|e| e.into_inner());
        let template = templates.entry(key).or_insert_with(|| {
            let fixture = Self::new();
            profile::time("setup", || setup(&fixture.repo));
            fixture
        });
        Self {
            repo: profile::time("fixture copy", || template.repo.duplicate()),
        }
    }

    pub(super) fn build() -> Self {
        let repo = TestRepo::new();
        // The remote lives inside `.git` (a relative url), so one copy of
        // the folder copies both; no hook samples to copy either.
        let _ = std::fs::remove_dir_all(repo.path().join(".git/hooks"));
        let remote = repo.path().join(".git/remote.git");
        let out = repo
            .command()
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&remote)
            .output()
            .expect("git init");
        assert!(out.status.success(), "{out:?}");
        let _ = std::fs::remove_dir_all(remote.join("hooks"));
        repo.write("a.txt", "one\ntwo\nthree\n");
        repo.write("src/lib.rs", "fn main() {}\n");
        repo.commit_all("first");
        repo.write("a.txt", "one\ntwo\nthree\nfour\n");
        repo.commit_all("second");
        repo.git(&["tag", "v1"]);
        repo.git(&["branch", "feature"]);
        repo.write("src/lib.rs", "fn main() {\n    println!(\"hi\");\n}\n");
        repo.commit_all("third");
        repo.git(&["remote", "add", "origin", "./.git/remote.git"]);
        repo.git(&["push", "-q", "-u", "origin", "main", "feature"]);
        repo.write("a.txt", "stashed\n");
        repo.git(&["stash", "push", "-q", "-m", "wip"]);
        repo.write("a.txt", "one\ntwo\nchanged\nfour\n");
        repo.write("b.txt", "new staged\n");
        repo.git(&["add", "b.txt"]);
        repo.write("c.txt", "untracked\n");
        Self { repo }
    }
}

/// What running a click (or a message) did.
#[derive(Debug, Default)]
pub(in crate::app) struct Effects {
    /// Messages handled, the clicked ones first, then task outputs.
    pub messages: Vec<String>,
    pub state_changed: bool,
    /// The window looks different afterwards (checked for clicks only).
    pub screen_changed: bool,
    /// The click selected the same file in the changes list and its view was open.
    pub(super) change_reselected: bool,
    /// Whether git sees the repository differently afterwards; `None`
    /// unless [`Ui::watch_repo`] asked to check.
    pub(super) repo: Option<bool>,
    pub widget_ops: usize,
    pub clipboard: usize,
    pub window: usize,
    /// A task was still running after [`TASK_TIMEOUT`].
    pub timed_out: bool,
}

impl Effects {
    /// Whether the repository changed. Panics unless the test called
    /// [`Ui::watch_repo`]: unchecked, "unchanged" would pass for any click.
    pub fn repo_changed(&self) -> bool {
        self.repo
            .expect("call Ui::watch_repo() before reading repo_changed")
    }

    pub(super) fn silent(&self) -> bool {
        !self.messages.is_empty()
            && !self.screen_changed
            && !self.repo_changed()
            && self.widget_ops == 0
            && self.clipboard == 0
            && self.window == 0
    }
}

/// A clickable spot: a piece of text and where it is.
#[derive(Debug, Clone)]
pub(in crate::app) struct Target {
    pub label: String,
    pub at: Point,
}

pub(in crate::app) struct Ui {
    pub app: App,
    pub fixture: Fixture,
    /// More repositories open in other tabs.
    pub others: Vec<Fixture>,
    /// Whether [`Self::run`] works out what a click changed (the window,
    /// the app, the repository). Off while the sweep only gets back to a
    /// screen it already reached once: those clicks are not checked, and
    /// measuring them was most of the sweep's time.
    pub(super) measure: bool,
    /// Whether a measured click also asks git whether the repository
    /// changed ([`Effects::repo_changed`]). Off unless a test or a sweep
    /// asks: it runs git eight times a click, most of the UI tests' time.
    pub(super) watch_repo: bool,
    /// Whether what tasks ask of the widgets (scrolling a list) is done,
    /// not only counted. Off unless a test asks: it lays the window out.
    pub scrolls: bool,
    /// Widget operations are run, not only counted: the focus goes where
    /// the app sends it.
    pub moves_focus: bool,
    /// The widget state the window was last laid out with, as the running
    /// app keeps it between frames: text is shaped once, not on every
    /// press (that was most of a sweep's time).
    pub(super) widgets: std::cell::RefCell<Option<iced_test::runtime::user_interface::Cache>>,
    /// The same for [`Self::press`], kept apart: a press only asks what a
    /// click would send, and must not leave a click behind (the next real
    /// click on that spot would count as a double-click).
    pub(super) probes: std::cell::RefCell<Option<iced_test::runtime::user_interface::Cache>>,
    /// The size the window is laid out at ([`Self::resize`]).
    pub(super) window: Size,
    pub(super) _home: tempfile::TempDir,
}

std::thread_local! {
    /// Set while [`reach`] rebuilds a screen: the [`Ui`]s made then start
    /// with [`Ui::measure`] off. (Tests run on one thread each.)
    pub(super) static REACHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Ui {
    /// gf with the fixture repository open in a tab, fully loaded.
    pub async fn open() -> Self {
        let mut ui = Self::welcome().await;
        let path = ui.fixture.repo.path().to_path_buf();
        let _ = profile::time_async("open", ui.send(Message::Open(path))).await;
        assert_eq!(ui.app.tabs.len(), 1, "the fixture opens in a tab");
        ui
    }

    /// gf with the fixture open after `setup` changed it (a conflict, a
    /// bisect, ...).
    pub async fn open_with(setup: impl FnOnce(&TestRepo)) -> Self {
        let mut ui = Self::welcome().await;
        profile::time("setup", || setup(&ui.fixture.repo));
        let path = ui.fixture.repo.path().to_path_buf();
        let _ = profile::time_async("open", ui.send(Message::Open(path))).await;
        assert_eq!(ui.app.tabs.len(), 1, "the fixture opens in a tab");
        ui
    }

    /// Puts new terminals in the bottom panel, for tests of the panel and
    /// of moving to the TERMINAL tab; they open as a tab by default.
    pub fn terminal_in_panel(&mut self) {
        self.app.state.layout.terminal_in_tab = false;
    }

    /// gf with no tab open; the fixture is in the recent list.
    pub async fn welcome() -> Self {
        Self::welcome_to(Fixture::new())
    }

    /// gf with the fixture open after `setup` changed it, `setup` run once
    /// per `key` ([`Fixture::prepared`]): for a sweep, which gets back to
    /// the same screen many times.
    pub async fn open_prepared(key: &'static str, setup: fn(&TestRepo)) -> Self {
        let mut ui = Self::welcome_to(Fixture::prepared(key, setup));
        let path = ui.fixture.repo.path().to_path_buf();
        let _ = profile::time_async("open", ui.send(Message::Open(path))).await;
        assert_eq!(ui.app.tabs.len(), 1, "the fixture opens in a tab");
        ui
    }

    /// gf with no tab open; `fixture` is in the recent list.
    pub(super) fn welcome_to(fixture: Fixture) -> Self {
        let mut settings = Settings::default();
        // Most screen assertions use the classic theme's bracketed labels.
        settings.appearance.theme = "dark".into();
        Self::welcome_with_settings(fixture, settings)
    }

    pub(super) fn welcome_with_settings(fixture: Fixture, settings: Settings) -> Self {
        let home = tempfile::tempdir().expect("home");
        let paths = gf_config::AppPaths::under(home.path());
        // As `main` does: saving nothing at start, gf may not have made them.
        paths.ensure_exist().expect("app folders");
        let mut saved = crate::app::Saved::load(&paths);
        saved.state.remember_repo(fixture.repo.path());
        let (mut app, _boot) = profile::time("boot", || App::boot(paths, settings, saved));
        // git runs isolated from the developer's config, as in every test.
        app.runner = app
            .runner
            .clone()
            .with_cleared_env()
            .with_env(fixture.repo.env());
        // Never asks a real hosting service.
        app.hosting_api = crate::hosting::HostingApi::off();
        // Never asks GitHub for releases.
        app.updates_api = super::update::UpdateApi::off();
        // Never reads or changes the developer's agent settings.
        app.agent_home = agents::Home::at(home.path(), None);
        // The window as it is off macOS, on any system.
        app.menus_in_window = std::env::var_os("GF_TEST_MENU_BAR").is_some();
        Self {
            app,
            fixture,
            others: Vec::new(),
            measure: !REACHING.get(),
            watch_repo: false,
            scrolls: false,
            moves_focus: false,
            widgets: std::cell::RefCell::default(),
            probes: std::cell::RefCell::default(),
            window: WINDOW,
            _home: home,
        }
    }

    /// From now on, every click and message also records whether git sees
    /// the repository differently afterwards ([`Effects::repo_changed`]).
    pub fn watch_repo(&mut self) {
        self.watch_repo = true;
    }

    /// Runs a message and every task it starts.
    pub async fn send(&mut self, message: Message) -> Effects {
        self.run(vec![message], false).await
    }

    /// Runs a task `App::update` returned (and every task it starts), for
    /// a test that looks at the app before the work behind it is done.
    pub async fn finish(&mut self, task: Task<Message>) -> Effects {
        let mut fx = Effects::default();
        self.run_tasks(VecDeque::from([task]), &mut fx).await;
        fx
    }

    /// Runs `messages` and their tasks; `look` compares the window before
    /// and after (a click must show something).
    pub(super) async fn run(&mut self, messages: Vec<Message>, look: bool) -> Effects {
        let mut fx = Effects::default();
        if !self.measure {
            let mut tasks = VecDeque::new();
            for m in messages {
                fx.messages.push(short(&m));
                tasks.push_back(self.handle_native(m, &mut fx));
            }
            profile::time_async("tasks", self.run_tasks(tasks, &mut fx)).await;
            return fx;
        }
        let frame_before = look.then(|| profile::time("measure › render", || self.frame()));
        let state_before = profile::time("measure › state", || self.state());
        let repo_before = self
            .watch_repo
            .then(|| profile::time("measure › repo", || self.repo_state()));
        let mut tasks = VecDeque::new();
        for m in messages {
            fx.messages.push(short(&m));
            tasks.push_back(self.handle_native(m, &mut fx));
        }
        profile::time_async("tasks", self.run_tasks(tasks, &mut fx)).await;
        fx.state_changed = profile::time("measure › state", || self.state()) != state_before;
        fx.screen_changed = frame_before
            .is_some_and(|before| profile::time("measure › render", || self.frame()) != before);
        fx.repo = repo_before
            .map(|before| profile::time("measure › repo", || self.repo_state()) != before);
        fx
    }

    pub(super) async fn run_tasks(&mut self, mut tasks: VecDeque<Task<Message>>, fx: &mut Effects) {
        while let Some(task) = tasks.pop_front() {
            let Some(mut stream) = runtime::task::into_stream(task) else {
                continue;
            };
            loop {
                match tokio::time::timeout(TASK_TIMEOUT, stream.next()).await {
                    Ok(Some(Action::Output(m))) => {
                        fx.messages.push(short(&m));
                        tasks.push_back(self.handle_native(m, fx));
                    }
                    Ok(Some(Action::Widget(operation))) => {
                        fx.widget_ops += 1;
                        if self.scrolls || self.moves_focus {
                            let mut sim = self.simulator();
                            sim.operate(operation);
                            if self.scrolls {
                                // A list that was scrolled says where it is now.
                                sim.redraw();
                                let messages: Vec<_> = sim.into_messages().collect();
                                for m in messages {
                                    tasks.push_back(self.handle_native(m, fx));
                                }
                            }
                        }
                    }
                    Ok(Some(Action::Clipboard(_))) => fx.clipboard += 1,
                    Ok(Some(Action::Window(_) | Action::Exit)) => fx.window += 1,
                    Ok(Some(_)) => {}
                    Ok(None) => break,
                    Err(_) => {
                        fx.timed_out = true;
                        break;
                    }
                }
            }
        }
    }

    /// Count requests that hand control to a native dialog or another app.
    pub(super) fn handle_native(&mut self, m: Message, fx: &mut Effects) -> Task<Message> {
        match m {
            Message::PickFolder
            | Message::MenuCommand(crate::features::menu_bar::Command::ReportIssue)
            | Message::Welcome(
                welcome::Message::GetGit
                | welcome::Message::OpenGitHub
                | welcome::Message::EmailSupport,
            ) => {
                fx.window += 1;
                Task::none()
            }
            m => self.app.update(m),
        }
    }

    /// Makes the window `width` wide, as dragging its edge does.
    pub async fn resize(&mut self, width: f32) {
        self.window.width = width;
        let _ = self.send(Message::WindowSize(self.window)).await;
    }

    /// A hash of the window as drawn.
    pub(super) fn frame(&self) -> u64 {
        self.simulator().frame(&self.app.theme())
    }

    /// Saves the window as drawn to `<dir>/<name>-<w>x<h>.rgba` (raw RGBA
    /// at 2×), for looking at a screen without a display.
    pub fn shoot(&self, dir: &std::path::Path, name: &str) {
        let (size, rgba) = self.simulator().pixels(&self.app.theme());
        let path = dir.join(format!("{name}-{}x{}.rgba", size.width, size.height));
        std::fs::write(&path, rgba).expect("write the shot");
    }

    /// Everything the app holds, as text (the pointer is left out: every
    /// click moves it).
    pub(super) fn state(&self) -> String {
        let mut s = format!("{:?}", self.app);
        if let Some(start) = s.find("pointer: Pointer {")
            && let Some(len) = s[start..].find("}, ")
        {
            s.replace_range(start..start + len, "");
        }
        s
    }

    /// The repository as git sees it: refs, index and working tree, stashes.
    pub(super) fn repo_state(&self) -> String {
        let r = &self.fixture.repo;
        // The git commands run at the same time: every click runs them twice.
        let children = [
            &["for-each-ref", "--format=%(refname) %(objectname)"][..],
            &["status", "--porcelain=v2", "--untracked-files=all"],
            &["stash", "list"],
            &["config", "--local", "--list"],
        ]
        .map(|args| {
            let child = r
                .command()
                .args(args)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("run git");
            (args, child)
        });
        // The branch HEAD names (`symbolic-ref`); detached (bisect, rebase):
        // none, not an error.
        let head = std::fs::read_to_string(r.path().join(".git/HEAD")).expect("read HEAD");
        let mut state = vec![
            head.strip_prefix("ref: ")
                .unwrap_or_default()
                .trim_end()
                .to_owned(),
        ];
        for (args, child) in children {
            let out = child.wait_with_output().expect("run git");
            assert!(out.status.success(), "git {args:?}: {out:?}");
            state.push(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        state.join("\n")
    }

    pub(super) fn simulator(&self) -> sim::Sim<'_> {
        sim::Sim::new(self.app.view(), self.window, &self.widgets)
    }

    /// Every piece of text shown, where it can be clicked.
    pub fn targets(&self) -> Vec<Target> {
        profile::time("targets", || self.find_targets())
    }

    pub(super) fn find_targets(&self) -> Vec<Target> {
        let mut found = Vec::new();
        {
            let found = &mut found;
            let mut sim = self.simulator();
            let _ = sim.find(move |c: Candidate<'_>| -> Option<()> {
                if let Candidate::Text {
                    visible_bounds: Some(b),
                    content,
                    ..
                } = c
                    && !content.trim().is_empty()
                    && b.width >= 1.0
                    && b.height >= 1.0
                {
                    found.push(Target {
                        label: content.to_owned(),
                        at: b.center(),
                    });
                }
                None
            });
        }
        found
    }

    /// The messages a press of `button` at `at` produces (nothing runs).
    pub fn press(&self, at: Point, button: mouse::Button) -> Vec<Message> {
        profile::time("press", || self.press_messages(at, button))
    }

    pub(super) fn press_messages(&self, at: Point, button: mouse::Button) -> Vec<Message> {
        let mut sim = sim::Sim::new(self.app.view(), self.window, &self.probes);
        sim.point_at(at);
        sim.simulate([
            iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
            iced::Event::Mouse(mouse::Event::ButtonPressed(button)),
            iced::Event::Mouse(mouse::Event::ButtonReleased(button)),
        ]);
        // Hovering is the pointer passing by, not what the click did.
        sim.into_messages()
            .filter(|m| {
                let m = format!("{m:?}");
                !m.contains("(Hover(") && !m.ends_with("(DragEnd)")
            })
            .collect()
    }

    /// ⌘C, as the widgets get it (the app's own shortcut is not tried).
    pub async fn copy(&mut self) -> Effects {
        let c = iced::keyboard::Key::Character("c".into());
        self.key(c, iced::keyboard::Modifiers::COMMAND, None).await
    }

    /// Clicks a field and leaves the focus in it: [`Ui::press`] uses a widget
    /// state of its own, which the keys that follow would not see.
    pub async fn click_into(&mut self, target: &Target) {
        let messages = {
            let mut sim = self.simulator();
            sim.point_at(target.at);
            sim.simulate([
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ]);
            sim.into_messages().collect()
        };
        let _ = self.run(messages, true).await;
    }

    /// Types `text` a key at a time into whatever has the focus.
    pub async fn type_in(&mut self, text: &str) {
        for letter in text.chars() {
            let letter = letter.to_string();
            let key = iced::keyboard::Key::Character(letter.as_str().into());
            let none = iced::keyboard::Modifiers::default();
            let _ = self.key(key, none, Some(&letter)).await;
        }
    }

    /// A key press, as the widgets get it.
    pub async fn key(
        &mut self,
        key: iced::keyboard::Key,
        modifiers: iced::keyboard::Modifiers,
        text: Option<&str>,
    ) -> Effects {
        use iced::keyboard::key::{Code, Physical};
        let messages = {
            let mut sim = self.simulator();
            sim.simulate([iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                modified_key: key.clone(),
                key,
                physical_key: Physical::Code(Code::KeyC),
                location: iced::keyboard::Location::Standard,
                modifiers,
                text: text.map(Into::into),
                repeat: false,
            })]);
            sim.into_messages().collect()
        };
        self.run(messages, true).await
    }

    /// Drags the mouse from `from` to `to` (a text selection) and runs
    /// what it does.
    /// Drags in one go, without drawing the window in between (for a
    /// widget that follows the drag itself, like the divider).
    pub async fn drag_through(&mut self, from: Point, to: Point) -> Effects {
        let messages = {
            let mut sim = self.simulator();
            sim.point_at(from);
            sim.simulate([
                iced::Event::Mouse(mouse::Event::CursorMoved { position: from }),
                iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            ]);
            sim.point_at(to);
            sim.simulate([
                iced::Event::Mouse(mouse::Event::CursorMoved { position: to }),
                iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ]);
            sim.into_messages().collect()
        };
        self.run(messages, true).await
    }

    /// One mouse event at `at`; the window is drawn again after it.
    pub async fn mouse(&mut self, at: Point, event: mouse::Event) -> Effects {
        let messages = {
            let mut sim = self.simulator();
            sim.point_at(at);
            sim.simulate([iced::Event::Mouse(event)]);
            sim.into_messages().collect()
        };
        self.run(messages, true).await
    }

    pub async fn drag(&mut self, from: Point, to: Point) -> Effects {
        // The window is drawn again between the steps, as it would be.
        let step = |ui: &Self, at: Point, event: mouse::Event| -> Vec<Message> {
            let mut sim = ui.simulator();
            sim.point_at(at);
            sim.simulate([
                iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
                iced::Event::Mouse(event),
            ]);
            sim.into_messages().collect()
        };
        let pressed = step(self, from, mouse::Event::ButtonPressed(mouse::Button::Left));
        let mut fx = self.run(pressed, true).await;
        let moved = step(self, to, mouse::Event::CursorMoved { position: to });
        let released = step(self, to, mouse::Event::ButtonReleased(mouse::Button::Left));
        let end = self
            .run(moved.into_iter().chain(released).collect(), true)
            .await;
        fx.messages.extend(end.messages);
        fx.screen_changed |= end.screen_changed;
        fx
    }

    /// Clicks the first text equal to `label` (or starting with it) and
    /// runs what it does.
    pub async fn click(&mut self, label: &str) -> Effects {
        self.click_with(label, mouse::Button::Left).await
    }

    pub async fn right_click(&mut self, label: &str) -> Effects {
        self.click_with(label, mouse::Button::Right).await
    }

    pub(super) async fn click_with(&mut self, label: &str, button: mouse::Button) -> Effects {
        self.settle();
        // Tests name shortcuts with mac glyphs, as the code writes them.
        let label = &*crate::platform::keys::local(label.into());
        let targets = self.targets();
        let wanted = written(label);
        let target = wanted
            .iter()
            .find_map(|label| {
                // The tab bar names branches too: what is under it comes first.
                let mut same = targets.iter().filter(|t| t.label == *label);
                let first = same.clone().next();
                // A mark alone (`▾`, `×`) is meant where it first stands.
                let word = label.chars().any(char::is_alphanumeric);
                same.find(|t| word && t.at.y > TAB_BAR).or(first)
            })
            .or_else(|| {
                wanted.iter().find_map(|label| {
                    targets
                        .iter()
                        .find(|t| t.label.trim().starts_with(label.as_str()))
                })
            })
            .or_else(|| {
                wanted
                    .iter()
                    .find_map(|label| targets.iter().find(|t| t.label.contains(label.as_str())))
            })
            .unwrap_or_else(|| {
                panic!(
                    "no {label:?} on screen; shown: {:?}",
                    targets.iter().map(|t| &t.label).collect::<Vec<_>>()
                )
            })
            .clone();
        self.click_at(&target, button).await
    }

    pub async fn click_at(&mut self, target: &Target, button: mouse::Button) -> Effects {
        let messages = self.press(target.at, button);
        let change_reselected = self.reselects_open_change(&messages);
        let mut effects = self.run(messages, true).await;
        effects.change_reselected = change_reselected;
        effects
    }

    pub(super) fn reselects_open_change(&self, messages: &[Message]) -> bool {
        let [Message::Changes(changes::Message::Select(path, group))] = messages else {
            return false;
        };
        self.app.active_tab().is_some_and(|tab| {
            tab.code_view == diff_view::Role::Local
                && tab.changes.is_selected(path, *group)
                && match (&tab.conflict, group) {
                    (Some(conflict), changes::Group::Conflicts) => conflict.path == *path,
                    (None, changes::Group::Conflicts) | (Some(_), _) => false,
                    (None, group) => {
                        tab.local_diff.source() == Some(&changes::diff_source(path.clone(), *group))
                    }
                }
        })
    }

    /// Clears the flash: one already shown would hide one the next click
    /// shows again. Done before looking for targets, as the status line
    /// is laid out differently with a flash.
    pub fn settle(&mut self) {
        self.app.flash = None;
    }

    pub fn shows(&self, label: &str) -> bool {
        let label = &*crate::platform::keys::local(label.into());
        let targets = self.targets();
        let found = written(label)
            .iter()
            .any(|label| targets.iter().any(|t| t.label.contains(label.as_str())));
        if !found {
            let shown: Vec<_> = targets.iter().map(|t| t.label.as_str()).collect();
            eprintln!("DBG no {label:?}: {}", shown.join(" | "));
        }
        found
    }

    pub fn flash(&self) -> String {
        self.app
            .flash
            .as_ref()
            .map(|f| f.text.clone())
            .unwrap_or_default()
    }
}

/// The height the tab bar and the toolbar are surely above.
const TAB_BAR: f32 = 60.0;

/// `label` as a test names it and as the screen may write it: a control
/// starts with a capital, a title is in sentence case, and the glyph before
/// either is drawn as an icon.
fn written(label: &str) -> Vec<String> {
    let look = crate::theme::Look::STUDIO;
    let words = label
        .split_once(' ')
        .filter(|(mark, _)| !mark.chars().any(char::is_alphanumeric))
        .map_or(label, |(_, rest)| rest);
    let mut all = vec![label.to_owned()];
    for text in [label, words] {
        all.push(text.to_owned());
        all.push(crate::theme::action_case(&look, text));
        if !text.chars().any(char::is_lowercase) {
            all.push(crate::theme::title_case(&look, text));
        }
    }
    all.retain(|text| !text.is_empty());
    all.dedup();
    all
}

/// A message, shortened for reports.
pub(super) fn short(m: &Message) -> String {
    let s = format!("{m:?}");
    if s.len() > 160 {
        let cut = (0..=160)
            .rev()
            .find(|i| s.is_char_boundary(*i))
            .unwrap_or(0);
        format!("{}…", &s[..cut])
    } else {
        s
    }
}

/// Main and `feature` both change the first line of `a.txt`; the work
/// tree is clean.
pub(super) fn diverged(repo: &TestRepo) {
    repo.git(&["reset", "-q", "--hard"]);
    repo.git(&["clean", "-qfd"]);
    repo.git(&["switch", "-q", "feature"]);
    repo.write("a.txt", "feature\n");
    repo.commit_all("feature edit");
    repo.git(&["switch", "-q", "main"]);
    repo.write("a.txt", "main\n");
    repo.commit_all("main edit");
}

pub(super) async fn working_tree(ui: Ui) -> Ui {
    let mut ui = ui;
    let _ = ui.send(Message::CodeView(diff_view::Role::Local)).await;
    ui
}

/// The working tree with `a.txt`'s unstaged changes shown.
pub(super) async fn a_txt_shown() -> Ui {
    let mut ui = working_tree(Ui::open().await).await;
    let _ = ui
        .send(Message::Changes(changes::Message::Select(
            "a.txt".into(),
            changes::Group::Unstaged,
        )))
        .await;
    ui
}

/// Find in Files open with matches in two files.
pub(super) async fn find_in_files_shown() -> Ui {
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::Key(Shortcut::FindInFiles)).await;
    let _ = ui
        .send(Message::FindInFiles(
            crate::features::find_in_files::Message::Query("o".into()),
        ))
        .await;
    assert!(ui.app.find_in_files_open);
    ui
}

/// A work tree file being edited in the viewer, with unsaved edits.
pub(super) async fn file_edited() -> Ui {
    use crate::features::code_view::{EditMessage, Message as Code};
    use iced::widget::text_editor::{Action, Edit};
    let mut ui = Ui::open().await;
    let task = ui
        .app
        .open_code_view("a.txt".into(), gf_git::FileVersion::WorkTree, None);
    let _ = ui.finish(task).await;
    let _ = ui.send(Message::CodeDialog(Code::StartEdit)).await;
    let edit = EditMessage::Act(Action::Edit(Edit::Insert('x')));
    let _ = ui.send(Message::CodeDialog(Code::Edit(edit))).await;
    ui
}

/// The Files tab with a folder open and unsaved edits in `b.txt`.
pub(super) async fn files_shown() -> Ui {
    use crate::features::code_view::{EditMessage, Message as Code};
    use crate::features::files::Message as Files;
    use iced::widget::text_editor::{Action, Edit};
    let mut ui = Ui::open().await;
    let _ = ui.send(Message::ShowFiles).await;
    let id = ui.app.tabs[0].repo.id();
    let edit = EditMessage::Act(Action::Edit(Edit::Insert('x')));
    for m in [
        Files::ToggleFolder("src".into()),
        Files::Select("b.txt".into()),
        Files::Viewer(Code::StartEdit),
        Files::Viewer(Code::Edit(edit)),
    ] {
        let _ = ui.send(Message::Files(id, m)).await;
    }
    assert_eq!(ui.app.tabs[0].files.unsaved_files(), ["b.txt"]);
    ui
}

pub(super) async fn drag_selected() -> Ui {
    let mut ui = a_txt_shown().await;
    ui.settle();
    // The first and last diff lines: pressed from each end, not every
    // text on screen (each press lays the window out again).
    let is_line = |t: &&Target| {
        ui.press(t.at, mouse::Button::Left)
            .iter()
            .any(|m| matches!(m, Message::LocalDiff(diff_view::Message::LineClicked(..))))
    };
    let targets = ui.targets();
    let (first, last) = (
        targets.iter().find(is_line).expect("diff lines"),
        targets.iter().rev().find(is_line).expect("diff lines"),
    );
    let fx = ui.drag(first.at, last.at).await;
    // Unmeasured while a sweep gets back here (checked on its first build).
    assert!(
        !ui.measure || fx.screen_changed,
        "dragging selects lines: {fx:?}"
    );
    ui
}

/// Which layer above the main window is open, if any.
pub(super) fn modal(app: &App) -> Option<&'static str> {
    if app.dialog.is_some() {
        Some("dialog")
    } else if app.menu.is_some() {
        Some("menu")
    } else if app.code_dialog.is_some() {
        Some("code dialog")
    } else if app.settings_open {
        Some("settings")
    } else if app.new_session.is_some() {
        Some("new session")
    } else if app.picker.is_some() {
        Some("picker")
    } else if app.find_in_files_open {
        Some("find in files")
    } else if app.tab_list.is_some() {
        Some("tab list")
    } else if app.undo_list.is_some() {
        Some("undo list")
    } else if app.rebase_editor().is_some() {
        Some("rebase editor")
    } else if app
        .active_tab()
        .is_some_and(|tab| tab.git_view() == Some(diff_view::Role::Local) && tab.conflict.is_some())
    {
        Some("conflict resolver")
    } else {
        None
    }
}

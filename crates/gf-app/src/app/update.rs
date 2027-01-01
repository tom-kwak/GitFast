//! New versions of gf: asking GitHub, the status line's notice, and the
//! update itself.
//!
//! gf asks a few seconds after it starts and again once [`WEEK`] has
//! passed on the clock since GitHub last answered (looked at every
//! [`WAKE`], so a Mac that sleeps does not stretch the week), unless
//! Settings → General turns it off. There `Check for updates` asks at
//! once, and the line beside it keeps what the last answer was
//! (`✓ up to date`, `✗ could not check`, `↑ gf 0.6.0 is out`). A newer
//! release shows
//! as `↑ gf 0.6.0` in the status line. Pressing it shows what is new and
//! asks first. The package is then downloaded, checked against its
//! `.sha256` and put in place of the running copy (`platform::update`),
//! while gf keeps running. The button becomes `↻ restart`, which quits
//! through the usual question and starts the new gf. A copy that was not
//! installed from a release (`cargo run`) offers the release page instead.

use std::time::Duration;

use gf_update::Release;
use iced::Task;
use iced::futures::SinkExt;

use super::dialogs::{Confirm, Purpose};
use super::{App, Message};
use crate::features::command_log::NoteKind;
use crate::features::settings_view::UpdateStatus;
use crate::features::status_line::{UpdateButton, UpdateTone};
use crate::platform;

/// How long after start the first check waits, so it never competes with
/// opening the tabs.
const FIRST_CHECK: Duration = Duration::from_secs(5);

/// How long after GitHub last answered gf asks again by itself.
const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How often gf looks whether [`WEEK`] has passed. The week is counted on
/// the wall clock ([`AppState::last_check_secs`]): a timer of a week
/// would stop while the machine sleeps and start over with every change
/// of state.
///
/// [`AppState::last_check_secs`]: crate::app_state::AppState::last_check_secs
const WAKE: Duration = Duration::from_secs(60 * 60);

/// Whether a week has passed since `last` (seconds since the epoch), as
/// of `now`. A clock set back counts as due.
fn due(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|last| now < last || now - last >= WEEK.as_secs())
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Release-note headings shown in the update question.
const HIGHLIGHTS: usize = 8;

/// A newer gf, from noticed to installed.
#[derive(Debug, Clone, Default)]
pub(super) enum UpdateState {
    #[default]
    Idle,
    /// Out, not installed.
    Available(Box<Release>),
    Downloading {
        release: Box<Release>,
        done: u64,
        total: Option<u64>,
    },
    /// In place of the running copy: a restart starts it.
    Ready {
        release: Box<Release>,
        target: platform::update::Target,
    },
}

/// How the last look for a new gf went, for Settings' line beside
/// `Check for updates`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum CheckState {
    #[default]
    NotYet,
    /// `Check for updates` was pressed and GitHub has not answered.
    Checking,
    /// GitHub answered (what it said is in [`UpdateState`]).
    Answered,
    /// `Check for updates` could not reach GitHub.
    Failed(String),
}

impl UpdateState {
    /// The newer version, once one was noticed.
    fn release(&self) -> Option<&Release> {
        match self {
            Self::Idle => None,
            Self::Available(release)
            | Self::Downloading { release, .. }
            | Self::Ready { release, .. } => Some(release),
        }
    }
}

/// Asks GitHub for releases and downloads them. Off in tests, which point
/// it at a local server when they need one.
#[derive(Debug, Clone)]
pub(super) struct UpdateApi {
    client: Option<reqwest::Client>,
    /// Sends every request here instead, the file name kept (tests).
    origin: Option<String>,
}

impl UpdateApi {
    pub(super) fn new() -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("gf/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(10))
            .read_timeout(Duration::from_secs(30))
            .build()
            .ok();
        Self {
            client,
            origin: None,
        }
    }

    /// Asks nothing: every check fails.
    #[cfg(test)]
    pub(super) fn off() -> Self {
        Self {
            client: None,
            origin: None,
        }
    }

    /// Asks a local server at `origin` (`http://127.0.0.1:1234`).
    #[cfg(test)]
    pub(super) fn at(origin: impl Into<String>) -> Self {
        Self {
            origin: Some(origin.into()),
            ..Self::new()
        }
    }

    fn client(&self) -> Result<reqwest::Client, String> {
        self.client
            .clone()
            .ok_or_else(|| "gf cannot reach the network here".to_owned())
    }

    fn latest_url(&self) -> String {
        match &self.origin {
            Some(origin) => format!("{origin}/releases/latest"),
            None => gf_update::latest_url(),
        }
    }

    fn latest_page_url(&self) -> String {
        match &self.origin {
            Some(origin) => format!("{origin}/latest-page"),
            None => gf_update::latest_page_url(),
        }
    }

    fn asset_url(&self, release: &Release, asset: &str) -> String {
        match &self.origin {
            Some(origin) => format!("{origin}/{asset}"),
            None => release.asset_url(asset),
        }
    }

    async fn latest(self) -> Result<Box<Release>, String> {
        let client = self.client()?;
        gf_update::newest(&client, &self.latest_url(), &self.latest_page_url())
            .await
            .map(Box::new)
            .map_err(|e| e.to_string())
    }
}

impl App {
    /// The check a few seconds after start, when checks are on.
    pub(super) fn first_update_check(&self) -> Task<Message> {
        if !self.settings.updates.check {
            return Task::none();
        }
        Task::perform(tokio::time::sleep(FIRST_CHECK), |()| Message::UpdateCheck {
            manual: false,
        })
    }

    /// How often to look whether the weekly check is due: only while
    /// checks are on and nothing is being installed.
    pub(super) fn update_poll(&self) -> Option<Duration> {
        (self.settings.updates.check
            && matches!(self.update, UpdateState::Idle | UpdateState::Available(_)))
        .then_some(WAKE)
    }

    /// The hourly look: asks GitHub once a week has passed.
    pub(super) fn update_poll_tick(&mut self) -> Task<Message> {
        if due(self.state.last_check_secs, now_secs()) {
            self.check_for_update(false)
        } else {
            Task::none()
        }
    }

    /// What quitting now would cut short: a download or an install half
    /// done can leave gf unable to start.
    pub(super) fn update_running(&self) -> Option<String> {
        match &self.update {
            UpdateState::Downloading { release, .. } => {
                Some(format!("updating to gf {}", release.version))
            }
            _ => None,
        }
    }

    pub(super) fn check_for_update(&mut self, manual: bool) -> Task<Message> {
        if !manual && !self.settings.updates.check {
            return Task::none();
        }
        if manual {
            self.flash(NoteKind::Info, "looking for a newer gf…");
            self.update_check = CheckState::Checking;
        }
        Task::perform(self.updates_api.clone().latest(), move |result| {
            Message::UpdateChecked { manual, result }
        })
    }

    pub(super) fn update_checked(
        &mut self,
        manual: bool,
        result: Result<Box<Release>, String>,
    ) -> Task<Message> {
        let current = env!("CARGO_PKG_VERSION");
        match &result {
            Ok(_) => {
                self.state.update_checked(now_secs());
                self.update_check = CheckState::Answered;
            }
            // A check by itself that fails leaves the last answer shown.
            Err(e) if manual => self.update_check = CheckState::Failed(e.clone()),
            Err(_) => {}
        }
        match result {
            Ok(release) if release.is_newer_than(current) => {
                // One already downloading or installed stays as it is.
                if !matches!(self.update, UpdateState::Idle | UpdateState::Available(_)) {
                    return Task::none();
                }
                tracing::info!(version = %release.version, "a newer gf is out");
                let version = release.version.to_string();
                self.update = UpdateState::Available(release);
                if manual {
                    // A dialog opened while waiting keeps what was typed in
                    // it: the button waits in the status line.
                    if self.dialog.is_some() {
                        self.flash(
                            NoteKind::Info,
                            format!("gf {version} is out — ↑ in the status line updates"),
                        );
                        return Task::none();
                    }
                    return self.update_pressed();
                }
            }
            Ok(_) => {
                if manual {
                    self.flash(
                        NoteKind::Info,
                        format!("gf {current} is the newest version"),
                    );
                }
            }
            Err(e) => {
                tracing::info!(error = %e, "update check failed");
                if manual {
                    self.flash(NoteKind::Error, format!("could not check for updates: {e}"));
                }
            }
        }
        Task::none()
    }

    /// The status line's button: ask to update, or restart into the
    /// installed version.
    pub(super) fn update_pressed(&mut self) -> Task<Message> {
        match &self.update {
            UpdateState::Available(release) => {
                let release = release.clone();
                self.ask_to_update(&release)
            }
            UpdateState::Ready { target, .. } => {
                self.restart_into = Some(target.clone());
                self.request_quit()
            }
            UpdateState::Idle | UpdateState::Downloading { .. } => Task::none(),
        }
    }

    fn ask_to_update(&mut self, release: &Release) -> Task<Message> {
        let version = &release.version;
        let mut review: Vec<String> = release
            .highlights(HIGHLIGHTS)
            .into_iter()
            .map(|h| format!("+ {h}"))
            .collect();
        // Read from the release page, not the API: no notes to show here.
        if review.is_empty() {
            review.push(format!("Release notes: {}", release.page));
        }
        let confirm = match platform::update::target() {
            Some(target) => Confirm::change(
                "update",
                format!("Update to gf {version}"),
                vec![
                    format!(
                        "Downloads gf {version} from GitHub and replaces {}.",
                        crate::widgets::format::tilde(&target.place)
                    ),
                    "gf keeps running until you restart it from the status line.".to_owned(),
                ],
                "Update",
                Purpose::UpdateApp,
            ),
            None => Confirm::change(
                "update",
                format!("gf {version} is out"),
                vec![
                    "This copy was not installed from a release and cannot replace itself."
                        .to_owned(),
                    "The release page has the install command.".to_owned(),
                ],
                "Open release page",
                Purpose::OpenReleasePage(release.page.clone()),
            ),
        };
        self.confirm(confirm.always().review(review))
    }

    /// The question was answered: download, check and install in the
    /// background, the progress in the status line.
    pub(super) fn start_update(&mut self) -> Task<Message> {
        let UpdateState::Available(release) = &self.update else {
            return Task::none();
        };
        let release = release.clone();
        let Some(target) = platform::update::target() else {
            return Task::none();
        };
        let client = match self.updates_api.client() {
            Ok(client) => client,
            Err(e) => return self.update_installed(Err(e)),
        };
        let url = self.updates_api.asset_url(&release, target.asset);
        self.update = UpdateState::Downloading {
            release,
            done: 0,
            total: None,
        };
        let stream = iced::stream::channel(
            16,
            async move |mut out: iced::futures::channel::mpsc::Sender<Message>| {
                let result = download_and_install(&client, &url, &target, &mut out).await;
                let _ = out.send(Message::UpdateInstalled(result)).await;
            },
        );
        Task::run(stream, |m| m)
    }

    pub(super) fn update_progress(&mut self, now: u64, of: Option<u64>) -> Task<Message> {
        if let UpdateState::Downloading { done, total, .. } = &mut self.update {
            *done = now;
            *total = of;
        }
        Task::none()
    }

    pub(super) fn update_installed(&mut self, result: Result<(), String>) -> Task<Message> {
        let release = match std::mem::take(&mut self.update) {
            UpdateState::Downloading { release, .. } | UpdateState::Available(release) => release,
            other => {
                self.update = other;
                return Task::none();
            }
        };
        let version = release.version.to_string();
        match (result, platform::update::target()) {
            (Ok(()), Some(target)) => {
                self.log.note(
                    NoteKind::Info,
                    format!("gf {version} installed"),
                    vec![format!(
                        "restart gf to use it: {}",
                        crate::widgets::format::tilde(&target.place)
                    )],
                );
                self.flash(
                    NoteKind::Info,
                    format!("gf {version} is installed — restart to use it"),
                );
                self.update = UpdateState::Ready { release, target };
            }
            (result, _) => {
                let e = result
                    .err()
                    .unwrap_or_else(|| "gf moved while updating".into());
                tracing::warn!(error = %e, "update failed");
                self.log.note(
                    NoteKind::Error,
                    format!("updating to gf {version} failed"),
                    vec![
                        e.clone(),
                        format!("the release page has the install command: {}", release.page),
                    ],
                );
                self.flash(NoteKind::Error, format!("update failed: {e}"));
                self.update = UpdateState::Available(release);
            }
        }
        Task::none()
    }

    /// Settings' line beside `Check for updates`.
    pub(super) fn update_status(&self) -> UpdateStatus {
        if let Some(release) = self.update.release() {
            return UpdateStatus::Out(release.version.to_string());
        }
        match &self.update_check {
            CheckState::NotYet => UpdateStatus::Unknown,
            CheckState::Checking => UpdateStatus::Checking,
            CheckState::Failed(e) => UpdateStatus::Failed(e.clone()),
            CheckState::Answered => UpdateStatus::Newest {
                ago: crate::widgets::format::age(Duration::from_secs(
                    now_secs().saturating_sub(self.state.last_check_secs.unwrap_or(0)),
                )),
            },
        }
    }

    /// The status line's button for a newer version, if there is one.
    pub(super) fn update_button(&self) -> Option<UpdateButton<Message>> {
        let current = env!("CARGO_PKG_VERSION");
        Some(match &self.update {
            UpdateState::Idle => return None,
            UpdateState::Available(release) => UpdateButton {
                label: format!("↑ gf {}", release.version),
                hint: format!(
                    "gf {} is out (this is {current}) — see what's new and update",
                    release.version
                ),
                tone: UpdateTone::Available,
                on: Some(Message::UpdatePressed),
            },
            UpdateState::Downloading {
                release,
                done,
                total,
            } => UpdateButton {
                label: match total {
                    Some(total) if *total > 0 => {
                        format!("↓ gf {} {}%", release.version, done * 100 / total)
                    }
                    _ => format!("↓ gf {}", release.version),
                },
                hint: format!("downloading gf {}", release.version),
                tone: UpdateTone::Working,
                on: None,
            },
            UpdateState::Ready { release, .. } => UpdateButton {
                label: "↻ restart".to_owned(),
                hint: format!("restart gf to use {}", release.version),
                tone: UpdateTone::Ready,
                on: Some(Message::UpdatePressed),
            },
        })
    }

    /// Leaves gf, first starting the installed version when a restart was
    /// asked for. Every way out ends here.
    pub(super) fn exit(&mut self) -> Task<Message> {
        self.see_live_sessions();
        // Before a restart: the new gf reads what is written here.
        self.flush_state();
        if let Some(target) = self.restart_into.take()
            && let Err(e) = platform::update::relaunch(&target, std::process::id())
        {
            tracing::warn!(error = %e, "could not start the new gf");
        }
        iced::exit()
    }
}

/// Downloads the package to a temporary folder, checks it, and installs
/// it (blocking, off the UI thread). Progress goes out as messages, at
/// most one per percent.
async fn download_and_install(
    client: &reqwest::Client,
    url: &str,
    target: &platform::update::Target,
    out: &mut iced::futures::channel::mpsc::Sender<Message>,
) -> Result<(), String> {
    let work = tempfile::tempdir().map_err(|e| e.to_string())?;
    let package = work.path().join(target.asset);
    // The percent, or the MiB when the size is not known.
    let mut last = u64::MAX;
    gf_update::download(client, url, &package, |done, total| {
        let mark = match total {
            Some(total) if total > 0 => done * 100 / total,
            _ => done >> 20,
        };
        if mark != last {
            last = mark;
            let _ = out.try_send(Message::UpdateProgress(done, total));
        }
    })
    .await
    .map_err(|e| e.to_string())?;
    let target = target.clone();
    tokio::task::spawn_blocking(move || {
        let mount = work.path().join("work");
        platform::update::install(&package, &target, &mount).map_err(|e| install_error(&target, &e))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// What to say when the package could not be put in place.
fn install_error(target: &platform::update::Target, e: &std::io::Error) -> String {
    let place = crate::widgets::format::tilde(&target.place);
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!("gf may not change {place}")
    } else {
        format!("{place}: {e}")
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::super::ui_sweep::Ui;
    use super::*;

    /// Answers every request with `body` at the returned origin.
    fn serve(body: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let origin = format!("http://{}", listener.local_addr().expect("addr"));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0; 4096];
                let _ = stream.read(&mut buf);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        origin
    }

    const NEWER: &str = "{\"tag_name\":\"release-99.0.0\",\"html_url\":\"https://example.com/r\",\
                         \"body\":\"### Faster history\\n\"}";

    fn release(version: &str) -> Box<Release> {
        Box::new(Release {
            version: semver_of(version),
            tag: format!("release-{version}"),
            page: "https://example.com/r".into(),
            notes: "### Faster history\n".into(),
        })
    }

    fn semver_of(version: &str) -> gf_update::semver::Version {
        gf_update::semver::Version::parse(version).expect("version")
    }

    #[tokio::test]
    async fn a_newer_release_shows_in_the_status_line_and_asks_first() {
        let mut ui = Ui::welcome().await;
        ui.app.updates_api = UpdateApi::at(serve(NEWER));
        let _ = ui.send(Message::UpdateCheck { manual: false }).await;
        assert!(ui.shows("↑ gf 99.0.0"));
        assert!(ui.app.dialog.is_none(), "a check by itself asks nothing");

        let _ = ui.click("↑ gf 99.0.0").await;
        // The test binary is no release: the page has the install command.
        assert!(ui.shows("gf 99.0.0 is out"));
        assert!(ui.shows("+ Faster history"));
        let _ = ui.click("Open release page").await;
        assert!(ui.app.dialog.is_none());
    }

    #[tokio::test]
    async fn a_release_without_notes_links_to_them() {
        let mut ui = Ui::welcome().await;
        let mut newer = release("99.0.0");
        newer.notes.clear();
        let _ = ui
            .send(Message::UpdateChecked {
                manual: false,
                result: Ok(newer),
            })
            .await;
        let _ = ui.click("↑ gf 99.0.0").await;
        assert!(ui.shows("Release notes: https://example.com/r"));
    }

    #[tokio::test]
    async fn the_same_or_an_older_release_shows_nothing() {
        let mut ui = Ui::welcome().await;
        let current = env!("CARGO_PKG_VERSION");
        let _ = ui
            .send(Message::UpdateChecked {
                manual: false,
                result: Ok(release(current)),
            })
            .await;
        assert!(ui.app.update_button().is_none());

        // Asked for: says so.
        let _ = ui
            .send(Message::UpdateChecked {
                manual: true,
                result: Ok(release(current)),
            })
            .await;
        assert_eq!(ui.flash(), format!("gf {current} is the newest version"));
    }

    #[tokio::test]
    async fn a_failed_check_is_quiet_unless_asked_for() {
        let mut ui = Ui::welcome().await;
        let _ = ui.send(Message::UpdateCheck { manual: false }).await;
        assert!(ui.app.flash.is_none());
        assert!(ui.app.update_button().is_none());

        let _ = ui.send(Message::UpdateCheck { manual: true }).await;
        assert!(ui.flash().starts_with("could not check for updates"));
    }

    /// Settings → General's `Check for updates` asks at once,
    /// even with the checks turned off, and shows a newer version right
    /// away.
    #[tokio::test]
    async fn check_now_in_settings_asks_at_once() {
        use super::super::events::Shortcut;
        use crate::features::settings_view;

        let mut ui = Ui::welcome().await;
        ui.app.settings.updates.check = false;
        ui.app.updates_api = UpdateApi::at(serve(NEWER));
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(
                settings_view::Section::General,
            )))
            .await;
        let _ = ui.click("Check for updates").await;
        assert!(ui.shows("gf 99.0.0 is out"), "the question opens");
        assert!(ui.shows("↑ gf 99.0.0"));
    }

    /// Settings says what the last look found, beside the button, until
    /// the next one: nothing newer, a failure, or the version that is out.
    #[tokio::test]
    async fn settings_shows_what_the_check_found() {
        use super::super::events::Shortcut;

        use crate::features::settings_view;

        let mut ui = Ui::welcome().await;
        let _ = ui.send(Message::Key(Shortcut::Settings)).await;
        let _ = ui
            .send(Message::Settings(settings_view::Message::Section(
                settings_view::Section::General,
            )))
            .await;
        assert!(ui.shows("not checked yet"));
        assert!(!ui.shows("up to date"));

        let task = ui.app.check_for_update(true);
        assert!(ui.shows("checking…"));
        let _ = ui.finish(task).await;
        assert!(ui.shows("✗ could not check"), "UpdateApi is off in tests");

        let current = env!("CARGO_PKG_VERSION");
        let _ = ui
            .send(Message::UpdateChecked {
                manual: true,
                result: Ok(release(current)),
            })
            .await;
        assert!(ui.shows("✓ up to date"));
        assert!(ui.shows("checked just now"));

        // A check by itself that fails keeps the last answer.
        let _ = ui.send(Message::UpdateCheck { manual: false }).await;
        assert!(ui.shows("✓ up to date"));

        let _ = ui
            .send(Message::UpdateChecked {
                manual: false,
                result: Ok(release("99.0.0")),
            })
            .await;
        assert!(ui.shows("↑ gf 99.0.0 is out"));
        assert!(!ui.shows("up to date"));
    }

    #[test]
    fn checks_by_themselves_come_once_a_week_on_the_clock() {
        let week = 7 * 24 * 60 * 60;
        assert!(due(None, 1_000), "never answered");
        assert!(!due(Some(1_000), 1_000 + week - 1));
        assert!(due(Some(1_000), 1_000 + week));
        assert!(due(Some(1_000), 999), "a clock set back");
        assert_eq!(WAKE, Duration::from_secs(60 * 60));
    }

    #[tokio::test]
    async fn an_answer_starts_the_week_over_and_the_hourly_look_waits_for_it() {
        let mut ui = Ui::welcome().await;
        ui.app.updates_api = UpdateApi::at(serve(NEWER));
        let _ = ui.send(Message::UpdateCheck { manual: false }).await;
        let last = ui.app.state.last_check_secs.expect("noted");
        assert!(now_secs() - last < 60);
        let saved = crate::app::Saved::load(&ui.app.paths).state;
        assert_eq!(saved.last_check_secs, Some(last), "kept across restarts");

        // Not a week yet: the hourly look asks nothing.
        ui.app.update = UpdateState::Idle;
        let _ = ui.send(Message::UpdatePoll).await;
        assert!(ui.app.update_button().is_none());

        ui.app.state.last_check_secs = Some(last - WEEK.as_secs());
        let _ = ui.send(Message::UpdatePoll).await;
        assert!(ui.shows("↑ gf 99.0.0"), "a week on, it asks");
    }

    #[tokio::test]
    async fn a_failed_check_does_not_start_the_week_over() {
        let mut ui = Ui::welcome().await;
        let _ = ui.send(Message::UpdateCheck { manual: false }).await;
        assert_eq!(ui.app.state.last_check_secs, None);
    }

    #[tokio::test]
    async fn an_answer_does_not_replace_a_dialog_opened_while_waiting() {
        use crate::features::dialog;

        let mut ui = Ui::open().await;
        ui.app.updates_api = UpdateApi::at(serve(NEWER));
        let task = ui.app.check_for_update(true);
        let _ = ui.app.new_branch_dialog(None, false);
        let _ = ui
            .send(Message::Dialog(dialog::Message::Field(0, "topic".into())))
            .await;
        let _ = ui.finish(task).await;
        let open = ui.app.dialog.as_ref().expect("still open");
        assert_eq!(open.fields[0].value, "topic", "what was typed stays");
        assert!(ui.flash().starts_with("gf 99.0.0 is out"));
        assert!(ui.shows("↑ gf 99.0.0"));
    }

    #[tokio::test]
    async fn quitting_while_it_updates_asks_first() {
        let mut ui = Ui::welcome().await;
        ui.app.update = UpdateState::Downloading {
            release: release("99.0.0"),
            done: 0,
            total: None,
        };
        assert!(ui.app.quit_at_stake(), "the system's Quit waits too");
        let fx = ui.send(Message::QuitRequested).await;
        assert_eq!(fx.window, 0, "not cut short");
        assert!(ui.shows("updating to gf 99.0.0"));
    }

    #[tokio::test]
    async fn turned_off_checks_ask_nothing_by_themselves() {
        let mut ui = Ui::welcome().await;
        ui.app.updates_api = UpdateApi::at(serve(NEWER));
        ui.app.settings.updates.check = false;
        assert!(ui.app.update_poll().is_none());
        let _ = ui.send(Message::UpdateCheck { manual: false }).await;
        assert!(ui.app.update_button().is_none());
    }

    #[tokio::test]
    async fn the_button_follows_the_download_to_a_restart() {
        let mut ui = Ui::welcome().await;
        let target = platform::update::Target {
            asset: "gf.zip",
            place: std::path::PathBuf::from("/Applications/gf.app"),
        };
        ui.app.update = UpdateState::Downloading {
            release: release("99.0.0"),
            done: 0,
            total: Some(200),
        };
        let _ = ui.send(Message::UpdateProgress(50, Some(200))).await;
        assert!(ui.shows("↓ gf 99.0.0 25%"));
        assert!(
            ui.app.update_poll().is_none(),
            "no checks while it downloads"
        );

        let _ = ui
            .send(Message::UpdateInstalled(Err("disk full".into())))
            .await;
        assert!(ui.shows("↑ gf 99.0.0"), "a failure offers it again");
        assert_eq!(ui.flash(), "update failed: disk full");

        ui.app.update = UpdateState::Ready {
            release: release("99.0.0"),
            target: target.clone(),
        };
        assert!(ui.shows("↻ restart"));
        let fx = ui.click("↻ restart").await;
        assert!(fx.window > 0, "an idle gf restarts without asking");
        assert_eq!(ui.app.restart_into, None, "the new gf was started");
    }

    #[tokio::test]
    async fn a_restart_waits_for_running_work_and_can_be_called_off() {
        use crate::features::dialog;
        use gf_git::CancellationToken;

        let mut ui = Ui::welcome().await;
        let target = platform::update::Target {
            asset: "gf.zip",
            place: std::path::PathBuf::from("/Applications/gf.app"),
        };
        ui.app.update = UpdateState::Ready {
            release: release("99.0.0"),
            target: target.clone(),
        };
        ui.app.cloning = Some(super::super::clone::Cloning::new(
            "clone app".to_owned(),
            CancellationToken::new(),
        ));
        let fx = ui.click("↻ restart").await;
        assert_eq!(fx.window, 0);
        assert!(ui.shows("Restart gf"));
        assert_eq!(ui.app.restart_into, Some(target));

        let _ = ui.send(Message::Dialog(dialog::Message::Cancel)).await;
        assert_eq!(ui.app.restart_into, None, "a later quit only quits");
    }
}

//! gf patch: what a program says it is doing (OSC 7501, "program status"),
//! <https://www.superlogical.com/rex/docs/build/program-status>, how far it
//! is (OSC 9;4, ConEmu's progress), and when a shell starts a command and how
//! that ends (OSC 133;C and D, FinalTerm's marks).
//!
//! alacritty ignores these sequences and has no event for them, so [`Scanner`]
//! reads them out of the shell's output beside alacritty, which gets the same
//! bytes. gf does not answer the protocol's query: a program that asks first
//! keeps its other ways to call the user (titles, bells).

use base64::Engine;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// What a program does, as it last said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramState {
    /// At rest, also after an interrupt.
    Idle,
    Working,
    /// Finished; the user may not have seen it.
    Done,
    /// It cannot go on until the user acts.
    Blocked(Option<BlockedOn>),
    Error,
}

/// What a blocked program needs from the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockedOn {
    Permission,
    Question,
    Auth,
}

/// A program's report on itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgramStatus {
    pub state: ProgramState,
    /// What it works on.
    pub title: Option<String>,
    /// What it does or waits for, in one line.
    pub message: Option<String>,
}

/// How far a program says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    pub state: ProgressState,
    /// `None`: it does not know how much there is to do.
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressState {
    Going,
    Failed,
    Paused,
}

/// How the last command of a shell ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    /// Which command of the shell it was: tells it from the one before.
    pub number: u64,
    /// Its exit status, when the shell tells.
    pub exit: Option<i32>,
    /// How long it ran, when the shell told of its start.
    pub took: Option<Duration>,
}

/// The commands of a shell, from its marks.
#[derive(Default)]
struct Commands {
    /// When the one that runs began, and the id its shell gives its marks:
    /// those of a shell inside that command have another or none, as do the
    /// marks of a second integration in the same shell.
    running: Option<(Instant, Option<String>)>,
    /// The shell marks starts too, so an end without one is of no command.
    marks_starts: bool,
    ends: u64,
    last: Option<Ended>,
}

impl Commands {
    fn take(&mut self, mark: Mark, now: Instant) {
        match mark {
            Mark::Start { id } => {
                self.marks_starts = true;
                if self.running.as_ref().is_none_or(|(_, own)| *own == id) {
                    self.running = Some((now, id));
                }
            },
            Mark::End { id, exit } => {
                let took = match &self.running {
                    Some((began, own)) if *own == id => {
                        Some(now.duration_since(*began))
                    },
                    Some(_) => return,
                    None if self.marks_starts => return,
                    None => None,
                };
                self.running = None;
                self.ends += 1;
                // The first prompt of a shell that marks only ends follows
                // its startup files, not a command.
                if took.is_some() || self.ends > 1 {
                    let number = self.ends;
                    self.last = Some(Ended { number, exit, took });
                }
            },
        }
    }
}

#[derive(Default)]
struct Told {
    status: Option<ProgramStatus>,
    progress: Option<Progress>,
    commands: Commands,
}

/// What a shell and its programs last told, shared by the thread that reads
/// the shell and the one that shows it.
#[derive(Clone, Default)]
pub(crate) struct SharedStatus(Arc<Mutex<Told>>);

impl SharedStatus {
    fn told(&self) -> MutexGuard<'_, Told> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` until there is a report, or once cleared.
    pub(crate) fn status(&self) -> Option<ProgramStatus> {
        self.told().status.clone()
    }

    pub(crate) fn progress(&self) -> Option<Progress> {
        self.told().progress
    }

    pub(crate) fn last_command(&self) -> Option<Ended> {
        self.told().commands.last
    }

    /// Forgets what the program said that held the shell.
    pub(crate) fn clear_program(&self) {
        let mut told = self.told();
        told.status = None;
        told.progress = None;
    }

    pub(crate) fn clear_progress(&self) {
        self.told().progress = None;
    }

    pub(crate) fn take(&self, report: Report) {
        let mut told = self.told();
        match report {
            Report::Status(status) => told.status = status,
            Report::Progress(progress) => told.progress = progress,
            Report::Command(mark) => told.commands.take(mark, Instant::now()),
        }
    }
}

/// One of the sequences, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Report {
    /// `None`: the program cleared its status.
    Status(Option<ProgramStatus>),
    /// `None`: nothing is going on any more.
    Progress(Option<Progress>),
    Command(Mark),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Mark {
    Start { id: Option<String> },
    End { id: Option<String>, exit: Option<i32> },
}

/// What starts every OSC.
const START: &[u8] = b"\x1b]";
/// The longest status report its protocol allows, with its number. Other
/// sequences past it are none of ours.
const REPORT_BYTES: usize = 4096 + "7501;".len();
/// The longest message and title it allows, decoded.
const MESSAGE_BYTES: usize = 2048;
const TITLE_BYTES: usize = 192;

/// Finds reports in output that comes in pieces of any size.
#[derive(Default)]
pub(crate) struct Scanner {
    /// How much of [`START`] was just read.
    matched: usize,
    /// The sequence being read, once all of `START` was.
    body: Option<Vec<u8>>,
}

impl Scanner {
    /// Reads the next piece of output; `on_report` gets each whole report
    /// that is valid.
    pub(crate) fn read(
        &mut self,
        mut bytes: &[u8],
        mut on_report: impl FnMut(Report),
    ) {
        while !bytes.is_empty() {
            if let Some(body) = &mut self.body {
                // BEL and `ESC \` end it; so do CAN and SUB, which drop it.
                let end = bytes
                    .iter()
                    .position(|b| matches!(b, 0x07 | 0x18 | 0x1a | 0x1b));
                let data = &bytes[..end.unwrap_or(bytes.len())];
                if body.len() + data.len() > REPORT_BYTES {
                    self.body = None;
                } else {
                    body.extend_from_slice(data);
                }
                let Some(end) = end else {
                    return;
                };
                let ended_by = bytes[end];
                bytes = &bytes[end..];
                // `ESC` alone ends it as well: it starts another sequence,
                // which is read as such below (`ESC \` is none of ours).
                if let Some(body) = self.body.take() {
                    if matches!(ended_by, 0x07 | 0x1b) {
                        if let Some(report) = parse(&body) {
                            on_report(report);
                        }
                    }
                }
                continue;
            }
            if self.matched == 0 {
                let Some(at) = memchr::memchr(START[0], bytes) else {
                    return;
                };
                bytes = &bytes[at + 1..];
                self.matched = 1;
            } else if bytes[0] == START[self.matched] {
                bytes = &bytes[1..];
                self.matched += 1;
                if self.matched == START.len() {
                    self.matched = 0;
                    self.body = Some(Vec::new());
                }
            } else {
                // The byte may start the sequence anew.
                self.matched = 0;
            }
        }
    }
}

/// The report in an OSC; `None` for any other, and one that is not valid.
fn parse(body: &[u8]) -> Option<Report> {
    let (code, rest) = body.split_at(body.iter().position(|&b| b == b';')?);
    let rest = std::str::from_utf8(&rest[1..]);
    match code {
        b"7501" => status(rest.ok()?).map(Report::Status),
        b"133" => mark(rest.ok()?).map(Report::Command),
        b"9" => progress(rest.ok()?.strip_prefix("4;")?).map(Report::Progress),
        _ => None,
    }
}

/// `C` and `D;<exit>`, with options behind them.
fn mark(body: &str) -> Option<Mark> {
    let mut parts = body.split(';');
    let kind = parts.next()?;
    let mut parts = parts.peekable();
    let exit = parts.peek().and_then(|exit| exit.parse().ok());
    let id = parts.find_map(|part| part.strip_prefix("aid="));
    let id = id.map(str::to_owned);
    match kind {
        "C" => Some(Mark::Start { id }),
        "D" => Some(Mark::End { id, exit }),
        _ => None,
    }
}

/// `<state>;<percent>`.
fn progress(body: &str) -> Option<Option<Progress>> {
    let mut parts = body.split(';');
    let state = match parts.next()? {
        "0" => return Some(None),
        "1" | "3" => ProgressState::Going,
        "2" => ProgressState::Failed,
        "4" => ProgressState::Paused,
        _ => return None,
    };
    let percent = parts.next().and_then(|p| p.parse::<u8>().ok());
    let percent = percent.filter(|_| !body.starts_with('3'));
    Some(Some(Progress { state, percent: percent.map(|p| p.min(100)) }))
}

/// The status `body` holds: `None` when it is not valid, or is about a part
/// of the program (`id`) and not all of it.
fn status(body: &str) -> Option<Option<ProgramStatus>> {
    let (mut state, mut kind, mut title, mut message) = (None, None, None, None);
    for pair in body.split(':') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "state" => state = Some(value),
            "kind" => kind = Some(value),
            "title" => title = Some(text(value, TITLE_BYTES)?),
            "msg" => message = Some(text(value, MESSAGE_BYTES)?),
            "id" => return None,
            _ => {},
        }
    }
    let state = match state? {
        "idle" => ProgramState::Idle,
        "working" => ProgramState::Working,
        "done" => ProgramState::Done,
        "error" => ProgramState::Error,
        "blocked" => ProgramState::Blocked(match kind {
            Some("permission") => Some(BlockedOn::Permission),
            Some("question") => Some(BlockedOn::Question),
            Some("auth") => Some(BlockedOn::Auth),
            _ => None,
        }),
        "clear" => return Some(None),
        _ => return None,
    };
    let given = |text: Option<String>| text.filter(|t| !t.is_empty());
    Some(Some(ProgramStatus {
        state,
        title: given(title),
        message: given(message),
    }))
}

/// Text sent as base64. `None`, which drops the report, when it does not
/// decode, is too long or holds a control character.
fn text(base64: &str, max: usize) -> Option<String> {
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(base64).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    (text.len() <= max && !text.chars().any(char::is_control)).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As Antigravity CLI 1.6.4 sends them.
    const ASKS: &[u8] = b"\x1b]7501;state=blocked:kind=permission:app=antigravity:\
        title=UnVuIHRvdWNo:msg=QXBwcm92ZSBCYXNoOiB0b3VjaCBwMS50eHQ=\x07";

    fn read(pieces: &[&[u8]]) -> Vec<Option<ProgramStatus>> {
        let mut scanner = Scanner::default();
        let mut found = Vec::new();
        for piece in pieces {
            scanner.read(piece, |report| {
                if let Report::Status(status) = report {
                    found.push(status);
                }
            });
        }
        found
    }

    /// What is told of after `output`, and how the last command ended.
    fn told(output: &str) -> (Option<Progress>, Option<(u64, Option<i32>, bool)>) {
        let shared = SharedStatus::default();
        Scanner::default().read(output.as_bytes(), |report| shared.take(report));
        let last = shared.last_command();
        let last = last.map(|e| (e.number, e.exit, e.took.is_some()));
        (shared.progress(), last)
    }

    #[test]
    fn a_command_is_told_by_its_own_shells_marks() {
        let ended = |output: &str| told(output).1;
        let c = "\x1b]133;C;aid=1\x07";
        let d = "\x1b]133;D;3;aid=1\x07";
        assert_eq!(ended(c), None);
        assert_eq!(ended(&format!("{c}{d}")), Some((1, Some(3), true)));
        // Another shell inside the command, and a second integration.
        for other in [";aid=2", ""] {
            let (c2, d2) = (
                format!("\x1b]133;C{other}\x07"),
                format!("\x1b]133;D;0{other}\x07"),
            );
            let output = format!("{c}{c2}{d2}{d}{d2}");
            assert_eq!(ended(&output), Some((1, Some(3), true)), "{other}");
        }
        // As fish 4 writes them.
        let fish = "\x1b]133;C;cmdline_url=ls\x1b\\\x1b]133;D;0\x1b\\";
        assert_eq!(ended(fish), Some((1, Some(0), true)));
        // The end of a command that was not run.
        assert_eq!(ended("\x1b]133;C\x07\x1b]133;D\x07"), Some((1, None, true)));
    }

    #[test]
    fn a_shell_that_marks_only_ends_is_read_from_its_second_prompt() {
        let d = |exit: i32| format!("\x1b]133;D;{exit};aid=1\x07");
        assert_eq!(told(&d(1)).1, None);
        assert_eq!(told(&(d(1) + &d(2))).1, Some((2, Some(2), false)));
    }

    #[test]
    fn progress_is_what_was_told_last() {
        let at = |body: &str| told(&format!("\x1b]9;4;{body}\x07")).0;
        let some = |state, percent| Some(Progress { state, percent });
        assert_eq!(at("1;42"), some(ProgressState::Going, Some(42)));
        assert_eq!(at("1;200"), some(ProgressState::Going, Some(100)));
        assert_eq!(at("3;0"), some(ProgressState::Going, None));
        assert_eq!(at("2;80"), some(ProgressState::Failed, Some(80)));
        assert_eq!(at("4;80"), some(ProgressState::Paused, Some(80)));
        assert_eq!(at("7;80"), None);
        assert_eq!(told("\x1b]9;4;1;42\x07\x1b]9;4;0;\x07").0, None);
        // A notification of iTerm2's.
        assert_eq!(told("\x1b]9;4 tests failed\x07").0, None);
    }

    fn state(report: &[u8]) -> Option<ProgramState> {
        read(&[report]).pop().flatten().map(|s| s.state)
    }

    #[test]
    fn a_report_is_read_wherever_the_output_is_cut() {
        let asks = Some(ProgramStatus {
            state: ProgramState::Blocked(Some(BlockedOn::Permission)),
            title: Some("Run touch".into()),
            message: Some("Approve Bash: touch p1.txt".into()),
        });
        let output = [b"text\x1b[1m\x1b".as_slice(), ASKS, b"more\x1b]0;title\x07"].concat();
        for cut in 0..=output.len() {
            let (a, b) = output.split_at(cut);
            assert_eq!(read(&[a, b]), [asks.clone()], "cut at {cut}");
        }
        let bytes: Vec<&[u8]> = output.chunks(1).collect();
        assert_eq!(read(&bytes), [asks]);
    }

    #[test]
    fn both_terminators_end_a_report_and_the_next_is_read() {
        let found = read(&[b"\x1b]7501;state=working\x1b\\\x1b]7501;state=idle\x07x"]);
        let states: Vec<_> = found.into_iter().flatten().map(|s| s.state).collect();
        assert_eq!(states, [ProgramState::Working, ProgramState::Idle]);
    }

    #[test]
    fn unknown_parts_are_ignored_and_bad_reports_dropped() {
        assert_eq!(
            state(b"\x1b]7501;state=blocked:kind=new:x:later=1\x07"),
            Some(ProgramState::Blocked(None))
        );
        assert_eq!(read(&[b"\x1b]7501;state=clear\x07"]), [None]);
        for bad in [
            b"\x1b]7501;?\x07".as_slice(),
            b"\x1b]7501;state=new\x07",
            b"\x1b]7501;app=x\x07",
            // A part of the program.
            b"\x1b]7501;state=working:id=build/1\x07",
            // Not base64, and a line break in the text.
            b"\x1b]7501;state=idle:msg=*\x07",
            b"\x1b]7501;state=idle:msg=YQpi\x07",
            // Cut off.
            b"\x1b]7501;state=idle\x18",
            b"\x1b]7502;state=idle\x07",
        ] {
            assert!(read(&[bad]).is_empty(), "{}", bad.escape_ascii());
        }
    }

    #[test]
    fn an_endless_report_is_given_up() {
        let long = vec![b'a'; REPORT_BYTES + 1];
        let found = read(&[b"\x1b]7501;state=idle:msg=", &long, b"\x07", ASKS]);
        assert_eq!(found.len(), 1);
    }
}

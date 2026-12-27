//! gf patch: what a program says it is doing (OSC 7501, "program status"),
//! <https://www.superlogical.com/rex/docs/build/program-status>.
//!
//! alacritty ignores the sequence and has no event for it, so [`Scanner`]
//! reads it out of the shell's output beside alacritty, which gets the same
//! bytes. gf does not answer the protocol's query: a program that asks first
//! keeps its other ways to call the user (titles, bells).

use base64::Engine;
use std::sync::{Arc, Mutex, PoisonError};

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

/// A shell's last report, shared by the thread that reads the shell and
/// the one that shows it. `None` until there is one, or once cleared.
#[derive(Clone, Default)]
pub(crate) struct SharedStatus(Arc<Mutex<Option<ProgramStatus>>>);

impl SharedStatus {
    pub(crate) fn get(&self) -> Option<ProgramStatus> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn set(&self, status: Option<ProgramStatus>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = status;
    }
}

const START: &[u8] = b"\x1b]7501;";
/// The longest report the protocol allows.
const REPORT_BYTES: usize = 4096;
/// The longest message and title it allows, decoded.
const MESSAGE_BYTES: usize = 2048;
const TITLE_BYTES: usize = 192;

/// Finds reports in output that comes in pieces of any size.
#[derive(Default)]
pub(crate) struct Scanner {
    /// How much of [`START`] was just read.
    matched: usize,
    /// The report being read, once all of `START` was.
    body: Option<Vec<u8>>,
}

impl Scanner {
    /// Reads the next piece of output; `on_report` gets each whole report
    /// that is valid (`None`: the program cleared its status).
    pub(crate) fn read(
        &mut self,
        mut bytes: &[u8],
        mut on_report: impl FnMut(Option<ProgramStatus>),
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

/// The report `body` holds: `None` when it is not valid, or is about a part
/// of the program (`id`) and not all of it.
fn parse(body: &[u8]) -> Option<Option<ProgramStatus>> {
    let body = std::str::from_utf8(body).ok()?;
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
            scanner.read(piece, |report| found.push(report));
        }
        found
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

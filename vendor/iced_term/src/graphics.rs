//! gf patch: images in the terminal, by the part of kitty's graphics
//! protocol that Claude Code's thumbnails use.
//!
//! alacritty drops the protocol's `ESC _ G … ESC \` commands, so
//! [`GraphicsPty`] takes them out of the shell's output before alacritty
//! reads it and keeps the images in [`Images`]. Where an image goes is
//! plain text: cells of [`PLACEHOLDER`] with the image's id as their colour
//! and marks for the row and column of the image they show. The grid
//! scrolls, wraps and erases them like any text; [`pieces`] finds them again.
//!
//! Only PNGs sent inside the command are taken. The protocol can also name
//! a file to read (and delete): any output could then make gf open files.
//! gf does not answer the protocol's query, so programs that need more of
//! it (placement at the cursor) keep their own fallback.

mod marks;

use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::index::Point;
use alacritty_terminal::term::cell::Cell;
use alacritty_terminal::tty::{ChildEvent, EventedPty, EventedReadWrite};
use alacritty_terminal::vte::ansi::Color;
use base64::Engine;
use iced::advanced::image::Handle;
use crate::status::{Scanner, SharedStatus};
use polling::{Event as PollEvent, PollMode, Poller};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read};
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The character of a cell that shows a piece of an image.
pub(crate) const PLACEHOLDER: char = '\u{10EEEE}';

/// Decoded pixels a shell keeps; the images sent first go first. A
/// thumbnail takes about 0.5 MB, one filling a large window about 10 MB.
const KEPT_BYTES: usize = 64 << 20;
/// Encoded bytes of an image still being sent, and of those waiting to be
/// decoded.
const PENDING_BYTES: usize = 32 << 20;
/// One command. Programs send 4 KB at a time; longer ones are dropped.
const COMMAND_BYTES: usize = 1 << 20;
/// Graphics commands taken out before alacritty gives up the terminal's
/// lock. It does so by itself after as much text (`MAX_LOCKED_READ`), but
/// does not see what is taken out.
const SWALLOWED_BYTES: usize = 64 << 10;

/// The images a shell's programs have sent, shared by the thread that
/// reads the shell and the one that draws.
#[derive(Clone, Default)]
pub(crate) struct SharedImages(Arc<Mutex<Images>>);

impl SharedImages {
    pub(crate) fn lock(&self) -> MutexGuard<'_, Images> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
pub(crate) struct Images {
    kept: HashMap<u32, Image>,
    /// Images sent so far, to know the oldest.
    sent: u64,
    pending: Option<Pending>,
    /// Images sent whole, for the decoder.
    queue: VecDeque<Encoded>,
    /// Whether a decoder runs; it ends when the queue is empty.
    decoding: bool,
}

struct Image {
    /// `None` until decoded. An image sent again shows its old picture
    /// until then, so that enlarging a thumbnail does not flicker.
    picture: Option<Picture>,
    /// The cells it is fitted into, once placed.
    cells: Option<(u16, u16)>,
    /// Which sending this is: an id is used again for another image.
    sent: u64,
}

impl Image {
    fn bytes(&self) -> usize {
        self.picture.as_ref().map_or(0, |picture| {
            picture.width as usize * picture.height as usize * 4
        })
    }
}

struct Picture {
    handle: Handle,
    width: u32,
    height: u32,
}

struct Encoded {
    id: u32,
    sent: u64,
    base64: Vec<u8>,
}

/// An image whose data is still coming.
struct Pending {
    id: u32,
    cells: Option<(u16, u16)>,
    base64: Vec<u8>,
}

/// The keys of a command that gf reads.
#[derive(Debug, Default, Clone, Copy)]
struct Control {
    action: Option<u8>,
    delete: Option<u8>,
    medium: Option<u8>,
    format: Option<u32>,
    id: Option<u32>,
    columns: Option<u16>,
    rows: Option<u16>,
    more: bool,
    placeholders: bool,
    compressed: bool,
}

impl Control {
    fn parse(control: &[u8]) -> Self {
        let mut out = Self::default();
        for pair in control.split(|b| *b == b',') {
            let [key, b'=', value @ ..] = pair else {
                continue;
            };
            let number = || std::str::from_utf8(value).ok()?.parse::<u32>().ok();
            let cells = || number().and_then(|n| u16::try_from(n).ok()).filter(|n| *n > 0);
            match key {
                b'a' => out.action = value.first().copied(),
                b'd' => out.delete = value.first().copied(),
                b't' => out.medium = value.first().copied(),
                b'f' => out.format = number(),
                b'i' => out.id = number().filter(|id| *id > 0),
                b'c' => out.columns = cells(),
                b'r' => out.rows = cells(),
                b'm' => out.more = value == b"1",
                b'U' => out.placeholders = value == b"1",
                b'o' => out.compressed = true,
                _ => {},
            }
        }
        out
    }

    fn cells(&self) -> Option<(u16, u16)> {
        self.columns.zip(self.rows)
    }
}

impl Images {
    /// Follows a command (what stands between `ESC _ G` and `ESC \`).
    /// Tells whether what is on screen may look different now.
    fn command(&mut self, command: &[u8]) -> bool {
        let split = command.iter().position(|b| *b == b';');
        let (control, data) = match split {
            Some(at) => (&command[..at], &command[at + 1..]),
            None => (command, &[][..]),
        };
        let control = Control::parse(control);

        // The rest of an image names neither an action nor an id.
        if control.action.is_none() && control.id.is_none() {
            return self.receive(data, control.more);
        }
        self.pending = None;
        match control.action {
            Some(b'T' | b't') | None => {
                let taken = control.format == Some(100)
                    && matches!(control.medium, None | Some(b'd'))
                    && !control.compressed;
                let Some(id) = control.id else {
                    return false;
                };
                if !taken {
                    return self.forget(id);
                }
                let placed = control.action == Some(b'T') && control.placeholders;
                self.pending = Some(Pending {
                    id,
                    cells: control.cells().filter(|_| placed),
                    base64: Vec::new(),
                });
                self.receive(data, control.more)
            },
            Some(b'p') if control.placeholders => {
                let image = control.id.and_then(|id| self.kept.get_mut(&id));
                match image {
                    Some(image) if image.cells != control.cells() => {
                        image.cells = control.cells();
                        true
                    },
                    _ => false,
                }
            },
            // Deleting "all" leaves images placed by placeholders alone.
            Some(b'd') => match (control.delete, control.id) {
                (Some(b'I'), Some(id)) => self.forget(id),
                (Some(b'i'), Some(id)) => self
                    .kept
                    .get_mut(&id)
                    .is_some_and(|image| image.cells.take().is_some()),
                _ => false,
            },
            _ => false,
        }
    }

    fn receive(&mut self, data: &[u8], more: bool) -> bool {
        let Some(pending) = &mut self.pending else {
            return false;
        };
        if pending.base64.len() + data.len() > PENDING_BYTES {
            let id = pending.id;
            self.pending = None;
            return self.forget(id);
        }
        pending.base64.extend_from_slice(data);
        if more {
            return false;
        }
        let Some(Pending { id, cells, base64 }) = self.pending.take() else {
            return false;
        };
        let waiting: usize = self.queue.iter().map(|e| e.base64.len()).sum();
        if waiting + base64.len() > PENDING_BYTES {
            return self.forget(id);
        }
        self.sent += 1;
        let sent = self.sent;
        self.queue.push_back(Encoded { id, sent, base64 });
        let picture = self.kept.remove(&id).and_then(|image| image.picture);
        let shows = picture.is_some();
        self.kept.insert(id, Image { picture, cells, sent });
        shows
    }

    /// Drops an image. Also when what was to replace it cannot be taken:
    /// the old picture must not pass for the new one.
    fn forget(&mut self, id: u32) -> bool {
        self.kept.remove(&id).is_some()
    }

    /// Whether a decoder has to be started. It is then taken to run.
    fn wants_decoder(&mut self) -> bool {
        let wanted = !self.decoding && !self.queue.is_empty();
        self.decoding |= wanted;
        wanted
    }

    /// The next image to decode, past those replaced or deleted since.
    /// `None` ends the decoder.
    fn next_encoded(&mut self) -> Option<Encoded> {
        while let Some(next) = self.queue.pop_front() {
            if self.kept.get(&next.id).is_some_and(|i| i.sent == next.sent) {
                return Some(next);
            }
        }
        self.decoding = false;
        None
    }

    /// Keeps a decoded picture, unless its image was replaced or deleted
    /// meanwhile. Tells whether the screen may look different now.
    fn decoded(&mut self, id: u32, sent: u64, picture: Option<Picture>) -> bool {
        let Some(image) = self.kept.get_mut(&id).filter(|i| i.sent == sent) else {
            return false;
        };
        if picture.is_none() {
            return self.forget(id);
        }
        image.picture = picture;
        self.drop_oldest();
        true
    }

    fn drop_oldest(&mut self) {
        let mut bytes: usize = self.kept.values().map(Image::bytes).sum();
        while bytes > KEPT_BYTES {
            let oldest = self.kept.iter().min_by_key(|(_, image)| image.sent);
            let Some((&id, _)) = oldest else { return };
            bytes -= self.kept.remove(&id).map_or(0, |image| image.bytes());
        }
    }

    /// Whether gf has, or is about to have, the image `piece` belongs to.
    /// Not when it was dropped for newer ones, or when a program between
    /// the shell and the sender (zellij) let only its cells through.
    pub(crate) fn knows(&self, piece: &Piece) -> bool {
        self.kept.contains_key(&piece.id)
    }

    /// The image `piece` belongs to and the cells it is fitted into.
    pub(crate) fn placed(&self, piece: &Piece) -> Option<Placed> {
        let image = self.kept.get(&piece.id)?;
        let (columns, rows) = image.cells?;
        let picture = image.picture.as_ref()?;
        Some(Placed {
            handle: picture.handle.clone(),
            size: iced::Size::new(picture.width as f32, picture.height as f32),
            columns,
            rows,
            piece: piece.clone(),
        })
    }
}

/// Decodes the images waiting in `images` on a thread of its own. Large
/// ones take long, and the thread that reads the shell holds the lock that
/// drawing and typing need.
fn start_decoder<L>(images: &SharedImages, events: &L)
where
    L: EventListener + Clone + Send + 'static,
{
    let decoder = {
        let (images, events) = (images.clone(), events.clone());
        move || {
            while decode_next(&images) {
                events.send_event(Event::Wakeup);
            }
        }
    };
    let started = std::thread::Builder::new()
        .name("terminal images".into())
        .spawn(decoder);
    if started.is_err() {
        // The next image tries again.
        images.lock().decoding = false;
    }
}

/// Decodes one waiting image; `false` when none is left. The lock is not
/// held meanwhile.
fn decode_next(images: &SharedImages) -> bool {
    let Some(Encoded { id, sent, base64 }) = images.lock().next_encoded() else {
        return false;
    };
    let picture = decode(&base64).map(|(width, height, pixels)| Picture {
        handle: Handle::from_rgba(width, height, pixels),
        width,
        height,
    });
    images.lock().decoded(id, sent, picture);
    true
}

/// The pixels of a PNG sent as base64, in RGBA.
fn decode(base64: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let bytes = engine.decode(base64).ok()?;
    let limits = png::Limits { bytes: KEPT_BYTES };
    let mut decoder =
        png::Decoder::new_with_limits(io::Cursor::new(bytes), limits);
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = reader.info().size();
    // The header alone may claim any size: refuse before allocating.
    let pixels = (width as usize).checked_mul(height as usize)?;
    if pixels == 0 || pixels > KEPT_BYTES / 4 {
        return None;
    }
    let mut out = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut out).ok()?;
    out.truncate(frame.buffer_size());
    let rgba = match frame.color_type {
        png::ColorType::Rgba => out,
        png::ColorType::GrayscaleAlpha => out
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Rgb => out
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::Grayscale => {
            out.iter().flat_map(|v| [*v, *v, *v, 255]).collect()
        },
        png::ColorType::Indexed => return None,
    };
    (rgba.len() == pixels * 4).then_some((width, height, rgba))
}

/// A rectangle of cells on screen that shows one part of an image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Piece {
    id: u32,
    /// Where the image's first cell is, or would be if it were on screen.
    pub(crate) line: i32,
    pub(crate) column: i32,
    pub(crate) lines: Range<i32>,
    pub(crate) columns: Range<i32>,
}

/// A piece with the image to draw in it.
#[derive(Debug, Clone)]
pub(crate) struct Placed {
    pub(crate) handle: Handle,
    /// Of the image, in pixels.
    pub(crate) size: iced::Size,
    pub(crate) columns: u16,
    pub(crate) rows: u16,
    pub(crate) piece: Piece,
}

/// The parts of images that `cells` (in reading order) show. Text over an
/// image splits it, so that the image never covers the text.
pub(crate) fn pieces<'a>(
    cells: impl Iterator<Item = (Point, &'a Cell)>,
) -> Vec<Piece> {
    let mut done: Vec<Piece> = Vec::new();
    // Pieces that reached the line above, and those of the current line.
    let mut above: Vec<Piece> = Vec::new();
    let mut current: Vec<Piece> = Vec::new();
    let mut line = i32::MIN;
    // The id, row and column the cell before showed: marks left out
    // continue from it.
    let mut before: Option<(Point, u32, u16, u16)> = None;

    for (point, cell) in cells {
        if cell.c != PLACEHOLDER {
            continue;
        }
        if point.line.0 != line {
            join(&mut done, &mut above, &mut current);
            line = point.line.0;
        }
        let Some((id, row, column)) = shown(point, cell, before) else {
            continue;
        };
        before = Some((point, id, row, column));

        let at = point.column.0 as i32;
        let origin = (line - i32::from(row), at - i32::from(column));
        match current.last_mut() {
            Some(last)
                if last.id == id
                    && (last.line, last.column) == origin
                    && last.columns.end == at =>
            {
                last.columns.end += 1;
            },
            _ => current.push(Piece {
                id,
                line: origin.0,
                column: origin.1,
                lines: line..line + 1,
                columns: at..at + 1,
            }),
        }
    }
    join(&mut done, &mut above, &mut current);
    done.append(&mut above);
    done
}

/// Grows the pieces of the line above by the line just read.
fn join(done: &mut Vec<Piece>, above: &mut Vec<Piece>, current: &mut Vec<Piece>) {
    for piece in current.iter_mut() {
        let same = above.iter().position(|a| {
            (a.id, a.line, a.column, a.lines.end, &a.columns)
                == (piece.id, piece.line, piece.column, piece.lines.start, &piece.columns)
        });
        if let Some(at) = same {
            piece.lines.start = above.swap_remove(at).lines.start;
        }
    }
    done.append(above);
    above.append(current);
}

/// The image, row and column a placeholder cell shows.
fn shown(
    point: Point,
    cell: &Cell,
    before: Option<(Point, u32, u16, u16)>,
) -> Option<(u32, u16, u16)> {
    let mut marks = cell
        .zerowidth()
        .unwrap_or_default()
        .iter()
        .map(|c| marks::number(*c));
    let (row, column, high) = (
        marks.next().flatten(),
        marks.next().flatten(),
        marks.next().flatten(),
    );
    let low = match cell.fg {
        Color::Indexed(n) => u32::from(n),
        Color::Spec(rgb) => u32::from_be_bytes([0, rgb.r, rgb.g, rgb.b]),
        Color::Named(_) => return None,
    };
    // Marks left out continue from the cell to the left, if those given
    // agree with it.
    let next = before
        .filter(|(at, ..)| at.line == point.line && at.column + 1 == point.column)
        .map(|(_, id, row, column)| (id, row, column + 1))
        .filter(|(id, next_row, next_column)| {
            id & 0xFF_FFFF == low
                && high.is_none_or(|high| u32::from(high) == id >> 24)
                && row.is_none_or(|row| row == *next_row)
                && column.is_none_or(|column| column == *next_column)
        });
    Some(next.unwrap_or((
        low | (u32::from(high.unwrap_or(0)) << 24),
        row.unwrap_or(0),
        column.unwrap_or(0),
    )))
}

/// `text` without the cells that show images: they mean nothing elsewhere.
pub(crate) fn without_placeholders(text: String) -> String {
    if !text.contains(PLACEHOLDER) {
        return text;
    }
    let mut out = String::with_capacity(text.len());
    let mut in_cell = false;
    for c in text.chars() {
        in_cell = c == PLACEHOLDER || (in_cell && marks::number(c).is_some());
        if !in_cell {
            out.push(c);
        }
    }
    out
}

const START: &[u8] = b"\x1b_G";

/// Takes graphics commands out of output that comes in pieces of any size.
#[derive(Default)]
struct Splitter {
    in_command: bool,
    command: Vec<u8>,
    too_long: bool,
    /// The last bytes read, when the next one tells what they are: the
    /// start of a command (`ESC`, `ESC _`) or of its end (`ESC`).
    held: &'static [u8],
}

impl Splitter {
    /// Takes the commands out of `buf`, which begins with what was
    /// [`held`](Self::held), and tells how many bytes are left in it.
    fn split(&mut self, buf: &mut [u8], mut on_command: impl FnMut(&[u8])) -> usize {
        self.held = &[];
        let (mut read, mut kept) = (0, 0);
        while read < buf.len() {
            let rest = &buf[read..];
            if !self.in_command {
                let text = memchr::memchr(0x1b, rest).unwrap_or(rest.len());
                let escape = &rest[text..];
                // Any other sequence is text: its `ESC` is passed on.
                let (pass, skip) = if escape.starts_with(START) {
                    self.in_command = true;
                    self.too_long = false;
                    (text, START.len())
                } else if START.starts_with(escape) {
                    self.held = &START[..escape.len()];
                    (text, escape.len())
                } else {
                    (text + 1, 0)
                };
                buf.copy_within(read..read + pass, kept);
                kept += pass;
                read += pass + skip;
                continue;
            }

            let end = memchr::memchr3(0x1b, 0x18, 0x1a, rest);
            let data = &rest[..end.unwrap_or(rest.len())];
            self.too_long |= self.command.len() + data.len() > COMMAND_BYTES;
            if !self.too_long {
                self.command.extend_from_slice(data);
            }
            read += data.len();
            match rest[data.len()..] {
                [] => continue,
                [0x1b] => {
                    self.held = &START[..1];
                    break;
                },
                [0x1b, b'\\', ..] => {
                    read += 2;
                    if !self.too_long {
                        on_command(&self.command);
                    }
                },
                // Another sequence cuts the command off and is text again.
                [0x1b, ..] => {},
                // So do CAN and SUB.
                [_, ..] => read += 1,
            }
            self.in_command = false;
            self.command.clear();
            // One long command must not keep its room for good.
            self.command.shrink_to(64 << 10);
        }
        kept
    }
}

/// A shell's PTY whose output comes without graphics commands; their
/// images go to `images`, and what its program says it does to `status`.
pub(crate) struct GraphicsPty<P, L> {
    pty: P,
    events: L,
    images: SharedImages,
    status: SharedStatus,
    scanner: Scanner,
    splitter: Splitter,
    /// Bytes of commands taken out since alacritty last had its turn.
    swallowed: usize,
}

impl<P, L> GraphicsPty<P, L> {
    pub(crate) fn new(
        pty: P,
        events: L,
        images: SharedImages,
        status: SharedStatus,
    ) -> Self {
        Self {
            pty,
            events,
            images,
            status,
            scanner: Scanner::default(),
            splitter: Splitter::default(),
            swallowed: 0,
        }
    }
}

impl<P, L> Read for GraphicsPty<P, L>
where
    P: EventedReadWrite,
    L: EventListener + Clone + Send + 'static,
{
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            // "Nothing to read now" makes alacritty let go of the terminal;
            // what is left wakes it again.
            if self.swallowed >= SWALLOWED_BYTES {
                self.swallowed = 0;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let held = self.splitter.held;
            if buf.len() <= held.len() {
                return Ok(0);
            }
            let got = match self.pty.reader().read(&mut buf[held.len()..]) {
                Ok(got) if got > 0 => got,
                caught_up => {
                    self.swallowed = 0;
                    return caught_up;
                },
            };
            buf[..held.len()].copy_from_slice(held);

            let images = &self.images;
            let mut changed = false;
            let read = held.len() + got;
            let kept = self.splitter.split(&mut buf[..read], |command| {
                changed |= images.lock().command(command);
            });
            self.swallowed += read - kept;
            if images.lock().wants_decoder() {
                start_decoder(images, &self.events);
            }
            // alacritty asks for a redraw only when there is text to read.
            if changed {
                self.events.send_event(Event::Wakeup);
            }
            // No text is not the end of the output, which 0 would say.
            if kept > 0 {
                // alacritty wakes the app after this text, reports or not.
                let status = &self.status;
                self.scanner
                    .read(&buf[..kept], |report| status.take(report));
                return Ok(kept);
            }
        }
    }
}

impl<P, L> EventedReadWrite for GraphicsPty<P, L>
where
    P: EventedReadWrite,
    L: EventListener + Clone + Send + 'static,
{
    type Reader = Self;
    type Writer = P::Writer;

    unsafe fn register(
        &mut self,
        poll: &Arc<Poller>,
        interest: PollEvent,
        mode: PollMode,
    ) -> io::Result<()> {
        // SAFETY: the caller keeps `self`, which owns the PTY, alive for as
        // long as it is registered.
        unsafe { self.pty.register(poll, interest, mode) }
    }

    fn reregister(
        &mut self,
        poll: &Arc<Poller>,
        interest: PollEvent,
        mode: PollMode,
    ) -> io::Result<()> {
        self.pty.reregister(poll, interest, mode)
    }

    fn deregister(&mut self, poll: &Arc<Poller>) -> io::Result<()> {
        self.pty.deregister(poll)
    }

    fn reader(&mut self) -> &mut Self {
        self
    }

    fn writer(&mut self) -> &mut P::Writer {
        self.pty.writer()
    }
}

impl<P, L> EventedPty for GraphicsPty<P, L>
where
    P: EventedPty,
    L: EventListener + Clone + Send + 'static,
{
    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

impl<P: OnResize, L> OnResize for GraphicsPty<P, L> {
    fn on_resize(&mut self, size: WindowSize) {
        self.pty.on_resize(size);
    }
}

#[cfg(test)]
mod tests;

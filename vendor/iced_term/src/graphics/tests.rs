use super::*;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::vte::ansi::{NamedColor, Rgb};

fn png(width: u32, height: u32, color: png::ColorType) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, width, height);
    encoder.set_color(color);
    let mut writer = encoder.write_header().unwrap();
    let bytes = width as usize * height as usize * color.samples();
    writer.write_image_data(&vec![200; bytes]).unwrap();
    drop(writer);
    out
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The commands Claude Code 2.1.358 sends for a thumbnail.
fn thumbnail(id: u32, width: u32, height: u32) -> Vec<String> {
    let data = base64(&png(width, height, png::ColorType::Rgba));
    let (first, rest) = data.split_at(data.len() / 2 / 4 * 4);
    vec![
        format!("a=T,U=1,q=2,f=100,i={id},c=4,r=2,p=1,m=1;{first}"),
        format!("m=0,q=2;{rest}"),
    ]
}

fn send(images: &SharedImages, commands: &[String]) {
    for command in commands {
        images.lock().command(command.as_bytes());
    }
}

/// Runs the decoder here until nothing waits.
fn decode_all(images: &SharedImages) {
    if images.lock().wants_decoder() {
        while decode_next(images) {}
    }
}

/// The width of the picture kept for `id`.
fn width(images: &SharedImages, id: u32) -> Option<u32> {
    let images = images.lock();
    Some(images.kept.get(&id)?.picture.as_ref()?.width)
}

fn split_by(size: usize, output: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut splitter = Splitter::default();
    let (mut text, mut commands) = (Vec::new(), Vec::new());
    for chunk in output.chunks(size) {
        let mut buf = [splitter.held, chunk].concat();
        let kept = splitter.split(&mut buf, |c| commands.push(c.to_vec()));
        text.extend_from_slice(&buf[..kept]);
    }
    (text, commands)
}

#[test]
fn commands_leave_the_output_wherever_reads_cut_it() {
    let output = b"\x1b[1mone\x1b_Ga=T;AAAA\x1b\\two\x1b_Gm=0;BB\x1b\\\x1b_other\x1b\\\x1b[0m\xed\x95\x9c";
    for size in 1..=output.len() {
        let (text, commands) = split_by(size, output);
        assert_eq!(
            text, b"\x1b[1monetwo\x1b_other\x1b\\\x1b[0m\xed\x95\x9c",
            "reads of {size}"
        );
        assert_eq!(commands, [&b"a=T;AAAA"[..], b"m=0;BB"], "reads of {size}");
    }
}

#[test]
fn a_command_cut_off_by_another_sequence_is_dropped() {
    for size in 1..12 {
        let (text, commands) = split_by(size, b"a\x1b_Gi=1;AA\x1b[0mb\x1b_Gi=2\x18c");
        assert_eq!(text, b"a\x1b[0mbc", "reads of {size}");
        assert!(commands.is_empty());
    }
}

#[test]
fn a_command_without_an_end_takes_no_more_than_its_limit() {
    let mut splitter = Splitter::default();
    splitter.split(&mut START.to_vec(), |_| {});
    for _ in 0..40 {
        splitter.split(&mut vec![b'A'; 100_000], |_| {});
    }
    assert!(splitter.command.len() <= COMMAND_BYTES);
    let mut end = b"\x1b\\text".to_vec();
    let kept = splitter.split(&mut end, |_| panic!("too long to follow"));
    assert_eq!(&end[..kept], b"text");
}

#[test]
fn an_image_sent_in_parts_is_kept_until_deleted() {
    let images = SharedImages::default();
    let parts = thumbnail(129, 8, 4);
    send(&images, &parts[..1]);
    assert!(images.lock().kept.is_empty());
    send(&images, &parts[1..]);
    assert_eq!(width(&images, 129), None, "left to the decoder");
    decode_all(&images);
    assert_eq!(width(&images, 129), Some(8));

    let mut images = images.lock();
    assert_eq!(images.kept[&129].cells, Some((4, 2)));
    assert!(!images.command(b"a=p,U=1,q=2,i=129,c=4,r=2,p=1"));
    assert!(images.command(b"a=p,U=1,q=2,i=129,c=8,r=4,p=1"));
    assert_eq!(images.kept[&129].cells, Some((8, 4)));
    assert!(!images.command(b"a=d,d=a,q=2"));
    assert!(images.command(b"a=d,d=i,i=129,q=2"));
    assert_eq!(images.kept[&129].cells, None);
    assert!(images.command(b"a=d,d=I,i=129,q=2"));
    assert!(images.kept.is_empty());
}

#[test]
fn an_image_sent_again_shows_the_old_picture_until_decoded() {
    let images = SharedImages::default();
    send(&images, &thumbnail(1, 8, 4));
    decode_all(&images);
    send(&images, &thumbnail(1, 16, 8));
    assert_eq!(width(&images, 1), Some(8));
    decode_all(&images);
    assert_eq!(width(&images, 1), Some(16));
}

#[test]
fn a_picture_decoded_too_late_is_dropped() {
    let images = SharedImages::default();
    send(&images, &thumbnail(1, 8, 4));
    let late = images.lock().next_encoded().expect("waiting");
    let picture = || {
        Some(Picture { handle: Handle::from_rgba(1, 1, vec![0; 4]), width: 1, height: 1 })
    };
    send(&images, &thumbnail(1, 16, 8));
    assert!(!images.lock().decoded(late.id, late.sent, picture()));
    decode_all(&images);
    assert_eq!(width(&images, 1), Some(16));
    assert!(images.lock().command(b"a=d,d=I,i=1"));
    assert!(!images.lock().decoded(late.id, late.sent, picture()));
    assert!(images.lock().kept.is_empty());
}

#[test]
fn images_wait_only_up_to_a_limit() {
    let images = SharedImages::default();
    let data = "A".repeat(COMMAND_BYTES);
    for id in 1..=40 {
        send(&images, &[format!("a=T,U=1,f=100,i={id},c=1,r=1;{data}")]);
    }
    let waiting: usize = images.lock().queue.iter().map(|e| e.base64.len()).sum();
    assert_eq!(waiting, PENDING_BYTES);
    assert!(!images.lock().kept.contains_key(&40));
}

#[test]
fn what_cannot_be_taken_replaces_the_old_image_with_nothing() {
    let path = base64(b"/etc/hosts");
    for command in [
        format!("a=T,U=1,f=100,t=f,i=1,c=1,r=1;{path}"),
        format!("a=T,U=1,f=100,t=t,i=1,c=1,r=1;{path}"),
        format!("a=T,U=1,f=100,t=s,i=1,c=1,r=1;{path}"),
        "a=T,U=1,f=100,o=z,i=1,c=1,r=1;AAAA".into(),
        "a=T,U=1,f=24,s=1,v=1,i=1,c=1,r=1;AAAA".into(),
        "a=T,U=1,f=100,i=1,c=1,r=1;AAAA".into(),
        "a=T,U=1,f=100,i=1,c=1,r=1;***".into(),
    ] {
        let images = SharedImages::default();
        send(&images, &thumbnail(1, 8, 4));
        decode_all(&images);
        send(&images, &[command.clone()]);
        decode_all(&images);
        assert!(images.lock().kept.is_empty(), "{command}");
    }
}

#[test]
fn commands_that_name_no_image_change_nothing() {
    let images = SharedImages::default();
    send(&images, &thumbnail(1, 8, 4));
    decode_all(&images);
    for command in ["a=q,i=1,s=1,v=1,f=24;AAAA", "m=0;AAAA", ";", "", "a=d"] {
        assert!(!images.lock().command(command.as_bytes()), "{command}");
        assert_eq!(width(&images, 1), Some(8), "{command}");
    }
}

#[test]
fn every_kind_of_png_becomes_rgba() {
    use png::ColorType::{Grayscale, GrayscaleAlpha, Rgb, Rgba};
    for color in [Grayscale, GrayscaleAlpha, Rgb, Rgba] {
        let (width, height, pixels) =
            decode(base64(&png(3, 2, color)).as_bytes()).expect("a valid PNG");
        assert_eq!((width, height, pixels.len()), (3, 2, 24), "{color:?}");
        assert_eq!(pixels[..3], [200; 3], "{color:?}");
    }
}

#[test]
fn a_png_that_claims_a_huge_size_is_refused() {
    let mut bytes = png(1, 1, png::ColorType::Rgba);
    // IHDR's width and height; its CRC no longer fits either, so check the
    // size on a real one too.
    bytes[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
    assert!(decode(base64(&bytes).as_bytes()).is_none());
    let wide = png(KEPT_BYTES as u32 / 4 + 1, 1, png::ColorType::Grayscale);
    assert!(decode(base64(&wide).as_bytes()).is_none());
}

#[test]
fn the_oldest_images_make_room() {
    let images = SharedImages::default();
    // 16 MB each: four fit.
    for id in 1..=5 {
        send(&images, &thumbnail(id, 2048, 2048));
        decode_all(&images);
    }
    let mut ids: Vec<u32> = images.lock().kept.keys().copied().collect();
    ids.sort_unstable();
    assert_eq!(ids, [2, 3, 4, 5]);
}

fn cell(id: u8, marks: &[usize]) -> Cell {
    let mut cell = Cell {
        c: PLACEHOLDER,
        fg: Color::Indexed(id),
        ..Cell::default()
    };
    for mark in marks {
        cell.push_zerowidth(marks::MARKS[*mark]);
    }
    cell
}

fn at(line: i32, column: usize) -> Point {
    Point::new(Line(line), Column(column))
}

fn found(cells: &[(Point, Cell)]) -> Vec<Piece> {
    pieces(cells.iter().map(|(point, cell)| (*point, cell)))
}

#[test]
fn an_image_scrolled_half_out_is_one_piece() {
    // Rows 1 and 2 of an image whose first row is above the screen.
    let cells: Vec<_> = (0..2)
        .flat_map(|line| {
            (0..3).map(move |c| (at(line, 5 + c), cell(7, &[line as usize + 1, c])))
        })
        .collect();
    assert_eq!(
        found(&cells),
        [Piece { id: 7, line: -1, column: 5, lines: 0..2, columns: 5..8 }]
    );
}

#[test]
fn text_over_an_image_is_left_uncovered() {
    let cells: Vec<_> = (0..3)
        .flat_map(|line| {
            (0..4).map(move |c| (at(line, c), cell(7, &[line as usize, c])))
        })
        .filter(|(point, _)| *point != at(1, 2))
        .collect();
    let pieces = found(&cells);
    let covers = |line: i32, column: i32| {
        pieces
            .iter()
            .filter(|p| p.lines.contains(&line) && p.columns.contains(&column))
            .count()
    };
    for line in 0..3 {
        for column in 0..4 {
            let expected = usize::from((line, column) != (1, 2));
            assert_eq!(covers(line, column), expected, "{line},{column}");
        }
    }
}

#[test]
fn marks_left_out_continue_from_the_cell_before() {
    let cells = [
        (at(0, 0), cell(7, &[1, 0])),
        (at(0, 1), cell(7, &[1])),
        (at(0, 2), cell(7, &[])),
        // Another image starts over.
        (at(0, 3), cell(8, &[])),
    ];
    assert_eq!(
        found(&cells),
        [
            Piece { id: 7, line: -1, column: 0, lines: 0..1, columns: 0..3 },
            Piece { id: 8, line: 0, column: 3, lines: 0..1, columns: 3..4 },
        ]
    );
}

#[test]
fn the_high_part_of_an_id_continues_from_the_cell_before() {
    let rgb = Color::Spec(Rgb { r: 1, g: 2, b: 3 });
    let high = |marks: &[usize]| Cell { fg: rgb, ..cell(0, marks) };
    let id = 0x04_01_02_03;
    for rest in [&[][..], &[2], &[2, 1]] {
        let cells = [(at(0, 0), high(&[2, 0, 4])), (at(0, 1), high(rest))];
        let whole = Piece { id, line: -2, column: 0, lines: 0..1, columns: 0..2 };
        assert_eq!(found(&cells), [whole], "marks {rest:?}");
    }
    // A cell that shows another part does not continue it.
    let cells = [(at(0, 0), high(&[2, 0, 4])), (at(0, 1), high(&[2, 5]))];
    assert_eq!(found(&cells)[1].id, 0x01_02_03);
}

#[test]
fn the_id_is_the_colour_and_the_third_mark() {
    let id = |fg, marks: &[usize]| {
        let mut cell = cell(0, marks);
        cell.fg = fg;
        shown(at(0, 0), &cell, None).map(|(id, ..)| id)
    };
    let rgb = Color::Spec(Rgb { r: 1, g: 2, b: 3 });
    assert_eq!(id(Color::Indexed(129), &[0, 0]), Some(129));
    assert_eq!(id(rgb, &[0, 0]), Some(0x01_02_03));
    assert_eq!(id(rgb, &[0, 0, 4]), Some(0x04_01_02_03));
    assert_eq!(id(Color::Named(NamedColor::Foreground), &[0, 0]), None);
}

#[test]
fn copied_text_has_no_image_cells() {
    let marks = [marks::MARKS[0], marks::MARKS[1]];
    let text = format!("a{PLACEHOLDER}{}{}b e\u{301}\n", marks[0], marks[1]);
    assert_eq!(without_placeholders(text), "ab e\u{301}\n");
}

/// Output that never ends, a line of text after every image.
struct Endless {
    output: Vec<u8>,
    given: usize,
}

#[derive(Clone)]
struct Unheard;

impl EventListener for Unheard {}

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        for byte in buf.iter_mut() {
            *byte = self.output[self.given % self.output.len()];
            self.given += 1;
        }
        Ok(buf.len())
    }
}

impl EventedReadWrite for Endless {
    type Reader = Self;
    type Writer = io::Sink;

    unsafe fn register(
        &mut self,
        _: &Arc<Poller>,
        _: PollEvent,
        _: PollMode,
    ) -> io::Result<()> {
        unreachable!("only read from")
    }

    fn reregister(&mut self, _: &Arc<Poller>, _: PollEvent, _: PollMode) -> io::Result<()> {
        unreachable!("only read from")
    }

    fn deregister(&mut self, _: &Arc<Poller>) -> io::Result<()> {
        unreachable!("only read from")
    }

    fn reader(&mut self) -> &mut Self {
        self
    }

    fn writer(&mut self) -> &mut io::Sink {
        unreachable!("only read from")
    }
}

#[test]
fn a_stream_of_images_and_text_lets_go_of_the_terminal() {
    let frame = format!("\x1b_Ga=T,f=24,i=1;{}\x1b\\text", "A".repeat(4096));
    let pty = Endless { output: frame.into_bytes(), given: 0 };
    let mut pty = GraphicsPty::new(
        pty,
        Unheard,
        SharedImages::default(),
        SharedStatus::default(),
    );
    let mut buf = [0; 1024];
    for _ in 0..3 {
        let before = pty.pty.given;
        let mut text = 0;
        let error = loop {
            match pty.read(&mut buf) {
                Ok(read) => text += read,
                Err(error) => break error,
            }
        };
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(text > 0);
        let read = pty.pty.given - before;
        assert!(read <= SWALLOWED_BYTES + text + 2 * buf.len(), "{read}");
    }
}

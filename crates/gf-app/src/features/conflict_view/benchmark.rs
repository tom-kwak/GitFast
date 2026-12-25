//! Headless timing of a long conflicted file: drawing, scrolling, typing.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Instant;

use iced::advanced::renderer::{self, Headless};
use iced::futures::executor::block_on;
use iced::{Pixels, Renderer, Size, Theme, mouse};
use iced_test::runtime::UserInterface;

use super::*;

const LINES: usize = 40_000;

/// A file of [`LINES`] lines with a conflict every `every` lines.
fn long(every: usize) -> State {
    let mut texts = [String::new(), String::new(), String::new()];
    let mut merged = String::new();
    for i in 0..LINES {
        if i % every == 5 {
            for (text, side) in texts.iter_mut().zip(["base", "ours", "theirs"]) {
                let _ = writeln!(text, "    let value_{i} = {side}({i}, \"some text\");");
            }
            let _ = write!(
                merged,
                "<<<<<<< HEAD\n    let value_{i} = ours({i}, \"some text\");\n=======\n    \
                 let value_{i} = theirs({i}, \"some text\");\n>>>>>>> topic\n"
            );
        } else {
            let line = format!("    call_{i}(first, second, \"a line of code {i}\");\n");
            texts.iter_mut().for_each(|text| text.push_str(&line));
            merged.push_str(&line);
        }
    }
    let file = draft::tests::prepared(&merged, texts.each_ref().map(|t| Some(t.as_str())));
    let mut state = State::loading("x.txt".into());
    let start = Instant::now();
    state.loaded(Ok(Arc::new(file)));
    eprintln!("open: {} us", start.elapsed().as_micros());
    state
}

#[test]
#[ignore = "manual performance benchmark"]
fn bench_long_conflict() {
    let t = crate::theme::preset("dark");
    let mut renderer = block_on(<Renderer as Headless>::new(
        crate::platform::mono_font(),
        Pixels(14.0),
        Some("tiny-skia"),
    ))
    .expect("headless renderer");
    let drafts = HashMap::new();
    for every in [4000, 40] {
        let mut state = long(every);
        let _ = state.update(Message::Resized(Size::new(1300.0, 700.0)), &t);
        let _ = state.reveal(&t);
        let mut cache = iced_test::runtime::user_interface::Cache::default();
        let mut run = |name: &str, state: &mut State, message: &dyn Fn(usize) -> Message| {
            let (mut updates, mut draws) = (Vec::new(), Vec::new());
            for i in 0..60 {
                let start = Instant::now();
                let _ = state.update(message(i), &t);
                updates.push(start.elapsed().as_micros());
                let start = Instant::now();
                let around = Files {
                    left: &[],
                    drafts: &drafts,
                    completed: &[],
                    undoable: None,
                    steps: [false; 2],
                };
                let mut ui = UserInterface::build(
                    state.view(&t, around, None, None),
                    Size::new(1600.0, 820.0),
                    std::mem::take(&mut cache),
                    &mut renderer,
                );
                ui.draw(
                    &mut renderer,
                    &Theme::Dark,
                    &renderer::Style::default(),
                    mouse::Cursor::Unavailable,
                );
                cache = ui.into_cache();
                draws.push(start.elapsed().as_micros());
            }
            for times in [&mut updates, &mut draws] {
                times.sort_unstable();
            }
            eprintln!(
                "{} conflicts · {name}: update {} us (max {}) · view and draw {} us (max {})",
                state.draft.len(),
                updates[30],
                updates[59],
                draws[30],
                draws[59],
            );
        };
        run("scroll", &mut state, &|_| Message::Wheel(1, 0.0, -400.0));
        run("type", &mut state, &|_| {
            Message::Act(Action::Type("x".into()))
        });
        run("new line", &mut state, &|_| Message::Act(Action::Enter));
        run("accept", &mut state, &|i| Message::Accept(i, Side::Ours));
        run("undo", &mut state, &|_| Message::UndoLast);
    }
}

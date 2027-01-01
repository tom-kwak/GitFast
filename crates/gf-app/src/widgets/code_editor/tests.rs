use iced_test::Simulator;
use iced_test::simulator::press_key;

use super::*;
use crate::theme::preset;

const LINE: f32 = 20.0;
const ID: &str = "code-editor-test";

#[derive(Debug, Clone)]
enum Said {
    Input(Input),
    Key,
}

type Shown<'a> = Simulator<'a, Said, Theme, iced::Renderer>;

/// An editor whose Enter is its owner's own message.
fn show<'a>(buffer: &'a Buffer, tokens: &'a Tokens) -> Shown<'a> {
    let editor = CodeEditor::new(
        buffer,
        ID,
        Path::new("a.rs"),
        tokens,
        LINE,
        Size::new(400.0, 200.0),
        Said::Input,
        |press| match press.key.as_ref() {
            keyboard::Key::Named(keyboard::key::Named::Enter) => Some(Binding::Custom(Said::Key)),
            _ => Binding::from_key_press(press),
        },
    );
    iced_test::simulator(editor)
}

fn press(ui: &mut Shown<'_>, x: f32, line: u8) {
    let at = Point::new(x, f32::from(line) * LINE + LINE / 2.0);
    ui.point_at(at);
    let button = mouse::Button::Left;
    let _ = ui.simulate([
        Event::Mouse(mouse::Event::CursorMoved { position: at }),
        Event::Mouse(mouse::Event::ButtonPressed(button)),
        Event::Mouse(mouse::Event::ButtonReleased(button)),
    ]);
}

fn presses(said: &[Said]) -> Vec<(usize, usize, Unit)> {
    said.iter()
        .filter_map(|said| match said {
            Said::Input(Input::Press { at, unit, .. }) => Some((at.line, at.column, *unit)),
            _ => None,
        })
        .collect()
}

fn pasted(said: &[Said]) -> Vec<String> {
    said.iter()
        .filter_map(|said| match said {
            Said::Input(Input::Act(Action::Edit(Edit::Paste(text)))) => Some(text.to_string()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_press_lands_on_the_nearest_place_and_a_second_one_takes_the_word() {
    let buffer = Buffer::new("one\n한글 둘\n");
    let tokens = preset("default");
    let mut ui = show(&buffer, &tokens);
    press(&mut ui, 390.0, 1);
    press(&mut ui, 390.0, 1);
    press(&mut ui, 1.0, 0);
    // Below the text is the last line.
    press(&mut ui, 1.0, 8);
    let said: Vec<_> = ui.into_messages().collect();
    let end = "한글 둘".len();
    assert_eq!(
        presses(&said),
        vec![
            (1, end, Unit::Letter),
            (1, end, Unit::Word),
            (0, 0, Unit::Letter),
            (2, 0, Unit::Letter),
        ]
    );
}

#[test]
fn keys_and_composed_text_are_taken_only_with_the_keys_here() {
    let buffer = Buffer::new("one\n");
    let tokens = preset("default");
    let mut ui = show(&buffer, &tokens);
    let enter = || press_key(keyboard::Key::Named(keyboard::key::Named::Enter), None);
    let commit = || Event::InputMethod(input_method::Event::Commit("한".into()));
    let _ = ui.simulate([enter(), commit()]);
    press(&mut ui, 1.0, 0);
    let composing = input_method::Event::Preedit("하".into(), None);
    let _ = ui.simulate([Event::InputMethod(composing)]);
    let _ = ui
        .snapshot(&Theme::Light)
        .expect("drawn with the text composed");
    let _ = ui.simulate([commit(), enter()]);
    let said: Vec<_> = ui.into_messages().collect();
    assert_eq!(pasted(&said), vec!["한".to_owned()]);
    assert_eq!(said.iter().filter(|s| matches!(s, Said::Key)).count(), 1);
}

#[test]
fn letters_of_other_scripts_have_a_width() {
    let text = "日本語 中文 한글 🙂";
    let buffer = Buffer::new(text);
    let tokens = preset("default");
    let mut ui = show(&buffer, &tokens);
    press(&mut ui, 390.0, 0);
    let said: Vec<_> = ui.into_messages().collect();
    assert_eq!(presses(&said), vec![(0, text.len(), Unit::Letter)]);

    let editor: CodeEditor<'_, Said> = CodeEditor::new(
        &buffer,
        ID,
        Path::new("a.rs"),
        &tokens,
        LINE,
        Size::new(400.0, 200.0),
        Said::Input,
        Binding::from_key_press,
    );
    let shaped = editor.shape(text.to_owned(), Colors::new());
    let mut last = 0.0;
    for (at, letter) in text.char_indices() {
        let x = shaped.x(at + letter.len_utf8());
        assert!(x.is_finite() && x > last, "{letter}: {x} after {last}");
        last = x;
    }
}

#[test]
fn only_the_lines_in_view_are_taken_up() {
    let buffer = Buffer::new(&"line\n".repeat(1_000));
    let tokens = preset("default");
    let editor: CodeEditor<'_, Said> = CodeEditor::new(
        &buffer,
        ID,
        Path::new("a.rs"),
        &tokens,
        LINE,
        Size::new(400.0, 20_020.0),
        Said::Input,
        Binding::from_key_press,
    );
    let bounds = Rectangle::new(Point::new(0.0, -1_000.0), Size::new(400.0, 20_020.0));
    let view = Rectangle::new(Point::ORIGIN, Size::new(400.0, 100.0));
    assert_eq!(editor.visible(bounds, &view), 50..56);
}

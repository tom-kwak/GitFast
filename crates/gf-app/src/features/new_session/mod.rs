//! The "New Session" window: which agent starts in a worktree, and with
//! which role. Two dropdowns, the instructions of the role under them, and
//! the field to write one in.
//!
//! Its controls are buttons but for the two it types into, so the window
//! keeps the keyboard's place itself: ⇥ walks them, ↑/↓ pick in the
//! dropdowns, Space opens or presses, Enter starts.

use std::path::PathBuf;

use gf_agent::role::{self, Role};
use iced::widget::{Column, button, column, container, row, space, text_editor, text_input};
use iced::{Element, Length, Padding};

use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, mono};

pub const INSTRUCTIONS_ID: &str = "gf-new-session-instructions";
pub const NAME_ID: &str = "gf-new-session-name";

/// Widest the window gets, as a dialog does.
const MAX_WIDTH: f32 = 640.0;
/// Rows of instructions shown before they scroll.
const PREVIEW_ROWS: f32 = 8.0;

/// An agent the window offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub key: &'static str,
    pub name: &'static str,
    /// Why it cannot be started.
    pub unavailable: Option<&'static str>,
    /// What to know of one that can.
    pub note: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    None,
    Saved(String),
    /// Written here, for this session.
    Written,
}

/// The controls, in the order ⇥ walks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Agent,
    Role,
    Instructions,
    Keep,
    Name,
    Manage,
    Cancel,
    Start,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Space,
    Enter,
    Next,
    Back,
    Escape,
    /// ⌘⏎.
    Start,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Opens or closes the list of [`Control::Agent`] or [`Control::Role`].
    Toggle(Control),
    CloseList,
    Agent(&'static str),
    Role(Choice),
    Instructions(text_editor::Action),
    Keep,
    Name(String),
    Key(Key),
    Start,
    /// Start as with no role, after it could not be prepared.
    StartWithout,
    ManageRoles,
    Cancel,
}

/// The role to start with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    Saved(Role),
    /// Written for this session; saved under `keep` too.
    Written {
        instructions: String,
        keep: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    Start {
        key: &'static str,
        role: Option<Chosen>,
    },
    ManageRoles,
    Close,
    /// Give the keyboard to the field with this id, or take it from the
    /// fields (`None`).
    Focus(Option<&'static str>),
}

#[derive(Debug)]
pub struct State {
    /// The worktree.
    pub path: PathBuf,
    /// Its branch or folder.
    place: String,
    agents: Vec<Agent>,
    agent: Option<&'static str>,
    roles: Vec<Role>,
    choice: Choice,
    /// The open dropdown and the row the keys are on.
    open: Option<(Control, usize)>,
    focus: Control,
    instructions: text_editor::Content,
    keep: bool,
    name: String,
    /// Its files are being written: nothing can be changed.
    busy: bool,
    /// Why they were not.
    failed: Option<String>,
}

impl State {
    /// `last` is the agent the user started last.
    pub fn new(
        path: PathBuf,
        place: String,
        agents: Vec<Agent>,
        roles: Vec<Role>,
        last: Option<&str>,
    ) -> Self {
        let mut state = Self {
            path,
            place,
            agents: Vec::new(),
            agent: None,
            roles,
            choice: Choice::None,
            open: None,
            focus: Control::Agent,
            instructions: text_editor::Content::new(),
            keep: false,
            name: String::new(),
            busy: false,
            failed: None,
        };
        state.agent = agents
            .iter()
            .filter(|a| a.unavailable.is_none())
            .find(|a| Some(a.key) == last)
            .map(|a| a.key);
        state.set_agents(agents);
        state
    }

    /// The agents as they are now: the one picked stays while it can be
    /// started.
    pub fn set_agents(&mut self, agents: Vec<Agent>) {
        self.agents = agents;
        let able = |a: &&Agent| a.unavailable.is_none();
        if !self
            .agents
            .iter()
            .filter(able)
            .any(|a| Some(a.key) == self.agent)
        {
            // One with nothing to note comes before the others.
            let first = self.agents.iter().filter(able);
            self.agent = first.min_by_key(|a| a.note.is_some()).map(|a| a.key);
        }
    }

    /// The roles as they are now; one that was deleted is no role.
    pub fn set_roles(&mut self, roles: Vec<Role>) {
        self.roles = roles;
        if let Choice::Saved(id) = &self.choice
            && !self.roles.iter().any(|r| r.id == *id)
        {
            self.choice = Choice::None;
        }
    }

    /// The agent it would start.
    pub fn agent(&self) -> Option<&'static str> {
        self.agent
    }

    /// The role could not be prepared: says why and offers to start without.
    pub fn fail(&mut self, why: String) {
        self.busy = false;
        self.failed = Some(why);
    }

    fn saved(&self) -> Option<&Role> {
        match &self.choice {
            Choice::Saved(id) => self.roles.iter().find(|r| r.id == *id),
            _ => None,
        }
    }

    /// Why Start does nothing just now.
    pub fn blocked(&self) -> Option<String> {
        if self.agent.is_none() {
            return Some("No agent is installed: Manage roles… opens Settings → AGENTS".into());
        }
        if self.choice != Choice::Written {
            return None;
        }
        role::check_instructions(&self.instructions.text())
            .and_then(|()| {
                if self.keep {
                    role::check_name(&self.name, None, &self.roles)
                } else {
                    Ok(())
                }
            })
            .err()
    }

    /// What Start starts; `None` while something is missing.
    fn start(&self) -> Option<Output> {
        if self.busy || self.blocked().is_some() {
            return None;
        }
        let role = match &self.choice {
            Choice::None => None,
            Choice::Saved(_) => Some(Chosen::Saved(self.saved()?.clone())),
            Choice::Written => Some(Chosen::Written {
                instructions: self.instructions.text().trim().to_owned(),
                keep: self.keep.then(|| self.name.trim().to_owned()),
            }),
        };
        Some(Output::Start {
            key: self.agent?,
            role,
        })
    }

    /// Waits for the files of the role.
    pub fn wait(&mut self) {
        self.busy = true;
        self.failed = None;
        self.open = None;
    }

    /// The rows of the dropdown of `control`, and the one picked now.
    fn rows(&self, control: Control) -> (Vec<Message>, usize) {
        if control == Control::Agent {
            let able: Vec<_> = self
                .agents
                .iter()
                .filter(|a| a.unavailable.is_none())
                .collect();
            let picked = able.iter().position(|a| Some(a.key) == self.agent);
            let rows = able.iter().map(|a| Message::Agent(a.key)).collect();
            (rows, picked.unwrap_or_default())
        } else {
            let choices = self.choices();
            let picked = choices.iter().position(|c| *c == self.choice);
            let rows = choices.into_iter().map(Message::Role).collect();
            (rows, picked.unwrap_or_default())
        }
    }

    fn choices(&self) -> Vec<Choice> {
        let saved = self.roles.iter().map(|r| Choice::Saved(r.id.clone()));
        std::iter::once(Choice::None)
            .chain(saved)
            .chain([Choice::Written])
            .collect()
    }

    /// The controls on screen, in the order ⇥ walks them.
    fn controls(&self) -> Vec<Control> {
        let written = self.choice == Choice::Written;
        [
            Some(Control::Agent),
            Some(Control::Role),
            written.then_some(Control::Instructions),
            written.then_some(Control::Keep),
            (written && self.keep).then_some(Control::Name),
            Some(Control::Manage),
            Some(Control::Cancel),
            Some(Control::Start),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    /// The field that has the keyboard: the keys are there, whatever they
    /// were on before it was clicked.
    pub fn focused(&mut self, field: Control) {
        self.focus = field;
    }

    /// Whether the dropdown of the keys is open.
    pub fn list_is_open(&self) -> bool {
        self.open.is_some()
    }

    fn focus_on(&mut self, control: Control) -> Option<Output> {
        self.focus = control;
        Some(Output::Focus(match control {
            Control::Instructions => Some(INSTRUCTIONS_ID),
            Control::Name => Some(NAME_ID),
            _ => None,
        }))
    }

    pub fn update(&mut self, message: Message) -> Option<Output> {
        if self.busy && !matches!(message, Message::Cancel | Message::Key(Key::Escape)) {
            return None;
        }
        match message {
            Message::Toggle(control) => {
                let open = self.open.is_some_and(|(c, _)| c == control);
                self.open = (!open).then(|| (control, self.rows(control).1));
                self.focus_on(control)
            }
            Message::CloseList => {
                self.open = None;
                None
            }
            Message::Agent(key) => {
                self.agent = Some(key);
                self.open = None;
                self.failed = None;
                self.focus_on(Control::Agent)
            }
            Message::Role(choice) => {
                let written = choice == Choice::Written && self.choice != choice;
                self.choice = choice;
                self.open = None;
                self.failed = None;
                self.focus_on(if written {
                    Control::Instructions
                } else {
                    Control::Role
                })
            }
            Message::Instructions(action) => {
                if action.is_edit() {
                    self.failed = None;
                }
                self.instructions.perform(action);
                self.focus = Control::Instructions;
                None
            }
            Message::Keep => {
                self.keep = !self.keep;
                self.focus_on(if self.keep {
                    Control::Name
                } else {
                    Control::Keep
                })
            }
            Message::Name(name) => {
                self.name = name;
                self.focus = Control::Name;
                None
            }
            Message::Key(key) => self.key(key),
            Message::Start => self.start(),
            Message::StartWithout => self.agent.map(|key| Output::Start { key, role: None }),
            Message::ManageRoles => Some(Output::ManageRoles),
            Message::Cancel => Some(Output::Close),
        }
    }

    fn key(&mut self, key: Key) -> Option<Output> {
        if let Some((control, at)) = self.open {
            let (rows, _) = self.rows(control);
            return match key {
                Key::Up => {
                    self.open = Some((control, at.saturating_sub(1)));
                    None
                }
                Key::Down => {
                    self.open = Some((control, (at + 1).min(rows.len().saturating_sub(1))));
                    None
                }
                Key::Enter | Key::Space => {
                    self.open = None;
                    rows.into_iter().nth(at).and_then(|row| self.update(row))
                }
                Key::Escape => {
                    self.open = None;
                    None
                }
                Key::Next | Key::Back => {
                    self.open = None;
                    self.key(key)
                }
                Key::Start => {
                    self.open = None;
                    self.start()
                }
            };
        }
        match key {
            Key::Escape => Some(Output::Close),
            Key::Start => self.start(),
            Key::Next | Key::Back => {
                let controls = self.controls();
                let at = controls.iter().position(|c| *c == self.focus).unwrap_or(0);
                let step = if key == Key::Next {
                    1
                } else {
                    controls.len() - 1
                };
                self.focus_on(controls[(at + step) % controls.len()])
            }
            Key::Up | Key::Down => {
                if !matches!(self.focus, Control::Agent | Control::Role) {
                    return None;
                }
                let (rows, picked) = self.rows(self.focus);
                let to = if key == Key::Up {
                    picked.saturating_sub(1)
                } else {
                    (picked + 1).min(rows.len().saturating_sub(1))
                };
                if to == picked {
                    return None;
                }
                let control = self.focus;
                let row = rows.into_iter().nth(to)?;
                self.update(row);
                // Picking by ↑/↓ passes "Write your own" without going in.
                self.focus_on(control)
            }
            Key::Space => match self.focus {
                control @ (Control::Agent | Control::Role) => self.update(Message::Toggle(control)),
                Control::Keep => self.update(Message::Keep),
                Control::Manage => self.update(Message::ManageRoles),
                Control::Cancel => self.update(Message::Cancel),
                Control::Start => self.start(),
                Control::Instructions | Control::Name => None,
            },
            Key::Enter => match self.focus {
                Control::Manage => self.update(Message::ManageRoles),
                Control::Cancel => self.update(Message::Cancel),
                // A newline: the box has taken it.
                Control::Instructions => None,
                _ => self.start(),
            },
        }
    }

    pub fn view<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let accent = t.accent();
        let mut col = Column::new()
            .spacing(t.gap(6.0))
            .push(widgets::window_title(t, "New Session", accent))
            .push(mono(
                t,
                widgets::box_line(t, format!("An agent in the worktree of {}", self.place)),
            ));

        let agent = self
            .agent
            .and_then(|key| self.agents.iter().find(|a| a.key == key));
        col = col.push(self.dropdown(
            t,
            Control::Agent,
            "Agent",
            agent.map_or("no agent to start", |a| a.name),
            self.agent_rows(t),
        ));
        let off: Vec<_> = self
            .agents
            .iter()
            .filter_map(|a| Some(format!("{} ({})", a.name, a.unavailable?)))
            .collect();
        if !off.is_empty() {
            col = col.push(
                dim(
                    t,
                    widgets::box_line(t, format!("Unavailable: {}", off.join(", "))),
                )
                .size(t.small()),
            );
        }

        let role = match &self.choice {
            Choice::None => "None",
            Choice::Saved(_) => self.saved().map_or("None", |r| r.name.as_str()),
            Choice::Written => "Write your own…",
        };
        col = col.push(self.dropdown(t, Control::Role, "Role", role, self.role_rows(t)));

        if let Some(role) = self.saved() {
            let text = dim(t, role.instructions.as_str()).width(Length::Fill);
            let height = line_height(t) * PREVIEW_ROWS;
            col = col.push(
                container(widgets::scroll_up_to(text, height))
                    .padding(t.pad(5.0, 8.0))
                    .width(Length::Fill)
                    .style(style::fixed_field(t)),
            );
        }
        if self.choice == Choice::Written {
            col = self.written(t, col);
        }

        if let Some(why) = &self.failed {
            col = col.push(colored(
                t,
                widgets::box_line(t, format!("⚠ The role could not be prepared: {why}")),
                t.error(),
            ));
        } else if let Some(why) = self.blocked() {
            col = col.push(colored(
                t,
                widgets::box_line(t, format!("⚠ {why}")),
                t.warning(),
            ));
        }
        frame(t, col.push(self.buttons(t)).width(Length::Fill))
    }

    fn written<'a>(&'a self, t: &'a Tokens, col: Column<'a, Message>) -> Column<'a, Message> {
        let editor = text_editor(&self.instructions)
            .id(INSTRUCTIONS_ID)
            .placeholder("What the agent is to do and how, for the whole session")
            .padding(t.pad(5.0, 4.0))
            .on_action(Message::Instructions)
            .font(widgets::text_font(t))
            .size(t.font_size)
            .height(Length::Fixed(t.font_size * 9.0))
            .key_binding(|key| {
                use iced::keyboard::{Key, key::Named};
                // ⌘⏎ starts (the window reads it); it is no newline, and
                // ⇥ goes on.
                match key.key.as_ref() {
                    Key::Named(Named::Enter) if key.modifiers.command() => {
                        Some(text_editor::Binding::Sequence(Vec::new()))
                    }
                    Key::Named(Named::Tab) => None,
                    _ => text_editor::Binding::from_key_press(key),
                }
            })
            .style(style::text_area(t));
        let col = col.push(
            column![
                dim(t, widgets::box_line(t, t.action("Instructions  ⌘⏎ starts"))),
                editor
            ]
            .spacing(t.gap(2.0)),
        );
        let check = format!("{} Save as role", if self.keep { "■" } else { "□" });
        let col = col.push(row![ring(
            t,
            self.focus == Control::Keep,
            widgets::text_button(t, &check, None, Some(Message::Keep)),
        )]);
        if !self.keep {
            return col;
        }
        let name = text_input("Name of the role", &self.name)
            .id(NAME_ID)
            .on_input(Message::Name)
            .on_submit(Message::Start)
            .font(widgets::text_font(t))
            .size(t.font_size)
            .padding(t.pad(4.0, 4.0))
            .style(style::field_input(t));
        col.push(column![dim(t, widgets::box_line(t, t.action("Name"))), name].spacing(t.gap(2.0)))
    }

    /// A closed dropdown, and its `list` under it while it is open.
    fn dropdown<'a>(
        &'a self,
        t: &'a Tokens,
        control: Control,
        label: &'a str,
        picked: &'a str,
        list: Vec<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let line = row![
            mono(t, picked).width(Length::Fill),
            dim(t, if self.is_open(control) { "▴" } else { "▾" }),
        ]
        .spacing(8);
        let base = button(line)
            .width(Length::Fill)
            .padding(t.pad(4.0, 8.0))
            .style(style::closed_field(t))
            .on_press(Message::Toggle(control));
        let list = self.is_open(control).then(|| {
            let rows = Column::with_children(list);
            let height = line_height(t) * 10.0;
            container(widgets::scroll_up_to(rows, height))
                .width(Length::Fill)
                .padding(t.gap(1.0))
                .style(style::modal(t, t.accent()))
                .into()
        });
        let field = widgets::dropdown::dropdown(base, list, 0.0, Message::CloseList);
        column![
            dim(t, widgets::box_line(t, t.action(label))),
            ring(t, self.focus == control, field)
        ]
        .spacing(t.gap(2.0))
        .into()
    }

    fn is_open(&self, control: Control) -> bool {
        self.open.is_some_and(|(c, _)| c == control)
    }

    fn item<'a>(
        &self,
        t: &'a Tokens,
        control: Control,
        at: usize,
        name: &'a str,
        hint: String,
        pick: Option<Message>,
    ) -> Element<'a, Message> {
        let lit = self.open == Some((control, at)) && pick.is_some();
        let color = if pick.is_some() { t.fg } else { t.dim };
        let line = row![
            widgets::current_mark(t, lit),
            colored(t, name, color).wrapping(iced::widget::text::Wrapping::None),
            space().width(Length::Fill),
            dim(t, hint)
                .size(t.small())
                .wrapping(iced::widget::text::Wrapping::None),
        ]
        .spacing(6)
        .align_y(iced::Alignment::Center);
        button(line)
            .width(Length::Fill)
            .padding(t.pad(2.0, 6.0))
            .style(style::row_button(t, lit))
            .on_press_maybe(pick)
            .into()
    }

    /// Those that can be started first, as the keys walk them.
    fn agent_rows<'a>(&'a self, t: &'a Tokens) -> Vec<Element<'a, Message>> {
        let able = self.agents.iter().filter(|a| a.unavailable.is_none());
        let off = self.agents.iter().filter(|a| a.unavailable.is_some());
        let mut at = 0;
        able.chain(off)
            .map(|a| {
                let pick = a.unavailable.is_none().then_some(Message::Agent(a.key));
                let hint = a.unavailable.or(a.note).unwrap_or_default().to_owned();
                let row = self.item(t, Control::Agent, at, a.name, hint, pick);
                at += 1;
                row
            })
            .collect()
    }

    fn role_rows<'a>(&'a self, t: &'a Tokens) -> Vec<Element<'a, Message>> {
        self.choices()
            .into_iter()
            .enumerate()
            .map(|(at, choice)| {
                let (name, hint) =
                    match &choice {
                        Choice::None => ("None", String::new()),
                        Choice::Written => ("Write your own…", String::new()),
                        Choice::Saved(id) => self.roles.iter().find(|r| r.id == *id).map_or(
                            ("", String::new()),
                            |r| {
                                let built_in = role::is_builtin(&r.id);
                                let hint = if built_in { "built in" } else { "" };
                                (r.name.as_str(), hint.to_owned())
                            },
                        ),
                    };
                self.item(
                    t,
                    Control::Role,
                    at,
                    name,
                    hint,
                    Some(Message::Role(choice)),
                )
            })
            .collect()
    }

    fn buttons<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let focused = |control, element| ring(t, self.focus == control, element);
        let manage = widgets::text_button(t, "Manage roles…", None, Some(Message::ManageRoles));
        let cancel = widgets::text_button(t, "Cancel", Some("Esc"), Some(Message::Cancel));
        let ready = !self.busy && self.blocked().is_none();
        let start = widgets::primary_button(
            t,
            if self.busy { "Starting…" } else { "Start" },
            Some(if self.choice == Choice::Written {
                "⌘⏎"
            } else {
                "⏎"
            }),
            ready.then_some(Message::Start),
        );
        let mut buttons = row![
            focused(Control::Manage, manage),
            space().width(Length::Fill),
            focused(Control::Cancel, cancel),
        ]
        .spacing(6);
        if self.failed.is_some() {
            buttons = buttons.push(widgets::named_button(
                t,
                "Start without role",
                Some(Message::StartWithout),
            ));
        }
        container(buttons.push(focused(Control::Start, start)))
            .padding(Padding {
                top: t.look.extra_gap,
                ..Padding::ZERO
            })
            .into()
    }
}

/// `content` with the focus ring when the keys are on it; the same room
/// either way.
fn ring<'a>(
    t: &'a Tokens,
    on: bool,
    content: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let color = if on {
        t.accent()
    } else {
        iced::Color::TRANSPARENT
    };
    container(content)
        .padding(1)
        .style(move |_| container::Style {
            border: style::control_border(t, color, 1.0),
            ..container::Style::default()
        })
        .into()
}

/// The window's box, as a dialog's.
fn frame<'a>(t: &'a Tokens, col: Column<'a, Message>) -> Element<'a, Message> {
    let y = if t.look.neutral_controls { 16.0 } else { 10.0 };
    container(col)
        .padding(Padding::from([y, 14.0]))
        .max_width(MAX_WIDTH)
        .style(style::modal(t, t.accent()))
        .into()
}

fn line_height(t: &Tokens) -> f32 {
    (t.font_size * 1.5).round()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agents() -> Vec<Agent> {
        vec![
            Agent {
                key: "claude",
                name: "Claude Code",
                unavailable: None,
                note: None,
            },
            Agent {
                key: "codex",
                name: "Codex",
                unavailable: None,
                note: None,
            },
            Agent {
                key: "copilot",
                name: "GitHub Copilot CLI",
                unavailable: Some("not installed"),
                note: None,
            },
        ]
    }

    fn state(last: Option<&str>) -> State {
        State::new(
            "/r".into(),
            "main".into(),
            agents(),
            role::builtin().collect(),
            last,
        )
    }

    fn press(state: &mut State, keys: &[Key]) -> Option<Output> {
        keys.iter()
            .fold(None, |_, key| state.update(Message::Key(*key)))
    }

    fn write(state: &mut State, text: &str) {
        let paste = text_editor::Edit::Paste(std::sync::Arc::new(text.to_owned()));
        state.update(Message::Instructions(text_editor::Action::Edit(paste)));
    }

    #[test]
    fn it_offers_the_last_agent_and_no_role() {
        let mut s = state(Some("codex"));
        assert_eq!(
            s.update(Message::Start),
            Some(Output::Start {
                key: "codex",
                role: None
            })
        );
        assert_eq!(state(Some("copilot")).agent(), Some("claude"), "not there");
        assert_eq!(state(None).agent(), Some("claude"));
    }

    #[test]
    fn the_keyboard_picks_and_starts() {
        let mut s = state(None);
        // ↓ in the agent's dropdown, ⇥ to the role, open it, the reviewer.
        press(
            &mut s,
            &[Key::Down, Key::Next, Key::Space, Key::Down, Key::Enter],
        );
        let output = press(&mut s, &[Key::Enter]);
        let Some(Output::Start {
            key: "codex",
            role: Some(Chosen::Saved(role)),
        }) = output
        else {
            panic!("no start: {output:?}");
        };
        assert_eq!(role.name, "Reviewer");
        // Esc closes the list first.
        press(&mut s, &[Key::Space]);
        assert_eq!(press(&mut s, &[Key::Escape]), None);
        assert_eq!(press(&mut s, &[Key::Escape]), Some(Output::Close));
    }

    #[test]
    fn a_written_role_needs_instructions_and_a_free_name_to_be_kept() {
        let mut s = state(None);
        s.update(Message::Role(Choice::Written));
        assert!(s.blocked().is_some());
        assert_eq!(s.update(Message::Start), None);
        write(&mut s, "Write docs.");
        assert_eq!(s.blocked(), None);
        s.update(Message::Keep);
        assert!(s.blocked().expect("blocked").contains("name"));
        s.update(Message::Name("reviewer".into()));
        assert!(s.blocked().expect("blocked").contains("Reviewer"));
        s.update(Message::Name("Writer".into()));
        assert_eq!(
            s.update(Message::Key(Key::Start)),
            Some(Output::Start {
                key: "claude",
                role: Some(Chosen::Written {
                    instructions: "Write docs.".into(),
                    keep: Some("Writer".into())
                })
            })
        );
    }

    #[test]
    fn a_role_that_could_not_be_prepared_is_not_left_out_unasked() {
        let mut s = state(None);
        s.update(Message::Role(Choice::Saved("builtin-tester".into())));
        s.wait();
        assert_eq!(s.update(Message::Start), None, "once");
        s.fail("disk full".into());
        assert!(matches!(
            s.update(Message::Start),
            Some(Output::Start { role: Some(_), .. })
        ));
        assert_eq!(
            s.update(Message::StartWithout),
            Some(Output::Start {
                key: "claude",
                role: None
            })
        );
    }
}

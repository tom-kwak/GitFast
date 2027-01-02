//! The "New Session" window: which agent starts in a worktree, and with
//! which role. Two dropdowns, and under them the instructions the session
//! gets: the role's, to change for this session, or the user's own.
//!
//! Its controls are buttons but for the two it types into, so the window
//! keeps the keyboard's place itself: ⇥ walks them, ↑/↓ pick in the
//! dropdowns, Space opens or presses, Enter starts.

use crate::theme::space as scale;
use crate::widgets::text_area::{self, TextArea, TextLine, text_area};
use crate::widgets::withhold::withhold;
use std::collections::HashMap;
use std::path::PathBuf;

use gf_agent::role::{self, Role};
use iced::widget::Id;
use iced::widget::text::Wrapping;
use iced::widget::text_editor::{Cursor, Position};
use iced::widget::{Column, button, column, container, row, space, text_input};
use iced::{Element, Length, Padding, Task};

use crate::nav;
use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, dim, mono};

/// The list of the open dropdown.
const LIST_ID: &str = "gf-new-session-list";

pub const INSTRUCTIONS_ID: &str = "gf-new-session-instructions";
pub const NAME_ID: &str = "gf-new-session-name";

/// Widest the window gets, as a dialog does.
const MAX_WIDTH: f32 = 640.0;

const START: Cursor = Cursor {
    position: Position { line: 0, column: 0 },
    selection: None,
};

/// Why an agent cannot be started just yet: gf still looks for it.
pub const CHECKING: &str = "checking…";

/// Why it cannot be started at all.
pub const NOT_INSTALLED: &str = "not installed";

/// An agent the window offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    pub key: &'static str,
    pub name: &'static str,
    /// Why it cannot be started.
    pub unavailable: Option<&'static str>,
    /// It is not connected to gf, and can be: picking it asks to.
    pub can_connect: bool,
}

impl Agent {
    pub fn missing(&self) -> bool {
        self.unavailable == Some(NOT_INSTALLED)
    }
}

/// The agent to offer first: the one used `last`, else a connected one
/// before the others.
pub fn usual(agents: &[Agent], last: Option<&str>) -> Option<&'static str> {
    let able = || agents.iter().filter(|a| a.unavailable.is_none());
    able()
        .find(|a| Some(a.key) == last)
        .or_else(|| able().min_by_key(|a| a.can_connect))
        .map(|a| a.key)
}

fn row_id(at: usize) -> Id {
    Id::from(format!("gf-new-session-row-{at}"))
}

/// Scrolls the open list as far as it takes to show its row `at`.
pub fn reveal_row<M: Send + 'static>(at: usize) -> Task<M> {
    nav::reveal_piece(LIST_ID, row_id(at), 0.0)
}

/// How connecting an agent from the window goes.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Connecting {
    Busy,
    /// Its settings are changed; gf reads them once more.
    Done,
    Failed(String),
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
    Original,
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
    /// ⌘Z in the name; the instructions have theirs.
    Undo,
    Redo,
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Opens or closes the list of [`Control::Agent`] or [`Control::Role`].
    Toggle(Control),
    CloseList,
    Agent(&'static str),
    Role(Choice),
    Instructions(text_area::Action),
    /// Puts the role's own instructions back.
    Original,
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
    /// That role with other instructions, for this session alone: the role
    /// stays as it is.
    Changed(Role),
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
    /// Ask to connect this agent; the window stays for after it.
    Connect(&'static str),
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
    /// The one the user started last, which gf may still be looking for.
    last: Option<String>,
    roles: Vec<Role>,
    choice: Choice,
    /// The open dropdown and the row the keys are on.
    open: Option<(Control, usize)>,
    focus: Control,
    /// What the user writes under "Write your own…".
    instructions: TextArea,
    /// The instructions of the saved roles picked so far, by the role's id,
    /// as this session would get them.
    role_texts: HashMap<String, TextArea>,
    keep: bool,
    name: TextLine,
    /// Its files are being written: nothing can be changed.
    busy: bool,
    /// Why they were not.
    failed: Option<String>,
    /// The agent being connected, or that could not be.
    connecting: Option<(&'static str, Connecting)>,
    /// ↑/↓ or the window itself picked an agent that is not connected:
    /// Start asks about it.
    to_ask: bool,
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
            last: last.map(str::to_owned),
            roles,
            choice: Choice::None,
            open: None,
            // The menus start an agent without a role: this is for the role.
            focus: Control::Role,
            instructions: TextArea::default(),
            role_texts: HashMap::new(),
            keep: false,
            name: TextLine::default(),
            busy: false,
            failed: None,
            connecting: None,
            to_ask: false,
        };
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
            let last = self.last.as_deref();
            self.agent = usual(&self.agents, last);
            // The last one starts as it did then, connected or not.
            self.to_ask = self.agent != last && self.connectable().is_some();
        }
    }

    /// The settings of agent `key` are being changed.
    pub fn connect(&mut self, key: &'static str) {
        self.connecting = Some((key, Connecting::Busy));
    }

    /// They are, or `result` says why not. For an agent this window is not
    /// connecting (any more) it changes nothing.
    pub fn connected(&mut self, key: &'static str, result: Result<(), String>) {
        if self.connecting == Some((key, Connecting::Busy)) {
            let how = result.map_or_else(Connecting::Failed, |()| Connecting::Done);
            self.connecting = Some((key, how));
        }
    }

    /// After [`Self::set_agents`]: whoever said Connect wants the agent
    /// started, so the one just connected starts.
    pub fn start_connected(&mut self) -> Option<Output> {
        self.connecting
            .take_if(|(_, how)| *how == Connecting::Done)
            .filter(|(key, _)| Some(*key) == self.agent && self.connectable().is_none())
            .and_then(|_| self.start())
    }

    fn picked(&self) -> Option<&Agent> {
        self.agents.iter().find(|a| Some(a.key) == self.agent)
    }

    /// The picked agent when it is not connected but can be.
    fn connectable(&self) -> Option<&'static str> {
        self.picked().filter(|a| a.can_connect).map(|a| a.key)
    }

    /// How connecting the picked agent goes.
    fn connecting(&self) -> Option<&Connecting> {
        let (key, how) = self.connecting.as_ref()?;
        (Some(*key) == self.agent).then_some(how)
    }

    /// One started meanwhile would not be followed.
    fn is_connecting(&self) -> bool {
        matches!(self.connecting(), Some(Connecting::Busy | Connecting::Done))
    }

    /// The roles as they are now; one that was deleted is no role.
    pub fn set_roles(&mut self, roles: Vec<Role>) {
        // What the user changed here stays; the rest follows the roles.
        let before = std::mem::replace(&mut self.roles, roles);
        self.role_texts
            .retain(|id, text| before.iter().any(|r| r.id == *id && differs(r, text)));
        if let Choice::Saved(id) = &self.choice
            && !self.roles.iter().any(|r| r.id == *id)
        {
            self.choice = Choice::None;
        }
        self.load_role();
    }

    /// The picked role's instructions, to be read and changed.
    fn load_role(&mut self) {
        if let Some(role) = self.saved() {
            let (id, text) = (role.id.clone(), role.instructions.clone());
            self.role_texts
                .entry(id)
                .or_insert_with(|| TextArea::with_text(&text));
        }
    }

    /// The text in the box; `None` with no role.
    fn text(&self) -> Option<&TextArea> {
        match &self.choice {
            Choice::None => None,
            Choice::Saved(id) => self.role_texts.get(id),
            Choice::Written => Some(&self.instructions),
        }
    }

    fn text_mut(&mut self) -> Option<&mut TextArea> {
        match &self.choice {
            Choice::None => None,
            Choice::Saved(id) => self.role_texts.get_mut(id),
            Choice::Written => Some(&mut self.instructions),
        }
    }

    /// The saved role with the instructions the user made of its own here;
    /// `None` when they are the same.
    fn changed(&self) -> Option<Role> {
        let role = self.saved()?;
        let text = self.text().filter(|text| differs(role, text))?;
        Some(Role {
            instructions: text.text().trim().to_owned(),
            ..role.clone()
        })
    }

    /// The agent it would start.
    #[cfg(test)]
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
            return Some(if self.checking() {
                "Looking for the installed agents…".into()
            } else {
                "No agent is installed: Set up agents… opens Settings → Connections".into()
            });
        }
        let written = self.choice == Choice::Written;
        if !written && self.changed().is_none() {
            return None;
        }
        role::check_instructions(self.text()?.text())
            .and_then(|()| {
                if written && self.keep {
                    role::check_name(self.name.text(), None, &self.roles)
                } else {
                    Ok(())
                }
            })
            .err()
    }

    fn checking(&self) -> bool {
        self.agents.iter().any(|a| a.unavailable == Some(CHECKING))
    }

    /// Whether [`Self::blocked`] only says what is left to do: nothing is
    /// wrong yet.
    fn unfinished(&self) -> bool {
        if self.agent.is_none() {
            return self.checking();
        }
        let text = self.text().map_or("", TextArea::text);
        text.trim().is_empty()
            || (role::check_instructions(text).is_ok() && self.name.text().trim().is_empty())
    }

    /// Start, or first the question that ↑/↓ passed over.
    fn ask_or_start(&mut self) -> Option<Output> {
        let start = self.start()?;
        let asks = std::mem::take(&mut self.to_ask);
        let ask = self.connectable().filter(|_| asks);
        Some(ask.map_or(start, Output::Connect))
    }

    /// What Start starts; `None` while something is missing.
    fn start(&self) -> Option<Output> {
        if self.busy || self.is_connecting() || self.blocked().is_some() {
            return None;
        }
        let role = match &self.choice {
            Choice::None => None,
            Choice::Saved(_) => Some(match self.changed() {
                Some(role) => Chosen::Changed(role),
                None => Chosen::Saved(self.saved()?.clone()),
            }),
            Choice::Written => Some(Chosen::Written {
                instructions: self.instructions.text().trim().to_owned(),
                keep: self.keep.then(|| self.name.text().trim().to_owned()),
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
            self.text().map(|_| Control::Instructions),
            self.changed().map(|_| Control::Original),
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

    /// The name and instructions in the fields.
    #[cfg(test)]
    pub fn written_text(&self) -> (&str, &str) {
        (self.name.text(), self.instructions.text())
    }

    /// The field that has the keyboard: the keys are there, whatever they
    /// were on before it was clicked.
    pub fn focused(&mut self, field: Control) {
        self.focus = field;
    }

    /// The row of the open dropdown the keys are on.
    pub fn lit_row(&self) -> Option<usize> {
        self.open.map(|(_, at)| at)
    }

    /// Stops what goes on in the window, which is taken off the screen.
    /// Whether there is something in it to keep.
    pub fn put_aside(&mut self) -> bool {
        let starting = std::mem::take(&mut self.busy);
        self.open = None;
        self.connecting = None;
        let blank = |text: &str| text.trim().is_empty();
        starting
            || !blank(self.instructions.text())
            || !blank(self.name.text())
            || (self.roles.iter())
                .any(|r| self.role_texts.get(&r.id).is_some_and(|t| differs(r, t)))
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
                if self.is_connecting() && self.agent == Some(key) {
                    self.open = None;
                    return None;
                }
                self.agent = Some(key);
                self.open = None;
                self.failed = None;
                self.connecting = None;
                self.to_ask = false;
                let focus = self.focus_on(Control::Agent);
                self.connectable().map(Output::Connect).or(focus)
            }
            Message::Role(choice) => {
                let written = choice == Choice::Written && self.choice != choice;
                self.choice = choice;
                self.load_role();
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
                if let Some(text) = self.text_mut() {
                    text.perform(action);
                }
                self.focus = Control::Instructions;
                None
            }
            Message::Original => {
                self.failed = None;
                let own = self.saved().map(|role| role.instructions.clone());
                if let (Some(own), Some(text)) = (own, self.text_mut()) {
                    // One step, so that ⌘Z brings the changes back.
                    text.splice(0, text.text().len(), own, START);
                }
                self.focus_on(Control::Instructions)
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
                self.name.set(name);
                self.focus = Control::Name;
                None
            }
            Message::Key(key) => self.key(key),
            Message::Start => self.ask_or_start(),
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
                Key::Undo | Key::Redo => None,
                Key::Start => {
                    self.open = None;
                    self.ask_or_start()
                }
            };
        }
        match key {
            Key::Escape => Some(Output::Close),
            Key::Start => self.ask_or_start(),
            Key::Undo | Key::Redo => {
                self.name.step(key == Key::Redo);
                None
            }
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
                // Picking by ↑/↓ passes "Write your own" without going in,
                // and an unconnected agent without a question.
                self.to_ask = self.connectable().is_some();
                self.focus_on(control)
            }
            Key::Space => match self.focus {
                control @ (Control::Agent | Control::Role) => self.update(Message::Toggle(control)),
                Control::Original => self.update(Message::Original),
                Control::Keep => self.update(Message::Keep),
                Control::Manage => self.update(Message::ManageRoles),
                Control::Cancel => self.update(Message::Cancel),
                Control::Start => self.ask_or_start(),
                Control::Instructions | Control::Name => None,
            },
            Key::Enter => match self.focus {
                Control::Original => self.update(Message::Original),
                Control::Manage => self.update(Message::ManageRoles),
                Control::Cancel => self.update(Message::Cancel),
                // A newline: the box has taken it.
                Control::Instructions => None,
                _ => self.ask_or_start(),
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

        let agent = self.picked();
        let picked = agent.map_or_else(|| dim(t, "no agent to start").into(), |a| agent_name(t, a));
        col = col.push(self.dropdown(t, Control::Agent, "Agent", picked, self.agent_rows(t)));
        // Which one cannot be started, and why, is in the list.
        match self.connecting() {
            Some(Connecting::Busy | Connecting::Done) => {
                let says = widgets::box_line(t, "Connecting…");
                col = col.push(dim(t, says).size(t.small()));
            }
            Some(Connecting::Failed(why)) => {
                let why = format!("⚠ {why}");
                col = col.push(colored(t, widgets::box_line(t, why), t.error()));
            }
            None => {}
        }

        let role = match &self.choice {
            Choice::None => "None",
            Choice::Saved(_) => self.saved().map_or("None", |r| r.name.as_str()),
            Choice::Written => "Write your own…",
        };
        let role = colored(t, role, t.fg).into();
        col = col.push(self.dropdown(t, Control::Role, "Role", role, self.role_rows(t)));

        if let Some(text) = self.text() {
            col = col.push(instructions(t, text));
        }
        if self.changed().is_some() {
            let says = widgets::box_line(t, "Changed for this session only");
            let original =
                widgets::text_button(t, "Use the original", None, Some(Message::Original));
            col = col.push(
                row![
                    dim(t, says).size(t.small()).width(Length::Fill),
                    ring(t, self.focus == Control::Original, original),
                ]
                .align_y(iced::Alignment::Center),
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
            col = col.push(if self.unfinished() {
                dim(t, widgets::box_line(t, why))
            } else {
                colored(t, widgets::box_line(t, format!("⚠ {why}")), t.warning())
            });
        }
        frame(t, col.push(self.buttons(t)).width(Length::Fill))
    }

    fn written<'a>(&'a self, t: &'a Tokens, col: Column<'a, Message>) -> Column<'a, Message> {
        let check = format!("{} Save as role", if self.keep { "■" } else { "□" });
        let col = col.push(row![ring(
            t,
            self.focus == Control::Keep,
            widgets::text_button(t, &check, None, Some(Message::Keep)),
        )]);
        if !self.keep {
            return col;
        }
        let name = text_input("Name of the role", self.name.text())
            .id(NAME_ID)
            .on_input(Message::Name)
            .on_submit(Message::Start)
            .font(widgets::text_font(t))
            .size(t.font_size)
            .padding(t.field_pad())
            .style(style::field_input(t));
        let name = withhold(name);
        col.push(column![dim(t, widgets::box_line(t, t.action("Name"))), name].spacing(t.gap(2.0)))
    }

    /// A closed dropdown, and its `list` under it while it is open.
    fn dropdown<'a>(
        &'a self,
        t: &'a Tokens,
        control: Control,
        label: &'a str,
        picked: Element<'a, Message>,
        list: Vec<Element<'a, Message>>,
    ) -> Element<'a, Message> {
        let line = row![
            container(picked).width(Length::Fill),
            widgets::glyph(t, if self.is_open(control) { "▴" } else { "▾" }, t.dim),
        ]
        .spacing(scale::M)
        .align_y(iced::Alignment::Center);
        let base = button(line)
            .width(Length::Fill)
            .padding(t.pad(4.0, 8.0))
            .style(style::closed_field(t))
            .on_press(Message::Toggle(control));
        let list = self.is_open(control).then(|| {
            let rows = Column::with_children(list);
            let height = line_height(t) * 10.0;
            let rows = widgets::vertical_scroll(rows).id(LIST_ID);
            container(container(rows).max_height(height))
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

    /// A row of a dropdown: the keys are on the lit one, the mark is on the
    /// one `picked` now.
    fn item<'a>(
        &self,
        t: &'a Tokens,
        (control, at): (Control, usize),
        picked: bool,
        content: Element<'a, Message>,
        pick: Option<Message>,
    ) -> Element<'a, Message> {
        let lit = self.open == Some((control, at)) && pick.is_some();
        let line = row![widgets::current_mark(t, picked), content]
            .spacing(scale::S)
            .align_y(iced::Alignment::Center);
        let row = button(line)
            .width(Length::Fill)
            .padding(t.pad(2.0, 6.0))
            .style(style::row_button(t, lit))
            .on_press_maybe(pick);
        container(row).id(row_id(at)).into()
    }

    /// Those that can be started first, as the keys walk them.
    fn agent_rows<'a>(&'a self, t: &'a Tokens) -> Vec<Element<'a, Message>> {
        let able = self.agents.iter().filter(|a| a.unavailable.is_none());
        let off = self.agents.iter().filter(|a| a.unavailable.is_some());
        able.chain(off)
            .enumerate()
            .map(|(at, a)| {
                let pick = a.unavailable.is_none().then_some(Message::Agent(a.key));
                let hint = a.unavailable.unwrap_or_default();
                let content = row![
                    agent_name(t, a),
                    space().width(Length::Fill),
                    dim(t, hint).size(t.small()),
                ]
                .spacing(scale::M)
                .align_y(iced::Alignment::Center);
                let picked = Some(a.key) == self.agent;
                self.item(t, (Control::Agent, at), picked, content.into(), pick)
            })
            .collect()
    }

    fn role_rows<'a>(&'a self, t: &'a Tokens) -> Vec<Element<'a, Message>> {
        self.choices()
            .into_iter()
            .enumerate()
            .map(|(at, choice)| {
                let (name, about) = match &choice {
                    Choice::None => ("None", String::new()),
                    Choice::Written => ("Write your own…", String::new()),
                    Choice::Saved(id) => self
                        .roles
                        .iter()
                        .find(|r| r.id == *id)
                        .map_or(("", String::new()), |r| {
                            (r.name.as_str(), role::summary(&r.instructions))
                        }),
                };
                let content = row![
                    colored(t, name, t.fg).wrapping(Wrapping::None),
                    container(
                        dim(t, beside(t, name, &about))
                            .size(t.small())
                            .wrapping(Wrapping::None)
                    )
                    .width(Length::Fill)
                    .clip(true),
                ]
                .spacing(scale::M)
                .align_y(iced::Alignment::Center);
                let picked = choice == self.choice;
                let pick = Some(Message::Role(choice));
                self.item(t, (Control::Role, at), picked, content.into(), pick)
            })
            .collect()
    }

    fn buttons<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let focused = |control, element| ring(t, self.focus == control, element);
        // Both are in the same section of Settings.
        let label = if self.agent.is_none() && !self.checking() {
            "Set up agents…"
        } else {
            "Manage roles…"
        };
        let manage = widgets::ghost_button(t, label, None, Some(Message::ManageRoles));
        let cancel = widgets::text_button(t, "Cancel", Some("Esc"), Some(Message::Cancel));
        let ready = !self.busy && !self.is_connecting() && self.blocked().is_none();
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
        .spacing(scale::S);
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

/// Whether `text` says something else than `role` does.
fn differs(role: &Role, text: &TextArea) -> bool {
    text.text().trim() != role.instructions.trim()
}

/// The box with the instructions the session gets.
fn instructions<'a>(t: &'a Tokens, text: &'a TextArea) -> Element<'a, Message> {
    // ⌘⏎ starts: the window reads it.
    let editor = text_area(t, text, Message::Instructions, None)
        .id(INSTRUCTIONS_ID)
        .placeholder("What the agent is to do and how, for the whole session")
        .height(Length::Shrink)
        .min_height(t.font_size * 9.0)
        .max_height(t.font_size * 14.0);
    column![
        dim(t, widgets::box_line(t, t.action("Instructions"))),
        editor
    ]
    .spacing(t.gap(2.0))
    .into()
}

/// The mark and the name of `agent`; both faded when it cannot be started.
fn agent_name<'a>(t: &'a Tokens, agent: &Agent) -> Element<'a, Message> {
    let able = agent.unavailable.is_none();
    let logo =
        widgets::agent_logo(t, agent.key).map(|l| l.opacity(if able { 1.0_f32 } else { 0.45 }));
    let name = colored(t, agent.name, if able { t.fg } else { t.dim });
    row![logo, name.wrapping(Wrapping::None)]
        .spacing(scale::M)
        .align_y(iced::Alignment::Center)
        .into()
}

/// `about` as far as it fits beside `name` in a row of the widest window.
fn beside(t: &Tokens, name: &str, about: &str) -> String {
    // The window's padding, the list's, the mark and the gaps.
    let around = 90.0;
    let taken: f32 = name.chars().map(|c| t.letter_cols(c)).sum();
    let room = (MAX_WIDTH - around) / t.char_width() - taken;
    let small = t.small() / t.font_size;
    widgets::format::truncate_measured(about, room.max(0.0), |c| t.letter_cols(c) * small)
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
        .padding(Padding::from([y, scale::L]))
        .max_width(MAX_WIDTH)
        .style(style::modal(t, t.accent()))
        .into()
}

fn line_height(t: &Tokens) -> f32 {
    (t.font_size * 1.5).round()
}

#[cfg(test)]
mod tests {
    use iced::widget::text_editor;

    use super::*;

    fn agents() -> Vec<Agent> {
        vec![
            Agent {
                key: "claude",
                name: "Claude Code",
                unavailable: None,
                can_connect: false,
            },
            Agent {
                key: "codex",
                name: "Codex",
                unavailable: None,
                can_connect: false,
            },
            Agent {
                key: "copilot",
                name: "GitHub Copilot CLI",
                unavailable: Some("not installed"),
                can_connect: false,
            },
        ]
    }

    fn state(last: Option<&str>) -> State {
        State::new(
            "/r".into(),
            "main".into(),
            agents(),
            role::samples().collect(),
            last,
        )
    }

    fn press(state: &mut State, keys: &[Key]) -> Option<Output> {
        keys.iter()
            .fold(None, |_, key| state.update(Message::Key(*key)))
    }

    fn write(state: &mut State, text: &str) {
        let paste = text_editor::Edit::Paste(std::sync::Arc::new(text.to_owned()));
        state.update(Message::Instructions(
            text_editor::Action::Edit(paste).into(),
        ));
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
    fn the_last_agent_is_offered_once_gf_has_found_it() {
        let found = |connected: bool| {
            let codex = |a: Agent| Agent {
                can_connect: a.key == "codex" && !connected,
                ..a
            };
            agents().into_iter().map(codex).collect::<Vec<_>>()
        };
        let checking = |a| Agent {
            unavailable: Some(CHECKING),
            ..a
        };
        let open = |last| {
            let agents = agents().into_iter().map(checking).collect();
            let roles = role::samples().collect();
            State::new("/r".into(), "main".into(), agents, roles, last)
        };
        for connected in [true, false] {
            let mut s = open(Some("codex"));
            assert_eq!(s.agent(), None);
            s.set_agents(found(connected));
            assert_eq!(s.agent(), Some("codex"));
            // It was used as it is before: nothing to ask.
            let start = s.update(Message::Start);
            assert!(matches!(start, Some(Output::Start { key: "codex", .. })));
            // What the user picked stays, whatever is found later.
            s.update(Message::Agent("claude"));
            s.set_agents(found(connected));
            assert_eq!(s.agent(), Some("claude"));
        }
        let mut s = open(None);
        s.set_agents(found(false));
        assert_eq!(s.agent(), Some("claude"), "a connected one");
    }

    #[test]
    fn the_keyboard_picks_and_starts() {
        let mut s = state(None);
        // It opens on the role. ⇧⇥ to the agent, ↓ in its dropdown, ⇥ to
        // the role, open it, the reviewer.
        press(
            &mut s,
            &[
                Key::Back,
                Key::Down,
                Key::Next,
                Key::Space,
                Key::Down,
                Key::Enter,
            ],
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
    fn a_roles_instructions_are_changed_for_the_session_alone() {
        let reviewer = || Message::Role(Choice::Saved("builtin-reviewer".into()));
        let role = |s: &mut State| match s.update(Message::Start) {
            Some(Output::Start { role, .. }) => role,
            other => panic!("no start: {other:?}"),
        };
        let mut s = state(None);
        s.update(reviewer());
        let own = s.saved().expect("the role").clone();
        assert_eq!(role(&mut s), Some(Chosen::Saved(own.clone())), "as it is");
        assert!(!s.controls().contains(&Control::Original));

        write(&mut s, "Look at the tests only. ");
        let changed = Role {
            instructions: format!("Look at the tests only. {}", own.instructions),
            ..own.clone()
        };
        assert_eq!(role(&mut s), Some(Chosen::Changed(changed.clone())));
        assert_eq!(s.saved(), Some(&own), "the role stays");
        // Kept while another role is looked at, and when Settings closes.
        s.update(Message::Role(Choice::Saved("builtin-tester".into())));
        assert!(matches!(role(&mut s), Some(Chosen::Saved(_))));
        s.update(reviewer());
        s.set_roles(role::samples().collect());
        assert_eq!(role(&mut s), Some(Chosen::Changed(changed.clone())));

        s.update(Message::Original);
        assert_eq!(role(&mut s), Some(Chosen::Saved(own)));
        s.update(Message::Instructions(text_area::Action::Undo));
        assert_eq!(role(&mut s), Some(Chosen::Changed(changed)), "taken back");

        // Nothing left is no role: Start waits.
        s.update(Message::Instructions(text_editor::Action::SelectAll.into()));
        write(&mut s, " ");
        assert!(s.blocked().is_some() && s.unfinished());
        assert_eq!(s.update(Message::Start), None);
    }

    #[test]
    fn an_untouched_role_follows_a_change_in_settings() {
        let mut s = state(None);
        s.update(Message::Role(Choice::Saved("builtin-reviewer".into())));
        let mut roles: Vec<_> = role::samples().collect();
        roles[0].instructions = "Be kind.".into();
        s.set_roles(roles);
        assert_eq!(s.text().expect("its text").text().trim(), "Be kind.");
        assert_eq!(s.changed(), None);
    }

    #[test]
    fn picking_an_unconnected_agent_asks_to_connect_it() {
        let with = |unconnected: bool| {
            let mut all = agents();
            all[1].can_connect = unconnected;
            all
        };
        let codex = || Message::Agent("codex");
        let mut s = state(None);
        s.set_agents(with(true));
        s.update(Message::Toggle(Control::Agent));
        assert_eq!(s.update(codex()), Some(Output::Connect("codex")));
        assert!(s.agent() == Some("codex") && !s.list_is_open());
        // Not wanted: it starts all the same.
        assert!(matches!(
            s.update(Message::Start),
            Some(Output::Start { .. })
        ));

        s.update(codex());
        s.connect("codex");
        assert_eq!(s.update(Message::Start), None, "not before it is done");
        s.connected("codex", Err("read-only file".into()));
        s.set_agents(with(true));
        assert_eq!(s.start_connected(), None);
        assert!(matches!(s.connecting(), Some(Connecting::Failed(_))));

        // Connected: it starts, with what else is picked.
        s.update(codex());
        s.update(Message::Role(Choice::Saved("builtin-tester".into())));
        s.connect("codex");
        s.set_agents(with(true));
        assert_eq!(s.start_connected(), None, "an earlier look at the agents");
        s.connected("codex", Ok(()));
        s.set_agents(with(false));
        assert!(matches!(
            s.start_connected(),
            Some(Output::Start {
                key: "codex",
                role: Some(_)
            })
        ));
        assert_eq!(s.start_connected(), None, "once");

        // Not when another one was picked meanwhile.
        s.connect("codex");
        s.update(Message::Agent("claude"));
        s.connected("codex", Ok(()));
        assert_eq!(s.start_connected(), None);

        let picked = s.update(codex());
        assert!(matches!(picked, Some(Output::Focus(_))), "nothing to ask");
    }

    #[test]
    fn an_unconnected_agent_passed_with_the_arrows_is_asked_about_at_start() {
        let mut all = agents();
        all[1].can_connect = true;
        let mut s = state(None);
        s.set_agents(all);
        let passed = press(&mut s, &[Key::Back, Key::Down]);
        assert!(matches!(passed, Some(Output::Focus(_))), "not on the way");
        assert_eq!(press(&mut s, &[Key::Enter]), Some(Output::Connect("codex")));
        // Asked once: declined, Enter starts it.
        let start = press(&mut s, &[Key::Enter]);
        assert!(matches!(start, Some(Output::Start { key: "codex", .. })));

        // Nor was it picked by hand when it is the only one.
        let only = Agent {
            can_connect: true,
            ..agents().remove(1)
        };
        let open = |last| State::new("/r".into(), "main".into(), vec![only.clone()], vec![], last);
        assert_eq!(
            open(None).update(Message::Start),
            Some(Output::Connect("codex"))
        );
        // The user has started this one before.
        let again = open(Some("codex")).update(Message::Start);
        assert!(matches!(again, Some(Output::Start { .. })));

        press(&mut s, &[Key::Up, Key::Down, Key::Up]);
        let start = press(&mut s, &[Key::Enter]);
        assert!(matches!(start, Some(Output::Start { key: "claude", .. })));
    }

    #[test]
    fn only_what_is_wrong_is_a_warning() {
        let mut s = state(None);
        s.update(Message::Role(Choice::Written));
        assert!(s.blocked().is_some() && s.unfinished(), "nothing written");
        write(&mut s, "Write docs.");
        s.update(Message::Keep);
        assert!(s.blocked().is_some() && s.unfinished(), "no name yet");
        s.update(Message::Name("Reviewer".into()));
        assert!(s.blocked().is_some() && !s.unfinished(), "a taken name");

        // Agents still looked for are not missing ones.
        let none = |why| {
            let all = agents().into_iter();
            all.map(|a| Agent {
                unavailable: Some(why),
                ..a
            })
            .collect()
        };
        let mut s = state(None);
        s.set_agents(none(CHECKING));
        assert!(s.blocked().is_some() && s.unfinished());
        s.set_agents(none("not installed"));
        assert!(s.blocked().is_some() && !s.unfinished());
    }

    #[test]
    fn what_a_role_is_for_is_cut_to_the_row() {
        let t = crate::theme::preset("studio-dark");
        assert_eq!(beside(&t, "Tester", "Check it."), "Check it.");
        let long = beside(&t, "Tester", &"word ".repeat(80));
        assert!(long.ends_with('…') && long.len() < 300, "{long}");
    }

    #[test]
    fn what_the_samples_are_for_is_not_cut() {
        for look in ["studio-dark", "modern-dark", "dark"] {
            let t = crate::theme::preset(look);
            for sample in role::samples() {
                let about = role::summary(&sample.instructions);
                assert_eq!(beside(&t, &sample.name, &about), about, "{look}");
            }
        }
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

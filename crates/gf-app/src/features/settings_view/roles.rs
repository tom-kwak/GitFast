//! Settings → Roles: what an agent can be started as (docs/AI_INTEGRATION.md §13). The
//! roles are listed on the left; the picked one is edited beside them, in
//! place. gf's samples are roles like the user's own.
//!
//! What was typed is a draft of its role: it stays when another role or
//! section is shown and when Settings closes, until it is saved or
//! discarded. ⌘Z takes edits back, past a save too, so a save asks nothing.

use crate::theme::space as scale;
use crate::widgets::text_area::{self, TextArea, TextLine, text_area};
use crate::widgets::withhold::withhold;
use gf_agent::role::{self, Role};
use iced::widget::Id;
use iced::widget::{Column, button, column, container, row, space, text_input};
use iced::{Alignment, Element, Length, Task};

use super::parts::desc as dim;
use crate::nav;
use crate::theme::{Tokens, style};
use crate::widgets::{self, colored, mono};

pub const NAME_ID: &str = "gf-role-name";
pub const TEXT_ID: &str = "gf-role-instructions";

const LIST_ID: &str = "gf-roles";

fn row_id(at: usize) -> Id {
    Id::from(format!("gf-roles-row-{at}"))
}

/// Columns of the list.
const LIST_COLS: usize = 22;

/// A role of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    /// One that is kept, by its id.
    Kept(String),
    /// One that is not saved yet.
    New(u32),
}

#[derive(Debug, Clone)]
pub enum Message {
    Pick(Pick),
    New,
    /// A new role that starts with the picked one's text.
    Duplicate,
    Name(String),
    Text(text_area::Action),
    Save,
    /// Asks first when something typed would be lost.
    Discard,
    /// Asks first.
    Delete,
}

/// What the app does for the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// The keyboard goes to this field; `all` selects what is in it.
    Focus {
        id: &'static str,
        all: bool,
    },
    /// Save the picked role: a new one without an `id`.
    Save {
        id: Option<String>,
        name: String,
        instructions: String,
    },
    AskDiscard {
        pick: Pick,
        name: String,
    },
    AskDelete {
        id: String,
        name: String,
    },
}

/// The edits to one role.
#[derive(Debug)]
struct Draft {
    pick: Pick,
    name: TextLine,
    text: TextArea,
    /// The name and text where it is kept, or what a new one began with.
    kept: (String, String),
    /// Saved here, and not changed since.
    saved: bool,
}

impl Draft {
    fn new(pick: Pick, name: &str, text: &str) -> Self {
        let text = TextArea::with_text(text);
        Self {
            pick,
            name: TextLine::new(name),
            kept: (name.to_owned(), text.text().to_owned()),
            text,
            saved: false,
        }
    }

    /// Something was typed that is nowhere else.
    fn edited(&self) -> bool {
        (self.name.text(), self.text.text()) != (&*self.kept.0, &*self.kept.1)
    }

    fn blank(&self) -> bool {
        self.name.text().trim().is_empty() && self.text.text().trim().is_empty()
    }

    fn unsaved(&self) -> bool {
        match self.pick {
            Pick::Kept(_) => self.edited(),
            Pick::New(_) => !self.blank(),
        }
    }

    fn label(&self) -> &str {
        match self.name.text().trim() {
            "" => "Untitled",
            name => name,
        }
    }
}

#[derive(Debug, Default)]
pub struct State {
    /// Every role that is kept.
    all: Vec<Role>,
    picked: Option<Pick>,
    /// The roles that were opened, and the new ones, oldest first.
    drafts: Vec<Draft>,
    /// Counts the new ones.
    number: u32,
    /// ↑/↓ walk the roles, not the sections.
    pub in_list: bool,
}

impl State {
    /// The roles as they are kept now.
    pub fn set(&mut self, all: Vec<Role>) {
        self.all = all;
        let all = &self.all;
        self.drafts.retain(|d| match &d.pick {
            Pick::Kept(id) => all.iter().any(|r| r.id == *id),
            Pick::New(_) => true,
        });
        let gone = self
            .picked
            .as_ref()
            .is_none_or(|pick| !self.listed().contains(pick));
        if gone {
            self.picked = None;
            self.open(self.listed().into_iter().next());
        }
    }

    /// The roles in the order they are listed: the kept ones, then the new.
    fn listed(&self) -> Vec<Pick> {
        let kept = self.all.iter().map(|r| Pick::Kept(r.id.clone()));
        let new = self.drafts.iter().map(|d| &d.pick);
        let new = new.filter(|p| matches!(p, Pick::New(_))).cloned();
        kept.chain(new).collect()
    }

    fn role(&self, id: &str) -> Option<&Role> {
        self.all.iter().find(|r| r.id == id)
    }

    fn draft_of(&self, pick: &Pick) -> Option<&Draft> {
        self.drafts.iter().find(|d| d.pick == *pick)
    }

    /// The picked role; `None` while there is none.
    fn draft(&self) -> Option<&Draft> {
        self.draft_of(self.picked.as_ref()?)
    }

    fn draft_mut(&mut self) -> Option<&mut Draft> {
        let pick = self.picked.as_ref()?;
        self.drafts.iter_mut().find(|d| d.pick == *pick)
    }

    /// The name and instructions in the fields.
    #[cfg(test)]
    pub fn written(&self) -> (&str, &str) {
        self.draft()
            .map_or(("", ""), |d| (d.name.text(), d.text.text()))
    }

    pub fn editable(&self) -> bool {
        self.draft().is_some()
    }

    /// Shows `pick`. A new role with nothing in it does not outlive that.
    fn open(&mut self, pick: Option<Pick>) {
        self.drafts
            .retain(|d| Some(&d.pick) == pick.as_ref() || d.unsaved() || d.pick_is_kept());
        if let Some(Pick::Kept(id)) = &pick
            && let Some(role) = self.role(id)
        {
            let (name, text) = (role.name.clone(), role.instructions.clone());
            let at = self
                .drafts
                .iter()
                .position(|d| Some(&d.pick) == pick.as_ref());
            // One with nothing typed in it follows what is kept.
            let fresh = at.is_none_or(|at| {
                let draft = &self.drafts[at];
                !draft.edited()
                    && (draft.name.text() != name || draft.text.text().trim() != text.trim())
            });
            if fresh {
                if let Some(at) = at {
                    self.drafts.remove(at);
                }
                let draft = Draft::new(Pick::Kept(id.clone()), &name, &text);
                self.drafts.push(draft);
            }
        }
        self.picked = pick;
    }

    fn add(&mut self, name: &str, text: &str) {
        self.number += 1;
        let pick = Pick::New(self.number);
        self.drafts.push(Draft::new(pick.clone(), name, text));
        self.open(Some(pick));
    }

    /// Whether `New role` would only show what is shown.
    fn on_blank(&self) -> bool {
        self.draft().is_some_and(|d| !d.pick_is_kept() && d.blank())
    }

    /// Where the picked role is in the list.
    pub fn picked_row(&self) -> Option<usize> {
        let picked = self.picked.as_ref()?;
        self.listed().iter().position(|p| p == picked)
    }

    /// Scrolls the list as far as it takes to show the picked role.
    pub fn reveal_picked<M: Send + 'static>(&self) -> Task<M> {
        self.picked_row()
            .map_or_else(Task::none, |at| nav::reveal_piece(LIST_ID, row_id(at), 0.0))
    }

    /// The role above (`back`) or below in the list.
    pub fn step(&mut self, back: bool) {
        let listed = self.listed();
        let next = match self.picked_row() {
            Some(at) if back => at.saturating_sub(1),
            Some(at) => (at + 1).min(listed.len().saturating_sub(1)),
            None => 0,
        };
        self.open(listed.get(next).cloned());
    }

    /// ⌘Z (⌘⇧Z: `redo`) in the name. The instructions have theirs.
    pub fn undo_name(&mut self, redo: bool) {
        if let Some(draft) = self.draft_mut() {
            draft.name.step(redo);
            draft.saved = false;
        }
    }

    /// Why the picked role cannot be saved as it is.
    fn problem(&self) -> Option<String> {
        let draft = self.draft()?;
        let id = match &draft.pick {
            Pick::Kept(id) => Some(id.as_str()),
            Pick::New(_) => None,
        };
        role::check_name(draft.name.text(), id, &self.all)
            .and_then(|()| role::check_instructions(draft.text.text()))
            .err()
    }

    /// Whether [`Self::problem`] only says what is left to write.
    fn unfinished(&self) -> bool {
        self.draft()
            .is_some_and(|d| d.name.text().trim().is_empty() || d.text.text().trim().is_empty())
    }

    fn can_save(&self) -> bool {
        self.draft().is_some_and(Draft::unsaved) && self.problem().is_none()
    }

    /// The picked role was saved as `role`, one of `all` now.
    pub fn saved(&mut self, role: &Role, all: Vec<Role>) {
        let pick = Pick::Kept(role.id.clone());
        if let Some(draft) = self.draft_mut() {
            draft.text.end_step();
            draft.name.set(role.name.clone());
            draft.kept = (role.name.clone(), draft.text.text().to_owned());
            draft.pick = pick.clone();
            draft.saved = true;
            self.picked = Some(pick);
        }
        self.set(all);
    }

    /// Drops the edits to `pick`: a new role goes with them.
    pub fn discard(&mut self, pick: &Pick) {
        let listed = self.listed();
        let at = listed.iter().position(|p| p == pick).unwrap_or(0);
        self.drafts.retain(|d| d.pick != *pick);
        if self.picked.as_ref() == Some(pick) {
            let now = self.listed();
            let next = if matches!(pick, Pick::Kept(_)) {
                Some(pick.clone())
            } else {
                now.get(at.min(now.len().saturating_sub(1))).cloned()
            };
            self.open(next);
        }
    }

    /// The role `id` was deleted; `all` are left.
    pub fn deleted(&mut self, id: &str, all: Vec<Role>) {
        let was = Pick::Kept(id.to_owned());
        let at = self.listed().iter().position(|p| *p == was);
        let shown = self.picked.as_ref() == Some(&was);
        self.set(all);
        if let Some(at) = at.filter(|_| shown) {
            let now = self.listed();
            self.open(now.get(at.min(now.len().saturating_sub(1))).cloned());
        }
    }

    /// The names of the roles with edits that are not saved.
    pub fn unsaved(&self) -> impl Iterator<Item = &str> {
        self.drafts.iter().filter(|d| d.unsaved()).map(Draft::label)
    }

    pub fn update(&mut self, message: Message) -> Option<Output> {
        let name_field = |all| Some(Output::Focus { id: NAME_ID, all });
        match message {
            Message::Pick(pick) => {
                self.in_list = true;
                self.open(Some(pick));
                None
            }
            Message::New => {
                let blank = self
                    .drafts
                    .iter()
                    .find(|d| !d.pick_is_kept() && d.blank())
                    .map(|d| d.pick.clone());
                match blank {
                    Some(blank) => self.open(Some(blank)),
                    None => self.add("", ""),
                }
                name_field(false)
            }
            Message::Duplicate => {
                let draft = self.draft()?;
                let (name, text) = (draft.label().to_owned(), draft.text.text().to_owned());
                self.add(&self.free_name(&name), &text);
                name_field(true)
            }
            Message::Name(name) => {
                if let Some(draft) = self.draft_mut() {
                    draft.name.set(name);
                    draft.saved = false;
                }
                None
            }
            Message::Text(action) => {
                if let Some(draft) = self.draft_mut()
                    && draft.text.perform(action)
                {
                    draft.saved = false;
                }
                None
            }
            Message::Save => {
                if !self.can_save() {
                    return None;
                }
                let draft = self.draft()?;
                Some(Output::Save {
                    id: match &draft.pick {
                        Pick::Kept(id) => Some(id.clone()),
                        Pick::New(_) => None,
                    },
                    name: draft.name.text().to_owned(),
                    instructions: draft.text.text().to_owned(),
                })
            }
            Message::Discard => {
                let draft = self.draft()?;
                let pick = draft.pick.clone();
                if draft.edited() {
                    let name = draft.label().to_owned();
                    return Some(Output::AskDiscard { pick, name });
                }
                self.discard(&pick);
                None
            }
            Message::Delete => match &self.draft()?.pick {
                Pick::Kept(id) => Some(Output::AskDelete {
                    id: id.clone(),
                    name: self.role(id)?.name.clone(),
                }),
                Pick::New(_) => None,
            },
        }
    }

    /// A name for a copy of `name` that neither a role nor a draft has.
    fn free_name(&self, name: &str) -> String {
        let drafts = self.drafts.iter().map(|d| Role {
            id: String::new(),
            name: d.name.text().trim().to_owned(),
            instructions: String::new(),
        });
        let taken: Vec<_> = self.all.iter().cloned().chain(drafts).collect();
        role::free_name(name, &taken)
    }

    /// Beside the tabs of AGENTS.
    pub fn new_button<'a>(&self, t: &'a Tokens) -> Element<'a, Message> {
        let new = (!self.on_blank()).then_some(Message::New);
        widgets::text_button(t, "New role", Some("⌘N"), new)
    }

    pub fn view<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let head = dim(
            t,
            t.action(
                "instructions an agent gets when it starts · they guide it, but do not limit it",
            ),
        );
        let detail = self.draft().map(|draft| self.edit(t, draft));
        let body = row![
            container(self.list(t))
                .width(t.cols(LIST_COLS))
                .height(Length::Fill),
            // Its first line is level with the list's, inside the ring.
            detail.map(|detail| {
                container(detail).padding(iced::Padding::ZERO.top(t.ring_room()))
            }),
        ]
        .spacing(t.gap(12.0))
        .height(Length::Fill);
        column![head, body].spacing(scale::M).into()
    }

    fn list<'a>(&'a self, t: &'a Tokens) -> Element<'a, Message> {
        let roles = self.listed();
        let mut col = Column::new().spacing(scale::XXS);
        if roles.is_empty() {
            let hint = dim(t, "No roles. New role (⌘N) writes one.").size(t.small());
            col = col.push(container(hint).padding(t.pad(1.0, 6.0)));
        }
        let lines = roles.into_iter().enumerate();
        let col = col.extend(lines.map(|(at, pick)| {
            let line = container(self.line(t, pick));
            line.id(row_id(at)).into()
        }));
        let list = widgets::vertical_scroll(col)
            .id(LIST_ID)
            .height(Length::Fill);
        let keys = if self.in_list {
            "↑/↓ role · ← back"
        } else {
            "→ roles"
        };
        let ring = if self.in_list {
            t.accent()
        } else {
            iced::Color::TRANSPARENT
        };
        column![
            container(list)
                .padding(t.ring_room())
                .height(Length::Fill)
                .style(style::focus_ring(t, ring)),
            dim(t, keys),
        ]
        .spacing(scale::XS)
        .into()
    }

    fn line<'a>(&'a self, t: &'a Tokens, pick: Pick) -> Element<'a, Message> {
        let draft = self.draft_of(&pick);
        let name = match (&pick, draft) {
            (_, Some(draft)) => draft.label(),
            (Pick::Kept(id), None) => self.role(id).map_or("", |r| r.name.as_str()),
            (Pick::New(_), None) => "",
        };
        let selected = self.picked.as_ref() == Some(&pick);
        let mark = draft.is_some_and(Draft::unsaved).then(|| {
            let dot = widgets::glyph(t, "●", t.warning());
            widgets::tip(t, dot, "not saved yet".into())
        });
        let sample = match &pick {
            Pick::Kept(id) if mark.is_none() => self.role(id),
            _ => None,
        };
        let sample = sample
            .filter(|role| role::is_untouched_sample(role))
            .map(|_| dim(t, "example").size(t.small()));
        let line = row![
            widgets::pointer_mark(t, selected),
            container(mono(t, name).wrapping(iced::widget::text::Wrapping::None))
                .width(Length::Fill)
                .clip(true),
            mark,
            sample,
        ]
        .spacing(scale::S)
        .align_y(Alignment::Center);
        button(line)
            .width(Length::Fill)
            .padding(t.pad(1.0, 6.0))
            .style(style::row_button(t, selected))
            .on_press(Message::Pick(pick))
            .into()
    }

    /// The picked role, to be edited.
    fn edit<'a>(&'a self, t: &'a Tokens, draft: &'a Draft) -> Element<'a, Message> {
        let name = text_input("Docs writer", draft.name.text())
            .id(NAME_ID)
            .on_input(Message::Name)
            .on_submit(Message::Save)
            .font(widgets::text_font(t))
            .size(t.font_size)
            .padding(t.field_pad())
            .style(style::field_input(t));
        let name = withhold(name);
        // ⌘⏎ saves: the app reads it.
        let text = text_area(t, &draft.text, Message::Text, None)
            .id(TEXT_ID)
            .placeholder(
                "What the role is for, in one line.\n\nThen what the agent is to do and how.",
            )
            .padding(t.pad(5.0, 6.0))
            .height(Length::Fill);
        let labeled = row![
            dim(t, t.action("instructions")),
            space().width(Length::Fill),
            dim(t, "the first line is the summary shown in lists").size(t.small()),
        ]
        .align_y(Alignment::Center);

        let kept = draft.pick_is_kept();
        let unsaved = draft.unsaved();
        let duplicate = widgets::text_button(
            t,
            "Duplicate",
            None,
            (!draft.blank()).then_some(Message::Duplicate),
        );
        let delete = kept.then(|| widgets::danger_button(t, "Delete", Some(Message::Delete)));
        let discard = widgets::text_button(
            t,
            "Discard",
            None,
            (unsaved || !kept).then_some(Message::Discard),
        );
        let save = widgets::primary_button(
            t,
            "Save",
            Some("⌘S"),
            self.can_save().then_some(Message::Save),
        );
        column![
            column![dim(t, t.action("name")), name].spacing(t.gap(2.0)),
            column![labeled, text]
                .spacing(t.gap(2.0))
                .height(Length::Fill),
            self.status(t, draft),
            row![
                duplicate,
                delete,
                space().width(Length::Fill),
                discard,
                save
            ]
            .spacing(scale::M)
            .align_y(Alignment::Center),
        ]
        .spacing(scale::M)
        .into()
    }

    /// One line on how the draft stands. It is always there, so that the
    /// buttons under it do not move.
    fn status<'a>(&self, t: &'a Tokens, draft: &Draft) -> Element<'a, Message> {
        let problem = self
            .problem()
            .filter(|_| draft.unsaved() || !draft.pick_is_kept());
        match problem {
            Some(why) if self.unfinished() => dim(t, why),
            Some(why) => colored(t, format!("⚠ {why}"), t.warning()),
            None if draft.unsaved() && draft.pick_is_kept() => colored(
                t,
                "Not saved yet: agents still get the last saved version",
                t.warning(),
            ),
            None if draft.unsaved() => colored(t, "Not saved yet", t.warning()),
            None if draft.saved => colored(t, "✓ Saved · ⌘Z in a field undoes", t.success()),
            None => dim(t, "Changes apply to agents you start from now on"),
        }
        .into()
    }
}

impl Draft {
    fn pick_is_kept(&self) -> bool {
        matches!(self.pick, Pick::Kept(_))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use iced::widget::text_editor::{Action, Edit};

    use super::*;

    fn own(id: &str, name: &str) -> Role {
        Role {
            id: id.into(),
            name: name.into(),
            instructions: "Write docs.".into(),
        }
    }

    fn all(own: &[Role]) -> Vec<Role> {
        own.to_vec()
    }

    fn state(own: &[Role]) -> State {
        let mut s = State::default();
        s.set(all(own));
        s
    }

    fn write(s: &mut State, text: &str) {
        let paste = Edit::Paste(Arc::new(text.into()));
        s.update(Message::Text(Action::Edit(paste).into()));
    }

    fn unsaved(s: &State) -> Vec<&str> {
        s.unsaved().collect()
    }

    #[test]
    fn the_first_role_is_open() {
        assert!(state(&[]).draft().is_none());
        let s = state(&[own("a", "Docs")]);
        assert_eq!(s.draft().map(Draft::label), Some("Docs"));
        assert!(!s.can_save(), "nothing to save yet");
    }

    #[test]
    fn edits_wait_while_another_role_is_shown() {
        let mut s = state(&[own("a", "Docs"), own("b", "Ops")]);
        s.update(Message::Name("Writer".into()));
        s.step(false);
        assert_eq!(s.draft().map(Draft::label), Some("Ops"));
        assert_eq!(unsaved(&s), ["Writer"]);
        // Settings reads the roles again when it opens.
        s.set(all(&[own("a", "Docs"), own("b", "Ops")]));
        s.step(true);
        assert_eq!(s.draft().map(|d| d.name.text()), Some("Writer"));
    }

    #[test]
    fn a_new_role_with_nothing_in_it_does_not_stay() {
        let mut s = state(&[own("a", "Docs")]);
        let focus = s.update(Message::New);
        assert!(matches!(focus, Some(Output::Focus { id: NAME_ID, .. })));
        assert!(s.on_blank() && unsaved(&s).is_empty());
        s.update(Message::New);
        assert_eq!(s.listed().len(), 2, "the same one");
        s.step(true);
        assert_eq!(s.listed(), [Pick::Kept("a".into())]);
    }

    #[test]
    fn only_a_complete_role_is_saved_and_it_stays_picked() {
        let mut s = state(&[own("d", "Docs")]);
        s.update(Message::New);
        s.update(Message::Name("docs".into()));
        assert!(s.unfinished() && !s.can_save());
        write(&mut s, "Be brief");
        assert!(!s.unfinished() && !s.can_save(), "the name is taken");
        assert_eq!(s.update(Message::Save), None);
        s.update(Message::Name("Brief".into()));
        let saved = s.update(Message::Save);
        assert!(matches!(saved, Some(Output::Save { id: None, .. })));

        let role = Role {
            instructions: "Be brief".into(),
            ..own("a", "Brief")
        };
        s.saved(&role, all(std::slice::from_ref(&role)));
        assert_eq!(s.picked, Some(Pick::Kept("a".into())));
        assert!(unsaved(&s).is_empty() && !s.can_save());
    }

    #[test]
    fn undo_goes_back_past_a_save() {
        let docs = own("a", "Docs");
        let mut s = state(std::slice::from_ref(&docs));
        s.update(Message::Name("Writer".into()));
        write(&mut s, "Now. ");
        let role = Role {
            instructions: "Now. Write docs.".into(),
            ..own("a", "Writer")
        };
        s.saved(&role, all(std::slice::from_ref(&role)));
        s.update(Message::Text(text_area::Action::Undo));
        s.undo_name(false);
        let draft = s.draft().expect("open");
        assert_eq!((draft.label(), draft.text.text()), ("Docs", "Write docs."));
        assert!(s.can_save(), "going back is saved like any edit");
        s.update(Message::Text(text_area::Action::Redo));
        assert_eq!(s.draft().expect("open").text.text(), "Now. Write docs.");
    }

    #[test]
    fn discarding_asks_only_about_what_was_typed() {
        let mut s = state(&[own("a", "Docs")]);
        s.update(Message::Duplicate);
        assert_eq!(s.draft().map(Draft::label), Some("Docs copy"));
        s.update(Message::Duplicate);
        assert_eq!(s.draft().map(Draft::label), Some("Docs copy copy"));
        assert_eq!(s.update(Message::Discard), None, "a copy as it was made");
        assert_eq!(unsaved(&s), ["Docs copy"]);

        s.update(Message::Pick(Pick::Kept("a".into())));
        s.update(Message::Name("Writer".into()));
        let asked = s.update(Message::Discard);
        assert!(matches!(asked, Some(Output::AskDiscard { .. })));
        s.discard(&Pick::Kept("a".into()));
        assert_eq!(s.draft().map(Draft::label), Some("Docs"));
    }

    #[test]
    fn a_sample_is_edited_and_deleted_like_any_role() {
        let samples: Vec<_> = role::samples().collect();
        let mut s = state(&samples);
        let id = samples[0].id.clone();
        s.update(Message::Name("Mine".into()));
        let saved = s.update(Message::Save);
        assert!(matches!(saved, Some(Output::Save { id: Some(kept), .. }) if kept == id));
        let asked = s.update(Message::Delete);
        assert!(matches!(asked, Some(Output::AskDelete { .. })));
    }

    #[test]
    fn the_next_role_is_shown_after_one_is_deleted() {
        let mut s = state(&[own("a", "Docs"), own("b", "Ops")]);
        s.deleted("a", all(&[own("b", "Ops")]));
        assert_eq!(s.draft().map(Draft::label), Some("Ops"));
        s.deleted("b", all(&[]));
        assert!(s.draft().is_none(), "none is left");
        s.update(Message::New);
        assert!(s.draft().is_some());
    }
}

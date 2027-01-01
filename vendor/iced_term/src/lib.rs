pub mod actions;
mod foreground;
pub mod bindings;
pub mod settings;

mod backend;
mod contrast;
mod find;
mod font;
mod graphics;
mod status;
mod terminal;
mod theme;
mod view;

pub use alacritty_terminal::event::Event as AlacrittyEvent;
pub use alacritty_terminal::index::Point as AlacrittyPoint;
pub use alacritty_terminal::selection::SelectionType;
pub use alacritty_terminal::term::ClipboardType;
pub use alacritty_terminal::term::TermMode;
pub use backend::Command as BackendCommand;
pub use find::{Found, Seek};
pub use foreground::Foreground;
pub use backend::{CursorLine, LinkAction, MouseButton};
pub use status::{
    BlockedOn, Ended, ProgramState, ProgramStatus, Progress, ProgressState,
};
pub use terminal::{Command, Event, EventSource, FindColors, ScrollPosition, Terminal};
pub use theme::{ColorPalette, Theme};
pub use view::TerminalView;

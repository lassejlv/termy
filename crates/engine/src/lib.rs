//! Headless terminal engine. See ARCHITECTURE.md at the repository root.

mod cell;
pub mod config;
mod grid;
pub mod input;
mod intern;
pub mod parser;
#[cfg(unix)] // Windows (ConPTY) goes behind cfg(windows) later.
pub mod pty;
#[cfg(unix)]
pub mod session;
mod style;
mod terminal;
pub mod width;

pub use cell::{Cell, CellFlags};
pub use config::{Config, ConfigError, ConfigWarning};
pub use grid::RowView;
pub use input::{
    InputModes, Key, KeyAction, KeyEvent, Keypad, KittyFlags, ModifierKey, Mods, MouseAction,
    MouseButton, MouseEncoding, MouseEvent, MouseMode, encode_focus, encode_key, encode_mouse,
    encode_paste,
};
pub use parser::{Params, Parser, Perform};
#[cfg(unix)]
pub use pty::{Pty, PtyOptions};
#[cfg(unix)]
pub use session::{Session, SessionOptions};
pub use style::{Attrs, Color, Style, StyleId, Underline};
pub use terminal::{
    CursorShape, CursorState, Damage, Event, Hyperlink, Palette, Rgb, Terminal, TerminalOptions,
    encode_clipboard_reply,
};

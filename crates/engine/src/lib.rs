//! Headless terminal engine. See ARCHITECTURE.md at the repository root.

#[macro_use]
mod snapshot;
pub use snapshot::{SNAPSHOT_VERSION, SnapshotError};
mod base64;
pub mod bidi;
mod cell;
pub mod config;
pub mod detect;
mod grid;
mod image;
pub mod input;
mod intern;
pub mod parser;
pub mod pty;
mod regis;
mod search;
mod selection;
pub mod session;
pub mod shell_integration;
mod style;
mod terminal;
pub mod width;

pub use cell::{Cell, CellFlags};
pub use config::{Config, ConfigError, ConfigWarning};
pub use grid::{LineSize, RowView, ShellMarks};
pub use image::{DEFAULT_IMAGE_MEMORY, ImageId, ImagePlacement, ImageView};
pub use input::{
    ClipboardLocation, InputModes, Key, KeyAction, KeyEvent, Keypad, KittyFlags, ModifierKey, Mods,
    MouseAction, MouseButton, MouseEncoding, MouseEvent, MouseMode, MouseTracker, encode_focus,
    encode_key, encode_mouse, encode_paste, encode_paste_event, encode_scroll,
};
pub use parser::{Params, Parser, Perform};
pub use pty::{Pty, PtyOptions, process_name};
pub use search::{Case, Direction, Match, Point, Query, RegexError};
pub use selection::{DEFAULT_WORD_SEPARATORS, Selection, SelectionMode};
pub use session::{OutputTap, Session, SessionOptions};
pub use style::{Attrs, Color, Style, StyleId, Underline};
pub use terminal::{
    Attention, BlockedKind, ClipboardCredential, ClipboardError, ClipboardMimeRead,
    ClipboardPolicy, ClipboardRead, ClipboardWrite, ColorScheme, Command, Context, ContextKind,
    CursorShape, CursorState, Damage, DesktopNotification, DisplayEncoder, DisplayError, Event,
    FontRequest, FullScreen, Hyperlink, Maximize, Occasion, Palette, PointerMode, PointerShape,
    ProgramStatus, Progress, ProgressState, Rgb, Scroll, SecurityPolicy, StatusRecord, StatusState,
    Terminal, TerminalOptions, Urgency, VisualRow, WindowOp, WindowState, encode_clipboard_reply,
};

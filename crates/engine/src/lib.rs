//! Headless terminal engine. See ARCHITECTURE.md at the repository root.

pub mod config;
pub mod input;
#[cfg(unix)] // Windows (ConPTY) goes behind cfg(windows) later.
pub mod pty;

pub use config::{Config, ConfigError, ConfigWarning};
pub use input::{
    InputModes, Key, KeyAction, KeyEvent, Keypad, KittyFlags, ModifierKey, Mods, MouseAction,
    MouseButton, MouseEncoding, MouseEvent, MouseMode, encode_focus, encode_key, encode_mouse,
    encode_paste,
};
#[cfg(unix)]
pub use pty::{Pty, PtyOptions};

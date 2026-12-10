//! Headless terminal engine. See ARCHITECTURE.md at the repository root.

pub mod input;
#[cfg(unix)] // Windows (ConPTY) goes behind cfg(windows) later.
pub mod pty;

pub use input::{InputModes, MouseEncoding, MouseMode};
#[cfg(unix)]
pub use pty::{Pty, PtyOptions};

//! C ABI over termy-engine. `include/termy.h` declares every function here and documents
//! ownership, lifetimes and threading; the per-function safety contracts live there.
#![allow(clippy::missing_safety_doc)]

mod abi;
mod bidi;
mod config;
mod detect;
mod image;
mod input;
mod kitty_clipboard;
mod notify;
mod palette;
mod render;
mod search;
mod selection;
mod session;
mod shell;
mod snapshot;
mod status;
mod terminal;
mod window;

use std::ffi::c_char;

pub use abi::*;
pub use bidi::*;
pub use config::*;
pub use detect::*;
pub use image::*;
pub use input::*;
pub use kitty_clipboard::*;
pub use notify::*;
pub use palette::*;
pub use render::*;
pub use search::*;
pub use selection::*;
pub use session::*;
pub use shell::*;
pub use snapshot::*;
pub use status::*;
pub use terminal::*;
pub use window::*;

/// Bumped on every incompatible change to `termy.h`.
pub const TERMY_ABI_VERSION: u32 = 2;

#[unsafe(no_mangle)]
pub extern "C" fn termy_abi_version() -> u32 {
    TERMY_ABI_VERSION
}

/// The crate version, NUL-terminated, static.
#[unsafe(no_mangle)]
pub extern "C" fn termy_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0").as_ptr().cast()
}

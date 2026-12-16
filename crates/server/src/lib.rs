//! Local session host and clients for the Termy desktop executable.

mod cli;
mod command;
mod desktop;
mod effects;
mod frame;
mod host;
mod input;
pub mod layout;
mod local;
mod logs;
mod model;
mod output;
mod pane;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod remote;
mod tabs;
mod wire;

pub use cli::dispatch;
pub use desktop::{Client, DisplayEvent, Launch, Remote, RemotePane, View};
pub use model::Tab;
pub use tabs::TabAction;

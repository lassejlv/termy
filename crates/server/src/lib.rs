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
mod model;
mod output;
mod pane;
mod wire;

pub use cli::dispatch;
pub use desktop::{Client, DisplayEvent, Launch, RemotePane, View};
pub use model::Tab;

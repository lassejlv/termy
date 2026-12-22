//! Local session host and clients for the Termy desktop executable.

mod cli;
mod command;
mod desktop;
mod effects;
mod frame;
mod host;
mod identity;
mod input;
pub mod layout;
mod local;
mod logs;
mod model;
mod output;
mod pane;
mod recovery;
mod tabs;
mod wire;

pub use cli::{dispatch, session_list_json, stale_host};
pub use desktop::{Client, DisplayEvent, Launch, Pin, RemotePane, View};
pub use model::Tab;
pub use tabs::TabAction;

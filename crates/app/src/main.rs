//! Termy: a terminal window drawn by Rune on top of termy-engine.
//!
//! ```sh
//! cargo run -p termy --release                                   # the window, running your shell
//! cargo run -p termy -- --list-scenes                            # canned screens for headless renders
//! cargo run -p termy -- --snap out/ls.png --scene ls --scale 2   # a PNG of one, no window
//! ```

mod actions;
mod app;
mod backdrop;
mod backend;
mod boxdraw;
mod caret;
mod chrome;
mod clipboard;
mod colors;
mod editor;
mod keys;
mod layout;
mod metrics;
mod mouse;
mod pane;
mod reload;
mod scenes;
mod screen;
mod search;
mod tabs;
#[cfg(test)]
mod tests;
mod trace;
mod view;

fn main() {
    rune::prewarm_gpu();
    let (config, warnings) = termy_engine::Config::load();
    let path = termy_engine::Config::default_path();
    let path = path
        .as_deref()
        .map_or("config".into(), |p| p.display().to_string());
    for warning in &warnings {
        eprintln!("termy: {path}:{warning}");
    }
    let notice = warnings.first().map(|w| format!("config.toml:{w}"));
    app::app(config, None, notice).run();
}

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
mod focus;
mod images;
mod keys;
mod layout;
mod links;
mod metrics;
mod mouse;
mod notify;
mod pane;
mod reload;
mod rename;
mod scenes;
mod screen;
mod scrollbar;
mod search;
mod searchbar;
mod status;
mod tabbar;
mod tabs;
#[cfg(test)]
mod tests;
mod title;
mod trace;
mod view;

use termy_engine::ConfigWarning;

fn main() {
    trace::started();
    // The Wayland app_id and X11 WM_CLASS, named like assets/linux/<id>.desktop.
    rune::set_app_id("com.lassevestergaard.termy");
    rune::prewarm_gpu();
    let (config, warnings) = termy_engine::Config::load();
    let path = termy_engine::Config::default_path();
    let path = path
        .as_deref()
        .map_or("config".into(), |p| p.display().to_string());
    for warning in &warnings {
        eprintln!("termy: {path}:{warning}");
    }
    let migrated = |w: &&ConfigWarning| w.pos.is_none() && w.message.starts_with("migrated ");
    let notice = match warnings.iter().find(|w| !migrated(w)) {
        Some(w) => Some((format!("config.toml:{w}"), true)),
        None => warnings.first().map(|w| (w.message.clone(), false)),
    };
    let notice = notice.map(|(text, alert)| reload::Notice {
        text,
        since: 0.0,
        alert,
    });
    app::app(config, None, notice).run();
}

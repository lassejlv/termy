//! Termy: a terminal window drawn by Rune on top of termy-engine.
//!
//! ```sh
//! cargo run -p termy --release                                   # the window, running your shell
//! cargo run -p termy -- --list-scenes                            # canned screens for headless renders
//! cargo run -p termy -- --snap out/ls.png --scene ls --scale 2   # a PNG of one, no window
//! ```

mod app;
mod backend;
mod boxdraw;
mod colors;
mod keys;
mod metrics;
mod mouse;
mod scenes;
mod screen;
mod selection;
#[cfg(test)]
mod tests;
mod view;

fn main() {
    rune::prewarm_gpu();
    let (config, warnings) = termy_engine::Config::load();
    if !warnings.is_empty() {
        let path = termy_engine::Config::default_path();
        let path = path
            .as_deref()
            .map_or("config".into(), |p| p.display().to_string());
        for warning in &warnings {
            eprintln!("termy: {path}:{warning}");
        }
    }
    app::app(config).run();
}

//! Termy: a terminal window drawn by Rune on top of termy-engine.
//!
//! ```sh
//! cargo run -p termy --release                                   # the window, running your shell
//! cargo run -p termy -- --list-scenes                            # canned screens for headless renders
//! cargo run -p termy -- --snap out/ls.png --scene ls --scale 2   # a PNG of one, no window
//! ```

mod a11y;
mod actions;
mod app;
mod app_actions;
mod backdrop;
mod backend;
mod boxdraw;
mod caret;
mod chrome;
mod clipboard;
mod colors;
mod debug;
mod dialog;
mod drop;
mod editor;
mod events;
mod extras;
mod focus;
mod images;
mod keys;
mod layout;
mod links;
mod logging;
mod metrics;
mod motion;
mod mouse;
mod notify;
mod overlay;
mod pane;
mod platform;
mod platform_scenes;
mod reload;
mod rename;
mod restore;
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
mod themes;
mod title;
mod trace;
mod updates;
mod view;

use termy_engine::ConfigWarning;

fn main() {
    platform::crash::install();
    trace::started();
    // The Wayland app_id and X11 WM_CLASS, named like assets/linux/<id>.desktop.
    rune::set_app_id("com.lassevestergaard.termy");
    rune::prewarm_gpu();
    let cwd = std::env::current_dir().ok();
    let launch = match platform::launch::Launch::parse(rune::extra_args(), cwd.as_deref()) {
        Ok(launch) => launch,
        Err(err) => {
            eprintln!("termy: {err}");
            std::process::exit(2);
        }
    };
    let headless = rune::is_headless();
    if !headless {
        rune::url_schemes(["termy"]);
        if !rune::single_instance(platform::APP_ID) {
            return;
        }
        if let Err(err) =
            rune_notify::register(&rune_notify::Identity::new(platform::APP_ID, "Termy"))
        {
            eprintln!("termy: no system notifications: {err}");
        }
        platform::crash::offer_report();
    }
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
    let layout = restore::begin(&config, headless, rune::extra_args());
    let app = app::app(config, launch.dir, launch.command, notice, layout);
    if headless {
        app.run();
    } else {
        platform::launch::first(app)
            .on_display_close(restore::finish)
            .run();
    }
}

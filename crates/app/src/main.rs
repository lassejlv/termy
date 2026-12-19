//! Termy: a terminal window drawn by Rune on top of termy-engine.
//!
//! ```sh
//! cargo run -p termy --release                                   # the window, running your shell
//! cargo run -p termy -- --list-scenes                            # canned screens for headless renders
//! cargo run -p termy -- --snap out/ls.png --scene ls --scale 2   # a PNG of one, no window
//! ```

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
use termy_server::layout;
mod links;
mod menus;
mod metrics;
mod mouse;
mod native_tabs;
mod notify;
mod overlay;
mod pane;
mod platform;
mod platform_scenes;
mod reload;
mod rename;
mod scenes;
mod screen;
mod scrollbar;
mod search;
mod searchbar;
mod server;
mod status;
mod tab_input;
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
    if let Some(status) = termy_server::dispatch() {
        std::process::exit(status.into());
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|a| a == "-h" || a == "--help")
    {
        println!(
            "Usage: termy [--new-tab] [--working-directory DIR | DIR] [-e PROGRAM ARGS...]\n       termy server --help  Manage the local server\n       termy ctl --help     Control sessions, tabs and panes\n"
        );
        if cfg!(any(debug_assertions, feature = "tooling")) {
            rune::extra_args();
        }
        return;
    }
    platform::crash::install();
    trace::started();
    // The Wayland app_id and X11 WM_CLASS, named like assets/linux/<id>.desktop.
    rune::set_app_id("com.lassevestergaard.termy");
    let cwd = std::env::current_dir().ok();
    let after = std::env::var("RUNE_RELAUNCH_AFTER")
        .ok()
        .and_then(|v| v.parse().ok());
    let launch = match platform::launch::Launch::initial(rune::extra_args(), cwd.as_deref(), after)
    {
        Ok(launch) => launch,
        Err(err) => {
            eprintln!("termy: {err}");
            std::process::exit(2);
        }
    };
    let launch = termy_server::Launch {
        cwd: launch.dir,
        command: launch.command,
        new_tab: launch.tab,
        ..Default::default()
    };
    let headless = rune::is_headless();
    if !headless && launch.new_tab {
        match launch.forward_tab() {
            Ok(true) => return,
            Ok(false) => {}
            Err(e) => {
                eprintln!("termy: {e}");
                std::process::exit(1);
            }
        }
    }
    rune::prewarm_gpu();
    if !headless {
        rune::url_schemes(["termy"]);
        if !rune::single_instance(&server::instance_id()) {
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
    let mut sessions = if !headless && after.is_some() {
        updates::resume(rune::extra_args())
    } else {
        Vec::new()
    }
    .into_iter();
    let app = app::app(config, sessions.next().unwrap_or(launch), notice);
    if sessions.len() > 0 {
        app.handle().update(move |s, _| {
            for launch in sessions {
                platform::launch::open(s.config.clone(), launch);
            }
        });
    }
    if headless {
        app.run();
    } else {
        platform::launch::first(app).run();
    }
}

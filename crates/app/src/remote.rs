use std::io;

use rune::{El, TextStyle, col, row, spacer, text};
use termy_server::Remote;

use crate::app::Term;
use crate::colors::{color, mix};

const USAGE: &str = "Usage: termy connect NAME [--session s1]\nOpen a new session on a paired server, or attach to the specified detached session.";

fn parse(args: &[String]) -> io::Result<Remote> {
    match args {
        [name] => Remote::new(name, None),
        [name, flag, session] if flag == "--session" => Remote::new(name, Some(session)),
        _ => Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    }
}

pub fn launch() -> Option<Remote> {
    let mut args = std::env::args_os().skip(1);
    if args.next()? != "connect" {
        return None;
    }
    let args = args
        .map(|a| a.into_string())
        .collect::<Result<Vec<_>, _>>()
        .unwrap_or_default();
    if matches!(&args[..], [flag] if flag == "--help" || flag == "-h") {
        println!("{USAGE}");
        std::process::exit(0);
    }
    match parse(&args) {
        Ok(target) => Some(target),
        Err(e) => {
            eprintln!("termy: {e}");
            std::process::exit(if e.kind() == io::ErrorKind::InvalidInput {
                2
            } else {
                3
            });
        }
    }
}

pub struct Window {
    pub alias: String,
    pub session: Option<u32>,
    pub paused: Option<String>,
}

impl Window {
    pub fn connecting(alias: &str) -> Self {
        Self {
            alias: alias.into(),
            session: None,
            paused: Some("Connecting…".into()),
        }
    }

    pub fn opening(&self, s: &Term) -> El {
        let message = self.paused.as_deref().unwrap_or_default();
        let theme = s.theme();
        col()
            .key("opening-remote")
            .w_full()
            .h_full()
            .padding(s.metrics.pad[0].max(16.))
            .fill(color(theme.background))
            .child(
                text(message)
                    .key("remote-state")
                    .font(s.metrics.style)
                    .color(color(theme.foreground))
                    .w_full()
                    .wrap(),
            )
    }

    pub fn status(&self, s: &Term) -> El {
        let theme = s.theme();
        let fg = color(theme.foreground);
        let style = TextStyle {
            size: 12.,
            line_height: 18.,
            ..s.metrics.ui
        };
        let background = color(mix(theme.background, theme.foreground, 0.05));
        let inset = s.metrics.pad[0].max(12.);
        let mut bar = row()
            .h(24.)
            .w_full()
            .px(inset)
            .gap(8.)
            .center_y()
            .child(
                text("Remote")
                    .font(style)
                    .color(fg.alpha(crate::view::quiet(s))),
            )
            .child(
                text(&self.alias)
                    .key("remote-alias")
                    .font(style)
                    .color(fg)
                    .min_w(0.)
                    .truncate(),
            );
        if let Some(session) = self.session {
            bar = bar.child(
                text(format!("s{session}"))
                    .font(style)
                    .color(fg.alpha(crate::view::quiet(s))),
            );
        }
        if self.session.is_some()
            && let Some(message) = &self.paused
        {
            let state = text(message)
                .key("remote-state")
                .font(style)
                .color(fg)
                .min_w(0.);
            let needed = 140.
                + rune::text::advance(&self.alias, style)
                + rune::text::advance(message, style);
            if s.area[2] > 0. && s.area[2] < needed {
                return col()
                    .key("remote-status")
                    .w_full()
                    .fill(background)
                    .child(bar)
                    .child(state.w_full().px(inset).wrap());
            }
            bar = bar.child(spacer()).child(state.truncate());
        }
        bar.key("remote-status").fill(background)
    }
}

impl Term {
    pub fn input_paused(&self) -> bool {
        self.remote.as_ref().is_some_and(|r| r.paused.is_some())
    }

    pub fn pause_remote(&mut self, message: String) {
        if let Some(remote) = &mut self.remote {
            remote.paused = Some(message);
            self.tab_input = Default::default();
            self.tab_drag = None;
            self.tab_offset.set([0., 0.]);
            self.preedit = None;
            self.taken.clear();
            self.confirm = None;
            self.end_rename(false);
        }
    }
}

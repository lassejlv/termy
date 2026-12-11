//! iTerm2's OSC 1337 commands and OSC 21337 session status.

mod common;

use common::*;
use termy_engine::{
    Attention, CursorShape, Direction, Event, Rgb, ShellMarks, StatusState, Terminal, WindowOp,
};

fn osc(body: &str) -> String {
    format!("\x1b]1337;{body}\x07")
}

fn b64(s: &str) -> String {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in s.as_bytes().chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn events(t: &mut Terminal) -> Vec<Event> {
    t.drain_events().collect()
}

#[test]
fn marks_and_scrollback() {
    let mut t = term(10, 3);
    t.feed(format!("a\r\nb{}\r\nc\r\nd\r\ne", osc("SetMark")).as_bytes());
    assert!(
        t.line_row(1)
            .unwrap()
            .marks()
            .contains(ShellMarks::BOOKMARK)
    );
    assert_eq!(
        t.prompt_line(None, Direction::Backward),
        Some(1),
        "marks are jump targets"
    );
    assert_eq!(t.history_len(), 2);
    t.feed(osc("ClearScrollback").as_bytes());
    assert_eq!((t.history_len(), grid(&t)[2].as_str()), (0, "e........."));
}

#[test]
fn directory_host_attention_focus_and_badge() {
    let mut t = term(10, 3);
    t.feed(osc("CurrentDir=/home/me/src").as_bytes());
    t.feed(osc("RemoteHost=me@box.example").as_bytes());
    t.feed(osc("RequestAttention=yes").as_bytes());
    t.feed(osc("RequestAttention=fireworks").as_bytes());
    t.feed(osc("RequestAttention=no").as_bytes());
    t.feed(osc("StealFocus").as_bytes());
    t.feed(osc(&format!("SetBadgeFormat={}", b64("build\nmain"))).as_bytes());
    t.feed(osc(&format!("SetBadgeFormat={}", b64("bad\x1b[31m"))).as_bytes());
    assert_eq!(
        events(&mut t),
        [
            Event::Cwd("/home/me/src".into()),
            Event::RemoteHost("me@box.example".into()),
            Event::Attention(Attention::Continuous),
            Event::Attention(Attention::Once),
            Event::Attention(Attention::Stop),
            Event::WindowOp(WindowOp::Raise),
            Event::Badge("build\nmain".into()),
        ]
    );
    assert_eq!(t.badge(), "build\nmain");
    t.feed(osc("CurrentDir=").as_bytes());
    t.feed(osc(&format!("RemoteHost={}", "h".repeat(600))).as_bytes());
    assert_eq!(events(&mut t), []);
}

#[test]
fn user_variables() {
    let mut t = term(10, 3);
    t.feed(osc(&format!("SetUserVar=git.branch={}", b64("main"))).as_bytes());
    t.feed(osc(&format!("SetUserVar=bad name={}", b64("x"))).as_bytes());
    t.feed(osc(&format!("SetUserVar=ctl={}", b64("a\rb"))).as_bytes());
    assert_eq!(t.user_var("git.branch"), Some("main"));
    assert_eq!(t.user_vars().count(), 1);
    assert_eq!(
        events(&mut t),
        [Event::UserVar {
            name: "git.branch".into()
        }]
    );
    t.feed(osc(&format!("ReportVariable={}", b64("user.git.branch"))).as_bytes());
    t.feed(osc(&format!("ReportVariable={}", b64("session.name"))).as_bytes());
    assert_eq!(
        reply(&mut t),
        format!(
            "\x1b]1337;ReportVariable={}\x07\x1b]1337;ReportVariable=\x07",
            b64("main")
        )
    );
    for i in 0..70 {
        t.feed(osc(&format!("SetUserVar=v{i}={}", b64("x"))).as_bytes());
    }
    assert_eq!(t.user_vars().count(), 64);
    assert_eq!(
        t.user_vars().next().map(|(n, _)| n),
        Some("v6"),
        "the oldest go first"
    );
    t.feed(b"\x1bc");
    assert_eq!(t.user_vars().count(), 0);
}

#[test]
fn cell_size_cursor_shape_and_copy() {
    let mut t = term(10, 3);
    t.feed(osc("ReportCellSize").as_bytes());
    assert_eq!(reply(&mut t), "", "unknown cell size");
    t.set_cell_pixel_size(8, 17);
    t.feed(b"\x1b]1337;ReportCellSize\x1b\\");
    assert_eq!(reply(&mut t), "\x1b]1337;ReportCellSize=17.0;8.0;1.0\x1b\\");
    t.feed(osc("CursorShape=1").as_bytes());
    assert_eq!(t.cursor().shape, CursorShape::Bar);
    t.feed(osc("CursorShape=2").as_bytes());
    assert_eq!(t.cursor().shape, CursorShape::Underline);
    t.feed(osc(&format!("Copy=:{}", b64("copied"))).as_bytes());
    assert_eq!(
        events(&mut t),
        [Event::ClipboardStore {
            selection: b'c',
            data: b"copied".to_vec()
        }]
    );
}

#[test]
fn notifications_and_colors() {
    let mut t = term(10, 3);
    let n = format!(
        "Notification=title={};subtitle={};message={}",
        b64("Build"),
        b64("main"),
        b64("passed")
    );
    t.feed(osc(&n).as_bytes());
    t.feed(osc(&format!("Notification=message={}", b64("only"))).as_bytes());
    assert_eq!(
        events(&mut t),
        [
            Event::Notification {
                title: "Build".into(),
                body: "main\npassed".into()
            },
            Event::Notification {
                title: String::new(),
                body: "only".into()
            },
        ]
    );
    t.feed(osc("SetColors=fg=f00").as_bytes());
    t.feed(osc("SetColors=bg=p3:102030").as_bytes());
    t.feed(osc("SetColors=br_blue=00ff00").as_bytes());
    t.feed(osc("SetColors=selbg=i:12").as_bytes());
    t.feed(osc("SetColors=curfg=zzz").as_bytes());
    let p = t.palette();
    assert_eq!(p.foreground, Rgb::new(255, 0, 0));
    assert_eq!(p.background, Rgb::new(0x10, 0x20, 0x30));
    assert_eq!(p.colors[12], Rgb::new(0, 255, 0));
    assert_eq!(p.selection_background, Some(Rgb::new(0, 255, 0)));
    assert_eq!(p.cursor_text, None);
}

#[test]
fn session_status_maps_onto_the_root_record() {
    let mut t = term(10, 3);
    t.feed(b"\x1b]21337;indicator=#ff8000;status=Thinking\\; hard;status-color=rgb:00/80/ff;detail=step 2\x07");
    let root = t.program_status().get("").cloned().unwrap();
    assert_eq!(root.state(), StatusState::Idle);
    assert_eq!(
        (root.title(), root.msg()),
        (Some("Thinking; hard"), Some("step 2"))
    );
    assert_eq!(root.indicator(), Some(Rgb::new(255, 128, 0)));
    assert_eq!(root.title_color(), Some(Rgb::new(0, 128, 255)));

    t.feed(b"\x1b]21337;detail=\x07");
    let root = t.program_status().get("").cloned().unwrap();
    assert_eq!(
        (root.title(), root.msg()),
        (Some("Thinking; hard"), None),
        "omitted stays, empty clears"
    );
    t.feed(b"\x1b]21337;status=\xff\x07\x1b]21337;indicator=nope\x07");
    assert_eq!(
        t.program_status().get("").unwrap().title(),
        Some("Thinking; hard"),
        "bad reports are dropped"
    );

    // expires-on=progress-end: the then- fields once the progress bar stops.
    t.feed(b"\x1b]9;4;1;50\x07\x1b]21337;status=Building;expires-on=progress-end;then-status=Built\x07");
    assert_eq!(
        t.program_status().get("").unwrap().title(),
        Some("Building")
    );
    t.feed(b"\x1b]9;4;0\x07");
    let root = t.program_status().get("").cloned().unwrap();
    assert_eq!((root.title(), root.indicator()), (Some("Built"), None));
    t.feed(b"\x1b]21337;status=x;expires-on=progress-end\x07\x1b]9;4;1;5\x07\x1b]9;4;0\x07");
    assert!(t.program_status().is_empty(), "no then- fields: cleared");

    // OSC 7501 wins.
    t.feed(b"\x1b]21337;status=old\x07\x1b]7501;state=working:id=job\x07\x1b]21337;status=new\x07");
    let ids: Vec<_> = t
        .program_status()
        .records()
        .iter()
        .map(|r| r.id().to_owned())
        .collect();
    assert_eq!(ids, ["job"]);
    t.feed(b"\x1bc\x1b]21337;status=again\x07");
    assert_eq!(
        t.program_status().get("").unwrap().title(),
        Some("again"),
        "until a reset"
    );
    assert!(events(&mut t).contains(&Event::ProgramStatus));
}

#[test]
fn tab_color() {
    let mut t = term(20, 3);
    t.feed(b"\x1b]6;1;bg;red;brightness;255\x07\x1b]6;1;bg;blue;brightness;300\x07");
    assert_eq!(t.tab_color(), Some(Rgb::new(255, 0, 255)));
    assert_eq!(
        events(&mut t).last(),
        Some(&Event::TabColor(Some(Rgb::new(255, 0, 255))))
    );
    t.feed(b"\x1b]6;1;bg;teal;brightness;9\x07\x1b]6;1;bg;green;brightness\x07");
    assert_eq!(
        t.tab_color(),
        Some(Rgb::new(255, 0, 255)),
        "bad channels are ignored"
    );
    t.feed(b"\x1b]6;1;bg;*;default\x07");
    assert_eq!(
        (t.tab_color(), events(&mut t)),
        (None, vec![Event::TabColor(None)])
    );
}

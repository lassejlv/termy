use super::*;

#[test]
fn a_split_settles_without_repeated_terminal_resizes() {
    let mut rt = runtime("prompt");
    let width = |rt: &Runtime<Term>| rt.presented("pane-1").unwrap().0[2];
    let start = width(&rt);
    press(&mut rt, Key::Command('d'), shortcut());
    let end = rt.state.tab().panes[0].rect[2];
    let grid = rt.state.tab().panes[0].size;
    let mut last = start;
    let mut between = 0;
    for _ in 0..35 {
        rt.frame(FRAME);
        let current = width(&rt);
        assert!(current <= last + 0.5 && current >= end - 0.5);
        between += usize::from(current < start - 1.0 && current > end + 1.0);
        assert_eq!(grid, rt.state.tab().panes[0].size);
        last = current;
    }
    assert!(between >= 3, "{between} intermediate widths");
    assert!((last - end).abs() < 0.5);
}

#[test]
fn reduce_motion_snaps_split_geometry() {
    let mut rt = runtime("prompt");
    rt.set_system_reduced_motion(true);
    rt.frame(FRAME);
    press(&mut rt, Key::Command('d'), shortcut());
    let target = rt.state.tab().panes[0].rect[2];
    assert!((rt.presented("pane-1").unwrap().0[2] - target).abs() <= 0.5);
}

#[test]
fn the_find_panel_enters_but_its_field_is_immediately_usable() {
    let mut rt = runtime("prompt");
    press(&mut rt, Key::Command('f'), shortcut());
    rt.frame(FRAME);
    let opacity = rt.presented("search-layer").unwrap().1;
    assert!((0.0..1.0).contains(&opacity), "opacity {opacity}");
    press(&mut rt, text("prompt"), Mods::default());
    assert_eq!(
        rt.state.pane().search.as_ref().unwrap().field.text,
        "prompt"
    );
    rt.frame(0.25);
    assert_eq!(rt.presented("search-layer").unwrap().1, 1.0);
}

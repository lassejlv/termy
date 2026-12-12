use super::*;
use gpui_kit::{AppContext, TestAppContext, WindowHandle, WindowOptions};
use termy_core::TerminalSize;

fn search_test_window(cx: &TestAppContext, buffers: &[&[u8]]) -> WindowHandle<TerminalView> {
    cx.update(|cx| {
        cx.open_window(WindowOptions::default(), |window, cx| {
            cx.new(|cx| {
                let config = AppConfig {
                    tmux_enabled: false,
                    multiplexer_enabled: false,
                    native_tab_persistence: false,
                    sidebar_enabled: false,
                    ..AppConfig::default()
                };
                let mut view = TerminalView::new_for_window(window, cx, config, true);
                for (index, output) in buffers.iter().enumerate() {
                    let size = TerminalSize::default();
                    let terminal = Terminal::new_test_display(size);
                    terminal.with_core_terminal(|core| core.set_scrollback_history(4096));
                    terminal.hydrate_output(output);
                    if let Some(tab) = view.session.tabs.first_mut() {
                        tab.panes.push(TerminalPane::new_native(
                            format!("search-pane-{index}"),
                            size.cols * index as u16,
                            0,
                            size.cols,
                            size.rows,
                            terminal,
                        ));
                    } else {
                        let id = view.allocate_tab_id();
                        view.session.tabs.push(TerminalView::create_native_tab(
                            id, terminal, size.cols, size.rows, None,
                        ));
                    }
                }
                view
            })
        })
        .unwrap()
    })
}

fn finish_debounced_search(cx: &TestAppContext) {
    cx.run_until_parked();
    cx.executor()
        .advance_clock(Duration::from_millis(SEARCH_DEBOUNCE_MS));
    cx.run_until_parked();
}

#[gpui_kit::test]
fn full_search_opens_with_viewport_matches_then_adds_large_history(cx: &mut TestAppContext) {
    let mut output = String::from("界sample sample\r\n");
    output.push_str(&"ordinary output\r\n".repeat(2048));
    output.push_str("sample");
    let window = search_test_window(cx, &[output.as_bytes()]);
    cx.update(|cx| {
        window
            .update(cx, |view, _, cx| {
                view.search_input.set_text("sample".into());
                view.open_search(cx);
                assert_eq!(view.search_state.results().count(), 1);
            })
            .unwrap();
    });

    finish_debounced_search(cx);
    cx.update(|cx| {
        window
            .update(cx, |view, _, _| {
                let matches = view.search_state.results().matches();
                let columns: Vec<_> = matches.iter().map(|m| (m.start_col, m.end_col)).collect();
                assert_eq!(columns, [(0, 6), (9, 15), (2, 8)]);
                assert_eq!(matches[1].line, matches[2].line);
                assert!(matches[1].line < matches[0].line);
            })
            .unwrap();
    });
}

#[gpui_kit::test]
fn full_search_keeps_only_the_latest_query_and_options(cx: &mut TestAppContext) {
    let output = format!("old\r\ncase\r\n    CASE\r\n{}CASE", "line\r\n".repeat(256));
    let window = search_test_window(cx, &[output.as_bytes()]);
    cx.update(|cx| {
        window
            .update(cx, |view, _, cx| {
                view.search_input.set_text("old".into());
                view.open_search(cx);
                view.search_input.set_text("CASE".into());
                view.handle_search_input_changed(cx);
                view.execute_search_command_action(CommandAction::ToggleSearchCaseSensitive, cx);
                assert_eq!(view.search_state.results().count(), 1);
            })
            .unwrap();
    });
    finish_debounced_search(cx);
    cx.update(|cx| {
        window
            .update(cx, |view, _, _| {
                let columns: Vec<_> = view
                    .search_state
                    .results()
                    .matches()
                    .iter()
                    .map(|m| m.start_col)
                    .collect();
                assert_eq!(columns, [0, 4]);
            })
            .unwrap();
    });
}

#[gpui_kit::test]
fn full_search_replaces_pending_matches_when_focus_switches_panes(cx: &mut TestAppContext) {
    let spacer = "line\r\n".repeat(256);
    let left = format!("old-target\r\n{spacer}left target");
    let right = format!("  target\r\n{spacer}right target");
    let window = search_test_window(cx, &[left.as_bytes(), right.as_bytes()]);
    cx.update(|cx| {
        window
            .update(cx, |view, _, cx| {
                view.search_input.set_text("target".into());
                view.open_search(cx);
                assert!(view.focus_pane_target("search-pane-1", cx));
                let current = view.search_state.results().current().unwrap();
                assert_eq!(current.start_col, 6);
            })
            .unwrap();
    });
    finish_debounced_search(cx);
    cx.update(|cx| {
        window
            .update(cx, |view, _, _| {
                let columns: Vec<_> = view
                    .search_state
                    .results()
                    .matches()
                    .iter()
                    .map(|m| m.start_col)
                    .collect();
                assert_eq!(columns, [6, 2]);
            })
            .unwrap();
    });
}

#[test]
fn history_scan_stops_at_a_chunk_boundary_after_cancellation_or_output() {
    let terminal = Terminal::new_test_display(TerminalSize::default());
    terminal.hydrate_output("sample line\r\n".repeat(256).as_bytes());
    let reader = terminal
        .with_core_terminal(NativeTerminal::searcher)
        .unwrap();
    let mut engine = SearchEngine::new(Default::default());
    engine.set_pattern("sample").unwrap();

    let started = Cell::new(false);
    assert!(scan_history(&reader, &engine, || started.replace(true)).is_none());

    started.set(false);
    let outcome = scan_history(&reader, &engine, || {
        if started.replace(true) {
            terminal.hydrate_output(b"next sample\r\n");
        }
        false
    });
    assert!(matches!(outcome, Some(Err(SearchReadError::Stale))));
}

#[test]
fn search_prefill_ignores_empty_selection() {
    assert_eq!(TerminalView::search_prefill_from_selection(None), None);
    assert_eq!(
        TerminalView::search_prefill_from_selection(Some("   \n\t".to_string())),
        None
    );
}

#[test]
fn search_prefill_keeps_non_empty_selection() {
    assert_eq!(
        TerminalView::search_prefill_from_selection(Some("panic: missing semicolon".into())),
        Some("panic: missing semicolon".into())
    );
}

#[test]
fn search_prefill_normalizes_multiline_selection_for_single_line_input() {
    assert_eq!(
        TerminalView::search_prefill_from_selection(Some("  line-1\r\nline-2\n  ".into())),
        Some("line-1 line-2".into())
    );
}

#[test]
fn search_counter_label_hides_empty_query_without_results() {
    assert_eq!(
        search_counter_label(0, 0, true, false, SearchHistoryStatus::Complete),
        None
    );
}

#[test]
fn search_counter_label_reports_zero_results_for_non_empty_query() {
    assert_eq!(
        search_counter_label(0, 0, false, false, SearchHistoryStatus::Complete),
        Some("No matches".to_string())
    );
}

#[test]
fn search_counter_label_reports_current_result_position() {
    assert_eq!(
        search_counter_label(3, 12, false, false, SearchHistoryStatus::Complete),
        Some("3 of 12".to_string())
    );
}

#[test]
fn search_counter_label_marks_incomplete_scans() {
    assert_eq!(
        search_counter_label(1, 4, false, false, SearchHistoryStatus::Pending),
        Some("1 of 4+".to_string())
    );
    assert_eq!(
        search_counter_label(0, 0, false, false, SearchHistoryStatus::Pending),
        Some("Searching…".to_string())
    );
    assert_eq!(
        search_counter_label(0, 0, false, true, SearchHistoryStatus::Complete),
        Some("Invalid pattern".to_string())
    );
    assert_eq!(
        search_counter_label(0, 0, false, false, SearchHistoryStatus::Unavailable),
        Some("Viewport only".to_string())
    );
}

#[test]
fn visible_search_line_range_maps_display_offset_to_buffer_lines() {
    assert_eq!(visible_search_line_range(0, 24), (0, 23));
    assert_eq!(visible_search_line_range(10, 24), (-10, 13));
}

#[test]
fn search_line_span_counts_inclusive_buffer_lines() {
    assert_eq!(search_line_span(0, 23), 24);
    assert_eq!(search_line_span(-10, 13), 24);
    assert_eq!(search_line_span(4, 3), 0);
}

fn filled_line_count(lines: &SearchLineSnapshot) -> usize {
    lines.lines().filter(|line| !line.trim().is_empty()).count()
}

#[test]
fn terminal_read_adapter_extracts_lines_for_both_runtime_variants() {
    let size = TerminalSize {
        cols: 24,
        rows: 4,
        ..TerminalSize::default()
    };

    let tmux = Terminal::new_tmux(
        size,
        TerminalOptions {
            scrollback_history: 256,
            ..TerminalOptions::default()
        },
    );
    tmux.feed_output(b"tmux-line\r\n");
    let tmux_lines = collect_search_line_texts(&tmux, 0, i32::from(size.rows) - 1);
    assert_eq!(tmux_lines.len(), usize::from(size.rows));
    assert!(
        filled_line_count(&tmux_lines) >= 1,
        "tmux terminal should expose at least one non-empty line"
    );

    let native = Terminal::new_native(size, None, None, None, None, None, None)
        .expect("native terminal should initialize for read adapter test");
    let native_lines = collect_search_line_texts(&native, 0, i32::from(size.rows) - 1);
    assert_eq!(native_lines.len(), usize::from(size.rows));
    let native_has_non_empty_buffer = native_lines.lines().any(|line| !line.is_empty());
    assert!(
        native_has_non_empty_buffer,
        "native terminal read adapter should expose at least one non-empty line buffer"
    );
}

#[test]
fn terminal_read_adapter_preserves_core_combining_characters_in_history() {
    let size = TerminalSize {
        cols: 4,
        rows: 2,
        ..TerminalSize::default()
    };
    let terminal = Terminal::new_test_display(size);
    terminal.hydrate_output("e\u{301}\r\nmid\r\nnew".as_bytes());

    let lines = collect_search_line_texts(&terminal, -1, -1);
    assert_eq!(lines.line(-1), Some("e\u{301}   "));
}

#[test]
fn terminal_read_adapter_keeps_adjacent_wide_and_joined_text_searchable() {
    let terminal = Terminal::new_test_display(TerminalSize::default());
    terminal.hydrate_output("A日本語 e\u{301} 👩🏽‍💻Z".as_bytes());
    let lines = collect_search_line_texts(&terminal, 0, 0);
    assert_eq!(lines.line(0).unwrap().trim_end(), "A日本語 e\u{301} 👩🏽‍💻Z");
}

#[test]
fn terminal_search_maps_hidden_and_separate_cells_without_resegmenting() {
    let terminal = Terminal::new_test_display(TerminalSize::default());
    terminal.hydrate_output("A\x1b[8m界\x1b[0mZ\r\n👩\x07\u{200d}💻Z".as_bytes());
    let lines = collect_search_line_texts(&terminal, 0, 1);
    let mut state = termy_core::search_engine::SearchState::new();
    state.set_query("Z");
    state.search_mapped(0, 1, |line| lines.mapped_line(line));
    let positions: Vec<_> = state
        .results()
        .matches()
        .iter()
        .map(|found| (found.line, found.start_col, found.end_col))
        .collect();
    assert_eq!(positions, [(1, 4, 5), (0, 3, 4)]);
    state.set_query("界");
    state.search_mapped(0, 1, |line| lines.mapped_line(line));
    assert!(state.results().is_empty());
}

#[test]
fn terminal_search_maps_wide_clusters_in_one_physical_column() {
    let terminal = Terminal::new_test_display(TerminalSize {
        cols: 1,
        rows: 4,
        ..Default::default()
    });
    terminal.hydrate_output("界\r\n👩🏽‍💻".as_bytes());
    let lines = collect_search_line_texts(&terminal, 0, 3);
    let mut state = termy_core::search_engine::SearchState::new();
    for query in ["界", "💻"] {
        state.set_query(query);
        state.search_mapped(0, 3, |line| lines.mapped_line(line));
        let found = &state.results().matches()[0];
        assert_eq!((found.start_col, found.end_col), (0, 1));
    }
}

#[test]
fn search_key_action_uses_shift_for_enter_navigation() {
    assert_eq!(
        search_key_action("enter", false),
        Some(SearchKeyAction::Next)
    );
    assert_eq!(
        search_key_action("enter", true),
        Some(SearchKeyAction::Previous)
    );
    assert_eq!(
        search_key_action("escape", false),
        Some(SearchKeyAction::Close)
    );
    assert_eq!(search_key_action("a", true), None);
    assert_eq!(search_key_action("up", false), Some(SearchKeyAction::Next));
    assert_eq!(
        search_key_action("down", false),
        Some(SearchKeyAction::Previous)
    );
}

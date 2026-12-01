use super::*;
use gpui_kit::prelude::FluentBuilder as _;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use termy_core::search_engine::{SearchEngine, SearchLineMapping, SearchResults};
use termy_core::{SearchReadError, TerminalSearcher};

const SEARCH_CHUNK_CELL_LIMIT: i32 = 8192;
const SEARCH_CHUNK_LINE_LIMIT: i32 = 64;
const SEARCH_HISTORY_ATTEMPTS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchKeyAction {
    Close,
    Next,
    Previous,
}

fn search_key_action(key: &str, shift_pressed: bool) -> Option<SearchKeyAction> {
    match key {
        "escape" => Some(SearchKeyAction::Close),
        "up" => Some(SearchKeyAction::Next),
        "down" => Some(SearchKeyAction::Previous),
        "enter" if shift_pressed => Some(SearchKeyAction::Previous),
        "enter" => Some(SearchKeyAction::Next),
        _ => None,
    }
}

fn search_counter_label(
    current: usize,
    total: usize,
    query_is_empty: bool,
    invalid_pattern: bool,
    history: SearchHistoryStatus,
) -> Option<String> {
    if query_is_empty {
        return None;
    }
    if invalid_pattern {
        return Some("Invalid pattern".to_string());
    }
    Some(match (history, total) {
        (SearchHistoryStatus::Pending, 0) => "Searching…".into(),
        (SearchHistoryStatus::Pending, _) => format!("{current} of {total}+"),
        (SearchHistoryStatus::Unavailable, 0) => "Viewport only".into(),
        (SearchHistoryStatus::Unavailable, _) => format!("{current} of {total} visible"),
        (SearchHistoryStatus::Complete, 0) => "No matches".into(),
        (SearchHistoryStatus::Complete, _) => format!("{current} of {total}"),
    })
}

fn visible_search_line_range(display_offset: usize, rows: u16) -> (i32, i32) {
    let first = -(i32::try_from(display_offset).unwrap_or(i32::MAX));
    let last = first.saturating_add(i32::from(rows.max(1)).saturating_sub(1));
    (first, last)
}

/// Edits that GPUI shortcuts make to the search query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SearchEditCommand {
    Copy,
    Cut,
    Undo,
    Redo,
    Paste,
    SelectAll,
    DeleteBackward,
    DeleteForward,
    MoveLeft,
    MoveRight,
    SelectLeft,
    SelectRight,
    MoveToStart,
    MoveToEnd,
    DeleteWordBackward,
    DeleteWordForward,
    DeleteToStart,
    DeleteToEnd,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SearchHistoryStatus {
    Complete,
    Pending,
    Unavailable,
}

pub(super) struct SearchWork {
    request: Option<SearchRequest>,
    permits: (flume::Sender<()>, flume::Receiver<()>),
}

impl Default for SearchWork {
    fn default() -> Self {
        let permits = flume::bounded(1);
        let _ = permits.0.try_send(());
        Self {
            request: None,
            permits,
        }
    }
}

struct SearchPermit(flume::Sender<()>);

impl Drop for SearchPermit {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

struct SearchRequest {
    cancelled: Arc<AtomicBool>,
    _task: gpui_kit::Task<()>,
}

impl Drop for SearchRequest {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn search_line_span(first: i32, last: i32) -> i32 {
    if first > last {
        0
    } else {
        last.saturating_sub(first).saturating_add(1)
    }
}

impl TerminalView {
    fn normalize_search_prefill(text: &str) -> String {
        let mut normalized = String::with_capacity(text.len());
        let mut last_was_line_break = false;
        for character in text.chars() {
            if matches!(character, '\n' | '\r') {
                if !last_was_line_break {
                    normalized.push(' ');
                }
                last_was_line_break = true;
            } else {
                normalized.push(character);
                last_was_line_break = false;
            }
        }
        normalized.trim().to_string()
    }

    fn search_prefill_from_selection(selection: Option<String>) -> Option<String> {
        selection
            .map(|text| Self::normalize_search_prefill(&text))
            .filter(|text| !text.is_empty())
    }

    pub(super) fn execute_search_command_action(
        &mut self,
        action: CommandAction,
        cx: &mut Context<Self>,
    ) -> bool {
        match action {
            CommandAction::OpenSearch => {
                self.open_search(cx);
                true
            }
            CommandAction::CloseSearch => {
                self.close_search(cx);
                true
            }
            CommandAction::SearchNext => {
                if self.search_open {
                    self.search_next(cx);
                } else {
                    self.open_search(cx);
                }
                true
            }
            CommandAction::SearchPrevious => {
                if self.search_open {
                    self.search_previous(cx);
                } else {
                    self.open_search(cx);
                }
                true
            }
            CommandAction::ToggleSearchCaseSensitive => {
                self.search_state.toggle_case_sensitive();
                if self.search_open {
                    self.perform_search(cx, false);
                }
                self.notify_search_ui(cx);
                true
            }
            CommandAction::ToggleSearchRegex => {
                self.search_state.toggle_regex_mode();
                if self.search_open {
                    self.perform_search(cx, false);
                }
                self.notify_search_ui(cx);
                true
            }
            _ => false,
        }
    }

    pub(super) fn open_search(&mut self, cx: &mut Context<Self>) {
        #[cfg(target_os = "macos")]
        {
            self.search_focus_request = self.search_focus_request.wrapping_add(1);
        }
        let prefill = Self::search_prefill_from_selection(self.selected_text());

        if self.search_open {
            if let Some(prefill) = prefill {
                self.search_input.set_text(prefill);
                self.search_input.select_all();
                self.perform_search(cx, false);
                self.reset_cursor_blink_phase();
                self.notify_search_ui(cx);
            } else {
                self.search_input.select_all();
                self.reset_cursor_blink_phase();
                self.notify_search_ui(cx);
            }
            return;
        }

        let _ = self.close_terminal_context_menu(cx);

        // Close other overlays
        if self.is_command_palette_open() {
            self.close_command_palette(cx);
        }
        if self.renaming_tab.is_some() {
            self.cancel_rename_tab(cx);
        }
        if self.renaming_workspace.is_some() {
            self.cancel_rename_workspace(cx);
        }

        self.search_open = true;
        self.search_state.open();
        if let Some(prefill) = prefill {
            self.search_input.set_text(prefill);
        }
        self.perform_search(cx, false);
        self.search_input.select_all();
        self.reset_cursor_blink_phase();
        self.notify_search_ui(cx);
    }

    pub(super) fn close_search(&mut self, cx: &mut Context<Self>) {
        if !self.search_open {
            return;
        }

        self.search_open = false;
        self.search_state.hide();
        self.search_scan_incomplete = false;
        self.search_options_open = false;
        self.search_work.request = None;
        self.clear_terminal_scrollbar_marker_cache();
        self.notify_search_ui(cx);
    }

    pub(super) fn refresh_search_if_open(&mut self, cx: &mut Context<Self>) {
        if !self.search_open {
            return;
        }
        self.perform_search(cx, false);
        self.notify_search_ui(cx);
    }

    fn notify_search_ui(&mut self, cx: &mut Context<Self>) {
        self.sync_native_search_bar();
        self.notify_overlay(cx);
        cx.notify();
    }

    fn toggle_search_options(&mut self, cx: &mut Context<Self>) {
        self.search_options_open = !self.search_options_open;
        self.notify_search_ui(cx);
    }

    /// Navigate to the next match in the result list. Since results are ordered
    /// newest-first (bottom of terminal = index 0), this moves toward older content.
    pub(super) fn search_next(&mut self, cx: &mut Context<Self>) {
        if !self.search_open || self.search_state.results().is_empty() {
            return;
        }

        self.search_state.next_match();
        self.scroll_to_current_match(cx);
        self.notify_search_ui(cx);
    }

    /// Navigate to the previous match in the result list. Since results are ordered
    /// newest-first (bottom of terminal = index 0), this moves toward newer content.
    pub(super) fn search_previous(&mut self, cx: &mut Context<Self>) {
        if !self.search_open || self.search_state.results().is_empty() {
            return;
        }

        self.search_state.previous_match();
        self.scroll_to_current_match(cx);
        self.notify_search_ui(cx);
    }

    fn scroll_to_current_match(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.search_state.results().current() else {
            return;
        };

        let Some(terminal) = self.active_terminal() else {
            return;
        };
        let size = terminal.size();
        let rows = size.rows as i32;

        let (display_offset, history_size) = terminal.scroll_state();

        // `current.line` uses terminal coordinates: negative values are scrollback.
        let viewport_row = current.line + display_offset as i32;

        if viewport_row >= 0 && viewport_row < rows {
            return;
        }

        let target_offset = if current.line < 0 {
            (-current.line) as usize
        } else {
            0
        };

        let target_offset = target_offset.min(history_size);
        let delta = target_offset as i32 - display_offset as i32;

        if delta != 0 {
            terminal.scroll_display(delta);
            self.sync_content_scroll_baseline();
            self.mark_terminal_scrollbar_activity(cx);
        }
    }

    fn perform_search(&mut self, cx: &mut Context<Self>, preserve_cursor: bool) {
        self.search_work.request = None;
        self.search_scan_incomplete = false;
        self.search_state.set_query(self.search_input.text());
        let viewport = if self.search_state.has_valid_pattern() {
            self.active_terminal().and_then(|terminal| {
                let mut text = SearchLineSnapshot::default();
                let (metadata, searcher) = terminal.with_core_terminal(|terminal| {
                    let metadata = terminal.visit_viewport_cells_locked(|_, line, col, cell| {
                        text.push_cell(line, col, TerminalCellRef(cell));
                    });
                    (metadata, terminal.searcher())
                })?;
                let (first, last) =
                    visible_search_line_range(metadata.display_offset, metadata.rows);
                let has_history = terminal.line_bounds().is_some_and(|(top, bottom)| {
                    search_line_span(top, bottom) > search_line_span(first, last)
                });
                Some((text, first, last, has_history.then_some(searcher)))
            })
        } else {
            None
        };
        let Some((viewport, first, last, searcher)) = viewport else {
            self.search_state.clear_results_preserving_query();
            self.clear_terminal_scrollbar_marker_cache();
            return;
        };
        let previous = self.search_state.results().current().cloned();
        self.search_state
            .search_mapped(first, last, |line| viewport.mapped_line(line));
        if preserve_cursor
            && let Some(previous) = previous
            && !self
                .search_state
                .restore_current_match(previous.line, previous.start_col)
        {
            self.search_state.jump_to_nearest(first);
        }
        if self.search_state.results().is_empty() {
            self.clear_terminal_scrollbar_marker_cache();
        }
        let (Some(searcher), Some(pane_id)) = (searcher, self.active_pane_id().map(str::to_owned))
        else {
            return;
        };
        self.search_scan_incomplete = true;
        let engine = self.search_state.engine().clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let (permit_sender, permits) = self.search_work.permits.clone();
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            for attempt in 1..=SEARCH_HISTORY_ATTEMPTS {
                cx.background_executor()
                    .timer(Duration::from_millis(SEARCH_DEBOUNCE_MS))
                    .await;
                if permits.recv_async().await.is_err() {
                    return;
                }
                let permit = SearchPermit(permit_sender.clone());
                let worker = searcher.clone();
                let engine = engine.clone();
                let cancelled = Arc::clone(&worker_cancelled);
                let outcome = cx
                    .background_executor()
                    .spawn(async move {
                        let _permit = permit;
                        scan_history(&worker, &engine, || cancelled.load(Ordering::Relaxed))
                    })
                    .await;
                let Some(outcome) = outcome else {
                    return;
                };
                let retry = cx.update(|cx| {
                    this.update(cx, |view, cx| {
                        if worker_cancelled.load(Ordering::Relaxed) || !view.search_open {
                            return false;
                        }
                        let active = view.active_terminal().and_then(|terminal| {
                            terminal.with_core_terminal(NativeTerminal::searcher)
                        });
                        if view.active_pane_id() != Some(pane_id.as_str())
                            || !active.is_some_and(|active| searcher.same_terminal(&active))
                        {
                            view.refresh_search_if_open(cx);
                            return false;
                        }
                        match outcome {
                            Ok((generation, results))
                                if searcher.search_metadata().generation == generation =>
                            {
                                view.install_history_matches(results, cx);
                            }
                            Err(SearchReadError::Unavailable) => {}
                            _ if attempt < SEARCH_HISTORY_ATTEMPTS => return true,
                            _ => {}
                        }
                        view.search_work.request = None;
                        view.notify_search_ui(cx);
                        false
                    })
                });
                if !matches!(retry, Ok(true)) {
                    return;
                }
            }
        });
        self.search_work.request = Some(SearchRequest {
            cancelled,
            _task: task,
        });
    }

    fn install_history_matches(&mut self, mut results: SearchResults, cx: &mut Context<Self>) {
        if let Some(previous) = self.search_state.results().current() {
            let key = (previous.line, previous.start_col);
            let index = results
                .matches()
                .partition_point(|found| (found.line, found.start_col) > key);
            if results
                .matches()
                .get(index)
                .is_some_and(|found| (found.line, found.start_col) == key)
            {
                results.jump_to(index);
            }
        }
        self.search_state.replace_results(results);
        self.search_scan_incomplete = false;
        if self.search_state.results().is_empty() {
            self.clear_terminal_scrollbar_marker_cache();
        }
        self.scroll_to_current_match(cx);
    }

    fn search_history_status(&self) -> SearchHistoryStatus {
        if !self.search_scan_incomplete {
            SearchHistoryStatus::Complete
        } else if self.search_work.request.is_some() {
            SearchHistoryStatus::Pending
        } else {
            SearchHistoryStatus::Unavailable
        }
    }

    pub(super) fn handle_search_key_down(
        &mut self,
        key: &str,
        modifiers: gpui_kit::Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let shift_pressed = modifiers.shift;
        // Cut, Undo and Redo have no binding, so they arrive as plain keys;
        // the AppKit field handles them while it has focus.
        if modifiers.platform && !modifiers.control && !modifiers.alt {
            let command = match (key, shift_pressed) {
                ("x", false) => Some(SearchEditCommand::Cut),
                ("z", false) => Some(SearchEditCommand::Undo),
                ("z", true) => Some(SearchEditCommand::Redo),
                _ => None,
            };
            if command.is_some_and(|command| self.forward_edit_to_native_search(command)) {
                return true;
            }
        }
        match search_key_action(key, shift_pressed) {
            Some(SearchKeyAction::Close) => {
                self.close_search(cx);
                true
            }
            Some(SearchKeyAction::Next) => {
                self.search_next(cx);
                true
            }
            Some(SearchKeyAction::Previous) => {
                self.search_previous(cx);
                true
            }
            None => {
                // Text input is handled elsewhere via InlineInput actions
                false
            }
        }
    }

    pub(super) fn handle_search_input_changed(&mut self, cx: &mut Context<Self>) {
        self.perform_search(cx, true);
        self.notify_search_inline_input(cx);
    }

    /// Whether AppKit draws the search bar (native tab windows on macOS).
    pub(super) fn uses_native_search_bar(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.native_search_bar.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn install_native_search_bar(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((bar, events)) = macos_native_search::NativeSearchBar::new(window) else {
            log::warn!("No AppKit view for the native search bar; using Termy's own");
            return;
        };
        self.native_search_bar = Some(bar);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            while let Ok(event) = events.recv_async().await {
                let updated = cx.update(|cx| {
                    this.update(cx, |view, cx| view.handle_native_search_event(event, cx))
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    #[cfg(target_os = "macos")]
    fn handle_native_search_event(
        &mut self,
        event: macos_native_search::NativeSearchEvent,
        cx: &mut Context<Self>,
    ) {
        use macos_native_search::NativeSearchEvent;

        if let NativeSearchEvent::QueryChanged(query) = &event {
            if let Some(bar) = self.native_search_bar.as_mut() {
                bar.note_query(query);
            }
            // The field reports a change twice (text change and action).
            if query == self.search_input.text() {
                return;
            }
        }
        if !self.search_open {
            // An edit that raced the bar closing still belongs to the query
            // the bar shows when it opens again.
            if let NativeSearchEvent::QueryChanged(query) = event {
                self.search_input.set_text(query);
            }
            return;
        }
        match event {
            NativeSearchEvent::QueryChanged(query) => {
                self.search_input.set_text(query);
                self.handle_search_input_changed(cx);
            }
            NativeSearchEvent::Next => self.search_next(cx),
            NativeSearchEvent::Previous => self.search_previous(cx),
            NativeSearchEvent::Close => self.close_search(cx),
            NativeSearchEvent::Options {
                case_sensitive,
                regex,
            } => {
                if case_sensitive != self.search_state.is_case_sensitive() {
                    self.execute_search_command_action(
                        CommandAction::ToggleSearchCaseSensitive,
                        cx,
                    );
                }
                let regex_mode = matches!(
                    self.search_state.mode(),
                    termy_core::search_engine::SearchMode::Regex
                );
                if regex != regex_mode {
                    self.execute_search_command_action(CommandAction::ToggleSearchRegex, cx);
                }
            }
        }
    }

    /// Give keyboard focus back to the terminal when the AppKit bar holds it.
    pub(super) fn release_native_search_focus(&self) {
        #[cfg(target_os = "macos")]
        if let Some(bar) = self.native_search_bar.as_ref() {
            bar.release_focus();
        }
    }

    /// Push the search state to the AppKit bar, if this window has one.
    pub(super) fn sync_native_search_bar(&mut self) {
        #[cfg(target_os = "macos")]
        {
            if self.native_search_bar.is_none() {
                return;
            }
            let (current, total) = self.search_state.results().position().unwrap_or((0, 0));
            let invalid_pattern = self.search_state.error().is_some();
            let state = macos_native_search::NativeSearchBarState {
                open: self.search_open,
                query: self.search_input.text().to_string(),
                status: search_counter_label(
                    current,
                    total,
                    self.search_input.text().is_empty(),
                    invalid_pattern,
                    self.search_history_status(),
                ),
                invalid_pattern,
                case_sensitive: self.search_state.is_case_sensitive(),
                regex: matches!(
                    self.search_state.mode(),
                    termy_core::search_engine::SearchMode::Regex
                ),
                focus_request: self.search_focus_request,
            };
            if let Some(bar) = self.native_search_bar.as_mut() {
                bar.apply(state);
            }
        }
    }

    /// Copy, Paste and Select All belong to the AppKit field while it has
    /// keyboard focus.
    pub(super) fn forward_edit_command_to_native_search(&self, action: CommandAction) -> bool {
        let command = match action {
            CommandAction::Copy => SearchEditCommand::Copy,
            CommandAction::Paste => SearchEditCommand::Paste,
            CommandAction::SelectAll => SearchEditCommand::SelectAll,
            _ => return false,
        };
        self.forward_edit_to_native_search(command)
    }

    /// GPUI matches Cmd and Ctrl shortcuts before the AppKit field sees them.
    /// While the field has keyboard focus, the edit goes to the field instead
    /// of GPUI's copy of the query.
    pub(super) fn forward_edit_to_native_search(&self, command: SearchEditCommand) -> bool {
        #[cfg(target_os = "macos")]
        {
            // The command palette draws over an open search and takes its
            // edits even if the field still has focus.
            self.search_owns_inline_input()
                && self
                    .native_search_bar
                    .as_ref()
                    .is_some_and(|bar| bar.forward_edit_command(command))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = command;
            false
        }
    }

    pub(super) fn render_search_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let overlay_style = self.overlay_style();
        let bar_bg = overlay_style.chrome_panel_background_with_floor(
            SEARCH_BAR_BG_ALPHA,
            COMMAND_PALETTE_PANEL_SOLID_ALPHA,
        );
        let input_bg = overlay_style.chrome_panel_background(SEARCH_INPUT_BG_ALPHA);
        let input_border = overlay_style.panel_foreground(0.10);
        let counter_text = overlay_style.panel_foreground(SEARCH_COUNTER_TEXT_ALPHA);
        let button_text = overlay_style.panel_foreground(SEARCH_BUTTON_TEXT_ALPHA);
        let button_hover_bg = overlay_style.chrome_panel_cursor(SEARCH_BUTTON_HOVER_BG_ALPHA);
        let button_active_bg = overlay_style.chrome_panel_cursor(0.28);
        let button_pressed_bg = overlay_style.chrome_panel_cursor(0.36);
        let strong_text = overlay_style.panel_foreground(OVERLAY_PRIMARY_TEXT_ALPHA);
        let muted_text = overlay_style.panel_foreground(OVERLAY_MUTED_TEXT_ALPHA);
        let query_empty = self.search_input.text().is_empty();
        let (current, total) = self.search_state.results().position().unwrap_or((0, 0));
        let has_error = self.search_state.error().is_some();
        let case_sensitive = self.search_state.is_case_sensitive();
        let regex_mode = matches!(
            self.search_state.mode(),
            termy_core::search_engine::SearchMode::Regex
        );
        let error_color = gpui_kit::Rgba {
            r: 0.98,
            g: 0.48,
            b: 0.48,
            a: 1.0,
        };
        let status_label = search_counter_label(
            current,
            total,
            query_empty,
            has_error,
            self.search_history_status(),
        );
        let radius = SEARCH_OVERLAY_GEOMETRY.control_radius;

        let nav_button =
            |id: &'static str, icon: &'static str, next: bool, cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .w(px(28.0))
                    .h(px(26.0))
                    .rounded(px(radius))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(button_text)
                    .hover(|style| style.bg(button_hover_bg))
                    .active(move |style| style.bg(button_pressed_bg))
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _event, _window, cx| {
                            if next {
                                this.search_next(cx);
                            } else {
                                this.search_previous(cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        gpui_kit::svg()
                            .path(gpui_kit::SharedString::from(icon))
                            .size(px(13.0))
                            .text_color(button_text),
                    )
            };

        let mode_chip = |id: &'static str,
                         label: &'static str,
                         active: bool,
                         action: CommandAction,
                         cx: &mut Context<Self>| {
            div()
                .id(id)
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(radius))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .font_weight(if active {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active { strong_text } else { button_text })
                .bg(if active {
                    button_active_bg
                } else {
                    gpui_kit::Rgba {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    }
                })
                .hover(|style| style.bg(button_hover_bg))
                .active(move |style| style.bg(button_pressed_bg))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _event, _window, cx| {
                        this.execute_search_command_action(action, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(label)
        };

        crate::ui::motion::enter_from_above(
            div()
                .id("search-bar-host")
                .absolute()
                .top(px(self.terminal_content_top_inset() + SEARCH_BAR_INSET))
                .right(px(SEARCH_BAR_INSET))
                .w(px(SEARCH_BAR_WIDTH))
                .child(
                    div()
                        .id("search-bar")
                        .w(px(SEARCH_BAR_WIDTH))
                        .min_h(px(SEARCH_BAR_HEIGHT))
                        .occlude()
                        .bg(bar_bg)
                        .rounded(px(SEARCH_OVERLAY_GEOMETRY.panel_radius))
                        .border_1()
                        .border_color(overlay_style.panel_foreground(0.10))
                        .shadow_lg()
                        .px(px(10.0))
                        .py(px(8.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_this, _event, _window, cx| {
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .h(px(30.0))
                                        .relative()
                                        .overflow_hidden()
                                        .rounded(px(SEARCH_OVERLAY_GEOMETRY.input_radius))
                                        .bg(input_bg)
                                        .border_1()
                                        .border_color(if has_error {
                                            error_color
                                        } else {
                                            input_border
                                        })
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(10.0))
                                                .top_0()
                                                .bottom_0()
                                                .w(px(14.0))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    gpui_kit::svg()
                                                        .path(gpui_kit::SharedString::from(
                                                            "icons/settings/search.svg",
                                                        ))
                                                        .size(px(13.0))
                                                        .text_color(button_text),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(32.0))
                                                .right(px(if status_label.is_some() {
                                                    132.0
                                                } else {
                                                    10.0
                                                }))
                                                .top_0()
                                                .bottom_0()
                                                .overflow_hidden()
                                                .when(query_empty, |el| {
                                                    el.child(
                                                        div()
                                                            .absolute()
                                                            .left_0()
                                                            .top_0()
                                                            .bottom_0()
                                                            .flex()
                                                            .items_center()
                                                            .text_size(px(13.0))
                                                            .text_color(muted_text)
                                                            .child("Find in terminal"),
                                                    )
                                                })
                                                .child(
                                                    div().relative().size_full().child(
                                                        self.render_inline_input_layer(
                                                            Font {
                                                                family: self.ui_font_family.clone(),
                                                                ..gpui_kit::font("")
                                                            },
                                                            px(13.0),
                                                            strong_text.into(),
                                                            overlay_style
                                                                .chrome_panel_cursor(
                                                                    SEARCH_INPUT_SELECTION_ALPHA,
                                                                )
                                                                .into(),
                                                            InlineInputAlignment::Left,
                                                            cx,
                                                        ),
                                                    ),
                                                ),
                                        )
                                        .children(status_label.map(|label| {
                                            div()
                                                .absolute()
                                                .right(px(6.0))
                                                .top(px(4.0))
                                                .bottom(px(4.0))
                                                .px(px(8.0))
                                                .rounded(px(6.0))
                                                .bg(if has_error {
                                                    let mut bg = error_color;
                                                    bg.a = 0.14;
                                                    bg
                                                } else {
                                                    overlay_style.panel_foreground(0.06)
                                                })
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .text_size(px(11.0))
                                                .text_color(if has_error {
                                                    error_color
                                                } else {
                                                    counter_text
                                                })
                                                .child(label)
                                        })),
                                )
                                .child(nav_button(
                                    "search-prev",
                                    "icons/settings/chevron-up.svg",
                                    true,
                                    cx,
                                ))
                                .child(nav_button(
                                    "search-next",
                                    "icons/settings/chevron-down.svg",
                                    false,
                                    cx,
                                ))
                                .child(
                                    div()
                                        .id("search-options")
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(radius))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(
                                            if self.search_options_open
                                                || case_sensitive
                                                || regex_mode
                                            {
                                                strong_text
                                            } else {
                                                button_text
                                            },
                                        )
                                        .bg(if self.search_options_open {
                                            button_active_bg
                                        } else if case_sensitive || regex_mode {
                                            overlay_style.panel_foreground(0.08)
                                        } else {
                                            gpui_kit::Rgba {
                                                r: 0.0,
                                                g: 0.0,
                                                b: 0.0,
                                                a: 0.0,
                                            }
                                        })
                                        .hover(|style| style.bg(button_hover_bg))
                                        .active(move |style| style.bg(button_pressed_bg))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _event, _window, cx| {
                                                this.toggle_search_options(cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(
                                            gpui_kit::svg()
                                                .path(gpui_kit::SharedString::from(
                                                    "icons/settings/more.svg",
                                                ))
                                                .size(px(14.0))
                                                .text_color(
                                                    if self.search_options_open
                                                        || case_sensitive
                                                        || regex_mode
                                                    {
                                                        strong_text
                                                    } else {
                                                        button_text
                                                    },
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("search-close")
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded(px(radius))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(button_text)
                                        .hover(|style| style.bg(button_hover_bg))
                                        .active(move |style| style.bg(button_pressed_bg))
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _event, _window, cx| {
                                                this.close_search(cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child(
                                            gpui_kit::svg()
                                                .path(gpui_kit::SharedString::from(
                                                    "icons/tab_strip/x.svg",
                                                ))
                                                .size(px(11.0))
                                                .text_color(button_text),
                                        ),
                                ),
                        )
                        .when(self.search_options_open, |bar| {
                            bar.child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(mode_chip(
                                        "search-case-sensitive",
                                        "Case",
                                        case_sensitive,
                                        CommandAction::ToggleSearchCaseSensitive,
                                        cx,
                                    ))
                                    .child(mode_chip(
                                        "search-regex",
                                        "Regex",
                                        regex_mode,
                                        CommandAction::ToggleSearchRegex,
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .flex()
                                            .items_center()
                                            .justify_end()
                                            .pr(px(4.0))
                                            .text_size(px(10.0))
                                            .text_color(muted_text)
                                            .child("↵ next  ·  ⇧↵ prev  ·  esc"),
                                    ),
                            )
                        }),
                ),
            "search-bar-enter",
        )
    }
}

#[derive(Default)]
struct SearchLineSnapshot {
    first_line: i32,
    text: String,
    lines: Vec<Option<(Range<usize>, SearchLineMapping)>>,
    previous_cell_start: usize,
}

impl SearchLineSnapshot {
    fn push_cell(&mut self, line: i32, col: usize, cell: TerminalCellRef<'_>) {
        if self.lines.is_empty() {
            self.first_line = line;
        }
        let index = (line - self.first_line) as usize;
        if index >= self.lines.len() {
            self.lines.resize_with(index + 1, || None);
        }
        let (range, mapping) = self.lines[index].get_or_insert_with(|| {
            let start = self.text.len();
            (start..start, SearchLineMapping::default())
        });
        if cell.is_trailing_wide_spacer() {
            if col > 0
                && let Some(start) = self.previous_cell_start.checked_sub(range.start)
            {
                mapping.record_cell(&self.text[range.start..], start, col - 1, 2);
            }
            return;
        }
        self.previous_cell_start = self.text.len();
        let character = cell.character();
        if cell.is_hidden() || cell.is_wide_spacer() || character == '\0' || character.is_control()
        {
            self.text.push(' ');
        } else {
            self.text.push(character);
            cell.append_combining_to(&mut self.text);
        }
        mapping.record_cell(
            &self.text[range.start..],
            self.previous_cell_start - range.start,
            col,
            1,
        );
        range.end = self.text.len();
    }

    fn mapped_line(&self, line: i32) -> Option<(&str, &SearchLineMapping)> {
        let index = usize::try_from(line.checked_sub(self.first_line)?).ok()?;
        let (range, mapping) = self.lines.get(index)?.as_ref()?;
        Some((&self.text[range.clone()], mapping))
    }

    #[cfg(test)]
    fn line(&self, line: i32) -> Option<&str> {
        self.mapped_line(line).map(|(text, _)| text)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.lines.len()
    }

    #[cfg(test)]
    fn lines(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().filter_map(|line| {
            let (range, _) = line.as_ref()?;
            self.text.get(range.clone())
        })
    }
}

fn scan_history(
    terminal: &TerminalSearcher,
    engine: &SearchEngine,
    cancelled: impl Fn() -> bool,
) -> Option<Result<(u64, SearchResults), SearchReadError>> {
    let metadata = terminal.search_metadata();
    let chunk_lines = (SEARCH_CHUNK_CELL_LIMIT / i32::from(metadata.cols.max(1)))
        .clamp(1, SEARCH_CHUNK_LINE_LIMIT);
    let mut first = -(metadata.history_size as i32);
    let last = i32::from(metadata.rows) - 1;
    let mut matches = Vec::new();
    while first <= last {
        if cancelled() {
            return None;
        }
        let end = (first + chunk_lines - 1).min(last);
        let mut text = SearchLineSnapshot::default();
        if let Err(error) = terminal.visit_search_lines(metadata, first, end, |line, col, cell| {
            text.push_cell(line, col, TerminalCellRef(cell));
        }) {
            return Some(Err(error));
        }
        engine.append_mapped_matches(first..=end, |line| text.mapped_line(line), &mut matches);
        first = end + 1;
    }
    if cancelled() {
        return None;
    }
    matches.reverse();
    Some(Ok((
        metadata.generation,
        SearchResults::from_matches(matches),
    )))
}

#[cfg(test)]
fn collect_search_line_texts(terminal: &Terminal, first: i32, last: i32) -> SearchLineSnapshot {
    let mut text = SearchLineSnapshot::default();
    terminal.for_each_line_cell_range(first, last, |_, line, col, cell| {
        text.push_cell(line, col, cell);
    });
    text
}

#[cfg(test)]
mod tests {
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
                    let columns: Vec<_> =
                        matches.iter().map(|m| (m.start_col, m.end_col)).collect();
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
                    view.execute_search_command_action(
                        CommandAction::ToggleSearchCaseSensitive,
                        cx,
                    );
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
}

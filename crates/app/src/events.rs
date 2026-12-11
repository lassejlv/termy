//! What programs tell the window, read from every pane's terminal on each wake: titles, the
//! working directory, the clipboard (OSC 52), notifications and the bell, progress and status,
//! pointer shapes and screen resizes.

use std::path::PathBuf;
use std::time::Duration;

use rune::Tx;
use termy_engine::{Attention, Direction, Event, Terminal};

use crate::app::{Term, View};
use crate::layout::PaneId;

/// How long the visual bell tints the window.
const BELL: f64 = 0.12;

impl Term {
    /// Hands every pane's terminal events to the window: titles (the tab's label, and the
    /// window's for the current tab), clipboard writes and reads (OSC 52), the working
    /// directory (OSC 7), what programs report (progress, status, pointer shapes), and
    /// requests for attention (the bell at the volume DECSWBV left it, OSC 9/777/99
    /// notifications, OSC 1337 RequestAttention), which mark their tab (notify.rs) or, for a
    /// bell in the pane being looked at, tint the window; and how a pane looks (OSC 50 fonts,
    /// OSC 1337 badges, OSC 6 tab colours). Returns whether anything drawn changed.
    pub(crate) fn events(&mut self, now: f64, tx: &mut Tx) -> bool {
        let (mut bells, mut notified, mut resize, mut titled) =
            (Vec::new(), Vec::new(), None, false);
        let mut messages = Vec::new();
        let (active, current) = (self.active, self.tab().focus);
        let alone = self.tabs.len() == 1 && self.tabs[0].panes.len() == 1;
        let mut reads = Vec::new();
        let mut mime_reads = Vec::new();
        let (mut progress, mut statuses) = (Vec::new(), Vec::new());
        let mut notes = Vec::new();
        let (mut fonts, mut attention) = (Vec::new(), Vec::new());
        let (mut shaped, mut restyled) = (false, false);
        for (t, tab) in self.tabs.iter_mut().enumerate() {
            for pane in &mut tab.panes {
                let (mut cwd, mut title, mut request) = (None, None, None);
                let mut marks = None;
                let mut shape_set = None;
                let mut tint = None;
                let (mut mime_read, mut mime_write) = (false, false);
                let (mut vars, mut contexts) = (false, false);
                let (mut logging, mut rotate) = (None, false);
                let id = pane.id;
                pane.backend.with_terminal(|t| {
                    let rings = t.bell_volume() > 1;
                    for event in t.drain_events() {
                        match event {
                            Event::Bell if rings => bells.push(id),
                            Event::Badge(text) => {
                                pane.badge = text;
                                restyled = true;
                            }
                            Event::TabColor(color) => tint = Some(color),
                            Event::FontChange(request) => fonts.push((id, request)),
                            Event::Attention(asked) => attention.push((id, asked)),
                            Event::RemoteHost(host) => {
                                pane.remote_host = host;
                                titled = true;
                            }
                            Event::AppId(name) => {
                                pane.program_id = name;
                                titled = true;
                            }
                            Event::UserVar { .. } => vars = true,
                            Event::Contexts => contexts = true,
                            Event::WindowOp(_) => {}
                            Event::Logging(on) => logging = Some(on),
                            Event::LogFile(_) => rotate = true,
                            Event::Cwd(path) => cwd = Some(PathBuf::from(path)),
                            Event::Title(text) => title = Some(text),
                            Event::ClipboardStore {
                                selection: b'c',
                                data,
                            } => tx.copy(String::from_utf8_lossy(&data).into_owned()),
                            Event::ClipboardLoad { selection } => {
                                reads.push((id, selection, false))
                            }
                            Event::Progress(p) => progress.push((id, p)),
                            Event::DesktopNotification(n) => notes.push((id, Note::Show(n))),
                            Event::CloseNotification { .. } => notes.push((id, Note::Close)),
                            Event::NotificationsAliveQuery { id: query } => {
                                notes.push((id, Note::Alive(query)))
                            }
                            Event::ProgramStatus => statuses.push(id),
                            Event::PointerShape(shape) => shape_set = Some(shape),
                            Event::ClipboardReadRequest { selection } => {
                                reads.push((id, selection, true))
                            }
                            Event::ClipboardWrite => mime_write = true,
                            Event::ClipboardMimeRead => mime_read = true,
                            Event::ResizeRequest { cols, rows } => request = Some((cols, rows)),
                            Event::Notification { title, body } => {
                                notified.push(id);
                                messages.push((id, title, body));
                            }
                            _ => {}
                        }
                    }
                    if vars {
                        pane.user_vars = t
                            .user_vars()
                            .map(|(key, value)| (key.to_owned(), value.chars().take(120).collect()))
                            .collect();
                        titled = true;
                    }
                    if contexts {
                        pane.context = t
                            .contexts()
                            .iter()
                            .rev()
                            .find_map(|c| {
                                [
                                    &c.name,
                                    &c.target_host,
                                    &c.hostname,
                                    &c.target_user,
                                    &c.user,
                                ]
                                .into_iter()
                                .find(|s| !s.is_empty())
                                .cloned()
                            })
                            .unwrap_or_default();
                        titled = true;
                    }
                    if mime_write
                        && let Some(write) = t.take_clipboard_write()
                        && t.clipboard_policy().write
                    {
                        crate::clipboard::write_mime(write, tx);
                    }
                    if mime_read && let Some(read) = t.pending_clipboard_mime_read() {
                        mime_reads.push((id, read.clone()));
                    }
                    if cwd.is_some()
                        || title.is_some()
                        || t.command_line() != pane.command_line.as_deref()
                        || t.at_prompt() != pane.at_prompt
                    {
                        let line = t.command_line().map(str::to_owned);
                        marks = Some((command_running(t), line, t.at_prompt()));
                    }
                });
                if rotate || logging.is_some() {
                    let enabled = self.config.security.allow_log_file
                        && logging.unwrap_or(pane.logging.active());
                    pane.logging.update(&pane.backend, enabled, rotate);
                }
                if let Some((running, line, at_prompt)) = marks {
                    titled |= running != pane.command_running || line != pane.command_line;
                    pane.command_running = running;
                    pane.command_line = line;
                    pane.at_prompt = at_prompt;
                }
                if let Some(shape) = shape_set {
                    pane.pointer_shape = shape;
                    shaped = true;
                }
                if let Some(color) = tint {
                    pane.tab_color = color;
                    restyled = true;
                }
                if let Some(path) = cwd {
                    if t == active && pane.id == current {
                        tx.set_represented_file(Some(path.clone()));
                    }
                    pane.cwd = Some(path);
                    titled = true;
                }
                if let Some(text) = title {
                    crate::title::set(pane, text, &self.config.tabs);
                    titled = true;
                }
                // Only a window showing one pane follows a program's resize; elsewhere the
                // screen goes back to the pane's grid.
                if let Some(size) = request {
                    if alone {
                        resize = Some(size);
                    } else {
                        let (cols, rows) = pane.size;
                        pane.backend.with_terminal(|t| t.resize(cols, rows));
                    }
                }
            }
        }
        if titled {
            self.update_title(tx);
        }
        for &(id, selection, ask) in &reads {
            self.clipboard_read(id, selection, ask, tx);
        }
        let requested = !mime_reads.is_empty();
        for (id, read) in mime_reads {
            self.read_mime(id, read, tx);
        }
        for &(id, p) in &progress {
            self.progress_reported(id, p, now);
        }
        let noted = !notes.is_empty();
        for (id, note) in notes {
            match note {
                Note::Show(n) => self.desktop_notification(id, *n),
                Note::Close => self.close_notification(id),
                Note::Alive(query) => self.notifications_alive(id, &query),
            }
        }
        statuses.dedup();
        for &id in &statuses {
            self.status_changed(id, now);
        }
        if let Some((cols, rows)) = resize {
            self.program_resize(cols, rows, &rune::displays(), tx);
        }
        restyled |= !fonts.is_empty();
        for (id, request) in fonts {
            self.program_font(id, request, tx.scale());
        }
        for &(id, asked) in &attention {
            match asked {
                Attention::Stop => {
                    if let Some(window) = &self.window {
                        window.flash(false);
                    }
                }
                Attention::Once | Attention::Continuous => self.program_notified(id),
            }
        }
        let shown = |s: &Term, id: PaneId| s.focused && s.tab().visible().any(|p| p.id == id);
        let (here, elsewhere): (Vec<PaneId>, Vec<PaneId>) =
            bells.into_iter().partition(|&id| shown(self, id));
        let noticed = titled
            || !notified.is_empty()
            || !here.is_empty()
            || !elsewhere.is_empty()
            || resize.is_some()
            || !reads.is_empty()
            || requested
            || !progress.is_empty()
            || !statuses.is_empty()
            || noted
            || shaped
            || restyled
            || !attention.is_empty();
        for pane in notified.into_iter().chain(elsewhere) {
            self.program_notified(pane);
        }
        for (pane, title, body) in messages {
            self.system_notify(
                pane,
                crate::platform::system_notify::Note::message(title, body),
                false,
            );
        }

        // A bell in a pane on screen tints the window for a moment: one wake to end it, at
        // most one bell per tint.
        if here.is_empty() || self.bell.is_some() {
            return noticed;
        }
        self.bell = Some(now);
        tx.wake_after(Duration::from_secs_f64(BELL));
        true
    }

    /// A program resized the screen to `cols` x `rows` (DECCOLM, DECSCPP or XTWINOPS 8, which
    /// the engine allows only under DEC mode 40). The window follows when a window that size fits
    /// on one of `displays` at the current font size, and the next layout resizes the pty to
    /// match; otherwise (or with no display known) the screen goes back to the pane's grid.
    pub fn program_resize(
        &mut self,
        cols: u16,
        rows: u16,
        displays: &[rune::Display],
        tx: &mut Tx,
    ) {
        let (w, h) = self.pane().metrics.window_size(cols, rows);
        let h = h + self.area_top;
        let fits = displays.iter().any(|d| {
            let scale = d.scale.max(1.0) as f32;
            w <= d.size.0 as f32 / scale && h <= d.size.1 as f32 / scale
        });
        if fits {
            tx.resize_window_instant((w, h));
        } else {
            let (cols, rows) = self.pane().size;
            self.pane_mut()
                .backend
                .with_terminal(|t| t.resize(cols, rows));
        }
        self.refresh(View::Keep, true);
    }

    /// Ends the visual bell once its time is up.
    pub(crate) fn bell_done(&mut self, now: f64) -> bool {
        match self.bell {
            Some(since) if now - since >= BELL => {
                self.bell = None;
                true
            }
            _ => false,
        }
    }
}

/// A notification request from a pane, read with its other events and acted on after them.
enum Note {
    Show(Box<termy_engine::DesktopNotification>),
    Close,
    Alive(String),
}

/// Under OSC 133 marks, whether a command runs (output started, not finished); none without
/// marks.
fn command_running(t: &Terminal) -> Option<bool> {
    match t.last_command() {
        Some(command) => Some(!command.finished),
        None => t.prompt_line(None, Direction::Backward).map(|_| false),
    }
}

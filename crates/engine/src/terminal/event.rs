//! Notifications for the embedder, drained with `Terminal::drain_events`.

/// Most events queued between drains; the oldest are dropped first.
const MAX_EVENTS: usize = 64;
/// Most payload bytes (titles, paths, clipboard data, notifications) queued
/// between drains; the oldest events are dropped first.
const MAX_EVENT_BYTES: usize = 8 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// OSC 0/2, or a title popped with XTWINOPS 23.
    Title(String),
    /// BEL.
    Bell,
    /// OSC 52 write: put `data` on clipboard `selection` (`b'c'` clipboard, `b'p'` primary, ...).
    ClipboardStore { selection: u8, data: Vec<u8> },
    /// OSC 52 read under `ClipboardRead::Allow`: write `encode_clipboard_reply` with the
    /// clipboard's contents to the PTY.
    ClipboardLoad { selection: u8 },
    /// OSC 52 read under `ClipboardRead::Ask`: ask the user, then call
    /// `Terminal::answer_clipboard_read` (`Terminal::pending_clipboard_read` has the request).
    ClipboardReadRequest { selection: u8 },
    /// OSC 7: the shell's working directory.
    Cwd(String),
    /// OSC 9 (body only) or OSC 777 notify: a desktop notification.
    Notification { title: String, body: String },
    /// DECCOLM, DECSCPP or XTWINOPS 8 resized the screen to `cols` x `rows`
    /// (only while DEC private mode 40 allows it). Resize the window and the
    /// PTY to match, or call `Terminal::resize` with the window's size to undo it.
    ResizeRequest { cols: u16, rows: u16 },
    /// OSC 7501 changed the program status records: read them with
    /// `Terminal::program_status`.
    ProgramStatus,
    /// OSC 9;4 changed the progress (also `Terminal::progress`).
    Progress(super::Progress),
    /// OSC 22 changed the pointer shape for the active screen (`None`: the embedder's
    /// choice); also on a screen switch that changes it.
    PointerShape(Option<super::PointerShape>),
    /// OSC 99: a kitty desktop notification, complete (all its chunks arrived).
    DesktopNotification(Box<super::DesktopNotification>),
    /// OSC 99 `p=close`: close notification `id` if it is still showing.
    CloseNotification { id: String },
    /// OSC 99 `p=alive`: answer with `Terminal::answer_notifications_alive(id, ...)`.
    NotificationsAliveQuery { id: String },
    /// XTWINOPS or OSC 1337 StealFocus asked for a window operation. Never performed by the
    /// engine: do it only if your user allows programs to.
    WindowOp(super::WindowOp),
    /// OSC 1337 SetUserVar set user variable `name` (`Terminal::user_var`).
    UserVar { name: String },
    /// OSC 1337 RemoteHost: the `user@host` the shell runs on.
    RemoteHost(String),
    /// OSC 1337 RequestAttention: bounce the Dock icon (macOS) or flash the taskbar entry.
    Attention(super::Attention),
    /// OSC 1337 SetBadgeFormat: the badge changed (`Terminal::badge`; empty: none).
    Badge(String),
    /// OSC 50 (with `SecurityPolicy::allow_font_change`): change the window's font.
    FontChange(super::FontRequest),
    /// OSC 46 (with `SecurityPolicy::allow_log_file`): log to `path` from now on (`None`:
    /// the default file).
    LogFile(Option<String>),
    /// DEC mode 46 (with `SecurityPolicy::allow_log_file`): start or stop logging everything
    /// the program writes to the log file.
    Logging(bool),
    /// OSC 176 (foot): the application id to use (Wayland `app_id`, X11 `WM_CLASS`); empty
    /// for the default.
    AppId(String),
    /// OSC 5522: a write finished; put `Terminal::take_clipboard_write` on the clipboard.
    ClipboardWrite,
    /// OSC 5522: a read waits (`Terminal::pending_clipboard_mime_read`); answer it.
    ClipboardMimeRead,
    /// OSC 1337 `File=` without `inline=1`: the program offers the user a file named `name`
    /// (may be empty), at most 8 MiB like every event's payload. Never save it without asking.
    FileDownload { name: String, data: Vec<u8> },
    /// iTerm2's OSC 6 tab color changed (`Terminal::tab_color`; `None`: the default).
    TabColor(Option<super::Rgb>),
    /// OSC 3008 opened, updated or closed a context (`Terminal::contexts`).
    Contexts,
}

impl Event {
    /// Events with the same key supersede each other: of titles, bells,
    /// directories, sizes and each selection's clipboard requests only the
    /// latest counts. Notifications have none.
    fn key(&self) -> Option<usize> {
        match self {
            Event::Title(_) => Some(0),
            Event::Bell => Some(1),
            Event::Cwd(_) => Some(2),
            Event::ResizeRequest { .. } => Some(3),
            Event::ProgramStatus => Some(7),
            Event::Progress(_) => Some(5),
            Event::PointerShape(_) => Some(6),
            Event::DesktopNotification(_)
            | Event::CloseNotification { .. }
            | Event::NotificationsAliveQuery { .. }
            | Event::WindowOp(_)
            | Event::UserVar { .. }
            | Event::FileDownload { .. } => None,
            Event::RemoteHost(_) => Some(8),
            Event::Attention(_) => Some(9),
            Event::Badge(_) => Some(10),
            Event::AppId(_) => Some(11),
            Event::LogFile(_) => Some(12),
            Event::Logging(_) => Some(13),
            Event::FontChange(_) => None,
            Event::ClipboardWrite => Some(14),
            Event::ClipboardMimeRead => Some(15),
            Event::TabColor(_) => Some(16),
            Event::Contexts => Some(17),
            Event::ClipboardStore { selection, .. } => Some(256 + *selection as usize),
            Event::ClipboardLoad { selection } => Some(512 + *selection as usize),
            Event::ClipboardReadRequest { .. } => Some(4),
            Event::Notification { .. } => None,
        }
    }

    fn payload(&self) -> usize {
        match self {
            Event::Title(s) | Event::Cwd(s) => s.len(),
            Event::ClipboardStore { data, .. } => data.len(),
            Event::Notification { title, body } => title.len() + body.len(),
            Event::DesktopNotification(n) => n.title.len() + n.body.len(),
            Event::CloseNotification { id } | Event::NotificationsAliveQuery { id } => id.len(),
            Event::UserVar { name } => name.len(),
            Event::RemoteHost(s) | Event::Badge(s) | Event::AppId(s) => s.len(),
            Event::LogFile(path) => path.as_ref().map_or(0, String::len),
            Event::FontChange(super::FontRequest::Set { family, .. }) => family.len(),
            Event::FileDownload { name, data } => name.len() + data.len(),
            Event::Bell
            | Event::ClipboardLoad { .. }
            | Event::ClipboardReadRequest { .. }
            | Event::ResizeRequest { .. }
            | Event::ProgramStatus
            | Event::Progress(_)
            | Event::PointerShape(_)
            | Event::WindowOp(_)
            | Event::Attention(_)
            | Event::Logging(_)
            | Event::FontChange(_)
            | Event::ClipboardWrite
            | Event::ClipboardMimeRead
            | Event::TabColor(_)
            | Event::Contexts => 0,
        }
    }
}

/// Events waiting for the embedder, bounded however rarely it drains them:
/// past [`MAX_EVENTS`] or [`MAX_EVENT_BYTES`], the oldest event that a later
/// one supersedes is dropped, else the oldest event.
#[derive(Debug, Default)]
pub(super) struct Events {
    queue: Vec<Event>,
    pub mirrored: bool,
    pub image_file: bool,
    /// Payload bytes in `queue`.
    bytes: usize,
}

impl Events {
    pub fn push(&mut self, event: Event) {
        if !self.mirrored {
            self.deliver(event);
        }
    }

    pub fn deliver(&mut self, event: Event) {
        self.bytes += event.payload();
        self.queue.push(event);
        while self.queue.len() > MAX_EVENTS || self.bytes > MAX_EVENT_BYTES {
            let i = self.oldest_superseded().unwrap_or(0);
            self.bytes -= self.queue.remove(i).payload();
        }
    }

    pub fn drain(&mut self) -> std::vec::Drain<'_, Event> {
        self.bytes = 0;
        self.queue.drain(..)
    }

    fn oldest_superseded(&self) -> Option<usize> {
        let mut seen = [0u64; 12];
        let mut oldest = None;
        for (i, event) in self.queue.iter().enumerate().rev() {
            if let Some(key) = event.key() {
                let (word, bit) = (key / 64, 1 << (key % 64));
                if seen[word] & bit != 0 {
                    oldest = Some(i);
                }
                seen[word] |= bit;
            }
        }
        oldest
    }
}

impl super::Terminal {
    /// Marks this terminal as a display mirror. Only the owner may open program-
    /// supplied image files or generate host events when processing PTY output.
    pub fn set_mirror(&mut self) {
        self.events.mirrored = true;
    }

    /// Enqueues a host event received from the trusted owner of this display.
    pub fn deliver_view_event(&mut self, event: Event) {
        self.events.deliver(event);
    }

    pub(crate) fn took_image_file(&mut self) -> bool {
        std::mem::take(&mut self.events.image_file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(i: usize) -> Event {
        Event::Notification {
            title: String::new(),
            body: i.to_string(),
        }
    }

    #[test]
    fn short_queues_keep_every_event() {
        let mut events = Events::default();
        let all = [
            Event::Title("a".into()),
            Event::Bell,
            Event::Title("b".into()),
            Event::Bell,
        ];
        for event in all.clone() {
            events.push(event);
        }
        assert_eq!(events.drain().collect::<Vec<_>>(), all);
    }

    #[test]
    fn full_queues_drop_superseded_events_then_the_oldest() {
        let mut events = Events::default();
        for i in 0..1000 {
            events.push(Event::Bell);
            events.push(Event::Title(format!("t{i}")));
            events.push(note(i));
        }
        let kept: Vec<_> = events.drain().collect();
        assert_eq!(kept.len(), MAX_EVENTS);
        assert_eq!(kept.iter().filter(|e| e.key().is_some()).count(), 2);
        assert_eq!(
            &kept[MAX_EVENTS - 3..],
            [Event::Bell, Event::Title("t999".into()), note(999)]
        );
        assert_eq!(kept[0], note(1000 - (MAX_EVENTS - 2)));

        for _ in 0..10 {
            events.push(Event::Cwd("/".repeat(1 << 20)));
            for selection in *b"cp" {
                events.push(Event::ClipboardStore {
                    selection,
                    data: vec![0; 3 << 20],
                });
            }
        }
        assert!(events.bytes <= MAX_EVENT_BYTES);
        let kept: Vec<_> = events.drain().collect();
        assert_eq!(kept.iter().map(Event::payload).sum::<usize>(), 7 << 20);
        assert_eq!(
            kept.iter().filter_map(Event::key).collect::<Vec<_>>(),
            [2, 256 + 99, 256 + 112]
        );
        assert_eq!(events.bytes, 0);
    }
}

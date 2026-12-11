//! Notifications for the embedder, drained with `Terminal::drain_events`.

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// OSC 0/2, or a title popped with XTWINOPS 23.
    Title(String),
    /// BEL.
    Bell,
    /// OSC 52 write: put `data` on clipboard `selection` (`b'c'` clipboard, `b'p'` primary, ...).
    ClipboardStore { selection: u8, data: Vec<u8> },
    /// OSC 52 read request. Answer with `osc52_reply` written to the PTY, or ignore it.
    ClipboardLoad { selection: u8 },
    /// OSC 7: the shell's working directory.
    Cwd(String),
    /// OSC 9 (body only) or OSC 777 notify: a desktop notification.
    Notification { title: String, body: String },
    /// DECCOLM, DECSCPP or XTWINOPS 8 resized the screen to `cols` x `rows`
    /// (only while DEC private mode 40 allows it). Resize the window and the
    /// PTY to match, or call `Terminal::resize` with the window's size to undo it.
    ResizeRequest { cols: u16, rows: u16 },
}

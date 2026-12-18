//! OSC 52 under each clipboard policy.

use termy_engine::{ClipboardPolicy, ClipboardRead, Event, Terminal, TerminalOptions};

#[test]
fn osc52_follows_the_clipboard_policy() {
    let read = b"\x1b]52;c;?\x07";
    let write = b"\x1b]52;c;aGk=\x07";
    let events = |t: &mut Terminal| t.drain_events().collect::<Vec<_>>();

    let mut t = Terminal::new(TerminalOptions::default());
    t.set_clipboard_policy(ClipboardPolicy {
        read: ClipboardRead::Ask,
        write: false,
    });
    t.feed(write);
    t.feed(b"\x1b]52;p;?\x07");
    t.feed(read);
    // Only the newest request waits; the embedder sees each.
    assert_eq!(
        events(&mut t),
        [
            Event::ClipboardReadRequest { selection: b'p' },
            Event::ClipboardReadRequest { selection: b'c' }
        ]
    );
    assert_eq!(t.pending_clipboard_read(), Some(b'c'));
    assert!(t.answer_clipboard_read(Some(b"hi")));
    assert_eq!(t.take_output().unwrap(), b"\x1b]52;c;aGk=\x1b\\");
    assert_eq!(t.pending_clipboard_read(), None);
    assert!(!t.answer_clipboard_read(Some(b"again")));

    t.feed(read);
    assert!(t.answer_clipboard_read(None));
    assert_eq!(t.take_output(), None);

    t.feed(read);
    t.set_clipboard_policy(ClipboardPolicy {
        read: ClipboardRead::Deny,
        write: true,
    });
    assert_eq!(t.pending_clipboard_read(), None);
    events(&mut t);
    t.feed(read);
    t.feed(write);
    assert_eq!(
        events(&mut t),
        [Event::ClipboardStore {
            selection: b'c',
            data: b"hi".to_vec()
        }]
    );

    t.set_clipboard_policy(ClipboardPolicy {
        read: ClipboardRead::Allow,
        write: true,
    });
    t.feed(read);
    assert_eq!(events(&mut t), [Event::ClipboardLoad { selection: b'c' }]);
    assert_eq!(t.clipboard_policy().read, ClipboardRead::Allow);

    let options = TerminalOptions {
        clipboard: ClipboardPolicy {
            read: ClipboardRead::Ask,
            write: true,
        },
        ..TerminalOptions::default()
    };
    let mut t = Terminal::new(options);
    t.feed(b"\x1bc");
    t.feed(read);
    assert_eq!(
        t.pending_clipboard_read(),
        Some(b'c'),
        "RIS keeps the policy"
    );
}

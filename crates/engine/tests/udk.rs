//! User-defined keys (DECUDK), under the security policy.

mod common;

use common::*;
use termy_engine::{Key, KeyEvent, Mods, SecurityPolicy, Terminal, TerminalOptions};

fn allowed() -> Terminal {
    Terminal::new(TerminalOptions {
        cols: 20,
        rows: 4,
        security: SecurityPolicy {
            allow_udk: true,
            ..Default::default()
        },
        ..Default::default()
    })
}

fn key(t: &Terminal, n: u8, mods: Mods) -> Vec<u8> {
    let mut out = Vec::new();
    t.encode_key(&KeyEvent::new(Key::F(n), mods), &mut out);
    out
}

#[test]
fn shifted_function_keys_send_the_definitions() {
    let mut t = allowed();
    // F6 = "ls\r", F20 = "hi"; Pl 1 leaves the keys unlocked.
    t.feed(b"\x1bP0;1|17/6C730D;34/6869\x1b\\");
    assert_eq!(
        t.user_defined_key(Key::F(6), Mods::SHIFT),
        Some(&b"ls\r"[..])
    );
    assert_eq!(key(&t, 6, Mods::SHIFT), b"ls\r");
    assert_eq!(key(&t, 20, Mods::SHIFT), b"hi");
    assert_eq!(
        key(&t, 6, Mods::NONE),
        b"\x1b[17~",
        "unshifted keys are unchanged"
    );
    assert_eq!(key(&t, 7, Mods::SHIFT), b"\x1b[18;2~", "undefined keys too");
    // Pc 1 keeps the other keys; an empty string clears one.
    t.feed(b"\x1bP1;1|18/41;34/\x1b\\");
    assert_eq!(
        (key(&t, 6, Mods::SHIFT), key(&t, 7, Mods::SHIFT)),
        (b"ls\r".to_vec(), b"A".to_vec())
    );
    assert_eq!(t.user_defined_key(Key::F(20), Mods::SHIFT), None);
    // Pc 0 clears them all.
    t.feed(b"\x1bP0;1|19/42\x1b\\");
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), None);
    assert_eq!(t.user_defined_key(Key::F(8), Mods::SHIFT), Some(&b"B"[..]));
}

#[test]
fn locking_and_reports() {
    let mut t = allowed();
    t.feed(b"\x1b[?25n");
    assert_eq!(reply(&mut t), "\x1b[?20n");
    t.feed(b"\x1bP|17/41\x1b\\\x1b[?25n");
    assert_eq!(reply(&mut t), "\x1b[?21n", "Pl 0 locks");
    t.feed(b"\x1bP0;1|17/42\x1b\\");
    assert_eq!(
        t.user_defined_key(Key::F(6), Mods::SHIFT),
        Some(&b"A"[..]),
        "locked"
    );
    t.feed(b"\x1bc");
    assert_eq!(
        t.user_defined_key(Key::F(6), Mods::SHIFT),
        Some(&b"A"[..]),
        "RIS keeps them"
    );
    t.unlock_user_defined_keys(false);
    t.feed(b"\x1bP1;1|17/42\x1b\\");
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), Some(&b"B"[..]));
    t.unlock_user_defined_keys(true);
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), None);
}

#[test]
fn bad_definitions_and_limits() {
    let mut t = allowed();
    // Odd hex, a bad digit, an unknown selector, no slash: each skipped; the good one kept.
    t.feed(b"\x1bP0;1|17/414;18/4G;22/41;19;20/43\x1b\\");
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), None);
    assert_eq!(t.user_defined_key(Key::F(7), Mods::SHIFT), None);
    assert_eq!(t.user_defined_key(Key::F(9), Mods::SHIFT), Some(&b"C"[..]));
    // 1 KiB per key; 4 KiB in all.
    let long = "41".repeat(1025);
    t.feed(format!("\x1bP0;1|17/{long}\x1b\\").as_bytes());
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), None);
    let kib = "41".repeat(1024);
    t.feed(format!("\x1bP0;1|17/{kib};18/{kib};19/{kib};20/{kib};21/41\x1b\\").as_bytes());
    assert!(
        t.user_defined_key(Key::F(9), Mods::SHIFT)
            .is_some_and(|k| k.len() == 1024)
    );
    assert_eq!(
        t.user_defined_key(Key::F(10), Mods::SHIFT),
        None,
        "over 4 KiB"
    );
}

#[test]
fn authorizing_a_key_mid_sequence_cannot_activate_a_denied_definition() {
    let mut t = term(20, 4);
    let enabled = SecurityPolicy {
        allow_udk: true,
        ..Default::default()
    };
    t.feed(b"\x1bP0;1|17/41");
    t.set_security_policy(enabled);
    t.feed(b"\x1b\\");
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), None);
    t.feed(b"\x1bP0;1|17/42");
    t.set_security_policy(SecurityPolicy::default());
    t.set_security_policy(enabled);
    t.feed(b"\x1b\\");
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), None);
}

#[test]
fn not_without_the_policy() {
    let mut t = term(20, 4);
    t.feed(b"\x1bP0;1|17/41\x1b\\");
    assert_eq!(t.user_defined_key(Key::F(6), Mods::SHIFT), None);
    let mut t = allowed();
    t.feed(b"\x1bP0;1|17/41\x1b\\");
    t.set_security_policy(SecurityPolicy::default());
    assert_eq!(
        key(&t, 6, Mods::SHIFT),
        b"\x1b[17;2~",
        "a later policy hides them"
    );
}

use super::*;

/// Records actions as strings; adjacent prints merge so any input split logs the same.
#[derive(Default)]
struct Log {
    events: Vec<String>,
    text: String,
    dcs: Vec<u8>,
}

impl Log {
    fn flush(&mut self) {
        if !self.text.is_empty() {
            self.events.push(format!("print {:?}", self.text));
            self.text.clear();
        }
    }

    fn push(&mut self, event: String) {
        self.flush();
        self.events.push(event);
    }
}

fn inter(i: &[u8]) -> String {
    String::from_utf8_lossy(i).into_owned()
}

impl Perform for Log {
    fn print(&mut self, c: char) {
        self.text.push(c);
    }

    fn print_ascii(&mut self, bytes: &[u8]) {
        assert!(bytes.iter().all(|b| (0x20..=0x7e).contains(b)));
        self.text.push_str(std::str::from_utf8(bytes).unwrap());
    }

    fn execute(&mut self, byte: u8) {
        self.push(format!("exec {byte:#04x}"));
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8) {
        let ignore = if ignore { " ignore" } else { "" };
        self.push(format!(
            "csi {params:?} {:?} {}{ignore}",
            inter(intermediates),
            action as char
        ));
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        let ignore = if ignore { " ignore" } else { "" };
        self.push(format!(
            "esc {:?} {}{ignore}",
            inter(intermediates),
            byte as char
        ));
    }

    fn osc_dispatch(&mut self, data: &[u8], bell_terminated: bool) {
        self.push(format!(
            "osc {:?} bel={bell_terminated}",
            String::from_utf8_lossy(data)
        ));
    }

    fn apc_dispatch(&mut self, data: &[u8]) {
        self.push(format!("apc {:?}", String::from_utf8_lossy(data)));
    }

    fn hook(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8) {
        let ignore = if ignore { " ignore" } else { "" };
        self.push(format!(
            "hook {params:?} {:?} {}{ignore}",
            inter(intermediates),
            action as char
        ));
    }

    fn put(&mut self, byte: u8) {
        self.dcs.push(byte);
    }

    fn unhook(&mut self) {
        let data = String::from_utf8_lossy(&std::mem::take(&mut self.dcs)).into_owned();
        self.push(format!("unhook {data:?}"));
    }
}

fn parse_chunks(chunks: &[&[u8]]) -> Vec<String> {
    let mut parser = Parser::new();
    let mut log = Log::default();
    for chunk in chunks {
        parser.advance(&mut log, chunk);
    }
    log.flush();
    log.events
}

fn parse(bytes: &[u8]) -> Vec<String> {
    parse_chunks(&[bytes])
}

#[track_caller]
fn check(input: &[u8], expected: &[&str]) {
    assert_eq!(
        parse(input),
        expected,
        "input {:?}",
        String::from_utf8_lossy(input)
    );
}

#[test]
fn text_and_controls() {
    check(
        b"ab\r\ncd\x07",
        &[
            "print \"ab\"",
            "exec 0x0d",
            "exec 0x0a",
            "print \"cd\"",
            "exec 0x07",
        ],
    );
    check(b"a\x7fb", &["print \"ab\""]);
}

#[test]
fn escape_sequences() {
    check(
        b"\x1b7\x1b(0\x1b#8",
        &["esc \"\" 7", "esc \"(\" 0", "esc \"#\" 8"],
    );
    check(b"\x1b\x1bD", &["esc \"\" D"]);
    check(b"\x1b\nD", &["exec 0x0a", "esc \"\" D"]);
    check(b"\x1b(((B", &["esc \"((\" B ignore"]);
    check(b"\x1b\x7fM", &["esc \"\" M"]);
}

#[test]
fn csi_params() {
    check(b"\x1b[1;2H", &["csi [[1], [2]] \"\" H"]);
    check(b"\x1b[m", &["csi [] \"\" m"]);
    check(b"\x1b[0m", &["csi [[0]] \"\" m"]);
    check(b"\x1b[;5H", &["csi [[0], [5]] \"\" H"]);
    check(b"\x1b[5;H", &["csi [[5], [0]] \"\" H"]);
    check(b"\x1b[99999999m", &["csi [[65535]] \"\" m"]);
    check(b"\x1b[?1049h", &["csi [[1049]] \"?\" h"]);
    check(b"\x1b[>4;2m", &["csi [[4], [2]] \">\" m"]);
    check(b"\x1b[1 q", &["csi [[1]] \" \" q"]);
    check(b"\x1b[?2026$p", &["csi [[2026]] \"?$\" p"]);
    check(b"\x1b[1!!!q", &["csi [[1]] \"!!\" q ignore"]);
}

#[test]
fn csi_subparams() {
    check(
        b"\x1b[38:2::255:0:10m",
        &["csi [[38, 2, 0, 255, 0, 10]] \"\" m"],
    );
    check(
        b"\x1b[4:3;58:5:196m",
        &["csi [[4, 3], [58, 5, 196]] \"\" m"],
    );
    check(b"\x1b[:1m", &["csi [[0, 1]] \"\" m"]);
}

#[test]
fn colon_forms_match_the_state_machine() {
    // Whole sequences take the fast path, byte-at-a-time feeds the state machine.
    check(b"\x1b[1:m", &["csi [[1, 0]] \"\" m"]);
    for input in [
        &b"\x1b[4:3;58:2::255:0:0mx"[..],
        b"\x1b[1:m\x1b[:m\x1b[;:;m\x1b[38:5:196;1m",
        b"\x1b[1:2:3:4:5:6:7:8:9:10:11:12:13:14:15:16:17:18:19:20:21:22:23:24:25:26:27:28:29:30:31:32:33m",
    ] {
        let chunks: Vec<&[u8]> = input.chunks(1).collect();
        assert_eq!(parse(input), parse_chunks(&chunks), "{:?}", String::from_utf8_lossy(input));
    }
}

#[test]
fn csi_param_overflow_sets_ignore() {
    let mut seq = b"\x1b[".to_vec();
    for _ in 0..MAX_PARAMS {
        seq.extend_from_slice(b"1;");
    }
    seq.extend_from_slice(b"1m");
    let events = parse(&seq);
    assert_eq!(events.len(), 1);
    assert!(events[0].ends_with("m ignore"), "{events:?}");
}

#[test]
fn csi_ignore_and_aborts() {
    check(b"\x1b[1?2hX", &["print \"X\""]);
    check(b"\x1b[1\n2H", &["exec 0x0a", "csi [[12]] \"\" H"]);
    check(b"\x1b[1\x18mX", &["exec 0x18", "print \"mX\""]);
    check(b"\x1b[1\x1amX", &["exec 0x1a", "print \"mX\""]);
    check(b"\x1b[1\x1b[2m", &["csi [[2]] \"\" m"]);
    check(b"\x1b[1\x7f2m", &["csi [[12]] \"\" m"]);
    check(b"\x1b[1\xc3m", &["csi [[1]] \"\" m"]);
    check(b"\x1b[1 2m", &[]);
}

#[test]
fn osc_strings() {
    check(b"\x1b]0;title\x07", &["osc \"0;title\" bel=true"]);
    check(b"\x1b]2;t\x1b\\", &["osc \"2;t\" bel=false", "esc \"\" \\"]);
    check(
        "\x1b]0;h\u{e9}llo \u{1f600}\x07".as_bytes(),
        &["osc \"0;h\u{e9}llo \u{1f600}\" bel=true"],
    );
    check(b"\x1b]0;a\x01b\x07", &["osc \"0;ab\" bel=true"]);
    check(b"\x1b]0;a\x18b", &["exec 0x18", "print \"b\""]);
    check(
        b"\x1b]8;;http://x;y\x07",
        &["osc \"8;;http://x;y\" bel=true"],
    );
}

#[test]
fn osc_overflow_is_dropped_and_buffer_released() {
    let mut seq = b"\x1b]52;c;".to_vec();
    seq.resize(MAX_OSC_LEN + 16, b'A');
    seq.extend_from_slice(b"\x07ok\x1b]0;t\x07");
    check(&seq, &["print \"ok\"", "osc \"0;t\" bel=true"]);
}

#[test]
fn dcs_strings() {
    check(
        b"\x1bP1$qm\x1b\\",
        &["hook [[1]] \"$\" q", "unhook \"m\"", "esc \"\" \\"],
    );
    check(
        b"\x1bP+q544e\x1b\\",
        &["hook [] \"+\" q", "unhook \"544e\"", "esc \"\" \\"],
    );
    check(
        b"\x1bPq#0\n\x18X",
        &[
            "hook [] \"\" q",
            "unhook \"#0\\n\"",
            "exec 0x18",
            "print \"X\"",
        ],
    );
    check(b"\x1bP1?2qdata\x1b\\X", &["esc \"\" \\", "print \"X\""]);
}

#[test]
fn sos_pm_are_ignored_and_apc_dispatches() {
    check(
        b"\x1b_Gf=24;AAAA\x1b\\x",
        &["apc \"Gf=24;AAAA\"", "esc \"\" \\", "print \"x\""],
    );
    check(b"\x1b_G\x07a\x18y", &["exec 0x18", "print \"y\""]);
    check(b"\x1b^pm\x07\x1b\\", &["esc \"\" \\"]);
    check(b"\x1bXsos\x18y", &["exec 0x18", "print \"y\""]);
}

#[test]
fn utf8_decoding() {
    check("é中😀".as_bytes(), &["print \"é中😀\""]);
    check(b"a\x80b", &["print \"a\u{fffd}b\""]);
    check(b"\xc0\x80", &["print \"\u{fffd}\u{fffd}\""]);
    check(b"\xe0\x80\x80", &["print \"\u{fffd}\u{fffd}\u{fffd}\""]);
    check(b"\xed\xa0\x80", &["print \"\u{fffd}\u{fffd}\u{fffd}\""]);
    check(
        b"\xf4\x90\x80\x80",
        &["print \"\u{fffd}\u{fffd}\u{fffd}\u{fffd}\""],
    );
    check(b"\xf5\xff", &["print \"\u{fffd}\u{fffd}\""]);
    check(b"\xf0\x9f\x98A", &["print \"\u{fffd}A\""]);
    check(b"\xe4\xb8\x1b[m", &["print \"\u{fffd}\"", "csi [] \"\" m"]);
    check(b"\xe4\xb8\n", &["print \"\u{fffd}\"", "exec 0x0a"]);
    check(b"\xc3\xc3\xa9", &["print \"\u{fffd}é\""]);
}

fn corpus() -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(
        "plain ascii text, ünïcödé 中文 😀👍🏽 \u{1f468}\u{200d}\u{1f469}\r\n".as_bytes(),
    );
    v.extend_from_slice(
        b"\x1b[1;31mred\x1b[0m \x1b[38:2::1:2:3mrgb\x1b[38;5;196m\x1b[m\x1b[?1049h\x1b[?25l",
    );
    v.extend_from_slice(
        b"\x1b]0;title \xe2\x9c\x93\x07\x1b]8;id=1;http://a\x1b\\link\x1b]8;;\x1b\\",
    );
    v.extend_from_slice(b"\x1bP1$qm\x1b\\\x1b_apc\x1b\\\x1b(0lqk\x1b(B\x1b7\x1b8\x1b#8");
    v.extend_from_slice(b"\xe4\xb8\x1b[2J\xf0\x9f\x98\x80\x80\xff\x1b[1\n2H\x1b[1\x18m\x07\x08\t");
    v.extend_from_slice(b"long run of printable ascii that spans many eight byte words!\r\n");
    v
}

#[test]
fn every_two_way_split_matches_unsplit() {
    let input = corpus();
    let whole = parse(&input);
    for at in 0..=input.len() {
        let (a, b) = input.split_at(at);
        assert_eq!(parse_chunks(&[a, b]), whole, "split at {at}");
    }
}

#[test]
fn byte_at_a_time_matches_unsplit() {
    let input = corpus();
    let chunks: Vec<&[u8]> = input.chunks(1).collect();
    assert_eq!(parse_chunks(&chunks), parse(&input));
}

#[test]
fn random_bytes_random_splits_match_unsplit() {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..200 {
        let len = (next() % 512) as usize;
        let alphabet =
            b"\x1b[];:?>0123456789mHq\x07\x18\\P_ ab\xc3\xa9\xe4\xb8\xad\xf0\x9f\x98\x80\x80\n";
        let input: Vec<u8> = (0..len)
            .map(|_| {
                let r = next();
                if r % 4 == 0 {
                    r as u8
                } else {
                    alphabet[(r >> 8) as usize % alphabet.len()]
                }
            })
            .collect();
        let whole = parse(&input);
        let mut chunks = Vec::new();
        let mut rest = &input[..];
        while !rest.is_empty() {
            let n = (next() as usize % 9).min(rest.len());
            let (a, b) = rest.split_at(n);
            chunks.push(a);
            rest = b;
        }
        assert_eq!(parse_chunks(&chunks), whole);
    }
}

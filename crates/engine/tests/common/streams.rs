//! Deterministic synthetic terminal output, shared by tests and benchmarks.

pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}

const WORDS: &[&str] = &[
    "the",
    "quick",
    "brown",
    "fox",
    "jumps",
    "over",
    "lazy",
    "dog",
    "terminal",
    "render",
    "buffer",
    "scroll",
    "cursor",
    "commit",
    "src/main.rs",
    "error:",
    "warning:",
    "fn",
    "let",
    "mut",
    "impl",
    "struct",
    "0x7f3a",
    "42",
    "|",
    "->",
];

/// Lines of plain ASCII words, 20-120 columns long.
pub fn ascii(len: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut out = Vec::with_capacity(len + 128);
    while out.len() < len {
        let width = 20 + rng.below(100) as usize;
        let start = out.len();
        while out.len() - start < width {
            out.extend_from_slice(rng.pick(WORDS).as_bytes());
            out.push(b' ');
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// `ls --color -la` / `git log --color` style output: SGR on every few words.
pub fn sgr_heavy(len: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut out = Vec::with_capacity(len + 256);
    let colors: &[&[u8]] = &[
        b"\x1b[01;34m",
        b"\x1b[01;32m",
        b"\x1b[33m",
        b"\x1b[1;31m",
        b"\x1b[38;5;208m",
        b"\x1b[38;2;120;200;80m",
        b"\x1b[4:3;58:2::255:0:0m",
        b"\x1b[7m",
    ];
    while out.len() < len {
        out.extend_from_slice(b"\x1b[33mcommit ");
        for _ in 0..10 {
            out.extend_from_slice(format!("{:04x}", rng.below(0x10000)).as_bytes());
        }
        out.extend_from_slice(b"\x1b[m\r\n");
        for _ in 0..rng.below(6) + 2 {
            out.extend_from_slice(b"-rw-r--r--  1 user staff  ");
            out.extend_from_slice(format!("{:>8} ", rng.below(1_000_000)).as_bytes());
            for _ in 0..rng.below(5) + 1 {
                out.extend_from_slice(rng.pick(colors));
                out.extend_from_slice(rng.pick(WORDS).as_bytes());
                out.extend_from_slice(b"\x1b[0m ");
            }
            out.extend_from_slice(b"\r\n");
        }
    }
    out
}

/// Mixed scripts: CJK, accented Latin, combining marks, emoji and ZWJ sequences.
pub fn unicode(len: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    let pieces: &[&str] = &[
        "中文字符",
        "日本語のテキスト",
        "한국어",
        "héllo wörld",
        "naïve café",
        "e\u{301}",
        "😀",
        "👍🏽",
        "👨‍👩‍👧",
        "🇩🇰",
        "❤️",
        "Ελληνικά",
        "русский",
        "عربى",
        "→ ✓ ✗ …",
        "ascii text ",
        "ｆｕｌｌ",
    ];
    let mut out = Vec::with_capacity(len + 128);
    while out.len() < len {
        for _ in 0..rng.below(8) + 2 {
            out.extend_from_slice(rng.pick(pieces).as_bytes());
            out.push(b' ');
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// Full-screen editor traffic: absolute positioning, line erases, scroll
/// regions, insert/delete line and short styled runs, as vim or htop emit.
pub fn cursor_heavy(len: usize, seed: u64, cols: u16, rows: u16) -> Vec<u8> {
    let mut rng = Rng(seed);
    let mut out = Vec::with_capacity(len + 256);
    out.extend_from_slice(b"\x1b[?1049h\x1b[?25l");
    while out.len() < len {
        match rng.below(10) {
            0 => out.extend_from_slice(
                format!("\x1b[1;{}r\x1b[{};1H\n\x1b[r", rows - 1, rows - 1).as_bytes(),
            ),
            1 => out.extend_from_slice(
                format!("\x1b[{}H\x1b[2L", rng.below(rows as u64) + 1).as_bytes(),
            ),
            2 => out.extend_from_slice(
                format!("\x1b[{}H\x1b[M", rng.below(rows as u64) + 1).as_bytes(),
            ),
            _ => {
                let row = rng.below(rows as u64) + 1;
                out.extend_from_slice(
                    format!("\x1b[{row};1H\x1b[38;5;{}m{:>4} \x1b[m", 100 + row, row).as_bytes(),
                );
                for _ in 0..rng.below(8) + 2 {
                    if rng.below(4) == 0 {
                        out.extend_from_slice(b"\x1b[1;35m");
                        out.extend_from_slice(rng.pick(WORDS).as_bytes());
                        out.extend_from_slice(b"\x1b[m");
                    } else {
                        out.extend_from_slice(rng.pick(WORDS).as_bytes());
                    }
                    out.push(b' ');
                }
                out.extend_from_slice(b"\x1b[K");
                if rng.below(3) == 0 {
                    out.extend_from_slice(
                        format!(
                            "\x1b[{};{}H",
                            rng.below(rows as u64) + 1,
                            rng.below(cols as u64) + 1
                        )
                        .as_bytes(),
                    );
                }
            }
        }
    }
    out.extend_from_slice(b"\x1b[?25h\x1b[?1049l");
    out
}

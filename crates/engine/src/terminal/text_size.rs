//! kitty's text sizing protocol (OSC 66), its width part: `OSC 66 ; w=N ; text ST` puts the
//! text in exactly N cells, so a program and the terminal agree on its width. The scale keys
//! (`s`, `n`, `d`, `v`, `h`) are checked and the text drawn at the normal size, as the protocol
//! allows; programs tell by the cursor not moving `s` cells. Parts of a character (`x`, `y`,
//! `c`, `r`) take their cells, left blank.

use super::Terminal;
use super::cluster::{Cluster, Effect};
use crate::width;

/// Longest text one escape may carry.
const MAX_TEXT: usize = 4096;

#[derive(Clone, Copy, Debug)]
struct Metadata {
    w: u8,
    /// Columns of the block a part covers (`x`, `c`), when it is a part.
    part: Option<u8>,
}

/// The metadata, or `None` when a value is out of range (the escape is then ignored).
fn metadata(meta: &[u8]) -> Option<Metadata> {
    let [mut s, mut w, mut n, mut d, mut x, mut y, mut c, mut r] = [1, 0, 0, 0, 0, 0, 0, 0];
    for pair in meta.split(|&b| b == b':').filter(|p| !p.is_empty()) {
        let eq = pair.iter().position(|&b| b == b'=')?;
        let value: u8 = std::str::from_utf8(&pair[eq + 1..]).ok()?.parse().ok()?;
        let (slot, max) = match &pair[..eq] {
            b"s" => (&mut s, 7),
            b"w" => (&mut w, 7),
            b"n" => (&mut n, 15),
            b"d" => (&mut d, 15),
            b"v" | b"h" => {
                if value > 2 {
                    return None;
                }
                continue;
            }
            b"x" => (&mut x, 48),
            b"y" => (&mut y, 6),
            b"c" => (&mut c, 49),
            b"r" => (&mut r, 7),
            _ => continue,
        };
        if value > max {
            return None;
        }
        *slot = value;
    }
    if s == 0 || d != 0 && d <= n {
        return None;
    }
    let part = if x | y | c | r != 0 {
        let (cols, rows) = (s * w, s);
        let c = if c == 0 { cols.checked_sub(x)? } else { c };
        let r = if r == 0 { rows.checked_sub(y)? } else { r };
        if w == 0 || x + c > cols || y + r > rows || c == 0 || r == 0 {
            return None;
        }
        Some(c)
    } else {
        None
    };
    Some(Metadata { w, part })
}

impl Terminal {
    /// OSC 66 ; metadata ; text.
    pub(super) fn osc_text_size(&mut self, rest: &[u8]) {
        let Some(semi) = rest.iter().position(|&b| b == b';') else {
            return;
        };
        let (Some(meta), Ok(text)) = (
            metadata(&rest[..semi]),
            std::str::from_utf8(&rest[semi + 1..]),
        ) else {
            return;
        };
        if text.len() > MAX_TEXT {
            return;
        }
        self.finish_cluster();
        match (meta.w, meta.part) {
            (_, Some(cells)) => self.blank_cells(cells),
            (0, None) => text.chars().for_each(|c| self.print(c)),
            (w @ (1 | 2), None) => self.print_in_one_cell(text, w),
            (w, None) => {
                let (prefix, used) = fitting_prefix(text, w);
                for c in prefix.chars() {
                    self.print(c);
                }
                self.finish_cluster();
                self.blank_cells(w - used);
            }
        }
        self.finish_cluster();
    }

    /// The whole text as one cell `w` (1 or 2) columns wide.
    fn print_in_one_cell(&mut self, text: &str, w: u8) {
        let mut chars = text.chars();
        let Some(first) = chars.next() else {
            return;
        };
        let props = width::props(first as u32);
        self.put_char(first, props.with_width(w));
        if !self.cluster.active() {
            return;
        }
        for c in chars {
            self.cluster
                .append(c, width::props(c as u32), &mut self.cluster_text);
        }
    }

    fn blank_cells(&mut self, n: u8) {
        for _ in 0..n {
            self.print(' ');
        }
    }
}

fn fitting_prefix(text: &str, limit: u8) -> (&str, u8) {
    let mut cluster = Cluster::default();
    let (mut start, mut used, mut width) = (0, 0, 0);
    for (offset, c) in text.char_indices() {
        let props = width::props(c as u32);
        if cluster.joins(c, props) {
            if cluster.effect(c) == Effect::Wide {
                width = 2;
            }
            cluster.skip(c, props);
        } else if props.width() != 0 {
            used += width;
            start = offset;
            width = props.width();
            cluster = Cluster::start(0, 0, c, props);
        }
        if used + width > limit {
            return (&text[..start], used);
        }
    }
    (text, used + width)
}

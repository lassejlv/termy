//! ReGIS text: strings in the built-in or a loaded alphabet, Text options and Load.

use super::lexer::Item;
use super::raster::{Mode, Write};
use super::style::write_options;
use super::{Regis, font};

impl Regis {
    pub(super) fn string(&mut self, s: &[u8]) {
        match self.command {
            b'T' => self.text_string(s),
            b'L' => {
                self.store_glyph();
                self.load_char = s.first().copied();
            }
            _ => {}
        }
    }

    pub(super) fn store_glyph(&mut self) {
        let Some(c) = self.load_char.take() else {
            return;
        };
        let mut rows = [0u8; 16];
        for (dst, src) in rows.iter_mut().zip(self.load_rows.drain(..)) {
            *dst = src.reverse_bits();
        }
        let set = &mut self.alphabets[self.load_alphabet - 1];
        set.retain(|(ch, _)| *ch != c);
        if set.len() < 96 {
            set.push((c, rows));
        }
    }

    pub(super) fn text_string(&mut self, s: &[u8]) {
        let w = self.style();
        let t = self.text;
        let (cw, ch) = t.cell;
        let angle = (t.direction as f64).to_radians();
        let (sin, cos) = angle.sin_cos();
        let advance = t.spacing.unwrap_or((
            (cw as f64 * cos).round() as i32,
            -(cw as f64 * sin).round() as i32,
        ));
        for &c in s {
            let rows = self.glyph(c, t.alphabet);
            let glyph_rows = if t.alphabet == 0 { 8 } else { 16 };
            let (sx, sy) = ((cw / 9).max(1), (ch / glyph_rows as i32).max(1));
            let solid = Write { pattern: 0xff, ..w };
            for (row, bits) in rows.iter().take(glyph_rows).enumerate() {
                for col in 0..8 {
                    if bits >> col & 1 == 0 && w.mode != Mode::Replace {
                        continue;
                    }
                    let on = bits >> col & 1 == 1;
                    let slant = (t.italic as f64).to_radians().tan()
                        * (glyph_rows - row) as f64
                        * sy as f64;
                    for dy in 0..sy {
                        for dx in 0..sx {
                            let lx = (col * sx) as f64 + dx as f64 + slant;
                            let ly = (row as i32 * sy + dy) as f64;
                            let rx = (lx * cos + ly * sin).round() as i32;
                            let ry = (-lx * sin + ly * cos).round() as i32;
                            let (px, py) = self.pixel((
                                self.pos.0.saturating_add(rx),
                                self.pos.1.saturating_add(ry),
                            ));
                            let style = if on {
                                solid
                            } else {
                                Write {
                                    negate: true,
                                    ..solid
                                }
                            };
                            self.canvas.plot(px, py, &style);
                            if self.canvas.budget == 0 {
                                self.dirty = true;
                                return;
                            }
                        }
                    }
                }
            }
            self.pos = (
                self.pos.0.saturating_add(advance.0),
                self.pos.1.saturating_add(advance.1),
            );
        }
        self.dirty = true;
    }

    pub(super) fn glyph(&self, c: u8, alphabet: usize) -> [u8; 16] {
        if alphabet > 0
            && let Some((_, rows)) = self.alphabets[alphabet - 1].iter().find(|(ch, _)| *ch == c)
        {
            return *rows;
        }
        let mut rows = [0u8; 16];
        if (0x20..0x7f).contains(&c) {
            rows[..8].copy_from_slice(&font::GLYPHS[(c - 0x20) as usize]);
        }
        rows
    }

    pub(super) fn text_options(&mut self, items: &[Item]) {
        let mut it = items.iter().peekable();
        while let Some(item) = it.next() {
            let number = |it: &mut std::iter::Peekable<std::slice::Iter<'_, Item>>| match it.peek()
            {
                Some(Item::Number(n)) => {
                    let n = *n;
                    it.next();
                    Some(n)
                }
                _ => None,
            };
            match item {
                Item::Letter(b'S') => {
                    if let Some(n) = number(&mut it) {
                        let n = n.clamp(0, 16);
                        self.text.cell = match n {
                            0 => (9, 10),
                            1 => (9, 20),
                            n => (9 * n, 15 * n),
                        };
                    } else if let Some(Item::Coord(c)) = it.peek() {
                        self.text.cell = (
                            c.x.map_or(9, |v| v.0.clamp(1, 400)),
                            c.y.map_or(20, |v| v.0.clamp(1, 400)),
                        );
                        it.next();
                    }
                }
                Item::Letter(b'M') => {
                    if let Some(Item::Coord(c)) = it.peek() {
                        let (mx, my) = (
                            c.x.map_or(1, |v| v.0.clamp(1, 16)),
                            c.y.map_or(1, |v| v.0.clamp(1, 16)),
                        );
                        self.text.cell = (9 * mx, 10 * my);
                        it.next();
                    }
                }
                Item::Letter(b'H') => {
                    if let Some(n) = number(&mut it) {
                        self.text.cell.1 = 10 * n.clamp(1, 16);
                    }
                }
                Item::Letter(b'D') => {
                    if let Some(n) = number(&mut it) {
                        self.text.direction = n.rem_euclid(360);
                    }
                }
                Item::Letter(b'I') => {
                    if let Some(n) = number(&mut it) {
                        self.text.italic = n.clamp(-45, 45);
                    }
                }
                Item::Letter(b'A') => {
                    if let Some(n) = number(&mut it) {
                        self.text.alphabet = n.clamp(0, 3) as usize;
                    }
                }
                Item::Letter(b'B') => self.saved_text = Some(self.text),
                Item::Letter(b'E') => {
                    if let Some(t) = self.saved_text.take() {
                        self.text = t;
                    }
                }
                Item::Letter(b'W') => {
                    if let Some(Item::Group(g)) = it.peek() {
                        let mut w = self.write;
                        write_options(&mut w, g, &self.colors);
                        self.temp = Some(w);
                        it.next();
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn load_options(&mut self, items: &[Item]) {
        let mut it = items.iter().peekable();
        while let Some(item) = it.next() {
            if let Item::Letter(b'A') = item {
                if let Some(Item::Number(n)) = it.peek() {
                    self.load_alphabet = (*n).clamp(1, 3) as usize;
                    it.next();
                }
                if let Some(Item::Str(name)) = it.peek() {
                    let name: String = name
                        .iter()
                        .filter(|b| b.is_ascii_graphic() || **b == b' ')
                        .take(16)
                        .map(|&b| b as char)
                        .collect();
                    self.alphabet_names[self.load_alphabet - 1] = name;
                    it.next();
                }
            }
        }
    }
}

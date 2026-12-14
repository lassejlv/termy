//! ReGIS, DEC's Remote Graphic Instruction Set (VT330/VT340, as xterm supports it): `DCS Pm p
//! ... ST` draws on an 800 x 480 bitmap that the terminal lays over its text area. Covered:
//! Position (absolute, relative, pixel vectors, saved positions), Vector (lines, dots, open
//! and closed figures), Curve (circles both ways, arcs, open and closed curves through points),
//! Fill, Text (sizes, multipliers, direction, italics, loaded alphabets), Write controls
//! (color, overlay / replace / erase / complement, patterns, multiplier, negate), Screen
//! (erase, background, addressing, color map in index, letter, HLS and RGB form, scrolling),
//! Load, Report (position, error, alphabet) and macrographs. Every string is bounded and
//! drawing stops after a pixel budget, so no input runs unbounded.

mod font;
mod lexer;
mod raster;
mod style;
mod text;

use lexer::{Coord, Item, Lexer, Token};
use raster::{Canvas, HEIGHT, UNSET, WIDTH, Write};
use style::{VT340_COLORS, color_index, color_spec, pct, write_options};

/// The bitmap's size in pixels.
pub(crate) const REGIS_WIDTH: usize = WIDTH;
pub(crate) const REGIS_HEIGHT: usize = HEIGHT;

/// Pixel writes one ReGIS string may make (about 80 full screens).
const PIXEL_BUDGET: u64 = 32 << 20;
/// Deepest macrograph nesting, and the bytes macrographs may expand to per string.
const MAX_MACRO_DEPTH: u32 = 8;
const MAX_EXPANSION: usize = 1 << 20;
const MAX_MACRO: usize = 4096;
/// Most saved positions and points of a figure.
const MAX_STACK: usize = 16;
const MAX_POINTS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Text {
    /// Character cell in pixels.
    cell: (i32, i32),
    /// Direction in degrees, counterclockwise from the right.
    direction: i32,
    /// Slant in degrees.
    italic: i32,
    /// 0 is the built-in font, 1-3 the loaded ones.
    alphabet: usize,
    /// Extra advance per character, beyond the cell, in pixels.
    spacing: Option<(i32, i32)>,
}

checkpoint!(Text {
    cell,
    direction,
    italic,
    alphabet,
    spacing
});

impl Default for Text {
    fn default() -> Self {
        Text {
            cell: (9, 20),
            direction: 0,
            italic: 0,
            alphabet: 0,
            spacing: None,
        }
    }
}

/// A figure being drawn: (B) closed or (S) open, its points.
#[derive(Debug)]
struct Figure {
    closed: bool,
    points: Vec<(i32, i32)>,
}

checkpoint!(Figure { closed, points });

pub(crate) struct Regis {
    pub reports: bool,
    lexer: Lexer,
    tokens: Vec<Token>,
    command: u8,
    canvas: Canvas,
    colors: [(u8, u8, u8); 16],
    /// Current position, logical coordinates.
    pos: (i32, i32),
    write: Write,
    /// W(...) inside another command: for that command only.
    temp: Option<Write>,
    text: Text,
    saved_text: Option<Text>,
    /// Logical coordinates of the bitmap's corners (S(A)).
    address: (i32, i32, i32, i32),
    multiplier: i32,
    positions: Vec<(i32, i32)>,
    figure: Option<Figure>,
    /// C(C): the next coordinate is a circle's center; C(A n): an arc of n degrees.
    center_mode: bool,
    arc: Option<i32>,
    /// F(...): figures fill instead of draw.
    filling: Option<Vec<(i32, i32)>>,
    macros: [Option<Vec<u8>>; 26],
    alphabets: [Vec<(u8, [u8; 16])>; 3],
    alphabet_names: [String; 3],
    load_alphabet: usize,
    load_char: Option<u8>,
    load_rows: Vec<u8>,
    expansion: usize,
    depth: u32,
    /// Something was drawn since the last `take_dirty`.
    dirty: bool,
}

checkpoint!(Regis {
    reports,
    lexer,
    tokens,
    command,
    canvas,
    colors,
    pos,
    write,
    temp,
    text,
    saved_text,
    address,
    multiplier,
    positions,
    figure,
    center_mode,
    arc,
    filling,
    macros,
    alphabets,
    alphabet_names,
    load_alphabet,
    load_char,
    load_rows,
    expansion,
    depth,
    dirty
});

impl Regis {
    pub fn new() -> Self {
        Regis {
            lexer: Lexer::default(),
            tokens: Vec::new(),
            command: 0,
            canvas: Canvas::new(),
            reports: false,
            colors: VT340_COLORS,
            pos: (0, 0),
            write: Write::default(),
            temp: None,
            text: Text::default(),
            saved_text: None,
            address: (0, 0, WIDTH as i32 - 1, HEIGHT as i32 - 1),
            multiplier: 1,
            positions: Vec::new(),
            figure: None,
            center_mode: false,
            arc: None,
            filling: None,
            macros: Default::default(),
            alphabets: Default::default(),
            alphabet_names: Default::default(),
            load_alphabet: 1,
            load_char: None,
            load_rows: Vec::new(),
            expansion: 0,
            depth: 0,
            dirty: false,
        }
    }

    /// `DCS Pm p`: a new ReGIS string; Pm 1 and 3 reset the state (not the bitmap).
    pub fn start(&mut self, reset: bool) {
        if reset {
            let (canvas, macros, alphabets) = (
                std::mem::replace(&mut self.canvas, Canvas::new()),
                std::mem::take(&mut self.macros),
                std::mem::take(&mut self.alphabets),
            );
            *self = Regis::new();
            (self.canvas, self.macros, self.alphabets) = (canvas, macros, alphabets);
        }
        self.lexer = Lexer::default();
        self.command = 0;
        self.canvas.budget = PIXEL_BUDGET;
        self.expansion = 0;
    }

    /// Runs ReGIS bytes; replies (Report) go to `reply`.
    pub fn put(&mut self, bytes: &[u8], reply: &mut Vec<u8>) {
        for &b in bytes {
            self.lexer.push(b, &mut self.tokens);
            self.drain(reply);
        }
    }

    /// The string ended.
    pub fn finish(&mut self, reply: &mut Vec<u8>) {
        // Ends whatever is open (a string waits for the byte after its quote).
        self.lexer.push(b';', &mut self.tokens);
        self.drain(reply);
    }

    /// Whether the bitmap changed since the last call.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// The bitmap as RGBA, unset pixels transparent.
    pub fn rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(WIDTH * HEIGHT * 4);
        let table: Vec<[u8; 4]> = self
            .colors
            .iter()
            .map(|&(r, g, b)| [pct(r), pct(g), pct(b), 255])
            .collect();
        for &p in &self.canvas.pixels {
            out.extend_from_slice(&if p == UNSET {
                [0; 4]
            } else {
                table[p as usize & 0xf]
            });
        }
        out
    }

    fn drain(&mut self, reply: &mut Vec<u8>) {
        for (name, body) in self.lexer.defined.drain(..) {
            if body.len() <= MAX_MACRO {
                self.macros[(name - b'A') as usize] = Some(body);
            }
        }
        if self.tokens.is_empty() {
            return;
        }
        let tokens = std::mem::take(&mut self.tokens);
        for token in tokens.iter().cloned() {
            self.token(token, reply);
        }
        let mut tokens = tokens;
        tokens.clear();
        if self.tokens.is_empty() {
            self.tokens = tokens;
        }
    }

    fn token(&mut self, token: Token, reply: &mut Vec<u8>) {
        if self.canvas.budget == 0 {
            return;
        }
        match token {
            Token::Command(c) => {
                self.end_command();
                self.command = c;
                if c == b'L' {
                    self.load_char = None;
                }
            }
            Token::End => self.end_command(),
            Token::Invoke(name) => self.invoke(name, reply),
            Token::ClearMacros => self.macros = Default::default(),
            Token::Options(items, raw) => self.options(&items, &raw, reply),
            Token::Coord(c) => self.coord(c),
            Token::Digit(d) => self.pixel_vector(d),
            Token::Str(s) => self.string(&s),
            Token::Hex(row) => {
                if self.load_char.is_some() && self.load_rows.len() < 16 {
                    self.load_rows.push(row);
                }
            }
        }
    }

    fn end_command(&mut self) {
        self.store_glyph();
        self.temp = None;
        self.center_mode = false;
        self.arc = None;
    }

    fn invoke(&mut self, name: u8, reply: &mut Vec<u8>) {
        let Some(body) = self.macros[(name - b'A') as usize].clone() else {
            return;
        };
        self.expansion += body.len();
        if self.depth >= MAX_MACRO_DEPTH || self.expansion > MAX_EXPANSION {
            return;
        }
        self.depth += 1;
        let outer = std::mem::take(&mut self.lexer);
        for &b in &body {
            self.lexer.push(b, &mut self.tokens);
            self.drain(reply);
        }
        self.lexer = outer;
        self.depth -= 1;
    }

    fn style(&self) -> Write {
        self.temp.unwrap_or(self.write)
    }

    /// Logical coordinates to bitmap pixels.
    fn pixel(&self, (x, y): (i32, i32)) -> (i32, i32) {
        let (x1, y1, x2, y2) = self.address;
        let map = |v: i32, a: i32, b: i32, size: usize| {
            let span = b as i64 - a as i64;
            let span = if span == 0 { 1 } else { span + span.signum() };
            ((v as i64 - a as i64) * size as i64 / span).clamp(-(1 << 20), 1 << 20) as i32
        };
        (map(x, x1, x2, WIDTH), map(y, y1, y2, HEIGHT))
    }

    fn resolve(&self, c: Coord) -> (i32, i32) {
        let part = |v: Option<(i32, bool)>, cur: i32| match v {
            None => cur,
            Some((n, true)) => cur.saturating_add(n),
            Some((n, false)) => n,
        };
        (part(c.x, self.pos.0), part(c.y, self.pos.1))
    }

    fn coord(&mut self, c: Coord) {
        let to = self.resolve(c);
        match self.command {
            b'P' => self.move_to(to),
            b'V' => {
                if c.x.is_none() && c.y.is_none() {
                    self.dot();
                } else {
                    self.vector_to(to);
                }
            }
            b'C' => self.curve(to),
            b'T' => {
                let rel = |v: Option<(i32, bool)>| v.map_or(0, |(n, _)| n);
                self.text.spacing = Some((rel(c.x), rel(c.y)));
            }
            b'S' => {
                let (dx, dy) = (c.x.map_or(0, |v| v.0), c.y.map_or(0, |v| v.0));
                let (px, py) = self.pixel((self.address.0 + dx, self.address.1 + dy));
                let (ox, oy) = self.pixel((self.address.0, self.address.1));
                self.canvas.scroll(ox - px, oy - py);
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn move_to(&mut self, to: (i32, i32)) {
        self.pos = to;
        if let Some(f) = self.filling.as_mut().filter(|f| f.len() < MAX_POINTS) {
            f.push(to);
        }
    }

    fn vector_to(&mut self, to: (i32, i32)) {
        let from = self.pos;
        self.pos = to;
        if let Some(figure) = self.figure.as_mut().filter(|f| f.points.len() < MAX_POINTS) {
            figure.points.push(to);
        }
        if let Some(fill) = self.filling.as_mut() {
            if fill.len() < MAX_POINTS {
                fill.push(to);
            }
            return;
        }
        let w = self.style();
        self.canvas.restart_pattern();
        let (a, b) = (self.pixel(from), self.pixel(to));
        self.canvas.line(a, b, &w);
        self.dirty = true;
    }

    fn dot(&mut self) {
        let w = self.style();
        let (x, y) = self.pixel(self.pos);
        self.canvas.restart_pattern();
        self.canvas.plot(x, y, &w);
        self.dirty = true;
    }

    /// Pixel vector d (0 right, counterclockwise in 45 degree steps), scaled by the multiplier.
    fn pixel_vector(&mut self, d: u8) {
        const DIRS: [(i32, i32); 8] = [
            (1, 0),
            (1, -1),
            (0, -1),
            (-1, -1),
            (-1, 0),
            (-1, 1),
            (0, 1),
            (1, 1),
        ];
        let (dx, dy) = DIRS[d as usize];
        let m = self.multiplier;
        let to = (
            self.pos.0.saturating_add(dx * m),
            self.pos.1.saturating_add(dy * m),
        );
        match self.command {
            b'P' => self.move_to(to),
            b'V' => self.vector_to(to),
            _ => {}
        }
    }

    fn curve(&mut self, to: (i32, i32)) {
        if let Some(figure) = self.figure.as_mut() {
            if figure.points.len() < MAX_POINTS {
                figure.points.push(to);
            }
            return;
        }
        let (center, edge) = if self.center_mode {
            (to, self.pos)
        } else {
            (self.pos, to)
        };
        let dx = edge.0 as f64 - center.0 as f64;
        let dy = center.1 as f64 - edge.1 as f64;
        let radius = dx.hypot(dy);
        let start = dy.atan2(dx).to_degrees();
        let sweep = self.arc.unwrap_or(360).clamp(-360, 360);
        let steps = ((radius * std::f64::consts::TAU * sweep.abs() as f64 / 360.0) / 2.0)
            .clamp(8.0, 4096.0) as i32;
        if !self.canvas.charge(steps as u64) {
            return;
        }
        let points: Vec<(i32, i32)> = (0..=steps)
            .map(|i| {
                let a = (start + sweep as f64 * i as f64 / steps as f64).to_radians();
                (
                    (center.0 as f64 + radius * a.cos()).round() as i32,
                    (center.1 as f64 - radius * a.sin()).round() as i32,
                )
            })
            .collect();
        if let Some(fill) = self.filling.as_mut() {
            fill.extend(points.iter().take(MAX_POINTS.saturating_sub(fill.len())));
            return;
        }
        self.polyline(&points);
    }

    fn polyline(&mut self, points: &[(i32, i32)]) {
        let w = self.style();
        self.canvas.restart_pattern();
        for pair in points.windows(2) {
            let (a, b) = (self.pixel(pair[0]), self.pixel(pair[1]));
            self.canvas.line(a, b, &w);
        }
        self.dirty = true;
    }

    /// The end of a (B) or (S) figure.
    fn end_figure(&mut self) {
        let Some(figure) = self.figure.take() else {
            return;
        };
        if self.command == b'C' {
            let mut points = figure.points;
            if figure.closed
                && let Some(&first) = points.first()
            {
                points.push(first);
            }
            let smooth = spline(&points);
            if let Some(fill) = self.filling.as_mut() {
                fill.extend(smooth.iter().take(MAX_POINTS.saturating_sub(fill.len())));
            } else {
                self.polyline(&smooth);
            }
            self.pos = *points.last().unwrap_or(&self.pos);
        } else if figure.closed
            && let Some(&first) = figure.points.first()
        {
            self.vector_to(first);
        }
    }

    fn options(&mut self, items: &[Item], raw: &[u8], reply: &mut Vec<u8>) {
        match self.command {
            b'W' => {
                let mut w = self.write;
                write_options(&mut w, items, &self.colors);
                self.write = w;
            }
            b'S' => self.screen_options(items),
            b'T' => self.text_options(items),
            b'L' => self.load_options(items),
            b'R' => self.report(items, reply),
            b'F' => self.fill(raw, reply),
            b'P' | b'V' | b'C' => self.figure_options(items),
            _ => {}
        }
    }

    fn figure_options(&mut self, items: &[Item]) {
        let mut it = items.iter().peekable();
        while let Some(item) = it.next() {
            match item {
                Item::Letter(b'B' | b'S') if self.command == b'P' => {
                    if self.positions.len() < MAX_STACK {
                        self.positions.push(self.pos);
                    }
                }
                Item::Letter(b'E') if self.command == b'P' => {
                    if let Some(p) = self.positions.pop() {
                        self.pos = p;
                    }
                }
                Item::Letter(l @ (b'B' | b'S')) => {
                    let closed = *l == b'B';
                    self.figure = Some(Figure {
                        closed,
                        points: vec![self.pos],
                    });
                }
                Item::Letter(b'E') => self.end_figure(),
                Item::Letter(b'C') if self.command == b'C' => self.center_mode = true,
                Item::Letter(b'A') if self.command == b'C' => {
                    if let Some(Item::Number(n)) = it.peek() {
                        self.arc = Some(*n);
                        it.next();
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
                Item::Letter(b'P') => {
                    if let Some(Item::Number(n)) = it.peek() {
                        self.multiplier = (*n).clamp(0, 1000);
                        it.next();
                    }
                }
                _ => {}
            }
        }
    }

    fn fill(&mut self, raw: &[u8], reply: &mut Vec<u8>) {
        if self.filling.is_some() || self.depth >= MAX_MACRO_DEPTH {
            return;
        }
        let command = self.command;
        self.filling = Some(vec![self.pos]);
        self.depth += 1;
        let outer = std::mem::take(&mut self.lexer);
        for &b in raw {
            self.lexer.push(b, &mut self.tokens);
            self.drain(reply);
        }
        self.lexer.push(b';', &mut self.tokens);
        self.drain(reply);
        self.lexer = outer;
        self.depth -= 1;
        self.command = command;
        let points: Vec<(i32, i32)> = self
            .filling
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|p| self.pixel(p))
            .collect();
        let w = self.style();
        self.canvas.restart_pattern();
        self.canvas.fill(&points, &w);
        self.dirty = true;
    }

    fn screen_options(&mut self, items: &[Item]) {
        let mut it = items.iter().peekable();
        while let Some(item) = it.next() {
            match item {
                Item::Letter(b'E') => {
                    self.canvas.erase();
                    self.dirty = true;
                }
                Item::Letter(b'I') => {
                    if let Some(next) = it.next()
                        && let Some(c) = color_index(next, &self.colors)
                    {
                        self.canvas.background = c;
                    }
                }
                Item::Letter(b'A') => {
                    let a = it.next().cloned();
                    let b = it.next().cloned();
                    if let (Some(Item::Coord(a)), Some(Item::Coord(b))) = (a, b) {
                        let v = |c: Option<(i32, bool)>, d: i32| c.map_or(d, |c| c.0);
                        let (x1, y1, x2, y2) = self.address;
                        self.address = (v(a.x, x1), v(a.y, y1), v(b.x, x2), v(b.y, y2));
                    }
                }
                Item::Letter(b'M') => {
                    // M n(spec) n(spec) ...
                    while let Some(Item::Number(n)) = it.peek().cloned() {
                        it.next();
                        if let Some(Item::Group(spec)) = it.next()
                            && let (Some(rgb), Ok(i)) = (color_spec(spec), usize::try_from(*n))
                            && i < 16
                        {
                            self.colors[i] = rgb;
                            self.dirty = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn report(&mut self, items: &[Item], reply: &mut Vec<u8>) {
        if !self.reports {
            return;
        }
        for item in items {
            if reply.len() > (1 << 20) - 32 {
                break;
            }
            match item {
                Item::Letter(b'P') => {
                    reply
                        .extend_from_slice(format!("[{},{}]\r", self.pos.0, self.pos.1).as_bytes());
                }
                Item::Letter(b'E') => reply.extend_from_slice(b"\"0,0\"\r"),
                Item::Letter(b'L') => {
                    let name = &self.alphabet_names[self.load_alphabet - 1];
                    if !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-'))
                    {
                        continue;
                    }
                    reply.extend_from_slice(
                        format!("A{}\"{name}\"\r", self.load_alphabet).as_bytes(),
                    );
                }
                _ => {}
            }
        }
    }
}

/// A Catmull-Rom curve through the points, a few segments between each pair.
fn spline(points: &[(i32, i32)]) -> Vec<(i32, i32)> {
    if points.len() < 3 {
        return points.to_vec();
    }
    let at = |i: isize| points[i.clamp(0, points.len() as isize - 1) as usize];
    let mut out = Vec::new();
    for i in 0..points.len() as isize - 1 {
        let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        for s in 0..8 {
            let t = s as f64 / 8.0;
            let f = |a: i32, b: i32, c: i32, d: i32| {
                let (a, b, c, d) = (a as f64, b as f64, c as f64, d as f64);
                (0.5 * (2.0 * b
                    + (c - a) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                    + (3.0 * b - a - 3.0 * c + d) * t * t * t))
                    .round() as i32
            };
            out.push((f(p0.0, p1.0, p2.0, p3.0), f(p0.1, p1.1, p2.1, p3.1)));
        }
    }
    out.push(*points.last().expect("three points"));
    out
}

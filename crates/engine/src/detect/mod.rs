//! Link detection: URLs and file paths in plain text, found on demand (under the pointer, or
//! across the viewport while a modifier is held), never while output is fed.
//!
//! A line is read as the logical line its row belongs to (soft-wrapped rows joined; a cell
//! gives its character or grapheme cluster, wide spacers nothing), at most [`MAX_CHARS`]
//! around the row asked about, and scanned by hand ([`scan`]): no regular expressions.
//! OSC 8 hyperlinks win: a span touching a hyperlinked cell is dropped. Paths are only
//! candidates: the engine does no file system I/O, so the embedder checks they exist.

mod line;
mod scan;

pub use scan::{Span, scan};

use crate::search::Point;

/// The most characters of a logical line read around the row asked about.
pub const MAX_CHARS: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Url,
    Path,
}

/// What to look for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DetectOptions {
    pub urls: bool,
    pub paths: bool,
}

impl Default for DetectOptions {
    fn default() -> Self {
        DetectOptions {
            urls: true,
            paths: true,
        }
    }
}

/// A detected link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detected {
    pub kind: Kind,
    /// Its first and last cell, inclusive (a wide character ends on its first column).
    pub start: Point,
    pub end: Point,
    /// The URL to open, or the path as written (no quotes, no `:line:col`).
    pub target: String,
    /// Paths: where it may be, most likely first: as written when absolute or `~/`, else
    /// joined to the shell's directory (OSC 7) and normalized; `a/` and `b/` prefixes of diff
    /// headers also without them. Empty for a relative path with no known directory.
    pub candidates: Vec<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
}

impl Detected {
    pub fn contains(&self, p: Point) -> bool {
        self.start <= p && p <= self.end
    }
}

/// The places a path may be, given the shell's directory.
pub fn candidates(path: &str, cwd: Option<&str>) -> Vec<String> {
    let absolute = path.starts_with('/')
        || path.starts_with('~')
        || path.as_bytes().get(1) == Some(&b':')
            && path.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
    if absolute {
        return vec![path.to_owned()];
    }
    let Some(cwd) = cwd else {
        return Vec::new();
    };
    let mut out = vec![normalize(cwd, path)];
    if let Some(rest) = path.strip_prefix("a/").or_else(|| path.strip_prefix("b/")) {
        out.push(normalize(cwd, rest));
    }
    out
}

/// `cwd` joined with relative `path`, with `.` and `..` resolved lexically.
fn normalize(cwd: &str, path: &str) -> String {
    let mut parts: Vec<&str> = cwd.split('/').filter(|p| !p.is_empty()).collect();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    // A Windows directory arrives from OSC 7 as `/C:/Users/me`.
    let drive = parts
        .first()
        .is_some_and(|p| p.len() == 2 && p.ends_with(':'));
    let mut out = String::from(if drive { "" } else { "/" });
    out.push_str(&parts.join("/"));
    if path.ends_with('/') && out.len() > 1 {
        out.push('/');
    }
    out
}

pub(crate) use line::LogicalLine;

#[cfg(test)]
mod tests;

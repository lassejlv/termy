//! Search over the scrollback and screen: literal text or a regular expression, in three
//! case modes, prepared once as a query handle.

use std::ffi::c_char;

use termy_engine::{Case, Direction, Match, Point, Query};

use crate::abi::{Error, TERMY_ERR_INVALID, TERMY_ERR_PARSE, TermyResult, call, utf8, write};
use crate::selection::TermyPoint;
use crate::terminal::{TermyTerminal, terminal};

pub type TermySearchCase = u32;
pub const TERMY_SEARCH_CASE_SENSITIVE: TermySearchCase = 0;
pub const TERMY_SEARCH_CASE_INSENSITIVE: TermySearchCase = 1;
pub const TERMY_SEARCH_CASE_SMART: TermySearchCase = 2;

pub type TermySearchDirection = u32;
pub const TERMY_SEARCH_FORWARD: TermySearchDirection = 0;
pub const TERMY_SEARCH_BACKWARD: TermySearchDirection = 1;

/// `termy_match_t`: the first and last cell of a match, inclusive.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyMatch {
    pub start: TermyPoint,
    pub end: TermyPoint,
}

impl From<Match> for TermyMatch {
    fn from(m: Match) -> Self {
        TermyMatch {
            start: m.start.into(),
            end: m.end.into(),
        }
    }
}

/// What a `termy_query_t *` points to.
pub struct TermyQuery {
    query: Query,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_search_query_new(
    text: *const c_char,
    len: usize,
    case_mode: TermySearchCase,
    regex: bool,
    out: *mut *mut TermyQuery,
    error_pos: *mut usize,
) -> TermyResult {
    call(|| {
        if out.is_null() {
            return Err(Error::NULL);
        }
        // SAFETY: `out` is non-null and writable, as the header requires.
        unsafe { out.write(std::ptr::null_mut()) };
        let text = unsafe { utf8(text, len) }?;
        let case = match case_mode {
            TERMY_SEARCH_CASE_SENSITIVE => Case::Sensitive,
            TERMY_SEARCH_CASE_INSENSITIVE => Case::Insensitive,
            TERMY_SEARCH_CASE_SMART => Case::Smart,
            _ => return Err(Error::msg(TERMY_ERR_INVALID, "unknown case mode")),
        };
        let query = if regex {
            Query::regex(text, case).map_err(|e| {
                if !error_pos.is_null() {
                    // SAFETY: non-null and writable, as the header requires.
                    unsafe { error_pos.write(e.pos) };
                }
                Error::msg(TERMY_ERR_PARSE, e.to_string())
            })?
        } else {
            Query::new(text, case).ok_or_else(|| Error::msg(TERMY_ERR_INVALID, "empty text"))?
        };
        let handle = Box::into_raw(Box::new(TermyQuery { query }));
        // SAFETY: as above.
        unsafe { out.write(handle) };
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_search_query_free(q: *mut TermyQuery) {
    if !q.is_null() {
        // SAFETY: `q` came from `termy_search_query_new` and is freed once.
        drop(unsafe { Box::from_raw(q) });
    }
}

unsafe fn prepared<'a>(q: *const TermyQuery) -> Result<&'a Query, Error> {
    // SAFETY: the caller passes a live query handle or NULL.
    unsafe { q.as_ref() }.map(|q| &q.query).ok_or(Error::NULL)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_search_next(
    t: *const TermyTerminal,
    q: *const TermyQuery,
    from: *const TermyPoint,
    direction: TermySearchDirection,
    out: *mut TermyMatch,
) -> TermyResult {
    call(|| {
        let terminal = unsafe { terminal(t) }?;
        let query = unsafe { prepared(q) }?;
        let direction = match direction {
            TERMY_SEARCH_FORWARD => Direction::Forward,
            TERMY_SEARCH_BACKWARD => Direction::Backward,
            _ => return Err(Error::msg(TERMY_ERR_INVALID, "unknown direction")),
        };
        // SAFETY: NULL or a readable point, as the header requires.
        let from = unsafe { from.as_ref() }.map(|p| Point {
            line: p.line,
            col: p.col,
        });
        let found = terminal
            .search(query, from, direction)
            .ok_or(Error::NOT_FOUND)?;
        unsafe { write(out, found.into()) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_search_all(
    t: *const TermyTerminal,
    q: *const TermyQuery,
    buf: *mut TermyMatch,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let terminal = unsafe { terminal(t) }?;
        let query = unsafe { prepared(q) }?;
        let found = terminal.search_all(query);
        unsafe { write(len, found.len()) }?;
        let n = found.len().min(cap);
        if n > 0 {
            if buf.is_null() {
                return Err(Error::NULL);
            }
            for (i, m) in found[..n].iter().enumerate() {
                // SAFETY: `buf` holds `cap >= n` writable matches, as the header requires.
                unsafe { buf.add(i).write((*m).into()) };
            }
        }
        if found.len() > cap {
            return Err(Error::TOO_SMALL);
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_lines(
    t: *const TermyTerminal,
    first: *mut u64,
    end: *mut u64,
) -> TermyResult {
    call(|| {
        let lines = unsafe { terminal(t) }?.lines();
        unsafe { write(first, lines.start) }?;
        unsafe { write(end, lines.end) }
    })
}

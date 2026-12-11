//! The Pike VM: every thread of the NFA advances in lockstep, one code point at a time, so a
//! run costs the text times the program's size whatever the pattern. Threads are kept in
//! priority order and a match cuts the ones after it, which gives leftmost-first matches.
//! Threads start only where a cell starts and a match ends only where one ends.

use super::super::{Match, fold_char};
use super::compile::{Inst, Program};
use super::is_word;
use super::parse::Look;
use super::scan::Cursor;
use crate::search::Haystack;

/// Thread steps one search may take, about a second of work; past that it ends early.
const STEPS: u64 = 1 << 28;

/// Where a thread started: its first cell, and how many code points the run had read.
#[derive(Clone, Copy)]
struct Start {
    at: Option<(usize, u16)>,
    pos: u64,
}

/// What a run found: a match (possibly empty) and where the next run starts.
pub(super) struct Found<'h> {
    start: Option<(usize, u16)>,
    /// The match's last cell, when it is not empty.
    end: Option<(usize, u16)>,
    pub empty: bool,
    pub resume: Cursor<'h>,
}

impl Found<'_> {
    /// The match, unless it is empty.
    pub fn matched(&self, hay: &Haystack<'_>) -> Option<Match> {
        match (self.empty, self.start, self.end) {
            (false, Some(start), Some(end)) => Some(Match {
                start: hay.point(start.0, start.1 as usize),
                end: hay.point(end.0, end.1 as usize),
            }),
            _ => None,
        }
    }
}

/// The code points around the position the threads are at.
#[derive(Clone, Copy)]
struct Context {
    prev: Option<char>,
    next: Option<char>,
}

impl Context {
    fn holds(self, look: Look) -> bool {
        let word = |c: Option<char>| c.is_some_and(is_word);
        match look {
            Look::Start => self.prev.is_none(),
            Look::End => self.next.is_none(),
            Look::WordBoundary => word(self.prev) != word(self.next),
            Look::NotWordBoundary => word(self.prev) == word(self.next),
            Look::WordStart => !word(self.prev) && word(self.next),
            Look::WordEnd => word(self.prev) && !word(self.next),
        }
    }
}

/// Threads at one position, in priority order, each program counter at most once.
struct Threads {
    dense: Vec<(u32, Start)>,
    /// Index into `dense` by program counter.
    sparse: Vec<u32>,
}

impl Threads {
    fn new(len: usize) -> Self {
        Threads {
            dense: Vec::with_capacity(len),
            sparse: vec![0; len],
        }
    }

    #[inline]
    fn contains(&self, pc: u32) -> bool {
        let i = self.sparse[pc as usize] as usize;
        i < self.dense.len() && self.dense[i].0 == pc
    }

    #[inline]
    fn insert(&mut self, pc: u32, start: Start) {
        self.sparse[pc as usize] = self.dense.len() as u32;
        self.dense.push((pc, start));
    }
}

/// A matcher for one search: its threads, reused line after line, and the work it has left.
pub(in crate::search) struct Vm<'p> {
    program: &'p Program,
    /// Thread steps left.
    budget: u64,
    current: Threads,
    /// Threads that read the last code point, as (next program counter, start), in priority
    /// order.
    next: Vec<(u32, Start)>,
    stack: Vec<u32>,
}

impl<'p> Vm<'p> {
    pub fn new(program: &'p Program) -> Self {
        Vm {
            program,
            budget: STEPS,
            current: Threads::new(program.insts.len()),
            next: Vec::new(),
            stack: Vec::new(),
        }
    }

    /// The search ran out of work and ended early.
    pub fn spent(&self) -> bool {
        self.budget == 0
    }

    /// Adds the thread at `pc` and everything it reaches without reading, in priority order.
    #[inline]
    fn add(&mut self, pc: u32, start: Start, cx: Context) {
        if !matches!(
            self.program.insts[pc as usize],
            Inst::Jmp(_) | Inst::Split(..) | Inst::Look(_)
        ) {
            if !self.current.contains(pc) {
                self.current.insert(pc, start);
            }
            return;
        }
        self.stack.push(pc);
        while let Some(pc) = self.stack.pop() {
            if self.current.contains(pc) {
                continue;
            }
            self.current.insert(pc, start);
            match self.program.insts[pc as usize] {
                Inst::Jmp(to) => self.stack.push(to),
                Inst::Split(first, second) => {
                    self.stack.push(second);
                    self.stack.push(first);
                }
                Inst::Look(look) if cx.holds(look) => self.stack.push(pc + 1),
                _ => {}
            }
        }
    }

    /// The leftmost-first match from the cursor on (empty ones included), or `None` when
    /// the line has none or the budget ran out.
    pub(super) fn run<'h>(&mut self, cursor: &mut Cursor<'h>) -> Option<Found<'h>> {
        let program = self.program;
        self.next.clear();
        let mut found: Option<Found<'h>> = None;
        let mut pos = 0u64;
        let mut last: Option<(usize, u16)> = None;
        loop {
            if self.next.is_empty() {
                if found.is_some() {
                    break;
                }
                // No thread is alive: on to where a match could start.
                if !cursor.skip(program) {
                    return None;
                }
                if let Some((lead, pc)) = &program.seed
                    && cursor.exact()
                {
                    let unit = cursor.peek()?;
                    let cx = Context {
                        prev: cursor.prev(),
                        next: Some(unit.c),
                    };
                    let start = Start {
                        at: Some(unit.at),
                        pos,
                    };
                    if !lead.iter().all(|&look| cx.holds(look)) {
                        cursor.advance(unit);
                        continue;
                    }
                    // The scan read the prefix: its one thread goes on after it.
                    for _ in 0..program.prefixes[0].len() {
                        let unit = cursor.peek()?;
                        cursor.advance(unit);
                        last = Some(unit.at);
                        pos += 1;
                    }
                    self.next.push((*pc, start));
                }
            }
            let unit = cursor.peek();
            let boundary = unit.is_none_or(|u| u.first);
            let cx = Context {
                prev: cursor.prev(),
                next: unit.map(|u| u.c),
            };
            self.current.dense.clear();
            let next = std::mem::take(&mut self.next);
            for &(pc, start) in &next {
                self.add(pc, start, cx);
            }
            self.next = next;
            self.next.clear();
            if found.is_none() && boundary && unit.is_none_or(|u| program.may_start(u.c)) {
                let start = Start {
                    at: unit.map(|u| u.at),
                    pos,
                };
                self.add(0, start, cx);
            }
            self.budget = self.budget.saturating_sub(self.current.dense.len() as u64);
            if self.budget == 0 {
                return None;
            }
            for i in 0..self.current.dense.len() {
                let (pc, start) = self.current.dense[i];
                let read = match (&program.insts[pc as usize], unit) {
                    (Inst::Match, _) => {
                        if boundary {
                            found = Some(Found {
                                start: start.at,
                                end: last,
                                empty: start.pos == pos,
                                resume: *cursor,
                            });
                            // Lower-priority threads lose to this match.
                            break;
                        }
                        false
                    }
                    (Inst::Char(c), Some(u)) => u.c == *c,
                    (Inst::Fold(c), Some(u)) => fold_char(u.c) == *c,
                    (Inst::Any, Some(_)) => true,
                    (Inst::Class(class), Some(u)) => class.matches(u.c),
                    _ => false,
                };
                if read {
                    self.next.push((pc + 1, start));
                }
            }
            let Some(unit) = unit else {
                break;
            };
            if self.next.is_empty() && found.is_some() {
                break;
            }
            cursor.advance(unit);
            last = Some(unit.at);
            pos += 1;
        }
        found
    }
}

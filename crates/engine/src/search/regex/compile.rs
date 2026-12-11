//! Pattern to program: a Thompson NFA whose `Split`s list the preferred branch first, which
//! gives leftmost-first matches (as Perl and Rust's regex) with greedy and lazy repetition.
//! Also finds what the scan skips ahead with: the literals a match starts with, and the code
//! points it can start with.

use super::parse::{Class, Look, Node};
use super::{MAX_INSTS, RegexError};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Inst {
    Char(char),
    /// A case-insensitive character, folded: matches what folds to it.
    Fold(char),
    Any,
    Class(Box<Class>),
    Look(Look),
    /// Try both, the first first.
    Split(u32, u32),
    Jmp(u32),
    Match,
}

#[derive(Clone, Debug)]
pub(crate) struct Program {
    pub insts: Vec<Inst>,
    /// Every match starts with one of these printable ASCII literals (folded when
    /// `prefix_fold`); empty when there are none.
    pub prefixes: Vec<Vec<u8>>,
    pub prefix_fold: bool,
    /// The instructions that can read a match's first code point, when a match can't be
    /// empty and doesn't start with `Any`: where none accepts the code point, no match
    /// starts.
    pub first: Option<Vec<Inst>>,
    /// The ASCII code points `first` accepts, a bit each.
    pub first_ascii: [u64; 2],
    /// When every match runs through the assertions `.0`, then reads the one prefix (which
    /// can't start again inside itself) and goes on at `.1`: a thread can start there, past
    /// the prefix the scan found.
    pub seed: Option<(Vec<Look>, u32)>,
}

impl Program {
    /// Whether a match could start with the code point `content` of a cell (a blank is a
    /// space).
    #[inline]
    pub fn may_start_content(&self, content: u32) -> bool {
        let content = if content == 0 { 0x20 } else { content };
        match content {
            0..=127 => self.first_ascii[(content / 64) as usize] & 1 << (content % 64) != 0,
            _ => char::from_u32(content).is_some_and(|c| self.may_start(c)),
        }
    }

    /// Whether a match could start with `c` (always without a first set).
    #[inline]
    pub fn may_start(&self, c: char) -> bool {
        let Some(first) = &self.first else {
            return true;
        };
        first.iter().any(|inst| match inst {
            Inst::Char(want) => c == *want,
            Inst::Fold(want) => super::fold(c) == *want,
            Inst::Class(class) => class.matches(c),
            _ => true,
        })
    }
}

pub(super) fn compile(node: &Node, len: usize) -> Result<Program, RegexError> {
    let mut c = Compiler {
        work: MAX_INSTS * 8,
        insts: Vec::new(),
        len,
    };
    c.node(node)?;
    c.push(Inst::Match)?;
    let (prefixes, prefix_fold) = prefixes(node);
    let mut program = Program {
        insts: c.insts,
        prefixes,
        prefix_fold,
        first: None,
        first_ascii: [0; 2],
        seed: None,
    };
    program.seed = seed(&program);
    program.first = first(&program.insts);
    for b in 0..128u8 {
        if program.may_start(b as char) {
            program.first_ascii[usize::from(b / 64)] |= 1 << (b % 64);
        }
    }
    Ok(program)
}

struct Compiler {
    work: usize,
    insts: Vec<Inst>,
    /// The pattern's length, where a size error points.
    len: usize,
}

impl Compiler {
    fn push(&mut self, inst: Inst) -> Result<u32, RegexError> {
        if self.insts.len() >= MAX_INSTS {
            return Err(RegexError {
                pos: self.len,
                msg: "pattern too large (over 10000 steps when compiled)".to_owned(),
            });
        }
        self.insts.push(inst);
        Ok(self.insts.len() as u32 - 1)
    }

    fn next(&self) -> u32 {
        self.insts.len() as u32
    }

    fn node(&mut self, node: &Node) -> Result<(), RegexError> {
        // Empty repetitions emit no instructions, and a class may clone many ranges.
        let cost = match node {
            Node::Class(c) => 1 + c.ranges.len() + c.perls.len(),
            _ => 1,
        };
        self.work = self.work.checked_sub(cost).ok_or_else(|| RegexError {
            pos: self.len,
            msg: "pattern too large to compile".into(),
        })?;
        match node {
            Node::Empty => {}
            Node::Char(c, false) => {
                self.push(Inst::Char(*c))?;
            }
            Node::Char(c, true) => {
                self.push(Inst::Fold(*c))?;
            }
            Node::Any => {
                self.push(Inst::Any)?;
            }
            Node::Class(class) => {
                self.push(Inst::Class(Box::new(class.clone())))?;
            }
            Node::Look(look) => {
                self.push(Inst::Look(*look))?;
            }
            Node::Concat(items) => {
                for item in items {
                    self.node(item)?;
                }
            }
            Node::Alt(branches) => {
                // split L1, next; L1: a; jmp end; next: split L2, ...; last branch; end:
                let mut jumps = Vec::new();
                for (i, branch) in branches.iter().enumerate() {
                    if i + 1 < branches.len() {
                        let split = self.push(Inst::Split(0, 0))?;
                        self.node(branch)?;
                        jumps.push(self.push(Inst::Jmp(0))?);
                        let next = self.next();
                        self.insts[split as usize] = Inst::Split(split + 1, next);
                    } else {
                        self.node(branch)?;
                    }
                }
                let end = self.next();
                for j in jumps {
                    self.insts[j as usize] = Inst::Jmp(end);
                }
            }
            Node::Repeat {
                node,
                min,
                max,
                greedy,
            } => self.repeat(node, *min, *max, *greedy)?,
        }
        Ok(())
    }

    fn repeat(
        &mut self,
        node: &Node,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    ) -> Result<(), RegexError> {
        let split = |body: u32, out: u32| {
            if greedy {
                Inst::Split(body, out)
            } else {
                Inst::Split(out, body)
            }
        };
        match max {
            None if min == 0 && !nullable(node) => {
                // L: split body, end; body; jmp L; end:
                let l = self.push(Inst::Split(0, 0))?;
                self.node(node)?;
                self.push(Inst::Jmp(l))?;
                let end = self.next();
                self.insts[l as usize] = split(l + 1, end);
            }
            None if min == 0 => {
                // `(e+)?` for a body that can match nothing, as Rust's regex compiles it, so
                // an iteration that matched nothing ends the loop where Perl's would.
                let l = self.push(Inst::Split(0, 0))?;
                self.node(node)?;
                let s = self.push(Inst::Split(0, 0))?;
                let end = self.next();
                self.insts[l as usize] = split(l + 1, end);
                self.insts[s as usize] = split(l + 1, end);
            }
            None => {
                for _ in 1..min {
                    self.node(node)?;
                }
                // L: body; split L, end
                let l = self.next();
                self.node(node)?;
                let s = self.push(Inst::Split(0, 0))?;
                self.insts[s as usize] = split(l, s + 1);
            }
            Some(max) => {
                for _ in 0..min {
                    self.node(node)?;
                }
                let mut splits = Vec::new();
                for _ in min..max {
                    splits.push(self.push(Inst::Split(0, 0))?);
                    self.node(node)?;
                }
                let end = self.next();
                for s in splits {
                    self.insts[s as usize] = split(s + 1, end);
                }
            }
        }
        Ok(())
    }
}

/// The reading instructions reachable from the start without reading, assuming every
/// assertion holds; `None` when the program can match without reading or reads `Any`.
fn first(insts: &[Inst]) -> Option<Vec<Inst>> {
    let mut seen = vec![false; insts.len()];
    let mut stack = vec![0u32];
    let mut first = Vec::new();
    while let Some(pc) = stack.pop() {
        if std::mem::replace(&mut seen[pc as usize], true) {
            continue;
        }
        match &insts[pc as usize] {
            Inst::Jmp(to) => stack.push(*to),
            Inst::Split(a, b) => stack.extend([*a, *b]),
            Inst::Look(_) => stack.push(pc + 1),
            Inst::Match | Inst::Any => return None,
            inst => first.push(inst.clone()),
        }
    }
    Some(first)
}

/// The assertions and the first instruction after the prefix, when the program starts with
/// assertions and then reads exactly the prefix, and the prefix can't overlap itself.
fn seed(program: &Program) -> Option<(Vec<Look>, u32)> {
    let [prefix] = program.prefixes.as_slice() else {
        return None;
    };
    let len = prefix.len();
    if (1..len).any(|k| prefix[k..] == prefix[..len - k]) {
        return None;
    }
    let mut pc = 0;
    let mut lead = Vec::new();
    while let Inst::Look(look) = program.insts[pc] {
        lead.push(look);
        pc += 1;
    }
    for &byte in prefix {
        match program.insts[pc] {
            Inst::Char(c) if !program.prefix_fold && c == byte as char => {}
            Inst::Fold(c) if program.prefix_fold && c == byte as char => {}
            _ => return None,
        }
        pc += 1;
    }
    Some((lead, pc as u32))
}

/// Whether `node` can match without reading anything.
fn nullable(node: &Node) -> bool {
    match node {
        Node::Empty | Node::Look(_) => true,
        Node::Char(..) | Node::Any | Node::Class(_) => false,
        Node::Concat(items) => items.iter().all(nullable),
        Node::Alt(branches) => branches.iter().any(nullable),
        Node::Repeat { node, min, .. } => *min == 0 || nullable(node),
    }
}

/// Most literal prefixes the scan checks a candidate against, and their longest length.
const MAX_PREFIXES: usize = 8;
const MAX_PREFIX_LEN: usize = 16;

/// The printable ASCII literals one of which every match of `node` starts with, and whether
/// they are folded; empty when some match could start otherwise.
fn prefixes(node: &Node) -> (Vec<Vec<u8>>, bool) {
    let mut fold = None;
    match literals(node, &mut fold) {
        Some((set, _)) if set.iter().all(|p| !p.is_empty()) => (set, fold.unwrap_or(false)),
        _ => (Vec::new(), false),
    }
}

/// The literal starts of `node`'s matches, and whether they are whole matches (so what
/// follows `node` extends them); `None` past the limits or on mixed folding.
fn literals(node: &Node, fold: &mut Option<bool>) -> Option<(Vec<Vec<u8>>, bool)> {
    Some(match node {
        Node::Empty | Node::Look(_) => (vec![Vec::new()], true),
        Node::Char(c, f) if (' '..='~').contains(c) && fold.is_none_or(|fold| fold == *f) => {
            *fold = Some(*f);
            (vec![vec![*c as u8]], true)
        }
        Node::Concat(items) => {
            let mut set = vec![Vec::new()];
            for item in items {
                let (next, whole) = literals(item, fold)?;
                set = cross(&set, &next)?;
                if !whole {
                    return Some((set, false));
                }
            }
            (set, true)
        }
        Node::Alt(branches) => {
            let mut set = Vec::new();
            let mut all_whole = true;
            for branch in branches {
                let (next, whole) = literals(branch, fold)?;
                all_whole &= whole;
                set.extend(next);
            }
            set.sort();
            set.dedup();
            (set.len() <= MAX_PREFIXES).then_some(())?;
            (set, all_whole)
        }
        _ => (vec![Vec::new()], false),
    })
}

/// Every `a` followed by every `b`, cut to the longest prefix length.
fn cross(a: &[Vec<u8>], b: &[Vec<u8>]) -> Option<Vec<Vec<u8>>> {
    if a.len() * b.len() > MAX_PREFIXES {
        return None;
    }
    let mut out: Vec<Vec<u8>> = a
        .iter()
        .flat_map(|x| {
            b.iter().map(move |y| {
                let mut v = x.clone();
                v.extend_from_slice(y);
                v.truncate(MAX_PREFIX_LEN);
                v
            })
        })
        .collect();
    out.sort();
    out.dedup();
    Some(out)
}

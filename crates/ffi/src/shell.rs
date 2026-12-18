//! Shell integration (OSC 133): the marks on lines, moving between prompts, the last command,
//! the prompt state, click-to-move in the command line and the command line itself.

use std::ffi::c_char;

use termy_engine::{ContextKind, Direction, ShellMarks};

use crate::abi::{Error, TermyResult, as_mut, call, query, write, write_str};
use crate::notify::TermyStr;
use crate::terminal::{TermyTerminal, terminal};

pub type TermyShellMarks = u8;
pub const TERMY_MARK_PROMPT: TermyShellMarks = 0x01;
pub const TERMY_MARK_INPUT: TermyShellMarks = 0x02;
pub const TERMY_MARK_OUTPUT: TermyShellMarks = 0x04;
pub const TERMY_MARK_DONE: TermyShellMarks = 0x08;
pub const TERMY_MARK_DONE_AT_START: TermyShellMarks = 0x10;
pub const TERMY_MARK_CONTINUATION: TermyShellMarks = 0x20;
pub const TERMY_MARK_BOOKMARK: TermyShellMarks = 0x40;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyCommand {
    pub prompt: i64,
    pub output_start: u64,
    pub output_end: u64,
    pub finished: bool,
    pub exit_status: i32,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_line_marks(
    t: *const TermyTerminal,
    line: u64,
    marks: *mut TermyShellMarks,
    exit: *mut i32,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        let row = t.line_row(line).ok_or(Error::NOT_FOUND)?;
        let m = row.marks();
        let bits = [
            (ShellMarks::PROMPT, TERMY_MARK_PROMPT),
            (ShellMarks::INPUT, TERMY_MARK_INPUT),
            (ShellMarks::OUTPUT, TERMY_MARK_OUTPUT),
            (ShellMarks::DONE, TERMY_MARK_DONE),
            (ShellMarks::DONE_AT_START, TERMY_MARK_DONE_AT_START),
            (ShellMarks::CONTINUATION, TERMY_MARK_CONTINUATION),
            (ShellMarks::BOOKMARK, TERMY_MARK_BOOKMARK),
        ];
        let value = bits
            .iter()
            .filter(|(mark, _)| m.contains(*mark))
            .fold(0, |acc, (_, bit)| acc | bit);
        unsafe {
            write(marks, value)?;
            write(exit, row.exit_status().map_or(-1, i32::from))
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_prompt_line(
    t: *const TermyTerminal,
    from: i64,
    forward: bool,
    out: *mut u64,
) -> TermyResult {
    call(|| {
        let t = unsafe { terminal(t) }?;
        let direction = if forward {
            Direction::Forward
        } else {
            Direction::Backward
        };
        let line = t
            .prompt_line(u64::try_from(from).ok(), direction)
            .ok_or(Error::NOT_FOUND)?;
        unsafe { write(out, line) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_last_command(
    t: *const TermyTerminal,
    out: *mut TermyCommand,
) -> TermyResult {
    call(|| {
        let c = unsafe { terminal(t) }?
            .last_command()
            .ok_or(Error::NOT_FOUND)?;
        let command = TermyCommand {
            prompt: c.prompt.map_or(-1, |p| p as i64),
            output_start: c.output.start,
            output_end: c.output.end,
            finished: c.finished,
            exit_status: c.exit.map_or(-1, i32::from),
        };
        unsafe { write(out, command) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_at_prompt(t: *const TermyTerminal) -> bool {
    query(false, || Some(unsafe { terminal(t) }.ok()?.at_prompt()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_command_line(
    t: *const TermyTerminal,
    text: *mut *const c_char,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let line = unsafe { terminal(t) }?.command_line();
        unsafe { write_str(line, text, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_click_prompt(
    t: *mut TermyTerminal,
    line: u64,
    col: u16,
) -> bool {
    query(false, || {
        Some(
            unsafe { as_mut(t) }
                .ok()?
                .get_mut()
                .ok()?
                .click_prompt(line, col),
        )
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_user_var(
    t: *const TermyTerminal,
    name: *const c_char,
    name_len: usize,
    value: *mut *const c_char,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let name = unsafe { crate::abi::utf8(name, name_len) }?;
        let found = unsafe { terminal(t) }?
            .user_var(name)
            .ok_or(Error::NOT_FOUND)?;
        unsafe { write_str(Some(found), value, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_badge(
    t: *const TermyTerminal,
    text: *mut *const c_char,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let badge = unsafe { terminal(t) }?.badge();
        unsafe { write_str((!badge.is_empty()).then_some(badge), text, len) }
    })
}

pub type TermyContextKind = u32;
pub const TERMY_CONTEXT_UNKNOWN: TermyContextKind = 0;
pub const TERMY_CONTEXT_BOOT: TermyContextKind = 1;
pub const TERMY_CONTEXT_CONTAINER: TermyContextKind = 2;
pub const TERMY_CONTEXT_VM: TermyContextKind = 3;
pub const TERMY_CONTEXT_ELEVATE: TermyContextKind = 4;
pub const TERMY_CONTEXT_CHPRIV: TermyContextKind = 5;
pub const TERMY_CONTEXT_SUBCONTEXT: TermyContextKind = 6;
pub const TERMY_CONTEXT_REMOTE: TermyContextKind = 7;
pub const TERMY_CONTEXT_SHELL: TermyContextKind = 8;
pub const TERMY_CONTEXT_COMMAND: TermyContextKind = 9;
pub const TERMY_CONTEXT_APP: TermyContextKind = 10;
pub const TERMY_CONTEXT_SERVICE: TermyContextKind = 11;
pub const TERMY_CONTEXT_SESSION: TermyContextKind = 12;

const CONTEXT_KINDS: [ContextKind; 13] = [
    ContextKind::Unknown,
    ContextKind::Boot,
    ContextKind::Container,
    ContextKind::Vm,
    ContextKind::Elevate,
    ContextKind::Chpriv,
    ContextKind::Subcontext,
    ContextKind::Remote,
    ContextKind::Shell,
    ContextKind::Command,
    ContextKind::App,
    ContextKind::Service,
    ContextKind::Session,
];

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyContext {
    pub id: TermyStr,
    pub kind: TermyContextKind,
    pub user: TermyStr,
    pub hostname: TermyStr,
    pub cwd: TermyStr,
    pub cmdline: TermyStr,
    pub target_user: TermyStr,
    pub target_host: TermyStr,
    pub name: TermyStr,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_context_count(t: *const TermyTerminal) -> usize {
    query(0, || Some(unsafe { terminal(t) }.ok()?.contexts().len()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_context(
    t: *const TermyTerminal,
    index: usize,
    out: *mut TermyContext,
) -> TermyResult {
    call(|| {
        let c = unsafe { terminal(t) }?
            .contexts()
            .get(index)
            .ok_or(Error::NOT_FOUND)?;
        let kind = CONTEXT_KINDS.iter().position(|&k| k == c.kind).unwrap_or(0);
        let text = |s: &String| TermyStr::of((!s.is_empty()).then_some(s.as_str()));
        let context = TermyContext {
            id: text(&c.id),
            kind: kind as TermyContextKind,
            user: text(&c.user),
            hostname: text(&c.hostname),
            cwd: text(&c.cwd),
            cmdline: text(&c.cmdline),
            target_user: text(&c.target_user),
            target_host: text(&c.target_host),
            name: text(&c.name),
        };
        unsafe { write(out, context) }
    })
}

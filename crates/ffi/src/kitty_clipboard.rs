//! kitty's clipboard protocol (OSC 5522) and paste events (DEC mode 5522), called from C.

use termy_engine::{ClipboardError, ClipboardLocation, ClipboardWrite};

use crate::abi::{Error, TermyResult, as_mut, call, query, slice, utf8, write};
use crate::notify::TermyStr;
use crate::terminal::TermyTerminal;

pub type TermyClipboardLocation = u32;
pub const TERMY_CLIPBOARD_LOCATION_CLIPBOARD: TermyClipboardLocation = 0;
pub const TERMY_CLIPBOARD_LOCATION_PRIMARY: TermyClipboardLocation = 1;

pub type TermyClipboardError = u32;
pub const TERMY_CLIPBOARD_DENIED: TermyClipboardError = 1;
pub const TERMY_CLIPBOARD_UNAVAILABLE: TermyClipboardError = 2;
pub const TERMY_CLIPBOARD_BUSY: TermyClipboardError = 3;
pub const TERMY_CLIPBOARD_IO: TermyClipboardError = 4;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyClipboardItem {
    pub mime: TermyStr,
    pub data: *const u8,
    pub len: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyClipboardWrite {
    pub location: TermyClipboardLocation,
    pub item_count: usize,
    pub alias_count: usize,
    pub password: TermyStr,
    pub name: TermyStr,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyClipboardMimeRead {
    pub location: TermyClipboardLocation,
    pub list_types: bool,
    pub ask: bool,
    pub mimes: TermyStr,
    pub password: TermyStr,
    pub name: TermyStr,
}

/// What C borrows from: the write taken last and the joined lists.
#[derive(Debug, Default)]
pub(crate) struct Held {
    write: Option<ClipboardWrite>,
    aliases: Vec<String>,
    mimes: String,
}

fn location(l: ClipboardLocation) -> TermyClipboardLocation {
    match l {
        ClipboardLocation::Clipboard => TERMY_CLIPBOARD_LOCATION_CLIPBOARD,
        ClipboardLocation::Primary => TERMY_CLIPBOARD_LOCATION_PRIMARY,
    }
}

/// The strings of a C array of `termy_str_t`.
unsafe fn strs<'a>(p: *const TermyStr, n: usize) -> Result<Vec<&'a str>, Error> {
    let items = unsafe { slice(p, n) }?;
    items
        .iter()
        .map(|s| unsafe { utf8(s.ptr, s.len) })
        .collect()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_take_clipboard_write(
    t: *mut TermyTerminal,
    out: *mut TermyClipboardWrite,
) -> TermyResult {
    call(|| {
        let handle = unsafe { as_mut(t) }?;
        let taken = handle
            .get_mut()?
            .take_clipboard_write()
            .ok_or(Error::NOT_FOUND)?;
        let held = &mut handle.clipboard;
        held.aliases = taken.aliases.iter().map(|(_, a)| a.join(" ")).collect();
        let w = held.write.insert(taken);
        let credential = w.credential.as_ref();
        let summary = TermyClipboardWrite {
            location: location(w.location),
            item_count: w.items.len(),
            alias_count: w.aliases.len(),
            password: TermyStr::of(credential.map(|c| c.password.as_str())),
            name: TermyStr::of(credential.map(|c| c.name.as_str())),
        };
        unsafe { write(out, summary) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_clipboard_write_item(
    t: *mut TermyTerminal,
    index: usize,
    out: *mut TermyClipboardItem,
) -> TermyResult {
    call(|| {
        let held = &unsafe { as_mut(t) }?.clipboard;
        let w = held.write.as_ref().ok_or(Error::NOT_FOUND)?;
        let (mime, data) = w.items.get(index).ok_or(Error::NOT_FOUND)?;
        let item = TermyClipboardItem {
            mime: TermyStr::of(Some(mime)),
            data: data.as_ptr(),
            len: data.len(),
        };
        unsafe { write(out, item) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_clipboard_write_alias(
    t: *mut TermyTerminal,
    index: usize,
    target: *mut TermyStr,
    aliases: *mut TermyStr,
) -> TermyResult {
    call(|| {
        let held = &unsafe { as_mut(t) }?.clipboard;
        let w = held.write.as_ref().ok_or(Error::NOT_FOUND)?;
        let (mime, _) = w.aliases.get(index).ok_or(Error::NOT_FOUND)?;
        unsafe {
            write(target, TermyStr::of(Some(mime)))?;
            write(aliases, TermyStr::of(Some(&held.aliases[index])))
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_pending_clipboard_mime_read(
    t: *mut TermyTerminal,
    out: *mut TermyClipboardMimeRead,
) -> TermyResult {
    call(|| {
        let handle = unsafe { as_mut(t) }?;
        let read = handle
            .get_mut()?
            .pending_clipboard_mime_read()
            .ok_or(Error::NOT_FOUND)?;
        let (loc, list_types, ask) = (location(read.location), read.mimes.is_none(), read.ask);
        let joined = read.mimes.as_ref().map(|m| m.join(" ")).unwrap_or_default();
        // These point into the engine's pending read, which lives until it is answered.
        let credential = read.credential.as_ref();
        let password = TermyStr::of(credential.map(|c| c.password.as_str()));
        let name = TermyStr::of(credential.map(|c| c.name.as_str()));
        // A caller can query the same pending read again while borrowing its MIME list.
        if handle.clipboard.mimes != joined {
            handle.clipboard.mimes = joined;
        }
        let summary = TermyClipboardMimeRead {
            location: loc,
            list_types,
            ask,
            mimes: TermyStr::of((!list_types).then_some(handle.clipboard.mimes.as_str())),
            password,
            name,
        };
        unsafe { write(out, summary) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_answer_clipboard_types(
    t: *mut TermyTerminal,
    types: *const TermyStr,
    count: usize,
) -> bool {
    query(false, || {
        let types = unsafe { strs(types, count) }.ok()?;
        let terminal = unsafe { as_mut(t) }.ok()?.get_mut().ok()?;
        Some(terminal.answer_clipboard_types(&types))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_answer_clipboard_data(
    t: *mut TermyTerminal,
    items: *const TermyClipboardItem,
    count: usize,
) -> bool {
    query(false, || {
        let items = unsafe { slice(items, count) }.ok()?;
        let mut pairs = Vec::with_capacity(items.len());
        for item in items {
            let mime = unsafe { utf8(item.mime.ptr, item.mime.len) }.ok()?;
            pairs.push((mime, unsafe { slice(item.data, item.len) }.ok()?));
        }
        let terminal = unsafe { as_mut(t) }.ok()?.get_mut().ok()?;
        Some(terminal.answer_clipboard_data(&pairs))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_refuse_clipboard_mime_read(
    t: *mut TermyTerminal,
    error: TermyClipboardError,
) -> bool {
    query(false, || {
        let error = match error {
            TERMY_CLIPBOARD_DENIED => ClipboardError::Denied,
            TERMY_CLIPBOARD_UNAVAILABLE => ClipboardError::Unavailable,
            TERMY_CLIPBOARD_BUSY => ClipboardError::Busy,
            TERMY_CLIPBOARD_IO => ClipboardError::Io,
            _ => return None,
        };
        let terminal = unsafe { as_mut(t) }.ok()?.get_mut().ok()?;
        Some(terminal.refuse_clipboard_mime_read(error))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_paste_event(
    t: *mut TermyTerminal,
    loc: TermyClipboardLocation,
    types: *const TermyStr,
    count: usize,
) -> bool {
    query(false, || {
        let loc = match loc {
            TERMY_CLIPBOARD_LOCATION_CLIPBOARD => ClipboardLocation::Clipboard,
            TERMY_CLIPBOARD_LOCATION_PRIMARY => ClipboardLocation::Primary,
            _ => return None,
        };
        let types = unsafe { strs(types, count) }.ok()?;
        let terminal = unsafe { as_mut(t) }.ok()?.get_mut().ok()?;
        Some(terminal.paste_event(loc, &types))
    })
}

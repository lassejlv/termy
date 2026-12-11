//! Caller-owned binary snapshots. No returned buffer or input pointer is retained.

use termy_engine::{SNAPSHOT_VERSION, SnapshotError};

use crate::abi::{Error, TERMY_ERR_INVALID, TermyResult, as_mut, call, copy_out, slice};
use crate::terminal::{TermyTerminal, terminal};

pub const TERMY_SNAPSHOT_VERSION: u32 = SNAPSHOT_VERSION;

fn error(e: SnapshotError) -> Error {
    Error::msg(TERMY_ERR_INVALID, e.to_string())
}

#[unsafe(no_mangle)]
pub extern "C" fn termy_snapshot_version() -> u32 {
    TERMY_SNAPSHOT_VERSION
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_snapshot(
    t: *const TermyTerminal,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        if len.is_null() || (buf.is_null() && cap != 0) {
            return Err(Error::NULL);
        }
        let bytes = unsafe { terminal(t) }?.snapshot().map_err(error)?;
        unsafe { copy_out(&bytes, buf, cap, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_restore(
    t: *mut TermyTerminal,
    bytes: *const u8,
    len: usize,
) -> TermyResult {
    call(|| {
        let handle = unsafe { as_mut(t) }?;
        handle.restore(unsafe { slice(bytes, len) }?)
    })
}

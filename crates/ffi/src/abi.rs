//! Result codes, the per-thread error message, the panic guard and the pointer checks every
//! entry point goes through.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};

pub type TermyResult = u32;

pub const TERMY_OK: TermyResult = 0;
pub const TERMY_ERR_NULL: TermyResult = 1;
pub const TERMY_ERR_INVALID: TermyResult = 2;
pub const TERMY_ERR_BUFFER_TOO_SMALL: TermyResult = 3;
pub const TERMY_ERR_NOT_FOUND: TermyResult = 4;
pub const TERMY_ERR_IO: TermyResult = 5;
pub const TERMY_ERR_PARSE: TermyResult = 6;
pub const TERMY_ERR_BUSY: TermyResult = 7;
pub const TERMY_ERR_PANIC: TermyResult = 8;

/// A failed call: its result code and, where it helps, a message for `termy_last_error_message`.
#[derive(Debug)]
pub(crate) struct Error {
    code: TermyResult,
    message: Option<String>,
}

impl Error {
    pub const NULL: Error = Error::code(TERMY_ERR_NULL);
    pub const INVALID: Error = Error::code(TERMY_ERR_INVALID);
    pub const TOO_SMALL: Error = Error::code(TERMY_ERR_BUFFER_TOO_SMALL);
    pub const NOT_FOUND: Error = Error::code(TERMY_ERR_NOT_FOUND);

    pub const fn code(code: TermyResult) -> Error {
        Error {
            code,
            message: None,
        }
    }

    pub fn msg(code: TermyResult, message: impl Into<String>) -> Error {
        Error {
            code,
            message: Some(message.into()),
        }
    }
}

thread_local! {
    static LAST_ERROR: RefCell<CString> = RefCell::new(CString::default());
}

fn set_last_error(message: String) {
    let message = CString::new(message.replace('\0', " ")).unwrap_or_default();
    LAST_ERROR.with(|last| *last.borrow_mut() = message);
}

/// Runs an entry point that reports a result code. A panic becomes `TERMY_ERR_PANIC` where
/// panics unwind (debug and test builds); release builds abort instead.
pub(crate) fn call(f: impl FnOnce() -> Result<(), Error>) -> TermyResult {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => TERMY_OK,
        Ok(Err(e)) => {
            if let Some(message) = e.message {
                set_last_error(message);
            }
            e.code
        }
        Err(_) => {
            set_last_error("internal error (panic); free the handle".into());
            TERMY_ERR_PANIC
        }
    }
}

/// Runs an entry point that returns a value; null arguments and panics give `default`.
pub(crate) fn query<T>(default: T, f: impl FnOnce() -> Option<T>) -> T {
    catch_unwind(AssertUnwindSafe(f))
        .ok()
        .flatten()
        .unwrap_or(default)
}

/// Returns the message of the last failed call on this thread, NUL-terminated.
#[unsafe(no_mangle)]
pub extern "C" fn termy_last_error_message() -> *const c_char {
    LAST_ERROR.with(|last| last.borrow().as_ptr())
}

pub(crate) unsafe fn as_ref<'a, T>(p: *const T) -> Result<&'a T, Error> {
    // SAFETY: the caller passes null or a valid pointer, as the header requires.
    unsafe { p.as_ref() }.ok_or(Error::NULL)
}

pub(crate) unsafe fn as_mut<'a, T>(p: *mut T) -> Result<&'a mut T, Error> {
    // SAFETY: as in `as_ref`, and no other reference to `*p` is live during the call.
    unsafe { p.as_mut() }.ok_or(Error::NULL)
}

/// Whether `len` elements at `p` can be a slice: `p` may be null only when `len` is 0.
fn check_slice<T>(p: *const T, len: usize) -> Result<bool, Error> {
    if len == 0 {
        return Ok(false);
    }
    if p.is_null() {
        return Err(Error::NULL);
    }
    if len > isize::MAX as usize / size_of::<T>().max(1) {
        return Err(Error::INVALID);
    }
    Ok(true)
}

/// `len` elements at `p`; `p` may be null when `len` is 0.
pub(crate) unsafe fn slice<'a, T>(p: *const T, len: usize) -> Result<&'a [T], Error> {
    if !check_slice(p, len)? {
        return Ok(&[]);
    }
    // SAFETY: the caller guarantees `len` readable elements at `p`.
    Ok(unsafe { std::slice::from_raw_parts(p, len) })
}

/// `len` writable elements at `p`, borrowed for the call; `p` may be null when `len` is 0.
pub(crate) unsafe fn slice_mut<'a, T>(p: *mut T, len: usize) -> Result<&'a mut [T], Error> {
    if !check_slice(p, len)? {
        return Ok(&mut []);
    }
    // SAFETY: the caller guarantees `len` writable elements at `p`, used by nothing else
    // during the call. The slice comes from `p` itself: one made through a shared slice
    // could not be written.
    Ok(unsafe { std::slice::from_raw_parts_mut(p, len) })
}

pub(crate) unsafe fn utf8<'a>(p: *const c_char, len: usize) -> Result<&'a str, Error> {
    let bytes = unsafe { slice(p.cast::<u8>(), len) }?;
    std::str::from_utf8(bytes).map_err(|_| Error::msg(TERMY_ERR_INVALID, "text is not UTF-8"))
}

/// A NUL-terminated string as UTF-8.
pub(crate) unsafe fn c_str<'a>(p: *const c_char) -> Result<&'a str, Error> {
    if p.is_null() {
        return Err(Error::NULL);
    }
    // SAFETY: the caller passes a NUL-terminated string.
    let s = unsafe { CStr::from_ptr(p) };
    s.to_str()
        .map_err(|_| Error::msg(TERMY_ERR_INVALID, "string is not UTF-8"))
}

pub(crate) unsafe fn write<T>(out: *mut T, value: T) -> Result<(), Error> {
    if out.is_null() {
        return Err(Error::NULL);
    }
    // SAFETY: `out` is non-null, aligned and writable, as the header requires.
    unsafe { out.write(value) };
    Ok(())
}

/// Writes `src.len()` to `*len` and copies `src` into `buf` when it fits in `cap` bytes.
pub(crate) unsafe fn copy_out(
    src: &[u8],
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> Result<(), Error> {
    unsafe { write(len, src.len()) }?;
    if src.len() > cap {
        return Err(Error::TOO_SMALL);
    }
    if src.is_empty() {
        return Ok(());
    }
    if buf.is_null() {
        return Err(Error::NULL);
    }
    // SAFETY: `buf` holds `cap >= src.len()` writable bytes and cannot overlap an engine buffer.
    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), buf, src.len()) };
    Ok(())
}

/// Borrowed string out-params: `*ptr` and `*len`, or NULL and 0 for `None`.
pub(crate) unsafe fn write_str(
    s: Option<&str>,
    ptr: *mut *const c_char,
    len: *mut usize,
) -> Result<(), Error> {
    if ptr.is_null() || len.is_null() {
        return Err(Error::NULL);
    }
    let (p, n) = s.map_or((std::ptr::null(), 0), |s| (s.as_ptr().cast(), s.len()));
    // SAFETY: both checked non-null; the header requires them writable.
    unsafe {
        ptr.write(p);
        len.write(n);
    }
    Ok(())
}

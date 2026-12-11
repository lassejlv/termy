//! Windows pseudo-consoles (ConPTY, Windows 10 1809+).
//!
//! [`Pty::spawn`] creates two anonymous pipes, hands their far ends to `CreatePseudoConsole`,
//! and starts the child with `CreateProcessW` and a `PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE`
//! attribute. The pipes carry VT input and output; the console host translates.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::{self, ManuallyDrop};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::ptr;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::PtyOptions;
use super::windows_sys as sys;

/// A child process attached to a pseudo-console. All methods take `&self`, so a `Pty` can be
/// shared between a reader thread and a writer. Dropping it closes the pseudo-console, which
/// terminates the processes still attached to it.
#[derive(Debug)]
pub struct Pty {
    /// Read end of the console's output pipe. Dropped before the console is closed, because
    /// `ClosePseudoConsole` can block until pending output is read.
    output: ManuallyDrop<File>,
    /// Write end of the console's input pipe.
    input: File,
    console: Mutex<Option<Console>>,
    process: OwnedHandle,
    pid: u32,
    status: OnceLock<ExitStatus>,
}

/// An `HPCON`. Every use goes through the `Mutex` in [`Pty`].
#[derive(Debug)]
struct Console(sys::Hpcon);

// SAFETY: an HPCON is an opaque kernel object handle, usable from any thread.
unsafe impl Send for Console {}

/// `%COMSPEC%`, else `cmd.exe`.
pub fn default_shell() -> PathBuf {
    match std::env::var_os("COMSPEC") {
        Some(shell) if !shell.is_empty() => PathBuf::from(shell),
        _ => PathBuf::from("cmd.exe"),
    }
}

impl Pty {
    pub fn spawn(opts: &PtyOptions) -> io::Result<Pty> {
        let (input_read, input) = pipe()?;
        let (output, output_write) = pipe()?;
        let mut hpc: sys::Hpcon = ptr::null_mut();
        // SAFETY: both handles are valid pipe ends; `hpc` is a valid out-pointer.
        sys::check(unsafe {
            sys::CreatePseudoConsole(
                coord(opts.cols, opts.rows),
                input_read.as_raw_handle(),
                output_write.as_raw_handle(),
                0,
                &mut hpc,
            )
        })?;
        // The console host duplicated its pipe ends; ours must close so EOF can propagate.
        drop((input_read, output_write));
        let console = Console(hpc);

        let started = start_process(opts, &console);
        let (process, pid) = match started {
            Ok(started) => started,
            Err(e) => {
                // SAFETY: `hpc` came from CreatePseudoConsole and is closed exactly once.
                unsafe { sys::ClosePseudoConsole(console.0) };
                return Err(e);
            }
        };
        Ok(Pty {
            output: ManuallyDrop::new(File::from(output)),
            input: File::from(input),
            console: Mutex::new(Some(console)),
            process,
            pid,
            status: OnceLock::new(),
        })
    }

    /// Reads console output. Returns `Ok(0)` once the console is closed.
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.output).read(buf)
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        (&self.input).write(bytes)
    }

    /// Writes all of `bytes`, blocking as needed.
    pub fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.input).write_all(bytes)
    }

    /// Resizes the pseudo-console. Pixel sizes are not used by ConPTY.
    pub fn resize(&self, cols: u16, rows: u16, _px_w: u16, _px_h: u16) -> io::Result<()> {
        match &*self.console.lock().unwrap_or_else(PoisonError::into_inner) {
            // SAFETY: the console is open while it is in the mutex.
            Some(console) => {
                sys::check(unsafe { sys::ResizePseudoConsole(console.0, coord(cols, rows)) })
            }
            None => Ok(()),
        }
    }

    /// The child's exit status if it has exited.
    pub fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        self.reap(0)
    }

    /// Blocks until the child exits.
    pub fn wait(&self) -> io::Result<ExitStatus> {
        self.reap(sys::INFINITE)
            .map(|status| status.expect("infinite wait returned no status"))
    }

    /// Terminates the child (exit code 1) unless it has already exited.
    pub fn kill(&self) -> io::Result<()> {
        if self.status.get().is_some() {
            return Ok(());
        }
        // SAFETY: the process handle is open for the lifetime of `self`.
        sys::cvt(unsafe { sys::TerminateProcess(self.process.as_raw_handle(), 1) })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Windows consoles have no foreground process group: always None.
    pub fn foreground_pid(&self) -> Option<u32> {
        None
    }

    /// The process handle, signalled when the child exits; for `WaitForMultipleObjects`.
    pub(crate) fn process_handle(&self) -> RawHandle {
        self.process.as_raw_handle()
    }

    /// Closes the pseudo-console: the console host flushes its output, closes the output pipe
    /// (readers see EOF) and terminates processes still attached. Idempotent.
    pub(crate) fn hang_up(&self) {
        let console = self
            .console
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(console) = console {
            // SAFETY: taken out of the mutex, so it is closed exactly once.
            unsafe { sys::ClosePseudoConsole(console.0) };
        }
    }

    fn reap(&self, millis: sys::Dword) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status.get() {
            return Ok(Some(*status));
        }
        let handle = self.process.as_raw_handle();
        // SAFETY: the process handle is open for the lifetime of `self`.
        match unsafe { sys::WaitForSingleObject(handle, millis) } {
            sys::WAIT_OBJECT_0 => {}
            sys::WAIT_TIMEOUT => return Ok(None),
            _ => return Err(io::Error::last_os_error()),
        }
        let mut code = sys::STILL_ACTIVE;
        // SAFETY: valid handle and out-pointer.
        sys::cvt(unsafe { sys::GetExitCodeProcess(handle, &mut code) })?;
        Ok(Some(
            *self.status.get_or_init(|| ExitStatus::from_raw(code)),
        ))
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        // SAFETY: `output` is not used again; it must close before the console does.
        unsafe { ManuallyDrop::drop(&mut self.output) };
        self.hang_up();
    }
}

fn coord(cols: u16, rows: u16) -> sys::Coord {
    let clamp = |n: u16| n.clamp(1, i16::MAX as u16) as i16;
    sys::Coord {
        x: clamp(cols),
        y: clamp(rows),
    }
}

/// An anonymous pipe as (read end, write end).
fn pipe() -> io::Result<(OwnedHandle, OwnedHandle)> {
    let (mut read, mut write) = (ptr::null_mut(), ptr::null_mut());
    // SAFETY: valid out-pointers; no security attributes, so the handles are not inheritable.
    sys::cvt(unsafe { sys::CreatePipe(&mut read, &mut write, ptr::null_mut(), 0) })?;
    // SAFETY: CreatePipe succeeded, so both are fresh handles we own.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read),
            OwnedHandle::from_raw_handle(write),
        )
    })
}

/// Starts the child attached to `console`; returns its process handle and id.
fn start_process(opts: &PtyOptions, console: &Console) -> io::Result<(OwnedHandle, u32)> {
    let mut attributes = AttributeList::new(console)?;
    let mut command_line = command_line(opts);
    let mut environment = environment_block(&opts.env);
    let cwd = opts
        .cwd
        .clone()
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from));
    let cwd = cwd
        .filter(|dir| dir.is_dir())
        .map(|dir| wide(dir.as_os_str()));

    // SAFETY: all-zero is a valid STARTUPINFOEXW (null pointers and handles).
    let mut si: sys::StartupInfoExW = unsafe { mem::zeroed() };
    si.startup_info.cb = mem::size_of::<sys::StartupInfoExW>() as u32;
    // Null std handles stop the child from inheriting ours instead of the console's.
    si.startup_info.flags = sys::STARTF_USESTDHANDLES;
    si.attribute_list = attributes.as_mut_ptr();
    // SAFETY: all-zero is a valid PROCESS_INFORMATION.
    let mut pi: sys::ProcessInformation = unsafe { mem::zeroed() };
    // SAFETY: every buffer is NUL-terminated and outlives the call; `si` and `pi` are valid.
    sys::cvt(unsafe {
        sys::CreateProcessW(
            ptr::null(),
            command_line.as_mut_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            sys::EXTENDED_STARTUPINFO_PRESENT | sys::CREATE_UNICODE_ENVIRONMENT,
            environment.as_mut_ptr().cast::<c_void>(),
            cwd.as_ref().map_or(ptr::null(), |dir| dir.as_ptr()),
            &mut si.startup_info,
            &mut pi,
        )
    })?;
    // SAFETY: CreateProcessW succeeded; both handles are ours.
    let (process, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(pi.process),
            OwnedHandle::from_raw_handle(pi.thread),
        )
    };
    drop(thread);
    Ok((process, pi.process_id))
}

/// A one-entry `PROC_THREAD_ATTRIBUTE_LIST` holding the pseudo-console.
struct AttributeList {
    /// u64 storage keeps the opaque list pointer-aligned.
    buf: Vec<u64>,
}

impl AttributeList {
    fn new(console: &Console) -> io::Result<AttributeList> {
        let mut size = 0;
        // SAFETY: a null list with a size out-pointer queries the required size.
        let ok =
            unsafe { sys::InitializeProcThreadAttributeList(ptr::null_mut(), 1, 0, &mut size) };
        let err = io::Error::last_os_error();
        if ok == 0 && err.raw_os_error() != Some(sys::ERROR_INSUFFICIENT_BUFFER) {
            return Err(err);
        }
        let mut buf: Vec<u64> = vec![0; size.div_ceil(8)];
        // SAFETY: `buf` holds at least `size` bytes.
        sys::cvt(unsafe {
            sys::InitializeProcThreadAttributeList(buf.as_mut_ptr().cast(), 1, 0, &mut size)
        })?;
        // Only an initialised list is wrapped, so `Drop` never deletes an uninitialised one.
        let mut list = AttributeList { buf };
        // SAFETY: the attribute value is the HPCON itself, as documented for this attribute.
        let updated = unsafe {
            sys::UpdateProcThreadAttribute(
                list.as_mut_ptr(),
                0,
                sys::PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                console.0,
                mem::size_of::<sys::Hpcon>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        sys::cvt(updated)?;
        Ok(list)
    }

    fn as_mut_ptr(&mut self) -> *mut c_void {
        self.buf.as_mut_ptr().cast()
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        // SAFETY: an `AttributeList` only exists once InitializeProcThreadAttributeList succeeded.
        unsafe { sys::DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}

/// `program args...` quoted for `CommandLineToArgvW` / the MSVC runtime, NUL-terminated.
pub(super) fn command_line(opts: &PtyOptions) -> Vec<u16> {
    let program = match &opts.program {
        Some(program) => OsString::from(program),
        None => default_shell().into_os_string(),
    };
    let mut line = Vec::new();
    push_quoted(&mut line, &program);
    for arg in &opts.args {
        line.push(u16::from(b' '));
        push_quoted(&mut line, OsStr::new(arg));
    }
    line.push(0);
    line
}

fn push_quoted(line: &mut Vec<u16>, arg: &OsStr) {
    let quote = u16::from(b'"');
    let backslash = u16::from(b'\\');
    let needs_quotes = arg.is_empty()
        || arg
            .encode_wide()
            .any(|c| matches!(c, 0x20 | 0x09 | 0x0a | 0x0b | 0x22));
    if !needs_quotes {
        line.extend(arg.encode_wide());
        return;
    }
    line.push(quote);
    let mut backslashes = 0;
    for c in arg.encode_wide() {
        if c == backslash {
            backslashes += 1;
            continue;
        }
        let escaped = if c == quote {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        line.extend(std::iter::repeat_n(backslash, escaped));
        line.push(c);
        backslashes = 0;
    }
    line.extend(std::iter::repeat_n(backslash, backslashes * 2));
    line.push(quote);
}

/// The inherited environment plus `TERM`, `COLORTERM`, `TERMY` and `extra`, as a sorted,
/// double-NUL-terminated UTF-16 block. Names compare case-insensitively, as on Windows.
fn environment_block(extra: &[(String, String)]) -> Vec<u16> {
    let mut vars: BTreeMap<OsString, (OsString, OsString)> = BTreeMap::new();
    let mut set = |name: OsString, value: OsString| {
        let key = OsString::from_wide(&name.encode_wide().map(ascii_upper).collect::<Vec<_>>());
        vars.insert(key, (name, value));
    };
    for (name, value) in std::env::vars_os() {
        set(name, value);
    }
    set("TERM".into(), "xterm-256color".into());
    set("COLORTERM".into(), "truecolor".into());
    set("TERMY".into(), "1".into());
    for (name, value) in extra {
        set(name.into(), value.into());
    }
    for (name, value) in super::IDENTITY {
        set(name.into(), value.into());
    }
    let mut block = Vec::new();
    for (name, value) in vars.values() {
        block.extend(name.encode_wide());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn ascii_upper(c: u16) -> u16 {
    if (u16::from(b'a')..=u16::from(b'z')).contains(&c) {
        c - 32
    } else {
        c
    }
}

fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

/// The name of process `pid`. The terminal's foreground process isn't known on Windows
/// (`Pty::foreground_pid`), so nothing asks for one.
pub fn process_name(_pid: u32) -> Option<String> {
    None
}

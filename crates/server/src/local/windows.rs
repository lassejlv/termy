//! A local-only, overlapped duplex pipe. Both directions verify the account:
//! the listener grants only the current SID access, and clients check the owner
//! of the open handle before sending even the handshake.

mod sys;

use std::fs::File;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn owned(handle: RawHandle) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle.addr() == usize::MAX {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: each caller transfers a new, non-null, non-INVALID_HANDLE_VALUE handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

struct Allocation(RawHandle);

impl Drop for Allocation {
    fn drop(&mut self) {
        // SAFETY: only buffers returned by the security APIs below enter this type.
        unsafe { sys::LocalFree(self.0) };
    }
}

fn sid_string(sid: RawHandle) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: sid belongs to the live TOKEN_USER or returned security descriptor;
    // on success the API supplies a NUL-terminated string to release with LocalFree.
    unsafe {
        if sys::ConvertSidToStringSidW(sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let _guard = Allocation(text.cast());
        let mut n = 0;
        while *text.add(n) != 0 {
            n += 1;
        }
        Ok(String::from_utf16_lossy(std::slice::from_raw_parts(
            text, n,
        )))
    }
}

fn user() -> io::Result<String> {
    let mut raw = null_mut();
    // SAFETY: the process pseudo-handle is valid and raw receives a new token handle.
    if unsafe { sys::OpenProcessToken(sys::GetCurrentProcess(), sys::TOKEN_QUERY, &mut raw) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let token = owned(raw)?;
    let mut info = [0usize; 32];
    let mut size = 0;
    // SAFETY: aligned space for TOKEN_USER and a SID (at most 68 bytes). The first
    // field is SID_AND_ATTRIBUTES.Sid, pointing into info for the duration of this call.
    unsafe {
        if sys::GetTokenInformation(
            token.as_raw_handle(),
            sys::TOKEN_USER,
            info.as_mut_ptr().cast(),
            size_of_val(&info) as u32,
            &mut size,
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        sid_string(*info.as_ptr().cast::<RawHandle>())
    }
}

fn verify_owner(handle: RawHandle, kind: u32, expected: &str) -> io::Result<()> {
    let mut owner = null_mut();
    let mut descriptor = null_mut();
    // SAFETY: a live handle with READ_CONTROL and valid outputs for its owner and
    // descriptor. Other fields are not requested. owner is borrowed from descriptor.
    let code = unsafe {
        sys::GetSecurityInfo(
            handle,
            kind,
            sys::OWNER_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            null_mut(),
            null_mut(),
            &mut descriptor,
        )
    };
    if code != 0 {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    let _guard = Allocation(descriptor);
    if owner.is_null() || sid_string(owner)? != expected {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "wrong Termy object owner",
        ));
    }
    Ok(())
}

fn name(sid: &str) -> Vec<u16> {
    let Some(runtime) = std::env::var_os("TERMY_RUNTIME_DIR") else {
        return wide(&format!(r"\\.\pipe\termy-{sid}"));
    };
    let mut state = DefaultHasher::new();
    runtime.hash(&mut state);
    wide(&format!(r"\\.\pipe\termy-{sid}-{:x}", state.finish()))
}

pub fn connect() -> io::Result<Stream> {
    let sid = user()?;
    let name = name(&sid);
    let end = Instant::now() + super::TIMEOUT;
    loop {
        // SAFETY: name is NUL-terminated; no inheritable handle or template. SQOS
        // requests anonymous impersonation even if the pipe name has been squatted.
        let result = owned(unsafe {
            sys::CreateFileW(
                name.as_ptr(),
                sys::GENERIC_READ_WRITE,
                0,
                null(),
                sys::OPEN_EXISTING,
                sys::OVERLAPPED | sys::SECURITY_SQOS_PRESENT,
                null_mut(),
            )
        });
        match result {
            Ok(handle) => {
                verify_owner(handle.as_raw_handle(), sys::SE_KERNEL_OBJECT, &sid)?;
                return Stream::new(handle);
            }
            Err(e) if e.raw_os_error() == Some(sys::ERROR_PIPE_BUSY) && Instant::now() < end => {
                // SAFETY: same live NUL-terminated pipe name; wait only during connection.
                if unsafe { sys::WaitNamedPipeW(name.as_ptr(), 1000) } == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Err(e) => return Err(e),
        }
    }
}

pub fn detach(command: &mut Command) {
    command.creation_flags(sys::DETACHED_PROCESS | sys::CREATE_NEW_PROCESS_GROUP);
}

struct Pipe {
    file: OwnedHandle,
    closed: AtomicBool,
    timeout: AtomicU32,
}

pub struct Stream {
    pipe: Arc<Pipe>,
    event: OwnedHandle,
}

pub fn timeout(stream: &Stream, timeout: Option<Duration>) -> io::Result<()> {
    let ms = timeout.map_or(u32::MAX, |t| t.as_millis() as u32);
    stream.pipe.timeout.store(ms, Ordering::Relaxed);
    Ok(())
}

pub fn disconnect(stream: &Stream) {
    stream.pipe.closed.store(true, Ordering::SeqCst);
    // SAFETY: cancel both halves. The code that issued each operation still owns
    // and waits on its OVERLAPPED structure and buffer until completion.
    unsafe { sys::CancelIoEx(stream.pipe.file.as_raw_handle(), null()) };
}

impl Stream {
    fn new(file: OwnedHandle) -> io::Result<Self> {
        Self::with_pipe(Arc::new(Pipe {
            file,
            closed: AtomicBool::new(false),
            timeout: AtomicU32::new(u32::MAX),
        }))
    }

    fn with_pipe(pipe: Arc<Pipe>) -> io::Result<Self> {
        // SAFETY: unnamed, initially reset manual event with no inheritance.
        let event = owned(unsafe { sys::CreateEventW(null(), 1, 0, null()) })?;
        Ok(Self { pipe, event })
    }

    pub fn try_clone(&self) -> io::Result<Self> {
        Self::with_pipe(Arc::clone(&self.pipe))
    }

    fn perform(
        &mut self,
        issue: impl FnOnce(RawHandle, *mut sys::Overlapped) -> i32,
    ) -> io::Result<usize> {
        let handle = self.pipe.file.as_raw_handle();
        let mut op = sys::Overlapped {
            internal: [0; 2],
            offset: [0; 2],
            event: self.event.as_raw_handle(),
        };
        let mut bytes = 0;
        if self.pipe.closed.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let op = &raw mut op;
        if issue(handle, op) == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(sys::ERROR_IO_PENDING) {
                return Err(error);
            }
        }
        let ms = self.pipe.timeout.load(Ordering::Relaxed);
        // SAFETY: the operation has its own event. The caller's buffer and op stay
        // live until GetOverlappedResult observes completion, including cancellation.
        unsafe {
            if self.pipe.closed.load(Ordering::SeqCst) {
                sys::CancelIoEx(handle, op);
            }
            if sys::GetOverlappedResultEx(handle, op, &mut bytes, ms, 0) == 0 {
                let error = io::Error::last_os_error();
                sys::CancelIoEx(handle, op);
                sys::GetOverlappedResult(handle, op, &mut bytes, 1);
                return Err(error);
            }
        }
        Ok(bytes as usize)
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: perform waits until the IO no longer uses the writable buffer.
        self.perform(|file, op| unsafe {
            sys::ReadFile(file, buf.as_mut_ptr(), len, null_mut(), op)
        })
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let len = buf.len().min(u32::MAX as usize) as u32;
        // SAFETY: perform waits until the IO no longer uses the readable buffer.
        self.perform(|file, op| unsafe { sys::WriteFile(file, buf.as_ptr(), len, null_mut(), op) })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub struct Listener {
    name: Vec<u16>,
    sddl: Vec<u16>,
    next: Stream,
}

fn with_security<T>(
    sddl: &[u16],
    create: impl FnOnce(&sys::SecurityAttributes) -> io::Result<T>,
) -> io::Result<T> {
    let mut descriptor = null_mut();
    // SAFETY: sddl is a NUL-terminated SDDL revision 1 descriptor. The allocation
    // outlives the call creating the object.
    unsafe {
        if sys::ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let _guard = Allocation(descriptor);
        let attributes = sys::SecurityAttributes {
            size: size_of::<sys::SecurityAttributes>() as u32,
            descriptor,
            inherit: 0,
        };
        create(&attributes)
    }
}

pub fn verify_file(file: &File) -> io::Result<()> {
    verify_owner(file.as_raw_handle(), sys::SE_FILE_OBJECT, &user()?)
}

pub fn create_private(path: &Path) -> io::Result<File> {
    let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let sid = user()?;
    with_security(&wide(&format!("O:{sid}D:P(A;;GA;;;{sid})")), |attributes| {
        // SAFETY: a live NUL-terminated path, valid descriptor and no template handle.
        owned(unsafe {
            sys::CreateFileW(
                name.as_ptr(),
                sys::GENERIC_READ_WRITE,
                0,
                attributes,
                sys::CREATE_NEW,
                0,
                null_mut(),
            )
        })
        .map(File::from)
    })
}

fn instance(name: &[u16], sddl: &[u16], first: u32) -> io::Result<Stream> {
    with_security(sddl, |attributes| {
        // SAFETY: the live name is NUL-terminated and the descriptor outlives the call.
        let file = owned(unsafe {
            sys::CreateNamedPipeW(
                name.as_ptr(),
                sys::PIPE_ACCESS_DUPLEX | sys::OVERLAPPED | first,
                sys::PIPE_REJECT_REMOTE_CLIENTS,
                255,
                65536,
                65536,
                0,
                attributes,
            )
        })?;
        Stream::new(file)
    })
}

impl Listener {
    pub fn bind() -> io::Result<(Self, ())> {
        let sid = user()?;
        let name = name(&sid);
        let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})"));
        let next = match instance(&name, &sddl, sys::FIRST_PIPE_INSTANCE) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                return Err(io::ErrorKind::AddrInUse.into());
            }
            other => other?,
        };
        Ok((Self { name, sddl, next }, ()))
    }

    pub fn accept(&mut self) -> io::Result<Stream> {
        // SAFETY: this is an unconnected server pipe; perform owns the operation
        // and waits until the client arrives. A client may already have connected.
        if let Err(e) = self
            .next
            .perform(|pipe, op| unsafe { sys::ConnectNamedPipe(pipe, op) })
        {
            match e.raw_os_error() {
                Some(sys::ERROR_PIPE_CONNECTED) => {}
                Some(sys::ERROR_NO_DATA) => {
                    self.next = instance(&self.name, &self.sddl, 0)?;
                    return Err(io::ErrorKind::ConnectionAborted.into());
                }
                _ => return Err(e),
            }
        }
        let next = instance(&self.name, &self.sddl, 0)?;
        Ok(std::mem::replace(&mut self.next, next))
    }
}

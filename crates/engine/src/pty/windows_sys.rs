//! Raw kernel32 declarations for ConPTY, checked against the Windows SDK headers (as shipped by
//! mingw-w64: `wincon.h`, `winbase.h`, `processthreadsapi.h`, `synchapi.h`, `namedpipeapi.h`,
//! `minwinbase.h`). Only what the pty and session modules use is declared.

use std::ffi::c_void;
use std::io;

pub type Handle = *mut c_void;
pub type Bool = i32;
pub type Dword = u32;
pub type HResult = i32;
/// `typedef VOID* HPCON;` (wincon.h)
pub type Hpcon = *mut c_void;

/// `typedef struct _COORD { SHORT X; SHORT Y; } COORD;` (wincon.h)
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Coord {
    pub x: i16,
    pub y: i16,
}

/// `STARTUPINFOW` (processthreadsapi.h).
#[repr(C)]
pub struct StartupInfoW {
    pub cb: Dword,
    pub reserved: *mut u16,
    pub desktop: *mut u16,
    pub title: *mut u16,
    pub x: Dword,
    pub y: Dword,
    pub x_size: Dword,
    pub y_size: Dword,
    pub x_count_chars: Dword,
    pub y_count_chars: Dword,
    pub fill_attribute: Dword,
    pub flags: Dword,
    pub show_window: u16,
    pub cb_reserved2: u16,
    pub reserved2: *mut u8,
    pub std_input: Handle,
    pub std_output: Handle,
    pub std_error: Handle,
}

/// `STARTUPINFOEXW { STARTUPINFOW StartupInfo; LPPROC_THREAD_ATTRIBUTE_LIST lpAttributeList; }`
/// (winbase.h).
#[repr(C)]
pub struct StartupInfoExW {
    pub startup_info: StartupInfoW,
    pub attribute_list: *mut c_void,
}

/// `PROCESS_INFORMATION` (processthreadsapi.h).
#[repr(C)]
pub struct ProcessInformation {
    pub process: Handle,
    pub thread: Handle,
    pub process_id: Dword,
    pub thread_id: Dword,
}

/// `#define CREATE_UNICODE_ENVIRONMENT 0x400` (winbase.h)
pub const CREATE_UNICODE_ENVIRONMENT: Dword = 0x400;
/// `#define EXTENDED_STARTUPINFO_PRESENT 0x80000` (winbase.h)
pub const EXTENDED_STARTUPINFO_PRESENT: Dword = 0x80000;
/// `#define STARTF_USESTDHANDLES 0x00000100` (winbase.h)
pub const STARTF_USESTDHANDLES: Dword = 0x100;
/// `ProcThreadAttributeValue(ProcThreadAttributePseudoConsole = 22, FALSE, TRUE, FALSE)`:
/// 22 | `PROC_THREAD_ATTRIBUTE_INPUT` (0x00020000) (winbase.h)
pub const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;
/// `#define INFINITE 0xffffffff` (winbase.h)
pub const INFINITE: Dword = 0xffff_ffff;
/// `#define WAIT_OBJECT_0 ((STATUS_WAIT_0) + 0)` (winbase.h)
pub const WAIT_OBJECT_0: Dword = 0;
/// `#define WAIT_TIMEOUT 258L` (winerror.h)
pub const WAIT_TIMEOUT: Dword = 258;
/// `#define STILL_ACTIVE STATUS_PENDING` = 0x103 (minwinbase.h, winnt.h)
pub const STILL_ACTIVE: Dword = 0x103;
/// `#define ERROR_INSUFFICIENT_BUFFER 122L` (winerror.h)
pub const ERROR_INSUFFICIENT_BUFFER: i32 = 122;

#[link(name = "kernel32")]
unsafe extern "system" {
    // wincon.h (Windows 10 1809+)
    pub fn CreatePseudoConsole(
        size: Coord,
        input: Handle,
        output: Handle,
        flags: Dword,
        pc: *mut Hpcon,
    ) -> HResult;
    pub fn ResizePseudoConsole(pc: Hpcon, size: Coord) -> HResult;
    pub fn ClosePseudoConsole(pc: Hpcon);
    // namedpipeapi.h
    pub fn CreatePipe(
        read: *mut Handle,
        write: *mut Handle,
        attributes: *mut c_void,
        size: Dword,
    ) -> Bool;
    // processthreadsapi.h
    pub fn InitializeProcThreadAttributeList(
        list: *mut c_void,
        count: Dword,
        flags: Dword,
        size: *mut usize,
    ) -> Bool;
    pub fn UpdateProcThreadAttribute(
        list: *mut c_void,
        flags: Dword,
        attribute: usize,
        value: *mut c_void,
        size: usize,
        previous: *mut c_void,
        return_size: *mut usize,
    ) -> Bool;
    pub fn DeleteProcThreadAttributeList(list: *mut c_void);
    pub fn CreateProcessW(
        application: *const u16,
        command_line: *mut u16,
        process_attributes: *mut c_void,
        thread_attributes: *mut c_void,
        inherit_handles: Bool,
        creation_flags: Dword,
        environment: *mut c_void,
        current_directory: *const u16,
        startup_info: *mut StartupInfoW,
        process_information: *mut ProcessInformation,
    ) -> Bool;
    pub fn GetExitCodeProcess(process: Handle, code: *mut Dword) -> Bool;
    pub fn TerminateProcess(process: Handle, code: u32) -> Bool;
    // synchapi.h
    pub fn WaitForSingleObject(handle: Handle, millis: Dword) -> Dword;
    pub fn WaitForMultipleObjects(
        count: Dword,
        handles: *const Handle,
        wait_all: Bool,
        millis: Dword,
    ) -> Dword;
    pub fn CreateEventW(
        attributes: *mut c_void,
        manual_reset: Bool,
        initial_state: Bool,
        name: *const u16,
    ) -> Handle;
    pub fn SetEvent(event: Handle) -> Bool;
    pub fn CancelSynchronousIo(thread: Handle) -> Bool;
}

/// Turns a `FALSE` return into the thread's last error.
pub fn cvt(ret: Bool) -> io::Result<()> {
    if ret == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Turns a failed `HRESULT` into an error, unwrapping `HRESULT_FROM_WIN32` codes.
pub fn check(hr: HResult) -> io::Result<()> {
    match hr as u32 {
        0..=0x7fff_ffff => Ok(()),
        code if code & 0xffff_0000 == 0x8007_0000 => {
            Err(io::Error::from_raw_os_error((code & 0xffff) as i32))
        }
        code => Err(io::Error::other(format!("HRESULT 0x{code:08x}"))),
    }
}

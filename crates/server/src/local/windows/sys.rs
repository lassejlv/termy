//! Windows SDK: winbase.h, namedpipeapi.h, fileapi.h, ioapiset.h, sddl.h and aclapi.h.

use std::os::windows::io::RawHandle as Handle;

pub const GENERIC_READ_WRITE: u32 = 0xc000_0000;
pub const OVERLAPPED: u32 = 0x4000_0000;
pub const FIRST_PIPE_INSTANCE: u32 = 0x0008_0000;
pub const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
pub const OPEN_EXISTING: u32 = 3;
pub const PIPE_ACCESS_DUPLEX: u32 = 3;
pub const PIPE_REJECT_REMOTE_CLIENTS: u32 = 8;
pub const DETACHED_PROCESS: u32 = 8;
pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
pub const TOKEN_QUERY: u32 = 8;
pub const TOKEN_USER: u32 = 1;
pub const SE_KERNEL_OBJECT: u32 = 6;
pub const SE_FILE_OBJECT: u32 = 1;
pub const CREATE_NEW: u32 = 1;
pub const OWNER_SECURITY_INFORMATION: u32 = 1;
pub const ERROR_PIPE_BUSY: i32 = 231;
pub const ERROR_NO_DATA: i32 = 232;
pub const ERROR_IO_PENDING: i32 = 997;
pub const ERROR_PIPE_CONNECTED: i32 = 535;

#[repr(C)]
pub struct Overlapped {
    pub internal: [usize; 2],
    pub offset: [u32; 2],
    pub event: Handle,
}

#[repr(C)]
pub struct SecurityAttributes {
    pub size: u32,
    pub descriptor: Handle,
    pub inherit: i32,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetCurrentProcess() -> Handle;
    pub fn LocalFree(data: Handle) -> Handle;
    pub fn CreateEventW(
        attr: *const SecurityAttributes,
        manual: i32,
        set: i32,
        name: *const u16,
    ) -> Handle;
    pub fn CreateNamedPipeW(
        name: *const u16,
        mode: u32,
        flags: u32,
        instances: u32,
        output: u32,
        input: u32,
        timeout: u32,
        attr: *const SecurityAttributes,
    ) -> Handle;
    pub fn ConnectNamedPipe(file: Handle, op: *mut Overlapped) -> i32;
    pub fn WaitNamedPipeW(name: *const u16, ms: u32) -> i32;
    pub fn CreateFileW(
        name: *const u16,
        access: u32,
        sharing: u32,
        attr: *const SecurityAttributes,
        mode: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    pub fn ReadFile(
        file: Handle,
        buf: *mut u8,
        len: u32,
        read: *mut u32,
        op: *mut Overlapped,
    ) -> i32;
    pub fn WriteFile(
        file: Handle,
        buf: *const u8,
        len: u32,
        written: *mut u32,
        op: *mut Overlapped,
    ) -> i32;
    pub fn CancelIoEx(file: Handle, op: *const Overlapped) -> i32;
    pub fn GetOverlappedResult(
        file: Handle,
        op: *const Overlapped,
        count: *mut u32,
        wait: i32,
    ) -> i32;
    pub fn GetOverlappedResultEx(
        file: Handle,
        op: *const Overlapped,
        count: *mut u32,
        ms: u32,
        alertable: i32,
    ) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    pub fn GetTokenInformation(
        token: Handle,
        class: u32,
        info: Handle,
        capacity: u32,
        size: *mut u32,
    ) -> i32;
    pub fn ConvertSidToStringSidW(sid: Handle, text: *mut *mut u16) -> i32;
    pub fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        sddl: *const u16,
        revision: u32,
        descriptor: *mut Handle,
        length: *mut u32,
    ) -> i32;
    pub fn GetSecurityInfo(
        handle: Handle,
        kind: u32,
        info: u32,
        owner: *mut Handle,
        group: *mut Handle,
        dacl: *mut Handle,
        sacl: *mut Handle,
        descriptor: *mut Handle,
    ) -> u32;
}

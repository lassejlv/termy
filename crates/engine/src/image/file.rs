//! Reading image data from a file, a temporary file or a POSIX shared memory object (`t=f`,
//! `t=t`, `t=s`) with kitty's safety rules: only regular files, nothing under /proc, /sys or /dev
//! (shared memory excepted), opened without blocking so a FIFO can't stall the terminal, a
//! temporary file deleted only when its name says it is one and it lives in a temp directory,
//! and sizes checked against the file before reading.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::load::{Failure, fail};

/// Longest file or shared memory name kitty accepts.
const MAX_NAME: usize = 2048;

/// Reads `size` bytes (0: to the end) from `offset` of the object `name` names, at most `limit`.
pub(super) fn read(
    medium: u8,
    name: &[u8],
    size: u32,
    offset: u32,
    limit: usize,
) -> Result<Vec<u8>, Failure> {
    if name.len() > MAX_NAME {
        return fail("EINVAL", "Filename too long");
    }
    if medium == b's' {
        return shm::read(name, size, offset, limit);
    }
    let path = path_from_bytes(name)?;
    let result = read_regular(&path, size, offset, limit);
    if medium == b't'
        && name.windows(21).any(|w| w == b"tty-graphics-protocol")
        && in_temp_dir(&path)
    {
        let _ = std::fs::remove_file(&path);
    }
    result
}

#[cfg(unix)]
fn path_from_bytes(name: &[u8]) -> Result<PathBuf, Failure> {
    use std::os::unix::ffi::OsStrExt;
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(name)))
}

#[cfg(not(unix))]
fn path_from_bytes(name: &[u8]) -> Result<PathBuf, Failure> {
    match std::str::from_utf8(name) {
        Ok(s) => Ok(PathBuf::from(s)),
        Err(_) => fail("EINVAL", "File name is not UTF-8"),
    }
}

/// Whether reading `path` (symlinks resolved) is allowed at all.
fn allowed(real: &Path) -> bool {
    let mut parts = real.components().skip(1);
    match parts.next().and_then(|c| c.as_os_str().to_str()) {
        Some("proc" | "sys") => false,
        Some("dev") => {
            parts.next().is_some_and(|c| c.as_os_str() == "shm") && parts.next().is_some()
        }
        _ => true,
    }
}

fn in_temp_dir(path: &Path) -> bool {
    let Ok(real) = path.canonicalize() else {
        return false;
    };
    [
        PathBuf::from("/tmp"),
        PathBuf::from("/dev/shm"),
        std::env::temp_dir(),
    ]
    .iter()
    .filter_map(|dir| dir.canonicalize().ok())
    .any(|dir| real.starts_with(dir))
}

fn read_regular(path: &Path, size: u32, offset: u32, limit: usize) -> Result<Vec<u8>, Failure> {
    let real = match path.canonicalize() {
        Ok(real) => real,
        Err(e) => {
            return fail(
                "EBADF",
                format!("Failed to open file for graphics transmission with error: {e}"),
            );
        }
    };
    if !allowed(&real) {
        return fail("EPERM", "Permission denied to read image file");
    }
    let file = match open_nonblocking(&real) {
        Ok(file) => file,
        Err(e) => {
            return fail(
                "EBADF",
                format!("Failed to open file for graphics transmission with error: {e}"),
            );
        }
    };
    read_object(file, size, offset, limit)
}

/// Start and length of the wanted range of an object of `len` bytes, checked against it and
/// against `limit`.
fn range(len: u64, size: u32, offset: u32, limit: usize) -> Result<(u64, u64), Failure> {
    let start = offset as u64;
    let want = if size == 0 {
        len.saturating_sub(start)
    } else {
        size as u64
    };
    if start + want > len {
        return fail(
            "EBADF",
            format!("Failed to map image file at offset: {start} with size: {want}"),
        );
    }
    if want > limit as u64 {
        return fail("EFBIG", "Too much data");
    }
    Ok((start, want))
}

fn fstat_len(file: &File) -> Result<std::fs::Metadata, Failure> {
    file.metadata().or_else(|e| {
        fail(
            "EBADF",
            format!("Failed to fstat() the file with error: {e}"),
        )
    })
}

/// Reads the wanted range of an opened object after checking it is a regular file that holds it.
fn read_object(mut file: File, size: u32, offset: u32, limit: usize) -> Result<Vec<u8>, Failure> {
    let meta = fstat_len(&file)?;
    if !meta.is_file() {
        return fail("EPERM", "Permission denied to read image file");
    }
    let (start, want) = range(meta.len(), size, offset, limit)?;
    let mut data = vec![0; want as usize];
    let read = file
        .seek(SeekFrom::Start(start))
        .and_then(|_| file.read_exact(&mut data));
    match read {
        Ok(()) => Ok(data),
        Err(e) => fail(
            "EBADF",
            format!("Failed to read image file with error: {e}"),
        ),
    }
}

#[cfg(unix)]
fn open_nonblocking(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
    const O_NONBLOCK: i32 = 0x0004;
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "freebsd")))]
    const O_NONBLOCK: i32 = 0o4000;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
}

#[cfg(not(unix))]
fn open_nonblocking(path: &Path) -> std::io::Result<File> {
    File::open(path)
}

#[cfg(unix)]
mod shm {
    //! POSIX shared memory: `shm_open` the name, take the data, then `shm_unlink` it. Linux
    //! reads it like a file; macOS only maps it (its shared memory supports neither `read` nor
    //! a regular file type), and its objects can't shrink, so the mapping stays valid.

    use std::ffi::CString;
    use std::fs::File;
    use std::os::fd::FromRawFd;
    use std::os::raw::{c_char, c_int};

    use super::{Failure, fail};

    unsafe extern "C" {
        #[cfg(target_vendor = "apple")]
        fn shm_open(name: *const c_char, oflag: c_int, ...) -> c_int;
        #[cfg(not(target_vendor = "apple"))]
        fn shm_open(name: *const c_char, oflag: c_int, mode: u32) -> c_int;
        fn shm_unlink(name: *const c_char) -> c_int;
    }

    const O_RDONLY: c_int = 0;

    pub(super) fn read(
        name: &[u8],
        size: u32,
        offset: u32,
        limit: usize,
    ) -> Result<Vec<u8>, Failure> {
        let Ok(cname) = CString::new(name) else {
            return fail("EINVAL", "Shared memory name holds a NUL byte");
        };
        // SAFETY: `cname` is a valid NUL-terminated string for the duration of the call.
        #[cfg(target_vendor = "apple")]
        let fd = unsafe { shm_open(cname.as_ptr(), O_RDONLY) };
        // SAFETY: as above; the mode is ignored without O_CREAT.
        #[cfg(not(target_vendor = "apple"))]
        let fd = unsafe {
            // Linux shm_open passes flags to openat. Do not block on a FIFO
            // before read_object can reject non-regular descriptors.
            let nonblock = if cfg!(target_os = "linux") { 0o4000 } else { 0 };
            shm_open(cname.as_ptr(), O_RDONLY | nonblock, 0)
        };
        if fd < 0 {
            let e = std::io::Error::last_os_error();
            return fail(
                "EBADF",
                format!("Failed to open file for graphics transmission with error: {e}"),
            );
        }
        // SAFETY: `fd` was just opened and nothing else owns it.
        let file = unsafe { File::from_raw_fd(fd) };
        #[cfg(target_vendor = "apple")]
        let result = map::copy(&file, size, offset, limit);
        #[cfg(not(target_vendor = "apple"))]
        let result = super::read_object(file, size, offset, limit);
        // SAFETY: `cname` is valid; unlinking a name that is already gone only returns an error.
        unsafe { shm_unlink(cname.as_ptr()) };
        result
    }

    #[cfg(any(target_vendor = "apple", test))]
    pub(super) mod map {
        use std::ffi::c_void;
        use std::fs::File;
        use std::os::fd::AsRawFd;
        use std::os::raw::c_int;

        use super::super::{Failure, fail, fstat_len, range};

        unsafe extern "C" {
            fn mmap(
                addr: *mut c_void,
                len: usize,
                prot: c_int,
                flags: c_int,
                fd: c_int,
                offset: i64,
            ) -> *mut c_void;
            fn munmap(addr: *mut c_void, len: usize) -> c_int;
        }

        const PROT_READ: c_int = 1;
        const MAP_SHARED: c_int = 1;

        /// Copies the wanted range out of a read-only mapping of the whole object up to it (an
        /// unaligned offset can't be mapped directly).
        pub fn copy(file: &File, size: u32, offset: u32, limit: usize) -> Result<Vec<u8>, Failure> {
            let (start, want) = range(fstat_len(file)?.len(), size, offset, limit)?;
            if want == 0 {
                return Ok(Vec::new());
            }
            let total = (start + want) as usize;
            // SAFETY: a fresh read-only mapping of an open descriptor; the result is checked.
            let addr = unsafe {
                mmap(
                    std::ptr::null_mut(),
                    total,
                    PROT_READ,
                    MAP_SHARED,
                    file.as_raw_fd(),
                    0,
                )
            };
            if addr as isize == -1 {
                let e = std::io::Error::last_os_error();
                return fail("EBADF", format!("Failed to map image file with error: {e}"));
            }
            // SAFETY: the mapping covers `total` bytes, inside the object's size checked above.
            let data = unsafe {
                std::slice::from_raw_parts((addr as *const u8).add(start as usize), want as usize)
            }
            .to_vec();
            // SAFETY: unmaps exactly the mapping made above.
            unsafe { munmap(addr, total) };
            Ok(data)
        }
    }
}

#[cfg(not(unix))]
mod shm {
    use super::{Failure, fail};

    pub(super) fn read(
        _name: &[u8],
        _size: u32,
        _offset: u32,
        _limit: usize,
    ) -> Result<Vec<u8>, Failure> {
        fail(
            "EINVAL",
            "Shared memory transmission needs POSIX shared memory",
        )
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn scratch(name: &str, data: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("termy-image-file-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, data).unwrap();
        path
    }

    fn code(r: Result<Vec<u8>, Failure>) -> &'static str {
        r.err().map_or("OK", |f| f.code)
    }

    #[test]
    fn device_and_kernel_files_are_refused() {
        for p in ["/proc/self/status", "/sys/kernel", "/dev/null", "/dev/shm"] {
            assert!(!allowed(Path::new(p)), "{p}");
        }
        assert!(allowed(Path::new("/dev/shm/x")));
        assert!(allowed(Path::new("/tmp/x")));
        assert!(allowed(Path::new("/home/a/procedure.png")));
    }

    #[test]
    fn ranges_are_checked_against_the_file() {
        let path = scratch("range", b"0123456789");
        assert_eq!(
            read(b'f', path.as_os_str().as_encoded_bytes(), 4, 3, 100).unwrap(),
            b"3456"
        );
        assert_eq!(
            read(b'f', path.as_os_str().as_encoded_bytes(), 0, 7, 100).unwrap(),
            b"789"
        );
        assert_eq!(
            code(read(b'f', path.as_os_str().as_encoded_bytes(), 4, 8, 100)),
            "EBADF"
        );
        assert_eq!(
            code(read(b'f', path.as_os_str().as_encoded_bytes(), 0, 0, 5)),
            "EFBIG"
        );
        assert_eq!(code(read(b'f', b"/nonexistent/x", 0, 0, 5)), "EBADF");
        assert_eq!(code(read(b'f', &[b'a'; MAX_NAME + 1], 0, 0, 5)), "EINVAL");
        assert_eq!(code(read(b'f', b"/dev/zero", 0, 0, 5)), "EPERM");
    }

    #[test]
    fn mapping_copies_any_range() {
        let path = scratch("map", &(0..=255).collect::<Vec<u8>>());
        let file = File::open(&path).unwrap();
        let copy = |size, offset| shm::map::copy(&file, size, offset, 1000);
        assert_eq!(copy(3, 253).unwrap(), [253, 254, 255]);
        assert_eq!(copy(0, 250).unwrap(), [250, 251, 252, 253, 254, 255]);
        assert_eq!(copy(0, 256).unwrap(), []);
        assert_eq!(code(copy(2, 255)), "EBADF");
        assert_eq!(code(shm::map::copy(&file, 0, 0, 10)), "EFBIG");
    }

    #[test]
    fn temporary_files_go_only_when_named_so_in_a_temp_dir() {
        let kept = scratch("plain-temp", b"abc");
        assert_eq!(
            read(b't', kept.as_os_str().as_encoded_bytes(), 0, 0, 10).unwrap(),
            b"abc"
        );
        assert!(kept.exists());
        let gone = scratch("tty-graphics-protocol-x", b"abc");
        assert_eq!(
            read(b't', gone.as_os_str().as_encoded_bytes(), 0, 0, 10).unwrap(),
            b"abc"
        );
        assert!(!gone.exists());
        let file = scratch("tty-graphics-protocol-y", b"abc");
        assert_eq!(
            read(b'f', file.as_os_str().as_encoded_bytes(), 0, 0, 10).unwrap(),
            b"abc"
        );
        assert!(file.exists(), "t=f never deletes");
    }

    #[test]
    fn a_fifo_is_refused_without_blocking() {
        #[cfg(target_vendor = "apple")]
        type Mode = u16;
        #[cfg(not(target_vendor = "apple"))]
        type Mode = u32;
        unsafe extern "C" {
            fn mkfifo(path: *const std::os::raw::c_char, mode: Mode) -> std::os::raw::c_int;
        }
        let path = scratch("fifo", b"");
        std::fs::remove_file(&path).unwrap();
        let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { mkfifo(c.as_ptr(), 0o600) }, 0);
        assert_eq!(
            code(read(b'f', path.as_os_str().as_encoded_bytes(), 0, 0, 10)),
            "EPERM"
        );
    }
}

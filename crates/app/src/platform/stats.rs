//! The process's own CPU time and memory, for the debug overlay. Read only while the overlay
//! shows, once a second.

use std::time::Duration;

/// CPU time the process has used, user and system together.
pub fn cpu_time() -> Option<Duration> {
    imp::cpu_time()
}

/// Memory the process holds: its physical footprint on macOS, resident set elsewhere, in bytes.
pub fn memory() -> Option<u64> {
    imp::memory()
}

#[cfg(unix)]
mod imp {
    use std::ffi::c_int;
    use std::time::Duration;

    const RUSAGE_SELF: c_int = 0;

    /// `struct rusage`: two `timeval`s, then fields this doesn't read. A `timeval` is 16 bytes
    /// on every 64-bit Unix (macOS pads its 4-byte microseconds).
    #[repr(C)]
    struct Rusage {
        utime: [i64; 2],
        stime: [i64; 2],
        rest: [i64; 14],
    }

    unsafe extern "C" {
        fn getrusage(who: c_int, usage: *mut Rusage) -> c_int;
    }

    pub fn cpu_time() -> Option<Duration> {
        let mut usage = Rusage {
            utime: [0; 2],
            stime: [0; 2],
            rest: [0; 14],
        };
        // SAFETY: `usage` is a writable `struct rusage` for the duration of the call.
        if unsafe { getrusage(RUSAGE_SELF, &mut usage) } != 0 {
            return None;
        }
        let time = |[secs, micros]: [i64; 2]| {
            Duration::from_secs(secs.max(0) as u64)
                + Duration::from_micros((micros & 0xffff_ffff).max(0) as u64)
        };
        Some(time(usage.utime) + time(usage.stime))
    }

    #[cfg(target_os = "macos")]
    pub fn memory() -> Option<u64> {
        /// `rusage_info_v0`: the process's UUID, then ten counters; the eighth is the physical
        /// footprint Activity Monitor shows.
        #[repr(C)]
        struct RusageInfo {
            uuid: [u8; 16],
            counters: [u64; 10],
        }
        const RUSAGE_INFO_V0: c_int = 0;
        const PHYS_FOOTPRINT: usize = 7;
        unsafe extern "C" {
            fn getpid() -> c_int;
            fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut RusageInfo) -> c_int;
        }
        let mut info = RusageInfo {
            uuid: [0; 16],
            counters: [0; 10],
        };
        // SAFETY: `info` is a writable `rusage_info_v0` for the duration of the call.
        let ok = unsafe { proc_pid_rusage(getpid(), RUSAGE_INFO_V0, &mut info) } == 0;
        ok.then_some(info.counters[PHYS_FOOTPRINT])
    }

    #[cfg(not(target_os = "macos"))]
    pub fn memory() -> Option<u64> {
        unsafe extern "C" {
            fn sysconf(name: c_int) -> std::ffi::c_long;
        }
        #[cfg(target_os = "linux")]
        const PAGESIZE: c_int = 30;
        #[cfg(not(target_os = "linux"))]
        const PAGESIZE: c_int = 47;
        let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
        let pages: u64 = statm.split_ascii_whitespace().nth(1)?.parse().ok()?;
        // SAFETY: sysconf reads a constant.
        let page = unsafe { sysconf(PAGESIZE) };
        Some(pages * u64::try_from(page).ok()?)
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::time::Duration;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    /// `PROCESS_MEMORY_COUNTERS`.
    #[repr(C)]
    struct MemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        rest: [usize; 6],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut MemoryCounters,
            cb: u32,
        ) -> i32;
    }

    pub fn cpu_time() -> Option<Duration> {
        let zero = || FileTime { low: 0, high: 0 };
        let (mut c, mut e, mut k, mut u) = (zero(), zero(), zero(), zero());
        // SAFETY: the pseudo-handle needs no closing; the four times are writable.
        let ok =
            unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) } != 0;
        let ticks = |t: &FileTime| (u64::from(t.high) << 32) | u64::from(t.low);
        ok.then(|| Duration::from_nanos((ticks(&k) + ticks(&u)) * 100))
    }

    pub fn memory() -> Option<u64> {
        let mut counters = MemoryCounters {
            cb: std::mem::size_of::<MemoryCounters>() as u32,
            page_fault_count: 0,
            peak_working_set: 0,
            working_set: 0,
            rest: [0; 6],
        };
        // SAFETY: `counters` is writable and its size is given.
        let ok =
            unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) }
                != 0;
        ok.then_some(counters.working_set as u64)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_process_reads_its_own_cpu_time_and_memory() {
        let before = super::cpu_time().expect("cpu time");
        let mut x = 0u64;
        for i in 0..20_000_000u64 {
            x = x.wrapping_mul(31).wrapping_add(i);
        }
        std::hint::black_box(x);
        assert!(super::cpu_time().unwrap() > before);
        let memory = super::memory().expect("memory");
        assert!((1 << 20..1 << 40).contains(&memory), "{memory}");
    }
}

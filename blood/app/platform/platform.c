/* What app/platform needs of C: constants the compiler knows and calls whose structs Blood should
 * not lay out by hand. */
#include <stdint.h>
#include <sys/resource.h>
#include <unistd.h>

#ifdef __APPLE__
#include <libproc.h>
#endif

/* 1 on 64-bit ARM, 0 on x86-64: the architecture this binary was built for. */
int32_t termy_app_is_arm64(void) {
#if defined(__aarch64__)
    return 1;
#else
    return 0;
#endif
}

static int64_t micros(struct timeval t) { return (int64_t)t.tv_sec * 1000000 + (int64_t)t.tv_usec; }

/* User and system time together, in microseconds; -1 when it can't be read. */
int64_t termy_app_cpu_micros(void) {
    struct rusage usage;
    if (getrusage(RUSAGE_SELF, &usage) != 0) return -1;
    return micros(usage.ru_utime) + micros(usage.ru_stime);
}

/* The physical footprint Activity Monitor shows on macOS, 0 when it can't be read; elsewhere the
 * size of a page, which /proc/self/statm counts in. */
uint64_t termy_app_memory_unit(void) {
#ifdef __APPLE__
    struct rusage_info_v0 info;
    if (proc_pid_rusage(getpid(), RUSAGE_INFO_V0, (rusage_info_t *)&info) != 0) return 0;
    return info.ri_phys_footprint;
#else
    long page = sysconf(_SC_PAGESIZE);
    return page > 0 ? (uint64_t)page : 0;
#endif
}

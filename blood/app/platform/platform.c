/* What app/platform needs of C: constants the compiler knows and calls whose structs Blood should
 * not lay out by hand. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/un.h>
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

uint32_t termy_app_uid(void) { return (uint32_t)getuid(); }

/* `write` on a socket, which answers EPIPE and raises no signal when the other end is gone. */
int64_t termy_app_send(int32_t fd, const uint8_t *bytes, size_t len) {
#ifdef __APPLE__
    return send(fd, bytes, len, 0);
#else
    return send(fd, bytes, len, MSG_NOSIGNAL);
#endif
}

/* A stream socket connected to the one at `path`; `hidden` is Linux's abstract namespace, whose
 * names start with a NUL. -1 and errno when it can't. */
int32_t termy_app_unix_connect(const uint8_t *path, size_t len, int32_t hidden) {
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    size_t at = hidden ? 1 : 0;
    if (at + len + 1 > sizeof addr.sun_path) {
        errno = ENAMETOOLONG;
        return -1;
    }
    memcpy(addr.sun_path + at, path, len);
    int fd = socket(AF_UNIX, SOCK_STREAM, 0);
    if (fd < 0) return -1;
    fcntl(fd, F_SETFD, FD_CLOEXEC);
#ifdef __APPLE__
    int on = 1;
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
    socklen_t size = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + at + len + (hidden ? 0 : 1));
    if (connect(fd, (struct sockaddr *)&addr, size) != 0) {
        int saved = errno;
        close(fd);
        errno = saved;
        return -1;
    }
    return fd;
}

#ifdef __APPLE__
#include <CoreFoundation/CoreFoundation.h>
#include <CoreServices/CoreServices.h>

static CFStringRef cf(const char *s) { return CFStringCreateWithCString(NULL, s, kCFStringEncodingUTF8); }

/* Makes the app `id` open shell scripts, Unix executables and termy:// links. 0 when it does; 1 when
 * this isn't the installed app; 2 and 3 when macOS refused the files or the links, with why in
 * `status`. */
int32_t termy_app_set_default_terminal(const char *id, int32_t *status) {
    static const char *const kinds[] = {"public.unix-executable", "com.apple.terminal.shell-script"};
    CFBundleRef bundle = CFBundleGetMainBundle();
    CFStringRef running = bundle ? CFBundleGetIdentifier(bundle) : NULL;
    CFStringRef app = cf(id);
    int32_t step = 0;
    if (!running || !CFEqual(running, app)) step = 1;
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
    for (int i = 0; step == 0 && i < 2; i++) {
        CFStringRef kind = cf(kinds[i]);
        *status = LSSetDefaultRoleHandlerForContentType(kind, kLSRolesShell, app);
        CFRelease(kind);
        if (*status != 0) step = 2;
    }
    if (step == 0) {
        *status = LSSetDefaultHandlerForURLScheme(CFSTR("termy"), app);
        if (*status != 0) step = 3;
    }
#pragma clang diagnostic pop
    CFRelease(app);
    return step;
}
#endif

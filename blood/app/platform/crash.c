/* The half of the crash log that runs while the process ends. A trap (an index out of range, an
 * overflow, a failed assert) has no hook in Blood: its reporter prints the message to stderr with
 * `dprintf`, then a backtrace, and calls _exit. This program's own `dprintf` stands in front of
 * libc's, so the message also reaches the crash log, with a backtrace taken here. */
#define _GNU_SOURCE
#include <errno.h>
#include <execinfo.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

/* A report past this size starts over, so a crash loop can't fill the disk. */
#define MAX_LOG (1 << 20)

static char log_path[1024];
static char report_head[256];
static pthread_t main_thread;
static atomic_int armed;
static void put(int fd, const char *s, size_t n) {
    while (n > 0) {
        ssize_t w = write(fd, s, n);
        if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return;
        s += w;
        n -= (size_t)w;
    }
}

/* The end of this thread's stack. */
static uintptr_t stack_end(void) {
#ifdef __APPLE__
    return (uintptr_t)pthread_get_stackaddr_np(pthread_self());
#else
    pthread_attr_t attr;
    void *low = NULL;
    size_t size = 0;
    if (pthread_getattr_np(pthread_self(), &attr) != 0) return 0;
    pthread_attr_getstack(&attr, &low, &size);
    pthread_attr_destroy(&attr);
    return (uintptr_t)low + size;
#endif
}

/* The return addresses up the chain of frame pointers, which Blood keeps; it has no unwind tables
 * for `backtrace` to follow. */
static int callers(uintptr_t *frame, void **out, int max) {
    uintptr_t end = stack_end();
    int n = 0;
    while (n < max && (uintptr_t)frame + 2 * sizeof *frame <= end && frame[1] != 0) {
        out[n++] = (void *)frame[1];
        uintptr_t *next = (uintptr_t *)frame[0];
        if (next <= frame || (uintptr_t)next % sizeof *frame != 0) break;
        frame = next;
    }
    return n;
}

static void report(const char *message, size_t len) {
    struct stat st;
    int fresh = stat(log_path, &st) == 0 && st.st_size > MAX_LOG;
    int fd = open(log_path, O_WRONLY | O_CREAT | O_CLOEXEC | (fresh ? O_TRUNC : O_APPEND), 0644);
    if (fd < 0) return;
    char name[64] = "main";
    if (!pthread_equal(pthread_self(), main_thread) &&
        (pthread_getname_np(pthread_self(), name, sizeof name) != 0 || !name[0]))
        strcpy(name, "unnamed");
    char head[512];
    int n = snprintf(head, sizeof head, report_head, (long long)time(NULL), name);
    if (n > 0) put(fd, head, (size_t)n < sizeof head ? (size_t)n : sizeof head - 1);
    put(fd, message, len);
    static const char title[] = "backtrace:\n";
    if (len > 0 && message[len - 1] != '\n') put(fd, "\n", 1);
    put(fd, title, sizeof title - 1);
    void *frames[64];
    backtrace_symbols_fd(frames, callers(__builtin_frame_address(0), frames, 64), fd);
    close(fd);
}

int dprintf(int fd, const char *restrict format, ...) {
    char text[4096];
    va_list args;
    va_start(args, format);
    int n = vsnprintf(text, sizeof text, format, args);
    va_end(args);
    if (n < 0) return n;
    if ((size_t)n >= sizeof text) n = sizeof text - 1;
    if (fd == STDERR_FILENO && atomic_load(&armed) &&
        (strncmp(text, "blood trap", 10) == 0 || strncmp(text, "blood failure", 13) == 0))
        report(text, (size_t)n);
    put(fd, text, (size_t)n);
    return n;
}

/* Logs traps to `path` from now on. `head` is the report's first lines, a printf format of our own
 * for the time and the thread's name. Returns 0 when either is too long. */
int32_t termy_app_crash_install(const char *path, const char *head) {
    if (strlen(path) >= sizeof log_path || strlen(head) >= sizeof report_head) return 0;
    strcpy(log_path, path);
    strcpy(report_head, head);
    main_thread = pthread_self();
    atomic_store(&armed, 1);
    return 1;
}

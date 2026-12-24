// Shared lock-free shell lifecycle state and wake-coalescing handle for native UI shells.
// The wake handle coalesces asynchronous OS wake notifications into one pending byte/event:
// claim() transitions false -> true with seq_cst so only one producer enqueues the wake, cancel()
// reverts a claim after an enqueue failure that leaves no wake guaranteed queued (dedicated wake
// queues such as a Linux pipe or eventfd may skip cancel on full/EAGAIN because a full queue
// already holds a wake for the reader; shared queues such as Win32 PostMessageW must always
// cancel), and clear() runs only after the wake source has been drained so a concurrent claim
// cannot lose its wake.
// The core bundles this handle with a monotonic closing latch, a bounded live-poll depth counter,
// and visibility.
#pragma once
#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct UiShellWake {
    atomic_bool pending;
} UiShellWake;

#define UI_SHELL_WAKE_INIT { false }

static inline void ui_shell_wake_init(UiShellWake *w) {
    if (w) atomic_init(&w->pending, false);
}

// Returns true only when transitioning false -> true (the caller must then enqueue the OS wake).
// seq_cst prevents the store-load lost-wake race with ui_shell_wake_clear.
static inline bool ui_shell_wake_claim(UiShellWake *w) {
    return w && !atomic_exchange_explicit(&w->pending, true, memory_order_seq_cst);
}

// Reverts a claim after an enqueue failure that leaves no wake guaranteed queued. Only dedicated
// wake queues (such as a Linux pipe or eventfd, where full/EAGAIN proves a wake is already pending
// for the reader) may skip this on a full queue; shared queues (such as Win32 PostMessageW) can be
// filled by unrelated messages and must cancel on every enqueue failure.
static inline void ui_shell_wake_cancel(UiShellWake *w) {
    if (w) atomic_store_explicit(&w->pending, false, memory_order_seq_cst);
}

// Call ONLY after draining the OS wake source and before re-checking the inbox.
static inline void ui_shell_wake_clear(UiShellWake *w) {
    if (w) atomic_store_explicit(&w->pending, false, memory_order_seq_cst);
}

static inline bool ui_shell_wake_is_pending(const UiShellWake *w) {
    return w && atomic_load_explicit(&w->pending, memory_order_acquire);
}

typedef struct UiShellCore {
    atomic_bool   closing;
    UiShellWake   wake;
    _Atomic uint32_t live_poll_depth;
    atomic_bool   visible;
} UiShellCore;

// Must be called before any concurrent access, just like atomic_init. For static or global wake
// handles (such as macOS's g_wake_pending), zero-init { 0 } or UI_SHELL_WAKE_INIT is also valid.
static inline void ui_shell_core_init(UiShellCore *c, bool visible) {
    if (!c) return;
    atomic_init(&c->closing, false);
    ui_shell_wake_init(&c->wake);
    atomic_init(&c->live_poll_depth, 0u);
    atomic_init(&c->visible, visible);
}

// Monotonic: returns true strictly once on the first false -> true transition.
static inline bool ui_shell_core_begin_close(UiShellCore *c) {
    return c && !atomic_exchange_explicit(&c->closing, true, memory_order_acq_rel);
}

static inline bool ui_shell_core_is_closing(const UiShellCore *c) {
    return c && atomic_load_explicit(&c->closing, memory_order_acquire);
}

static inline bool ui_shell_core_live_enter(UiShellCore *c) {
    if (!c) return false;
    uint32_t cur = atomic_load_explicit(&c->live_poll_depth, memory_order_relaxed);
    for (;;) {
        if (cur == UINT32_MAX) return false;
        if (atomic_compare_exchange_weak_explicit(&c->live_poll_depth, &cur, cur + 1u,
                                                  memory_order_acq_rel, memory_order_relaxed)) {
            return true;
        }
    }
}

static inline bool ui_shell_core_live_leave(UiShellCore *c) {
    if (!c) return false;
    uint32_t cur = atomic_load_explicit(&c->live_poll_depth, memory_order_relaxed);
    for (;;) {
        if (cur == 0u) return false;
        if (atomic_compare_exchange_weak_explicit(&c->live_poll_depth, &cur, cur - 1u,
                                                  memory_order_acq_rel, memory_order_relaxed)) {
            return true;
        }
    }
}

static inline uint32_t ui_shell_core_live_depth(const UiShellCore *c) {
    return c ? atomic_load_explicit(&c->live_poll_depth, memory_order_acquire) : 0u;
}

static inline bool ui_shell_core_live_active(const UiShellCore *c) {
    return ui_shell_core_live_depth(c) != 0u;
}

static inline void ui_shell_core_set_visible(UiShellCore *c, bool visible) {
    if (c) atomic_store_explicit(&c->visible, visible, memory_order_release);
}

static inline bool ui_shell_core_is_visible(const UiShellCore *c) {
    return c && atomic_load_explicit(&c->visible, memory_order_acquire);
}

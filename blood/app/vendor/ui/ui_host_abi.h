// Single C SSOT for Blood's unified cross-platform WindowHost ABI (pkg/ui/host_abi.blood, 59
// host functions), shared by macOS (pkg/ui/mac/), Linux (pkg/ui/linux/), and Windows (pkg/ui/win/).
// GPU instance and event structs come from mac/ui_types.h (derived from pkg/ui/gpu_abi.blood).
// UiDisplayMetrics, UiA11yNode, UiImeCursor, UiLiveEventFn, and all 59 blood_ui_* prototypes
// come from ui_host_abi_gen.h (derived from pkg/ui/{display,a11y,host_abi}.blood via @derive(abi.C)).
#pragma once
#include "mac/ui_types.h"
#include "ui_host_abi_gen.h"

// blood_ui_open's kind (pkg/ui/host_abi.blood's SurfaceMode.open_bits()): a titled, resizable
// window, a borderless floating panel, or a transparent non-key overlay HUD; flag bits may be
// OR-ed in (flags == 0 keeps legacy Standard/FloatingPanel defaults).
#define UI_WINDOW_STANDARD        0u
#define UI_WINDOW_FLOATING_PANEL  1u
#define UI_WINDOW_OVERLAY_HUD     2u
#define UI_WINDOW_KIND_MASK       0x7Fu
#define UI_WINDOW_START_HIDDEN    0x80u
#define UI_WINDOW_HEADLESS_DAEMON 0x100u
#define UI_WINDOW_NO_KEY          0x200u
#define UI_WINDOW_IGNORES_MOUSE   0x400u
#define UI_WINDOW_ACTIVATING      0x800u
#define UI_WINDOW_UNIFIED_TOOLBAR 0x1000u
#define UI_WINDOW_SCALE_1X        0x2000u
#define UI_WINDOW_LIGHT           0x4000u
#define UI_WINDOW_TABBED          0x8000u

// Per-process window handle table capacity (matches pkg/ui/ui_host_table.h; handles pack
// ((gen << 32) | (slot + 1)) for ABA safety; 0 is invalid/full).
#ifndef UI_MAX_WINDOWS
#define UI_MAX_WINDOWS            16u
#endif

// Window stacking levels for blood_ui_set_window_level (pkg/ui/host_abi.blood's WindowLevel).
#define UI_WINDOW_LEVEL_NORMAL       0u
#define UI_WINDOW_LEVEL_FLOATING     1u
#define UI_WINDOW_LEVEL_STATUS       2u
#define UI_WINDOW_LEVEL_POPUP        3u
#define UI_WINDOW_LEVEL_SCREEN_SAVER 4u

// Pointer cursor shapes for blood_ui_set_cursor (pkg/ui/host_abi.blood's PointerCursor.raw()).
#define UI_CURSOR_DEFAULT   0u
#define UI_CURSOR_POINTER   1u
#define UI_CURSOR_TEXT      2u
#define UI_CURSOR_RESIZE_EW 3u
#define UI_CURSOR_RESIZE_NS 4u
// Termy: the shapes after it, in the order of ui.PointerCursor.
#define UI_CURSOR_HIDDEN    5u
#define UI_CURSOR_LAST      26u

// blood_ui_present_frame flag bits: synchronous subview transaction, or offscreen-only render.
#ifndef UI_PRESENT_SYNC_TX
#define UI_PRESENT_SYNC_TX        0x10u
#endif
#ifndef UI_PRESENT_OFFSCREEN
#define UI_PRESENT_OFFSCREEN      0x8u
#endif

// Maximum rect count for blood_ui_set_overlay_hits (pkg/ui/host_abi.blood's OVERLAY_HIT_CAP).
#define UI_OVERLAY_HIT_CAP        16384u

// HostEvent.kind values matching pkg/ui/shell_core.blood.
#define UI_EV_HOTKEY      11u
#define UI_EV_BLUR        12u
#define UI_EV_FOCUS       13u
#define UI_EV_MODS        14u
#define UI_EV_PREEDIT     15u
#define UI_EV_COMMIT      16u
#define UI_EV_A11Y_ACTION 17u
#define UI_EV_KEY_UP      18u
// macOS applicationShouldHandleReopen:hasVisibleWindows:; mods bit 0 and a are 1 when visible
// windows exist, 0 otherwise. Matches ui.EV_REOPEN in pkg/ui/host/abi.blood.
#define UI_EV_REOPEN      19u
// UI_EV_COMMIT mods bit: set when active marked/preedit text preceded the commit.
// UI_MOD_REPEAT (16u, disjoint from UI_COMMIT_COMPOSED) is set instead when an uncomposed
// commit came from OS key auto-repeat; the two flags are never combined.
#define UI_COMMIT_COMPOSED 1u
// EV_QUIT (kind == 10) mods bit set for app-level termination (Cmd+Q, Quit menu item, Dock Quit,
// AppleEvent, or OS logout/shutdown); 0u means single-window close; a == 0. Matches ui.QUIT_APP
// in pkg/ui/host/abi.blood.
#define UI_QUIT_APP       1u

// Wire key codes carried in HostEvent.a (matching pkg/ui/shell_core.blood's HOST_KEY_*).
// Arrow, function (F1..F12), and navigation/editing keys use AppKit function-key scalars
// 0xF700..0xF703, 0xF704..0xF70F, and 0xF728..0xF72D across macOS, Linux, and Windows
// without changing HostEvent layout.
#define UI_KEY_TAB        9
#define UI_KEY_ENTER      13
#define UI_KEY_ESCAPE     27
#define UI_KEY_SPACE      32
#define UI_KEY_BACKSPACE  127
#define UI_KEY_UP         0xF700
#define UI_KEY_DOWN       0xF701
#define UI_KEY_LEFT       0xF702
#define UI_KEY_RIGHT      0xF703
#define UI_KEY_F1         0xF704
#define UI_KEY_F2         0xF705
#define UI_KEY_F3         0xF706
#define UI_KEY_F4         0xF707
#define UI_KEY_F5         0xF708
#define UI_KEY_F6         0xF709
#define UI_KEY_F7         0xF70A
#define UI_KEY_F8         0xF70B
#define UI_KEY_F9         0xF70C
#define UI_KEY_F10        0xF70D
#define UI_KEY_F11        0xF70E
#define UI_KEY_F12        0xF70F
#define UI_KEY_DELETE     0xF728
#define UI_KEY_HOME       0xF729
#define UI_KEY_END        0xF72B
#define UI_KEY_PAGE_UP    0xF72C
#define UI_KEY_PAGE_DOWN  0xF72D

// UI_EV_A11Y_ACTION mods values (pkg/ui/shell_core.blood's A11Y_ACT_*).
#define UI_A11Y_ACT_PRESS 1u
#define UI_A11Y_ACT_FOCUS 2u
#define UI_A11Y_ACT_VOICE 3u
// UiA11yNode.role discriminants matching pkg/ui/a11y.blood's Role.raw().
#define UI_A11Y_ROLE_GROUP       0u
#define UI_A11Y_ROLE_GRID        1u
#define UI_A11Y_ROLE_SCROLL_VIEW 2u
#define UI_A11Y_ROLE_LIST        3u
#define UI_A11Y_ROLE_LIST_ITEM   4u
#define UI_A11Y_ROLE_HEADING     5u
#define UI_A11Y_ROLE_LABEL       6u
#define UI_A11Y_ROLE_BUTTON      7u
#define UI_A11Y_ROLE_TEXT_FIELD  8u
#define UI_A11Y_ROLE_SWITCH      9u
#define UI_A11Y_ROLE_DIALOG      10u
#define UI_A11Y_ROLE_EMBED       11u
#define UI_A11Y_ROLE_TERMINAL    12u // Termy
// UiA11yNode.flags bits matching pkg/ui/a11y.blood's CHECKED/EXPANDED/SELECTED/DISABLED/SELECTABLE/READ_ONLY.
#define UI_A11Y_FLAG_CHECKED  1u
#define UI_A11Y_FLAG_EXPANDED 2u
#define UI_A11Y_FLAG_SELECTED 4u
#define UI_A11Y_FLAG_DISABLED 8u
#define UI_A11Y_FLAG_SELECTABLE 16u
#define UI_A11Y_FLAG_READ_ONLY 32u
#define UI_A11Y_FLAG_FOCUSED 64u // Termy: the app's own keyboard focus
#define UI_A11Y_FLAG_BY_POINTER 128u // Termy: pressed by a click at its centre
// Termy: blood_ui_a11y_wanted.
#define UI_A11Y_WANTED_NONE 0u
#define UI_A11Y_WANTED_TREE 1u
#define UI_A11Y_WANTED_TEXT 2u

// Per-window UTF-8 IME preedit/commit staging buffer capacity in bytes (matches pkg/ui/ui_ime.h).
#ifndef UI_IME_BUF_CAP
#define UI_IME_BUF_CAP        1024u
#endif

// Modifier bits blood_ui_register_hotkey and HostEvent.mods share (bits 0..3).
// EV_SCROLL (kind == 6) carries 1/16 pt content-motion deltas in a/b (+a content right / viewport
// left, +b content down / viewport up, matching AppKit scrollingDelta{X,Y}) and also packs
// UI_WHEEL_* in bits 16..22; bits 0..3 stay unchanged.
#define UI_MOD_CMD   1u
#define UI_MOD_SHIFT 2u
#define UI_MOD_OPT   4u
#define UI_MOD_CTRL  8u
// Auto-repeat flag set on EV_KEY (kind == 7), EV_TEXT (kind == 8), and uncomposed UI_EV_COMMIT
// (kind == 16) events generated by OS key auto-repeat (never on UI_EV_MODS, UI_EV_KEY_UP,
// EV_SCROLL (kind == 6), composed UI_EV_COMMIT, or blood_ui_register_hotkey).
#define UI_MOD_REPEAT 16u
// Non-zero return code from `blood_ui_close` (`0` = closed, deferred, or already closed/unknown).
// Enforced by macOS (windowed surfaces closed off the main thread) and Windows (windowed surfaces
// closed off their owning UI thread; Windows also sets ERROR_ACCESS_DENIED): both return
// UI_CLOSE_WRONG_THREAD without closing and leave the handle live. Linux still closes on the
// calling thread and returns 0. Headless shells may be closed from any thread once externally
// serialized.
#define UI_CLOSE_WRONG_THREAD 1uLL

// EV_SCROLL (kind == 6) high-bit packing inside HostEvent.mods (bits 16..22; 0 leaves legacy
// discrete/unphased wheel events identical across all platforms). Matches ui.engine.WHEEL_* in
// pkg/ui/shell_core.blood.
#define UI_WHEEL_PHASE_NONE       0u
#define UI_WHEEL_PHASE_MAY_BEGIN  1u
#define UI_WHEEL_PHASE_BEGAN      2u
#define UI_WHEEL_PHASE_CHANGED    3u
#define UI_WHEEL_PHASE_STATIONARY 4u
#define UI_WHEEL_PHASE_ENDED      5u
#define UI_WHEEL_PHASE_CANCELLED  6u
#define UI_WHEEL_PHASE_SHIFT      16u
#define UI_WHEEL_MOMENTUM_SHIFT   19u
#define UI_WHEEL_PHASE_MASK       (0x7u << UI_WHEEL_PHASE_SHIFT)
#define UI_WHEEL_MOMENTUM_MASK    (0x7u << UI_WHEEL_MOMENTUM_SHIFT)
#define UI_WHEEL_PRECISE          (1u << 22)

// IconRun.kind values (pkg/ui/gpu_abi.blood's ICON_*); bit 7 puts an icon on the overlay layer.
#define UI_ICON_SYMBOL     0u
#define UI_ICON_FILE       1u
#define UI_ICON_EMOJI      2u
#define UI_ICON_PREWARM    3u
#define UI_ICON_OVERLAY    0x80u
#define UI_ICON_MULTICOLOR 0x08u

// Generic haptic patterns (pkg/ui/host_abi.blood's HAPTIC_*).
#define UI_HAPTIC_ALIGNMENT    0u
#define UI_HAPTIC_LEVEL_CHANGE 1u
#define UI_HAPTIC_GENERIC      2u

// An ImageInst.image with UI_IMAGE_EXTERNAL set samples external texture slot
// (image & ~UI_IMAGE_EXTERNAL), 1..UI_MAX_EXTERNAL, rather than an uploaded image.
#define UI_IMAGE_EXTERNAL 0x80000000u
#define UI_MAX_EXTERNAL   64u

// UiDisplayMetrics.flags bits (pkg/ui/display.blood's DISPLAY_*).
#define UI_DISPLAY_HAS_NOTCH       1u
#define UI_DISPLAY_IS_PRIMARY      2u
#define UI_DISPLAY_TOP_LEFT_ORIGIN 4u

// Capabilities.bits flags (pkg/ui/host_abi.blood's CAP_*), returned by blood_ui_capabilities().
#ifndef UI_CAP_DEFINES
#define UI_CAP_DEFINES
#define UI_CAP_TRIS              (1uLL << 0)
#define UI_CAP_ICONS             (1uLL << 1)
#define UI_CAP_GLASS             (1uLL << 2)
#define UI_CAP_HAPTICS           (1uLL << 3)
#define UI_CAP_HOTKEYS           (1uLL << 4)
#define UI_CAP_EXTERNAL_TEX      (1uLL << 5)
#define UI_CAP_SHADER_RELOAD     (1uLL << 6)
#define UI_CAP_UI_SCALE          (1uLL << 7)
#define UI_CAP_PANEL_ORIGIN      (1uLL << 8)
#define UI_CAP_LAYER_OVERLAY     (1uLL << 9)
#define UI_CAP_SCREEN_SHARE_PRIV (1uLL << 10)
#define UI_CAP_DOCK_ICON         (1uLL << 11)
#define UI_CAP_HIDE_TO_APP       (1uLL << 12)
#define UI_CAP_A11Y              (1uLL << 13)
#define UI_CAP_IME               (1uLL << 14)
#endif

// Termy: what blood_ui_take_note hands over, after a note posted UI_NOTE_HOTKEY as EV_HOTKEY.
// a and b, then the strings.
#define UI_NOTE_HOTKEY      7002
#define UI_NOTE_DROP        1u  // x and y in sixteenths of a point; the paths
#define UI_NOTE_APPEARANCE  2u  // a: 1 dark
#define UI_NOTE_MOVED       3u
#define UI_NOTE_MENU        4u  // the item's id
#define UI_NOTE_NEW_TAB     5u
#define UI_NOTE_TAB_BAR     6u  // a: 1 shown
#define UI_NOTE_REOPEN      7u  // a: 1 when a window is visible
#define UI_NOTE_OPEN_URLS   8u  // the URLs
#define UI_NOTE_OPEN_FILES  9u  // the paths
#define UI_NOTE_CLICK      10u  // a notification: its id, the action's id (empty for the body)
#define UI_NOTE_ACCESS     12u  // a screen reader edits a field: its id, then the text to set, or none to select a..b
#define UI_NOTE_ALERT      11u  // a: the button's place, -1 when dismissed
#define UI_NOTE_POPUP      13u  // the picked item's id, no string when dismissed

// Prototype contracts for ui_host_abi_gen.h (59 WindowHost functions + Blood-side callback
// blood_ui_live_relayout_cb of type UiLiveEventFn; capability-gated fns return 0 cleanly when
// their UI_CAP_* bit is unset):
// - blood_ui_now_ns: returns monotonic host nanoseconds on the same clock domain as HostEvent.t_ns
//   (0 in headless stub builds or while a scripted --headless-render shell runs its simulated timeline).
// - blood_ui_close: returns 0 when the host was closed, deferred on a re-entrant same-thread borrow,
//   or already closed/unknown. Enforced by macOS (closing a windowed surface off the main thread)
//   and Windows (off its owning UI thread; also sets ERROR_ACCESS_DENIED): both return
//   UI_CLOSE_WRONG_THREAD without closing it. Linux still closes on the calling thread and returns
//   0. Headless shells may be closed from any thread when operations on the handle are externally
//   serialized.
// - blood_ui_set_theme: sets native window chrome appearance (light: 0 = dark, 1 = light; rejects > 1
//   or invalid host with 0; returns 1 when applied or headless, 0 when unsupported, e.g. Linux X11/Wayland).
// - blood_ui_present_frame: clips is FrameBuffers.clips (StrokeInst.meta[0] / TriInst.meta[0]
//   index it; the host appends its own text and icon clips after it).
// - blood_ui_font_metrics: out[0..4] = ascent, descent (positive), leading, cap height in points;
//   returns slots written, 0 if none.
// - blood_ui_gpu_fence: pending token or zero if complete; zero selects the most recent submission.
// - blood_ui_watch_fd: registers a one-shot read-readiness watcher (macOS GCD dispatch source;
//   returns 0 when unsupported, e.g. Linux/Windows, or on invalid host/fd/capacity).
// - blood_ui_font_features: sets comma-separated OpenType features on face (0..255; empty clears); returns 1 on success, 0 on invalid syntax or when unsupported (Linux/Windows).
// - blood_ui_wait: waits up to wait_ms (capped at 2000 ms per call) for app-level wakeups when
//   zero windows are open; returns immediately on wait_ms == 0, inside a live-poll callback, in
//   stub builds, or on macOS when a scripted headless shell exists or any live shell inbox has
//   pending events. macOS pumps NSApp only on the main thread when initialized, not inside
//   sendEvent:, and no windowed shell is open (otherwise sleeps via poll(NULL, 0, capped)); Linux
//   (UI_LINUX_HAS_SHELL) waits via poll(NULL, 0, capped) (no-op in stub builds); Windows waits via
//   MsgWaitForMultipleObjectsEx(..., QS_ALLINPUT, MWMO_INPUTAVAILABLE) + pump_win_messages().

/*
 * termy.h: C ABI of the Termy terminal engine (termy-ffi).
 *
 * Link libtermy (cdylib) or libtermy.a (staticlib; on Linux also link
 * -lgcc_s -lutil -lrt -lpthread -lm -ldl -lc).
 * Hand-written; a test keeps it in sync with the Rust side (functions, constants, layouts).
 *
 * Conventions
 * - Every symbol is prefixed termy_, every type is termy_*_t. Enumerations are fixed-width
 *   integer typedefs with #define constants, so their size never depends on the compiler.
 * - Functions that can fail return termy_result_t. Pure queries return their value directly
 *   and return 0 / false / NULL when the handle is NULL. No function is undefined behaviour
 *   on a NULL pointer: NULL arguments give TERMY_ERR_NULL (or the zero value).
 * - Byte buffers are (pointer, length) pairs. A pointer may be NULL when its length is 0.
 *   Strings the library returns are UTF-8 (pointer, length) and NOT NUL-terminated, unless a
 *   function says otherwise. Strings the library takes as const char * alone are
 *   NUL-terminated UTF-8.
 * - Caller buffers ("buf, cap, len"): *len always receives the full size needed. When that is
 *   more than cap the call returns TERMY_ERR_BUFFER_TOO_SMALL and writes nothing useful;
 *   call again with a larger buffer. buf may be NULL when cap is 0 (size query).
 * - Handles are created by termy_*_new / termy_*_load* and released by the matching
 *   termy_*_free, which accepts NULL. Never free a handle twice or use it after free.
 * - Borrowed pointers into a handle (rows, titles, strings, events) stay valid until the
 *   next call that mutates that handle (feed, resize, scroll, clear, set, next_event, free).
 *   Functions taking a const handle never invalidate them.
 * - Panics: a bug inside the library returns TERMY_ERR_PANIC in debug builds (the handle
 *   involved should then be freed); release builds are compiled with panic=abort and abort
 *   the process. Invalid arguments never reach a panic.
 *
 * Threading
 * - termy_terminal_t is not thread-safe: use it from one thread at a time (it may move
 *   between threads).
 * - termy_config_t is immutable after creation: any thread may read it concurrently.
 * - termy_session_t functions are thread-safe, except termy_session_free, which must not
 *   race with other calls on the same session.
 * - Encoders (termy_encode_*) are pure and thread-safe.
 * - termy_last_error_message is per thread.
 */
#ifndef TERMY_H
#define TERMY_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#define TERMY_STATIC_ASSERT(cond, msg) static_assert(cond, msg)
#else
#define TERMY_STATIC_ASSERT(cond, msg) _Static_assert(cond, msg)
#endif

/* ------------------------------------------------------------------------------------------
 * Version and errors
 * ---------------------------------------------------------------------------------------- */

/* Bumped on every incompatible change to this header. Compare with termy_abi_version(). */
#define TERMY_ABI_VERSION 2

typedef uint32_t termy_result_t;
#define TERMY_OK 0
#define TERMY_ERR_NULL 1             /* a required pointer argument was NULL */
#define TERMY_ERR_INVALID 2          /* an argument is out of range or malformed */
#define TERMY_ERR_BUFFER_TOO_SMALL 3 /* *len holds the size needed */
#define TERMY_ERR_NOT_FOUND 4        /* no such item (index past the end, no grapheme, ...) */
#define TERMY_ERR_IO 5               /* an OS call failed; see termy_last_error_message */
#define TERMY_ERR_PARSE 6            /* invalid config syntax; see termy_last_error_message */
#define TERMY_ERR_BUSY 7             /* re-entrant call from inside a session callback */
#define TERMY_ERR_PANIC 8            /* internal bug (debug builds only) */

/* The ABI version the library was built with (TERMY_ABI_VERSION). */
uint32_t termy_abi_version(void);

/* Binary snapshot version, independent of the C ABI. Only this wire version is supported. */
#define TERMY_SNAPSHOT_VERSION 1
uint32_t termy_snapshot_version(void);

/* The library version, e.g. "0.1.0". NUL-terminated, static. */
const char *termy_version(void);

/* Message for the last failed call on this thread, NUL-terminated; "" if none was recorded.
 * Set by calls that fail with IO, parse, and some invalid-argument errors. Valid until the
 * next failing call on this thread. */
const char *termy_last_error_message(void);

/* ------------------------------------------------------------------------------------------
 * Handles
 * ---------------------------------------------------------------------------------------- */

typedef struct termy_terminal_t termy_terminal_t; /* screen model; see Terminal below */
typedef struct termy_session_t termy_session_t;   /* shell + pty + terminal + IO thread */
typedef struct termy_config_t termy_config_t;     /* parsed config.toml, immutable */

/* ------------------------------------------------------------------------------------------
 * Config
 * ---------------------------------------------------------------------------------------- */

typedef struct termy_rgb_t {
  uint8_t r, g, b;
} termy_rgb_t;

typedef uint32_t termy_cursor_shape_t;
#define TERMY_CURSOR_BLOCK 0
#define TERMY_CURSOR_UNDERLINE 1
#define TERMY_CURSOR_BAR 2

/* A problem that did not stop the config from loading. line/col are 1-based, 0 when the
 * warning concerns the whole file. message borrows from the config handle. */
typedef struct termy_config_warning_t {
  uint32_t line;
  uint32_t col;
  const char *message;
  size_t message_len;
} termy_config_warning_t;

typedef struct termy_font_config_t {
  const char *family; /* borrowed from the config */
  size_t family_len;
  float size;        /* points */
  float line_height; /* multiple of the font's natural line height */
} termy_font_config_t;

typedef struct termy_window_config_t {
  uint16_t padding_x; /* logical pixels between window edge and grid */
  uint16_t padding_y;
  float opacity; /* 0 (transparent) to 1 (opaque) */
} termy_window_config_t;

typedef struct termy_cursor_config_t {
  termy_cursor_shape_t shape;
  bool blink;
} termy_cursor_config_t;

/* [links]. detect: the TERMY_DETECT_* bits to pass termy_detect_at / termy_detect_viewport.
 * open_modifier: the TERMY_MOD_* bit (SUPER, CTRL or ALT) that, held, underlines links and,
 * with a click, opens them (OSC 8 hyperlinks too). use_editor: open files with editor (a
 * command with {path}, {line} and {col} replaced; empty: $VISUAL or $EDITOR in a terminal)
 * at the detected line instead of the system's app for them. */
typedef struct termy_links_config_t {
  uint32_t detect;
  uint32_t open_modifier;
  bool use_editor;
  const char *editor;
  size_t editor_len;
} termy_links_config_t;

/* program is NULL (and program_len 0) when the user's login shell should run. Read the
 * arguments and environment with termy_config_shell_arg / termy_config_shell_env. */
typedef struct termy_shell_config_t {
  const char *program;
  size_t program_len;
  size_t args_len;
  size_t env_len;
} termy_shell_config_t;

/* OSC 52 clipboard policy. ALLOW: reads become TERMY_EVENT_CLIPBOARD_LOAD. ASK: the newest
 * read waits (TERMY_EVENT_CLIPBOARD_READ_REQUEST) until answered. DENY: reads are ignored.
 * write false drops TERMY_EVENT_CLIPBOARD_STORE. A terminal from termy_terminal_new allows
 * both; one from a config follows its [clipboard] table. */
typedef uint32_t termy_clipboard_read_t;
#define TERMY_CLIPBOARD_READ_ALLOW 0
#define TERMY_CLIPBOARD_READ_ASK 1
#define TERMY_CLIPBOARD_READ_DENY 2

typedef struct termy_clipboard_policy_t {
  termy_clipboard_read_t read;
  bool write;
} termy_clipboard_policy_t;

typedef struct termy_theme_t {
  termy_rgb_t foreground;
  termy_rgb_t background;
  termy_rgb_t cursor;
  termy_rgb_t selection;
  termy_rgb_t palette[16]; /* ANSI colors 0-15 */
} termy_theme_t;

/* Every constructor writes the new handle (or NULL on failure) to *out. Free it with
 * termy_config_free. */

/* The built-in defaults. */
termy_result_t termy_config_new_default(termy_config_t **out);

/* Loads termy_config_default_path(). Never fails on a missing or broken file: a missing
 * file gives the defaults, an unreadable or invalid one the defaults plus a warning. */
termy_result_t termy_config_load(termy_config_t **out);

/* Loads a file. TERMY_ERR_IO when it cannot be read, TERMY_ERR_PARSE on a syntax error;
 * unknown keys and bad values only produce warnings. path: NUL-terminated UTF-8. */
termy_result_t termy_config_load_file(const char *path, termy_config_t **out);

/* Parses TOML text (UTF-8, len bytes). TERMY_ERR_PARSE on a syntax error; the message has
 * the line:column. */
termy_result_t termy_config_parse(const char *src, size_t len, termy_config_t **out);

void termy_config_free(termy_config_t *config);

/* The config file location ($XDG_CONFIG_HOME/termy/config.toml, ...), as bytes into buf.
 * TERMY_ERR_NOT_FOUND when no location can be determined (no HOME). */
termy_result_t termy_config_default_path(uint8_t *buf, size_t cap, size_t *len);

size_t termy_config_warning_count(const termy_config_t *config);
/* TERMY_ERR_NOT_FOUND when index >= termy_config_warning_count. */
termy_result_t termy_config_warning(const termy_config_t *config, size_t index,
                                    termy_config_warning_t *out);

/* Accessors. Strings borrow from the config and live as long as it. */
termy_result_t termy_config_font(const termy_config_t *config, termy_font_config_t *out);
termy_result_t termy_config_window(const termy_config_t *config, termy_window_config_t *out);
termy_result_t termy_config_cursor(const termy_config_t *config, termy_cursor_config_t *out);
size_t termy_config_scrollback_lines(const termy_config_t *config);
termy_result_t termy_config_links(const termy_config_t *config, termy_links_config_t *out);
termy_result_t termy_config_shell(const termy_config_t *config, termy_shell_config_t *out);
/* [clipboard]: read defaults to TERMY_CLIPBOARD_READ_ASK, write to true. A terminal made with
 * termy_terminal_new_with_config (and a session) starts with it. */
termy_result_t termy_config_clipboard(const termy_config_t *config,
                                      termy_clipboard_policy_t *out);
/* TERMY_ERR_NOT_FOUND when index >= args_len. */
termy_result_t termy_config_shell_arg(const termy_config_t *config, size_t index,
                                      const char **ptr, size_t *len);
/* TERMY_ERR_NOT_FOUND when index >= env_len. */
termy_result_t termy_config_shell_env(const termy_config_t *config, size_t index,
                                      const char **key, size_t *key_len, const char **value,
                                      size_t *value_len);
termy_result_t termy_config_theme(const termy_config_t *config, termy_theme_t *out);

/* ------------------------------------------------------------------------------------------
 * Terminal
 *
 * A terminal parses bytes (termy_terminal_feed) into a screen of rows x cols cells plus
 * scrollback. Coordinates are 0-based. "Viewport" rows are what to draw: the screen scrolled
 * termy_terminal_display_offset() lines back into history.
 * ---------------------------------------------------------------------------------------- */

/* A new terminal with xterm colors, or NULL when cols or rows is 0 or above 4096.
 * scrollback: lines of history kept (0 for none). */
termy_terminal_t *termy_terminal_new(uint16_t cols, uint16_t rows, size_t scrollback);

/* A new terminal with the config's scrollback, cursor, theme and word separators (config may be NULL for the
 * defaults; it is not retained). NULL when cols or rows is 0 or above 4096. */
termy_terminal_t *termy_terminal_new_with_config(const termy_config_t *config, uint16_t cols,
                                                 uint16_t rows);

/* Frees a terminal from termy_terminal_new*. Ignores NULL and the borrowed terminal of a
 * session callback (sessions own theirs). */
void termy_terminal_free(termy_terminal_t *terminal);

/* Save both grids, history, images and the input stream position. Drain replies and events
 * first: they are not saved. The bytes may contain sensitive terminal data. No I/O is done.
 * Caller owns buf. For sizing, pass NULL, 0: returns TERMY_ERR_BUFFER_TOO_SMALL and sets *len.
 * Retry without mutating the terminal (within one callback for a session). No partial writes.
 * See docs/SNAPSHOTS.md for format, limits, policy and excluded host state. */
termy_result_t termy_terminal_snapshot(const termy_terminal_t *terminal, uint8_t *buf,
                                      size_t cap, size_t *len);

/* Replace a standalone terminal (not a session view). Input borrowed only during this call.
 * Restoring keeps the host's permissions and image/link budgets. On success all old borrows
 * and queues expire; discard cached images/styles and redraw all rows. Malformed, over-limit
 * or incompatible data returns TERMY_ERR_INVALID without changing the terminal. */
termy_result_t termy_terminal_restore(termy_terminal_t *terminal, const uint8_t *bytes, size_t len);

/* Parses and applies len bytes of program output. Escape sequences may be split across
 * calls. Never fails on any byte content. */
termy_result_t termy_terminal_feed(termy_terminal_t *terminal, const uint8_t *bytes, size_t len);

/* Resizes; the primary screen reflows soft-wrapped lines. TERMY_ERR_INVALID for cols or
 * rows of 0 or above 4096.
 * Marks everything damaged. */
termy_result_t termy_terminal_resize(termy_terminal_t *terminal, uint16_t cols, uint16_t rows);

/* The size of one cell in device pixels. Answers XTWINOPS 14/16, gives SGR-pixel mouse
 * reports their fallback and in-band size reports (mode 2048) their pixels; set it on every
 * font or scale change. Under mode 2048, resizes and cell size changes queue a size report
 * (read it with termy_terminal_read_output; sessions send it themselves). */
termy_result_t termy_terminal_set_cell_pixel_size(termy_terminal_t *terminal, uint16_t width,
                                                  uint16_t height);

typedef uint32_t termy_color_scheme_t;
#define TERMY_COLOR_SCHEME_DARK 1
#define TERMY_COLOR_SCHEME_LIGHT 2

/* Whether the window looks dark or light; call it on theme and system appearance changes.
 * Programs ask with CSI ? 996 n, and under mode 2031 hear of every change (also on
 * termy_terminal_set_palette). TERMY_ERR_INVALID for other values. */
termy_result_t termy_terminal_set_color_scheme(termy_terminal_t *terminal,
                                               termy_color_scheme_t scheme);
/* The scheme you set, else the one the background color suggests; 0 on NULL. */
termy_color_scheme_t termy_terminal_color_scheme(const termy_terminal_t *terminal);

uint16_t termy_terminal_cols(const termy_terminal_t *terminal);
uint16_t termy_terminal_rows(const termy_terminal_t *terminal);

typedef struct termy_cursor_t {
  uint16_t x; /* column */
  uint16_t y; /* screen row; the viewport row is y + termy_terminal_display_offset() */
  termy_cursor_shape_t shape;
  bool visible; /* DECTCEM */
  bool blinking;
} termy_cursor_t;

termy_result_t termy_terminal_cursor(const termy_terminal_t *terminal, termy_cursor_t *out);

/* The window title (OSC 0/2) as UTF-8, *len bytes, not NUL-terminated. Borrowed. Returns
 * NULL when terminal or len is NULL. */
const char *termy_terminal_title(const termy_terminal_t *terminal, size_t *len);

/* Moves up to cap bytes of pending replies (to DA, DSR, OSC queries, ...) into buf and sets
 * *len to the number moved; call until *len is 0. Write them to the program's input.
 * Replies past 1 MiB that are not read are dropped. Session terminals never have pending
 * replies: the session sends them itself. */
termy_result_t termy_terminal_read_output(termy_terminal_t *terminal, uint8_t *buf, size_t cap,
                                          size_t *len);

typedef uint32_t termy_event_kind_t;
#define TERMY_EVENT_TITLE 1           /* data: new title (UTF-8) */
#define TERMY_EVENT_BELL 2            /* BEL */
#define TERMY_EVENT_CLIPBOARD_STORE 3 /* OSC 52 write: put data on clipboard selection */
#define TERMY_EVENT_CLIPBOARD_LOAD 4  /* OSC 52 read (policy ALLOW): answer with termy_encode_clipboard_reply */
#define TERMY_EVENT_CWD 5             /* OSC 7: data is the working directory path (UTF-8) */
#define TERMY_EVENT_NOTIFICATION 6    /* OSC 9 / OSC 777 notify: data is the title, a NUL byte, then the body (UTF-8) */
#define TERMY_EVENT_RESIZE_REQUEST 7  /* DECCOLM, DECSCPP or XTWINOPS 8 (allowed by DEC mode 40) resized the
                                         screen to cols x rows: resize the window and PTY to match */
#define TERMY_EVENT_CLIPBOARD_READ_REQUEST 8 /* OSC 52 read (policy ASK): ask the user, then
                                                termy_terminal_answer_clipboard_read */
#define TERMY_EVENT_PROGRAM_STATUS 9  /* OSC 7501 changed the program status records */
#define TERMY_EVENT_PROGRESS 10       /* OSC 9;4 changed the progress (termy_terminal_progress) */
#define TERMY_EVENT_POINTER_SHAPE 11  /* OSC 22: data is the CSS cursor name, len 0 for your default */
#define TERMY_EVENT_DESKTOP_NOTIFICATION 12 /* OSC 99: data is the title; details from
                                               termy_terminal_event_notification */
#define TERMY_EVENT_CLOSE_NOTIFICATION 13   /* OSC 99 p=close: data is the notification id */
#define TERMY_EVENT_NOTIFICATIONS_ALIVE 14  /* OSC 99 p=alive: data is the query id; answer with
                                               termy_terminal_answer_notifications_alive */
#define TERMY_EVENT_WINDOW_OP 15            /* XTWINOPS / OSC 1337 StealFocus asked for a window
                                               operation: termy_terminal_event_window_op */
#define TERMY_EVENT_USER_VAR 16    /* OSC 1337 SetUserVar: data is the name; termy_terminal_user_var */
#define TERMY_EVENT_REMOTE_HOST 17 /* OSC 1337 RemoteHost: data is user@host */
#define TERMY_EVENT_ATTENTION 18   /* OSC 1337 RequestAttention: data is "once" (one Dock bounce),
                                      "continuous" (until the user comes back) or "stop" */
#define TERMY_EVENT_BADGE 19       /* OSC 1337 SetBadgeFormat: data is the badge, len 0 for none */
#define TERMY_EVENT_FONT_CHANGE 20 /* OSC 50 (allow_font_change): data is the family for
                                      TERMY_FONT_SET; termy_terminal_event_font */
#define TERMY_EVENT_LOG_FILE 21    /* OSC 46 (allow_log_file): data is the log file path, len 0
                                      for your default */
#define TERMY_EVENT_LOGGING 22     /* DEC mode 46 (allow_log_file): data is "start" or "stop":
                                      log what the program writes to the log file */
#define TERMY_EVENT_APP_ID 23      /* OSC 176: data is the app id (Wayland app_id, X11 WM_CLASS),
                                      len 0 for your default */
#define TERMY_EVENT_CLIPBOARD_WRITE 24     /* OSC 5522 write finished:
                                              termy_terminal_take_clipboard_write */
#define TERMY_EVENT_CLIPBOARD_MIME_READ 25 /* OSC 5522 read waits:
                                              termy_terminal_pending_clipboard_mime_read */
#define TERMY_EVENT_FILE_DOWNLOAD 26 /* OSC 1337 File= without inline=1: data is the file name
                                       * (UTF-8, may be empty), a NUL byte, then the file. Never
                                       * save it without asking the user. */
#define TERMY_EVENT_TAB_COLOR 27 /* iTerm2 OSC 6: the tab color changed, termy_terminal_tab_color */
#define TERMY_EVENT_CONTEXTS 28  /* OSC 3008: a context opened, changed or closed,
                                    termy_terminal_context */

typedef struct termy_event_t {
  termy_event_kind_t kind;
  uint8_t selection;   /* clipboard events: 'c' clipboard, 'p' primary, 's' selection, ... */
  uint16_t cols;       /* TERMY_EVENT_RESIZE_REQUEST: the new size; 0 otherwise */
  uint16_t rows;
  const uint8_t *data; /* NULL when len is 0 */
  size_t len;
} termy_event_t;

/* Pops the oldest pending event into *out; false when there is none (or on NULL). The data
 * stays valid until the next termy_terminal_next_event call or until the terminal is freed
 * (for a session terminal, until the session is freed). At most 64 events (8 MiB of data)
 * wait: past that, an event a later one of its kind supersedes (title, bell, cwd, resize
 * request, clipboard request per selection) is dropped first, else the oldest. */
bool termy_terminal_next_event(termy_terminal_t *terminal, termy_event_t *out);

termy_result_t termy_terminal_clipboard_policy(const termy_terminal_t *terminal,
                                               termy_clipboard_policy_t *out);
/* Leaving ASK refuses a waiting read. TERMY_ERR_INVALID for an unknown read value. */
termy_result_t termy_terminal_set_clipboard_policy(termy_terminal_t *terminal,
                                                   const termy_clipboard_policy_t *policy);
/* Whether a read waits for the user; *selection (may be NULL) gets its selection. */
bool termy_terminal_pending_clipboard_read(const termy_terminal_t *terminal, uint8_t *selection);
/* Answers the waiting read: allow sends data (the clipboard's contents, len bytes) to the
 * program, otherwise it is refused. TERMY_ERR_NOT_FOUND when no read waits. In a session the
 * answer is written to the program when termy_session_with_terminal returns. */
termy_result_t termy_terminal_answer_clipboard_read(termy_terminal_t *terminal, bool allow,
                                                    const uint8_t *data, size_t len);

/* ------------------------------------------------------------------------------------------
 * The window as programs see it (XTWINOPS) and the security policy
 *
 * Programs ask for window operations (iconify, move, raise, maximize, full screen) with
 * XTWINOPS; the engine never performs them. Do one only if your user allows programs to.
 * Resizes in cells or pixels follow DEC mode 40 (TERMY_EVENT_RESIZE_REQUEST).
 * ---------------------------------------------------------------------------------------- */

typedef uint32_t termy_window_op_kind_t;
#define TERMY_WINDOW_DEICONIFY 1
#define TERMY_WINDOW_ICONIFY 2
#define TERMY_WINDOW_MOVE 3 /* the window's top-left corner to screen pixel x, y */
#define TERMY_WINDOW_RAISE 5 /* to the front, focused (also OSC 1337 StealFocus) */
#define TERMY_WINDOW_LOWER 6
#define TERMY_WINDOW_RESTORE 7 /* back from maximized */
#define TERMY_WINDOW_MAXIMIZE 8
#define TERMY_WINDOW_MAXIMIZE_VERTICALLY 9
#define TERMY_WINDOW_MAXIMIZE_HORIZONTALLY 10
#define TERMY_WINDOW_FULL_SCREEN_EXIT 11
#define TERMY_WINDOW_FULL_SCREEN_ENTER 12
#define TERMY_WINDOW_FULL_SCREEN_TOGGLE 13

typedef struct termy_window_op_t {
  termy_window_op_kind_t kind;
  int32_t x; /* TERMY_WINDOW_MOVE only */
  int32_t y;
} termy_window_op_t;

/* The operation of the current TERMY_EVENT_WINDOW_OP; TERMY_ERR_NOT_FOUND for another kind. */
termy_result_t termy_terminal_event_window_op(const termy_terminal_t *terminal,
                                              termy_window_op_t *out);

/* What you know about the window, for the reports XTWINOPS 11 (iconified), 13 (position),
 * 15 and 19 (screen size) and for XTWINOPS 4 with a 0 (the screen's size). Unknown parts are
 * not answered: has_position false, screen size 0. */
typedef struct termy_window_state_t {
  bool iconified;
  bool has_position;
  int32_t x; /* the window's top-left corner on the screen, in pixels */
  int32_t y;
  uint32_t screen_width; /* pixels; 0 when unknown */
  uint32_t screen_height;
} termy_window_state_t;

termy_result_t termy_terminal_set_window_state(termy_terminal_t *terminal,
                                               const termy_window_state_t *state);
/* The icon label (OSC 0 and 1): UTF-8, *len bytes, not NUL-terminated; NULL on NULL. */
const char *termy_terminal_icon_name(const termy_terminal_t *terminal, size_t *len);

/* Escape sequences that can hurt the user. termy_terminal_new uses the safe defaults below;
 * a terminal from a config follows its [security] table. */
typedef struct termy_security_policy_t {
  bool allow_title_report; /* XTWINOPS 20/21 report the real title, a known injection vector
                              (it is typed back into the shell); false: empty reports */
  bool allow_udk;          /* DECUDK may redefine the shifted function keys; false */
  bool allow_font_change;  /* OSC 50 may change the font; true */
  bool allow_log_file;     /* OSC 46 / mode 46 may log output to a file the program names;
                              false */
} termy_security_policy_t;

termy_result_t termy_terminal_security_policy(const termy_terminal_t *terminal,
                                              termy_security_policy_t *out);
termy_result_t termy_terminal_set_security_policy(termy_terminal_t *terminal,
                                                  const termy_security_policy_t *policy);
termy_result_t termy_config_security(const termy_config_t *config,
                                     termy_security_policy_t *out);

/* UTF-8 input (the default). Off, as xterm without UTF-8: bytes 0x80-0x9f are 8-bit C1
 * controls (CSI, OSC, DCS, ST, IND, NEL, ...) and 0xa0-0xff Latin-1 text. A terminal from a
 * config follows its [terminal] utf8. Replies use 8-bit C1 introducers after S8C1T or DECSCL
 * (single bytes without UTF-8, UTF-8 encoded with it); keys you encode stay 7-bit. */
termy_result_t termy_terminal_set_utf8(termy_terminal_t *terminal, bool utf8);

/* OSC 50 font requests (with allow_font_change). */
typedef uint32_t termy_font_request_kind_t;
#define TERMY_FONT_SET 1   /* use the family in the event's data, at size points if size > 0 */
#define TERMY_FONT_STEP 2  /* steps sizes larger (negative: smaller) */
#define TERMY_FONT_RESET 3 /* back to the configured font */

typedef struct termy_font_request_t {
  termy_font_request_kind_t kind;
  float size;    /* TERMY_FONT_SET: points, 0 to keep the size */
  int32_t steps; /* TERMY_FONT_STEP */
} termy_font_request_t;

/* The request of the current TERMY_EVENT_FONT_CHANGE; TERMY_ERR_NOT_FOUND for another kind. */
termy_result_t termy_terminal_event_font(const termy_terminal_t *terminal,
                                         termy_font_request_t *out);
/* The window's font, which OSC 50 queries answer with ("family:size=N"); none until set. */
termy_result_t termy_terminal_set_font(termy_terminal_t *terminal, const char *family,
                                       size_t family_len, float size);

bool termy_terminal_is_alt_screen(const termy_terminal_t *terminal);
/* DECSCNM: draw the whole screen with foreground and background swapped. */
bool termy_terminal_reverse_video(const termy_terminal_t *terminal);
/* Mode 2026: an update is being held. The engine keeps the program's output (up to 2 MiB)
 * unparsed until the update ends, so the screen shows the frame before it meanwhile; draw as
 * usual, there is nothing to hold yourself. */
bool termy_terminal_synchronized_output(const termy_terminal_t *terminal);
/* Milliseconds until a held update must be shown even without its end (150 ms after its last
 * begin, a second at most); -1 while none is held. A terminal you feed yourself: call
 * termy_terminal_commit_sync_if_due then (a session does it on its own). */
int64_t termy_terminal_sync_deadline_ms(const termy_terminal_t *terminal);
/* Shows a held update whose deadline passed; true when it did (redraw). */
bool termy_terminal_commit_sync_if_due(termy_terminal_t *terminal);
/* Commit immediately, e.g. for a screenshot. False on NULL or if nothing was held. */
bool termy_terminal_flush_sync(termy_terminal_t *terminal);

/* The viewport as UTF-8 text: rows joined by '\n', trailing blanks trimmed. For tests and
 * accessibility; allocates. */
termy_result_t termy_terminal_text(const termy_terminal_t *terminal, uint8_t *buf, size_t cap,
                                   size_t *len);

/* Scrollback viewing: positive delta scrolls up (back in time), clamped to the history.
 * Marks everything damaged when the offset changes. */
termy_result_t termy_terminal_scroll_display(termy_terminal_t *terminal, int32_t delta);
/* Lines the viewport is scrolled back, 0 at the bottom. */
size_t termy_terminal_display_offset(const termy_terminal_t *terminal);
/* Lines of history above the screen. */
size_t termy_terminal_history_len(const termy_terminal_t *terminal);
/* Packs up to max_lines lines of old scrollback into a compact form (a byte or two a
 * character instead of 8 bytes a cell) and drops the rows unpacked for reading since the last
 * call; reading packed lines stays the same. A host that feeds the terminal itself calls this
 * off its feed path, once output is quiet, until it returns false (no work left); a
 * termy_session_t does it on its IO thread. */
bool termy_terminal_compact(termy_terminal_t *terminal, size_t max_lines);

/* ------------------------------------------------------------------------------------------
 * Desktop notifications (OSC 99)
 *
 * kitty's protocol (https://sw.kovidgoyal.net/kitty/desktop-notifications/). The engine
 * assembles chunks and checks the text; showing the notification, honoring occasion,
 * urgency, expiry, sound and buttons, and rate limiting are yours. All text is the
 * program's: show it as plain text and say which terminal it came from.
 * ---------------------------------------------------------------------------------------- */

typedef uint32_t termy_urgency_t;
#define TERMY_URGENCY_LOW 0
#define TERMY_URGENCY_NORMAL 1
#define TERMY_URGENCY_CRITICAL 2

typedef uint32_t termy_occasion_t;
#define TERMY_OCCASION_ALWAYS 0
#define TERMY_OCCASION_UNFOCUSED 1 /* only while the window lacks keyboard focus */
#define TERMY_OCCASION_INVISIBLE 2 /* only while the window is not visible */

/* UTF-8 text, not NUL-terminated; ptr is NULL (len 0) when absent. */
typedef struct termy_str_t {
  const char *ptr;
  size_t len;
} termy_str_t;

/* Borrowed until the next termy_terminal_next_event call. */
typedef struct termy_desktop_notification_t {
  termy_str_t id;         /* replaces an earlier notification with the same id; absent: none */
  termy_str_t title;      /* never empty */
  termy_str_t body;
  termy_str_t app_name;   /* for filtering and finding an icon */
  termy_str_t types;      /* notification types, one per line */
  termy_str_t icon_names; /* icon names to try in order, one per line */
  termy_str_t icon_id;    /* icon cache key; icon data itself is not received */
  termy_str_t buttons;    /* button labels, one per line */
  termy_str_t sound;      /* absent: "system"; "silent": none */
  termy_urgency_t urgency;
  termy_occasion_t occasion;
  int64_t expires_ms;     /* -1: the system's policy, 0: never */
  bool focus;             /* focus the terminal when activated */
  bool report;            /* call termy_terminal_notification_activated when activated */
  bool report_close;      /* call termy_terminal_notification_closed when closed */
} termy_desktop_notification_t;

/* The details of the current TERMY_EVENT_DESKTOP_NOTIFICATION; TERMY_ERR_NOT_FOUND when the
 * last event polled is another kind. */
termy_result_t termy_terminal_event_notification(const termy_terminal_t *terminal,
                                                 termy_desktop_notification_t *out);
/* The user activated notification id: as a whole (button -1) or button 1, 2, ... Queues the
 * report for the program (read_output, or sent by a session). */
termy_result_t termy_terminal_notification_activated(termy_terminal_t *terminal, const char *id,
                                                     size_t id_len, int32_t button);
/* Notification id was closed; untracked when the platform can't tell (macOS). */
termy_result_t termy_terminal_notification_closed(termy_terminal_t *terminal, const char *id,
                                                  size_t id_len, bool untracked);
/* Answers TERMY_EVENT_NOTIFICATIONS_ALIVE: alive is a comma-separated list of the ids still
 * showing. Ids are reduced to [A-Za-z0-9_+.-] before they are sent. */
termy_result_t termy_terminal_answer_notifications_alive(termy_terminal_t *terminal,
                                                         const char *query_id, size_t query_id_len,
                                                         const char *alive, size_t alive_len);

/* ------------------------------------------------------------------------------------------
 * kitty's clipboard protocol, OSC 5522 (https://sw.kovidgoyal.net/kitty/clipboard/)
 *
 * Any MIME type, both ways, under the same policy as OSC 52. Writes need write allowed (else
 * the program hears EPERM). Reading the list of types needs no permission; reading data
 * follows read: ALLOW answers, ASK asks the user first (unless the request carries a paste
 * event's password), DENY refuses. Answers go to the program through read_output (or the
 * session) however large: they are your data.
 * ---------------------------------------------------------------------------------------- */

typedef uint32_t termy_clipboard_location_t;
#define TERMY_CLIPBOARD_LOCATION_CLIPBOARD 0
#define TERMY_CLIPBOARD_LOCATION_PRIMARY 1 /* X11 / Wayland primary selection */

typedef uint32_t termy_clipboard_error_t;
#define TERMY_CLIPBOARD_DENIED 1      /* EPERM: the user or the system refused */
#define TERMY_CLIPBOARD_UNAVAILABLE 2 /* ENOSYS: no such clipboard (primary on macOS) */
#define TERMY_CLIPBOARD_BUSY 3        /* EBUSY */
#define TERMY_CLIPBOARD_IO 4          /* EIO */

typedef struct termy_clipboard_item_t {
  termy_str_t mime;
  const uint8_t *data;
  size_t len;
} termy_clipboard_item_t;

typedef struct termy_clipboard_write_t {
  termy_clipboard_location_t location;
  size_t item_count;  /* termy_terminal_clipboard_write_item */
  size_t alias_count; /* termy_terminal_clipboard_write_alias */
  termy_str_t password; /* with name: you may let the user allow this program for good */
  termy_str_t name;
} termy_clipboard_write_t;

/* After TERMY_EVENT_CLIPBOARD_WRITE: takes the finished write; its items and aliases stay
 * valid until the next take. Put every item (and alias) on the clipboard together.
 * TERMY_ERR_NOT_FOUND when there is none. */
termy_result_t termy_terminal_take_clipboard_write(termy_terminal_t *terminal,
                                                   termy_clipboard_write_t *out);
termy_result_t termy_terminal_clipboard_write_item(termy_terminal_t *terminal, size_t index,
                                                   termy_clipboard_item_t *out);
/* Alias index: the written type target also goes by aliases (space-separated). */
termy_result_t termy_terminal_clipboard_write_alias(termy_terminal_t *terminal, size_t index,
                                                    termy_str_t *target, termy_str_t *aliases);

typedef struct termy_clipboard_mime_read_t {
  termy_clipboard_location_t location;
  bool list_types; /* wants the list of types: termy_terminal_answer_clipboard_types */
  bool ask;        /* ask the user first (policy ASK, no paste event password) */
  termy_str_t mimes; /* the types wanted, space-separated (not for list_types) */
  termy_str_t password;
  termy_str_t name;
} termy_clipboard_mime_read_t;

/* Repeated queries preserve the borrowed strings until the request is answered, replaced
 * or reset, or the handle expires. TERMY_ERR_NOT_FOUND: none. */
termy_result_t termy_terminal_pending_clipboard_mime_read(termy_terminal_t *terminal,
                                                          termy_clipboard_mime_read_t *out);
/* Answers a list_types read with the types on the clipboard. False when none waits. */
bool termy_terminal_answer_clipboard_types(termy_terminal_t *terminal, const termy_str_t *types,
                                           size_t count);
/* Answers a data read with the wanted types the clipboard has (none: the program hears
 * ENOSYS), sent in 4096-byte chunks. False when none waits. */
bool termy_terminal_answer_clipboard_data(termy_terminal_t *terminal,
                                          const termy_clipboard_item_t *items, size_t count);
bool termy_terminal_refuse_clipboard_mime_read(termy_terminal_t *terminal,
                                               termy_clipboard_error_t error);
/* The user pasted from location while the program has mode 5522 on (termy_input_modes_t
 * paste_events): the program gets the types on the clipboard and a single-use password good
 * for 30 seconds instead of the text. False when the mode is off: paste the text as usual. */
bool termy_terminal_paste_event(termy_terminal_t *terminal, termy_clipboard_location_t location,
                                const termy_str_t *types, size_t count);

/* ------------------------------------------------------------------------------------------
 * Pointer shape (OSC 22)
 *
 * kitty's pointer shape protocol (https://sw.kovidgoyal.net/kitty/pointer-shapes/): a CSS
 * cursor name ("pointer", "text", "wait", "ew-resize", ...), kept per screen. You may still
 * pick your own shape while selecting or over a hyperlink.
 * ---------------------------------------------------------------------------------------- */

/* The shape the program set on the active screen: *name points at a static CSS name
 * (*len bytes, not NUL-terminated), or NULL and 0 when it set none. */
termy_result_t termy_terminal_pointer_shape(const termy_terminal_t *terminal, const char **name,
                                            size_t *len);

/* When to hide the mouse pointer while the user types (XTSMPOINTER, CSI > Ps p). */
typedef uint32_t termy_pointer_hide_t;
#define TERMY_POINTER_HIDE_NEVER 0            /* never */
#define TERMY_POINTER_HIDE_UNLESS_TRACKING 1  /* unless the program tracks the mouse (default) */
#define TERMY_POINTER_HIDE_ALWAYS 2           /* always, until the pointer leaves the window */
#define TERMY_POINTER_HIDE_EVEN_OUTSIDE 3     /* always, also after it leaves and comes back */

/* The program's choice, TERMY_POINTER_HIDE_UNLESS_TRACKING for a NULL terminal. */
termy_pointer_hide_t termy_terminal_pointer_hide(const termy_terminal_t *terminal);

/* The bell volume the program set with DECSWBV (CSI Ps SP t): 0 or 1 is off, 2-4 low, 5-8
 * high; 8 until it sets one, and for a NULL terminal. Ring quieter, or not at all. */
uint8_t termy_terminal_bell_volume(const termy_terminal_t *terminal);

/* ------------------------------------------------------------------------------------------
 * Progress (OSC 9;4)
 *
 * ConEmu's progress report, https://conemu.github.io/en/AnsiEscapeCodes.html.
 * It has no lifetime: a program killed mid-way leaves its progress behind, so let it lapse
 * after a while without updates (about 15 s).
 * ---------------------------------------------------------------------------------------- */

typedef uint32_t termy_progress_state_t;
#define TERMY_PROGRESS_NONE 0          /* nothing to show */
#define TERMY_PROGRESS_NORMAL 1        /* running at value percent */
#define TERMY_PROGRESS_ERROR 2         /* failed at value percent */
#define TERMY_PROGRESS_INDETERMINATE 3 /* running, no percentage */
#define TERMY_PROGRESS_PAUSED 4        /* paused (or warning) at value percent */

/* The last progress report; value is 0-100. */
termy_result_t termy_terminal_progress(const termy_terminal_t *terminal,
                                       termy_progress_state_t *state, uint8_t *value);

/* ------------------------------------------------------------------------------------------
 * Program status (OSC 7501)
 *
 * Programs report what they are doing (the Program Status Protocol,
 * https://www.superlogical.com/rex/docs/build/program-status) as records, one per id: the root
 * record has the empty id, others are '/'-separated paths ("build/test" is a child of
 * "build"). Each report replaces its record. Working and blocked records go away at the next
 * shell prompt (OSC 133;A) and when the program exits (sessions tell the terminal
 * themselves; call termy_terminal_program_exited for a terminal you feed). At most 256
 * records, least recently updated first. TERMY_EVENT_PROGRAM_STATUS says they changed.
 * iTerm2's OSC 21337 session status shows up as the root record (idle, with its colors)
 * until the program sends OSC 7501, which wins.
 * Everything in a record is the program's text: show it as plain text, and say which
 * terminal it came from.
 * ---------------------------------------------------------------------------------------- */

typedef uint32_t termy_status_state_t;
#define TERMY_STATUS_IDLE 0    /* at rest, waiting for the user's next instruction */
#define TERMY_STATUS_WORKING 1 /* running; progress may say how far */
#define TERMY_STATUS_DONE 2    /* finished, the user hasn't seen the result yet */
#define TERMY_STATUS_BLOCKED 3 /* waiting for the user; kind says for what */
#define TERMY_STATUS_ERROR 4   /* failed and stopped */

typedef uint32_t termy_blocked_kind_t;
#define TERMY_BLOCKED_NONE 0
#define TERMY_BLOCKED_PERMISSION 1 /* approval to do something */
#define TERMY_BLOCKED_QUESTION 2   /* the user must type an answer */
#define TERMY_BLOCKED_AUTH 3       /* a login, token or credential */

/* Strings are UTF-8, not NUL-terminated, NULL with length 0 when absent; borrowed until the
 * next mutating call on the terminal. */
typedef struct termy_status_record_t {
  const char *id; /* "" for the root record */
  size_t id_len;
  termy_status_state_t state;
  termy_blocked_kind_t kind; /* TERMY_BLOCKED_NONE unless state is BLOCKED */
  int32_t progress;          /* 0-100, or -1 for none (indeterminate while working) */
  const char *app;           /* program identifier, inherited from the nearest ancestor */
  size_t app_len;
  const char *title; /* short label */
  size_t title_len;
  const char *msg;   /* one line: what it is doing, waiting for or finished */
  size_t msg_len;
  int32_t indicator;   /* 0xRRGGBB tab dot color (OSC 21337), -1 for none */
  int32_t title_color; /* 0xRRGGBB color of the title (OSC 21337 status-color), -1 for none */
} termy_status_record_t;

/* Number of records; 0 on NULL. */
size_t termy_terminal_status_count(const termy_terminal_t *terminal);
/* Record index (0 = least recently updated). TERMY_ERR_NOT_FOUND past the last one. */
termy_result_t termy_terminal_status_record(const termy_terminal_t *terminal, size_t index,
                                            termy_status_record_t *out);
/* The program attached to this terminal exited: drops working and blocked records. */
termy_result_t termy_terminal_program_exited(termy_terminal_t *terminal);

/* ------------------------------------------------------------------------------------------
 * Shell integration (OSC 133)
 *
 * Shells mark their prompts, command lines, output and exit statuses (Termy's own shell
 * integration does so for bash, zsh and fish). Lines are absolute (see
 * termy_terminal_viewport_line).
 * ---------------------------------------------------------------------------------------- */

typedef uint8_t termy_shell_marks_t;
#define TERMY_MARK_PROMPT 0x01        /* a prompt starts (OSC 133;A) */
#define TERMY_MARK_INPUT 0x02         /* the command line starts (B) */
#define TERMY_MARK_OUTPUT 0x04        /* command output starts (C) */
#define TERMY_MARK_DONE 0x08          /* a command finished (D) */
#define TERMY_MARK_DONE_AT_START 0x10 /* ... at the start of the line, after its output */
#define TERMY_MARK_CONTINUATION 0x20  /* a secondary prompt starts (PS2, continuation lines) */
#define TERMY_MARK_BOOKMARK 0x40      /* a mark the program set (OSC 1337 SetMark) */

/* Line's marks, and the exit status a command finished with on it (-1: none; 255 stands for
 * 255 and above). TERMY_ERR_NOT_FOUND for a line not on the active screen or its scrollback. */
termy_result_t termy_terminal_line_marks(const termy_terminal_t *terminal, uint64_t line,
                                         termy_shell_marks_t *marks, int32_t *exit_status);
/* The line of the next prompt or bookmark after line from (forward) or the previous one before it;
 * from -1 starts at the oldest (forward) or the newest line. Secondary prompts don't count.
 * TERMY_ERR_NOT_FOUND when there is none. */
termy_result_t termy_terminal_prompt_line(const termy_terminal_t *terminal, int64_t from,
                                          bool forward, uint64_t *line);

typedef struct termy_command_t {
  int64_t prompt;        /* the line its prompt starts on, -1 if unmarked */
  uint64_t output_start; /* its output: lines [output_start, output_end) */
  uint64_t output_end;   /* through the cursor line while it runs */
  bool finished;
  int32_t exit_status;   /* -1: unknown or still running */
} termy_command_t;

/* The most recent command that started output. TERMY_ERR_NOT_FOUND when none did. */
termy_result_t termy_terminal_last_command(const termy_terminal_t *terminal,
                                           termy_command_t *out);
/* The cursor is at a shell prompt or in its command line (after OSC 133;A, P, B or I and
 * before C or D), on the primary screen. Use it to skip "close anyway?" confirmations. */
bool termy_terminal_at_prompt(const termy_terminal_t *terminal);
/* The command line the shell sent with the latest OSC 133;C (kitty's cmdline / cmdline_url),
 * decoded, without control characters except newline and tab: UTF-8, not NUL-terminated,
 * borrowed until the next mutating call; NULL and 0 when it sent none. The program's text:
 * show it as plain text. */
termy_result_t termy_terminal_command_line(const termy_terminal_t *terminal, const char **text,
                                           size_t *len);
/* A plain left click on absolute line, column col: when the cursor is at a prompt whose shell
 * takes clicks (OSC 133;A click_events=1|2, or cl=line|m|v|w) and the click is on or below
 * it, queues what moves the shell's cursor there (an SGR mouse press, or arrow keys; read
 * with termy_terminal_read_output or sent by a session) and returns true: the click is then
 * the shell's, not the start of a selection. Call it for a click released where it was
 * pressed, while mouse tracking is off. */
bool termy_terminal_click_prompt(termy_terminal_t *terminal, uint64_t line, uint16_t col);

/* User variable name (OSC 1337 SetUserVar, without "user."): UTF-8, not NUL-terminated,
 * borrowed until the next mutating call. TERMY_ERR_NOT_FOUND when unset. */
termy_result_t termy_terminal_user_var(const termy_terminal_t *terminal, const char *name,
                                       size_t name_len, const char **value, size_t *len);
/* The badge (OSC 1337 SetBadgeFormat): text to draw large and faint over the terminal, maybe
 * several lines; NULL and 0 for none. Borrowed until the next mutating call. */
termy_result_t termy_terminal_badge(const termy_terminal_t *terminal, const char **text,
                                    size_t *len);

/* ------------------------------------------------------------------------------------------
 * Contexts (OSC 3008)
 *
 * UAPI.15 hierarchical context signalling (https://uapi-group.org/specifications/specs/
 * osc_context/), as systemd's run0, systemd-nspawn and systemd-vmspawn send it: who controls
 * the terminal now. The last context is the active one; tint output under ELEVATE, show the
 * host or container, and so on.
 * ---------------------------------------------------------------------------------------- */

typedef uint32_t termy_context_kind_t;
#define TERMY_CONTEXT_UNKNOWN 0 /* no type, or one this spec version doesn't define */
#define TERMY_CONTEXT_BOOT 1
#define TERMY_CONTEXT_CONTAINER 2
#define TERMY_CONTEXT_VM 3
#define TERMY_CONTEXT_ELEVATE 4    /* higher privileges (run0 to root) */
#define TERMY_CONTEXT_CHPRIV 5     /* other privileges (run0 to another user) */
#define TERMY_CONTEXT_SUBCONTEXT 6 /* the same privileges */
#define TERMY_CONTEXT_REMOTE 7
#define TERMY_CONTEXT_SHELL 8
#define TERMY_CONTEXT_COMMAND 9
#define TERMY_CONTEXT_APP 10
#define TERMY_CONTEXT_SERVICE 11
#define TERMY_CONTEXT_SESSION 12

/* Strings are UTF-8, NULL and 0 when the program didn't give them; borrowed until the next
 * mutating call on the terminal. */
typedef struct termy_context_t {
  termy_str_t id;
  termy_context_kind_t kind;
  termy_str_t user;     /* who sent it */
  termy_str_t hostname; /* where it runs */
  termy_str_t cwd;      /* shell and command contexts */
  termy_str_t cmdline;  /* command contexts */
  termy_str_t target_user;
  termy_str_t target_host; /* remote contexts */
  termy_str_t name;        /* the VM or container */
} termy_context_t;

/* Open contexts (at most 32), 0 on NULL. */
size_t termy_terminal_context_count(const termy_terminal_t *terminal);
/* Context index, outermost first. TERMY_ERR_NOT_FOUND past the last one. */
termy_result_t termy_terminal_context(const termy_terminal_t *terminal, size_t index,
                                      termy_context_t *out);

/* ------------------------------------------------------------------------------------------
 * Rendering
 *
 * A row is an array of 8-byte cells, exactly as the engine stores them, so reading a row
 * copies nothing. Per frame: for each dirty row, read it with termy_terminal_row, resolve
 * each cell's style id with termy_terminal_style (cache by id within the frame), draw, then
 * termy_terminal_clear_damage. Also redraw the rows the old and new cursor are on: damage
 * covers output only.
 * ---------------------------------------------------------------------------------------- */

/* content: a Unicode scalar value; 0 for an empty cell (draw nothing / a space); or, when
 * flags has TERMY_CELL_GRAPHEME, a cluster id for termy_terminal_grapheme.
 * style: the low 16 bits of the cell's style id; TERMY_CELL_STYLE(cell) is the whole id
 * for termy_terminal_style (0 = default style).
 * flags: TERMY_CELL_* bits; its top two bits are style id bits 16-17. */
typedef struct termy_cell_t {
  uint32_t content;
  uint16_t style;
  uint16_t flags;
} termy_cell_t;
TERMY_STATIC_ASSERT(sizeof(termy_cell_t) == 8, "termy_cell_t must be 8 bytes");
/* The 18-bit style id of a termy_cell_t. */
#define TERMY_CELL_STYLE(cell) ((uint32_t)(cell).style | (uint32_t)((cell).flags >> 14) << 16)

#define TERMY_CELL_WIDE 0x0001        /* first half of a two-column character */
#define TERMY_CELL_WIDE_SPACER 0x0002 /* second half: draw nothing */
#define TERMY_CELL_WRAP_SPACER 0x0004 /* last column left empty because a wide char wrapped */
#define TERMY_CELL_GRAPHEME 0x0008    /* content is a grapheme cluster id */
#define TERMY_CELL_HYPERLINK 0x0010   /* termy_terminal_hyperlink finds an OSC 8 link */
#define TERMY_CELL_PROTECTED 0x0020   /* DECSCA protected */

typedef uint8_t termy_line_size_t;
#define TERMY_LINE_SINGLE 0
#define TERMY_LINE_DOUBLE_WIDTH 1         /* DECDWL */
#define TERMY_LINE_DOUBLE_HEIGHT_TOP 2    /* DECDHL, top half */
#define TERMY_LINE_DOUBLE_HEIGHT_BOTTOM 3 /* DECDHL, bottom half */

/* cells[0 .. len) are the row's initialized cells; columns len .. cols are blank (all-zero
 * cells: empty, default style). wrapped: the line continues on the next row (soft wrap).
 * line_size: a double row uses its first cols / 2 cells, each drawn two cells wide (and for
 * double height, two rows tall, showing the top or bottom half).
 * cells is borrowed (see Conventions); it may be dangling when len is 0. */
typedef struct termy_row_t {
  const termy_cell_t *cells;
  uint16_t len;
  uint16_t cols;
  bool wrapped;
  termy_line_size_t line_size;
} termy_row_t;

/* Viewport row y. TERMY_ERR_INVALID when y >= rows. */
termy_result_t termy_terminal_row(const termy_terminal_t *terminal, uint16_t y,
                                  termy_row_t *out);

#define TERMY_COLOR_DEFAULT 0 /* the terminal's default fg / bg (underline: the fg) */
#define TERMY_COLOR_INDEXED 1 /* palette entry index */
#define TERMY_COLOR_RGB 2     /* direct color */

/* tag says how the program chose the color; rgb is always the resolved color (palette
 * applied, defaults filled in), so simple renderers can ignore tag and index. */
typedef struct termy_color_t {
  uint8_t tag;
  uint8_t index; /* TERMY_COLOR_INDEXED only */
  termy_rgb_t rgb;
} termy_color_t;

#define TERMY_ATTR_BOLD 0x0001
#define TERMY_ATTR_FAINT 0x0002
#define TERMY_ATTR_ITALIC 0x0004
#define TERMY_ATTR_BLINK 0x0008
#define TERMY_ATTR_INVERSE 0x0010 /* not applied to fg/bg: swap them yourself */
#define TERMY_ATTR_INVISIBLE 0x0020
#define TERMY_ATTR_STRIKE 0x0040
#define TERMY_ATTR_OVERLINE 0x0080

#define TERMY_UNDERLINE_NONE 0
#define TERMY_UNDERLINE_SINGLE 1
#define TERMY_UNDERLINE_DOUBLE 2
#define TERMY_UNDERLINE_CURLY 3
#define TERMY_UNDERLINE_DOTTED 4
#define TERMY_UNDERLINE_DASHED 5

typedef struct termy_style_t {
  uint16_t attrs;    /* TERMY_ATTR_* bits */
  uint8_t underline; /* TERMY_UNDERLINE_* */
  termy_color_t fg;
  termy_color_t bg;
  termy_color_t underline_color;
} termy_style_t;

/* Resolves a style id against the current palette. Unknown ids (from cells copied before
 * later output) resolve to the default style. */
termy_result_t termy_terminal_style(const termy_terminal_t *terminal, uint32_t id,
                                    termy_style_t *out);

/* The UTF-8 text of a TERMY_CELL_GRAPHEME cell (base character plus combining marks, ZWJ
 * sequences, ...). Borrowed. TERMY_ERR_NOT_FOUND for other cells and for stale ids. */
termy_result_t termy_terminal_grapheme(const termy_terminal_t *terminal, termy_cell_t cell,
                                       const char **ptr, size_t *len);

/* The OSC 8 link of a TERMY_CELL_HYPERLINK cell: its URI and its id= parameter (*id NULL,
 * *id_len 0 when absent). Borrowed. TERMY_ERR_NOT_FOUND when the cell has no link. */
termy_result_t termy_terminal_hyperlink(const termy_terminal_t *terminal, termy_cell_t cell,
                                        const char **uri, size_t *uri_len, const char **id,
                                        size_t *id_len);

/* A run of cells with one style. Its text is text[text_offset .. text_offset + text_len)
 * of the text buffer passed to termy_terminal_row_runs, covering width columns from col. */
typedef struct termy_run_t {
  uint16_t col;
  uint16_t width;
  uint32_t style; /* style id */
  uint32_t text_offset;
  uint32_t text_len;
} termy_run_t;

/* Convenience for simple front ends: viewport row y as style runs of UTF-8 text. Empty cells
 * become spaces, wide characters count two columns, graphemes are expanded. Columns after
 * the last run are blank with the default style. *runs_len and *text_len receive the sizes
 * needed; TERMY_ERR_BUFFER_TOO_SMALL when either buffer is too small (a row never needs more
 * than cols runs). TERMY_ERR_INVALID when y >= rows. */
termy_result_t termy_terminal_row_runs(const termy_terminal_t *terminal, uint16_t y,
                                       termy_run_t *runs, size_t runs_cap, size_t *runs_len,
                                       uint8_t *text, size_t text_cap, size_t *text_len);

/* Damage: viewport rows changed since the last termy_terminal_clear_damage. */
/* Everything must be redrawn (resize, scroll, screen switch, palette change). */
bool termy_terminal_damage_all(const termy_terminal_t *terminal);
/* Row y changed (always true when termy_terminal_damage_all). false when y >= rows. */
bool termy_terminal_row_dirty(const termy_terminal_t *terminal, uint16_t y);
/* Writes up to cap dirty row indices, ascending, and returns how many rows are dirty. */
size_t termy_terminal_dirty_rows(const termy_terminal_t *terminal, uint16_t *rows, size_t cap);
termy_result_t termy_terminal_clear_damage(termy_terminal_t *terminal);

/* The 256 indexed colors and the default foreground, background and cursor colors. */
typedef struct termy_palette_t {
  termy_rgb_t colors[256];
  termy_rgb_t foreground;
  termy_rgb_t background;
  termy_rgb_t cursor; /* meaningful only when has_cursor */
  bool has_cursor;    /* false: draw the cursor in the cell's foreground color */
} termy_palette_t;

/* The current palette, including program changes (OSC 4/10/11/12). */
termy_result_t termy_terminal_palette(const termy_terminal_t *terminal, termy_palette_t *out);
/* Replaces the palette (a theme change); program resets (OSC 104/110-112, RIS) return to
 * it. Marks everything damaged. */
termy_result_t termy_terminal_set_palette(termy_terminal_t *terminal,
                                          const termy_palette_t *palette);

/* Colors beyond termy_palette_t that programs can set (OSC 5, 17, 19, kitty OSC 21). */
typedef uint32_t termy_color_key_t;
#define TERMY_COLOR_CURSOR_TEXT 1          /* text under a block cursor */
#define TERMY_COLOR_SELECTION_BACKGROUND 2 /* selected text */
#define TERMY_COLOR_SELECTION_FOREGROUND 3
#define TERMY_COLOR_VISUAL_BELL 4
#define TERMY_COLOR_SPECIAL_BOLD 5         /* xterm's colors for bold, underlined, blinking, */
#define TERMY_COLOR_SPECIAL_UNDERLINE 6    /* reverse and italic text, if you use them */
#define TERMY_COLOR_SPECIAL_BLINK 7
#define TERMY_COLOR_SPECIAL_REVERSE 8
#define TERMY_COLOR_SPECIAL_ITALIC 9

/* The color key is set to; TERMY_ERR_NOT_FOUND while it is dynamic (your choice: reverse
 * video for selections, the cell's colors for the cursor text, ...). termy_terminal_set_palette
 * makes these dynamic. TERMY_ERR_INVALID for an unknown key. */
termy_result_t termy_terminal_color(const termy_terminal_t *terminal, termy_color_key_t key,
                                    termy_rgb_t *out);

/* Which special colors are in use (xterm OSC 6 / 106): bit i for TERMY_COLOR_SPECIAL_BOLD + i,
 * all five on by default; bit 5 (colorAttrMode, off by default) asks that a special color
 * override the cell's own SGR color. 0x1f for a NULL terminal. */
uint8_t termy_terminal_special_color_modes(const termy_terminal_t *terminal);

/* The tab color the program set with iTerm2's OSC 6 (TERMY_EVENT_TAB_COLOR), for the tab or the
 * title bar; TERMY_ERR_NOT_FOUND when it set none. */
termy_result_t termy_terminal_tab_color(const termy_terminal_t *terminal, termy_rgb_t *out);

/* ------------------------------------------------------------------------------------------
 * Inline images
 *
 * Kitty graphics (every transmission medium and format, placements, relative and virtual
 * placements with Unicode placeholders, animation) and sixel images are decoded to RGBA by
 * the engine, under the terminal's image memory budget ([images] memory_limit in the
 * config). A front end uploads pixels and draws placements. Per frame, when
 * termy_image_generation changed since the last one: read the placements, upload the pixels
 * of every image id (and version) not uploaded yet, and draw the placements in order. Those
 * with z < 0 go under the text, those below -1073741824 also under cells with a non-default
 * background, the rest over the text. Image ids are unique for the terminal's lifetime, so
 * textures can be cached by id and freed once no placement names the id.
 * ---------------------------------------------------------------------------------------- */

/* One placement to draw. dest is in pixels from the top-left corner of viewport cell (x, y),
 * which is negative or past the edge for a partly visible placement: left, top, width,
 * height. src is the part of the image drawn, in image pixels (x, y, width, height), scaled
 * to dest. src can reach past the image (placeholder slices do, as in kitty); what lies
 * outside is transparent, so sample with a transparent border rather than clamping. */
typedef struct termy_placement_t {
  uint64_t image;      /* for termy_image_get */
  uint32_t id;         /* the program's image id; 0 for sixel and anonymous kitty images */
  uint32_t placement;  /* the program's placement id, or 0 */
  int32_t x;
  int32_t y;
  uint32_t cols;       /* cells covered */
  uint32_t rows;
  float dest[4];
  float src[4];
  int32_t z;
} termy_placement_t;

/* An image's pixels now: width * height straight-alpha RGBA, row-major. rgba is borrowed
 * until the next call that changes the terminal (feed, resize, termy_image_animate, ...).
 * version changes whenever the pixels do (an animation frame, text painted over a sixel). */
typedef struct termy_image_t {
  uint64_t id;
  uint32_t width;
  uint32_t height;
  const uint8_t *rgba;
  size_t len; /* width * height * 4 */
  uint32_t version;
} termy_image_t;

/* Writes up to cap placements visible in the viewport, in draw order (lowest z first), and
 * returns how many there are. */
size_t termy_image_placements(const termy_terminal_t *terminal, termy_placement_t *out,
                              size_t cap);
/* The pixels of image id. TERMY_ERR_NOT_FOUND once the image is gone. */
termy_result_t termy_image_get(const termy_terminal_t *terminal, uint64_t id,
                               termy_image_t *out);
/* Images held, on both screens. */
size_t termy_image_count(const termy_terminal_t *terminal);
/* Changes whenever images, placements or pixels change; skip image work while it holds. */
uint64_t termy_image_generation(const termy_terminal_t *terminal);
/* Advances the animations of images visible in the viewport to now_ms, on any monotonic
 * millisecond clock. true: call again in *wake_after_ms. false: nothing visible animates, so
 * schedule nothing; animation costs no CPU while no animated image is on screen. Changed
 * frames mark damage and bump the generation. */
bool termy_image_animate(termy_terminal_t *terminal, uint64_t now_ms, uint64_t *wake_after_ms);

/* Off by default. Only enable for a trusted ReGIS graphics consumer, never for a shell:
 * CR-terminated reports can submit shell input. Drawing is independent of this setting. */
termy_result_t termy_terminal_set_regis_reports(termy_terminal_t *terminal, bool enabled);

/* ------------------------------------------------------------------------------------------
 * Selection
 *
 * One selection per terminal, kept in absolute line numbers: line numbers count every line
 * the screen has had, so a selection stays on its text while the view scrolls and while a
 * full scrollback drops its oldest lines. Map a viewport row to its line with
 * termy_terminal_viewport_line. The terminal ends the selection when its first line leaves
 * the scrollback, when the screen switches (alternate screen), on RIS, and when a resize
 * changes the width (reflow renumbers lines); a height change keeps it. Clearing it when
 * output overwrites it is the caller's choice. Typical use: termy_selection_start on press
 * (SIMPLE for a click, WORD for a double click, LINE for a triple click, BLOCK for Alt+drag),
 * termy_selection_update on drag, termy_selection_contains per cell to draw it, and
 * termy_selection_text to copy.
 * ---------------------------------------------------------------------------------------- */

typedef uint32_t termy_selection_mode_t;
#define TERMY_SELECTION_NONE 0   /* termy_selection_mode: nothing is selected */
#define TERMY_SELECTION_SIMPLE 1 /* cell to cell; a wide character is taken whole */
#define TERMY_SELECTION_WORD 2   /* whole words at both ends, across soft wraps */
#define TERMY_SELECTION_LINE 3   /* whole logical lines (soft-wrapped rows together) */
#define TERMY_SELECTION_BLOCK 4  /* a rectangle: the same columns on every line */

typedef struct termy_point_t {
  uint64_t line; /* absolute line number */
  uint16_t col;
} termy_point_t;

/* The absolute line number of viewport row y; 0 on NULL or a row out of range. */
uint64_t termy_terminal_viewport_line(const termy_terminal_t *terminal, uint16_t y);

/* Starts a selection at line, col (both clamped to the existing lines and columns),
 * replacing any. WORD and LINE cover the word or line at once; SIMPLE and BLOCK cover nothing
 * until updated past the start. TERMY_ERR_INVALID for TERMY_SELECTION_NONE or an unknown
 * mode. */
termy_result_t termy_selection_start(termy_terminal_t *terminal, uint64_t line, uint16_t col,
                                     termy_selection_mode_t mode);
/* Extends the selection from its start to line, col (clamped like the start). Does nothing
 * without a selection. */
termy_result_t termy_selection_update(termy_terminal_t *terminal, uint64_t line, uint16_t col);
termy_result_t termy_selection_clear(termy_terminal_t *terminal);
/* The selection's mode; TERMY_SELECTION_NONE when there is none. */
termy_selection_mode_t termy_selection_mode(const termy_terminal_t *terminal);
/* First and last selected cells, inclusive (a block's top-left and bottom-right corners).
 * TERMY_ERR_NOT_FOUND while nothing is selected or the selection covers no cell yet. */
termy_result_t termy_selection_range(const termy_terminal_t *terminal, termy_point_t *start,
                                     termy_point_t *end);
/* Whether the cell at line, col is selected. Constant time. */
bool termy_selection_contains(const termy_terminal_t *terminal, uint64_t line, uint16_t col);
/* The selected text as UTF-8: wide characters and grapheme clusters whole, soft-wrapped rows
 * joined, other lines ending in '\n' without their trailing blanks, a block's columns per
 * line. *len gets the full length; TERMY_ERR_BUFFER_TOO_SMALL when it exceeds cap. Empty
 * without a selection. Allocates. */
termy_result_t termy_selection_text(const termy_terminal_t *terminal, uint8_t *buf, size_t cap,
                                    size_t *len);
/* The characters besides whitespace that end a word for WORD selection (UTF-8, len bytes);
 * the default is the config's [selection] word_separators. Kept across RIS. */
termy_result_t termy_selection_set_word_separators(termy_terminal_t *terminal,
                                                   const char *separators, size_t len);

/* ------------------------------------------------------------------------------------------
 * Right-to-left text
 *
 * The terminal stores text in logical order and lays it out for display a paragraph (soft-
 * wrapped rows joined) at a time, following "BiDi in Terminal Emulators": implicit mode by
 * default (Unicode bidi algorithm, UAX #9), explicit mode after BDSM reset (CSI 8 l), the
 * paragraph direction from SCP (CSI 0/1/2 SP k) or, under DECSET 2501, the first strong
 * character; each paragraph keeps the modes it was written under, on either screen.
 * [terminal] bidi = "off" turns it off.
 * Draw cell logical[x] at visual column x; the cursor, selection and mouse stay logical.
 * Shape right-to-left runs (Arabic joining) in visual order across their cells.
 * ---------------------------------------------------------------------------------------- */

#define TERMY_VISUAL_RTL 0x01      /* the cell reads right to left: an I-beam goes on its right */
#define TERMY_VISUAL_MIRRORED 0x02 /* draw termy_bidi_mirror(c), or c's glyph flipped if 0 */

/* Viewport row y as displayed: logical[x] gets the logical column drawn at visual column x (a
 * wide character's cell at its left column, its spacer at the right), flags[col] the
 * TERMY_VISUAL_* bits of logical column col, *rtl_paragraph whether the row aligns right.
 * Both arrays need termy_terminal_cols entries (cap). TERMY_ERR_NOT_FOUND when the row
 * shows in logical order (nothing right to left in its paragraph: the common case, one scan of
 * the row); TERMY_ERR_BUFFER_TOO_SMALL when cap is below cols. Layouts are cached by content. */
termy_result_t termy_terminal_visual_row(termy_terminal_t *terminal, uint16_t y, uint16_t *logical,
                                         uint8_t *flags, size_t cap, bool *rtl_paragraph);
/* The character whose glyph mirrors cp (Bidi_Mirroring_Glyph), 0 when Unicode names none. */
uint32_t termy_bidi_mirror(uint32_t cp);

/* ------------------------------------------------------------------------------------------
 * Link detection
 *
 * URLs and file paths in plain text, found on demand (under the pointer, or across the
 * viewport while the open modifier is held), never while output is fed. A soft-wrapped line
 * is one line; OSC 8 hyperlinks win (cells with TERMY_CELL_HYPERLINK are never detected).
 * Paths are only candidates: check they exist yourself, off the UI thread, before underlining
 * or opening one. Relative paths resolve against the directory the shell reported (OSC 7).
 * ---------------------------------------------------------------------------------------- */

#define TERMY_DETECT_URLS 0x01
#define TERMY_DETECT_PATHS 0x02

#define TERMY_DETECTED_URL 0
#define TERMY_DETECTED_PATH 1

typedef struct termy_detected_t {
  termy_point_t start; /* first cell */
  termy_point_t end;   /* last cell, inclusive (a wide character's first column) */
  uint32_t kind;       /* TERMY_DETECTED_* */
  uint32_t line;       /* a path's line (file:12, file(12,5), "file", line 12), 0 without */
  uint32_t column;     /* a path's column, 0 without */
} termy_detected_t;

/* The URL or path covering the cell at line, col, looking for what (TERMY_DETECT_* bits).
 * Fills *out, and buf with NUL-terminated strings: the target (the URL to open, or the path as
 * written without quotes or :line:col), then each place the path may be, most likely first
 * (as written when absolute or ~/, else joined to the shell's directory and normalized, and
 * for diff headers also without the a/ or b/ prefix; none for a relative path while the
 * directory is unknown). *len gets the full length; TERMY_ERR_BUFFER_TOO_SMALL when it exceeds
 * cap (*out is filled anyway). TERMY_ERR_NOT_FOUND when nothing is there; TERMY_ERR_INVALID
 * for unknown bits in what. Allocates. */
termy_result_t termy_detect_at(const termy_terminal_t *terminal, uint64_t line, uint16_t col,
                               uint32_t what, termy_detected_t *out, uint8_t *buf, size_t cap,
                               size_t *len);
/* Every URL and path with a cell in the viewport, top to bottom, into out (cap entries).
 * *count gets how many there are; TERMY_ERR_BUFFER_TOO_SMALL when more than cap (the first
 * cap are filled). Get a target with termy_detect_at on its start. Allocates. */
termy_result_t termy_detect_viewport(const termy_terminal_t *terminal, uint32_t what,
                                     termy_detected_t *out, size_t cap, size_t *count);
/* The directory the shell last reported with OSC 7, UTF-8, *len bytes, not NUL-terminated
 * (*ptr NULL, *len 0 before any). Borrowed. Kept across RIS. */
termy_result_t termy_terminal_cwd(const termy_terminal_t *terminal, const char **ptr,
                                  size_t *len);

/* ------------------------------------------------------------------------------------------
 * Search
 *
 * Finds text or a regular expression in the scrollback and screen, as text: a cell gives its
 * character or cluster, a blank cell inside a row's written part a space, wide and wrap
 * spacers nothing, and soft-wrapped rows continue their line, so a match can span rows.
 * Matches start and end on cell boundaries. Prepare a query once with
 * termy_search_query_new; it is not tied to a terminal and may be used from any thread.
 *
 * Regular expressions are linear in the text (no backtracking) and take what people type
 * into a search field: literals and escapes, ., classes ([a-z], [^...], [[:alpha:]]),
 * \d \w \s and their negations (Unicode-aware), the anchors ^ $ (the line's start and end)
 * \b \B \< \>, groups ( ), (?: ), named groups, alternation |, the quantifiers * + ? {m}
 * {m,} {m,n} (lazy with a trailing ?), and the i flag ((?i), (?-i), (?i:...)). Matches are
 * leftmost-first and do not overlap, as in Rust's regex crate. A { or } that doesn't form a
 * quantifier is a literal. Backreferences, lookaround and \p{...} are errors. One search
 * does a bounded amount of work (about a second); past it, it ends with what it found.
 * ---------------------------------------------------------------------------------------- */

typedef struct termy_query_t termy_query_t;

typedef uint32_t termy_search_case_t;
#define TERMY_SEARCH_CASE_SENSITIVE 0
#define TERMY_SEARCH_CASE_INSENSITIVE 1 /* each code point folded to its lowercase form */
#define TERMY_SEARCH_CASE_SMART 2       /* insensitive unless the text has an uppercase letter */

typedef uint32_t termy_search_direction_t;
#define TERMY_SEARCH_FORWARD 0  /* toward newer lines */
#define TERMY_SEARCH_BACKWARD 1 /* toward older lines */

typedef struct termy_match_t {
  termy_point_t start; /* first cell */
  termy_point_t end;   /* last cell, inclusive; a wide character ends on its first column */
} termy_match_t;

/* Prepares a search for len bytes of UTF-8 text, a regular expression when regex is true.
 * Writes the query (NULL on failure) to *out; free it with termy_search_query_free.
 * TERMY_ERR_PARSE for a pattern the syntax doesn't accept: termy_last_error_message() says
 * what is wrong, and *error_pos (when error_pos isn't NULL) gets the byte offset in text.
 * TERMY_ERR_INVALID for empty text or an unknown case mode. */
termy_result_t termy_search_query_new(const char *text, size_t len, termy_search_case_t case_mode,
                                      bool regex, termy_query_t **out, size_t *error_pos);
/* Ignores NULL. */
void termy_search_query_free(termy_query_t *query);

/* The first match that starts after *from (FORWARD) or the last one that starts before it
 * (BACKWARD); with from NULL, from the oldest or the newest line. TERMY_ERR_NOT_FOUND when
 * there is none. A regular expression searches the whole logical line around from. */
termy_result_t termy_search_next(const termy_terminal_t *terminal, const termy_query_t *query,
                                 const termy_point_t *from, termy_search_direction_t direction,
                                 termy_match_t *out);
/* Every match, oldest first: the first cap go into buf, *len gets how many there are, and
 * TERMY_ERR_BUFFER_TOO_SMALL says some didn't fit. */
termy_result_t termy_search_all(const termy_terminal_t *terminal, const termy_query_t *query,
                                termy_match_t *buf, size_t cap, size_t *len);
/* The absolute numbers of the active screen's lines: the oldest scrollback line is *first,
 * the bottom row *end - 1. */
termy_result_t termy_terminal_lines(const termy_terminal_t *terminal, uint64_t *first,
                                    uint64_t *end);

/* ------------------------------------------------------------------------------------------
 * Input encoding
 *
 * Turn key, mouse, paste and focus events into bytes for the program, following the modes
 * it enabled. Get the modes with termy_terminal_input_modes (for a session: inside
 * termy_session_with_terminal), encode, then write the bytes (termy_session_write).
 * ---------------------------------------------------------------------------------------- */

#define TERMY_MOUSE_MODE_NONE 0
#define TERMY_MOUSE_MODE_X10 1          /* mode 9: presses only */
#define TERMY_MOUSE_MODE_NORMAL 2       /* mode 1000: presses and releases */
#define TERMY_MOUSE_MODE_BUTTON_EVENT 3 /* mode 1002: + motion with a button held */
#define TERMY_MOUSE_MODE_ANY_EVENT 4    /* mode 1003: + all motion */

#define TERMY_MOUSE_ENCODING_X10 0
#define TERMY_MOUSE_ENCODING_SGR 1        /* mode 1006 */
#define TERMY_MOUSE_ENCODING_URXVT 2      /* mode 1015 */
#define TERMY_MOUSE_ENCODING_UTF8 3       /* mode 1005 */
#define TERMY_MOUSE_ENCODING_SGR_PIXELS 4 /* mode 1016: pass pixel positions */

#define TERMY_KITTY_DISAMBIGUATE 0x01
#define TERMY_KITTY_REPORT_EVENT_TYPES 0x02
#define TERMY_KITTY_REPORT_ALTERNATE_KEYS 0x04
#define TERMY_KITTY_REPORT_ALL_KEYS 0x08
#define TERMY_KITTY_REPORT_ASSOCIATED_TEXT 0x10

typedef struct termy_input_modes_t {
  bool app_cursor;         /* DECCKM */
  bool app_keypad;         /* DECKPAM */
  bool bracketed_paste;    /* mode 2004 */
  bool focus_events;       /* mode 1004 */
  bool alt_screen;         /* the alternate screen is active */
  bool newline;            /* LNM: Enter sends CR LF */
  uint8_t mouse;           /* TERMY_MOUSE_MODE_*; 0 means handle the mouse yourself */
  uint8_t mouse_encoding;  /* TERMY_MOUSE_ENCODING_* */
  uint8_t kitty_flags;     /* TERMY_KITTY_* bits; 0 means legacy xterm key encoding */
  bool alternate_scroll;   /* mode 1007 (on by default): see termy_encode_scroll */
  bool mouse_shift;        /* XTSHIFTESCAPE: the program wants Shift+mouse reported, not
                              used for selection (you may still keep Shift) */
  uint16_t cell_width;     /* termy_terminal_set_cell_pixel_size, 0 until set */
  uint16_t cell_height;
  bool alt_no_escape;        /* modes 1036 and 1039 both reset: Alt adds nothing (it prefixes
                                ESC otherwise) */
  bool app_escape;           /* mode 7727: a lone Escape sends ESC O [ */
  uint8_t modify_other_keys; /* xterm modifyOtherKeys 0-2 (unused under kitty flags) */
  bool format_other_keys;    /* modified keys as CSI code ; mods u */
  bool paste_events;         /* mode 5522: on paste call termy_terminal_paste_event, not
                                termy_encode_paste */
  bool backarrow_bs;         /* DECBKM (mode 67): Backspace sends BS, Ctrl+Backspace DEL */
} termy_input_modes_t;

termy_result_t termy_terminal_input_modes(const termy_terminal_t *terminal,
                                          termy_input_modes_t *out);

typedef uint32_t termy_key_t;
#define TERMY_KEY_CHAR 1 /* a character key: set codepoint */
#define TERMY_KEY_ENTER 2
#define TERMY_KEY_TAB 3
#define TERMY_KEY_BACKSPACE 4
#define TERMY_KEY_ESCAPE 5
#define TERMY_KEY_UP 6
#define TERMY_KEY_DOWN 7
#define TERMY_KEY_LEFT 8
#define TERMY_KEY_RIGHT 9
#define TERMY_KEY_HOME 10
#define TERMY_KEY_END 11
#define TERMY_KEY_PAGE_UP 12
#define TERMY_KEY_PAGE_DOWN 13
#define TERMY_KEY_INSERT 14
#define TERMY_KEY_DELETE 15
#define TERMY_KEY_CAPS_LOCK 16
#define TERMY_KEY_SCROLL_LOCK 17
#define TERMY_KEY_NUM_LOCK 18
#define TERMY_KEY_PRINT_SCREEN 19
#define TERMY_KEY_PAUSE 20
#define TERMY_KEY_MENU 21
/* F1 .. F35 are TERMY_KEY_F1 + 0 .. TERMY_KEY_F1 + 34. */
#define TERMY_KEY_F1 0x100
#define TERMY_KEY_F35 0x122
#define TERMY_KEY_F(n) (TERMY_KEY_F1 + (n) - 1)
/* Keypad keys, in kitty's order. */
#define TERMY_KEY_KP_0 0x200
#define TERMY_KEY_KP_1 0x201
#define TERMY_KEY_KP_2 0x202
#define TERMY_KEY_KP_3 0x203
#define TERMY_KEY_KP_4 0x204
#define TERMY_KEY_KP_5 0x205
#define TERMY_KEY_KP_6 0x206
#define TERMY_KEY_KP_7 0x207
#define TERMY_KEY_KP_8 0x208
#define TERMY_KEY_KP_9 0x209
#define TERMY_KEY_KP_DECIMAL 0x20a
#define TERMY_KEY_KP_DIVIDE 0x20b
#define TERMY_KEY_KP_MULTIPLY 0x20c
#define TERMY_KEY_KP_SUBTRACT 0x20d
#define TERMY_KEY_KP_ADD 0x20e
#define TERMY_KEY_KP_ENTER 0x20f
#define TERMY_KEY_KP_EQUAL 0x210
#define TERMY_KEY_KP_SEPARATOR 0x211
#define TERMY_KEY_KP_LEFT 0x212
#define TERMY_KEY_KP_RIGHT 0x213
#define TERMY_KEY_KP_UP 0x214
#define TERMY_KEY_KP_DOWN 0x215
#define TERMY_KEY_KP_PAGE_UP 0x216
#define TERMY_KEY_KP_PAGE_DOWN 0x217
#define TERMY_KEY_KP_HOME 0x218
#define TERMY_KEY_KP_END 0x219
#define TERMY_KEY_KP_INSERT 0x21a
#define TERMY_KEY_KP_DELETE 0x21b
#define TERMY_KEY_KP_BEGIN 0x21c
/* Modifier keys themselves; reported only with TERMY_KITTY_REPORT_ALL_KEYS. */
#define TERMY_KEY_LEFT_SHIFT 0x300
#define TERMY_KEY_LEFT_CONTROL 0x301
#define TERMY_KEY_LEFT_ALT 0x302
#define TERMY_KEY_LEFT_SUPER 0x303
#define TERMY_KEY_RIGHT_SHIFT 0x304
#define TERMY_KEY_RIGHT_CONTROL 0x305
#define TERMY_KEY_RIGHT_ALT 0x306
#define TERMY_KEY_RIGHT_SUPER 0x307

typedef uint32_t termy_mods_t; /* TERMY_MOD_* bits; values above 0xff are invalid */
#define TERMY_MOD_SHIFT 0x01
#define TERMY_MOD_ALT 0x02
#define TERMY_MOD_CTRL 0x04
#define TERMY_MOD_SUPER 0x08
#define TERMY_MOD_CAPS_LOCK 0x40
#define TERMY_MOD_NUM_LOCK 0x80

typedef uint32_t termy_key_action_t;
#define TERMY_KEY_PRESS 0
#define TERMY_KEY_REPEAT 1
#define TERMY_KEY_RELEASE 2

typedef struct termy_key_event_t {
  termy_key_t key;
  uint32_t codepoint;             /* TERMY_KEY_CHAR: the key's unshifted character ('a') */
  uint32_t shifted_codepoint;     /* the character with shift applied, 0 if unknown */
  uint32_t base_layout_codepoint; /* the key on a US layout, 0 if unknown (kitty) */
  termy_mods_t mods;              /* held modifiers; for a modifier key, after the event */
  termy_key_action_t action;
  const char *text; /* UTF-8 text the key produced ("A" for shift+a), may be NULL */
  size_t text_len;
} termy_key_event_t;

/* Bytes for a key event. *len is 0 for events the active mode does not report (releases in
 * legacy mode, lone modifiers). TERMY_ERR_INVALID for unknown keys, actions, codepoints that
 * are not Unicode scalar values, or non-UTF-8 text. */
termy_result_t termy_encode_key(const termy_key_event_t *event, const termy_input_modes_t *modes,
                                uint8_t *buf, size_t cap, size_t *len);
/* termy_encode_key with the terminal's own modes, sending the string a program defined for
 * Shift+F6 .. Shift+F20 (DECUDK) instead when there is one and [security] allow_udk is on. */
termy_result_t termy_terminal_encode_key(const termy_terminal_t *terminal,
                                         const termy_key_event_t *event, uint8_t *buf, size_t cap,
                                         size_t *len);
/* Lets programs define keys again after one locked them (DECUDK Pl 0), as VT220 Set-Up did;
 * clear also forgets the definitions. */
termy_result_t termy_terminal_unlock_user_defined_keys(termy_terminal_t *terminal, bool clear);

typedef uint32_t termy_mouse_action_t;
#define TERMY_MOUSE_PRESS 0
#define TERMY_MOUSE_RELEASE 1
#define TERMY_MOUSE_MOTION 2 /* termy_encode_mouse_tracked skips motion that stays put */

typedef uint32_t termy_mouse_button_t;
#define TERMY_MOUSE_BUTTON_NONE 0 /* motion with no button held */
#define TERMY_MOUSE_BUTTON_LEFT 1
#define TERMY_MOUSE_BUTTON_MIDDLE 2
#define TERMY_MOUSE_BUTTON_RIGHT 3
#define TERMY_MOUSE_BUTTON_WHEEL_UP 4
#define TERMY_MOUSE_BUTTON_WHEEL_DOWN 5
#define TERMY_MOUSE_BUTTON_WHEEL_LEFT 6
#define TERMY_MOUSE_BUTTON_WHEEL_RIGHT 7
#define TERMY_MOUSE_BUTTON_BACK 8    /* button 8 */
#define TERMY_MOUSE_BUTTON_FORWARD 9 /* button 9 */
#define TERMY_MOUSE_BUTTON_10 10
#define TERMY_MOUSE_BUTTON_11 11

typedef struct termy_mouse_event_t {
  termy_mouse_action_t action;
  termy_mouse_button_t button;
  termy_mods_t mods;
  uint16_t col; /* 0-based cell coordinates */
  uint16_t row;
  bool has_pixel; /* pixel_x/pixel_y are set (needed for TERMY_MOUSE_ENCODING_SGR_PIXELS;
                     without them the cell's corner from the cell size is reported) */
  int32_t pixel_x;  /* device pixels from the text area's top-left corner, padding
                       excluded; negative or past the end outside it */
  int32_t pixel_y;
} termy_mouse_event_t;

/* Bytes for a mouse event, following xterm's encodings. *len is 0 when the program did not
 * ask for this event: handle it yourself (selection, scrollback). Wheels are buttons 4-7
 * (press only); 8-11 are the extra buttons. */
termy_result_t termy_encode_mouse(const termy_mouse_event_t *event,
                                  const termy_input_modes_t *modes, uint8_t *buf, size_t cap,
                                  size_t *len);

/* Your storage for termy_encode_mouse_tracked; zero it once per terminal. */
typedef struct termy_mouse_tracker_t {
  bool valid;
  int32_t x; /* the last reported cell, or pixel under SGR-pixel reporting */
  int32_t y;
} termy_mouse_tracker_t;

/* termy_encode_mouse that skips motion staying in the same cell (the same pixel under
 * SGR-pixel reporting), so you can pass every pointer move. */
termy_result_t termy_encode_mouse_tracked(termy_mouse_tracker_t *tracker,
                                          const termy_mouse_event_t *event,
                                          const termy_input_modes_t *modes, uint8_t *buf,
                                          size_t cap, size_t *len);

/* Mouse highlight tracking (mode 1001): presses and releases are encoded as in mode 1000;
 * the program may answer a press with XTHIMOUSE. Pass every motion and release to this
 * first: while a highlight runs it moves the highlight's end, and a release queues the
 * report (read_output, or sent by a session) and ends it. True: the event was the
 * highlight's, don't encode it. */
bool termy_terminal_mouse_highlight(termy_terminal_t *terminal, const termy_mouse_event_t *event);
/* The highlighted cells while a highlight runs, start and end in reading order (screen
 * coordinates): draw them like a selection. TERMY_ERR_NOT_FOUND when none runs. */
termy_result_t termy_terminal_mouse_highlight_range(const termy_terminal_t *terminal,
                                                    uint16_t *start_x, uint16_t *start_y,
                                                    uint16_t *end_x, uint16_t *end_y);

/* The DEC locator (DECELR, DECSLE, DECEFR, DECRQLP): a mouse mode of its own that
 * termy_input_modes_t doesn't show. Pass every mouse event (presses, releases, motion; with
 * pixel positions for programs that ask for pixels) to this before encoding it: it keeps the
 * locator's position and queues the reports the program asked for (read_output, or sent by a
 * session). True: the locator is on, so neither encode the event nor select with it. */
bool termy_terminal_locator_event(termy_terminal_t *terminal, const termy_mouse_event_t *event);

/* The wheel when the program reads no mouse reports: under alternate scroll (mode 1007) on
 * the alternate screen, lines up (positive) or down become cursor keys. *len is 0 when you
 * should scroll the scrollback instead. */
termy_result_t termy_encode_scroll(int32_t lines, const termy_input_modes_t *modes,
                                   uint8_t *buf, size_t cap, size_t *len);

/* Bytes for pasted UTF-8 text: newlines become CR, and with bracketed paste the text is
 * wrapped and stripped of bracket markers. TERMY_ERR_INVALID for non-UTF-8 text. */
termy_result_t termy_encode_paste(const char *text, size_t text_len,
                                  const termy_input_modes_t *modes, uint8_t *buf, size_t cap,
                                  size_t *len);

/* Focus report (CSI I / CSI O) when the program enabled mode 1004; otherwise *len is 0. */
termy_result_t termy_encode_focus(bool focused, const termy_input_modes_t *modes, uint8_t *buf,
                                  size_t cap, size_t *len);

/* The OSC 52 answer to TERMY_EVENT_CLIPBOARD_LOAD: selection from the event, data the
 * clipboard contents. Only answer programs you trust to read the clipboard. */
termy_result_t termy_encode_clipboard_reply(uint8_t selection, const uint8_t *data,
                                            size_t data_len, uint8_t *buf, size_t cap,
                                            size_t *len);

/* ------------------------------------------------------------------------------------------
 * Session (Unix)
 *
 * A session runs a program on a pseudo-terminal and feeds its output into a terminal on a
 * dedicated IO thread that sleeps while nothing happens. Replies to the program's queries are
 * sent automatically. Typical loop: the wake callback posts a redraw to your UI thread; the
 * UI thread calls termy_session_with_terminal to read rows, events and damage.
 * ---------------------------------------------------------------------------------------- */

/* Called on the session's IO thread when new output reached the terminal, at most once until
 * the next termy_session_with_terminal call (which re-arms it), and once more when the
 * program exits. Keep it short: post a message to your UI thread. It may call
 * termy_session_with_terminal and termy_session_is_alive; termy_session_free on its own
 * session is ignored there. userdata must be usable from that thread. */
typedef void (*termy_wake_fn)(void *userdata);

/* Runs with the session's terminal locked. terminal is valid only during the call: do not
 * keep it, and do not free it (ignored). While the session lives, a kept pointer used later
 * fails with TERMY_ERR_INVALID (queries return 0/false/NULL) instead of reaching the
 * terminal. Inside, termy_session_with_terminal and
 * termy_session_resize on the same session return TERMY_ERR_BUSY, termy_session_free on it
 * is ignored; other sessions and termy_session_write are fine. */
typedef void (*termy_terminal_fn)(termy_terminal_t *terminal, void *userdata);

/* All pointers are borrowed for the duration of termy_session_new only. */
typedef struct termy_session_options_t {
  uint16_t cols; /* initial size, both 1 to 4096 */
  uint16_t rows;
  const char *program;      /* NULL: the config's shell (default: login shell) */
  const char *const *args;  /* arguments after the program name; used only with program */
  size_t args_len;
  const char *const *env;   /* extra "KEY=VALUE" entries, after the config's */
  size_t env_len;
  const char *cwd;          /* NULL: $HOME */
} termy_session_options_t;

/* Starts a session. config may be NULL (defaults); options may be NULL (80x24, configured
 * shell); wake may be NULL (poll instead). Writes the handle (NULL on failure) to *out.
 * TERMY_ERR_IO when the pty or process cannot be created. */
termy_result_t termy_session_new(const termy_config_t *config,
                                 const termy_session_options_t *options, termy_wake_fn wake,
                                 void *userdata, termy_session_t **out);

/* Stops the IO thread, hangs up the program (SIGHUP) and frees the session. No wake or
 * output callback runs after it returns. Ignores NULL. */
void termy_session_free(termy_session_t *session);

/* Calls f(terminal, userdata) with the terminal locked; see termy_terminal_fn. Events and
 * borrowed pointers obtained inside are valid only inside. The IO thread waits while you
 * hold the lock, so return promptly. */
termy_result_t termy_session_with_terminal(const termy_session_t *session, termy_terminal_fn f,
                                           void *userdata);

/* Called on the IO thread with raw PTY output in read order, before parsing. bytes is
 * borrowed only for this call. Chunks need not align with terminal events. Keep it short.
 * termy_session_free on its own session is ignored. userdata must be usable from that
 * thread until replacement, removal or session free returns. */
typedef void (*termy_output_fn)(void *userdata, const uint8_t *bytes, size_t len);

/* Sets the session's output tap; NULL removes it. Waits for a running tap to finish.
 * Returns TERMY_ERR_BUSY from a wake, output or terminal callback on this session. */
termy_result_t termy_session_set_output_tap(const termy_session_t *session, termy_output_fn tap,
                                            void *userdata);

/* Sends bytes to the program's input. Never blocks: what the pty does not take now is
 * queued. Ignored after the program exited. */
termy_result_t termy_session_write(const termy_session_t *session, const uint8_t *bytes,
                                   size_t len);

/* Resizes the terminal (reflow) and the pty (SIGWINCH). Pixel sizes may be 0.
 * TERMY_ERR_INVALID for cols or rows of 0 or above 4096. */
termy_result_t termy_session_resize(const termy_session_t *session, uint16_t cols, uint16_t rows,
                                    uint16_t px_width, uint16_t px_height);

/* false once the program exited and all its output reached the terminal. */
bool termy_session_is_alive(const termy_session_t *session);

uint32_t termy_session_pid(const termy_session_t *session);

typedef struct termy_exit_status_t {
  bool exited;    /* false while the program runs; then code and signal are 0 */
  int32_t code;   /* exit code, -1 when killed by a signal */
  int32_t signal; /* terminating signal, 0 when it exited normally (always 0 on Windows) */
} termy_exit_status_t;

termy_result_t termy_session_exit_status(const termy_session_t *session,
                                         termy_exit_status_t *out);

#ifdef __cplusplus
}
#endif

#endif /* TERMY_H */

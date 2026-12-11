//! Keeps `include/termy.h` in sync with the Rust side: every declared function is exported
//! (and every export declared), every constant has the Rust value, and every struct has the
//! same size, alignment and field offsets in C as in Rust.

mod common;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::mem::offset_of;

use common::{compile, header, run, scratch};
use termy::*;

/// The header without comments.
fn code() -> String {
    let src = header();
    let mut out = String::new();
    let mut rest = src.as_str();
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let end = rest[start..].find("*/").expect("unterminated comment");
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    out
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Lower-case `termy_*` identifiers directly followed by `(`: the declared functions.
fn declared_functions() -> BTreeSet<String> {
    let code = code();
    let mut names = BTreeSet::new();
    for (i, _) in code.match_indices("termy_") {
        if code[..i].ends_with(ident_char) {
            continue;
        }
        let len = code[i..].find(|c| !ident_char(c)).unwrap();
        if code[i + len..].starts_with('(') {
            names.insert(code[i..i + len].to_owned());
        }
    }
    names
}

fn exported_functions() -> BTreeSet<String> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut names = BTreeSet::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let src = std::fs::read_to_string(entry.unwrap().path()).unwrap();
        for (i, _) in src.match_indices("extern \"C\" fn termy_") {
            let start = i + "extern \"C\" fn ".len();
            let len = src[start..].find(|c| !ident_char(c)).unwrap();
            names.insert(src[start..start + len].to_owned());
        }
    }
    names
}

#[test]
fn every_function_is_declared_exported_and_linkable() {
    let declared = declared_functions();
    let exported = exported_functions();
    assert_eq!(
        declared, exported,
        "termy.h and src/ disagree on the function list"
    );
    assert!(declared.len() >= 60, "{declared:?}");

    let mut c = String::from(
        "#include \"termy.h\"\ntypedef void (*fn_t)(void);\nstatic const volatile fn_t fns[] = {\n",
    );
    for name in &declared {
        writeln!(c, "  (fn_t){name},").unwrap();
    }
    c.push_str("};\nint main(void) { for (size_t i = 0; i < sizeof fns / sizeof fns[0]; ++i) if (!fns[i]) return 1; return 0; }\n");
    let dir = scratch("header-fns");
    let src = dir.join("fns.c");
    std::fs::write(&src, c).unwrap();
    let exe = dir.join("fns");
    compile("cc", "-std=c11", &[&src], &exe, true);
    run(&exe);
}

macro_rules! constants {
    ($($name:ident),* $(,)?) => {
        [$((stringify!($name), $name as u64)),*]
    };
}

#[test]
fn constants_match() {
    let rust = constants![
        TERMY_ABI_VERSION,
        TERMY_OK,
        TERMY_ERR_NULL,
        TERMY_ERR_INVALID,
        TERMY_ERR_BUFFER_TOO_SMALL,
        TERMY_ERR_NOT_FOUND,
        TERMY_ERR_IO,
        TERMY_ERR_PARSE,
        TERMY_ERR_BUSY,
        TERMY_ERR_PANIC,
        TERMY_SNAPSHOT_VERSION,
        TERMY_CURSOR_BLOCK,
        TERMY_CURSOR_UNDERLINE,
        TERMY_CURSOR_BAR,
        TERMY_CLIPBOARD_READ_ALLOW,
        TERMY_CLIPBOARD_READ_ASK,
        TERMY_CLIPBOARD_READ_DENY,
        TERMY_COLOR_SCHEME_DARK,
        TERMY_COLOR_SCHEME_LIGHT,
        TERMY_EVENT_TITLE,
        TERMY_EVENT_BELL,
        TERMY_EVENT_CLIPBOARD_STORE,
        TERMY_EVENT_CLIPBOARD_LOAD,
        TERMY_EVENT_CWD,
        TERMY_EVENT_NOTIFICATION,
        TERMY_EVENT_RESIZE_REQUEST,
        TERMY_EVENT_CLIPBOARD_READ_REQUEST,
        TERMY_EVENT_PROGRAM_STATUS,
        TERMY_EVENT_PROGRESS,
        TERMY_EVENT_POINTER_SHAPE,
        TERMY_EVENT_DESKTOP_NOTIFICATION,
        TERMY_EVENT_CLOSE_NOTIFICATION,
        TERMY_EVENT_NOTIFICATIONS_ALIVE,
        TERMY_EVENT_WINDOW_OP,
        TERMY_EVENT_USER_VAR,
        TERMY_EVENT_REMOTE_HOST,
        TERMY_EVENT_ATTENTION,
        TERMY_EVENT_BADGE,
        TERMY_EVENT_FONT_CHANGE,
        TERMY_EVENT_LOG_FILE,
        TERMY_EVENT_LOGGING,
        TERMY_EVENT_APP_ID,
        TERMY_EVENT_CLIPBOARD_WRITE,
        TERMY_EVENT_CLIPBOARD_MIME_READ,
        TERMY_EVENT_FILE_DOWNLOAD,
        TERMY_EVENT_TAB_COLOR,
        TERMY_EVENT_CONTEXTS,
        TERMY_WINDOW_DEICONIFY,
        TERMY_WINDOW_ICONIFY,
        TERMY_WINDOW_MOVE,
        TERMY_WINDOW_RAISE,
        TERMY_WINDOW_LOWER,
        TERMY_WINDOW_RESTORE,
        TERMY_WINDOW_MAXIMIZE,
        TERMY_WINDOW_MAXIMIZE_VERTICALLY,
        TERMY_WINDOW_MAXIMIZE_HORIZONTALLY,
        TERMY_WINDOW_FULL_SCREEN_EXIT,
        TERMY_WINDOW_FULL_SCREEN_ENTER,
        TERMY_WINDOW_FULL_SCREEN_TOGGLE,
        TERMY_FONT_SET,
        TERMY_FONT_STEP,
        TERMY_FONT_RESET,
        TERMY_URGENCY_LOW,
        TERMY_URGENCY_NORMAL,
        TERMY_URGENCY_CRITICAL,
        TERMY_OCCASION_ALWAYS,
        TERMY_OCCASION_UNFOCUSED,
        TERMY_OCCASION_INVISIBLE,
        TERMY_CLIPBOARD_LOCATION_CLIPBOARD,
        TERMY_CLIPBOARD_LOCATION_PRIMARY,
        TERMY_CLIPBOARD_DENIED,
        TERMY_CLIPBOARD_UNAVAILABLE,
        TERMY_CLIPBOARD_BUSY,
        TERMY_CLIPBOARD_IO,
        TERMY_POINTER_HIDE_NEVER,
        TERMY_POINTER_HIDE_UNLESS_TRACKING,
        TERMY_POINTER_HIDE_ALWAYS,
        TERMY_POINTER_HIDE_EVEN_OUTSIDE,
        TERMY_PROGRESS_NONE,
        TERMY_PROGRESS_NORMAL,
        TERMY_PROGRESS_ERROR,
        TERMY_PROGRESS_INDETERMINATE,
        TERMY_PROGRESS_PAUSED,
        TERMY_STATUS_IDLE,
        TERMY_STATUS_WORKING,
        TERMY_STATUS_DONE,
        TERMY_STATUS_BLOCKED,
        TERMY_STATUS_ERROR,
        TERMY_BLOCKED_NONE,
        TERMY_BLOCKED_PERMISSION,
        TERMY_BLOCKED_QUESTION,
        TERMY_BLOCKED_AUTH,
        TERMY_MARK_PROMPT,
        TERMY_MARK_INPUT,
        TERMY_MARK_OUTPUT,
        TERMY_MARK_DONE,
        TERMY_MARK_DONE_AT_START,
        TERMY_MARK_CONTINUATION,
        TERMY_MARK_BOOKMARK,
        TERMY_CONTEXT_UNKNOWN,
        TERMY_CONTEXT_BOOT,
        TERMY_CONTEXT_CONTAINER,
        TERMY_CONTEXT_VM,
        TERMY_CONTEXT_ELEVATE,
        TERMY_CONTEXT_CHPRIV,
        TERMY_CONTEXT_SUBCONTEXT,
        TERMY_CONTEXT_REMOTE,
        TERMY_CONTEXT_SHELL,
        TERMY_CONTEXT_COMMAND,
        TERMY_CONTEXT_APP,
        TERMY_CONTEXT_SERVICE,
        TERMY_CONTEXT_SESSION,
        TERMY_CELL_WIDE,
        TERMY_CELL_WIDE_SPACER,
        TERMY_CELL_WRAP_SPACER,
        TERMY_CELL_GRAPHEME,
        TERMY_CELL_HYPERLINK,
        TERMY_CELL_PROTECTED,
        TERMY_LINE_SINGLE,
        TERMY_LINE_DOUBLE_WIDTH,
        TERMY_LINE_DOUBLE_HEIGHT_TOP,
        TERMY_LINE_DOUBLE_HEIGHT_BOTTOM,
        TERMY_COLOR_DEFAULT,
        TERMY_COLOR_INDEXED,
        TERMY_COLOR_RGB,
        TERMY_ATTR_BOLD,
        TERMY_ATTR_FAINT,
        TERMY_ATTR_ITALIC,
        TERMY_ATTR_BLINK,
        TERMY_ATTR_INVERSE,
        TERMY_ATTR_INVISIBLE,
        TERMY_ATTR_STRIKE,
        TERMY_ATTR_OVERLINE,
        TERMY_UNDERLINE_NONE,
        TERMY_UNDERLINE_SINGLE,
        TERMY_UNDERLINE_DOUBLE,
        TERMY_UNDERLINE_CURLY,
        TERMY_UNDERLINE_DOTTED,
        TERMY_UNDERLINE_DASHED,
        TERMY_COLOR_CURSOR_TEXT,
        TERMY_COLOR_SELECTION_BACKGROUND,
        TERMY_COLOR_SELECTION_FOREGROUND,
        TERMY_COLOR_VISUAL_BELL,
        TERMY_COLOR_SPECIAL_BOLD,
        TERMY_COLOR_SPECIAL_UNDERLINE,
        TERMY_COLOR_SPECIAL_BLINK,
        TERMY_COLOR_SPECIAL_REVERSE,
        TERMY_COLOR_SPECIAL_ITALIC,
        TERMY_SELECTION_NONE,
        TERMY_SELECTION_SIMPLE,
        TERMY_SELECTION_WORD,
        TERMY_SELECTION_LINE,
        TERMY_SELECTION_BLOCK,
        TERMY_VISUAL_RTL,
        TERMY_VISUAL_MIRRORED,
        TERMY_DETECT_URLS,
        TERMY_DETECT_PATHS,
        TERMY_DETECTED_URL,
        TERMY_DETECTED_PATH,
        TERMY_SEARCH_CASE_SENSITIVE,
        TERMY_SEARCH_CASE_INSENSITIVE,
        TERMY_SEARCH_CASE_SMART,
        TERMY_SEARCH_FORWARD,
        TERMY_SEARCH_BACKWARD,
        TERMY_MOUSE_MODE_NONE,
        TERMY_MOUSE_MODE_X10,
        TERMY_MOUSE_MODE_NORMAL,
        TERMY_MOUSE_MODE_BUTTON_EVENT,
        TERMY_MOUSE_MODE_ANY_EVENT,
        TERMY_MOUSE_ENCODING_X10,
        TERMY_MOUSE_ENCODING_SGR,
        TERMY_MOUSE_ENCODING_URXVT,
        TERMY_MOUSE_ENCODING_UTF8,
        TERMY_MOUSE_ENCODING_SGR_PIXELS,
        TERMY_KITTY_DISAMBIGUATE,
        TERMY_KITTY_REPORT_EVENT_TYPES,
        TERMY_KITTY_REPORT_ALTERNATE_KEYS,
        TERMY_KITTY_REPORT_ALL_KEYS,
        TERMY_KITTY_REPORT_ASSOCIATED_TEXT,
        TERMY_KEY_CHAR,
        TERMY_KEY_ENTER,
        TERMY_KEY_TAB,
        TERMY_KEY_BACKSPACE,
        TERMY_KEY_ESCAPE,
        TERMY_KEY_UP,
        TERMY_KEY_DOWN,
        TERMY_KEY_LEFT,
        TERMY_KEY_RIGHT,
        TERMY_KEY_HOME,
        TERMY_KEY_END,
        TERMY_KEY_PAGE_UP,
        TERMY_KEY_PAGE_DOWN,
        TERMY_KEY_INSERT,
        TERMY_KEY_DELETE,
        TERMY_KEY_CAPS_LOCK,
        TERMY_KEY_SCROLL_LOCK,
        TERMY_KEY_NUM_LOCK,
        TERMY_KEY_PRINT_SCREEN,
        TERMY_KEY_PAUSE,
        TERMY_KEY_MENU,
        TERMY_KEY_F1,
        TERMY_KEY_F35,
        TERMY_KEY_KP_0,
        TERMY_KEY_KP_1,
        TERMY_KEY_KP_2,
        TERMY_KEY_KP_3,
        TERMY_KEY_KP_4,
        TERMY_KEY_KP_5,
        TERMY_KEY_KP_6,
        TERMY_KEY_KP_7,
        TERMY_KEY_KP_8,
        TERMY_KEY_KP_9,
        TERMY_KEY_KP_DECIMAL,
        TERMY_KEY_KP_DIVIDE,
        TERMY_KEY_KP_MULTIPLY,
        TERMY_KEY_KP_SUBTRACT,
        TERMY_KEY_KP_ADD,
        TERMY_KEY_KP_ENTER,
        TERMY_KEY_KP_EQUAL,
        TERMY_KEY_KP_SEPARATOR,
        TERMY_KEY_KP_LEFT,
        TERMY_KEY_KP_RIGHT,
        TERMY_KEY_KP_UP,
        TERMY_KEY_KP_DOWN,
        TERMY_KEY_KP_PAGE_UP,
        TERMY_KEY_KP_PAGE_DOWN,
        TERMY_KEY_KP_HOME,
        TERMY_KEY_KP_END,
        TERMY_KEY_KP_INSERT,
        TERMY_KEY_KP_DELETE,
        TERMY_KEY_KP_BEGIN,
        TERMY_KEY_LEFT_SHIFT,
        TERMY_KEY_LEFT_CONTROL,
        TERMY_KEY_LEFT_ALT,
        TERMY_KEY_LEFT_SUPER,
        TERMY_KEY_RIGHT_SHIFT,
        TERMY_KEY_RIGHT_CONTROL,
        TERMY_KEY_RIGHT_ALT,
        TERMY_KEY_RIGHT_SUPER,
        TERMY_MOD_SHIFT,
        TERMY_MOD_ALT,
        TERMY_MOD_CTRL,
        TERMY_MOD_SUPER,
        TERMY_MOD_CAPS_LOCK,
        TERMY_MOD_NUM_LOCK,
        TERMY_KEY_PRESS,
        TERMY_KEY_REPEAT,
        TERMY_KEY_RELEASE,
        TERMY_MOUSE_PRESS,
        TERMY_MOUSE_RELEASE,
        TERMY_MOUSE_MOTION,
        TERMY_MOUSE_BUTTON_NONE,
        TERMY_MOUSE_BUTTON_LEFT,
        TERMY_MOUSE_BUTTON_MIDDLE,
        TERMY_MOUSE_BUTTON_RIGHT,
        TERMY_MOUSE_BUTTON_WHEEL_UP,
        TERMY_MOUSE_BUTTON_WHEEL_DOWN,
        TERMY_MOUSE_BUTTON_WHEEL_LEFT,
        TERMY_MOUSE_BUTTON_WHEEL_RIGHT,
        TERMY_MOUSE_BUTTON_BACK,
        TERMY_MOUSE_BUTTON_FORWARD,
        TERMY_MOUSE_BUTTON_10,
        TERMY_MOUSE_BUTTON_11,
    ];
    let mut header = Vec::new();
    for line in code().lines() {
        let mut words = line.split_whitespace();
        if words.next() != Some("#define") {
            continue;
        }
        let (Some(name), Some(value), None) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        if !name.starts_with("TERMY_") || name.contains('(') {
            continue;
        }
        let value = match value.strip_prefix("0x") {
            Some(hex) => u64::from_str_radix(hex, 16),
            None => value.parse(),
        };
        header.push((name.to_owned(), value.unwrap_or_else(|_| panic!("{line}"))));
    }
    let rust: Vec<_> = rust.iter().map(|&(n, v)| (n.to_owned(), v)).collect();
    assert_eq!(header, rust);
}

macro_rules! layouts {
    ($($c:literal => $r:ty { $($f:ident),* $(,)? }),* $(,)?) => {
        vec![$(($c, size_of::<$r>(), align_of::<$r>(), vec![$((stringify!($f), offset_of!($r, $f))),*])),*]
    };
}

#[test]
fn layouts_match() {
    let layouts = layouts![
        "termy_result_t" => TermyResult {},
        "termy_cursor_shape_t" => TermyCursorShape {},
        "termy_event_kind_t" => TermyEventKind {},
        "termy_clipboard_read_t" => TermyClipboardRead {},
        "termy_clipboard_policy_t" => TermyClipboardPolicy { read, write },
        "termy_line_size_t" => TermyLineSize {},
        "termy_key_t" => TermyKey {},
        "termy_mods_t" => TermyMods {},
        "termy_key_action_t" => TermyKeyAction {},
        "termy_mouse_action_t" => TermyMouseAction {},
        "termy_mouse_button_t" => TermyMouseButton {},
        "termy_selection_mode_t" => TermySelectionMode {},
        "termy_search_case_t" => TermySearchCase {},
        "termy_search_direction_t" => TermySearchDirection {},
        "termy_progress_state_t" => TermyProgressState {},
        "termy_color_scheme_t" => TermyColorScheme {},
        "termy_color_key_t" => TermyColorKey {},
        "termy_urgency_t" => TermyUrgency {},
        "termy_occasion_t" => TermyOccasion {},
        "termy_status_state_t" => TermyStatusState {},
        "termy_blocked_kind_t" => TermyBlockedKind {},
        "termy_wake_fn" => TermyWakeFn {},
        "termy_terminal_fn" => TermyTerminalFn {},
        "termy_output_fn" => TermyOutputFn {},
        "termy_rgb_t" => TermyRgb { r, g, b },
        "termy_config_warning_t" => TermyConfigWarning { line, col, message, message_len },
        "termy_font_config_t" => TermyFontConfig { family, family_len, size, line_height },
        "termy_window_config_t" => TermyWindowConfig { padding_x, padding_y, opacity },
        "termy_cursor_config_t" => TermyCursorConfig { shape, blink },
        "termy_links_config_t" => TermyLinksConfig { detect, open_modifier, use_editor, editor, editor_len },
        "termy_shell_config_t" => TermyShellConfig { program, program_len, args_len, env_len },
        "termy_theme_t" => TermyTheme { foreground, background, cursor, selection, palette },
        "termy_cursor_t" => TermyCursor { x, y, shape, visible, blinking },
        "termy_event_t" => TermyEvent { kind, selection, cols, rows, data, len },
        "termy_cell_t" => TermyCell { content, style, flags },
        "termy_row_t" => TermyRow { cells, len, cols, wrapped, line_size },
        "termy_color_t" => TermyColor { tag, index, rgb },
        "termy_style_t" => TermyStyle { attrs, underline, fg, bg, underline_color },
        "termy_run_t" => TermyRun { col, width, style, text_offset, text_len },
        "termy_palette_t" => TermyPalette { colors, foreground, background, cursor, has_cursor },
        "termy_point_t" => TermyPoint { line, col },
        "termy_detected_t" => TermyDetected { start, end, kind, line, column },
        "termy_match_t" => TermyMatch { start, end },
        "termy_input_modes_t" => TermyInputModes {
            app_cursor, app_keypad, bracketed_paste, focus_events, alt_screen, newline, mouse,
            mouse_encoding, kitty_flags, alternate_scroll, mouse_shift, cell_width, cell_height,
            alt_no_escape, app_escape, modify_other_keys, format_other_keys, paste_events,
            backarrow_bs,
        },
        "termy_key_event_t" => TermyKeyEvent {
            key, codepoint, shifted_codepoint, base_layout_codepoint, mods, action, text, text_len,
        },
        "termy_mouse_event_t" => TermyMouseEvent {
            action, button, mods, col, row, has_pixel, pixel_x, pixel_y,
        },
        "termy_mouse_tracker_t" => TermyMouseTracker { valid, x, y },
        "termy_session_options_t" => TermySessionOptions {
            cols, rows, program, args, args_len, env, env_len, cwd,
        },
        "termy_exit_status_t" => TermyExitStatus { exited, code, signal },
        "termy_str_t" => TermyStr { ptr, len },
        "termy_context_t" => TermyContext {
            id, kind, user, hostname, cwd, cmdline, target_user, target_host, name,
        },
        "termy_clipboard_location_t" => TermyClipboardLocation {},
        "termy_clipboard_error_t" => TermyClipboardError {},
        "termy_clipboard_item_t" => TermyClipboardItem { mime, data, len },
        "termy_clipboard_write_t" => TermyClipboardWrite {
            location, item_count, alias_count, password, name,
        },
        "termy_clipboard_mime_read_t" => TermyClipboardMimeRead {
            location, list_types, ask, mimes, password, name,
        },
        "termy_desktop_notification_t" => TermyDesktopNotification {
            id, title, body, app_name, types, icon_names, icon_id, buttons, sound, urgency, occasion,
            expires_ms, focus, report, report_close,
        },
        "termy_window_op_kind_t" => TermyWindowOpKind {},
        "termy_window_op_t" => TermyWindowOp { kind, x, y },
        "termy_window_state_t" => TermyWindowState {
            iconified, has_position, x, y, screen_width, screen_height,
        },
        "termy_security_policy_t" => TermySecurityPolicy {
            allow_title_report, allow_udk, allow_font_change, allow_log_file,
        },
        "termy_font_request_kind_t" => TermyFontRequestKind {},
        "termy_font_request_t" => TermyFontRequest { kind, size, steps },
        "termy_shell_marks_t" => TermyShellMarks {},
        "termy_command_t" => TermyCommand { prompt, output_start, output_end, finished, exit_status },
        "termy_placement_t" => TermyPlacement {
            image, id, placement, x, y, cols, rows, dest, src, z,
        },
        "termy_image_t" => TermyImage { id, width, height, rgba, len, version },
        "termy_status_record_t" => TermyStatusRecord {
            id, id_len, state, kind, progress, app, app_len, title, title_len, msg, msg_len,
            indicator, title_color,
        },
    ];

    let structs: BTreeSet<_> = code()
        .split("typedef struct ")
        .skip(1)
        .filter_map(|s| s.split_once('{').map(|(name, _)| name.trim().to_owned()))
        .collect();
    let checked: BTreeSet<_> = layouts
        .iter()
        .filter(|l| !l.3.is_empty())
        .map(|l| l.0.to_owned())
        .collect();
    assert_eq!(
        structs, checked,
        "every struct in termy.h needs a layout check"
    );

    let mut c = String::from(
        "#include <stddef.h>\n#include <stdio.h>\n#include \"termy.h\"\nint main(void) {\n",
    );
    let mut want = String::new();
    for (name, size, align, fields) in &layouts {
        writeln!(
            c,
            "  printf(\"%s %zu %zu\\n\", \"{name}\", sizeof({name}), _Alignof({name}));"
        )
        .unwrap();
        writeln!(want, "{name} {size} {align}").unwrap();
        for (field, offset) in fields {
            writeln!(
                c,
                "  printf(\"%s.%s %zu\\n\", \"{name}\", \"{field}\", offsetof({name}, {field}));"
            )
            .unwrap();
            writeln!(want, "{name}.{field} {offset}").unwrap();
        }
    }
    c.push_str("  return 0;\n}\n");
    let dir = scratch("header-layout");
    let src = dir.join("layout.c");
    std::fs::write(&src, c).unwrap();
    let exe = dir.join("layout");
    compile("cc", "-std=c11", &[&src], &exe, true);
    assert_eq!(run(&exe), want);
}

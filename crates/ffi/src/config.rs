//! The config handle: loading, warnings and read-only accessors.

use std::ffi::c_char;
use std::path::Path;

use termy_engine::config::{FileOpener, OpenModifier};
use termy_engine::{Config, ConfigError, ConfigWarning};

use crate::abi::{
    Error, TERMY_ERR_IO, TERMY_ERR_PARSE, TermyResult, as_ref, c_str, call, copy_out, query, utf8,
    write, write_str,
};
use crate::detect::{TERMY_DETECT_PATHS, TERMY_DETECT_URLS};
use crate::input::{TERMY_MOD_ALT, TERMY_MOD_CTRL, TERMY_MOD_SUPER, TermyMods};
use crate::palette::TermyRgb;
use crate::terminal::TermyCursorShape;

/// What a `termy_config_t *` points to. Immutable once created.
pub struct TermyConfig {
    pub(crate) config: Config,
    warnings: Vec<ConfigWarning>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyConfigWarning {
    pub line: u32,
    pub col: u32,
    pub message: *const c_char,
    pub message_len: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyFontConfig {
    pub family: *const c_char,
    pub family_len: usize,
    pub size: f32,
    pub line_height: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyWindowConfig {
    pub padding_x: u16,
    pub padding_y: u16,
    pub opacity: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyCursorConfig {
    pub shape: TermyCursorShape,
    pub blink: bool,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyLinksConfig {
    pub detect: u32,
    pub open_modifier: TermyMods,
    pub use_editor: bool,
    pub editor: *const c_char,
    pub editor_len: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyShellConfig {
    pub program: *const c_char,
    pub program_len: usize,
    pub args_len: usize,
    pub env_len: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyTheme {
    pub foreground: TermyRgb,
    pub background: TermyRgb,
    pub cursor: TermyRgb,
    pub selection: TermyRgb,
    pub palette: [TermyRgb; 16],
}

fn publish(
    config: Config,
    warnings: Vec<ConfigWarning>,
    out: *mut *mut TermyConfig,
) -> Result<(), Error> {
    let handle = Box::into_raw(Box::new(TermyConfig { config, warnings }));
    // SAFETY: checked non-null by the caller before loading, so the handle cannot leak here.
    unsafe { out.write(handle) };
    Ok(())
}

fn check_out(out: *mut *mut TermyConfig) -> Result<(), Error> {
    if out.is_null() {
        return Err(Error::NULL);
    }
    // SAFETY: non-null; the header requires it writable. Failures leave NULL behind.
    unsafe { out.write(std::ptr::null_mut()) };
    Ok(())
}

fn loaded(
    result: Result<(Config, Vec<ConfigWarning>), ConfigError>,
    out: *mut *mut TermyConfig,
) -> Result<(), Error> {
    match result {
        Ok((config, warnings)) => publish(config, warnings, out),
        Err(e @ ConfigError::Io(_)) => Err(Error::msg(TERMY_ERR_IO, e.to_string())),
        Err(e @ ConfigError::Parse(_)) => Err(Error::msg(TERMY_ERR_PARSE, e.to_string())),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_new_default(out: *mut *mut TermyConfig) -> TermyResult {
    call(|| {
        check_out(out)?;
        publish(Config::default(), Vec::new(), out)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_load(out: *mut *mut TermyConfig) -> TermyResult {
    call(|| {
        check_out(out)?;
        let (config, warnings) = Config::load();
        publish(config, warnings, out)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_load_file(
    path: *const c_char,
    out: *mut *mut TermyConfig,
) -> TermyResult {
    call(|| {
        check_out(out)?;
        let path = unsafe { c_str(path) }?;
        loaded(Config::from_path(Path::new(path)), out)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_parse(
    src: *const c_char,
    len: usize,
    out: *mut *mut TermyConfig,
) -> TermyResult {
    call(|| {
        check_out(out)?;
        let src = unsafe { utf8(src, len) }?;
        loaded(Config::from_toml_str(src), out)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_free(config: *mut TermyConfig) {
    if !config.is_null() {
        // SAFETY: `config` came from a `termy_config_*` constructor and is freed once.
        drop(unsafe { Box::from_raw(config) });
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_default_path(
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let path = Config::default_path().ok_or(Error::NOT_FOUND)?;
        unsafe { copy_out(path.as_os_str().as_encoded_bytes(), buf, cap, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_warning_count(config: *const TermyConfig) -> usize {
    query(0, || Some(unsafe { config.as_ref() }?.warnings.len()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_warning(
    config: *const TermyConfig,
    index: usize,
    out: *mut TermyConfigWarning,
) -> TermyResult {
    call(|| {
        let c = unsafe { as_ref(config) }?;
        let w = c.warnings.get(index).ok_or(Error::NOT_FOUND)?;
        let (line, col) = w.pos.map_or((0, 0), |p| (p.line, p.col));
        let warning = TermyConfigWarning {
            line,
            col,
            message: w.message.as_ptr().cast(),
            message_len: w.message.len(),
        };
        unsafe { write(out, warning) }
    })
}

pub(crate) unsafe fn config<'a>(c: *const TermyConfig) -> Result<&'a Config, Error> {
    Ok(&unsafe { as_ref(c) }?.config)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_font(
    c: *const TermyConfig,
    out: *mut TermyFontConfig,
) -> TermyResult {
    call(|| {
        let font = &unsafe { config(c) }?.font;
        let value = TermyFontConfig {
            family: font.family.as_ptr().cast(),
            family_len: font.family.len(),
            size: font.size,
            line_height: font.line_height,
        };
        unsafe { write(out, value) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_window(
    c: *const TermyConfig,
    out: *mut TermyWindowConfig,
) -> TermyResult {
    call(|| {
        let window = &unsafe { config(c) }?.window;
        let value = TermyWindowConfig {
            padding_x: window.padding.x,
            padding_y: window.padding.y,
            opacity: window.opacity,
        };
        unsafe { write(out, value) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_cursor(
    c: *const TermyConfig,
    out: *mut TermyCursorConfig,
) -> TermyResult {
    call(|| {
        let cursor = &unsafe { config(c) }?.cursor;
        let value = TermyCursorConfig {
            shape: crate::terminal::shape(cursor.shape),
            blink: cursor.blink,
        };
        unsafe { write(out, value) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_links(
    c: *const TermyConfig,
    out: *mut TermyLinksConfig,
) -> TermyResult {
    call(|| {
        let links = &unsafe { config(c) }?.links;
        let value = TermyLinksConfig {
            detect: if links.detect_urls {
                TERMY_DETECT_URLS
            } else {
                0
            } | if links.detect_paths {
                TERMY_DETECT_PATHS
            } else {
                0
            },
            open_modifier: match links.open_modifier {
                OpenModifier::Cmd => TERMY_MOD_SUPER,
                OpenModifier::Ctrl => TERMY_MOD_CTRL,
                OpenModifier::Alt => TERMY_MOD_ALT,
            },
            use_editor: links.file_opener == FileOpener::Editor,
            editor: links.editor.as_ptr().cast(),
            editor_len: links.editor.len(),
        };
        unsafe { write(out, value) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_scrollback_lines(c: *const TermyConfig) -> usize {
    query(0, || Some(unsafe { config(c) }.ok()?.scrollback.lines))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_clipboard(
    c: *const TermyConfig,
    out: *mut crate::terminal::TermyClipboardPolicy,
) -> TermyResult {
    call(|| {
        let policy = unsafe { config(c) }?.clipboard;
        unsafe { write(out, policy.into()) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_shell(
    c: *const TermyConfig,
    out: *mut TermyShellConfig,
) -> TermyResult {
    call(|| {
        let shell = &unsafe { config(c) }?.shell;
        let (program, program_len) = shell
            .program
            .as_deref()
            .map_or((std::ptr::null(), 0), |p| (p.as_ptr().cast(), p.len()));
        let value = TermyShellConfig {
            program,
            program_len,
            args_len: shell.args.len(),
            env_len: shell.env.len(),
        };
        unsafe { write(out, value) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_shell_arg(
    c: *const TermyConfig,
    index: usize,
    ptr: *mut *const c_char,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let arg = unsafe { config(c) }?
            .shell
            .args
            .get(index)
            .ok_or(Error::NOT_FOUND)?;
        unsafe { write_str(Some(arg), ptr, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_shell_env(
    c: *const TermyConfig,
    index: usize,
    key: *mut *const c_char,
    key_len: *mut usize,
    value: *mut *const c_char,
    value_len: *mut usize,
) -> TermyResult {
    call(|| {
        let (k, v) = unsafe { config(c) }?
            .shell
            .env
            .get(index)
            .ok_or(Error::NOT_FOUND)?;
        unsafe { write_str(Some(k), key, key_len) }?;
        unsafe { write_str(Some(v), value, value_len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_config_theme(
    c: *const TermyConfig,
    out: *mut TermyTheme,
) -> TermyResult {
    call(|| {
        let theme = &unsafe { config(c) }?.theme;
        let value = TermyTheme {
            foreground: theme.foreground.into(),
            background: theme.background.into(),
            cursor: theme.cursor.into(),
            selection: theme.selection.into(),
            palette: theme.palette.map(TermyRgb::from),
        };
        unsafe { write(out, value) }
    })
}

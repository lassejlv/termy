//! Config entry points, called the way C would call them.

use std::ffi::CStr;
use std::ptr::{null, null_mut};

use termy::*;

fn parse(src: &str) -> Result<*mut TermyConfig, (TermyResult, String)> {
    let mut c = null_mut();
    match unsafe { termy_config_parse(src.as_ptr().cast(), src.len(), &mut c) } {
        TERMY_OK => Ok(c),
        rc => {
            assert!(c.is_null());
            let msg = unsafe { CStr::from_ptr(termy_last_error_message()) };
            Err((rc, msg.to_str().unwrap().to_owned()))
        }
    }
}

unsafe fn str_of<'a>(p: *const std::ffi::c_char, len: usize) -> &'a str {
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(p.cast(), len) }).unwrap()
}

#[test]
fn defaults() {
    let mut c = null_mut();
    unsafe {
        assert_eq!(termy_config_new_default(&mut c), TERMY_OK);
        let mut font = TermyFontConfig {
            family: null(),
            family_len: 0,
            size: 0.0,
            line_height: 0.0,
        };
        assert_eq!(termy_config_font(c, &mut font), TERMY_OK);
        assert_eq!(
            str_of(font.family, font.family_len),
            termy_engine::config::DEFAULT_FONT_FAMILY
        );
        assert_eq!((font.size, font.line_height), (14.0, 1.4));
        let mut w = TermyWindowConfig {
            padding_x: 0,
            padding_y: 0,
            opacity: 0.0,
        };
        assert_eq!(termy_config_window(c, &mut w), TERMY_OK);
        assert_eq!((w.padding_x, w.padding_y, w.opacity), (12, 8, 1.0));
        let mut cur = TermyCursorConfig {
            shape: 9,
            blink: false,
        };
        assert_eq!(termy_config_cursor(c, &mut cur), TERMY_OK);
        assert_eq!((cur.shape, cur.blink), (TERMY_CURSOR_BLOCK, true));
        assert_eq!(termy_config_scrollback_lines(c), 10_000);
        let mut sh = TermyShellConfig {
            program: c"x".as_ptr(),
            program_len: 1,
            args_len: 9,
            env_len: 9,
        };
        assert_eq!(termy_config_shell(c, &mut sh), TERMY_OK);
        assert!(sh.program.is_null());
        assert_eq!((sh.program_len, sh.args_len, sh.env_len), (0, 0, 0));
        let mut links = std::mem::zeroed::<TermyLinksConfig>();
        assert_eq!(termy_config_links(c, &mut links), TERMY_OK);
        assert_eq!(links.detect, TERMY_DETECT_URLS | TERMY_DETECT_PATHS);
        let modifier = if cfg!(target_os = "macos") {
            TERMY_MOD_SUPER
        } else {
            TERMY_MOD_CTRL
        };
        assert_eq!(links.open_modifier, modifier);
        assert!(!links.use_editor && links.editor_len == 0);
        let mut theme = std::mem::zeroed::<TermyTheme>();
        assert_eq!(termy_config_theme(c, &mut theme), TERMY_OK);
        assert_eq!(
            theme.background,
            TermyRgb {
                r: 0x0b,
                g: 0x10,
                b: 0x20
            }
        );
        assert_eq!(
            theme.palette[1],
            TermyRgb {
                r: 0xf1,
                g: 0xb8,
                b: 0xc5
            }
        );
        assert_eq!(termy_config_warning_count(c), 0);
        termy_config_free(c);
        termy_config_free(null_mut());
    }
}

#[test]
fn parse_values_and_warnings() {
    let src = "[font]\nsize = 16\nbogus = 1\n[cursor]\nstyle = \"bar\"\n\
               [shell]\nprogram = \"/bin/zsh\"\nargs = [\"-l\", \"-i\"]\nenv = { EDITOR = \"nvim\" }\n\
               [links]\ndetect_urls = false\nopen_modifier = \"alt\"\nfile_opener = \"editor\"\neditor = \"hx {path}\"\n";
    let c = parse(src).unwrap();
    unsafe {
        assert_eq!(termy_config_warning_count(c), 1);
        let mut w = TermyConfigWarning {
            line: 0,
            col: 0,
            message: null(),
            message_len: 0,
        };
        assert_eq!(termy_config_warning(c, 0, &mut w), TERMY_OK);
        assert_eq!((w.line, w.col), (3, 1));
        assert!(str_of(w.message, w.message_len).contains("font.bogus"));
        assert_eq!(termy_config_warning(c, 1, &mut w), TERMY_ERR_NOT_FOUND);

        let mut cur = TermyCursorConfig {
            shape: 0,
            blink: false,
        };
        assert_eq!(termy_config_cursor(c, &mut cur), TERMY_OK);
        assert_eq!(cur.shape, TERMY_CURSOR_BAR);

        let mut links = std::mem::zeroed::<TermyLinksConfig>();
        assert_eq!(termy_config_links(c, &mut links), TERMY_OK);
        assert_eq!(
            (links.detect, links.open_modifier, links.use_editor),
            (TERMY_DETECT_PATHS, TERMY_MOD_ALT, true)
        );
        assert_eq!(str_of(links.editor, links.editor_len), "hx {path}");

        let mut sh = std::mem::zeroed::<TermyShellConfig>();
        assert_eq!(termy_config_shell(c, &mut sh), TERMY_OK);
        assert_eq!(str_of(sh.program, sh.program_len), "/bin/zsh");
        assert_eq!((sh.args_len, sh.env_len), (2, 1));
        let (mut p, mut l) = (null(), 0);
        assert_eq!(termy_config_shell_arg(c, 1, &mut p, &mut l), TERMY_OK);
        assert_eq!(str_of(p, l), "-i");
        assert_eq!(
            termy_config_shell_arg(c, 2, &mut p, &mut l),
            TERMY_ERR_NOT_FOUND
        );
        assert_eq!(
            termy_config_shell_arg(c, 0, null_mut(), &mut l),
            TERMY_ERR_NULL
        );
        let (mut k, mut kl, mut v, mut vl) = (null(), 0, null(), 0);
        assert_eq!(
            termy_config_shell_env(c, 0, &mut k, &mut kl, &mut v, &mut vl),
            TERMY_OK
        );
        assert_eq!((str_of(k, kl), str_of(v, vl)), ("EDITOR", "nvim"));
        assert_eq!(
            termy_config_shell_env(c, 1, &mut k, &mut kl, &mut v, &mut vl),
            TERMY_ERR_NOT_FOUND
        );
        termy_config_free(c);
    }
}

#[test]
fn syntax_errors_and_bad_input() {
    let (rc, msg) = parse("[font\n").unwrap_err();
    assert_eq!(rc, TERMY_ERR_PARSE);
    assert!(msg.starts_with("invalid config at 1:"), "{msg}");
    let mut c = null_mut();
    unsafe {
        assert_eq!(
            termy_config_parse(c"\xff".as_ptr(), 1, &mut c),
            TERMY_ERR_INVALID
        );
        assert_eq!(termy_config_parse(null(), 1, &mut c), TERMY_ERR_NULL);
        assert_eq!(
            termy_config_parse(c"".as_ptr(), 0, null_mut()),
            TERMY_ERR_NULL
        );
        assert_eq!(termy_config_new_default(null_mut()), TERMY_ERR_NULL);
        assert_eq!(termy_config_load(null_mut()), TERMY_ERR_NULL);
        assert_eq!(termy_config_load_file(null(), &mut c), TERMY_ERR_NULL);
        assert!(c.is_null());
        let mut x = std::mem::zeroed::<TermyFontConfig>();
        assert_eq!(termy_config_font(null(), &mut x), TERMY_ERR_NULL);
        assert_eq!(termy_config_scrollback_lines(null()), 0);
        assert_eq!(termy_config_warning_count(null()), 0);
        let mut w = std::mem::zeroed::<TermyWindowConfig>();
        assert_eq!(termy_config_window(null(), &mut w), TERMY_ERR_NULL);
        let mut t = std::mem::zeroed::<TermyTheme>();
        assert_eq!(termy_config_theme(null(), &mut t), TERMY_ERR_NULL);
    }
}

#[test]
fn load_file_and_default_path() {
    let dir = std::env::temp_dir().join(format!("termy-ffi-config-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.toml");
    std::fs::write(&path, "[scrollback]\nlines = 42\n").unwrap();
    let cpath = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
    let mut c = null_mut();
    unsafe {
        assert_eq!(termy_config_load_file(cpath.as_ptr(), &mut c), TERMY_OK);
        assert_eq!(termy_config_scrollback_lines(c), 42);
        termy_config_free(c);
        let missing = std::ffi::CString::new(dir.join("nope.toml").to_str().unwrap()).unwrap();
        assert_eq!(
            termy_config_load_file(missing.as_ptr(), &mut c),
            TERMY_ERR_IO
        );
        let msg = CStr::from_ptr(termy_last_error_message()).to_str().unwrap();
        assert!(msg.starts_with("cannot read config"), "{msg}");

        assert_eq!(termy_config_load(&mut c), TERMY_OK);
        assert!(!c.is_null());
        termy_config_free(c);

        let mut len = 0;
        match termy_config_default_path(null_mut(), 0, &mut len) {
            TERMY_ERR_NOT_FOUND => {}
            rc => {
                assert_eq!(rc, TERMY_ERR_BUFFER_TOO_SMALL);
                let mut buf = vec![0u8; len];
                assert_eq!(
                    termy_config_default_path(buf.as_mut_ptr(), len, &mut len),
                    TERMY_OK
                );
                assert!(buf.ends_with(b"termy/config.toml"));
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

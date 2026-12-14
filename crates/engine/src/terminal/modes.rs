//! ANSI and DEC private modes (SM/RM, DECSET/DECRST, DECRQM).

use super::{Margins, Terminal};

/// Mouse tracking protocol (DECSET 9/1000/1001/1002/1003), stored as its mode number.
pub(super) type MouseTracking = u16;
/// Mouse report encoding (DECSET 1005/1006/1015/1016), 0 for the X10 default.
pub(super) type MouseFormat = u16;

#[derive(Clone, Copy, Debug)]
pub(super) struct Modes {
    /// IRM (4).
    pub insert: bool,
    /// LNM (20): LF also returns the carriage.
    pub newline: bool,
    /// DECCKM (1).
    pub app_cursor: bool,
    /// DECSCNM (5).
    pub reverse_video: bool,
    /// DECOM (6).
    pub origin: bool,
    /// DECAWM (7).
    pub autowrap: bool,
    /// DECTCEM (25).
    pub cursor_visible: bool,
    /// DECKPAM / DECNKM (66).
    pub app_keypad: bool,
    /// DECLRMM (69).
    pub left_right_margins: bool,
    /// Programs may resize the screen (40, xterm's "allow 80/132 columns").
    pub allow_resize: bool,
    pub mouse_tracking: MouseTracking,
    pub mouse_format: MouseFormat,
    /// 1004.
    pub focus_events: bool,
    /// 2004.
    pub bracketed_paste: bool,
    /// 2026.
    pub sync_output: bool,
    /// 46 (XTLOGGING): output is being logged, as far as the embedder was told.
    pub logging: bool,
    /// 5522: pastes are announced as OSC 5522 type listings.
    pub paste_events: bool,
    /// S8C1T: replies use 8-bit C1 introducers.
    pub c1_8bit: bool,
    /// DECSACE 2: DECCARA / DECRARA work on rectangles, not streams.
    pub rect_extent: bool,
    /// XTCHECKSUM bits for DECRQCRA.
    pub checksum: u8,
    /// XTSMTITLE 0 / 1: titles are set / queried in hex.
    pub title_set_hex: bool,
    pub title_query_hex: bool,
    /// DECBKM (67): the backarrow key sends BS, not DEL.
    pub backarrow_bs: bool,
    /// DECNCSM (95): DECCOLM doesn't clear the screen.
    pub keep_screen_on_columns: bool,
    /// Reverse wraparound (45): BS and CUB continue on the line above when it wrapped.
    pub reverse_wrap: bool,
    /// Extended reverse wraparound (1045): across any line, and from the top to the bottom.
    pub reverse_wrap_extended: bool,
    /// DECSCL conformance level, 61-65.
    pub level: u8,
    /// 1007: the wheel sends cursor keys on the alternate screen.
    pub alternate_scroll: bool,
    /// XTSHIFTESCAPE: the application wants Shift+mouse reported.
    pub mouse_shift: bool,
    /// 1036 metaSendsEscape.
    pub meta_escape: bool,
    /// 1039 altSendsEscape.
    pub alt_escape: bool,
    /// 7727 application escape key (mintty).
    pub app_escape: bool,
    /// XTMODKEYS modifyOtherKeys (0-2).
    pub modify_other_keys: u8,
    /// XTFMTKEYS formatOtherKeys.
    pub format_other_keys: bool,
    /// 2031: report color scheme changes.
    pub color_scheme_updates: bool,
    /// 2048: report size changes in band.
    pub in_band_resize: bool,
    /// DECSDM (80): sixel images go to the top-left corner and leave the cursor alone.
    pub sixel_display: bool,
    /// 8452: the cursor ends right of a sixel image instead of below its first column.
    pub sixel_right: bool,
    /// DECANM reset: VT52 compatibility mode.
    pub vt52: bool,
    /// VT52 `ESC Y`: waiting for the row (`None` inside) or the column.
    pub vt52_address: Option<Option<u16>>,
}

checkpoint!(Modes {
    insert,
    newline,
    app_cursor,
    reverse_video,
    origin,
    autowrap,
    cursor_visible,
    app_keypad,
    left_right_margins,
    allow_resize,
    mouse_tracking,
    mouse_format,
    focus_events,
    bracketed_paste,
    sync_output,
    logging,
    paste_events,
    c1_8bit,
    rect_extent,
    checksum,
    title_set_hex,
    title_query_hex,
    backarrow_bs,
    keep_screen_on_columns,
    reverse_wrap,
    reverse_wrap_extended,
    level,
    alternate_scroll,
    mouse_shift,
    meta_escape,
    alt_escape,
    app_escape,
    modify_other_keys,
    format_other_keys,
    color_scheme_updates,
    in_band_resize,
    sixel_display,
    sixel_right,
    vt52,
    vt52_address
});

impl Default for Modes {
    fn default() -> Self {
        Modes {
            insert: false,
            newline: false,
            app_cursor: false,
            reverse_video: false,
            origin: false,
            autowrap: true,
            cursor_visible: true,
            app_keypad: false,
            left_right_margins: false,
            allow_resize: false,
            mouse_tracking: 0,
            mouse_format: 0,
            alternate_scroll: true,
            mouse_shift: false,
            meta_escape: false,
            alt_escape: true,
            app_escape: false,
            modify_other_keys: 0,
            format_other_keys: false,
            color_scheme_updates: false,
            in_band_resize: false,
            focus_events: false,
            bracketed_paste: false,
            sync_output: false,
            sixel_display: false,
            sixel_right: false,
            logging: false,
            paste_events: false,
            c1_8bit: false,
            rect_extent: false,
            checksum: 0,
            title_set_hex: false,
            title_query_hex: false,
            backarrow_bs: false,
            keep_screen_on_columns: false,
            reverse_wrap: false,
            reverse_wrap_extended: false,
            level: 62,
            vt52: false,
            vt52_address: None,
        }
    }
}

impl Modes {
    /// The modes DECSTR resets.
    pub fn soft_reset(&mut self) {
        let d = Modes::default();
        self.insert = d.insert;
        self.origin = d.origin;
        self.autowrap = d.autowrap;
        self.cursor_visible = d.cursor_visible;
        self.app_cursor = d.app_cursor;
        self.app_keypad = d.app_keypad;
        self.left_right_margins = d.left_right_margins;
        self.reverse_wrap = d.reverse_wrap;
        self.reverse_wrap_extended = d.reverse_wrap_extended;
    }
}

/// DECRQM answers.
const NOT_RECOGNIZED: u8 = 0;
const SET: u8 = 1;
const RESET: u8 = 2;
const PERMANENTLY_SET: u8 = 3;
const PERMANENTLY_RESET: u8 = 4;

fn state(on: bool) -> u8 {
    if on { SET } else { RESET }
}

impl Terminal {
    pub(super) fn set_ansi_mode(&mut self, mode: u16, on: bool) {
        match mode {
            4 => self.modes.insert = on,
            // BDSM: implicit (set) or explicit (reset) BiDi.
            8 => {
                self.bidi.explicit = !on;
                self.bidi_mode_changed();
            }
            20 => self.modes.newline = on,
            _ => {}
        }
    }

    pub(super) fn set_dec_mode(&mut self, mode: u16, on: bool) {
        match mode {
            1 => self.modes.app_cursor = on,
            2 => self.modes.vt52 = !on,
            3 => self.set_column_mode(on),
            5 => {
                if self.modes.reverse_video != on {
                    self.modes.reverse_video = on;
                    self.damage.mark_all();
                }
            }
            6 => {
                self.modes.origin = on;
                self.goto(0, 0);
            }
            7 => self.modes.autowrap = on,
            12 => self.cursor_blink = on,
            25 => self.modes.cursor_visible = on,
            40 => self.modes.allow_resize = on,
            46 => self.set_logging(on),
            45 => self.modes.reverse_wrap = on,
            1045 => self.modes.reverse_wrap_extended = on,
            67 => self.modes.backarrow_bs = on,
            95 => self.modes.keep_screen_on_columns = on,
            9 | 1000..=1003 => {
                self.modes.mouse_tracking = if on { mode } else { 0 };
                self.end_highlight();
                if on {
                    self.locator.off();
                }
            }
            1005 | 1006 | 1015 | 1016 => self.modes.mouse_format = if on { mode } else { 0 },
            1004 => self.modes.focus_events = on,
            1007 => self.modes.alternate_scroll = on,
            1036 => self.modes.meta_escape = on,
            1039 => self.modes.alt_escape = on,
            7727 => self.modes.app_escape = on,
            2031 => self.modes.color_scheme_updates = on,
            2048 => {
                self.modes.in_band_resize = on;
                if on {
                    self.report_size();
                }
            }
            47 | 1047 => {
                if on {
                    self.enter_alt_screen(false);
                } else {
                    self.exit_alt_screen(mode == 1047);
                }
            }
            66 => self.modes.app_keypad = on,
            69 => {
                self.modes.left_right_margins = on;
                if !on {
                    let full = Margins::full(self.cols(), self.rows());
                    self.margins.left = full.left;
                    self.margins.right = full.right;
                }
            }
            1048 => {
                if on {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            1049 => {
                if on {
                    self.save_cursor();
                    self.enter_alt_screen(true);
                } else if self.alt_active {
                    self.exit_alt_screen(true);
                    self.restore_cursor();
                }
            }
            2004 => self.modes.bracketed_paste = on,
            2026 => {
                self.modes.sync_output = on;
                if on {
                    self.begin_sync();
                }
            }
            80 => self.modes.sixel_display = on,
            8452 => self.modes.sixel_right = on,
            5522 => self.modes.paste_events = on,
            2500 => {
                self.bidi.mirror_boxes = on;
                self.bidi_mode_changed();
            }
            2501 => {
                self.bidi.autodetect = on;
                self.bidi_mode_changed();
            }
            _ => {}
        }
    }

    pub(super) fn report_ansi_mode(&mut self, mode: u16) {
        let value = match mode {
            // KAM: the keyboard is never locked; SRM: no local echo.
            2 => PERMANENTLY_RESET,
            4 => state(self.modes.insert),
            8 => state(!self.bidi.explicit),
            12 => PERMANENTLY_SET,
            20 => state(self.modes.newline),
            _ => NOT_RECOGNIZED,
        };
        self.reply(format_args!("\x1b[{mode};{value}$y"));
    }

    pub(super) fn report_dec_mode(&mut self, mode: u16) {
        let value = self.dec_mode_value(mode);
        self.reply(format_args!("\x1b[?{mode};{value}$y"));
    }

    /// DECRQM's answer for DEC private mode `mode`: 1 set, 2 reset, 3 / 4 permanently, 0 not
    /// recognized.
    pub(super) fn dec_mode_value(&self, mode: u16) -> u8 {
        let m = &self.modes;
        match mode {
            1 => state(m.app_cursor),
            2 => state(!m.vt52),
            3 => state(self.cols() == 132),
            5 => state(m.reverse_video),
            6 => state(m.origin),
            7 => state(m.autowrap),
            12 => state(self.cursor_blink),
            25 => state(m.cursor_visible),
            40 => state(m.allow_resize),
            45 => state(m.reverse_wrap),
            1045 => state(m.reverse_wrap_extended),
            67 => state(m.backarrow_bs),
            95 => state(m.keep_screen_on_columns),
            // Autorepeat is the keyboard's; jump scrolling, no Tektronix, no national sets.
            8 => PERMANENTLY_SET,
            4 | 38 | 42 => PERMANENTLY_RESET,
            46 if self.security.allow_log_file => state(m.logging),
            46 => PERMANENTLY_RESET,
            9 | 1000 | 1002 | 1003 => state(m.mouse_tracking == mode),
            1001 => state(m.mouse_tracking == 1001),
            1005 | 1006 | 1015 | 1016 => state(m.mouse_format == mode),
            1004 => state(m.focus_events),
            1007 => state(m.alternate_scroll),
            1036 => state(m.meta_escape),
            1039 => state(m.alt_escape),
            7727 => state(m.app_escape),
            2031 => state(m.color_scheme_updates),
            2048 => state(m.in_band_resize),
            47 | 1047 | 1049 => state(self.alt_active),
            // Saving the cursor is an action, not a latched mode.
            1048 => RESET,
            66 => state(m.app_keypad),
            69 => state(m.left_right_margins),
            2004 => state(m.bracketed_paste),
            2026 => state(m.sync_output),
            2027 => PERMANENTLY_SET,
            80 => state(m.sixel_display),
            8452 => state(m.sixel_right),
            // Every sixel image starts from the default palette.
            1070 => PERMANENTLY_SET,
            5522 => state(m.paste_events),
            2500 => state(self.bidi.mirror_boxes),
            2501 => state(self.bidi.autodetect),
            _ => NOT_RECOGNIZED,
        }
    }
}

impl Terminal {
    /// XTMODKEYS `CSI > Pp ; Pv m`: only modifyOtherKeys (4) is settable; the others are
    /// fixed at the values the encoder follows. A missing `Pv` restores the initial value.
    pub(super) fn set_modify_keys(&mut self, resource: u16, value: Option<u16>) {
        if resource == 4 {
            self.modes.modify_other_keys = value.unwrap_or(0).min(2) as u8;
        }
    }

    /// XTQMODKEYS `CSI ? Pp m`: answers `CSI > Pp ; Pv m`.
    pub(super) fn report_modify_keys(&mut self, resource: u16) {
        if let Some(value) = self.modify_keys(resource) {
            self.reply(format_args!("\x1b[>{resource};{value}m"));
        }
    }

    pub(super) fn modify_keys(&self, resource: u16) -> Option<u8> {
        match resource {
            0 | 3 | 6 | 7 => Some(0),
            1 | 2 => Some(2),
            4 => Some(self.modes.modify_other_keys),
            _ => None,
        }
    }
}

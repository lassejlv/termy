//! The rest of the VT510 and xterm controls a program may use: title modes (XTSMTITLE /
//! XTRMTITLE), pointer mode (XTSMPOINTER), bell volumes (DECSWBV / DECSMBV), DECAC colors,
//! lines per screen (DECSNLS), margin options (XTMARGINS), and the reports DECRQDE,
//! DECRQUPSS, XTQFMTKEYS, XTTITLEPOS and XTQALLOWED / XTQDISALLOWED / XTQALLOWABLE.

use std::borrow::Cow;

use super::Terminal;
use crate::parser::Params;

/// When the mouse pointer hides while the user types (XTSMPOINTER).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PointerMode {
    /// 0: never.
    Never,
    /// 1 (xterm's default): unless the program tracks the mouse.
    #[default]
    UnlessTracking,
    /// 2: always, until the pointer leaves the window.
    Always,
    /// 3: always, also after the pointer leaves and re-enters the window.
    Hidden,
}

/// xterm's runtime feature categories (OSC 60-62) and their subcategories.
const FEATURES: [(&str, &str); 7] = [
    ("allowColorOps", "SetColor,GetColor,GetAnsiColor"),
    ("allowFontOps", "SetFont,GetFont"),
    (
        "allowMouseOps",
        "X10,Locator,VT200Click,VT200Hilite,AnyEvent,ButtonEvent,FocusEvent,Extended,SGR,\
         URXVT,AlternateScroll",
    ),
    ("allowPasteControls", "C0,DEL,STTY"),
    ("allowTcapOps", "SetTcap,GetTcap"),
    ("allowTitleOps", ""),
    (
        "allowWindowOps",
        "RestoreWin,MinimizeWin,SetWinPosition,SetWinSizePixels,RaiseWin,LowerWin,RefreshWin,\
         SetWinSizeChars,MaximizeWin,FullscreenWin,GetWinState,GetWinPosition,GetWinSizePixels,\
         GetScreenSizePixels,GetCharSizePixels,GetWinSizeChars,GetScreenSizeChars,GetIconTitle,\
         GetWinTitle,PushTitle,PopTitle,SetWinLines,SetXprop,GetSelection,SetSelection",
    ),
];

impl Terminal {
    /// XTSMTITLE `CSI > Pm t` (`on`) / XTRMTITLE `CSI > Pm T`: 0 titles are set in hex,
    /// 1 queried in hex; 2 and 3 (UTF-8) always hold. No parameters restore the defaults.
    pub(super) fn title_modes(&mut self, params: &Params, on: bool) {
        if params.is_empty() {
            self.modes.title_set_hex = false;
            self.modes.title_query_hex = false;
        }
        for group in params.iter() {
            match group[0] {
                0 => self.modes.title_set_hex = on,
                1 => self.modes.title_query_hex = on,
                _ => {}
            }
        }
    }

    /// A title as a program sent it: decoded from hex after XTSMTITLE 0, up to the first
    /// byte that isn't a hex pair.
    pub(super) fn title_text<'a>(&self, raw: &'a [u8]) -> Cow<'a, [u8]> {
        if !self.modes.title_set_hex {
            return Cow::Borrowed(raw);
        }
        let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
        let pairs = raw.chunks(2);
        Cow::Owned(
            pairs
                .map_while(|p| Some(digit(p[0])? << 4 | digit(*p.get(1)?)?))
                .collect(),
        )
    }

    /// A title for XTWINOPS 20/21: hex after XTSMTITLE 1.
    pub(super) fn title_report(&self, text: &str) -> String {
        if !self.modes.title_query_hex {
            return text.to_owned();
        }
        text.bytes().map(|b| format!("{b:02X}")).collect()
    }

    /// XTSMPOINTER `CSI > Ps p`.
    pub(super) fn set_pointer_mode(&mut self, ps: u16) {
        self.pointer_mode = match ps {
            0 => PointerMode::Never,
            2 => PointerMode::Always,
            3 => PointerMode::Hidden,
            _ => PointerMode::UnlessTracking,
        };
    }

    /// When to hide the mouse pointer while the user types (XTSMPOINTER).
    pub fn pointer_mode(&self) -> PointerMode {
        self.pointer_mode
    }

    /// DECSWBV `CSI Ps SP t` (`margin` false) and DECSMBV `CSI Ps SP u`: 1 is off, 2-4 low,
    /// 5-8 high; 0 is off for the warning bell and high for the margin bell.
    pub(super) fn set_bell_volume(&mut self, ps: u16, margin: bool) {
        let volume = if ps == 0 && margin {
            8
        } else {
            ps.min(8) as u8
        };
        if margin {
            self.margin_bell_volume = volume;
        } else {
            self.bell_volume = volume;
        }
    }

    /// The bell's volume the program chose with DECSWBV: 0 or 1 off, 2-4 low, 5-8 high (8 by
    /// default). Ring quieter, or not at all.
    pub fn bell_volume(&self) -> u8 {
        self.bell_volume
    }

    /// DECSMBV's volume for the margin bell (none rings here; kept for DECRQSS-like queries).
    pub fn margin_bell_volume(&self) -> u8 {
        self.margin_bell_volume
    }

    /// DECAC `CSI Ps ; Pf ; Pb , |`: item 1 (normal text) takes palette entries Pf and Pb
    /// as its foreground and background; item 2 (the window frame) is the embedder's.
    pub(super) fn assign_color(&mut self, params: &Params) {
        let (item, fg, bg) = (params.get(0), params.get(1), params.get(2));
        if item != Some(1) {
            return;
        }
        if let (Some(fg), Some(bg)) = (fg.filter(|&f| f < 256), bg.filter(|&b| b < 256)) {
            self.palette.foreground = self.palette.colors[fg as usize];
            self.palette.background = self.palette.colors[bg as usize];
            self.damage.mark_all();
            self.color_scheme_changed();
        }
    }

    /// DECSNLS `CSI Ps * |`: lines per screen, under mode 40 like DECSLPP.
    pub(super) fn set_lines_per_screen(&mut self, rows: u16) {
        if rows > 0 {
            self.request_size(self.cols(), rows.min(super::window::MAX_REQUESTED));
        }
    }

    /// DECRQDE `CSI " v`: DECRPDE `CSI Ph ; Pw ; Pml ; Pmt ; Pmp " w`, the whole page.
    pub(super) fn report_displayed_extent(&mut self) {
        let (rows, cols) = (self.rows(), self.cols());
        self.reply(format_args!("\x1b[{rows};{cols};1;1;1\"w"));
    }

    /// DECRQUPSS `CSI & u`: the user-preferred supplemental set is ISO Latin-1.
    pub(super) fn report_supplemental_set(&mut self) {
        self.reply(format_args!("\x1bP1!uA\x1b\\"));
    }

    /// XTQFMTKEYS `CSI > Pp g`: `CSI > Pp ; Pv f`; only formatOtherKeys (4) is settable.
    pub(super) fn report_format_keys(&mut self, pp: u16) {
        let value = match pp {
            4 => self.modes.format_other_keys as u8,
            0..=3 | 6 | 7 => 0,
            _ => return,
        };
        self.reply(format_args!("\x1b[>{pp};{value}f"));
    }

    /// XTMARGINS `CSI > Pm e`: the options are OR'd; 0 or none clears them. Option 4 (left
    /// and right margins outside the scroll region) is not kept.
    pub(super) fn set_margin_options(&mut self, params: &Params) {
        let mut options = 0;
        for group in params.iter() {
            options = if group[0] == 0 {
                0
            } else {
                options | (group[0] & 3) as u8
            };
        }
        self.modes.margin_options = options;
    }

    /// XTTITLEPOS `CSI # S`: `CSI Pn ; Pm # S`, the title stack's depth and its capacity.
    pub(super) fn report_title_position(&mut self) {
        let (depth, max) = (self.title_stack.len(), super::MAX_TITLE_STACK);
        self.reply(format_args!("\x1b[{depth};{max}#S"));
    }

    /// XTQALLOWED `OSC 60 ST`, XTQDISALLOWED `OSC 61 ; Pt ST` and XTQALLOWABLE
    /// `OSC 62 ; Pt ST`: the allowed categories, and the disallowed or all subcategories of
    /// category `Pt`.
    pub(super) fn report_allowed(&mut self, command: u16, rest: &[u8], st: &str) {
        let mut list = Vec::new();
        if command == 60 {
            list.extend(
                FEATURES
                    .iter()
                    .map(|f| f.0)
                    .filter(|f| !self.disallowed(f, "")),
            );
        } else if let Some((name, subs)) = FEATURES.iter().find(|f| f.0.as_bytes() == rest) {
            let subs = subs.split(',').filter(|s| !s.is_empty());
            list.extend(subs.filter(|s| command == 62 || self.disallowed(name, s)));
        }
        self.reply(format_args!("\x1b]{command};{}{st}", list.join(",")));
    }

    /// Whether a feature (`sub` empty) or one of its subcategories is off: font changes per
    /// `[security]`, pasted controls (the app filters them), XTSETTCAP (there is no terminfo
    /// to load), X properties, and title reports per `[security]`.
    fn disallowed(&self, feature: &str, sub: &str) -> bool {
        let policy = &self.security;
        match (feature, sub) {
            ("allowFontOps", _) => !policy.allow_font_change,
            ("allowPasteControls", _) => true,
            ("allowTcapOps", "SetTcap") | ("allowWindowOps", "SetXprop") => true,
            ("allowWindowOps", "GetIconTitle" | "GetWinTitle") => !policy.allow_title_report,
            _ => false,
        }
    }
}

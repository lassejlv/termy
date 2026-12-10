//! Encoding of keyboard, mouse, paste and focus events into bytes for the pty.

/// Terminal modes that change how input is encoded. Produced by `Terminal::input_modes`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputModes {
    /// DECCKM (`CSI ? 1 h`): cursor keys send SS3 instead of CSI.
    pub app_cursor: bool,
    /// DECKPAM (`ESC =`): keypad keys send SS3 application sequences.
    pub app_keypad: bool,
    /// Mode 2004: wrap pasted text in `CSI 200 ~` / `CSI 201 ~`.
    pub bracketed_paste: bool,
    /// Mode 1004: report focus changes as `CSI I` / `CSI O`.
    pub focus_events: bool,
    pub mouse: MouseMode,
    pub mouse_encoding: MouseEncoding,
    /// Active kitty keyboard protocol enhancement flags (`CSI > flags u`).
    pub kitty_flags: u8,
    pub alt_screen: bool,
}

/// Which mouse events the application asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseMode {
    #[default]
    None,
    /// Mode 9: button presses only.
    X10,
    /// Mode 1000: presses and releases.
    Normal,
    /// Mode 1002: presses, releases and motion while a button is held.
    ButtonEvent,
    /// Mode 1003: presses, releases and all motion.
    AnyEvent,
}

/// How mouse reports are encoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    /// `CSI M Cb Cx Cy` with single bytes (coordinates up to 223).
    #[default]
    X10,
    /// Mode 1006: `CSI < b ; x ; y M/m`.
    Sgr,
    /// Mode 1015: `CSI b ; x ; y M`.
    Urxvt,
}

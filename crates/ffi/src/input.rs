//! Input encoding: keys, mouse, paste, focus and clipboard replies into caller buffers.

use std::cell::RefCell;
use std::ffi::c_char;

use termy_engine::{
    InputModes, Key, KeyAction, KeyEvent, Keypad, KittyFlags, ModifierKey, Mods, MouseAction,
    MouseButton, MouseEncoding, MouseEvent, MouseMode, MouseTracker, encode_clipboard_reply,
    encode_focus, encode_key, encode_mouse, encode_paste, encode_scroll,
};

use crate::abi::{Error, TermyResult, as_mut, as_ref, call, copy_out, query, slice, utf8, write};
use crate::terminal::{TermyTerminal, terminal};

pub type TermyKey = u32;
pub const TERMY_KEY_CHAR: TermyKey = 1;
pub const TERMY_KEY_ENTER: TermyKey = 2;
pub const TERMY_KEY_TAB: TermyKey = 3;
pub const TERMY_KEY_BACKSPACE: TermyKey = 4;
pub const TERMY_KEY_ESCAPE: TermyKey = 5;
pub const TERMY_KEY_UP: TermyKey = 6;
pub const TERMY_KEY_DOWN: TermyKey = 7;
pub const TERMY_KEY_LEFT: TermyKey = 8;
pub const TERMY_KEY_RIGHT: TermyKey = 9;
pub const TERMY_KEY_HOME: TermyKey = 10;
pub const TERMY_KEY_END: TermyKey = 11;
pub const TERMY_KEY_PAGE_UP: TermyKey = 12;
pub const TERMY_KEY_PAGE_DOWN: TermyKey = 13;
pub const TERMY_KEY_INSERT: TermyKey = 14;
pub const TERMY_KEY_DELETE: TermyKey = 15;
pub const TERMY_KEY_CAPS_LOCK: TermyKey = 16;
pub const TERMY_KEY_SCROLL_LOCK: TermyKey = 17;
pub const TERMY_KEY_NUM_LOCK: TermyKey = 18;
pub const TERMY_KEY_PRINT_SCREEN: TermyKey = 19;
pub const TERMY_KEY_PAUSE: TermyKey = 20;
pub const TERMY_KEY_MENU: TermyKey = 21;
pub const TERMY_KEY_F1: TermyKey = 0x100;
pub const TERMY_KEY_F35: TermyKey = 0x122;
pub const TERMY_KEY_KP_0: TermyKey = 0x200;
pub const TERMY_KEY_KP_1: TermyKey = 0x201;
pub const TERMY_KEY_KP_2: TermyKey = 0x202;
pub const TERMY_KEY_KP_3: TermyKey = 0x203;
pub const TERMY_KEY_KP_4: TermyKey = 0x204;
pub const TERMY_KEY_KP_5: TermyKey = 0x205;
pub const TERMY_KEY_KP_6: TermyKey = 0x206;
pub const TERMY_KEY_KP_7: TermyKey = 0x207;
pub const TERMY_KEY_KP_8: TermyKey = 0x208;
pub const TERMY_KEY_KP_9: TermyKey = 0x209;
pub const TERMY_KEY_KP_DECIMAL: TermyKey = 0x20a;
pub const TERMY_KEY_KP_DIVIDE: TermyKey = 0x20b;
pub const TERMY_KEY_KP_MULTIPLY: TermyKey = 0x20c;
pub const TERMY_KEY_KP_SUBTRACT: TermyKey = 0x20d;
pub const TERMY_KEY_KP_ADD: TermyKey = 0x20e;
pub const TERMY_KEY_KP_ENTER: TermyKey = 0x20f;
pub const TERMY_KEY_KP_EQUAL: TermyKey = 0x210;
pub const TERMY_KEY_KP_SEPARATOR: TermyKey = 0x211;
pub const TERMY_KEY_KP_LEFT: TermyKey = 0x212;
pub const TERMY_KEY_KP_RIGHT: TermyKey = 0x213;
pub const TERMY_KEY_KP_UP: TermyKey = 0x214;
pub const TERMY_KEY_KP_DOWN: TermyKey = 0x215;
pub const TERMY_KEY_KP_PAGE_UP: TermyKey = 0x216;
pub const TERMY_KEY_KP_PAGE_DOWN: TermyKey = 0x217;
pub const TERMY_KEY_KP_HOME: TermyKey = 0x218;
pub const TERMY_KEY_KP_END: TermyKey = 0x219;
pub const TERMY_KEY_KP_INSERT: TermyKey = 0x21a;
pub const TERMY_KEY_KP_DELETE: TermyKey = 0x21b;
pub const TERMY_KEY_KP_BEGIN: TermyKey = 0x21c;
pub const TERMY_KEY_LEFT_SHIFT: TermyKey = 0x300;
pub const TERMY_KEY_LEFT_CONTROL: TermyKey = 0x301;
pub const TERMY_KEY_LEFT_ALT: TermyKey = 0x302;
pub const TERMY_KEY_LEFT_SUPER: TermyKey = 0x303;
pub const TERMY_KEY_RIGHT_SHIFT: TermyKey = 0x304;
pub const TERMY_KEY_RIGHT_CONTROL: TermyKey = 0x305;
pub const TERMY_KEY_RIGHT_ALT: TermyKey = 0x306;
pub const TERMY_KEY_RIGHT_SUPER: TermyKey = 0x307;

/// `TERMY_KEY_ENTER` through `TERMY_KEY_MENU`, in order.
const KEYS: [Key; 20] = [
    Key::Enter,
    Key::Tab,
    Key::Backspace,
    Key::Escape,
    Key::Up,
    Key::Down,
    Key::Left,
    Key::Right,
    Key::Home,
    Key::End,
    Key::PageUp,
    Key::PageDown,
    Key::Insert,
    Key::Delete,
    Key::CapsLock,
    Key::ScrollLock,
    Key::NumLock,
    Key::PrintScreen,
    Key::Pause,
    Key::Menu,
];

const KEYPAD: [Keypad; 29] = [
    Keypad::D0,
    Keypad::D1,
    Keypad::D2,
    Keypad::D3,
    Keypad::D4,
    Keypad::D5,
    Keypad::D6,
    Keypad::D7,
    Keypad::D8,
    Keypad::D9,
    Keypad::Decimal,
    Keypad::Divide,
    Keypad::Multiply,
    Keypad::Subtract,
    Keypad::Add,
    Keypad::Enter,
    Keypad::Equal,
    Keypad::Separator,
    Keypad::Left,
    Keypad::Right,
    Keypad::Up,
    Keypad::Down,
    Keypad::PageUp,
    Keypad::PageDown,
    Keypad::Home,
    Keypad::End,
    Keypad::Insert,
    Keypad::Delete,
    Keypad::Begin,
];

const MODIFIER_KEYS: [ModifierKey; 8] = [
    ModifierKey::LeftShift,
    ModifierKey::LeftControl,
    ModifierKey::LeftAlt,
    ModifierKey::LeftSuper,
    ModifierKey::RightShift,
    ModifierKey::RightControl,
    ModifierKey::RightAlt,
    ModifierKey::RightSuper,
];

pub type TermyMods = u32;
pub const TERMY_MOD_SHIFT: TermyMods = Mods::SHIFT.bits() as u32;
pub const TERMY_MOD_ALT: TermyMods = Mods::ALT.bits() as u32;
pub const TERMY_MOD_CTRL: TermyMods = Mods::CTRL.bits() as u32;
pub const TERMY_MOD_SUPER: TermyMods = Mods::SUPER.bits() as u32;
pub const TERMY_MOD_CAPS_LOCK: TermyMods = Mods::CAPS_LOCK.bits() as u32;
pub const TERMY_MOD_NUM_LOCK: TermyMods = Mods::NUM_LOCK.bits() as u32;

pub type TermyKeyAction = u32;
pub const TERMY_KEY_PRESS: TermyKeyAction = 0;
pub const TERMY_KEY_REPEAT: TermyKeyAction = 1;
pub const TERMY_KEY_RELEASE: TermyKeyAction = 2;

pub type TermyMouseAction = u32;
pub const TERMY_MOUSE_PRESS: TermyMouseAction = 0;
pub const TERMY_MOUSE_RELEASE: TermyMouseAction = 1;
pub const TERMY_MOUSE_MOTION: TermyMouseAction = 2;

pub type TermyMouseButton = u32;
pub const TERMY_MOUSE_BUTTON_NONE: TermyMouseButton = 0;
pub const TERMY_MOUSE_BUTTON_LEFT: TermyMouseButton = 1;
pub const TERMY_MOUSE_BUTTON_MIDDLE: TermyMouseButton = 2;
pub const TERMY_MOUSE_BUTTON_RIGHT: TermyMouseButton = 3;
pub const TERMY_MOUSE_BUTTON_WHEEL_UP: TermyMouseButton = 4;
pub const TERMY_MOUSE_BUTTON_WHEEL_DOWN: TermyMouseButton = 5;
pub const TERMY_MOUSE_BUTTON_WHEEL_LEFT: TermyMouseButton = 6;
pub const TERMY_MOUSE_BUTTON_WHEEL_RIGHT: TermyMouseButton = 7;
pub const TERMY_MOUSE_BUTTON_BACK: TermyMouseButton = 8;
pub const TERMY_MOUSE_BUTTON_FORWARD: TermyMouseButton = 9;
pub const TERMY_MOUSE_BUTTON_10: TermyMouseButton = 10;
pub const TERMY_MOUSE_BUTTON_11: TermyMouseButton = 11;

const BUTTONS: [MouseButton; 11] = [
    MouseButton::Left,
    MouseButton::Middle,
    MouseButton::Right,
    MouseButton::WheelUp,
    MouseButton::WheelDown,
    MouseButton::WheelLeft,
    MouseButton::WheelRight,
    MouseButton::Back,
    MouseButton::Forward,
    MouseButton::Button10,
    MouseButton::Button11,
];

pub const TERMY_MOUSE_MODE_NONE: u8 = 0;
pub const TERMY_MOUSE_MODE_X10: u8 = 1;
pub const TERMY_MOUSE_MODE_NORMAL: u8 = 2;
pub const TERMY_MOUSE_MODE_BUTTON_EVENT: u8 = 3;
pub const TERMY_MOUSE_MODE_ANY_EVENT: u8 = 4;

pub const TERMY_MOUSE_ENCODING_X10: u8 = 0;
pub const TERMY_MOUSE_ENCODING_SGR: u8 = 1;
pub const TERMY_MOUSE_ENCODING_URXVT: u8 = 2;
pub const TERMY_MOUSE_ENCODING_UTF8: u8 = 3;
pub const TERMY_MOUSE_ENCODING_SGR_PIXELS: u8 = 4;

pub const TERMY_KITTY_DISAMBIGUATE: u8 = KittyFlags::DISAMBIGUATE;
pub const TERMY_KITTY_REPORT_EVENT_TYPES: u8 = KittyFlags::REPORT_EVENT_TYPES;
pub const TERMY_KITTY_REPORT_ALTERNATE_KEYS: u8 = KittyFlags::REPORT_ALTERNATE_KEYS;
pub const TERMY_KITTY_REPORT_ALL_KEYS: u8 = KittyFlags::REPORT_ALL_KEYS;
pub const TERMY_KITTY_REPORT_ASSOCIATED_TEXT: u8 = KittyFlags::REPORT_ASSOCIATED_TEXT;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TermyInputModes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub alt_screen: bool,
    pub newline: bool,
    pub mouse: u8,
    pub mouse_encoding: u8,
    pub kitty_flags: u8,
    pub alternate_scroll: bool,
    pub mouse_shift: bool,
    pub cell_width: u16,
    pub cell_height: u16,
    pub alt_no_escape: bool,
    pub app_escape: bool,
    pub modify_other_keys: u8,
    pub format_other_keys: bool,
    pub paste_events: bool,
    pub backarrow_bs: bool,
}

const MOUSE_MODES: [MouseMode; 5] = [
    MouseMode::None,
    MouseMode::X10,
    MouseMode::Normal,
    MouseMode::ButtonEvent,
    MouseMode::AnyEvent,
];
const MOUSE_ENCODINGS: [MouseEncoding; 5] = [
    MouseEncoding::X10,
    MouseEncoding::Sgr,
    MouseEncoding::Urxvt,
    MouseEncoding::Utf8,
    MouseEncoding::SgrPixels,
];

impl TermyInputModes {
    pub(crate) fn from_engine(m: &InputModes) -> Self {
        fn index<T: PartialEq>(all: &[T], v: T) -> u8 {
            all.iter().position(|x| *x == v).unwrap_or(0) as u8
        }
        TermyInputModes {
            app_cursor: m.app_cursor,
            app_keypad: m.app_keypad,
            bracketed_paste: m.bracketed_paste,
            focus_events: m.focus_events,
            alt_screen: m.alt_screen,
            newline: m.newline,
            mouse: index(&MOUSE_MODES, m.mouse),
            mouse_encoding: index(&MOUSE_ENCODINGS, m.mouse_encoding),
            kitty_flags: m.kitty_flags,
            alternate_scroll: m.alternate_scroll,
            mouse_shift: m.mouse_shift,
            cell_width: m.cell_size.0,
            cell_height: m.cell_size.1,
            alt_no_escape: !m.alt_escape,
            app_escape: m.app_escape,
            modify_other_keys: m.modify_other_keys,
            format_other_keys: m.format_other_keys,
            paste_events: m.paste_events,
            backarrow_bs: m.backarrow_bs,
        }
    }

    fn to_engine(self) -> Result<InputModes, Error> {
        Ok(InputModes {
            app_cursor: self.app_cursor,
            app_keypad: self.app_keypad,
            bracketed_paste: self.bracketed_paste,
            focus_events: self.focus_events,
            mouse: *MOUSE_MODES.get(self.mouse as usize).ok_or(Error::INVALID)?,
            mouse_encoding: *MOUSE_ENCODINGS
                .get(self.mouse_encoding as usize)
                .ok_or(Error::INVALID)?,
            kitty_flags: self.kitty_flags & KittyFlags::ALL,
            alt_screen: self.alt_screen,
            newline: self.newline,
            alternate_scroll: self.alternate_scroll,
            mouse_shift: self.mouse_shift,
            cell_size: (self.cell_width, self.cell_height),
            alt_escape: !self.alt_no_escape,
            app_escape: self.app_escape,
            modify_other_keys: self.modify_other_keys.min(2),
            format_other_keys: self.format_other_keys,
            paste_events: self.paste_events,
            backarrow_bs: self.backarrow_bs,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyKeyEvent {
    pub key: TermyKey,
    pub codepoint: u32,
    pub shifted_codepoint: u32,
    pub base_layout_codepoint: u32,
    pub mods: TermyMods,
    pub action: TermyKeyAction,
    pub text: *const c_char,
    pub text_len: usize,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct TermyMouseEvent {
    pub action: TermyMouseAction,
    pub button: TermyMouseButton,
    pub mods: TermyMods,
    pub col: u16,
    pub row: u16,
    pub has_pixel: bool,
    pub pixel_x: i32,
    pub pixel_y: i32,
}

impl TermyMouseEvent {
    pub(crate) fn to_engine(self) -> Result<MouseEvent, Error> {
        let action = match self.action {
            TERMY_MOUSE_PRESS => MouseAction::Press,
            TERMY_MOUSE_RELEASE => MouseAction::Release,
            TERMY_MOUSE_MOTION => MouseAction::Motion,
            _ => return Err(Error::INVALID),
        };
        let button = match self.button {
            TERMY_MOUSE_BUTTON_NONE => None,
            b => Some(*BUTTONS.get(b as usize - 1).ok_or(Error::INVALID)?),
        };
        Ok(MouseEvent {
            action,
            button,
            col: self.col,
            row: self.row,
            mods: mods(self.mods)?,
            pixel: self.has_pixel.then_some((self.pixel_x, self.pixel_y)),
        })
    }
}

/// `termy_mouse_tracker_t`: the last position reported, kept by the caller.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct TermyMouseTracker {
    pub valid: bool,
    pub x: i32,
    pub y: i32,
}

fn mods(bits: TermyMods) -> Result<Mods, Error> {
    u8::try_from(bits)
        .map(Mods::from_bits)
        .map_err(|_| Error::INVALID)
}

fn optional_char(c: u32) -> Result<Option<char>, Error> {
    match c {
        0 => Ok(None),
        c => char::from_u32(c).map(Some).ok_or(Error::INVALID),
    }
}

fn key(ev: &TermyKeyEvent) -> Result<Key, Error> {
    let at = |base: TermyKey, len: usize| (ev.key.wrapping_sub(base) as usize) < len;
    Ok(match ev.key {
        TERMY_KEY_CHAR => match optional_char(ev.codepoint)? {
            Some(c) => Key::Char(c),
            None => return Err(Error::INVALID),
        },
        k if at(TERMY_KEY_ENTER, KEYS.len()) => KEYS[(k - TERMY_KEY_ENTER) as usize],
        k if at(TERMY_KEY_F1, 35) => Key::F((k - TERMY_KEY_F1 + 1) as u8),
        k if at(TERMY_KEY_KP_0, KEYPAD.len()) => Key::Keypad(KEYPAD[(k - TERMY_KEY_KP_0) as usize]),
        k if at(TERMY_KEY_LEFT_SHIFT, MODIFIER_KEYS.len()) => {
            Key::Modifier(MODIFIER_KEYS[(k - TERMY_KEY_LEFT_SHIFT) as usize])
        }
        _ => return Err(Error::INVALID),
    })
}

thread_local! {
    /// Reused encoding buffer, so encoding a key does not allocate after warm-up.
    static SCRATCH: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

/// Encodes into the scratch buffer, then copies it out.
unsafe fn encode_into(
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
    encode: impl FnOnce(&mut Vec<u8>),
) -> Result<(), Error> {
    SCRATCH.with(|scratch| {
        let mut scratch = scratch.borrow_mut();
        scratch.clear();
        encode(&mut scratch);
        unsafe { copy_out(&scratch, buf, cap, len) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_encode_key(
    event: *const TermyKeyEvent,
    modes: *const TermyInputModes,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let event = unsafe { key_event(event) }?;
        let modes = unsafe { as_ref(modes) }?.to_engine()?;
        unsafe { encode_into(buf, cap, len, |out| encode_key(&event, &modes, out)) }
    })
}

/// The engine's view of a C key event; its text borrows the caller's.
unsafe fn key_event<'a>(event: *const TermyKeyEvent) -> Result<KeyEvent<'a>, Error> {
    let ev = unsafe { as_ref(event) }?;
    let action = match ev.action {
        TERMY_KEY_PRESS => KeyAction::Press,
        TERMY_KEY_REPEAT => KeyAction::Repeat,
        TERMY_KEY_RELEASE => KeyAction::Release,
        _ => return Err(Error::INVALID),
    };
    Ok(KeyEvent {
        key: key(ev)?,
        mods: mods(ev.mods)?,
        action,
        text: unsafe { utf8(ev.text, ev.text_len) }?,
        shifted_key: optional_char(ev.shifted_codepoint)?,
        base_layout_key: optional_char(ev.base_layout_codepoint)?,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_encode_key(
    t: *const TermyTerminal,
    event: *const TermyKeyEvent,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let event = unsafe { key_event(event) }?;
        let terminal = unsafe { terminal(t) }?;
        unsafe { encode_into(buf, cap, len, |out| terminal.encode_key(&event, out)) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_unlock_user_defined_keys(
    t: *mut TermyTerminal,
    clear: bool,
) -> TermyResult {
    call(|| {
        unsafe { as_mut(t) }?
            .get_mut()?
            .unlock_user_defined_keys(clear);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_encode_mouse(
    event: *const TermyMouseEvent,
    modes: *const TermyInputModes,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let event = unsafe { as_ref(event) }?.to_engine()?;
        let modes = unsafe { as_ref(modes) }?.to_engine()?;
        unsafe {
            encode_into(buf, cap, len, |out| {
                encode_mouse(&event, &modes, out);
            })
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_encode_mouse_tracked(
    tracker: *mut TermyMouseTracker,
    event: *const TermyMouseEvent,
    modes: *const TermyInputModes,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let state = unsafe { as_mut(tracker) }?;
        let event = unsafe { as_ref(event) }?.to_engine()?;
        let modes = unsafe { as_ref(modes) }?.to_engine()?;
        let mut tracker = MouseTracker {
            last: state.valid.then_some((state.x, state.y)),
        };
        unsafe {
            encode_into(buf, cap, len, |out| {
                tracker.encode(&event, &modes, out);
            })
        }?;
        if let Some((x, y)) = tracker.last {
            *state = TermyMouseTracker { valid: true, x, y };
        }
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_encode_scroll(
    lines: i32,
    modes: *const TermyInputModes,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let modes = unsafe { as_ref(modes) }?.to_engine()?;
        unsafe {
            encode_into(buf, cap, len, |out| {
                encode_scroll(lines, &modes, out);
            })
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_encode_paste(
    text: *const c_char,
    text_len: usize,
    modes: *const TermyInputModes,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let text = unsafe { utf8(text, text_len) }?;
        let modes = unsafe { as_ref(modes) }?.to_engine()?;
        unsafe { encode_into(buf, cap, len, |out| encode_paste(text, &modes, out)) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_encode_focus(
    focused: bool,
    modes: *const TermyInputModes,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let modes = unsafe { as_ref(modes) }?.to_engine()?;
        unsafe { encode_into(buf, cap, len, |out| encode_focus(focused, &modes, out)) }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_encode_clipboard_reply(
    selection: u8,
    data: *const u8,
    data_len: usize,
    buf: *mut u8,
    cap: usize,
    len: *mut usize,
) -> TermyResult {
    call(|| {
        let data = unsafe { slice(data, data_len) }?;
        unsafe {
            encode_into(buf, cap, len, |out| {
                encode_clipboard_reply(selection, data, out)
            })
        }
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_mouse_highlight(
    t: *mut TermyTerminal,
    ev: *const TermyMouseEvent,
) -> bool {
    query(false, || {
        let ev = unsafe { as_ref(ev) }.ok()?.to_engine().ok()?;
        let t = unsafe { as_mut(t) }.ok()?.get_mut().ok()?;
        Some(t.mouse_highlight(&ev))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_locator_event(
    t: *mut TermyTerminal,
    ev: *const TermyMouseEvent,
) -> bool {
    query(false, || {
        let ev = unsafe { as_ref(ev) }.ok()?.to_engine().ok()?;
        let t = unsafe { as_mut(t) }.ok()?.get_mut().ok()?;
        Some(t.locator_event(&ev))
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn termy_terminal_mouse_highlight_range(
    t: *const TermyTerminal,
    start_x: *mut u16,
    start_y: *mut u16,
    end_x: *mut u16,
    end_y: *mut u16,
) -> TermyResult {
    call(|| {
        let (start, end) = unsafe { terminal(t) }?
            .mouse_highlight_range()
            .ok_or(Error::NOT_FOUND)?;
        unsafe {
            write(start_x, start.0)?;
            write(start_y, start.1)?;
            write(end_x, end.0)?;
            write(end_y, end.1)
        }
    })
}

//! Kitty graphics command parsing: `G<key>=<value>,...;<base64 payload>` as one APC string.

/// A parsed graphics command. Unset keys keep kitty's defaults (0, or `t`/`d` for the actions).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Command {
    pub action: u8,
    pub delete: u8,
    pub medium: u8,
    pub compressed: bool,
    pub format: u32,
    pub more: bool,
    pub id: u32,
    pub number: u32,
    pub placement: u32,
    pub quiet: u32,
    /// Source rectangle (`x`, `y`, `w`, `h`); `x`/`y` are also delete coordinates.
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// Pixel size of raw data (`s`, `v`), and the file size and offset to read (`S`, `O`).
    pub width: u32,
    pub height: u32,
    pub size: u32,
    pub offset: u32,
    /// Cells to display over (`c`, `r`) and the offset into the first cell (`X`, `Y`).
    pub cols: u32,
    pub rows: u32,
    pub cell_x: u32,
    pub cell_y: u32,
    pub z: i32,
    /// `C`: cursor movement after a placement (1 keeps it), or the composition mode (nonzero
    /// replaces instead of blending).
    pub cursor: u32,
    pub unicode: bool,
    pub parent: u32,
    pub parent_placement: u32,
    pub parent_x: i32,
    pub parent_y: i32,
}

checkpoint!(Command {
    action,
    delete,
    medium,
    compressed,
    format,
    more,
    id,
    number,
    placement,
    quiet,
    x,
    y,
    w,
    h,
    width,
    height,
    size,
    offset,
    cols,
    rows,
    cell_x,
    cell_y,
    z,
    cursor,
    unicode,
    parent,
    parent_placement,
    parent_x,
    parent_y
});

/// Parses an APC body that starts with `G`; `None` when it is malformed (kitty drops those
/// silently). Returns the command and its decoded payload.
pub(super) fn parse(apc: &[u8], pending: Option<&Command>) -> Option<(Command, Vec<u8>)> {
    let body = apc.strip_prefix(b"G")?;
    let (control, payload) = match body.iter().position(|&b| b == b';') {
        Some(i) => (&body[..i], &body[i + 1..]),
        None => (body, &[][..]),
    };
    let mut c = Command {
        action: if pending.is_some_and(|cmd| cmd.action == b'f') {
            b'f'
        } else {
            b't'
        },
        delete: b'a',
        medium: b'd',
        format: 32,
        ..Command::default()
    };
    if !control.is_empty() {
        for pair in control.split(|&b| b == b',') {
            let [key, b'=', value @ ..] = pair else {
                return None;
            };
            apply(&mut c, *key, value)?;
        }
    }
    Some((c, crate::base64::decode(payload)?))
}

fn apply(c: &mut Command, key: u8, value: &[u8]) -> Option<()> {
    let flag = |allowed: &[u8]| match value {
        [v] if allowed.contains(v) => Some(*v),
        _ => None,
    };
    match key {
        b'a' => c.action = flag(b"tTqpdfac")?,
        b'd' => c.delete = flag(b"aAiInNcCfFpPqQrRxXyYzZ")?,
        b't' => c.medium = flag(b"dfts")?,
        b'o' => c.compressed = flag(b"z").is_some(),
        b'z' => c.z = signed(value)?,
        b'H' => c.parent_x = signed(value)?,
        b'V' => c.parent_y = signed(value)?,
        _ => {
            let v = unsigned(value)?;
            match key {
                b'f' => c.format = v,
                b'm' => c.more = v != 0,
                b'i' => c.id = v,
                b'I' => c.number = v,
                b'p' => c.placement = v,
                b'q' => c.quiet = v,
                b'x' => c.x = v,
                b'y' => c.y = v,
                b'w' => c.w = v,
                b'h' => c.h = v,
                b's' => c.width = v,
                b'v' => c.height = v,
                b'S' => c.size = v,
                b'O' => c.offset = v,
                b'c' => c.cols = v,
                b'r' => c.rows = v,
                b'X' => c.cell_x = v,
                b'Y' => c.cell_y = v,
                b'C' => c.cursor = v,
                b'U' => c.unicode = v == 1,
                b'P' => c.parent = v,
                b'Q' => c.parent_placement = v,
                _ => return None,
            }
        }
    }
    Some(())
}

fn unsigned(value: &[u8]) -> Option<u32> {
    if value.is_empty() || value.len() > 10 || !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let v = value
        .iter()
        .fold(0u64, |acc, &d| acc * 10 + (d - b'0') as u64);
    u32::try_from(v).ok()
}

fn signed(value: &[u8]) -> Option<i32> {
    match value {
        [b'-', digits @ ..] => i32::try_from(-(unsigned(digits)? as i64)).ok(),
        _ => i32::try_from(unsigned(value)?).ok(),
    }
}

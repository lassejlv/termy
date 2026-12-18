//! OSC 22 pointer shapes, as kitty specifies them
//! (<https://sw.kovidgoyal.net/kitty/pointer-shapes/>): CSS cursor names (and the common X11
//! names as aliases), a stack per screen, and queries.

use super::Terminal;
use super::event::Event;

/// Deepest pointer shape stack per screen (the specification's minimum).
const MAX_STACK: usize = 16;

macro_rules! shapes {
    ($($variant:ident = $name:literal),* $(,)?) => {
        /// A mouse pointer shape: the CSS `cursor` keywords.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum PointerShape { $($variant),* }

        impl PointerShape {
            const ALL: &[PointerShape] = &[$(PointerShape::$variant),*];

            /// The CSS name.
            pub fn name(self) -> &'static str {
                match self { $(PointerShape::$variant => $name),* }
            }
        }
    };
}

shapes! {
    Alias = "alias", Cell = "cell", Copy = "copy", Crosshair = "crosshair",
    Default = "default", EResize = "e-resize", EwResize = "ew-resize", Grab = "grab",
    Grabbing = "grabbing", Help = "help", Move = "move", NResize = "n-resize",
    NeResize = "ne-resize", NeswResize = "nesw-resize", NoDrop = "no-drop",
    NotAllowed = "not-allowed", NsResize = "ns-resize", NwResize = "nw-resize",
    NwseResize = "nwse-resize", Pointer = "pointer", Progress = "progress",
    SResize = "s-resize", SeResize = "se-resize", SwResize = "sw-resize", Text = "text",
    VerticalText = "vertical-text", WResize = "w-resize", Wait = "wait", ZoomIn = "zoom-in",
    ZoomOut = "zoom-out",
}

checkpoint_enum!(PointerShape {0 => Alias, 1 => Cell, 2 => Copy, 3 => Crosshair, 4 => Default, 5 => EResize, 6 => EwResize, 7 => Grab, 8 => Grabbing, 9 => Help, 10 => Move, 11 => NResize, 12 => NeResize, 13 => NeswResize, 14 => NoDrop, 15 => NotAllowed, 16 => NsResize, 17 => NwResize, 18 => NwseResize, 19 => Pointer, 20 => Progress, 21 => SResize, 22 => SeResize, 23 => SwResize, 24 => Text, 25 => VerticalText, 26 => WResize, 27 => Wait, 28 => ZoomIn, 29 => ZoomOut});

impl PointerShape {
    /// The shape a CSS name or an X11 `cursorfont.h` name stands for.
    pub fn from_name(name: &str) -> Option<PointerShape> {
        if let Some(&shape) = Self::ALL.iter().find(|s| s.name() == name) {
            return Some(shape);
        }
        use PointerShape::*;
        Some(match name {
            "left_ptr" | "arrow" | "top_left_arrow" => Default,
            "xterm" | "ibeam" => Text,
            "hand" | "hand1" | "hand2" | "pointing_hand" => Pointer,
            "watch" => Wait,
            "left_ptr_watch" => Progress,
            "question_arrow" => Help,
            "fleur" => Move,
            "cross" | "tcross" => Crosshair,
            "sb_h_double_arrow" => EwResize,
            "sb_v_double_arrow" => NsResize,
            "right_side" => EResize,
            "left_side" => WResize,
            "top_side" => NResize,
            "bottom_side" => SResize,
            "top_left_corner" => NwResize,
            "top_right_corner" => NeResize,
            "bottom_left_corner" => SwResize,
            "bottom_right_corner" => SeResize,
            "X_cursor" | "pirate" => NotAllowed,
            _ => return None,
        })
    }
}

impl Terminal {
    /// OSC 22 ; [= > < ?] names
    pub(super) fn osc_pointer_shape(&mut self, rest: &[u8], st: &str) {
        let Ok(rest) = std::str::from_utf8(rest) else {
            return;
        };
        let (op, names) = match rest.as_bytes().first() {
            Some(&op @ (b'=' | b'>' | b'<' | b'?')) => (op, &rest[1..]),
            _ => (b'=', rest),
        };
        let before = self.pointer_shape();
        let stack = &mut self.pointer_shapes[self.alt_active as usize];
        match op {
            b'=' if names.is_empty() => stack.clear(),
            b'=' => {
                let Some(shape) = PointerShape::from_name(names) else {
                    return;
                };
                stack.pop();
                stack.push(shape);
            }
            b'>' => {
                for shape in names.split(',').filter_map(PointerShape::from_name) {
                    if stack.len() == MAX_STACK {
                        stack.remove(0);
                    }
                    stack.push(shape);
                }
            }
            b'<' => {
                stack.pop();
            }
            _ => {
                let answers: Vec<&str> = names
                    .split(',')
                    .map(|name| match name {
                        "__current__" => before.map_or("0", PointerShape::name),
                        "__default__" => "default",
                        "__grabbed__" => "default",
                        _ if PointerShape::from_name(name).is_some() => "1",
                        _ => "0",
                    })
                    .collect();
                self.reply(format_args!("\x1b]22;{}{st}", answers.join(",")));
                return;
            }
        }
        self.pointer_shape_changed(before);
    }

    /// Sends the event if the current shape is no longer `before`.
    pub(super) fn pointer_shape_changed(&mut self, before: Option<PointerShape>) {
        let now = self.pointer_shape();
        if now != before {
            self.events.push(Event::PointerShape(now));
        }
    }

    /// The pointer shape the program asked for on the active screen; `None` leaves the
    /// choice to the embedder.
    pub fn pointer_shape(&self) -> Option<PointerShape> {
        self.pointer_shapes[self.alt_active as usize]
            .last()
            .copied()
    }
}

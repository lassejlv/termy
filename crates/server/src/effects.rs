//! Only the owner emits host events. Send the ones the desktop acts on, once,
//! even when a checkpoint replaces buffered output. Never replay detached requests.

use std::io;

use termy_engine::{Attention, DesktopNotification, Event, FontRequest, Occasion, Terminal};

use crate::wire::{self, Reader, number, text};

pub fn take(terminal: &mut Terminal, out: &mut Vec<u8>) -> bool {
    out.clear();
    let mut cwd_changed = false;
    for event in terminal.drain_events() {
        match event {
            Event::Title(_) => out.push(1),
            Event::Cwd(_) => {
                cwd_changed = true;
                out.push(2);
            }
            Event::Bell => out.push(3),
            Event::Badge(_) => out.push(4),
            Event::TabColor(_) => out.push(5),
            Event::ProgramStatus => out.push(6),
            Event::Progress(_) => out.push(7),
            Event::PointerShape(_) => out.push(8),
            Event::ClipboardStore { selection, data } => {
                out.extend([9, selection]);
                number(out, data.len() as u32);
                out.extend(data);
            }
            Event::ClipboardLoad { selection } => out.extend([10, selection]),
            Event::ClipboardReadRequest { selection } => out.extend([11, selection]),
            Event::ResizeRequest { cols, rows } => {
                out.push(12);
                out.extend(cols.to_le_bytes());
                out.extend(rows.to_le_bytes());
            }
            Event::Notification { title, body } => {
                out.push(13);
                text(out, &title);
                text(out, &body);
            }
            Event::DesktopNotification(note) => {
                out.push(14);
                text(out, note.id.as_deref().unwrap_or_default());
                text(out, &note.title);
                text(out, &note.body);
                text(out, note.sound.as_deref().unwrap_or_default());
                wire::args(out, &note.buttons);
                out.push(match note.occasion {
                    Occasion::Always => 0,
                    Occasion::Unfocused => 1,
                    Occasion::Invisible => 2,
                });
            }
            Event::CloseNotification { id } => {
                out.push(15);
                text(out, &id);
            }
            Event::NotificationsAliveQuery { id } => {
                out.push(16);
                text(out, &id);
            }
            Event::Attention(attention) => out.push(match attention {
                Attention::Once => 17,
                Attention::Continuous => 18,
                Attention::Stop => 19,
            }),
            Event::FontChange(FontRequest::Reset) => out.push(20),
            Event::FontChange(FontRequest::Step(n)) => {
                out.push(21);
                number(out, n as u32);
            }
            Event::FontChange(FontRequest::Set { family, size }) => {
                out.push(22);
                text(out, &family);
                number(out, size.map_or(0, f32::to_bits));
            }
            _ => {}
        }
    }
    cwd_changed
}

pub fn deliver(terminal: &mut Terminal, data: &[u8]) -> io::Result<()> {
    let mut reader = Reader(data);
    while !reader.0.is_empty() {
        let event = match reader.byte()? {
            1 => Event::Title(terminal.title().to_owned()),
            2 => Event::Cwd(terminal.cwd().unwrap_or_default().to_owned()),
            3 => Event::Bell,
            4 => Event::Badge(terminal.badge().to_owned()),
            5 => Event::TabColor(terminal.tab_color()),
            6 => Event::ProgramStatus,
            7 => Event::Progress(terminal.progress()),
            8 => Event::PointerShape(terminal.pointer_shape()),
            9 => {
                let selection = reader.byte()?;
                let size = reader.number()? as usize;
                Event::ClipboardStore {
                    selection,
                    data: reader.take(size)?.to_vec(),
                }
            }
            10 => Event::ClipboardLoad {
                selection: reader.byte()?,
            },
            11 => Event::ClipboardReadRequest {
                selection: reader.byte()?,
            },
            12 => {
                let size = reader.number()?;
                Event::ResizeRequest {
                    cols: size as u16,
                    rows: (size >> 16) as u16,
                }
            }
            13 => Event::Notification {
                title: reader.text()?.to_owned(),
                body: reader.text()?.to_owned(),
            },
            14 => {
                let optional = |s: &str| (!s.is_empty()).then(|| s.to_owned());
                Event::DesktopNotification(Box::new(DesktopNotification {
                    id: optional(reader.text()?),
                    title: reader.text()?.to_owned(),
                    body: reader.text()?.to_owned(),
                    sound: optional(reader.text()?),
                    buttons: reader.args()?,
                    occasion: match reader.byte()? {
                        0 => Occasion::Always,
                        1 => Occasion::Unfocused,
                        2 => Occasion::Invisible,
                        _ => return Err(wire::invalid()),
                    },
                    ..Default::default()
                }))
            }
            15 => Event::CloseNotification {
                id: reader.text()?.to_owned(),
            },
            16 => Event::NotificationsAliveQuery {
                id: reader.text()?.to_owned(),
            },
            17 => Event::Attention(Attention::Once),
            18 => Event::Attention(Attention::Continuous),
            19 => Event::Attention(Attention::Stop),
            20 => Event::FontChange(FontRequest::Reset),
            21 => Event::FontChange(FontRequest::Step(reader.number()? as i32)),
            22 => {
                let family = reader.text()?.to_owned();
                let size = f32::from_bits(reader.number()?);
                Event::FontChange(FontRequest::Set {
                    family,
                    size: (size > 0. && size.is_finite()).then_some(size),
                })
            }
            _ => return Err(wire::invalid()),
        };
        terminal.deliver_view_event(event);
    }
    Ok(())
}

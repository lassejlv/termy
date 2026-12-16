use termy_engine::{ColorScheme, Terminal};

use super::{
    CLEAR_HISTORY, CLEAR_SCREEN, CLIPBOARD, CONFIG, DATA, FOCUS, FONT, OPEN, SIZE, TAB, VIEWPORT,
};
use crate::host::Server;
use crate::model::World;
use crate::output::{Failure, Result};
use crate::wire::{self, Reader};

pub(super) fn input(
    server: &Server,
    world: &mut World,
    index: usize,
    mut message: Reader<'_>,
) -> Result<()> {
    let tag = message.byte()?;
    match tag {
        OPEN => crate::tabs::open(world, index, message, false)?,
        CONFIG => {
            let dark = message.byte()? != 0;
            let scheme = if message.byte()? == 1 {
                ColorScheme::Dark
            } else {
                ColorScheme::Light
            };
            world.configure(Some((dark, scheme)));
        }
        CLIPBOARD | FONT => {
            let session = world.sessions[index].id;
            let id = message.number()?;
            let Some(pane) = world.panes.get(&id).filter(|p| p.session == session) else {
                return Ok(());
            };
            if tag == CLIPBOARD {
                let selection = message.byte()?;
                let allowed = message.byte()? != 0;
                pane.process.with_terminal(|t| {
                    if t.pending_clipboard_read() == Some(selection) {
                        t.answer_clipboard_read(allowed.then_some(message.0));
                    }
                });
            } else {
                let size = f32::from_bits(message.number()?);
                let family = message.text()?;
                if size.is_finite() && family.len() <= 1024 {
                    pane.process.with_terminal(|t| t.set_font(family, size));
                }
            }
        }
        _ => return action(server, world, index, tag, message),
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn remote_input(
    server: &Server,
    world: &mut World,
    index: usize,
    bytes: &[u8],
) -> Result<()> {
    if !world.sessions[index]
        .viewer
        .as_ref()
        .is_some_and(|v| v.remote())
    {
        return Err(wire::invalid().into());
    }
    let mut message = Reader(bytes);
    let tag = message.byte()?;
    match tag {
        TAB if bytes.len() <= 274 => {}
        DATA if (6..=crate::command::INPUT_LIMIT + 5).contains(&bytes.len()) => {}
        SIZE | VIEWPORT | FOCUS | CLEAR_HISTORY | CLEAR_SCREEN => {}
        _ => return Err(wire::invalid().into()),
    }
    action(server, world, index, tag, message)
}

fn action(
    server: &Server,
    world: &mut World,
    index: usize,
    tag: u8,
    mut message: Reader<'_>,
) -> Result<()> {
    if tag == TAB {
        return crate::tabs::handle(server, world, index, message);
    }
    let session = &mut world.sessions[index];
    if tag == FOCUS {
        let focused = match message.byte()? {
            0 => false,
            1 => true,
            _ => return Err(wire::invalid().into()),
        };
        message.end()?;
        if focused {
            world.active = session.id;
        }
        if let Some(viewer) = &mut session.viewer {
            viewer.focused = focused;
        }
        return Ok(());
    }
    let id = message.number()?;
    let Some(pane) = world.panes.get_mut(&id).filter(|p| p.session == session.id) else {
        return Ok(());
    };
    match tag {
        DATA => return pane.write(message.0),
        VIEWPORT | SIZE => {
            let grid = message.number()?;
            #[cfg(target_os = "linux")]
            if session.viewer.as_ref().is_some_and(|v| v.remote()) {
                crate::remote::view::grid(grid)?;
            }
            let cols = grid as u16;
            let rows = (grid >> 16) as u16;
            if tag == VIEWPORT {
                message.end()?;
                session.grid = Terminal::bounded_size(cols, rows);
                return Ok(());
            }
            let pixels = message.number()?;
            message.end()?;
            pane.resize(cols, rows, pixels as u16, (pixels >> 16) as u16)?;
        }
        CLEAR_SCREEN | CLEAR_HISTORY => {
            message.end()?;
            pane.process.with_terminal(|t| {
                if tag == CLEAR_SCREEN {
                    t.clear_keeping_cursor_line();
                } else {
                    t.clear_history();
                }
                pane.changes.lock().expect("change buffer").stop();
            });
        }
        _ => return Err(Failure::invalid("unknown desktop message")),
    }
    if let Some(viewer) = &session.viewer {
        viewer.wake();
    }
    Ok(())
}

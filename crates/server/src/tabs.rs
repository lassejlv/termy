use std::io::{self, Read, Write};

use termy_engine::config::Side;

use crate::command::{self, Kind, Open};
use crate::desktop::Launch;
use crate::host::Server;
use crate::layout::PaneId;
use crate::local::{self, Stream};
use crate::model::{Place, Session, World};
use crate::output::{Failure, Result};
use crate::wire::{self, Reader};

pub(crate) fn legacy(mut request: Reader<'_>) -> Result<()> {
    let pane = request.number()?;
    let action = TabAction::read(request)?;
    let args = match action {
        TabAction::Select(id) => vec!["tab".into(), "switch".into(), format!("t{id}")],
        TabAction::Rename(id, name) if !name.is_empty() && !name.starts_with('-') => {
            vec!["tab".into(), "rename".into(), format!("t{id}"), name]
        }
        TabAction::ConfirmClose(id) => vec!["tab".into(), "close".into(), format!("t{id}")],
        _ => {
            return Err(Failure::invalid(
                "This action requires a server restart. Save your work first: restarting ends every session.",
            ));
        }
    };
    let result = crate::cli::control(&args, Some(pane), None)?;
    if result.failed {
        return Err(Failure::invalid(result.text));
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Controls {
    pub target: Option<u32>,
    pub confirm: Option<(u32, String)>,
    pub raise: bool,
    /// Raising also activates the app and takes the keyboard (a forwarded launch).
    pub focus: bool,
    closing: Option<(u32, Vec<u32>)>,
}

impl Launch {
    pub fn forward_tab(&self) -> io::Result<bool> {
        let mut socket = match local::connect(None) {
            Ok(socket) => socket,
            Err(e) if local::retired(&e) => return Ok(false),
            Err(e) => return Err(e),
        };
        wire::send(&mut socket, &[wire::NEW_TAB])?;
        let mut ready = [0];
        if socket.read_exact(&mut ready).is_err() || ready == [0] {
            return Ok(false);
        }
        let mut message = self.message(wire::NEW_TAB);
        wire::send(&mut socket, &message[1..])?;
        wire::receive(socket, &mut message, wire::REQUEST_LIMIT)?;
        if !message.is_empty() {
            return Err(io::Error::other(
                String::from_utf8_lossy(&message).into_owned(),
            ));
        }
        Ok(true)
    }
}

pub(crate) fn forward(mut socket: Stream, server: &Server) -> io::Result<()> {
    let viewer = {
        let world = server.world();
        world
            .sessions
            .iter()
            .flat_map(|s| {
                s.viewers.iter().map(|view| {
                    (
                        view.focused,
                        s.id == world.active,
                        view.id,
                        view.controls.is_some(),
                    )
                })
            })
            .max()
    };
    let Some((_, _, id, true)) = viewer else {
        return socket.write_all(&[0]);
    };
    socket.write_all(&[1])?;
    let mut message = Vec::new();
    wire::receive(&mut socket, &mut message, wire::REQUEST_LIMIT)?;
    let result = {
        let mut world = server.world();
        world
            .viewing(id)
            .ok_or_else(|| Failure::missing("window closed"))
            .and_then(|index| open(&mut world, index, id, Reader(&message), true))
    };
    let error = result.err().map_or_else(String::new, |e| e.message);
    wire::send(socket, error.as_bytes())
}

/// A tab after window `viewer`'s, which a native tab's window opens a window for.
pub(crate) fn open(
    world: &mut World,
    index: usize,
    viewer: u32,
    message: Reader<'_>,
    raise: bool,
) -> Result<()> {
    let (launch, search_path) = Launch::read(message)?;
    let open = Open {
        cwd: launch.cwd,
        command: launch.command,
        search_path,
        ..Open::default()
    };
    let at = world.create(Kind::Tab, Some(world.seat(index, viewer)), open)?;
    world.select(at, Some(index));
    let session = &mut world.sessions[index];
    let native = session.native();
    if native && raise {
        session.focusing = Some(session.tabs[at.tab].id);
    }
    if native && let Some(text) = launch.input {
        session.typing.push((at.pane, text));
    } else if let Some(view) = session.viewer_mut(viewer) {
        if let Some(controls) = &mut view.controls {
            controls.raise |= raise;
        }
        if let Some(text) = launch.input {
            view.typing.push((at.pane, text));
        }
    }
    Ok(())
}

pub(crate) fn handle(
    server: &Server,
    world: &mut World,
    index: usize,
    viewer: u32,
    mut message: Reader<'_>,
) -> Result<()> {
    let session = world.sessions[index].id;
    let result =
        if message.number()? != session || message.number()? != world.seat(index, viewer).pane {
            Ok(false)
        } else if message.0.first() == Some(&0) {
            open(world, index, viewer, Reader(&message.0[1..]), false).map(|_| true)
        } else {
            TabAction::read(message).and_then(|action| action.apply(server, world, index, viewer))
        };
    if world.viewing(viewer) == Some(index) {
        let target = matches!(result, Ok(true)).then(|| world.seat(index, viewer).pane);
        if let Some(view) = world.sessions[index].viewer_mut(viewer)
            && let Some(controls) = &mut view.controls
        {
            controls.target = Some(target.unwrap_or(0));
            view.wake();
        }
    }
    result.map(|_| ())
}

/// The most splits a tab can hold: one fewer than its panes.
const MAX_SPLITS: u32 = 64;

/// What a window asks of its session's tabs and the panes in them, by ID.
pub enum TabAction {
    Select(u32),
    Move(u32, u32),
    Rename(u32, String),
    Close(u32),
    CloseSingle(u32),
    ConfirmClose(u32),
    /// Split pane `id`, the new pane (focused, half its place) on this side of it.
    Split(PaneId, Side),
    /// Give pane `id` the keyboard.
    Focus(PaneId),
    /// Every split of tab `id`, depth first, at these ratios (a divider moved or evened out).
    Ratios(u32, Vec<f32>),
    /// Close pane `id`, asking first while a program other than the shell runs in it.
    ClosePane(PaneId),
    /// Close pane `id` after the user confirmed it.
    ConfirmClosePane(PaneId),
}

const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Up, Side::Down];

/// The tab of `session` holding pane `id`.
fn tab_of(session: &Session, id: PaneId) -> Option<usize> {
    session.tabs.iter().position(|t| t.panes().contains(&id))
}

impl TabAction {
    pub(crate) fn encode(self, out: &mut Vec<u8>) {
        let (op, id) = match self {
            Self::Select(id) => (1, id),
            Self::Move(id, _) => (2, id),
            Self::Rename(id, _) => (3, id),
            Self::Close(id) => (4, id),
            Self::CloseSingle(id) => (5, id),
            Self::ConfirmClose(id) => (6, id),
            Self::Split(id, _) => (7, id),
            Self::Focus(id) => (8, id),
            Self::Ratios(id, _) => (9, id),
            Self::ClosePane(id) => (10, id),
            Self::ConfirmClosePane(id) => (11, id),
        };
        out.push(op);
        wire::number(out, id);
        match self {
            Self::Move(_, to) => wire::number(out, to),
            Self::Rename(_, name) => wire::text(out, &name),
            Self::Split(_, side) => {
                out.push(SIDES.iter().position(|&s| s == side).unwrap_or(1) as u8);
            }
            Self::Ratios(_, ratios) => {
                wire::number(out, ratios.len() as u32);
                for ratio in ratios {
                    wire::number(out, ratio.to_bits());
                }
            }
            _ => {}
        }
    }

    fn read(mut input: Reader<'_>) -> Result<Self> {
        let op = input.byte()?;
        let id = input.number()?;
        let action = match op {
            1 => Self::Select(id),
            2 => Self::Move(id, input.number()?),
            3 => {
                let label = input.text()?;
                let name = if label.is_empty() {
                    String::new()
                } else {
                    command::name(label).map_err(Failure::invalid)?
                };
                Self::Rename(id, name)
            }
            4 => Self::Close(id),
            5 => Self::CloseSingle(id),
            6 => Self::ConfirmClose(id),
            7 => {
                let side = SIDES.get(usize::from(input.byte()?));
                Self::Split(id, *side.ok_or_else(|| Failure::invalid("unknown side"))?)
            }
            8 => Self::Focus(id),
            9 => {
                let count = input.number()?;
                if count > MAX_SPLITS {
                    return Err(Failure::invalid("too many splits"));
                }
                let ratios = (0..count)
                    .map(|_| input.number().map(f32::from_bits))
                    .collect::<io::Result<_>>()?;
                Self::Ratios(id, ratios)
            }
            10 => Self::ClosePane(id),
            11 => Self::ConfirmClosePane(id),
            _ => return Err(Failure::invalid("unknown tab action")),
        };
        input.end()?;
        Ok(action)
    }

    fn apply(self, server: &Server, world: &mut World, index: usize, viewer: u32) -> Result<bool> {
        let current = world.seat(index, viewer);
        let session = &mut world.sessions[index];
        let position = |id| session.tabs.iter().position(|t| t.id == id);
        match self {
            Self::Select(id) => {
                let Some(tab) = position(id) else {
                    return Ok(false);
                };
                let pane = session.tabs[tab].focus;
                world.select(
                    Place {
                        tab,
                        pane,
                        ..current
                    },
                    Some(index),
                );
            }
            Self::Move(id, to) => {
                let (Some(from), Some(to)) = (position(id), position(to)) else {
                    return Ok(false);
                };
                let active = session.tabs[current.tab].id;
                let tab = session.tabs.remove(from);
                session.tabs.insert(to, tab);
                session.active = session.tabs.iter().position(|t| t.id == active).unwrap();
                session.changed();
                world.workspace_changed(world.sessions[index].id);
            }
            Self::Rename(id, name) => {
                let Some(tab) = position(id) else {
                    return Ok(false);
                };
                session.tabs[tab].name = (!name.is_empty()).then_some(name);
                session.changed();
            }
            Self::Close(id) | Self::CloseSingle(id) | Self::ConfirmClose(id) => {
                let Some(tab) = position(id) else {
                    return Ok(false);
                };
                let target = &session.tabs[tab];
                if matches!(self, Self::CloseSingle(_))
                    && target.root != crate::layout::Node::Pane(target.focus)
                {
                    return Ok(false);
                }
                let panes = target.panes();
                let Some(controls) = session
                    .viewers
                    .iter_mut()
                    .find(|v| v.id == viewer)
                    .and_then(|v| v.controls.as_mut())
                else {
                    return Ok(false);
                };
                if matches!(self, Self::ConfirmClose(_)) {
                    if controls.closing.take() != Some((id, panes)) {
                        return Err(Failure::missing(
                            "Tab changed while waiting for confirmation",
                        ));
                    }
                } else if world.config.general.warn_on_quit_with_running_process
                    && let Some(program) = panes.iter().find_map(|p| world.panes[p].running())
                {
                    controls.confirm = Some((id, program));
                    controls.closing = Some((id, panes));
                    return Ok(false);
                }
                let at = Place {
                    tab,
                    pane: target.focus,
                    ..current
                };
                server.close(world, Kind::Tab, at);
            }
            Self::Split(pane, side) => {
                let Some(tab) = tab_of(session, pane) else {
                    return Ok(false);
                };
                let open = Open {
                    side,
                    ..Open::default()
                };
                let at = world.create(
                    Kind::Pane,
                    Some(Place {
                        tab,
                        pane,
                        ..current
                    }),
                    open,
                )?;
                world.select(at, Some(index));
            }
            Self::Focus(pane) => {
                let Some(tab) = tab_of(session, pane) else {
                    return Ok(false);
                };
                world.select(
                    Place {
                        tab,
                        pane,
                        ..current
                    },
                    Some(index),
                );
            }
            Self::Ratios(id, ratios) => {
                let Some(tab) = position(id) else {
                    return Ok(false);
                };
                if !session.tabs[tab].root.set_ratios(&ratios) {
                    return Ok(false);
                }
                let pane = session.tabs[tab].focus;
                world.fit(Place {
                    tab,
                    pane,
                    ..current
                });
            }
            Self::ClosePane(pane) | Self::ConfirmClosePane(pane) => {
                let Some(tab) = tab_of(session, pane) else {
                    return Ok(false);
                };
                let Some(controls) = session
                    .viewers
                    .iter_mut()
                    .find(|v| v.id == viewer)
                    .and_then(|v| v.controls.as_mut())
                else {
                    return Ok(false);
                };
                if matches!(self, Self::ConfirmClosePane(_)) {
                    if controls.closing.take() != Some((pane, vec![pane])) {
                        return Err(Failure::missing(
                            "Pane changed while waiting for confirmation",
                        ));
                    }
                } else if world.config.general.warn_on_quit_with_running_process
                    && let Some(program) = world.panes[&pane].running()
                {
                    controls.confirm = Some((pane, program));
                    controls.closing = Some((pane, vec![pane]));
                    return Ok(false);
                }
                server.close(
                    world,
                    Kind::Pane,
                    Place {
                        tab,
                        pane,
                        ..current
                    },
                );
            }
        }
        Ok(true)
    }
}

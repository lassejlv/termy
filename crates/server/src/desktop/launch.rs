use std::io;
use std::path::PathBuf;

use termy_engine::{ColorScheme, SNAPSHOT_VERSION};

use super::TAB_CONTROLS;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use crate::command::Kind;
use crate::wire::{self, Reader};

#[derive(Clone, Debug)]
pub struct Remote {
    pub(crate) alias: String,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) session: Option<u32>,
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) profile: crate::remote::Profile,
}

impl Remote {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn new(alias: &str, session: Option<&str>) -> io::Result<Self> {
        use io::ErrorKind::InvalidInput;
        crate::remote::validate_alias(alias)
            .map_err(|e| io::Error::new(InvalidInput, e.message))?;
        let session = session
            .map(|value| {
                let id = Kind::Session
                    .target(value)
                    .map_err(|e| io::Error::new(InvalidInput, e))?
                    .id;
                if value != format!("s{id}") {
                    return Err(io::Error::new(
                        InvalidInput,
                        "expected a session ID like s1",
                    ));
                }
                Ok(id)
            })
            .transpose()?;
        let profile =
            crate::remote::Profile::load(alias).map_err(|e| io::Error::other(e.message))?;
        Ok(Self {
            alias: alias.to_owned(),
            session,
            profile,
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn new(_: &str, _: Option<&str>) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "remote windows require macOS or Linux",
        ))
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn fresh(&self) -> Self {
        Self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            session: None,
            ..self.clone()
        }
    }
}

/// A normal launch reattaches. An explicit program, directory or new window starts fresh.
#[derive(Debug, Default)]
pub struct Launch {
    pub remote: Option<Remote>,
    pub cwd: Option<PathBuf>,
    pub command: Vec<String>,
    pub new_tab: bool,
    pub new_window: bool,
    pub input: Option<String>,
    pub grid: Option<(u16, u16)>,
    pub appearance: Option<(bool, ColorScheme)>,
}

impl Launch {
    pub(crate) fn message(&self, tag: u8) -> Vec<u8> {
        let mut buf = vec![tag];
        if tag == wire::ATTACH {
            wire::number(&mut buf, SNAPSHOT_VERSION);
            let (cols, rows) = self.grid.unwrap_or_default();
            buf.extend(cols.to_le_bytes());
            buf.extend(rows.to_le_bytes());
            let appearance = match self.appearance {
                None => 0,
                Some((dark, scheme)) => {
                    1 + u8::from(dark) + 2 * u8::from(scheme == ColorScheme::Dark)
                }
            };
            buf.push(appearance | TAB_CONTROLS);
            let cwd = std::env::current_dir().ok();
            wire::text(
                &mut buf,
                cwd.as_deref().and_then(|p| p.to_str()).unwrap_or_default(),
            );
        }
        buf.extend([u8::from(self.new_tab), u8::from(self.new_window)]);
        let cwd = self.cwd.as_ref().map(|path| path.to_string_lossy());
        wire::text(&mut buf, cwd.as_deref().unwrap_or_default());
        wire::args(&mut buf, &self.command);
        wire::text(&mut buf, self.input.as_deref().unwrap_or_default());
        wire::command_path(&mut buf, &self.command);
        buf
    }

    pub(crate) fn read(mut reader: Reader<'_>) -> io::Result<(Self, Option<String>)> {
        let new_tab = reader.byte()? != 0;
        let new_window = reader.byte()? != 0;
        let path = reader.text()?;
        let cwd = (!path.is_empty()).then(|| PathBuf::from(path));
        let command = reader.args()?;
        let text = reader.text()?;
        let input = (!text.is_empty()).then(|| text.to_owned());
        let search_path = reader.command_path(&command)?;
        reader.end()?;
        Ok((
            Self {
                cwd,
                command,
                new_tab,
                new_window,
                input,
                ..Self::default()
            },
            search_path,
        ))
    }
}

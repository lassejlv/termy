use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::tailscale::{Device, Network};
use super::{ConnectError, unavailable, validate_fingerprint};
use crate::local::{Access, private};
use crate::output::{Failure, Output, Result};

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    address: String,
    node: String,
    pub pin: String,
}

pub(crate) fn validate_alias(name: &str) -> Result<()> {
    if !(1..=63).contains(&name.len())
        || name.starts_with('-')
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'_')
    {
        return Err(Failure::invalid(
            "use a server name of 1–63 lowercase letters, digits, '-' or '_'",
        ));
    }
    Ok(())
}

fn directory(access: Access) -> io::Result<PathBuf> {
    private::directory(&private::state(access)?.join("remotes"), access)
}

fn path(alias: &str, access: Access) -> Result<PathBuf> {
    validate_alias(alias)?;
    let dir = directory(access).map_err(lookup_error)?;
    Ok(dir.join(format!("{alias}.json")))
}

fn lookup_error(e: io::Error) -> Failure {
    if e.kind() == io::ErrorKind::NotFound {
        unavailable("unknown remote; use termy remote list")
    } else {
        e.into()
    }
}

fn enrollment_lock(path: &Path) -> io::Result<File> {
    let lock = private::file(
        &path.with_file_name("enrollment.lock"),
        OpenOptions::new().write(true).create(true),
    )?;
    lock.try_lock().map_err(io::Error::from)?;
    Ok(lock)
}

pub(super) fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let _lock = enrollment_lock(path)?;
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
        Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
    }
    if bytes.len() as u64 > private::file_size_limit()? {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let pending = path.with_extension("pending");
    let mut file = private::file(&pending, OpenOptions::new().write(true).create(true))?;
    file.set_len(0)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(pending, path)
}

impl Profile {
    pub(super) fn new(device: &Device, address: &str, pin: &str) -> Result<Self> {
        let address = if let Ok(ip) = address.trim_end_matches('.').parse::<std::net::IpAddr>() {
            if ip != device.address()? {
                return Err(Failure::invalid(
                    "use the address shown by termy server status",
                ));
            }
            ip.to_string()
        } else {
            device.dns().to_ascii_lowercase()
        };
        Ok(Self {
            address,
            node: device.node(),
            pin: pin.to_owned(),
        })
    }

    pub(super) fn resolve<'a>(
        &self,
        network: &'a Network,
    ) -> std::result::Result<&'a Device, ConnectError> {
        let device = network.resolve(&self.address)?;
        if device.node() != self.node
            || self
                .address
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| device.address().ok() != Some(ip))
        {
            return Err(ConnectError::Refused(
                "Tailscale node changed; verify the host independently",
            ));
        }
        Ok(device)
    }

    pub fn save(&self, alias: &str) -> Result<()> {
        let path = path(alias, Access::Create)?;
        let bytes = serde_json::to_vec(self).map_err(io::Error::other)?;
        publish(&path, &bytes).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => {
                Failure::invalid("server name already exists; remove it before re-enrolling")
            }
            _ => e.into(),
        })
    }

    pub fn load(alias: &str) -> Result<Self> {
        let path = path(alias, Access::Inspect)?;
        let file = private::file(&path, OpenOptions::new().read(true)).map_err(lookup_error)?;
        let mut bytes = Vec::new();
        file.take(4097).read_to_end(&mut bytes)?;
        let invalid = || unavailable("invalid remote profile");
        let profile: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if bytes.len() > 4096
            || profile.address.len() > 253
            || !profile
                .address
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b':' | b'.' | b'-'))
            || validate_fingerprint(&profile.node).is_err()
            || validate_fingerprint(&profile.pin).is_err()
        {
            return Err(invalid());
        }
        Ok(profile)
    }
}

pub(super) fn remove(alias: &str) -> Result<Output> {
    let path = path(alias, Access::Inspect)?;
    let _lock = enrollment_lock(&path)?;
    private::file(&path, OpenOptions::new().read(true)).map_err(lookup_error)?;
    fs::remove_file(path)?;
    Ok(Output::done())
}

pub(super) fn list() -> Result<Output> {
    let dir = match directory(Access::Inspect) {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Output::new("", "[]".into())),
        Err(e) => return Err(e.into()),
    };
    let mut names = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        if let Some(alias) = name.to_str().and_then(|s| s.strip_suffix(".json")) {
            validate_alias(alias)?;
            names.push(alias.to_owned());
        }
    }
    names.sort();
    let mut lines = Vec::new();
    let mut profiles = Vec::new();
    for name in names {
        let Profile { address, pin, .. } = Profile::load(&name)?;
        lines.push(format!("{name}\t{address}\t{pin}"));
        profiles.push(format!(
            r#"{{"name":"{name}","address":"{address}","fingerprint":"{pin}"}}"#
        ));
    }
    Ok(Output::new(
        lines.join("\n"),
        format!("[{}]", profiles.join(",")),
    ))
}

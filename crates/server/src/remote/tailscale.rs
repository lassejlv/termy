use std::collections::BTreeMap;
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{fingerprint, unavailable};
use crate::output::{Failure, Result};

const DAEMON: &str = "Tailscale unavailable; check the installed Tailscale CLI and daemon";
const IDENTITY: &str = "Tailscale could not verify this connection";
const MAX_JSON: usize = 16 << 20;
pub(super) const AUTH_WINDOW: Duration = Duration::from_secs(2);

#[cfg(target_os = "linux")]
const CLI: &str = "/usr/bin/tailscale";
#[cfg(target_os = "macos")]
const CLI: &str = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";

fn output(mut pipe: UnixStream, child: &mut Child, deadline: Instant) -> io::Result<Vec<u8>> {
    let left = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(io::ErrorKind::TimedOut)
    };
    let mut bytes = Vec::new();
    let mut buf = [0; 16384];
    loop {
        pipe.set_read_timeout(Some(left()?))?;
        let n = pipe.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > MAX_JSON {
            return Err(io::ErrorKind::InvalidData.into());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    let mut delay = Duration::from_millis(1);
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(bytes)
            } else {
                Err(io::Error::other(DAEMON))
            };
        }
        thread::sleep(left()?.min(delay));
        delay = (delay * 2).min(Duration::from_millis(50));
    }
}

fn run(mut command: Command, deadline: Instant) -> io::Result<Vec<u8>> {
    if deadline <= Instant::now() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    let (pipe, writer) = UnixStream::pair()?;
    let mut child = command.stdout(OwnedFd::from(writer)).spawn()?;
    drop(command);
    let result = output(pipe, &mut child, deadline);
    if result.is_err() && !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = thread::Builder::new()
            .name("termy-reap".into())
            .spawn(move || child.wait());
    }
    result
}

fn query<T: serde::de::DeserializeOwned>(args: &[&str], deadline: Instant) -> Result<T> {
    let mut command = Command::new(CLI);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .args(args);
    #[cfg(target_os = "macos")]
    {
        command.env("TAILSCALE_BE_CLI", "1");
        if let Some(home) = std::env::var_os("HOME") {
            command.env("HOME", home);
        }
    }
    let data = run(command, deadline).map_err(|_| unavailable(DAEMON))?;
    if Instant::now() >= deadline {
        return Err(unavailable(DAEMON));
    }
    serde_json::from_slice(&data)
        .map_err(|_| unavailable("unsupported response from the local Tailscale daemon"))
}

#[derive(Deserialize)]
pub(super) struct Network {
    #[serde(rename = "BackendState")]
    state: String,
    #[serde(rename = "HaveNodeKey")]
    have_node_key: bool,
    #[serde(rename = "Health")]
    health: Option<Vec<String>>,
    #[cfg(target_os = "linux")]
    #[serde(rename = "TUN")]
    tun: bool,
    #[serde(rename = "Self")]
    pub local: Device,
    #[serde(rename = "Peer")]
    peers: Option<BTreeMap<String, Device>>,
}

#[derive(Deserialize)]
pub(super) struct Device {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "PublicKey")]
    key: String,
    #[serde(rename = "UserID")]
    user: u64,
    #[serde(rename = "Tags")]
    tags: Option<Vec<String>>,
    #[serde(rename = "DNSName")]
    name: String,
    #[serde(rename = "TailscaleIPs")]
    ips: Option<Vec<IpAddr>>,
    #[serde(rename = "Online")]
    pub online: bool,
    #[serde(rename = "InNetworkMap")]
    in_map: bool,
    #[serde(default, rename = "Expired")]
    expired: bool,
    #[serde(rename = "KeyExpiry")]
    key_expiry: Option<String>,
}

#[derive(Deserialize)]
struct WhoIs {
    #[serde(rename = "Node")]
    node: Node,
    #[serde(rename = "UserProfile")]
    profile: User,
}

#[derive(Deserialize)]
struct User {
    #[serde(rename = "ID")]
    id: u64,
    #[serde(rename = "LoginName")]
    login: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Node {
    #[serde(rename = "StableID")]
    stable_id: String,
    key: String,
    user: u64,
    tags: Option<Vec<String>>,
    addresses: Vec<String>,
    machine_authorized: Option<bool>,
    online: Option<bool>,
    #[serde(default)]
    expired: bool,
    key_expiry: Option<String>,
    #[serde(default, rename = "UnsignedPeerAPIOnly")]
    unsigned: bool,
}

#[derive(Clone, Copy)]
enum Subject {
    #[cfg(target_os = "linux")]
    Local,
    Peer,
}

pub(super) fn tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            matches!(v4.octets(), [100, 64..=127, _, _]) && v4.octets() != [100, 100, 100, 100]
        }
        IpAddr::V6(v6) => v6.segments()[..3] == [0xfd7a, 0x115c, 0xa1e0],
    }
}

fn dns_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

fn valid_through_grant(expiry: Option<&str>) -> bool {
    match expiry {
        None | Some("0001-01-01T00:00:00Z") => true,
        Some(value) => OffsetDateTime::parse(value, &Rfc3339)
            .is_ok_and(|expires| expires > OffsetDateTime::now_utc() + AUTH_WINDOW),
    }
}

impl Network {
    pub fn read() -> Result<Self> {
        Self::read_by(Instant::now() + Duration::from_secs(3))
    }

    pub fn read_by(deadline: Instant) -> Result<Self> {
        let network: Self = query(&["status", "--json"], deadline)?;
        network.running()?;
        Ok(network)
    }

    fn running(&self) -> Result<()> {
        #[cfg(target_os = "linux")]
        if !self.tun {
            return Err(unavailable("Tailscale kernel networking is required"));
        }
        if self.state != "Running" || !self.have_node_key || !self.local.online {
            return Err(unavailable(DAEMON));
        }
        if self.health.iter().flatten().any(|warning| {
            let warning = warning.to_ascii_lowercase();
            [
                "coordination server",
                "out of sync",
                "network map",
                "control server",
                "control plane",
                "key expired",
            ]
            .iter()
            .any(|key| warning.contains(key))
        }) {
            return Err(unavailable(
                "Tailscale reports stale or unavailable control state",
            ));
        }
        self.local.address()?;
        Ok(())
    }

    pub fn visible(&self) -> impl Iterator<Item = &Device> {
        self.peers
            .iter()
            .flat_map(|map| map.values())
            .filter(|p| p.id != self.local.id && p.address().is_ok())
    }

    pub fn resolve(&self, address: &str) -> Result<&Device> {
        let address = address.strip_suffix('.').unwrap_or(address);
        let ip = address.parse::<IpAddr>().ok();
        if ip.is_some_and(|ip| !tailnet(ip)) || ip.is_none() && !dns_name(address) {
            return Err(Failure::invalid(
                "expected a Tailscale address or MagicDNS name",
            ));
        }
        let mut matches = self.visible().filter(|p| {
            if let Some(ip) = ip {
                p.assigned().any(|actual| actual == ip)
            } else {
                let name = p.dns();
                name.eq_ignore_ascii_case(address)
                    || name
                        .split_once('.')
                        .is_some_and(|(short, _)| short.eq_ignore_ascii_case(address))
            }
        });
        let peer = matches
            .next()
            .ok_or_else(|| unavailable("no visible Tailscale peer at this address"))?;
        if matches.next().is_some() {
            return Err(unavailable(
                "ambiguous Tailscale peer; use a unique full name or IP",
            ));
        }
        if !peer.online {
            return Err(unavailable("Tailscale peer is offline"));
        }
        Ok(peer)
    }
}

impl Device {
    pub fn dns(&self) -> &str {
        let name = self.name.strip_suffix('.').unwrap_or(&self.name);
        if dns_name(name) { name } else { "" }
    }

    fn assigned(&self) -> impl Iterator<Item = IpAddr> {
        let valid = !self.id.is_empty()
            && !self.expired
            && self.in_map
            && valid_through_grant(self.key_expiry.as_deref());
        self.ips
            .iter()
            .flatten()
            .copied()
            .filter(move |ip| valid && tailnet(*ip))
    }

    pub fn address(&self) -> Result<IpAddr> {
        self.assigned()
            .min_by_key(IpAddr::is_ipv6)
            .ok_or_else(|| unavailable(IDENTITY))
    }

    pub fn source_for(&self, target: IpAddr) -> Result<IpAddr> {
        self.assigned()
            .find(|ip| ip.is_ipv4() == target.is_ipv4())
            .ok_or_else(|| unavailable("no local Tailscale address in the server's address family"))
    }

    pub fn node(&self) -> String {
        fingerprint(self.id.as_bytes())
    }

    #[cfg(target_os = "linux")]
    pub fn local_identity(&self, endpoint: SocketAddr, deadline: Instant) -> Result<Identity> {
        self.identify(endpoint, Subject::Local, deadline)
    }

    pub fn peer_identity(&self, endpoint: SocketAddr, deadline: Instant) -> Result<Identity> {
        self.identify(endpoint, Subject::Peer, deadline)
    }

    fn identify(
        &self,
        endpoint: SocketAddr,
        subject: Subject,
        deadline: Instant,
    ) -> Result<Identity> {
        let answer: WhoIs = query(&["whois", "--json", &endpoint.to_string()], deadline)?;
        self.verified(endpoint.ip(), answer, subject)
    }

    fn verified(&self, ip: IpAddr, answer: WhoIs, subject: Subject) -> Result<Identity> {
        let node = answer.node;
        let mask = if ip.is_ipv4() { 32 } else { 128 };
        let approved = match subject {
            #[cfg(target_os = "linux")]
            Subject::Local => node.machine_authorized == Some(true) && node.online != Some(false),
            Subject::Peer => node.online == Some(true) && node.machine_authorized != Some(false),
        };
        if !self.assigned().any(|v| v == ip)
            || !self.online
            || !approved
            || self.key.is_empty()
            || node.key != self.key
            || node.expired
            || !valid_through_grant(node.key_expiry.as_deref())
            || node.unsigned
            || node.stable_id != self.id
            || node.user != self.user
            || answer.profile.id != self.user
            || node.tags.as_deref().unwrap_or_default() != self.tags.as_deref().unwrap_or_default()
            || !node.addresses.contains(&format!("{ip}/{mask}"))
        {
            return Err(unavailable(IDENTITY));
        }
        let owned = self.user != 0
            && !answer.profile.login.is_empty()
            && answer.profile.login != "tagged-devices"
            && node.tags.as_ref().is_none_or(Vec::is_empty);
        Ok(Identity {
            node: self.node(),
            key: fingerprint(self.key.as_bytes()),
            owner: owned.then_some(self.user),
            tags: node.tags.unwrap_or_default(),
        })
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Identity {
    pub node: String,
    key: String,
    pub owner: Option<u64>,
    tags: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn device(id: &str, ip: &str, name: &str) -> Value {
        json!({
            "ID": id, "PublicKey":"test-key", "TailscaleIPs": [ip], "DNSName": name,
            "Online": true, "InNetworkMap": true, "UserID": 42
        })
    }

    fn network() -> Network {
        serde_json::from_value(json!({
            "TUN": true, "BackendState": "Running", "HaveNodeKey":true,
            "Self": device("local", "100.67.7.1", "mac.example.ts.net."),
            "Peer": {
                "other": device("other", "100.67.7.2", "build.example.ts.net."),
                "untrusted": device("bad", "203.0.113.1", "public.example.ts.net.")
            }
        }))
        .unwrap()
    }

    #[test]
    fn only_unambiguous_live_daemon_devices_are_targets() {
        let mut n = network();
        assert!(n.running().is_ok());
        for target in [
            "build",
            "BUILD.example.ts.net",
            "build.example.ts.net.",
            "100.67.7.2",
        ] {
            assert_eq!(n.resolve(target).unwrap().id, "other");
        }
        for target in [
            "mac",
            "100.67.7.1",
            "127.0.0.1",
            "100.67.7.3",
            "build:22",
            "public",
            "203.0.113.1",
            "example.net",
            "",
        ] {
            assert!(n.resolve(target).is_err(), "{target}");
        }
        n.peers.as_mut().unwrap().insert(
            "duplicate".into(),
            serde_json::from_value(device("duplicate", "100.67.7.3", "build.other.ts.net."))
                .unwrap(),
        );
        assert!(n.resolve("build").is_err());
        let peer = n.peers.as_mut().unwrap().get_mut("other").unwrap();
        peer.online = false;
        assert!(n.resolve("100.67.7.2").is_err());
        n.state = "Stopped".into();
        assert!(n.running().is_err());
    }

    #[test]
    fn a_reassigned_name_or_address_does_not_follow_another_node() {
        use crate::remote::profiles::Profile;
        let mut n = network();
        for address in ["build", "100.67.7.2"] {
            let profile = Profile::new(n.resolve(address).unwrap(), address, "test-pin").unwrap();
            assert!(profile.resolve(&n).is_ok());
            n.peers
                .as_mut()
                .unwrap()
                .get_mut("other")
                .unwrap()
                .id
                .push('x');
            assert!(profile.resolve(&n).is_err());
        }
    }

    #[test]
    fn a_dual_stack_client_uses_its_assigned_ipv6_for_an_ipv6_host() {
        let mut n = network();
        let source = "fd7a:115c:a1e0::10".parse().unwrap();
        let host = "fd7a:115c:a1e0::20".parse().unwrap();
        n.local.ips.as_mut().unwrap().push(source);
        n.peers.as_mut().unwrap().get_mut("other").unwrap().ips = Some(vec![host]);
        let destination = n.resolve("build").unwrap().address().unwrap();
        assert_eq!(destination, host);
        assert_eq!(n.local.source_for(destination).unwrap(), source);
        let proof: WhoIs = serde_json::from_value(json!({
            "UserProfile":{"ID":42,"LoginName":"owner@example.test"},
            "Node":{"StableID":"local","User":42,"Addresses":["fd7a:115c:a1e0::10/128"],"Key":"test-key","Online":true}
        })).unwrap();
        assert!(n.local.verified(source, proof, Subject::Peer).is_ok());
        assert!(n.resolve("fd7a:115c:a1e0::21").is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn owner_policy_requires_a_user_and_node_policy_never_grants_the_whole_tag() {
        use crate::remote::sharing::Policy;
        let who = |node: &str, owner: Option<u64>| Identity {
            node: node.to_owned(),
            key: "test-key".into(),
            owner,
            tags: if owner.is_some() {
                vec![]
            } else {
                vec!["tag:test".into()]
            },
        };
        let host = who("host", Some(42));
        let user = who("laptop", Some(42));
        let other = who("other", Some(10));
        let tagged = who("client", None);
        let tagged_host = who("server", None);
        assert!(Policy::Owner.permits(&host, &user));
        assert!(!Policy::Owner.permits(&host, &host));
        assert!(!Policy::Owner.permits(&host, &other));
        assert!(!Policy::Owner.permits(&host, &tagged));
        assert!(!Policy::Owner.permits(&tagged_host, &tagged));
        let only = Policy::Node("client".into());
        assert!(only.permits(&tagged_host, &tagged));
        assert!(!only.permits(&host, &user));
        assert!(!only.permits(&tagged_host, &who("different", None)));
    }

    #[test]
    fn unavailable_or_stale_control_state_blocks_new_authorizations() {
        let mut n = network();
        n.health = Some(vec![
            "Unable to connect to the Tailscale coordination server".into(),
        ]);
        assert!(n.running().is_err());
        n.health = None;
        for expiry in ["invalid", "2001-12-31T23:59:59Z"] {
            n.local.key_expiry = Some(expiry.into());
            assert!(n.running().is_err());
        }
        n.local.key_expiry = Some("2100-01-01T00:00:00+01:00".into());
        assert!(n.running().is_ok());
    }

    #[test]
    fn the_daemon_deadline_applies_even_if_stdout_was_closed() {
        let mut hang = Command::new("/bin/sh");
        hang.args(["-c", "exec 1>&-; exec sleep 10"]);
        let started = Instant::now();
        assert_eq!(
            run(hang, started + Duration::from_millis(100))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn whois_must_match_the_actual_peer_and_be_current() {
        let n = network();
        let peer = n.resolve("build").unwrap();
        let proof = json!({
            "UserProfile": {"ID":42,"LoginName":"owner@example.test"},
            "Node":{"StableID":"other","User":42,"Addresses":["100.67.7.2/32"], "Key":"test-key", "Online":true}
        });
        let verify = |p: Value| {
            serde_json::from_value(p).ok().and_then(|p| {
                peer.verified(peer.address().unwrap(), p, Subject::Peer)
                    .ok()
            })
        };
        assert_eq!(verify(proof.clone()).unwrap().owner, Some(42));
        for (field, value) in [
            ("StableID", json!("not-the-target")),
            ("Key", json!("wrong-key")),
            ("Online", Value::Null),
            ("Online", json!(false)),
            ("User", json!(43)),
            ("Tags", json!(["tag:client"])),
            ("Addresses", json!(["100.67.7.2/24"])),
            ("Addresses", json!(["100.67.7.3/32"])),
            ("MachineAuthorized", json!(false)),
            ("Expired", json!(true)),
            ("KeyExpiry", json!("2001-12-31T23:59:59Z")),
            ("UnsignedPeerAPIOnly", json!(true)),
        ] {
            let mut changed = proof.clone();
            changed["Node"][field] = value;
            assert!(verify(changed).is_none(), "{field}");
        }
        for user in [
            Value::Null,
            json!({}),
            json!({"ID":7,"LoginName":"owner@example.test"}),
        ] {
            let mut changed = proof.clone();
            changed["UserProfile"] = user;
            assert!(verify(changed).is_none());
        }
        let mut tagged = proof;
        tagged["UserProfile"]["LoginName"] = json!("tagged-devices");
        assert_eq!(verify(tagged).unwrap().owner, None);
    }
}

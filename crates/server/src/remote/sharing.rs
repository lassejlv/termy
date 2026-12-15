use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use rustls::ServerConfig;
use socket2::SockRef;

use super::tailscale::{Identity, Network, tailnet};
use super::{PORT, protocol, tls, unavailable, validate_fingerprint};
use crate::command::Op;
use crate::host::Server;
use crate::local;
use crate::output::{Failure, Output, Reply, Result, Sharing};
use crate::wire;

const MAX_CONNECTIONS: usize = 8;
const DENIED: &str = "Tailscale access denied";
const AUTH_WINDOW: Duration = Duration::from_secs(2);

#[derive(PartialEq, Eq)]
pub(super) enum Policy {
    Owner,
    Node(String),
}

impl Policy {
    pub(super) fn permits(&self, host: &Identity, peer: &Identity) -> bool {
        host.node != peer.node
            && match self {
                Self::Owner => host.owner.is_some() && peer.owner == host.owner,
                Self::Node(id) => &peer.node == id,
            }
    }
}

struct Binding {
    host: Identity,
    endpoint: SocketAddr,
    home: PathBuf,
    policy: Policy,
    tls: Arc<ServerConfig>,
    pin: String,
    revoked: AtomicBool,
}

impl Binding {
    fn network(&self) -> Result<Network> {
        let net = Network::read()?;
        if net.local.local_identity(self.endpoint)? != self.host {
            return Err(unavailable(DENIED));
        }
        Ok(net)
    }

    fn authorize(&self, tcp: &TcpStream) -> Result<Identity> {
        let addr = tcp.peer_addr()?;
        if self.revoked.load(Ordering::Acquire)
            || !tailnet(addr.ip())
            || tcp.local_addr()? != self.endpoint
            || SockRef::from(tcp).device()?.as_deref() != Some(b"tailscale0")
        {
            return Err(unavailable(DENIED));
        }
        let net = self.network()?;
        let peer = net.resolve(&addr.ip().to_string())?.peer_identity(addr)?;
        if self.revoked.load(Ordering::Acquire) || !self.policy.permits(&self.host, &peer) {
            return Err(unavailable(DENIED));
        }
        Ok(peer)
    }

    fn describe(&self, available: bool) -> Sharing {
        Sharing {
            address: self.endpoint.ip().to_string(),
            port: self.endpoint.port(),
            pin: self.pin.clone(),
            policy: match self.policy {
                Policy::Owner => "owner",
                Policy::Node(_) => "one node",
            },
            available,
        }
    }
}

struct Client {
    tcp: TcpStream,
    cancelled: AtomicBool,
}

impl Client {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.tcp.shutdown(Shutdown::Both);
    }

    fn handle(&self, binding: &Binding, server: &Server) -> Result<()> {
        let peer = binding.authorize(&self.tcp)?;
        let mut stream = tls::server::accept(self.tcp.try_clone()?, Arc::clone(&binding.tls))?;
        let mut frame = Vec::new();
        wire::receive(&mut stream, &mut frame, wire::REQUEST_LIMIT)?;
        let refresh = || {
            let until = Instant::now() + AUTH_WINDOW;
            if binding.authorize(&self.tcp)? != peer || Instant::now() >= until {
                return Err(unavailable(DENIED));
            }
            Ok(Some(until))
        };
        let mut valid_until = refresh()?;
        let (req, input) = protocol::decode(&frame, &binding.home)?;
        let json = req.json;
        let invalid_cwd = if let Op::Create(_, open) = &req.op
            && let Some(path) = &open.cwd
        {
            let valid = path.is_absolute() && path.is_dir();
            valid_until = refresh()?;
            !valid
        } else {
            false
        };
        let result = if invalid_cwd {
            Err(Failure::invalid("not a directory on the server"))
        } else if req.waits() {
            self.tcp.set_read_timeout(Some(AUTH_WINDOW))?;
            let done = AtomicBool::new(false);
            thread::scope(|scope| {
                thread::Builder::new()
                    .name("termy-revoke".into())
                    .spawn_scoped(scope, || {
                        self.monitor(&done, binding, &peer);
                        if !done.load(Ordering::Acquire) {
                            self.cancel();
                            server.cancel(&self.cancelled);
                        }
                    })?;
                let result = server.execute(req, input, &self.cancelled, valid_until);
                done.store(true, Ordering::Release);
                let _ = self.tcp.shutdown(Shutdown::Read);
                Ok::<_, io::Error>(result)
            })?
        } else {
            server.execute(req, input, &self.cancelled, valid_until)
        };
        let reply = Reply::render(result, json);
        if self.cancelled.load(Ordering::Acquire) || binding.authorize(&self.tcp)? != peer {
            return Err(unavailable(DENIED));
        }
        stream.sock.start_frame();
        stream.write_all(&[u8::from(reply.failed), reply.exit])?;
        wire::send(&mut stream, reply.text.as_bytes())?;
        stream.flush()?;
        Ok(())
    }

    fn monitor(&self, done: &AtomicBool, binding: &Binding, expected: &Identity) {
        while !done.load(Ordering::Acquire) {
            let Err(err) = (&self.tcp).read(&mut [0]) else {
                break;
            };
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if !matches!(
                err.kind(),
                io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
            ) || !binding
                .authorize(&self.tcp)
                .is_ok_and(|who| &who == expected)
            {
                break;
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Connector {
    generation: u64,
    active: Option<Share>,
}

struct Share {
    binding: Arc<Binding>,
    listener: TcpListener,
    accepting: thread::JoinHandle<()>,
    clients: Arc<Mutex<Vec<Weak<Client>>>>,
}

impl Share {
    fn start(
        server: Arc<Server>,
        policy: Policy,
        endpoint: SocketAddr,
        host: Identity,
    ) -> Result<Self> {
        let home = local::private::absolute("HOME")
            .filter(|p| p.is_dir())
            .ok_or_else(|| unavailable("set HOME to a directory on the server"))?;
        let socket = tls::socket(endpoint)
            .map_err(|_| unavailable("cannot bind the local Tailscale address on tailscale0"))?;
        let (tls, pin) = tls::server::config()?;
        let binding = Arc::new(Binding {
            host,
            endpoint,
            home,
            policy,
            tls,
            pin,
            revoked: AtomicBool::new(false),
        });
        socket.listen(16)?;
        let listener = TcpListener::from(socket);
        let incoming = listener.try_clone()?;
        let clients = Arc::new(Mutex::new(Vec::<Weak<Client>>::new()));
        let active = Arc::clone(&clients);
        let service = Arc::clone(&binding);
        let accepting = thread::Builder::new()
            .name("termy-share".into())
            .spawn(move || {
                for incoming in incoming.incoming() {
                    if service.revoked.load(Ordering::Acquire) {
                        break;
                    }
                    let tcp = match incoming {
                        Ok(tcp) => tcp,
                        Err(e)
                            if matches!(
                                e.kind(),
                                io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
                            ) =>
                        {
                            continue;
                        }
                        Err(e) if local::resource_limit(&e) => {
                            thread::sleep(std::time::Duration::from_millis(100));
                            continue;
                        }
                        Err(_) => break,
                    };
                    let mut active = active.lock().expect("remote clients");
                    active.retain(|client| client.strong_count() != 0);
                    if active.len() == MAX_CONNECTIONS {
                        continue;
                    }
                    let client = Arc::new(Client {
                        tcp,
                        cancelled: AtomicBool::new(false),
                    });
                    active.push(Arc::downgrade(&client));
                    let server = Arc::clone(&server);
                    let service = Arc::clone(&service);
                    let _ = thread::Builder::new()
                        .name("termy-remote".into())
                        .spawn(move || {
                            let _ = client.handle(&service, &server);
                        });
                }
            })?;
        Ok(Self {
            binding,
            listener,
            accepting,
            clients,
        })
    }

    fn stop(self) {
        self.binding.revoked.store(true, Ordering::Release);
        let _ = SockRef::from(&self.listener).shutdown(Shutdown::Both);
        let _ = self.accepting.join();
        for client in self
            .clients
            .lock()
            .expect("remote clients")
            .iter()
            .filter_map(Weak::upgrade)
        {
            client.cancel();
        }
    }
}

impl Server {
    pub(crate) fn local_status(&self) -> Output {
        let current = self
            .sharing
            .lock()
            .expect("sharing")
            .active
            .as_ref()
            .map(|share| (Arc::clone(&share.binding), !share.accepting.is_finished()));
        let details = current
            .map(|(binding, accepting)| binding.describe(accepting && binding.network().is_ok()));
        Output::server_status(Some(&self.world()), details.as_ref())
    }

    pub(crate) fn unshare(&self) {
        let mut sharing = self.sharing.lock().expect("sharing");
        sharing.generation = sharing.generation.wrapping_add(1);
        if let Some(share) = sharing.active.take() {
            share.stop();
            self.sharing_stopped();
        }
    }

    pub(crate) fn share(self: &Arc<Self>, node: Option<&str>) -> Result<Output> {
        if local::private::uid() == 0 {
            return Err(Failure::invalid("share as your normal user, not root"));
        }
        let generation = self.sharing.lock().expect("sharing").generation;
        let policy = if let Some(node) = node {
            validate_fingerprint(node)?;
            Policy::Node(node.to_owned())
        } else {
            Policy::Owner
        };
        let net = Network::read()?;
        let endpoint = SocketAddr::new(net.local.address()?, PORT);
        let host = net.local.local_identity(endpoint)?;
        if host.owner.is_none() && policy == Policy::Owner {
            return Err(unavailable(
                "this Tailscale node has no user owner; verify one client's termy remote identity and use --allow-node NODE",
            ));
        }
        let mut sharing = self.sharing.lock().expect("sharing");
        if self.stopping() || generation != sharing.generation {
            return Err(unavailable("sharing was cancelled"));
        }
        let share = if let Some(existing) = &sharing.active {
            if policy != existing.binding.policy
                || existing.accepting.is_finished()
                || existing.binding.host != host
                || existing.binding.endpoint != endpoint
            {
                return Err(unavailable(
                    "run termy server unshare before changing sharing policy or restarting sharing",
                ));
            }
            existing
        } else {
            let share = Share::start(Arc::clone(self), policy, endpoint, host)?;
            self.world().connected();
            sharing.active.insert(share)
        };
        let details = share.binding.describe(true);
        Ok(Output::server_status(Some(&self.world()), Some(&details)))
    }
}

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls13_signature_with_raw_key};
use rustls::pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error, SignatureScheme, StreamOwned,
};
use socket2::{Domain, Socket, TcpKeepalive, Type};

use super::{ConnectError, fingerprint, unavailable};
use crate::output::Result;

pub(super) const ALPN: &[u8] = b"termy-ctl/1";
pub(super) const VIEW: &[u8] = b"termy-view/1";
const TIMEOUT: Duration = Duration::from_secs(10);
pub(super) type ClientStream = StreamOwned<ClientConnection, Transport>;

pub(super) fn socket(addr: SocketAddr) -> io::Result<Socket> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, None)?;
    #[cfg(target_os = "linux")]
    socket.bind_device(Some(b"tailscale0"))?;
    if addr.is_ipv6() {
        socket.set_only_v6(true)?;
    }
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    Ok(socket)
}

pub(super) struct Transport {
    pub tcp: TcpStream,
    deadline: Option<Instant>,
}

impl Transport {
    pub(super) fn new(tcp: TcpStream) -> io::Result<Self> {
        tcp.set_nodelay(true)?;
        socket2::SockRef::from(&tcp).set_tcp_keepalive(
            &TcpKeepalive::new()
                .with_time(Duration::from_secs(30))
                .with_interval(Duration::from_secs(10)),
        )?;
        Ok(Self {
            tcp,
            deadline: Some(Instant::now() + TIMEOUT),
        })
    }

    pub fn start_frame(&mut self) {
        self.deadline = Some(Instant::now() + TIMEOUT);
    }

    pub fn bound_read(&mut self) {
        if self.deadline.is_none() {
            self.start_frame();
        }
    }

    pub fn write_before(&mut self, bytes: &[u8], expires: Instant) -> io::Result<()> {
        let end = self.deadline;
        self.deadline = Some(end.map_or(expires, |deadline| deadline.min(expires)));
        let result = self.write_all(bytes);
        self.deadline = end;
        result
    }

    pub fn wait(&mut self, limit: Option<Duration>) {
        self.deadline = limit.map(|extra| Instant::now() + TIMEOUT + extra);
    }

    fn remaining(&self) -> io::Result<Option<Duration>> {
        self.deadline
            .map(|end| {
                end.checked_duration_since(Instant::now())
                    .filter(|d| !d.is_zero())
                    .ok_or_else(|| io::ErrorKind::TimedOut.into())
            })
            .transpose()
    }
}

impl Read for Transport {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.tcp.set_read_timeout(self.remaining()?)?;
        self.tcp.read(bytes)
    }
}

impl Write for Transport {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.tcp.set_write_timeout(self.remaining()?)?;
        self.tcp.write(bytes)
    }

    fn write_vectored(&mut self, bytes: &[io::IoSlice<'_>]) -> io::Result<usize> {
        self.tcp.set_write_timeout(self.remaining()?)?;
        self.tcp.write_vectored(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

#[derive(Debug)]
struct PinnedKey {
    pin: String,
    algorithms: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinnedKey {
    fn requires_raw_public_keys(&self) -> bool {
        true
    }

    fn verify_server_cert(
        &self,
        cert: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, Error> {
        if !chain.is_empty() || fingerprint(cert.as_ref()) != self.pin {
            return Err(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        Err(Error::General("TLS 1.3 required".into()))
    }

    fn verify_tls13_signature(
        &self,
        msg: &[u8],
        cert: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature_with_raw_key(
            msg,
            &SubjectPublicKeyInfoDer::from(cert.as_ref()),
            signature,
            &self.algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![SignatureScheme::ED25519]
    }
}

fn client_config(pin: &str, protocol: &[u8]) -> Result<ClientConfig> {
    let builder = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?;
    let verifier = PinnedKey {
        pin: pin.to_owned(),
        algorithms: builder.crypto_provider().signature_verification_algorithms,
    };
    let mut config = builder
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols.push(protocol.into());
    Ok(config)
}

pub(super) fn connect_for(
    tcp: TcpStream,
    pin: &str,
    protocol: &[u8],
) -> std::result::Result<ClientStream, ConnectError> {
    let config = client_config(pin, protocol)?;
    let name = ServerName::from(tcp.peer_addr()?.ip());
    let mut conn = ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)?;
    let mut sock = Transport::new(tcp)?;
    let incompatible =
        || ConnectError::Refused("incompatible remote Termy protocol; check both versions");
    conn.complete_io(&mut sock).map_err(|error| {
        match error.get_ref().and_then(|e| e.downcast_ref::<Error>()) {
            Some(
                Error::NoApplicationProtocol
                | Error::AlertReceived(rustls::AlertDescription::NoApplicationProtocol),
            ) => incompatible(),
            Some(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            )) => ConnectError::Refused(
                "server public key mismatch; verify the fingerprint on the host",
            ),
            _ => unavailable(
                "remote TLS handshake failed; check Tailscale access and Termy versions",
            )
            .into(),
        }
    })?;
    if conn.is_handshaking() || conn.alpn_protocol() != Some(protocol) {
        return Err(incompatible());
    }
    Ok(StreamOwned::new(conn, sock))
}

#[cfg(target_os = "linux")]
pub(super) mod server {
    use std::fs::OpenOptions;
    use std::os::unix::ffi::OsStrExt;

    use aws_lc_rs::rand::SystemRandom;
    use aws_lc_rs::signature::Ed25519KeyPair;
    use rustls::pki_types::PrivatePkcs8KeyDer;
    use rustls::server::AlwaysResolvesServerRawPublicKeys;
    use rustls::sign::CertifiedKey;
    use rustls::{ServerConfig, ServerConnection};

    use super::*;
    use crate::local::{Access, private};

    fn key() -> Result<PrivatePkcs8KeyDer<'static>> {
        let file = match std::env::var_os("TERMY_RUNTIME_DIR") {
            Some(dir) => format!("share-{}.key", fingerprint(dir.as_bytes())),
            None => "share.key".into(),
        };
        let path = private::state(Access::Create)?.join(file);
        let mut bytes = Vec::new();
        match private::file(&path, OpenOptions::new().read(true)) {
            Ok(f) => {
                f.take(4096).read_to_end(&mut bytes)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
                    .map_err(|_| unavailable("could not generate a sharing key"))?;
                crate::remote::profiles::publish(&path, key.as_ref())?;
                bytes.extend_from_slice(key.as_ref());
            }
            Err(e) => return Err(e.into()),
        }
        Ok(PrivatePkcs8KeyDer::from(bytes))
    }

    pub fn config() -> Result<(Arc<ServerConfig>, String)> {
        from_key(key()?)
    }

    fn from_key(key: PrivatePkcs8KeyDer<'_>) -> Result<(Arc<ServerConfig>, String)> {
        let key = rustls::crypto::aws_lc_rs::sign::any_eddsa_type(&key)
            .map_err(|_| unavailable("invalid private sharing key"))?;
        let spki = key
            .public_key()
            .ok_or_else(|| unavailable("missing sharing public key"))?;
        let pin = fingerprint(spki.as_ref());
        let public = CertificateDer::from(spki.as_ref().to_owned());
        let keys = CertifiedKey::new(vec![public], key);
        let mut config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(AlwaysResolvesServerRawPublicKeys::new(Arc::new(
                keys,
            ))));
        config.alpn_protocols = vec![ALPN.into(), VIEW.into()];
        config.send_tls13_tickets = 0;
        Ok((Arc::new(config), pin))
    }

    pub fn accept(
        tcp: TcpStream,
        config: Arc<ServerConfig>,
    ) -> Result<StreamOwned<ServerConnection, Transport>> {
        let mut conn = ServerConnection::new(config).map_err(io::Error::other)?;
        let mut sock = Transport::new(tcp)?;
        conn.complete_io(&mut sock)?;
        if conn.is_handshaking() || !matches!(conn.alpn_protocol(), Some(ALPN | VIEW)) {
            return Err(unavailable("incompatible remote Termy protocol"));
        }
        Ok(StreamOwned::new(conn, sock))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::net::TcpListener;
        use std::thread;

        fn service() -> (Arc<ServerConfig>, String) {
            let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
            from_key(PrivatePkcs8KeyDer::from(key.as_ref())).unwrap()
        }

        #[test]
        fn the_pinned_service_must_prove_it_holds_the_private_key() {
            let (config, pin) = service();
            let (_, wrong) = service();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            thread::scope(|scope| {
                scope.spawn(|| {
                    for allowed in [false, true] {
                        let (tcp, _) = listener.accept().unwrap();
                        let result = accept(tcp, Arc::clone(&config));
                        assert_eq!(result.is_ok(), allowed);
                        if let Ok(mut stream) = result {
                            stream.write_all(b"verified").unwrap();
                            stream.flush().unwrap();
                        }
                    }
                });
                assert!(connect_for(TcpStream::connect(addr).unwrap(), &wrong, ALPN).is_err());
                let mut stream =
                    connect_for(TcpStream::connect(addr).unwrap(), &pin, ALPN).unwrap();
                let mut reply = [0; 8];
                stream.read_exact(&mut reply).unwrap();
                assert_eq!(&reply, b"verified");
            });
        }

        #[test]
        fn absent_or_incompatible_alpn_never_enters_command_handling() {
            let (config, pin) = service();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            for versions in [
                vec![],
                vec![b"termy-ctl/2".to_vec()],
                vec![b"termy-view/2".to_vec()],
            ] {
                thread::scope(|scope| {
                    scope.spawn(|| {
                        let (tcp, _) = listener.accept().unwrap();
                        assert!(accept(tcp, Arc::clone(&config)).is_err());
                    });
                    let mut client = client_config(&pin, ALPN).unwrap();
                    client.alpn_protocols = versions;
                    let mut conn =
                        ClientConnection::new(Arc::new(client), ServerName::from(addr.ip()))
                            .unwrap();
                    let mut tcp = Transport::new(TcpStream::connect(addr).unwrap()).unwrap();
                    let _ = conn.complete_io(&mut tcp);
                });
            }
        }

        #[test]
        fn requesting_a_window_never_negotiates_control_on_an_older_host() {
            let (config, pin) = service();
            let mut old = (*config).clone();
            old.alpn_protocols = vec![ALPN.to_vec()];
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            thread::scope(|scope| {
                scope.spawn(|| {
                    let (tcp, _) = listener.accept().unwrap();
                    assert!(accept(tcp, Arc::new(old)).is_err());
                    let (tcp, _) = listener.accept().unwrap();
                    let stream = accept(tcp, config).unwrap();
                    assert_eq!(stream.conn.alpn_protocol(), Some(VIEW));
                });
                let older = connect_for(TcpStream::connect(addr).unwrap(), &pin, VIEW).err();
                let stream = connect_for(TcpStream::connect(addr).unwrap(), &pin, VIEW).unwrap();
                assert_eq!(stream.conn.alpn_protocol(), Some(VIEW));
                assert!(matches!(older, Some(ConnectError::Refused(_))), "{older:?}");
            });
        }

        #[test]
        fn simultaneous_window_bursts_drain_tls_records_in_order() {
            use crate::remote::stream::{self, Grant};

            fn exchange(conn: impl Into<rustls::Connection>, tcp: Transport) {
                let (mut reader, mut writer) = stream::split(conn.into(), tcp).unwrap();
                let grant = Grant::new(Instant::now() + TIMEOUT, &|| unreachable!());
                thread::scope(|scope| {
                    scope.spawn(|| {
                        for n in [1, 16364, 17, 1 << 20, 7, 61436, 3 << 20] {
                            let bytes = vec![n as u8; n];
                            writer.send(&bytes, &grant).unwrap();
                        }
                    });
                    let mut buf = Vec::new();
                    for n in [1usize, 16364, 17, 1 << 20, 7, 61436, 3 << 20] {
                        reader.receive(&mut buf, 3 << 20).unwrap();
                        assert_eq!(buf.len(), n);
                        assert!(buf.iter().all(|b| *b == n as u8));
                    }
                });
            }
            let (config, pin) = service();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            thread::scope(|scope| {
                scope.spawn(|| {
                    let (tcp, _) = listener.accept().unwrap();
                    let stream = accept(tcp, config).unwrap();
                    exchange(stream.conn, stream.sock);
                });
                let stream = connect_for(TcpStream::connect(addr).unwrap(), &pin, VIEW).unwrap();
                exchange(stream.conn, stream.sock);
            });
        }
    }
}

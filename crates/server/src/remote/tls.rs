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

use super::{fingerprint, unavailable};
use crate::output::Result;

const ALPN: &[u8] = b"termy-ctl/1";
const TIMEOUT: Duration = Duration::from_secs(10);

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
    fn new(tcp: TcpStream) -> io::Result<Self> {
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

fn client_config(pin: &str) -> Result<ClientConfig> {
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
    config.alpn_protocols.push(ALPN.into());
    Ok(config)
}

pub(super) fn connect(
    tcp: TcpStream,
    pin: &str,
) -> Result<StreamOwned<ClientConnection, Transport>> {
    let config = client_config(pin)?;
    let name = ServerName::from(tcp.peer_addr()?.ip());
    let mut conn = ClientConnection::new(Arc::new(config), name).map_err(io::Error::other)?;
    let mut sock = Transport::new(tcp)?;
    conn.complete_io(&mut sock).map_err(|error| {
        if matches!(
            error.get_ref().and_then(|e| e.downcast_ref::<Error>()),
            Some(Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure
            ))
        ) {
            unavailable("server public key mismatch; verify the fingerprint on the host")
        } else {
            unavailable("remote TLS handshake failed; check Tailscale access and Termy versions")
        }
    })?;
    if conn.is_handshaking() || conn.alpn_protocol() != Some(ALPN) {
        return Err(unavailable("incompatible remote Termy protocol"));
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
                if key.as_ref().len() as u64 > private::file_size_limit()? {
                    return Err(unavailable("file size limit too small for sharing key"));
                }
                let mut f = private::file(&path, OpenOptions::new().write(true).create_new(true))?;
                f.write_all(key.as_ref())?;
                f.sync_all()?;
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
        config.alpn_protocols.push(ALPN.into());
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
        if conn.is_handshaking() || conn.alpn_protocol() != Some(ALPN) {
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
                assert!(connect(TcpStream::connect(addr).unwrap(), &wrong).is_err());
                let mut stream = connect(TcpStream::connect(addr).unwrap(), &pin).unwrap();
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
            for versions in [vec![], vec![b"termy-ctl/2".to_vec()]] {
                thread::scope(|scope| {
                    scope.spawn(|| {
                        let (tcp, _) = listener.accept().unwrap();
                        assert!(accept(tcp, Arc::clone(&config)).is_err());
                    });
                    let mut client = client_config(&pin).unwrap();
                    client.alpn_protocols = versions;
                    let mut conn =
                        ClientConnection::new(Arc::new(client), ServerName::from(addr.ip()))
                            .unwrap();
                    let mut tcp = Transport::new(TcpStream::connect(addr).unwrap()).unwrap();
                    let _ = conn.complete_io(&mut tcp);
                });
            }
        }
    }
}

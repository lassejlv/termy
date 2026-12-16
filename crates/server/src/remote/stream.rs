use std::io::{self, BufRead, BufReader, Read, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustls::Connection;
use socket2::{SockRef, TcpKeepalive};

use super::tls::Transport;
use crate::output::Result;
use crate::wire;

pub(super) struct Grant<'a> {
    expires: Mutex<Instant>,
    renew: &'a (dyn Fn() -> Result<Instant> + Sync),
}

impl<'a> Grant<'a> {
    pub fn new(expires: Instant, renew: &'a (dyn Fn() -> Result<Instant> + Sync)) -> Self {
        Self {
            expires: Mutex::new(expires),
            renew,
        }
    }

    pub fn check(&self) -> io::Result<Instant> {
        let mut expires = self.expires.lock().expect("viewer authorization");
        if expires.saturating_duration_since(Instant::now()) < Duration::from_millis(100) {
            *expires = (self.renew)()
                .map_err(|e| io::Error::new(io::ErrorKind::PermissionDenied, e.message))?;
        }
        if Instant::now() >= *expires {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(*expires)
    }
}

pub(super) struct Reader {
    conn: Arc<Mutex<Connection>>,
    transport: BufReader<Transport>,
    expecting: bool,
}

pub(super) struct Writer {
    conn: Arc<Mutex<Connection>>,
    transport: Transport,
    ciphertext: Vec<u8>,
}

pub(super) fn split(conn: Connection, transport: Transport) -> io::Result<(Reader, Writer)> {
    let sender = Transport::new(transport.tcp.try_clone()?)?;
    let socket = SockRef::from(&transport.tcp);
    socket.set_tcp_keepalive(
        &TcpKeepalive::new()
            .with_time(Duration::from_secs(8))
            .with_interval(Duration::from_secs(3))
            .with_retries(3),
    )?;
    #[cfg(target_os = "linux")]
    socket.set_tcp_user_timeout(Some(Duration::from_secs(15)))?;
    let expecting = matches!(conn, Connection::Client(_));
    let conn = Arc::new(Mutex::new(conn));
    Ok((
        Reader {
            conn: Arc::clone(&conn),
            transport: BufReader::with_capacity(16 << 10, transport),
            expecting,
        },
        Writer {
            conn,
            transport: sender,
            ciphertext: Vec::new(),
        },
    ))
}

impl Reader {
    pub fn expect_frame(&mut self) {
        self.expecting = true;
    }

    pub fn receive(&mut self, buf: &mut Vec<u8>, limit: usize) -> io::Result<()> {
        if std::mem::take(&mut self.expecting) {
            self.transport.get_mut().start_frame();
        } else {
            self.transport.get_mut().wait(None);
        }
        let mut len = [0; 4];
        self.read_exact(&mut len[..1])?;
        self.transport.get_mut().start_frame();
        self.read_exact(&mut len[1..])?;
        let n = u32::from_le_bytes(len) as usize;
        if n == 0 || n > limit {
            return Err(wire::invalid());
        }
        buf.clear();
        buf.try_reserve(n).map_err(io::Error::other)?;
        buf.resize(n, 0);
        self.read_exact(buf)
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.conn.lock().expect("viewer TLS").reader().read(out) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
            let mut bytes = self.transport.fill_buf()?;
            if bytes.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let mut conn = self.conn.lock().expect("viewer TLS");
            let n = conn.read_tls(&mut bytes)?;
            if n == 0 {
                return Err(wire::invalid());
            }
            self.transport.consume(n);
            self.transport.get_mut().bound_read();
            conn.process_new_packets().map_err(io::Error::other)?;
        }
    }
}

impl Writer {
    pub fn send(&mut self, data: &[u8], grant: &Grant<'_>) -> io::Result<()> {
        self.transport.start_frame();
        let size = u32::try_from(data.len()).map_err(|_| wire::invalid())?;
        let mut bytes = data;
        let mut header = Some(size.to_le_bytes());
        while !bytes.is_empty() {
            let expires = grant.check()?;
            self.ciphertext.clear();
            {
                let mut conn = self.conn.lock().expect("viewer TLS");
                if let Some(len) = header.take() {
                    conn.writer().write_all(&len)?;
                }
                let n = bytes.len().min(32 * 1024);
                conn.writer().write_all(&bytes[..n])?;
                bytes = &bytes[n..];
                while conn.wants_write() {
                    conn.write_tls(&mut self.ciphertext)?;
                }
            }
            self.transport.write_before(&self.ciphertext, expires)?;
        }
        Ok(())
    }
}

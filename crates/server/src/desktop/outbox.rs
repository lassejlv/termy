use std::collections::VecDeque;
use std::io;
use std::sync::{Condvar, Mutex};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::{
    net::{Shutdown, TcpStream},
    time::Duration,
};

use super::{DATA, MAX_WRITE, SIZE};
use crate::local::{self, Stream};

pub(crate) struct Outbox {
    pub(super) remote: bool,
    pending: Mutex<Pending>,
    ready: Condvar,
}

enum Socket {
    Local(Stream),
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    Remote(TcpStream),
}

#[derive(Default)]
struct Pending {
    socket: Option<Socket>,
    epoch: u64,
    queue: VecDeque<Vec<u8>>,
    bytes: usize,
    error: Option<String>,
    closed: bool,
}

impl Pending {
    fn disconnect(&mut self) {
        self.queue.clear();
        self.bytes = 0;
        match self.socket.take() {
            Some(Socket::Local(socket)) => local::disconnect(&socket),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            Some(Socket::Remote(tcp)) => {
                let _ = tcp.shutdown(Shutdown::Both);
            }
            None => {}
        }
    }
}

impl Outbox {
    pub(super) fn new(remote: bool) -> Self {
        Self {
            remote,
            pending: Mutex::default(),
            ready: Condvar::new(),
        }
    }

    pub(super) fn connect(&self, socket: Stream) -> io::Result<()> {
        let mut pending = self.pending.lock().expect("input queue");
        if pending.closed || self.remote {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        pending.socket = Some(Socket::Local(socket));
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn begin(&self, tcp: &TcpStream) -> io::Result<u64> {
        let mut pending = self.pending.lock().expect("input queue");
        if pending.closed || !self.remote || pending.socket.is_some() {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        pending.epoch = pending
            .epoch
            .checked_add(1)
            .ok_or_else(|| io::Error::other("too many connections"))?;
        pending.socket = Some(Socket::Remote(tcp.try_clone()?));
        Ok(pending.epoch)
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn pause(&self, epoch: u64) {
        let mut pending = self.pending.lock().expect("input queue");
        if epoch == pending.epoch {
            pending.disconnect();
            self.ready.notify_all();
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn retry_after(&self, delay: Duration) -> bool {
        let pending = self.pending.lock().expect("input queue");
        let (pending, _) = self
            .ready
            .wait_timeout_while(pending, delay, |p| !p.closed)
            .expect("input queue");
        !pending.closed
    }

    pub(super) fn close(&self) {
        let mut pending = self.pending.lock().expect("input queue");
        pending.closed = true;
        pending.disconnect();
        self.ready.notify_all();
    }

    pub(super) fn error(&self, reason: &str) {
        self.pending.lock().expect("input queue").error = Some(reason.to_owned());
    }

    pub(super) fn take_error(&self) -> Option<String> {
        self.pending.lock().expect("input queue").error.take()
    }

    pub(super) fn send(&self, epoch: u64, data: Vec<u8>) -> bool {
        let mut pending = self.pending.lock().expect("input queue");
        if pending.closed || epoch != pending.epoch || self.remote && pending.socket.is_none() {
            return false;
        }
        if self.remote && data[0] == DATA && data.len() > crate::command::INPUT_LIMIT + 5 {
            pending.error = Some("Remote input exceeds 1 MiB; nothing was sent".into());
            return false;
        }
        if data[0] == SIZE
            && let Some(old) = pending
                .queue
                .iter_mut()
                .rev()
                .find(|m| m.get(..5) == data.get(..5))
        {
            *old = data;
            return true;
        }
        if data.len() + pending.bytes > MAX_WRITE + 16 || pending.queue.len() >= 4096 {
            pending.error = Some("Server input queue is full; input was not sent".into());
            return false;
        }
        pending.bytes += data.len();
        pending.queue.push_back(data);
        self.ready.notify_one();
        true
    }

    pub(crate) fn next(&self, epoch: u64) -> Option<Vec<u8>> {
        let pending = self.pending.lock().expect("input queue");
        let mut pending = self
            .ready
            .wait_while(pending, |p| {
                p.epoch == epoch && p.queue.is_empty() && p.socket.is_some()
            })
            .expect("input queue");
        if epoch != pending.epoch {
            return None;
        }
        let data = pending.queue.pop_front()?;
        pending.bytes -= data.len();
        Some(data)
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use std::net::TcpListener;

    use super::*;

    #[test]
    fn disconnect_discards_unsent_actions_and_invalidates_previous_handles() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let tcp = || TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let outbox = Outbox::new(true);
        assert!(!outbox.send(0, vec![DATA]));
        let old = outbox.begin(&tcp()).unwrap();
        assert!(outbox.send(old, vec![super::super::TAB]));
        assert!(outbox.send(old, vec![DATA, 1]));
        outbox.pause(old);
        assert!(!outbox.send(old, vec![DATA]));
        let new = outbox.begin(&tcp()).unwrap();
        assert!(!outbox.send(old, vec![DATA]));
        assert!(outbox.send(new, vec![DATA, 2]));
        assert_eq!(outbox.next(old), None);
        assert_eq!(outbox.next(new), Some(vec![DATA, 2]));
        outbox.close();
        assert!(outbox.begin(&tcp()).is_err());
    }
}

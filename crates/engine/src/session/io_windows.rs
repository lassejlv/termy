//! The Windows IO threads. ConPTY pipes are synchronous and cannot be polled, so a reader
//! thread blocks in `ReadFile` on the console output, and a control thread blocks in
//! `WaitForMultipleObjects` on an input event and the process handle, with a timeout only
//! while a synchronized update is held or scrollback waits to be packed. Neither wakes
//! without work.

use std::io;
use std::mem;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::process::ExitStatus;
use std::ptr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use super::{Shared, Wake, commit_sync, feed, finish, io_timeout, lock, quiet, sync_timeout};
use crate::pty::{Pty, windows_sys as sys};

/// Bytes read and fed per terminal lock.
const CHUNK: usize = 64 * 1024;

pub(super) struct Io {
    /// Auto-reset event: pending input or shutdown.
    event: Arc<OwnedHandle>,
    reader: Option<JoinHandle<()>>,
    control: Option<JoinHandle<()>>,
}

impl Io {
    pub(super) fn start(shared: &Arc<Shared>, pty: &Arc<Pty>, wake: Wake) -> io::Result<Io> {
        // SAFETY: an unnamed auto-reset event, initially unsignalled.
        let event = unsafe { sys::CreateEventW(ptr::null_mut(), 0, 0, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateEventW returned a fresh handle we own.
        let event = Arc::new(unsafe { OwnedHandle::from_raw_handle(event) });
        // Both threads wake the consumer: the reader for output, the control thread when a
        // held synchronized update times out.
        let wake = Arc::new(Mutex::new(wake));
        let reader = {
            let (shared, pty, event) = (Arc::clone(shared), Arc::clone(pty), Arc::clone(&event));
            let wake = Arc::clone(&wake);
            thread::Builder::new()
                .name("termy-io".into())
                .spawn(move || read_loop(&shared, &pty, &event, &|| (lock(&wake))()))?
        };
        let control = {
            let (shared, pty, event) = (Arc::clone(shared), Arc::clone(pty), Arc::clone(&event));
            thread::Builder::new()
                .name("termy-io-control".into())
                .stack_size(64 * 1024)
                .spawn(move || control_loop(&shared, &pty, &event, &|| (lock(&wake))()))
        };
        let control = match control {
            Ok(control) => control,
            Err(e) => {
                pty.hang_up();
                let _ = reader.join();
                return Err(e);
            }
        };
        Ok(Io {
            event,
            reader: Some(reader),
            control: Some(control),
        })
    }

    /// Pipe writes can block, so input always goes through the control thread.
    pub(super) fn write_now(&self, _pty: &Pty, _bytes: &[u8]) -> usize {
        0
    }

    pub(super) fn poke(&self) {
        signal(&self.event);
    }

    /// Stops both threads; `shutdown` is already set. Closing the console ends the reader's
    /// `ReadFile` with EOF and terminates the child if it is still running.
    pub(super) fn stop(&mut self, pty: &Pty) {
        self.poke();
        if let Some(control) = self.control.take() {
            // SAFETY: the join handle owns a live thread handle. Close the console
            // before joining as well, covering a write starting after cancellation.
            unsafe { sys::CancelSynchronousIo(control.as_raw_handle()) };
            pty.hang_up();
            let _ = control.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn signal(event: &OwnedHandle) {
    // SAFETY: the event handle is open while any `Arc` to it lives.
    unsafe { sys::SetEvent(event.as_raw_handle()) };
}

fn read_loop(shared: &Shared, pty: &Pty, event: &OwnedHandle, wake: &dyn Fn()) {
    let mut buf = vec![0u8; CHUNK];
    loop {
        match pty.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                // Replies to send, or a held update whose timeout the control thread keeps.
                if feed(shared, &buf[..n], wake) || sync_timeout(shared).is_some() {
                    signal(event);
                }
            }
        }
    }
    // EOF: the console closed, after the child exited (control thread) or on drop.
    if shared.shutdown.load(Ordering::Acquire) {
        return;
    }
    let status = pty.wait().unwrap_or_else(|_| ExitStatus::from_raw(1));
    finish(shared, status, wake);
}

fn control_loop(shared: &Shared, pty: &Pty, event: &OwnedHandle, wake: &dyn Fn()) {
    let handles = [event.as_raw_handle(), pty.process_handle()];
    let mut batch = std::collections::VecDeque::new();
    loop {
        let timeout = io_timeout(shared).map_or(sys::INFINITE, |t| {
            t.as_millis().clamp(1, sys::INFINITE as u128 - 1) as sys::Dword
        });
        // SAFETY: both handles stay open for the lifetime of this thread.
        let woke = unsafe { sys::WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout) };
        if woke != sys::WAIT_OBJECT_0 && woke != sys::WAIT_TIMEOUT
            || shared.shutdown.load(Ordering::Acquire)
        {
            break;
        }
        commit_sync(shared, wake);
        if woke == sys::WAIT_TIMEOUT {
            quiet(shared, wake);
        }
        mem::swap(&mut *lock(&shared.pending), &mut batch);
        if !batch.is_empty() && pty.write_all(batch.make_contiguous()).is_err() {
            break;
        }
        batch.clear();
    }
    // The child exited (or waiting failed): close the console so the reader drains the last
    // output and sees EOF.
    pty.hang_up();
}

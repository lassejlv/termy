//! The parser's view of the terminal.

use super::Terminal;
use crate::parser::{Params, Perform};

/// Adapts the terminal to the parser without making `Perform` part of its public API.
pub(super) struct Handler<'a>(pub(super) &'a mut Terminal);

impl Perform for Handler<'_> {
    #[inline]
    fn paused(&mut self) -> bool {
        self.0.take_sync_pause() || self.0.graphics.pending.is_some()
    }

    #[inline]
    fn print(&mut self, c: char) {
        self.0.print(c);
    }

    #[inline]
    fn print_ascii(&mut self, bytes: &[u8]) {
        self.0.print_ascii(bytes);
    }

    #[inline]
    fn print_utf8(&mut self, bytes: &[u8]) -> usize {
        self.0.print_utf8(bytes)
    }

    fn execute(&mut self, byte: u8) {
        self.0.finish_cluster();
        self.0.execute(byte);
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8) {
        // SGR changes the next pen without moving the base of an open grapheme.
        if action != b'm' || !intermediates.is_empty() || ignore {
            self.0.finish_cluster();
        }
        if !ignore {
            self.0.csi(params, intermediates, action);
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, byte: u8) {
        self.0.finish_cluster();
        if !ignore {
            self.0.esc(intermediates, byte);
        }
    }

    fn osc_dispatch(&mut self, data: &[u8], bell_terminated: bool) {
        self.0.finish_cluster();
        self.0.osc(data, bell_terminated);
    }

    fn hook(&mut self, params: &Params, intermediates: &[u8], ignore: bool, action: u8) {
        self.0.finish_cluster();
        self.0.dcs_hook(params, intermediates, ignore, action);
    }

    fn put(&mut self, byte: u8) {
        self.0.dcs_put(&[byte]);
    }

    fn put_bytes(&mut self, bytes: &[u8]) {
        self.0.dcs_put(bytes);
    }

    fn unhook(&mut self) {
        self.0.dcs_unhook();
    }

    fn apc_dispatch(&mut self, data: &[u8]) {
        self.0.finish_cluster();
        self.0.apc(data);
    }
}

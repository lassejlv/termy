//! Kitty keyboard protocol flag stack (`CSI > u`, `CSI < u`, `CSI = u`, `CSI ? u`).

const DEPTH: usize = 8;

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct KittyFlags {
    stack: [u8; DEPTH],
    len: u8,
}

impl KittyFlags {
    pub fn current(&self) -> u8 {
        if self.len == 0 {
            0
        } else {
            self.stack[self.len as usize - 1]
        }
    }

    /// Pushes `flags`; a full stack drops its oldest entry.
    pub fn push(&mut self, flags: u8) {
        if self.len as usize == DEPTH {
            self.stack.copy_within(1.., 0);
            self.len -= 1;
        }
        self.stack[self.len as usize] = flags;
        self.len += 1;
    }

    pub fn pop(&mut self, n: u16) {
        self.len = self.len.saturating_sub(n.min(DEPTH as u16) as u8);
    }

    /// `CSI = flags ; mode u`: 1 replaces, 2 sets bits, 3 clears bits.
    pub fn modify(&mut self, flags: u8, mode: u16) {
        let current = self.current();
        let new = match mode {
            2 => current | flags,
            3 => current & !flags,
            _ => flags,
        };
        if self.len == 0 {
            self.push(new);
        } else {
            self.stack[self.len as usize - 1] = new;
        }
    }
}

crate::snapshot::record!(KittyFlags { stack, len }, |v| v.len as usize <= DEPTH);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_semantics() {
        let mut k = KittyFlags::default();
        assert_eq!(k.current(), 0);
        k.push(1);
        k.push(3);
        assert_eq!(k.current(), 3);
        k.modify(4, 2);
        assert_eq!(k.current(), 7);
        k.modify(1, 3);
        assert_eq!(k.current(), 6);
        k.pop(1);
        assert_eq!(k.current(), 1);
        k.pop(5);
        assert_eq!(k.current(), 0);
        for i in 0..10 {
            k.push(i);
        }
        assert_eq!(k.current(), 9);
        k.pop(7);
        assert_eq!(k.current(), 2);
    }
}

//! Portable snapshot framing and checked field codecs. No Rust object layout is persisted.

use std::fmt;

/// Wire version written and accepted by this engine.
pub const SNAPSHOT_VERSION: u32 = 1;
const MAGIC: &[u8; 8] = b"TERMYBIN";
const HEADER: usize = 24;
const MAX_BYTES: usize = 512 << 20;
const MAX_MEMORY: usize = 768 << 20;

/// A snapshot could not be written or safely restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotError {
    /// Not a Termy binary snapshot.
    Magic,
    /// The wire version is not supported.
    Version,
    /// A field ended prematurely.
    Truncated,
    /// Checksum, field or cross-reference validation failed.
    Invalid,
    /// A resource limit would be exceeded.
    Limit,
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Magic => "not a Termy snapshot",
            Self::Version => "unsupported snapshot version",
            Self::Truncated => "truncated snapshot",
            Self::Invalid => "corrupt snapshot",
            Self::Limit => "snapshot exceeds resource limits",
        })
    }
}

impl std::error::Error for SnapshotError {}
pub(crate) type Result<T> = std::result::Result<T, SnapshotError>;

pub(crate) fn check(valid: bool) -> Result<()> {
    valid.then_some(()).ok_or(SnapshotError::Invalid)
}

pub(crate) fn limit(valid: bool) -> Result<()> {
    valid.then_some(()).ok_or(SnapshotError::Limit)
}

fn checksum(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

pub(crate) struct Writer {
    bytes: Vec<u8>,
    full: bool,
    remaining: usize,
}

impl Writer {
    pub fn new() -> Self {
        Self {
            bytes: vec![0; HEADER],
            full: false,
            remaining: MAX_MEMORY,
        }
    }

    pub fn put<T: Wire>(&mut self, value: &T) {
        value.encode(self);
    }

    pub fn charge(&mut self, n: usize, width: usize) {
        if n > self.remaining / width {
            self.full = true;
        } else {
            self.remaining -= n * width;
        }
    }

    pub fn raw(&mut self, data: &[u8]) {
        if self.full || data.len() > MAX_BYTES - self.bytes.len() {
            self.full = true;
        } else {
            self.bytes.extend_from_slice(data);
        }
    }

    pub fn finish(mut self) -> Result<Vec<u8>> {
        limit(!self.full)?;
        let size = self.bytes.len() as u32;
        let hash = checksum(&self.bytes[HEADER..]);
        self.bytes[..8].copy_from_slice(MAGIC);
        self.bytes[8..12].copy_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
        self.bytes[12..16].copy_from_slice(&size.to_le_bytes());
        self.bytes[16..24].copy_from_slice(&hash.to_le_bytes());
        Ok(self.bytes)
    }
}

pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    remaining: usize,
    pub blob_limit: usize,
}

impl<'a> Reader<'a> {
    pub fn open(bytes: &'a [u8]) -> Result<Self> {
        limit(bytes.len() <= MAX_BYTES)?;
        let mut r = Self {
            bytes,
            remaining: MAX_MEMORY,
            blob_limit: 86 << 20,
        };
        if r.take(8)? != MAGIC {
            return Err(SnapshotError::Magic);
        }
        if r.get::<u32>()? != SNAPSHOT_VERSION {
            return Err(SnapshotError::Version);
        }
        let len = r.get::<u32>()? as usize;
        limit(len <= MAX_BYTES)?;
        if len > bytes.len() {
            return Err(SnapshotError::Truncated);
        }
        check(len == bytes.len() && r.get::<u64>()? == checksum(r.bytes))?;
        Ok(r)
    }

    pub fn finish(self) -> Result<()> {
        check(self.bytes.is_empty())
    }

    pub fn require(&self, bytes: usize) -> Result<()> {
        if bytes > self.bytes.len() {
            Err(SnapshotError::Truncated)
        } else {
            Ok(())
        }
    }

    pub fn get<T: Wire>(&mut self) -> Result<T> {
        T::decode(self)
    }

    pub fn charge(&mut self, n: usize, width: usize) -> Result<()> {
        limit(n <= self.remaining / width)?;
        self.remaining -= n * width;
        Ok(())
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (data, rest) = self
            .bytes
            .split_at_checked(n)
            .ok_or(SnapshotError::Truncated)?;
        self.bytes = rest;
        Ok(data)
    }

    pub fn count(&mut self, max: usize) -> Result<usize> {
        let n = self.get::<usize>()?;
        limit(n <= max)?;
        check(n <= self.bytes.len())?;
        Ok(n)
    }
}

pub(crate) trait Wire: Sized {
    const MAX_COUNT: usize = 1 << 20;
    const SLOT: usize = if size_of::<Self>() < 16 {
        16
    } else {
        size_of::<Self>()
    };
    fn encode(&self, w: &mut Writer);
    fn decode(r: &mut Reader<'_>) -> Result<Self>;

    fn encode_slice(items: &[Self], w: &mut Writer) {
        for item in items {
            w.put(item);
        }
    }

    fn decode_vec(r: &mut Reader<'_>) -> Result<Vec<Self>> {
        let n = r.count(Self::MAX_COUNT)?;
        r.charge(n, Self::SLOT)?;
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            items.push(r.get()?);
        }
        Ok(items)
    }
}

macro_rules! number {
    ($($ty:ty),+) => {$(
        impl Wire for $ty {
            fn encode(&self, w: &mut Writer) { w.raw(&self.to_le_bytes()); }
            fn decode(r: &mut Reader<'_>) -> Result<Self> {
                let mut bytes = [0; size_of::<Self>()];
                bytes.copy_from_slice(r.take(size_of::<Self>())?);
                Ok(Self::from_le_bytes(bytes))
            }
        }
    )+};
}
number!(u16, u64, i32, i64, f32);

impl Wire for u32 {
    const MAX_COUNT: usize = 100_000_000;
    const SLOT: usize = 4;
    fn encode(&self, w: &mut Writer) {
        w.raw(&self.to_le_bytes());
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let mut b = [0; 4];
        b.copy_from_slice(r.take(4)?);
        Ok(Self::from_le_bytes(b))
    }
    fn decode_vec(r: &mut Reader<'_>) -> Result<Vec<Self>> {
        let n = r.count(Self::MAX_COUNT.min(r.blob_limit / 4))?;
        r.charge(n, 4)?;
        Ok(r.take(n * 4)?
            .as_chunks::<4>()
            .0
            .iter()
            .map(|v| Self::from_le_bytes(*v))
            .collect())
    }
}

impl Wire for u8 {
    const MAX_COUNT: usize = MAX_BYTES;
    const SLOT: usize = 1;
    fn encode(&self, w: &mut Writer) {
        w.raw(&[*self]);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(r.take(1)?[0])
    }
    fn encode_slice(items: &[Self], w: &mut Writer) {
        w.raw(items);
    }
    fn decode_vec(r: &mut Reader<'_>) -> Result<Vec<Self>> {
        let n = r.count(r.blob_limit)?;
        r.charge(n, 1)?;
        Ok(r.take(n)?.to_vec())
    }
}

impl Wire for usize {
    fn encode(&self, w: &mut Writer) {
        match u32::try_from(*self) {
            Ok(n) => w.put(&n),
            Err(_) => w.full = true,
        }
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(r.get::<u32>()? as usize)
    }
}

impl Wire for char {
    fn encode(&self, w: &mut Writer) {
        w.put(&(*self as u32));
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        char::from_u32(r.get()?).ok_or(SnapshotError::Invalid)
    }
}

impl Wire for bool {
    fn encode(&self, w: &mut Writer) {
        w.put(&u8::from(*self));
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        match r.get::<u8>()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(SnapshotError::Invalid),
        }
    }
}

impl Wire for String {
    fn encode(&self, w: &mut Writer) {
        w.full |= self.len() > 16 << 20;
        w.charge(self.len(), 2);
        w.put(&self.len());
        w.raw(self.as_bytes());
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let len = r.count(16 << 20)?;
        r.charge(len, 2)?;
        Ok(std::str::from_utf8(r.take(len)?)
            .map_err(|_| SnapshotError::Invalid)?
            .to_owned())
    }
}

impl<T: Wire> Wire for Option<T> {
    fn encode(&self, w: &mut Writer) {
        w.put(&self.is_some());
        if let Some(value) = self {
            w.put(value);
        }
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        r.get::<bool>()?.then(|| r.get()).transpose()
    }
}

impl<T: Wire> Wire for Vec<T> {
    fn encode(&self, w: &mut Writer) {
        w.full |= self.len() > T::MAX_COUNT;
        w.charge(self.len(), T::SLOT);
        w.put(&self.len());
        T::encode_slice(self, w);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        T::decode_vec(r)
    }
}

impl<T: Wire, const N: usize> Wire for [T; N] {
    fn encode(&self, w: &mut Writer) {
        T::encode_slice(self, w);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        let v: Vec<T> = (0..N).map(|_| r.get()).collect::<Result<_>>()?;
        v.try_into().map_err(|_| SnapshotError::Invalid)
    }
}

impl<T: Wire> Wire for Box<T> {
    fn encode(&self, w: &mut Writer) {
        w.charge(1, size_of::<T>());
        w.put(&**self);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        r.charge(1, size_of::<T>())?;
        Ok(Box::new(r.get()?))
    }
}

impl<T: Wire> Wire for std::sync::Arc<T> {
    fn encode(&self, w: &mut Writer) {
        w.put(&**self);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(Self::new(r.get()?))
    }
}

impl Wire for Box<[u8]> {
    fn encode(&self, w: &mut Writer) {
        w.put(&self.len());
        w.raw(self);
    }
    fn decode(r: &mut Reader<'_>) -> Result<Self> {
        Ok(r.get::<Vec<u8>>()?.into_boxed_slice())
    }
}

macro_rules! tuple {
    ($($n:tt : $type:ident),+) => {
        impl<$($type: Wire),+> Wire for ($($type,)+) {
            fn encode(&self, w: &mut Writer) { $(w.put(&self.$n);)+ }
            fn decode(r: &mut Reader<'_>) -> Result<Self> {
                Ok(($(r.get::<$type>()?,)+))
            }
        }
    };
}
tuple!(0:A, 1:B);
tuple!(0:A, 1:B, 2:C);
tuple!(0:A, 1:B, 2:C, 3:D);

macro_rules! record {
    ($name:ty { $($field:ident),* $(,)? } $(default { $($skip:ident),* })? $(, |$v:ident| $valid:expr)?) => {
        impl crate::snapshot::Wire for $name {
            fn encode(&self, w: &mut crate::snapshot::Writer) { $(w.put(&self.$field);)* }
            fn decode(r: &mut crate::snapshot::Reader<'_>) -> crate::snapshot::Result<Self> {
                let value = Self { $($field: r.get()?,)* $($($skip: Default::default(),)*)? };
                $(let $v = &value;
                crate::snapshot::check($valid)?;)?
                Ok(value)
            }
        }
    };
}

macro_rules! tags {
    ($name:ty { $($variant:ident),+ $(,)? }) => {
        impl crate::snapshot::Wire for $name {
            fn encode(&self, w: &mut crate::snapshot::Writer) {
                enum Tag { $($variant,)+ }
                w.put(&(match self { $(Self::$variant => Tag::$variant,)+ } as u8));
            }
            fn decode(r: &mut crate::snapshot::Reader<'_>) -> crate::snapshot::Result<Self> {
                [$(Self::$variant),+].into_iter().nth(r.get::<u8>()? as usize)
                    .ok_or(crate::SnapshotError::Invalid)
            }
        }
    };
}
macro_rules! variants {
    ($name:ty { $($tag:literal => $variant:ident $(($($arg:ident),+))? $({$($field:ident),+})?),+ $(,)? }) => {
        impl crate::snapshot::Wire for $name {
            fn encode(&self, w: &mut crate::snapshot::Writer) {
                match self {
                    $(Self::$variant $(($($arg),+))? $({$($field),+})? => {
                        w.put(&($tag as u8));
                        $($(w.put($arg);)+)?
                        $($(w.put($field);)+)?
                    },)+
                }
            }
            fn decode(r: &mut crate::snapshot::Reader<'_>) -> crate::snapshot::Result<Self> {
                match r.get::<u8>()? {
                    $($tag => Ok(Self::$variant $(($(crate::snapshot::variants!(@read $arg r)),+))? $({$($field:r.get()?),+})?),)+
                    _ => Err(crate::SnapshotError::Invalid),
                }
            }
        }
    };
    (@read $arg:ident $r:ident) => { $r.get()? };
}
pub(crate) use {record, tags, variants};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Terminal, TerminalOptions};

    #[test]
    fn checksummed_bad_fields_and_excessive_lengths() {
        let mut w = Writer::new();
        w.put(&u32::MAX);
        let bytes = w.finish().unwrap();
        let mut r = Reader::open(&bytes).unwrap();
        assert_eq!(r.get::<Vec<u64>>(), Err(SnapshotError::Limit));
        let mut r = Reader::open(&bytes).unwrap();
        assert_eq!(r.charge(usize::MAX, 8), Err(SnapshotError::Limit));
        let mut w = Writer::new();
        w.put(&2u8);
        let bytes = w.finish().unwrap();
        assert_eq!(
            Reader::open(&bytes).unwrap().get::<bool>(),
            Err(SnapshotError::Invalid)
        );
    }

    #[test]
    fn damaged_body_with_recomputed_checksum_cannot_poison_continuation() {
        let mut t = Terminal::new(TerminalOptions {
            cols: 12,
            rows: 4,
            ..Default::default()
        });
        t.feed(b"\x1b[1;32mhello\x1b#6\x1b[2;1H\x1b_Ga=T,i=8,f=32,s=1,v=1;/wAA/w==\x1b\\\x1b[?2026h\x1b[31");
        let mut bytes = t.snapshot().unwrap();
        for i in HEADER..bytes.len() {
            let orig = bytes[i];
            bytes[i] ^= 0xff;
            let hash = checksum(&bytes[HEADER..]);
            bytes[16..24].copy_from_slice(&hash.to_le_bytes());
            if let Ok(mut copy) = Terminal::from_snapshot(&bytes) {
                copy.feed(b"mtext\x1b[?2026l\x1b[?1049h\x1b[?1049l\x1b[2J");
                copy.resize(7, 3);
                copy.image_placements(&mut Vec::new());
                copy.animate_images(100);
                copy.text();
            }
            bytes[i] = orig;
        }
    }
}

//! Versioned checkpoints for trusted local storage. All lengths are little-endian u64.
//! Field order and enum tags are explicit in each owning module. No raw Rust memory,
//! pointers, file descriptors, hash seeds, or host clock values go on the wire.

use crate::Terminal;
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

pub const SNAPSHOT_VERSION: u32 = 2;
const MAGIC: &[u8; 8] = b"TERMYVT\0";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotError {
    Invalid,
    Version,
    Corrupt,
    Limit,
}
impl std::fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "invalid terminal snapshot",
            Self::Version => "unsupported terminal snapshot version",
            Self::Corrupt => "terminal snapshot checksum mismatch",
            Self::Limit => "terminal snapshot exceeds decode limits",
        })
    }
}
impl std::error::Error for SnapshotError {}

pub(crate) struct Writer {
    data: Vec<u8>,
    now: Instant,
}
pub(crate) struct Reader<'a> {
    pub version: u32,
    data: &'a [u8],
    now: Instant,
    budget: usize,
    depth: u8,
}
pub(crate) trait Wire: Sized {
    fn write(&self, w: &mut Writer);
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError>;
    fn write_slice(items: &[Self], w: &mut Writer) {
        for item in items {
            item.write(w);
        }
    }
    fn read_vec(r: &mut Reader<'_>, n: usize) -> Result<Vec<Self>, SnapshotError> {
        r.charge::<Self>(n)?;
        if r.depth >= 64 {
            return Err(SnapshotError::Limit);
        }
        r.depth += 1;
        let mut items = Vec::new();
        items
            .try_reserve_exact(n)
            .map_err(|_| SnapshotError::Limit)?;
        for _ in 0..n {
            items.push(Self::read(r)?);
        }
        r.depth -= 1;
        Ok(items)
    }
}
impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], SnapshotError> {
        let (head, rest) = self
            .data
            .split_at_checked(n)
            .ok_or(SnapshotError::Invalid)?;
        self.data = rest;
        Ok(head)
    }
    pub fn charge<T>(&mut self, n: usize) -> Result<(), SnapshotError> {
        if n > self.data.len() {
            return Err(SnapshotError::Invalid);
        }
        self.reserve(n.saturating_mul(size_of::<T>()))
    }
    pub fn reserve(&mut self, bytes: usize) -> Result<(), SnapshotError> {
        self.budget = self.budget.checked_sub(bytes).ok_or(SnapshotError::Limit)?;
        Ok(())
    }
}
impl Terminal {
    /// Save both screens, scrollback, parser, pending synchronized output, images
    /// and protocol state. Treat the result as sensitive terminal data. Drain
    /// transient events and replies first if the host needs them.
    pub fn encode_snapshot(&self) -> Vec<u8> {
        let mut w = Writer {
            data: MAGIC.to_vec(),
            now: Instant::now(),
        };
        SNAPSHOT_VERSION.write(&mut w);
        self.write(&mut w);
        crate::image::crc32(&w.data).write(&mut w);
        w.data
    }

    /// Restore a checkpoint created by this engine in the same trust domain.
    /// The checksum detects accidental damage. Never accept snapshots from
    /// programs in a PTY or other untrusted sources. Recreate renderer caches.
    pub fn decode_snapshot(bytes: &[u8]) -> Result<Self, SnapshotError> {
        if bytes.len() < 16 || !bytes.starts_with(MAGIC) {
            return Err(SnapshotError::Invalid);
        }
        let (data, crc) = bytes.split_at(bytes.len() - 4);
        let version = u32::from_le_bytes(data[8..12].try_into().unwrap());
        if !(1..=SNAPSHOT_VERSION).contains(&version) {
            return Err(SnapshotError::Version);
        }
        let mut r = Reader {
            version,
            data: &data[12..],
            now: Instant::now(),
            budget: 2 << 30,
            depth: 0,
        };
        if crate::image::crc32(data).to_le_bytes() != crc {
            return Err(SnapshotError::Corrupt);
        }
        let mut t = Self::read(&mut r)?;
        if !r.data.is_empty() || !t.valid_checkpoint() {
            return Err(SnapshotError::Invalid);
        }
        Ok(t)
    }
}

macro_rules! numbers {
    ($($t:ty),*)=>{$(
        impl Wire for $t {
            fn write(&self,w:&mut Writer){w.data.extend_from_slice(&self.to_le_bytes());}
            fn read(r:&mut Reader<'_>)->Result<Self,SnapshotError>{
                Ok(Self::from_le_bytes(r.take(size_of::<Self>())?.try_into().unwrap()))
            }
        }
    )*}
}
numbers!(u16, u32, u64, i16, i32, i64, f32, f64);
impl Wire for u8 {
    fn write(&self, w: &mut Writer) {
        w.data.push(*self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        Ok(r.take(1)?[0])
    }
    fn write_slice(items: &[Self], w: &mut Writer) {
        w.data.extend_from_slice(items);
    }
    fn read_vec(r: &mut Reader<'_>, n: usize) -> Result<Vec<Self>, SnapshotError> {
        r.charge::<Self>(n)?;
        Ok(r.take(n)?.to_vec())
    }
}
impl Wire for usize {
    fn write(&self, w: &mut Writer) {
        (*self as u64).write(w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        u64::read(r)?.try_into().map_err(|_| SnapshotError::Limit)
    }
}
impl Wire for bool {
    fn write(&self, w: &mut Writer) {
        u8::from(*self).write(w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        match u8::read(r)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(SnapshotError::Invalid),
        }
    }
}
impl Wire for char {
    fn write(&self, w: &mut Writer) {
        u32::from(*self).write(w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        Self::from_u32(u32::read(r)?).ok_or(SnapshotError::Invalid)
    }
}
impl Wire for Box<[u8]> {
    fn write(&self, w: &mut Writer) {
        self.len().write(w);
        w.data.extend_from_slice(self);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        Ok(Vec::read(r)?.into_boxed_slice())
    }
}
impl Wire for String {
    fn write(&self, w: &mut Writer) {
        self.len().write(w);
        w.data.extend_from_slice(self.as_bytes());
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        Self::from_utf8(Vec::read(r)?).map_err(|_| SnapshotError::Invalid)
    }
}
impl Wire for Instant {
    fn write(&self, w: &mut Writer) {
        let diff = self.saturating_duration_since(w.now).as_nanos() as i64
            - w.now.saturating_duration_since(*self).as_nanos() as i64;
        diff.write(w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        let d = i64::read(r)?;
        let dt = Duration::from_nanos(d.unsigned_abs());
        if d >= 0 {
            r.now.checked_add(dt)
        } else {
            r.now.checked_sub(dt)
        }
        .ok_or(SnapshotError::Invalid)
    }
}
impl<T: Wire> Wire for Vec<T> {
    fn write(&self, w: &mut Writer) {
        self.len().write(w);
        T::write_slice(self, w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        let n = usize::read(r)?;
        T::read_vec(r, n)
    }
}
impl<T: Wire> Wire for VecDeque<T> {
    fn write(&self, w: &mut Writer) {
        self.len().write(w);
        for item in self {
            item.write(w);
        }
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        Ok(Vec::<T>::read(r)?.into())
    }
}
impl<T: Wire, const N: usize> Wire for [T; N] {
    fn write(&self, w: &mut Writer) {
        T::write_slice(self, w);
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        T::read_vec(r, N)?
            .try_into()
            .map_err(|_| SnapshotError::Invalid)
    }
}
impl<T: Wire> Wire for Option<T> {
    fn write(&self, w: &mut Writer) {
        self.is_some().write(w);
        if let Some(v) = self {
            v.write(w);
        }
    }
    fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
        bool::read(r)?.then(|| T::read(r)).transpose()
    }
}
macro_rules! indirect {
    ($t:ident) => {
        impl<T: Wire> Wire for $t<T> {
            fn write(&self, w: &mut Writer) {
                (**self).write(w);
            }
            fn read(r: &mut Reader<'_>) -> Result<Self, SnapshotError> {
                Ok(Self::new(T::read(r)?))
            }
        }
    };
}
indirect!(Box);
indirect!(Arc);
macro_rules! tuple {
    ($($t:ident:$n:tt),*)=>{impl<$($t:Wire),*> Wire for ($($t,)*) {
        fn write(&self,w:&mut Writer){$(self.$n.write(w);)*}
        fn read(r:&mut Reader<'_>)->Result<Self,SnapshotError>{Ok(($($t::read(r)?,)*))}
    }}
}
tuple!(A:0,B:1);
tuple!(A:0,B:1,C:2);
tuple!(A:0,B:1,C:2,D:3);

// Keep the schema beside each private type. Constructors below also force
// an explicit decision about any added field, including disposable caches.
macro_rules! checkpoint {
    ($name:ident { $($f:tt),* $(,)? } $(skip { $($skip:ident),* $(,)? })?)=>{
        impl crate::snapshot::Wire for $name {
            fn write(&self,w:&mut crate::snapshot::Writer){$(crate::snapshot::Wire::write(&self.$f,w);)*}
            fn read(r:&mut crate::snapshot::Reader<'_>)->Result<Self,crate::SnapshotError>{
                Ok(Self{$($f:crate::snapshot::Wire::read(r)?,)* $($($skip:Default::default(),)*)?})
            }
        }
    };
}
macro_rules! checkpoint_enum {
    ($name:ident {$($tag:literal => $variant:ident $(($($a:ident),*))? $({$($f:ident),*})?),* $(,)?})=>{
        impl crate::snapshot::Wire for $name {
            fn write(&self,w:&mut crate::snapshot::Writer){
                match self {$(Self::$variant $(($($a),*))? $({$($f),*})?=>{
                    crate::snapshot::Wire::write(&($tag as u8),w);
                    $($(crate::snapshot::Wire::write($a,w);)*)?
                    $($(crate::snapshot::Wire::write($f,w);)*)?
                })*}
            }
            fn read(r:&mut crate::snapshot::Reader<'_>)->Result<Self,crate::SnapshotError>{
                match <u8 as crate::snapshot::Wire>::read(r)? {
                    $($tag=>Ok(Self::$variant $(( $({let $a=crate::snapshot::Wire::read(r)?; $a}),* ))? $({$($f:crate::snapshot::Wire::read(r)?),*})?),)*
                    _=>Err(crate::SnapshotError::Invalid)
                }
            }
        }
    }
}

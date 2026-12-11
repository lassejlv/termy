//! Numeric parameters of CSI and DCS sequences, with colon sub-parameters.

/// Maximum number of values (parameters plus sub-parameters) kept per sequence.
pub const MAX_PARAMS: usize = 32;

/// Parameters of one control sequence.
///
/// Values are grouped: `CSI 38:2::255:0:0;1 m` holds two groups,
/// `[38, 2, 0, 255, 0, 0]` and `[1]`. An empty parameter reads as 0 and
/// values saturate at `u16::MAX`. They are stored as `u32`: the parser writes
/// them one at a time and the terminal reads them right after, and a wide load
/// over two 16-bit stores would miss store-to-load forwarding.
#[derive(Clone, Default)]
pub struct Params {
    values: [u32; MAX_PARAMS],
    /// Bit `i` set: `values[i]` was introduced by `:` and continues the previous group.
    subparams: u32,
    len: u8,
}

impl Params {
    /// Number of top-level parameters (groups).
    pub fn len(&self) -> usize {
        self.len as usize - (self.subparams & mask(self.len)).count_ones() as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// First value of group `index`, if present.
    #[inline]
    pub fn get(&self, index: usize) -> Option<u16> {
        if self.subparams == 0 {
            return if index < self.len as usize {
                Some(self.values[index % MAX_PARAMS] as u16)
            } else {
                None
            };
        }
        self.iter().nth(index).map(|group| group[0] as u16)
    }

    /// Iterates over groups; each group is a parameter followed by its sub-parameters
    /// (all at most `u16::MAX`).
    pub fn iter(&self) -> ParamsIter<'_> {
        ParamsIter {
            params: self,
            pos: 0,
        }
    }

    /// The parameters as one nonzero integer (bits 0-47) when there are at most
    /// 5 values, all below 256.
    pub(crate) fn packed(&self) -> Option<u64> {
        let n = self.len as usize;
        if n > 5 {
            return None;
        }
        let mut key = (n + 1) as u64 | ((self.subparams & 0x1f) as u64) << 3;
        let mut all = 0;
        for (i, &v) in self.values[..n].iter().enumerate() {
            all |= v;
            key |= (v as u64) << (8 + 8 * i);
        }
        (all < 256).then_some(key)
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
        self.subparams = 0;
    }

    /// Marks the value pushed next as a sub-parameter (it follows a `:`), so a
    /// caller can push it with `subparam` false.
    pub(crate) fn next_is_sub(&mut self) {
        if (self.len as usize) < MAX_PARAMS {
            self.subparams |= 1 << self.len;
        }
    }

    /// Appends a value; returns false when storage is full.
    pub(crate) fn push(&mut self, value: u16, subparam: bool) -> bool {
        let i = self.len as usize;
        if i == MAX_PARAMS {
            return false;
        }
        self.values[i] = value as u32;
        self.subparams |= (subparam as u32) << i;
        self.len += 1;
        true
    }
}

fn mask(len: u8) -> u32 {
    if len as usize >= 32 {
        u32::MAX
    } else {
        (1u32 << len) - 1
    }
}

impl std::fmt::Debug for Params {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Iterator over parameter groups, see [`Params::iter`].
#[derive(Debug)]
pub struct ParamsIter<'a> {
    params: &'a Params,
    pos: usize,
}

impl<'a> Iterator for ParamsIter<'a> {
    type Item = &'a [u32];

    fn next(&mut self) -> Option<&'a [u32]> {
        let len = self.params.len as usize;
        let start = self.pos;
        if start >= len {
            return None;
        }
        let mut end = start + 1;
        while end < len && self.params.subparams & (1 << end) != 0 {
            end += 1;
        }
        self.pos = end;
        Some(&self.params.values[start..end])
    }
}

impl crate::snapshot::Wire for Params {
    fn encode(&self, w: &mut crate::snapshot::Writer) {
        w.put(&self.len);
        w.put(&self.subparams);
        for &value in &self.values[..self.len as usize] {
            w.put(&(value as u16));
        }
    }
    fn decode(r: &mut crate::snapshot::Reader<'_>) -> crate::snapshot::Result<Self> {
        let mut p = Self {
            len: r.get()?,
            subparams: r.get()?,
            ..Self::default()
        };
        crate::snapshot::check(
            p.len as usize <= MAX_PARAMS && p.subparams & !mask(p.len + 1) == 0,
        )?;
        for value in &mut p.values[..p.len as usize] {
            *value = u32::from(r.get::<u16>()?);
        }
        Ok(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(values: &[(u16, bool)]) -> Params {
        let mut p = Params::default();
        for &(v, sub) in values {
            assert!(p.push(v, sub));
        }
        p
    }

    #[test]
    fn groups_follow_colons() {
        let p = build(&[
            (38, false),
            (2, true),
            (0, true),
            (1, true),
            (2, true),
            (3, true),
            (4, false),
        ]);
        let groups: Vec<&[u32]> = p.iter().collect();
        assert_eq!(groups, [&[38, 2, 0, 1, 2, 3][..], &[4][..]]);
        assert_eq!(p.len(), 2);
        assert_eq!(p.get(1), Some(4));
        assert_eq!(p.get(2), None);
    }

    #[test]
    fn plain_params_index_directly() {
        let p = build(&[(1, false), (2, false)]);
        assert_eq!(p.len(), 2);
        assert_eq!(p.get(0), Some(1));
        assert_eq!(p.get(1), Some(2));
    }

    #[test]
    fn push_stops_when_full() {
        let mut p = Params::default();
        for i in 0..MAX_PARAMS {
            assert!(p.push(i as u16, false));
        }
        assert!(!p.push(99, false));
        assert_eq!(p.len(), MAX_PARAMS);
    }
}

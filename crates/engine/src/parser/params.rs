//! Numeric parameters of CSI and DCS sequences, with colon sub-parameters.

/// Maximum number of values (parameters plus sub-parameters) kept per sequence.
pub const MAX_PARAMS: usize = 32;

/// Parameters of one control sequence.
///
/// Values are grouped: `CSI 38:2::255:0:0;1 m` holds two groups,
/// `[38, 2, 0, 255, 0, 0]` and `[1]`. An empty parameter reads as 0 and
/// values saturate at `u16::MAX`.
#[derive(Clone, Default)]
pub struct Params {
    values: [u16; MAX_PARAMS],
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
                Some(self.values[index % MAX_PARAMS])
            } else {
                None
            };
        }
        self.iter().nth(index).map(|group| group[0])
    }

    /// Iterates over groups; each group is a parameter followed by its sub-parameters.
    pub fn iter(&self) -> ParamsIter<'_> {
        ParamsIter {
            params: self,
            pos: 0,
        }
    }

    /// The parameters as one integer when there are at most 6 values (bits 0-104).
    pub(crate) fn packed(&self) -> Option<u128> {
        let n = self.len as usize;
        if n > 6 {
            return None;
        }
        let mut key = n as u128 | ((self.subparams & 0x3f) as u128) << 3;
        for (i, &v) in self.values[..n].iter().enumerate() {
            key |= (v as u128) << (9 + 16 * i);
        }
        Some(key)
    }

    pub(crate) fn clear(&mut self) {
        self.len = 0;
        self.subparams = 0;
    }

    /// Appends a value; returns false when storage is full.
    pub(crate) fn push(&mut self, value: u16, subparam: bool) -> bool {
        let i = self.len as usize;
        if i == MAX_PARAMS {
            return false;
        }
        self.values[i] = value;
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
    type Item = &'a [u16];

    fn next(&mut self) -> Option<&'a [u16]> {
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
        let groups: Vec<&[u16]> = p.iter().collect();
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

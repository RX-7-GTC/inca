//! Fixed-length bitset used for tombstones, flags and selection.

/// A growable bitset of `len` bits (all bits past `len` are always zero).
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct BitSet {
    words: Vec<u64>,
    len: usize,
}

impl std::fmt::Debug for BitSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "BitSet(len {}, ", self.len)?;
        f.debug_set().entries(self.ones()).finish()?;
        f.write_str(")")
    }
}

impl BitSet {
    /// `len` bits, all clear.
    pub fn new(len: usize) -> Self {
        BitSet { words: vec![0; len.div_ceil(64)], len }
    }

    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The bit at `i`; `false` past the end.
    #[inline]
    pub fn get(&self, i: usize) -> bool {
        i < self.len && self.words[i / 64] >> (i % 64) & 1 == 1
    }

    /// Set bit `i` to `v`. Panics if `i >= len`.
    #[inline]
    pub fn set(&mut self, i: usize, v: bool) {
        assert!(i < self.len, "bit {i} out of range {}", self.len);
        let m = 1u64 << (i % 64);
        if v {
            self.words[i / 64] |= m;
        } else {
            self.words[i / 64] &= !m;
        }
    }
    pub fn insert(&mut self, i: usize) {
        self.set(i, true);
    }
    pub fn remove(&mut self, i: usize) {
        self.set(i, false);
    }

    /// Append one bit.
    pub fn push(&mut self, v: bool) {
        self.resize(self.len + 1);
        if v {
            self.set(self.len - 1, true);
        }
    }

    /// Grow (new bits clear) or shrink to `len` bits.
    pub fn resize(&mut self, len: usize) {
        self.words.resize(len.div_ceil(64), 0);
        self.len = len;
        if !len.is_multiple_of(64) {
            if let Some(w) = self.words.last_mut() {
                *w &= (1u64 << (len % 64)) - 1;
            }
        }
    }

    pub fn clear(&mut self) {
        self.words.fill(0);
    }

    pub fn count_ones(&self) -> usize {
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }
    pub fn any(&self) -> bool {
        self.words.iter().any(|&w| w != 0)
    }

    /// Indices of set bits, ascending.
    pub fn ones(&self) -> impl Iterator<Item = usize> + '_ {
        self.words.iter().enumerate().flat_map(|(wi, &w)| {
            let mut w = w;
            std::iter::from_fn(move || {
                if w == 0 {
                    return None;
                }
                let b = w.trailing_zeros() as usize;
                w &= w - 1;
                Some(wi * 64 + b)
            })
        })
    }

    /// Bitwise operations with a bitset of the same length.
    pub fn union_with(&mut self, o: &BitSet) {
        assert_eq!(self.len, o.len);
        self.words.iter_mut().zip(&o.words).for_each(|(a, b)| *a |= b);
    }
    pub fn intersect_with(&mut self, o: &BitSet) {
        assert_eq!(self.len, o.len);
        self.words.iter_mut().zip(&o.words).for_each(|(a, b)| *a &= b);
    }
    pub fn difference_with(&mut self, o: &BitSet) {
        assert_eq!(self.len, o.len);
        self.words.iter_mut().zip(&o.words).for_each(|(a, b)| *a &= !b);
    }
    /// Flip every bit.
    pub fn invert(&mut self) {
        self.words.iter_mut().for_each(|w| *w = !*w);
        self.resize(self.len);
    }

    /// Bits carried through an old -> new index map (`IdMap`): bit `i` lands at `map.get(i)`, dropped if gone.
    pub fn remapped(&self, map: &crate::IdMap) -> BitSet {
        let mut o = BitSet::new(map.new_len());
        for i in self.ones() {
            if let Some(n) = map.get(i) {
                o.insert(n);
            }
        }
        o
    }
}

impl FromIterator<bool> for BitSet {
    fn from_iter<I: IntoIterator<Item = bool>>(it: I) -> Self {
        let mut b = BitSet::default();
        for v in it {
            b.push(v);
        }
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        let mut b = BitSet::new(130);
        b.insert(0);
        b.insert(64);
        b.insert(129);
        assert_eq!(b.ones().collect::<Vec<_>>(), vec![0, 64, 129]);
        assert_eq!(b.count_ones(), 3);
        assert!(!b.get(500));
        b.invert();
        assert_eq!(b.count_ones(), 127);
        b.resize(65);
        assert_eq!(b.count_ones(), 63);
        b.push(true);
        assert!(b.get(65));
        assert_eq!(b.len(), 66);
    }
}

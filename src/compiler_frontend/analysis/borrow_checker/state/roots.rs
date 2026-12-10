//! Sparse and dense root sets for local dataflow.

#[cfg(test)]
mod tests;

use std::hash::{Hash, Hasher};
use std::rc::Rc;

#[derive(Debug, Clone)]
pub(in super::super) struct RootSet {
    bits: RootBits,
    bit_len: usize,
}

/// A captured route usually names one root, irrespective of the function's width.
/// Sparse storage pays only for present roots; dense masks retain word-wise operations.
#[derive(Debug, Clone)]
enum RootBits {
    Empty,
    One(usize),
    Sparse(Rc<Vec<usize>>),
    Dense(Rc<[u64]>),
}

impl PartialEq for RootSet {
    fn eq(&self, other: &Self) -> bool {
        self.bit_len == other.bit_len
            && match (&self.bits, &other.bits) {
                (RootBits::Empty, RootBits::Empty) => true,
                (RootBits::One(a), RootBits::One(b)) => a == b,
                (RootBits::Sparse(a), RootBits::Sparse(b)) => Rc::ptr_eq(a, b) || a == b,
                (RootBits::Dense(a), RootBits::Dense(b)) => Rc::ptr_eq(a, b) || a == b,
                _ => self.iter_ones().eq(other.iter_ones()),
            }
    }
}

impl Eq for RootSet {}

impl Hash for RootSet {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        self.bit_len.hash(hasher);
        // Equality admits different storage representations of the same roots.
        for root in self.iter_ones() {
            root.hash(hasher);
        }
        self.bit_len.hash(hasher);
    }
}

impl RootSet {
    pub(in super::super) fn empty(bit_len: usize) -> Self {
        Self {
            bits: RootBits::Empty,
            bit_len,
        }
    }

    pub(super) fn grow(&mut self, bit_len: usize) {
        debug_assert!(bit_len >= self.bit_len);
        if let RootBits::Dense(words) = &self.bits
            && bit_len.div_ceil(64) > words.len()
        {
            self.bits = RootBits::Dense(
                words
                    .iter()
                    .copied()
                    .chain(std::iter::repeat(0))
                    .take(bit_len.div_ceil(64))
                    .collect(),
            );
        }
        self.bit_len = bit_len;
    }

    pub(in super::super) fn full(bit_len: usize) -> Self {
        let bits = match bit_len {
            0 => RootBits::Empty,
            1 => RootBits::One(0),
            _ => {
                let words = bit_len.div_ceil(64);
                RootBits::Dense(
                    (0..words)
                        .map(|i| {
                            if i + 1 == words {
                                Self::tail_word(bit_len)
                            } else {
                                u64::MAX
                            }
                        })
                        .collect(),
                )
            }
        };
        Self { bits, bit_len }
    }

    fn tail_word(bit_len: usize) -> u64 {
        u64::MAX >> ((64 - bit_len % 64) % 64)
    }

    pub(in super::super) fn covers_all(&self, local_count: usize) -> bool {
        self.bit_len == local_count
            && match &self.bits {
                RootBits::Empty => local_count == 0,
                RootBits::One(_) => local_count == 1,
                RootBits::Sparse(roots) => roots.len() == local_count,
                RootBits::Dense(words) => words.split_last().is_some_and(|(tail, rest)| {
                    *tail == Self::tail_word(local_count)
                        && rest.iter().all(|&word| word == u64::MAX)
                }),
            }
    }

    fn dense_limit(&self) -> usize {
        self.bit_len.div_ceil(64).max(2)
    }

    fn dense_from_roots(bit_len: usize, roots: impl Iterator<Item = usize>) -> RootBits {
        let mut words: Rc<[u64]> = std::iter::repeat_n(0, bit_len.div_ceil(64)).collect();
        let buffer = Rc::get_mut(&mut words).expect("newly allocated root mask");
        for bit in roots {
            buffer[bit / 64] |= 1 << (bit % 64);
        }
        RootBits::Dense(words)
    }

    /// A once-dense mask can become a sparsely retained route after narrowing.
    fn compact_dense(&mut self) {
        let RootBits::Dense(words) = &self.bits else {
            return;
        };
        let limit = self.dense_limit();
        let mut count = 0;
        for word in words.iter() {
            count += word.count_ones() as usize;
            if count >= limit {
                return;
            }
        }
        self.bits = match count {
            0 => RootBits::Empty,
            1 => RootBits::One(self.iter_ones().next().expect("one surviving root")),
            _ => RootBits::Sparse(Rc::new(self.iter_ones().collect())),
        };
    }

    pub(in super::super) fn insert(&mut self, bit: usize) {
        if bit >= self.bit_len {
            return;
        }
        let limit = self.dense_limit();
        match &mut self.bits {
            RootBits::Empty => self.bits = RootBits::One(bit),
            RootBits::One(old) if *old != bit => {
                let ordered = [(*old).min(bit), (*old).max(bit)];
                self.bits = if limit == 2 {
                    Self::dense_from_roots(self.bit_len, ordered.into_iter())
                } else {
                    RootBits::Sparse(Rc::new(ordered.to_vec()))
                };
            }
            RootBits::One(_) => {}
            RootBits::Sparse(roots) => {
                let Err(at) = roots.binary_search(&bit) else {
                    return;
                };
                if roots.len() + 1 >= limit {
                    self.bits =
                        Self::dense_from_roots(self.bit_len, roots.iter().copied().chain([bit]));
                } else {
                    Rc::make_mut(roots).insert(at, bit);
                }
            }
            RootBits::Dense(words) => {
                let (word, mask) = (bit / 64, 1 << (bit % 64));
                if words[word] & mask == 0 {
                    Rc::make_mut(words)[word] |= mask;
                }
            }
        }
    }

    pub(in super::super) fn remove(&mut self, bit: usize) {
        if !self.contains(bit) {
            return;
        }
        match &mut self.bits {
            RootBits::One(_) => self.clear(),
            RootBits::Sparse(roots) => {
                let at = roots.binary_search(&bit).expect("present sparse root");
                if roots.len() == 2 {
                    self.bits = RootBits::One(roots[1 - at]);
                } else {
                    Rc::make_mut(roots).remove(at);
                }
            }
            RootBits::Dense(words) => {
                Rc::make_mut(words)[bit / 64] &= !(1 << (bit % 64));
                self.compact_dense();
            }
            RootBits::Empty => unreachable!(),
        }
    }

    pub(in super::super) fn contains(&self, bit: usize) -> bool {
        bit < self.bit_len
            && match &self.bits {
                RootBits::Empty => false,
                RootBits::One(root) => bit == *root,
                RootBits::Sparse(roots) => roots.binary_search(&bit).is_ok(),
                RootBits::Dense(words) => words[bit / 64] & (1 << (bit % 64)) != 0,
            }
    }

    /// Returns whether any bit was added.
    pub(in super::super) fn union_with(&mut self, other: &Self) -> bool {
        if other.is_empty() {
            return false;
        }
        if self.bit_len == other.bit_len {
            if self.is_empty() {
                self.bits.clone_from(&other.bits);
                return true;
            }
            if let RootBits::Dense(right) = &other.bits {
                if let RootBits::Dense(left) = &mut self.bits {
                    if !left.iter().zip(right.iter()).any(|(&a, &b)| b & !a != 0) {
                        return false;
                    }
                    for (a, b) in Rc::make_mut(left).iter_mut().zip(right.iter()) {
                        *a |= *b;
                    }
                    return true;
                }
                let before = std::mem::replace(&mut self.bits, RootBits::Dense(Rc::clone(right)));
                // A dense donor necessarily has more roots than the sparse receiver.
                let old = Self {
                    bits: before,
                    bit_len: self.bit_len,
                };
                for bit in old.iter_ones() {
                    self.insert(bit);
                }
                return true;
            }
        }
        let bit_len = self.bit_len;
        let mut changed = false;
        for bit in other.iter_ones().take_while(|&bit| bit < bit_len) {
            if !self.contains(bit) {
                self.insert(bit);
                changed = true;
            }
        }
        changed
    }

    pub(in super::super) fn intersect_with(&mut self, other: &Self) -> bool {
        if !self.has_members_outside(other) {
            return false;
        }
        if self.bit_len != other.bit_len {
            *self = self.survivors(|bit| other.contains(bit));
            return true;
        }
        match (&mut self.bits, &other.bits) {
            (RootBits::Dense(left), RootBits::Dense(right)) => {
                for (a, b) in Rc::make_mut(left).iter_mut().zip(right.iter()) {
                    *a &= *b;
                }
                self.compact_dense();
            }
            (RootBits::Dense(_), _) => {
                let mut kept = Self::empty(self.bit_len);
                for bit in other.iter_ones().filter(|&bit| self.contains(bit)) {
                    kept.insert(bit);
                }
                *self = kept;
            }
            (RootBits::Sparse(roots), _) => {
                Rc::make_mut(roots).retain(|&bit| other.contains(bit));
                self.collapse_sparse();
            }
            _ => self.clear(),
        }
        true
    }

    pub(super) fn has_members_outside(&self, other: &Self) -> bool {
        match (&self.bits, &other.bits) {
            (RootBits::Empty, _) => false,
            (_, RootBits::Empty) => true,
            (RootBits::Dense(left), RootBits::Dense(right)) if self.bit_len == other.bit_len => {
                left.iter().zip(right.iter()).any(|(&a, &b)| a & !b != 0)
            }
            _ => self.iter_ones().any(|bit| !other.contains(bit)),
        }
    }

    fn survivors(&self, keep: impl Fn(usize) -> bool) -> Self {
        let mut kept = Self::empty(self.bit_len);
        for bit in self.iter_ones().filter(|&bit| keep(bit)) {
            kept.insert(bit);
        }
        kept
    }

    fn collapse_sparse(&mut self) {
        if let RootBits::Sparse(roots) = &self.bits {
            match roots.as_slice() {
                [] => self.clear(),
                [one] => self.bits = RootBits::One(*one),
                _ => {}
            }
        }
    }

    pub(in super::super) fn clear(&mut self) {
        self.bits = RootBits::Empty;
    }

    pub(in super::super) fn subtract_with(&mut self, other: &Self) {
        if self.is_empty() || other.is_empty() {
            return;
        }
        let bit_len = self.bit_len;
        match (&mut self.bits, &other.bits) {
            (RootBits::Dense(left), RootBits::Dense(right)) => {
                if !left.iter().zip(right.iter()).any(|(&a, &b)| a & b != 0) {
                    return;
                }
                for (a, b) in Rc::make_mut(left).iter_mut().zip(right.iter()) {
                    *a &= !*b;
                }
                self.compact_dense();
            }
            (RootBits::Dense(left), _) => {
                let mut changed = false;
                for bit in other.iter_ones().take_while(|&bit| bit < bit_len) {
                    let (word, mask) = (bit / 64, 1 << (bit % 64));
                    if left[word] & mask != 0 {
                        Rc::make_mut(left)[word] &= !mask;
                        changed = true;
                    }
                }
                if changed {
                    self.compact_dense();
                }
            }
            (RootBits::Sparse(roots), _) => {
                if roots.iter().any(|&bit| other.contains(bit)) {
                    Rc::make_mut(roots).retain(|&bit| !other.contains(bit));
                    self.collapse_sparse();
                }
            }
            (RootBits::One(bit), _) if other.contains(*bit) => self.clear(),
            _ => {}
        }
    }

    pub(in super::super) fn is_empty(&self) -> bool {
        matches!(self.bits, RootBits::Empty)
    }

    pub(in super::super) fn bit_len(&self) -> usize {
        self.bit_len
    }

    pub(in super::super) fn iter_ones(&self) -> RootSetIter<'_> {
        match &self.bits {
            RootBits::Empty => RootSetIter::Sparse([].iter()),
            RootBits::One(bit) => RootSetIter::Sparse(std::slice::from_ref(bit).iter()),
            RootBits::Sparse(roots) => RootSetIter::Sparse(roots.iter()),
            RootBits::Dense(words) => RootSetIter::Dense {
                words: words.iter().enumerate(),
                offset: 0,
                current: 0,
            },
        }
    }
}

pub(in super::super) enum RootSetIter<'a> {
    Sparse(std::slice::Iter<'a, usize>),
    Dense {
        words: std::iter::Enumerate<std::slice::Iter<'a, u64>>,
        offset: usize,
        current: u64,
    },
}

impl Iterator for RootSetIter<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Sparse(roots) => roots.next().copied(),
            Self::Dense {
                words,
                offset,
                current,
            } => {
                while *current == 0 {
                    let (word, bits) = words.next()?;
                    *offset = word * 64;
                    *current = *bits;
                }
                let bit = *offset + current.trailing_zeros() as usize;
                *current &= *current - 1;
                Some(bit)
            }
        }
    }
}

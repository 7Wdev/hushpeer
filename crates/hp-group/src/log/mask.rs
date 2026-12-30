//! Sets of small numbers, as bits.

#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct Mask(Vec<u64>);

impl Mask {
    pub fn new(len: usize) -> Self {
        Mask(vec![0; len.div_ceil(64)])
    }

    pub fn set(&mut self, i: usize) {
        if let Some(w) = self.0.get_mut(i / 64) {
            *w |= 1 << (i % 64);
        }
    }

    pub fn has(&self, i: usize) -> bool {
        self.0.get(i / 64).is_some_and(|w| w >> (i % 64) & 1 == 1)
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }

    /// Whether one is in both, which are equally long. It looks from the end: mostly somebody asks
    /// whether something later has seen an operation, and the latest one has.
    pub fn meets(&self, other: &Mask) -> bool {
        self.0.iter().rev().zip(other.0.iter().rev()).any(|(a, b)| a & b != 0)
    }

    /// Whether all of these are in `other`, which is as long.
    pub fn within(&self, other: &Mask) -> bool {
        self.0.iter().zip(&other.0).all(|(a, b)| a & !b == 0)
    }

    pub fn and(&self, other: &Mask) -> Mask {
        Mask(self.0.iter().zip(&other.0).map(|(a, b)| a & b).collect())
    }

    pub fn or(&self, other: &Mask) -> Mask {
        Mask(self.0.iter().zip(&other.0).map(|(a, b)| a | b).collect())
    }

    /// Takes out those for which `out` holds.
    pub fn drop_if(&mut self, mut out: impl FnMut(usize) -> bool) {
        for (n, w) in self.0.iter_mut().enumerate() {
            let mut rest = *w;
            while rest != 0 {
                let b = rest.trailing_zeros() as usize;
                rest &= rest - 1;
                if out(n * 64 + b) {
                    *w &= !(1 << b);
                }
            }
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(n, &w)| {
            let mut rest = w;
            core::iter::from_fn(move || {
                (rest != 0).then(|| {
                    let b = rest.trailing_zeros() as usize;
                    rest &= rest - 1;
                    n * 64 + b
                })
            })
        })
    }
}

/// What an operation has seen, by the numbers of the operations before it. All below `from · 64`
/// are in it, and none from the end of `words` on: in a log without many branches a row is a word
/// or two, however long the log is.
#[derive(Clone, Default, Debug)]
pub(super) struct Seen {
    from: usize,
    words: Vec<u64>,
}

impl Seen {
    pub fn has(&self, i: usize) -> bool {
        match (i / 64).checked_sub(self.from) {
            None => true,
            Some(w) => self.words.get(w).is_some_and(|w| w >> (i % 64) & 1 == 1),
        }
    }

    fn word(&self, w: usize) -> u64 {
        match w.checked_sub(self.from) {
            None => u64::MAX,
            Some(w) => self.words.get(w).copied().unwrap_or(0),
        }
    }

    /// What somebody has seen who had these: them, and all that they had seen.
    pub fn after(parents: &[(usize, &Seen)]) -> Seen {
        let mut from = parents.iter().map(|(_, s)| s.from).max().unwrap_or(0);
        let end = parents.iter().map(|(p, s)| (s.from + s.words.len()).max(p / 64 + 1)).max().unwrap_or(0);
        let mut words: Vec<u64> = (from..end)
            .map(|w| {
                parents.iter().fold(0, |a, (p, s)| a | s.word(w) | if p / 64 == w { 1 << (p % 64) } else { 0 })
            })
            .collect();
        let full = words.iter().take_while(|w| **w == u64::MAX).count();
        words.drain(..full);
        from += full;
        Seen { from, words }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_says_what_was_seen() {
        // a chain of 200, a branch from 70 on, and an operation after both
        let mut rows: Vec<Seen> = vec![Seen::default()];
        for i in 1..200 {
            let r = Seen::after(&[(i - 1, &rows[i - 1])]);
            rows.push(r);
        }
        rows.push(Seen::after(&[(70, &rows[70])]));
        rows.push(Seen::after(&[(200, &rows[200])]));
        rows.push(Seen::after(&[(199, &rows[199]), (201, &rows[201])]));
        for (i, row) in rows.iter().enumerate().take(200) {
            for j in 0..203 {
                assert_eq!(row.has(j), j < i, "{i} {j}");
            }
        }
        for j in 0..205 {
            assert_eq!(rows[200].has(j), j <= 70, "{j}");
            assert_eq!(rows[201].has(j), j <= 70 || j == 200, "{j}");
            assert_eq!(rows[202].has(j), j < 202, "{j}");
        }
        assert!(rows.iter().all(|r| r.words.len() <= 3));
    }

    /// Branches that part and meet again, against sets kept the plain way.
    #[test]
    fn rows_of_a_log_with_branches() {
        let mut state = 1u32;
        let mut draw = |n: usize| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 8) as usize % n
        };
        let mut rows = vec![Seen::default()];
        let mut plain: Vec<Vec<bool>> = vec![vec![false; 1200]];
        for i in 1..1200usize {
            // mostly from far back, and now and then somebody who has seen all that is new
            let parents: Vec<usize> = if i % 100 == 0 { (i - 100..i).collect() } else { (0..1 + draw(2)).map(|_| i - 1 - draw(i.min(90))).collect() };
            let mut set = vec![false; 1200];
            for &p in &parents {
                set[p] = true;
                set.iter_mut().zip(&plain[p]).for_each(|(a, b)| *a |= b);
            }
            let had: Vec<(usize, &Seen)> = parents.iter().map(|&p| (p, &rows[p])).collect();
            let row = Seen::after(&had);
            assert!((0..1200).all(|j| row.has(j) == set[j]), "{i}");
            rows.push(row);
            plain.push(set);
        }
        assert!(rows[1100].words.len() <= 2, "{}", rows[1100].words.len());
    }

    #[test]
    fn masks() {
        let mut a = Mask::new(130);
        for i in [0, 63, 64, 129] {
            a.set(i);
        }
        assert_eq!(a.iter().collect::<Vec<_>>(), [0, 63, 64, 129]);
        assert!(a.has(129) && !a.has(128) && !a.has(4000));
        let mut b = a.clone();
        b.drop_if(|i| i > 63);
        assert!(b.within(&a) && !a.within(&b) && a.meets(&b) && !b.is_empty());
        assert_eq!(a.and(&b), b);
        assert_eq!(a.or(&b), a);
        b.drop_if(|_| true);
        assert!(b.is_empty() && !b.meets(&a) && b.within(&a));
    }
}

//! The ring of 65 536 places and its arcs (spec §1.5, rule 2; layouts §2.2).

use hp_crypto::hash;

/// A device of a member. **Its own id alone doesn't name it:** a device chooses that, so somebody
/// could link one that has another member's, and that one would go without messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MemberDevice {
    pub account: [u8; 32],
    pub device: [u8; 16],
}

/// `E` of layouts §2.2: names an envelope without its arc, so it is the same at everybody.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EnvelopeId(pub [u8; 16]);

/// All places from `from` up to but without `to`, across 65 535 to 0 if `to < from`.
/// `from == to` is the empty arc, so the whole ring is no arc.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Arc {
    pub from: u16,
    pub to: u16,
}

/// A device's place for one message: `u16(BLAKE3(E ‖ account_id ‖ device_id)[0..2])`.
pub fn place(e: &EnvelopeId, d: &MemberDevice) -> u16 {
    let mut m = [0u8; 64];
    let (a, rest) = m.split_at_mut(16);
    let (b, c) = rest.split_at_mut(32);
    a.copy_from_slice(&e.0);
    b.copy_from_slice(&d.account);
    c.copy_from_slice(&d.device);
    let [x, y, ..] = hash(&m);
    u16::from_be_bytes([x, y])
}

impl Arc {
    pub const EMPTY: Arc = Arc { from: 0, to: 0 };

    /// The largest arc that leaves out `place`: what a writer starts with, whose own place that is.
    pub fn all_but(place: u16) -> Arc {
        Arc { from: place.wrapping_add(1), to: place }
    }

    pub fn is_empty(&self) -> bool {
        self.from == self.to
    }

    pub fn contains(&self, place: u16) -> bool {
        self.offset(place) < self.len()
    }

    /// How far `place` lies behind the arc's beginning, going up.
    fn offset(&self, place: u16) -> u16 {
        place.wrapping_sub(self.from)
    }

    /// How many places it has.
    fn len(&self) -> u16 {
        self.to.wrapping_sub(self.from)
    }

    /// `part` isn't empty and lies in this arc.
    pub fn holds(&self, part: &Arc) -> bool {
        !part.is_empty() && self.contains(part.from) && part.len() <= self.len() - self.offset(part.from)
    }

    /// What is left of the arc without these arcs, which lie in it. They may overlap.
    pub fn without(&self, parts: &[Arc]) -> Vec<Arc> {
        let mut gone: Vec<(u16, u16)> = parts.iter().filter(|p| self.holds(p)).map(|p| (self.offset(p.from), p.len())).collect();
        gone.sort_unstable();
        let mut out = Vec::new();
        let mut at = 0u16;
        for (from, len) in gone.into_iter().chain([(self.len(), 0)]) {
            if from > at {
                out.push(Arc { from: self.from.wrapping_add(at), to: self.from.wrapping_add(from) });
            }
            at = at.max(from.saturating_add(len));
        }
        out
    }

    /// Cuts the arc into at most `parts` arcs that lie end to end and together are the arc, places
    /// where nobody is known to be included. Each has the same number (± 1) of the places in
    /// `weigh`, as far as devices with one and the same place allow it. There are fewer parts if
    /// `weigh` names fewer places. Places outside the arc don't count.
    pub fn cut(&self, weigh: &[u16], parts: usize) -> Vec<Arc> {
        if self.is_empty() {
            return Vec::new();
        }
        let mut at: Vec<u16> = weigh.iter().filter(|p| self.contains(**p)).map(|p| self.offset(*p)).collect();
        at.sort_unstable();
        let parts = parts.min(at.len()).max(1);
        // each part but the first begins at a weighed place; two parts can't begin at the same one,
        // and none at the arc's own beginning
        let mut begins: Vec<u16> = (1..parts).filter_map(|i| at.get(i * at.len() / parts).copied()).filter(|o| *o > 0).collect();
        begins.dedup();
        let mut out = Vec::with_capacity(parts);
        let mut from = self.from;
        for b in begins {
            let to = self.from.wrapping_add(b);
            out.push(Arc { from, to });
            from = to;
        }
        out.push(Arc { from, to: self.to });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_arc_goes_up_to_but_without_its_end_and_across_zero() {
        let a = Arc { from: 65_530, to: 5 };
        assert!(a.contains(65_530) && a.contains(65_535) && a.contains(0) && a.contains(4));
        assert!(!a.contains(5) && !a.contains(65_529));
        let b = Arc { from: 5, to: 9 };
        assert!(b.contains(5) && b.contains(8) && !b.contains(9) && !b.contains(4));
    }

    #[test]
    fn from_equal_to_is_empty_and_never_the_whole_ring() {
        for p in [0u16, 1, 77, 65_535] {
            let a = Arc { from: p, to: p };
            assert!(a.is_empty());
            assert!((0..=65_535).all(|x| !a.contains(x)));
            let all = Arc::all_but(p);
            assert_eq!((0..=65_535).filter(|x| !all.contains(*x)).collect::<Vec<u16>>(), [p]);
        }
    }

    #[test]
    fn a_place_hangs_on_the_message_the_account_and_the_device() {
        let (e, f) = (EnvelopeId([1; 16]), EnvelopeId([2; 16]));
        let d = MemberDevice { account: [5; 32], device: [3; 16] };
        let h = hash(&[vec![1; 16], vec![5; 32], vec![3; 16]].concat());
        assert_eq!(place(&e, &d), u16::from_be_bytes([h[0], h[1]]));
        for (e, d) in [(f, d), (e, MemberDevice { device: [4; 16], ..d }), (e, MemberDevice { account: [6; 32], ..d })] {
            assert_ne!(place(&e, &d), u16::from_be_bytes([h[0], h[1]]));
        }
    }

    /// However it is cut: end to end, nothing left out, nothing twice, no part empty.
    #[test]
    fn the_parts_are_the_arc() {
        let dev = |i: u32| {
            let mut d = [0u8; 16];
            d[..4].copy_from_slice(&i.to_be_bytes());
            MemberDevice { account: [0; 32], device: d }
        };
        for seed in 0u8..40 {
            let e = EnvelopeId([seed; 16]);
            let places: Vec<u16> = (0..200).map(|i| place(&e, &dev(i))).collect();
            let arc = Arc { from: place(&e, &dev(900)), to: place(&e, &dev(901)) };
            for parts in [1, 2, 8, 24, 500] {
                let cut = arc.cut(&places, parts);
                assert!(cut.len() <= parts && cut.iter().all(|a| !a.is_empty()));
                for x in (0..=65_535u16).step_by(7).chain(cut.iter().flat_map(|a| [a.from, a.to])) {
                    assert_eq!(cut.iter().filter(|a| a.contains(x)).count(), usize::from(arc.contains(x)));
                }
                // the same number in each, but for devices that share a place at either end
                let shared = |a: &u16| places.iter().filter(|p| *p == a).count() - 1;
                let extra = places.iter().map(shared).max().unwrap_or(0);
                let n: Vec<usize> = cut.iter().map(|a| places.iter().filter(|p| a.contains(**p)).count()).collect();
                let all: usize = n.iter().sum();
                assert!(cut.len() < parts || n.iter().all(|k| k.abs_diff(all / parts) <= 1 + 2 * extra), "{n:?}");
            }
        }
    }

    #[test]
    fn what_is_left_of_an_arc() {
        let a = Arc { from: 65_000, to: 1_000 };
        let arc = |from, to| Arc { from, to };
        for (part, inside) in [(a, true), (arc(65_000, 65_001), true), (arc(999, 1_000), true), (arc(65_500, 3), true), (arc(999, 1_001), false), (arc(64_999, 65_002), false), (arc(5, 5), false), (arc(500, 65_400), false)] {
            assert_eq!(a.holds(&part), inside, "{part:?}");
        }
        assert_eq!(a.without(&[]), [a]);
        assert!(a.without(&[a]).is_empty());
        assert_eq!(a.without(&[arc(65_500, 3)]), [arc(65_000, 65_500), arc(3, 1_000)]);
        assert_eq!(a.without(&[arc(900, 1_000), arc(65_000, 65_100), arc(65_050, 65_200), arc(5, 5)]), [arc(65_200, 900)]);
        assert_eq!(Arc::all_but(7).without(&[Arc { from: 8, to: 7 }]), []);
        // place by place, with parts drawn at random
        let e = EnvelopeId([3; 16]);
        let at = |i: u8| place(&e, &MemberDevice { account: [i; 32], device: [0; 16] });
        let parts: Vec<Arc> = (0..60).map(|i| arc(at(i), at(i + 1))).collect();
        let rest = a.without(&parts);
        for x in 0..=65_535u16 {
            let open = a.contains(x) && !parts.iter().any(|p| a.holds(p) && p.contains(x));
            assert_eq!(rest.iter().filter(|r| r.contains(x)).count(), usize::from(open));
        }
    }

    #[test]
    fn devices_with_one_place_stay_together() {
        let arc = Arc { from: 0, to: 100 };
        let cut = arc.cut(&[7, 7, 7, 7], 4);
        assert_eq!(cut, [Arc { from: 0, to: 7 }, Arc { from: 7, to: 100 }]);
        assert_eq!(Arc { from: 7, to: 100 }.cut(&[7, 7, 7], 3), [Arc { from: 7, to: 100 }]);
        assert!(Arc::EMPTY.cut(&[0, 1], 2).is_empty());
        assert_eq!(arc.cut(&[], 8), [arc]);
    }
}

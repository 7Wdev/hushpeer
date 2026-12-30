//! M4 §4.3: which of the relays that were found a device takes as its anchors.
//!
//! An anchor sees when its client is on and how much comes for it, and can hold things back. So
//! nobody may be able to become everybody's: the choice is drawn, every /16 network has the same
//! chance however many relays it has, and the anchors come from different ones as far as there are
//! any. Until 2026-12-29 the lowest addresses were taken, by every device alike.

use std::collections::BTreeMap;
use std::net::SocketAddrV4;

fn network(a: &SocketAddrV4) -> [u8; 2] {
    let o = a.ip().octets();
    [o[0], o[1]]
}

fn shuffle<T>(v: &mut [T], rng: &mut impl rand_core::Rng) {
    for i in (1..v.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        v.swap(i, j);
    }
}

/// At most `room` of `found`. `have` are the anchors that this device has or is dialing: their
/// networks come last.
pub(super) fn choose(found: Vec<SocketAddrV4>, have: &[SocketAddrV4], room: usize, rng: &mut impl rand_core::Rng) -> Vec<SocketAddrV4> {
    let mut by_network: BTreeMap<[u8; 2], Vec<SocketAddrV4>> = BTreeMap::new();
    for a in found {
        by_network.entry(network(&a)).or_default().push(a);
    }
    let (mut new, mut same): (Vec<_>, Vec<_>) = by_network.into_iter().partition(|(n, _)| !have.iter().any(|h| network(h) == *n));
    shuffle(&mut new, rng);
    shuffle(&mut same, rng);
    let mut networks: Vec<Vec<SocketAddrV4>> = new.into_iter().chain(same).map(|(_, v)| v).collect();
    for v in &mut networks {
        shuffle(v, rng);
    }
    // one of each network, then a second one of each
    let mut out = Vec::new();
    while out.len() < room && networks.iter().any(|v| !v.is_empty()) {
        for v in &mut networks {
            if out.len() < room {
                out.extend(v.pop());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;
    use std::net::Ipv4Addr;

    /// Relay `n` of network `net`. Private addresses, since the documentation ranges are three networks only.
    fn at(net: u8, n: u8) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(10, net, 0, n), 4_000)
    }

    #[test]
    fn anchors_come_from_different_networks() {
        let mut rng = TestRng::seeded(1);
        let found: Vec<SocketAddrV4> = (1..=40).map(|n| at(1, n)).chain([at(2, 1), at(3, 1)]).collect();
        for _ in 0..50 {
            let mut nets: Vec<[u8; 2]> = choose(found.clone(), &[], 3, &mut rng).iter().map(network).collect();
            nets.sort_unstable();
            assert_eq!(nets, vec![[10, 1], [10, 2], [10, 3]]);
        }
        // the networks of the anchors that are there already come last
        for _ in 0..50 {
            let got = choose(found.clone(), &[at(1, 99), at(2, 99)], 1, &mut rng);
            assert_eq!(got, vec![at(3, 1)]);
        }
    }

    /// Whoever runs many relays in one network, with the lowest addresses, isn't taken more often than
    /// anybody else's single one.
    #[test]
    fn many_relays_in_one_network_are_no_advantage() {
        let mut rng = TestRng::seeded(2);
        let found: Vec<SocketAddrV4> = (1..=100).map(|n| at(0, n)).chain((1..=19).map(|net| at(net, 1))).collect();
        let taken = (0..4_000).filter(|_| choose(found.clone(), &[], 1, &mut rng)[0].ip().octets()[1] == 0).count();
        assert!((130..=270).contains(&taken), "a twentieth of 4 000 is 200: {taken}");
    }

    /// In a small network, or one behind a single provider, anchors that are alike are better than none.
    #[test]
    fn one_network_is_enough_if_there_is_no_other() {
        let mut rng = TestRng::seeded(3);
        let found: Vec<SocketAddrV4> = (1..=5).map(|n| at(1, n)).collect();
        let mut got = choose(found.clone(), &[], 3, &mut rng);
        got.sort();
        got.dedup();
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|a| found.contains(a)));
        assert_eq!(choose(found[..2].to_vec(), &[at(1, 9)], 3, &mut rng).len(), 2);
        assert_eq!(choose(Vec::new(), &[], 3, &mut rng), vec![]);
        assert_eq!(choose(found, &[], 0, &mut rng), vec![]);
    }

    /// Two devices that find the same relays don't all go to the same ones.
    #[test]
    fn devices_spread_over_the_relays() {
        let found: Vec<SocketAddrV4> = (1..=18).map(|n| at(n, 1)).collect();
        let mut load: BTreeMap<SocketAddrV4, u32> = BTreeMap::new();
        for d in 0..600 {
            for a in choose(found.clone(), &[], 3, &mut TestRng::seeded(100 + d)) {
                *load.entry(a).or_default() += 1;
            }
        }
        assert_eq!(load.len(), 18);
        assert!(load.values().all(|n| (60..=140).contains(n)), "100 each on average: {load:?}");
    }
}

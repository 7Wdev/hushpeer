// Review of 3bddc8c. PART 1: put this into crates/hp-route/tests/rev_aa.rs (up to PART 2).
// All five tests fail on 3bddc8c.
//! Review of the anchor's acks (claude/m5a-anchor-acks 3bddc8c). Helpers copied from tests/router.rs.
use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::{commit_of, Input, Output, RouteParams, Router, Served, TagSource};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};
use std::collections::BTreeMap;

const T0: u64 = 1_764_000_000_000;
fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}
fn node(i: u8) -> Router {
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), T0);
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, T0, &mut TestRng::seeded(u64::from(i)));
    r
}
fn dev_tag(i: u8) -> [u8; 8] {
    tag(&key(i), TagKind::Device(&[i; 16]), T0 / 86_400_000)
}
fn rand_tag(rng: &mut TestRng) -> [u8; 8] {
    let mut t = [0u8; 8];
    rand_core::Rng::fill_bytes(rng, &mut t);
    t
}
fn bundle(to: [u8; 8], commit: [u8; 8], seed: u8, minutes: u32, rng: &mut TestRng) -> Bundle {
    let tags = [to, rand_tag(rng), rand_tag(rng), rand_tag(rng), commit];
    let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 1, expiry: (T0 / 60_000) as u32 + minutes, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) }).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}
fn up(link: u64) -> Input {
    Input::LinkUp { link, frame: FrameSize::M, link_secret: [link as u8; 32], uplink: false, metered: false }
}
fn secret(n: u64) -> [u8; 16] {
    let mut s = [3u8; 16];
    s[..8].copy_from_slice(&n.to_le_bytes());
    s
}
/// Frames both ways until quiet; `acks`: bundle id -> secret.
fn exchange(a: &mut Router, b: &mut Router, l: u64, now: u64, rng: &mut TestRng, acks: &BTreeMap<[u8; 16], [u8; 16]>) -> usize {
    let mut n = 0;
    for _ in 0..200 {
        let mut any = false;
        for side in 0..2 {
            let (x, y): (&mut Router, &mut Router) = if side == 0 { (&mut *a, &mut *b) } else { (&mut *b, &mut *a) };
            for o in x.step(Input::Pull { link: l, max_frames: 1000 }, now, rng) {
                if std::env::var("REV_TRACE").is_ok() && let Output::Event(e) = &o {
                    eprintln!("{} link {l} side {side}: {e:?}", now - T0);
                }
                let Output::Frame { plaintext, .. } = o else { continue };
                any = true;
                n += 1;
                for z in y.step(Input::Frame { link: l, plaintext }, now, rng) {
                    if std::env::var("REV_TRACE").is_ok() && let Output::Event(e) = &z {
                        eprintln!("{} link {l} at side {}: {e:?}", now - T0, 1 - side);
                    }
                    if let Output::ToSession { bundle_id, .. } = z {
                        y.step(Input::AckProduced { bundle_id, ack_secret: acks.get(&bundle_id).copied() }, now, rng);
                    }
                }
            }
        }
        if !any {
            break;
        }
    }
    n
}

/// S -> R -> C on standing links, `n` messages, one a second: how many acks S knows 2 min after.
fn many(anchored: bool, n: u64) -> usize {
    let mut rng = TestRng::seeded(5);
    let (mut s, mut r, mut c) = (node(1), node(2), node(3));
    if anchored {
        r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }]), T0, &mut rng);
        r.step(Input::SetLinkClient { link: 1, client: Some(4) }, T0, &mut rng);
        r.step(Input::SetLinkClient { link: 2, client: Some(1) }, T0, &mut rng);
    }
    s.step(up(1), T0, &mut rng);
    r.step(up(1), T0, &mut rng);
    r.step(up(2), T0, &mut rng);
    c.step(up(2), T0, &mut rng);
    let mut acks = BTreeMap::new();
    let start = T0 + 45_000;
    for now in (T0..start + n * 1000 + 120_000).step_by(500) {
        if now >= start && (now - start).is_multiple_of(1000) && (now - start) / 1000 < n {
            let k = (now - start) / 1000;
            let b = bundle(dev_tag(3), commit_of(&secret(k)), k as u8, 72 * 60, &mut rng);
            acks.insert(*b.bundle_id(), secret(k));
            s.step(Input::Own { bundle: b, ack_secret: Some(secret(k)) }, now, &mut rng);
        }
        for x in [&mut s, &mut r, &mut c] {
            x.step(Input::Tick, now, &mut rng);
        }
        exchange(&mut s, &mut r, 1, now, &mut rng, &acks);
        exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
    }
    (0..n).filter(|k| s.knows_ack(&commit_of(&secret(*k)))).count()
}

#[test]
fn more_than_64_acks_on_one_standing_link() {
    let (relay, anchor) = (many(false, 200), many(true, 200));
    eprintln!("200 messages on standing links: acks known over a relay {relay}, over an anchor {anchor}");
    assert_eq!((relay, anchor), (200, 200));
}

/// C is away when S writes; S's link to the anchor is replaced before C is back.
fn sender_relinks(relink: bool) -> Option<u64> {
    let mut rng = TestRng::seeded(6);
    let (mut s, mut r, mut c) = (node(1), node(2), node(3));
    r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }]), T0, &mut rng);
    s.step(up(1), T0, &mut rng);
    r.step(up(1), T0, &mut rng);
    r.step(Input::SetLinkClient { link: 1, client: Some(4) }, T0, &mut rng);
    let mut acks = BTreeMap::new();
    let b = bundle(dev_tag(3), commit_of(&secret(1)), 1, 72 * 60, &mut rng);
    acks.insert(*b.bundle_id(), secret(1));
    let mut b = Some(b);
    let mut l = 1;
    for now in (T0..T0 + 3_600_000).step_by(500) {
        if now == T0 + 40_000 {
            s.step(Input::Own { bundle: b.take().unwrap(), ack_secret: Some(secret(1)) }, now, &mut rng);
        }
        if relink && now == T0 + 100_000 {
            for x in [&mut s, &mut r] {
                x.step(Input::LinkDown { link: 1 }, now, &mut rng);
                x.step(up(3), now, &mut rng);
            }
            r.step(Input::SetLinkClient { link: 3, client: Some(4) }, now, &mut rng);
            l = 3;
        }
        if now == T0 + 200_000 {
            for x in [&mut c, &mut r] {
                x.step(up(2), now, &mut rng);
            }
            r.step(Input::SetLinkClient { link: 2, client: Some(1) }, now, &mut rng);
        }
        for x in [&mut s, &mut r, &mut c] {
            x.step(Input::Tick, now, &mut rng);
        }
        exchange(&mut s, &mut r, l, now, &mut rng, &acks);
        if now >= T0 + 200_000 {
            exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
        }
        if s.knows_ack(&commit_of(&secret(1))) {
            return Some((now - T0 - 200_000) / 1000);
        }
    }
    None
}

#[test]
fn the_ack_finds_the_sender_on_its_new_link() {
    let (same, new) = (sender_relinks(false), sender_relinks(true));
    eprintln!("ack at the sender after the client is back: same link {same:?} s, a new link of the same device {new:?} s");
    assert!(same.is_some() && new.is_some());
}

/// The unchanged set of served tags (what an anchor's node sends after every `Register`, a refused
/// one too): what it costs on each link.
#[test]
fn a_refused_registration_costs_no_frames_on_other_links() {
    let mut rng = TestRng::seeded(7);
    let (mut r, mut c) = (node(2), node(3));
    let set = || Input::SetServedTags(vec![Served { tag: dev_tag(9), client: 9 }]);
    r.step(set(), T0, &mut rng);
    r.step(up(1), T0, &mut rng);
    c.step(up(1), T0, &mut rng);
    let none = BTreeMap::new();
    exchange(&mut r, &mut c, 1, T0, &mut rng, &none);
    r.step(set(), T0 + 1000, &mut rng);
    let n = exchange(&mut r, &mut c, 1, T0 + 1000, &mut rng, &none);
    eprintln!("the same served tags again: {n} frames on an uninvolved link");
    assert_eq!(n, 0);
}

/// Somebody who saw the bundle on its way sends its own one with the same commit to the same tag.
#[test]
fn a_copied_commit_does_not_take_the_ack_from_the_sender() {
    for copied in [false, true] {
        let mut rng = TestRng::seeded(8);
        let (mut s, mut m, mut r, mut c) = (node(1), node(4), node(2), node(3));
        r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }]), T0, &mut rng);
        for (l, x) in [(1, &mut s), (3, &mut m)] {
            x.step(up(l), T0, &mut rng);
            r.step(up(l), T0, &mut rng);
            r.step(Input::SetLinkClient { link: l, client: Some(l + 10) }, T0, &mut rng);
        }
        let mut acks = BTreeMap::new();
        let b = bundle(dev_tag(3), commit_of(&secret(1)), 1, 72 * 60, &mut rng);
        acks.insert(*b.bundle_id(), secret(1));
        s.step(Input::Own { bundle: b, ack_secret: Some(secret(1)) }, T0, &mut rng);
        let fake = bundle(dev_tag(3), commit_of(&secret(1)), 2, 72 * 60, &mut rng);
        if copied {
            m.step(Input::Own { bundle: fake, ack_secret: None }, T0 + 5_000, &mut rng);
        }
        let mut knows = None;
        for now in (T0..T0 + 600_000).step_by(500) {
            if now == T0 + 60_000 {
                c.step(up(2), now, &mut rng);
                r.step(up(2), now, &mut rng);
                r.step(Input::SetLinkClient { link: 2, client: Some(1) }, now, &mut rng);
            }
            for x in [&mut s, &mut m, &mut r, &mut c] {
                x.step(Input::Tick, now, &mut rng);
            }
            exchange(&mut s, &mut r, 1, now, &mut rng, &acks);
            exchange(&mut m, &mut r, 3, now, &mut rng, &acks);
            if now >= T0 + 60_000 {
                exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
            }
            if knows.is_none() && s.knows_ack(&commit_of(&secret(1))) {
                knows = Some((now - T0 - 60_000) / 1000);
            }
        }
        eprintln!("commit copied {copied}: the sender knows after {knows:?} s, the copier {}", m.knows_ack(&commit_of(&secret(1))));
        assert!(knows.is_some());
    }
}

/// 20 000 given holds that expire later push out the honest ones.
#[test]
fn long_lived_holds_do_not_push_out_the_others_acks() {
    let mut rng = TestRng::seeded(9);
    let (mut s, mut m, mut mc, mut r, mut c) = (node(1), node(4), node(5), node(2), node(3));
    r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }, Served { tag: dev_tag(5), client: 5 }]), T0, &mut rng);
    for (l, client, x) in [(1, 11, &mut s), (2, 1, &mut c), (3, 13, &mut m), (4, 5, &mut mc)] {
        x.step(up(l), T0, &mut rng);
        r.step(up(l), T0, &mut rng);
        r.step(Input::SetLinkClient { link: l, client: Some(client) }, T0, &mut rng);
    }
    let mut acks = BTreeMap::new();
    let mut now = T0;
    let mut given = 0u64;
    while given < 20_400 {
        now += 500;
        for _ in 0..4 {
            let to = bundle(dev_tag(5), rand_tag(&mut rng), given as u8, 14 * 1440, &mut rng);
            r.step(Input::OracleBundle { bundle: to }, now, &mut rng);
            given += 1;
        }
        r.step(Input::Tick, now, &mut rng);
        mc.step(Input::Tick, now, &mut rng);
        exchange(&mut r, &mut mc, 4, now, &mut rng, &acks);
    }
    let took = (now - T0) / 60_000;
    let b = bundle(dev_tag(3), commit_of(&secret(1)), 1, ((now - T0) / 60_000) as u32 + 72 * 60, &mut rng);
    acks.insert(*b.bundle_id(), secret(1));
    s.step(Input::Own { bundle: b, ack_secret: Some(secret(1)) }, now, &mut rng);
    let sent = now;
    let mut knows = None;
    while knows.is_none() && now < sent + 600_000 {
        now += 500;
        for x in [&mut s, &mut r, &mut c] {
            x.step(Input::Tick, now, &mut rng);
        }
        exchange(&mut s, &mut r, 1, now, &mut rng, &acks);
        exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
        if s.knows_ack(&commit_of(&secret(1))) {
            knows = Some((now - sent) / 1000);
        }
    }
    eprintln!("after {given} holds of 14 days in {took} min: the sender knows after {knows:?} s");
    assert!(knows.is_some());
}


// ===== PART 2: append to crates/hp-net/src/node.rs. All three tests fail on 7ba349d.
#[cfg(test)]
mod rev_aa {
    //! Review of the client's retry (claude/m5a-register-again 7ba349d).
    use super::*;
    use crate::NetError;
    use n0_mainline::MutableItem;

    #[derive(Clone, Default)]
    struct Quiet(Arc<std::sync::atomic::AtomicUsize>);
    impl DhtApi for Quiet {
        async fn bootstrapped(&self) -> bool {
            true
        }
        async fn public_v4(&self) -> Option<SocketAddrV4> {
            None
        }
        async fn local_port(&self) -> Option<u16> {
            None
        }
        async fn announce(&self, _: [u8; 20], _: Option<u16>) -> Result<(), NetError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        }
        async fn get_peers(&self, _: [u8; 20]) -> Vec<SocketAddrV4> {
            Vec::new()
        }
        async fn put_mutable(&self, _: MutableItem) -> Result<(), NetError> {
            Ok(())
        }
        async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, _: [u8; 32], _: F) -> Option<MutableItem> {
            None
        }
        async fn get_mutable_salted(&self, _: [u8; 32], _: Vec<u8>) -> Option<MutableItem> {
            None
        }
        async fn send_datagram(&self, _: Vec<u8>, _: SocketAddrV4) {}
    }

    type Keep = (mpsc::UnboundedReceiver<NetEvent>, mpsc::UnboundedReceiver<Internal>, mpsc::UnboundedReceiver<hp_link::LinkEvent>);

    fn actor(dht: Quiet) -> (Actor<Quiet>, Keep) {
        let mut rng = hp_link::rng::OsRng;
        let mut mc = hp_link::ManagerConfig::lan(Vec::new());
        mc.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
        mc.discovery = false;
        let (links, lrx) = hp_link::LinkManager::start(mc, Box::new(hp_link::rng::OsRng), now_ms()).unwrap();
        let id = NodeIdentity::generate(0, now_ms(), &hp_link::tls::provider(), &mut rng).unwrap();
        let node_key = *id.node_id();
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_nonblocking(true).unwrap();
        let sock = quinn::Runtime::wrap_udp_socket(&quinn::TokioRuntime, s).unwrap();
        let quic = Arc::new(QuicNode::with_socket(id, sock, hp_link::tls::provider()).unwrap());
        let (events, erx) = mpsc::unbounded_channel();
        let (itx, irx) = mpsc::unbounded_channel();
        let (quic6, v6_addrs, port, cfg) = (None, Vec::new(), 0, NetConfig::new(false));
        let mut a = Actor { cfg, dht, quic, quic6, v6_addrs, node_key, links, events, port, peers: BTreeMap::new(), by_link: HashMap::new(), own: None, mapping: None, mapped: None, reflexive: None, published_ms: 0, published_epoch: u64::MAX, published_mapped: None, knock_slot: 0, knock_seen: HashMap::new(), invite_knocks: Vec::new(), poll_fast: false, last_poll_ms: 0, invite_announced_ms: 0, invite_dialed: HashMap::new(), relay: None, relay_announced_ms: 0, netlinks: HashMap::new(), anchors: Vec::new(), register_again: BTreeMap::new(), anchor_pending: HashMap::new(), anchor_search_ms: 0, published_anchors: Vec::new(), remote_of: HashMap::new(), relay_dialing: std::collections::HashSet::new(), waiting_addr: HashMap::new(), waiting: HashMap::new(), circuits: HashMap::new(), my_circuits: HashMap::new(), circuit_dialing: std::collections::HashSet::new(), early_dials: HashMap::new(), early_streams: HashMap::new(), holder_dialing: HashMap::new(), circuit_nodes: Vec::new(), my_tags: Vec::new(), collected_ms: 0, sought: HashMap::new(), invite_cache: Vec::new(), backup: None, fetching: Vec::new(), fetch_sought: HashMap::new(), recovery: Vec::new(), recovery_sought: HashMap::new(), relay_peers: std::collections::HashSet::new(), invite_dht: Vec::new(), relayed_links: std::collections::HashSet::new(), relay_first: std::collections::HashSet::new(), invite_dht_ms: 0, dht_sought: HashMap::new(), cached: HashMap::new(), served: HashMap::new(), served_announced_ms: 0, ip: InvitePunchState::default(), punch_nonces: HashMap::new(), itx, t0: 0, started: false, bound_links: HashMap::new() };
        for l in 1..=3u64 {
            a.netlinks.insert(l, NetLink { peer: [l as u8; 32], reasm: NetReassembly::default(), seq: 0 });
        }
        (a, (erx, irx, lrx))
    }

    fn answer(tags: &[[u8; 8]], refused: &[[u8; 8]]) -> NetMsg {
        NetMsg::Registered(tags.iter().map(|t| RegisteredItem { tag: *t, status: if refused.contains(t) { RegStatus::Refused } else { RegStatus::Ok }, hold_until_min: 0 }).collect())
    }

    /// How often an anchor that keeps refusing one tag (the last of `n`) is asked in an hour.
    fn asked(a: &mut Actor<Quiet>, n: u8) -> usize {
        let tags: Vec<[u8; 8]> = (0..n).map(|i| [i + 1; 8]).collect();
        a.my_tags = tags.clone();
        a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1) });
        let refused = [tags[tags.len() - 1]];
        let mut times = 0;
        let start = now_ms();
        let mut now = start;
        a.register(1);
        loop {
            for c in tags.chunks(hp_wire::consts::REGISTER_MAX as usize) {
                a.on_net_msg(1, answer(c, &refused));
            }
            let Some((due, wait)) = a.register_again.get(&1).copied() else { return times };
            // `on_net_msg` reads the real clock: the wait is what it set beyond it
            let w = due.saturating_sub(now_ms());
            assert!(w <= wait);
            now += w;
            if now > start + 3_600_000 {
                return times;
            }
            a.tick_tags(due);
            assert_eq!(a.register_again.get(&1).map(|x| x.0), Some(0), "asked again");
            times += 1;
        }
    }

    #[tokio::test]
    async fn more_tags_than_one_message_holds_keep_the_growing_wait() {
        let mut n = Vec::new();
        for tags in [20, 21] {
            let (mut a, _keep) = actor(Quiet::default());
            n.push(asked(&mut a, tags));
        }
        eprintln!("one tag refused for good: asked {} times in an hour with 20 tags, {} with 21", n[0], n[1]);
        assert!(n[1] <= 14, "{n:?}");
    }

    /// The anchor's side: another device's refused registration makes it announce everything again.
    #[tokio::test]
    async fn a_refused_registration_does_not_renew_the_announcements() {
        let dht = Quiet::default();
        let (mut a, _keep) = actor(dht.clone());
        a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
        let reg = |t: &[[u8; 8]]| NetMsg::Register(t.iter().map(|t| RegisterItem { tag: *t, hold_until_min: 0, flags: 0 }).collect());
        let tags: Vec<[u8; 8]> = (0..20).map(|i| [i + 1; 8]).collect();
        a.on_net_msg(1, reg(&tags));
        a.tick_tags(now_ms());
        tokio::time::sleep(Duration::from_millis(50)).await;
        let first = dht.0.load(std::sync::atomic::Ordering::Relaxed);
        for _ in 0..3 {
            a.on_net_msg(2, reg(&tags[..1]));
            a.tick_tags(now_ms());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let again = dht.0.load(std::sync::atomic::Ordering::Relaxed) - first;
        eprintln!("announced {first} at first, {again} more for 3 refused registrations");
        assert_eq!((first, again), (20, 0));
    }

    /// The backup's tag is refused (the old key still has it): nobody asks again for that one.
    #[tokio::test]
    async fn a_refused_backup_is_posted_again() {
        let (mut a, _keep) = actor(Quiet::default());
        let (t, b) = ([1u8; 8], [9u8; 8]);
        a.my_tags = vec![t];
        a.backup = Some((b, vec![0; 100]));
        a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1) });
        let seq = |a: &Actor<Quiet>| a.netlinks.get(&1).map(|n| n.seq).unwrap();
        a.register(1);
        a.post_backup(1);
        a.on_net_msg(1, answer(&[t], &[t]));
        a.on_net_msg(1, answer(&[b], &[b]));
        let due = a.register_again.get(&1).unwrap().0;
        let before = seq(&a);
        a.tick_tags(due);
        let sent = seq(&a) - before;
        a.on_net_msg(1, answer(&[t], &[]));
        let waits = a.register_again.get(&1).is_some_and(|x| x.0 != 0);
        eprintln!("the retry sent {sent} message(s) (1 = the tags alone); still waiting to ask: {waits}");
        assert!(sent >= 3 || waits, "the backup is never posted again on this link");
    }
}

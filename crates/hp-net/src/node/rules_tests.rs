//! Rules of M4 that had their code and no test (`docs/reports/spec-audit.md`, part F).
use super::register_again_tests::{actor, Quiet};
use super::*;
use crate::punch::seal_invite;

const HERE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1);

fn anchor(link: LinkId) -> AnchorLink {
    AnchorLink { link, relay_node_key: [link as u8; 32], addr: HERE, full: false, kept: Vec::new() }
}

/// §4.3: whoever a client dialed to have it as an anchor becomes one only with a hello that holds: the
/// proof of work, for this week or the last, signed by the relay for this very link.
#[tokio::test]
async fn a_relay_without_a_valid_hello_is_no_anchor() {
    let (mut a, _keep) = actor(Quiet::default());
    a.cfg.pow_bits = 6;
    let week = relay_id::week_of(now_ms() / 1000);
    let id = RelayIdentity::new([7; 32], week, 6);
    // the peer of link 1 is [1; 32]
    let good = id.hello(&[1; 32], 2, 256);
    let with = |f: &dyn Fn(&mut hp_wire::net::RelayHello)| {
        let mut h = good.clone();
        f(&mut h);
        h
    };
    let no_work = (1..).map(|n| with(&|h| h.pow_nonce = h.pow_nonce.wrapping_add(n))).find(|h| !relay_id::verify_hello(h, &[1; 32], week, 6)).unwrap();
    let bad = [
        ("without the work", no_work),
        ("made for another link", id.hello(&[2; 32], 2, 256)),
        ("of two weeks ago", RelayIdentity::new([7; 32], week - 2, 6).hello(&[1; 32], 2, 256)),
        ("with another's signature", with(&|h| h.sig[0] ^= 1)),
        ("with another key", with(&|h| h.relay_key = RelayIdentity::new([8; 32], week, 6).hello(&[1; 32], 2, 256).relay_key)),
    ];
    for (what, h) in bad {
        a.anchor_pending.insert([1; 32], (HERE, 0));
        a.on_net_msg(1, NetMsg::RelayHello(Box::new(h)));
        assert!(a.anchors.is_empty() && a.said.is_empty(), "{what}");
        assert!(a.anchor_pending.is_empty(), "{what}: given up");
    }
    // a good one from a peer that wasn't dialed for it
    a.on_net_msg(1, NetMsg::RelayHello(Box::new(good.clone())));
    assert!(a.anchors.is_empty(), "nobody asked it");
    a.anchor_pending.insert([1; 32], (HERE, 0));
    a.on_net_msg(1, NetMsg::RelayHello(Box::new(good)));
    assert_eq!(a.anchors.iter().map(|x| x.link).collect::<Vec<_>>(), [1], "control");
}

/// §15.28: an invite punch is acted on only if it comes from an anchor's link, also when its seal holds.
#[tokio::test]
async fn an_invite_punch_counts_from_an_anchors_link_only() {
    let (mut a, (mut ev, ..)) = actor(Quiet::default());
    a.anchors.push(anchor(1));
    a.ip.own = vec![([1; 8], SecretBytes::from_array([11; 32]))];
    let mut said = |a: &mut Actor<Quiet>, link: LinkId, nonce: u8| {
        let from = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 9);
        let p = PunchPlain { candidates: vec![from], node_key: [7; 32], nonce: [nonce; 16], timestamp: now_ms() / 1000 };
        let sealed = seal_invite(&p, &SecretBytes::from_array([11; 32]), &mut hp_link::rng::OsRng).unwrap();
        a.on_net_msg(link, NetMsg::PunchForward { observed: Endpoint::ipv4(from.ip().octets(), from.port()), sealed: Box::new(sealed) });
        std::iter::from_fn(|| ev.try_recv().ok()).filter(|e| matches!(e, NetEvent::InvitePunched { .. })).count()
    };
    assert_eq!(said(&mut a, 2, 1), 0, "another's link");
    assert!(a.invite_dialed.is_empty(), "and nobody is dialed");
    assert_eq!(said(&mut a, 1, 2), 1, "control: the anchor's");
    assert_eq!(a.invite_dialed.len(), 1);
}

/// §4.1: a dial that meets another node key than the expected one gives no link and is closed, on each of
/// the ways that expect one: a contact's address, a knock's, the last known ones.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dial_that_meets_another_node_is_closed() {
    let wait = Duration::from_secs(20);
    let key = ([1u8; 32], [2u8; 16]);
    for way in ["direct", "knock", "last known"] {
        for right in [false, true] {
            let (mut a, (_ev, _i, mut links)) = actor(Quiet::default());
            let id = NodeIdentity::generate(0, now_ms(), &hp_link::tls::provider(), &mut hp_link::rng::OsRng).unwrap();
            let expect = if right { *id.node_id() } else { [9; 32] };
            let n = QuicNode::bind(id, "127.0.0.1:0".parse().unwrap()).unwrap();
            let at = n.local_addr().unwrap();
            match way {
                "direct" => {
                    let dev = ContactDevice { account: key.0, device_id: key.1, a: Ed25519PublicKey::from_bytes([4; 32]), addr_key: SecretBytes::from_array([5; 32]) };
                    a.peers.insert(key, Peer { dev, race: Race::new(), node_key: Some(expect), next_lookup_ms: 0, misses: 0, anchors: Vec::new(), rekey_ms: 0, retried: false });
                    a.dial_now(key, at, race::Tier::Ipv6);
                }
                "knock" => a.knock_connect(at, Some(expect), Some(key)),
                _ => {
                    a.cfg.last_endpoints = vec![KnownEndpoint { account: key.0, device_id: key.1, node_key: expect, addr: at }];
                    a.dial_last_known();
                }
            }
            let l = tokio::time::timeout(wait, n.accept()).await.expect("dialed").unwrap();
            // the manager's own words, such as its address, aside
            let mut up = async || loop {
                if let Some(hp_link::LinkEvent::Up { peer, .. }) = links.recv().await {
                    return peer;
                }
            };
            if right {
                let _l = l.unwrap_or_else(|e| panic!("{way}: control: {e:?}"));
                assert_eq!(tokio::time::timeout(wait, up()).await.unwrap_or_else(|_| panic!("{way}: control: a link")), expect, "{way}");
            } else {
                // the refusal can come before this end has the link
                match l {
                    Ok(l) => assert_eq!(tokio::time::timeout(wait, l.closed_reason()).await.unwrap_or_else(|_| panic!("{way}: left open")), Some(CloseReason::NameMismatch), "{way}"),
                    Err(e) => assert!(format!("{e:?}").contains(&format!("closed by peer: {}", CloseReason::NameMismatch as u32)), "{way}: {e:?}"),
                }
                assert!(tokio::time::timeout(Duration::from_millis(300), up()).await.is_err(), "{way}: a link of it");
            }
        }
    }
}

/// §15.15: a stream that comes before its `RelayOpen` is held, a few for each link and not for long.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn few_streams_are_held_before_their_circuit_is_opened() {
    let (mut a, _keep) = actor(Quiet::default());
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    let node = || {
        let id = NodeIdentity::generate(0, now_ms(), &hp_link::tls::provider(), &mut hp_link::rng::OsRng).unwrap();
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_nonblocking(true).unwrap();
        // an internet endpoint: it takes the circuits' streams
        QuicNode::with_socket(id, quinn::Runtime::wrap_udp_socket(&quinn::TokioRuntime, s).unwrap(), hp_link::tls::provider()).unwrap()
    };
    let (n, m) = (node(), node());
    let to = n.local_addr().unwrap();
    let (l, k) = tokio::join!(n.accept(), m.connect(to));
    let (_l, k) = (l.unwrap().unwrap(), k.unwrap());
    let held = |a: &Actor<Quiet>, link: LinkId| a.early_streams.values().filter(|e| e.link == link).count();
    for i in 0..3 * EARLY_STREAMS_PER_LINK as u32 {
        let (s, r) = k.open_extra().await.unwrap();
        a.on_circuit_stream(i, 1, s, r);
    }
    assert_eq!(held(&a, 1), EARLY_STREAMS_PER_LINK);
    // another link has its own, and none takes the place of the first
    let (s, r) = k.open_extra().await.unwrap();
    a.on_circuit_stream(0, 2, s, r);
    let (s, r) = k.open_extra().await.unwrap();
    a.on_circuit_stream(100, 2, s, r);
    assert_eq!((held(&a, 1), held(&a, 2)), (EARLY_STREAMS_PER_LINK, 1));
    assert!(a.early_streams.values().all(|e| e.until_ms <= now_ms() + EARLY_STREAM_HOLD.as_millis() as u64));
    // their time is over: the next one finds the place
    a.early_streams.values_mut().for_each(|e| e.until_ms = now_ms() - 1);
    let (s, r) = k.open_extra().await.unwrap();
    a.on_circuit_stream(200, 1, s, r);
    assert_eq!(a.early_streams.keys().copied().collect::<Vec<_>>(), [200]);
}

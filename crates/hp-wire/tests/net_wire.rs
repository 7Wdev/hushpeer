//! M4 net channel (docs/spec/M4-net.md §5): golden vectors, round trips, rejections, carriage.

mod common;

use common::*;
use hp_wire::consts::{INVITE_BUNDLE_MAX, NET_VERSION, PUNCH_SEALED_LEN, REGISTER_MAX};
use hp_wire::net::*;
use hp_wire::{Endpoint, ErrorKind};

fn reg(n: u8) -> Vec<RegisterItem> {
    (0..n).map(|i| RegisterItem { tag: pat::<8>(i), hold_until_min: 29_000_000 + u32::from(i), flags: i % 4 }).collect()
}

fn msgs() -> Vec<(&'static str, NetMsg)> {
    vec![
        ("net_relay_hello", NetMsg::RelayHello(Box::new(RelayHello { relay_key: pat::<32>(1), week: 2_918, pow_nonce: 0x0102_0304_0506_0708, caps: CAP_DATA_RELAY | CAP_HOLDING, rate_cap_kbit: 256, sig: pat::<64>(2) }))),
        ("net_register", NetMsg::Register(reg(3))),
        ("net_register_held", NetMsg::Register(vec![
            RegisterItem { tag: pat::<8>(32), hold_until_min: 0, flags: REG_HELD },
            RegisterItem { tag: pat::<8>(33), hold_until_min: 0, flags: REG_RESERVED_INVITE_TAG | REG_HELD },
        ])),
        ("net_registered", NetMsg::Registered(vec![
            RegisteredItem { tag: pat::<8>(3), status: RegStatus::Ok, hold_until_min: 29_000_100 },
            RegisteredItem { tag: pat::<8>(4), status: RegStatus::QuotaFull, hold_until_min: 0 },
            RegisteredItem { tag: pat::<8>(5), status: RegStatus::Refused, hold_until_min: 0 },
        ])),
        ("net_unregister", NetMsg::Unregister(vec![pat::<8>(6), pat::<8>(7)])),
        ("net_cache_bundle", NetMsg::CacheBundle { invite_tag: pat::<8>(8), bundle: (0..300u16).map(|i| i as u8).collect() }),
        ("net_fetch_bundle", NetMsg::FetchBundle { invite_tag: pat::<8>(9) }),
        ("net_bundle_reply_found", NetMsg::BundleReply { invite_tag: pat::<8>(10), bundle: Some(vec![0xab; 100]) }),
        ("net_bundle_reply_none", NetMsg::BundleReply { invite_tag: pat::<8>(11), bundle: None }),
        ("net_drop_bundle", NetMsg::DropBundle { invite_tag: pat::<8>(12) }),
        ("net_punch_request", NetMsg::PunchRequest { target: pat::<32>(13), sealed: boxed::<PUNCH_SEALED_LEN>(14) }),
        ("net_punch_forward", NetMsg::PunchForward { observed: ep(15, 51_234), sealed: boxed::<PUNCH_SEALED_LEN>(16) }),
        ("net_invite_punch", NetMsg::InvitePunch { invite_tag: pat::<8>(23), sealed: boxed::<PUNCH_SEALED_LEN>(24) }),
        ("net_ask_client", NetMsg::AskClient { ask: 0x0102_0304, tag: pat::<8>(25) }),
        ("net_client_reply_found", NetMsg::ClientReply { ask: 0x0102_0304, tag: pat::<8>(26), bundle: Some(vec![0xcd; 100]) }),
        ("net_client_reply_none", NetMsg::ClientReply { ask: 5, tag: pat::<8>(27), bundle: None }),
        ("net_fetch_piece", NetMsg::FetchPiece { first: pat::<8>(28), tag: pat::<8>(29) }),
        ("net_take_there", NetMsg::TakeThere { answer: false, tags: vec![pat::<8>(30), pat::<8>(31)] }),
        ("net_take_there_answer", NetMsg::TakeThere { answer: true, tags: vec![pat::<8>(30)] }),
        ("net_fetch_there", NetMsg::FetchThere { relay: Endpoint::ipv4([198, 51, 100, 7], 4_433), node_key: pat::<32>(32), tag: pat::<8>(33) }),
        ("net_there", NetMsg::There(vec![(pat::<8>(34), ThereStatus::Brought), (pat::<8>(35), ThereStatus::Nobody), (pat::<8>(36), ThereStatus::NotNow)])),
        ("net_relay_open", NetMsg::RelayOpen { circuit_id: 0xdead_beef, target: pat::<32>(17) }),
        ("net_relay_incoming", NetMsg::RelayIncoming { circuit_id: 7 }),
        ("net_relay_accept", NetMsg::RelayAccept { circuit_id: 7 }),
        ("net_relay_close", NetMsg::RelayClose { circuit_id: 7, reason: CloseReason::Cap }),
        ("net_probe_request", NetMsg::ProbeRequest { nonce: pat::<16>(18), target: ep(19, 40_000) }),
        ("net_probe_ask", NetMsg::ProbeAsk { nonce: pat::<16>(20), target: ep(21, 40_001) }),
        ("net_probe_done", NetMsg::ProbeDone { nonce: pat::<16>(22), sent: 1 }),
    ]
}

#[test]
fn golden_vectors_and_round_trips() {
    let all = msgs();
    // every type is covered
    let types: std::collections::BTreeSet<u8> = all.iter().map(|(_, m)| m.msg_type()).collect();
    assert_eq!(types, (0x01..=0x18).collect());
    for (name, m) in all {
        let data = m.encode().unwrap();
        assert_eq!(data[0], NET_VERSION);
        golden(name, &data);
        assert_eq!(NetMsg::decode(m.msg_type(), &data).unwrap(), Some(m.clone()), "{name}");
        // trailing byte, truncation, unknown version
        let mut t = data.clone();
        t.push(0);
        assert!(NetMsg::decode(m.msg_type(), &t).is_err(), "{name}: trailing byte");
        assert!(NetMsg::decode(m.msg_type(), &data[..data.len() - 1]).is_err(), "{name}: truncated");
        let mut v = data.clone();
        v[0] = NET_VERSION + 1;
        assert_eq!(NetMsg::decode(m.msg_type(), &v).unwrap_err().kind, ErrorKind::UnknownVersion, "{name}");
    }
}

#[test]
fn unknown_types_are_ignored() {
    for ty in [0x00u8, 0x19, 0x7f, 0xff] {
        assert_eq!(NetMsg::decode(ty, &[NET_VERSION, 1, 2, 3]).unwrap(), None);
    }
}

#[test]
fn limits_are_enforced() {
    // counts: 1..=REGISTER_MAX
    assert!(NetMsg::Register(vec![]).encode().is_err());
    assert!(NetMsg::Register(reg(REGISTER_MAX as u8 + 1)).encode().is_err());
    let max = NetMsg::Register(reg(REGISTER_MAX as u8)).encode().unwrap();
    assert!(NetMsg::decode(msg_type::REGISTER, &max).unwrap().is_some());
    let mut over = max.clone();
    over[1] = REGISTER_MAX as u8 + 1;
    assert!(NetMsg::decode(msg_type::REGISTER, &over).is_err());
    let mut zero = vec![NET_VERSION, 0];
    assert!(NetMsg::decode(msg_type::UNREGISTER, &zero).is_err());
    assert!(NetMsg::decode(msg_type::TAKE_THERE, &zero).is_err());
    assert!(NetMsg::TakeThere { answer: false, tags: vec![[0; 8]; REGISTER_MAX as usize + 1] }.encode().is_err());
    assert!(NetMsg::decode(msg_type::THERE, &zero).is_err());
    assert!(NetMsg::There(vec![([0; 8], ThereStatus::Nobody); REGISTER_MAX as usize + 1]).encode().is_err());
    // the answers wanted, and what came of it: nothing else has a meaning yet
    let mut take = NetMsg::TakeThere { answer: true, tags: vec![[7; 8]] }.encode().unwrap();
    take[2] = 2;
    assert_eq!(NetMsg::decode(msg_type::TAKE_THERE, &take).unwrap_err().kind, ErrorKind::ReservedNonZero);
    let mut there = NetMsg::There(vec![([7; 8], ThereStatus::NotNow)]).encode().unwrap();
    *there.last_mut().unwrap() = 3;
    assert!(NetMsg::decode(msg_type::THERE, &there).is_err());
    zero[1] = 1;
    // register flags: reserved bits
    let mut bad = NetMsg::Register(reg(1)).encode().unwrap();
    let last = bad.len() - 1;
    bad[last] = 0x08;
    assert_eq!(NetMsg::decode(msg_type::REGISTER, &bad).unwrap_err().kind, ErrorKind::ReservedNonZero);
    // RelayHello caps: reserved bits
    let NetMsg::RelayHello(h) = &msgs()[0].1 else { unreachable!() };
    let mut hb = NetMsg::RelayHello(h.clone()).encode().unwrap();
    hb[1 + 32 + 4 + 8] = 0x08;
    assert_eq!(NetMsg::decode(msg_type::RELAY_HELLO, &hb).unwrap_err().kind, ErrorKind::ReservedNonZero);
    // bundle lengths: 1..=INVITE_BUNDLE_MAX
    assert!(NetMsg::CacheBundle { invite_tag: [0; 8], bundle: vec![] }.encode().is_err());
    assert!(NetMsg::CacheBundle { invite_tag: [0; 8], bundle: vec![1; INVITE_BUNDLE_MAX + 1] }.encode().is_err());
    assert!(NetMsg::CacheBundle { invite_tag: [0; 8], bundle: vec![1; INVITE_BUNDLE_MAX] }.encode().is_ok());
    // punch: the sealed length is fixed
    let p = NetMsg::PunchRequest { target: [0; 32], sealed: Box::new([0; PUNCH_SEALED_LEN]) }.encode().unwrap();
    let mut pl = p.clone();
    pl[1 + 32 + 1] ^= 1;
    assert!(NetMsg::decode(msg_type::PUNCH_REQUEST, &pl).is_err());
    // status and reason values
    let mut rs = NetMsg::Registered(vec![RegisteredItem { tag: [0; 8], status: RegStatus::Ok, hold_until_min: 0 }]).encode().unwrap();
    rs[2 + 8] = 3;
    assert!(NetMsg::decode(msg_type::REGISTERED, &rs).is_err());
    let mut rc = NetMsg::RelayClose { circuit_id: 1, reason: CloseReason::Done }.encode().unwrap();
    rc[5] = 4;
    assert!(NetMsg::decode(msg_type::RELAY_CLOSE, &rc).is_err());
    let mut br = NetMsg::BundleReply { invite_tag: [0; 8], bundle: None }.encode().unwrap();
    br[9] = 2;
    assert!(NetMsg::decode(msg_type::BUNDLE_REPLY, &br).is_err());
    let mut cr = NetMsg::ClientReply { ask: 1, tag: [0; 8], bundle: None }.encode().unwrap();
    cr[13] = 2;
    assert!(NetMsg::decode(msg_type::CLIENT_REPLY, &cr).is_err());
    for n in [0, INVITE_BUNDLE_MAX + 1] {
        assert!(NetMsg::ClientReply { ask: 1, tag: [0; 8], bundle: Some(vec![1; n]) }.encode().is_err());
    }
    let full = NetMsg::ClientReply { ask: 1, tag: [0; 8], bundle: Some(vec![1; INVITE_BUNDLE_MAX]) }.encode().unwrap();
    assert!(NetMsg::decode(msg_type::CLIENT_REPLY, &full).unwrap().is_some());
    let mut empty = full;
    empty[14..16].fill(0);
    assert!(NetMsg::decode(msg_type::CLIENT_REPLY, &empty).is_err());
    assert!(NetMsg::ProbeDone { nonce: [0; 16], sent: 2 }.encode().is_err());
}

#[test]
fn parts_and_reassembly() {
    // a message spanning several S-frame parts (cap 100) is split and reassembled in order
    let m = NetMsg::CacheBundle { invite_tag: pat::<8>(1), bundle: (0..1000u16).map(|i| i as u8).collect() };
    let parts = split(&m, 0, 100).unwrap();
    assert!(parts.len() > 1);
    let mut r = NetReassembly::default();
    let mut got = None;
    for p in &parts {
        let body = p.encode().unwrap();
        assert_eq!(body[0], CHANNEL_NET);
        let back = NetPart::decode(&body).unwrap();
        assert_eq!(&back, p);
        if let Some(x) = r.push(back).unwrap() {
            got = Some(x);
        }
    }
    assert_eq!(got, Some(Some(m)));
    // the next message has the next sequence number; a skipped one is an error
    let next = split(&NetMsg::FetchBundle { invite_tag: [1; 8] }, 1, 100).unwrap();
    assert!(r.push(next[0].clone()).unwrap().is_some());
    let skip = split(&NetMsg::FetchBundle { invite_tag: [1; 8] }, 5, 100).unwrap();
    assert!(r.push(skip[0].clone()).is_err());
    // a route-channel body is not a net part
    let mut body = next[0].encode().unwrap();
    body[0] = 0x01;
    assert!(NetPart::decode(&body).is_err());
    // an unknown type reassembles to Some(None): ignored, the link stays up
    let mut r = NetReassembly::default();
    let unknown = NetPart { msg_type: 0x40, msg_seq: 0, part: 0, parts: 1, data: vec![NET_VERSION, 9] };
    assert_eq!(r.push(unknown).unwrap(), Some(None));
}

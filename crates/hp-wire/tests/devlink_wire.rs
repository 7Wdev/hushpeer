//! M5a device link (docs/spec/M5a-devices-mailboxes.md §2, §7.2, §7.3): link code, messages,
//! sealed plaintexts, carriage. Golden vectors, round trips, rejections.

mod common;

use common::*;
use hp_wire::consts::*;
use hp_wire::devlink::*;
use hp_wire::{ErrorKind, Field};
use zeroize::Zeroizing;

fn code() -> LinkCode {
    LinkCode {
        commit: pat::<32>(0x31),
        expires_min: 29_000_600,
        hints: vec![
            LinkHint::V4 { addr: [192, 168, 1, 20], port: 47_100 },
            LinkHint::V4 { addr: [10, 0, 0, 7], port: 47_100 },
            LinkHint::V6 { addr: [0xfd, 0x12, 0x34, 0x56, 0x78, 0x9a, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0x20], port: 47_101 },
        ],
    }
}

fn msgs() -> Vec<(&'static str, DevlinkMsg)> {
    vec![
        ("devlink_hello", DevlinkMsg::Hello { pk_n: boxed(1), nonce_n: pat::<16>(2), proof: pat::<32>(3) }),
        ("devlink_offer", DevlinkMsg::Offer { pk_e: boxed(4), ct_1: boxed(5), nonce_e: pat::<16>(6) }),
        ("devlink_accept", DevlinkMsg::Accept { ct_2: boxed(7), mac_n: pat::<32>(8) }),
        ("devlink_confirm", DevlinkMsg::Confirm { mac_e: pat::<32>(9) }),
        ("devlink_abort", DevlinkMsg::Abort { reason: AbortReason::CodeSeenTwice }),
        ("devlink_sealed", DevlinkMsg::Sealed { ctr: 3, ct: (0..200u16).map(|i| i as u8).collect() }),
        ("devlink_resume_hello", DevlinkMsg::ResumeHello { nonce_n: pat::<16>(10), resume_id: pat::<16>(11) }),
        ("devlink_resume_offer", DevlinkMsg::ResumeOffer { nonce_e: pat::<16>(12) }),
    ]
}

fn rec(kind: u8, body: Vec<u8>) -> Record {
    Record { kind, body: Zeroizing::new(body) }
}

fn offer() -> DeviceOffer {
    let mut entry = device(0x50, 0x01);
    let pk = prekey();
    entry.device_id = pk.device_id;
    entry.added_at = 0;
    DeviceOffer { entry, prekey: pk }
}

fn inners() -> Vec<(&'static str, SealedInner)> {
    vec![
        ("devlink_in_account_hello", SealedInner::AccountHello(AccountHello { name: b"Ada".to_vec(), device_count: 2, label: b"work laptop".to_vec(), node_again: [7; 32] })),
        ("devlink_in_join_answer", SealedInner::JoinAnswer(JoinAnswer { accept: true, label: b"phone".to_vec() })),
        ("devlink_in_join_decline", SealedInner::JoinAnswer(JoinAnswer { accept: false, label: vec![] })),
        ("devlink_in_device_offer", SealedInner::DeviceOffer(Box::new(offer()))),
        (
            "devlink_in_state_records",
            SealedInner::StateRecords(vec![rec(state_kind::ROOT_SEED, pat::<32>(13).to_vec()), rec(state_kind::MAILBOX_EXCLUDE, pat::<32>(15).to_vec()), rec(state_kind::PADDING, vec![0; 40])]),
        ),
        ("devlink_in_stored", SealedInner::Stored(pat::<32>(14))),
        ("devlink_in_history_records", SealedInner::HistoryRecords(vec![rec(history_kind::CONVERSATION, vec![1, 2, 3]), rec(history_kind::MESSAGE, vec![9; 20])])),
        ("devlink_in_history_ack", SealedInner::HistoryAck(500)),
        ("devlink_in_resume", SealedInner::Resume(1_000)),
        ("devlink_in_abort", SealedInner::Abort(AbortReason::WrongDigits)),
        ("devlink_in_history_seek", SealedInner::HistorySeek(pat(0x5A))),
        ("devlink_in_history_end", SealedInner::HistoryEnd(500)),
    ]
}

#[test]
fn link_code_golden_and_text() {
    let c = code();
    let bytes = c.encode().unwrap();
    assert_eq!(bytes.len(), 38 + 7 + 7 + 19);
    golden("devlink_link_code", &bytes);
    let text = c.to_text().unwrap();
    assert!(text.starts_with(LINK_CODE_PREFIX));
    golden_text("devlink_link_code", &text);
    assert_eq!(LinkCode::decode(&bytes).unwrap(), c);
    assert_eq!(LinkCode::from_text(&text).unwrap(), c);
    assert!(!format!("{c:?}").contains("commit: ["), "commit is not printed");
}

#[test]
fn link_code_rejections() {
    let good = code().encode().unwrap().to_vec();
    let mut t = good.clone();
    t.push(0);
    assert_eq!(LinkCode::decode(&t).unwrap_err().kind, ErrorKind::TrailingBytes);
    assert_eq!(LinkCode::decode(&good[..good.len() - 1]).unwrap_err().kind, ErrorKind::Truncated);
    let mut v = good.clone();
    v[0] = 2;
    assert_eq!(LinkCode::decode(&v).unwrap_err().kind, ErrorKind::UnknownVersion);
    for n in [0u8, 5] {
        let mut v = good.clone();
        v[37] = n;
        assert_eq!(LinkCode::decode(&v).unwrap_err().kind, ErrorKind::OutOfRange(Field::LinkHintCount));
    }
    // bad family
    let mut v = good.clone();
    v[38] = 5;
    assert_eq!(LinkCode::decode(&v).unwrap_err(), hp_wire::WireError { kind: ErrorKind::OutOfRange(Field::LinkHint), offset: 38 });
    // zero port
    let mut v = good.clone();
    v[43] = 0;
    v[44] = 0;
    assert_eq!(LinkCode::decode(&v).unwrap_err().kind, ErrorKind::OutOfRange(Field::LinkHint));
    // public, CGNAT and IPv6 link-local addresses, on both sides
    for h in [
        LinkHint::V4 { addr: [8, 8, 8, 8], port: 1 },
        LinkHint::V4 { addr: [172, 32, 0, 1], port: 1 },
        LinkHint::V4 { addr: [100, 64, 0, 1], port: 1 },
        LinkHint::V4 { addr: [128, 0, 0, 1], port: 1 },
        LinkHint::V6 { addr: [0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0x02, 0x11, 0x22, 0xff, 0xfe, 0x33, 0x44, 0x55], port: 1 },
        LinkHint::V6 { addr: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2], port: 1 },
        LinkHint::V6 { addr: [0x20, 1, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], port: 1 },
        LinkHint::V6 { addr: [0xfe, 0xc0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1], port: 1 },
    ] {
        let c = LinkCode { commit: [1; 32], expires_min: 1, hints: vec![h] };
        assert_eq!(c.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::LinkHint), "{h:?}");
        let mut raw = code().encode().unwrap().to_vec();
        raw.truncate(37);
        raw.push(1);
        match h {
            LinkHint::V4 { addr, port } => {
                raw.push(4);
                raw.extend_from_slice(&addr);
                raw.extend_from_slice(&port.to_be_bytes());
            }
            LinkHint::V6 { addr, port } => {
                raw.push(6);
                raw.extend_from_slice(&addr);
                raw.extend_from_slice(&port.to_be_bytes());
            }
        }
        assert_eq!(LinkCode::decode(&raw).unwrap_err().kind, ErrorKind::OutOfRange(Field::LinkHint), "{h:?}");
    }
    let mut loopback_v6 = [0u8; 16];
    loopback_v6[15] = 1;
    for h in [
        LinkHint::V4 { addr: [172, 16, 0, 1], port: 1 },
        LinkHint::V4 { addr: [169, 254, 3, 4], port: 1 },
        LinkHint::V4 { addr: [127, 0, 0, 1], port: 1 },
        LinkHint::V4 { addr: [127, 9, 9, 9], port: 1 },
        LinkHint::V6 { addr: [0xfd; 16], port: 1 },
        LinkHint::V6 { addr: loopback_v6, port: 1 },
    ] {
        assert!(h.is_local(), "{h:?}");
    }
    // two nodes on one machine (simulator, tests) can link over loopback
    let c = LinkCode { commit: [1; 32], expires_min: 1, hints: vec![LinkHint::V4 { addr: [127, 0, 0, 1], port: 9 }, LinkHint::V6 { addr: loopback_v6, port: 9 }] };
    assert_eq!(LinkCode::decode(&c.encode().unwrap()).unwrap(), c);
    // equality covers every field
    let mut d = code();
    d.commit[31] ^= 1;
    assert_ne!(d, code());
    let mut d = code();
    d.expires_min += 1;
    assert_ne!(d, code());
    // IPv6 before IPv4, duplicates
    let mut c = code();
    c.hints.swap(0, 2);
    assert_eq!(c.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::LinkHint));
    let mut c = code();
    c.hints[1] = c.hints[0];
    assert_eq!(c.encode().unwrap_err().kind, ErrorKind::Duplicate(Field::LinkHint));
    // text form
    assert_eq!(LinkCode::from_text("hushpeer://i/AAAA").unwrap_err().kind, ErrorKind::BadPrefix);
    assert_eq!(LinkCode::from_text("hushpeer-link:AA=A").unwrap_err().kind, ErrorKind::BadBase64);
}

#[test]
fn messages_golden_and_round_trips() {
    let all = msgs();
    let types: std::collections::BTreeSet<u8> = all.iter().map(|(_, m)| m.msg_type()).collect();
    assert_eq!(types, (0x01..=0x08).collect());
    let sizes = [1_265usize, 2_353, 1_153, 33, 2, 1 + 8 + 4 + 200, 33, 17];
    for ((name, m), size) in all.into_iter().zip(sizes) {
        let data = m.encode().unwrap();
        assert_eq!(data.len(), size, "{name}");
        assert_eq!(data[0], DEVLINK_VERSION);
        assert_eq!(DEVLINK_VERSION, 0x03);
        golden(name, &data);
        assert_eq!(DevlinkMsg::decode(m.msg_type(), &data).unwrap(), m, "{name}");
        let tb = m.transcript_bytes().unwrap();
        assert_eq!(tb[0], m.msg_type());
        assert_eq!(&tb[1..], &data[..]);
        let mut t = data.clone();
        t.push(0);
        assert!(DevlinkMsg::decode(m.msg_type(), &t).is_err(), "{name}: trailing byte");
        assert!(DevlinkMsg::decode(m.msg_type(), &data[..data.len() - 1]).is_err(), "{name}: truncated");
        for ver in [0x01, 0x02, DEVLINK_VERSION + 1] {
            let mut v = data.clone();
            v[0] = ver;
            assert_eq!(DevlinkMsg::decode(m.msg_type(), &v).unwrap_err().kind, ErrorKind::UnknownVersion, "{name}: ver {ver}");
        }
    }
    // unknown types abort, unlike the net channel
    for ty in [0x00, 0x09, 0xff] {
        assert_eq!(DevlinkMsg::decode(ty, &[DEVLINK_VERSION]).unwrap_err().kind, ErrorKind::UnknownType);
    }
    assert_eq!(DevlinkMsg::decode(msg_type::ABORT, &[DEVLINK_VERSION, 0]).unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkReason));
    assert_eq!(DevlinkMsg::decode(msg_type::ABORT, &[DEVLINK_VERSION, 13]).unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkReason));
}

#[test]
fn sealed_limits() {
    // counter
    let m = DevlinkMsg::Sealed { ctr: DEVLINK_SEALED_MSGS_MAX, ct: vec![0; 16] };
    assert_eq!(m.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkCounter));
    let mut d = DevlinkMsg::Sealed { ctr: DEVLINK_SEALED_MSGS_MAX - 1, ct: vec![0; 16] }.encode().unwrap();
    assert!(DevlinkMsg::decode(msg_type::SEALED, &d).is_ok());
    d[4] = 1; // ctr = 2^32 + 2^32 - 1
    assert_eq!(DevlinkMsg::decode(msg_type::SEALED, &d).unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkCounter));
    // lengths
    for n in [0usize, 15, DEVLINK_SEALED_CT_MAX + 1] {
        assert_eq!(DevlinkMsg::Sealed { ctr: 0, ct: vec![0; n] }.encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkLen), "{n}");
    }
    let big = DevlinkMsg::Sealed { ctr: 0, ct: vec![7; DEVLINK_SEALED_CT_MAX] };
    let data = big.encode().unwrap();
    assert!(data.len() <= DEVLINK_MSG_MAX);
    assert_eq!(DevlinkMsg::decode(msg_type::SEALED, &data).unwrap(), big);
    // len field disagreeing with the body
    let mut d = DevlinkMsg::Sealed { ctr: 0, ct: vec![0; 20] }.encode().unwrap();
    d[12] = 21;
    assert_eq!(DevlinkMsg::decode(msg_type::SEALED, &d).unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkLen));
    // the largest sealed message is carried in one device-link message of M frames
    assert_eq!(split(&big, 0, FRAME_M_CAP).unwrap().len(), 62);
}

#[test]
fn nonce_and_ad() {
    let n = sealed_nonce(Dir::EToN, 0x0102_0304_0506_0708);
    assert_eq!(n, [1, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]);
    assert_ne!(sealed_nonce(Dir::EToN, 5), sealed_nonce(Dir::NToE, 5));
    let th = pat::<32>(15);
    let ad = sealed_ad(Dir::NToE, 9, &th);
    assert_eq!(&ad[..10], &[DEVLINK_VERSION, 2, 0, 0, 0, 0, 0, 0, 0, 9]);
    assert_eq!(&ad[10..], &th);
    let mut both = n.to_vec();
    both.extend_from_slice(&ad);
    golden("devlink_nonce_ad", &both);
}

#[test]
fn inner_golden_and_round_trips() {
    let all = inners();
    let types: std::collections::BTreeSet<u8> = all.iter().map(|(_, m)| m.inner_type()).collect();
    assert_eq!(types, (0x01..=0x0B).collect());
    for (name, m) in all {
        let data = m.encode().unwrap();
        assert_eq!(data[0], m.inner_type());
        golden(name, &data);
        let back = SealedInner::decode(&data).unwrap();
        assert_eq!(back.encode().unwrap(), data, "{name}");
        let mut t = data.to_vec();
        t.push(0);
        assert!(SealedInner::decode(&t).is_err(), "{name}: trailing byte");
        assert!(SealedInner::decode(&data[..data.len() - 1]).is_err(), "{name}: truncated");
    }
    assert_eq!(SealedInner::AccountHello(AccountHello { name: vec![], device_count: 1, label: vec![], node_again: [7; 32] }).encode().unwrap().len(), 132);
    assert_eq!(SealedInner::JoinAnswer(JoinAnswer { accept: true, label: vec![] }).encode().unwrap().len(), 35);
    assert_eq!(SealedInner::DeviceOffer(Box::new(offer())).encode().unwrap().len(), DEVICE_OFFER_PLAIN_LEN);
    assert_eq!(DEVICE_OFFER_PLAIN_LEN, 10_085);
    // the plaintext's length is known before it is built (the buffer is sized once)
    for (name, m) in inners() {
        assert_eq!(m.encoded_len(), m.encode().unwrap().len(), "{name}");
    }
    // nothing the user typed is printed
    let dbg = format!("{:?}", SealedInner::AccountHello(AccountHello { name: b"Ada Lovelace".to_vec(), device_count: 2, label: b"work laptop".to_vec(), node_again: [7; 32] }));
    assert!(!dbg.contains("Lovelace") && !dbg.contains("laptop") && !dbg.contains("65"), "{dbg}");
    assert!(dbg.contains("name_len: 12") && dbg.contains("device_count: 2") && dbg.contains("label_len: 11"), "{dbg}");
    let dbg = format!("{:?}", JoinAnswer { accept: true, label: b"kitchen tablet".to_vec() });
    assert!(!dbg.contains("kitchen") && !dbg.contains("107") && dbg.contains("label_len: 14"), "{dbg}");
    // secrets are not printed
    let dbg = format!("{:?}", SealedInner::StateRecords(vec![rec(state_kind::ROOT_SEED, vec![0xAB; 32])]));
    assert!(!dbg.contains("171") && !dbg.contains("ab") && !dbg.contains("AB"), "{dbg}");
}

#[test]
fn inner_rejections() {
    let enc = |m: SealedInner| m.encode().unwrap().to_vec();
    let kind = |d: &[u8]| SealedInner::decode(d).unwrap_err().kind;
    assert_eq!(kind(&[0x00]), ErrorKind::UnknownType);
    assert_eq!(kind(&[0x0C]), ErrorKind::UnknownType);
    // HistoryEnd: 9 B, `count` big-endian, 0 allowed; nothing after it
    let end = enc(SealedInner::HistoryEnd(0x0102));
    assert_eq!(end, [inner_type::HISTORY_END, 0, 0, 0, 0, 0, 0, 1, 2]);
    assert!(matches!(SealedInner::decode(&enc(SealedInner::HistoryEnd(0))).unwrap(), SealedInner::HistoryEnd(0)));
    assert_eq!(SealedInner::HistoryEnd(7).encoded_len(), 9);
    assert!(SealedInner::decode(&end[..8]).is_err());
    let mut v = end.clone();
    v.push(0);
    assert!(SealedInner::decode(&v).is_err());
    assert_eq!(format!("{:?}", SealedInner::HistoryEnd(3)), "HistoryEnd(3)");
    // HistorySeek: 17 B, a non-zero conversation id
    let seek = enc(SealedInner::HistorySeek(pat(0x5A)));
    assert_eq!(seek.len(), 17);
    assert_eq!(seek[0], inner_type::HISTORY_SEEK);
    let mut v = seek.clone();
    v[1..].fill(0);
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DevlinkValue));
    assert!(SealedInner::HistorySeek([0; 16]).encode().is_err());
    assert_eq!(format!("{:?}", SealedInner::HistorySeek(pat(0x5A))), "HistorySeek(..)");
    // AccountHello: device count, name padding, label length
    let good = enc(SealedInner::AccountHello(AccountHello { name: b"Ada".to_vec(), device_count: 2, label: b"x".to_vec(), node_again: [7; 32] }));
    for c in [0u8, 9] {
        let mut v = good.clone();
        v[66] = c;
        assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DeviceCount));
    }
    let mut v = good.clone();
    v[10] = 1;
    assert_eq!(kind(&v), ErrorKind::PaddingNonZero);
    let mut v = good.clone();
    v[67] = 33;
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DeviceLabel));
    assert!(SealedInner::AccountHello(AccountHello { name: vec![1; 65], device_count: 1, label: vec![], node_again: [7; 32] }).encode().is_err());
    assert!(SealedInner::AccountHello(AccountHello { name: vec![], device_count: 1, label: vec![1; 33], node_again: [7; 32] }).encode().is_err());
    // JoinAnswer: accept byte, a declining answer carries no label
    // the node id after a restart: never zero
    assert!(SealedInner::AccountHello(AccountHello { name: vec![], device_count: 1, label: vec![], node_again: [0; 32] }).encode().is_err());
    let mut v = good.to_vec();
    let at = v.len() - 32;
    v[at..].fill(0);
    assert!(SealedInner::decode(&v).is_err());
    let mut v = enc(SealedInner::JoinAnswer(JoinAnswer { accept: true, label: vec![] }));
    v[1] = 2;
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DevlinkAccept));
    let mut v = enc(SealedInner::JoinAnswer(JoinAnswer { accept: true, label: b"a".to_vec() }));
    v[1] = 0;
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DeviceLabel));
    assert!(SealedInner::JoinAnswer(JoinAnswer { accept: false, label: b"a".to_vec() }).encode().is_err());
    // DeviceOffer: zero id, prekey of another device
    let mut o = offer();
    o.prekey.device_id[0] ^= 1;
    assert_eq!(SealedInner::DeviceOffer(Box::new(o)).encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::Device));
    let good = enc(SealedInner::DeviceOffer(Box::new(offer())));
    let mut v = good.clone();
    v[1 + MANIFEST_DEVICE_ENTRY_LEN + 2] ^= 1; // prekey record's device_id (after suite ‖ fmt)
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::Device));
    let mut v = good.clone();
    v[1..17].fill(0);
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::Device));
    // DeviceOffer: `added_at` must be 0 (E sets it), both ways (Q-M5a-11)
    let mut v = good.clone();
    v[MANIFEST_DEVICE_ENTRY_LEN] = 1; // last byte of added_at
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::Device));
    let mut o = offer();
    o.entry.added_at = 1;
    assert_eq!(SealedInner::DeviceOffer(Box::new(o)).encode().unwrap_err().kind, ErrorKind::OutOfRange(Field::Device));
    // records: empty list, unknown kind, wrong ver, len past the end, non-zero padding
    assert!(SealedInner::StateRecords(vec![]).encode().is_err());
    assert_eq!(kind(&[inner_type::STATE_RECORDS, 0, 0]), ErrorKind::OutOfRange(Field::DevlinkCount));
    let good = enc(SealedInner::StateRecords(vec![rec(state_kind::SETTING, vec![5; 4])]));
    for k in [0u8, 9, 25, 0xFE] {
        let mut v = good.clone();
        v[3] = k;
        assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DevlinkRecordKind), "{k}");
    }
    // a record `ver` other than `DEVLINK_VERSION`, the unreleased 0x01 included (§7.2)
    for ver in [0x01, 0x02, DEVLINK_VERSION + 1] {
        let mut v = good.clone();
        v[4] = ver;
        assert_eq!(kind(&v), ErrorKind::UnknownVersion, "{ver}");
    }
    let mut v = good.clone();
    v[8] = 5;
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DevlinkLen));
    let mut v = good.clone();
    v[3] = state_kind::PADDING;
    assert_eq!(kind(&v), ErrorKind::PaddingNonZero);
    assert!(SealedInner::StateRecords(vec![rec(state_kind::PADDING, vec![0, 1])]).encode().is_err());
    // history kinds are 1..=5; padding is a state kind only
    let mut v = enc(SealedInner::HistoryRecords(vec![rec(history_kind::REACTION, vec![])]));
    v[3] = 6;
    assert_eq!(kind(&v), ErrorKind::OutOfRange(Field::DevlinkRecordKind));
    assert!(SealedInner::HistoryRecords(vec![rec(state_kind::PADDING, vec![])]).encode().is_err());
    // the plaintext limit
    let max_body = DEVLINK_SEALED_PLAIN_MAX - 1 - 2 - DEVLINK_RECORD_HEADER_LEN;
    let fits = SealedInner::StateRecords(vec![rec(state_kind::CONTACT, vec![1; max_body])]).encode().unwrap();
    assert_eq!(fits.len(), DEVLINK_SEALED_PLAIN_MAX);
    assert!(SealedInner::decode(&fits).is_ok());
    assert!(SealedInner::StateRecords(vec![rec(state_kind::CONTACT, vec![1; max_body + 1])]).encode().is_err());
    // a large count with no input allocates nothing big and fails on truncation
    assert_eq!(kind(&[inner_type::HISTORY_RECORDS, 0xff, 0xff]), ErrorKind::Truncated);
}

#[test]
fn carriage() {
    let m = msgs().into_iter().find(|(n, _)| *n == "devlink_offer").unwrap().1;
    let parts = split(&m, 4, FRAME_M_CAP).unwrap();
    assert_eq!(parts.len(), 3);
    golden("devlink_part0", &parts[0].encode().unwrap());
    let mut ra = DevlinkReassembly::default();
    // the first message's seq must be 0
    assert!(ra.push(parts[0].clone()).is_err());
    let mut ra = DevlinkReassembly::default();
    for (seq, (_, m)) in msgs().into_iter().enumerate() {
        let parts = split(&m, seq as u16, FRAME_M_CAP).unwrap();
        let n = parts.len();
        for (i, p) in parts.into_iter().enumerate() {
            let enc = p.encode().unwrap();
            assert_eq!(enc[0], CHANNEL_DEVLINK);
            let p = DevlinkPart::decode(&enc).unwrap();
            let got = ra.push(p).unwrap();
            if i + 1 == n {
                assert_eq!(got, Some(m.clone()));
            } else {
                assert_eq!(got, None);
            }
        }
    }
    // out-of-order part, wrong channel, unknown type
    let mut ra = DevlinkReassembly::default();
    let parts = split(&m, 0, FRAME_M_CAP).unwrap();
    assert!(ra.push(parts[0].clone()).unwrap().is_none());
    assert!(ra.push(parts[2].clone()).is_err());
    let mut e = parts[0].encode().unwrap();
    e[0] = 0x02;
    assert!(DevlinkPart::decode(&e).is_err());
    let mut ra = DevlinkReassembly::default();
    let p = DevlinkPart { msg_type: 0x09, msg_seq: 0, part: 0, parts: 1, data: vec![DEVLINK_VERSION] };
    assert_eq!(ra.push(p).unwrap_err().kind, ErrorKind::UnknownType);
    // a message gathers at most DEVLINK_MSG_MAX bytes, whatever the parts carry
    let mut ra = DevlinkReassembly::default();
    let big = DevlinkPart { msg_type: msg_type::SEALED, msg_seq: 0, part: 0, parts: 2, data: vec![0; DEVLINK_MSG_MAX] };
    assert!(ra.push(big).unwrap().is_none());
    let more = DevlinkPart { msg_type: msg_type::SEALED, msg_seq: 0, part: 1, parts: 2, data: vec![0] };
    assert_eq!(ra.push(more).unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkLen));
    let mut ra = DevlinkReassembly::default();
    let over = DevlinkPart { msg_type: msg_type::SEALED, msg_seq: 0, part: 0, parts: 1, data: vec![0; DEVLINK_MSG_MAX + 1] };
    assert_eq!(ra.push(over).unwrap_err().kind, ErrorKind::OutOfRange(Field::DevlinkLen));
}

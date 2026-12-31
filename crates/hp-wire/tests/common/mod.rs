//! Fixtures and golden-vector helpers shared by the hp-wire tests.
#![allow(dead_code)]

use std::path::PathBuf;

use hp_wire::*;

/// A fixed, non-random byte pattern (golden vectors use no real keys).
pub fn pat<const N: usize>(seed: u8) -> [u8; N] {
    let mut a = [0u8; N];
    for (i, b) in a.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(31).wrapping_add(seed).rotate_left(3) ^ (i >> 8) as u8;
    }
    a
}

pub fn boxed<const N: usize>(seed: u8) -> Box<[u8; N]> {
    Box::new(pat::<N>(seed))
}

fn vec_path(name: &str, ext: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("vectors").join(format!("{name}.{ext}"))
}

fn to_hex(b: &[u8]) -> String {
    let mut s = String::new();
    for line in b.chunks(32) {
        for x in line {
            s.push_str(&format!("{x:02x}"));
        }
        s.push('\n');
    }
    s
}

fn from_hex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn regen() -> bool {
    std::env::var_os("HP_WIRE_REGEN_VECTORS").is_some()
}

/// Compares `bytes` with the checked-in vector `name.hex`, or writes it when
/// `HP_WIRE_REGEN_VECTORS` is set. Returns the vector's bytes.
pub fn golden(name: &str, bytes: &[u8]) -> Vec<u8> {
    let p = vec_path(name, "hex");
    if regen() {
        std::fs::write(&p, to_hex(bytes)).unwrap();
    }
    let stored = from_hex(&std::fs::read_to_string(&p).unwrap_or_else(|_| panic!("missing vector {name}; run with HP_WIRE_REGEN_VECTORS=1")));
    assert_eq!(stored, bytes, "golden vector {name} differs from the encoder output");
    stored
}

/// Same for a text vector (`name.txt`).
pub fn golden_text(name: &str, text: &str) {
    let p = vec_path(name, "txt");
    if regen() {
        std::fs::write(&p, format!("{text}\n")).unwrap();
    }
    let stored = std::fs::read_to_string(&p).unwrap();
    assert_eq!(stored.trim_end(), text, "golden text {name} differs");
}

pub fn tags(seed: u8) -> [[u8; 8]; 5] {
    let mut t = [[0u8; 8]; 5];
    for (i, s) in t.iter_mut().enumerate() {
        *s = pat::<8>(seed.wrapping_add(i as u8 * 17));
    }
    t
}

pub fn bundle_msg() -> Bundle {
    Bundle::new(
        BundleKind::Msg,
        BundleFields {
            priority: 2,
            hops_left: 7,
            copies: 8,
            expiry: 29_500_000,
            postage_nonce: pat::<8>(0x10),
            tags: tags(0x20),
            payload: Payload::Sealed(boxed::<408>(0x30)),
        },
    )
    .unwrap()
}

pub fn symbol_payload() -> SymbolPayload {
    SymbolPayload { object_id: pat::<16>(0x40), symbol_index: 0x0102_0304, symbol: pat::<320>(0x41), mac: pat::<12>(0x42) }
}

pub fn bundle_symbol() -> Bundle {
    Bundle::new(
        BundleKind::Symbol,
        BundleFields {
            priority: 5,
            hops_left: 32,
            copies: 1,
            expiry: 29_500_001,
            postage_nonce: pat::<8>(0x50),
            tags: tags(0x60),
            payload: Payload::Symbol(Box::new(symbol_payload())),
        },
    )
    .unwrap()
}

pub fn ep(seed: u8, port: u16) -> Endpoint {
    Endpoint { addr: pat::<16>(seed), port }
}

pub fn invite_single() -> Invite {
    Invite {
        kind: InviteKind::SingleUse,
        account_id: pat::<32>(0x70),
        seed: InviteSeed::from_bytes(pat::<32>(0x71)),
        expiry: 29_510_000,
        word: None,
        nodes: vec![Endpoint::ipv4([192, 0, 2, 1], 6881), Endpoint::ipv4([198, 51, 100, 7], 51413), ep(0x72, 443)],
        hints: Hints::default(),
    }
}

pub fn invite_reusable() -> Invite {
    Invite {
        kind: InviteKind::Reusable,
        account_id: pat::<32>(0x73),
        seed: InviteSeed::from_bytes(pat::<32>(0x74)),
        expiry: 0,
        word: Some(LinkWord { word: Word { kind: WordKind::Key, word: pat(0x76) }, tag: pat(0x77) }),
        nodes: vec![],
        hints: Hints::default(),
    }
}

/// A personal link with a friend's introduction (M5c layouts §2).
pub fn invite_introduced() -> Invite {
    Invite { expiry: 29_520_000, word: Some(LinkWord { word: Word { kind: WordKind::Intro, word: pat(0x78) }, tag: pat(0x79) }), ..invite_reusable() }
}

pub fn invite_qr() -> Invite {
    let mut i = invite_single();
    i.hints = Hints { ble: Some(pat::<8>(0x75)), lan: Some(Endpoint::ipv4([192, 168, 1, 20], 40000)) };
    i
}

pub fn device(seed: u8, id_first: u8) -> DeviceEntry {
    let mut device_id = pat::<16>(seed);
    device_id[0] = id_first;
    DeviceEntry { device_id, dsk_pub: boxed(seed.wrapping_add(1)), dik_pub: boxed(seed.wrapping_add(2)), added_at: 1_770_000_000 + u64::from(seed) }
}

pub fn manifest_min() -> Manifest {
    Manifest {
        account_id: pat::<32>(0x80),
        aik_pub: boxed(0x81),
        version: 1,
        devices: vec![device(0x82, 0x10)],
        revoked: vec![],
        sig_aik: boxed(0x83),
    }
}

pub fn manifest_max() -> Manifest {
    let devices = (0..8u8).map(|i| device(0x90 + i * 3, i * 16)).collect();
    let revoked = (0..32u8).map(|i| {
        let mut id = pat::<16>(0xB0 + i);
        id[0] = 0x80 + i; // above every device id, ascending
        id
    }).collect();
    Manifest { account_id: pat::<32>(0x84), aik_pub: boxed(0x85), version: 7, devices, revoked, sig_aik: boxed(0x86) }
}

pub fn prekey() -> PrekeyRecord {
    PrekeyRecord { device_id: pat::<16>(0xC0), spk_id: 42, created_at: 1_770_000_123, spk_pub: boxed(0xC1), sig_dsk: boxed(0xC2) }
}

pub fn presence_full() -> PresencePlain {
    PresencePlain {
        timestamp: 1_770_000_456,
        nat_class: NatClass::PortRestricted,
        ipv4: Some(([203, 0, 113, 9], 50123)),
        mapped_port: Some(40404),
        ipv6: vec![ep(0xD0, 1001), ep(0xD1, 1002), ep(0xD2, 1003)],
        node_key: pat::<32>(0xD3),
        anchors: (0..3u8).map(|i| Anchor { endpoint: ep(0xD4 + i, 443 + u16::from(i)), node_key: pat::<32>(0xE0 + i) }).collect(),
        onion: Some(pat::<32>(0xD8)),
    }
}

pub fn presence_min() -> PresencePlain {
    PresencePlain {
        timestamp: 1_770_000_789,
        nat_class: NatClass::Unknown,
        ipv4: None,
        mapped_port: None,
        ipv6: vec![],
        node_key: pat::<32>(0xD9),
        anchors: vec![],
        onion: None,
    }
}

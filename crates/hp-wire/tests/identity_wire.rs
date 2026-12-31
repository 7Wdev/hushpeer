//! M1a wire types (docs/spec/M1a-store-and-identity.md §2.2, §2.3, §6.3, §6.4, §6.6, §8.4):
//! golden vectors, round trips, rejections.

mod common;

use common::*;
use hp_wire::consts::*;
use hp_wire::*;

fn kind<T: core::fmt::Debug>(r: Result<T>) -> ErrorKind {
    r.unwrap_err().kind
}

pub fn bundle(k: InviteKind, mailboxes: bool) -> InviteBundle {
    let mut rows = Box::new([[[0u8; 8]; 5]; 8]);
    let (mbox_count, mbox_first_epoch) = if mailboxes {
        for (r, row) in rows.iter_mut().enumerate() {
            for (s, slot) in row.iter_mut().enumerate().take(3) {
                *slot = pat::<8>((r * 5 + s) as u8);
            }
        }
        (3, 20_420)
    } else {
        (0, 0)
    };
    InviteBundle {
        kind: k,
        account_id: pat(1),
        aik_pub: boxed(2),
        device_id: pat(3),
        dik_pub: boxed(4),
        prekey_id: 1,
        prekey_created_at: 1_764_000_000,
        prekey_pub: boxed(5),
        min_work: if k == InviteKind::Reusable { 5 } else { 0 },
        name: "Alice ✓".as_bytes().to_vec(),
        mbox_count,
        mbox_first_epoch,
        mbox_tags: rows,
        marks: (k == InviteKind::Reusable).then(|| mark_list(0x61)),
    }
}

/// 128 marks, strictly ascending.
pub fn mark_list(seed: u8) -> MarkList {
    let mut m = Box::new([[0u8; MARK_LEN]; MARK_SLOTS]);
    for (i, x) in m.iter_mut().enumerate() {
        *x = pat(seed.wrapping_add(i as u8));
        x[0] = i as u8;
    }
    MarkList::new(m).unwrap()
}

pub fn request(k: InviteKind) -> ContactRequest {
    ContactRequest {
        kind: k,
        invite_tag: pat(9),
        work_level: if k == InviteKind::Reusable { 5 } else { 0 },
        work_nonce: if k == InviteKind::Reusable { 17 } else { 0 },
        postage_nonce: 123_456,
        setup: pat::<300>(10).to_vec(),
    }
}

pub fn body(k: InviteKind) -> RequestBody {
    let reusable = k == InviteKind::Reusable;
    RequestBody {
        requester_id: pat(11),
        name: b"Bob".to_vec(),
        reply_key: pat(12),
        access_mac: if reusable { Some(pat(13)) } else { None },
        tokens: if reusable { (0..48).map(|i| pat::<16>(i as u8)).collect() } else { vec![] },
        word: reusable.then(|| Word { kind: WordKind::Key, word: pat(14) }),
    }
}

pub fn aks(mbox: usize, intro: bool) -> AddressKeySet {
    AddressKeySet {
        aks_version: 3,
        manifest_version: 7,
        effective_epoch: 20_420,
        tag_key: SecretKey32::from_bytes(pat(20)),
        addr_key: SecretKey32::from_bytes(pat(21)),
        intro_key: if intro { Some(SecretKey32::from_bytes(pat(22))) } else { None },
        mbox_keys: (0..mbox).map(|i| SecretKey32::from_bytes(pat(30 + i as u8))).collect(),
        beacon_pub: pat(23),
    }
}

pub fn own_aks(mbox: usize, intro: bool) -> OwnAddressKeySet {
    OwnAddressKeySet { set: aks(mbox, intro), beacon_seed: SecretKey32::from_bytes(pat(24)) }
}

fn long_pat(seed: u8, len: usize) -> Vec<u8> {
    pat::<16_384>(seed)[..len].to_vec()
}

#[test]
fn golden_invite_bundles() {
    for (name, k, mb) in [("invite_bundle_single", InviteKind::SingleUse, false), ("invite_bundle_reusable", InviteKind::Reusable, true)] {
        let b = bundle(k, mb);
        let v = golden(name, &b.encode().unwrap());
        // a personal link's ends with the list of marks, 1 024 B (M5c layouts §2)
        assert_eq!(v.len(), if k == InviteKind::Reusable { 7143 + 1024 } else { 7143 });
        assert_eq!(v.len(), InviteBundle::len_of(k));
        assert_eq!(v[..2], [0x02, 0x01]);
        assert_eq!(InviteBundle::decode(&v).unwrap(), b);
    }
    for (name, k, len) in [("invite_bundle_sealed", InviteKind::SingleUse, 7185), ("invite_bundle_sealed_personal", InviteKind::Reusable, 8209)] {
        let s = InviteBundleSealed { nonce: pat(40), ciphertext: long_pat(41, InviteBundle::len_of(k) + 16) };
        let v = golden(name, &s.encode());
        assert_eq!(v.len(), len);
        assert!(v.len() <= INVITE_BUNDLE_MAX);
        assert_eq!(InviteBundleSealed::AAD, [0x02, 0x01]);
        assert_eq!(InviteBundleSealed::decode(&v).unwrap(), s);
    }
}

#[test]
fn golden_requests() {
    for (name, k) in [("contact_request_single", InviteKind::SingleUse), ("contact_request_reusable", InviteKind::Reusable)] {
        let r = request(k);
        let v = golden(name, &r.encode().unwrap());
        assert_eq!(v.len(), 330);
        assert_eq!(ContactRequest::decode(&v).unwrap(), r);
    }
    for (name, k) in [("request_body_single", InviteKind::SingleUse), ("request_body_reusable", InviteKind::Reusable), ("request_body_introduced", InviteKind::Reusable)] {
        let mut b = body(k);
        if name.ends_with("introduced") {
            b.word = Some(Word { kind: WordKind::Intro, word: pat(15) });
        }
        let v = golden(name, &b.encode(k).unwrap());
        assert_eq!((v.len(), REQUEST_BODY_LEN), (952, 952));
        // for either kind of link, and never zero (M1a §6.6)
        assert_eq!(v[99..131], b.reply_key);
        assert!(RequestBody { reply_key: [0; 32], ..b.clone() }.encode(k).is_err());
        assert_eq!(RequestBody::decode(&v, k).unwrap(), b);
    }
}

#[test]
fn golden_aks_and_vault() {
    for (name, n, intro) in [("address_key_set_min", 0, false), ("address_key_set_max", 5, true)] {
        let a = aks(n, intro);
        let v = golden(name, &a.encode().unwrap());
        assert_eq!(v.len(), 318);
        assert_eq!(v.len(), ADDRESS_KEY_SET_LEN);
        assert_eq!(v[10..18], 7u64.to_be_bytes(), "manifest_version follows aks_version");
        assert_eq!(v[AddressKeySet::BEACON_PUB_OFFSET..AddressKeySet::BEACON_PUB_OFFSET + 32], pat::<32>(23));
        assert_eq!(AddressKeySet::decode(&v).unwrap().encode().unwrap().to_vec(), v);
        assert_eq!(v[..2], [SUITE_V2, AKS_FMT_V3]);
    }
    let o = own_aks(2, true);
    let v = golden("own_address_key_set", &o.encode().unwrap());
    assert_eq!(v.len(), 350);
    assert_eq!(v.len(), OWN_ADDRESS_KEY_SET_LEN);
    assert_eq!(v[..ADDRESS_KEY_SET_LEN], o.set.encode().unwrap()[..]);
    assert_eq!(OwnAddressKeySet::decode(&v).unwrap().encode().unwrap().to_vec(), v);
    let blob = VaultBlob { kind: VaultKind::Passphrase, slot: VaultSlot::Account, salt: pat(50), nonce: pat(51), sealed: pat(52) };
    let v = golden("vault_blob", &blob.encode());
    assert_eq!(v.len(), 92);
    assert_eq!(VaultBlob::decode(&v).unwrap(), blob);
    let f = VaultFile { device_blob: blob.encode(), account_blob: pat::<92>(53).to_vec() };
    let v = golden("vault_file", &f.encode().unwrap());
    assert_eq!(VaultFile::decode(&v).unwrap(), f);
}

#[test]
fn request_id_and_puzzle_core_zero_the_nonces() {
    let r = request(InviteKind::Reusable);
    let mut r2 = r.clone();
    r2.postage_nonce = 999;
    assert_eq!(r.request_id().unwrap(), r2.request_id().unwrap());
    r2.work_nonce = 5;
    assert_ne!(r.request_id().unwrap(), r2.request_id().unwrap());
    assert_eq!(r.puzzle_core().unwrap(), r2.puzzle_core().unwrap());
    r2.work_level = 6;
    assert_ne!(r.puzzle_core().unwrap(), r2.puzzle_core().unwrap());
}

/// Truncation and a trailing byte, plus wrong suite and format.
fn common_rejections(good: &[u8], decode: &dyn Fn(&[u8]) -> Result<()>) {
    decode(good).unwrap();
    for n in [0, 1, good.len() / 2, good.len() - 1] {
        assert!(decode(&good[..n]).is_err(), "truncated to {n}");
    }
    let mut long = good.to_vec();
    long.push(0);
    assert_eq!(kind(decode(&long)), ErrorKind::TrailingBytes);
    // the retired suite 0x01 (M4c D4) and two others
    for s in [0x00u8, 0x01, 0xFF] {
        let mut bad = good.to_vec();
        bad[0] = s;
        assert_eq!(kind(decode(&bad)), ErrorKind::UnknownSuite, "suite {s:#04x}");
    }
    // another format (the address key set is format 2 since M5a; the rest are format 1)
    let mut bad = good.to_vec();
    bad[1] = if good[1] == 2 { 1 } else { 2 };
    assert_eq!(kind(decode(&bad)), ErrorKind::UnknownFormat);
}

#[test]
fn rejects_invite_bundles() {
    let good = bundle(InviteKind::Reusable, true).encode().unwrap();
    common_rejections(&good, &|b| InviteBundle::decode(b).map(|_| ()));
    let mutate = |off: usize, v: u8| {
        let mut b = good.clone();
        b[off] = v;
        InviteBundle::decode(&b)
    };
    assert_eq!(kind(mutate(2, 3)), ErrorKind::OutOfRange(Field::Kind));
    // suite 0x02 offsets (S7 §9.3): prekey_id 3283, min_work 6752, name 6753, mbox_count 6818
    let (pid, mw, nm, mbox) = (InviteBundle::PREKEY_ID_OFFSET, InviteBundle::MIN_WORK_OFFSET, InviteBundle::NAME_OFFSET, InviteBundle::MBOX_OFFSET);
    assert_eq!((pid, mw, nm, mbox), (3283, 6752, 6753, 6818));
    let mut b = good.clone();
    b[pid..pid + 4].fill(0);
    assert_eq!(kind(InviteBundle::decode(&b)), ErrorKind::OutOfRange(Field::PrekeyId));
    assert_eq!(kind(mutate(mw, 4)), ErrorKind::OutOfRange(Field::MinWork));
    assert_eq!(kind(mutate(mw, 13)), ErrorKind::OutOfRange(Field::MinWork));
    assert_eq!(kind(mutate(nm, 65)), ErrorKind::OutOfRange(Field::Name));
    assert_eq!(kind(mutate(nm + 1 + 63, 1)), ErrorKind::PaddingNonZero); // name padding
    assert_eq!(kind(mutate(mbox, 6)), ErrorKind::OutOfRange(Field::MailboxCount));
    assert_eq!(kind(mutate(mbox + 5 + 3 * 8, 1)), ErrorKind::PaddingNonZero); // slot 3 of row 0 unused
    // mbox_count 0 with a non-zero first epoch
    let single = bundle(InviteKind::SingleUse, false).encode().unwrap();
    let mut b = single.clone();
    b[mbox + 4] = 1;
    assert_eq!(kind(InviteBundle::decode(&b)), ErrorKind::OutOfRange(Field::MailboxEpoch));
    let mut b = single;
    b[mw] = 5;
    assert_eq!(kind(InviteBundle::decode(&b)), ErrorKind::OutOfRange(Field::MinWork));
    // the list of marks: strictly ascending, there in a personal link's, and in no other
    let list = 7143;
    let mut b = good.clone();
    let (one, two) = (b[list..list + 8].to_vec(), b[list + 8..list + 16].to_vec());
    b[list..list + 8].copy_from_slice(&two);
    b[list + 8..list + 16].copy_from_slice(&one);
    assert_eq!(kind(InviteBundle::decode(&b)), ErrorKind::NotSorted(Field::Mark));
    b[list + 8..list + 16].copy_from_slice(&two);
    assert_eq!(kind(InviteBundle::decode(&b)), ErrorKind::NotSorted(Field::Mark), "twice the same");
    assert!(InviteBundle::decode(&good[..list]).is_err(), "a personal link's without the list");
    let one_time = bundle(InviteKind::SingleUse, false);
    assert!(InviteBundle { marks: Some(mark_list(1)), ..one_time.clone() }.encode().is_err());
    assert!(InviteBundle { marks: None, ..bundle(InviteKind::Reusable, true) }.encode().is_err());
    let long = [one_time.encode().unwrap(), good[list..].to_vec()].concat();
    assert!(InviteBundle::decode(&long).is_err(), "a one-time link's with a list");
    // sealed, it has one of two lengths
    for (k, other) in [(InviteKind::SingleUse, InviteKind::Reusable), (InviteKind::Reusable, InviteKind::SingleUse)] {
        let sealed = InviteBundleSealed { nonce: pat(40), ciphertext: long_pat(41, InviteBundle::len_of(k) + 16) }.encode();
        assert_ne!(sealed.len(), InviteBundle::len_of(other) + 42);
        InviteBundleSealed::decode(&sealed).unwrap();
        for n in [0, 1, sealed.len() / 2, sealed.len() - 1] {
            assert!(InviteBundleSealed::decode(&sealed[..n]).is_err(), "{n}");
        }
        assert!(InviteBundleSealed::decode(&[&sealed[..], &[0]].concat()).is_err());
        for (at, v, want) in [(0, 1, ErrorKind::UnknownSuite), (1, 2, ErrorKind::UnknownFormat)] {
            let mut b = sealed.clone();
            b[at] = v;
            assert_eq!(kind(InviteBundleSealed::decode(&b)), want);
        }
    }
}

#[test]
fn rejects_requests() {
    let good = request(InviteKind::Reusable).encode().unwrap();
    common_rejections(&good, &|b| ContactRequest::decode(b).map(|_| ()));
    let mutate = |off: usize, v: u8| {
        let mut b = good.clone();
        b[off] = v;
        ContactRequest::decode(&b)
    };
    assert_eq!(kind(mutate(2, 0)), ErrorKind::OutOfRange(Field::Kind));
    assert_eq!(kind(mutate(11, 4)), ErrorKind::OutOfRange(Field::WorkLevel));
    assert_eq!(kind(mutate(11, 13)), ErrorKind::OutOfRange(Field::WorkLevel));
    let mut b = good.clone();
    b[28] = 0;
    b[29] = 0;
    assert_eq!(kind(ContactRequest::decode(&b[..30])), ErrorKind::OutOfRange(Field::SetupLen));
    let mut b = good.clone();
    b[28..30].copy_from_slice(&16385u16.to_be_bytes());
    assert_eq!(kind(ContactRequest::decode(&b)), ErrorKind::OutOfRange(Field::SetupLen));
    let single = request(InviteKind::SingleUse).encode().unwrap();
    let mut b = single.clone();
    b[11] = 5;
    assert_eq!(kind(ContactRequest::decode(&b)), ErrorKind::OutOfRange(Field::WorkLevel));
    let mut b = single;
    b[19] = 1;
    assert_eq!(kind(ContactRequest::decode(&b)), ErrorKind::OutOfRange(Field::WorkNonce));

    for k in [InviteKind::SingleUse, InviteKind::Reusable] {
        let good = body(k).encode(k).unwrap();
        common_rejections(&good, &|b| RequestBody::decode(b, k).map(|_| ()));
    }
    let r = body(InviteKind::Reusable).encode(InviteKind::Reusable).unwrap();
    let s = body(InviteKind::SingleUse).encode(InviteKind::SingleUse).unwrap();
    // the body of one kind is not valid as the other: only a reusable link's has tokens
    assert_eq!(kind(RequestBody::decode(&r, InviteKind::SingleUse)), ErrorKind::OutOfRange(Field::TokenCount));
    assert_eq!(kind(RequestBody::decode(&s, InviteKind::Reusable)), ErrorKind::OutOfRange(Field::TokenCount));
    for (b, k) in [(&r, InviteKind::Reusable), (&s, InviteKind::SingleUse)] {
        let mut b = b.clone();
        b[99..131].fill(0);
        assert_eq!(kind(RequestBody::decode(&b, k)), ErrorKind::OutOfRange(Field::ReplyTag), "no reply key");
    }
    let m = |src: &[u8], off: usize, v: u8, k: InviteKind| {
        let mut b = src.to_vec();
        b[off] = v;
        RequestBody::decode(&b, k)
    };
    assert_eq!(kind(m(&r, 34, 65, InviteKind::Reusable)), ErrorKind::OutOfRange(Field::Name));
    assert_eq!(kind(m(&r, 131, 2, InviteKind::Reusable)), ErrorKind::ReservedNonZero);
    assert_eq!(kind(m(&s, 132, 1, InviteKind::SingleUse)), ErrorKind::PaddingNonZero); // mac without flag
    assert_eq!(kind(m(&r, 164, 47, InviteKind::Reusable)), ErrorKind::OutOfRange(Field::TokenCount));
    assert_eq!(kind(m(&s, 165, 1, InviteKind::SingleUse)), ErrorKind::PaddingNonZero);
    assert_eq!(kind(m(&s, 935, 1, InviteKind::SingleUse)), ErrorKind::PaddingNonZero);
    // the word (M5c layouts §2): `kind ‖ word (16) ‖ 0 (2)` at the end, all zero with a one-time link
    for k in [3, 0xFF] {
        assert_eq!(kind(m(&r, 933, k, InviteKind::Reusable)), ErrorKind::OutOfRange(Field::LinkWord), "word kind {k}");
    }
    assert_eq!(kind(m(&r, 933, 0, InviteKind::Reusable)), ErrorKind::PaddingNonZero, "a word that isn't said");
    let mut b = r.clone();
    b[933..950].fill(0);
    assert_eq!(kind(RequestBody::decode(&b, InviteKind::Reusable)), ErrorKind::OutOfRange(Field::LinkWord), "a personal link's without a word");
    let mut b = s.clone();
    b[933..950].copy_from_slice(&r[933..950]);
    assert_eq!(kind(RequestBody::decode(&b, InviteKind::SingleUse)), ErrorKind::OutOfRange(Field::LinkWord), "a one-time link's with one");
    for at in [934, 949, 950, 951] {
        assert_eq!(kind(m(&s, at, 1, InviteKind::SingleUse)), ErrorKind::PaddingNonZero, "{at}");
    }
    assert_eq!(kind(m(&s, 933, 1, InviteKind::SingleUse)), ErrorKind::OutOfRange(Field::LinkWord));
    for at in [950, 951] {
        assert_eq!(kind(m(&r, at, 1, InviteKind::Reusable)), ErrorKind::PaddingNonZero, "{at}");
    }
    assert!(RequestBody { word: None, ..body(InviteKind::Reusable) }.encode(InviteKind::Reusable).is_err());
    assert!(RequestBody { word: body(InviteKind::Reusable).word, ..body(InviteKind::SingleUse) }.encode(InviteKind::SingleUse).is_err());
    // token count 0 on a reusable link
    let mut b = r.clone();
    b[164] = 0;
    b[165..933].fill(0);
    assert_eq!(kind(RequestBody::decode(&b, InviteKind::Reusable)), ErrorKind::OutOfRange(Field::TokenCount));
}

#[test]
fn rejects_aks_and_vault() {
    let good = aks(2, true).encode().unwrap();
    common_rejections(&good, &|b| AddressKeySet::decode(b).map(|_| ()));
    let m = |off: usize, v: u8| {
        let mut b = good.clone();
        b[off] = v;
        AddressKeySet::decode(&b).map(|_| ())
    };
    let mut b = good.clone();
    b[2..10].fill(0);
    assert_eq!(kind(AddressKeySet::decode(&b)), ErrorKind::OutOfRange(Field::AksVersion));
    let mut b = good.clone();
    b[10..18].fill(0);
    assert_eq!(kind(AddressKeySet::decode(&b)), ErrorKind::OutOfRange(Field::AksManifestVersion));
    assert!(AddressKeySet { manifest_version: 0, ..aks(1, false) }.encode().is_err());
    assert_eq!(kind(m(90, 2)), ErrorKind::ReservedNonZero);
    assert_eq!(kind(m(90, 0)), ErrorKind::PaddingNonZero); // intro key present without the flag
    assert_eq!(kind(m(123, 6)), ErrorKind::OutOfRange(Field::MailboxCount));
    assert_eq!(kind(m(124 + 2 * 32, 1)), ErrorKind::PaddingNonZero);
    // format 1 (278 B, before the beacon key) and format 2 (310 B, before `manifest_version`) are
    // refused, as is either format byte on the new layout
    let mut old = good[..278].to_vec();
    old[1] = OBJECT_FMT_V1;
    old[276..].fill(0);
    assert_eq!(kind(AddressKeySet::decode(&old)), ErrorKind::UnknownFormat);
    let mut v2 = good[..10].to_vec();
    v2[1] = 0x02;
    v2.extend_from_slice(&good[18..]);
    assert_eq!(v2.len(), 310);
    assert_eq!(kind(AddressKeySet::decode(&v2)), ErrorKind::UnknownFormat);
    assert_eq!(kind(m(1, OBJECT_FMT_V1)), ErrorKind::UnknownFormat);
    assert_eq!(kind(m(1, 0x02)), ErrorKind::UnknownFormat);
    assert_eq!(kind(m(1, 4)), ErrorKind::UnknownFormat);
    assert_eq!(kind(m(316, 1)), ErrorKind::PaddingNonZero);
    assert_eq!(kind(m(317, 1)), ErrorKind::PaddingNonZero);
    let mut b = good.clone();
    b[AddressKeySet::BEACON_PUB_OFFSET..AddressKeySet::BEACON_PUB_OFFSET + 32].fill(0);
    assert_eq!(kind(AddressKeySet::decode(&b)), ErrorKind::OutOfRange(Field::BeaconPub));
    assert!(AddressKeySet { beacon_pub: [0; 32], ..aks(1, false) }.encode().is_err());
    // the own set: exact length, a non-zero seed, the public set checked inside
    let own = own_aks(2, true).encode().unwrap();
    assert_eq!(kind(OwnAddressKeySet::decode(&own[..349])), ErrorKind::Truncated);
    let mut b = own.clone();
    b.push(0);
    assert_eq!(kind(OwnAddressKeySet::decode(&b)), ErrorKind::TrailingBytes);
    let mut b = own.clone();
    b[ADDRESS_KEY_SET_LEN..].fill(0);
    assert_eq!(kind(OwnAddressKeySet::decode(&b)), ErrorKind::OutOfRange(Field::BeaconSeed));
    assert!(OwnAddressKeySet { set: aks(1, false), beacon_seed: SecretKey32::from_bytes([0; 32]) }.encode().is_err());
    let mut b = own.clone();
    b[AddressKeySet::BEACON_PUB_OFFSET..AddressKeySet::BEACON_PUB_OFFSET + 32].fill(0);
    assert_eq!(kind(OwnAddressKeySet::decode(&b)), ErrorKind::OutOfRange(Field::BeaconPub));
    let mut b = aks(0, false).encode().unwrap();
    b[90] = 1;
    assert_eq!(kind(AddressKeySet::decode(&b)), ErrorKind::OutOfRange(Field::IntroKey));

    let blob = VaultBlob { kind: VaultKind::InMemory, slot: VaultSlot::Device, salt: [0; 16], nonce: pat(1), sealed: pat(2) }.encode();
    common_rejections(&blob, &|b| VaultBlob::decode(b).map(|_| ()));
    let mut b = blob.clone();
    b[2] = 3;
    assert_eq!(kind(VaultBlob::decode(&b)), ErrorKind::OutOfRange(Field::VaultKind));
    let mut b = blob.clone();
    b[3] = 0;
    assert_eq!(kind(VaultBlob::decode(&b)), ErrorKind::OutOfRange(Field::VaultSlot));
    let f = VaultFile { device_blob: blob.clone(), account_blob: blob.clone() }.encode().unwrap();
    common_rejections(&f, &|b| VaultFile::decode(b).map(|_| ()));
    let mut b = f.clone();
    b[2..4].copy_from_slice(&0u16.to_be_bytes());
    assert_eq!(kind(VaultFile::decode(&b)), ErrorKind::OutOfRange(Field::VaultBlobLen));
    assert!(VaultFile { device_blob: vec![1; 513], account_blob: vec![1] }.encode().is_err());
}

#[test]
fn new_decoders_never_panic_on_noise() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for len in [0usize, 1, 2, 30, 92, 278, 310, 318, 330, 342, 350, 952, 7143, 7185, 8167, 8209] {
        for _ in 0..200 {
            let v: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    (x >> 32) as u8
                })
                .collect();
            let _ = InviteBundle::decode(&v);
            let _ = InviteBundleSealed::decode(&v);
            let _ = ContactRequest::decode(&v);
            let _ = RequestBody::decode(&v, InviteKind::SingleUse);
            let _ = RequestBody::decode(&v, InviteKind::Reusable);
            let _ = AddressKeySet::decode(&v);
            let _ = OwnAddressKeySet::decode(&v);
            let _ = VaultBlob::decode(&v);
            let _ = VaultFile::decode(&v);
        }
    }
    assert_eq!(CONTACT_REQUEST_HEADER_LEN, 30);
}

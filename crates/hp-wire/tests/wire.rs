//! Golden vectors, round trips and the rejection cases of spec §7.3.

mod common;

use common::*;
use hp_wire::consts::*;
use hp_wire::*;

fn kind<T: core::fmt::Debug>(r: Result<T>) -> ErrorKind {
    r.expect_err("decoder accepted malformed input").kind
}

// ------------------------------------------------------------------ golden vectors + round trips

#[test]
fn golden_bundles_and_symbols() {
    let m = bundle_msg();
    let v = golden("bundle_msg", &m.encode());
    assert_eq!(Bundle::decode(&v).unwrap(), m);

    let s = bundle_symbol();
    let v = golden("bundle_symbol", &s.encode());
    assert_eq!(Bundle::decode(&v).unwrap(), s);

    let p = symbol_payload();
    let v = golden("symbol_payload", &p.encode());
    assert_eq!(SymbolPayload::decode(&v).unwrap(), p);
}

#[test]
fn golden_frames() {
    let cases: Vec<(&str, FrameSize, Frame)> = vec![
        ("frame_s_keepalive", FrameSize::S, Frame::KeepAlive),
        ("frame_s_bundle", FrameSize::S, Frame::Bundles(Box::new(bundle_msg()), None)),
        ("frame_m_two_bundles", FrameSize::M, Frame::Bundles(Box::new(bundle_msg()), Some(Box::new(bundle_symbol())))),
        ("frame_m_flow", FrameSize::M, Frame::Flow(pat::<100>(0x01).to_vec())),
        ("frame_m_cell", FrameSize::M, Frame::Cell(pat::<1003>(0x02).to_vec())),
    ];
    for (name, size, f) in cases {
        let enc = f.encode(size).unwrap();
        assert_eq!(enc.len(), size.plain_len());
        let v = golden(name, &enc);
        assert_eq!(Frame::decode(size, &v).unwrap(), f, "{name}");
    }
}

fn same_invite(a: &Invite, b: &Invite) {
    assert_eq!(a.kind, b.kind);
    assert_eq!(a.account_id, b.account_id);
    assert_eq!(a.seed.expose_secret(), b.seed.expose_secret());
    assert_eq!(a.expiry, b.expiry);
    assert_eq!(a.word, b.word);
    assert_eq!(a.nodes, b.nodes);
    assert_eq!(a.hints, b.hints);
}

#[test]
fn golden_invites() {
    for (name, inv) in [("invite_single", invite_single()), ("invite_reusable", invite_reusable()), ("invite_introduced", invite_introduced())] {
        let v = golden(name, &inv.encode_link_payload().unwrap());
        same_invite(&Invite::decode_link_payload(&v).unwrap(), &inv);
        let link = inv.to_link().unwrap();
        golden_text(name, &link);
        same_invite(&Invite::from_link(&link).unwrap(), &inv);
    }
    let qr = invite_qr();
    let v = golden("invite_qr", &qr.encode_qr_payload().unwrap());
    assert!(v.len() <= 175);
    same_invite(&Invite::decode_qr_payload(&v).unwrap(), &qr);
    let text = qr.to_qr_text().unwrap();
    golden_text("invite_qr", &text);
    same_invite(&Invite::from_qr_text(&text).unwrap(), &qr);
}

#[test]
fn invite_sizes() {
    let mut max = invite_qr();
    max.nodes = (0..4).map(|i| ep(i, 1)).collect();
    assert_eq!(max.encode_qr_payload().unwrap().len(), 175);
    max.hints = Hints::default();
    assert_eq!(max.encode_link_payload().unwrap().len(), 145);
    assert_eq!(max.to_link().unwrap().len(), 207);
    // a personal link has the word and the tag of its request, 25 B (M5c layouts §2)
    assert_eq!(invite_reusable().encode_link_payload().unwrap().len(), 73 + 25);
    max.kind = InviteKind::Reusable;
    max.word = invite_reusable().word;
    assert_eq!(max.encode_link_payload().unwrap().len(), 145 + 25);
}

#[test]
fn golden_manifests() {
    // suite 0x02 (M4c): 16 513 and 39 593 B
    for (name, m, len) in [("manifest_min", manifest_min(), MANIFEST_MIN_LEN), ("manifest_max", manifest_max(), MANIFEST_MAX_LEN)] {
        let enc = m.encode().unwrap();
        assert_eq!(enc.len(), len);
        assert_eq!(enc[..2], [0x02, 0x01]);
        assert_eq!(m.signed_len(), len - AIK_SIGNATURE_LEN);
        let v = golden(name, &enc);
        assert_eq!(Manifest::decode(&v).unwrap(), m);
    }
    let p = prekey();
    let v = golden("prekey_record", &p.encode());
    assert_eq!(v.len(), 6860);
    assert_eq!(v[..2], [0x02, 0x01]);
    assert_eq!(PrekeyRecord::decode(&v).unwrap(), p);
}

#[test]
fn golden_presence() {
    for (name, p) in [("presence_plain_full", presence_full()), ("presence_plain_min", presence_min())] {
        let v = golden(name, &p.encode().unwrap());
        assert_eq!(PresencePlain::decode(&v).unwrap(), p);
    }
    let s = PresenceSealed { nonce: pat::<24>(0xF0), ciphertext: boxed::<528>(0xF1) };
    let v = golden("presence_sealed", &s.encode());
    assert_eq!(v.len(), 554);
    assert_eq!(PresenceSealed::decode(&v).unwrap(), s);
}

// ------------------------------------------------------------------ rejection: all types

/// Truncation, one trailing byte, and each wrong version byte, for a type decoded from bytes.
fn generic_rejections(name: &str, good: &[u8], version_offsets: &[(usize, ErrorKind)], decode: &dyn Fn(&[u8]) -> Result<()>) {
    decode(good).unwrap_or_else(|e| panic!("{name}: good input rejected: {e}"));
    for cut in [0, 1, good.len() / 2, good.len() - 1] {
        assert!(decode(&good[..cut]).is_err(), "{name}: truncated to {cut} accepted");
    }
    let mut long = good.to_vec();
    long.push(0);
    assert!(decode(&long).is_err(), "{name}: trailing byte accepted");
    for &(off, k) in version_offsets {
        // every value but the good one, including the retired suite 0x01 (M4c D4)
        for bad in [0x00u8, 0x01, 0x02, 0xFF] {
            if bad == good[off] {
                continue;
            }
            let mut b = good.to_vec();
            b[off] = bad;
            assert_eq!(kind(decode(&b)), k, "{name}: byte {off} = {bad:#04x}");
        }
    }
}

#[test]
fn rejects_generic() {
    let b = bundle_msg().encode();
    generic_rejections("bundle", &b, &[(0, ErrorKind::UnknownVersion)], &|x| Bundle::decode(x).map(drop));
    let s = symbol_payload().encode();
    generic_rejections("symbol", &s, &[(0, ErrorKind::UnknownVersion)], &|x| SymbolPayload::decode(x).map(drop));
    let hdr = [(0, ErrorKind::UnknownSuite), (1, ErrorKind::UnknownFormat)];
    let i = invite_single().encode_link_payload().unwrap();
    generic_rejections("invite", &i, &hdr, &|x| Invite::decode_link_payload(x).map(drop));
    let m = manifest_max().encode().unwrap();
    generic_rejections("manifest", &m, &hdr, &|x| Manifest::decode(x).map(drop));
    let p = prekey().encode();
    generic_rejections("prekey", &p, &hdr, &|x| PrekeyRecord::decode(x).map(drop));
    let pr = presence_full().encode().unwrap();
    generic_rejections("presence_plain", &pr, &[], &|x| PresencePlain::decode(x).map(drop));
    let ps = PresenceSealed { nonce: [1; 24], ciphertext: Box::new([2; 528]) }.encode();
    generic_rejections("presence_sealed", &ps, &hdr, &|x| PresenceSealed::decode(x).map(drop));
    for size in [FrameSize::S, FrameSize::M] {
        let f = Frame::KeepAlive.encode(size).unwrap();
        generic_rejections("frame", &f, &[(0, ErrorKind::UnknownVersion)], &|x| Frame::decode(size, x).map(drop));
    }
}

// ------------------------------------------------------------------ rejection: link frame

fn frame_with(size: FrameSize, ty: u8, len: u16, body: &[u8]) -> Vec<u8> {
    let mut f = vec![0u8; size.plain_len()];
    f[0] = FRAME_VER;
    f[1] = ty;
    f[3..5].copy_from_slice(&len.to_be_bytes());
    let n = body.len().min(size.cap());
    f[5..5 + n].copy_from_slice(&body[..n]);
    f
}

#[test]
fn rejects_frames() {
    use FrameSize::*;
    // Wrong total size.
    assert_eq!(kind(Frame::decode(S, &[0u8; FRAME_M_PLAIN])), ErrorKind::WrongFrameSize);
    assert_eq!(kind(Frame::decode(M, &[0u8; FRAME_S_PLAIN])), ErrorKind::WrongFrameSize);
    // Type 0x00 and every unassigned value.
    for ty in std::iter::once(0u8).chain(6..=255) {
        assert_eq!(kind(Frame::decode(M, &frame_with(M, ty, 0, &[]))), ErrorKind::UnknownType, "type {ty}");
    }
    // Flags.
    let mut f = Frame::KeepAlive.encode(S).unwrap();
    f[2] = 0x80;
    assert_eq!(kind(Frame::decode(S, &f)), ErrorKind::ReservedNonZero);
    // len > cap.
    assert_eq!(kind(Frame::decode(S, &frame_with(S, 0x04, (FRAME_S_CAP + 1) as u16, &[]))), ErrorKind::OutOfRange(Field::FrameLen));
    // Non-zero byte after len.
    let mut f = frame_with(M, 0x04, 10, &[1; 10]);
    f[5 + 10] = 1;
    assert_eq!(kind(Frame::decode(M, &f)), ErrorKind::PaddingNonZero);
    let mut f = frame_with(S, 0x04, 10, &[1; 10]);
    *f.last_mut().unwrap() = 1;
    assert_eq!(kind(Frame::decode(S, &f)), ErrorKind::PaddingNonZero);
    // Keep-alive with a body.
    assert_eq!(kind(Frame::decode(S, &frame_with(S, 0x01, 1, &[1]))), ErrorKind::OutOfRange(Field::FrameLen));
    // Bundle lengths.
    let b = bundle_msg().encode();
    for len in [0u16, 479, 481, 960] {
        let body: Vec<u8> = b.iter().chain(b.iter()).copied().take(len as usize).collect();
        assert_eq!(kind(Frame::decode(S, &frame_with(S, 0x02, len, &body))), ErrorKind::OutOfRange(Field::FrameLen), "S len {len}");
    }
    for len in [0u16, 479, 959, 961] {
        let body: Vec<u8> = b.iter().chain(b.iter()).chain(b.iter()).copied().take(len as usize).collect();
        assert_eq!(kind(Frame::decode(M, &frame_with(M, 0x02, len, &body))), ErrorKind::OutOfRange(Field::FrameLen), "M len {len}");
    }
    // Circuit cell in an S frame; cell with the wrong length.
    assert_eq!(kind(Frame::decode(S, &frame_with(S, 0x03, 10, &[1; 10]))), ErrorKind::UnknownType);
    assert_eq!(kind(Frame::decode(M, &frame_with(M, 0x03, 1002, &[1; 1002]))), ErrorKind::OutOfRange(Field::FrameLen));
    // Flow and control with an empty body.
    for ty in [0x04, 0x05] {
        assert_eq!(kind(Frame::decode(M, &frame_with(M, ty, 0, &[]))), ErrorKind::OutOfRange(Field::FrameLen));
    }
    // An embedded bundle that fails its own checks (second bundle of two).
    let mut body = b.to_vec();
    let mut bad = b;
    bad[100] ^= 1;
    body.extend_from_slice(&bad);
    let e = Frame::decode(M, &frame_with(M, 0x02, 960, &body)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::BundleIdMismatch);
    assert_eq!(e.offset, 5 + 480 + 8);
    // Encoder refuses what the decoder would reject.
    assert!(Frame::Bundles(Box::new(bundle_msg()), Some(Box::new(bundle_msg()))).encode(S).is_err());
    assert!(Frame::Cell(vec![0; 1003]).encode(S).is_err());
    assert!(Frame::Flow(vec![]).encode(M).is_err());
    assert!(Frame::Flow(vec![0; FRAME_S_CAP + 1]).encode(S).is_err());
}

// ------------------------------------------------------------------ rejection: bundle

#[test]
fn rejects_bundles() {
    let good = bundle_msg().encode();
    for bit in 2..5 {
        let mut b = good;
        b[1] |= 1 << bit;
        assert_eq!(kind(Bundle::decode(&b)), ErrorKind::ReservedNonZero, "class bit {bit}");
    }
    let mut b = good;
    b[3] = 0;
    assert_eq!(kind(Bundle::decode(&b)), ErrorKind::OutOfRange(Field::Copies));
    // Any change in a covered range breaks the id: priority bits, expiry, tags, payload.
    let mut b = good;
    b[1] ^= 0x20;
    assert_eq!(kind(Bundle::decode(&b)), ErrorKind::BundleIdMismatch, "priority");
    for i in [4usize, 7, 32, 71, 72, 479] {
        let mut b = good;
        b[i] ^= 0x01;
        assert_eq!(kind(Bundle::decode(&b)), ErrorKind::BundleIdMismatch, "byte {i}");
    }
    // Changing bundle_id itself.
    let mut b = good;
    b[8] ^= 1;
    assert_eq!(kind(Bundle::decode(&b)), ErrorKind::BundleIdMismatch);
    // Mutable bytes and the nonce do not affect the id.
    let mut b = good;
    b[2] = 0;
    b[3] = 255;
    b[24..32].copy_from_slice(&[9; 8]);
    let d = Bundle::decode(&b).unwrap();
    assert_eq!(d.bundle_id(), bundle_msg().bundle_id());
    let mut m = bundle_msg();
    m.set_hops_left(1);
    m.set_copies(3).unwrap();
    m.set_postage_nonce([7; 8]);
    assert_eq!(Bundle::decode(&m.encode()).unwrap(), m);
    assert!(m.set_copies(0).is_err());
    // Symbol kind with an invalid symbol payload.
    let mut sb = bundle_symbol().encode();
    sb[72] = 0x02; // symbol payload ver
    assert_eq!(kind(Bundle::decode(&sb)), ErrorKind::UnknownVersion);
    // Constructor checks.
    let f = |priority, copies, payload| BundleFields { priority, hops_left: 0, copies, expiry: 0, postage_nonce: [0; 8], tags: [[0; 8]; 5], payload };
    assert!(Bundle::new(BundleKind::Msg, f(8, 1, Payload::Sealed(Box::new([0; 408])))).is_err());
    assert!(Bundle::new(BundleKind::Msg, f(0, 0, Payload::Sealed(Box::new([0; 408])))).is_err());
    assert!(Bundle::new(BundleKind::Symbol, f(0, 1, Payload::Sealed(Box::new([0; 408])))).is_err());
    assert!(Bundle::new(BundleKind::Msg, f(0, 1, Payload::Symbol(Box::new(symbol_payload())))).is_err());
}

#[test]
fn rejects_symbol_padding() {
    let good = symbol_payload().encode();
    for i in [353usize, 407] {
        let mut b = good;
        b[i] = 1;
        assert_eq!(kind(SymbolPayload::decode(&b)), ErrorKind::PaddingNonZero, "byte {i}");
    }
}

// ------------------------------------------------------------------ rejection: invite

#[test]
fn rejects_invites() {
    let link = invite_single().to_link().unwrap();
    let body = &link[INVITE_LINK_PREFIX.len()..];
    for bad in ["Hushpeer://i/", "hushpeer:/i/", "hushpeer://g/", "hushpeer://i", ""] {
        assert_eq!(kind(Invite::from_link(&format!("{bad}{body}"))), ErrorKind::BadPrefix, "{bad}");
    }
    // Alphabet, padding, length 1 mod 4, trailing bits.
    for s in [format!("{link}="), link.replacen('A', "+", 1), link.replacen('A', "/", 1), format!("{link}A")] {
        let k = kind(Invite::from_link(&s));
        assert!(matches!(k, ErrorKind::BadBase64 | ErrorKind::TrailingBytes), "{s}: {k:?}");
    }
    // Non-canonical last character: payload length 127 ≡ 1 mod 3, so the last of 2 chars carries 4 unused bits.
    let p = invite_single().encode_link_payload().unwrap();
    assert_eq!(p.len() % 3, 1);
    let mut s = link.clone();
    let last = s.pop().unwrap();
    let alt = base64url::encode(&[0]).chars().next().unwrap(); // 'A'
    let nudged = if last == alt { 'B' } else { char::from(last as u8 + 1) };
    s.push(nudged);
    assert_eq!(kind(Invite::from_link(&s)), ErrorKind::BadBase64);

    let edit = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = invite_single().encode_link_payload().unwrap();
        f(&mut b);
        Invite::decode_link_payload(&b).map(drop)
    };
    assert_eq!(kind(edit(&|b| b[2] = 0x03)), ErrorKind::OutOfRange(Field::Kind));
    assert_eq!(kind(edit(&|b| b[2] = 0x00)), ErrorKind::OutOfRange(Field::Kind));
    assert_eq!(kind(edit(&|b| b[67..71].copy_from_slice(&[0; 4]))), ErrorKind::OutOfRange(Field::Expiry));
    assert_eq!(kind(edit(&|b| b[71] = 5)), ErrorKind::OutOfRange(Field::NodeCount));
    assert_eq!(kind(edit(&|b| b[72 + 16..72 + 18].copy_from_slice(&[0, 0]))), ErrorKind::OutOfRange(Field::Node));
    assert_eq!(kind(edit(&|b| b[72..72 + 16].copy_from_slice(&[0; 16]))), ErrorKind::OutOfRange(Field::Node));
    // Reusable with no expiry is fine, but never without its word.
    let mut b = invite_single().encode_link_payload().unwrap();
    b[2] = 0x02;
    b[67..71].copy_from_slice(&[0; 4]);
    assert!(Invite::decode_link_payload(&b).is_err(), "a personal link without a word");
    let word = [&[1u8][..], &pat::<16>(1), &pat::<8>(2)].concat();
    b.splice(71..71, word);
    Invite::decode_link_payload(&b).unwrap();
    for k in [0u8, 3, 0xFF] {
        b[71] = k;
        assert_eq!(kind(Invite::decode_link_payload(&b)), ErrorKind::OutOfRange(Field::LinkWord), "word kind {k}");
    }
    // The kind of the link and the word go together, for the encoder too.
    assert!(Invite { word: None, ..invite_reusable() }.encode_link_payload().is_err());
    assert!(Invite { word: invite_reusable().word, ..invite_single() }.encode_link_payload().is_err());
    // Format 1, from before the word, is no longer read.
    let mut b = invite_reusable().encode_link_payload().unwrap();
    assert_eq!(b[1], INVITE_FMT_V2);
    b[1] = 1;
    assert_eq!(kind(Invite::decode_link_payload(&b)), ErrorKind::UnknownFormat);
    // Whoever has the word comes in by it: it isn't printed.
    let shown = format!("{:?}", invite_introduced().word);
    assert!(shown.contains("Intro") && !shown.contains(&format!("{}", pat::<16>(0x78)[3])), "{shown}");

    // Hints in a link; hint rules in a QR payload.
    let qr = invite_qr().encode_qr_payload().unwrap();
    assert_eq!(kind(Invite::decode_link_payload(&qr)), ErrorKind::HintNotAllowed);
    assert!(invite_qr().to_link().is_err());
    assert_eq!(kind(Invite::from_link(&invite_qr().to_qr_text().unwrap())), ErrorKind::HintNotAllowed);
    let hc = 72 + 3 * 18; // hint_count offset in invite_qr
    let qedit = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = qr.clone();
        f(&mut b);
        Invite::decode_qr_payload(&b).map(drop)
    };
    assert_eq!(kind(qedit(&|b| b[hc] = 3)), ErrorKind::OutOfRange(Field::HintCount));
    assert_eq!(kind(qedit(&|b| b[hc + 1] = 0x07)), ErrorKind::UnknownType);
    assert_eq!(kind(qedit(&|b| b[hc + 2] = 7)), ErrorKind::OutOfRange(Field::Hint));
    // Repeated hint type (BLE twice): second hint's type byte set to BLE with BLE length.
    let mut rep = qr[..hc + 1 + 10].to_vec();
    rep.extend_from_slice(&qr[hc + 1..hc + 1 + 10]);
    assert_eq!(kind(Invite::decode_qr_payload(&rep)), ErrorKind::NotSorted(Field::Hint));
    // Hints out of order.
    let mut swapped = qr[..hc + 1].to_vec();
    swapped.extend_from_slice(&qr[hc + 1 + 10..]);
    swapped.extend_from_slice(&qr[hc + 1..hc + 1 + 10]);
    assert_eq!(kind(Invite::decode_qr_payload(&swapped)), ErrorKind::NotSorted(Field::Hint));
}

// ------------------------------------------------------------------ rejection: manifest

#[test]
fn rejects_manifests() {
    let good = manifest_max().encode().unwrap();
    let dc = 2 + 32 + AIK_PUBLIC_KEY_LEN + 8;
    let edit = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = good.clone();
        f(&mut b);
        Manifest::decode(&b).map(drop)
    };
    assert_eq!(kind(edit(&|b| b[dc - 8..dc].copy_from_slice(&[0; 8]))), ErrorKind::OutOfRange(Field::Version));
    assert_eq!(kind(edit(&|b| b[dc] = 0)), ErrorKind::OutOfRange(Field::DeviceCount));
    assert_eq!(kind(edit(&|b| b[dc] = 9)), ErrorKind::OutOfRange(Field::DeviceCount));
    let rc = dc + 1 + 8 * MANIFEST_DEVICE_ENTRY_LEN;
    assert_eq!(kind(edit(&|b| b[rc] = 33)), ErrorKind::OutOfRange(Field::RevokedCount));
    // Devices out of order / duplicate.
    let d1 = dc + 1 + MANIFEST_DEVICE_ENTRY_LEN;
    let mut m = manifest_max();
    m.devices.swap(0, 1);
    assert!(m.encode().is_err());
    let mut b = manifest_max().encode().unwrap();
    b[d1..d1 + 16].copy_from_slice(&manifest_max().devices[0].device_id);
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::Duplicate(Field::Device));
    let mut b = manifest_max().encode().unwrap();
    b[d1] = 0x00;
    b[d1 + 1] = 0x00;
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::NotSorted(Field::Device));
    // No id is all zeros, of a device or a revoked one (M0 §6.5).
    let mut b = manifest_max().encode().unwrap();
    b[rc + 1..rc + 17].copy_from_slice(&[0; 16]);
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::OutOfRange(Field::Revoked));
    let mut m = manifest_max();
    m.revoked[0] = [0; 16];
    assert_eq!(kind(m.encode()), ErrorKind::OutOfRange(Field::Revoked));
    let mut b = manifest_max().encode().unwrap();
    b[dc + 1..dc + 17].copy_from_slice(&[0; 16]);
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::OutOfRange(Field::Device));
    let mut m = manifest_max();
    m.devices[0].device_id = [0; 16];
    assert_eq!(kind(m.encode()), ErrorKind::OutOfRange(Field::Device));
    // Revoked out of order / duplicate / also present.
    let r1 = rc + 1 + 16;
    let mut b = good.clone();
    b[r1..r1 + 16].copy_from_slice(&good[rc + 1..rc + 17]);
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::Duplicate(Field::Revoked));
    let mut b = good.clone();
    b[r1] = 0x7F;
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::NotSorted(Field::Revoked));
    let mut b = good.clone();
    b[rc + 1..rc + 17].copy_from_slice(&good[dc + 1..dc + 17]);
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::Duplicate(Field::Revoked));
    let mut m = manifest_max();
    m.revoked[0] = m.devices[0].device_id;
    m.revoked.sort();
    assert!(m.encode().is_err());
    // Truncated inside a device entry and inside the signature.
    assert_eq!(kind(Manifest::decode(&good[..dc + 1 + 100])), ErrorKind::Truncated);
    assert_eq!(kind(Manifest::decode(&good[..good.len() - 100])), ErrorKind::Truncated);
    // Device count larger than what the input holds: no allocation, Truncated.
    let min = manifest_min().encode().unwrap();
    let mut b = min.clone();
    b[dc] = 8;
    assert_eq!(kind(Manifest::decode(&b)), ErrorKind::Truncated);
    // Encoder checks.
    let mut m = manifest_min();
    m.version = 0;
    assert!(m.encode().is_err());
    m.version = 1;
    m.devices.clear();
    assert!(m.encode().is_err());
}

#[test]
fn rejects_prekey_truncation() {
    let good = prekey().encode();
    for cut in [1usize, 2, 18, 22, 30, 30 + XWH_PUBLIC_KEY_LEN, PREKEY_RECORD_LEN - 1] {
        assert_eq!(kind(PrekeyRecord::decode(&good[..cut])), ErrorKind::Truncated, "cut {cut}");
    }
}

// ------------------------------------------------------------------ rejection: presence

#[test]
fn rejects_presence() {
    let full = presence_full().encode().unwrap();
    let min = presence_min().encode().unwrap();
    let e = |base: &[u8; 512], f: &dyn Fn(&mut [u8; 512])| {
        let mut b = *base;
        f(&mut b);
        PresencePlain::decode(&b).map(drop)
    };
    for bit in 3..8 {
        assert_eq!(kind(e(&full, &|b| b[8] |= 1 << bit)), ErrorKind::ReservedNonZero);
    }
    assert_eq!(kind(e(&full, &|b| b[9] = 6)), ErrorKind::OutOfRange(Field::NatClass));
    assert_eq!(kind(e(&min, &|b| b[10] = 1)), ErrorKind::OutOfRange(Field::Ipv4));
    assert_eq!(kind(e(&min, &|b| b[15] = 1)), ErrorKind::OutOfRange(Field::Ipv4));
    assert_eq!(kind(e(&full, &|b| b[14..16].copy_from_slice(&[0, 0]))), ErrorKind::OutOfRange(Field::Ipv4));
    assert_eq!(kind(e(&min, &|b| b[17] = 1)), ErrorKind::OutOfRange(Field::MappedPort));
    assert_eq!(kind(e(&full, &|b| b[16..18].copy_from_slice(&[0, 0]))), ErrorKind::OutOfRange(Field::MappedPort));
    assert_eq!(kind(e(&full, &|b| b[18] = 4)), ErrorKind::OutOfRange(Field::Ipv6Count));
    assert_eq!(kind(e(&full, &|b| b[19 + 16..19 + 18].copy_from_slice(&[0, 0]))), ErrorKind::OutOfRange(Field::Ipv6));
    assert_eq!(kind(e(&min, &|b| b[19 + 18] = 1)), ErrorKind::PaddingNonZero);
    assert_eq!(kind(e(&full, &|b| b[105] = 4)), ErrorKind::OutOfRange(Field::AnchorCount));
    assert_eq!(kind(e(&full, &|b| b[106 + 16..106 + 18].copy_from_slice(&[0, 0]))), ErrorKind::OutOfRange(Field::Anchor));
    assert_eq!(kind(e(&min, &|b| b[106 + 50 + 20] = 1)), ErrorKind::PaddingNonZero);
    assert_eq!(kind(e(&min, &|b| b[256] = 1)), ErrorKind::OutOfRange(Field::Onion));
    assert_eq!(kind(e(&min, &|b| b[288] = 1)), ErrorKind::PaddingNonZero);
    assert_eq!(kind(e(&min, &|b| b[511] = 1)), ErrorKind::PaddingNonZero);
    // Encoder checks.
    let mut p = presence_min();
    p.ipv6 = vec![ep(1, 1); 4];
    assert!(p.encode().is_err());
    p.ipv6 = vec![ep(1, 0)];
    assert!(p.encode().is_err());
    let mut p = presence_min();
    p.mapped_port = Some(0);
    assert!(p.encode().is_err());
    // Sealed wrong lengths.
    let s = PresenceSealed { nonce: [1; 24], ciphertext: Box::new([2; 528]) }.encode();
    assert!(PresenceSealed::decode(&s[..553]).is_err());
    let mut l = s.to_vec();
    l.push(0);
    assert!(PresenceSealed::decode(&l).is_err());
}

// ------------------------------------------------------------------ no panics on arbitrary input

/// A cheap deterministic stream of inputs for every decoder (the fuzz targets go much further).
#[test]
fn decoders_never_panic_on_noise() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..3000 {
        let len = (next() % 1100) as usize;
        let v: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        let _ = Bundle::decode(&v);
        let _ = SymbolPayload::decode(&v);
        let _ = Frame::decode(FrameSize::S, &v);
        let _ = Frame::decode(FrameSize::M, &v);
        let _ = Invite::decode_qr_payload(&v);
        let _ = Manifest::decode(&v);
        let _ = PrekeyRecord::decode(&v);
        let _ = PresencePlain::decode(&v);
        let _ = PresenceSealed::decode(&v);
        let _ = Invite::from_qr_text(&String::from_utf8_lossy(&v));
    }
}

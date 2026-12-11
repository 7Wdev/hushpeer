//! Brief item 3: KDF, Reed-Solomon and identifier vectors (M1b §4, A6, §3.6, §9). Stored in
//! `tests/vectors/session_kdf.txt`; regenerate with `HP_SESSION_REGEN_VECTORS=1`.

use hp_crypto::SecretBytes;
use hp_session::graph::message_id;
use hp_session::kdf::*;
use hp_session::rs::{gf_inv, gf_mul, Decoder, Encoder};
use hp_session::setup::{session_id, setup_id};
use hp_session::testkit::hex;

fn k(b: u8) -> SecretBytes<32> {
    SecretBytes::from_array(core::array::from_fn(|i| b.wrapping_add(i as u8)))
}

fn line(out: &mut String, name: &str, v: &[u8]) {
    out.push_str(name);
    out.push(' ');
    out.push_str(&hex(v));
    out.push('\n');
}

#[test]
fn kdf_and_rs_vectors() {
    let mut out = String::new();
    let (a, b, c) = kdf_rk_he(&k(1), &k(2));
    line(&mut out, "kdf_rk_he.rk", a.expose_secret());
    line(&mut out, "kdf_rk_he.ck", b.expose_secret());
    line(&mut out, "kdf_rk_he.nhk", c.expose_secret());
    let (a, b) = kdf_ck(&k(3));
    line(&mut out, "kdf_ck.next", a.expose_secret());
    line(&mut out, "kdf_ck.mk", b.expose_secret());
    let (a, b, c) = kdf_scka_init(&k(4));
    line(&mut out, "kdf_scka_init.rk", a.expose_secret());
    line(&mut out, "kdf_scka_init.ck_a2b", b.expose_secret());
    line(&mut out, "kdf_scka_init.ck_b2a", c.expose_secret());
    let (a, b, c) = kdf_scka_rk(&k(5), &k(6));
    line(&mut out, "kdf_scka_rk.rk", a.expose_secret());
    line(&mut out, "kdf_scka_rk.ck_a2b", b.expose_secret());
    line(&mut out, "kdf_scka_rk.ck_b2a", c.expose_secret());
    for ctr in [1u32, 2, 1000] {
        let (a, b) = kdf_scka_ck(&k(7), ctr);
        line(&mut out, &format!("kdf_scka_ck.{ctr}.next"), a.expose_secret());
        line(&mut out, &format!("kdf_scka_ck.{ctr}.mk"), b.expose_secret());
    }
    for ep in [1u64, 2, 1 << 40] {
        line(&mut out, &format!("kdf_ok.{ep}"), kdf_ok(&k(8), ep).expose_secret());
    }
    line(&mut out, "kdf_hybrid", kdf_hybrid(&k(9), &k(10)).expose_secret());
    let sid = setup_id(&[0x5A; 2751]);
    line(&mut out, "setup_id", &sid);
    line(&mut out, "session_id", &session_id(&sid));
    line(&mut out, "message_id", &message_id(&[1; 32], &[2; 16], b"content object bytes"));
    // GF(2^16), polynomial 0x1100B
    for (x, y) in [(2u16, 3u16), (0x8000, 2), (0x1234, 0xABCD), (0xFFFF, 0xFFFF)] {
        line(&mut out, &format!("gf_mul.{x:04x}.{y:04x}"), &gf_mul(x, y).to_be_bytes());
        assert_eq!(gf_mul(x, gf_inv(x)), 1);
    }
    assert_eq!(gf_mul(0x8000, 2), 0x100B, "reduction by 0x1100B");
    // Reed-Solomon: a 1184 B message (the ML-KEM-768 encapsulation key size), selected pieces
    let msg: Vec<u8> = (0..1184u32).map(|i| (i * 31 + 7) as u8).collect();
    let enc = Encoder::new(&msg);
    for m in [0u16, 1, 2, 36, 37, 38, 39, 100] {
        line(&mut out, &format!("rs1184.piece.{m}"), &enc.piece(m));
    }
    // any 37 distinct pieces recover the message
    let mut d = Decoder::new(msg.len());
    for m in (20u16..57).rev() {
        d.add(m, &enc.piece(m));
    }
    assert_eq!(d.message().as_deref(), Some(&msg[..]));
    // M4c (spec §8 step 5; S7 §9.4): rekey-epoch Braid vectors. Two Braids, lossless, one piece per
    // message each way, the test DRBG; the epoch keys around the rekey epochs 30 and 60 (both
    // sides must agree)
    {
        use hp_session::braid::{Braid, EpochKey};
        let mut rng = hp_session::testkit::Drbg::new(30, "braid");
        let (mut a, mut b) = (Braid::init_alice(), Braid::init_bob());
        let mut keys: std::collections::BTreeMap<u64, Vec<[u8; 32]>> = Default::default();
        let mut put = |k: Option<EpochKey>| {
            if let Some((e, k)) = k {
                keys.entry(e).or_default().push(*k.expose_secret());
            }
        };
        while a.epoch() <= 61 || b.epoch() <= 61 {
            let (m, _, k) = a.send(1, &mut rng).unwrap();
            put(k);
            put(b.receive(&m).unwrap());
            let (m, _, k) = b.send(1, &mut rng).unwrap();
            put(k);
            put(a.receive(&m).unwrap());
        }
        for e in [1u64, 29, 30, 31, 59, 60, 61] {
            let both = &keys[&e];
            assert_eq!((both.len(), both[0]), (2, both[1]), "epoch {e}");
            line(&mut out, &format!("braid_rekey.epoch_key.{e}"), &both[0]);
        }
    }

    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/session_kdf.txt");
    if std::env::var_os("HP_SESSION_REGEN_VECTORS").is_some() {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, &out).unwrap();
    }
    let stored = std::fs::read_to_string(&p).expect("missing vectors; run with HP_SESSION_REGEN_VECTORS=1");
    assert_eq!(stored.replace("\r\n", "\n"), out);
}

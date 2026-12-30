//! Behaviour tests of spec §4, §2.7–§2.13 and §9.2 (hybrid signatures, blinding, AEAD, Shamir,
//! BIP-39, postage, tags) and Hushpeer's own golden vectors (§9.1).

use std::path::PathBuf;

use hp_crypto::labels::{self, Label};
use hp_crypto::shamir::{combine, split};
use hp_crypto::test_rng::TestRng;
use hp_crypto::*;

// ------------------------------------------------------------------------------- hybrid

fn flip(b: &[u8], i: usize) -> Vec<u8> {
    let mut v = b.to_vec();
    v[i] ^= 0x01;
    v
}

#[test]
fn hybrid_signature_both_must_verify() {
    let mut rng = TestRng::seeded(1);
    let sk = HybridSigningKey::generate(&mut rng);
    let vk = sk.verifying_key();
    let msg = b"manifest bytes";
    let sig = sk.sign(&labels::SIG_MANIFEST, msg, &mut rng).unwrap();
    vk.verify(&labels::SIG_MANIFEST, msg, &sig).unwrap();

    let sb = sig.as_bytes();
    // Any one bit in the Ed25519 part, or in the ML-DSA part.
    for i in [0usize, 31, 32, 63, 64, 100, 2000, 3372] {
        let bad = HybridSignature::from_bytes(&flip(sb, i).try_into().unwrap());
        assert_eq!(vk.verify(&labels::SIG_MANIFEST, msg, &bad), Err(CryptoError::InvalidSignature), "sig byte {i}");
    }
    // The message.
    assert!(vk.verify(&labels::SIG_MANIFEST, b"manifest bytez", &sig).is_err());
    // Another label.
    assert!(vk.verify(&labels::SIG_PREKEY, msg, &sig).is_err());
    // Either public-key half altered (the ML-DSA half accepts any bytes; the Ed25519 half may
    // or may not still decompress, so both outcomes must reject).
    let other = HybridSigningKey::generate(&mut rng).verifying_key();
    let mut mixed = vk.as_bytes().to_vec();
    mixed[32..].copy_from_slice(&other.as_bytes()[32..]);
    let mixed = HybridVerifyingKey::from_bytes(&mixed.try_into().unwrap()).unwrap();
    assert!(mixed.verify(&labels::SIG_MANIFEST, msg, &sig).is_err(), "ML-DSA half swapped");
    let mut mixed = other.as_bytes().to_vec();
    mixed[32..].copy_from_slice(&vk.as_bytes()[32..]);
    let mixed = HybridVerifyingKey::from_bytes(&mixed.try_into().unwrap()).unwrap();
    assert!(mixed.verify(&labels::SIG_MANIFEST, msg, &sig).is_err(), "Ed25519 half swapped");
    // Splicing the Ed25519 half of another valid signature over the same message.
    let sig2 = sk.sign(&labels::SIG_MANIFEST, msg, &mut rng).unwrap();
    let mut spliced = sig2.as_bytes().to_vec();
    spliced[..64].copy_from_slice(&sb[..64]);
    // Ed25519 is deterministic, so both halves still match here: the same key, message and label.
    vk.verify(&labels::SIG_MANIFEST, msg, &HybridSignature::from_bytes(&spliced.try_into().unwrap())).unwrap();
    // But a signature by another key cannot donate its Ed25519 half.
    let sk3 = HybridSigningKey::generate(&mut rng);
    let sig3 = sk3.sign(&labels::SIG_MANIFEST, msg, &mut rng).unwrap();
    let mut spliced = sb.to_vec();
    spliced[..64].copy_from_slice(&sig3.as_bytes()[..64]);
    assert!(vk.verify(&labels::SIG_MANIFEST, msg, &HybridSignature::from_bytes(&spliced.try_into().unwrap())).is_err());
}

#[test]
fn hybrid_verifying_key_rejects_bad_ed25519() {
    let mut b = [0u8; 1984];
    // Identity point (small order).
    b[0] = 1;
    assert_eq!(HybridVerifyingKey::from_bytes(&b).unwrap_err(), CryptoError::InvalidPublicKey);
    // y-coordinates that do not decompress are rejected; ones that do (and are not of small
    // order) are accepted.
    let (mut rejected, mut accepted) = (0, 0);
    for y in 2u8..60 {
        let mut e = [0u8; 32];
        e[0] = y;
        b[..32].copy_from_slice(&e);
        let on_curve = curve25519_dalek::edwards::CompressedEdwardsY(e).decompress().is_some_and(|p| !p.is_small_order());
        assert_eq!(HybridVerifyingKey::from_bytes(&b).is_ok(), on_curve, "y = {y}");
        if on_curve { accepted += 1 } else { rejected += 1 }
    }
    assert!(rejected > 0 && accepted > 0);
}

// ------------------------------------------------------------------------------ blinding

#[test]
fn blinding_identities() {
    let mut rng = TestRng::seeded(2);
    for i in 0..1000u64 {
        let sk = HybridSigningKey::generate(&mut rng);
        let a = sk.verifying_key().ed25519();
        let addr = SecretBytes::<32>::random(&mut rng);
        let dev = SecretBytes::<16>::random(&mut rng);
        let epoch = 470_000 + i;
        let h = BlindingFactor::derive(&addr, dev.expose_secret(), &a, epoch);
        let bsk = sk.blind_ed25519(&h);
        let a_blind = a.blind(&h).unwrap();
        assert_eq!(bsk.public_key(), a_blind, "blind(A, h) == public(blind(sk, h))");
        let msg = epoch.to_be_bytes();
        let sig = bsk.sign(&msg);
        a_blind.verify_strict(&msg, &sig).unwrap();
        assert!(a.verify_strict(&msg, &sig).is_err(), "not valid under A");
        assert_ne!(a_blind, a);
        if i % 100 == 0 {
            // Another epoch, device or addr_key gives another key, and the signature fails there.
            let h2 = BlindingFactor::derive(&addr, dev.expose_secret(), &a, epoch + 1);
            let a2 = a.blind(&h2).unwrap();
            assert_ne!(a2, a_blind);
            assert!(a2.verify_strict(&msg, &sig).is_err());
            let h3 = BlindingFactor::derive(&addr, &[0u8; 16], &a, epoch);
            assert_ne!(a.blind(&h3).unwrap(), a_blind);
            let h4 = BlindingFactor::derive(&SecretBytes::random(&mut rng), dev.expose_secret(), &a, epoch);
            assert_ne!(a.blind(&h4).unwrap(), a_blind);
        }
    }
}

#[test]
fn beacon_blinding_identities() {
    // M5a §6.3: a plain Ed25519 key BK, blinded per epoch with addr_key and BK_pub
    let mut rng = TestRng::seeded(3);
    for i in 0..300u64 {
        let bk = Ed25519SigningKey::from_seed(&SecretBytes::random(&mut rng));
        let pk = bk.public_key();
        let addr = SecretBytes::<32>::random(&mut rng);
        let epoch = 80_000 + i;
        let h = BlindingFactor::derive_beacon(&addr, &pk, epoch);
        let bsk = bk.blind(&h);
        let pk_blind = pk.blind(&h).unwrap();
        assert_eq!(bsk.public_key(), pk_blind, "blind(BK_pub, h) == public(blind(BK, h))");
        let msg = epoch.to_le_bytes();
        let sig = bsk.sign(&msg);
        pk_blind.verify_strict(&msg, &sig).unwrap();
        assert!(pk.verify_strict(&msg, &sig).is_err(), "not valid under BK_pub");
        assert_ne!(pk_blind, pk);
        if i % 50 == 0 {
            // another epoch or addr_key gives another key
            assert_ne!(pk.blind(&BlindingFactor::derive_beacon(&addr, &pk, epoch + 1)).unwrap(), pk_blind);
            assert_ne!(pk.blind(&BlindingFactor::derive_beacon(&SecretBytes::random(&mut rng), &pk, epoch)).unwrap(), pk_blind);
            // the presence blinding of the same key never gives the beacon's (another label)
            assert_ne!(pk.blind(&BlindingFactor::derive(&addr, &[0u8; 16], &pk, epoch)).unwrap(), pk_blind);
        }
    }
}

#[test]
fn blinding_rejects_bad_points() {
    let h = BlindingFactor::from_raw(SecretBytes::from_array([7u8; 32]));
    let mut id = [0u8; 32];
    id[0] = 1; // identity
    assert!(Ed25519PublicKey::from_bytes(id).blind(&h).is_err());
    // A point of order 8 (from the curve25519 small-order list).
    let small = [0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67, 0x0f, 0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6, 0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac, 0x03, 0x7a];
    assert!(Ed25519PublicKey::from_bytes(small).blind(&h).is_err());
}

// -------------------------------------------------------------------------------- X-Wing

#[test]
fn xwing_round_trip_and_tamper() {
    let mut rng = TestRng::seeded(3);
    let kp = XWingKeyPair::generate(&mut rng);
    let (ct, ss) = kp.public.encapsulate(&mut rng);
    assert_eq!(kp.secret.decapsulate(&ct).expose_secret(), ss.expose_secret());
    for i in [0usize, 500, 1087, 1088, 1119] {
        let bad = XWingCiphertext::from_bytes(&flip(ct.as_bytes(), i).try_into().unwrap());
        assert_ne!(kp.secret.decapsulate(&bad).expose_secret(), ss.expose_secret(), "ct byte {i}");
    }
    let pk2 = XWingPublicKey::from_bytes(kp.public.as_bytes()).unwrap();
    assert_eq!(pk2, kp.public);
    // A coefficient ≥ q in pk_M fails the FIPS 203 modulus check: 12 one-bits = 4095.
    let mut bad = *kp.public.as_bytes();
    bad[0] = 0xff;
    bad[1] |= 0x0f;
    assert_eq!(XWingPublicKey::from_bytes(&bad).unwrap_err(), CryptoError::InvalidPublicKey);
    // Same seed, same keys.
    let a = XWingSecretKey::from_seed(SecretBytes::from_array([9; 32]));
    let b = XWingSecretKey::from_seed(SecretBytes::from_array([9; 32]));
    assert_eq!(a.public_key(), b.public_key());
}

// ---------------------------------------------------------------------------------- AEAD

#[test]
fn counter_aead() {
    let mut s = CounterAead::new(SecretBytes::from_array([1; 32]));
    let r = CounterAead::new(SecretBytes::from_array([1; 32]));
    for want in 0..3u64 {
        let mut buf = *b"frame body";
        let (n, tag) = s.seal(b"aad", &mut buf).unwrap();
        assert_eq!(n, want);
        let mut b2 = buf;
        r.open(n, b"aad", &mut b2, &tag).unwrap();
        assert_eq!(&b2, b"frame body");
        let mut b3 = buf;
        assert_eq!(r.open(n + 1, b"aad", &mut b3, &tag), Err(CryptoError::AeadOpenFailed));
        assert_eq!(b3, [0u8; 10], "zeroed on failure");
        let mut b4 = buf;
        assert!(r.open(n, b"aaD", &mut b4, &tag).is_err());
    }
    assert_eq!(s.next_counter(), 3);
}

#[test]
fn random_nonce_aead() {
    let mut rng = TestRng::seeded(4);
    let k = RandomNonceAead::new(SecretBytes::random(&mut rng));
    let pt = [5u8; 512];
    let mut a = [0u8; 552];
    let mut b = [0u8; 552];
    k.seal(&mut rng, b"\x01\x01", &pt, &mut a).unwrap();
    k.seal(&mut rng, b"\x01\x01", &pt, &mut b).unwrap();
    assert_ne!(a[..24], b[..24], "fresh nonce per seal");
    let mut out = [0u8; 512];
    k.open(b"\x01\x01", &a, &mut out).unwrap();
    assert_eq!(out, pt);
    a[100] ^= 1;
    assert_eq!(k.open(b"\x01\x01", &a, &mut out), Err(CryptoError::AeadOpenFailed));
    assert_eq!(out, [0u8; 512]);
    assert_eq!(k.seal(&mut rng, b"", &pt, &mut [0u8; 551]), Err(CryptoError::InvalidLength));
}

// ------------------------------------------------------------------------------- Shamir

#[test]
fn shamir_any_t_recover() {
    let mut rng = TestRng::seeded(5);
    for (t, n) in [(2u8, 2u8), (2, 3), (3, 5), (5, 5), (10, 20), (255, 255)] {
        let secret = SecretBytes::<32>::random(&mut rng);
        let shares = split(secret.expose_secret(), t, n, &mut rng).unwrap();
        assert_eq!(shares.len(), usize::from(n));
        for trial in 0..200u32 {
            // A random t-subset (all subsets for the small cases are covered with high probability).
            let mut idx: Vec<usize> = (0..usize::from(n)).collect();
            for i in (1..idx.len()).rev() {
                let j = (rand_core::Rng::next_u32(&mut rng) as usize) % (i + 1);
                idx.swap(i, j);
            }
            idx.truncate(usize::from(t));
            let pick: Vec<Share> = idx.iter().map(|&i| Share { x: shares[i].x, y: SecretVec::from_vec(shares[i].y.expose_secret().to_vec()) }).collect();
            let got = combine(&pick).unwrap();
            assert_eq!(got.expose_secret(), secret.expose_secret(), "t={t} n={n} trial {trial}");
            if t == 255 {
                break;
            }
        }
    }
}

/// For t = 3, the joint distribution of any 2 shares' bytes is uniform whatever the secret.
#[test]
fn shamir_t_minus_1_shares_reveal_nothing() {
    let mut rng = TestRng::seeded(6);
    let mut counts = [[0u32; 256]; 2];
    let trials = 200_000 / 32;
    for (si, secret) in [[0x00u8; 32], [0xffu8; 32]].iter().enumerate() {
        for _ in 0..trials {
            let sh = split(secret, 3, 5, &mut rng).unwrap();
            for s in &sh[..2] {
                for &b in s.y.expose_secret() {
                    counts[si][usize::from(b)] += 1;
                }
            }
        }
    }
    let total = f64::from(counts[0].iter().sum::<u32>());
    let expected = total / 256.0;
    for (si, c) in counts.iter().enumerate() {
        let chi2: f64 = c.iter().map(|&o| (f64::from(o) - expected).powi(2) / expected).sum();
        // 255 degrees of freedom; p = 0.001 critical value ≈ 330.5.
        assert!(chi2 < 330.5, "secret {si}: chi² = {chi2:.1} — shares not uniform");
    }
    // Two-sample: the two secrets' histograms are indistinguishable.
    let chi2: f64 = (0..256).map(|v| {
        let (a, b) = (f64::from(counts[0][v]), f64::from(counts[1][v]));
        (a - b).powi(2) / (a + b)
    }).sum();
    assert!(chi2 < 330.5, "two-sample chi² = {chi2:.1}");
}

#[test]
fn shamir_wrong_share_detected_by_aead_and_rejections() {
    let mut rng = TestRng::seeded(7);
    let k = SecretBytes::<32>::random(&mut rng);
    let shares = split(k.expose_secret(), 3, 5, &mut rng).unwrap();
    // The caller seals something under the key; a wrong share gives a key that fails to open it.
    let sealer = RandomNonceAead::new(SecretBytes::from_slice(k.expose_secret()).unwrap());
    let mut sealed = [0u8; 72];
    sealer.seal(&mut rng, b"", &[1; 32], &mut sealed).unwrap();
    let mut bad: Vec<Share> = shares[..3].iter().map(|s| Share { x: s.x, y: SecretVec::from_vec(s.y.expose_secret().to_vec()) }).collect();
    bad[1].y = SecretVec::from_vec(bad[1].y.expose_secret().iter().map(|b| b ^ 0x55).collect());
    let wrong = combine(&bad).unwrap();
    let opener = RandomNonceAead::new(SecretBytes::from_slice(wrong.expose_secret()).unwrap());
    assert_eq!(opener.open(b"", &sealed, &mut [0u8; 32]), Err(CryptoError::AeadOpenFailed));

    assert_eq!(combine(&[]).unwrap_err(), CryptoError::ShamirInvalidShares);
    let dup = vec![Share { x: 1, y: SecretVec::from_vec(vec![1]) }, Share { x: 1, y: SecretVec::from_vec(vec![2]) }];
    assert_eq!(combine(&dup).unwrap_err(), CryptoError::ShamirInvalidShares);
    let zero = vec![Share { x: 0, y: SecretVec::from_vec(vec![1]) }];
    assert_eq!(combine(&zero).unwrap_err(), CryptoError::ShamirInvalidShares);
    let uneven = vec![Share { x: 1, y: SecretVec::from_vec(vec![1]) }, Share { x: 2, y: SecretVec::from_vec(vec![1, 2]) }];
    assert_eq!(combine(&uneven).unwrap_err(), CryptoError::ShamirInvalidShares);
    for (t, n, len) in [(1u8, 3u8, 1usize), (4, 3, 1), (2, 3, 0), (2, 3, 1025)] {
        assert_eq!(split(&vec![0; len], t, n, &mut rng).unwrap_err(), CryptoError::ShamirInvalidParameters);
    }
}

// ------------------------------------------------------------------------------- BIP-39

#[test]
fn bip39_round_trip_and_rejections() {
    let mut rng = TestRng::seeded(8);
    for _ in 0..50 {
        let s = SecretBytes::<32>::random(&mut rng);
        let m = mnemonic_from_seed(&s);
        assert_eq!(m.words().count(), 24);
        assert_eq!(seed_from_mnemonic(m.expose_secret()).unwrap().expose_secret(), s.expose_secret());
        // Extra whitespace is fine.
        let spaced = format!("  {}\n", m.expose_secret().replace(' ', "\t "));
        assert!(seed_from_mnemonic(&spaced).is_ok());
    }
    let m = mnemonic_from_seed(&SecretBytes::from_array([0; 32]));
    let words: Vec<&str> = m.words().collect();
    assert_eq!(seed_from_mnemonic(&words[..23].join(" ")).unwrap_err(), CryptoError::Bip39WrongWordCount);
    assert_eq!(seed_from_mnemonic(&format!("{} abandon", m.expose_secret())).unwrap_err(), CryptoError::Bip39WrongWordCount);
    let mut w = words.clone();
    w[3] = "notaword";
    assert_eq!(seed_from_mnemonic(&w.join(" ")).unwrap_err(), CryptoError::Bip39UnknownWord);
    let mut w = words.clone();
    w[0] = "Abandon";
    assert_eq!(seed_from_mnemonic(&w.join(" ")).unwrap_err(), CryptoError::Bip39UnknownWord);
    let mut w = words.clone();
    w[23] = if w[23] == "zoo" { "zone" } else { "zoo" };
    assert_eq!(seed_from_mnemonic(&w.join(" ")).unwrap_err(), CryptoError::Bip39BadChecksum);
}

// ------------------------------------------------------------------------------ postage

#[test]
fn postage() {
    let id = [0x42u8; 16];
    for bits in [0u8, 8, 16] {
        let n = postage_mint(&id, bits).unwrap();
        assert!(postage_verify(&id, &n, bits));
        assert!(postage_bits(&id, &n) >= u32::from(bits));
    }
    assert_eq!(postage_mint(&id, 33).unwrap_err(), CryptoError::PostageBitsOutOfRange);
    // The minted nonce is the first that qualifies: every earlier nonce falls short.
    let n = postage_mint(&id, 12).unwrap();
    let first = u64::from_be_bytes(n);
    for k in 0..first {
        assert!(postage_bits(&id, &k.to_be_bytes()) < 12);
    }
    assert!(!postage_verify(&id, &n, (postage_bits(&id, &n) + 1) as u8));
}

/// The parallel minter returns the sequential minter's nonce (the first qualifying one), for any
/// number of threads, including hits in the first block and far beyond it.
#[test]
fn postage_parallel_matches_sequential() {
    for k in 0u8..12 {
        let id = [k.wrapping_mul(29).wrapping_add(3); 16];
        for bits in [0u8, 12, 16, 18] {
            let n = postage_mint(&id, bits).unwrap();
            for threads in [1usize, 2, 3, 8] {
                assert_eq!(postage_mint_parallel(&id, bits, threads).unwrap(), n, "id {k} bits {bits} threads {threads}");
            }
        }
    }
    let id = [0x88u8; 16];
    assert_eq!(postage_mint_parallel(&id, 22, 6).unwrap(), postage_mint(&id, 22).unwrap());
    assert_eq!(postage_mint_parallel(&id, 33, 4).unwrap_err(), CryptoError::PostageBitsOutOfRange);
}

// ---------------------------------------------------------------------------------- Argon2

#[test]
fn argon2_profiles() {
    let salt = [3u8; 16];
    let a = argon2id(Argon2Profile::RequestWork, b"pw", &salt).unwrap();
    let b = argon2id(Argon2Profile::RequestWork, b"pw", &salt).unwrap();
    assert_eq!(a.expose_secret(), b.expose_secret());
    let c = argon2id(Argon2Profile::Password, b"pw", &salt).unwrap();
    assert_ne!(a.expose_secret(), c.expose_secret());
}

// ----------------------------------------------------- presence record, sealed end to end

#[test]
fn presence_seal_open_with_wire_framing() {
    use hp_wire::{NatClass, PresencePlain, PresenceSealed};
    let mut rng = TestRng::seeded(9);
    let addr_key = SecretBytes::<32>::random(&mut rng);
    let epoch = 1_770_000_000u64 / 21_600;
    let mut m = addr_key.expose_secret().to_vec();
    m.extend_from_slice(&epoch.to_be_bytes());
    let key = derive_key::<32>(&labels::PRESENCE_SEAL, &m);
    let plain = PresencePlain { timestamp: 1_770_000_000, nat_class: NatClass::FullCone, ipv4: Some(([203, 0, 113, 1], 6881)), mapped_port: None, ipv6: vec![], node_key: [7; 32], anchors: vec![], onion: None };
    let pt = plain.encode().unwrap();
    let mut sealed = [0u8; 552];
    RandomNonceAead::new(SecretBytes::from_slice(key.expose_secret()).unwrap()).seal(&mut rng, &PresenceSealed::AAD, &pt, &mut sealed).unwrap();
    let rec = PresenceSealed { nonce: sealed[..24].try_into().unwrap(), ciphertext: Box::new(sealed[24..].try_into().unwrap()) };
    let wire = rec.encode();
    assert_eq!(wire.len(), 554);
    let back = PresenceSealed::decode(&wire).unwrap();
    let mut joined = back.nonce.to_vec();
    joined.extend_from_slice(&back.ciphertext[..]);
    let mut out = [0u8; 512];
    RandomNonceAead::new(key).open(&PresenceSealed::AAD, &joined, &mut out).unwrap();
    assert_eq!(PresencePlain::decode(&out).unwrap(), plain);
}

// ------------------------------------------------------------- Hushpeer golden vectors (§9.1)

fn golden(name: &str, lines: &[(String, Vec<u8>)]) {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/hushpeer");
    let path = dir.join(format!("{name}.kat"));
    let mut text = format!("# Hushpeer derived values, generated by tests/properties.rs ({name}); fixed TestRng seeds\n\n");
    for (k, v) in lines {
        text.push_str(&format!("{k} = {}\n", v.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    }
    if std::env::var_os("HP_CRYPTO_REGEN_VECTORS").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, &text).unwrap();
    }
    let stored = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing {}; run with HP_CRYPTO_REGEN_VECTORS=1", path.display()));
    assert_eq!(stored.replace('\r', ""), text, "golden vector {name} differs");
}

#[test]
fn golden_tags_and_derivations() {
    let key = SecretBytes::from_array([0x11; 32]);
    let dev = [0x22u8; 16];
    let mut l = vec![];
    for epoch in [20_000u64, 20_001] {
        l.push((format!("tag_dev_{epoch}"), tag(&key, TagKind::Device(&dev), epoch).to_vec()));
        l.push((format!("tag_mbox_{epoch}"), tag(&key, TagKind::Mailbox, epoch).to_vec()));
        l.push((format!("tag_grp_{epoch}"), tag(&key, TagKind::Group, epoch).to_vec()));
    }
    let seed = SecretBytes::from_array([0x33; 32]);
    l.push(("invite_tag".into(), invite_tag(&seed).to_vec()));
    l.push(("reply_tag".into(), reply_tag(&seed).to_vec()));
    let derive_labels: &[Label] = &[
        labels::ROUTE_SALT, labels::PRESENCE_BLIND, labels::PRESENCE_SEAL, labels::INVITE_PSK, labels::INVITE_TAG,
        labels::INVITE_REPLY, labels::INVITE_KNOCK, labels::INVITE_DHT, labels::INVITE_ONION, labels::INVITE_BUNDLE,
        labels::INVITE_ACCESS, labels::ACCOUNT_AIK, labels::ACCOUNT_BACKUP, labels::RECOVERY_TAG, labels::RECOVERY_DHT,
        labels::SAFETY_CODE, labels::SESSION_HINT, labels::SESSION_CONTENT,
    ];
    for lb in derive_labels {
        l.push((format!("derive {}", lb.as_str()), derive_key::<32>(lb, b"hushpeer test material").expose_secret().to_vec()));
    }
    l.push(("derive64 hushpeer/v1/identity/aik".into(), derive_key::<64>(&labels::ACCOUNT_AIK, &[0x44; 32]).expose_secret().to_vec()));
    l.push(("kdf hushpeer/v1/session/setup".into(), kdf::<32>(&labels::SESSION_SETUP, b"ikm", b"info").expose_secret().to_vec()));
    l.push(("kdf_salted hushpeer/v1/session/setup".into(), kdf_salted::<32>(&labels::SESSION_SETUP, b"salt", b"ikm", b"info").expose_secret().to_vec()));
    golden("derivations", &l);
}

#[test]
fn golden_blinding_signature_postage() {
    let sk = HybridSigningKey::from_seed(SecretBytes::from_array([0x55; 64]));
    let vk = sk.verifying_key();
    let a = vk.ed25519();
    let h = BlindingFactor::derive(&SecretBytes::from_array([0x66; 32]), &[0x77; 16], &a, 81_000);
    let bsk = sk.blind_ed25519(&h);
    let sig_b = bsk.sign(b"presence item");
    let mut rng = TestRng::seeded(10);
    let hs = sk.sign(&labels::SIG_PREKEY, b"prekey record", &mut rng).unwrap();
    vk.verify(&labels::SIG_PREKEY, b"prekey record", &hs).unwrap();
    let id = [0x88u8; 16];
    let n16 = postage_mint(&id, 16).unwrap();
    let n22 = postage_mint(&id, 22).unwrap();
    golden("blinding-signature-postage", &[
        ("hybrid_vk".into(), vk.as_bytes().to_vec()),
        ("blinded_pk".into(), bsk.public_key().as_bytes().to_vec()),
        ("blinded_sig".into(), sig_b.as_bytes().to_vec()),
        ("hybrid_sig".into(), hs.as_bytes().to_vec()),
        ("postage_16".into(), n16.to_vec()),
        ("postage_22".into(), n22.to_vec()),
    ]);
}

/// M5b layouts §1, §2.2, §4: everything that a group derives. Inputs: the secret 0x11, the door key
/// 0x12, account 0x21, device 0x22, group 0x23, a chain key 0x31, a hint key 0x32, an ack root 0x33, a
/// join seed 0x34, each byte the same.
#[test]
fn golden_group() {
    use hp_crypto::group::*;
    use hp_crypto::{ack_commit, ack_tag, Ed25519SigningKey};
    let s = |b: u8| SecretBytes::from_array([b; 32]);
    let (gs, door, account, device, group) = (s(0x11), s(0x12), [0x21u8; 32], [0x22u8; 16], [0x23u8; 32]);
    let inbox = inbox_key(&gs, &account);
    let mut l: Vec<(String, Vec<u8>)> = vec![
        ("secret_id".into(), secret_id(&gs).to_vec()),
        ("inbox_key".into(), inbox.expose_secret().to_vec()),
        ("merged_secret".into(), merged_secret(&gs, &door).expose_secret().to_vec()),
        ("secret_hash".into(), secret_hash(&gs).to_vec()),
        ("door_seal_key".into(), door_seal_key(&door).expose_secret().to_vec()),
        ("device_tag_20000".into(), device_tag(&inbox, &device, 20_000).to_vec()),
        ("device_tag_20001".into(), device_tag(&inbox, &device, 20_001).to_vec()),
    ];
    for i in 0..3 {
        let (m, d) = (mbox_key(&inbox, i), door_sub(&door, i));
        l.push((format!("mbox_key_{i}"), m.expose_secret().to_vec()));
        l.push((format!("mailbox_tag_{i}_20000"), mailbox_tag(&m, 20_000).to_vec()));
        l.push((format!("door_sub_{i}"), d.expose_secret().to_vec()));
        l.push((format!("door_tag_{i}_20000"), door_tag(&d, 20_000).to_vec()));
    }
    l.push(("message_id".into(), message_id(&group, &account, &device, b"a content object").to_vec()));
    let ck = s(0x31);
    let (mk, nonce) = message_key(&ck);
    l.push(("message_key".into(), mk.expose_secret().to_vec()));
    l.push(("message_nonce".into(), nonce.to_vec()));
    l.push(("next_chain_key".into(), next_chain_key(&ck).expose_secret().to_vec()));
    l.push(("hint_0".into(), hint(&s(0x32), 0).to_vec()));
    l.push(("hint_999".into(), hint(&s(0x32), 999).to_vec()));
    // an envelope whose bytes count up from its type
    let e = envelope_name(&core::array::from_fn(|i| (0x17 + i) as u8));
    l.push(("envelope_name".into(), e.to_vec()));
    l.push(("place".into(), place(&e, &account, &device).to_be_bytes().to_vec()));
    let ack = ack_key(&s(0x33), &group, &account, &device);
    l.push(("ack_key".into(), ack.expose_secret().to_vec()));
    let ack = ack_secret(&ack, &e);
    l.push(("ack_secret".into(), ack.to_vec()));
    l.push(("ack_t".into(), ack_tag(&ack, &[0x41; 8]).to_vec()));
    l.push(("ack_commit".into(), ack_commit(&ack_tag(&ack, &[0x41; 8])).to_vec()));
    let sign = Ed25519SigningKey::from_seed(&s(0x35));
    l.push(("sign_pub".into(), sign.public_key().as_bytes().to_vec()));
    l.push(("message_sig".into(), sign_message(&sign, b"associated data", b"the rest").as_bytes().to_vec()));
    let join = join_key(&s(0x34));
    let join_hash = op_key_hash(join.verifying_key().as_bytes());
    l.push(("join_key".into(), join.verifying_key().as_bytes().to_vec()));
    l.push(("join_key_hash".into(), join_hash.to_vec()));
    // the hash of the operation's own key: 0x36, 32 times
    l.push(("op_hash".into(), op_hash(b"the fields before the key", &[0x36; 32], None).to_vec()));
    let joined = op_hash(b"the fields before the key", &[0x36; 32], Some(&join_hash));
    l.push(("op_hash_joined".into(), joined.to_vec()));
    let sig = join.sign(&labels::SIG_GROUP_JOIN, &joined, &mut TestRng::seeded(13)).unwrap();
    l.push(("join_sig".into(), sig.as_bytes().to_vec()));
    l.push(("cut_id".into(), cut_id(&[0x51; 8], &account, &device).to_vec()));
    let log = log_tag(&group, &[[1; 32], [2; 32]]);
    l.push(("log_tag".into(), log.to_vec()));
    l.push(("state_tag".into(), state_tag(&log, &[0x61; 8]).to_vec()));
    l.push(("state_hash".into(), state_hash(b"the bytes of S").to_vec()));
    // a link's key secret 0x37, 32 times, and the copy's 4 bytes
    l.push(("came_by".into(), came_by(&s(0x37), &account, &[0x71, 0x72, 0x73, 0x74]).to_vec()));
    golden("group", &l);
}

/// M4c spec §6 step 2: the AIK triple signature from fixed seeds (its key and one hedged signature
/// with a fixed `TestRng`), `KDF_OK_HQC` on fixed inputs, the two new seed derivations, and an
/// XWH key, ciphertext and shared secret from a fixed seed and `TestRng`.
#[test]
fn golden_m4c() {
    let aik = AikSigningKey::from_seeds(SecretBytes::from_array([0x41; 64]), SecretBytes::from_array([0x42; 48]));
    let pk = aik.public_key();
    let mut rng = TestRng::seeded(11);
    let sig = aik.sign(&labels::SIG_MANIFEST, b"manifest bytes", &mut rng).unwrap();
    pk.verify(&labels::SIG_MANIFEST, b"manifest bytes", &sig).unwrap();
    let ok = ratchet::kdf_ok_hqc(
        &SecretBytes::from_array([0x51; 32]),
        &SecretBytes::from_array([0x52; 32]),
        &[0x53; 2241],
        &[0x54; 4433],
        30,
    );
    let root = [0x61u8; 32];
    let xsk = XwhSecretKey::from_seed(SecretBytes::from_array([0x71; 32]));
    let xpk = xsk.public_key();
    let mut rng = TestRng::seeded(12);
    let (xct, xss) = xpk.encapsulate(&mut rng).unwrap();
    assert_eq!(xsk.decapsulate(&xct).expose_secret(), xss.expose_secret());
    golden("m4c", &[
        ("aik_pub".into(), pk.as_bytes().to_vec()),
        ("aik_sig".into(), sig.as_bytes().to_vec()),
        ("kdf_ok_hqc_e30".into(), ok.expose_secret().to_vec()),
        ("derive_aik_slh".into(), derive_key::<48>(&labels::ACCOUNT_AIK_SLH, &root).expose_secret().to_vec()),
        ("derive_xwh_seed".into(), derive_key::<64>(&labels::XWH_SEED, &root).expose_secret().to_vec()),
        ("xwh_pk".into(), xpk.as_bytes().to_vec()),
        ("xwh_ct".into(), xct.as_bytes().to_vec()),
        ("xwh_ss".into(), xss.expose_secret().to_vec()),
    ]);
}

/// M4c A2 (Rust ≡ Python): the Python reference's outputs for `golden_m4c`'s inputs, relayed by
/// orch on 2026-12-10 (inputs and outputs only; the reference's files are not read here).
#[test]
fn m4c_values_equal_the_python_reference() {
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let ok = ratchet::kdf_ok_hqc(&SecretBytes::from_array([0x51; 32]), &SecretBytes::from_array([0x52; 32]), &[0x53; 2241], &[0x54; 4433], 30);
    assert_eq!(hex(ok.expose_secret()), "f2468788160cf3bc82b99935c6dabddcdb76b5f7c2459a6ed0b556e9db67cbe1");
    let root = [0x61u8; 32];
    assert_eq!(hex(derive_key::<48>(&labels::ACCOUNT_AIK_SLH, &root).expose_secret()), "631841ea9433ffcc28bf8a175d078ee0787b3c200eab44101d0aa3ad65691876e7b9f5308c492d8a4280ecb34b155431");
    assert_eq!(hex(derive_key::<64>(&labels::XWH_SEED, &root).expose_secret()), "821ed92d7644eb5a496df87de064b837d5915ef8dfcfa9da92a9596998e694557ece619326b2bf3168b756a7accaa9cea59b84071ecb6f0d92d014e64d1387c8");
    let pk = AikSigningKey::from_seeds(SecretBytes::from_array([0x41; 64]), SecretBytes::from_array([0x42; 48])).public_key();
    let p = pk.as_bytes();
    assert_eq!(hex(&p[..16]), "db995fe25169d141cab9bbba92baa01f");
    assert_eq!(hex(&p[2000..]), "e69b1328128524330dee5ea7e432f1ff");
    assert_eq!(hex(&hash(&[&[0x02u8][..], &p[..]].concat())), "f7b61ed0cfbcf493ef2671cf5c0722af197b44187e8a4b2f4d699b947dc4e736");
}

/// `CounterAead::with_prefix` uses nonces `prefix ‖ u64_be(counter)` (M5a §7.2: `dir ‖
/// 0x000000 ‖ ctr`), the same bytes an explicit-nonce seal with that nonce gives; `new` keeps
/// the prefix `[0; 4]`.
#[test]
fn counter_aead_prefix_is_the_nonce_head() {
    use hp_crypto::{aead_seal, CounterAead, SecretBytes};
    for prefix in [[0u8; 4], [1, 0, 0, 0], [2, 0, 0, 0]] {
        let mut a = if prefix == [0; 4] { CounterAead::new(SecretBytes::from_array([9; 32])) } else { CounterAead::with_prefix(SecretBytes::from_array([9; 32]), prefix) };
        for ctr in 0u64..3 {
            let mut buf = *b"device link";
            let (c, tag) = a.seal(b"ad", &mut buf).unwrap();
            assert_eq!(c, ctr);
            let mut nonce = [0u8; 12];
            nonce[..4].copy_from_slice(&prefix);
            nonce[4..].copy_from_slice(&ctr.to_be_bytes());
            let want = aead_seal(&SecretBytes::from_array([9; 32]), &nonce, b"ad", b"device link");
            assert_eq!([&buf[..], &tag[..]].concat(), want);
            let mut back = buf;
            a.open(ctr, b"ad", &mut back, &tag).unwrap();
            assert_eq!(&back, b"device link");
        }
    }
}

#[test]
fn stream_hash_is_the_hash_of_the_parts_joined() {
    let data: Vec<u8> = (0..5000u32).map(|i| (i * 7 + 3) as u8).collect();
    for cuts in [vec![], vec![0], vec![1, 64], vec![1023, 1024, 1025], vec![2000, 4999]] {
        let mut h = hp_crypto::StreamHash::new();
        let mut at = 0;
        for c in cuts {
            h.update(&data[at..c]);
            at = c;
        }
        h.update(&data[at..]);
        assert_eq!(h.finish(), hp_crypto::hash(&data));
    }
    let mut h = hp_crypto::StreamHash::new();
    h.update(b"ab");
    assert_eq!(h.finish(), hp_crypto::hash(b"ab"), "finish does not consume");
    h.update(b"c");
    assert_eq!(h.finish(), hp_crypto::hash(b"abc"));
}

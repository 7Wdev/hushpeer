//! Known-answer tests (spec §9.2). In the crate, not in `tests/`, so they exercise the private
//! backend selection (portable on ARM, AVX2-or-portable on x86-64) exactly as production does.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::backend::{mldsa, mlkem, MLDSA65Signature, MLDSA65SigningKey, MLDSA65VerificationKey, MlKem768Ciphertext, MlKem768PrivateKey, MlKem768PublicKey};
use crate::secret::SecretBytes;

type Rec = HashMap<String, String>;

fn load(rel: &str) -> Vec<Rec> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors").join(rel);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    let mut out = Vec::new();
    let mut cur = Rec::new();
    for line in text.lines().map(|l| l.trim_end_matches('\r')) {
        if line.starts_with('#') {
            continue;
        }
        if line.is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let (k, v) = line.split_once(" = ").unwrap_or_else(|| panic!("bad line in {rel}: {line}"));
        cur.insert(k.to_string(), v.to_string());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    assert!(!out.is_empty(), "{rel} has no records");
    out
}

fn h(r: &Rec, k: &str) -> Vec<u8> {
    let s = r.get(k).unwrap_or_else(|| panic!("missing {k}"));
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn a<const N: usize>(r: &Rec, k: &str) -> [u8; N] {
    h(r, k).try_into().unwrap_or_else(|v: Vec<u8>| panic!("{k}: {} bytes, expected {N}", v.len()))
}

fn int(r: &Rec, k: &str) -> u64 {
    r[k].strip_prefix("int:").unwrap().parse().unwrap()
}

fn text<'a>(r: &'a Rec, k: &str) -> &'a str {
    r[k].strip_prefix("text:").unwrap()
}

// -------------------------------------------------------------------------------- ML-KEM-768

#[test]
fn acvp_mlkem768_keygen() {
    let v = load("acvp/mlkem768-keygen.kat");
    for r in &v {
        let mut dz = [0u8; 64];
        dz[..32].copy_from_slice(&h(r, "d"));
        dz[32..].copy_from_slice(&h(r, "z"));
        let kp = mlkem::generate_key_pair(dz);
        assert_eq!(kp.public_key().as_slice(), &h(r, "ek")[..], "tc {}", int(r, "tcId"));
        assert_eq!(kp.private_key().as_slice(), &h(r, "dk")[..], "tc {}", int(r, "tcId"));
    }
    assert_eq!(v.len(), 25);
}

#[test]
fn acvp_mlkem768_encap_decap() {
    for r in &load("acvp/mlkem768-encap.kat") {
        let (c, k) = mlkem::encapsulate(&MlKem768PublicKey::from(a::<1184>(r, "ek")), a::<32>(r, "m"));
        assert_eq!(c.as_slice(), &h(r, "c")[..], "tc {}", int(r, "tcId"));
        assert_eq!(&k[..], &h(r, "k")[..]);
    }
    let v = load("acvp/mlkem768-decap.kat");
    for r in &v {
        let k = mlkem::decapsulate(&MlKem768PrivateKey::from(a::<2400>(r, "dk")), &MlKem768Ciphertext::from(a::<1088>(r, "c")));
        assert_eq!(&k[..], &h(r, "k")[..], "tc {} ({})", int(r, "tcId"), text(r, "reason"));
    }
    assert!(v.iter().any(|r| text(r, "reason").contains("modified")), "includes implicit-rejection cases");
}

/// O2: the ACVP vectors through the incremental API (M1b §1), where the API allows. keyGen:
/// `(d, z)` → `ek`; encapsulation: `(ek, m)` → `(c, k)` through `encaps1` + `encaps2`; and
/// decapsulation of the keyGen keys through `decaps`. The ACVP decapsulation vectors give `dk`
/// without its seed, which libcrux's incremental decapsulation cannot take.
#[test]
fn acvp_mlkem768_through_the_incremental_api() {
    use crate::mlkem_incremental as inc;
    for r in &load("acvp/mlkem768-keygen.kat") {
        let mut dz = [0u8; 64];
        dz[..32].copy_from_slice(&h(r, "d"));
        dz[32..].copy_from_slice(&h(r, "z"));
        let (dk, ek_seed, hek, ek_vector) = inc::keygen(SecretBytes::from_array(dz));
        let ek = h(r, "ek");
        assert_eq!(&ek[..1152], &ek_vector[..], "tc {}", int(r, "tcId"));
        assert_eq!(&ek[1152..], &ek_seed[..]);
        assert_eq!(crate::sha3_256(&ek), hek);
        let (c, k) = mlkem::encapsulate(&MlKem768PublicKey::from(a::<1184>(r, "ek")), [int(r, "tcId") as u8; 32]);
        let mut ct1 = [0u8; 960];
        ct1.copy_from_slice(&c.as_slice()[..960]);
        let mut ct2 = [0u8; 128];
        ct2.copy_from_slice(&c.as_slice()[960..]);
        assert_eq!(inc::decaps(&dk, &ct1, &ct2).unwrap().expose_secret(), &k[..]);
    }
    for r in &load("acvp/mlkem768-encap.kat") {
        let ek = h(r, "ek");
        let mut ek_seed = [0u8; 32];
        ek_seed.copy_from_slice(&ek[1152..]);
        let mut ek_vector = [0u8; 1152];
        ek_vector.copy_from_slice(&ek[..1152]);
        let hek = crate::sha3_256(&ek);
        let (st, ct1, k) = inc::encaps1(&ek_seed, &hek, SecretBytes::from_array(a::<32>(r, "m"))).unwrap();
        let ct2 = inc::encaps2(&st, &ek_vector);
        let c = h(r, "c");
        assert_eq!(&c[..960], &ct1[..], "tc {}", int(r, "tcId"));
        assert_eq!(&c[960..], &ct2[..]);
        assert_eq!(k.expose_secret(), &h(r, "k")[..]);
    }
}

#[test]
fn acvp_mlkem768_key_checks() {
    for r in &load("acvp/mlkem768-ekcheck.kat") {
        let ok = mlkem::validate_public_key(&MlKem768PublicKey::from(a::<1184>(r, "ek")));
        assert_eq!(ok, int(r, "passed") == 1, "ek tc {}", int(r, "tcId"));
        // The public API runs the same check.
        let mut xw = [0u8; 1216];
        xw[..1184].copy_from_slice(&h(r, "ek"));
        assert_eq!(crate::XWingPublicKey::from_bytes(&xw).is_ok(), ok);
    }
    for r in &load("acvp/mlkem768-dkcheck.kat") {
        let ok = libcrux_ml_kem::mlkem768::portable::validate_private_key_only(&MlKem768PrivateKey::from(a::<2400>(r, "dk")));
        assert_eq!(ok, int(r, "passed") == 1, "dk tc {}", int(r, "tcId"));
    }
}

// --------------------------------------------------------------------------------- ML-DSA-65

#[test]
fn acvp_mldsa65_keygen() {
    for r in &load("acvp/mldsa65-keygen.kat") {
        let kp = mldsa::generate_key_pair(a::<32>(r, "seed"));
        assert_eq!(kp.verification_key.as_slice(), &h(r, "pk")[..], "tc {}", int(r, "tcId"));
        assert_eq!(kp.signing_key.as_slice(), &h(r, "sk")[..], "tc {}", int(r, "tcId"));
    }
}

#[test]
fn acvp_mldsa65_siggen() {
    let v = load("acvp/mldsa65-siggen.kat");
    let (mut ext, mut int_) = (0, 0);
    for r in &v {
        let sk = MLDSA65SigningKey::new(a::<4032>(r, "sk"));
        let msg = h(r, "message");
        let rnd = a::<32>(r, "rnd");
        let sig = if text(r, "interface") == "external" {
            ext += 1;
            mldsa::sign(&sk, &msg, &h(r, "context"), rnd).unwrap()
        } else {
            int_ += 1;
            mldsa::sign_internal(&sk, &msg, rnd).unwrap()
        };
        assert_eq!(sig.as_slice(), &h(r, "signature")[..], "tc {}", int(r, "tcId"));
    }
    assert_eq!((ext, int_), (30, 30));
}

#[test]
fn acvp_mldsa65_sigver() {
    let v = load("acvp/mldsa65-sigver.kat");
    let mut rejects = 0;
    for r in &v {
        let vk = MLDSA65VerificationKey::new(a::<1952>(r, "pk"));
        let sig = h(r, "signature");
        // Wrong-length signatures can only be rejected.
        let ok = match <[u8; 3309]>::try_from(sig.as_slice()) {
            Err(_) => false,
            Ok(s) => {
                let s = MLDSA65Signature::new(s);
                if text(r, "interface") == "external" {
                    mldsa::verify(&vk, &h(r, "message"), &h(r, "context"), &s).is_ok()
                } else {
                    mldsa::verify_internal(&vk, &h(r, "message"), &s).is_ok()
                }
            }
        };
        let want = int(r, "passed") == 1;
        rejects += usize::from(!want);
        assert_eq!(ok, want, "tc {}", int(r, "tcId"));
    }
    assert!(rejects > 0);
}

// ------------------------------------------------------------------- SLH-DSA-SHA2-128s (M4c)

type Slh = slh_dsa::Sha2_128s;

#[test]
fn acvp_slhdsa128s_keygen() {
    for r in &load("acvp/slhdsa128s-keygen.kat") {
        let sk = slh_dsa::SigningKey::<Slh>::slh_keygen_internal(&h(r, "skSeed"), &h(r, "skPrf"), &h(r, "pkSeed"));
        let vk: &slh_dsa::VerifyingKey<Slh> = sk.as_ref();
        assert_eq!(&vk.to_bytes()[..], &h(r, "pk")[..], "tc {}", int(r, "tcId"));
        assert_eq!(&sk.to_bytes()[..], &h(r, "sk")[..], "tc {}", int(r, "tcId"));
    }
}

#[test]
fn acvp_slhdsa128s_siggen() {
    let v = load("acvp/slhdsa128s-siggen.kat");
    let (mut ext, mut int_, mut hedged) = (0, 0, 0);
    for r in &v {
        let sk = slh_dsa::SigningKey::<Slh>::try_from(&h(r, "sk")[..]).expect("sk");
        let msg = h(r, "message");
        let addrnd = r.contains_key("addrnd").then(|| h(r, "addrnd"));
        hedged += usize::from(addrnd.is_some());
        let sig = if text(r, "interface") == "external" {
            ext += 1;
            sk.try_sign_with_context(&msg, &h(r, "context"), addrnd.as_deref()).expect("sign")
        } else {
            int_ += 1;
            sk.slh_sign_internal(&[&msg], addrnd.as_deref())
        };
        assert_eq!(&sig.to_bytes()[..], &h(r, "signature")[..], "tc {}", int(r, "tcId"));
    }
    assert_eq!((ext, int_, hedged), (14, 14, 14));
}

#[test]
fn acvp_slhdsa128s_sigver() {
    let v = load("acvp/slhdsa128s-sigver.kat");
    let mut rejects = 0;
    for r in &v {
        let vk = slh_dsa::VerifyingKey::<Slh>::try_from(&h(r, "pk")[..]).expect("pk");
        let ok = match slh_dsa::Signature::<Slh>::try_from(&h(r, "signature")[..]) {
            Err(_) => false,
            Ok(s) if text(r, "interface") == "external" => vk.try_verify_with_context(&h(r, "message"), &h(r, "context"), &s).is_ok(),
            Ok(s) => vk.slh_verify_internal(&[&h(r, "message")], &s).is_ok(),
        };
        let want = int(r, "passed") == 1;
        rejects += usize::from(!want);
        assert_eq!(ok, want, "tc {}", int(r, "tcId"));
    }
    assert!(rejects > 0);
}

// -------------------------------------------------------------------------------------- X-Wing

#[test]
fn xwing_draft11_appendix_c() {
    let v = load("xwing/draft11-appendix-c.kat");
    assert_eq!(v.len(), 3);
    for (i, r) in v.iter().enumerate() {
        assert_eq!(h(r, "seed"), h(r, "sk"));
        let sk = crate::XWingSecretKey::from_seed(SecretBytes::from_array(a::<32>(r, "sk")));
        let pk = sk.public_key();
        assert_eq!(&pk.as_bytes()[..], &h(r, "pk")[..], "vector {i} pk");
        let (ct, ss) = pk.encapsulate_derand(&SecretBytes::from_array(a::<64>(r, "eseed")));
        assert_eq!(&ct.as_bytes()[..], &h(r, "ct")[..], "vector {i} ct");
        assert_eq!(&ss.expose_secret()[..], &h(r, "ss")[..], "vector {i} ss");
        assert_eq!(sk.decapsulate(&ct).expose_secret(), ss.expose_secret(), "vector {i} decaps");
    }
    assert_eq!(hex(&h(&v[0], "ss")), "d2df0522128f09dd8e2c92b1e905c793d8f57a54c3da25861f10bf4ca613e384");
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ------------------------------------------------------------------------- X25519, Ed25519

#[test]
fn rfc7748_x25519() {
    use x25519_dalek::{x25519, X25519_BASEPOINT_BYTES};
    let v = load("rfc/rfc7748-x25519.kat");
    for r in v.iter().filter(|r| text(r, "kind") == "single") {
        assert_eq!(x25519(a(r, "scalar"), a(r, "u")).to_vec(), h(r, "out"));
    }
    let it = v.iter().find(|r| text(r, "kind") == "iterated").unwrap();
    let (mut k, mut u) = (X25519_BASEPOINT_BYTES, X25519_BASEPOINT_BYTES);
    for i in 1..=1000 {
        let out = x25519(k, u);
        u = k;
        k = out;
        if i == 1 {
            assert_eq!(k.to_vec(), h(it, "after_1"));
        }
    }
    assert_eq!(k.to_vec(), h(it, "after_1000"));
    let dh = v.iter().find(|r| text(r, "kind") == "dh").unwrap();
    assert_eq!(x25519(a(dh, "alice_priv"), X25519_BASEPOINT_BYTES).to_vec(), h(dh, "alice_pub"));
    assert_eq!(x25519(a(dh, "bob_priv"), X25519_BASEPOINT_BYTES).to_vec(), h(dh, "bob_pub"));
    assert_eq!(x25519(a(dh, "alice_priv"), a(dh, "bob_pub")).to_vec(), h(dh, "shared"));
    assert_eq!(x25519(a(dh, "bob_priv"), a(dh, "alice_pub")).to_vec(), h(dh, "shared"));
}

#[test]
#[ignore = "1 000 000 iterations of X25519; run with --ignored"]
fn rfc7748_x25519_million() {
    use x25519_dalek::{x25519, X25519_BASEPOINT_BYTES};
    let v = load("rfc/rfc7748-x25519.kat");
    let it = v.iter().find(|r| text(r, "kind") == "iterated").unwrap();
    let (mut k, mut u) = (X25519_BASEPOINT_BYTES, X25519_BASEPOINT_BYTES);
    for _ in 0..1_000_000 {
        let out = x25519(k, u);
        u = k;
        k = out;
    }
    assert_eq!(k.to_vec(), h(it, "after_1000000"));
}

#[test]
fn rfc8032_ed25519() {
    use ed25519_dalek::{Signer, SigningKey};
    let v = load("rfc/rfc8032-ed25519.kat");
    assert_eq!(v.len(), 5);
    for r in &v {
        let sk = SigningKey::from_bytes(&a(r, "secret"));
        assert_eq!(sk.verifying_key().as_bytes().to_vec(), h(r, "public"), "TEST {}", text(r, "test"));
        let msg = h(r, "message");
        let sig = sk.sign(&msg).to_bytes();
        assert_eq!(sig.to_vec(), h(r, "signature"), "TEST {}", text(r, "test"));
        // And through the public verification API.
        let pk = crate::Ed25519PublicKey::from_bytes(a(r, "public"));
        pk.verify_strict(&msg, &crate::Ed25519Signature::from_bytes(sig)).unwrap();
        let mut bad = sig;
        bad[0] ^= 1;
        assert!(pk.verify_strict(&msg, &crate::Ed25519Signature::from_bytes(bad)).is_err());
    }
}

// --------------------------------------------------------------------------- HKDF, AEAD, Argon2

#[test]
fn rfc5869_hkdf_sha256() {
    for r in &load("rfc/rfc5869-hkdf-sha256.kat") {
        let salt = h(r, "salt");
        let mut okm = vec![0u8; int(r, "len") as usize];
        crate::hazmat_for_tests::hkdf_raw(if salt.is_empty() { None } else { Some(&salt) }, &h(r, "ikm"), &h(r, "info"), &mut okm);
        assert_eq!(okm, h(r, "okm"), "case {}", int(r, "case"));
    }
}

#[test]
fn rfc8439_chacha20poly1305() {
    use chacha20poly1305::aead::{AeadInOut, KeyInit};
    use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
    let v = load("rfc/rfc8439-chacha20poly1305.kat");
    for r in &v {
        let c = ChaCha20Poly1305::new(&Key::from(a::<32>(r, "key")));
        let mut buf = h(r, "plaintext");
        let tag = c.encrypt_inout_detached(&Nonce::from(a::<12>(r, "nonce")), &h(r, "aad"), buf.as_mut_slice().into()).unwrap();
        assert_eq!(buf, h(r, "ciphertext"), "{}", text(r, "case"));
        assert_eq!(tag.to_vec(), h(r, "tag"), "{}", text(r, "case"));
    }
    // Appendix A.5's nonce is 00000000 ‖ 0102030405060708: our counter-nonce format with
    // counter 0x0102030405060708, so it also opens through the public API.
    let r = v.iter().find(|r| text(r, "case") == "A.5").unwrap();
    assert_eq!(&h(r, "nonce")[..4], &[0, 0, 0, 0]);
    let ctr = u64::from_be_bytes(h(r, "nonce")[4..].try_into().unwrap());
    let aead = crate::CounterAead::new(SecretBytes::from_array(a(r, "key")));
    let mut buf = h(r, "ciphertext");
    aead.open(ctr, &h(r, "aad"), &mut buf, &a(r, "tag")).unwrap();
    assert_eq!(buf, h(r, "plaintext"));
}

#[test]
fn xchacha20poly1305_draft03() {
    let r = &load("rfc/xchacha20poly1305.kat")[0];
    let pt = h(r, "plaintext");
    let mut out = vec![0u8; pt.len() + 40];
    crate::hazmat_for_tests::xchacha_seal_with_nonce(SecretBytes::from_array(a(r, "key")), &a(r, "nonce"), &h(r, "aad"), &pt, &mut out).unwrap();
    assert_eq!(&out[24..24 + pt.len()], &h(r, "ciphertext")[..]);
    assert_eq!(&out[24 + pt.len()..], &h(r, "tag")[..]);
    let mut back = vec![0u8; pt.len()];
    crate::RandomNonceAead::new(SecretBytes::from_array(a(r, "key"))).open(&h(r, "aad"), &out, &mut back).unwrap();
    assert_eq!(back, pt);
}

#[test]
fn rfc9106_argon2id() {
    let r = &load("rfc/rfc9106-argon2id.kat")[0];
    let mut out = [0u8; 32];
    crate::hazmat_for_tests::argon2id_raw(
        int(r, "memory_kib") as u32,
        int(r, "passes") as u32,
        int(r, "lanes") as u32,
        Some(&h(r, "secret")),
        &h(r, "ad"),
        &h(r, "password"),
        &h(r, "salt"),
        &mut out,
    )
    .unwrap();
    assert_eq!(out.to_vec(), h(r, "tag"));
}

// ------------------------------------------------------------------------------ BLAKE3, BIP-39

#[test]
fn blake3_official() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/blake3/blake3.kat");
    let header = std::fs::read_to_string(path).unwrap();
    let field = |name: &str| -> Vec<u8> {
        let l = header.lines().find(|l| l.starts_with(&format!("# {name} = "))).unwrap();
        let s = l.split(" = ").nth(1).unwrap().trim();
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    };
    let key: [u8; 32] = field("key").try_into().unwrap();
    let ctx = String::from_utf8(field("context")).unwrap();
    for r in &load("blake3/blake3.kat") {
        let n = int(r, "input_len") as usize;
        let input: Vec<u8> = (0..n).map(|i| (i % 251) as u8).collect();
        let xof = |mut hs: blake3::Hasher, want: Vec<u8>| {
            hs.update(&input);
            let mut out = vec![0u8; want.len()];
            hs.finalize_xof().fill(&mut out);
            assert_eq!(out, want, "len {n}");
        };
        xof(blake3::Hasher::new(), h(r, "hash"));
        xof(blake3::Hasher::new_keyed(&key), h(r, "keyed_hash"));
        xof(blake3::Hasher::new_derive_key(&ctx), h(r, "derive_key"));
        // Our wrappers return the first 32 bytes.
        assert_eq!(crate::hash(&input).to_vec(), h(r, "hash")[..32].to_vec());
        assert_eq!(crate::keyed_hash(&SecretBytes::from_array(key), &input).to_vec(), h(r, "keyed_hash")[..32].to_vec());
    }
}

#[test]
fn trezor_bip39_24_words() {
    let v = load("bip39/trezor-24word.kat");
    assert!(v.len() >= 6);
    for r in &v {
        let seed = SecretBytes::from_array(a::<32>(r, "entropy"));
        let m = crate::mnemonic_from_seed(&seed);
        assert_eq!(m.expose_secret(), text(r, "mnemonic"));
        let back = crate::seed_from_mnemonic(text(r, "mnemonic")).unwrap();
        assert_eq!(back.expose_secret(), seed.expose_secret());
    }
}

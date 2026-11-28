//! Raw primitive calls for `hp-bench` only (feature `bench`). Not an API: it times operations
//! the wrappers deliberately hide, through the same backend selection the wrappers use.
//!
//! Nothing here returns secret material. Secret keys and DH outputs stay inside the opaque types
//! and are consumed with `black_box`; callers only pass in seeds and messages.

use std::hint::black_box;

use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use ed25519_dalek::{Signer as _, SigningKey};
use rand_core::CryptoRng;
use x25519_dalek::{PublicKey, StaticSecret};

use crate::backend::{mldsa, mlkem, MLDSA65Signature, MLDSA65SigningKey, MLDSA65VerificationKey, MlKem768Ciphertext, MlKem768PrivateKey, MlKem768PublicKey};
use crate::labels;
use crate::xwing::XWingKeyPair;

/// ML-KEM-768 with a fixed key pair.
#[doc(hidden)]
pub struct MlKem {
    pk: MlKem768PublicKey,
    sk: MlKem768PrivateKey,
    ct: MlKem768Ciphertext,
}

impl MlKem {
    #[doc(hidden)]
    pub fn new(seed: [u8; 64], m: [u8; 32]) -> Self {
        let kp = mlkem::generate_key_pair(seed);
        let (ct, _) = mlkem::encapsulate(kp.public_key(), m);
        let pk = MlKem768PublicKey::from(*kp.public_key().as_slice());
        let sk = MlKem768PrivateKey::from(*kp.private_key().as_slice());
        Self { pk, sk, ct }
    }
    #[doc(hidden)]
    pub fn keygen(seed: [u8; 64]) {
        black_box(mlkem::generate_key_pair(black_box(seed)));
    }
    #[doc(hidden)]
    pub fn encaps(&self, m: [u8; 32]) {
        black_box(mlkem::encapsulate(&self.pk, black_box(m)));
    }
    #[doc(hidden)]
    pub fn decaps(&self) {
        black_box(mlkem::decapsulate(&self.sk, black_box(&self.ct)));
    }
}

/// ML-DSA-65 with a fixed key pair.
#[doc(hidden)]
pub struct MlDsa {
    sk: MLDSA65SigningKey,
    vk: MLDSA65VerificationKey,
    sig: MLDSA65Signature,
}

impl MlDsa {
    #[doc(hidden)]
    pub fn new(seed: [u8; 32]) -> Self {
        let kp = mldsa::generate_key_pair(seed);
        let (sk, vk): (MLDSA65SigningKey, MLDSA65VerificationKey) = (kp.signing_key, kp.verification_key);
        let sig = match mldsa::sign(&sk, &[7u8; 64], b"", [1; 32]) {
            Ok(s) => s,
            Err(_) => MLDSA65Signature::new([0; 3309]),
        };
        Self { sk, vk, sig }
    }
    #[doc(hidden)]
    pub fn keygen(seed: [u8; 32]) {
        black_box(mldsa::generate_key_pair(black_box(seed)));
    }
    #[doc(hidden)]
    pub fn sign(&self, msg: &[u8], rnd: [u8; 32]) {
        let _ = black_box(mldsa::sign(&self.sk, black_box(msg), b"", rnd));
    }
    /// Verifies the 64-byte message `[7; 64]` signed in `new`.
    #[doc(hidden)]
    pub fn verify(&self) -> bool {
        black_box(mldsa::verify(&self.vk, black_box(&[7u8; 64]), b"", &self.sig)).is_ok()
    }
}

/// An X25519 key whose secret never leaves this type.
#[doc(hidden)]
pub struct X25519 {
    secret: StaticSecret,
    public: [u8; 32],
}

impl X25519 {
    #[doc(hidden)]
    pub fn new(seed: [u8; 32]) -> Self {
        let secret = StaticSecret::from(seed);
        let public = PublicKey::from(&secret).to_bytes();
        Self { secret, public }
    }
    #[doc(hidden)]
    pub fn public(&self) -> [u8; 32] {
        self.public
    }
    /// One DH; the shared secret is consumed, not returned.
    #[doc(hidden)]
    pub fn dh(&self, peer: [u8; 32]) {
        black_box(self.secret.diffie_hellman(&PublicKey::from(black_box(peer))));
    }
}

/// Ed25519 with a fixed key.
#[doc(hidden)]
pub struct Ed {
    sk: SigningKey,
    sig: ed25519_dalek::Signature,
}

impl Ed {
    #[doc(hidden)]
    pub fn new(seed: [u8; 32]) -> Self {
        let sk = SigningKey::from_bytes(&seed);
        let sig = sk.sign(&[7u8; 64]);
        Self { sk, sig }
    }
    #[doc(hidden)]
    pub fn sign(&self, msg: &[u8]) {
        black_box(self.sk.sign(black_box(msg)));
    }
    #[doc(hidden)]
    pub fn verify(&self) -> bool {
        self.sk.verifying_key().verify_strict(black_box(&[7u8; 64]), &self.sig).is_ok()
    }
}

/// ChaCha20-Poly1305 seal of `buf` in place under a key the caller chose for the benchmark.
#[doc(hidden)]
pub fn chacha_seal(key: &[u8; 32], n: u64, buf: &mut [u8]) {
    let c = ChaCha20Poly1305::new(&Key::from(*key));
    let mut nb = [0u8; 12];
    nb[4..].copy_from_slice(&n.to_be_bytes());
    let _ = black_box(c.encrypt_inout_detached(&Nonce::from(nb), b"", buf.into()));
}

/// The HLink exchange of HLD §7.1, both sides, primitives only (M0 approval Q6): 2 ephemeral
/// X25519 keygens, 6 DH (`ee`, `es`, `se` on each side), 1 X-Wing keygen + encaps + decaps,
/// 8 HKDF calls, 4 ChaCha20-Poly1305 seal/open of 32 B static keys. Static keys come from fixed
/// seeds. Every intermediate secret stays in this function.
#[doc(hidden)]
pub fn hlink_handshake<R: CryptoRng + ?Sized>(rng: &mut R) {
    let s_i = StaticSecret::from([0x11; 32]);
    let s_r = StaticSecret::from([0x22; 32]);
    let s_i_pub = PublicKey::from(&s_i);
    let s_r_pub = PublicKey::from(&s_r);
    let mut seed = [0u8; 32];
    rng.fill_bytes(&mut seed);
    let e_i = StaticSecret::from(seed);
    let e_i_pub = PublicKey::from(&e_i);
    let xw = XWingKeyPair::generate(rng);
    // responder
    rng.fill_bytes(&mut seed);
    let e_r = StaticSecret::from(seed);
    let e_r_pub = PublicKey::from(&e_r);
    let ee_r = e_r.diffie_hellman(&e_i_pub);
    let (ct, ss_r) = xw.public.encapsulate(rng);
    let es_r = s_r.diffie_hellman(&e_i_pub);
    let se_r = e_r.diffie_hellman(&s_i_pub);
    // initiator
    let ee_i = e_i.diffie_hellman(&e_r_pub);
    let ss_i = xw.secret.decapsulate(&ct);
    let es_i = e_i.diffie_hellman(&s_r_pub);
    let se_i = s_i.diffie_hellman(&e_r_pub);
    let mut ck = crate::secret::SecretBytes::<32>::zero();
    for ikm in [ee_r.as_bytes(), ss_r.expose_secret(), es_r.as_bytes(), se_r.as_bytes(), ee_i.as_bytes(), ss_i.expose_secret(), es_i.as_bytes(), se_i.as_bytes()] {
        ck = crate::kdf::kdf::<32>(&labels::SESSION_SETUP, ikm, ck.expose_secret());
    }
    let c = ChaCha20Poly1305::new(&Key::from(*ck.expose_secret()));
    for n in 0..2u8 {
        let nonce = Nonce::from([n; 12]);
        let mut s = s_r_pub.to_bytes();
        if let Ok(tag) = c.encrypt_inout_detached(&nonce, b"", s.as_mut_slice().into()) {
            let _ = black_box(c.decrypt_inout_detached(&nonce, b"", s.as_mut_slice().into(), &tag));
        }
    }
}

//! Invites (D11; M1a spec §6): the seven derivations, the invite bundle, the contact request's
//! work puzzle and postage. Pure functions; persistence is in `account.rs`.

use hp_crypto::labels::{INVITE_BUNDLE, INVITE_DHT, INVITE_KNOCK, INVITE_ONION, INVITE_PSK, INVITE_PUNCH, INVITE_REPLY, INVITE_TAG, REQUEST_PUZZLE};
use hp_crypto::{argon2id, derive_key, postage_mint_parallel, postage_verify, AikPublicKey, Argon2Profile, Ed25519PublicKey, RandomNonceAead, SecretBytes, XWingPublicKey, XwhPublicKey};
use hp_wire::consts::{AEAD_TAG_LEN, INVITE_BUNDLE_LEN, POSTAGE_BITS_MSG, REQUEST_WORK_POSTAGE_BITS, XNONCE_LEN};
use hp_wire::{ContactRequest, InviteBundle, InviteBundleSealed, InviteKind};
use rand_core::CryptoRng;

use crate::error::{IdentityError, Result};
use crate::keys::account_id_of;

fn first8(k: &SecretBytes<32>) -> [u8; 8] {
    let mut t = [0u8; 8];
    t.copy_from_slice(&k.expose_secret()[..8]);
    t
}

/// The seven values of HLD §5.3, derived from `invite_seed` (M1a §6.1), and the punch key of
/// M4 §15.28.
pub struct InviteSecrets {
    pub psk: SecretBytes<32>,
    pub invite_tag: [u8; 8],
    pub reply_tag: [u8; 8],
    pub knock: [u8; 20],
    pub dht_public: Ed25519PublicKey,
    pub onion_public: Ed25519PublicKey,
    pub bundle_key: SecretBytes<32>,
    /// Seals a single-use invite's `InvitePunch` (M4 §15.28).
    pub punch_key: SecretBytes<32>,
}

impl InviteSecrets {
    pub fn derive(seed: &SecretBytes<32>) -> Self {
        let s = seed.expose_secret();
        let knock: SecretBytes<20> = derive_key(&INVITE_KNOCK, s);
        Self {
            psk: derive_key(&INVITE_PSK, s),
            invite_tag: first8(&derive_key(&INVITE_TAG, s)),
            reply_tag: first8(&derive_key(&INVITE_REPLY, s)),
            knock: *knock.expose_secret(),
            dht_public: Ed25519PublicKey::from_seed(&derive_key(&INVITE_DHT, s)),
            onion_public: Ed25519PublicKey::from_seed(&derive_key(&INVITE_ONION, s)),
            bundle_key: derive_key(&INVITE_BUNDLE, s),
            punch_key: derive_key(&INVITE_PUNCH, s),
        }
    }
}

/// The signing half of `invite_dht_key` (M4 §6.2); `InviteSecrets::dht_public` is its public key.
pub fn dht_signer(seed: &SecretBytes<32>) -> hp_crypto::Ed25519SigningKey {
    hp_crypto::Ed25519SigningKey::from_seed(&derive_key(&INVITE_DHT, seed.expose_secret()))
}

fn copy(k: &SecretBytes<32>) -> SecretBytes<32> {
    SecretBytes::from_array(*k.expose_secret())
}

/// Seals a bundle under `bundle_key` (M1a §6.3).
pub fn seal_bundle(bundle: &InviteBundle, bundle_key: &SecretBytes<32>, rng: &mut dyn CryptoRng) -> Result<Vec<u8>> {
    let plain = bundle.encode()?;
    let mut out = vec![0u8; XNONCE_LEN + INVITE_BUNDLE_LEN + AEAD_TAG_LEN];
    RandomNonceAead::new(copy(bundle_key))
        .seal(rng, &InviteBundleSealed::AAD, &plain, &mut out)
        .map_err(|_| IdentityError::Corrupt("bundle seal"))?;
    let mut nonce = [0u8; XNONCE_LEN];
    nonce.copy_from_slice(&out[..XNONCE_LEN]);
    let mut ciphertext = Box::new([0u8; INVITE_BUNDLE_LEN + AEAD_TAG_LEN]);
    ciphertext.copy_from_slice(&out[XNONCE_LEN..]);
    Ok(InviteBundleSealed { nonce, ciphertext }.encode())
}

/// An opened, validated bundle and its hash (bound by M1b's setup transcript).
pub struct OpenedBundle {
    pub bundle: InviteBundle,
    pub bundle_hash: [u8; 32],
}

/// Opens and validates a sealed bundle against the link it came from (M1a §6.3).
pub fn open_bundle(sealed: &[u8], link_kind: InviteKind, link_account_id: &[u8; 32], link_expiry_min: u32, bundle_key: &SecretBytes<32>, now_ms: u64) -> Result<OpenedBundle> {
    let s = InviteBundleSealed::decode(sealed)?;
    let mut buf = Vec::with_capacity(XNONCE_LEN + INVITE_BUNDLE_LEN + AEAD_TAG_LEN);
    buf.extend_from_slice(&s.nonce);
    buf.extend_from_slice(&s.ciphertext[..]);
    let mut plain = vec![0u8; INVITE_BUNDLE_LEN];
    RandomNonceAead::new(copy(bundle_key))
        .open(&InviteBundleSealed::AAD, &buf, &mut plain)
        .map_err(|_| IdentityError::Corrupt("bundle seal"))?;
    let bundle = InviteBundle::decode(&plain)?;
    if bundle.kind != link_kind || &bundle.account_id != link_account_id || account_id_of(&bundle.aik_pub) != bundle.account_id {
        return Err(IdentityError::WrongAccountId);
    }
    AikPublicKey::from_bytes(&bundle.aik_pub).map_err(|_| IdentityError::BadKey)?;
    XWingPublicKey::from_bytes(&bundle.dik_pub).map_err(|_| IdentityError::BadKey)?;
    // XWH: the ML-KEM modulus check and Hushpeer's HQC padding rule (M4c §2 item 1)
    XwhPublicKey::from_bytes(&bundle.prekey_pub).map_err(|_| IdentityError::BadKey)?;
    if link_kind == InviteKind::SingleUse && now_ms / 60_000 >= u64::from(link_expiry_min) {
        return Err(IdentityError::InviteNotOpen);
    }
    Ok(OpenedBundle { bundle_hash: hp_crypto::hash(&plain), bundle })
}

/// Leading zero bits, most significant bit of byte 0 first (as postage).
fn leading_zero_bits(b: &[u8]) -> u32 {
    let mut n = 0;
    for &x in b {
        if x == 0 {
            n += 8;
        } else {
            return n + x.leading_zeros();
        }
    }
    n
}

/// One evaluation of the work puzzle (M1a §6.4): Argon2id `RequestWork` over `c ‖ u64_be(n)`, salt `c[0..16]`.
pub fn puzzle_eval(c: &SecretBytes<32>, n: u64) -> Result<u32> {
    let mut pw = [0u8; 40];
    pw[..32].copy_from_slice(c.expose_secret());
    pw[32..].copy_from_slice(&n.to_be_bytes());
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&c.expose_secret()[..16]);
    let out = argon2id(Argon2Profile::RequestWork, &pw, &salt).map_err(|_| IdentityError::Corrupt("argon2"))?;
    Ok(leading_zero_bits(out.expose_secret()))
}

/// `c = derive_key::<32>(REQUEST_PUZZLE, core)`.
pub fn puzzle_challenge(core: &[u8]) -> SecretBytes<32> {
    derive_key(&REQUEST_PUZZLE, core)
}

/// Finds the first nonce valid at level `w`; returns it and the number of evaluations.
pub fn puzzle_mint(core: &[u8], w: u8) -> Result<(u64, u64)> {
    let c = puzzle_challenge(core);
    let mut n = 0u64;
    loop {
        if puzzle_eval(&c, n)? >= u32::from(w) {
            return Ok((n, n + 1));
        }
        n += 1;
    }
}

/// One evaluation.
pub fn puzzle_verify(core: &[u8], w: u8, nonce: u64) -> Result<bool> {
    Ok(puzzle_eval(&puzzle_challenge(core), nonce)? >= u32::from(w))
}

/// Postage bits a request needs (M1a §6.4).
pub fn postage_bits_for(kind: InviteKind) -> u8 {
    match kind {
        InviteKind::SingleUse => POSTAGE_BITS_MSG,
        InviteKind::Reusable => REQUEST_WORK_POSTAGE_BITS,
    }
}

/// Builds a request around `setup`: work (reusable) then postage. Returns the encoding and the
/// number of puzzle evaluations spent.
pub fn build_request(kind: InviteKind, invite_tag: [u8; 8], work_level: u8, setup: Vec<u8>) -> Result<(Vec<u8>, u64)> {
    build_request_on(kind, invite_tag, work_level, setup, 1)
}

/// `build_request` with the postage minted on up to `threads` threads (M4 §15.15): the same
/// request, since the parallel search returns the smallest nonce, as the sequential one does.
pub fn build_request_on(kind: InviteKind, invite_tag: [u8; 8], work_level: u8, setup: Vec<u8>, threads: usize) -> Result<(Vec<u8>, u64)> {
    let mut r = ContactRequest { kind, invite_tag, work_level, work_nonce: 0, postage_nonce: 0, setup };
    let mut evals = 0;
    if kind == InviteKind::Reusable {
        let (n, e) = puzzle_mint(&r.puzzle_core()?, work_level)?;
        r.work_nonce = n;
        evals = e;
    }
    let id = r.request_id()?;
    let p = postage_mint_parallel(&id, postage_bits_for(kind), threads).map_err(|_| IdentityError::Corrupt("postage"))?;
    r.postage_nonce = u64::from_be_bytes(p);
    Ok((r.encode()?, evals))
}

/// The postage check of §6.5 step 2.
pub fn check_postage(r: &ContactRequest) -> Result<bool> {
    let id = r.request_id()?;
    Ok(postage_verify(&id, &r.postage_nonce.to_be_bytes(), postage_bits_for(r.kind)))
}

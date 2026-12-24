//! The node identity pair (M3 spec §2.3, V1): an Ed25519 key, used as the TLS raw public key, and
//! an X25519 key (HLink, M6), generated and rotated together. Never linked to the account.

use std::sync::Arc;

use hp_crypto::{derive_key, hash, labels, SecretBytes, X25519Secret};
use rand_core::CryptoRng;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use zeroize::Zeroizing;

/// RFC 8410 PKCS#8 v1 prefix of an Ed25519 private key (the 32-byte seed follows).
const PKCS8_ED25519: [u8; 16] = [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
/// SubjectPublicKeyInfo prefix of an Ed25519 public key (the 32-byte key follows).
pub const SPKI_ED25519: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// The 32-byte Ed25519 public key of a node (`NodeId`).
pub type NodeId = [u8; 32];

/// `hex(BLAKE3(ed_pk)[0..8])`: the mDNS instance name (M3 spec §3.1).
pub fn instance_name(ed_pk: &NodeId) -> String {
    hash(ed_pk)[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// The Ed25519 public key from a raw-public-key "certificate" (an SPKI), if it is one.
pub fn node_id_from_spki(spki: &[u8]) -> Option<NodeId> {
    if spki.len() != 44 || spki[..12] != SPKI_ED25519 {
        return None;
    }
    let mut k = [0u8; 32];
    k.copy_from_slice(&spki[12..]);
    Some(k)
}

/// The node id of [`NodeIdentity::from_seed`].
pub fn node_id_of(seed: &SecretBytes<32>) -> Result<NodeId, IdentityError> {
    NodeIdentity::from_seed(0, 0, &crate::tls::provider(), seed).map(|i| i.ed_pk)
}

/// One generation of the node identity. Secret; not `Clone`, not `Debug` beyond the name.
pub struct NodeIdentity {
    pub generation: u32,
    pub created_ms: u64,
    ed_pk: NodeId,
    certified: Arc<CertifiedKey>,
    x: X25519Secret,
}

impl core::fmt::Debug for NodeIdentity {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "NodeIdentity(generation {}, {})", self.generation, self.instance())
    }
}

#[derive(Debug)]
pub struct IdentityError;

impl NodeIdentity {
    /// A fresh pair from independent randomness.
    pub fn generate(generation: u32, created_ms: u64, provider: &rustls::crypto::CryptoProvider, rng: &mut dyn CryptoRng) -> Result<Self, IdentityError> {
        let r_ed = SecretBytes::<32>::random(rng);
        let r_x = SecretBytes::<32>::random(rng);
        Self::from_secrets(generation, created_ms, provider, &r_ed, &r_x)
    }

    /// The pair of `seed`, the same every time: a device that restarted during a device link's
    /// history copy is found again by the new device, which knows the seed too (M5a §2.7).
    pub fn from_seed(generation: u32, created_ms: u64, provider: &rustls::crypto::CryptoProvider, seed: &SecretBytes<32>) -> Result<Self, IdentityError> {
        Self::from_secrets(generation, created_ms, provider, seed, seed)
    }

    fn from_secrets(generation: u32, created_ms: u64, provider: &rustls::crypto::CryptoProvider, r_ed: &SecretBytes<32>, r_x: &SecretBytes<32>) -> Result<Self, IdentityError> {
        let seed_ed = derive_key::<32>(&labels::LINK_NODE_ED, r_ed.expose_secret());
        let seed_x = derive_key::<32>(&labels::LINK_NODE_X, r_x.expose_secret());
        let mut der = Zeroizing::new(Vec::with_capacity(48));
        der.extend_from_slice(&PKCS8_ED25519);
        der.extend_from_slice(seed_ed.expose_secret());
        let key = provider
            .key_provider
            .load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der.to_vec())))
            .map_err(|_| IdentityError)?;
        let spki = key.public_key().ok_or(IdentityError)?.to_vec();
        let ed_pk = node_id_from_spki(&spki).ok_or(IdentityError)?;
        let certified = Arc::new(CertifiedKey::new(vec![CertificateDer::from(spki)], key));
        Ok(Self { generation, created_ms, ed_pk, certified, x: X25519Secret::from_seed(seed_x) })
    }

    pub fn node_id(&self) -> &NodeId {
        &self.ed_pk
    }

    pub fn instance(&self) -> String {
        instance_name(&self.ed_pk)
    }

    pub fn certified(&self) -> Arc<CertifiedKey> {
        self.certified.clone()
    }

    /// The X25519 half (HLink, M6).
    pub fn x25519_public(&self) -> [u8; 32] {
        self.x.public()
    }
}

//! The session layer's half of contact-request processing (M1a §6.5 step 4; M1b §3.4): opens an
//! invite-mode setup message and produces the acknowledgement. Replaces the M1a test stub.

use hp_crypto::{SecretBytes, XWingPublicKey, XWingSecretKey, XwhPublicKey, XwhSecretKey};
use hp_identity::account::{OpenedSetup, SetupKeys, SetupOpener};
use hp_wire::session::{DeviceMessage, DmBody};
use rand_core::CryptoRng;

use crate::error::NoTrace;
use crate::setup::{self, SetupKeysB};
use crate::state;

struct Keys<'a> {
    k: &'a SetupKeys<'a>,
}

impl SetupKeysB for Keys<'_> {
    fn prekey(&self, id: u32) -> Option<(XwhSecretKey, XwhPublicKey)> {
        let (_, s) = self.k.prekeys.iter().find(|(i, _)| *i == id)?;
        let s = XwhSecretKey::from_seed(SecretBytes::from_array(*s.expose_seed()));
        let p = s.public_key();
        Some((s, p))
    }
    fn dik(&self) -> &XWingSecretKey {
        self.k.dik
    }
    fn initiator_dik(&self, _: &[u8; 32], _: &[u8; 16]) -> Option<XWingPublicKey> {
        None
    }
    fn own_account(&self) -> [u8; 32] {
        [0u8; 32]
    }
    fn own_device(&self) -> [u8; 16] {
        [0u8; 16]
    }
}

/// Opens invite-mode setups with the session layer's own randomness and clock.
pub struct InviteOpener<'r> {
    pub now_ms: u64,
    pub rng: &'r mut dyn CryptoRng,
}

impl SetupOpener for InviteOpener<'_> {
    fn open(&mut self, setup_bytes: &[u8], keys: &SetupKeys<'_>) -> Option<OpenedSetup> {
        let o = setup::respond(setup_bytes, &Keys { k: keys }, Some(keys.psk), self.now_ms, self.rng, &mut NoTrace).ok()?;
        let body = o.body?;
        let reintro_secret = hp_identity::beacon::reintro_secret(&o.setup_secret, &o.session.session_ad);
        let mut s = o.session;
        let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode().ok()?;
        let ack = s.encrypt(&dm, self.now_ms, self.rng, &mut NoTrace).ok()?;
        Some(OpenedSetup { device_id: o.initiator_device, dik_pub: o.initiator_dik, body, session_state: state::encode(&s), ack: ack.to_vec(), session_id: s.id, setup_id: s.setup_id, reintro_secret })
    }
}

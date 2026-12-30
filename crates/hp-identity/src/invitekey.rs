//! The key in each copy of the user's link (M5c §3.1). Whenever the user shares the link, the app
//! writes a word of 16 B into it that only their own devices can make. They read from the word itself
//! which copy it is, without any list; for everybody else it's random.
//!
//! `word = (plain ^ mask) ‖ tag`, where `plain` is 2 bits for the kind and 30 bits drawn at random,
//! `tag = keyed_hash(derive_key(INVITE_KEY_TAG, secret), plain)[..12]` and
//! `mask = keyed_hash(derive_key(INVITE_KEY_MASK, secret), tag)[..4]`. The nonce is made from the
//! content, so nothing has to be counted: a device that was restored doesn't know how far it had
//! counted. Nobody guesses 96 bits, and a try costs a whole contact request.
//!
//! **The secret is drawn with the link and never follows from its seed,** which everybody with the
//! link has.

use std::fmt;

use hp_crypto::labels::{INVITE_KEY_LISTEN, INVITE_KEY_MASK, INVITE_KEY_TAG};
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_wire::consts::{INVITE_KEY_LEN, INVITE_KEY_TAG_LEN, KEY_TAGS, TAG_LEN};
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::door::Way;

const PLAIN_LEN: usize = INVITE_KEY_LEN - INVITE_KEY_TAG_LEN;
const NUMBER_BITS: u32 = 30;

/// For whom a copy is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteKeyKind {
    /// Sent to somebody, or shown to somebody who stands beside the user.
    Given,
    /// Printed, saved as a picture, or copied for a profile.
    Public,
}

/// What a real key says. `Debug` doesn't show the number.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct InviteKey {
    pub kind: InviteKeyKind,
    /// 30 bits.
    number: u32,
}

impl fmt::Debug for InviteKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "InviteKey({:?})", self.kind)
    }
}

impl InviteKey {
    /// A new copy. `known` says whether this device knows a way already, of this link or of one before
    /// it: then it draws again, or a new copy could be born dead (orch). What the device doesn't know
    /// can still be hit: that any two of 1 000 copies are alike has a chance of 0.05 %.
    pub fn draw(kind: InviteKeyKind, known: impl Fn(Way) -> bool, rng: &mut dyn CryptoRng) -> Self {
        loop {
            let mut b = [0u8; 4];
            rng.fill_bytes(&mut b);
            let key = Self { kind, number: u32::from_be_bytes(b) >> (32 - NUMBER_BITS) };
            if !known(key.way()) {
                return key;
            }
        }
    }

    pub fn number(&self) -> u32 {
        self.number
    }

    /// The way in that this copy is.
    pub fn way(&self) -> Way {
        match self.kind {
            InviteKeyKind::Given => Way::Given(self.number),
            InviteKeyKind::Public => Way::Public(self.number),
        }
    }

    /// The tag to which whoever has this copy writes: one of [`listen_tags`], by the number's lowest
    /// bits.
    pub fn tag(&self, secret: &SecretBytes<32>) -> [u8; TAG_LEN] {
        listen_tag(secret, (self.number % u32::from(KEY_TAGS)) as u8)
    }

    /// The word for the link.
    pub fn word(&self, secret: &SecretBytes<32>) -> [u8; INVITE_KEY_LEN] {
        let kind: u32 = match self.kind {
            InviteKeyKind::Given => 0,
            InviteKeyKind::Public => 1,
        };
        let plain = (kind << NUMBER_BITS | self.number).to_be_bytes();
        let tag = tag(secret, &plain);
        let mut out = [0u8; INVITE_KEY_LEN];
        let (p, t) = out.split_at_mut(PLAIN_LEN);
        p.copy_from_slice(&masked(secret, &tag, plain));
        t.copy_from_slice(&tag);
        out
    }

    /// Reads a word. `None` for whatever this link's owner never made; the same work for all of them,
    /// so the time says nothing about how near a guess was.
    pub fn read(secret: &SecretBytes<32>, word: &[u8; INVITE_KEY_LEN]) -> Option<Self> {
        let (mut p, mut t) = ([0u8; PLAIN_LEN], [0u8; INVITE_KEY_TAG_LEN]);
        p.copy_from_slice(&word[..PLAIN_LEN]);
        t.copy_from_slice(&word[PLAIN_LEN..]);
        let plain = masked(secret, &t, p);
        if !bool::from(tag(secret, &plain).ct_eq(&t)) {
            return None;
        }
        let v = u32::from_be_bytes(plain);
        let kind = match v >> NUMBER_BITS {
            0 => InviteKeyKind::Given,
            1 => InviteKeyKind::Public,
            _ => return None, // two kinds for later; no version yet makes them
        };
        Some(Self { kind, number: v & ((1 << NUMBER_BITS) - 1) })
    }
}

/// The tags on which the user's devices listen for whoever comes by a copy of the link. The link
/// names one of them and never says which: only the user's devices can work them out.
pub fn listen_tags(secret: &SecretBytes<32>) -> [[u8; TAG_LEN]; KEY_TAGS as usize] {
    core::array::from_fn(|i| listen_tag(secret, i as u8))
}

fn listen_tag(secret: &SecretBytes<32>, i: u8) -> [u8; TAG_LEN] {
    let mut m = Zeroizing::new([0u8; 33]);
    m[..32].copy_from_slice(secret.expose_secret());
    m[32] = i;
    let k: SecretBytes<32> = derive_key(&INVITE_KEY_LISTEN, &m[..]);
    let mut t = [0u8; TAG_LEN];
    t.copy_from_slice(&k.expose_secret()[..TAG_LEN]);
    t
}

fn tag(secret: &SecretBytes<32>, plain: &[u8; PLAIN_LEN]) -> [u8; INVITE_KEY_TAG_LEN] {
    let mut t = [0u8; INVITE_KEY_TAG_LEN];
    t.copy_from_slice(&keyed_hash(&derive_key(&INVITE_KEY_TAG, secret.expose_secret()), plain)[..INVITE_KEY_TAG_LEN]);
    t
}

fn masked(secret: &SecretBytes<32>, tag: &[u8; INVITE_KEY_TAG_LEN], mut b: [u8; PLAIN_LEN]) -> [u8; PLAIN_LEN] {
    let mask = keyed_hash(&derive_key(&INVITE_KEY_MASK, secret.expose_secret()), tag);
    for (x, m) in b.iter_mut().zip(mask) {
        *x ^= m;
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::invite::InviteSecrets;
    use hp_crypto::test_rng::TestRng;
    use rand_core::Rng;

    fn all(rng: &mut TestRng) -> [InviteKey; 2] {
        [InviteKey::draw(InviteKeyKind::Given, |_| false, rng), InviteKey::draw(InviteKeyKind::Public, |_| false, rng)]
    }

    #[test]
    fn a_real_key_says_which_copy_it_is_on_every_device_that_has_the_secret() {
        let mut rng = TestRng::seeded(1);
        for _ in 0..500 {
            let secret = SecretBytes::<32>::random(&mut rng);
            let restored = SecretBytes::from_array(*secret.expose_secret());
            for k in all(&mut rng) {
                assert!(k.number() < 1 << 30);
                assert_eq!(InviteKey::read(&restored, &k.word(&secret)), Some(k));
            }
        }
        for number in [0, (1 << 30) - 1] {
            for kind in [InviteKeyKind::Given, InviteKeyKind::Public] {
                let (s, k) = (SecretBytes::from_array([9; 32]), InviteKey { kind, number });
                assert_eq!(InviteKey::read(&s, &k.word(&s)), Some(k));
            }
        }
    }

    /// The words: orch's reference made them from the text alone (8204232375). The copy: after the link
    /// was replaced, a dead key of the old one must not kill one of the new.
    #[test]
    fn the_words_are_those_of_a_second_program() {
        use InviteKeyKind::{Given, Public};
        let hex = |w: [u8; INVITE_KEY_LEN]| w.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (a, b): ([u8; 32], [u8; 32]) = (core::array::from_fn(|i| i as u8), core::array::from_fn(|i| i as u8 + 32));
        for (secret, kind, number, word) in [
            (a, Given, 0, "b2815502ab15a28e9265088801c9eb3b"),
            (a, Given, 1, "cbad6897b7f566282e1b723ffce51c85"),
            (a, Given, 1_073_741_823, "f4ffe95fa53b8f6526f6b1d97a7947c3"),
            (a, Public, 305_419_896, "26c8abff4ec5237119f238fd33958a48"),
            (b, Given, 0, "d89cd09d4d3a7991ed0581ff87bdca5b"),
            (b, Public, 357_913_941, "6ecb2c4e8a0e40c4705bee34c7273cb5"),
        ] {
            assert_eq!(hex(InviteKey { kind, number }.word(&SecretBytes::from_array(secret))), word);
        }
    }

    #[test]
    fn a_new_copy_never_has_a_number_that_the_device_knows() {
        let first = InviteKey::draw(InviteKeyKind::Given, |_| false, &mut TestRng::seeded(6));
        let next = InviteKey::draw(InviteKeyKind::Given, |w| w == first.way(), &mut TestRng::seeded(6));
        assert_ne!(first, next);
        // the same number of the other kind is another way
        let public = InviteKey::draw(InviteKeyKind::Public, |w| w == first.way(), &mut TestRng::seeded(6));
        assert_eq!(public.number(), first.number());
        assert!(!format!("{first:?} {:?}", first.way()).contains(&first.number().to_string()), "no number in a trace");
    }

    #[test]
    fn a_made_up_a_changed_and_a_foreign_key_are_none() {
        let mut rng = TestRng::seeded(2);
        let (secret, other) = (SecretBytes::<32>::random(&mut rng), SecretBytes::<32>::random(&mut rng));
        for k in all(&mut rng) {
            let word = k.word(&secret);
            assert_eq!(InviteKey::read(&other, &word), None);
            for bit in 0..8 * INVITE_KEY_LEN {
                let mut w = word;
                w[bit / 8] ^= 1 << (bit % 8);
                assert_eq!(InviteKey::read(&secret, &w), None, "bit {bit}");
            }
        }
        for _ in 0..20_000 {
            let mut w = [0u8; INVITE_KEY_LEN];
            rng.fill_bytes(&mut w);
            assert_eq!(InviteKey::read(&secret, &w), None);
        }
        assert_eq!(InviteKey::read(&secret, &[0; INVITE_KEY_LEN]), None);
    }

    /// Everybody with the link has its seed, and with it all that follows from the seed.
    #[test]
    fn nothing_that_stands_in_the_link_makes_a_key() {
        let mut rng = TestRng::seeded(3);
        let (seed, secret) = (SecretBytes::<32>::random(&mut rng), SecretBytes::<32>::random(&mut rng));
        let x = InviteSecrets::derive(&seed);
        let known = [&seed, &x.bundle_key];
        for k in all(&mut rng) {
            for s in known {
                assert_eq!(InviteKey::read(&secret, &k.word(s)), None);
                assert_eq!(InviteKey::read(s, &k.word(&secret)), None);
            }
        }
    }

    /// Whoever could match a part of the tag alone would have less to guess. And kinds that come with a
    /// later version are none to this one, though the user's own device made them.
    #[test]
    fn the_whole_tag_counts_and_no_kind_is_guessed() {
        let mut rng = TestRng::seeded(5);
        let secret = SecretBytes::<32>::random(&mut rng);
        let word = |plain: [u8; PLAIN_LEN], t: [u8; INVITE_KEY_TAG_LEN]| {
            let mut w = [0u8; INVITE_KEY_LEN];
            w[..PLAIN_LEN].copy_from_slice(&masked(&secret, &t, plain));
            w[PLAIN_LEN..].copy_from_slice(&t);
            w
        };
        let k = InviteKey::draw(InviteKeyKind::Given, |_| false, &mut rng);
        let plain = k.number().to_be_bytes();
        let good = tag(&secret, &plain);
        assert_eq!(InviteKey::read(&secret, &word(plain, good)), Some(k));
        for i in 0..INVITE_KEY_TAG_LEN {
            let mut t = good;
            t[i] ^= 1;
            assert_eq!(InviteKey::read(&secret, &word(plain, t)), None, "byte {i} of the tag");
        }
        for kind in [2u32, 3] {
            let plain = (kind << NUMBER_BITS | k.number()).to_be_bytes();
            assert_eq!(InviteKey::read(&secret, &word(plain, tag(&secret, &plain))), None);
        }
    }

    /// From outside, two copies of one link have nothing in common, and a kind can't be seen.
    #[test]
    fn a_key_looks_random_from_outside() {
        let mut rng = TestRng::seeded(4);
        let secret = SecretBytes::<32>::random(&mut rng);
        const N: usize = 4_000;
        for kind in [InviteKeyKind::Given, InviteKeyKind::Public] {
            let mut ones = [0usize; 8 * INVITE_KEY_LEN];
            for _ in 0..N {
                let w = InviteKey::draw(kind, |_| false, &mut rng).word(&secret);
                for (bit, n) in ones.iter_mut().enumerate() {
                    *n += usize::from(w[bit / 8] >> (bit % 8) & 1);
                }
            }
            // 5.5 standard deviations: one false alarm in about 200 000 such runs; the seed is fixed
            let far = ones.iter().map(|n| n.abs_diff(N / 2)).max().unwrap();
            assert!(far < 174, "{kind:?}: a bit stands on one side by {far} of {N}");
        }
    }
}

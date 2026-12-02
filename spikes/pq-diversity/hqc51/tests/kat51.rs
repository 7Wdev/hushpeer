//! Official HQC v5.1.0 KATs (https://gitlab.com/pqc-hqc/hqc tag v5.1.0,
//! `kats/ref/hqc-{1,3,5}/PQCkemKAT_32.rsp`; SHA-256 recorded in
//! docs/spikes/pq-diversity.md §8.4).
//!
//! Randomness is the NIST AES-256 CTR_DRBG of the reference's `lib/nist-rng/rng.c`,
//! seeded per record with its 48-byte `seed`. One `try_fill_bytes` call is one
//! `randombytes` call (the DRBG updates its state after each call): keypair draws
//! seed_kem (32), encapsulation draws m (k) and then salt (16).
#![cfg(all(feature = "kgen", feature = "ecap", feature = "dcap"))]

use aes::Aes256;
use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
use hqc_kem::{Hqc128, Hqc192, Hqc256, HqcKem, HqcParams};

struct NistDrbg {
    key: [u8; 32],
    v: [u8; 16],
}

impl NistDrbg {
    fn incr_v(&mut self) {
        for j in (0..16).rev() {
            if self.v[j] == 0xff {
                self.v[j] = 0;
            } else {
                self.v[j] += 1;
                break;
            }
        }
    }

    fn block(&self) -> [u8; 16] {
        let cipher = Aes256::new(GenericArray::from_slice(&self.key));
        let mut b = GenericArray::clone_from_slice(&self.v);
        cipher.encrypt_block(&mut b);
        b.into()
    }

    fn update(&mut self, provided: Option<&[u8; 48]>) {
        let mut temp = [0u8; 48];
        for i in 0..3 {
            self.incr_v();
            temp[16 * i..16 * i + 16].copy_from_slice(&self.block());
        }
        if let Some(p) = provided {
            for i in 0..48 {
                temp[i] ^= p[i];
            }
        }
        self.key.copy_from_slice(&temp[..32]);
        self.v.copy_from_slice(&temp[32..]);
    }

    fn new(entropy: &[u8]) -> Self {
        let mut seed = [0u8; 48];
        seed.copy_from_slice(entropy);
        let mut d = NistDrbg { key: [0; 32], v: [0; 16] };
        d.update(Some(&seed));
        d
    }

    fn randombytes(&mut self, out: &mut [u8]) {
        for chunk in out.chunks_mut(16) {
            self.incr_v();
            let b = self.block();
            chunk.copy_from_slice(&b[..chunk.len()]);
        }
        self.update(None);
    }
}

impl rand::TryRng for NistDrbg {
    type Error = core::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut b = [0u8; 4];
        self.randombytes(&mut b);
        Ok(u32::from_le_bytes(b))
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut b = [0u8; 8];
        self.randombytes(&mut b);
        Ok(u64::from_le_bytes(b))
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), Self::Error> {
        self.randombytes(dest);
        Ok(())
    }
}

impl rand::TryCryptoRng for NistDrbg {}

#[derive(Default)]
struct Rec {
    seed: Vec<u8>,
    pk: Vec<u8>,
    sk: Vec<u8>,
    ct: Vec<u8>,
    ss: Vec<u8>,
}

fn parse(content: &str) -> Vec<Rec> {
    let mut out: Vec<Rec> = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with("count = ") {
            out.push(Rec::default());
            continue;
        }
        let Some(r) = out.last_mut() else { continue };
        let dec = |v: &str| hex::decode(v).expect("hex");
        if let Some(v) = line.strip_prefix("seed = ") {
            r.seed = dec(v);
        } else if let Some(v) = line.strip_prefix("pk = ") {
            r.pk = dec(v);
        } else if let Some(v) = line.strip_prefix("sk = ") {
            r.sk = dec(v);
        } else if let Some(v) = line.strip_prefix("ct = ") {
            r.ct = dec(v);
        } else if let Some(v) = line.strip_prefix("ss = ") {
            r.ss = dec(v);
        }
    }
    out
}

fn run<P: HqcParams>(content: &str) {
    let recs = parse(content);
    assert_eq!(recs.len(), 100);
    // The .req seeds come from a DRBG seeded with 0..47 (main_kat.c).
    let entropy: Vec<u8> = (0u8..48).collect();
    let mut master = NistDrbg::new(&entropy);
    for (i, r) in recs.iter().enumerate() {
        let mut seed = [0u8; 48];
        master.randombytes(&mut seed);
        assert_eq!(seed.as_slice(), r.seed.as_slice(), "seed {i}");

        let mut rng = NistDrbg::new(&r.seed);
        let (ek, dk) = HqcKem::<P>::generate_key(&mut rng);
        assert_eq!(ek.as_ref(), r.pk.as_slice(), "pk {i}");
        assert_eq!(dk.as_ref(), r.sk.as_slice(), "sk {i}");
        let (ct, ss) = ek.encapsulate(&mut rng);
        assert_eq!(ct.as_ref(), r.ct.as_slice(), "ct {i}");
        assert_eq!(ss.as_ref(), r.ss.as_slice(), "ss {i}");
        let ss2 = dk.decapsulate(&ct);
        assert_eq!(ss2.as_ref(), r.ss.as_slice(), "decaps {i}");
        // A decapsulation key parsed from its 32 bytes gives the same public key.
        let dk2 = hqc_kem::DecapsulationKey::<P>::try_from(r.sk.as_slice()).expect("sk");
        assert_eq!(dk2.encapsulation_key().as_ref(), r.pk.as_slice(), "pk from sk {i}");
    }
}

#[test]
fn hqc128_v5_1_0_kat() {
    run::<hqc_kem::Hqc128Params>(include_str!("../kat51/hqc-1.rsp"));
    let _ = core::marker::PhantomData::<Hqc128>;
}

#[test]
fn hqc192_v5_1_0_kat() {
    run::<hqc_kem::Hqc192Params>(include_str!("../kat51/hqc-3.rsp"));
    let _ = core::marker::PhantomData::<Hqc192>;
}

#[test]
fn hqc256_v5_1_0_kat() {
    run::<hqc_kem::Hqc256Params>(include_str!("../kat51/hqc-5.rsp"));
    let _ = core::marker::PhantomData::<Hqc256>;
}

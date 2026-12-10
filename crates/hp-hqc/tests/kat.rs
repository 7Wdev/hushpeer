//! The 100 official HQC-1 KATs of HQC v5.1.0 (https://gitlab.com/pqc-hqc/hqc tag v5.1.0,
//! `kats/ref/hqc-1/PQCkemKAT_32.rsp`).
//!
//! The file is not committed. This test regenerates it byte for byte, as the reference's
//! `main_kat.c` does, and compares its SHA-256 with the official file's (`kat/SHA256SUMS`). So all
//! 100 public keys, secret keys, ciphertexts and shared secrets must equal the official ones.
//! When they don't and `kat/hqc-1.rsp` is there (`./fetch_vectors.sh`), the failure names the
//! first line that differs.
//!
//! Randomness is the NIST AES-256 CTR_DRBG of the reference's `lib/nist-rng/rng.c`. The 100 record
//! seeds come from one DRBG seeded with the bytes 0..47; each record's DRBG is seeded with its
//! seed. One `randombytes` call per draw (the DRBG updates its state after each): the key pair
//! draws `seed_kem` (32), the encapsulation draws `m` (16) and then `salt` (16).
//!
//! Every ciphertext is also decapsulated, and a corrupted copy of it must give another key
//! (implicit rejection). Every public key has its padding bits clear (Hushpeer's rule, which
//! `hp-crypto` checks; M4c spec §2.1).
#![allow(clippy::unwrap_used, clippy::panic)]

use std::fmt::Write as _;

use aes::Aes256;
use aes::cipher::{BlockEncrypt, KeyInit, generic_array::GenericArray};
use sha2::{Digest, Sha256};

/// SHA-256 of the official `PQCkemKAT_32.rsp` of HQC-1, v5.1.0 (`kat/SHA256SUMS`).
const RSP_SHA256: &str = "c3f6ce304a00685e3aa356ef7cd81dbb35d985a1ff7123610bed9582e3638c1e";

struct NistDrbg {
    key: [u8; 32],
    v: [u8; 16],
}

impl NistDrbg {
    fn new(entropy: &[u8; 48]) -> Self {
        let mut d = NistDrbg { key: [0; 32], v: [0; 16] };
        d.update(Some(entropy));
        d
    }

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
            for (t, p) in temp.iter_mut().zip(p) {
                *t ^= p;
            }
        }
        self.key.copy_from_slice(&temp[..32]);
        self.v.copy_from_slice(&temp[32..]);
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

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::with_capacity(2 * b.len()), |mut s, x| {
        write!(s, "{x:02X}").unwrap();
        s
    })
}

/// The `PQCkemKAT_32.rsp` of HQC-1 that `hp-hqc` produces, checking each record on the way.
fn regenerate() -> String {
    let entropy: [u8; 48] = core::array::from_fn(|i| i as u8);
    let mut master = NistDrbg::new(&entropy);
    let mut rsp = String::from("# HQC-1\n\n");
    for count in 0..100 {
        let mut seed = [0u8; 48];
        master.randombytes(&mut seed);
        let mut rng = NistDrbg::new(&seed);

        let mut seed_kem = [0u8; hp_hqc::SEED_LEN];
        rng.randombytes(&mut seed_kem);
        let pk = hp_hqc::keygen(&seed_kem);

        let mut m = [0u8; hp_hqc::M_LEN];
        rng.randombytes(&mut m);
        let mut salt = [0u8; hp_hqc::SALT_LEN];
        rng.randombytes(&mut salt);
        let (ct, ss) = hp_hqc::encaps(&pk, &m, &salt).unwrap_or_else(|e| match e {});

        assert_eq!(hp_hqc::decaps(&seed_kem, &ct), ss, "decaps, record {count}");
        let mut bad = ct.clone();
        bad[count * 41 % hp_hqc::CT_LEN] ^= 1 << (count % 8);
        let rejected = hp_hqc::decaps(&seed_kem, &bad);
        assert_ne!(rejected, ss, "a corrupted ciphertext is rejected, record {count}");
        assert_eq!(hp_hqc::decaps(&seed_kem, &bad), rejected, "the rejection key is deterministic, record {count}");
        assert_eq!(pk[hp_hqc::PK_LEN - 1] & 0xE0, 0, "padding bits, record {count}");

        write!(
            rsp,
            "count = {count}\nseed = {}\npk = {}\nsk = {}\nct = {}\nss = {}\n\n",
            hex(&seed),
            hex(&pk[..]),
            hex(&seed_kem),
            hex(&ct[..]),
            hex(&ss)
        )
        .unwrap();
    }
    rsp
}

#[test]
fn the_100_official_hqc_1_kats() {
    let rsp = regenerate();
    let got = hex(&Sha256::digest(rsp.as_bytes())).to_lowercase();
    if got == RSP_SHA256 {
        return;
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("kat/hqc-1.rsp");
    let Ok(official) = std::fs::read_to_string(&path) else {
        panic!("the regenerated KAT file has SHA-256 {got}, not {RSP_SHA256}; run ./fetch_vectors.sh to see the first difference");
    };
    for (i, (a, b)) in rsp.lines().zip(official.lines()).enumerate() {
        assert!(a == b, "line {}: ours {:.60}…, official {:.60}…", i + 1, a, b);
    }
    panic!("the files differ in length: {} lines, official {}", rsp.lines().count(), official.lines().count());
}

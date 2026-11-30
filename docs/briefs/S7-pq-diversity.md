# Brief S7 — spike: a second post-quantum family (HQC, SLH-DSA)

Owner decision, 2026-11-30: spike now, adopt after M3.

## Why

On 2026-11-30 the press reported that Anthropic will announce a quantum attack on ML-KEM, and reportedly on ML-DSA and Falcon too. All three are lattice schemes. The result is unpublished. If it holds, Hushpeer's hybrids hold only by their classical half (X25519, Ed25519), so recorded traffic falls to a future quantum computer.

Hushpeer uses no RSA, anywhere.

The fix is diversity: add a component whose hardness is unrelated to lattices.
- **KEM:** HQC, which is code-based. NIST selected it in March 2025 as the backup to ML-KEM.
- **Signatures:** SLH-DSA (FIPS 205), which rests only on the security of the hash.

The design rule stays "secure if any component holds".

## Scope (throw-away, `spikes/pq-diversity/`, result in `docs/spikes/pq-diversity.md`)

1. **Libraries.** Which Rust crates implement HQC (which revision, and does it match NIST's draft FIPS?) and SLH-DSA (FIPS 205)? Cover each crate's licence, maintenance, audit or verification status, constant-time claims and `no unsafe`. Is libcrux or RustCrypto an option for either? Recommend one per scheme. Add no dependency to the workspace.
2. **Sizes.** HQC-128, HQC-192 and HQC-256: public key, ciphertext and secret. SLH-DSA-SHA2-128s/f and SHAKE-128s/f: public key and signature. Express each in 1024 B M frames.
3. **Speed.** Keygen, encaps and decaps for HQC; sign and verify for SLH-DSA. On the PC and on the phone (core 7, `adb`, clean up after), against the S4 libcrux ML-KEM-768 and ML-DSA-65 figures.
4. **Cost in Hushpeer**, computed from the sizes, not built:
   - the X-Wing+HQC combiner (proposed: secret = SHA3-256 of both secrets and both ciphertexts, as X-Wing does);
   - the HLink handshake;
   - the PQXDH-style first contact (request size, §5.3 and §6.1 bundle counts);
   - the ML-KEM Braid ratchet: per-epoch bytes if HQC is added to it, or a periodic HQC rekey instead;
   - manifests and group ops with Ed25519+ML-DSA-65+SLH-DSA.

   Say what grows and by how much, especially over radio (M6).
5. **Options.** At least these two, with costs:
   - (A) HQC everywhere ML-KEM is used;
   - (B) HQC on long-lived and first-contact secrets only, with periodic HQC rekeys of the ratchet.

   Recommend one.

## Rules

Spike code only; no `hp-*` crate changes. Report to the orchestrator (session `orch`). If the attack paper is published while you work, read it and say whether it changes the recommendation.

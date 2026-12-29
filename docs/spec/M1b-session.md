# M1b spec — `hp-session`: session setup, Triple Ratchet, envelopes, fan-out, graph, content

Status: **approved with corrections C1–C8** (`docs/spec/M1b-approval.md`, 2026-11-29). The corrections and the answers are applied below; every ⚑ item not changed by the approval is accepted as written. Additions made while applying C8 (the harness behaviour and record order of §13.4–§13.5) are marked *(C8 detail)*; they and the four build corrections are confirmed (M1-review D7). **Amended by `docs/spec/M1-review.md` (D1–D8 and the answers Q-R1–Q-R10, 2026-11-29)**; each change is marked *(D<n>)* or *(Q-R<n>)*. Brief: `docs/briefs/M1-identity-store-session.md` step 1b.

**Suite `0x02` (M4c, `docs/spec/M4c-crypto.md`) supersedes parts of this spec.** The signed and invite prekeys are XWH keys, which changes setup steps 2–3, `TH1` and the setup sizes (7 176 B contact and 9 296 B invite since the cover, §6.4; 7 184 B and 9 280 B before; `docs/spikes/pq-diversity.md` §9.3). Every 30th Braid epoch is an HQC rekey epoch, and `SessionState` is version `0x02` (§9.4). Where the text below gives `0x01` sizes or X-Wing prekeys, `pq-diversity.md` §9.3–§9.4 win.

Binding inputs:

- `docs/spec/M1-step0-answers.md`; the answers are cited as "A2", "A3", …
- `docs/spec/M1a-approval.md`;
- `docs/spec/M1a-store-and-identity.md` (cited "M1a §n");
- `docs/spec/M0-wire-and-crypto.md` (cited "M0 §n");
- Signal's specifications as recorded in `docs/spec/M1-sources.md`. They are cited "DR §n" (Double Ratchet rev. 4), "Braid §n" (ML-KEM Braid rev. 1) and "PQXDH §n".

**This document must be implementable without the Rust code** (owner decision O1). An independent Python implementation (`docs/briefs/M1-reference.md`) is written from it and Signal's texts, and both must produce identical transcripts (§13).

Anything below that reads "as the code does" is a spec defect. Every computation is given as bytes in a fixed order. Every random draw is listed, in order (§2.4).

Items marked ⚑ are choices this spec makes where the HLD, the answers and Signal's text are silent; each needs an explicit yes. §0.3 collects the questions.

---

## 0. Deviations, clarifications, questions

### 0.1 Deviations from `HLD.md` and earlier specs

| # | Text | This spec | Reason |
|---|---|---|---|
| B1 | HLD §6.1 setup message "about 2.4 KB (five bundles on Bluetooth)" | **2 751 B, 7 fragment bundles** (contact setup, §3.3); 4 847 B for the invite variant, a 4 877 B contact request of 13 bundles (§10). HLD §6.1 updated. | The encrypted initiator identity (A4/Q4) and the mandatory first ratchet message are included (§3.2). Five bundles assumed 2 400 B / 480 B without fragment headers. |
| B2 | A3: "Body AD = session AD ‖ encrypted header", with the header nonce taken from the body tag (A8) | Body AD = session AD ‖ **header plaintext** (§5.7) ⚑, Q1 | The two rules are circular: the header nonce needs the body tag, and the body tag needs the encrypted header. With the header plaintext in the body AD the binding is the same and the order is well defined. |
| B3 | M1a §3.2 `session.hint_cur`, `hint_next`; `outbox.bytes` 480 B; `create_provisional` draws a random `session_id` | Amended in M1a migration 1 (§12): no hint columns (the hint index lives in memory); the outbox holds the envelopes (400 B since the cover, §6.7; 408 B before) with their destination device; `session_id` derived from the setup (§3.6) | No database exists yet (M1a §3.2 allows amending migration 1 before deployment). Determinism for the reference. |
| B4 | M1a §6.6 "the request body is M1b's first AEAD payload" | The request body travels inside the encrypted identity block of the invite-variant setup (§3.4) | One AEAD for identity and body. It is key-confirmed by the embedded first ratchet message. |

### 0.2 Clarifications of Signal's text (each is a reading, flagged for the orchestrator)

| # | Signal's text | Reading here | Why |
|---|---|---|---|
| R1 | Braid §2.1, §2.5: `hek = SHA3-256(ek_seed ‖ ek_vector)` | **`hek = SHA3-256(ek_vector ‖ ek_seed)`**, which is FIPS 203's `H(ek)` with `ek = ek_vector ‖ ek_seed` ⚑ | `Encaps1` must derive `(K, r) = G(m ‖ H(ek))` as FIPS 203 does, or the incremental and one-shot ciphertexts differ. The M1 step-0 spike checked that libcrux's `pk1 = ρ ‖ H(ek)` reproduces one-shot ML-KEM on 1000 seeds. Signal's order would not. |
| R2 | Braid §2.5 `Receive` returns `receiving_epoch = state.epoch − 1`, the receiver's own state | **`receiving_epoch = msg.epoch − 1`** ⚑ | SPQR §5.1 defines `receiving_epoch` as the sender's `sending_epoch`, which is always `msg.epoch − 1` (every `Send` returns `sending_epoch = state.epoch − 1` with `msg.epoch = state.epoch`). The two agree when delivery is in order. Under the reordering this network has, a late message from an older epoch would otherwise be looked up in the wrong chain. |
| R3 | DR §5.7 "PN" alternative: `assert receiving_epoch == state.receiving_epoch + 1` | A jump of more than one epoch is allowed. Intermediate receive chains stay **unsealed** until they expire (§5.6) ⚑ | A sender that sent nothing during an epoch never carries that epoch's `PN`. The assertion would then reject a legitimate message. |
| R4 | DR §4.6 `TrySkippedMessageKeysHE` loops over every skipped `(hk, n)` | Each distinct skipped header key is tried once, then `(hk, n)` is looked up | Same result, at most a few AEAD attempts instead of up to 2000. |
| R5 | Braid §2.4 authenticator | Removed entirely (A8): no `Authenticator`, no `KDF_AUTH`, no MACs. The header is 64 B, `ct2` 128 B. `InitAlice` and `InitBob` take no secret. | A8, Braid §3.3. |

### 0.2a The reference questions (`docs/spec/M1-review.md` D3)

Q-R1–Q-R7, Q-R10.2 and Q-R10.5 are folded in where they apply (marked). The remaining rules, stated here by the orchestrator (2026-11-29):

- **Q-R8, per-session skipped-key cap (§5.9).** When a new skipped key would be the 4001st of its session, the oldest stored key is deleted first, one per new key. Keys stored by one message share a `stored_ms`; among them, storage order breaks the tie: classical keys before post-quantum ones (§5.8 step 4 order), each in ascending `n`.
- **Q-R10.1, held envelope that fails (§6.5).** A held envelope retried against a newly established session that opens the header but then fails is removed from the held list, and nothing is written.
- **Q-R10.3, `NOSESSION` placement (§13.4).** It is written inside the per-recipient loop, in recipient order, after any chunk `EMIT`s.
- **Q-R10.4.** Not a rule: the reference fetched NIST's ACVP files directly instead of reading them from `crates/`.
- **Q-R10.6, several conversations on one device (§13.4).** `ORDER` records of one device are written in ascending order of the conversation's peer account bytes.

All 20 transcripts are byte-identical between the two implementations (2026-11-29). Q-R10.3 and Q-R10.6 are not exercised by any script.

### 0.3 Questions and the orchestrator's answers (`docs/spec/M1b-approval.md`)

| # | Question (short) | Answer, as applied |
|---|---|---|
| Q1 | A3/A8 circularity | Body AD = `session_ad ‖ H` (header plaintext). |
| Q2 | `n` visible in the envelope | Replaced by C1: the pieces travel in the encrypted body, and `n` is inside the encrypted header. Every ratchet envelope has the same layout (§6.2). |
| Q3 | Envelope type in clear | **Superseded 2026-12-24: the cover (§6.7) hides it.** Accepted for M1; listed in HLD §14 (the relay sees the envelope type, and for content chunks the object size to 370 B). M2 revisits it. |
| Q4 | First-stage key | Approved: X-Wing secrets and `invite_psk` only; both DH outputs enter only the setup KDF. |
| Q5 | Simultaneous start | Approved with C5: the lower `session_id` wins once both sessions have received. *Replaced 2026-12-23:* the greater number wins (§3.7 rule 1). |
| Q6 | Envelopes, not bundles, in the M1 harness | Approved. |
| Q7 | New limits | Approved, except `SETUP_REPLAY_WINDOW` (dropped, C3). |
| R1–R6 | Readings of Signal's text | Accepted; R2 with `pq_epoch ≥ 1` (C1), R3 with C7. |

Corrections applied: C1 (§5.6, §5.7, §5.8, §6.2, §10), C2 (§3.1–§3.3, §10, §13; M1a §6.3), C3 (§3.6, §14), C4 (§2.3, §6.6, §7.1–§7.3, §12), C5 (§3.7, §15), C6 (§7.1, §8), C7 (§5.6), C8 (§9.2, §13).

---

## 1. Scope

New crate `hp-session` (pure: no I/O, no clock, no global RNG; `step(state, input, now_ms, rng) → (state, outputs)`). It contains:

- setup (§3);
- the Triple Ratchet with the ML-KEM Braid and the Reed-Solomon code (§4, §5);
- envelopes (§6);
- fan-out (§7);
- the conversation graph (§8);
- content types (§9);
- the persistence contract (§11).

It depends on `hp-crypto`, `hp-wire` and `hp-identity` (for manifests and the `SetupOpener` trait of M1a).

Additions to `hp-crypto`, all small, each with tests:

1. **X25519 narrow functions** (brief decision 1):
   - `XWingSecretKey::x25519_dh(&self, peer: &[u8; 32]) -> Result<SharedSecret, CryptoError>`: uses the X25519 half of the X-Wing key and rejects an all-zero output (`NonContributoryDh`).
   - `X25519Ephemeral::generate(rng)`, with `public()` and `dh(&self, peer: &[u8; 32]) -> Result<SharedSecret, CryptoError>` under the same rule.
   - `X25519Ephemeral::from_seed(SecretBytes<32>)`, for the ratchet's stored keys.
2. **Raw HKDF and HMAC** for Signal's KDFs:
   - `hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[u8]) -> SecretBytes<N>`: RFC 5869 with the info exactly as given, **no** length prefix.
   - `hmac_sha256(key: &SecretBytes<32>, data: &[u8]) -> SecretBytes<32>`.
   - Both are used only by `hp-session`. The labels they take are constants in `hp_crypto::labels::ratchet` (§2.3).
3. **Incremental ML-KEM-768** (O2), one module `hp_crypto::mlkem_incremental` wrapping libcrux 0.0.12's `incremental` feature. It provides `keygen(seed64)` returning `(dk, ek_seed, ek_vector, hek)`, `encaps1(ek_seed, hek, m32)` returning `(encaps_state, ct1, ss)`, `encaps2(encaps_state, ek_vector)` returning `ct2`, `decaps(dk, ct1, ct2)` returning `ss`, and `validate(ek_seed, ek_vector)`.
   - Cross-checked against one-shot ML-KEM: for random seeds, `ct1 ‖ ct2` and `ss` equal `Encaps(ek, m)`, and the ACVP decapsulation vectors pass through `decaps`.
   - `KeyPairBytes` cannot be wiped (M1a §0.4). It is dropped at transition 5 (§5.5), the earliest point the Braid allows.

Reed-Solomon over GF(2¹⁶) is a self-contained module `hp_session::rs` (§5.4), with its own golden vectors.

## 2. Conventions

### 2.1 Bytes

Big-endian integers (`u8`, `u16`, `u32`, `u64`). `‖` is concatenation. `x[a..b]` is bytes `a` to `b − 1`. ASCII strings are written `"…"`; their bytes are the ASCII codes, with no terminator.

### 2.2 Primitives

| Name | Definition |
|---|---|
| `X25519(k, P)` | RFC 7748. A secret key is 32 random bytes, clamped by the function. An all-zero output is an error wherever it is used (`NonContributoryDh`). |
| `XW.Encaps(pk, eseed64)`, `XW.Decaps(sk, ct)` | X-Wing, draft-connolly-cfrg-xwing-kem-11, as in M0 §3. A secret key is a 32 B seed. `XW.x25519_pub(pk) = pk[1184..1216]`, `XW.x25519_sk(sk)` = bytes 64..96 of SHAKE256(seed, 96). |
| ML-KEM-768 | FIPS 203. `ek = ek_vector (1152) ‖ ek_seed (32)` (`t̂` encoded, then `ρ`). `hek = H(ek) = SHA3-256(ek)` (R1). `KeyGen(d ‖ z)` is `ML-KEM.KeyGen_internal(d, z)`. |
| Incremental ML-KEM | `Encaps1(ek_seed, hek, m)` gives `ct1` = the first 960 B (`c1`, the compressed `u`) of `ML-KEM.Encaps_internal(ek, m)`'s ciphertext, and `ss` = its `K`; `c1` and `K` depend only on `ρ`, `H(ek)` and `m`. `Encaps2(…, ek_vector)` gives `ct2` = the last 128 B (`c2`) of the same ciphertext. `Decaps(dk, ct1, ct2) = ML-KEM.Decaps_internal(dk, ct1 ‖ ct2)`. |
| `HKDF(salt, ikm, info, L)` | HKDF-SHA-256, RFC 5869, info used as given. |
| `KDF_M0(label, ikm, info, L)` | M0 §2.8's `kdf`: HKDF-SHA-256, salt = 32 zero bytes, info = `u8(len(label)) ‖ label ‖ info`. |
| `HMAC(k, d)` | HMAC-SHA-256. |
| `AEAD(k, n, ad, p)` | ChaCha20-Poly1305, RFC 8439; 12 B nonce; output `ciphertext ‖ tag (16)`. |
| `BLAKE3(x)`, `DERIVE(label, x, L)` | BLAKE3 hash; BLAKE3 derive-key mode, context = label, `L` bytes (M0 §2.8). |
| `SHA3-256` | FIPS 202. |

### 2.3 Labels and info strings

Hushpeer labels (`hp_crypto::labels`; M0 rules: unique, `hushpeer/v1/<module>/<purpose>`):

| Constant | Label | Use |
|---|---|---|
| `SESSION_SETUP` (exists) | `hushpeer/v1/session/setup` | the one setup HKDF (§3.2) |
| `SESSION_SETUP_ID` (new) | `hushpeer/v1/session/setup-id` | first-stage key for the identity block (§3.2) |
| `SESSION_HINT` (exists) | `hushpeer/v1/session/hint` | the 8 B hint (§6.3) |
| `SESSION_CONTENT` (exists) | `hushpeer/v1/session/content` | content-chunk key from `CK` (§7) |
| `SESSION_CONTENT_ID` (new, C4) | `hushpeer/v1/session/content-id` | `content_id` from `CK` (§7.1) |
| `SESSION_MESSAGE_ID` (new) | `hushpeer/v1/session/message-id` | message id (§8.1) |
| `SESSION_OBJECT_ID` (new) | `hushpeer/v1/session/object-id` | fragment object id (§6.4) |
| `SESSION_FRAGMENT` (new, 2026-12-24) | `hushpeer/v1/session/fragment` | the list's hash of a fragment (§6.4) |
| `SESSION_ACK_TAG` (new, 2026-12-24) | `hushpeer/v1/session/ack-tag` | the ack of one bundle (§6.7) |
| `ENVELOPE_COVER` (new, 2026-12-24) | `hushpeer/v1/session/envelope-cover` | the cover's two keys (§6.7) |
| `TEST_DRBG` (new, test builds only) | `hushpeer/v1/test/drbg` | deterministic RNG (§2.4) |

Triple Ratchet constants (A2). These are used as raw HKDF/HMAC info, **with no length prefix**:

| Name | Bytes |
|---|---|
| `SPQR_PROTOCOL_INFO` | `"hushpeer/v1/session/spqr"` |
| `TR_PROTOCOL_INFO` | `"hushpeer/v1/session/tr"` |
| `BRAID_PROTOCOL_INFO` | `"hushpeer/v1/session/braid_MLKEM768_SHA-256"` |
| `RK_HE_INFO` | `"hushpeer/v1/session/rk-he"` |
| Signal's suffixes, verbatim | `"Chain Start"`, `"Chain Add Epoch"`, `":SCKA Key"` |
| Our suffix (A2) | `"Chain Next"` |

### 2.4 Randomness and its order

All randomness comes from the `rng` passed in. Every operation below lists its draws in order. Implementations must draw exactly those bytes, in that order, and nothing else.

- The test driver's generator (§13) is a ChaCha20 keystream.
- In production any CSPRNG is used, but the order rule still applies: it is what makes transcripts reproducible.

| Operation | Draws, in order |
|---|---|
| `GENERATE_DH()` | 32 B secret key |
| Braid `KeyGen` | 64 B (`d ‖ z`) |
| Braid `Encaps1` | 32 B `m` |
| `XW.Encaps` | 64 B `eseed` |
| Pointer message | 32 B `CK` (§7.2) |

Nothing else draws: padding is zero; nonces are derived; local ids are derived.

---

## 3. Session setup (HLD §6.1)

Alice is the initiating device; Bob is the responding device.

### 3.1 Inputs

| Input | Contact mode (mode `0x01`) | Invite mode (mode `0x02`) |
|---|---|---|
| Bob's prekey | `SPK_B` from Bob's newest verified prekey record, with its `spk_id` | the invite prekey from the bundle, with its `prekey_id` |
| Bob's identity key | `DIK_B` from Bob's verified manifest | `dik_pub` from the bundle |
| `psk` | none (0 bytes) | `invite_psk` (32 B) |
| Alice's identity | `account_id_A`, `device_id_A`; her `DIK_A` (secret) | `device_id_A`, `DIK_A`, and the request body (912 B, M1a §6.6) |

### 3.2 Computation (Alice)

1. `ek = GENERATE_DH()`, `EK_A = X25519(ek, 9)` (draw 32).
2. `(ct_s, ss_s) = XW.Encaps(SPK_B, eseed)` (draw 64); `(ct_d, ss_d) = XW.Encaps(DIK_B, eseed)` (draw 64).
3. `TH1 = BLAKE3("hushpeer/v1/session/th1" ‖ u8(mode) ‖ u32(spk_id) ‖ EK_A ‖ ct_s ‖ ct_d ‖ SPK_B ‖ DIK_B)` (C2: no manifest or bundle hash). The string inside is a domain prefix of the hash input, not a KDF label.
4. `K1 = HKDF(salt = 32 zero bytes, ikm = ss_s ‖ ss_d ‖ psk, info = u8(len(SESSION_SETUP_ID)) ‖ SESSION_SETUP_ID ‖ TH1, 32)` (Q4: KEM terms only).
5. The identity block plaintext `I`:
   - contact mode: `account_id_A (32) ‖ device_id_A (16)`, 48 B;
   - invite mode: `device_id_A (16) ‖ DIK_A_pub (1216) ‖ request_body (912)`, 2144 B (C2).
6. `E = AEAD(K1, nonce = 12 zero bytes, ad = TH1, I)`. `K1` is used for this one encryption only.
7. Bob's side of the next term needs `DIK_A_pub`. In contact mode he finds it in Alice's manifest, through `account_id_A` and `device_id_A`; in invite mode it is in `I`.
   - `dh1 = X25519(ek, XW.x25519_pub(SPK_B))`;
   - `dh2 = X25519(XW.x25519_sk(DIK_A), XW.x25519_pub(SPK_B))` (decision 1: through `XWingSecretKey::x25519_dh`).
   - Either all-zero → abort.
8. `TH = BLAKE3("hushpeer/v1/session/th" ‖ TH1 ‖ E ‖ DIK_A_pub)`. With this, all four public keys (`EK_A`, `SPK_B`, `DIK_A`, `DIK_B`), both ciphertexts, `E` and (through `K1`) `psk` are bound (C2: manifest versions may differ between the two devices, so they are not bound).
9. `S = KDF_M0(SESSION_SETUP, ikm = dh1 ‖ ss_s ‖ ss_d ‖ dh2 ‖ psk, info = TH, 128)`. Then `SKec = S[0..32]`, `SKscka = S[32..64]`, `HK_A = S[64..96]`, `NHK_B = S[96..128]` (A2).
10. `session_ad = TH` (32 B), the AD of every ratchet message (DR §3.4, §7.1).
11. `RatchetInitAliceHE(SKec, bob_dh_public = XW.x25519_pub(SPK_B), shared_hka = HK_A, shared_nhkb = NHK_B)` (DR §4.4; its `GENERATE_DH` draws 32). Then `SPQR.InitAlice(SKscka)` (§5.6) and `Braid.InitAlice()` (§5.5).
12. Alice's **first ratchet message** (§5.7, §6.2) is encrypted at once. It carries a `Setup` device message (§7.1): the session's number, `known` (§3.7 rule 1), and a content object if the user already wrote something. Its 400 B envelope `F` becomes part of the setup.
13. Alice now holds the session in state **initiated** (§3.7). `ek`, `ss_s`, `ss_d`, `K1`, `dh1`, `dh2` and `S` are wiped.

### 3.3 Setup message layout (`hp-wire` type `SetupMessage`, key-carrying object)

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | `suite_id` = `0x01` |
| 1 | 1 | `fmt` = `0x01` |
| 2 | 1 | `mode`: `0x01` contact, `0x02` invite |
| 3 | 4 | `spk_id` (contact) / `prekey_id` (invite), ≥ 1 |
| 7 | 32 | `EK_A` |
| 39 | 1120 | `ct_s` |
| 1159 | 1120 | `ct_d` |
| 2279 | 64 / 2160 | `E` (contact / invite) |
| 2343 / 4439 | 400 | `F`, Alice's first ratchet envelope (400 B from 2026-12-24, §6.1; the offsets and sizes here are suite `0x01`'s, M4c §9.3 has the current ones, which are now 7 176 B, 8 less, and 9 296 B, with the longer request body) |

**Size: 2 743 B (contact), 4 863 B (invite)** in suite `0x01` (2 751 and 4 847 before 2026-12-24). The decoder rejects any other length for the mode, an unknown mode, `spk_id = 0`, and trailing bytes.

- **Contact mode**: the setup message travels on its own, fragmented (§6.4, type `0x13`).
- **Invite mode**: it is the `setup` field of M1a's `ContactRequest` (`setup_len` is its length), and the request is fragmented (type `0x14`).
- `setup_id = BLAKE3(setup message)[0..16]`.

### 3.4 Bob

1. Decode.
2. Find the prekey by `spk_id` / `prekey_id`: current, or in grace (M1a §5.4, §6.2). Missing → `NoPrekey`, drop.
3. `ss_s = XW.Decaps(SPK_B, ct_s)`, `ss_d = XW.Decaps(DIK_B, ct_d)`. Compute `TH1` and `K1`. Open `E`; failure → drop.
4. Get `DIK_A_pub`:
   - contact mode: from the stored verified manifest of `account_id_A`, entry `device_id_A` (in the M1 harness: from the script's device list, C8); missing → `UnknownInitiator`, held for retry (§6.5);
   - invite mode: from `I`.
5. Compute `dh1 = X25519(XW.x25519_sk(SPK_B), EK_A)` and `dh2 = X25519(XW.x25519_sk(SPK_B), XW.x25519_pub(DIK_A_pub))`, then `TH`, `S`, `session_ad`.
6. `RatchetInitBobHE(SKec, bob_dh_key_pair = SPK_B's X25519 half, HK_A, NHK_B)` (A4), `SPQR.InitBob(SKscka)`, `Braid.InitBob()`.
7. **Key confirmation**: decrypt `F` as a ratchet message (§5.7). Failure → drop everything, no state kept. Its device message must be a valid `Setup` (§7.1), with the session's number and `known`; anything else → `Malformed`, and nothing is kept either. So is a `Setup` with the flag `resend` or `forward`, or with `self_sync` but no content.
8. Success: the session exists in state **established**, with the number from `F`; §3.7 rules 1, 7 and 3 are applied, in this order (so a session that the peer has forgotten makes no other one leave), then `F`'s content, if any, is processed (§7).
   - In invite mode, the opened setup goes to M1a's request pipeline (`OpenedSetup`: `device_id`, `dik_pub`, `body`, the serialised state, and as `ack` the next outgoing ratchet message produced for an `Ack` device message).

The `SetupOpener` of M1a is exactly steps 1–8 for invite mode.

### 3.5 Failure cases (all: nothing stored, nothing sent, no error visible to the sender)

| Case | Reason code |
|---|---|
| malformed, or `F` holds no valid `Setup` (§3.4 step 7) | `Malformed` |
| unknown or deleted prekey | `NoPrekey` |
| `E` does not open | `BadIdentityBlock` |
| initiator manifest missing (contact mode; held, §6.5) | `UnknownInitiator` |
| initiator device not in that manifest, or revoked | `UnknownInitiator` |
| DH all zero | `NonContributory` |
| `F` does not decrypt | `KeyConfirmationFailed` |
| initiator account blocked (checked after step 4 in contact mode; in invite mode by M1a §6.5) | `Blocked` |

### 3.6 Replay and identifiers

- `session_id = BLAKE3("hushpeer/v1/session/sid" ‖ setup_id)[0..16]`, the same on both sides.
- A setup whose `setup_id` is in `seen_setup` is ignored (result `dup`). Bob keeps `seen_setup(setup_id, until_ms)` until the prekey the setup named is deleted, plus `PREKEY_FUTURE_SKEW` (C3). After that the setup fails with `NoPrekey` anyway.
- A replayed setup therefore neither creates a second session nor rewinds one.

### 3.7 Which session is used, and when one takes the place of another (Q5)

*(Rewritten 2026-12-23: orch, issue #1, 7980633669, 7980649143, 7981283274. Before, a device sent in the session it was heard in last, and in the lower `session_id` after a simultaneous start (C5). That lost messages once a session could take the place of another one.)*

Two devices can hold several sessions with each other. Each session has a **state**:

- **initiated**: this device started it and has opened nothing of the peer in it: it is *unanswered*;
- **established**: something of the peer was opened in it: the peer was *heard* in it. A session the peer started is so at once, by `F`;
- **retired**: receive-only (rule 2), and then **leaving** if rule 3 or 7 says so.

Rules:

1. **Every session has a number, and the greatest one is used.**
   - **The number.** The device that starts a session gives it `max(highest + 1, now in seconds)`, where `highest` is the greatest number of any session it had or has with this peer device, started here or by the peer; 0 for none. It is a `u64`, travels in `F` (§7.1) and never changes. If it would be 2⁶² or more, no session is started and the old one goes on.
   - **`highest` is stored** per peer device (`session_number`, M5a §7.7). It outlives the sessions, but not the contact: it goes when the contact is removed or blocked, or the device is revoked. When a removal leaves the session of a join under way (M1a §6.9), that device's number stays too.
   - **In use** is the session with the greatest (`number`, `session_id`) of those that aren't retired; the id, as a byte string, decides only between equal numbers. A device sends in that one alone. What arrives, and in which order, never changes it, so both ends choose the same one as soon as both hold it.
   - **A simultaneous start needs no rule of its own.** Both ends hold both sessions, and both take the greater one. Until both setups have arrived each may send in its own, and either opens.
   - **A number far ahead** (up to 2⁶² − 1) is accepted, and isn't compared with this device's clock. Only a crafted setup has one, and it ends its sender's own chat after a few more sessions.
2. **Receiving works in every session held.** A session that isn't used any more is retired after `SESSION_RETIRE_AFTER` (7 d ⚑) without a message in it, and deleted after `SKIPPED_KEY_LIFETIME` (30 d). *(orch, 7972740741.)*
   - **Which session.** Days count on a session from the moment a message of its peer device opens in another one, and stop when a message opens in it. The `F` of a new session is such a message. The session in use is never retired or deleted, whatever was counted on it, so neither is the only one.
   - **Days are counted**, at most one a day, as in M5a §4.5 (B7), not read from a stored date: at the first tick a day after the one that last counted; a clock read earlier than that tick moves it back and counts nothing. So a clock that jumps ahead counts one day, and a device that was off counts one when it starts. The very first tick only sets the time. The first day counted may be a part of one, so a session is retired on the 8th and deleted on the 31st. The count is in the session's row (`quiet_days`) and the last counting tick in `session_day` (M5a §7.7), so both hold over a restart.
   - **A retired session still receives.** A message that opens in it within the 30 days makes it established again and ends its count. A leaving one stays retired.
   - **Deletion** removes the session's row, which holds its whole ratchet state with every skipped key (§5.10), in the transaction of the tick that ends it. A stop before that commit keeps all of it, and the next tick deletes it.
3. **Leaving.** Normally at most `SESSIONS_PER_PEER_DEVICE` (2 ⚑) sessions with a peer device aren't leaving, and at most `SESSIONS_HELD_MAX` (6 ⚑) are held in all.
   - **What it means.** A leaving session is retired, so nothing more is sent in it, but it still opens what is on its way. It is deleted once `BUNDLE_MAX_LIFETIME` (72 h) is over, in the days of rule 2, on a count of its own that starts at 0: at the 4th tick that counts. A message that opens in it doesn't stop that.
   - **When.** Whenever a session is added or a message opens, if more than `SESSIONS_PER_PEER_DEVICE` aren't leaving: the smallest of those that are below a session the peer was heard in starts to leave; that one may itself be retired or leaving. If there is none, all of them stay: the peer hasn't shown yet that it has a greater one. Only one starts to leave at a time.
   - **Never the session in use;** and a session the peer has forgotten (rule 7) makes no other one leave.
   - **When `SESSIONS_HELD_MAX` are held,** a new session takes the place of one of them at once. Of the smallest leaving one if there is one; otherwise of the smallest, but not of the greatest one that the peer was heard in. Both are looked for among those held, not counting the new one, which always stays.
   - **Why six.** A session deleted at once takes with it what is still on its way. In 181 random runs over two to four days (loss up to 40 %, delays up to 20 h, extra setups, a peer that forgets), messages that had arrived were lost in 20 runs with at most three sessions held, in 8 with four, in 3 with five and in 1 with six; there the sender itself had forgotten the session. (The Rust side's runs, with other draws, lost messages in 18, 6, 1 and none.) In the runs with five, the peer had sent in every leaving session within the last 20 hours, so no choice among them helps *(orch, 7991839082)*. The clearest case: an old session, the one in use, and a setup of the peer that comes late. The one in use then looks forgotten, and the renewal would delete it at once while the peer still sends in it.
4. **The setup goes again.** The setup of *every* session this device started that is unanswered and has carried an envelope after `F` goes again, also while it is leaving, but not once rule 2 has retired it: the same fragments byte for byte, with an envelope to that peer device in whichever session, or by itself. *Every* one: the peer may have moved on to a greater session of its own before this one's setup got through, and what was sent in this one would be lost.
   - **When.** Each session has a step `k`, 0 at first. A copy goes once the session has carried `32 · 2ᵏ` envelopes, the one about to go included, or once `SETUP_RESEND · 2ᵏ` (10, 20, 40 … min ⚑), at most a day, has passed (≥) since the setup last went. So: with its 32nd, 64th, 128th … envelope, or by time.
   - **By itself** *(orch, 7990432337)*: a copy whose time has come goes at the next `session_tick`, without an envelope, if the session has carried an envelope in the last `BUNDLE_MAX_LIFETIME` (72 h, ≤). Otherwise a user who writes once and then waits would lose everything with one lost setup, since the peer keeps envelopes it can't open for 72 h only. After that nothing is left to open, and the next copy goes with the next envelope. So a peer that's gone gets at most 9 copies in the 3 days after the last envelope. They go at the end of the tick, after everything that it deletes: by peer (`account_id`, `device_id`), and for each the session with the smallest number first. A clock read earlier than that last envelope starts the 72 h again at that reading.
   - **After a copy,** with an envelope or by itself, `k` becomes the first step above it whose number of envelopes isn't reached yet, and the time starts again.
   - A clock read earlier than the last copy starts the time again at that reading. The time of the last copy is stored with the session, so it holds over a restart.
   - Copies that go with an envelope go just before it, the session with the smallest number first.
   - **Not to an own device:** there the node decides whether the same bytes may go, since they must not go under another tag than before (M5a §4.1; orch, issue #1, 7976020374). This text gives only the time.
   - The setup inside a contact request isn't covered in the product: the request has a schedule of its own (M4 §6.3, §15.7).
   - **Why it doubles.** At 30 % loss a setup of 19 fragments almost never gets through whole at once, but each copy fills gaps. A burst of 256, 512 or 1 000 envelopes completes the setup in 96, 99 and 99 % of runs.
5. **After a long silence, a new session.** A receiver refuses an envelope whose number is more than `MAX_SKIPPED_KEYS` past the last one it read (§5.2, §5.6), and then every later one, for good. So the next envelope goes in a new session once `PN + Ns ≥ MAX_SKIPPED_KEYS` in the one in use, answered or not.
   - **Why this is enough.** A chain ends only when a message of the peer brings a new ratchet key, and the peer makes one only after it read something of that chain. So it read at least the first message of the chain before this one, and at most `MAX_SKIPPED_KEYS − 2` envelopes can be missing when the next one comes. The post-quantum numbers may run on over both chains, and the same bound holds for them.
   - **A message of the peer that merely opens is no proof** that it reads: a peer that writes but gets nothing never ends the chain.
6. **A newer prekey, a new session.** While the session in use is unanswered, a newer prekey record of the peer device makes the next envelope go in a new session. The peer may have been on but out of reach, and have deleted the prekey that the setup names.
7. **A peer that forgot.** A device can lose its sessions: by removing and adding a contact again, by a block and an unblock, or by a new contact request. Its next setup then says so.
   - **How it shows.** A setup arrives whose `known` is below the number of a session held here (not the arriving one) that the peer started or was heard in. The peer knew that number once, so it has *forgotten* that session. (A session that the peer never answered shows nothing.)
   - **What happens.** Each such session starts to leave at once, however many are held, and nothing more is sent in it. This device also **renews**: its next envelope to that peer device goes in a new session, with the next number and its own `known`. Both ends then use that one.
   - **Why the renewal.** A setup of the peer that arrives late looks the same: it was made before the peer knew the others. The peer then goes on sending in the greatest one, which is leaving here. The renewal brings both ends together before that one goes; without it, 100 to 157 messages that had arrived were lost each time.
   - The renewal is still owed after a restart (`session_number.renew`, M5a §7.7), until this device has started a session with that peer device. While none can be started, since the number can't grow (rule 1), it stays owed, and the greatest session that isn't retired is used.
   - **When its 72 h begin:** once the peer was heard in a greater session that it hasn't forgotten; until then no day counts on it (rule 3); each tick that counts a day looks whether that is so. The peer may still send in it, and the renewal may not get through for days. If that never happens, it goes by rule 2, after 30 days without a message in it. *(Stand-in's review, 2026-12-23: with the count from the start, a peer that got nothing from this device for five days lost everything it wrote after that.)*

**How a new session starts under rules 5, 6 and 7.** The next envelope to that peer device, a contact's or an own one, takes the setup with it, in the same commit. The setup's fragments go first, then a pointer's chunks, then the envelopes (§7.2).

- It uses the newest prekey record held, also one that ran out: a device that was off all that time still opens it (M1a §5.4).
- **No setup that nobody could open.** With no prekey record yet, for a provisional contact, and before a contact request is accepted, the old session goes on.
- An ephemeral object starts no session, and isn't sent while one is due.

**What can still be lost.** A peer that never answers costs one setup every 2 000 envelopes, with its copies. The session the peer was heard in and the five newest are kept, so up to 10 000 unanswered envelopes nothing goes. With the next new session, the peer loses what it had not read yet of the smallest one never answered. If the peer deleted the prekey that a setup names, the envelopes sent in that session are lost. And when more than `SESSIONS_HELD_MAX` sessions come up between two devices while envelopes are still on their way, what comes in the one that made room no longer opens. That is what 3 of the 181 random runs lost with five sessions, sent up to 20 hours earlier in sessions that a sixth had replaced; with six it is 1 run. With six held and none of them leaving, a setup that shows one of them as forgotten starts that one's leaving (rule 7) and then takes its place at once (rule 3), so what the peer sent in it is lost too; that took no message in those runs. A carrier that drops every fragment on purpose, which it can tell by the envelope's type, keeps every setup out. A made-up fragment among a setup's own costs one try of that setup, not the setup: the copies complete it (§6.4). Made-up chunks only delay long content until its pointer is here (§6.6).

---

## 4. Triple Ratchet: structure (HLD §6.2, DR §6)

A session state holds:

- the classical Double Ratchet with header encryption, `ec` (§5.1–§5.2);
- the Sparse Post-Quantum Ratchet, `spqr` (§5.6), driving an ML-KEM Braid, `braid` (§5.5);
- `session_ad`, the peer `(account_id, device_id)`, `role` (A2B for Alice, B2A for Bob), the status of §3.7 and timestamps.

Encrypting one message:

1. `SCKASend` (may draw).
2. The EC send key.
3. `mk = KDF_HYBRID(ec_mk, pq_mk)`.
4. Build the header plaintext.
5. Encrypt the body.
6. Encrypt the header.

§5.7 has the details. Decrypting is the reverse, with every state change applied only if the body authenticates (§5.8).

---
## 5. Triple Ratchet: every function

### 5.1 Classical ratchet KDFs (DR §7.2 with A2)

- `KDF_RK_HE(rk, dh_out)` = `HKDF(salt = rk, ikm = dh_out, info = RK_HE_INFO, 96)`, giving root key `[0..32]`, chain key `[32..64]` and next header key `[64..96]`. Plain `KDF_RK` is never used: every session has header encryption.
- `KDF_CK(ck)`: message key `mk = HMAC(ck, 0x01)`; next chain key `= HMAC(ck, 0x02)`.
- `GENERATE_DH()`: 32 random bytes `s` (one draw); the pair is `(s, X25519(s, 9))`.
- `DH(pair, pub)` = `X25519(pair.s, pub)`. An all-zero output aborts the operation, which then behaves as a failed decryption (§5.8).

### 5.2 Classical Double Ratchet with header encryption (DR §4, verbatim except where marked)

State, exactly DR §4.3 and §3.2:

- `DHRs` (key pair), `DHRr` (32 B or none), `RK`, `CKs`/`CKr` (32 B or none);
- `Ns`, `Nr`, `PN` (`u32`);
- `HKs`, `HKr`, `NHKs`, `NHKr` (32 B or none);
- `MKSKIPPED`, a map `(hk, n) → (mk, stored_ms)` (§5.9).

`RatchetInitAliceHE` and `RatchetInitBobHE` are exactly DR §4.4, with `SK = SKec`, `shared_hka = HK_A`, `shared_nhkb = NHK_B`, and Bob's key pair = the X25519 half of `SPK_B` (A4).

`RatchetSendKeyHE(state)`, the send half of DR §4.5 without the encryption:

```
state.CKs, ec_mk = KDF_CK(state.CKs)
ec_header = (dh = state.DHRs.pub, pn = state.PN, n = state.Ns)
hk = state.HKs
state.Ns += 1
return ec_header, hk, ec_mk
```

If `CKs` is none, the session cannot send yet; this is only possible for Bob before he has received, and setup prevents it, because `F` is always received first.

`RatchetReceiveKeyHE(state, hk_kind, header)`, DR §4.6 split so that randomness is drawn only after the body authenticates:

```
if hk_kind is SKIPPED(hk):
    ec_mk = MKSKIPPED.pop((hk, header.ec_n))       # absent → fail
    return ec_mk, no_followup
if hk_kind is NEXT:                                  # header opened with NHKr
    SkipMessageKeysHE(state, header.ec_pn)
    # first half of DHRatchetHE (DR §4.6):
    state.PN = state.Ns ; state.Ns = 0 ; state.Nr = 0
    state.HKs = state.NHKs ; state.HKr = state.NHKr
    state.DHRr = header.ec_dh
    state.RK, state.CKr, state.NHKr = KDF_RK_HE(state.RK, DH(state.DHRs, state.DHRr))
    followup = SECOND_HALF
SkipMessageKeysHE(state, header.ec_n)
state.CKr, ec_mk = KDF_CK(state.CKr)
state.Nr += 1
return ec_mk, followup
```

After the body has authenticated, `SECOND_HALF` runs. It draws 32 B:

```
state.DHRs = GENERATE_DH()
state.RK, state.CKs, state.NHKs = KDF_RK_HE(state.RK, DH(state.DHRs, state.DHRr))
```

The result is identical to DR §4.6. Moving the draw after authentication means a rejected message consumes no randomness.

`SkipMessageKeysHE(state, until)` is DR §4.6:

- if `Nr + MAX_SKIP < until`, it fails;
- otherwise, if `CKr` is set: `while Nr < until: CKr, mk = KDF_CK(CKr); MKSKIPPED[(HKr, Nr)] = mk; Nr += 1`.

`MAX_SKIP = MAX_SKIPPED_KEYS = 2000`.

### 5.3 Header-key trial (R4)

The candidate keys of a session are tried in this order:

1. `HKr` (kind `CURRENT`);
2. `NHKr` (`NEXT`);
3. then each **distinct** header key among the session's skipped EC keys, newest stored first (`SKIPPED(hk)`).

Opening the header under a key identifies the session; the body check of §5.8 decides the rest.

**Skipped keys first (build correction, 2026-11-29).** Whatever key `hk` opened the header, if `(hk, ec_n)` is in `MKSKIPPED` the message is treated as kind `SKIPPED(hk)` and uses that stored key. This is DR §4.6's order (`TrySkippedMessageKeysHE` before `DecryptHeader`). The trial order above only decides which keys are tried; a late message of the current chain opens under `HKr` but belongs to a skipped key. The first draft of this section missed it; the build's reordering test found it.

### 5.4 Reed-Solomon pieces (A6)

- **Field.** GF(2¹⁶) with reduction polynomial `x¹⁶ + x¹² + x³ + x + 1` (`0x1100B`) ⚑. An element is a `u16`; addition is XOR; multiplication is carry-less multiplication reduced by `0x1100B`. The integer `i` (0 ≤ i < 65536) denotes the element with the same bits. No constant-time requirement: every coded message is public (`ek`, `ct1`, `ct2`, header).
- **Pieces.** A message of `L` bytes has `k = ceil(L / 32)` source pieces. Source piece `i` is bytes `32i .. 32i + 32`, the last one padded with zero bytes. A piece is 16 symbols: symbol `j` = `u16(piece[2j .. 2j + 2])`.
- **Encoding.** For each column `j` (0..16), `P_j` is the unique polynomial of degree < `k` with `P_j(i)` = symbol `j` of source piece `i`, for `i = 0 .. k−1`.
  - Piece `m` for any index `m` (0 ≤ m ≤ 65535) has symbol `j = P_j(m)`, so pieces `0 .. k−1` are the source pieces (systematic).
  - The encoder emits indices `0, 1, 2, …` and wraps from 65535 to 0.
- **Decoding.** Any `k` pieces with distinct indices determine every `P_j` (Lagrange interpolation over those indices). The message is source pieces `0 .. k−1` concatenated, cut to `L` bytes. A piece whose index the decoder already holds is ignored.
- **Sizes**:

| Message | `L` | `k` |
|---|---|---|
| Braid header (`ek_seed ‖ hek`, no MAC) | 64 | 2 |
| `ek_vector` | 1152 | 36 |
| `ct1` | 960 | 30 |
| `ct2` (no MAC) | 128 | 4 |

- **Per message (A6).** `next_pieces(n)` returns pieces `start .. start + n − 1`, with `start` = the encoder's next index, and advances it by `n`.
- **Golden vectors**: for each `L` above, from a fixed byte pattern, pieces 0..k+3, and a decode from the last `k`.

### 5.5 ML-KEM Braid (Braid §2.5, transitions numbered as there; authenticator removed, R5; receiving epoch R2)

**States.** Every state has `epoch` (`u64`). Additional fields:

| State | Additional fields |
|---|---|
| `KeysUnsampled` | — |
| `KeysSampled` | `dk`, `ek_vector`, `hek`, `header_enc` |
| `HeaderSent` | `dk`, `ct1_dec`, `ek_enc` |
| `Ct1Received` | `dk`, `ct1`, `ek_enc` |
| `EkSentCt1Received` | `dk`, `ct1`, `ct2_dec` |
| `NoHeaderReceived` | `header_dec` |
| `HeaderReceived` | `ek_seed`, `hek`, `ek_dec` |
| `Ct1Sampled` | `ek_seed`, `hek`, `encaps_state`, `ct1`, `ct1_enc`, `ek_dec` |
| `EkReceivedCt1Sampled` | `encaps_state`, `ct1`, `ek_seed`, `ek_vector`, `ct1_enc` |
| `Ct1Acknowledged` | `ek_seed`, `hek`, `encaps_state`, `ct1`, `ek_dec` |
| `Ct2Sampled` | `ct2_enc` |

**Init.** `InitAlice() = KeysUnsampled(1)`. `InitBob() = NoHeaderReceived(1, header_dec = Decoder(64))`.

**Message.** `msg = (epoch, type, pieces)`, with `type` ∈ {`None` 0, `Hdr` 1, `Ek` 2, `EkCt1Ack` 3, `Ct1Ack` 4, `Ct1` 5, `Ct2` 6}. `Ct1Ack` is decoded but never sent: Signal's state machine does not send it, and receiving it changes nothing.

**`Send(state, n)`** returns `(msg, sending_epoch = state.epoch − 1, output_key)`:

- `n` is the number of pieces that fit (§7.3).
- In states whose message type carries data, `n ≥ 1`.
- In states that send `None`, the message has no pieces.
- `output_key` is `none` except where shown.

| State | Action | Next state | Draws |
|---|---|---|---|
| `KeysUnsampled` | `(dk, ek_seed, ek_vector) = KeyGen(64 B)`; `hek = SHA3-256(ek_vector ‖ ek_seed)`; `header_enc = Encode(ek_seed ‖ hek)`; send `Hdr`, `next_pieces(n)` | (1) `KeysSampled(epoch, dk, ek_vector, hek, header_enc)` | 64 |
| `KeysSampled` | `Hdr`, `header_enc.next_pieces(n)` | same | 0 |
| `HeaderSent` | `Ek`, `ek_enc.next_pieces(n)` | same | 0 |
| `Ct1Received` | `EkCt1Ack`, `ek_enc.next_pieces(n)` | same | 0 |
| `EkSentCt1Received` | `None` | same | 0 |
| `NoHeaderReceived` | `None` | same | 0 |
| `HeaderReceived` | `(encaps_state, ct1, ss) = Encaps1(ek_seed, hek, m 32 B)`; `ss = KDF_OK(ss, epoch)`; `ct1_enc = Encode(ct1)`; `Ct1`, `next_pieces(n)`; **`output_key = (epoch, ss)`** | (7) `Ct1Sampled(epoch, ek_seed, hek, encaps_state, ct1, ct1_enc, ek_dec)` | 32 |
| `Ct1Sampled`, `EkReceivedCt1Sampled` | `Ct1`, `ct1_enc.next_pieces(n)` | same | 0 |
| `Ct1Acknowledged` | `None` | same | 0 |
| `Ct2Sampled` | `Ct2`, `ct2_enc.next_pieces(n)` | same | 0 |

**`Receive(state, msg)`** returns `(receiving_epoch = msg.epoch − 1, output_key)` (R2). Only the rows below change anything; every other combination of state, `msg.epoch` and type does nothing.

| State | Condition | Action → next state |
|---|---|---|
| `KeysSampled` | `msg.epoch = epoch`, type `Ct1` | (2) `ct1_dec = Decoder(960)`, add pieces; `ek_enc = Encode(ek_vector)` → `HeaderSent(epoch, dk, ct1_dec, ek_enc)`. If `ct1_dec` already holds enough pieces, continue at once with transition (3) in the same call ⚑. |
| `HeaderSent` | `msg.epoch = epoch`, type `Ct1` | add pieces; if complete: (3) `ct1 = message()` → `Ct1Received(epoch, dk, ct1, ek_enc)` |
| `Ct1Received` | `msg.epoch = epoch`, type `Ct2` | (4) `ct2_dec = Decoder(128)`, add pieces → `EkSentCt1Received(epoch, dk, ct1, ct2_dec)`; if already complete, continue with (5) in the same call ⚑ |
| `EkSentCt1Received` | `msg.epoch = epoch`, type `Ct2` | add pieces; if complete: (5) `ss = KDF_OK(Decaps(dk, ct1, ct2), epoch)`; wipe and drop `dk` → `NoHeaderReceived(epoch + 1, Decoder(64))`; **`output_key = (epoch, ss)`** |
| `NoHeaderReceived` | `msg.epoch = epoch`, type `Hdr` | add pieces; if complete: (6) `ek_seed = h[0..32]`, `hek = h[32..64]`; `ek_dec = Decoder(1152)` → `HeaderReceived(epoch, ek_seed, hek, ek_dec)` |
| `Ct1Sampled` | `msg.epoch = epoch`, type `Ek` | add pieces to `ek_dec`; if complete: `ek_vector = message()`; if `SHA3-256(ek_vector ‖ ek_seed) ≠ hek` or FIPS 203 §7.2 modulus check fails → **error**; else (10) → `EkReceivedCt1Sampled(epoch, encaps_state, ct1, ek_seed, ek_vector, ct1_enc)` |
| `Ct1Sampled` | `msg.epoch = epoch`, type `EkCt1Ack` | add pieces; if complete: same checks; `ct2 = Encaps2(encaps_state, ek_vector)`; `ct2_enc = Encode(ct2)` → (9) `Ct2Sampled(epoch, ct2_enc)`. If not complete → (8) `Ct1Acknowledged(epoch, ek_seed, hek, encaps_state, ct1, ek_dec)` |
| `EkReceivedCt1Sampled` | `msg.epoch = epoch`, type `EkCt1Ack` | (12) `ct2 = Encaps2(encaps_state, ek_vector)`; `ct2_enc = Encode(ct2)` → `Ct2Sampled(epoch, ct2_enc)` |
| `Ct1Acknowledged` | `msg.epoch = epoch`, type `EkCt1Ack` | add pieces; if complete: checks; `ct2 = Encaps2(…)` → (11) `Ct2Sampled(epoch, Encode(ct2))` |
| `Ct2Sampled` | `msg.epoch = epoch + 1` (any type) | (13) → `KeysUnsampled(epoch + 1)` |

- `KDF_OK(ss, e)` = `HKDF(salt = 32 zero bytes, ikm = ss, info = BRAID_PROTOCOL_INFO ‖ ":SCKA Key" ‖ u64(e), 32)` (Braid §2.2).
- An **error** fails the whole message (§5.8).

### 5.6 Sparse Post-Quantum Ratchet with the PN-based cleanup (DR §5, §5.7 alternative; A5; R2, R3, R6)

**KDFs** (A2):

- `KDF_SCKA_INIT(sk)` = `HKDF(32 zero bytes, sk, SPQR_PROTOCOL_INFO ‖ "Chain Start", 96)`. It gives the root key and two chain keys `c1`, `c2`.
- `KDF_SCKA_RK(rk, key)` = `HKDF(rk, key, SPQR_PROTOCOL_INFO ‖ "Chain Add Epoch", 96)`. It gives the root key, `c1` and `c2`.
- `KDF_SCKA_CK(ck, ctr)` = `HKDF(32 zero bytes, ck, SPQR_PROTOCOL_INFO ‖ "Chain Next" ‖ u32(ctr), 64)`. It gives the next chain key `[0..32]` and the message key `[32..64]`.

DR §5.2 defines `KDF_SCKA_CK` as keyed by `ck` with `ctr`; DR §7.2's text, which repeats `KDF_SCKA_INIT`, is treated as an erratum (A2). Quote, §5.2: "*KDF_SCKA_CK(ck, ctr): Returns a pair (32-byte chain key, 32-byte message key) as the output of applying a KDF keyed by a 32-byte chain key ck to ctr concatenated with some unique constant*". §7.2 reads: "*salt: zero-filled 32 bytes, ikm: sk, info: SPQR_PROTOCOL_INFO followed by "Chain Start", length: 64*". §5.2 fixes the output order: chain key, then message key.

**State**:

- `RK`;
- `epoch`, the latest epoch with a key (`u64`);
- `sending_epoch`, `receiving_epoch` (`u64`);
- `PN` (`u32`);
- `chains`: `epoch → (send: (CK, N) or none, recv: (CK, N, last_used_ms) or none)`;
- `MKSKIPPED_PQ`: `(epoch, n) → (mk, stored_ms)`.

**Init.** `RK, c1, c2 = KDF_SCKA_INIT(SKscka)`. `epoch = sending_epoch = receiving_epoch = 0`, `PN = 0`. Alice (A2B): `chains[0] = (send (c1, 0), recv (c2, 0))`. Bob (B2A): `chains[0] = (send (c2, 0), recv (c1, 0))`.

**New epoch key `(e, key)`** from the Braid (either direction):

```
require e == epoch + 1
RK, c1, c2 = KDF_SCKA_RK(RK, key)
chains[e] = A2B ? (send (c1, 0), recv (c2, 0)) : (send (c2, 0), recv (c1, 0))
epoch = e
```

**SendKey(n_pieces)** returns `(msg, pq_pn, pq_n, pq_mk)`:

```
msg, s_e, out = braid.Send(n_pieces)
if s_e > sending_epoch:                    # always sending_epoch + 1
    PN = chains[sending_epoch].send.N ; chains[sending_epoch].send = none
    sending_epoch = s_e
if out: new epoch key(out)
chains[s_e].send.N += 1
chains[s_e].send.CK, pq_mk = KDF_SCKA_CK(chains[s_e].send.CK, chains[s_e].send.N)
return msg, PN, chains[s_e].send.N, pq_mk
```

**ReceiveKey(pq_epoch, pq_pn, pq_n)** returns `pq_mk` or fails. It uses header fields only (C1). The Braid sees the message's pieces only afterwards, in `ReceivePieces`.

```
require pq_epoch ≥ 1                       # C1; R2 would underflow
r_e = pq_epoch − 1                         # R2
if r_e > receiving_epoch:
    if chains[r_e − 1] exists with recv:   # C7: pq_pn always counts the sender's epoch r_e − 1
        SkipMessageKeysPQ(r_e − 1, pq_pn) ; chains[r_e − 1].recv = none
    # chains before r_e − 1 that were never sealed stay unsealed until they expire (R3, §5.9)
    receiving_epoch = r_e
    CapUnsealed()                          # Q-R2, §5.9
if (r_e, pq_n) in MKSKIPPED_PQ: return MKSKIPPED_PQ.pop((r_e, pq_n))
if chains[r_e] missing or chains[r_e].recv is none: fail
if pq_n ≤ chains[r_e].recv.N: fail        # Q-R10.5: used and not skipped; no key is derived
SkipMessageKeysPQ(r_e, pq_n − 1)           # R6: message n uses key n; keys are numbered from 1
chains[r_e].recv.N += 1                    # now == pq_n
chains[r_e].recv.CK, pq_mk = KDF_SCKA_CK(chains[r_e].recv.CK, pq_n)
chains[r_e].recv.last_used_ms = now_ms
return pq_mk
```

When `r_e = 0` (the first epoch), `r_e − 1` does not exist and nothing is sealed.

**ReceivePieces(msg)**, after the body has been opened (C1):

```
_, out = braid.Receive(msg)                # msg = (pq_epoch, pq_type, start, pieces)
if out: new epoch key(out)                 # out's epoch is pq_epoch, never r_e (C1)
```

A Braid error here still rejects the message (§5.8).

**Key independence (C1).** A message's `pq_mk` comes from chain `r_e = pq_epoch − 1`. A key that the same message's pieces produce belongs to epoch `pq_epoch`, both in `Send` (transitions 7 and 5 output `(epoch, …)` while `sending_epoch = epoch − 1`) and in `Receive`. `hp-session` asserts this on every message (`out.epoch ≠ the epoch whose chain keyed the message`), and a test covers a full epoch in both directions.

`SkipMessageKeysPQ(e, until)`:

```
if chains[e].recv is none: return
if chains[e].recv.N + MAX_SKIP < until: fail
while chains[e].recv.N < until:
    N += 1 ; CK, mk = KDF_SCKA_CK(CK, N) ; MKSKIPPED_PQ[(e, N)] = mk
```

**R6.** DR §5.6 calls `SkipMessageKeys(state, receiving_epoch, header.n)` and then derives key `N + 1`. Since the sender numbers messages from 1 (`N += 1` before deriving, §5.5), that receives key `n + 1` for message `n`. The reading here skips to `n − 1`, so message `n` gets key `n`, as the sender derived it. `PN` (a count) is used as given, because its keys are numbered `1..PN`.

### 5.7 Encrypting one message (DR §6.5 with header encryption and A3, A8)

Inputs: the device message `dm` (§7.1) and `n` (§7.3).

```
1. msg, pq_pn, pq_n, pq_mk = spqr.SendKey(n)                 # may draw 64 or 32
2. ec_header, hk, ec_mk = RatchetSendKeyHE(ec)
3. mk = HKDF(salt = pq_mk, ikm = ec_mk, info = TR_PROTOCOL_INFO, 32)      # KDF_HYBRID
4. H = ec_header.dh ‖ u32(ec_header.pn) ‖ u32(ec_header.n) ‖ u64(msg.epoch) ‖ u8(msg.type)
       ‖ u32(pq_pn) ‖ u32(pq_n) ‖ u16(start) ‖ u8(n)          # 60 bytes (§6.2)
5. P = pieces (32 n) ‖ u16(len(dm)) ‖ dm ‖ zero bytes to 299   # 299 bytes (C1)
6. C_b = AEAD(mk, nonce = 12 zero bytes, ad = session_ad ‖ H, P)         # 315 bytes
7. hint = DERIVE(SESSION_HINT, hk ‖ u32(ec_header.n), 8)
8. prefix = 0x11 ‖ hint                                                  # 9 bytes
9. C_h = AEAD(hk, nonce = C_b[303 .. 315], ad = prefix, H)                # 76 bytes (D1)
10. envelope = prefix ‖ C_h ‖ C_b                                        # 400 bytes
```

- `start` is the index of the first piece (0 if `n = 0`). `C_b[303 .. 315]` are the last 12 bytes of its 16-byte tag `C_b[299 .. 315]` *(D1: the last 12 bytes, not the first)*.
- Each `mk` encrypts exactly one message (A8). A debug assertion and a test check that a key is never used twice.
- **Header nonce (A8).** It is the last 12 bytes of the body's Poly1305 tag. Since `mk` is new for every message, tags are pseudorandom. The chance that two messages under one `hk` share a nonce is about `q²/2⁹⁷` for `q` messages under that key, so no flaw was found.

### 5.8 Decrypting one ratchet envelope

1. Parse: exactly 400 bytes, type `0x11`.
2. Find `(session, hk_kind)` (§6.3), and open `C_h` with `nonce = C_b[303 .. 315]` *(D1)*, `ad = prefix`.
3. Parse `H` (60 B). Reject if `pq_epoch = 0`, `pq_type > 6`, `n > 9`, or if a type without data (`None`, `Ct1Ack`) has `n ≠ 0` or `start ≠ 0`, or a type with data has `n = 0`.
4. Work on a **copy** of the session state, from header fields only (C1):
   - `ec_mk, followup = RatchetReceiveKeyHE(copy.ec, hk_kind, H)`;
   - `pq_mk = copy.spqr.ReceiveKey(pq_epoch, pq_pn, pq_n)`;
   - `mk = KDF_HYBRID(ec_mk, pq_mk)`.
5. Open `C_b` with `mk`, `ad = session_ad ‖ H`. Parse `P`: the first `32 n` bytes are the pieces, then `u16` length, `dm`, and zero padding (non-zero padding or a length beyond `299 − 32 n − 2` → reject).
6. `copy.spqr.ReceivePieces((pq_epoch, pq_type, start, pieces))` (§5.6).
7. **Success**: run `followup` (§5.2; may draw 32), replace the state with the copy, return `dm`.
8. **Any failure** in steps 3–6 (header parse, skip limit, AEAD, padding, Braid error, all-zero DH): discard the copy. The state is unchanged and nothing was drawn. The envelope counts as undecryptable for that session, and the transcript gets no `KEY` record for it *(Q-R1)*.

### 5.9 Skipped keys and expiry

- Classical skipped keys are stored as `(session_id, chain = 1, epoch = u64 of hk[0..8], n)`. Post-quantum ones as `(session_id, chain = 2, epoch, n)` (M1a `skipped_key`). Both are sealed, each with `expires_ms = stored + SKIPPED_KEY_LIFETIME` (30 d, HLD §6.2).
- **Per call**: at most `MAX_SKIP` (2000) per skip call, per chain (HLD §17).
- **Per session**: at most `SKIPPED_PER_SESSION_MAX` (4000 ⚑) in total; when a skip would exceed it, the oldest stored keys of that session are deleted first.
- **Expiry**: keys past `expires_ms` are deleted by `session_tick(now_ms)`. Unsealed post-quantum receive chains (R3) whose `last_used_ms` is older than 30 d are deleted. *(Build correction, 2026-12-23: the build also deleted the chain of the epoch to come, which no message had used yet, and a chat without a message for 30 days was then dead in that direction.)* A session keeps at most `PQ_UNSEALED_CHAINS_MAX` (8 ⚑) unsealed receive chains, oldest deleted first.
- **Precisely** *(Q-R2, Q-R3)*:
  - every time limit of this spec (skipped keys and unsealed chains, 30 d; `seen_envelope`, 30 d, §6.3; held envelopes, fragments and held chunks, 72 h, §6.4–§6.6) is applied by `session_tick` and only there, with no lazy check anywhere else. An entry is deleted when `now_ms − stored_ms > limit`;
  - a receive chain is **unsealed** when its epoch is `< receiving_epoch` and its `recv` is still set. Its `last_used_ms` starts at the chain's creation;
  - `CapUnsealed()` runs right after `receiving_epoch` advances (§5.6): while more than `PQ_UNSEALED_CHAINS_MAX` chains are unsealed, the one with the lowest epoch loses its `recv`.
- Every deletion is secure (M1a §2.7).
- *As built in M1 (D8):* skipped keys are kept inside the device's sealed `engine_state` blob, not in `skipped_key` rows (§11).

### 5.10 State serialisation (`hp-wire` type `SessionState`, sealed in `session.state_sealed`)

Version byte `0x01`, then fields in this order:

- **Session**: `status u8`, `role u8`, `peer_account 32`, `peer_device 16`, `session_ad 32`, `setup_id 16`, `created_ms u64`, `last_recv_ms u64`, `last_send_ms u64`.
- **Classical ratchet**: `DHRs.s 32`, `DHRr opt32`, `RK 32`, `CKs opt32`, `CKr opt32`, `Ns u32`, `Nr u32`, `PN u32`, `HKs opt32`, `HKr opt32`, `NHKs opt32`, `NHKr opt32`.
- **Post-quantum ratchet**: `RK 32`, `epoch u64`, `sending_epoch u64`, `receiving_epoch u64`, `PN u32`, `chain_count u8`, then each chain: `epoch u64`, `send opt(CK 32 ‖ N u32)`, `recv opt(CK 32 ‖ N u32 ‖ last_used_ms u64)`.
- **Braid**: `tag u8` (the 11 states in the order of §5.5, 0–10), `epoch u64`, then that state's fields in table order:
  - fixed-size byte fields as is (`dk` as its 64 B key-generation seed, *D8*: the libcrux `KeyPairBytes` cannot be wiped, so it is rebuilt from the seed when needed; `encaps_state` `encaps_state_len()` B);
  - an encoder as `L u16 ‖ data L ‖ next u16`;
  - a decoder as `L u16 ‖ count u16 ‖ count × (index u16 ‖ piece 32)`.

`optN` is `0x00`, or `0x01 ‖ N bytes`. *As built (D8):* the classical and post-quantum skipped keys follow the chains inside the blob (`count u32`, then each key with its `stored_ms`), instead of rows of `skipped_key`. From version `0x03` *(§3.7, 2026-12-23)* the session's own fields end with `number u64`, `known u64` (its setup's), `carried u32`, `step u8`, `leaving` (`0x00`, or `0x01 ‖ days u32`) and `forgotten u8`; a `0x02` state is read with all of them 0. The exact layout is `crates/hp-session/src/state.rs`, with the golden vector `crates/hp-session/tests/vectors/session_state.hex`.

The serialisation is local to one implementation: the reference never persists. Its golden vector and its fuzz target are Rust-only.

---

## 6. Envelopes (HLD §6.3)

### 6.1 Types

*(2026-12-24, orch, issue #1, 8015132239 and 8015575330: one change of the wire format, with the list of a setup's fragments (§6.4) and the cover (§6.7). Built on `orch/cover`.)*

An envelope is **400 B** (`ENVELOPE_LEN`). In a `msg` bundle it travels under a cover of 8 B (§6.7), which makes the bundle's payload of 408 B. A `Flow` frame (M3 §6.7) carries it bare, inside the link's encryption, and so does the harness (Q6).

Byte 0 is the type. It says the version, too: another layout gets another value.

| Type | Name | Layout |
|---|---|---|
| `0x11` | ratchet message | §5.7: `prefix (9) ‖ C_h (76) ‖ C_b (315)` |
| `0x12` | content chunk | §6.6 |
| `0x13` | fragment of a setup message | §6.4 |
| `0x14` | fragment of a contact request | §6.4 |
| `0x15` | fragment of an invite bundle (M3 V8, on the LAN) | §6.4 |
| `0x16` | `ReintroNotice` (M5a §6.3), always one fragment | §6.4 |

Other values are rejected, so nothing of an older layout is read as a new one.

### 6.2 Ratchet envelope fields

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | type = `0x11` |
| 1 | 8 | `hint` |
| 9 | 76 | `C_h`: `H` (60 B, §5.7) and tag |
| 85 | 315 | `C_b`: `P` (299 B: pieces, length, `dm`, padding) and tag |

Every ratchet envelope has this layout; neither the content length nor the state of the key exchange is visible (C1).

### 6.3 Hint and lookup

- `hint = DERIVE(SESSION_HINT, hk ‖ u32(n_ec), 8)`. It changes with every message, and only holders of `hk` can link two hints.
- **Index.** Each device keeps an in-memory map `hint → (session_id, hk_kind)`, rebuilt when the store opens. It holds, for each session:
  - `HKr` with `n_ec` in `[Nr, Nr + HINT_WINDOW)`;
  - `NHKr` with `n_ec` in `[0, HINT_WINDOW)`;
  - each skipped `(hk, n)`.

  `HINT_WINDOW` = 32 ⚑. The map is updated after every state change.
- **Lookup order**:
  1. every index entry for the hint;
  2. then trial decryption of the header with every session's candidate keys (§5.3), sessions in order of `last_recv_ms`, newest first.

  The first key that opens the header wins. HLD §6.3 measures 2 µs per attempt.
- **Duplicates.** Before any of this, an envelope whose `BLAKE3(envelope)[0..16]` is in `seen_envelope` is dropped (`dup`). An envelope enters `seen_envelope` only once it was consumed: decrypted (`ok`), or stored as held, a fragment or a chunk (`held`). One that failed (`undecryptable`, a reason code) is not recorded and may be delivered again, for example after the skip limit has moved (build clarification, 2026-11-29). Nor is one that would have been held but was dropped, since its limit was reached (`HoldFull`; §6.4–§6.6): it can come again when there is room. Nor is what was held and went unused: the fragments of an object and the chunks of content that go before they are complete leave `seen_envelope` in the same step, so the same bytes can come again. Each entry stores the time it was added. `session_tick` deletes entries with `now − added > 30 d`; there is no lazy check *(Q-R3)*. An envelope delivered again after its entry was purged is processed as new.
- **What found no room comes again by itself** *(orch, issue #1, 8006059138)*. The session layer keeps nothing of it, but the device keeps its bundle, as a carrier, in the relay store, and hands it to the session layer once more when there may be room: a chunk once its pointer is here, a ratchet envelope or a fragment once there is a free place, or once a session is there whose hint fits the envelope. Whatever moves a session's hints on (`HINT_WINDOW`) starts another round, a message that opens on its own way included, and a round is repeated until nothing more fits. **It still counts for the bringer that it came from** (§6.4 to §6.6), not for nobody, or one could fill all the places by way of the store *(the Stand-in, issue #1, 8094356655; 2026-12-26)*; only after a restart is it nobody's. If a claim is proven meanwhile (M1a §6.9), it counts for the proven account, as what is held does. (`Input::NoRoom`, `Input::GiveAgain`; after a start, every bundle on one of the device's own tags that its relay store holds waits like that.)
  - *Why it isn't just forgotten,* for the next offer to bring it: that works as long as a holder is near, but the device's summary would then lack a bundle that a neighbour has just handed over, and a refusal would name it. Either would tell the neighbour that the bundle was for this device. Held and listed, it looks like any other that is carried.
  - One for which the relay store has no room either is forgotten, and one without postage always is (M4 §15.15). The next offer brings those again, since a holder keeps a bundle until its ack or its end.

### 6.4 Fragments (setup messages and contact requests)

**Fragment 0 says what the others have to be** *(orch, 8014992807, 8014997816, 8015132239; before, one made-up fragment before each copy kept a setup out for good, at 9 bundles in 3 days)*.

Fragment 0:

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | type, `0x13` to `0x16` |
| 1 | 8 | `object_id` |
| 9 | 1 | `index` = 0 |
| 10 | 1 | `count`, `1..=33`; 1 for type `0x16` |
| 11 | 2 | `total_len`, the object's length |
| 13 | 12 (`count` − 1) | the list: `h_1 ‖ … ‖ h_(count − 1)` |
| then | 387 − 12 (`count` − 1) | the first bytes of the object |

Fragment `i`, `1..=32`:

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | type, as in fragment 0 |
| 1 | 8 | `object_id` |
| 9 | 1 | `index` = `i` |
| 10 | 390 | the next bytes of the object |

- `h_i = DERIVE(SESSION_FRAGMENT, type ‖ u8(i) ‖ the 390 bytes of fragment i, 12)`.
- `object_id = DERIVE(SESSION_OBJECT_ID, fragment 0 without its object_id: byte 0 ‖ bytes 9..400, 8)`. So it covers the type, `count`, `total_len`, the list and the first data, and fragment 0 checks itself.
- `count` is the smallest that holds the object: 1 if `total_len ≤ 387`, else `1 + ceil((total_len − 387) / 378)`. `total_len ≥ 1`. Fragment 0 with any other `count` is `Malformed`, and so is an object whose padding (after `total_len`, in the last fragment, or in fragment 0 if there is only one) isn't zero. The longest object has 12 483 B.
- **Sizes:** a setup with a contact 7 176 B, 19 fragments (15 B to spare); a contact request 9 326 B (its body is 24 B longer, M1a §6.6), 25; an invite bundle 7 185 B, 19 (6 B to spare); a `ReintroNotice` 266 B, 1.
- **What 96 bits are for.** A second 390 B with the same `h_i` costs 2⁹⁶ hashes, and a second fragment 0 with the same `object_id` 2⁶⁴. All that either gains is that one setup doesn't open.

**Receiving**

- **An object is checked** once its fragment 0 is here, and *unchecked* before.
- **Unchecked: each bringer's fragments by themselves.** They are held by (type, `object_id`, bringer), so nobody's made-up ones touch those that came over another link. For one `index` up to `HELD_FRAGMENTS_PER_INDEX` (4) different ones are held, and `FRAGMENTS_UNCHECKED_MAX` (64) in one such object. One more finds no room (`HoldFull`, §6.3).
- **When fragment 0 comes,** from any bringer, and fits its `object_id`: every unchecked object with this type and `object_id` ends, whoever brought it. Of what fits the list one fragment stays for each `index`, the one that came first; the rest goes and leaves `seen_envelope`. What had found no room is worth another try now (§6.3).
  - *Whose it is then:* whoever brought most of the fragments that stay, fragment 0 included. A copy that doesn't stay counts for nobody: otherwise a contact who carried a setup could bring its copies again, take it over and push it out within its own share *(the reference, 8021316714 point 7)*. With a tie it goes to the one of them whose first fragment that stays came first.
  - *Its place:* the unchecked objects end first, and their places are free. Then the checked one counts as a new object of its owner, by the rules below. Whoever brought more than fragment 0 had an unchecked object, whose place is free now. So something is drawn only if the owner brought fragment 0 alone: when its share is full with other objects, or when it's an account and accounts own 48 already.
  - *What nobody is known to have brought* counts for nobody. If only such fragments stay, the object is nobody's. "First" is by arrival, over all bringers' objects.
  - *Complete at once* *(Q-CB-3)*: an object that is complete when its fragment 0 comes (one of a single fragment, or all others were here) takes no place, draws nothing and counts in no share. The unchecked ones with its type and `object_id` end all the same, and what had found no room is worth another try.
  - *Its times:* its first fragment is the earliest one that stays, for the 144 h. The 72 h count from the latest arrival among those that stay, fragment 0 included.
- **Checked:** a fragment that comes is compared with the list at once.
- **The order of the checks,** and what `RECV` says. Nothing here ends or changes an object unless it says so, and an object that ends has no record of its own.
  1. The cover (§6.7), then `seen_envelope` (`dup`).
  2. The type has to fit the tag in slot 0, by the table in §6.7; otherwise `Malformed`. So nobody can bring a setup under a public link's tag and take a place among the 64 with it.
  3. `index` ≤ 32, and 0 for type `0x16`; otherwise `Malformed`.
  4. Fragment 0: `count` and `total_len` as above, otherwise `Malformed`; then its `object_id`, otherwise `undecryptable`. Either way it isn't kept, and the unchecked objects stay as they are.
  5. Another fragment of a checked object: one with `index ≥ count` or another hash than the list's is `undecryptable`, and neither kept nor seen.
  6. Another fragment of an unchecked object, or of none yet: its limits and the shares below, otherwise `HoldFull`.
  7. What is kept is `held`, or completes the object and has that one's result.
- When all `count` are here, the object is put together, cut to `total_len` and handed to §3.4 (`0x13`), M1a §6.5 (`0x14`), M1a §6.3 (`0x15`) or M5a §6.3 (`0x16`).
- A completed object's fragments are deleted, whatever the result *(Q-R4)*.
- **Setup replay** *(Q-R5)*: the `seen_setup` check (§3.6) comes right after the setup message is decoded. A replay writes only `RECV <last fragment ref> dup`, and that fragment is not added to `seen_envelope`.
- **A completed setup that gives no session** leaves its fragments unseen too, the last one included, whatever the reason: it doesn't decode, its prekey is gone, a check of §3.4 fails, it is refused, it is held or finds no place (M5a §2.5 step 6). So the same setup can complete again. One that gave a session, now or before (`ok`, `dup`), keeps them seen. The setup inside a contact request counts as one here, where the session opens it (§13.4). Two objects never get as far as a setup, and are `Malformed` with their fragments still seen, but for the one that completed them: one whose padding isn't zero, of any type, and a contact request that doesn't decode. The same bytes can never be anything else *(Q-CB-12)*.
- Incomplete objects are dropped by `session_tick` when `now − arrived > BUNDLE_MAX_LIFETIME` (72 h), `arrived` being the arrival of the last *new* fragment (one that is here already isn't new; in an unchecked object every one that is kept is, a second one for an `index` too, Q-CB-6), so copies add up *(orch, 7990432337)*; there is no lazy check *(Q-R3)*. And an object ends when `now − (its first fragment's arrival) > FRAGMENT_OBJECT_LIFE` (144 h), whatever came since *(orch, 8014992807)*: with a new one every three days, an object of 64 could stay for 189 days. Their fragments leave `seen_envelope` in the same step: a copy of the setup sent later (§3.7 rule 4) has the same bytes, and must be able to complete *(build correction, 2026-12-23)*.
- **Pending objects have shares** *(orch, issue #1, 7995989137 and 8005749734)*. At most `FRAGMENT_OBJECTS_MAX` (64 ⚑) are pending, and at most `FRAGMENT_OBJECTS_PER_LINK` (16) of them from one *bringer*: the account of a bound link (M4 §15.15), or else the link. A checked and an unchecked object count alike. A fragment that fits a checked object always finds room.
  - **Contact requests (`0x14`) and invite bundles (`0x15`) have places of their own** *(the reference, 8021316714 point 4)*, `FRAGMENT_OBJECTS_INVITES` (32), at most 16 of them from one bringer, and take none of the 64. The type decides, whatever the tag was *(Q-CB-8)*. Whoever has a public link can make up what passes the cover of its tags. With shared places, one public link let anybody push out the setups of contacts. In the 32 accounts and links count alike: no account's object is safe, and there are no 48. The rest of the rules is the same.
  - **Whose an object is** *(orch, 8014797947 point 2)*: an unchecked one is its bringer's. A checked one is whoever's brought most of its fragments that are kept, account or link alike; with a tie it stays whose it was. A fragment that is here already counts for nobody who brings it again. Only a new fragment can change whose it is, and only between whoever brings that one and the owner. A full share takes over nothing, and no takeover makes a 49th object of accounts; who was kept from one by that doesn't get the object later by itself. It isn't stored: after a restart an object is nobody's, and counts as a stranger's until somebody brings a new fragment. What several brought of an unchecked object is then one object, also if it holds more than one bringer's could. An envelope of which nobody knows who brought it changes nothing, and what such ones bring of an unchecked object is held together and is nobody's.
    - *Before,* it was the bringer's of the last new fragment, or for good an account's. One fragment that the device lacked got a setup into one's own share, where each object of one's own might push it out: about 1 in 181 for each bundle with 12 fragments here, and without any postage over a bound link.
  - **Accounts own at most `FRAGMENT_OBJECTS_ACCOUNTS` (48) of the 64 together,** so 16 always stay for links *(orch, 8014992807 point 3; four contacts could keep every other setup out for months)*.
  - **A new object from a bringer whose share is full** takes the place of one of its own.
  - **A new object of an account while accounts own 48** takes the place of one of the account that owns the most of them, of any of those if several do; of one of its own if none owns more than it does. So whoever takes many places loses them to those who have few.
  - **Any other new object while all 64 are taken** takes the place of one that no account owns. There always is one.
  - **Which one goes is drawn,** and only then is anything drawn. The candidates are those that may go, in ascending order of their `object_id` (as bytes). Between two with the same one: by type, then by bringer, accounts (as bytes) before links (as numbers), and nobody's last. One of which `n` different fragments are here has the weight `w = 720720 / min(n, 16)`, a whole number for each `n`. `W` is the sum of the weights. Take 8 bytes from the generator, with a single candidate as well, as a big-endian number `x`, and let `x = x mod W`. For an unchecked object `n` is the number of different `index` that **all** unchecked objects with its type and `object_id` have together *(the reference, 8021316714 point 6: a setup that comes over four links is four objects with few fragments each until fragment 0 is here)*. Then go through the candidates in their order: if `x < w`, this one goes; otherwise `x = x − w`, and on to the next. There is no second draw: `W` is at most 64 × 720 720, less than 2²⁶, so the modulo favours no object by more than 2⁻³⁸.
  - **What goes** leaves `seen_envelope` with all its fragments.
  - **Why drawn.** With "the fewest fragments first", somebody on the same relay keeps 15 objects of 18 fragments there, and from then on each single first fragment pushes out a setup that waits for its last pieces. By time alone, 16 single fragments do. Drawn, a setup is hit by chance only, and the further along it is, the less often.
  - **What it costs to keep a setup out,** in bundles with postage: one setup of 19 fragments with its copies, 30 % loss, the attacker on the same relay and without loss. Real runs of the code, 60 each: how many of the 60 setups opened (more is better) after 270 bundles at once, and then so many an hour.

    | Bundles an hour after that | 1 | 2 | 4 | 8 | 16 | 64 | 128 | 256 |
    |---|---|---|---|---|---|---|---|---|
    | the fewest fragments first | 51 | 35 | 19 | 6 | 6 | 5 | 2 | 0 |
    | drawn (built) | 60 | 60 | 60 | 57 | 56 | 41 | 34 | 24 |

    With single fragments only, 60 an hour and nothing at first, 60 of 60 open with the fewest first and 51 of 60 drawn. Before the shares, 64 bundles in 72 h kept out every setup over any link. *From a model, not from runs:* to keep out 9 in 10 drawn takes about 260 an hour, since the attacker's own objects are hit too and have to be built again.
    *With the new rules, 2026-12-24:* the same numbers, over a bound link as over a relay's. That is an attacker on whose own link the setup comes. Over another link, 3 000 objects after one real fragment, from a stranger or a contact, no longer touch the setup.
  - **What it doesn't stop:** somebody who pays for more than about 256 bundles an hour over the same relay. Or who brings most of the setup's own fragments, before anybody else does: a contact on a bound link then pays nothing for the objects that push it out, but has to do so again with each copy. And a relay that simply doesn't carry the setup. None of them touches what mostly comes over another link, unless all 64 are taken, and what an account owns never goes for a stranger's. **And whoever has a public link can fill the 32 places of requests** with 16 objects over each of two relays, and so delay or push out others' requests to this device. That costs postage and lasts as long as they pay; no setup of a contact is touched.
- A fragment (since the rules above only one beyond the limits of an unchecked object), a held envelope (§6.5) or a chunk (§6.6) that finds no room is not kept and not marked as seen (`HoldFull`), so the same bytes can come again: marked, a setup that came while the 64 were taken could never complete, not by any of its copies *(orch, issue #1, 7989174512)*.

### 6.5 Envelopes that match no session

- A ratchet envelope that no session opens is **held**: at most `HELD_ENVELOPES_MAX` (1000 ⚑) per device, at most 72 h (deleted by `session_tick`, Q-R3; it leaves `seen_envelope` with that, as fragments and chunks do, so its bundle can come again once the setup is there). It may belong to a session whose setup is still in flight (§3.7: Alice sends at once).
- After each new session is established, held envelopes are retried against it, in arrival order.
- **At most half of the 1000 come from one bringer** (§6.4) *(the Stand-in, issue #1, 8093602026 point 2; orch, 2026-12-26)*, an own device excepted. Over a bound link they cost a contact nothing, and one could fill them all.
- An envelope beyond the limit finds no room (`HoldFull`, §6.3). **It is worth another try once a session is there whose hint fits it** (§6.3), whether or not there is a free place: it needs none then. Before, a first message that came before its setup, while the places were full, waited for a place until it ran out.
- **What came under an invite's tag has places of its own** *(orch, 8022243490 point 2)*. A joiner's first messages and its manifest come under that tag, before the session is there (M4 §15.21). But whoever has a public link can make up envelopes that pass its cover. So these take none of the 1000: at most `HELD_ENVELOPES_INVITES` (128 ⚑) are held, and at most half of them from one bringer (§6.4). 128 are four for each of the 32 requests that can be pending. What came under a reply tag counts towards the 1000. Those of both places are retried together, in the order in which they came *(Q-CB-8)*. Who brought one isn't stored; after a restart it counts as nobody's, and towards the whole only. With two links and enough postage somebody can still fill these places, and joiners' first messages then wait until there is room; what contacts write is no longer touched.
- A setup held as `UnknownInitiator` (contact mode, the initiator's manifest not yet known) is retried when a manifest arrives, under the same limits.
- Nothing about a failed or held envelope is reported to anyone.

### 6.6 Content chunks (§7.2)

| Offset | Len | Field |
|---|---|---|
| 0 | 1 | type = `0x12` |
| 1 | 16 | `content_id = DERIVE(SESSION_CONTENT_ID, CK, 16)` (§7.1, C4) |
| 17 | 2 | `index`, `< count` |
| 19 | 2 | `count`, `≥ 1` |
| 21 | 379 | `AEAD(K_c, nonce = 8 zero bytes ‖ u32(index), ad = bytes 0..21, 363 B of data)` |

- Each chunk carries 363 B of the content object.
- *(In place, M5a; M1a §6.9.)* **An unproven session** (an accepted request whose claim to an account no manifest has proven yet) stands under an account id of its own here, while its associated data and message ids use the claimed account from the start (§3, §8). Of its content only a manifest and a link binding are taken; the rest is held, sealed, within the limits of M1a §6.9, and an ack or an ephemeral object is dropped. A ratchet envelope whose content finds no room is not taken: the session stays as it was, nothing acknowledges it, and its result is `HoldFull`: it takes none of the places of §6.5, which all sessions share, and comes again as in §6.3 once the claim is settled. An object that came as chunks waits as its chunks. When the claim is proven the session gets the account's id and joins the other sessions with that device under the rules of §3.7, its number counting for that device from then on, the pending fragment objects its bound link brought count for that account (§6.4), the link bindings enter the account's graph, and what was held is taken in the order it came.
- Whoever takes the cover off (§6.7: a contact of the receiver) sees a chunk's `content_id`, `index` and `count`, and can send another in its place, which comes first. So a chunk counts only once it opens *(Stand-in, issue #1, 8006041028; orch, 8006059138)*:
  - **The pointer is here.** A chunk is opened when it comes, with the pointer's `CK`. One whose `count` isn't the pointer's, whose `index` isn't below it, or that doesn't open, is neither kept nor seen (`undecryptable`). One that opens is `held`; if there is one for its `index` already, it isn't kept a second time.
  - **The pointer isn't here yet.** Nobody can say which chunk is the author's. Up to `HELD_CHUNKS_PER_INDEX` (4) different envelopes are held for one `content_id` and `index`, and at most `HELD_ENVELOPES_MAX` (1000) of all contents without a pointer together, at most half of them from one bringer, as in §6.5. One more finds no room (`HoldFull`, §6.3), and none that is there goes for it. Chunks that came under an invite's tag have places of their own here too *(orch, 8022243490 point 2)*: `HELD_CHUNKS_INVITES` (1 500 ⚑) instead of the 1000, at most half of them from one bringer, as in §6.5. `HELD_CHUNKS_PER_INDEX` counts over both *(Q-CB-8)*. A joiner's manifest is 46 chunks with one device, so that's one for each of the 32 requests.
  - **When the pointer comes,** each chunk held for it is tried as above. For each `index` the first that opens stays, in the order in which they came. The others go and leave `seen_envelope`. What had found no room is worth another try now (§6.3).
  - **A pointer never goes because of a chunk that doesn't open.** So made-up chunks delay content for as long as its pointer isn't here, and no longer.
- **What unfinished content may take.** Chunks whose pointer is here don't count towards the 1000. The contents of one author (`sender_account`: a forward's is the contact's, M5a §4.5) whose pointer is here take at most `PENDING_CONTENT_MAX` (768 KiB) together, 400 B for each pointer and each chunk: more than ten of the longest contents there can be. When a pointer or a new chunk goes beyond that and doesn't complete its content, contents of that author go, with their pointer and all their chunks, until it fits: the one first that got nothing new for the longest time (then the smaller `content_id`), and never the one that just did. So whoever announces what never comes loses contents of their own only.
- **Times** (`session_tick`, Q-R3). The chunks of a content without a pointer go when `now − (first chunk's arrival) > 72 h`. With the pointer here they stay as long as the pointer, and that goes, with its chunks, when `now − (arrival of the last new chunk, or of the pointer) > BUNDLE_MAX_LIFETIME_MAILBOX` (30 d): nothing of it can still be on its way then. A pointer had no end before.
- A pointer whose `content_len` is above `CONTENT_OBJECT_MAX_LEN` (65 580 B: 13 + 4 × 8 + 65 535) is dropped, since no content object is that long. A block and the removal of a contact or a device take the pending contents of it along.

### 6.7 The cover

*(Orch, issue #1, 8015575330 and 8015953990, on a proposal of the cloud helper, 8015535518.)* Every envelope in a bundle is covered with a key of the tag that the bundle goes under (slot 0). Whoever carries it and doesn't have the secret behind that tag sees tags and random bytes: not whether it is a message, a new session, a contact request or a piece of long content, no `object_id`, no `content_id`, no `count`.

**Building**, when the bundle is built, with its five tags fixed:

```
K         = DERIVE(ENVELOPE_COVER, u8(kind) ‖ secret (32) ‖ ctx (16) ‖ u64(epoch), 64)
k_s, k_e  = K[0..32], K[32..64]
s         = BLAKE3_keyed(k_s, tags (5 × 8) ‖ envelope (400))[0..8]
payload   = s ‖ (envelope ⊕ BLAKE3_keyed_xof(k_e, s, 400))                 # 408 bytes
```

| Slot 0 is | `kind` | `secret` | `ctx` | `epoch` | Who can take it off |
|---|---|---|---|---|---|
| a device tag | 1 | the account's `tag_key` | `device_id` | the tag's | the account's own devices and its contacts |
| an account tag | 2 | the account's `tag_key` | zero | the tag's | the same |
| an invite tag (a contact request) | 3 | the invite's seed | zero | 0 | everybody who has the link |
| a reply tag, of a single-use link too | 4 | `reply_key` (M1a §6.6) | zero | 0 | the two ends |
| the LAN tag of an invite bundle | 5 | the invite's seed | zero | 0 | everybody who has the link |

- **What may come under which tag, and at whom** *(orch, 8022243490 point 2)*. A row for the tag is in the table of those devices only, and anything else under it is `Malformed`:

  | Slot 0 is | In whose table | Envelope types |
  |---|---|---|
  | a device tag | that device | `0x11` ratchet, `0x13` setup, `0x16` reintroduction; `0x12` chunk: what one own device sends another goes under its device tag, chunks too (M5a §4.1) *(in place, found by the network tests, 2026-12-25)* |
  | an account tag | every device of the account | `0x12` chunk, `0x16` reintroduction |
  | an invite tag | the inviter's devices that listen on it (M1a §6.8), **never a joiner's** | `0x14` request; `0x11` and `0x12`: the joiner's first messages, manifest, prekey record and key set, until it has the inviter's address key set |
  | a reply tag | the requesting device | `0x11` and `0x12`: the acknowledgement, and the inviter's manifest, prekey record and key set, until it has the requester's |
  | the LAN tag of an invite bundle | a joiner that waits for the bundle, never the inviter | `0x15` |

  - *A joiner doesn't listen on the invite's tag.* With a reusable link it would take other people's requests into its 32 places. It gets the bundle under the LAN tag, or from an anchor (M4 §15.4).
  - *A setup never goes under an invite's or a reply tag.* The rows of a setup to a contact whose address key set isn't here yet wait, unbuilt, until it is. Before, they took the contact's stored tag like any other row, and only one device there can do anything with that one. *To be held by a test:* a first contact with two devices on either side; in the end every device has a session with each of the others, and no row is left waiting *(orch, 8022484347)*.
  - *What the tag doesn't say:* which session opens an envelope. A contact that hasn't the set yet writes in its session under the invite's tag.
- **There is no other kind** of tag in slot 0 of a bundle with an envelope. A mailbox tag is only ever in slots 1 to 3, and the key is that of slot 0 there, too. An own device that is behind the own set is addressed, and covered, with the key that it knows (M5a §4.3).
- **The order when a bundle is built:** the five tags first, with `ack_t` in slot 4; then the cover, which needs them; then `bundle_id`, which covers both; then the postage, which is over `bundle_id`.
- **Nothing is drawn, and nothing has to be counted.** `s` is a synthetic nonce over the tags and the whole envelope. Tags that aren't used are drawn for each bundle, so the same envelope in two bundles gives other bytes even on the same day, unless all five tags are the same. If two different inputs ever had the same `s` under one key (likely only after about 2³² of them), it would show the exclusive or of two envelopes, which are ciphertext themselves, or a setup's public values.
- **Why `epoch` and `ctx`.** The key of one day or one device says nothing about another's.

**Taking it off**, before anything else, the look into `seen_envelope` included:

1. The tag in slot 0 gives `kind`, `secret`, `ctx` and `epoch`: the device has a table of its own tags, for each of its keys and every epoch from `COVER_KEY_HOLD` back to 3 ahead.
2. `envelope = payload[8..] ⊕ BLAKE3_keyed_xof(k_e, s, 400)`; `s` is computed again and compared in constant time.
3. If it doesn't fit, or slot 0 isn't in the table, nothing is kept, counted or reported, and the bundle is carried on like any other. It isn't an envelope that didn't open: no session sees it.

- **The old `tag_key`s are kept longer for this.** A bundle that waited at a mailbox can be 30 days old and still go under a set that was replaced since. Today it opens, because the mailbox tag in slots 1 to 3 says whose it is. With the cover the device needs the old `tag_key` as well. **But the `tag_key` itself isn't kept** *(orch, 8021037570 point 2: with it, whoever takes the device later could compute the tags of every device of the account for every day)*. With the change of the set, the device writes finished rows, and the old `tag_key` goes with the old set when that is no longer listened on, as before (`AKS_OLD_LISTEN`, M1a §8.3). *(In place; it was to go at once, but the rules for two devices that change the set at the same time look at the older sets, M5a §4.3, and a device linked meanwhile gets the set.)* The rows:
  - one row for its device tag and one for the account tag, for each epoch on which something under the old set can have been built and can still come: from 31 before to the last one on which the old tags are listened on (`AKS_OLD_LISTEN`), and one more for a sender whose clock is ahead. A row is `tag (8) ‖ k_s (32) ‖ k_e (32)` and its epoch, sealed. These are at most 74 rows.
  - The old tags are listened on from these rows as well.
  - The row of epoch `e` is deleted at the first upkeep tick after epoch `e + 31` (`COVER_KEY_HOLD`). So nothing new can ever be computed from them, and it gets less every day.
  - If a stop came in between, they are written at the next start, and in any case by the upkeep before the step that deletes the old set, so also on a device that was off for longer than the set was listened on *(the reference, 2026-12-24)*. They are never in a backup or a device link's transfer.
  - What the device keeps to *address* an own device that is behind the set (`own_aks_lag`, M5a §4.3) stays as it is, until that device has the new set.
- **A contact that was away for longer than the old tags are listened on** still writes under the old set, and isn't heard at first *(the reference, 8021316714 point 8)*. When it takes the new set, each of its rows to that account that has no ack yet is built again under the new one, also when others have seen the old bundle. Without the cover that would put the same bytes under two tags (M5a §5.3, "Built again when nobody has seen it"); with it nobody can tell. The receiver sees the same envelope, so what did arrive is `dup`. To be held by a test: a contact away for 10 days over a rotation, one message before and one after it learns of the set, both arrive once.
  - *What is being built when the set comes* is under the old tags too, and is built once more under the new ones; its first bundle is never sent. The same with a contact's *first* set: until then its rows went under its reply tag (M1a §6.6), and it listens on that only until it has the first identity of this account (M4 §15.14, Fix 4). *(In place, 2026-12-26; before, what was being built for the reply tag went out under it and was lost: a manifest, a revocation, or a text.)*
  - *Not built twice*: what is still being built of this account's **first identity** to a new contact (manifest, prekey records, address key set, sent when it became a contact) when that contact's first set comes. It goes on under the reply tag, since the contact listens there until it has it, and a second build would hold up every first contact. The exception are the prekey records of an account with more than one device: the contact stops listening once it has the manifest, the key set and *one* record, so the others would be lost for 72 hours, and all of them go under the set. After a restart this isn't known any more, and then it is built again as well. *Provisional, for orch.*
  - If the write that takes the old bundles back fails, it is tried again about once a second, not only at the next start.
  - *How often* *(orch, 8106504888, on the Stand-in's 8106368005 point 4; in place, 2026-12-27)*. A contact can send sets without end, and each one had everything that waits for it built and stamped again: 129 bundles for 30 texts, about 37 s of a phone's core. Now:
    - A contact's **first** set is acted on at once, as before: what went under the reply tag isn't heard any more. It doesn't count for the next rule.
    - The first set that **takes another's place** is acted on at once, too. After that at most one for each contact and `KEY_ROTATION_BATCH` (1 h), counted from the last time that anything was taken back. When the hour is over and a newer set is there, it is acted on once, and it is the newest that counts.
    - What is written meanwhile goes under the newest set at once. It isn't built again at the end of the hour, and neither is what is still being built then, if it was begun under that set.
    - **The set of a revocation doesn't wait.** Nothing new is sealed for the revoked device while a set waits: its rows and its session go with the manifest, not with the set. But it knows the old `tag_key`. What waits under the old tags would go on leaving under them for up to an hour, chunks to the account tag too, whose key it may have got before. Such a set is told by two things together: it names a newer manifest than the set before it, and the contact's stored manifest lists more revoked devices than were counted for it so far. Counted are those in the list at the first look (one less if the set in force then names an older manifest than the stored one: the set of that revocation is still to come), and one more for each set that went this way. The count never goes down, also when a later list is shorter, so a contact has at most `MANIFEST_MAX_REVOKED` (32) of these while the app runs. *Provisional, for orch.*
    - This is kept in memory only, with the time of the injected clock. A start within the hour acts on the newest set at once, and the next new set after it is a first one again.
    - *What the wait can cost.* The contact listens on a set's tags until `AKS_OLD_LISTEN` after it was replaced, so an hour is nothing to it. A device of the contact that was off gets only the newest set by its own devices' `AksUpdate`, and never learns one that was replaced meanwhile: what this device had put under that one, it hears when the hour is over. And when two sets come within an hour and the first of them was replaced longer ago than that (a contact that was away for days), what waits comes up to an hour later than it did, and a row whose own time ends in that very hour isn't heard. *Provisional, for orch.*
  - *In which order.* What goes again keeps its row and its number, but is built **after what waits for others**. All that waits for that contact goes with it, and among its rows the order below stands. The rule that link bindings, and then bundles without postage, come first (M4 §15.16) stands above this. *(Before, it went first, since its rows are the oldest.)*
  - *What the user wrote goes first* (orch, 2026-12-29). Chunks have no ack, so those of a manifest and a prekey record (up to 46 and 19 bundles) stay in the outbox until they expire, 30 days with mailboxes, and all of them go again under a new set. On a link that is not bound a message waited behind them at 8 bundles a second: 34 s in the simulator, for a contact with 159. So whenever bundles are built, the first time or again, those to one contact go in this order, each group by its row number:
    1. the fragments of a setup, without which nothing of the rest opens;
    2. the own manifest while one of the contact's devices still lacks it, which is as long as `identity_sent` waits for that device's receipt (M1a §5.4), and a restored device's `ReintroNotice` (M5a §6.3), which leads the contact to its manifest;
    3. what the user wrote: every content type below `0x10` but the receipts;
    4. the rest: prekey records, manifests that the contact has, key sets, receipts, other control objects.

    A contact's rows change places only among themselves, so nobody else's wait longer. A receipt for the manifest that never comes holds nothing up: the manifest goes ahead once, and what goes a second time comes after everything else (M1a §5.4).
- **A `Flow` frame** has no tag and no cover. The link's encryption is between the two ends.
- **An envelope is stored as it is, without its cover,** in the outbox and in `seen_envelope`. A bundle that is built again on another day (M5a §5.4) is covered anew by itself, and the receiver sees the same envelope.

**The ack's commitment goes with the tag, too** *(orch, 8021037570 point 1)*. Slot 4 isn't covered, and `ack_commit` was the same in every bundle of one envelope. Every copy of a setup's fragment showed the same 8 bytes under each day's tag. Now:

```
ack_t       = DERIVE(SESSION_ACK_TAG, ack_secret (16) ‖ slot 0 (8), 16)
ack_commit  = BLAKE3(ack_t)[0..8]                                      # slot 4
```

`ack_secret` is that of M2 §4.2, and it never leaves the two ends. What goes round as the ack is `ack_t`. A carrier checks it as before, and nothing changes in the frames. Both ends know slot 0. Copies under the same tag have the same commitment, so one ack still clears all of a day, and all copies of a contact request, whose tag has no day.

- **The receiver keeps slot 0 with what it holds:** a held envelope (§6.5) its own; each fragment the tags that it came under, copies included, with the number of bundles for each (up to 255). For one object at most `FRAGMENT_TAGS_MAX` (8) different tags are kept: an object lives 144 h and a copy is built on the day it goes, so an honest setup comes under no more. A ninth takes the place of the one with the fewest bundles, with a tie of the one that came first. That's at most 8 × 8 + 33 × 8 = 328 B for an object, and 31 KB for all 96.
- **When a setup completes, only one tag's fragments are acked:** *the tag under which most of the object's bundles came,* counted over the fragments that stay (§6.4) *(orch, 8023365182)*. With a tie it's the tag of the bundle that completed the setup if that's one of them, otherwise the one that came first. Acked is each fragment that came under that very tag, and no other. The others came under another day's tag. They are consumed, but their acks aren't given: acks that come together would tie the two days to each other again, and that with each setup that takes more than a day. A setup that is held (M5a §2.5 step 6) keeps for this what is counted here.
  - *Why the one with the most:* a setup's copies come in the first hours above all, so most of what is on its way is of the first day. With the tag of the bundle that completed it, up to 152 bundles of the first day could be left without an ack; now 38 to 57 of the later ones.
  - *What a bundle without an ack costs* (`hp-sim a1`, issue #1, 8023349617): about 200 transfers more until it expires, where a message with its ack takes 26. A message pays none of it, a setup only if its recipient is away over midnight, and once for that session.
  - *What somebody can do with it:* who brings a day's bundles again steers which day is acked. It is still one day only, and one whose bundles they had already.
- **Never an ack for a tag under which nothing came,** only to clear copies away.
- **An envelope that is known already and comes under another tag** is consumed without an ack.
- **Except one whose ack no bundle had a use for yet** *(the Stand-in, issue #1, 8093602026 point 3; orch, 2026-12-26)*. A contact that carries a message can put the envelope into a bundle of its own, with something else in slot 4. If that one comes first, the message opens, but its ack fits nothing. The same holds for an envelope that was held and opened only when its own bundle was long gone. Then the ack secret is kept with the envelope's row in `seen_envelope`, sealed as in the outbox, and the first later copy whose slot 4 fits gets its ack, made from the tag of that copy; after that it is deleted. Only what a session opened has one, so nobody can fill the store with them. Fragments of a setup have none: their copies end when the session is answered (§3.7).
- *The price with carriers:* those copies travel until they expire, or 72 h on a stranger's device (M5a §5.3). The sender notices nothing: a setup is answered by a message, not by its acks (§3.7).
- **At a mailbox** *(the reference, 8021316714 point 2)* the copy would stay in the owner's quota for up to 30 days, and be handed over again at every contact once the owner's summary no longer lists it (6 h). So the owner's device tells the mailbox itself: a session message `MAILBOX_FETCHED` (content `0x1E`, a control type as those of M5a §7.4): `count u8 (1..=50) ‖ bundle_id 16 × count`. It names the bundles that have a device tag of the naming device in slot 0, carry one of that mailbox's tags, came over a link bound to its device and were consumed without an ack, a ratchet envelope that was built again on another day included; and only after the commit that consumed them. From anybody else such a copy is consumed in silence, and one at a second mailbox is told there when it is fetched there *(orch, 8021333258)*. It goes on that link alone, without postage, at most one a minute, and never as a carried bundle.
  - *The mailbox checks* that the slot 0 of each is a tag of the very device that the session is with, for any epoch that it holds, and deletes only those, only from the bucket of that session's account, and tells nobody. It knows the owner's tags of every day already, so it learns nothing new.
  - *Never a bundle under the account's tag* *(orch, 8021921577)*. Every content chunk is one: consumed without an ack too, and needed by all of the owner's devices. They stay until they expire. And a stolen device can't delete what is meant for another one.

**What else shows in the header, from day to day**

| Field | What it is | Between two copies of an envelope |
|---|---|---|
| kind, priority, hops, copies | the same start value for every envelope of its kind | nothing |
| bundle id, postage | new for each bundle | nothing |
| slots 1 to 3 | mailbox tags, or random | until `claude/m5a-spare-slots`, **with 1 or 2 mailboxes a tag that is there on both days,** see below |
| expiry, without mailbox tags | the making time + 72 h, to the minute | the time between the copies, exactly |
| expiry, with mailbox tags | 30 days less a random part of up to 6 h | roughly |
| when it goes | the 19 fragments of a setup at once; the later copies exactly a day apart (§3.7 rule 4) | the same burst at the same minute of the next day |

- **The spare slots tie every day to the next one,** for every bundle and not only for copies, on `main` as well (M5a §5.3, "Which day's tags"). With one mailbox a bundle of day `d` has its tags of `d + 3`, `d + 2` and `d + 1`, and one of the next day has two of these again; with two mailboxes it is one. All bundles of a day have the same slot 0. So whoever carries one bundle of each day follows the receiver for as long as it goes on: no single tag lasts longer than 4 days, but the chain has no end. With 3 mailboxes or more the day's tags are all new.
- **What is done about these** *(orch, 8021316714)*:
  1. With fewer than 3 mailboxes the spare slots are **random**, as those of an account without any (`claude/m5a-spare-slots`, before the cover; M5a §5.3).
  2. **Every** expiry gets the random part of up to 6 h, not only one with mailbox tags (the same branch).
  3. The time to a setup's next copy is drawn between `SETUP_RESEND · 2ᵏ` and a quarter more. It comes with the cover, since it changes what the generator gives after it: a number `x` of 8 bytes, big-endian, is drawn each time the setup goes, and the next copy goes once `d + (x mod (⌊d / 4⌋ + 1))` ms have passed since, `d = min(SETUP_RESEND · 2ᵏ, 1 day)` with the step `k` that holds then. *When exactly (orch, 8022590840 point 5):* for every session that this device starts, a contact request's and one with an own device included, as the last draw of making it, right after `F` is encrypted and before anything for another recipient; and with each copy, right after its fragments are emitted. `x` is stored with the session. A clock that is read earlier than the last copy starts the time again (§3.7 rule 4), but keeps `x`: nothing is drawn by just looking at the clock. *What bounds the copies stays the 3 days of §3.7 rule 4, not their number:* a peer that's gone gets 8 or 9 of them after the last envelope, the last at most 72 h after it. With its own 72 h on the way it arrives at most 144 h after the setup first went, so within the 144 h of an object that began with the first copy (§6.4), if the one envelope went with the setup. Nine copies in any case would go on for up to 83 h and could come too late.

**What it does**

- **No bytes go under two tags** (M5a §4.1), whatever is sent again and whenever, without any code that has to remember it.
- **A stranger can't make up anything.** Nothing passes `s` without the secret, so made-up fragments and chunks can only come from somebody who has it. *What it still can:* bring a bundle again that it carried. That is a genuine one, and the envelope in it is `dup` or fits.

**What it doesn't do**

- **Contacts of the receiver** have the `tag_key`. Carrying a bundle for them, they see what everybody could see before. The list (§6.4), the opening of chunks (§6.6) and the shares hold against them.
- **A blocked contact** has the old `tag_key`. It can still take the cover off bundles under the old tags: those of others who don't have the new set yet, and what was built before. Not off anything under the new ones.
- **A public link** hides nothing: whoever has it can take the cover off the requests to it and the invite bundle. Not off the replies.
- **The bundle's own header** stays in the clear: kind, priority, hops, copies, expiry and postage. So **every bundle with an envelope starts with the same values, whatever is in it:** kind `Msg`, priority 2, `BUNDLE_HOPS_INITIAL` hops, `SPRAY_COPIES` (8) copies, and an expiry drawn the same way (M5a §5.3 rule 5). That is what's built (`outbound::unstamped_with`), and a test has to hold it: one bundle of each type and each kind of tag, compared field by field. With values of their own for fragments and chunks, as M2 §5.1 once had them, the header would say what the cover hides.
- **An invite's tag has no day.** All requests to one link and its replies stay under one tag each for as long as they go, so they can be told from messages by that, and tied to each other.
- **How many bundles go at once** stays visible: a setup is a burst of 19, long content one more than its chunks.
- **A device that was away** gets bundles of several days at once and acks them together. Whoever carried them to it sees that these days' tags belong together. That is so without the cover too.

---

## 7. Fan-out and device messages (HLD §6.3)

### 7.1 Device message (`hp-wire` type `DeviceMessage`, the plaintext `dm` of a ratchet message)

| Field | Len | Rules |
|---|---|---|
| `dtype` | 1 | `0x01` Inline, `0x02` Pointer, `0x03` Ack, `0x04` Setup, `0x05` Ephemeral (M3 §6.7: typing; its body is a content object that is never in the graph nor sent again) |
| `flags` | 1 | bit 0 `self_sync`, bit 1 `resend` (answer to a gap request); from M5a step 6b bit 2 `forward`, only with bits 0 and 1 and an Inline or Pointer body, between own devices only (M5a §4.5); others zero |
| `conv_peer` | 32 | present iff `self_sync`: the other account of the conversation |
| `orig_device` | 16 | present iff `resend`: the device that originally sent the content (C6) |
| body | rest | Inline: a content object (§9.1). Pointer: `CK 32 ‖ content_hash 32 ‖ content_len u32 ‖ count u16` (C4). Ack: empty. Setup: `number u64 ‖ known u64`, then nothing or a content object |

- An Inline body, and what follows `known` in a Setup body if anything does, is exactly one content object that decodes under §9.1 and §9.2. Anything else, including trailing bytes after it, rejects the device message *(build correction, see the M1 report)*.
- **Setup** *(2026-12-23; §3.7)*: `number` is the session's number and `known` the highest number that its sender knew with this peer device before, 0 for none. `1 ≤ number < 2⁶²` and `known < number`; anything else rejects the device message. A Setup is valid only in `F`: in any later message it is dropped, whatever it carries.
  - `F`'s device message is 18 B without content, so it carries 8 post-quantum pieces, not 9 (§7.3).
- `content_hash = BLAKE3(content object)`.
- `content_id = DERIVE(SESSION_CONTENT_ID, CK, 16)`, derived by both sides from `CK` and never sent in the Pointer. It is not a function of the content, so a known file cannot be recognised by its chunks (C4).
- Field order when both flags are set: `dtype ‖ flags ‖ conv_peer ‖ orig_device ‖ body`.
- `count = ceil(content_len / 363)`, `content_len ≥ 1`.

### 7.2 Sending a content object `c` to an account

1. **Recipients**: every device of the peer account's current manifest, plus every own other device (with `self_sync = 1` and `conv_peer` set).
2. **Inline or Pointer**: if `c` fits inline in the bundle (§7.3) for every recipient session, each recipient gets an Inline device message. Otherwise:
   - draw `CK` (32 B);
   - `K_c = DERIVE(SESSION_CONTENT, CK, 32)`, `content_id = DERIVE(SESSION_CONTENT_ID, CK, 16)`;
   - split `c` into `count` chunks of 363 B, the last zero padded;
   - send each chunk once as a content-chunk envelope (§6.6);
   - each recipient gets a Pointer device message.

   The devices of the peer account share one `CK` and its chunks. **Each own other device gets a `CK` and chunks of its own** (orch's ruling, issue #1, 7975901764): its chunks go under its own tag, and a chunk shows its `content_id`, so the same chunk under two tags would show a carrier that they belong together (M5a §4.1). *With the cover (§6.7) that holds for a carrier who is a contact of both: the contact's chunks and the own devices' go under two different `tag_key`s, and whoever has both would see the same `content_id`.*

   An extra device of the peer costs one envelope (HLD §6.3); an own one also its chunks.
3. **Order of operations** (fixed for the transcript):
   - if chunks are needed, for each `CK` in the order of the first recipient that reads it: draw `CK`, then its chunk envelopes in index order;
   - then one ratchet message per recipient, recipients ordered by `(account_id, device_id)` ascending.
4. A receiver of a Pointer collects the chunks, each of which has to open (§6.6), concatenates them in the order of `index`, cuts to `content_len`, and checks `content_hash`. A mismatch drops the message.

### 7.3 How many post-quantum pieces (A6)

Let `free = 299 − 2 − len(dm)`, the bytes left in the body plaintext.

- If the Braid's next message type carries data, `n = min(9, floor(free / 32))`. `n` must be ≥ 1, so Inline is allowed only if `len(dm) ≤ 265`; otherwise the sender uses a Pointer, whose `dm` is 72 B (plus 32 with `self_sync`, plus 16 with `resend`).
- If the Braid sends `None`, `n = 0`.

The sender evaluates the Braid's next type before choosing Inline or Pointer.

### 7.4 Receiving

- An Inline or Pointer device message from a session with peer `(account, device)`:
  - comes from the peer account if `account` ≠ own; then `self_sync` must be 0, and the conversation is the 1:1 conversation with `account`;
  - or from an own device if `account` = own; then `self_sync` must be 1, and the conversation is the one with `conv_peer`.
- The content of a Setup follows the same rule as Inline: from an own device it needs `self_sync = 1`. A Setup without content (`F` between own devices) and an Ack need neither *(Q-R10.2)*.
- The content goes to the graph (§8). The blocklist check of M1a §8.5 comes before anything is stored.

---

## 8. Conversation graph (HLD §6.4)

1. **Message id.** `message_id = DERIVE(SESSION_MESSAGE_ID, sender_account ‖ sender_device ‖ c, 8)`, where `c` is the content object (§9.1). A message whose id is already held is a duplicate: it is ignored, including its effects.
2. **Parents.** When sending, `parents` = the current heads of the conversation (held messages with no held child), up to 4. If there are more than 4 heads, the 4 latest in the order below are used. The order of parents in the object is ascending by that order.
3. **Order** (the display order, identical on every device that holds the same set):
   - a topological order of the held messages;
   - ties, meaning several messages whose parents are all already placed, broken by `(sent_ms, message_id)` ascending.

   Kahn's algorithm with that priority is the definition. Messages whose parents are missing are placed by the same rule, treating missing parents as already placed.
4. **Gaps.** A parent id that is not held goes into `graph_gap`. After `GAP_REQUEST_DELAY` (60 s ⚑) a **gap request** (§9.2, type `0x09`) listing up to 40 missing ids is sent to the peer's devices and to the own other devices.
   - A device holding a requested message re-sends its content object unchanged, with `flags.resend = 1` and `orig_device` = the original sending device, to the requester only (C6).
   - A device re-sends only messages of the conversation in which it was asked, and only messages whose original sender is its own account (C6).
   - The receiver computes `message_id` with `(re-sender's account, orig_device)`, and accepts a re-sent message only if the re-sending device belongs to the same account as the original sender: the peer re-sends its own account's messages, own devices re-send the own account's.
   - Gap entries older than 30 d are dropped.

---

## 9. Content (HLD §6.5)

### 9.1 Content object (`hp-wire` type `ContentObject`)

| Field | Len | Rules |
|---|---|---|
| `ver` | 1 | `0x01` |
| `ctype` | 1 | §9.2 |
| `sent_ms` | 8 | sender's clock |
| `parent_count` | 1 | `0..=4` |
| parents | 8 × count | distinct |
| `payload_len` | 2 | ≤ 65 535 |
| payload | var | per type |

Overhead is `13 + 8 × parent_count` bytes.

### 9.2 Types and receiver validation

| ctype | Name | Payload | Receiver rules |
|---|---|---|---|
| `0x01` | Text | UTF-8 text | valid UTF-8; empty rejected |
| `0x02` | Reply | `target 8 ‖ text` (`hp-wire` 0.1.2; the owner, 2026-12-22: no text of the target. Before: `target 8 ‖ excerpt_len u8 (≤ 64) ‖ excerpt ‖ text`) | valid UTF-8, empty text rejected; rendered even if the target is not held; the quote comes from the receiver's own copy (below) |
| `0x03` | Reaction | `target 8 ‖ op u8 (1 add, 2 remove) ‖ emoji_len u8 (1..=32) ‖ emoji` | one reaction per (account, emoji, target); the latest in graph order wins |
| `0x04` | Edit | `target 8 ‖ text` | the target's sender account = the editor's account; `edit.sent_ms − target.sent_ms ≤ EDIT_WINDOW` (24 h); held until the target arrives (at most `PENDING_EDITS_MAX` 1000 ⚑ per conversation, 30 d); the previous body is not kept |
| `0x05` | Delete | `target 8` | the target's sender account = the deleter's (group admins: M8); held like an edit if the target is missing |
| `0x06` | Delivered | `count u8 (1..=50) ‖ ids 8 × count` | — |
| `0x07` | Read | same as Delivered | ignored if the user has turned read receipts off (HLD §6.5) |
| `0x08` | Disappearing timer | `seconds u32`: 0 (off) or `3600..=2419200` | any party in 1:1 |
| `0x09` | Gap request | `count u8 (1..=40) ‖ ids` | §8 |
| `0x10` | Manifest | manifest bytes (M0 §6.5) | M1a §5.2, §6.9 |
| `0x11` | Prekey record | 4 619 B | M1a §5.4 |
| `0x12` | Address key set | 278 B (M1a §8.4) | M1a §8.4 |
| `0x13` | Stale version | `version u64` | M1a §0.4 (C5): rebuild with `max + 1`. **Sent** (C8) by a device that receives a manifest for an account with a lower version than the one it stores: it answers the sending device with the stored version, at most once per day per sending device. |
| `0x14` | Link binding | `kind u8 (0 from the end that dialed the link, 1 from the end that accepted it) ‖ value 16` | M4 spec §15.15 (added by the M4 latency pass, provisional for orch): a control type, never shown; another kind or length is rejected |

- **A reply carries no text of the message it answers** (the owner, 2026-12-22; HLD §6.5). Each device builds the quote from its own copy, as it is at that moment: the text (after edits), "deleted" with no text once it is deleted for everyone or has expired, or "not available" when it does not hold the message. An edit shown in a missing message's place (M5a §4.5) is quoted as that message.
  - **What this gives:** a delete, an expiry and an edit reach every quote; a device linked later, or a later group member, gets no deleted text through a reply; and a reply cannot claim that someone wrote what they did not.
  - **What it cannot do:** someone who has received a message can always keep a copy of it, with a modified app or a photo of the screen. Nothing sent to a device can be taken back by force.
- Forwarding is a new Text (or media) message.
- Typing indicators are never content; they go on live flows only (M3).
- Media and link previews are M6.
- **Every content type has a byte-layout golden vector, a decoder fuzz target (one target for all types), and receiver-rule unit tests.** End-to-end behaviour is M3.

---

## 10. Size budget

| Item | Bytes |
|---|---|
| Bundle header (M0 §6.2) | 72 of 480 |
| Cover (§6.7) | 8 |
| Envelope prefix (type, hint) | 9 |
| Header ciphertext (60 plaintext + 16 tag) | 76 |
| Body tag | 16 |
| Body plaintext | 299, of which post-quantum pieces 32 × n |
| Device message framing (length 2, `dtype`, `flags`) | 4 |
| Content object framing (`ver`, `ctype`, `sent_ms`, `parent_count`, `payload_len`) | 13 + 8 per parent |

**Longest text in one bundle.** `282 − 32n − 8p` bytes, with `n` pieces and `p` parents:

| Case | Bytes |
|---|---|
| typical: `n = 1`, `p = 1` | **242** |
| no post-quantum transfer in progress, no parent | 282 |
| `n = 1`, 4 parents | 218 |

**Pieces per epoch** at one piece per message: header 2, `ek_vector` 36, `ct1` 30, `ct2` 4. Signal's figures, with the MAC, are 3, 36, 30, 5.

**Setup message** *(suite `0x01`; today's sizes and numbers of fragments are in §6.4)*. Contact mode 2 743 B, against the HLD's "about 2.4 KB, five bundles" (B1). The parts are:

| Part | Bytes |
|---|---|
| header fields | 7 |
| `EK_A` | 32 |
| two X-Wing ciphertexts | 2 240 |
| identity block | 64 |
| first ratchet envelope | 400 |

**Contact request (M1a approval note, with C2; suite `0x01`, before the cover; now 25 bundles, §6.4).** `ContactRequest` = 30 + 4 847 = **4 877 B = 13 fragment bundles**.

- In the 128 KiB reserved-tag quota (HLD §7.4), counting each bundle at 480 B plus the relay store's 64 B item charge (M1a §3.3): `floor(131 072 / (13 × 544))` = **18 requests**.
- Counting bundle bytes only: 21.

---

## 11. Persistence rule and crash recovery (brief item 8; HLD §13)

- **Outputs.** The pure machine returns its outputs in this order: `Persist { session_id, state, skipped_add, skipped_del, messages, graph }`, then `Send { envelopes }`.
- **Sending.** The driver writes everything of one `step` in **one** transaction (M1a §2.8), including the outgoing envelopes into `outbox` with their destination devices. It releases envelopes only after the commit returns; an envelope leaves `outbox` when the harness (or, from M2, the router) has taken it.
- **Receiving.** A burst of incoming envelopes is processed in one transaction, and acknowledged only after the commit.
- **Crash after commit, before release**: on restart the driver re-sends every `outbox` entry. These are the same bytes, and receivers drop duplicates (§6.3).
- **Crash before commit**: nothing happened. The user's message is still in the send queue, stored as `message.state = queued` before encryption, and is encrypted again with a new key. A received envelope that was not acknowledged is delivered again and decrypted against the unchanged state.
- **No key is reused**: a message key exists only between `step` and its commit, and a new step derives a new one.
- The M1 harness test kills the process at every persist point of a 200-message exchange (brief item 9).
- **As built and accepted for M1** *(D8, D9, D10)*:
  - **Rows** *(D9)*: the conversation graph is stored in `conversation`, `message` and `message_parent`, and `seen_envelope` in `seen_envelope` (§12). The pure machine records each change (a message entering a graph, an envelope hash added or purged); `hp_session::store::commit` writes exactly those changes. Gaps are derived from the parents on load (`graph_gap` is not written in M1). There is no pending-edit state in the M1 engine, since edits are graph messages like any other.
  - **Blob**: the bounded rest of a device's session layer (sessions with their skipped keys, held envelopes, fragments, held chunks, pointers, initiated setups, `seen_setup`, the blocklist; `Device::save`, format `0x03`, now `0x05`) is one sealed `engine_state` row. It does not grow with the number of messages.
  - Rows, blob and the step's `outbox` rows are one transaction.
  - **Checkpoint** *(D8, D10)*: every commit replaces `engine_state` and so deletes key material. It is followed by M1a §2.7's checkpoint (`note_key_deletion`, `maybe_checkpoint`, at most once per second). A checkpoint held back by that limit runs at the driver's next `tick` at least 1 s later (`hp_session::store::tick`). The driver checkpoints at once when the app goes to the background (`hp_session::store::background`) and on close.
  - The decapsulation key is stored as its 64 B seed.
  - Splitting the blob into per-session rows (the remaining tables of §12) is deferred to `hp-node`.

## 12. Amendments to M1a migration 1 (B3; no database exists yet)

- `session`:
  - drop `hint_cur`, `hint_next` and their indexes;
  - add `setup_id BLOB NOT NULL UNIQUE`, `status INTEGER NOT NULL`, `last_recv_ms INTEGER NOT NULL DEFAULT 0`.
- `outbox`: replace `bundle_id` / `bytes CHECK 480` with:
  - `out_id INTEGER PRIMARY KEY` (with `AUTOINCREMENT` since main migration 8, M5a §7.7: a number is never given twice);
  - `envelope BLOB NOT NULL CHECK (length(envelope) = 400)` (408 before the cover: it is stored without it, §6.7);
  - `to_account BLOB`, `to_device BLOB`;
  - `created_ms INTEGER NOT NULL`.
- New tables:
  - `seen_setup (setup_id BLOB PRIMARY KEY, until_ms INTEGER NOT NULL)`, `until_ms` = deletion of the named prekey + `PREKEY_FUTURE_SKEW` (C3);
  - `held_envelope (hash BLOB PRIMARY KEY, envelope BLOB NOT NULL, arrived_ms INTEGER NOT NULL)`;
  - `fragment (object_id BLOB, idx INTEGER, count INTEGER, total_len INTEGER, data BLOB, arrived_ms INTEGER, PRIMARY KEY (object_id, idx))`, with `first_ms` since main migration 8 (§6.4);
  - `pending_content (content_id BLOB PRIMARY KEY, ck_sealed BLOB, content_hash BLOB, content_len INTEGER, count INTEGER, conv_id BLOB, sender_account BLOB, sender_device BLOB, flags INTEGER, arrived_ms INTEGER)`; `content_id` is derived from `CK` (C4);
  - `held_chunk (hash BLOB PRIMARY KEY, content_id BLOB, envelope BLOB, arrived_ms INTEGER)` (main migration 2; one row for each envelope since migration 8, §6.6). `pending_content.arrived_ms` is the arrival of the last new chunk;
  - `pending_edit (conv_id BLOB, message_id BLOB, target BLOB, body BLOB, arrived_ms INTEGER, PRIMARY KEY (conv_id, message_id))`.
- `skipped_key.epoch`: for classical keys it holds `u64(hk[0..8])` (§5.9).
- M1a's `create_provisional` takes the `session_id` from the opener instead of drawing it.
- *M1 build (D9)*: a one-to-one conversation's `conv_id` is `BLAKE3(peer account)[0..16]`, with the peer in `conversation.peer_account_id` (local only, never sent). `message.body` holds the whole content object (§9.1) and `message.state` is `1` ("in the graph"; the delivery states come with `hp-node`). `seen_envelope (hash, seen_ms)` is used as defined in M1a.

---

## 13. Scripts and transcripts (for `docs/briefs/M1-reference.md`)

### 13.1 Deterministic generator

Per device `d` with name `D` (ASCII, for example `"A1"`):

- `key = DERIVE(TEST_DRBG, u64(seed) ‖ D, 32)`;
- the stream is the ChaCha20 keystream (RFC 8439 block function, 12 B nonce of zeros, block counter from 0), consumed byte by byte in the order of §2.4.

### 13.2 Script file (`*.hps`, UTF-8 text, one directive per line, `#` comments)

```
hushpeer-m1-script 1
name <ascii>
seed <u64>
now <ms>                                   # start time
rule5 off                                  # optional, here only: §3.7 rule 5 is not applied
device <D> account <hex32> device_id <hex16> dik_seed <hex32> spk_id <u32> spk_seed <hex32>
...                                        # one line per device; devices sharing an account id form an account
<t_ms> setup <D_from> <D_to>               # contact-mode setup (§3)
<t_ms> invite_setup <D_from> <D_to> psk <hex32> body <hex936>   # invite mode; D_to uses its spk as the invite prekey
<t_ms> send <D_from> <account_hex32> text <hex>   # fan-out of a Text content object (§7.2) with parents per §8
<t_ms> deliver <ref> <D_to>                # hand envelope number <ref> to a device
<t_ms> drop <ref>                          # (documentation only; a dropped envelope is simply never delivered)
<t_ms> tick <D>                            # session_tick (expiry, §5.9)
# only in the scripts of m1-scripts/s6 (its README says more):
<t_ms> deliver <ref> <D_to> via account <hex32>   # who brought it (§6.4): a bound link of that account,
<t_ms> deliver <ref> <D_to> via link <u64>        # or another link; without either, nobody knows
<t_ms> deliver_changed <ref> <D_to> byte <n> xor <hex2>   # envelope <ref> with its byte <n> changed
<t_ms> deliver <ref> <D_to> [via …] under <tag>   # what kind of tag it came under (§6.7), with the cover only: device | account | invite | reply | lan
<t_ms> pieces <D_to> object <hex16> count <n> pieces <k> [via …]   # the first k fragments of a made-up setup; with the cover's layout see below
<t_ms> pending <D>                         # writes D's pending fragment objects
# only in the scripts of m1-scripts/s37 (its README says more):
<t_ms> prekey <D> spk_id <u32> spk_seed <hex32>   # a newer prekey of D, which every device knows at once, for `setup` too; D keeps the older ones; an id that D has gets this secret instead
<t_ms> prekey_delete <D> spk_id <u32>      # D deletes the secret of that prekey
<t_ms> forget <D>                          # D loses its sessions, `session_number` and a renewal it owes (§3.7 rule 7), nothing else
<t_ms> clock <D> offset_ms <int>           # from here on, the clock behind D's session numbers (§3.7 rule 1) is this far off
```

- **With the cover** *(orch, 8022590840 point 6; Q-CB-1 to Q-CB-10, 2026-12-24)*. Scripts know no tags and no cover: `EMIT` is the bare envelope, and a `deliver` hands it over as if its cover had come off. What the tag decides is said by `under`:
  - Without it, an envelope came under the tag that belongs to its type: `0x11`, `0x13` and `0x16` a device tag, `0x12` the account's, `0x14` an invite's, `0x15` the LAN tag. So the older scripts stay as they are. What the table in §6.7 doesn't allow gives `RECV <ref> Malformed`.
  - **Which rows a device has** *(Q-CB-2)*, since scripts have no roles: those of its device tag and the account's, always; the invite tag's once it was the `D_to` of an `invite_setup`; the reply tag's once it was the `D_from` of one; the LAN tag's as long as it was never the `D_to` of one. What comes under a tag without a row is `Malformed` as well. In the product it never gets that far (§6.7), and nothing is written.
  - A contact request is copied like any setup (§3.7 rule 4) *(Q-CB-11)*, in scripts by the session layer; in the product its driver does it (M4 §15.21).
  - An invite bundle or a `ReintroNotice` that completes is `ok`, and nothing else happens *(Q-CB-4)*.
  - `PENDING` has one item for each object, unchecked ones and those of requests included, in the order of the draw (§6.4): `object_id`, type, bringer. `<fragments>` is the number held, so up to 4 for one `index` *(Q-CB-5)*.
  - `deliver_changed`: `<n>` is at most 399, otherwise the script is invalid *(Q-CB-9)*. Without `under` the tag is the one that belongs to the type as emitted, not as changed *(Q-CB-10)*.
  - `under` comes last in a line, after `via`, and may also follow `deliver_changed` and `pieces`.
  - `pieces <D_to> object <hex16> count <n> pieces <which> [type <hex2>] [wrong <hex2>] [via …] [under …]`: fragments of a made-up object. It has `total_len = 387 + 378 (n − 1)`, the longest for that `count`. Its first 8 bytes are the label `<hex16>`, all others are zero. The list and the `object_id` are worked out from that as in §6.4, and the records name the object by that `object_id`, not by the label. `<which>` is a number `k` for the fragments 0 to `k − 1`, or `<i>-<j>` for those from `i` to `j`, both included, one after the other. `type` is `13` if it isn't given. `wrong <hex2>`: the last byte of each of these fragments is changed by an exclusive or with it, after the list and the `object_id` were worked out. So a fragment 0 no longer fits its `object_id`, and any other one no longer fits the list.
- `<ref>` is the 0-based number of an envelope in the order envelopes were emitted by `setup`, `invite_setup`, `send` and `tick` lines (a tick emits the copies of §3.7 rule 4). Fragments, chunks and ratchet messages are numbered alike.
- A `deliver` may name the same `<ref>` twice (duplication) and in any order (reordering).
- Every script runs with all rules, but for one with the line `rule5 off`: `skip_limit` tests the limit itself, which rule 5 never lets a device reach.
- The script contains no randomness. Loss, reordering and duplication are chosen by whoever writes it.
- A `<ref>` that no line before has emitted makes the script invalid. Copies go after a drawn time (§6.7), so a script that needs one waits a quarter longer than `d`, or ends before `d`.
- `t_ms` is nondecreasing; a script that breaks this is invalid (C8). `now` is the time before the first line.
- **Harness knowledge (C8).** Every device knows every device listed in the script as a verified contact: its account, device id and DIK public key (from `dik_seed`), and its SPK (from `spk_id`, `spk_seed`). There are no manifests and no prekey records in scripts, and no identity content is sent.
- `send` to an account: the recipients are every listed device of that account and every other device of the sender's own account (§7.2). A recipient device with no session emits no envelope and writes `<line> <D> NOSESSION <D_to>` (C8).

### 13.3 Transcript file (`*.hpt`, UTF-8 text)

```
hushpeer-m1-transcript 1
script <name> seed <u64>
<line> <D> EMIT <ref> <envelope hex>                 # every envelope, at emission
<line> <D> KEY <name> <hex>                          # checkpoint, see below
<line> <D> RECV <ref> <result>                       # result: ok | dup | held | undecryptable | HoldFull (§6.3) | <reason code of §3.5>
<line> <D> NOSESSION <D_to>                          # C8
<line> <D> PENDING <count> <object_id hex>:<fragments> …   # for `pending` only, ascending by id
<line> <D> MSG <message_id hex> <content object hex> # every content object delivered to the graph
<line> <D> ORDER <conv peer hex> <count> <h>         # after each script line that changed the order (D4)
<last line> <D> FINAL <conv peer hex> <id hex> …     # after the last script line (D4)
```

- **`ORDER`** *(D4)*: `count` (decimal) is the number of messages in the display order; `h` = `BLAKE3(id_1 ‖ id_2 ‖ … ‖ id_count)[0..16]`, the ids in display order.
- **`FINAL`** *(D4)*: after the last script line, each device writes one record per conversation it holds, with the full display order. Devices are in script order, conversations ascending by peer account. `<last line>` is the line number of the last directive of the script.

- `<line>` is the 1-based line number, in the script file (comments and blank lines counted), of the line that caused the record. Records appear in the order they occur. All hex is lowercase.
- **Checkpoints** (`KEY` names):
  - at setup: `th1`, `k1`, `th`, `sk_ec`, `sk_scka`, `hk_a`, `nhk_b`;
  - per ratchet message, sender and receiver: `ec_mk`, `pq_mk`, `mk`, `hk`, only for a decryption that succeeds; a failed one writes only `RECV <ref> undecryptable` *(Q-R1)*;
  - per post-quantum epoch key: `pq_epoch_<e>`, `<e>` in decimal, the value being the Braid's output key after `KDF_OK` *(Q-R7)*;
  - per classical DH step: `rk_ec`;
  - per pointer: `ck`, at the sender only *(Q-R6)*.

  Secret values appear only in test transcripts.

### 13.3a Vectors for what no transcript shows *(orch, 8022590840 point 7, 8022761601, 8022821143)*

`docs/spec/m1-scripts/cover-inputs.kat` holds the inputs alone, 57 cases, written by the reference from this text: the five kinds of the cover, taking it off with one thing changed, `ack_t` and `ack_commit`, `reply_tag`, the split into fragments with every `h_i` and `object_id`, and single fragments checked in the order of §6.4. Its header says how it is read. A case that fails names the case it starts from and one change, so no input gives a result away.

Both implementations work out the results on their own, and first compare the SHA-256 of the whole list. **Both have the same,** 343 lines (2026-12-24; ours 8022904846, the reference's 8022921139); it's in `cover-results.sha256` beside the inputs, for the tests of the build. The list, to the letter *(orch, 8022830160)*: one line for each result, `<case> <name>=<value>`, ended by LF, nothing else.

- The case names without the `text:` before them. The cases come in the order of the inputs.
- Within a case: `k_s`, `k_e`, `s`, `payload`; or `fits`, then `envelope` only if it fits; or `reply_tag`; or `ack_t`, `ack_commit`; or `count`, `object_id`, `h_1` …, `fragment_0` …, then `result` only if the object as a whole isn't valid; or, for `check`, only `result`.
- Bytes are lowercase hex, `count` is decimal, `fits` is `yes` or `no`, `result` is `fits`, `Malformed` or `undecryptable`.

### 13.4 Harness behaviour *(C8 detail)*

- **No automatic traffic.** The harness sends only what script lines ask for, plus the setups that §3.7 asks for (rules 4 to 7). No receipts, gap requests, acknowledgements or identity content.
- **`setup D_from D_to`**: `D_from` runs §3.2 in contact mode against `D_to`'s SPK and DIK, with `F` carrying a `Setup` device message with the number, `known` and no content. The setup message is emitted as its fragments, in index order. The session is `initiated`.
- **`invite_setup`**: the same in invite mode, with the given `psk` and request `body`. The contact request (M1a §6.4, kind single-use, `work_level 0`, `work_nonce 0`, `postage_nonce 0`, invite tag = 8 zero bytes) is fragmented with type `0x14`. The receiving device processes it with §3.4 directly: no postage check, no lanes, no provisional contact.
- **`send`**: the content object is a Text with `sent_ms = t_ms` and parents per §8 from the sender's graph. The sender records `MSG` for it, then follows §7.2. First, for each recipient in the order of §7.2 step 3, a new session if one is due (§3.7 rules 5 to 7), with the records of `setup`. Then a pointer's `ck` and chunks. Then, for each recipient again: the copies of setups that are due (§3.7 rule 4), smallest number first, but none to an own device, and the recipient's ratchet envelope.
- **`deliver`**, in this order:
  1. a duplicate (`seen_envelope`) → `RECV dup`;
  2. a fragment → stored; `RECV held` until the object completes, then the object is processed and the last fragment's `RECV` carries the result;
  3. a content chunk → `RECV held`, `HoldFull` or `undecryptable` (§6.6); when its Pointer and all chunks are present, the content is delivered (`MSG`);
  4. a ratchet envelope → `ok`, `undecryptable`, or `held` (§6.5). Held ratchet envelopes are retried, in arrival order, right after any session is established on that device. Each success writes `RECV <ref> ok` with the line number of the delivery that established the session.
- **`ORDER`** is written for each device and conversation whose order changed during the line, after all other records of that line, devices in script order (conversations ascending by peer account). Its format is §13.3 *(D4)*. `FINAL` records follow the last line.

### 13.5 Record order within one operation *(C8 detail)*

- **Encrypting a ratchet message**:
  1. `pq_epoch_<e>` if `SendKey` produced an epoch key;
  2. `ec_mk`, `pq_mk`, `mk`, `hk`;
  3. `EMIT` (for `F`, there is no `EMIT`: it is inside the fragments).
- **Setup** (sender):
  1. `th1`, `k1`, `th`, `sk_ec`, `sk_scka`, `hk_a`, `nhk_b`;
  2. `rk_ec` (from `RatchetInitAliceHE`);
  3. the records of `F`'s encryption;
  4. the fragments' `EMIT`.
- **Setup** (receiver), when the last fragment arrives:
  1. the same seven keys;
  2. the records of `F`'s decryption;
  3. `RECV`.
- **Decrypting a ratchet message**:
  1. `rk_ec` (first half of a DH step, if any);
  2. `ec_mk`, `pq_mk`, `mk`, `hk`;
  3. `rk_ec` (second half, if any);
  4. `pq_epoch_<e>` (if `ReceivePieces` produced a key);
  5. `RECV`;
  6. `MSG` (if the device message carried content). *(D2: confirmed; this order holds for every delivery, including held envelopes retried after a setup and the receiver's side of a setup.)*
- **Pointer** (sender): each `ck` comes before its own chunk envelopes' `EMIT`s.

### 13.6 Acceptance (HLD §16 row M1)

- At least 20 scripts (brief M1-R).
- Each implementation runs every script and writes a transcript.
- The two transcripts must be byte-identical.
- *(D5)* The transcripts are not committed; both sides regenerate them in seconds, into git-ignored directories (`crates/hp-session/tests/transcripts/`, `reference/transcripts/`). Once they agree, `docs/spec/m1-scripts/transcripts.sha256` lists the SHA-256 of each, in `sha256sum` format; that file is M1's golden vector. A Rust test regenerates every transcript and compares it with that file. On a mismatch, run the reference and `diff`.

---

## 14. Constants (new, ⚑, for `consts.rs` and HLD §17)

| Name | Value | Use |
|---|---|---|
| `SKIPPED_KEY_LIFETIME` | 30 d | HLD §6.2 (named here) |
| `SKIPPED_PER_SESSION_MAX` | 4000 | §5.9 |
| `PQ_UNSEALED_CHAINS_MAX` | 8 | §5.9 (R3) |
| `HINT_WINDOW` | 32 | §6.3 |
| `HELD_ENVELOPES_MAX` | 1000 per device, 72 h | §6.5 |
| `FRAGMENT_OBJECTS_MAX` | 64 | §6.4 |
| `FRAGMENT_OBJECTS_PER_LINK` | 16, implementation | §6.4 |
| `FRAGMENT_OBJECTS_ACCOUNTS` | 48, implementation | §6.4 |
| `FRAGMENT_OBJECTS_INVITES` | 32 for requests and invite bundles | §6.4 |
| `FRAGMENT_OBJECT_LIFE` | 144 h from the first fragment, implementation | §6.4 |
| `HELD_ENVELOPES_INVITES` | 128 of what came under an invite's tag, half from one bringer | §6.5 |
| `FRAGMENT_TAGS_MAX` | 8 for one object, implementation | §6.7 |
| `HELD_CHUNKS_INVITES` | 1 500 of the same, half from one bringer | §6.6 |
| `HELD_CHUNKS_PER_INDEX` | 4 while the pointer is not here, implementation | §6.6 |
| `PENDING_CONTENT_MAX` | 768 KiB for each author, implementation | §6.6 |
| `CONTENT_OBJECT_MAX_LEN` | 65 580 B | §6.6, §9.1 |
| `ENVELOPE_LEN` | 400 B, 408 with the cover | §6.1 |
| `FRAGMENT_DATA_LEN` | 390 B; in fragment 0 387 B less the list | §6.4 |
| `FRAGMENT_HASH_LEN` | 12 B | §6.4 |
| `HELD_FRAGMENTS_PER_INDEX` | 4 while fragment 0 is not here, implementation | §6.4 |
| `FRAGMENTS_UNCHECKED_MAX` | 64 in one object while fragment 0 is not here, implementation | §6.4 |
| `COVER_KEY_HOLD` | `BUNDLE_MAX_LIFETIME_MAILBOX` and a day (31 epochs), as the held mailbox keys; for the finished rows of a replaced set | §6.7 |
| `CONTENT_CHUNK_DATA_LEN` | 363 B | §6.6 |
| `SESSIONS_PER_PEER_DEVICE` | 2 that aren't leaving, normally | §3.7 rule 3 |
| `SESSIONS_HELD_MAX` | 6, the leaving ones included (implementation constant) | §3.7 rule 3 |
| `SESSION_RETIRE_AFTER` | 7 d | §3.7 |
| `SETUP_RESEND` | 10 min, doubling up to 1 d | §3.7 rule 4 |
| `SETUP_RESEND_ENVELOPES` | 32, doubling | §3.7 rule 4 |
| `SESSION_NUMBER_LIMIT` | 2⁶² | §3.7 rule 1, §7.1 |
| `GAP_REQUEST_DELAY` | 60 s | §8 |
| `PENDING_EDITS_MAX` | 1000 per conversation | §9.2 |
| `PQ_PIECE_LEN` | 32 B | A6 |
| `PQ_PIECES_MAX` | 9 per message | §7.3 |

## 15. Tests, vectors, fuzz targets, benchmarks of M1b

**Golden vectors**:

- setup (both modes);
- one exchange of 3 messages each way, crossing one post-quantum epoch;
- every new wire type: `SetupMessage`, ratchet envelope, fragment, content chunk, `DeviceMessage`, `ContentObject` of each type, `SessionState`;
- Reed-Solomon pieces (§5.4);
- `KDF_SCKA_*`, `KDF_OK`, `KDF_RK_HE`, `KDF_CK`, `KDF_HYBRID` on fixed inputs.

The agreed Rust/Python transcripts (§13) are the main vectors.

**Property tests** (brief items 1–2):

- **Exchange test**: 10 000 messages, 5 seeds.
- **Simultaneous start (C5)**: both devices start a session at once and keep replying; both converge on the one with the greater number, or the greater `session_id` if the numbers are equal, and every message is decrypted once.
- **Retiring (§3.7 rule 2)**, `tests/retire.rs`, on a real store: after a simultaneous start the unused session is retired and then deleted on both devices, with a restart every day, and a late message in it opens and makes it active again; the only session stays; a clock that jumps a year ahead counts one day; a stop before or in the deleting commit keeps the whole session.
- **Forward secrecy and post-compromise security**, stated as windows:
  - classical: one round trip after the compromise; two if the compromise is before the responder's first reply *(D6)*. Bob's first sending chain starts from his signed prekey, so a state stolen before Bob's first reply still opens that chain. The test asserts `(2, 1)` (messages to Bob, round trips) from any later point and at most `(3, 2)` at setup;
  - post-quantum: after the Braid completes one epoch, which is at least 2 + 36 + 30 + 4 piece-messages across both directions at one piece per message, fewer with more pieces. The test reports the measured messages and round trips for both ratchets.

**Fuzz targets** (seeded, 10 min each in WSL):

- one per new decoder;
- `receive_envelope`: arbitrary bytes into a receiving device with two established sessions (brief item 10);
- `stored_state`: the stored `SessionState` and device blob (data from disk).

**Deletion on disk** *(D8)*: on the unencrypted test store (M1a Q7), after a message is received and committed through `hp_session::store::commit`, the previous state — which holds the chain key the message consumed — is in no database, WAL or journal file. Control: the same commit within the 1 s checkpoint spacing, where the previous state must still be found. (The Q7 control with `secure_delete` off cannot show the bytes here: the replaced row's pages are reused at once by the new state.) *D10*: after such a held-back commit, a driver `tick` 1 s later removes the previous state, a `tick` 0.2 s later does not, and going to the background removes it at once.

**Skipped-key cap** *(Q-R8)*: a test fills a session to 4000 skipped keys and adds two more; the two oldest (classical, lowest `n`) are gone and the rest still decrypt.

**Benchmarks** (brief item 11), desktop and phone core 7 (cores 0–1 as well for the incremental ML-KEM rows, O2):

- header trial decryption per attempt, and for 2000 sessions (HLD: 2 µs / 4 ms);
- hint lookups per second;
- encrypt and decrypt of one text message including the database write;
- setup, both sides;
- setup message size and the longest single-bundle text;
- the four incremental ML-KEM calls.

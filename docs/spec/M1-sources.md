# M1 sources — Signal's ratchet specifications

Status: step 0 of `docs/briefs/M1-identity-store-session.md`. Fetched 2026-11-29 from signal.org with `curl`. **Test vectors are not published for any part. The brief says to stop for a decision, so this document stops there.**

## The documents

| Specification | URL (HTML; the PDF is `<url><name>.pdf`) | Revision as stated on the page | SHA-256 of HTML | SHA-256 of PDF |
|---|---|---|---|---|
| The Double Ratchet Algorithm (includes header encryption §4, the Sparse Post-Quantum Ratchet §5 and the Triple Ratchet §6) | https://signal.org/docs/specifications/doubleratchet/ | **Revision 4, 2025-11-04** (Perrin ed., Marlinspike, Schmidt) | `6258a43d338e8f35e62405da670b9f1586407580e70ee399cf369fa4d40813f1` | `1d9b4dc3c6440b0777d747ff42707fccba3a45d209a2bdc33d1ea816aa05990c` |
| The PQXDH Key Agreement Protocol | https://signal.org/docs/specifications/pqxdh/ | **Revision 3, 2023-05-24, last updated 2024-01-23** | `cdc28e3305a49da957dfdc486df525236c6004717e523e530160b174acf161b6` | `9fd0e02a5e13075b64adc7aa6dc9baade4f65af70b5571a332991756d98fe896` |
| The ML-KEM Braid Protocol (the SCKA under the Sparse Post-Quantum Ratchet) | https://signal.org/docs/specifications/mlkembraid/ | **Revision 1, 2025-02-21, last updated 2025-09-26** | `7bfdbcf090bcba81fec0954910a48a90dd487c2fa83055f6e4b61454f5f3358a` | `c38a3ab844c7c583e7be15ff714b07792220cb662b5d1e9590e46aa5909a3ee6` |

Sizes: HTML 99 931 / 69 290 / 76 498 B; PDF 586 973 / 305 423 / 581 653 B. The HTML pages are what was read; hashes are of the bytes as served, so a page may change without its revision line changing. The specification index (https://signal.org/docs/) lists no other ratchet documents (X3DH, XEdDSA, Sesame are not used by M1).

## Test vectors

**None are published.** The three documents contain no test vectors, known-answer values or worked examples with bytes. The only external artefacts they cite are analysis papers and the formal-model repository `Inria-Prosecco/pqxdh-analysis` (ProVerif/CryptoVerif models, no vectors).

Signal's implementations are AGPL-3.0, and their tests may not be used:

- `libsignal`, as the HLD and the brief already state.
- `signalapp/SparsePostQuantumRatchet`, whose licence GitHub reports as `AGPL-3.0`. Its file tree has `src/test/*.rs` but no vector files. Only the file names were listed; no file was opened.

M1 therefore has no external known-answer check for the ratchet. **Decision needed** (question 1 below).

## What the specifications fix and what they leave to the implementor

The HLD (§4, §6.2) and the brief ("Signal's labels verbatim") assume Signal's documents fix the labels. **They mostly do not.** Every KDF in them is "recommended", and its info string is "application-specific" or "some unique constant specifying the protocol in use and its parameters". Exact list:

| Function (Double Ratchet rev. 4 §7.2 unless noted) | Fixed by the spec | Left to the implementor |
|---|---|---|
| `KDF_RK(rk, dh_out)` | HKDF-SHA-256/512, salt = rk, ikm = dh_out | info ("application-specific") |
| `KDF_RK_HE` (§4, header encryption) | outputs (root key, chain key, next header key) | the whole construction; §7.2 gives no recommendation for it |
| `KDF_CK(ck)` | HMAC-SHA-256/512 keyed by ck; "e.g." 0x01 → message key, 0x02 → next chain key | the constants are an example only |
| `ENCRYPT` | recommends AES-256-CBC + HMAC with HKDF-derived key/IV (80 B) | info; the AEAD itself is only a recommendation (the HLD uses ChaCha20-Poly1305) |
| `KDF_SCKA_INIT(sk)` | HKDF, salt 0³², ikm sk, length 96, info = *protocol constant* ‖ `"Chain Start"` | the protocol constant |
| `KDF_SCKA_RK(rk, out)` | HKDF, salt rk, ikm out, length 96, info = `SPQR_PROTOCOL_INFO` ‖ `"Chain Add Epoch"` | `SPQR_PROTOCOL_INFO` |
| `KDF_SCKA_CK(ck, ctr)` | **text is inconsistent**: §5.2 says keyed by `ck`, input `ctr` ‖ constant; §7.2 gives salt 0³², ikm `sk`, info `SPQR_PROTOCOL_INFO` ‖ `"Chain Start"`, length 64, which repeats `KDF_SCKA_INIT` and does not use `ck` or `ctr` | how `ck` and `ctr` enter |
| `KDF_HYBRID(ec_mk, pq_mk)` (Triple Ratchet) | HKDF, salt = pq_mk, ikm = ec_mk, info = `TR_PROTOCOL_INFO`, length = AEAD key size | `TR_PROTOCOL_INFO` |
| Splitting the handshake key into `SKec`, `SKscka` (§7.1) | "using a key derivation function" | everything |
| Braid `PROTOCOL_INFO` (Braid §2.2) | form: identifier `_` KEM `_` MAC, e.g. `MyProtocol_MLKEM768_SHA-256` | the identifier |
| Braid `KDF_AUTH`, `KDF_OK`, MACs (Braid §2.2, §2.4) | HKDF / HMAC-SHA-256, suffixes `":Authenticator Update"`, `":SCKA Key"`, `":ekheader"`, `":ciphertext"`, epochs as `u64` big-endian | `PROTOCOL_INFO` |
| PQXDH KDF (PQXDH §2.2, §3.3) | HKDF, salt 0, ikm = `F` (32 × 0xFF) ‖ DH outputs ‖ ss, info = `info_curve_hash_pqkem` | `info`. Hushpeer's §6.1 setup is a different construction (X-Wing, `ct2` to DIK), so PQXDH is only a model for it |

Verbatim strings exist only as suffixes (`"Chain Start"`, `"Chain Add Epoch"`, the four Braid suffixes) and as the PQXDH `F` prefix. The prefixes have to be chosen.

## Other points found while reading that bear on the M1b spec

1. **Header encryption is specified only for the Double Ratchet (§4).** The Triple Ratchet (§6.5) builds its header as `ec_header ‖ scka_header` and says nothing about encrypting it. The HLD needs encrypted headers: §6.3 finds the session by trial-decrypting the header. Whether the SCKA part (the post-quantum chunk) goes inside the encrypted header is not stated.
2. **The initial ratchet public key.** §7.1 says "Bob's signed prekey (SPK_B) becomes Bob's initial ratchet public key". In Hushpeer `SPK_B` is an X-Wing key. Using its X25519 half as the first DH ratchet key would be a third use of that X25519 key, beyond the two setup DH terms decision 1 allows. The alternative is a separate ratchet key, either carried in the prekey record (a wire change) or first sent by Bob, so that Alice cannot start the DH ratchet before Bob's reply.
3. **Old-epoch cleanup.** The SPQR's default `ClearOldEpochs` (§5.7) keeps chains for only two epochs and drops their skipped keys. Signal says this suits deployments where "messages are rarely delivered far out of order". The HLD's store-and-forward mesh keeps skipped keys for 2000 per chain and 30 days. §5.7 gives an alternative based on a `PN` field in the header, which costs header bytes. One of the two must be chosen.
4. **Chunking.** The Braid's encoder produces fixed-size chunks; the recommended code is Reed-Solomon over GF(2¹⁶)^(w/2) for a chunk of w bytes (§2.2, §3.5–3.6). The HLD's "chunk size chosen per message from the remaining space (minimum 32 B)" is not the Braid's model. A natural reading is a whole number of fixed 32 B codewords per message; that must be confirmed. No Reed-Solomon crate is named in HLD §4. The HLD's RaptorQ (fountain code, §3.6 mentions fountain codes as an alternative) is a candidate; writing a small GF(2¹⁶) Reed-Solomon in `hp-session` is another.
5. **The Braid needs ML-KEM's incremental interface** (`Encaps1`/`Encaps2`, header `ek_seed ‖ SHA3-256(...)`, `ek_vector`; Braid §1.2), not X-Wing. `libcrux-ml-kem 0.0.12` has it behind the feature `incremental`, but:
   - its README calls it "an experimental API";
   - it is reachable only through the multiplexing module, which picks NEON on ARM (`ind_cca/incremental/multiplexing.rs`). Its `portable` instantiation is `pub(crate)`, so HLD §4's rule "portable on ARM" cannot be followed through the public API of the pinned version;
   - the crate's verification notes do not say whether the incremental API is covered.
6. **Internal authentication** of the Braid (§2.4, 64 B per epoch) is optional when the outer protocol authenticates (§3.3). The Triple Ratchet's AEAD does authenticate the header, so it may be left out.
7. **Hash for HKDF**: the specifications allow SHA-256 or SHA-512; HLD §4 fixes HKDF-SHA-256. `KDF_CK` and the Braid MAC are HMAC; the `hmac` crate is already a dependency of `hkdf` but is not named in HLD §4.

## Fetch record

Files were saved outside the repository and hashed with `sha256sum`. To check them:

```
curl -sS -o doubleratchet.html https://signal.org/docs/specifications/doubleratchet/
curl -sS -o doubleratchet.pdf  https://signal.org/docs/specifications/doubleratchet/doubleratchet.pdf
# same for pqxdh, mlkembraid
sha256sum *.html *.pdf
```

The documents are not checked into the repository: their copyright status is unclear, and the hashes and URLs are enough to identify them.

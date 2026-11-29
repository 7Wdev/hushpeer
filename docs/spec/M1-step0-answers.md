# M1 step 0 — answers (orchestrator and owner, 2026-11-29)

Step 0 is accepted: spike S5 (`docs/spikes/sqlcipher-check.md`) and the sources (`docs/spec/M1-sources.md`). These answers are binding for the M1a and M1b specs. Where they change `HLD.md`, the HLD is already updated (§4, §6.1, §6.2, §13, §16).

## Owner decisions

**O1. How the ratchet is checked.** A second, independent implementation. A separate session writes a slow reference in Python from Signal's specifications and the approved M1b spec, without reading the Rust code (`docs/briefs/M1-reference.md`). Rust and Python must produce identical bytes on recorded random conversations. The implementor of `hp-session` must not write or read the Python before both exist; disagreements are settled against the specification text, by the orchestrator. Consequence for the M1b spec: it must be complete enough to implement from with no access to the Rust code. Anything left to "as the code does" is a spec defect.

**O2. Post-quantum ratchet.** Signal's ML-KEM Braid, as specified, on libcrux's `incremental` API. The owner accepts that this API is marked experimental. HLD §4 now carries the exception. Conditions:

- First find out whether NEON can be turned off for the whole build (libcrux's build script or `libcrux-platform` may honour an environment variable or cfg such as `LIBCRUX_DISABLE_SIMD128`; M0 already calls the portable ML-KEM explicitly, so nothing else would slow down). If it can, do that for ARM targets, add a test that proves which path runs, and the exception is not needed for NEON. If it cannot, the incremental calls use auto-dispatch on ARM and the exception stands.
- Keep the version pinned at `=0.0.12`. Wrap the incremental calls in one small module of `hp-crypto` so they can be replaced.
- Check the incremental functions against the ordinary ones: for random seeds, `Encaps1` + `Encaps2` must give the same ciphertext and shared secret as one-shot encapsulation with the same randomness, and the ACVP decapsulation vectors must pass through the incremental path where the API allows. Benchmark them on the phone, cores 7 and 0–1.
- Report what libcrux's documentation says about verification of the incremental code; if it says nothing, write "not stated" in the spec and the audit list.

## Orchestrator answers to questions 2–9

**2. Labels.** Prefixes are ours; Signal's fixed suffixes are kept verbatim. Every info string is `<our label> ‖ <Signal's suffix, where the specification fixes one>`.

| Item | Value |
|---|---|
| `SPQR_PROTOCOL_INFO` | `hushpeer/v1/session/spqr` |
| `TR_PROTOCOL_INFO` | `hushpeer/v1/session/tr` |
| Braid `PROTOCOL_INFO` | `hushpeer/v1/session/braid_MLKEM768_SHA-256` (Signal's form: identifier, KEM, MAC) |
| `KDF_RK_HE(rk, dh_out)` | HKDF-SHA-256, salt = rk, ikm = dh_out, info = `hushpeer/v1/session/rk-he`, 96 B = root key ‖ chain key ‖ next header key. (Plain `KDF_RK` is not used: every session has header encryption.) |
| `KDF_CK(ck)` | HMAC-SHA-256 keyed by ck: input `0x01` → message key, `0x02` → next chain key (Signal's example values) |
| Setup output split | The one HKDF call of §6.1 (label `hushpeer/v1/session/setup`) outputs 128 B = `SKec` ‖ `SKscka` ‖ `HK_A` (Alice's first sending header key) ‖ `NHK_B` (Bob's first next header key) |
| `KDF_SCKA_CK(ck, ctr)` | Follow §5.2, the defining section; treat §7.2's text as an erratum. HKDF-SHA-256, salt = 0³², ikm = ck, info = `SPQR_PROTOCOL_INFO` ‖ `"Chain Next"` ‖ `u32_be(ctr)`, 64 B = next chain key ‖ message key. `"Chain Next"` is ours; list it as such. |

Quote the §5.2 and §7.2 sentences in the spec next to this reading. If §5.2 on a careful read fixes more than this table assumes (for example the output order), follow §5.2 and say so.

**3. Header encryption.** The whole Triple Ratchet header (classical header ‖ post-quantum part, including the chunk) is encrypted under the header key as one AEAD. Order on send: encrypt the body first, then the header. Body AD = session AD ‖ encrypted header, as the Double Ratchet §4 prescribes; so compute the header ciphertext first if the AEAD API needs the AD up front, and define the order exactly in the spec. Outside the encrypted header there is only the 8 B hint of §6.3.

**4. Bob's first ratchet key.** The X25519 half of `SPK_B` (or of the invite prekey), as in Signal's design, where the signed prekey is also the first ratchet key. This is the same key in the same role as in PQXDH plus the X-Wing sharing already allowed by decision 1; no wire change. Same conditions: reached only through the narrow `hp-crypto` function, output used only in `KDF_RK_HE` under its own label. HLD §6.1 lists the three uses.

**5. Old epochs.** The `PN`-style alternative of §5.7, not the two-epoch default: this network delivers far out of order. Skipped post-quantum chain keys follow the same limits as the classical ones (2000 per chain, 30 days). Report the header bytes it costs in the size table.

**6. Chunking.** A message carries a whole number n ≥ 1 of 32 B pieces, as many as fit after the content (HLD §6.2 now says this). Code: Reed-Solomon over GF(2¹⁶) as the Braid recommends (§3.5–3.6), written as a small self-contained module with no new dependency: piece i is the evaluation at point i, any k pieces reconstruct. Pieces in one message are consecutive, so the header carries one starting index and the count. Not RaptorQ: at 34–37 source pieces its overhead and per-symbol header cost more than they save. Put the module where the reference implementation can be compared against it piece by piece, and give it golden vectors of its own.

**7.** See O2.

**8. Smaller points.**
- Braid's internal MAC: left out. The header AEAD authenticates every Braid message (Braid §3.3 allows this). State it as a spec decision.
- `hmac`: approved, added to HLD §4.
- Body encryption: ChaCha20-Poly1305, key = the 32 B output of `KDF_HYBRID`, nonce = 12 zero bytes (each key encrypts exactly one message; add a debug assertion and a test that a message key cannot be used twice).
- Header encryption: the header key encrypts many messages, so it needs a nonce per message. Use the last 12 B of the body ciphertext (its Poly1305 tag, minus the first 4 B) as the header nonce; it is already on the wire, so it costs no bytes. If you see a flaw in this, say so in the spec and propose a 12 B random nonce instead; do not choose silently.

**9. Storage.**
- `synchronous = FULL` on the main database (identity, sessions, messages): "persist before send" has to survive power loss. `NORMAL` on the relay store: losing the last carried bundles on power loss is acceptable. The receive path commits a burst of incoming messages in one transaction and acknowledges only after the commit.
- The extra Windows build tools (Strawberry Perl, NASM) are accepted and go into the setup notes. `hp-store` must fail, not degrade, when OpenSSL was built without assembly on x86-64: a build-script check if practical, otherwise a test in the default test run. Propose the mechanism in M1a.
- SQLCipher's own logging: off (`PRAGMA cipher_log_level = NONE` or the equivalent for 4.20), with a test that a wrong key produces no output.
- OpenSSL arriving through `rusqlite` is covered by the approval. Record SQLCipher 4.20.0 and OpenSSL 3.6.3 in the dependency list; HLD §13 names them.

## Order of work from here

1. Implementor: check the NEON switch of O2 (an hour at most), then write `docs/spec/M1a-store-and-identity.md` and stop for approval.
2. After M1a is approved: build `hp-platform`, `hp-store`, `hp-identity`; write `docs/spec/M1b-session.md`; stop for approval.
3. After M1b is approved: a separate session executes `docs/briefs/M1-reference.md` while the implementor builds `hp-session`. Neither reads the other's code.
4. Cross-check, then M1 acceptance.

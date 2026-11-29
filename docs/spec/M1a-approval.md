# M1a spec — approval with corrections (orchestrator, 2026-11-29)

`docs/spec/M1a-store-and-identity.md` is **approved with the corrections C1–C6 below**. Apply them to the spec, set its status to "approved", then build. Every ⚑ item not mentioned here is accepted as written. `HLD.md` is already updated for everything in this file (§4, §5.3, §15, §17 still needs your ten constants: add them with the build).

The NEON result is accepted: `LIBCRUX_DISABLE_SIMD128 = "1"` for the whole build, the build-script guard and the symbol check at acceptance. HLD §4 now states the narrower exception and the real proof status.

## Corrections

**C1. The requester's `account_id` is an unproven claim until its manifest is verified.** Nothing in the request proves that the requesting device belongs to `requester_id`: `aik_pub` is public to that account's contacts and can be copied, and there is no AIK signature over the device key. So:

- Remove `aik_pub` from the request body. It authenticates nothing and costs 1984 B.
- Remove `dik_pub` and `device_id` from the body: the setup message carries them (encrypted, see Q4) and authenticates the DIK through the DH term. One copy only.
- Remove the requester's mailbox tags from the body. The reply goes to `reply_tag`; how the requester's mailboxes listen for it is M4.
- New rule, in §6.7 and §6.8: a contact created from a request is **provisional**. The requester sends its manifest in the session right after the request (single-use) or right after the acceptance reply arrives (reusable). The inviter makes the contact final only when that manifest verifies, its `account_id` equals the claimed `requester_id`, and it lists the session's `(device_id, dik_pub)`. Until then no message from the peer is shown and no address key set is sent to it. If the manifest contradicts the claim, the contact and session are deleted and an `IdentityEvent::RequestIdentityMismatch` is raised. If no manifest arrives within `INVITE_LIFETIME`, the provisional contact is deleted. For a single-use invite the reply therefore has two parts: an immediate acknowledgement (so the requester stops retrying), then the address key set once the manifest is verified.
- The lanes, the blocklist check and the tokens work on the claim; that is safe (a stranger still cannot compute a token, and a mismatch is caught at the manifest), but say so in the spec.
- Tests: a requester that claims another account's id with valid tokens (it shares a contact with the inviter) is accepted provisionally and then dropped at the manifest check, with nothing shown.

**C2. Replacement and retries are keyed on the authenticated device key, not on the claimed id.** As written (§7.3 "one live request per requester", §6.7 "same requester … re-send the stored reply"), anyone could replace a victim's pending request, or fetch a stored reply, by claiming the victim's `requester_id`. A request replaces a stored one, or counts as the same requester's retry, only if the setup authenticated the same `dik_pub`. Change the `UNIQUE` constraint to `(invite_id, requester_id, BLAKE3(dik_pub)[0..16])` and add a test for the attack.

**C3. The safety code is too short as specified (A5).** A code computed from both ids together, at 66 bits (words) or 40 bits (digits), is broken by a collision search: an attacker in the middle grinds two fake accounts until `code(A', B) = code(A, B')`, about 2³³ or 2²⁰ key generations. A5 itself (ids only, no transcript) is accepted; the construction changes:

- `fp(id) = derive_key::<16>(SAFETY_CODE, id)`; each account has its own fingerprint: 6 words (66 bits) or 20 digits (`u128_be(fp) mod 10²⁰`).
- The safety code is the two fingerprints, lower `account_id` first: **12 words or 40 digits**. Forging it needs a second preimage on one half (2⁶⁶ account generations, each costing an ML-DSA key generation).
- The words and the digits may now come from the same 16 bytes; drop the "disjoint bits" rule.
- HLD §5.3 says "12-word / 40-digit". The 6-digit code of the *nearby* method is a different, interactive mechanism and is unchanged.

**C4. Account creation must not delete anything on a doubtful open (§4).** "No `account` row → delete the databases and `vault.bin`" can destroy a real account if the open failed for another reason. Create the whole directory under a temporary name and rename it into place after the commit (fsync the parent). On open, a leftover temporary directory is removed; an existing final directory is never deleted automatically.

**C5. Manifest version and wrong clocks (A2, accepted).** Add to the spec: a restored device whose `now_s` is below a previous manifest's version (a clock was wrong) loses to the old manifest. When any contact or own device reports `StaleVersion` with its stored version, or the account-state backup shows a higher one, the device rebuilds with `max + 1`. The report message is M1b's to define; M1a only needs `build_manifest` to accept a known higher floor. List the case as an open item.

**C6. Mailbox tags in the invite bundle (Q3, accepted with a field).** Eight epochs, plus a `mbox_first_epoch` (u32, tag epoch of the first row) so the reader knows which row is today's. M4 rebuilds the bundle when the inviter is online at an epoch change.

## Answers

| # | Answer |
|---|---|
| Q1 | ALGORITHMS §14 is the rule, including the end condition. HLD §5.3 item 6 and §17 are corrected. |
| Q2 | Approved as proposed. |
| Q3 | Approved, see C6. |
| Q4 | Approved, and required: M1b encrypts the requester's `dik_pub` and `device_id` under a first-stage key from the ephemeral and KEM terms (and `invite_psk`), then mixes in `DH(DIK_A, SPK_B)`. Apply the same to ordinary session setup between contacts, so no setup message shows a long-term key. |
| Q5 | Approved. The 12-bit postage is checked for every request. |
| Q6 | Approved: 1000, never evicted, overflow handled as *Others*. |
| Q7 | Approved: both tests, with the control run. The unencrypted constructor must not exist in non-test builds. |
| Q8 | Approved. |
| A1–A4, A6 | Accepted. HLD §15 updated for A1. |
| A5 | Accepted with C3. |

## Notes

- With C1 the request shrinks from about 6.6 KB to roughly 4.6 KB (about 10 bundles). Report the final figure and how many requests fit in the 128 KiB relay quota per invite tag.
- The incremental `KeyPairBytes` that cannot be wiped: accepted as a listed residual. In M1b, drop the value as early as the Braid allows and say when.
- `cipher_memory_security = ON`: keep the 20% rule you wrote.
- Passphrase vault without a retry counter: accepted for M1; hardware vaults bring their own limits.

## Next

Build `hp-platform`, `hp-store`, `hp-identity` and the `hp-crypto` carry-over items with their tests; run the M1a parts of the acceptance list; then write `docs/spec/M1b-session.md` and stop for approval. The M1b spec must be implementable by someone who never sees the Rust code (`docs/briefs/M1-reference.md`), and must define the transcript format that brief refers to.

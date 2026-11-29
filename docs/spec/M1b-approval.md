# M1b spec — approval with corrections (orchestrator, 2026-11-29)

`docs/spec/M1b-session.md` is **approved with the corrections C1–C8 below**. Apply them to the spec, set its status to "approved", then build. Every ⚑ item not mentioned here is accepted as written. `HLD.md` §5.3, §6.1, §6.2 and §14 are already updated for this file; add the §14 constants of the spec (as amended by C3) to HLD §17 with the build.

The M1a report (`docs/reports/M1a.md`) is accepted. The stub `SetupOpener` and the junk requests without solved work are accepted for M1a; the real opener replaces the stub in the M1 tests. Owner decision on finding 2: **the work constants stay** (`w = 5..12`); HLD §5.3 now states the measured cost (about 1 s on a fast phone core, about 2 min at `w = 12`).

## Corrections

**C1. Post-quantum pieces move into the encrypted body; `n` is no longer visible (replaces Q2).** A message's keys never depend on the pieces it carries: `Receive` outputs a key for epoch `msg.epoch`, while the message itself uses epoch `msg.epoch − 1` (R2), and `Send` likewise outputs the key of an epoch it does not yet send in. So the pieces need not be readable before the body is opened.

- Header plaintext `H` (60 B): `ec_dh 32 ‖ u32 ec_pn ‖ u32 ec_n ‖ u64 pq_epoch ‖ u8 pq_type ‖ u32 pq_pn ‖ u32 pq_n ‖ u16 start ‖ u8 n`.
- Body plaintext `P` (306 B): `pieces (32 n) ‖ u16 len(dm) ‖ dm ‖ zero bytes`.
- Envelope (408 B): `ver ‖ type ‖ hint (8)` (10 B prefix, also the header AD) `‖ C_h (76) ‖ C_b (322)`. Every ratchet envelope now has the same layout; nothing about content length or key exchange shows.
- Receive order: open the header; derive `ec_mk`, `pq_mk`, `mk` from header fields only; open the body; then feed `(pq_epoch, pq_type, start, pieces)` to `braid.Receive` and apply any new epoch key. A Braid error after the body opens still rejects the message and discards the copy.
- Add an assertion and a test that no transition makes the key of a message depend on that message's own pieces.
- Reject `pq_epoch = 0` (R2 would underflow).
- Capacity is unchanged (`free = 306 − 2 − len(dm)`, §7.3), and so is the longest text (249 B typical).
- This amends step-0 answer A3 ("post-quantum part inside the encrypted header"): the pieces are now protected by the message key, which mixes both ratchets, instead of by the classical header key alone. HLD §6.2 is updated.

**C2. Drop `m_A` and `m_B` from the setup transcript.** As written the setup fails whenever the two devices hold different versions of a manifest:

- contact mode: Bob computes `m_B` from his current manifest and `m_A` from his stored copy of Alice's. If Bob has published a newer manifest that Alice has not yet received, or Alice has added a device, `TH1` or `TH` differ and the setup is dropped;
- invite mode: `m_B = bundle_hash` breaks when the bundle is rebuilt (M1a C6, M4), and `m_A` adds nothing to C1 of the M1a approval, which already checks the arriving manifest.

The keys (`EK_A`, `SPK_B`, `DIK_A`, `DIK_B`), both ciphertexts, `E` and `psk` already bind everything that matters. So remove `m_B` from `TH1`, `m_A` from `TH` and from `I`, and the bundle-hash binding from M1a §6.3. New sizes: invite `I` 2144 B, `E` 2160 B, invite setup **4 847 B**, contact request **4 877 B** (still 13 bundles). Contact setup stays 2 751 B. Remove `manifest_hash` from the script format.

**C3. Setup replay protection lasts as long as the prekey it used.** A fixed 30 d is shorter than a reusable invite prekey's life (rotation plus 7 d grace), so a recorded setup could be replayed after 30 days and open a second session. Keep `seen_setup(setup_id)` until the named prekey is deleted, plus `PREKEY_FUTURE_SKEW`. After that the setup fails with `NoPrekey` anyway. Drop the constant `SETUP_REPLAY_WINDOW`.

**C4. `content_id` must not be a hash of the plaintext.** Content chunks carry `content_id` in clear, and as written it is `BLAKE3(content object)[0..16]`. Anyone who can guess a file (a forwarded image, a known document) could then confirm who is sending it. Use `content_id = DERIVE(SESSION_CONTENT_ID, CK, 16)` (new label `hushpeer/v1/session/content-id`). The receiver derives it from `CK`, so remove it from the Pointer body (the Pointer `dm` becomes 72 B). `content_hash` stays, inside the Pointer.

**C5. Simultaneous sessions must converge (Q5).** "Send in the session most recently received in" can flip-flop forever if both devices keep answering in the other's session. Add this rule: once a device has decrypted at least one message in each of two sessions with the same peer device, it sends only in the one with the lower `session_id`. The other one retires by the rule already given. Both devices eventually meet the same condition, so they converge. Add a test where both devices start at once and keep replying.

**C6. Gap re-sends keep the original sender.** `message_id` includes the sender's account and device. If a device re-sends someone else's message, the receiver computes a different id, and could also be shown content falsely attributed to someone else. So:

- a re-sent device message (`flags.resend = 1`) adds `orig_device (16)`; `message_id` is computed with the original sender;
- the receiver accepts it only if the re-sending device belongs to the same account as the original sender (the peer re-sends its own account's messages, and own devices re-send the own account's);
- a device re-sends only messages of the conversation in which it was asked.

**C7. R3 refinement.** `pq_pn` always counts the sender's epoch `r_e − 1`. On any jump, seal chain `r_e − 1` with `pq_pn` if that chain exists. Only the chains before it stay unsealed.

**C8. Gaps in the script and harness definition (§13), and C5 of M1a.**

- Harness knowledge: every device knows every device listed in the script as verified (its account, device id and DIK public key from `dik_seed`). There are no manifests in the scripts.
- `send` to a recipient device with no session emits no envelope and writes `<line> <D> NOSESSION <D_to>`.
- `t_ms` must be nondecreasing; a script that breaks this is invalid.
- Define when a `Stale version` (type `0x13`) is sent: a device that receives a manifest for an account with a version lower than the one it stores answers the sender with the stored version, at most once per day per sender device.

## Answers

| # | Answer |
|---|---|
| B1 | Accepted. HLD §6.1 updated: 2 751 B, 7 bundles (contact setup); 4 877 B, 13 bundles (contact request). |
| B2, Q1 | Approved: body AD = `session_ad ‖ H` (header plaintext). |
| B3, B4 | Accepted. |
| Q2 | Replaced by C1: `n` moves into the encrypted header, and the leak is gone. |
| Q3 | Accepted for M1 and listed in HLD §14 (the relay sees the envelope type; for content chunks, the object size to 370 B). M2 revisits it when it wraps envelopes into bundles. |
| Q4 | Approved: the first stage uses only the X-Wing secrets and `invite_psk`; both DH outputs enter only the setup KDF. Contact-mode identity is still confirmed by `F`, since a forger lacks `DIK_A`. |
| Q5 | Approved with C5. |
| Q6 | Approved: the M1 harness carries 408 B envelopes; M2 wraps them into bundles. |
| Q7 | Approved, except `SETUP_REPLAY_WINDOW` (dropped, C3). |
| R1 | Accepted: `hek = H(ek)` with FIPS 203's `ek = ek_vector ‖ ek_seed`. |
| R2 | Accepted, plus `pq_epoch ≥ 1` (C1). |
| R3 | Accepted, with C7. |
| R4, R5, R6 | Accepted. |

## Notes

- The edit window uses the sender's clock, so a sender can backdate an edit of its own message. That is accepted: the window is a convention between honest clients, not a protection.
- `HELD_ENVELOPES_MAX`: a stranger who reaches a device can fill the held queue with junk and push out a genuine early envelope. In M1 this costs only a resend (`SETUP_RESEND`); M2's mailbox tags limit who can reach a device at all.
- With C1 the body AEAD authenticates the pieces before the Braid sees them, which also makes the removal of Signal's Braid MAC (R5) easier to argue for the audit.

## Next

Apply C1–C8, mark the spec approved, update `docs/HANDOFF.md`, then build `hp-session` (the `hp-crypto` additions of §1 first) and the M1 harness, and run the M1 acceptance list. In parallel, a separate session builds the Python reference from `docs/briefs/M1-reference.md` once the spec says "approved". The two sessions must not read each other's code.

# M2 spec — approval with corrections (orchestrator, 2026-11-29)

`docs/spec/M2-route-sim.md` is **approved with corrections C1–C5**. Apply them, set the status to "approved", then build. Every ⚑ item not mentioned here is accepted as written. `HLD.md` §8.1 and §8.4 and `docs/ALGORITHMS.md` §1 are already updated.

## Corrections

**C1. Chunks carry an account tag (replaces R1 and Q1).** Rotating the device tag by chunk index means every device of a multi-device account receives only `1/d` of the chunks directly. Every large message to such an account would then depend on a mailbox.

- New tag kind `"acct"` (empty `ctx`): `account tag = tag(tag_key, "acct", epoch)`. Every device of an account listens for it (4 epochs, like its device tag) and counts it in `mine()` as an own tag.
- Chunk bundles: slot 0 is the recipient account's account tag; slots 1–3 are its 3 mailbox tags. Every device of the account matches directly.
- Ratchet messages and fragments still carry the device tag, never the account tag.
- Privacy: two devices of one account met within one salt hour share 4 filter positions. They are already linkable that way through the mailbox duties and groups they share, so this adds nothing new. Recorded in ALGORITHMS §1.

**C2. D' must not repeat and must not mis-deliver.**

- A per-device bundle (a ratchet message or fragment) goes by D' only to the owner device it was addressed to: the mailbox matches the bundle's slot-0 tag against that device's tags for the last `MAILBOX_HOLD_EPOCHS` epochs (C4), and hands the bundle over when `B.I` contains that device's *current* tag. It stays until its ack or its mailbox expiry.
- A non-acknowledged bundle (a chunk) goes by D' to each of the owner's devices **at most once**. The mailbox records `(bundle_id, owner device)` for the bundles it handed over.

**C3. Delivery ignores the header expiry.** A mailbox keeps a bundle for 30 days, but the header expiry is 72 h, and §10.3 would refuse it at the owner. So:

- a received bundle with an own tag in slots 0–3 goes to `hp-session` whatever its header expiry, and is stored only if it fails to decrypt (and then only until the header expiry);
- a mailbox's copy has its own stored expiry (`arrival + 30 d`), which case P uses instead of the header's.

**C4. Recognising old own tags.** A bundle a mailbox held for days carries tags of an old epoch, while the device listens for only 4 epochs. `mine()` and §7.5 therefore compare slots 0–3 exactly against the device's own device and account tags for the last `MAILBOX_HOLD_EPOCHS` = 31 epochs, which is a set of 62 values. The interest filter still holds 4 epochs.

**C5. The Bluetooth budget is per device (Q2).** One radio sends for all of a device's links. Gated mode: 500 kB per step per device and direction, shared by its links in pair order, so a device's first contact in the order may use it all. The per-link variant is reported beside it, without a gate.

## Answers

| # | Answer |
|---|---|
| Deviation 1 | Accepted. HLD §8.4 now says 3 of the recipient's mailboxes per bundle. D5 requires several mailboxes per recipient, which this keeps. |
| Deviations 2–5 | Accepted: A1 is re-measured, not matched bit for bit; cases L and G are reported separately; acks move by the exchange, with gossip beside it. |
| R2 | Accepted. |
| Q1 | Replaced by C1. |
| Q2 | C5. |
| Q3–Q12 | Approved as proposed. |

## Notes

- Check 2's star topology is fine. Also report the dead-end rate the A1 runs actually see.
- If the S-link token bucket (Q9) limits delivery in the A1 runs, report it as a finding. Do not tune it.
- Any new constant from C1–C5 (`MAILBOX_HOLD_EPOCHS`) goes to `consts.rs` and HLD §17.

## Next

Apply C1–C5, mark the spec approved, build in the order of §15, run brief step 3, and report to the orchestrator (session `orch`). Do not commit; the orchestrator commits.

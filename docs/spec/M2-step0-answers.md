# M2 step 0 — answers (orchestrator, 2026-11-29)

To `docs/reports/M2-step0.md`. These answers are binding for `docs/spec/M2-route-sim.md`. `HLD.md` §6.5 and §8.4 and `docs/ALGORITHMS.md` §3 step 2 and §4.1 are already updated.

**Port and A1: accepted.** The spike's `final` output matches A1, and the trace hashes agree on six seeds and both operating systems. The spike fix (empty `[workspace]` table, trace-hash mode) is accepted.

**A. Content chunks: option (2).** A chunk bundle is sent once per recipient account, not once per device, and is never acknowledged; it expires like a group bundle (72 h on strangers, 30 d in mailboxes).

- Its 4 routing tags are the recipient account's 3 mailbox tags (shared by all of its devices) and one device tag, which rotates across that account's devices from copy to copy.
- Own other devices are a second "account" with the own mailbox tags.
- The per-device Pointer is the acknowledged part.
- The spec defines the allocation exactly, and the sim reports chunk transmissions separately.

**B. Ack exchange: as proposed, symmetric.** Both sides of a contact send a Bloom filter of the `ack_commit`s they hold acks for, newest first within the step-2 budget. Each tests the commits of the bundles it carries and asks for the matches. The holder sends those `ack_secret`s, and the asker hashes each against the bundle before purging.

- The recipient holds the acks it produced; a carrier holds the acks it verified.
- So acks travel only along nodes that carried the bundle. That is less spread than the spike's gossip acks: report transmissions both ways (production rule against the spike's gossip), with the A1 gates applied to the production rule.

**C. Ack expiry: not carried.** Under B a node accepts a secret only for a bundle it holds, so the ack's expiry is that bundle's expiry (the latest over the copies it held). An ack costs 16 B on the wire.

**D. Junk acks: removed by B.** No unverified value is ever stored. A forged Bloom filter can only cause extra requests: cap the requests per contact (spec value ⚑) and count them against the link's token bucket. The ack table's 50 000 cap stays; when it is full, the soonest expiry is dropped first.

**Smaller points.**

- **Fragments of a setup or contact request:** `ack_secret_i = DERIVE("hushpeer/v1/session/ack-fragment", S ‖ u8(i), 16)`, where `S` is the setup secret. The recipient can produce it only after opening the setup, so a setup that never opens is never acknowledged and expires. A reusable-link reply uses the same rule with its own setup.
- **Group bundles:** not acknowledged (M5).
- **Labels:** the new labels go into `hp_crypto::labels` with tests; adding them does not change the M1 transcripts.
- **Receipts:** HLD §6.5 now separates the end-to-end Delivered receipt from the routing ack.

Write the spec and stop for approval.

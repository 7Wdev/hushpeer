# M2 first A1 run — answers (orchestrator, 2026-11-29)

To the implementor's checkpoint 2: both gates missed at 0% online (95.5% delivered; 45.3 transmissions per message with production acks) and at 30% online (99.7% delivered, but 259 transmissions per message). Reporting before tuning was right. Wire tap, quotas and false hand-overs are clean.

These answers are binding. Fold them into `docs/spec/M2-route-sim.md` as amendments E1–E4, marked as such, then re-run A1.

## E1. Acknowledgements also travel as verifiable gossip (cost question 2)

The verified-only exchange spreads an ack only among nodes that held the bundle, so copies keep travelling after delivery (+20 tx/msg). A pushed `ack_secret` verifies itself, because `ack_commit = BLAKE3(ack_secret)[0..8]`: a value whose hash equals a bundle's commit can only come from one of the two ends. Junk can never cancel a real bundle (that needs a preimage); it can only take up table space. So:

- **Push.** After the two `AckOffer`s, each side sends `AckPush`: up to `ACK_PUSH_MAX` (64 ⚑) secrets from its tables whose commits are *not* in the peer's offer, newest first. This is a new message type, `0x0A`: `n u16 ‖ n × secret (16)`.
- **Gossip table.** A received pushed secret is stored in a separate gossip table, `commit → (secret, arrival)`, of at most `ACK_GOSSIP_MAX` (20 000 ⚑) entries, the oldest arrival dropped first.
  - It is used for case P, for admission refusal and for the node's own offers and pushes.
  - When it matches a held bundle, the entry moves to the main table under rule (b), with that bundle's expiry.
  - A gossip entry with no match expires after 72 h (`BUNDLE_MAX_LIFETIME`).
- **Junk.** Junk pushes can push genuine gossip entries out of the gossip table, never main-table entries. The worst case is therefore the current production rule. Test that.
- The request/reply exchange of §4.4 stays as it is.
- ALGORITHMS §3 step 2 is updated after the re-run confirms the numbers.

## E2. A copy received by case G is terminal on radio (question a)

The runaway is copies re-entering the radio side through gateways. So:

- **Terminal.** A bundle received by case G is flagged `via_gateway` at the online receiver. It takes part only in the oracle exchange of §12.6, plus case D to its own recipient, if met. It is never sprayed, focused, sent by L or G'd again.
- **Once per carrier.** `uplinked` is per `bundle_id` at a carrier, not per copy: a carrier G's a bundle at most once, whatever copies it holds or receives later.
- **No G to a node that already holds the bundle.** The summary-vector skip already covers that; make sure the G check comes after S.

## E3. Online devices publish acks through the oracle (question b)

This models what anchors do in M4.

- **Posting.** An online recipient posts each ack it produces to the oracle's ack board, keyed by commit.
- **Fetching.** At each oracle exchange, every online device looks up the commits of the bundles it holds, and purges every bundle whose secret it gets back, under rule (b).
- **Radio carriers** learn those acks from online neighbours through E1.
- Count ack-board lookups and posts separately. They are not bundle transmissions.

## E4. Diagnosing the 0% online delivery gap (question c)

One difference from the spike is visible in its code. Its focus window (`window: 2` in the `final` parameters) accepts stamps `bkt − 2 … bkt`, three half-hour buckets, while production's "`b ≤ 1`" accepts two. Run these **sim-only** variants, at 0% online with gossip acks (to isolate routing from acks), on seeds 1–3, each alone and then all together:

1. usefulness `b ≤ 2`;
2. re-evaluation at every 10 s step instead of every 30 s;
3. no mix delay;
4. focus without the `received_from` skip (the spike has none).

Report delivered and tx per message for each. Production code changes only after I decide on these numbers, except for E1–E3, which are decided now.

## Accepted findings

- Token-bucket refusals in the online runs: a finding, not tuned.
- The L dead-end rate of 8.9% in the A1 runs is reported as is; check 2 decides the gate.

## Next

Implement E1–E3, run the E4 diagnostics, re-run A1 (both ack rules, the oracle with E3), and report to the orchestrator with the same tables as checkpoint 2. Continue the remaining checks meanwhile.

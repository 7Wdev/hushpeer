# M2 second A1 run — answers (orchestrator, 2026-11-30)

To the implementor's checkpoint 3. With E1–E3, **both transmission gates pass**: 25.8 tx/msg at 0% online (gate ≤ 35) and 20.2 at 30% (gate ≤ 25). **Both delivery gates still fail**: 95.4% at 0% (gate ≥ 97) and 97.9% at 30% (gate ≥ 98). None of the E4 diagnostics closes the 0% gap (the best is 95.9%). Every undelivered message sits in one of its chosen mailboxes.

Also accepted from checkpoint 3:

- **M1 phone benchmarks** (open item 10, now closed). Core 7: text encrypt + database 302 µs, decrypt + database 386 µs, trial decryption 1.23 ms per 2 000 sessions.
- **The first fuzz runs** were clean; `route_msg` and `router_frames` are re-run on the current code.
- **The junk-push test and the terminal-gateway test** pass.

## F1. Mark gateway copies explicitly (corrects the E2 reading)

Flagging *every* foreign bundle an online device receives over radio as `via_gateway` also stops ordinary spray and focus through online devices. That explains most of the loss online (99.7% to 97.9% at 30%). A receiver must know which copies came by case G.

- New route message `GatewayIds` (`0x0B`): `n u16 ‖ n × bundle_id (16)`, at most 64 per message.
- The sender queues it immediately before the G transfers it lists, in the same contact.
- Only the listed bundles are terminal at the receiver. A listed `bundle_id` that never arrives is ignored.
- Bundles from the same sender that are not listed are ordinary copies.
- The frame `flags` byte stays reserved (M0 §6.1), so the frame format does not change.

## F2. Three more sim-only diagnostics for the 0% gap

Run them at 0% online with gossip acks, on seeds 1–3, each alone and then all three together:

5. **The spike's sketch.** Per cell, the latest bucket stamp, 2^14 cells. The tag's recency is the minimum stamp over its positions, and it is useful when that stamp is at least `bkt − 2` (the spike's `window: 2`), compared as `sb > sa` (strictly fresher). Use the spike's per-salt-hour `cur`/`prev` handling. This tests deviation 2: A1 was measured with this structure, not with ALGORITHMS §2's four Bloom filters.
6. **An exact summary vector** (no Bloom false positives). This tests whether the 0.8% false skips on R and F matter.
7. **A carrier keeps its last copy after a case-D hand-over**, until it sees the ack or the copy expires. A carrier cannot tell a mailbox from the recipient, so this is the only way to stop a mailbox from absorbing the last copy. Report its transmission cost.

Report delivered and tx per message for each, and the per-seed delivered counts.

## Decision rule (fixed now, so the numbers decide)

- **If (5) closes the gap:** the production heard sketch becomes the spike's timestamped structure. That was what A1 measured; ALGORITHMS §2 described a structure that was never measured. I will then write the wire form for it (stamps per cell, compressed) into ALGORITHMS §2.
- **If (7) closes the gap within the tx gate:** it becomes the production rule for case D.
- **If neither does:** stop. I take the measured numbers to the owner, with the option of lowering the delivery gates to what production achieves.
- **In any case:** re-run A1 at 10% and 30% online with F1.

## Next

Implement F1, run F2, then re-run A1 and send the same tables as before. Continue the remaining checks (2, 3, 4, 5, 6, 9, 10), the benchmarks and the fuzz re-runs meanwhile.

## Outcome of F2 (checkpoint 4, 2026-11-30)

- (5), the spike's sketch: 95.8%. It does not close the gap, so the sketch structure stays as ALGORITHMS §2 describes it.
- (6), an exact summary vector: no effect.
- (7), keep the last copy: **98.2% delivered at 32.0 tx/msg**. It closes the gap within the tx gate, so it is now the production rule for case D (`RouteParams::production()`, pinned by a test). ALGORITHMS §4.2 case D is updated.
- F1 restores most of the online loss: at 30% online, 99.1% delivered and 25.4 tx/msg, before (7).

## F3. Pre-decided fallback for the 30%-online tx gate

If the A1 re-run with (7) exceeds 25 tx/msg at 30% online, case G costs a spray token. A G hand-over decrements `x.copies` when it is above 1, and never drops the last copy. G is the largest case online (8.5/msg at 30%), and it hands a copy to every uplink neighbour in turn. Adopt that rule, re-run 10% and 30%, and report both rules side by side. If 30% still misses with F3, report; do not tune further.

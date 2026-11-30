# M2 scale diagnosis — answers (orchestrator, 2026-11-30)

To the implementor's scale diagnosis, parts (a)–(g) (see the addendum in `docs/reports/M2.md`).

Findings on 1 000 devices, seed 1:

- Epidemic delivers 100%, production 75.4% at 136 tx/msg.
- 83% of focus moves rest on recency that no real contact backs.
- Which tag supplied the peer's recency is split uniformly across the four tags: the signature of Bloom false positives.

## G1. Adopt (g), no revisits, as production now

The summary vector also lists the `bundle_id`s the node released in the last 6 h, within `SUMMARY_MAX`, so case S skips any hand-back to an earlier holder.

- It is better on every A1 row: 98.4% / 29.6, 99.3% / 31.3 and 99.6% / 25.3.
- At scale it cuts revisits from 43% to 1.4% and tx by 30%.
- (d), focus on the device tag only, is **not** adopted: it costs about a point of delivery at 0% online, and seed 1 drops to 380.

## G2. Next test: a saturation guard for the heard sketch

This depends on the fill counter that is running now. If false-recency F moves concentrate where the receiver's sketch is heavily filled, test these, sim-only, each with (g), on 1 000 devices and then on the A1 rows:

- (h) a bucket whose fill exceeds T is treated as "unknown" (recency 4), for T = 15%, 25% and 35%. This mirrors §5's guard for `R1`. The fill travels with the `SketchReply` (it is computable from the position set), and the sender applies the same guard to its own sketch;
- (i) no folding: the sketch at 2^15 bits on M links (fill halves; the wire size doubles). Report the bytes per contact.

Report delivered, tx, F per message and the true-recency share of F moves for each. If the fill counter shows *no* concentration, report that instead, and I will decide the next step.

## G2 outcome (2026-11-30) and G3, a pre-decided adoption rule

Fill concentration is confirmed: below 10% fill, 85% of F moves are true; at 30–39% fill, 6% are. Measured at the size each link actually sends (2^13 on S links), so the implementor's correction stands. On 1 000 devices:

- (i), the unfolded 2^15 sketch: 79.3% delivered at 39.0 tx/msg, 97.5% of F moves true, +50% bytes per contact (mean 53 kB, p95 190 kB, against a 500 kB step budget). A1 is neutral.
- The guard (h) trades delivery against tx; T = 35% is its best point.

**G3.** When the 2 000-device runs finish:

- **Adopt (i) as production:** the heard sketch is sent unfolded at 2^15 on every link. `SketchReply` accepts 2^15 in production (remove the `sim` gating); ALGORITHMS §2 changes "folded to 2^13 on Bluetooth" accordingly.
- **Add the guard at T = 35%** only if (i)+T35 beats (i) alone on delivery at 2 000 devices and costs nothing on the A1 rows.
- **Then finalise M2:** re-run the final A1 table and checks 5 and 9; fuzz `route_msg` on the widened decoder (10 min, WSL); run the tests on Windows and in WSL; clippy; update the report.
- **Delivery at scale** stays below epidemic. That is recorded as an open item for later milestones, not an M2 gate (ALGORITHMS §16 check 6 asks only for budgets).

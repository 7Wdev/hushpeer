# M5a step 8: the mailbox acceptance tests M1, M2 and M9 (spec §9.2)

Cloud helper (step 8 tests), 2026-12-23, branch `claude/m5a-step8-mailbox-tests` on 6d (`7c37ec6`, which has `main` up to `d60cfd8` and R1). Linux, release builds. Tests and `hp-sim` code only; no product code, wire format, constant or check is changed. On `main` since 6d is there (`90d1399`); the tests ran again on it, see "M1 and M2". It replaces the draft of 2026-12-17 on `claude/wip-m5a-step8-mb` (debug builds, M9 scaled down). The other half of step 8 is in `M5a-step8.md`, on `claude/m5a-step8-tests`.

## Failures, misses and NOT MEASURED first

- **No acceptance number is missed.** M1 and M2: 200 of 200 within 60 s in both runs. M9 is a measurement, not a gate, and is now at the spec's size.
- **Q-6d-1 has a price (for orch):** 6.7 % of the chances that a carrier had to hand a mailbox a bundle were missed in the week's run, because the mailbox no longer advertises tags more than about a day old. See the end.
- **M1 and M2 move the clock, not the network.** The owner is away 48 h of engine time, but some minutes of real time. The relays' carried copies, the anchors' registrations and the internet nodes' timers run on real time, so a relay's copy can outlive the 48 h and stand in for the mailbox. The tests therefore also assert that the mailbox held every message before the owner returned.
- **The engine has no command to exclude a contact from being a mailbox** (`ExcludeMailbox`, spec §5.1 and §8). M1 and M2 call `hp_identity::mailbox_store::set_excluded` on the stopped owner's store, as that command would.
- **Not measured:** the mailbox alone on Windows, a real device, M9 with another seed.
- The draft's open item, a second single-use join that never completes, is explained in `M5a-step8.md`: it is slow, not stuck.

## M1 and M2 (`hp-netsim`)

    cargo test --release -p hp-netsim --test app mailbox_ -- --ignored --nocapture --test-threads 1

The setup: an anchor R1; the owner O, its mailbox M and three senders S1–S3, each behind its own NAT. All are contacts of O, and the senders are contacts of M too. O excludes the senders, so M is its only mailbox. Every engine shares one clock, which the test moves forward (the simulated network keeps real time). O chooses M a day after its first choice, M accepts, and the senders get O's address key set with M's key. O goes away. The senders send 100 messages, the clock moves a day, they send 100 more, and they leave. The clock moves another day, and O returns. In M2, O returns unable to reach R1 and anchors at R2, which started while O was away.

| Test | Run | Mailbox held before the return | Received | Within 60 s | Time after the return (p50 / p95 / max) | Shown twice | V10 |
|---|---|---|---|---|---|---|---|
| M1 | 1 | 203 | 200 of 200 | 200 (target ≥ 99 % ⚑: met) | 0.91 / 11.06 / 12.40 s | 0 | (not checked) |
| M1 | 2 | 203 | 200 of 200 | 200 (met) | 5.04 / 16.01 / 17.27 s | 0 | (not checked) |
| M2 | 1 | 203 | 200 of 200 | 200 (met) | 2.03 / 13.36 / 17.51 s | 0 | nothing announced for the owner's mailbox tags |
| M2 | 2 | 201 | 200 of 200 | 200 (met) | 4.82 / 16.56 / 17.84 s | 0 | the same; R2 carried none of them |

**Again on `main` (`90d1399`: 6d with C, the anchor round and variant C of the tags), 2026-12-23, Linux, release, one run each:**

| Test | Mailbox held before the return | Received | Within 60 s | Time after the return (p50 / p95 / max) | Shown twice |
|---|---|---|---|---|---|
| M1 | 200 | 200 of 200 | 200 (met) | 0.36 / 8.82 / 10.07 s | 0 |
| M2 | 203 | 200 of 200 | 200 (met) | 3.20 / 14.78 / 17.68 s | 0 |

Since every holder keeps a bundle until its ack, the relays still carried copies when O returned: R1 all 203 in both tests, R2 139 in M2. So the times say how fast O gets everything, not how fast the mailbox alone is; that the mailbox had every message is checked before O returns.

**With the mailbox alone, and all three on `main` `123ec84` (the privacy round), 2026-12-24, Linux, release, one run each, side by side:**

| Test | Up when O returns | Received | Within 60 s | Time after the return (p50 / p95 / max) | Shown twice |
|---|---|---|---|---|---|
| **M1, the mailbox alone** | M, and nobody else | 200 of 200 | 200 (target ≥ 99 % ⚑: met) | 9.52 / 30.77 / 33.32 s | 0 |
| M1 | M and R1 | 200 of 200 | 200 (met) | 3.85 / 14.61 / 16.01 s | 0 |
| M2 | M, R1 (out of reach) and R2 | 200 of 200 | 200 (met) | 4.39 / 15.72 / 17.26 s | 0 |

- **What "alone" is:** the senders and R1 are stopped once the bundle of each of the 200 messages is in M's bucket (checked bundle by bundle). Then O returns. No relay is up, new or old: O and M, each behind a NAT with endpoint-independent mapping and port-dependent filtering, find each other by the DHT. That is the smallest setup there is. An earlier run of it took 34.1 s for all 200, and one with a new, empty relay 32.5 s, so a relay adds nothing here.
- So the mailbox does it by itself, in about twice the time that it takes with a relay's copies beside it.
- *Windows* (the orchestrator, on `0a54d05`): M1 200 of 200, 0.70 / 9.88 / 11.39 s; M2 200 of 200, 2.72 / 10.37 / 12.62 s.

"Mailbox held" counts the bundles in the owner's bucket; a few of them are not messages. V10 looks for an `IH_held` or `IH_tag` of any mailbox tag of the owner, epochs now − 4 to now + 4.

## M9 (`hp-sim`)

`hp-sim m9 [--devices N] [--days D] [--msgs-per-day K] [--steps S]`, built on the spike's mobility model (communities, LAN meetings, Bluetooth budgets, 10 s steps) with real `hp-route` routers. Each message names up to 3 mailboxes of its recipient. Slot k holds mailbox k's tag at the build epoch + k − 1 (the numbers below were measured with this; the simulator has variant C's tag days since), and the expiry has the mailbox jitter (`mailbox_expiry_ms`). A receipt counts when a chosen mailbox first receives a message. It is first-hand when the link peer is the message's sender. Each guesser's precision is the share of its guesses that are first-hand. The base rate is the share of all receipts that are first-hand. Tests: `crates/hp-sim/tests/m9.rs`.

Seed 1, 200 devices, 400 messages a day:

| Run | Messages | Delivered | Receipts at chosen mailboxes | First-hand (base rate) |
|---|---|---|---|---|
| 2 days | 400 | 99.2 %, median 113 min | 603 | 18 (3.0 %) |
| **7 days (the spec's size)** | 2 400 | 99.3 %, median 117 min | 3 588 | 138 (**3.8 %**) |

| Guesser ("the link peer is the sender") | 2 days: precision, recall | 7 days: precision, recall |
|---|---|---|
| every bundle from a peer | 3.0 %, 100 % | 3.8 %, 100 % |
| the first 4 bundles on a fresh link | 3.0 %, 100 % | 3.8 %, 100 % |
| the first bundle on a fresh link | 2.9 %, 94.4 % | 3.4 %, 84.1 % |
| within 30 s of link-up | 3.2 %, 94.4 % | 4.2 %, 94.2 % |
| expiry within 6 h of the maximum lifetime | 4.2 %, 100 % | **5.0 %**, 92.8 % |

- No guesser does much better than the base rate. The best one, the expiry guesser, is right once in 20 guesses, at 1.3 times the base rate. This is the baseline that the mixnet (M8) must improve.
- Every first-hand receipt came by case `Dm`.
- "The first 4" says nothing at these rates: few links carry more than 4 of these bundles.

### Q-6d-1: the duty-tag filter

At every new link, for each bundle the carrier holds for a message whose chosen mailbox is the peer, that has not received it, and whose message is not yet delivered, the run asks: is one of the mailbox's tags in the peer's interest filter (the current epoch and the next 3)? If not, is one at least accepted (back to `MAILBOX_HOLD_EPOCHS`), so the bundle would be taken but is not offered?

| Run | Tag advertised | Accepted, not advertised | Neither | (mailbox, message) pairs not advertised | received later | message never delivered |
|---|---|---|---|---|---|---|
| 2 days | 576 | 34 (5.6 %) | 0 | 15 | 6 | 1 |
| 7 days | 3 543 | 253 (6.7 %) | 0 | 112 | 23 | 16 |

- "Never delivered" counts messages that nobody delivered in the run. It does not say that the filter caused it.
- Advertising older epochs would close the gap, but it costs filter space (the 48-tag cap) and shows a mailbox's older tags to every link. That is for orch to weigh.

## Checks

`hp-sim`'s own tests pass (`m9` 2 of 2, `checks` 2 of 2, `port` 2 of 2). `cargo clippy -p hp-netsim -p hp-sim --all-targets -- -D warnings` is clean on 1.100.1, and `tools/privacy-check.py --tree` and `--log` are clean. The full gate of 6d was not run again here, because this branch changes tests and `hp-sim` only.

# M5a step 8: the mailbox acceptance tests M1, M2 and M9 (spec §9.2)

Cloud helper, 2026-12-17, branch `claude/m5a-step8-mb` from `faddbb3` (6d chunk F). Linux, debug builds, on a machine shared with other agents (load average 20–45 during the runs), so every wall-clock time below is slow against a quiet PC. Not pushed.

## Failures, misses and NOT MEASURED first

- **Fixed here: no ordinary message carried a mailbox tag (`hp-node`, `4fbc1ef`).** A send's outbox rows stored `now + LIFETIME_MS` as their expiry, but a row's `created_ms` is the commit's time, a moment later. `build_pending` then took every such row for one of a shorter lifetime, and put no mailbox tag in slots 1 to 3. So no mailbox ever held a message: M1 and M2 showed none of a sender's 99 built rows to the owner with a mailbox tag, and the mailbox's bucket for the owner empty. M1 still passed (200 of 200, p50 36.3 s, max 48.9 s), on the relays' carried copies alone. **M2 lost 100 of 200**: the 100 messages sent 48 h before the return, whose carried copies were gone; the other 100 arrived within 5 s. The engine's unit tests use a clock that never moves, so build and commit always had the same time there. The rows now store 0, the usual lifetime from `created_ms`. Test: `a_sends_rows_keep_the_usual_lifetime_when_committed_a_moment_later` (it failed before the fix). After it, both M1 and M2 pass, with the mailbox holding every message.
- **M1 and M2 move the clock, not the network.** The owner is away 48 h of engine time, but about 10 min of real time. The relays' carried copies, the anchors' registrations and the internet nodes' own timers (which keep the system clock) run on real time. So a relay's carried copy can outlive the 48 h here, and stand in for the mailbox; in a real absence it would be gone, as M2 showed before the fix. The tests therefore also assert that the mailbox held every message before the owner returned.
- **M9 is run scaled down, not at the spec's size.** The spec asks for 200 accounts and a week of sim time. A debug build takes about 65 s per sim hour at 200 devices (about 3 h for a week), and the brief keeps this work to debug builds. The runs below are 100 accounts for 3 days and 200 accounts for 2 days. The full run is `cargo run --release -p hp-sim -- m9` (defaults: 200 devices, 7 days, 400 messages a day).
- **A second single-use join does not complete (open, for orch; not fixed).** In `hp-netsim`, B joins A through a single-use link, then C's single-use link. The first contact forms (about 60 s in a debug build); the second does not within 400 s. B fetches C's bundle, builds its request (24 fragments) and links to C, but no contact forms. A second join through a reusable link works. Reproducer: `second_single_use_join` in `crates/hp-netsim/tests/app.rs` (ignored; it fails). M1 and M2 make every contact through reusable links because of it.
- **The engine has no command to exclude a contact from being a mailbox** (`ExcludeMailbox`, spec §5.1 and §8). M1 and M2 call `hp_identity::mailbox_store::set_excluded` on the stopped owner's store, as that command would.

## M1 and M2 (`hp-netsim`)

Tests `mailbox_m1_the_owner_collects_from_its_mailbox_after_48_hours` and `mailbox_m2_the_owner_returns_through_another_anchor_and_collects_from_its_mailbox` in `crates/hp-netsim/tests/app.rs`, both `#[ignore]` (heavy). Run:

    cargo test -p hp-netsim --test app mailbox_ -- --ignored --nocapture --test-threads 1

The setup: an anchor R1; the owner O, its mailbox M and three senders S1–S3, each behind its own NAT. All are contacts of O, and the senders are contacts of M too. O excludes the senders, so M is its only mailbox. Every engine shares one clock, which the test moves forward (the simulated network keeps real time). O chooses M a day after its first choice, M accepts, and the senders get O's address key set with M's key. O goes away. The senders send 100 messages, the clock moves a day, they send 100 more, and they leave. The clock moves another day, and O returns. In M2, O returns unable to reach R1 and anchors at R2, which started while O was away.

Results (Linux, debug, one run each, at `4fbc1ef` with the tests of `c33bab7` before their last assert, that the mailbox held every message; the log shows it held them):

| Test | Mailbox held | Received | Within 60 s | Time after the return (p50 / p95 / max) | Shown twice | V10 |
|---|---|---|---|---|---|---|
| M1 | 100 after 44 s, 203 after 110 s | 200 of 200 | 200 (target ≥ 99 % ⚑: met) | 4.62 / 16.86 / 18.01 s | 0 | (not checked) |
| M2 | 100 after 53 s, 203 after 108 s | 200 of 200 | 200 (target ≥ 99 % ⚑: met) | 3.17 / 11.59 / 14.31 s | 0 | no `IH_held` or `IH_tag` for the owner's mailbox tags, epochs now − 4 to now + 4 |

- "Mailbox held" counts the bundles in the owner's bucket (kind 3). It is 203 for 200 messages: 3 more bundles to the owner, not identified.
- Setup takes most of each run: 4 to 15 min for the contacts in a debug build, depending on the machine's load.
- The "rest by their next resend" part of the pass rule was not reached: every message came within 60 s.

Before the fix (`fcdb8f1`): M1 passed (200 of 200 within 60 s; p50 36.3 s, p95 47.5 s, max 48.9 s) with the mailbox's bucket empty; M2 failed: 100 of 200 (messages 0 to 99 missing).

## M9 (`hp-sim`)

`hp-sim m9 [--devices N] [--days D] [--msgs-per-day K]`, built on the spike's mobility model (communities, LAN meetings, Bluetooth budgets, 10 s steps) with real `hp-route` routers. Each message names up to 3 mailboxes of its recipient. Slot k holds mailbox k's tag at the build epoch + k − 1, and the expiry has the mailbox jitter (`mailbox_expiry_ms`). A receipt counts when a chosen mailbox first receives a message. It is first-hand when the link peer is the message's sender. Each guesser's precision is the share of its guesses that are first-hand. The base rate is the share of all receipts that are first-hand. Tests: `crates/hp-sim/tests/m9.rs`.

Seed 1, `hp-sim` at `fcdb8f1`, debug build. "Recall" is the share of the first-hand receipts that the guesser names.

| Run | Devices, days, messages | Delivered | Receipts at chosen mailboxes | First-hand (base rate) |
|---|---|---|---|---|
| A | 100, 3, 400 (200 a day) | 99.2 %, median 79 min | 627 | 42 (6.7 %), all by case `Dm` |
| B | 200, 2, 400 (400 a day) | 99.2 %, median 113 min | 603 | 18 (3.0 %), all by case `Dm` |
| test (`m9_counters_are_consistent_on_a_short_run`) | 50, 1.5 h, 300 in the first 45 min | not counted | 477 | 73 (15.3 %), all by case `Dm` |

Precision of each guesser (in brackets: guesses and recall; the test run: recall only):

| Guesser | A | B | test |
|---|---|---|---|
| every bundle from a peer | 6.7 % (627; 100 %) | 3.0 % (603; 100 %) | 15.3 % (100 %) |
| the first 4 bundles on a fresh link | 6.7 % (627; 100 %) | 3.0 % (603; 100 %) | 7.3 % (39.7 %) |
| the first bundle on a fresh link | 5.7 % (600; 81.0 %) | 2.9 % (581; 94.4 %) | 1.3 % (4.1 %) |
| within 30 s of link-up | 7.4 % (568; 100 %) | 3.2 % (531; 94.4 %) | 15.4 % (93.2 %) |
| expiry within 6 h of the maximum lifetime | 7.9 % (506; 95.2 %) | 4.2 % (426; 100 %) | 15.1 % (91.8 %) |

What the numbers say:
- No guesser does much better than the base rate. The best is the expiry guesser, at 1.2 to 1.4 times the base rate (7.9 % against 6.7 % in A, 4.2 % against 3.0 % in B). That is because a bundle that comes first-hand is fresh, and the jitter (up to 6 h) only partly hides that.
- The "first 4 on a fresh link" guesser guesses every receipt in A and B, so it says nothing there: with these message rates, few links carry more than 4 bundles. In the busy short test it is worse than the base rate (7.3 % against 15.3 %), which is what rule 2 (no own bundle among a busy link's first 4) aims at.
- The base rate falls as the population grows (15.3 % at 50 devices, 6.7 % at 100, 3.0 % at 200): most bundles reach a mailbox through carriers, not from their sender. At the spec's 200 devices and a week, expect about the B column.

### Q-6d-1: the duty-tag filter

At every new link, for each bundle the carrier holds for a message whose chosen mailbox is the peer, that has not received it, and whose message is not yet delivered, the run asks: is one of the mailbox's tags in the peer's interest filter (the current epoch and the next 3)? If not, is one at least accepted (back to `MAILBOX_HOLD_EPOCHS`), so the bundle would be taken but is not offered?

| Run | Tag advertised | Accepted, not advertised | Neither | (mailbox, message) pairs not advertised | of them received later | of them never delivered |
|---|---|---|---|---|---|---|
| A (100, 3 d) | 622 | 28 | 0 | 10 | 4 | 2 |
| B (200, 2 d) | 576 | 34 | 0 | 15 | 6 | 1 |
| test (50, 1.5 h) | 417 | 0 | 0 | 0 | | |

- For orch (Q-6d-1): 4.3 % (A) and 5.6 % (B) of the chances a carrier had to hand a mailbox a bundle were missed because the duty-tag filter (current epoch and the next 3) no longer advertised any of the bundle's mailbox tags. This happens to bundles more than about a day old. Of the (mailbox, message) pairs affected, 40 % reached the mailbox later anyway. In A, 2 of the 10 pairs were of messages never delivered at all; in B, 1 of 15. Over 3 days at most; a week-long run would show more.
- Advertising older epochs would close the gap, but it costs filter space (the 48-tag cap) and shows a mailbox's older tags to every link. A carrier offering by "accepted" rather than "advertised" is not possible: the carrier sees only the filter.

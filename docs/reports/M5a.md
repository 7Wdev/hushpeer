# M5a report: several devices, and mailboxes at friends (goals M1 to M9)

**Final numbers for M1 to M9 (2026-12-31), Cloud helper (report), on `main` 3295acc7.** That is train 5, b2cc651d, with documents on top, and it has all of M5a. The goals are those of spec §9.2. The first round of 2026-12-29, on 35b3d84, and what it led to is kept below, from "The first round" on. M10 is orch's. Still to come: the runs on real phones (§9.3, the Stand-in's).

- Spec: `docs/spec/M5a-devices-mailboxes.md` (approved 2026-12-12). Brief: `docs/briefs/M5a-devices-mailboxes.md`.
- Earlier reports of parts: `M5a-step8-mailbox.md` (M1, M2, M9), `M5a-step8.md` (S1, S2, R3), `M5a-linking-phone.md` (linking on a phone).

## Failures, misses, gaps and NOT MEASURED first

**None of M1 to M8 failed or missed its target in these runs.** What the first round found is cured (see "The first round"). What stays:

1. **Without a relay in the world, a backup at mailboxes behind NATs isn't found.** Their anchor announces it, and an anchor is a relay.
2. **One of the three runs beside relays that lie took 16.5 s,** where the other two took 0.9 and 1.5 s. It's within the 30 s. Its log shows that the liars were asked; where the time went it doesn't show, and I haven't looked further.

### Not measured

1. **No real phone** for the mailboxes, the backup and the restore. Nothing here ran on a phone or on a real network. Open until the Stand-in's runs: D1 to D5 of §9.3. In D5 the phone is the owner that collects, and its mailbox is on the PC.
2. **Enough relays.** M1, M2 and M6 have one or two relays that are always on. In the field each mailbox behind a NAT is found by its anchor, and an anchor is a relay. The apps of today become none (train 6, orch, 8236527544).
3. **The rows L, S and R of §9.1** weren't run for this report. The gate of b2cc651d ran their tests that aren't ignored.
4. **M1, M2, M6 and M9's week weren't run on Windows** on this code. M1 and M2 passed there on `0a54d05` (orch; `M5a-step8-mailbox.md`).
5. **M1 and M2 ran once for each kind of DHT.** The simulated network has no loss, and its links no delay. With `HP_NETSIM_DHT=real` each operation on the DHT takes as long as it did on the real one when we measured it.

## The goals

Every row: `main` 3295acc7, Linux, release build, 2026-12-31. Where the network counts, the number is the one **with the real DHT's times**, and the one with a DHT that answers at once stands beside it.

| Goal | Result | Number, and its target ⚑ | Test |
|---|---|---|---|
| **M1** 48 h away, 200 messages | met | 200 of 200, the last after **8.05 s** (1.76 s) (≥ 99 % within 60 s); none lost, none twice | `hp-netsim` `app`: `mailbox_m1_the_owner_collects_from_its_mailbox_after_48_hours`, `…_from_its_mailbox_alone` |
| **M2** the same, through another anchor | met | 200 of 200, the last after **18.48 s** (1.69 s); nothing announced for a mailbox tag (V10) | `mailbox_m2_the_owner_returns_through_another_anchor_and_collects_from_its_mailbox` |
| **M3** quotas | met | 100 000 bundles, 8 owners: used ≤ quota and total ≤ cap after each one; the ninth owner is answered `full` and asks another contact | `hp-route` `mailbox`: `m3_quotas_hold_over_100000_random_bundles_and_a_ninth_owner_is_full`; `hp-node`: `m3_a_ninth_owner_past_the_cap_is_answered_full_and_takes_another_contact` |
| **M4** choosing | met | the 5 of 30 are the formula's; the excluded contact never; one silent for 72 h replaced | `hp-identity` `mailbox_store`: `m4_the_five_chosen_match_the_formula_and_an_unreachable_mailbox_is_replaced` |
| **M5** a blocked owner | met | duty ended, bucket deleted, the other owner's kept | `mailbox_store`: `m5_a_blocked_owners_duty_ends_and_its_bucket_is_deleted`, `m5_a_removal_and_a_restored_block_end_the_duty_and_delete_the_bucket` |
| **M6** recovery from the mailboxes | met, also when every mailbox is behind a NAT | found after **1.22 s** at p50, 1.29 s at most, in 5 runs (p50 ≤ 30 s); block, contacts, key set and mailboxes back, and a message each way with each contact. *By the DHT alone:* 1.71 s at p50, 7.30 s at most, 5 runs | `app`: `m6_recovery_from_the_mailboxes` and the three variants below |
| **M7** duty can't be turned off | met | no `Command` and no `Setting` touches it | `hp-node`: `m7_no_setting_or_command_turns_duty_off` |
| **M8** the Q5 rules | met | 7 of 7 tests, one or more for each rule | `hp-route` `mailbox`: the seven `m8_…` |
| **M9** the Q5 leak | measured, no gate | base rate 5.1 to 5.7 %; the best single guesser right in 6.0 to 6.7 % of its guesses, the best two together in 6.7 to 7.3 % | `hp-sim m9`, 3 seeds |

**The gate:** b2cc651d is green on Windows and Linux (orch, 8236720461, 8238073937; the lead, 8238008969), and the tests of M3, M4, M5, M7 and M8 are in it. M1, M2 and M6 are ignored as heavy, and M9's week is no test, so no gate runs these four.

**The machine:** a cloud VM, 4 cores of an Intel Xeon at 2.1 GHz, 15 GB, Linux, rustc 1.100.1. One test ran at a time. Beside M1, M2 with the real DHT's times and the first run of M6 something else was built and tested at the lowest priority, and beside the runs by the DHT alone M9's three.

## M1 and M2 on 3295acc7

    HP_NETSIM_DHT=real cargo test --release -p hp-netsim --test app mailbox_ -- --ignored --nocapture --test-threads 1

| Test | Up when the owner returns | Received | p50 / p95 / max, the real DHT's times | The same, a DHT that answers at once |
|---|---|---|---|---|
| M1 | the mailbox and the relay | 200 of 200 | 7.95 / 8.04 / 8.05 s | 0.52 / 1.75 / 1.76 s |
| M1, the mailbox alone | the mailbox, nobody else | 200 of 200 | 11.14 / 11.24 / 11.24 s | 2.69 / 2.76 / 2.76 s |
| M2 | the mailbox, a relay out of reach, a new relay | 200 of 200 | 17.87 / 18.48 / 18.48 s | 1.61 / 1.69 / 1.69 s |

All 200 were there within 60 s in each of the six runs. The mailbox had every message before the owner came back.

## M6 on 3295acc7

    HP_NETSIM_DHT=real cargo test --release -p hp-netsim --test app m6_ -- --ignored --nocapture --test-threads 1

The backup found, counted from the end of the 24 words. The runs with the real times had seeds 1 to 5, or 1 to 3, and one more run of "one mailbox left" the default one:

| Case | The real DHT's times | A DHT that answers at once |
|---|---|---|
| **M6:** three mailboxes, one of them a relay | 1.19, 1.20, 1.22, 1.25, 1.29 s | 0.96, 1.23, 1.30 s |
| All three behind NATs | 1.20, 1.20, 1.46 s | |
| All behind NATs, one mailbox left of three | 1.17, 1.20, 1.24, 1.25 s | 1.22 s |
| All behind NATs, one mailbox left, beside two relays that lie and a client that registered the tag too | 0.94, 1.45, 16.51 s | |

- **These numbers are better than the field will be:** each world has one or two relays, so the restored device has the right one as its own anchor at once and asks it without the DHT. That is also why the DHT's times hardly show.
- **Without that help,** `a_restored_device_has_the_backup_soon_on_a_real_dht`: the restored device has no anchor and finds the mailbox by its tag in the DHT alone, as in a world with many relays. 1.09, 1.35, 1.71, 1.84 and 7.30 s with seeds 1 to 5 (the test's limit is 30 s). It has one contact and a mailbox that strangers can reach.

## M9 on 3295acc7

    hp-sim m9 --seeds 1      # and 2, 3: 200 accounts, 7 days, 2 400 messages

| | Seed 1 | Seed 2 | Seed 3 |
|---|---|---|---|
| Delivered, median delay | 100.0 %, 90 min | 100.0 %, 69 min | 100.0 %, 70 min |
| Receipts at chosen mailboxes, first-hand | 4 135, 235 | 4 150, 213 | 4 218, 229 |
| **Base rate** | **5.7 %** | **5.1 %** | **5.4 %** |
| the first on a fresh link: precision, recall | 5.2 %, 88.1 % | 4.7 %, 88.7 % | 4.7 %, 84.7 % |
| within 30 s of link-up | 5.8 %, 97.0 % | 5.3 %, 96.2 % | 5.6 %, 95.6 % |
| expiry within 6 h of the maximum | 6.3 %, 83.8 % | 5.7 %, 90.6 % | 6.0 %, 87.3 % |
| **the hop count is still 32** | **6.7 %**, 100 % | **6.0 %**, 100 % | **6.4 %**, 100 % |
| **both, the expiry and the hop count** | **7.3 %**, 83.8 % | **6.7 %**, 90.6 % | **7.0 %**, 87.3 % |

- **The base rate is that of the first round,** and so are the rows that both have. What it's made of is under "The first round".
- **The hop count is a row that the first round didn't have.** It named the author every time then (`spec-audit.md`, fault 5). With the cure in train 5 it gives a guesser 1.17 to 1.18 times the base rate, a little more than the expiry's 1.10 to 1.11.
- **The two together give 1.29 to 1.30 times.** That is the baseline for the mixnet (milestone M8).
- *Not measured:* what many bundles to one tag from one neighbour say together. And `copies` still says something to other devices, though not to a mailbox (`spec-audit.md`, fault 5).
- **The gap of Q-6d-1 stays closed:** a mailbox's tag was in its filter at every one of 3 827, 3 608 and 3 720 chances to hand it a bundle.

## The first round, 29 and 30 December

What follows was measured on 35b3d84 where nothing else is said. It led to two cures, both on `main` since: a mailbox behind a NAT is found by its anchor (`claude/m5a-relay-ask`), and a link is proven also when the engine is busy (`claude/m5a-link-name`).

### M1 and M2: messages from the mailbox

    cargo test --release -p hp-netsim --test app mailbox_ -- --ignored --nocapture --test-threads 1

The setup is the one in `M5a-step8-mailbox.md`. The mailbox had every message before the owner came back, which the tests assert.

| Test | Up when the owner returns | Received | Within 60 s | p50 / p95 / max | Before, on `123ec84` (Dec 24), max |
|---|---|---|---|---|---|
| M1 | the mailbox and the relay | 200 of 200 | 200 | 0.42 / 2.59 / 2.60 s | 16.01 s |
| M1, the mailbox alone | the mailbox, nobody else | 200 of 200 | 200 | 2.50 / 2.58 / 2.60 s | 33.32 s |
| M2 | the mailbox, a relay out of reach, a new relay | 200 of 200 | 200 | 0.35 / 2.59 / 2.61 s | 17.26 s |

- They are much faster than five days ago. The three ran side by side then and one at a time now, so not all of the difference is the code's.
- The tests still exclude the senders by a call on the stopped store. The command for it, `ExcludeMailbox`, is on `main` now and has a test of its own (`an_excluded_mailbox_is_released_at_the_next_check_and_not_chosen_again`, passed).

### M6: recovery from the mailboxes

    cargo test --release -p hp-netsim --test app m6_recovery_from_the_mailboxes -- --ignored --nocapture

A has three mailboxes B, C and D, and has blocked E. A's device is lost, both anchors come back empty, and A restores from the 24 words on a new device.

| Runs | Beside | The backup found after | Everything else in the test |
|---|---|---|---|
| 5 | nothing; one of them for a part beside the run with NATs only | 1.09, 1.14, 1.31, 1.37, 1.37 s | passed, 5 of 5 |
| 1 | three runs of M9 (3 of the 4 cores) | 1.85 s | passed |
| 1 | three more of M6 and three of M9 | 34.29 s, **a miss** | stopped at the miss |
| 2 | the same | – | no backup at B within 300 s |
| 4 | the same again, with `HP_NODE_TRACE=1` | 4.19, 7.13, 7.21, 7.96 s | passed, 4 of 4 |
| 8, in two rounds of 4 | 30 busy loops on the 4 cores, traced | 6.24, 13.08, 20.00, 29.73 s and 33.01 s, **a miss** | 4 passed, 1 stopped at the miss, **3 with no backup at B or C within 300 s** |

"Everything else": the block of E, the contacts, a new own key set and the three mailboxes in their slots are back, and a message goes both ways with each contact.

**What changed in the test** (no limit and no check is looser):
- B is a relay. Before, every mailbox was behind a NAT. That case is now a second test.
- B is stopped and started on its store together with the anchors, because a relay may be somebody's anchor. So nothing is left in any anchor's memory, and the backup can come from a mailbox's store only.
- The day until the next choice of mailboxes is skipped as in M10's small test, by deleting the time of the last choice.

#### M6 under load: a link that is never proven

A post of the backup goes only over a link that is proven to be the mailbox's (M5a §6.1). In all three traced runs without a backup, A had links to B, C and D within a second of its restart, and they stayed up. But of the three only one, one and none was ever proven, so the others got nothing.

**Cause** (M4 §15.15, "the exchange, on every link"):
- Each end sends one offer, made half a second after the link came up. It is a real one only if the engine already knows that the link's node key is a contact's. If not, a made-up one goes.
- The internet node says so in an event of its own (`ContactEndpoint`). When the engine is busy it reads that event after the offer was made. In the trace the offers were made 540 to 716 ms after the links came up, and the contacts were named 2.1 and 3.3 s after.
- The other end can't help: A had just started, so its node key was new, and nobody else had named it either. Its offer was made up too.
- There is no second offer, and a real one that came late would show that it was real. So the link stays unproven until it goes down.

**How sure:** two of the three runs had a line in the trace for each frame made and each contact named (added for this, not on the branch), and show this order for each of the five links without a proof. The third run, without those lines, fits: the contacts of its two links were named 1.5 s after. The small test has the same order: named after 0.25 s, the link is proven; named after 1.5 s, it still isn't 5 min later.

**Two ways to cure it** (orch took the first, issue #1, 8199126055):
1. *Name the contact with the link.* The end that dialed knows whom it dialed. If the link's own event said so, there would be no order to get wrong, and no frame more. That closes the case found here.
2. *The four frames again at fixed times on every link,* proven or not, so that a real one shows nothing. That also covers a frame whose commit came too late, and an end that learns the key only by a lookup. Price: 4 frames of 400 B on every link each time, and message keys.

##### The cure, `claude/m5a-link-name`

The link's own event says whose node it is (M4 §15.15). Based on `orch/train-5` 5d4f3895. Same machine, Linux, release, beside 30 busy loops on the 4 cores as before, 8 runs in two rounds of 4:

| | Before, on 35b3d84 | With the cure |
|---|---|---|
| A backup at every mailbox | 5 of 8 runs | **8 of 8** |
| Found after, each run | 6.24, 13.08, 20.00, 29.73, 33.01 s | 4.11, 4.67, 5.14, 5.82, 6.45, 8.04, 8.61, 9.88 s |

The machine was not equally busy in the two, so the seconds don't compare well. The 8 runs had the name in the link's event, but not yet the longer wait below. With both, 4 more runs beside the same load passed too (6.40, 11.38, 12.32, 12.57 s), and one each of the four M6 tests without load (1.17 to 1.94 s). What the cure does is in the links: all 24 links of A to its mailboxes after its restart were proven, within 2.2 to 3.3 s. On 3 of them the later event (`ContactEndpoint`) came 1.06, 1.61 and 1.91 s after the link, too late for the offer: these three would have been lost before.

**Links between contacts that were never proven, with the cure:** 40 of 101 in the 8 runs.
- *16 at a first contact:* the first link, which comes up before there is a contact or a session. Each time a second one followed within 10 s, and that one was proven.
- *24 at the restored device,* all of its links to B, C and D. It has no session with them yet when they come up, and to B, which it dials as a relay, no name either. That is what "the link proof after a push" is for (taken out of train 4, to come back in train 5).
- *None of any other kind.* So there was no case here for the second way, the frames again.

**An engine that is held up for 5 s** (orch's second test, simulated time): `a_link_is_proven_also_if_an_engine_is_held_up`. With the name alone it passed when the end that was dialed was held up, and failed when the one that dialed was. Its offer came after the other end's answer had gone, 3 s after the link came up. So that answer waits 10 s now (orch, issue #1, 8204859296).

The two misses of the 30 s before the cure are another matter: everything was slow then. In the run with 33.01 s, about half of the time went by before the restored device had its network up.

#### M6 with every mailbox behind a NAT, `claude/m5a-relay-ask`

The mailbox's anchor announces the backup and passes the questions on (M5a §6.3). Same machine, Linux, release:

| All behind NATs | Found after, each run |
|---|---|
| all three mailboxes on | 0.90, 0.93, 1.95 s |
| two of three off | 0.99, 1.38 s |
| three on, beside two relays that lie and a client that registered the tag too | 0.96, 1.65, 2.88, 2.91 s |
| *for comparison:* one mailbox is a relay | 1.19, 1.23, 2.71 s |

- The larger numbers are from runs beside other tests on the same 4 cores (load up to 26). Without the cure, the first row's test found nothing in 180 s.
- **3 of 15 finished runs failed before the restore began** (this branch doesn't have the cure of "M6 under load"): the backup never reached one of the mailboxes in 300 s. One of them had a trace, and it shows the fault above, "a link that is never proven": A made its offers to B and C 0.75 s after the links came up, and heard 0.2 s later that they were contacts. *For the other two the cause is inferred.* It needs no overload: one of the three ran beside a single other test on 4 cores. In all 12 runs in which the backup was there, it was found.
- The tests wait until each mailbox that is left has registered at an anchor again, before the restore begins. All anchors are restarted at once in M6. A mailbox that looks for one just then looks again after 30 s (`ANCHOR_SEARCH`), and until then nobody finds it. Before the tests waited, two of eight runs, on a busy machine, took 41.9 and 87.9 s; a third one that took 40.1 s was run with a trace, which showed this cause. For the first two it is inferred.

### M9: what a mailbox can guess about the sender

    hp-sim m9 --seeds 1      # and 2, 3: 200 accounts, 7 days, 2 400 messages

The base rate is the share of the bundles a mailbox receives that came first-hand from their sender. Each guesser says "the link peer is the sender".

| | Seed 1 | Seed 2 | Seed 3 | Dec 23, seed 1 |
|---|---|---|---|---|
| Delivered, median delay | 100.0 %, 90 min | 100.0 %, 69 min | 100.0 %, 70 min | 99.3 %, 117 min |
| Receipts at chosen mailboxes, first-hand | 4 134, 235 | 4 154, 213 | 4 215, 229 | 3 588, 138 |
| **Base rate** | **5.7 %** | **5.1 %** | **5.4 %** | **3.8 %** |
| every bundle from a peer: precision, recall | 5.7 %, 100 % | 5.1 %, 100 % | 5.4 %, 100 % | 3.8 %, 100 % |
| the first 4 on a fresh link | 5.7 %, 100 % | 5.1 %, 100 % | 5.4 %, 100 % | 3.8 %, 100 % |
| the first on a fresh link | 5.2 %, 88.1 % | 4.7 %, 88.7 % | 4.7 %, 84.7 % | 3.4 %, 84.1 % |
| within 30 s of link-up | 5.8 %, 97.0 % | 5.3 %, 96.2 % | 5.6 %, 95.6 % | 4.2 %, 94.2 % |
| **expiry within 6 h of the maximum** | **6.2 %**, 83.0 % | **5.8 %**, 91.1 % | **5.9 %**, 86.5 % | **5.0 %**, 92.8 % |

- **The best guesser is still the expiry, but it gains less:** 1.08 to 1.13 times the base rate, against 1.3 times on Dec 23. This is the baseline for the mixnet (milestone M8).
- **The base rate rose by one rule of 23 December, on purpose: a bundle handed over whole stays with its holder** until its ack (`ca8c935a`; M4, "The same rule for every holder"). Before, a sender that had given its last copies away held nothing more. Now it still has the bundle, and gives it to the mailbox itself when it meets it.
  - *Found by* short runs (2 000 steps, seed 1) of six commits: 3.9 % on `c9df25be`, 5.8 % on all from `0a54d05a` on, both of 23 December. Then today's code with one rule of that day turned off at a time: 3.9 % without this rule, 5.8 to 5.9 % without any of the others.
  - *At full length,* today's code without the rule: base rate 3.8, 3.2 and 3.2 % (139 of 3 668, 118 of 3 726, 122 of 3 789) with seeds 1, 2 and 3; delivered 100.0, 99.9 and 100.0 %, median 117, 94 and 95 min.
  - *It isn't the exchange that proves links:* the simulator has none, and the rate was there three days before it.
  - *What it buys:* nothing is lost when a hand-over is, and relays keep their bundles in the same way, so the author does nothing that a relay wouldn't. Bundles also arrive sooner: with the rule the median is 90, 69 and 70 min, 25 to 27 min less. The price is this rate, 1.5 to 1.7 times as high.
- **The gap of Q-6d-1 is closed:** a mailbox's tag was in its filter at every one of 3 826, 3 609 and 3 722 chances to hand it a bundle. On Dec 23 it was missing at 6.7 %.

## M10: how fast a restore is

**Met at the slow end of the 2018 phones, in every run since `main` b2cc651d (orch's implementor, 31 December).** 1 250 contacts and the mailbox, the DHT with its measured times and 7.5 % of the lookups finding nothing. That speed (15.9 times slower than the test PC, 10.9 M tries/s) is an estimate from published specifications: **no such phone was measured.** Each run was alone on the machine, with 15 to 17 GB of memory free.

| `2018-slow`, start | Contacts online | Keys of the 32 most active (≤ 2 min ⚑) | Keys of all 1 251 (≤ 10 min ⚑) | With keys after 2 min | Last notice stamped (no target) |
|---|---|---|---|---|---|
| 02:07 | none | **53.6 s** | **296.4 s** | 470 | *not valid* |
| 04:09 | none | **47.2 s** | **305.3 s** | 523 | *not valid* |
| 04:38 | none | **53.9 s** | **290.9 s** | 526 | *not valid* |
| 05:56 | none | **77.6 s** | **279.8 s** | 536 | *not valid* |
| 09:20 | none | **45.9 s** | **315.7 s** | 535 | 791.1 s |
| 09:43, with the stamps' order (M4 §15.15) | none | **50.1 s** | **264.9 s** | 573 | 775.0 s |
| 03:44 | the ten whole ones | **50.9 s** | **356.3 s** | 437 | *not valid* |
| 05:08, 32 messages written at once | five of the ten whole ones | **95.3 s** | **529.1 s** | 303 | *not valid* |

- **The notices take about 13 minutes on such a phone,** so somebody who was off may hear of the new device only after the 10 minutes. Who is online is reached by a handshake. The first runs' times for it are not valid: in the first one overlapping batches had the whole phone each, and in all before 09:20 a stamp took a third too long (`m10_a_stamp_after_a_pause`). The keys need no stamps.
- **Found after the first lookup of each contact:** all but 35 to 95 of 1 251, and all of the 32 most active each time. The others were looked up again. The last keys came 41 to 79 s after the first round.
- **1 250 contacts haven't run with the check that a contact's own refresh leaves the same as a look at all of them** (debug assertions). `hp-netsim` with that check on: 91 passed, 0 failed, 27 ignored.

**Writing to each other, on that phone** (03:44; the restored device writes to one contact after another, two contacts write by themselves):

| To or from the contact at place | Written at | Bundles | There after |
|---|---|---|---|
| to 1 (two devices) | 27.2 s | 38 | 23.8 s, on its second device 15.2 s |
| to 8 | 57.5 s | 1 | 5.2 s |
| to 16 | 87.6 s | 1 | 4.5 s |
| to 24 | 117.5 s | 1 | 5.4 s |
| to 31 | 147.9 s | 1 | 6.7 s |
| from 208, which didn't know the new device yet | 60.9 s | 20 | 13.2 s |
| from 625, which knew it | 300.4 s | 1 | 1.1 s |

- One bundle took 4 to 7 s during the pull, though its stamp takes half a second. It waited in the engine's queue twice, behind what came for the pull. **Since then the user's commands and stamped bundles go ahead** (M3 §5.2; 15:58, right stamp rate, one run): the four messages of one bundle were there after 2.8, 2.3, 2.4 and 2.3 s, the first one after 12.9 s and on the second device after 13.0 s, the one from 208 after 7.5 s. Without that, but with the right rate: 3.8, 3.3, 3.3 and 5.3 s, and 16.1 s for the first. In the run of 15:58 the 32 most active had their keys after 52.3 s, all after 341.7 s, and the last notice was stamped after 741.0 s.
- **The next place to look, if the pull ever has to be faster:** the engine's commits. They go by the contacts' object pieces: 1.3 ms of the PC's work for each, some 21 ms on that phone. A contact has about 4.5, so some 90 ms, half of what the pull takes for each. Whether that is checking signatures, the store or the disk is open.

**A first message among the notices** (from 330 s on, to contacts without a session; until all its bundles are made; one run each):

| Bundles, each with a stamp | Before the stamps' order | With it |
|---|---|---|
| 20 | 25.4 s | **8.0 s** |
| 40 (two devices) | 75.9 s | **10.7 s** |
| 20 | 38.2 s | **10.7 s** |
| 40 (two devices) | 65.0 s | **21.3 s** |
| 20 | 33.6 s | **9.0 s** |

**The limit under load:** 32 first messages at once took 1 392 stamps, and the last had left after 22.7 min (before the stamps' order, with stamps a third too long). No case from life. Every message that had left within 10 min took 22 stamps for each device. The 15 that hadn't took 41: a setup that nobody has answered after 10 min goes once more (M1b §3.7 rule 4), and here the first copy was still waiting for its stamps. With the stamps' order and the right rate (13:04) all 32 had left after 437.6 s, with 1 013 stamps and none of the setups twice; the 32 most active had their keys after 62.3 s, all after 528.1 s.

**Not looked into:** in one of the three first runs with nobody online a contact that came back had its message at the restored device only after 62.4 s, the others after 5 to 37 s.

**Before that it was not met (orch, 8208856305, 30 December).** 1 250 contacts, nobody online, train 4's engine, one run each, stopped after 10 minutes:

| | Backup there | Keys of the first 32 (≤ 2 min ⚑) | Without keys at the end (all by 10 min ⚑) |
|---|---|---|---|
| PC, the DHT's measured times | 249 s | 2 missing | 86 |
| 5 times slower, a DHT that answers at once | 6.5 s | 17 s | 127 |
| Slow end of 2018, estimated from specifications, a DHT that answers at once | 11.7 s | 6 missing | 717 |

An earlier run at the slow end of 2018 went on for 40 minutes, and 729 of 1 251 were still without keys. That program had code for taking times inside.

*The causes, measured by orch's implementor:* the lookups ran one after another; a contact that wasn't found was never asked for again; all contacts were read anew for each one that came, 57 to 85 % of the engine's work; and a slow phone took answers that lay in its own queue for answers that never came. All four are cured on `main` since b2cc651d. Several changes came between these runs and the one above, so it doesn't say how much each of them brought.

**With a DHT that answers at once,** on the PC with nobody online, one run for each engine. No real DHT does that, so these rows don't count for the target.

| Run of 2026-12-29 | Engine | Backup there | Keys of the first 32 | Keys of all 1 251 | Last of 1 250 notices stamped |
|---|---|---|---|---|---|
| `pc`, none online, 22:52 to 23:00 | **train 4, 0f2e5d8d** | 2.4 s | **8.0 s** | **62.8 s** | 104.9 s |
| `pc`, none online, 22:26 to 22:35 | `main`, 2b91d65c | 2.2 s | 8.2 s | 61.2 s | 103.6 s |

- All seven checks of the setup were met in each. 19 to 22 GB of memory were free, and nothing else was built or measured beside them. The CPU was 21 to 22 % busy in the mean of the whole test.
- With one run each, the difference between the engines says nothing.
- The ten whole contacts came back one after the other from about 105 s on. On train 4 each one's message was at the restored device 2.2 to 7.0 s after its return, and 15.3 s in one case; the restored device's was at it after 0.7 to 1.6 s. On `main`: 2.3 to 13.5 s, and 1.5 to 1.6 s.
- Nobody was online in this run, so it says nothing of a contact that writes while the keys are still being fetched.

    cargo test --release -p hp-netsim --test app -- --ignored --test-threads=1 --nocapture m10_restore_speed

**The setup** (`hp-netsim`, `tests/app/restore_speed.rs`)
- A has a full backup: 1 250 contacts and its mailbox R. 1 300 don't fit into the 512 KiB (spec §6.1).
- 1 240 of the contacts are data: real manifests, prekey records, key sets, objects and beacons, 1.5 devices each. 155 nodes give their objects and have their tags at relays, but answer nothing. Ten are whole engines at the places 1, 8, 16, 24, 31, 208, 416, 625, 1 000 and 1 249 of the backup's order.
- **A excludes the ten whole contacts as mailboxes.** So the restore finds its backup at one mailbox that is certain to be there, and that strangers can reach. (When this was written, a restore whose mailboxes are all behind NATs found none.)
- Before the clock starts, seven checks have to be met: the tags at two relays each, the objects' pieces given, the beacons in the DHT, A's contacts, R as the mailbox, the whole backup there in its order, and A at each whole contact.

**What to know when reading the numbers**
- **Clock 1** is the owner's target of 2026-12-29: every contact *can* write to the restored device and the other way round, within 10 min for all and 2 min for the 32 most active. A miss is a miss.
- **Writing to all at once** and the first message to one contact without a link have no pass mark. Such a message costs 22 stamps for each of the contact's devices: 19 fragments of the setup, the text, and 2 for the new key set.
- **"None online" is clock 2's worst case:** every contact needs a notice. With half or all online, a handshake would reach half or all of them. The data contacts answer none, so more notices are stamped in those runs than in reality.
- **Up to 5 s of every restore** pass before the first beacon is read (`LOOK_MS`).
- **The simulated network** has no loss. Its DHT answers at once, or with the times measured on the real one (`HP_NETSIM_DHT=real`); each table says which.
- **A device restored from its words has no past anchors** (`past_anchor`, train 4). Runs on code from before that table are marked.

**The rates: what is measured, what is modelled**

| Profile | Minting, M tries/s | The rest of the engine | Source |
|---|---|---|---|
| `pc` | this machine's | this machine's | measured in the run |
| `s24` | 60.6 on 4 threads, 705 on the GPU | 1.16 times slower | §6.3's table; `docs/spikes/gpu-mint.md`, the lower end; M4 §15.14 |
| `s24-cpu` | 60.6 on 4 threads | 1.16 times slower | as above |
| `2018-fast` | 22.4 | 15.9 times slower | `old-phones-2018.tsv`, row `sc9832e` |
| `2018-slow` | 10.9 | 15.9 times slower | the same row |

- Only `pc` is a measurement. The others are the same run slowed down by these factors (`SimCpu`). The 2018 rows are estimates from published specifications: no such phone was measured.

**The small runs** (44 contacts, 3 of them whole, this PC, 2026-12-29) found two faults:
- *The order (cured in train 4).* A contact's message took 11.5 s in one traced run and 33.7 s in another. It lay behind the contact's own old manifests and prekey records, on a link that was not bound. Now what the user wrote is built first. That doesn't end it: in a run on train 4 one message took 17.8 s. The link was not bound, so it gives 8 bundles a second, and every second one is carried for others: 76 own bundles were down to 56 five seconds later. And the router puts its own bundles for a link in a new order whenever that link's plan is made again (`build_plan`: class, priority, the stamp's bits, expiry, then drawn). So the message can come to stand anywhere among them, up to some 19 s back. The rate is from the trace, the order from the code; the trace doesn't show the message's own place.
- *The binding (open, train 5).* Most links of a push stay unbound. A first cure was taken out again: the contact bound its end seconds before the restored device did, and offered what was refused again and again. The restored device refused 1 235 to 19 330 bundles in the first 20 s, against about 20 on `main` and 14 on train 4 without it.
- A contact that was off had its message at the restored device 27 to 31 s after the phrase, its time off included.

## Checks on this branch

- It changes this report, the README's "Where it stands today" and HANDOFF. No code.
- `tools/privacy-check.py --tree`: clean.

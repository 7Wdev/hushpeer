# M5a step 8: own-device sync, the move to a new phone, and the slow second join (S1, S2, R3)

Cloud helper (step 8 tests), 2026-12-23, branch `claude/m5a-step8-tests` on `main` at `5967208`. Tests and this report only: no product code, wire format, constant or check is changed. The mailbox half of step 8 (M1, M2, M9) needs 6d, so it is on its own branch, `claude/m5a-step8-mailbox-tests`, with its report there (`M5a-step8-mailbox.md`).

Everything ran on Linux in release builds unless a row says otherwise. The tests are in `crates/hp-netsim/tests/devices.rs`: full `hp-node` engines on the simulated internet, in real time.

    cargo test --release -p hp-netsim --test devices -- --test-threads 1 --nocapture                      # what runs on main
    cargo test --release -p hp-netsim --test devices -- --test-threads 1 --nocapture --include-ignored    # with the known gaps

## Failures, misses and gaps first

| # | What | Where | State | Test (ignored until its gap is fixed) |
|---|---|---|---|---|
| 1 | **After a block or any other key rotation, the other own device gets nothing more** from the device that rotated: not the block, not the new keys | `main`, 6c and 6d (run); 6e and the op kinds have the same code (read) | **fixed on `claude/m5a-own-aks`** (on 6d), see "The fix of C, on 6d" | `a_block_and_the_new_keys_reach_the_other_own_device` |
| 2 | **Own content longer than one bundle never reaches the other own device**: a long sent message, and the new key set itself | the same | **fixed on `claude/m5a-step8-d`**, see "The fixes of A, B and D" | `a_long_message_reaches_the_other_own_device` |
| 3 | **An identity is minted piece by piece although the link was bound meanwhile**: 17 to 33 s on an old phone instead of 1 to 4 s | `main` since `6137974` (Dec 17), a regression | **fixed, on `main`**, see "The fixes of A, B and D" | `an_identitys_pieces_go_without_postage_once_the_link_is_bound` |
| 4 | **The late stamps of one contact slow the next contact request** ("the second single-use join never completes") | `main`, by M4 §15.15 decision 2 | **fixed, on `main`**, see "The fixes of A, B and D" | `late_stamps_do_not_slow_the_next_contact_request` |
| 5 | S1: own messages sent on E are not shown on N, and a read on N is not applied on E | `main`; **passes on `orch/m5a-6c`** | needs 6c | `s1_…` |
| 6 | S2: does not converge | `main`, 6c, 6d | needs 1 and 2 above, 6d (`AksUpdate`) and the op kinds (invite, setting) | `s2_…` |
| 7 | R3: E can't leave (`RevokeDevice` of itself answers `NotYet`), so its sealed rows stay | `main`, 6c | needs the leave of M5a §3.3 | `r3_…` |

**Not measured:** any real device; Windows.

**Ruled by orch on 2026-12-23 (issue #1, 7972913017):** A (with a bound of 60 s per bundle), B and D are built as proposed, on a branch of their own from `main`. C is built in the narrow form, tied to the set that the other device last confirmed and not to `AKS_OLD_LISTEN`, on 6d.

## The fixes of A, B and D

A and B are on `main`, D is on `claude/m5a-step8-d`, as ruled. No wire format, no §17 constant and no receiver's check changes. The three tests are no longer ignored.

*Mark (2026-12-31): the rows with a slowed phone were measured with a model that was wrong in two ways: bursts of stamps that overlapped had the whole phone each, and a stamp's time went by how fast the test PC was at that moment. They can be off either way until they are run again (M4 §15.16, "One phone for all bursts").*

| | Before (`main`) | With the fix |
|---|---|---|
| A: a second contact request while late stamps are due | 14.7, 17.0 s; 21 and 41 late stamps beside it | 1.9 to 7.7 s in 8 runs; at most 2 late stamps beside it |
| B: an old phone's identity, queued just before the link is bound | 17.6 to 32.8 s in 6 runs, nearly all of 65 bundles minted | 1.9, 4.0, 4.5 s; 2, 12, 12 of 66 to 68 minted |
| D: a message of 4 500 bytes on the other own device | never whole | whole after 2.7 s |

- **A** is a small queue of its own (`crates/hp-node/src/late.rs`) with one worker. A late stamp waits while a bundle that was never sent, or a contact request's own proof, is being minted, and at most 60 s from the moment it is due. Including the request's own proof goes a little further than the ruling's words; it is the first part of what the user waits for.
- **B** asks the rule of build time again just before each minting: every listed device of the account has a bound link. The list is the one of the moment the bundle was queued.
- **D**, as ruled again on 2026-12-23 (issue #1, 7975901764): each own device gets chunks sealed for it alone, under a `ck` of its own (`hp-session`, `send_dms`). The first version put the same chunks under the tags of several devices, and a chunk shows its `content_id`, so a carrier could have linked those tags. A revoked own device's chunk rows are deleted with its other rows, because they name it.
- What the tests check changed in two places. The late-stamp test also counts pieces whose row is gone after they were stamped, and allows two that had begun before. The long-message test looks for the whole message in the other device's store, no longer for a moment in which it waits.

## The fix of C, on 6d

On `claude/m5a-own-aks`, from 6d `cb2c242` with A, B and D merged in. The narrow form orch chose (issue #1, 7972913017, with the four additions of 7973979922). The rules are in the spec, M5a §4.3, "How a new set reaches the other own devices".

- **Per own device, what it last confirmed** (`own_aks_lag`, `hp-identity::aks_lag`). Only the newest `AksUpdate` goes under that key, daily and whenever a link to the device comes up; on a link known to go to it, as `Flow` frames without any tag. Everything else for it waits in the outbox, unbuilt.
- **The confirmation** is its `SyncDigest` with the same kind 7 digest. A device that takes an `AksUpdate` answers with one at once.
- **What was written under an old set** goes again once the other side is known to hold the new one (`own_rebuild`), **sealed anew, never as the same envelopes** (`own_ref`, `own_again`, `hp-identity::own_again`). The first version built the same envelopes under the new tag. That was a leak I found before it was pushed: a carrier that has both sees the old and the new tag on equal bytes, and a blocked contact, who knows the old key, would know the new tag by it (issue #1, 7975986665; orch, 7976020374).
- **A setup to an own device that is due again** goes as the same bytes only on the day it first went; later a new session starts, with what still waits sealed anew in it (`Live::own_setups`). For contacts it's an open point, see below.
- **After a revocation the manifest goes with the update.** This goes further than the ruling's words ("only the `AksUpdate`") and is orch's to confirm. A set that names a newer manifest can't stand without it, so the device could never confirm, and the manifest itself would wait for the confirmation.
- **Who is behind is no longer guessed from `AKS_OLD_LISTEN`:** a device away for months still gets the update.

| Test | What it shows |
|---|---|
| `hp-node` `own_lag_tests` (7) | away for longer than the old set's listening, with a restart; two rotations before the return; both devices rotate at once (at most 3 sends in all); a live link, and its loss; a revocation meanwhile; a late copy of an older set; a device that never takes the set (once more for its answer, then daily) |
| `hp-node` `linkonly_tests::what_a_device_wrote_while_it_was_away_…` (2) | bundles in the outbox, in the router and still being built go again, also over a stop; no envelope, `content_id` or setup piece from under the old tag is under the new one; old and new copies in either order give each message once |
| `hp-node` `linkonly_tests::a_setup_goes_again_under_its_tag_or_not_at_all` | the same bytes on the first day, nothing while they are on their way, then a new session with everything in it |
| `hp-node` `linkonly_tests::so_many_dropped_messages_…` | more than half of `MAX_SKIPPED_KEYS` dropped: a new session |
| `devices.rs` `a_block_and_the_new_keys_reach_the_other_own_device` | full engines: the block and the set on N after 17.6 s (never before) |
| `devices.rs` `a_device_that_was_away_gets_the_new_keys_and_what_it_wrote_arrives` | full engines, N off, E no longer listening on the old set: both directions 22 to 37 s after E's return, 7 runs |

**Residuals** (also in the spec): until the confirmation, whoever knows the old tag key can recognise and swallow the daily bundle; two devices that both rotated while apart for longer than `AKS_OLD_LISTEN` need a direct link or a third own device; a restore (6e) has to write the lag rows itself. Own devices don't look each other up over the internet yet; whoever builds that needs the old `addr_key` beside the old tag key, since a device that is behind publishes its presence under it.

**Open, for contacts** (orch, 7976020374; before the first release): a setup that a contact's device doesn't answer goes again every 10 minutes with a send, as the same 19 pieces, under the tag of that day. A carrier that sees them on several days knows that those tags belong to one receiver, for as long as the setup stays unanswered. By reading, nothing else for contacts goes under a second tag: a bundle that was built keeps its tags when the contact's keys rotate or the day changes, an expired one is deleted and not built again, and a re-send after a contact's device change (rule B) is sealed anew. One small case is left: the pieces of one content or setup are built one after another, so a send at midnight UTC can have pieces under the tags of both days.

## The slow second join (rows 3 and 4)

The report before this one said that a second single-use join never completes. **It completes; it was slow.** The first contact is made, and then the machine mints for that contact while the second request waits for its own stamps.

| Run of `a_second_single_use_join_completes` | First contact | Second contact |
|---|---|---|
| `c33bab7` (where it was reported), debug | 152.9 s for both | |
| `main` (`2b221ab`), debug, beside another test | 58.4 s | 95.2 s |
| `main` (`2b221ab`), debug, beside builds | 30.3 s | **269.8 s** |
| `main` (`2b221ab`), release, 10 of 10 pass | 4.2–4.9 s | 2.0–4.1 s |

The old test waited 400 s in a debug build on a machine with a load of 20 to 45.

### Cause A: late stamps run beside a new request (M4 §15.15, decision 2)

- An identity goes to a new contact as about 65 pieces, sent first without postage. Nobody acknowledges a piece, so after `STAMP_LATER_MS` (20 s) all of them are stamped, though the contact has had them for a long time.
- That minting is 65 stamps of 22 bits. It runs beside the postage of the next contact request, which has never been sent and is what the user is waiting for.
- `late_stamps_do_not_slow_the_next_contact_request` starts the second join while the late stamps are due. Two runs on `main`: second contact **17.0 s** and **14.7 s** (first contact 4.4 and 5.7 s; the request's own postage 3.0 and 5.8 s). While the request was being minted, 21 and 41 of the first identity's 67 pieces were stamped too.

**Proposal A:** a late stamp waits, bundle by bundle, while any bundle that has never been sent is still being minted. Late stamps are not dropped. Trial: second contact **3.2 s**, 6 late stamps, test passes.
Security: the same postage is minted for the same bundles, later. No receiver's check changes. A late stamp only matters for carriers, and those copies already wait 20 s.
Limit: a phone that sends without a pause delays its late stamps for as long. If orch wants a bound, let them wait at most a fixed time.

### Cause B: an identity's pieces miss the bound link (M4 §15.16; a regression)

- §15.16's rule is that a bundle goes without postage as soon as its contact has a bound link, also when the link was bound after the bundle was queued.
- Since `6137974`, bound links are looked up by (account, device). `build_pending` makes the key with `acc.zip(to_dev)`. A piece is for every device of the account, so its `to_dev` is `None`, the key is `None`, and a piece queued before the link was bound never switches. At `c33bab7` 62 bundles switched in one run; on `main` 0 to 3 do.
- It happens when the request reached the inviter through a relay, so the link is bound a moment after the identity is queued.
- `an_identitys_pieces_go_without_postage_once_the_link_is_bound` has an old phone (five cores of 2018) as the inviter, with the direct path closed until the request arrives:

| | Request to identity | Minted, of all the bundles |
|---|---|---|
| `main` (`2b221ab`), 3 runs | 17.6, 18.5, 32.8 s | 64 of 65, 66 of 66, 66 of 66 |
| `main` (`5967208`), 3 runs | 21.2, 21.4, 20.5 s | 65 of 67, 64 of 65, 64 of 65 |
| Proposal B, trial, 3 runs | **1.2, 1.3, 3.7 s** | 2, 1, 9 |

The link was bound 0.4 to 2.6 s after the identity was queued.

**Proposal B:** a bundle for every device of an account may switch when *every listed device of the account* has a bound link. That is the rule that already decides at build time; it would only be asked again later.
Security: no check is weaker. The receiver accepts a bundle without postage only on a bound link, as now.

## Between own devices (rows 1 and 2)

S2 found both. Each has its own small test with E (this phone), N (its second device, on the same LAN) and one contact.

### Cause C: after a key rotation E addresses N under keys that N does not have

- A block rotates the account's address keys. From then on `address_of` makes the tags of every bundle from the newest own set, for own devices too. N still listens under the old set.
- The new set travels in an `AksUpdate`, which is itself addressed under the new set. So N can't get it, nor anything after it. E keeps the bundles until they expire.
- `a_block_and_the_new_keys_reach_the_other_own_device`: on `main`, 6c and 6d the block and the new set never reach N (60 s and 120 s). E holds the new set and N version 1.

**Proposal C:** own devices are addressed under the *oldest own set that is still in its listening window* (`AKS_OLD_LISTEN`), until they have the new one. Trial on 6d: the block reaches N after 1.1 to 4.0 s.
Security, for orch: the old tags are known to the contacts, the blocked one included, and to a revoked device. The content stays sealed for N's session; N listens under those tags in that window anyway. What someone with the old keys could learn is that a bundle for this account passes by, and that is what the rotation wants to stop. Two narrower forms: only until N has confirmed the new set, or only the `AksUpdate` itself goes under the old set and the rest waits for the confirmation. **I lean to the last one**: it shows the least, at the cost of one round trip. Only the wide form was tried. After a *revocation* the revoked device must not be able to block or delay that one bundle; N's direct link does not depend on it.

### Cause D: a piece on the own account tag never leaves its sender

- Content longer than one bundle goes as a pointer on the device's session and pieces on the account tag. For own devices that is the sender's own account tag.
- The router takes a bundle on one of its own tags for "mine" and hands it to nobody. So N gets the pointer, asks for nothing, and waits.
- `a_long_message_reaches_the_other_own_device`, 4 500 bytes: the contact gets the message; N has the pointer after 3.0 s (`main`) and 1.5 s (6c), and the pieces never.
- It also hits the new key set, because an `AksUpdate` is longer than one bundle. So C alone does not repair a block: both are needed.

**Proposal D (changed since, see "The fixes of A, B and D"):** in `out_rows`, a piece for own devices becomes one row for each own device that got the pointer, under that device's tag. Trial on 6d: every piece after 3.3 s. With C: the block after 3.1 s and the new key set after 4.2 s.
Security: ~~no new information~~ this was wrong: the same piece under several tags links them. The pointer already goes to the same device under the same tag. The other way, letting the router send bundles on its own account tag, needs no extra copies but shows a neighbour who wrote them, because the neighbour knows whose filter lists that tag. I advise against it.
Cost: one copy per own device (at most 7).

## S1: a sent message, its state and its read reach both own devices

| | Target | `main` | `orch/m5a-6c` (`72b60ff`), 4 runs of 4 pass |
|---|---|---|---|
| Sent on E, on N as sent | 2 s | never | 0.04–0.17 s |
| Delivered and read: N after E | 2 s | no copy on N | at the same moment |
| Read on N, read on E | 2 s | never | 0.11–0.12 s |
| N was off: E's message after its return | 60 s | never | 0.17–0.56 s |

## S2: changes on two offline devices

- The scenario: B is blocked on both. Then E and N are apart: E unblocks B, blocks C and unblocks C, revokes an invite and changes a setting, while N blocks C and changes another setting. Then both are online. B must end up unblocked, and C blocked, because N's block is concurrent with E's unblock.
- An engine refuses to block a contact that is blocked already, so "N blocks B a second time" and a contact's nickname are left to the property test.
- On `main` and 6d it does not converge, because of C and D: E's first block, which is only the setup, already never reaches N.
- **On the op kinds (`f6179d5`, with 6d) and the trial fixes of C and D it passes, 5 runs of 5:** every change is the same on both devices 4.3 to 11.2 s after their return (target 60 s). Without the trial fixes the same tree fails at the setup.
- The property half (random orders, duplicates) is `hp-identity`'s `sync_s2.rs` and is not part of this branch.

## R3: the move to a new phone

- Contacts reach N only, once E is off the account: B dropped E's sessions 2.2 to 4.4 s after the revocation and its messages then reached N alone.
- E can't take itself off yet (`NotYet`). The test therefore records the miss and lets N revoke E, so the rest is measured. After it, 4 of E's sealed rows remain.

## Gate

On `5967208`, Linux, rustc 1.97.0 for the tests and 1.100.1 for clippy:

- `devices.rs`: `a_second_single_use_join_completes` passes; with `--include-ignored` the 7 ignored tests fail as the table at the top says, each on its known gap only.
- The rest of `hp-netsim` is unchanged by this branch. Its run on this `main` (release, one thread) is on issue #1.
- `cargo clippy -p hp-netsim --all-targets -- -D warnings`: clean on 1.100.1.
- `tools/privacy-check.py --tree` and `--log`: clean.

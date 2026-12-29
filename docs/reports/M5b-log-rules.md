# M5b: the group log's rules, read as a program

Written on 2026-12-29 by orch's reference implementor, for the M5b brief, points 7, 8 and 9.

**Sources.** I read only the text, all as on `main` at a9c430e2:
- HLD §10.1, §10.2, §10.4 and §10.5;
- `docs/ALGORITHMS.md` §13;
- `docs/briefs/M5b-groups.md`.

Nothing under `crates/` was read, and no product code exists for groups yet.

**The model.** It is in `reference/group_log/`. See its README for how it reads the rules.
- Each spot below names a case in `cases.py`. That case is the shortest history I found for it, and it asserts the results given here.
- `python cases.py` runs all 29 cases with 0 failures.
- `explore.py` ran random histories, about 21 000 in 180 s per run (the counts are under "Random search").

**What a reading is.** Every choice the text leaves open is a field of `Readings`:
- `TEXT` is the text taken literally;
- `PROPOSED` is what this report proposes.

The proposals are mine, except where orch ruled. They go into the spec for an owner's approval and are not decided here.

**After the draft.** M5b's first draft (`claude/m5b-draft`, 6018dad6) replaces these rules with its §6.3, which `reference/group_log/draft.py` models separately. Three points of this report still apply to the draft:
- the contradiction about ties (spot 1);
- by operation or by field (1a): the draft's step 6 still says "the later one counts";
- a restriction against a concurrent loosening (1b): the draft settles `Mute` against `Unmute`, but not `send=admins_only` against `send=all`.

The rest is a record of the old text.

## Failures, and what I did not look at

**Failures.**
1. **My first proposal had no solution in some histories.** It said "a `TransferOwner` is void if its target leaves at the same moment". The random search found a 3-cycle with no consistent status (case `transfer_cycle_first_fix`):
   - `Remove(D)` voids `D`'s `Leave`;
   - the `Leave` voids the transfer to `D`;
   - the transfer voids `Remove(D)`, by the guard against concurrent raising in spot 2.

   I turned the edge around: the `Leave` is void instead (spot 6). Since then no history has given PROPOSED zero or several solutions. That covers every whole history and every prefix of them, over about 60 000 random histories. This is only a search, not a proof (see "Not looked at").
2. **Two of my checks were wrong at first:**
   - the leak check counted members who had left, but the text rotates only on `Remove`;
   - the check "a rejected operation changes the state" counted the intended effect of two transfers voiding each other.

   Both are corrected. The second now asks orch's question: does an *unauthorised* operation change anything?
3. **A model bug:** `TransferOwner` to a removed member put that member back into the roster, which made two cases fail. It's fixed. The owner now points at a non-member, which is what the text gives (spot 6).
4. **No nonce found in one case:** the search for a hash order in `tie_by_op_or_field` varied the wrong operation's nonce and found nothing. It now varies the other operation.

**Not looked at:**
- Signatures, manifests and device revocation in the log (spot 12 is by reasoning only).
- Sender keys and their rotation every 7 days or 1000 messages. Only `group_secret` epochs are modelled, as who holds the secret in force.
- Checkpoints: the replayer recomputes from the start.
- `CreateLink` and `RevokeLink` (M5b-2), mailboxes, a member who is away for 40 days, and how operations travel between members.
- Cost. The model solves the status equations by search. A real program needs a linear algorithm, and PROPOSED is built to allow one, but none is written yet.
- A proof that PROPOSED always has exactly one solution. I have an argument for acts against members (spot 2), and the random search, nothing more.

## The spots at a glance

| # | Spot | The text gives | Proposal |
|---|---|---|---|
| 1 | Tie rule for `SetProfile`/`SetPolicy` | **contradiction**: A (§13) or B (§10.1) | A, by orch, provisional |
| 1a | By operation or by field | by operation: read-only lost | by field (orch agrees) |
| 1b | The looser restriction can win | either one, by hash or depth | **open**, both outcomes listed |
| 2 | Voiding is a system of equations; cycles | 2 solutions, or none | an act is void if its target is raised concurrently |
| 2a | The voiding op is void itself | decided by "applied" | keep "applied" |
| 3 | "The state produced by its own predecessors" | local replay: a backdoor | statuses as in the whole log |
| 4 | Rule 5: when to recompute | only when the new op sorts before the tip | recompute from before the earliest concurrent op |
| 5 | Mute in the log | voids a concurrent `Leave`; muted admins | mute voids no log operation |
| 6 | `TransferOwner` | 4 holes | concurrent transfers void each other, and others |
| 7 | `RotateSecret` | no row; leaks the secret to a removed member | void if concurrent with a `Remove` |
| 8 | Cut-offs | by member: evaded by a new chain or device | by device and chain; keep the gaps |
| 9 | A removed member with a changed app | decided (void), if ops travel | a forwarding rule |
| 10 | The old owner's own concurrent acts | applied | keep (authority at writing) |
| 11 | Smaller points | see below | |
| 12 | Which manifest checks a signature | not said | the op names its manifest version |

In the histories below, `O` is the owner with devices `O1` and `O2`. `A`, `B`, `C`, `X`, `Y` and `Z` are accounts, and `A1` is A's device. A history is written in the form `op ← predecessors`. Every history starts with `O1 Create` and, in sequence after it, any `Add` and `SetRole` it names.

---

## 1. The tie rule (first, as orch asked)

The two texts disagree:
- **HLD §10.1:** "ties break by the lower operation hash";
- **ALGORITHMS §13 step 4:** "two concurrent SetProfile or SetPolicy: the one later in the order of step 2 wins".

The order takes the smallest `(depth, hash)` first, so "later" means the larger depth, or at equal depth the higher hash.

**Equal depth** (`tie_equal_depth`): `O1 SetProfile(name=x) ← g` and `O2 SetProfile(name=y) ← g`.
- A gives the higher hash, `x`. B gives the lower hash, `y`.
- At equal depth the two readings *always* disagree.

**Unequal depth** (`tie_unequal_depth`): `O1 SetProfile(x) ← g`, with `O2 Add(A) ← g` and `O2 SetProfile(y) ← Add`.
- A gives `y`, the deeper op, whatever the hashes.
- B gives `x`, the lower hash, whatever the depths. §10.1 says nothing about depth.

**Orch's ruling:** A is the default, provisionally, with B as the switch (`Readings.tie`). It goes into the spec for an owner's approval, with these two histories beside it.

**Orch's check: does anybody without the role gain?** The model says no.
- An op whose author lacks the role is rejected at step 3. Under both readings it never counts as a competitor.
- Case `tie_needs_the_role`: member C writes a deeper `SetProfile`. It is rejected, and removing it leaves the state the same to the byte.
- `explore.py` checks this on every history (`unauthorised_matters`). It found 0 under `TEXT` and 0 under `PROPOSED`.

**Who can win a tie.** Two operations are compared by their own depth and hash only, because the order is simply the sort by `(depth, hash)`. So a third party cannot reorder them, except by being a predecessor.
- **Under A,** an admin wins by writing one extra operation first. A plain `SetProfile` of the same value is enough.
- **Under B,** an admin wins by trying nonces until the hash is lower. That takes about two signatures per bit of hash prefix.
- **Both need the role,** and the admin could equally set the value again afterwards.
- **One way a member can influence depth.** Any member may `RotateSecret` (the table has no row for it), and a `Leave` is an operation too. So a member can make the operations that others later write on top of theirs deeper. The member chooses neither who builds on them nor what they write, so I see no gain in it. I note it because it rests on "any member may rotate" (spot 7).

### 1a. By operation or by field

As the text stands ("the one … wins"), the winning *operation* wins as a whole. Case `tie_by_op_or_field`: the owner sets `send=admins_only` and admin A, at the same moment, sets `add_members=all`.

| Reading | Result |
|---|---|
| by operation (text) | the read-only op sorts first and loses: `send=all, add_members=all`, so read-only is lost without anyone having reopened |
| whole record (each op writes the record as its author saw it) | the same loss |
| by field | `send=admins_only, add_members=all` |

The same happens to the name and the picture in `SetProfile`.

**Proposal:** each field by itself (`fields="fieldwise"`). Orch agrees. The cut-offs travel with `send` and stand or fall with it.

### 1b. Can the looser restriction win? Yes, under A and B alike. **Open, not chosen.**

**Read-only** (`tie_looser_wins_policy`). The group is read-only, with C's cut-off at 3. Then, at the same moment:
- admin A reopens it (`send=all`, resume at 4);
- `O2` closes it again with C's cut-off at 6.

Both are at depth 6, so the hash decides:

| What sorts later | `send` | C's message 8 |
|---|---|---|
| the reopening | `all` | **shown**, although the owner had stopped it at 6 |
| the closing | `admins_only` | not shown |

**Mute** (`tie_looser_wins_mute`). C is muted with cut-off 3. Then, at the same moment:
- admin A unmutes C (resume at 4);
- `O2` mutes C again (cut-off 6).

The `Mute`/`Unmute` pair isn't covered by the tie rule at all. It falls to plain replay order, which is the same as A:

| What sorts later | C | C's message 8 |
|---|---|---|
| the `Unmute` | not muted | **shown** |
| the second `Mute` | muted | not shown |

The other choices that are possible: the stricter one wins (a restriction beats a concurrent loosening, like `Remove` beats `Add`), or the owner beats an admin. I make no choice here, as orch asked. Note that B is a coin toss here as well.

---

## 2. Voiding is a system of equations, and it can have two solutions or none

Step 4 voids an operation of X if "a concurrent **applied** operation removes, demotes or mutes X". That voider may come later in the order of step 2. So step 3 ("applied only if … not voided") can't be done in one pass. The statuses are a solution of

```
applied(o) = permitted(o, pred_state(o)) and not any(applied(r) for r in voiders(o))
```

and the text assumes there is exactly one solution. HLD §10.4 says why it thinks so: "Only the owner can act against an admin … no pair of concurrent operations can leave the roles in a cycle". **That holds only while nobody is promoted concurrently.**

**Two solutions** (`void_two_cycle`). `X` and `Y` are members, and `W` is an admin.
- `O1 SetRole(X, admin)` and `O2 SetRole(Y, admin)` are written at the same moment.
- `X Remove(Y) ← X's promotion` and `Y Remove(X) ← Y's promotion`.

Each removal is entitled in its own predecessors, where the other one is still a member. There are two solutions, X stays or Y stays, so two programs reach two groups. Both solutions also break §10.4, because an admin has removed an admin.

**No solution** (`void_three_cycle`). Three accounts are promoted at the same moment by `O1`, `O2` and admin `W`, and each removes the next. The literal rule has no solution at all. The random search also met a natural 2-cycle (`text_ambiguous`, 13 operations):
- `O1` and `O2` transfer ownership to `B` and to `A` at the same moment;
- `B`, as owner, removes `O`;
- `O2`, as admin under its own transfer, mutes `B`;
- the remove and the mute void each other.

**Proposal: the raise guard** (`raise_guard`). An act against Y (remove, demote or mute) is void if a concurrent applied operation raises Y to the actor's rank or above. That means `SetRole(Y, admin)` against an admin's act, or `TransferOwner(to=Y)` against anybody's.
- In the two cases above, every removal is then void, and X, Y and Z stay admins (one solution).
- It also enforces "only the owner acts against an admin" after a merge. Case `void_admin_removes_new_admin`: admin A removes X while the owner promotes X. As written, both apply and an admin has removed an admin. Proposed, the removal is void.

**Why the guard removes cycles of acts.** Suppose admin `Aᵢ` removes `Aᵢ₊₁`, and each act voids the next actor's act.
- `Aᵢ₊₁` must be an admin in its own act's predecessors and a member in `Aᵢ`'s. So the promotion of `Aᵢ₊₁` comes after `Aᵢ`'s act, or is concurrent with it.
- If it comes after, the two acts aren't concurrent, so neither voids the other.
- If it is concurrent, the guard voids `Aᵢ`'s act.
- The owner's acts can't be voided, because nobody acts against the owner.

The transfers are handled in spot 6. This is an argument, not a proof. The random search found no history without exactly one solution under PROPOSED.

### 2a. The voiding operation is void itself: decided, by the word "applied"

**A three-step chain** (`void_voider_void`):
- `O1` removes admin A;
- A, not seeing it, removes member B;
- B, promoted by `O2` at the same moment, removes C.

As written, A's `Remove(B)` is void, so it voids nothing, and **C is removed**. A program that counts any *authorised* voider gives "C stays". That reading is dangerous (`void_rogue_voider`): a removed admin with a changed app writes `Remove(B)` with old predecessors, and under that reading the forged op voids every op B has written since, for ever. Under "applied" it is void and voids nothing.

**Keep "applied".** The spec should say outright that the statuses are a fixed point, and give the algorithm.

**"A removes B while B removes C"** (`void_owner_beats_admin`) is decided. A has to be the owner to remove admin B. The owner's `Remove(B)` voids B's concurrent `Remove(C)`, so B is gone and C stays. Any other version of it needs a concurrent promotion, which is the cycle above.

---

## 3. "The state produced by its own predecessors"

There are two readings of this (`pred_state`):
- **local:** the ancestors replayed as a log of their own;
- **global:** the ancestors, each with the status it has in the whole log.

They differ when a predecessor was rejected. Case `pred_rejected_backdoor`:
- `O1 Remove(X)`, then `O1 RotateSecret`;
- X, removed, with a changed app: `X SetRole(Y, admin) ← (before the removal)`;
- `Y Add(Z) ← {X's op}` and `Y SetProfile ← {X's op}`, then much later `O1 SetProfile`.

| Reading | Result |
|---|---|
| local (text) | in Y's own predecessors X is admin, so Y is an admin. No op removes Y, so step 4 has nothing to void. **Z is added**, and Y's `SetProfile` stands. Y can do this for ever, always on the same old predecessor. A removed admin plus one accomplice keeps admin power. |
| global | X's promotion is rejected in the log, so Y is a member, and Y's ops are rejected. |

The same split happens without anyone cheating: X promotes Y innocently while being removed, and Y writes before seeing the removal. Under local, Y's ops stand until Y sees the removal.

**Proposal: global.** It is still a function of the set of operations, because the ancestors come before the op in the order. 11 random histories in three minutes differed (`pred_rejected`).

---

## 4. Rule 5 isn't enough: an op that sorts last can change earlier statuses

Rule 5 says: "State is recomputed from the last checkpoint whenever a newly arrived operation sorts before the tip." But a `Remove`, `Mute` or demotion that sorts *after* the tip still voids the concurrent operations before it.

Case `rule5_append_does_not_void` (`add_members=all`):
- `X Add(W) ← AddX` at depth 4;
- `O2 SetProfile ← AddX` at depth 4, then `O2 Remove(X) ← SetProfile` at depth 5.

| Who | Result |
|---|---|
| a member who has X's Add first | appends the `Remove` at the tip, voids nothing, **keeps W** |
| a member who gets them the other way round, or replays everything | W is not a member |

So two members end in two states. The random search found this in 3.7 % of histories, also through the raise guard and the voided rotations.

**Proposal.** When an operation arrives, recompute from the last checkpoint that comes before every operation concurrent with it. In practice, take the newest checkpoint that is an ancestor of the new op.

The text has a second problem: "from the last checkpoint" is wrong whenever a new op sorts before that checkpoint. A removed member's op with old predecessors (spot 9) does exactly that. Each such op forces a replay from far back. Verifications are cached, so the cost is the replay alone. That cost is worth a limit in the spec, for example a cap on how far back an op's predecessors may lie.

---

## 5. Mute in the log

**Mute voids a concurrent `Leave`** (`mute_voids_leave`). Step 4 voids *every* op of X that is concurrent with `Mute(X)`. §10.4 says a muted member "may still send … `Leave`".
- C leaves while the owner mutes C. As written, the `Leave` is void and **C stays in the group, muted**.
- Excepting `Leave` alone (`mute_voids="all_but_leave"`) fixes this case, but not the next.

**A muted admin** (`mute_admin_ops`). The owner mutes admin A.
- A's concurrent `SetProfile` is void, but the same op written after seeing the mute is applied. So mute is stronger concurrently than sequentially.
- The text says mute means "cannot post", which concerns messages, and those have cut-offs.

**Proposal: mute voids no log operation** (`mute_voids="none"`). Step 4 then names removal and demotion only. Mute and read-only are handled by the cut-offs (spot 8). The random search shows how often this changes the outcome: 14 to 19 % of histories.

---

## 6. `TransferOwner`

The text says only who may transfer, and that there is no automatic successor. Four holes:

1. **Two transfers from the owner's two devices** (`transfer_two_devices`): `O1 TransferOwner(Y)` and `O2 TransferOwner(Z)`, both written after the last Add.

   | Reading | Owner |
   |---|---|
   | `sequential` (text: each op judged by its own predecessors, applied in order) | the later in order, here Y; the other becomes admin |
   | `first` | the earlier in order, here Z |
   | `both_void` | stays O |

   **Proposal: `both_void`.** The owner's two devices disagree, and ownership changes only by an unambiguous explicit act. The owner is still there to try again. Both transfers are rejected at step 3, so they void nothing else, and this adds no cycle.

2. **The target is removed at the same moment** (`transfer_target_removed`): the owner transfers to Y while admin A removes member Y.
   - As written, both apply. The owner is Y, **who isn't a member**, and nobody can act as owner again.
   - Proposed, the raise guard voids the `Remove`, and Y is owner.

3. **The target leaves at the same moment** (`transfer_target_leaves`).
   - As written, the owner is gone.
   - Voiding the transfer instead closes a cycle with no solution (Failures, 1).
   - **Proposal:** a `Leave` is void if a concurrent applied transfer makes the leaver owner (`leave_void_by_transfer`). §10.4 already says an owner leaves only after transferring.

4. **Transfer and promotion of the same account** (`transfer_and_promote`): `O1` transfers to Y, and `O2` promotes Y to admin.
   - If the promotion sorts later, it overwrites the ownership, giving an owner whose role is "admin". Two programs that keep the owner in different fields reach two states.
   - **Proposal:** a `SetRole` has no effect on the current owner (`setrole_spares_owner`).

**Also not said: what the old owner becomes.** It could be admin or member; the model's default is admin (`old_owner_becomes`). The random search showed this changes the state in 27 % of histories, so the spec must say it.

---

## 7. `RotateSecret`

**Who may rotate?** The table has no row for it (brief point 7). The model lets any member rotate (`rotate_who`). A member who revokes one of their own devices needs a rotation and isn't an admin, so "any member" seems needed. That is also what makes the depth influence in spot 1 possible.

**Concurrent rotations leak the secret to a removed member** (`rotate_concurrent_leak`):
- `O1 Remove(X)`, then `O1 RotateSecret`;
- member B, not seeing the removal, rotates three times. B gives each new secret to the members B knows, X among them.

The text gives no rule between concurrent rotations. In replay order the deepest wins, and that is B's last one, **which X holds**. That breaks the goal of the brief, that whoever was removed reads nothing written after it.

**Proposal** (`rotate_void`): a `RotateSecret` is void if a concurrent applied `Remove` takes away someone who was a member in its own predecessors. The secret in force is then that of the last applied rotation in order.

Three things remain for the spec:
- **Remove without its rotation.** "`Remove` (+ `RotateSecret`)" is two operations. A remover whose app stops between them, or a changed app, leaves the removed member holding the secret. The random search shows this as `rotation_owed`. Either `Remove` carries the new epoch itself, or the spec says who rotates when the rotation in force was voided or never came. A plausible rule: the first device to see this rotates, and concurrent such rotations resolve by order, because they aren't concurrent with the `Remove` any more.
- **A newcomer misses the secret** (`rotate_misses_newcomer`). An `Add(N)` concurrent with a rotation gives N the old secret in the welcome. The rotator didn't know N. Under every reading N can't read the secret in force until somebody sends it to N, and the text names nobody.
- **`Leave` doesn't rotate.** Someone who leaves keeps the secret in force (not counted as a leak here). Whether that is acceptable belongs with an owner. A rule like "a member who left reads nothing after" needs a rotation on `Leave`, and someone to do it.

---

## 8. Cut-offs (brief point 9)

§10.4: "`Mute` carries the muted member's last sender-chain counter seen by the acting admin." It is one counter per member. But a member has up to 8 devices, each with its own chain, and chains change every 7 days or 1000 messages.

| Case | By counter (text) | By device, chain and counter |
|---|---|---|
| `cutoff_new_chain`: cut-off 5, then a changed app starts a new chain at once | message 1 of the new chain is **shown** | not shown: a chain the cut-off doesn't name lies above it |
| `cutoff_new_device`: a device linked after the mute | its message 0 is **shown** | not shown |

**Proposal:** a cut-off maps each device to a (chain, counter) pair. A device or chain it doesn't name is above the cut-off.
- **Size.** That is up to 8 entries per member, each with a device id, in place of "about 6 B per member". For `SetPolicy{send: admins_only}` in a group of 250, that can be more than the stated 1.5 KB. The spec has to give the number.
- **Missed chains.** An honest chain that the admin hadn't seen yet is lost while restricted. That is the "in flight" case §10.4 already accepts.

**Other points:**
- **`Mute{until}`** (`cutoff_until`) names a time but no counters. Judged by the sender's time, a changed app dates a message after `until`, and it is shown at once. Judged by each receiver's clock, a receiver at 900 and one at 1100 disagree about the same message.
  - The text has no way to end a mute with counters except `Unmute`.
  - **Proposal:** an expiring mute lifts only for messages on a chain started after `until`. Or `until` is only a reminder, and an admin device sends the `Unmute`.
- **After an `Unmute`** (`cutoff_after_unmute`). Message 7 was sent while muted, between cut-off 5 and resume 10. A program that only checks "is C muted now" shows it if it arrives after the `Unmute`. A program that keeps the gap (5, 10) hides it.
  - **Proposal:** the state keeps the gaps, which the model does.
- **A member without a cut-off in a read-only group** (`cutoff_missing_member`): N is added at the same moment as the `SetPolicy`, or an admin is demoted later.
  - "No cut-off" can mean no limit, and then N posts in a read-only group. Or it can mean closed, and then everything is above it.
  - **Proposal:** closed, the same rule as an unnamed device.

---

## 9. A removed member with a changed app: decided, if operations travel

Case `removed_old_preds_and_equivocation`. Removed admin X writes `Remove(B)` and a `SetProfile` with predecessors from before its removal, and sends one to some members and the other to the rest.
- Each op is concurrent with X's removal and void wherever it lands.
- Under both readings, the state with either op, with both, or with neither is the same.
- This holds only while X's `Remove` is applied. An owner's removal always is. An admin's removal is applied unless it is voided in turn.

What the text doesn't give is **the rule that makes the members' sets join.**
- Step 1 parks an op whose predecessors are missing.
- If a member builds on X's op and X never sends that op to the others, they park the member's honest ops too, for ever.
- The spec needs a forwarding rule: a device sends, or can be asked for, every op it builds on.
- Then convergence means "same set, same state", which the model shows. It does not mean "same arrival order, same state", which rule 5 breaks (spot 4).

## 10. The old owner's own concurrent acts

The random search found this under PROPOSED (`owner:proposed`, 0.5 % of histories). `O1` transfers ownership to B. At the same moment `O2`, still owner in its own predecessors, removes admin A.
- The removal is applied, so after the merge an admin (the old owner) has removed an admin.
- **Proposal:** keep this. Authority is judged at writing, and the owner had it.
- Voiding the old owner's owner-only acts that are concurrent with its own transfer is possible too. It would add no cycle, because concurrent transfers are rejected at step 3 already. It is a choice for the spec.

## 11. Smaller points the spec must fix

- **Hash.** It must say what the hash covers (with or without the signature, which is randomised) and how hashes compare (bytes, big-endian). If the signature is covered, an op signed twice is two ops.
- **The genesis depth** doesn't matter, as long as every program uses the same one.
- **The default of `add_members`** at creation: the text gives none. The model uses `admins`.
- **"Two identical `Add` operations, which merge"** (§10.5). Two admins' `Add`s differ in author, predecessors and hash. The model rejects the second as "already a member". The spec should say so, and say which `link_id` counts for "remove everyone who joined through it".
- **A concurrent promotion and demotion of the same account** falls to plain replay order. That is consistent with A, but if B were chosen for spot 1, `SetRole` would follow A anyway.
- **`Unmute` of a member who isn't muted** is rejected in the model.
- **`Leave` against a concurrent re-`Add`.** In a re-add after a `Remove`, the leaver's `Leave` is void because of the concurrent `Remove`, so a rule "Leave beats Add" would never fire. The model has it as a switch (`leave_beats_add`), off in PROPOSED.

## 12. Which manifest checks a signature

This is by reasoning; it isn't in the model.
- Step 1 verifies "each operation's signature", but against which version of the author's manifest?
- A device revoked in manifest version 5 signs an op. A member who has version 4 accepts it, and a member who has version 5 rejects it. That gives two states, and the log has nothing that orders the manifest change against the op.

**Proposal:** an op names the manifest version (or hash) that it is signed under, and the manifest updates travel in the log, as §10.2's last point already suggests. A revoked device's ops are then void if they are concurrent with or after the log entry that carries the revocation. That is the same rule as a `Remove`.

---

## Random search

`python explore.py 180 <seed>`, one core. Each history has 6 to 16 random steps on top of a 6-op setup. The devices are O1, O2, A1, B1, B2, C1, D1 and N1. Devices sync with each other at random, and removed members write with old predecessors and send different ops to different devices.

Two runs: seed 2 gave 21 157 histories, and seed 3 gave 18 212, run after the leak check was split (Failures, 2).

| Kind | Seed 2 | Seed 3 |
|---|---|---|
| `text_ambiguous` (TEXT has 0 or ≥ 2 solutions) | 2 | 1 |
| `proposed_ambiguous`, `proposed_prefix_unsolvable` | **0** | **0** |
| `unauthorised_matters` (TEXT and PROPOSED) | **0** | **0** |
| `rule5` (a literal rule-5 replayer differs from a full replay) | 789 (3.7 %) | 675 (3.7 %) |
| `pred_rejected` (local and global differ because of a rejected predecessor) | 11 | 12 |
| `owner:text` (not exactly one owner who is a member, or a rank breach) | 2 449 (11.6 %) | 2 112 (11.6 %) |
| `owner:proposed` (all of them spot 10) | 106 (0.5 %) | 83 (0.5 %) |
| `leak:text` (two concurrent removals, each one's rotation given to the other's target) | n/a | 945 (5.2 %) |
| `leak:proposed` | n/a | **0** |
| `rotation_owed:proposed` (the rotation in force was voided or never came, spot 7) | n/a | 522 (2.9 %) |
| `diff:tie=lower_hash` | 449 (2.1 %) | 406 (2.2 %) |
| `diff:fields=fieldwise` | 317 (1.5 %) | 290 (1.6 %) |
| `diff:raise_guard` | 1 057 (5.0 %) | 849 (4.7 %) |
| `diff:mute_voids=none` | 4 106 (19.4 %) | 3 521 (19.3 %) |
| `diff:transfer=both_void` | 450 (2.1 %) | 435 (2.4 %) |
| `diff:old_owner=member` | 5 782 (27.3 %) | 4 907 (26.9 %) |
| `diff:voider=authorised` | 586 (2.8 %) | 460 (2.5 %) |

Cycles of voiding appear seldom in random histories (2 in 21 157). They need concurrent promotions or transfers that meet acts against the promoted, so the hand-made cases are the evidence for spot 2.

## The proposal in one place

1. **Order** as in §13 step 2.
2. **Ties** go by field, with the later op in that order winning (A, provisional). A restriction against a concurrent loosening is open.
3. **Statuses** are the solution of the equations of spot 2:
   - **Permission** is judged in the state formed by the op's ancestors, *with the statuses they have in the whole log*.
   - **Voiders** are concurrent applied removals and demotions of the author. Mute voids no log op.
   - **`Remove(X)`** beats a concurrent `Add(X)`.
   - **The raise guard:** an act against Y is void if a concurrent applied op raises Y to the actor's rank or above.
   - **Transfers:** concurrent `TransferOwner`s are both rejected. A `Leave` is void if a concurrent applied transfer makes the leaver owner. `SetRole` doesn't touch the owner.
   - **Rotations:** a `RotateSecret` is void if a concurrent applied `Remove` takes away one of its recipients.
4. **Recompute** from a checkpoint that is an ancestor of the new op, not only when the new op sorts before the tip.
5. **Cut-offs** go by device and chain. An unnamed device, chain or member is above the cut-off, and the state keeps the gaps.
6. **The spec must still name:**
   - the old owner's role after a transfer;
   - who may rotate, and who rotates when a rotation is owed or voided;
   - who sends the secret in force to a newcomer who missed it;
   - whether `Leave` rotates;
   - the forwarding rule;
   - the manifest version on each op;
   - how `Mute{until}` ends.

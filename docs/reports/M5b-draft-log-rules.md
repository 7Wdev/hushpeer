# M5b draft: the log's rules (§6.3), read as a program

Written on 2026-12-29 by orch's reference implementor.

**Source.** Only `docs/spec/M5b-groups.md` on `claude/m5b-draft` at 6018dad6: §6.1 to §6.7, and §0 and §4 where §6 points to them.
- I did not read `docs/reports/group-models/`, `orch/m5b-attacks`, or anything under `crates/`.
- The three holes orch has already posted are left out: a `Leave` dated back, `Seen` with made-up members, and `Checkpoint`. Where a finding below touches one of them, it says so.

**The model.**
- `reference/group_log/draft.py` holds the rules. The choices the text leaves open are the fields of `DReadings`, and `DTEXT` is the plainest reading of each.
- `draft_cases.py` holds 16 shortest histories, and each one asserts its result. They pass: 16 cases, 0 failures.
- `draft_explore.py` makes random histories: forks from an early point, two devices for each account, late operations from devices that have lost a right, and transfers with `Seen` and `Accept`.

**Is §6.3 exact enough for one program?** Not yet.
- For a fixed reading, the state is a function of the set of operations, so arrival order can't matter. That holds in the model for every reading.
- But the text leaves at least eight choices open that change the state, listed below. Two of them, F2 and F4, have no reading that is right in every history.

**What holds.** The draft's own test, that a late operation by somebody who lost the right changes nothing, holds in my model for every operation except the two of rank 0.
- Over 95 545 random histories, the only late operations that changed the state were `Devices` (1 748 histories) and `Leave` (455 histories).
- The `Leave` cases belong to orch's posted point. The `Devices` cases are F3.

## Failures, and what I did not look at

**Failures:**
- **My first test for a late operation was too weak.** It flagged honest ops, such as an owner's promotion with old parents that changed nothing. Now an op is late only if its account's rank fell after its parents, or its device was revoked. I then measured, separately, whether dropping such an op changes the state.
- **Three cases first failed on my own expectations** (`rank0_revocation_sorts_later`, `left_member_promoted_back`, `transfer_sets_role`). What the model gave was a further finding each time (F3, F6, F8), so the cases now assert that.
- **Shrunk random examples lose context.** The shrinker removes whatever made the op late. So the hand-made cases are the evidence, and the random counts only show how often a reading matters.

**Not looked at:**
- `Checkpoint` (orch's point);
- `RotateSecret` and §4;
- the bytes of cut-offs (§6.5);
- an `Add` of 16 accounts (one each here);
- doors, links and the limit of 250 (see F6);
- cost.

## Findings

### F1. "A concurrent operation that stands": so far in the walk, or in the end?

Step 4 walks rank 0 to 3, and in each rank goes in the order of step 2. An op is void if "a concurrent operation that stands" matches a row of the table. That has two readings:
- **pass:** a voider counts only if the walk has already found it standing;
- **final:** the statuses are a fixed point. Then the walk by rank does nothing, and the old text's cycles come back. With `stand="final"`, 6.9 % of random histories have two or more final states.

Case `stands_so_far_or_in_the_end`: D leaves while the owner mutes D.
- Under **pass**, the `Leave` (rank 0) is walked first and stands, so D is out.
- Under **final**, the `Mute` voids it (row "mutes its author"), so D stays, muted.

The text says "a Leave [is undone] only by the revocation", which rules out final. **So step 4 is a single pass.** The spec should say so in words: "stands" means "found to stand so far in this walk". F2 and F3 are what a single pass leaves open.

### F2. Within one rank, a voider that sorts later isn't walked yet

Case `same_rank_lookahead` (A and B are admins):
- B promotes X;
- X, now an admin, sets the name;
- A, who hasn't seen the promotion, removes X, with one op more in front.

All three are rank 2. The walk meets X's `SetProfile` before A's `Remove(X)`, so the `SetProfile` stands, although a concurrent op that stands removes its author.
- Step 5 starts the walk again only for an `Add` or `Unmute` that a `Remove` or `Mute` voids. It doesn't cover this.
- Also, A, an admin, has removed X, who is an admin in the merged state.
- The row "the owner's word … stands above an admin's" covers only a promotion by the *owner*. When an *admin* promotes, nothing guards it.

The random search found the same with one admin's two devices (`one_admin_two_devices`): A promotes D from one device and removes D from the other. The order decides, and an admin removes an admin. That accounts for all 0.3 % of `owner` breaches.

**Two ways:**
1. Step 5 for every row: any standing op that a later-walked standing op voids goes on the list, and the walk begins again. It ends for the same reason as now.
2. Or a row like the owner's for promotions by anyone: an act against Y is void if a concurrent standing op raises Y to the actor's rank or above. This is the "raise guard" of my report on the old text, where it removed all cycles in random histories.

### F3. Rank 0 contradicts itself, and older parents win

Case `rank0_revocation_sorts_later`:
- D's stolen phone D1 writes `Leave` with old parents;
- D's other device revokes D1, with newer parents.

Both are rank 0. The `Leave` has the smaller depth and is walked first, so it stands. Then it voids the revocation by the row "is `Leave` of its author", because the revocation is D's too. §6.3 says the opposite twice: "`Devices` can't be undone by anybody, and a `Leave` only by the revocation of the device that made it." Read as a fixed point, the two void each other and there are two states.

Case `devices_revoke_each_other`: two devices of one account revoke each other.
- The one with older parents is walked first and stands, and the other is void.
- A revocation needs the account key, so the passphrase (§6.2, M5a). Even so, the winner is whoever writes with older parents, and anyone writing chooses their own parents.

This is close to orch's point 4, a `Leave` dated back. What is new is the contradiction, and that `Devices` against `Devices` goes the same way.

**Proposal:**
- **In rank 0,** walk `Devices` before `Leave`.
- **A `Leave` voids no `Devices`.**
- **Two revocations of one account** are decided by the `manifest_version` that §6.1 already puts in every op, not by depth. A manifest's versions are a chain, so the higher version stands. Two different manifests with the same version are a fork of the account itself, which the manifest's own rules must refuse.

### F4. An ancestor of a later rank isn't walked yet. Neither reading is right

A rank-1 op is walked before a rank-2 op that is its own ancestor. Step 4 judges the right "in the state made by those of its ancestors that stand", but that status isn't known yet.

- **Counted as standing** (`later_rank_ancestor_counted_standing`):
  - the owner demotes admin A;
  - A, not seeing it, removes C;
  - the owner, having seen both, removes C.

  In the owner's ancestors C is already gone, so the owner's `Remove` has no right. A's `Remove` is then void, because A was demoted. **Nobody removed C.**
- **Counted as void** (`later_rank_ancestor_counted_void`), with no conflict at all: admin A adds Z, and then the owner makes Z an admin. Z is no member in the owner's standing ancestors, so the promotion has no right. **An owner can never act on what an admin did.**
- **Both together, with step 6** (`void_add_revived_by_promotion`):
  - `O2` demotes admin A;
  - A adds Z;
  - `O1`, having seen the `Add` but not the demotion, makes Z an admin.

  The promotion is walked first and counts the `Add` as standing. The `Add` is then void. In step 6 the promotion "counts as an Add", so **Z is in, as admin, by an `Add` that is void.** Read as a fixed point, Z is out.

The rank order of step 4 goes against the order of ancestry. An op can't be judged before its ancestors.

**Ways I haven't tested:**
1. Walk an op only once all its ancestors are walked, with the ranks deciding only among ops that are ready.
2. Or repeat the walk, using the previous walk's statuses for ancestors not yet walked, until nothing changes. Whether that always ends is open.

### F5. `SetRole` counts as an `Add` (step 6)

- **Where it counts.** Step 6 makes a promotion add its target if the target is gone, but the table of step 4 doesn't treat a promotion as an `Add`.
  - **A member who left is put back** (`left_member_promoted_back`): C leaves while the owner makes C an admin. When the `Leave` sorts first, C is back, as admin, against its own `Leave`. When it sorts second, C is out. The hash decides.
  - **The owner's removal is undone by an admin** (`owner_removal_undone_by_admin_promotion`): the owner removes X while admin A promotes X. A `Remove` doesn't "set the role", so the owner's row doesn't apply. If the `Remove` sorts first, X is back as admin. If second, X is out. The hash decides whether the owner's removal holds.
- **The condition is empty** (`setrole_member_condition_is_empty`). "If the target was a member for its author" holds for every promotion that has the right at all, whether "member" means the group or the role. So every promotion is an `Add`.
- **"An `Add` past 250 has no effect."** If a promotion is an `Add`, it is unclear whether a promotion in a full group is "past 250". The text doesn't say.

**Proposal:** a promotion counts as an `Add` in step 4's table only (`setrole_add="step4"`). A concurrent `Remove` or `Leave` of its target then voids it, and in step 6 it never adds anybody. That is what "as HLD" in the row for `Add` seems to want. It changes the state in 2.5 % of random histories.

### F6. Transfers (§6.6)

1. **An unaccepted transfer still voids** (`unaccepted_transfer_voids`):
   - `O2` transfers to A, and A never accepts;
   - `O1` mutes admin A at the same moment.

   The row "is the author's own `TransferOwner`" voids the `Mute`, although ownership never moved. **Proposal:** only an accepted transfer voids. That changes 0.5 % of histories.
2. **Ownership moves at the `Accept`, so the old owner is still owner until then.** Case `second_transfer_before_accept`: O transfers to Y, then, having seen that, to Z, and both accept. The text leaves two things open:
   - Is that one of the "two transfers by one owner" that `Seen` decides? They aren't concurrent. As concurrent pairs only, Y is owner. As any two, Z is owner, here by one `Seen`.
   - Does a later `Accept` still move ownership once its transfer's author is no longer owner? (The model says no.)
3. **A tie in `Seen`** (`seen_tie`): one `Seen` each. "The one with more of them stands" doesn't say what a tie gives. Lower hash makes Z owner; neither leaves O owner.
4. **An admin can stop a transfer** (`transfer_sets_role`): admin A mutes D while the owner transfers to D, and D accepts.
   - If a `TransferOwner` doesn't "set the role of the same target", the admin's `Mute` stands and voids D's `Accept` (row "mutes its author"), so O stays owner.
   - If it does, the `Mute` is void and D is owner.

   This changes 1.8 % of random histories. **Proposal:** yes, a transfer sets the role of its target.

### F7. "Of two `SetProfile` or `SetPolicy` the later one counts"

This is the same as in my report on the old text (`later_one_counts_by_op`). By operation, `send=admins_only` is lost to a concurrent `add_members=all`, which changes 1.3 % of random histories. **Proposal:** by field.

On restrictions against their loosening:
- **`Mute` against `Unmute`** now has a row, and the `Mute` wins in either order.
- **`send=admins_only` against a concurrent `send=all`** has none. The later one counts, so the looser one can win. This is still an open spot, and I make no choice.

## Random search

`python draft_explore.py 150 2`, one core: 71 747 histories with 4 644 late ops. A row shows how often a reading changes the state, compared with `DTEXT`:

| Kind | Count | Share |
|---|---|---|
| `final_ambiguous` (as a fixed point: 0 or ≥ 2 states) | 4 931 | 6.9 % |
| `diff:stand=final` | 2 824 | 3.9 % |
| `diff:setrole_add=both` / `=step4` | 1 792 | 2.5 % |
| `diff:transfer_sets_role` | 1 312 | 1.8 % |
| `diff:fields=fieldwise` | 899 | 1.3 % |
| `diff:unaccepted_voids=False` | 386 | 0.5 % |
| `owner` (an admin removes an admin, F2) | 203 | 0.3 % |
| `diff:seen_tie=none` | 8 | |
| `diff:undecided=void` | 6 | |
| `diff:owner_moves=transfer` | 4 | |
| `diff:seen_count=device`, `diff:seen_pairs=any` | 0 | |
| `unauthorised_matters` (an op with no right changes the state) | 0 | |

A separate 60 s run, with seed 7 and 95 545 histories, checked whether dropping a standing late op changes the state. It did for `Devices` (1 748) and `Leave` (455), and for no other kind.

F4 is rare at random (6 histories), because it needs an owner's op on top of an admin's op that is void. The three hand-made cases are the evidence for it.

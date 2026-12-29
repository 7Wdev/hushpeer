# M5b: two ways to settle the log, tried

Written on 2026-12-29 by orch's reference implementor. Orch proposed both ways to the draft's author, and I took them from orch's two messages alone. The files are in `reference/group_log/`.

## 1. The walk with a list (`walk.py`, `walk_cases.py`, `walk_explore.py`)

**Rule 2 is wrong in principle.** The rule is: "an op that stands voids one found standing before it; that one goes on the list, and the walk begins again; the list only grows". I told orch this early, and orch dropped the walk.

The cause:
- With "ancestors first", a voider can be walked long after the op it voids.
- An op's place in the walk depends on its parents, and each writer chooses its own parents.
- So the walk's temporary statuses decide what goes on the list.

**Shortest history** (`list_grows_removed_admin`). A is an admin, and adding is open to members.
- Y adds Z.
- A, removed by the owner, writes `Remove(Y)` with a changed app. Its parent is deep but from before the removal, so the walk meets it late.
- The walk meets Y's `Add` first and finds it standing.
- A's op stands when walked, because the owner's `Remove(A)` isn't ready yet, and it voids Y's `Add`.

Y's `Add` stays on the list for good, although A's op is void in the end.

**The same without any cheating** (`list_grows_honest`), and with rank 0 (`list_grows_revocation`). In the second, a forged op leaves Y's revocation of its stolen phone void for good, so the phone's later ops stand.

**What does not cure it.** Taking an entry off the list once the op that put it there is void gives the right state in all three cases. But then nothing shows the walk ends: 0.5 % of random histories didn't end within 4n + 8 walks.

## 2. Levels (`levels.py`, `levels_cases.py`, `levels_explore.py`)

**The proposal.**
- **A.** Settle authority by level: L0 `Devices`, then `Leave`, then L1 owner, L2 admins, L3 members. Nobody voids an op of their own level or a higher one.
- **B.** Then decide each target by itself, from the maximal standing ops about it.

**What the model does.**
- **A as equations.** The model doesn't walk by level: it solves A as equations and counts the distinct final states. If "each level is final before the next" holds, there is exactly one state. If it fails, the count is 0 or at least 2.
- **Choices are switches.** Every choice the proposal leaves open is a field of `LReadings`. `LTEXT` reads the proposal literally, and the cases name the fixes.

### Question 1: the walk's counterexamples and F1 to F7

**The three `list_grows` histories are right.**
- Z is in, in both of the first two.
- In the third, Y's revocation stands and the stolen phone's later `Add` is void.

**F1 to F7 of the draft: all right except one** (`f_cases`). These are right:
- F2: a promoted admin's ops stand, and an admin's `Remove` of an admin loses;
- F3: the revocation beats an older `Leave`, and a higher `manifest_version` wins;
- F4: all three of its histories;
- F5: both of its histories;
- F7: by field, and `admins_only` wins.

**Still wrong: F6, an admin's concurrent `Mute` of the new owner.** It voids the new owner's `Accept` (L3 under L2), so the transfer fails. That is fixed by putting `Accept` at level 0 (question 2).

### Question 2: does a level depend on a later one? Yes, in three places

1. **Membership** (`membership_cycle`), orch's candidate, with two final states.
   - Adding is open to members.
   - M1 adds Ra, and M2 adds Pa.
   - The owner's two devices each promote one of them.
   - Ra closes adding, which voids M2's `Add` of Pa.
   - Pa removes M1, which voids M1's `Add` of Ra.

   "A promotion of somebody who isn't in has no effect", so Pa's and Ra's level 2 waits for the members' `Add`s at level 3, and each of those is voided by the other's level-2 op.
   **Fix:** a standing promotion also makes its target a member (`promotion="adds"`). It doesn't revive anyone, because B still puts out anybody with a concurrent `Remove` or `Leave`.
2. **`Accept`** (`accept_cycle`), with two final states.
   - The owner's `O2` transfers to admin A, and A accepts.
   - At the same moment `O1` mutes A.
   - If the `Mute` stands, the `Accept` is void, so the transfer isn't accepted and nothing voids the `Mute`. The other way round, the `Accept` stands and the transfer voids the `Mute`.

   **Fix:** `Accept` is at level 0, like a `Leave`: it is one's own consent.
3. **A role that survives removal** (`readded_admin_keeps_role`). B takes X's role from the maximal `SetRole` about X, whatever came between.
   - The owner removes admin X.
   - Member M adds X again.
   - X's old promotion is still the maximal `SetRole`, so X is an admin again, through a member's `Add`.
   - X then removes M.

   So an admin's level hangs on a level-3 op. **Fix:** a standing `Remove` or `Leave` of X ends X's role and mute (`role_reset`).

### Question 3: maximal operations

**The owner's `Remove`, then an admin's `Add` that has seen it** (`superseded_owner_remove`). X is in, which is what HLD §10.4's table allows, since admins add anybody. Whether only the owner may undo the owner's word is for the owner to decide.
- With a `Cut`, X is in, but every op of X is void for ever, because a `Cut` voids every op that isn't one of its ancestors.
- The text should say whether a `Cut` ends with a new `Add`.

**Maximal over all ops about X, or per kind?** (`superseded_mute`) The owner mutes X. Then an admin, having seen that, writes an `Add` of X, although X is already in.
- Over all ops about X, the `Add` hides the `Mute`, and X is unmuted.
- Per kind, X stays muted. The model works per kind, and the text should say so.

**No rule between an owner's promotion and an owner's demotion** (`role_tie_two_owner_devices`). This happens with the owner's two devices. The model takes the stricter one, the demotion.

**An admin's act that loses in B still voided in A** (`void_by_a_loser`).
- Admin A removes member X while admin B promotes X. B keeps X, as an admin.
- But A's `Remove` stood in A and voided X's concurrent member ops, so X's `Add` of Z is lost.

**Fix:** an act voids its target's ops only if it counts in B (`act_counts`). That depends only on ops at levels 1 and 2 about X, so it adds no dependency on a later level.

### Question 4: late operations, the hidden helper, and what remains

**The hidden helper** (`hidden_helper`). A removed admin promotes a helper with old parents. That promotion is level 2 and concurrent with the owner's `Remove`, so it is void, and the helper's `Add` has no right.

**A departed admin keeps restricting** (`departed_admin_still_removes`).
- "One's own `Leave` … voids only what one gave": admin A leaves, then writes `Remove(D)` with parents from before the `Leave`. It stands, whenever it is written.
- The same holds for a revoked device under "only what one gave". The model therefore voids everything a revoked device wrote that isn't an ancestor of the revocation (`revoked="all"`). Orch's L1 line ("void by L0, own device revoked") reads that way too.
- For a `Leave` this is a trade-off with orch's posted point 4: a `Leave` that voids everything lets someone undo their own past by dating a `Leave` back.
- The remedy is a `Cut(A)` by the owner. Until then the departed admin can remove and mute members. **Not chosen; for an owner.**

**Two more holes the random search found:**
- **The owner's `Leave`** (`owner_leaves`): B takes the owner out, and the group has no owner. **Fix:** an owner's `Leave` has no right (HLD §10.4: the owner leaves only after transferring).
- **A new owner who accepts on one device and leaves on the other** (`new_owner_leaves_while_accepting`): the owner isn't a member. **Fix:** one's own `Leave` also voids one's concurrent `Accept`.
- **An `Accept` written after its author left.** The right of an `Accept` asks only that the transfer name its author. **Fix:** its author must be a member in its standing ancestors.
- **"The owner's `Leave` has no right"** makes the status of a `Leave` depend on transfers and `Accept`s, which are decided after level 0, while an `Accept` depends on concurrent `Leave`s. **Fix:** an owner's `Leave` stands, but has no effect and voids nothing.

**Forks of one account's manifest.** Two `Devices` ops with the same `manifest_version` aren't decided by "the chain of `manifest_version`". The random generator writes such forks, and they account for every late `Devices` op that still mattered. The manifest's own rules have to refuse a fork.

### Random search

`python levels_explore.py 150 <seed>`, one core. The histories have 6 to 16 random steps on a 6-op setup:
- 5 accounts with 2 devices each;
- forks from an early point;
- late ops by devices whose account lost a right;
- transfers with `Seen` and `Accept`;
- a `Cut` after half of the owner's removals.

| Reading | Histories with 0 or ≥ 2 states | Owner not a member | A void op that changes the state | Late ops that change the state |
|---|---|---|---|---|
| as proposed (`LTEXT`) | 1 to 2 per run | about 1.5 % | 0 | `Remove`, `Mute`, `SetPolicy`, `SetProfile`, `SetRole`, plus all of the rows below |
| `final` (all fixes) | **0** | **0** | **0** | departed authors only (one `Mute` or `SetPolicy` per run), plus `Devices`: forks at one version (about 1.6 %), and accounts that left (about 0.35 %) |

The last run, seed 6, had 23 238 histories and 1 569 late ops. The `final` row comes from it; earlier runs with seeds 3 to 5 led to the last three fixes.

The membership cycle and the `Accept` cycle are rare at random, about 1 in 20 000. The hand-made cases are the evidence for them.

## 3. A text that allows one program

These are the rules with the fixes above, as the model computes them in `levels.py`. The `final` reading in `levels_explore.py` sets `promotion="adds"`, `accept_level="L0"`, `accept_member="member"`, `revoked="all"`, `owner_leave="noeffect"`, `leave_voids_accept`, `act_counts` and `role_reset="reset"`.

This text includes orch's four decisions on the points that were open, with the two corrections that §4 shows: the kept transfer is chosen in every group, and the owner is always in. It matches the `decided` reading of `levels_explore.py`.

> **Terms.**
> - **Ancestors** are an op's parents and theirs.
> - Two ops are **concurrent** if neither is an ancestor of the other.
> - An op is **about** X if it is `Add(X)`, `Remove(X)`, `Mute(X)`, `Unmute(X)`, `SetRole(X, ·)`, `Cut(X)` or `TransferOwner(to X)`, or if it is X's own `Leave`.
> - An op **gives** if it is an `Add`, a `SetRole` to admin, or an `Accept`.
>
> **1. The state B(S) of a set S of standing ops,** without order:
> - **(a) Owner.** Start from the creator. Follow every `TransferOwner` in S by the current owner whose `Accept` is in S. A former owner is an admin. The owner is always in.
> - **(b) Precedence about X.** Leave out an admin's op about X that is concurrent with an owner's op about X. Leave out an admin's `Remove` or `Mute` of X that is concurrent with a promotion of X. Also leave out every `SetRole`, `Mute` and `Unmute` of X that is an ancestor of a `Remove` or `Leave` of X in S.
> - **(c) What counts.** Among the ops that remain, those *count* that no op of the same group has among its ancestors. The groups are: membership (`Add`, promotion, `Remove`, `Leave`, but not the owner's `Leave`), role (`SetRole`), and mute (`Mute`, `Unmute`).
> - **(d) Membership.** X is in if X is the owner, whatever else counts. Otherwise X is in if a counting membership op is an `Add` or a promotion, and none is a `Remove` or `Leave`.
> - **(e) Role and mute.** X is an admin if every counting role op is a promotion. X is muted if a `Mute` counts.
> - **(f) Policy and profile.** Among the `SetPolicy` ops that name a field and that no other such op has among its ancestors: `send` is `admins_only` and `add_members` is `admins` if any of them says so. For `name` and `picture`, among the `SetProfile` ops chosen the same way, the one with the largest (depth, hash) counts.
> - **(g) Revoked devices.** These are the devices that a `Devices` op in S revokes. If two `Devices` ops of one account have the same `manifest_version` (a fork), the devices that either one revokes are revoked.
>
> **2. Levels.**
> - `Devices`, `Leave`, `Accept` and `TransferOwner` are level 0.
> - Any other op takes its author's role in B of its standing ancestors: owner 1, admin 2, member 3. An author with no role there has no right.
>
> **Kept transfers** (an input beside the set). Group an owner's `TransferOwner` ops so that each group holds transfers that are concurrent with each other. In every group, each app keeps the first transfer it has seen whose `Accept` stands. Every other transfer in the group is void.
>
> **3. Standing.** An op stands if it has the right by HLD §10.4's table in B of its standing ancestors, and none of the following stands. For the right, only the author's role and the target's role are asked, never whether the target is in. An `Accept` also needs its transfer among its ancestors, the transfer must name the `Accept`'s author, and that author must be in.
> - **(a) Revocation.** A `Devices` op of its account that revokes its device and doesn't have it among its ancestors. Against another `Devices` op, only one with a higher `manifest_version` counts.
> - **(b) Own `Leave`.** A concurrent `Leave` of its author, if the op gives, and unless that `Leave` is the owner's.
> - **(c) `Cut`.** A `Cut` of its author that is concurrent with it. A `Cut` has the right only if its target is out in the `Cut`'s standing ancestors, so the owner removes first and then cuts.
> - **(d) Own transfer.** Its author's `TransferOwner` whose `Accept` stands, if the op is level 1 and isn't among the transfer's ancestors. Other transfers of the same owner are settled by the kept ones above.
> - **(e) Acts.** A concurrent op of a lower level that removes, demotes or mutes its author, and that still counts after 1(b). An act against the owner never counts.
> - **(f) Closing.** For a member's `Add`, a concurrent `SetPolicy{add_members: admins}` of a lower level.
>
> **4. The state** is B of all standing ops.
>
> **Order.** Decide the ops in this sequence: `Devices` by `manifest_version`; `Leave`; `TransferOwner` and `Accept`; then levels 1, 2 and 3, and within each level any order that puts ancestors first.
> - Every voider in 3(a) to 3(f) comes earlier in this sequence than the op it voids.
> - The level and right of an op at levels 1 and 2 need only levels 0 to 2: a promotion makes its target a member, and a `Remove` or `Leave` ends a role.
> - So every program that follows this sequence reaches the same state. The model, which solves the conditions without any sequence, found exactly one state in every random history.

## 4. Orch's four decisions, in the model

Orch decided the four open points as proposals for the spec. The model carries them as the `decided` reading (`cut="concurrent"`, `owner_in`, kept transfers as an input) and, beside it, `decided_out` (with `cut_needs_out`). There are 6 new cases (`levels_cases.py`: 21 cases, 0 failures).

**The random search** now has transfers accepted far more often: an `Accept` is added to 90 % of the transfers that have none, and 40 % of transfers get a concurrent second transfer from the owner's other device. With seed 9, 9 725 histories and 628 late ops:
- `decided` and `decided_out` give one state in every history;
- no owner is out, and no void op changes anything;
- the only late ops that still change the state are `Devices` forks (now by decision) and authors who left (by decision, until the owner's `Cut`).

The first two runs failed, which led to the two corrections below.

1. **Two transfers: "settled outside the set; each app keeps the first one whose `Accept` it has seen."**
   - **One kept transfer per owner isn't enough.** With seed 8, an owner's kept transfer had an `Accept` that is void, because the `Accept`'s device was revoked at the same moment. That transfer never counts, so the owner stays owner, and two later concurrent accepted transfers have no kept one among them: two states.
   - **Correction:** keep one in every group of concurrent transfers, among those whose `Accept` stands. With that, every history had one state.
   - **By design, the state is no longer a function of the set alone** (`two_transfers_kept`). Two apps that saw different `Accept`s first stay apart for ever. In the random histories, the choice of kept transfer changed the state in 6.3 % of them.
   - If that isn't wanted, a rule that depends only on the set would do: both void (the owner stays and tries again), or the transfer whose `Accept` has the lower hash. That is for an owner to decide.
2. **Manifest fork: the devices that either one revokes are revoked** (`manifest_fork`). This was already what the model did. Both versions stand, and a later op by either device is void.
3. **The departed admin stays as it is, until the owner's `Cut`** (`departed_admin_decided`).
4. **A `Cut` voids what is concurrent with it** (`cut_then_added_again`). Someone added again can act, and their ops from before the `Cut` stay void.
   - **Orch's question:** someone cut who writes with the `Cut` as an ancestor, without having been added again (`cut_with_cut_as_ancestor`). That person is out, and has no right, *if* they are out in the `Cut`'s own ancestors.
   - **The hole is when they aren't:** the owner cut A without having seen A's `Leave`, or cut before removing. Then A writes `Remove(D)` with the `Cut` as its parent, and it stands.
   - **Fix (`cut_needs_out`):** a `Cut` has the right only if its target is out in its standing ancestors, so the owner removes first and then cuts. Then every op with the `Cut` among its ancestors has A out. The text in §3 includes it.

**A further hole after the decisions** (`admin_removes_incoming_owner`):
- The owner transfers to D, and admin A, who saw the transfer but not D's `Accept`, removes D.
- D's `Accept` stands, so D is owner, but A's `Remove` counts in B, and the owner is not a member.
- **Correction:** the owner is always in, and an act against the owner never counts, so it voids none of D's ops either. The text in §3 includes it.


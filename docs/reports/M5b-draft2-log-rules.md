# M5b second draft: §6.3 "which operations count", from the text alone

*Reference implementor, 2026-12-30. Text: `docs/spec/M5b-groups.md` §6.1 to §6.7 on `claude/m5b-draft` at 222cfc98. The model was built before reading `docs/reports/group-models/reigns.py`; that file was read only for the comparison in §6.*

Code: `reference/group_log/draft2.py` (the rules), `draft2_cases.py` (24 cases), `draft2_explore.py` (random histories), `draft2_compare.py` (against `reigns.py`), `levels_h.py` (H1 to H10 against the old `levels.py`).

## 1. Summary

- **H1 to H10 on my old `levels.py` (`decided_out`) show what §6.4 says, all eleven.** Running them also exposed a bug in that model's solver, and it changes what I reported before (§2).
- **The second draft has exactly one end state** in every history tried: 24 cases, and 82 527 random histories with many offers. Of these, 2 073 have three or more reigns, 51 877 have open offers, and 1 956 have two accepted offers in one reign. The walk of "the order of work" always finds that state. One end state also follows from the text by itself: every voider, every line and every exception of "counts" comes from a higher level or from the reigns, so the levels are settled one after the other.
- **Where two programs can differ**, by how often in the random histories (§4): 6(c)'s "one of level 1 beside them" (6 %); rule 3's "in its reign" (0.3 %); rule 2's "no effect" of the owner's `Leave` (0.02 %); 5(d)'s "a level above" (0.005 %); and 6(g), which leaves three things open. In counts, the third exception's "or gave away" can never decide.
- **Breaks** (§5):
  1. An offer from a device that was revoked before it still ends the reign.
  2. Two offers to the same account make the state depend on which `Accept` came first, although the owner is the same.
  3. 6(g) lets a member evict members who have been in longer, with one `Add` dated back.
  4. An offer accepted late undoes the owner's removals since, and the removed are back.
  5. A `Leave` beside one's own `Accept` is lost.
- **Against `reigns.py`:** the same end state over all 32 of its cases, 2 000 of its random histories and 8 000 of mine. Over the 33 runs of my own cases there is one difference, in 6(g), where the text is silent (§6).

## 2. H1 to H10 against `levels.py` (9223857, `decided_out`)

I built each history from its line in §6.4's table (`levels_h.py`).

| # | §6.4 says, under 9223857 | `levels.py` gives |
|---|---|---|
| H1 | two outcomes | two: O owner (A's `Add(D)` and D's `Accept` void), or D owner (O1's `Remove(A)` void) |
| H2 | no end | the walk along the transfers goes round for ever (timed out) |
| H3 | D takes the group from E | D owner, also with D's `Accept` beside E's `Remove(D)` |
| H4 | O owner again | O owner, D a member |
| H4b | O owner again, E a member | so |
| H5 | an admin for ever | O an admin after the demotion, and after removal and a new `Add` |
| H6 | revocation: V in, Y out; `Leave`: Y out | so |
| H7 | a muted owner | so |
| H8 | text and model differ | the model: X a muted admin. The §3 text drops a `Mute` that is an ancestor of a standing `Remove`, and A's `Remove` stands, so by the text X is unmuted. They differ |
| H9 | text and model differ on Z | the model: Z out. The text ("an act against the owner never counts") brings Z in. They differ, see below |
| H10 | two outcomes | two |

**The bug that H9 exposed.** `levels.py` checked some equations before all their inputs were assigned. The `owner_in` rule reads the final owner, and the solver checked that rule before the `Accept` had a status. So H9's one "solution" fails its own equations once everything is assigned. With every solution checked again at the end, H9 has **no** solution under `decided_out`.

Rerun with that check (`levels_explore.py 90 9`), `decided` and `decided_out` have no end state in 4 of 4 413 histories. One is simply this: O demotes admin A, A writes a `SetPolicy` beside the demotion, then O gives the group to A. **So my earlier report, which said those readings had one end state in every history, was wrong.** The check is now in `levels.py`, and its 21 cases still pass. The second draft makes the point moot, but the earlier claim shouldn't stand.

## 3. The model of §6.3

- **Rule 1 doesn't depend on statuses.** It is computed first, from the set of operations and the arrival order, an input.
- **Everything else is equations.** Each operation outside rule 2 has `stands = right (rule 4) and not void (rule 5)`. Level, right and void are read off the statuses of the others. Rules 6 and 7 give a state from any set of standing operations and a reign.
- **Solving.** The solver tries every assignment, prunes the ones whose equations fail, and checks every equation again once all are assigned. It counts the solutions and the distinct states.
- **The walk.** It does levels 1, 2 and 3 in turn, each in the log's order. While level 2 is done, the operations not yet decided count as void.
- **All 24 cases pass** (`python draft2_cases.py`): H1 to H10 and the withdrawal, as §6.4 says, and one case for each finding below.

Random histories (`draft2_explore.py 420 11`, offers and `Accept`s each 20 % of the operations; most offers by the owner of the last reign; parents from anywhere, or after the device's own last operation):

| check | result |
|---|---|
| histories | 82 527 (2 073 with three or more reigns, 51 877 with an open offer, 1 956 with two accepted offers in one reign) |
| not exactly one end state | **0** |
| the walk isn't a solution, or another one | **0** |
| a void operation that nothing has seen, taken away: the state changes | **0** of 73 649 |
| late operations, 1 to 3 dated back, got last, by somebody whom an owner removed | changed nothing, except their own `Accept` of an open offer (1 310, as §6.4 says) |
| the same by an owner of before whom the new owner demoted or removed | never the owner again. Changes in 5 of 66 984 (seed 12): each one had left, and took back what they had done as an admin. That is the departed admin of §6.4 |
| the same by somebody who left | 457 changes, all the departed admin of §6.4 |
| another arrival order | 390 changes, every one in a history with two accepted offers in one reign. Eleven of them have the same owners: §5, item 2 |

**Why exactly one.**
- Level 1 is fixed by the reigns alone. It has no right to check, and its voiders, (a) with its line and (c), are fixed too.
- Level 2's voiders and lines are level-1 acts, and a level-1 act always counts.
- Level 3's voiders and lines come from levels 1 and 2. They count by promotions and level-1 operations, which are fixed by then.
- Rights and levels look only at ancestors.

So nothing depends on itself, and the text's "Nothing in a level needs a later one" holds. One check on the last step: a member's `Add` never makes anybody an admin, or stops anybody being one. 6(e) asks for a `SetRole` that has seen every remaining `Remove`, and 6(d) puts out only by `Remove` and `Leave`.

## 4. Where two programs can differ

Each item gives my reading, which is also `reigns.py`'s, and the other reading as a field of `Readings`. Where it says "differs in", that is how many of the 82 527 random histories end in another state under the other reading.

1. **6(c) "Drop those of level 2 that have one of level 1 beside them."** One of level 1 *about X*, or any operation of level 1? Under "any", an admin's `Remove` is dropped whenever the owner does anything at the same time, even renaming the group (`drop_l1_any`). Differs in 5 099 (6 %). **Write "one of level 1 about X".**
2. **Rule 3 "from the standing operations that it has seen, in its reign".** Is the reign rule 6's parameter, or are only the operations of that same reign taken? Read the second way, every admin stops being one at a transfer (`in_its_reign_only`). Differs in 280. **Write "in the state that rule 6 gives for its reign from the standing operations that it has seen".**
3. **Rule 2: "a `Leave` written by the owner of its reign has no effect."** Is that also true in 5(b) and as the `Leave` of "settled", or only in 6(c), which says it again? An owner of before adds somebody as an admin, beside a `Leave` that they wrote while they were the owner: by the first reading the `Add` stands, by the second it doesn't (`owner_leave_in_5b`). Differs in 15. **6(c)'s sentence could go, and rule 2 say "has no effect anywhere".**
4. **5(d) and settled, "comes from a level above (1 is above 2, 2 above 3)".** The parenthesis lists neighbours only. If "above" means the next level, the owner's `Remove` of a member doesn't void the member's `Add` beside it (`above_next`). Differs in 4. **Write "from a higher level".**
5. **counts, "a reign that X began or gave away".** Read as the transition, its offer and its start, "gave away" can never decide:
   - A level-2 act against X needs X to be neither owner nor admin by what it has seen.
   - Before the end of X's reign X is the owner, or an act beside X's start is caught by "began".
   - After the end, X is an owner of before. That makes X an admin until an act that has seen the end demotes X, and then the act has seen the end too.

   Read as X's own reign, the reign X gave away is the same: it never decided in any history. "Began" decides, as in `counts_began`: an admin removes D beside D's `Accept`, and D's other device adds Z. **Say which history "gave away" is for, or take it out.**
6. **6(g) leaves three things open.**
   - **The place of somebody in without a remaining `Add` or promotion:** an owner of before who was demoted after the end (`full_old_owner_member`). That's the one difference from `reigns.py` (§6).
   - **Whether the owner and the admins count against the limit.** Both models count them, and members fill what's left.
   - **That `depth` is chosen by the writer:** §5, item 3.
7. **Settled.** I found no second reading of it that a careful program would take. Two points the text doesn't say outright:
   - The act has seen the operation, so it's never beside it, and it can't void it.
   - An owner's operation in the last reign is never settled: a revocation that the owner dates back undoes it. That is the owner's own choice, but an honest revocation of a lost phone also drops what that phone did that the revoking device hadn't seen.
8. **6(e) against 6(d) and 6(f).** The text is precise, but the rules are not alike. A promotion beside a `Remove` is lost after a new `Add`, so X is a member; a `Mute` beside a `Remove` stays, so Y is muted (`role_and_mute_beside_remove`). If that is meant, a sentence saying so would stop somebody "fixing" it.

## 5. What breaks

1. **An offer from a revoked device still ends the reign.** Rule 2 makes every `TransferOwner` and `Accept` stand, and rule 1 doesn't ask about revocations.
   - In `revoked_device_offers`, O2 revokes O1, and O1, having seen that, offers the group to T. T accepts and is the owner.
   - What still stands in the way is the passphrase of §6.6. A revoked device can also accept an offer for its account.
   - **Proposal:** in rule 1, an offer or `Accept` that has seen a `Devices` revoking its own device has no effect. A revocation dated back hasn't been seen by the offer, so H4 stays as it is.
2. **Two offers to the same account.** The owner taps "give to D" on both devices, and D accepts on both (`two_offers_one_account`).
   - The owner is D either way. But the reign starts at whichever `Accept` came first, and with it changes which of D's operations are the owner's.
   - Here D1's `Remove(X)` stands or D2's `Remove(Y)` does. Apps that got them in a different order differ, without the "two owners" warning, since the owner is the same.
   - It happened in 11 of the random histories.
   - **Proposal (not tried in the model):** once the next owner is known, every `Accept` of an offer of that reign that names them is the same start. 5(c) then needs the end to be one of these offers: say an operation stands if any of them has seen it.
3. **6(g): a member evicts members who have been in longer** (`full_by_dated_back_add`, with a limit of 3).
   - Members may add. M writes `Add(Z)` with old parents, so it has a smaller depth than the `Add` of N, who has been in for a long time. N is out.
   - A member has no right to remove anybody, but this does the same. An admin can do it too, though an admin may remove anyway.
   - The order should be one that the writer can't choose. One way: whoever is in by an `Add` that the owner or an admin has seen goes before whoever isn't. Or, more simply: when the group is full by what it has seen, a member's `Add` has no right. That is still open to dating back.
   - **Not solved here; it's for the author.** It only matters once a group reaches 250.
4. **An offer accepted late undoes removals** (`open_offer_undoes_removals`).
   - O offers the group to D, a member trusted by everybody, and goes on running the group.
   - Admin X removes V and adds Y, and O, not having seen that, removes X; X's two operations are void.
   - Months later D accepts. By 5(c), O's `Remove(X)` and everything else O did since the offer are void.
   - X is back as an admin, V out and Y in.
   - §6.4 sets the owner's app to withdraw an offer before it removes *the person named in it*. That doesn't help here, since that person is D and the one removed is X.
   - **Proposal:** while an offer is open, the owner's app writes nothing as the owner without withdrawing it first. Whatever it wrote would be void at the `Accept` anyway. Or it withdraws an offer after a few days. A rule on the operations alone doesn't help: an op of O that has seen the offer and not the `Accept` would be a lever for an owner of before.
5. **A `Leave` beside one's own `Accept` is lost** (`leave_beside_own_accept`).
   - D leaves on D2 while D1 accepts. While D is the owner, 6(a) says D is in.
   - Once D gives the group on, 6(b) takes only what has seen the end of D's reign, so the `Leave` doesn't count, and D, who left, is an admin.
   - It's small, but D's app could write the `Leave` again after the end.

**Not broken, though I tried:**
- An owner of before taking the group back: by an offer dated back, by revoking the device that made the offer, or by a `Leave`.
- Somebody removed, alone or with a helper: a helper's promotion beside an owner's `Remove` is dropped in 6(c).
- Two owner devices that promote and remove at once (H10).
- Three and more reigns, and transfers there and back.
- An open offer accepted by someone removed: it is a takeover, as §6.4 says.
- Two offers to two people: the arrival order decides, as §6.6 says.

## 6. Against `reigns.py`

`draft2_compare.py` turns their operations into mine and back. The arrival order follows their `seen`. It compares the owner, who is in with which role, who is muted, and the two policies (`reigns.py` has no profile or timer).

| what | compared | different |
|---|---|---|
| their 32 cases | 31, and the one with a limit separately (below) | 0 |
| their random histories `rnd(s, 9)`, s = 0 to 1 999 | 2 000 | 0 |
| my random histories (seed 5), translated | 8 000 | 0 |
| my cases, translated (`SetProfile` as a harmless `send`), with their limit where mine has one | 33 runs | **1** |

Their case with a limit (eight `Add`s at one depth, room for 6) keeps 6 in both, but not the same 6. The tie is broken by the hash, and the two models' stand-ins for the hash differ, so that difference says nothing about the text.

To check that the comparison can find a difference at all, I ran my side under other readings: `above=next` gave 1 difference, `drop_l1=any` gave 107.

**The one difference: 6(g), somebody in without a remaining `Add` or promotion** (`full_old_owner_member`, limit 3).
- O gave the group to D, D demoted O, and D added N. In are D, M, N and O: four, so one must go.
- `reigns.py` ranks O by `(0, 0)`, before everybody, so O stays and N goes. Mine ranks O last, so O goes.
- **The text supports neither:** "by the smallest (depth, hash) of the remaining `Add`s and promotions of each" has nothing for O.
- I'd take `reigns.py`'s choice: an owner of before has been in the longest. The text should say so.

Everywhere else the two programs agree, including on every point of §4 where I took the reading that `reigns.py` takes.

## 7. The fifth draft (a7652e39)

No new model: `draft2.py` has the fifth draft's rule 1, 5(c), settled, counts and 6(g) as `rules="v5"`, now the default. The second draft's rules stay as `rules="v2"`.

**Rule 1 as I read it:**
- An `Accept` is *good* if its offer is by the reign's owner and has seen a start of the reign, before any pruning. An offer or `Accept` that has seen a revocation of its own device has no effect.
- The first good one that came says who is next. The starts are all good ones by that account; for an offer to oneself, the first one and others of its offer.
- When that reign ends, its starts are pruned to those that one of its ending offers has seen. A reign's *ending offers* are the offers of the next reign's starts as they are left after the pruning (`ending="left"`).

**Cases:** 26, all pass.
- The three breaks that the draft cures now assert the cure under v5 and the break under v2: the revoked device's offer, two offers to one account, and 6(g) with an `Add` dated back.
- New, `v5_second_offer_dated_back`: O and D, both owners of before, slip in a second offer to D, dated back, that has seen a removal O made too late. Pruned, so nothing changes. If every start's offer counted as an ending offer (`ending="all"`), the removal would stand. The text should say that the ending offers are those of the starts *that are left*.
- New, `v5_pruned_honest_start`, the honest cost of pruning: O1 and O2 both offer the group to D, and D1 and D2 accept. D2, not having heard of D1's `Accept`, removes Y as the owner. Then D1 gives the group on before it has heard of D2. While D is the owner Y is out. When D's reign ends, D2's start is pruned, its `Remove` becomes a member's and is void, and Y is back. What O did that only O2's offer had seen is undone at that moment too.

**Random search** (`draft2_explore.py 300 21`, v5): 118 046 histories, of which 5 850 have three or more reigns, 81 587 an open offer and 5 503 two accepted offers in one reign.
- Not exactly one end state: 0. The walk differs: 0. A void operation taken away changes something: 0.
- Another arrival order changes the state 995 times, each time with other owners. **With the same owners, never**: break 2 is cured.
- An owner of before never becomes the owner again. The 7 changes by owners of before are owners who had left, taking back what they had done as admins.

**Against `reigns.py` of a7652e39:** the same state over:
- all 41 of its cases (the three with a limit included);
- 1 000 of its random histories;
- 4 000 of mine;
- the 36 runs of my cases.

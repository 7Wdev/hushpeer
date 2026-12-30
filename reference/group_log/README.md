# A model of the group log's rules (M5b, brief point 8)

This is a model in Python of the rules of the group membership log, built from the text alone. `draft.py` and its two companions model the first spec draft instead, from its §6.1 to §6.7 alone; the findings on the draft are in `docs/reports/M5b-draft-log-rules.md`. The rest of this README is about the old text, which is built from:
- HLD §10.1, §10.2, §10.4 and §10.5;
- `docs/ALGORITHMS.md` §13;
- `docs/briefs/M5b-groups.md`.

All of these are as they stand on `main` at a9c430e2. No code under `crates/` was read.

Its purpose is to find where the text allows two different programs. The findings are in `docs/reports/M5b-log-rules.md`.

The model has no cryptography:
- Signatures are a stand-in: an operation's author is taken as given.
- The operation hash is BLAKE2b over a text form. It's also a stand-in; only the order it gives matters here.
- The model needs nothing beyond the Python standard library.

## Files

| File | What it is |
|---|---|
| `model.py` | Operations, the order of step 2, roles (§10.4's table), status resolution, the state, the secret holders, and message cut-offs. |
| `cases.py` | The shortest history for each open spot. Each case asserts what each reading gives, so the run also serves as the model's test. |
| `explore.py` | Random histories with partitions, rogue devices and random arrival orders. It checks the readings against each other and against invariants, and shrinks the first example of each kind. |
| `draft.py` | The rules of the first spec draft, `docs/spec/M5b-groups.md` §6.3 on `claude/m5b-draft` at 6018dad6: the walk by rank, the table of step 4, the restart of step 5 and the effects of step 6. The choices the draft leaves open are `DReadings`. |
| `draft_cases.py` | The shortest history for each open spot of the draft (16 cases). |
| `walk.py`, `walk_cases.py`, `walk_explore.py` | Orch's first proposal (a walk with a list of void ones). Kept as a record: its rule 2 is wrong in principle (`docs/reports/M5b-levels.md`). |
| `levels.py`, `levels_cases.py` (21), `levels_explore.py` | Orch's second proposal (levels, then each target by itself), solved as equations, with the fixes as `LReadings`. Since 2026-12-30 every solution is checked again on the full assignment (H9 found one that wasn't one). |
| `draft_explore.py` | Random histories against the draft: forks from an early point, two devices for each account, late operations from devices that lost a right, transfers with `Seen` and `Accept`. |
| `levels_h.py` | H1 to H10 of the second draft's §6.4, run against `levels.py` (`decided_out`). |
| `draft2.py` | The second spec draft's §6.3 (`claude/m5b-draft` at 222cfc98): reigns, then levels, solved as equations, and the walk of its "order of work". The choices the text leaves open are `Readings`. |
| `draft2_cases.py` (26) | H1 to H10 and the withdrawal, as §6.4 says; then one case for each finding of `docs/reports/M5b-draft2-log-rules.md`. |
| `draft2_explore.py` | Random histories with many offers, open offers and three and more reigns: one end state, the walk, late operations, void ones taken away, the other readings, other arrival orders. |
| `draft2_compare.py` | `draft2.py` against the draft author's `reigns.py` (given by its path) over their cases, their random histories and mine. |

```
python draft2_cases.py       # the second and fifth drafts: 26 cases
python draft2_explore.py 420 11
python draft2_compare.py <path of reigns.py> 2000 8000 5
python draft_cases.py        # the draft: 16 cases
python draft_explore.py 150 2
python cases.py              # the old text: 29 cases; prints each history and its results
python cases.py <name>       # one case
python explore.py 180 2      # 180 s of random histories, seed 2
```

## How the rules are read

**Order (§13 step 2).** `depth` is 1 for the genesis and `1 + max(depth of predecessors)` otherwise. The order takes `(depth, hash)` from the smallest. Predecessors always have a smaller depth, so this is simply the sort by `(depth, hash)`. Two operations are compared by their own depth and hash only.

**Steps 3 and 4 as equations.** Every operation gets one status, applied or rejected:

```
applied(o) = permitted(o, pred_state(o)) and not any(applied(r) for r in voiders(o))
```

- **Voiders.** `voiders(o)` are the concurrent operations that would void `o` (step 4): an act against `o`'s author (remove, demote or mute), or a `Remove(X)` against an `Add(X)`. Step 4 counts only a voider that is *applied*. That voider may come later in the order, so step 3 can't be done in a single pass, and the equations have to be solved as a whole.
- **Counting solutions.** `Resolver.solutions()` lists every solution. One solution is what members need. Two solutions mean the text allows two programs. None means it allows no program at all.

**The state.** The state is the applied operations folded in the order of step 2.

**Readings.** Where the text is silent or contradicts itself, the choice is a field of `Readings` in `model.py`:
- `TEXT` takes the text literally, with the plainest reading where it is silent.
- `PROPOSED` is the report's proposal.
- `explore.py` also flips each field of `TEXT` by itself (`SWITCHES`).

**Messages.** `visible()` judges a group message from the final state, the mute and read-only gaps it records, and the chosen form of cut-off.

## Not modelled

- Signatures, manifests and device revocation. Against which manifest version a signature is checked is a point in the report, worked out by reasoning, not by the model.
- Sender keys and their 7-day or 1000-message rotation. Only the `group_secret` epochs are modelled, as "who holds the secret in force".
- Checkpoints (rule 5). The literal-rule-5 replayer recomputes from the start, which is more generous than from a checkpoint.
- `CreateLink`, `RevokeLink` and the link `Add`s (M5b-2), the 250-member cap beyond a count check, mailboxes, and how operations travel between members.

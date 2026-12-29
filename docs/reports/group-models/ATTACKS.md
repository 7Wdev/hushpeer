# orch's attacks on the first draft of M5b's spec (6018dad6)

Issue #1, 8198191634. Each runs by itself, in this folder, on the draft's own models.

| File | What it shows |
|---|---|
| `attack_undo.py` | a `Leave`, or the revocation of an own device, dated back, undoes all that an admin did: whoever was removed is a member again |
| `log_cure.py`, `cure_cut.py` | the proposed cure: one's own `Leave` never takes back a `Remove` or `Mute`; the owner's `cut` voids what comes late. `log_cure.py` is `log_rules.py` with five lines changed |
| `attack_votes.py` | an owner of before wins the vote of `Seen` with made-up members |
| `attack_timing.py` | a relay that serves two members sees by the time that they share a group |
| `beliefs.py` | way (e)'s time when more devices are off than believed |

*Not tried:* the attack on the addresses (points 1 of the review) and `Checkpoint` (point 6) are by reading. The cure of point 5 is an idea.

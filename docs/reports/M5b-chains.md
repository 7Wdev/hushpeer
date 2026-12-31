# M5b, piece 4: sender keys

2026-12-31, Cloud helper (groups, passing on). Code: `crates/hp-group/src/chain.rs` and `chain/`, on `claude/m5b-chains` from `claude/m5b` 0c417f70, and `seal_message` and `open_message` in `hp-crypto`'s `group.rs`. It builds `docs/spec/M5b-groups.md` §5.2 and the last point of §5.3, and layouts §2.2. Nothing calls it yet.

## What it is

- **`Own`, this device's chain.** `members` with each state of the log, `ready` before a message (makes a new chain if one is due), `owed` and `give` (who lacks a key, and the `SenderKey`s for one device), then `write` or `control`. It holds the counter of messages, too, since that goes on over all chains.
- **`Theirs`, the others' chains.** `learn` takes a `SenderKey` that came in a session, `open` an envelope, `fits` says whether one that is held could open now.
- **No clock, network or session.** The engine stores `Own::save` *before* an envelope leaves, and a writer's row from `Theirs::save` together with the content. An older state of `Own` would seal a second message with a key that was used.

## Rules, and where they are tried

| | |
|---|---|
| A forged envelope changes nothing | Its key, number and hint stay as they were, also for a number that was passed over. The saved state is compared byte by byte, and the real envelope opens afterwards |
| A copied hint key takes nothing | All chains that fit a hint are tried. A member that tells the writer's whole chain as its own gets nothing of it: the writer's account is in what is sealed and signed |
| Who reads what | 30 random histories in release, 3 in debug: people come and go, keys and envelopes are late and mixed up. Each message opens for those who were members when it was written, and for nobody else |
| When a new chain comes | Somebody is out who has the old one: at once. After a `Leave` alone once an hour. After 7 days or 1 000 envelopes, also when the clock went back. Never because somebody came |
| A newcomer | Reads from the place where the chain was when the writer learned of the `Add`, whenever it asks |
| A restart after any step | Everything goes on as before, and no hint, so no key, comes twice |
| The layouts | The reference's envelope (`m5b-layouts.txt`, row 2.2) comes out the same: hint, `E` over all of it but the arc, next chain key |

*26 rules were broken on purpose.* The tests caught 23. One was no rule but a shortcut, one lacked a test, and **one was a fault:** whoever had left and was back within the hour didn't count as having the old chain. Removed then, before it had asked for a key, it could have read on for up to an hour. Both are cured and have tests.

## Read into the spec, for orch and the groups helper

1. **A new chain is kept as it was at its start for each member that hasn't had it yet,** not only for newcomers. So whoever sets up its session days later reads all of it. *Price:* the writer keeps the first key of a chain until everybody has asked, at most 37 days (7 that it is used and 30 that envelopes are kept). Whoever takes the writer's phone in that time can read what that phone wrote, which it mostly shows anyway. The other way, those who come late miss what was written before.
2. **16 chains for each writer,** the present one among them, at the writer's and at each reader's. The writer drops the oldest. Else a member that is added and removed every hour would have all writers keep some 900.
3. **The 1 000 kept keys hold for each writer,** over all its chains. For the whole group, one writer that jumps ahead could push out what others wrote.
4. **64 hints ahead of each chain are kept ready.** What is further ahead is found by a search through all chains, since somebody was off or lost many. Of those that find nothing there are 10 in 10 min: every piece of rubbish would start one.
5. **What no chain opens is "unknown", never "forged",** although a hint may fit. It can be the next chain of somebody who copied nothing, so it goes under `GROUP_BLIND`.
6. **The same generation can come again with another signing key:** a device that left and came back with a new store counts from 1. Both chains are read then. The same signing key with other keys is refused.
7. **`grp_chain`: one row for each writer** with all its chains, not one for each generation. 96 B and up for each chain, 68 B for each kept key.

## What it costs

This server, one core; a phone from 2018 takes a few times as long.

| | |
|---|---|
| Seal one envelope | 0.05 ms |
| Open one | 0.06 ms |
| Take in 498 chains | 13 ms |
| Open one after a gap of 400 numbers, with a search through 498 chains | 112 ms |
| A piece of rubbish that starts a search | 111 ms, at most 10 in 10 min |
| A writer's row with 399 kept keys | 27 kB |

## Not in it

- **Who may have a key:** `give` asks for membership alone. Whether there is a session, and the 30 setups a day, are piece 6's and the engine's.
- **Heads and what is missing** (§5.5), the parts of a message put together, `GROUP_BLIND`: piece 8.
- *Not run:* Windows, a phone, fuzzing of the two saved states (each cut, one byte more and too large a count are tried by test).

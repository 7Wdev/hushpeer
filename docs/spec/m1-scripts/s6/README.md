# Scripts for M1b §6.4 and §6.6 (what is held)

Five scripts in the format of M1b §13, written with `gen.py` (Cloud helper, 2026-12-24; orch, issue #1, 8005749734 and 8006059138). A run gives one transcript.

They use lines that the other scripts don't have:

- `<t_ms> deliver <ref> <D_to> via account <hex32>`: a bound link of that account brings the envelope (§6.4). `via link <u64>`: another link does. Without `via`, as in every other script, nobody knows who brought it.
- `<t_ms> deliver_changed <ref> <D_to> byte <n> xor <hex2>`: envelope `<ref>` with byte `<n>` (0-based) changed by an exclusive or. The records name `<ref>`.
- `<t_ms> pieces <D_to> object <hex16> count <n> pieces <which> [...]`: fragments of a made-up setup, one after the other. M1b §13.2 says what is in them. Each writes `<line> <D> RECV <object_id>:<index> <result>`.
- `<t_ms> pending <D>`: writes `<line> <D> PENDING <count>`, then ` <object_id>:<fragments held>` for each pending object, ascending by `object_id`, then type, then bringer.

| Script | What it shows |
|---|---|
| `pending_draw` | which pending object goes, 15 times and more: a full share, all 64 taken, a contact's objects that stay; a setup that gets through; what the device draws after that |
| `pending_owner` | whose an object is: a contact that brings most, a link that brings more, a full share, a tie, what nobody is known to have brought |
| `pending_accounts` | the 48 places of accounts, whose object goes for a new one, no takeover beyond them, a stranger's setup beside them, a draw with one candidate |
| `pending_ends` | 72 h without a new fragment, 144 h after the first; an envelope before its setup that is unseen after 72 h |
| `made_up_chunks` | five made-up chunks for one index before the real one, with and without the pointer, another index, another count; the ends of chunks and of a pointer |

`transcripts.sha256` holds the sums that both implementations have made on their own and that were equal: `made_up_chunks` (issue #1, 8015891808), and since 2026-12-24 `pending_draw` with the new rules, `pending_owner`, `pending_accounts` and `pending_ends` (8022243490 and 8022362376).

**With the cover (2026-12-24)** the scripts were written anew for the envelope of 400 B: `count` is at most 33, and the byte numbers of `made_up_chunks` are those of the new layout. Every made-up object here begins with its fragment 0, so it is checked from the start; what comes before a fragment 0 is in `s8`. The sums above are of the layout before, and go once both sides have the new ones.

# Scripts for M1b §6.4 and §6.6 (what is held)

Two scripts in the format of M1b §13, written with `gen.py` (Cloud helper, 2026-12-24; orch, issue #1, 8005749734 and 8006059138). A run gives one transcript.

They use lines that the other scripts don't have:

- `<t_ms> deliver <ref> <D_to> via account <hex32>`: a bound link of that account brings the envelope (§6.4). `via link <u64>`: another link does. Without `via`, as in every other script, nobody knows who brought it.
- `<t_ms> deliver_changed <ref> <D_to> byte <n> xor <hex2>`: envelope `<ref>` with byte `<n>` (0-based) changed by an exclusive or. The records name `<ref>`.
- `<t_ms> pieces <D_to> object <hex16> count <n> pieces <k> [via ...]`: the fragments 0 to `k - 1` of a made-up object, one after the other: `obj` 0x01, that `object_id`, that `count`, `total_len` = `count` x 393, the data all zero. Each writes `<line> <D> RECV <object_id>:<index> <result>`.
- `<t_ms> pending <D>`: writes `<line> <D> PENDING <count>`, then ` <object_id>:<fragments here>` for each pending object, ascending by `object_id`.

| Script | What it shows |
|---|---|
| `pending_draw` | which pending object goes, 15 times and more: a full share, all 64 taken, a contact's objects that stay; a setup that gets through; what the device draws after that |
| `made_up_chunks` | five made-up chunks for one index before the real one, with and without the pointer, another index, another count; the ends of chunks and of a pointer |

`transcripts.sha256` follows when both implementations have made the sums on their own and they are equal.

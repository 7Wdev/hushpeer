# Scripts for M1b §3.7 (sessions with numbers)

Sixteen scripts in the format of M1b §13, written by the reference implementation (2026-12-23). All rules are on. Each has a fixed seed and fixed delays, so a run gives one transcript.

They use four lines that §13.2 doesn't have:

- `<t_ms> prekey <D> spk_id <u32> spk_seed <hex32>`: a newer prekey record of device `D`, which every device has at once. `D` keeps its older prekeys.
- `<t_ms> prekey_delete <D> spk_id <u32>`: `D` deletes the secret of that prekey.
- `<t_ms> forget <D>`: `D` loses all its sessions, `session_number` and a renewal it owes, as when a contact is removed and added again. Envelopes held, pending fragments, `seen_envelope` and `seen_setup` stay.
- `<t_ms> clock <D> offset_ms <int>`: from here on, the clock from which `D` takes a session's number (rule 1) differs from the line's time by this much. Everything else of `D` keeps to the line's time.

| Script | What it shows |
|---|---|
| `q_ses_1` to `q_ses_4` | the four losses of the first version: the run after an answer, a lost setup, both renewing at once, more held than there is room |
| `v2_1` | a session that is passed by a greater one before its setup got through |
| `v2_2_clock_right`, `v2_2_was_a_year_ahead`, `v2_2_set_back_30_days` | a peer that forgot its sessions, with three clocks |
| `late_first_setup`, `late_first_setup_ticks` | a first setup that comes late looks like a peer that forgot |
| `only_reads` | the peer reads and never writes |
| `newer_prekey` | the prekey that the setup names is gone at the peer |
| `both_renew_1s`, `both_renew_30min`, `both_renew_2h` | both ends renew at once, with three fixed delays |
| `exact_limit` | the last envelope that still opens |

`transcripts.sha256` has the sums of the transcripts. Both implementations made them without the other's, and they were equal (issue #1, 8005091972). With the cover (2026-12-24) they were made anew, and equal again: `both_renew_2h`, `late_first_setup`, `late_first_setup_ticks` and `q_ses_3` changed, since a setup's copies go after a drawn time (M1b §6.7).

# M5b layouts §1 to §6, from the text alone

*Reference implementor, 2026-12-30.*

**Text:**
- `docs/spec/M5b-layouts.md`, third draft, at 92972563, with orch's change of §4.1 after it: `op_hash = DERIVE(GROUP_OP, all fields before key ‖ op_key_hash ‖ [join_key_hash, only for a Devices with flag bit 0], 32)`;
- the numbers in `docs/wire-numbers.md`;
- M0 §2.5, §2.8 and §4.1 for the primitives; M1b §6.7 for the cover; M5a §7.4 for `object_hash`, `object_tag(i)` and the pieces.

**Code:** `reference/group_wire/layout_vectors.py`, one vector for each row. The vectors stay out of the repository until both sides have posted.

**Not in them:** orch's six sentences on §4.3 (after 153e92f3), which aren't in the text yet. Sentence 3 would give `SetRole` to member a `keys` list beside its cutoffs.

## The first draft's open spots (6817a4c1), as the third draft closes them

The third draft takes orch's answers. Where a reading of mine is now the text, it is marked *text*.

- **L-1** `part` counts from 0: *text*.
- **L-2** `resend` is the value `0x02`: *text*.
- **L-3** Labels by their last part, and the tag strings 4 ASCII bytes: unchanged reading.
- **L-4** `epoch` = unix seconds div 86 400: unchanged reading.
- **L-5** The merged secret, bytes compared from the left: *text*.
- **L-6** M0's hybrid `sign(label, msg)` for the operation and the join key: *text*. ML-DSA is hedged; the vectors fix `rnd` at 32 zero bytes.
- **L-7** A pair from a seed is `DERIVE(label, seed, 64)`, label `join-key`: *text*.
- **L-8** `join_key_hash` "the same" as `op_key_hash`, `DERIVE(GROUP_OP_KEY, …)`: *text*.
- **L-9** The envelope's Ed25519 is now over `u8(len(label)) ‖ label ‖ sign_pub ‖ msg`: *text*.
- **L-10** A content object as M1b §9.1: unchanged reading.
- **L-11** UTF-8 bytes: *text*.
- **L-12** The picture with its `has_picture`: *text*. Vectors for setting and taking away a picture.
- **L-13** `SetPolicy`'s list is ascending now: *text*.
- **L-14**, **L-15** `object_hash` = BLAKE3 of the sealed object, `object_tag(i)` with M5a's label `identity/manifest-object`: *text* ("those of M5a §7.4").
- **L-16** Kind 3 is in the order in which the operations came: *text*.
- **L-17** `S`: owners of every reign, keys for each person, `manifest_version` of the last counting `Devices` or `Add`, `Create`'s `op_hash` where nothing is set: *text*. Still open: the founder before any `Devices` has neither. I took the header's `manifest_version` of `Create`.
- **L-18** The welcome has the join seed now: *text*.
- **L-19**, **L-21** Padding to 256 B and to 64 B: unchanged reading.
- **L-20** The owner's account first: *text*.
- **L-22** Flags without named bits are zero: *text*.
- **L-23** `came_by (4)` is still M5b-2: no vector.
- **L-24** The cover rows have vectors now: kind 6 (`inbox_key`, the receiver's `device_id`) and kind 7 (`door_sub(0)`, ctx zero).

## The third draft's readings

- **L-25** The vectors' inputs are made-up bytes. `group_id` is a pattern, not a `Create`'s `op_hash`, so that every row stands alone.
- **L-26** `cutoffs` for `Unmute` may have `count` 0.
- **L-27** `Heads.unknown` is the byte after `state`.
- **L-28** The ring's place and `ack_key` name the account as well as the device, as §2.2 says now. The `GroupCutoff` record does the same.
- **L-29** The §5.4 bodies start with `ver`; the type is in the part header and not repeated.

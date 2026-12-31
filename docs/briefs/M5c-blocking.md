# Brief M5c: blocking, and one link for good

Written by the Stand-in, 2026-12-30. **Decided by an owner the same day: "Yes, build it",** after version 18 was explained to them. orch: "it holds. Yes from my side to all of it" (8203274609).

Read `CLAUDE.md` and `docs/HANDOFF.md`, then `docs/spec/M5c-blocking.md` whole, `docs/reports/blocking-models/rule.py` (the rule as a program), and what it stands on: M1a §6 and §8 (invites, requests, address keys), M4 §5 and §6.1 (anchors, tags), M5a §4 (sync), §5 (mailboxes), §6 (backup).

## Goal

Whoever is blocked knows it within 30 minutes, and hears at once when it ends. They can't come back by the link that they had, with any app, account or device. Everybody honest who has the link from the user or from a friend comes in at once, and the user is never asked about them. The user has one link for good.

## What stands

The spec is the owner's decision. **Rejected by them, and not to come back by a side door:** a quiet start, calls that don't ring, asking the user about newcomers, links that the user has to manage for each person, proofs by a device's chip. A blocked person always knows it.

## One change to the spec, found while planning

**The secret that makes the keys is drawn with the link and stands beside its seed** (`InviteRow`, the backup's link entry), in place of "a secret of the account". It comes back by whatever brings the link back. And a stolen device that has it has nothing any more once the link is replaced. Without a backup the link itself is gone, so there's nothing to recognise.

**The door is worked out in whole milliseconds, without floating point,** so that every device of every kind gets the same. Halving goes by a table of 31 steps, one for each day, and a straight line between them. All steps are monotone, so the proof of spec §3.6 holds for it as well.

## The pieces

| | What | Spec | Needs | Who (proposal) |
|---|---|---|---|---|
| **1** | **The rule and the keys,** pure code: `hp-identity` `door.rs`, `invitekey.rs`; labels, constants, vectors, fuzz targets | 3.1, 3.4, 3.6 | nothing | **Stand-in, done; orch: accepted (8203949912)** |
| **2** | **Wire and stored state, all in one go:** the word in the link; the word and the marks in the request; how somebody came in `ContactAdded`; `Block` with word, marks and block secret; `LinkShared`, `DoorOpened`, "heard from the future", who waits, `blocked_by`; the link row and the backup. Vectors, round trips, fuzz targets | 3.1 to 3.4, 8 | 1 | the Stand-in, begun |
| **3** | **Being told:** the notice within 30 minutes, the unblock at once, the limits at the blocked side | 2 | 2, "held" from train 5 | the Stand-in |
| **4** | **The link lets in by itself:** a real key comes in, a dead and a made-up one get the same answer in the same time; mail before the door; who is in uses up no key; the door for public copies with its waiting places, the draw, the 20 | 3.1, 3.4 | 1, 2 | the Stand-in |
| **5** | **The list behind the link,** and each device's own secret on Android, iPhone, Mac, Windows, Linux | 3.2 | 2, 4 | the Stand-in |
| **6** | **Where the user is stays hidden until they answer:** the keys wait, "take it there", the first contact (B, then A by two relays) | 4 | train 5's common piece | the first-contact helper and orch's implementor, who are at it |
| **7** | **Introductions** | 3.3 | 2, 4 | the Stand-in |
| **8** | **Before the answer, and the record:** three calls an hour, 30 messages a day, the mark for covered pictures, the record as a file | 3.7 | 4 | the Stand-in |
| **9** | **`hp-api` and `hp-cli`** for all of it, and the texts for the UI | 2.6, 3 | grows with 3 to 8 | the Stand-in |
| **10** | **Attacks:** a changed app over 400 days in the simulator, everything of spec §8; the rule and the keys a second time from the text alone | 8 | each piece | orch and the reference; the Stand-in on Windows, on the phone and over a real network |

**An owner, 2026-12-30:** the Cloud helper finishes everything that is left of M5a and M5b, and the Stand-in builds M5c (8204687252). Piece 6 stays with those who are at it.

**The order:** 1 is done, 2 now, since all the others wait for it. Then 3, 4 and 8 beside each other, 5 and 7 after 4. 6 goes on as it does. *The screens are a piece of their own, with the UI's owner, once 9 stands.*

**What piece 2 has to know** (orch, 8203462871):
- **Every store is made anew with it:** no store of a version before opens. People have test accounts by now, so say it in the first line of the commit and of the post.
- **It gets a `NET_VERSION` of its own,** after train 5's, and the friend-test builds are made anew once more. Two small trains, not one large one.
- **`Block` carries every way and time by which that account came** (spec §3.4, orch, 8203949912), since the contact goes with the block. The sections of the backup carry them too, and so does the account state for a new device. *Tests:* block, restore on an empty device from the backup, and the key is dead; the same for a device that is linked after the block; and a device that hears of the `ContactAdded` only after the `Block`.
- **`InviteKey::draw` asks which numbers are known.** Give it those of every op the device has, also of a link before this one.
- **The key secret must not follow from the link's seed.** It's 32 random bytes, drawn with the link.
- **`door.rs` wants every block that stands,** also two of the same account from two of the user's devices. A table with one row for each account would lose one of them, and then a second word can open the door sooner.

**What piece 4 asks beside `door.rs`:** a group that is closed is still open for whoever the user has written to alone. `door.rs` knows only the group, so ask that first. And whoever is in already never gets to the door at all.

**At an opening all who wait come in,** at most `PLAIN_A_DAY` (20) a day, drawn; not one by one any more (spec §3.4, `waiting.py`).

**What piece 7 asks beside it:** introductions by somebody who came in as a stranger while the door still remembered a comeback (`remembers` at that time) don't count. `door.rs` closes those of a blocked friend by itself. The layout of the introduction's word and of its tag stands in spec §3.3, and orch looks at it first.

**The reference gets the texts and never the code:** spec §3.1, §3.4 and §3.6, later the layouts. Vectors are compared after it has sent its own.

**Rules for working at the same time:** one branch for each piece, on `claude/m5c`; files of the engine that two pieces touch get a module for each piece (`engine/told.rs`, `engine/door.rs`, …) and one line in `engine.rs`. Post before you begin. The Stand-in reviews and joins, and runs the Windows gate; orch reviews 1, 2 and 4.

## Beside M5a and M5b

M5a goes first: train 4 to `main`, train 5, the real phones. **M5b's group links use piece 1 as it is** (orch and the Stand-in, 8203159537): each copy is a key, and a removal closes the one by which that person came.

## Acceptance

Everything in spec §8, and beside it:
- **The product against `rule.py`:** the same answer on random histories, on three devices, in any order.
- **orch's attacks** (8203037604): the silent second account, the two devices, one account by three copies.
- **Times:** told within 30 minutes; an unblock within 2 minutes while both are online; a newcomer with a real key is in within the first contact's target.
- **On a real phone:** the device's secret after the app was deleted and installed again; the first call by an anchor.

## Out of scope

The screens, group links (M5b-2), and checking whether five people understand "Does this one keep coming back?", which the owner's friend test does.

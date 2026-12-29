# Brief M5b: groups (`hp-group`)

Written by orch, 2026-12-29. Nobody had begun on groups before it.

Read `CLAUDE.md` and `docs/HANDOFF.md`, then:
- `HLD.md`: §1.1 (D4 size, D12 blocking, D14 administration, D15 joining, D17 and D20 mailboxes), §5.4 to §5.6, §6.3 to §6.5, §8.1 to §8.4, **§10 whole**, §16 (row M5, its group half), §17 (`GROUP_*`, `SENDER_KEY_*`);
- `docs/ALGORITHMS.md` §13 (the order of the log);
- what is built and what groups stand on: M1b (sessions, content, fragments), M2 (router), M4 §6.1 (anchors, tags, holders), M5a §3 (revocation), §4 (sync), §5 (mailboxes), §6.3 (the push after a restore).

## Goal

Up to 250 people write to each other in one conversation, with several devices each, some of them away for days, without a server. Every member's app comes to the same state from the same operations. Whoever was removed reads nothing that is written after it. No UI: `hp-api` and `hp-cli` are the test surface.

## What stands

HLD §10 with its roles, rules and links is the owners' decision (D4, D14, D15) and isn't reopened. No history for newcomers, no automatic successor of an owner. The content types of the 1:1 chat (text, reply, edit, reaction, delete, receipts, timers) are used again, not made anew.

## What HLD §10 leaves open, or what doesn't fit what we have built since

The spec answers each of these, with numbers. *The numbers are calculated from the constants on `main` 35b3d84a; nothing was run.*

1. **How a group message reaches 250 people over the internet. This comes first; it can change the rest.** §10.2 says "one bundle regardless of group size". That holds on a mesh, where a bundle goes round. Over the internet a sender looks a tag up and hands the bundle to **the first address that answers** (M4 §6.1, *Senders*). For one recipient that's right. For a group it reaches the members at that one relay, and nobody else. Ways to compare:
   - (a) the sender goes to the anchors of all members: up to 750 relays for each message, too much for a phone;
   - (b) an anchor passes it on to all relays it finds for the tag. One lookup needn't find all of them;
   - (c) members register at the same few relays, chosen from the group's key and the day. Cheap, but such a relay sees how large the group is, and its members' addresses;
   - (d) members pass it on along the links and anchors they have.
   Measured in `hp-sim` for 5, 30 and 250 members, a third of them online: time until 95 % of those online have it, bytes at the sender and at each relay, and **what each relay learns**. A proposal goes to the owners before the rest is fixed.
2. **Tags at an anchor.** A device needs 13 to 14 of its 64 places (`ANCHOR_CLIENT_TAGS_MAX`) without groups. A group takes 4 (today and the three days before). **With 13 groups the places are full.** A mailbox has its owners' group tags beside its own, within `LISTEN_TAGS_MAX`.
3. **What a shared tag gives away.** All members of a group listen for the same tag. So an anchor with two members as clients, and a mailbox that serves two, see that the two share a group. §10.3 names only neighbours who test a filter. What can be done about it, or does it stand as a limit?
4. **A device never goes to whoever says they hold something under a group's tag.** Every member knows it, and whoever was removed knows the old one. M4 §6.1 since `claude/review-collect`: only the tags of the own standing set are asked for. The same for presence, knocks and punches: **a member who isn't a contact never gets an address of the user's,** and nor does a blocked member. A test lists every place that opens a link.
5. **The size of joining.** An account with two devices is 33.5 KB of manifest and prekeys. **For 250 accounts that's 8.4 MB for each newcomer,** and the log with an `Add` for each member another 0.9 MB. An anchor holds 256 KB for a client. To look at: one `Add` for many, a checkpoint signed by an admin in place of the whole log (and what a lying admin can do with it), manifests fetched only from those who write.
6. **Sessions.** Between 250 accounts with two devices each: 498 for a device, 9.1 KB for each setup, 2.3 MB of setups that one device sends, and 1.1 GB in the whole group. So they are made when they are needed, and the spec says when: at one's own first message, to everybody? How long does a first message in a group of 250 take?
7. **`RotateSecret`** stands in no row of the table in §10.4. Who may do it? A member who revokes a device of their own is no admin. What happens with two at the same moment, and with somebody who was away for 40 days, longer than a mailbox holds?
8. **The rules for operations at the same moment** (§10.1, ALGORITHMS §13): exact enough that two people write the same program from them. What if the removing operation is void itself, or `A` removes `B` while `B` removes `C`? A removed member with a changed app who writes operations with old predecessors, or sends different ones to different members. Two transfers of ownership from two devices of the owner.
9. **Cut-offs** (§10.4) count by member. A member has up to 8 devices, each with its own chain, and chains change every 7 days. So a cut-off names device, chain and counter, and what's true for a device that is linked after it?
10. **Group bundles aren't acknowledged** (HLD §8.4). So carriers and mailboxes keep them until they expire. What does a lively group cost a mailbox (100 MB for an owner)? What stops one member from filling the mailboxes of the other 249? How does a device notice that something is missing, and whom does it ask?
11. **A device that comes back:** a linked one, a restored one, a leave, a revocation. After the 24 words the backup brings the group's id and secret. Where do log, manifests and sender keys come from? How do members who aren't contacts learn the new device? Room in the backup: with 1,250 contacts it is full.
12. **Blocking** is being designed on `claude/blocking-draft`, by 7Wdev. Groups leave its door open: a blocked member's messages are hidden on the user's devices, and nobody in the group learns of the block. What a new account of a blocked person can do through a common group is written down there and here alike.
13. **What can be proven to outsiders.** Operations carry the device's signature, so a member can prove to anybody that somebody was in a group, or did something there. In 1:1 chats nobody can. Signatures that only members can check, or a price that the owners know? §10.3 doesn't name it.

## Two halves

- **M5b-1:** create, direct add, write, leave, remove, roles, mute, read-only, transfer, rotation; several devices; mailboxes; restore.
- **M5b-2:** group links with approval (§10.5), after the blocking design is decided, since both change the reusable link.

## Who does what

| | Who |
|---|---|
| **The spec,** `docs/spec/M5b-groups.md`, point 1 first and by itself | the Cloud helpers |
| A model of the log's rules from the text alone, to find where it is ambiguous (point 8) | orch's reference implementor, now |
| Attack and review of the spec | orch, then the Stand-in |
| Approval, and the questions about privacy (1, 3, 13) | an owner |
| Building, tests, the reference and its vectors | shared out after the approval |

No code of the product before the approval. What only measures (`hp-sim`, models) can come at once.

## Order beside M5a

M5a goes first: train 4, M10, the cure for M6, the phones. M5b's spec is written beside it, since it touches no code.

## Acceptance

HLD §16, row M5, the group half, and beside it:
- point 1's target, in a simulated internet and not only on a mesh;
- several devices for each member in every test of roles and restrictions;
- somebody away for 40 days, a restore and a linked device in a group;
- every operation against a changed app: old predecessors, different ones to different members, a counter that goes back;
- no address of the user's to a member who isn't a contact, over a day.

## Out of scope

Group calls (the call milestone), any UI, sharing old messages with newcomers, more than 250 members.

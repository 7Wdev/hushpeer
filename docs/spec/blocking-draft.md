# Blocking: being told, doors, alibi, signs, pestering (draft)

**Status: a draft, 2026-12-27, by the Stand-in. Nothing of it is built, and nothing on `main` depends on it.** To be built after M5a, together with the UI (orch, issue #1, 8106700190).

**Decided by an owner (2026-12-27, issue #1, 8106468065, 8106552250, 8106673282):** a blocked person is told so, and is told when they are unblocked (section 2). The doors are approved "for now". The doors, the alibi, the signs and the pestering question are wanted **as one system that is accurate, safe and convenient.** orch asks for its own owner's word before anything is built.

## 1. What the whole promises

No system can promise to find everybody who comes back. These six it can promise, and each has a test in section 9:

- **G1. The app never blocks, declines or deletes anybody by itself.** Only the user does.
- **G2. A wrong guess costs a delay, never a person.** Whoever waits is counted, can always be looked at, and is let in with one tap.
- **G3. Nobody outside notices.** Whether somebody waits, why, and whether this user has blocked anybody changes nothing that a requester or an onlooker can see. The one exception is the blocked person, once the account is proven.
- **G4. Nothing leaves the user's own devices,** and nothing is used that the app wouldn't have anyway: no content, no device marks, no network addresses, no writing style.
- **G5. Who has never blocked anybody notices nothing:** no question, no waiting.
- **G6. Every step says why** ("came by the same friend as somebody you blocked 5 days ago") and can be undone.

**Order of strength:** a *door* that is closed needs no guess. An *alibi* is a proof. *Signs* are a guess, so they only delay, and any alibi outweighs all of them. *Pestering* is about what somebody does and not who they are, so it needs no identity.

## 2. Being told

### 2.1 The rule

**The blocked person is told, and nobody else.** In a request the account is only a claim (M1a §6.5, §6.9). If "blocked" went to whoever writes a name, a stranger could ask through a list of accounts and learn whom this user has blocked. So nobody hears it who hasn't proven the account.

### 2.2 At a block

In the transaction of M1a §8.5:

1. Draw a **block secret** `s` (32 random bytes). It goes into the `Block` op, so every own device and the backup have it. Where several `Block`s stand, the newest one's counts, as for the rest of the row (M5a §4.3).
2. For each device of the account that has a session, make one notice, `BLOCK_NOTICE { kind = blocked, s }`, as an ordinary own message. Only the device where the user blocked does so, never one that hears it by sync.
3. Those sessions become **closing** instead of being deleted: they take the acknowledgement of the notice and nothing else. What comes in them is dropped and not acknowledged, as after any block. A session and the account's `tag_key` and mailbox keys go when its notice is acknowledged, at the latest after `BLOCK_TOLD_FOR` (30 days). All else goes at once, as today.

So the notice gets there as surely as a message does. *(First written with the sessions deleted and one bundle of 72 h: who was offline for three days would never have heard of it.)*

**When it leaves:** not together with the rotation, or whoever watches the network could tell a block from any other rotation (orch, 8106504888). The rotation goes at once or at the end of the hour (M1a §8.2). The notice goes at a drawn moment 1 to 2 hours after the block. This is no delay on a message: nobody waits for it.
If the user unblocks before it has left, it is deleted and nobody is told anything.

### 2.3 At the blocked side

A notice counts only in a session with a device in that account's current manifest. Then, in one transaction: a row `blocked_by (account_id, s sealed, day)`; the sessions with that account and what waits for it in `outbox` go; the app shows "*Name* has blocked you", and that these messages were not delivered. The row is synced to the other own devices, and so is its end, so an unblock that reaches one of them reaches all.

- **Limits.** The device listens on one more tag for each row, `BLOCKED_BY_LISTEN_MAX` (32) rows for `BLOCKED_BY_LISTEN` (365 days). The first ones stay, so somebody who makes accounts to block people with them pushes no real one out. A row beyond that is shown, only an unblock can't be told. The row ends with an unblock, a new contact with that account, or when the user deletes it.
- It proves nothing to others, and carries no reason, no time and no other device.

### 2.4 At an unblock

The contact and the sessions are gone by then, so only `s` is needed:

- `tag(e) = derive_key(BLOCK_TAG, s ‖ e)[0..8]` for the day `e`, and a key `derive_key(BLOCK_SEAL, s ‖ e)` for one bundle: `kind = unblocked`, and either nothing or the seed of a fresh one-time link. Nobody without `s` can tell it from any other bundle.
- **The user chooses:** "Unblock" or "Unblock and invite again". Without the second, talking again takes a new invite, as today.
- It goes out again once a day, at a drawn time, until it is acknowledged under a second tag from `s`, for at most `BLOCK_TOLD_FOR` (30 days). Then both sides delete `s`.
- A later block draws a new `s`. A block without a secret (an unproven request, a group member without a session) has nobody to tell, and its unblock is silent.

### 2.5 A request in the name of a blocked account

- **One-time link:** it runs as any other claim (M1a §6.9): accepted, acknowledged, held under `P`. The user isn't told that it came. When a manifest **proves** the account, `BLOCK_NOTICE { blocked, s }` goes back in that session, and the session and `P` go. This user's manifest, prekeys and key set are never sent. Without a proof it ends as every claim does. The link is used up, so the app says at that link: "Used by somebody you blocked. Make a new one for *Anna*?"
- **Reusable link:** as today, dropped and counted. No requester gets a reply before the user accepts, so it looks like any request that waits.
- **A block of an unproven request** tells nobody until that account is proven, or a request in a friend's name would get the friend a notice. The app offers to decline first (8094416473).

### 2.6 What the user sees before blocking

"**Block** *Name*? They will be told. / **Make quieter** instead: they won't be told" (section 6). Preset on, where it applies: "Also replace the link they came through. Others who still have it need the new one."

## 3. Doors

A block binds an account, not a person (HLD §5.6), so what is judged is the way in. A door is an own link (`contact.origin_invite`) or a mutual contact who introduced somebody.

- **The link.** A block replaces the reusable link that the person came through. It is asked in the same dialog and preset, since a printed link can't be called back. The old one closes **as an expired link does, not as a revoked one** (M1a §6.8): it takes nothing new, and requests that wait there can still be accepted. A revocation would delete them, and with them innocent people (G2). The new link starts like any new one. Contacts stay.
- **The hallway: one-time links for `DOOR_WATCH` (30 days) after a block.** Today whoever uses one first is let in. In this time they are let in all the same, with the same messages and acknowledgements, so the guest can't see a difference (orch's point in 8106700190: a visible question would show that this user has blocked somebody). Only **on the user's device** the contact waits: what it writes is stored and counted, not shown, until the user has answered "Someone used the link you made for *Anna* and calls themselves *Tom*. Let them in?" "No" removes the contact with a rotation. *Nobody is asked about somebody with an alibi, or met in person* (both scanned, or nearby with the 6 digits).
- **The friend.** If two people whom the same mutual contact introduced are blocked within 90 days, that contact's introductions no longer lift a request into *Known*, until 30 days have passed without another. Counted on the device only, and the contact isn't told.
- **Not taken over:** raising the link's `min_work` with each block. It is in the link's bundle, so everybody with the link could count the blocks by it (orch, 8106700190).

A waiting contact is no candidate for a mailbox, its lists (section 4) don't count, and it is in the state synced to the own devices, so all of them wait or none.

## 4. The alibi

**An account that a mutual contact knew well before the block can't have been made because of it.** That can be proven without asking the contact, and without a new primitive.

- **Lists.** Every contact C sends each of its contacts one list a month, on a drawn day for each: 24 entries of 12 B, shuffled, with the month they are for. An entry is `H(ALIBI, account_id ‖ r ‖ month)`, where `r` (16 random bytes, one for each contact of C, for good) was given to that contact alone. New contacts come first, then the older ones in turn, then random entries. It goes out every month, whatever happened. That is one bundle for each contact and month: with 500 contacts about two and a half minutes of a phone's core in a month, for the postage.
- **Why in turn, and why the month is in it:** somebody who met C late still gets to hold a list with C's older friends, and nobody without `r` can see that an entry is a repeat, that C has a new contact, or how many contacts C has beyond 24.
- **In a request:** up to 48 `r`s, filled up with random ones, in the way of the intro tokens (M1a §7.2) and with the same setting to turn it off.
- **The check** at V: `H(ALIBI, claimed account ‖ r ‖ month of the list)` is in a stored list. 48 against 12 000 lists (500 contacts, two years) are 576 000 hashes, about 0.09 s at 0.15 µs each. **A list counts only if all of these hold:**
  1. V itself had received it at least `ALIBI_AGE` (30 days) before the block, by V's own clock, whatever it says about itself. So nobody can date anything back, C included.
  2. It doesn't come from a blocked account. *(orch's hole: a blocked person is a contact, too, and could list accounts made in advance.)*
  3. V has known its sender for longer than the blocked person, or has verified them in person. So a second or third account of the blocked person, taken in later, vouches for nothing. orch's other way, two different contacts, isn't enough by itself: the model has two such accounts vouch for a third.
  With several blocks in the last `SIGNS_WATCH`, it has to hold for each of them.
- **It is proven only with the account** (the manifest check): an `r` that V passes on is worth nothing under another account.
- **Kept:** the lists by day, on all own devices, as long as the contact stands (3.5 MB for 500 contacts and two years). Not in the backup, which has 512 KiB: after a restore there are no alibis for a while, so people wait more. The own `r`s are in it (16 B for each contact).

**Attacked in a model** (`docs/reports/blocking-models/`):

| Who comes | Cleared? |
|---|---|
| Innocent, an old friend of V knows them; also if V met that friend later than they did | yes |
| Innocent, only a newer friend of V knows them | no: they wait |
| New account, added by a mutual friend after the block, or while the quarrel was on | no |
| Account made in advance and listed by the blocked person (orch's hole), by a second account of theirs, or by two more | no |
| The blocked one's old `r`, somebody else's `r`, random tokens | no |
| **A second account that an honest old friend had added long before** | **yes, and there is no cure** |
| **An account listed by an older account of the same person, which V knows too and hasn't blocked** | **yes, until V blocks that one as well** (by rule 3, not in the model) |

Forging an entry takes about 2^78 hashes against all lists of 500 contacts.

**What it shows:** V learns that the requester and C have known each other at least since a certain month. The tokens of today show that they know each other, not since when. The setting's text has to say so.

## 5. Signs of a comeback

Looked at for `SIGNS_WATCH` (90 days) after a block, on a request or a used one-time link, and only if there is **no alibi**:

1. the same friend introduced them as the blocked person,
2. a name like the blocked one's (the same after UTS 39's skeleton and case folding, or one letter apart),
3. at least two mutual contacts, and at least half of them the blocked one's too,
4. the second request or more since the block that the user has not let in through this door.

**Two or more:** the request waits as a count, without a notification, and says why when the user looks. **One or none:** as any other. It is never dropped, and the requester sees what everybody sees: "waiting for an answer".

- For this the block row keeps, sealed, as long as the block stands: the name, the door and the mutual contacts' ids.
- **Why it doesn't decide.** The best study found, on Wikipedia with everything that people wrote at hand, reaches an AUC of 0.85 for early detection (Niverthi, Verma, Kumar, WWW 2022, arXiv 2202.05257). At an assumed 70 % found and 15 % false alarms, with one in ten requests from somebody blocked, two of three flagged people are innocent.
- **No weights that learn.** A user blocks a few people in a year. That is too little to learn from, and G6 needs a reason that can be said in one line.
- **Measured with made-up circles of friends** (2000 people with about 30 contacts each; `signs.py`): of innocent friends of friends, 1 in 47 shows two signs, and with the alibi 1 in 148 waits. Of blocked people who come back, 72 % wait if they are careless (mostly the same name, back to the same friends), 40 % if they are half careful, and **6 % if they are careful** (a new name, one or two friends).
- **So the signs are an extra, and the doors do the work.** What holds against a careful one too is that for `DOOR_WATCH` nobody gets in without the user's yes who has no alibi and wasn't met in person: a one-time link waits in the hallway, and a reusable one asks as always. In the model 58 % of innocent friends of friends have an alibi, and for the others the user answers one question.

## 6. Pestering, by anybody, contacts too

By counts and times alone. All messages of one hour count as one. The app offers "Make quieter" when somebody has written **ten times in seven days, on three days or more, without an answer, while the user did answer others,** and either

- that is three times what is usual with this person, or
- the user answered at least six in ten of this person's last 60, and now 20 in a week have no answer.

**It never pops up.** It is one line inside that chat, once for a person: "12 messages in 3 days without an answer. Make quieter?" It could be an emergency, so the app does nothing by itself. *Quieter* means no sound, and one summary a day. The person isn't told, and it can be undone at any time.

**Measured with made-up people** (60 contacts, one in five hardly ever answered, busy days, two holidays, 24 users; `pestering.py`):

| Rule | Harmless people offered, per user and year | Three kinds of pesterers found |
|---|---|---|
| ten without an answer | 15.5 | 33 of 36 |
| and the user answers others | 9.7 | 36 of 36 |
| and three times the usual | 2.7 | 24 of 36 (misses the one who always wrote a lot) |
| **as above, or the user mostly answered and stopped** | **2.7** | **36 of 36, after 3 to 4 days** |

With the last condition switched off, the third rule's result comes back, so it is what finds the one who always wrote a lot. These people are made up. The numbers compare the rules, and say little about real users. Since the offer is a line in a chat, a false one costs a glance.

## 7. All of it together: what happens to a request

| | Never blocked anybody | In the 30 or 90 days after a block |
|---|---|---|
| Met in person, both scanned or nearby | in | in |
| Has an alibi | as today | as today |
| One-time link, no alibi | in | in, but waits in the hallway for the user's yes |
| Reusable link, up to one sign | as today: the user decides | the same |
| Reusable link, two signs or more | (no signs looked at) | waits as a count, with the reason |
| The blocked account, proven | | is told "blocked"; the user sees only the used-up link |
| In the blocked account's name, unproven | | like any other claim |

## 8. What it can't do

- A second account that an honest friend had added long before the block, or an older account of the same person that isn't blocked (section 4).
- Somebody who gets a new link under a new name, through a new friend, and whom the user lets in.
- It tells the blocked person at once, who can then start looking for a way in sooner than silence would have let them. The owner decided so, knowing it. "Make quieter" is there for whoever doesn't want that.
- Groups: a blocked member still sees the group (HLD §5.6). What the signs and the notice mean there belongs to M5b.

## 9. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, in their sessions, which take nothing else any more and go once it is acknowledged; sent 1 to 2 hours after the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, under a tag that only the two sides can compute. |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets a pointer to sections 3 to 5.

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one."

**M1a §8.5,** as a step 0: "Draw the block secret and make a notice for each device of the account with a session (section 2.2)." Step 2 becomes: "The sessions with a notice are *closing*; every other session, and every skipped key and prekey record, is deleted." *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "one-time link: goes on as a claim (section 2.5)."

**Constants, for HLD §17, all proposals for the owners:** `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days, `DOOR_WATCH` 30 days, `SIGNS_WATCH` 90 days, `ALIBI_AGE` 30 days, `ALIBI_LIST` 24 entries of 12 B, one a month.

**Wire:** content types for the notice, the list and the `r`; a sync op for `blocked_by`; a second token field in `RequestBody` (768 B, about two bundles more for each request); the secret in the `Block` op; three labels. Each with vectors, a round-trip test and a fuzz target.

**Tests that have to be there:**

- G1, G2: over random requests, blocks and signs, no request or contact ever goes without the user's own command, and all that wait are in the count.
- G3: three runs, with the claimed account blocked, unknown, and a contact, until just before the manifest: the same frames, acknowledgements and tags. Two runs, with and without the hallway: the same until the user answers.
- G3 on the network: a rotation after a block and one after a revocation can't be told apart, but for one more bundle like any other some time later.
- G5: without any block, no question and nothing waits, over the whole of `hp-netsim`.
- Two own devices, one offline: a block on one and an unblock on the other tell exactly once each.
- A stop at every step of a block, a notice and an unblock: told or not told, never half.
- The attacks of section 4, in the real code.

## 10. Open

1. **orch's owner** on telling at all (8106700190, point 1).
2. For orch: is the monthly list (section 4) worth it from the start, or only if the doors turn out not to be enough? orch would build the doors first, and the order here allows that: each section works without the next.
3. For orch: `Reserved` holds and anchors for the unblock's tag, when the blocked person is offline for days.
4. All numbers of sections 5 and 6 are from made-up people. Real ones can't be collected (G4), so the friend test is the place to ask.

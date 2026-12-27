# Blocking: being told, doors, alibi, signs, the phone (draft)

**Status: a draft, 2026-12-27, by the Stand-in. Nothing of it is built, and nothing on `main` depends on it.** To be built after M5a, together with the UI (orch, issue #1, 8106700190).

**Decided by an owner (2026-12-27, issue #1, 8106468065, 8106552250, 8106673282, 8117115837):**
- A blocked person is told so within 30 minutes, always, and is told at once when they are unblocked (section 2).
- There is no "make quieter", so nobody is held off without knowing it. The section on pestering is gone.
- No question for each new person while a block stands. What asks has to be the exception (sections 3 and 5).
- The block stays with the phone, also when the account on it is deleted (section 6).

orch's own owner has the question whether people are told at all.

## 1. What the whole promises

No system can promise to find everybody who comes back. These six it can promise, and each has a test in section 9:

- **G1. The app never blocks, declines or deletes anybody by itself.** Only the user does.
- **G2. A wrong guess costs a delay, never a person.** Whoever waits is counted, can always be looked at, and is let in with one tap.
- **G3. Nobody outside notices.** Whether somebody waits, why, and whether this user has blocked anybody changes nothing that a requester or an onlooker can see. The exceptions are the blocked person, once the account is proven, and an app on that person's own phone (section 6).
- **G4. Nothing leaves the user's own devices,** and nothing is used that the app wouldn't have anyway: no content, no network addresses, no writing style. The one mark of a device is the one of section 6: it goes only to who blocked it, and says nothing anywhere else.
- **G5. Who has never blocked anybody notices nothing,** and who has is asked only when something speaks against a newcomer.
- **G6. Every step says why** ("came by the same friend as somebody you blocked 5 days ago") and can be undone.

**Order of strength:** a *door* that is closed and a *phone* that is known need no guess. An *alibi* is a proof. *Signs* are a guess, so they only delay, and any alibi outweighs all of them.

## 2. Being told

### 2.1 The rule

**The blocked person is told, and nobody else.** In a request the account is only a claim (M1a §6.5, §6.9). If "blocked" went to whoever writes a name, a stranger could ask through a list of accounts and learn whom this user has blocked. So nobody hears it who hasn't proven the account.

### 2.2 At a block

In the transaction of M1a §8.5:

1. Draw a **block secret** `s` (32 random bytes). It goes into the `Block` op, so every own device and the backup have it. Where several `Block`s stand, the newest one's counts, as for the rest of the row (M5a §4.3).
2. For each device of the account that has a session, make one notice, `BLOCK_NOTICE { kind = blocked, s }`, as an ordinary own message. Only the device where the user blocked does so, never one that hears it by sync.
3. **The sessions go at once, as today.** What stays is the finished envelope of each notice and the way to that device (`tag_key`, mailbox keys), in rows of their own, sealed. The envelope is sent again once a day, at a drawn time, each time under the cover of its day (M1b §6.7), so nobody can tie two of them together. It ends with the acknowledgement, at the latest after `BLOCK_TOLD_FOR` (30 days).
4. **The acknowledgement is the bundle's own** (M1b §6.7, M2 §4): the secret comes out of the envelope when B opens it, goes round as the acks of all bundles do, and is another one under each day's tag. V keeps it, sealed, beside the finished envelope, and **listens on nothing for it.**

*(Stand-in, 2026-12-27, in place of an acknowledgement under a tag from `s`. B can compute such a tag. V's interest filter goes to every neighbour, so B would have recognised V's device by it on any Wi-Fi and on any internet link, for up to 30 days, and B alone decides how long, by not acknowledging. That a blocked person can't do this any more is what the key change at a block is for.)*

*(orch, 2026-12-27, in place of sessions that stay "closing": those kept a ratchet alive for 30 days for somebody who has just been blocked, had to try every envelope of theirs, and lost the acknowledgement once V's old tags were no longer heard. Now nothing of the blocked person is opened any more from the moment of the block.)*

*What can be lost:* if B changes its own keys and is then offline for more than 4 days, the notice goes under tags that B no longer hears. V can't learn the new ones. B then finds out by its next request, once the account is proven (2.5).

**When it leaves:** at a drawn moment 5 to 25 minutes after the block (an owner: 30 minutes at most). The key change goes at once, as today, so the blocked person is cut off before they know it. Apart from it, the notice is one bundle like any message (orch, 8106504888: whoever watches the network must not tell a block from any other rotation). If a rotation has just run and the next one waits for `KEY_ROTATION_BATCH`, the notice doesn't wait for it.
If the user unblocks before it has left, it is deleted and nobody is told anything.

### 2.3 At the blocked side

A notice counts only in a session with a device in that account's current manifest. Then, in one transaction: a row `blocked_by (account_id, s sealed, day)`; the sessions with that account and what waits for it in `outbox` go; the app shows "*Name* has blocked you", and that these messages were not delivered. The row is synced to the other own devices, and so is its end, so an unblock that reaches one of them reaches all.

- **B's own keys change as well,** as when a contact is removed: V was one, and could go on recognising B's devices.
- **Limits.** The device asks for an unblock (2.4) for `BLOCKED_BY_LISTEN_MAX` (32) rows, each for `BLOCKED_BY_LISTEN` (365 days). When they are full, the contact who was here for the shortest time makes room. So accounts made to block people with them push out only each other, whether they come first or last *(orch)*. A row beyond that is shown, only an unblock can't be told. The row ends with an unblock, a new contact with that account, or when the user deletes it.
- It proves nothing to others, and carries no reason, no time and no other device.
- **An account with several devices.** The block is on the account, so it holds for all of them from the first moment. Each device with a session has a notice of its own, and the row `blocked_by` goes to the others by sync, so one that was off or had no session hears it from its own. A device that is linked later gets the row with the account. Each of them does what section 6 asks of a phone.

### 2.4 At an unblock

The contact and the sessions are gone by then, so only `s` is needed:

- **Two ways at once, and neither side can recognise the other by a filter** (an owner: at once, not within a week).
  - *A bell.* V puts a small BEP-44 item under a key from `s` and the epoch, as with presence, and parks the object at its own anchors (`CacheBundle`). B's **anchor** asks for the item about once a minute, for B: a new request to an anchor, with at most `BLOCKED_BY_LISTEN_MAX` keys for a client. They look random and change with the epoch. B hears of it within about a minute while it is online, else when it comes back. The directory sees an anchor and not B, and V sees nothing.
  - *In passing.* V also sends the object as an ordinary bundle under the same tag. B doesn't say in its filter that it listens for it, but looks through whatever it carries for others. So it works on a LAN without the internet, too.
  - *Open:* an anchor of B's that is V's own device knows the key, and with it which client is B. V can't choose to be B's anchor, but may be by chance. Idea: the anchor passes the question on to a second one, which sees only the first.
- `tag(w) = derive_key(BLOCK_TAG, s ‖ w)[0..8]` for the week `w`, and a key `derive_key(BLOCK_SEAL, s ‖ w)` for one object: `kind = unblocked`, and either nothing or the seed of a fresh one-time link. Nobody without `s` can tell it from any other bundle.
- **The user chooses:** "Unblock" or "Unblock and invite again". Without the second, talking again takes a new invite, as today.
- **The link has to be that account's** *(Stand-in)*. `s` is on every device of both sides and in the backup, so whoever gets hold of one could say "unblocked" and add a link of their own, and B would take the stranger for V. So B's app takes a link from an unblock only if its inviter **proves** (manifest) to be the account of that row. Otherwise it goes, and the row stays.
- It stays parked for `BLOCK_TOLD_FOR` (30 days), as an unblock has to reach devices that are off for long. Then V deletes `s`; B does once it has it.
- A later block draws a new `s`. A block without a secret (an unproven request, a group member without a session) has nobody to tell, and its unblock is silent.

### 2.5 A request in the name of a blocked account

- **One-time link:** it runs as any other claim (M1a §6.9): accepted, acknowledged, held under `P`. The user isn't told that it came. When a manifest **proves** the account, `BLOCK_NOTICE { blocked, s }` goes back in that session, and the session and `P` go. This user's manifest, prekeys and key set are never sent. Without a proof it ends as every claim does. The link is used up, so the app says at that link: "Used by somebody you blocked. Make a new one for *Anna*?"
- **Reusable link:** as today, dropped and counted. No requester gets a reply before the user accepts, so it looks like any request that waits.
- **A block of an unproven request** tells nobody until that account is proven, or a request in a friend's name would get the friend a notice. The app offers to decline first (8094416473).

### 2.6 What the user sees before blocking

"**Block** *Name*? They will be told." Nothing else: which way in closes, the app decides by itself (section 3).

## 3. Doors

A block binds an account, not a person (HLD §5.6), so what is judged is the way in. A door is an own link (`contact.origin_invite`) or a mutual contact who introduced somebody.

- **One link for each "Share".** Each time the user shares, the app makes a new link by itself. Nobody sees a difference, and the device knows by which way somebody came. **A block closes that way alone; all others go on, and nobody is asked.** The way closes **as an expired link does, not as a revoked one** (M1a §6.8): requests that wait there can still be accepted, or innocent people would go with them (G2).
- **One-time links let in as today,** also while a block stands. *(An owner, 2026-12-27, in place of the hallway, where each newcomer waited for a yes: annoying for the user, and the innocent paid.)* Only somebody with two signs or more and no alibi waits (section 5). That shows on the user's device alone: the guest has the same messages and acknowledgements. The line names the link ("Somebody came by the link you made for *Anna*") and the signs. The name the guest chose shows after a tap, since it is 64 bytes of their own text.
- **A link for many** (printed, on a web page) asks for each request, as it does today, with a block or without.
- **If somebody comes back** and is blocked again, the way they came by closes too, and for 30 days newcomers by the same friend wait for a yes. So who keeps coming back makes their own way narrower, and nobody else's.
- **The friend.** If two people whom the same mutual contact introduced are blocked within 90 days, that contact's introductions no longer lift a request into *Known*, until 30 days have passed without another. Counted on the device only, and the contact isn't told.
- **Not taken over:** raising the link's `min_work` with each block. It is in the link's bundle, so everybody with the link could count the blocks by it (orch, 8106700190).

Somebody who waits is no candidate for a mailbox, their lists (section 4) don't count, and the state is synced to the own devices, so all of them wait or none.

## 4. The alibi

**An account that a mutual contact knew well before the block can't have been made because of it.** That can be proven without asking the contact, and without a new primitive.

- **Lists.** Every contact C sends each of its contacts one list a month, on a drawn day for each: 24 entries of 12 B, shuffled, with the month they are for. An entry is `H(ALIBI, account_id ‖ r_m)` with `r_m = KDF(r, month)`, where `r` (16 random bytes, one for each contact of C, for good) was given to that contact alone. The lists of one month have the same entries for all of C's contacts, in an order drawn for each. New contacts come first, then the older ones in turn, then random entries. It goes out every month, whatever happened. That is one bundle for each contact and month: with 500 contacts about two and a half minutes of a phone's core in a month, for the postage.
- **Why in turn, and why the month is in it:** somebody who met C late still gets to hold a list with C's older friends, and nobody without `r` can see that an entry is a repeat, that C has a new contact, or how many contacts C has beyond 24.
- **In a request:** up to 48 values, one `r_m` for each friend, from the newest month at least five months back in whose list P found itself (P gets C's lists, too), filled up with random ones, in the way of the intro tokens (M1a §7.2) and with the same setting to turn it off.
- **The check** at V: `H(ALIBI, claimed account ‖ r_m)` is in a stored list. 48 against 12 000 lists (500 contacts, two years) are 576 000 hashes, about 0.09 s at 0.15 µs each. **A list counts only if all of these hold:**
  1. V itself had received it at least `ALIBI_AGE` (30 days) before the block, by V's own clock, whatever it says about itself. So nobody can date anything back, C included.
  2. It doesn't come from a blocked account. *(orch's hole: a blocked person is a contact, too, and could list accounts made in advance.)*
  3. V has known its sender for longer than the blocked person, or has verified them in person. So a second or third account of the blocked person, taken in later, vouches for nothing. orch's other way, two different contacts, isn't enough by itself: the model has two such accounts vouch for a third.
  With several blocks in the last `SIGNS_WATCH`, it has to hold for each of them.
- **Not from anybody whom the blocked person brought** *(orch)*: a contact who came by an introduction or a link of the blocked account doesn't vouch until the user has looked at them. At the block the app names them once: "Lea came to you through Tom. Keep her?" That also finds older accounts of the same person.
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

**What it shows** *(orch)*: that the requester and C have known each other for five months or longer, and nothing about the time after. With one `r` for good, V could have looked P up in every later list of C's and seen month by month whether the two still know each other. Who has known a friend for a shorter time has no alibi from that one.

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
- **So the signs are an extra, and the doors and the phone do the work.** In the model 58 % of innocent friends of friends have an alibi.

## 6. The block stays with the phone

*(An owner, 2026-12-27: yes, also when the account is deleted.)* A new account is the easiest way back in, and it is made on the same phone. **The blocked person's own app knows that, so it can stop there, and nobody else has to learn anything.**

- **The device's number `d`** outlives a new installation: on Android the per-app id, on a PC the machine's id, on iOS an entry in the keychain. It never leaves the device.
- **At the notice,** each device of the blocked account makes an entry from `d` and V's account and leaves it for V, sealed under a key from `s`, in the way of 2.4 with the sides changed. **Each device, so each phone and PC of that account is known,** also one that was off (2.3) or is linked later. V takes at most 16 for one account.
- **V puts the entries into its invite bundles,** always the same number of places, filled up with random ones.
- **An app that opens V's link checks the places against its own `d`, by itself.** If one fits, it says "*V* has blocked you" and sends no request. This also holds for a new account and after a new installation. Nothing is kept on the phone for it.
- **At an unblock** V takes the entries out.

**The entry.** Two forms, for orch to choose:
1. `(salt, H(d ‖ V ‖ salt))`, 6 B each, 64 places are 768 B. Two entries of one phone can't be linked. *But* a place stays the same from one bundle to the next, so whoever fetches V's link again and again sees when places change, and by that when V blocks somebody.
2. A pair of points `(aG, a·h·G)` with `h = H(d ‖ V)`: V multiplies both with a new number for each bundle, and an app checks whether `h` times the first is the second. Two bundles then have nothing in common, and nobody sees a change. 64 B each. It needs a group that HLD §4 doesn't name yet, and only its hiding from V and onlookers rests on it.

**Who learns what:** V, which of the accounts it has blocked answered, and nothing about newcomers, not even that one was stopped. The holder of a link, nothing. Another inviter, nothing: the entry holds for V alone.

**What it can't do:** a changed app skips the check. Another phone that never had the account, or one after a factory reset, is a new device. A device that was removed from the account before the block isn't known. Two people who share a phone and a user on it count as one; V can let the other in with a link that skips the check.

## 7. All of it together: what happens to a request

| | Never blocked anybody | While a block stands (signs: for 90 days after it) |
|---|---|---|
| Met in person, both scanned or nearby | in | in |
| One-time link, up to one sign, or an alibi | in | in |
| One-time link, two signs or more, no alibi | (no signs looked at) | waits for the user's yes, with the reason |
| Link for many | as today: the user decides | the same; with two signs or more it waits as a count, with the reason |
| **Any account on a phone or PC of the blocked account** | | stopped by its own app, and told "blocked"; the user sees nothing |
| The blocked account, proven | | is told "blocked"; the user sees only the used-up link |
| In the blocked account's name, unproven | | like any other claim |

## 8. What it can't do

- A second account that an honest friend had added long before the block, or an older account of the same person that isn't blocked (section 4).
- Somebody with another phone, a new name and a new link: they get in, until the user notices and blocks again.
- It tells the blocked person at once, who can then start looking for a way in sooner than silence would have let them. The owner decided so, knowing it.
- Groups: a blocked member still sees the group (HLD §5.6). What the signs and the notice mean there belongs to M5b.

## 9. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, sealed in their sessions before those are deleted; sent within 30 minutes of the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, at once, under a key that only the two sides can compute. Neither side can be recognised by it. The blocked person's own app stops a new account on the same devices. |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets a pointer to sections 3 to 5.

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one."

**M1a §8.5,** as a step 0: "Draw the block secret, make a notice for each device of the account with a session, and keep the finished envelopes with the way to those devices (section 2.2)." Step 2 stays as it is: every session goes. *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "one-time link: goes on as a claim (section 2.5)."

**Constants, for HLD §17, all proposals for the owners:** `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days, `SIGNS_WATCH` 90 days, `ALIBI_AGE` 30 days, `ALIBI_LIST` 24 entries of 12 B, one a month, `BLOCKED_DEVICES` 64 places in an invite bundle.

**Wire:** content types for the notice, the list and the `r`; a sync op for `blocked_by`; a second token field in `RequestBody` (768 B, about two bundles more for each request); the secret in the `Block` op; the places of section 6 in the invite bundle; the question to an anchor for a bell; labels for each. Each with vectors, a round-trip test and a fuzz target.

**Tests that have to be there:**

- G1, G2: over random requests, blocks and signs, no request or contact ever goes without the user's own command, and all that wait are in the count.
- G3: three runs, with the claimed account blocked, unknown, and a contact, until just before the manifest: the same frames, acknowledgements and tags. Two runs, with a guest who waits by the signs and one who doesn't: the same until the user answers.
- G3 on the network: a rotation after a block and one after a revocation can't be told apart, but for one more bundle like any other some time later.
- G5: without any block, no question and nothing waits, over the whole of `hp-netsim`. With a block, a newcomer without two signs is in at once.
- **Several devices:** an account with a phone and a PC, the PC off at the block: both are told, both are in V's bundles, and a new account on either is stopped. The same for a device linked after the block.
- **The phone:** a new account and a new installation on the same phone is stopped, another phone isn't, and V's bundles before and after a block can't be told apart by who holds the link.
- **Time:** the blocked side has the notice within 30 minutes, and the unblock within 2 minutes, while both are online.
- **Recognising** *(Stand-in)*: with everything that B has after a block, no filter, tag or frame of V's devices can be told from a stranger's once V's old tags have ended (4 days), and the same for V and B's devices.
- An unblock with somebody else's link, made with the right `s`: dropped, and the row stays.
- Two own devices, one offline: a block on one and an unblock on the other tell exactly once each.
- A stop at every step of a block, a notice and an unblock: told or not told, never half.
- The attacks of section 4, in the real code.

## 10. Open

1. **orch's owner** on telling at all (8106700190, point 1).
2. For orch: is the monthly list (section 4) worth it from the start, or only if the doors and the phone turn out not to be enough?
3. For orch: the bell of 2.4, and the form of the entry in section 6.
4. All numbers of section 5 are from made-up people. Real ones can't be collected (G4), so the friend test is the place to ask.

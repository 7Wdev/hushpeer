# Blocking: being told, doors, alibi, signs, devices (draft)

**Status: a draft, 2026-12-27, by the Stand-in. Nothing of it is built, and nothing on `main` depends on it.** To be built after M5a, together with the UI (orch, issue #1, 8106700190).

**Decided by an owner (2026-12-27, issue #1, 8106468065, 8106552250, 8106673282, 8117115837):**
- A blocked person is told so within 30 minutes, always, and is told at once when they are unblocked (section 2).
- There is no "make quieter", so nobody is held off without knowing it. The section on pestering is gone.
- No question for each new person while a block stands. What asks has to be the exception (sections 3 and 5).
- The block stays with the phone, also when the account on it is deleted. Later the same day: with **every** device the account was ever on, also one it was taken off before the block, and with new accounts; and what decides must lie with the blocker, since a phone can be reset (section 6).
- The app may use a hardware number that outlives a factory reset (6.1), **for blocking and nothing else.** It never leaves the device.
- Against a new account on a new device, and against a changed app (6.3, 6.4), all four: a random number in the person's own phone backup, the network's memory of how old an account is, introductions by a friend, and the quiet start. **How they are built is still orch's to attack and to change.** The part that writes ages down is to come early, right after M5a, since an age can only be proven from then on.

orch's own owner has the question whether people are told at all.

## 1. What the whole promises

No system can promise to find everybody who comes back. These six it can promise, and each has a test in section 9:

- **G1. The app never blocks, declines or deletes anybody by itself.** Only the user does. A block then holds for the person's account and its devices (section 6), and never touches somebody who is a contact already.
- **G2. A wrong guess costs a delay, never a person.** Whoever waits is counted, can always be looked at, and is let in with one tap. The one exception is a device that changed hands or is shared: who holds it needs a link with "let in anyway" (6.2).
- **G3. Nobody outside notices.** Whether somebody waits, why, and whether this user has blocked anybody changes nothing that a requester or an onlooker can see. The exceptions are the blocked person, once the account is proven, and an app on that person's own phone (section 6).
- **G4. Nothing leaves the user's own devices,** and nothing is used that the app wouldn't have anyway: no content, no network addresses, no writing style. The one mark of a device is the one of section 6. Contacts have it from each other, it holds between those two alone, and it is used only after a block.
- **G5. Who has never blocked anybody notices nothing,** and who has is asked only when something speaks against a newcomer.
- **G6. Every step says why** ("came by the same friend as somebody you blocked 5 days ago") and can be undone.

**Order of strength:** a blocked *account*, a known *device* and a closed *door* need no guess. An *alibi* is a proof. *Signs* are a guess, so they only delay, and any alibi outweighs all of them.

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
- **An account with several devices.** The block is on the account, so it holds for all of them from the first moment. Each device with a session has a notice of its own, and the row `blocked_by` goes to the others by sync, so one that was off or had no session hears it from its own. A device that is linked later gets the row with the account. A device that signs in to the account by the 24 words has it from the backup. So does what section 6 needs.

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
- **If somebody comes back** and is blocked again, the way they came by closes too, and for 30 days newcomers by the same friend wait for a yes. So who keeps coming back makes their own way narrower, and nobody else's. Section 6 has the rest.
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

## 6. Blocking the person: account, devices, way in

*(An owner, 2026-12-27.)* No single mark holds a person. An account can be made anew, a phone reset, a link passed on. So a block is a **record of a person** that lies with the blocker V, on all of V's devices and in V's backup, and grows with every comeback:

| Net | What V holds | Holds against | Certain? |
|---|---|---|---|
| Account | the account ids | the account on **any** device: new, old, reset, signed in years later | yes, by proof |
| Devices | marks of every device the account was ever on | a new account on one of them, also after a new installation or a factory reset | about the device, yes; not about who holds it, and not with a changed app |
| Way in | the links and the friends they came by (section 3) | the same link, the same friend | yes |
| Doubt | name, mutual contacts, tries (section 5), less the alibi (section 4) | who has nothing in common with the above | no: it asks, once |

**Certain things stop by themselves. Doubt asks. Who can't be known starts quietly (6.3).**

**Whose word counts.** The app is open source, so anybody can change theirs. Nothing that a newcomer's app says of itself may therefore speak *for* them. What speaks for somebody comes from V's own store, from a friend's app, or from meeting in person. The marks of 6.1 only ever speak *against*, and a changed app that leaves them out gains no more than being a stranger (6.4).

### 6.1 The marks

- **Numbers.** A device has up to two: one of this *installation* (Android's per-app id, the machine's id on a PC), and one of the *hardware* that outlives a factory reset (Android: the media key id together with the model; PC: the board's id). An iPhone has none that outlives an erase without a server of ours, so it has none here. `D = H(DEVICE_NUMBER, number)`. The number itself leaves the device nowhere.
- **An account remembers the `D`s of every device it was ever on,** at most 16 devices, in its own sealed state, on its own devices and in its backup. So any of them speaks for all, also for one that is lost or was taken off.
- **Contacts give each other marks from the start,** not only at a block, so V doesn't depend on anything that the blocked person does later. For each `D` and contact: an `x` of 12 bits, drawn once and kept (drawn anew each time, two marks of one device would meet sooner or later), `h = H(MARK, D ‖ V ‖ x)` (16 B), and a key `k = derive_key(MARK_TELL, D ‖ V ‖ x)`. Always 32 pairs of `h` and `k`, filled up with random ones, 1 KB, once at the first contact and again when a device comes in. V keeps them sealed beside the contact and does nothing with them. **At a block they go into the record,** but for those of devices that V's own account was ever on, which V finds with its own `D`s: a tablet that the two shared must not stop V's family.
- **V's invite bundles** have 64 places of 8 B: `H(h ‖ r)[0..8]`, with a fresh `r` for each bundle and random ones in the empty places.
- **An app that opens a link tries its own numbers,** those of the device and all that its account remembers: at most 34 `D`s by 4096 values of `x`, about 280 000 hashes, some 50 ms. It needs nobody for that and tells nobody. **If its account is V's contact already, it skips the check.** *(Else a sister on the same phone, a contact for years, would be cut off by opening a link.)* V can't check in the app's place: the numbers are what an app says of itself, so a changed one would lie to V as well.

*Why 12 bits and not a long salt:* a salt would have to stand in the bundle. It would stay the same from bundle to bundle, so whoever fetches V's link again could see V block somebody. Now nothing in two bundles is alike. And two contacts of V's on one phone have the same mark only once in 4096, so V can't tell by the marks that they share it.

### 6.2 When one fits

1. The app says "*V* has blocked you" and asks V for nothing. It never becomes a contact.
2. **The account is told as well:** a row `blocked_by` as in 2.3, synced to its other devices and in its backup. So a new account that touched one known device is stopped on every device it is on from then on.
3. It leaves V the marks of its account's devices, **without its name or account,** sealed under `k`, **as a request through that link:** same size, same way, so nobody on the way sees a difference. V adds them to the record. So the net grows by the devices of the new account, and V learns no new account by it. The link closes as an expired one, and the app says: "Somebody you blocked tried the link you made for *Anna*. Make a new one?"
   - *Not under a tag from `k`:* V would have to listen for it, and who was stopped could compute it and recognise V's phone by it (as in 2.2).
   - *Later marks never push out earlier ones.* The marks from the first contact have their places for good. One answer brings at most 8, and when the 64 are full, only those from answers make room for each other. So a changed app can't wash the real ones out with junk.
4. It hears of an unblock like the first account: `k` stands in for `s` (2.4).

V sees one quiet line in the list of blocked people: "Stopped 2 times since May." **Whoever is stopped wrongly** (a phone that was sold, or is shared, a hardware number that isn't unique) needs one thing from V: a link with "let in anyway", which has no places filled.

### 6.3 A new account on a new device

*(An owner asked for more here, 2026-12-27, asked for something that uses the network, and said yes to steps 1 to 4 the same day.)* Nothing of the account and nothing of the device is known. What is left is what the *person* brings along, how *old* the account is, who *introduces* it, and what a stranger can do at all.

1. **The person's own backup.** At its first start the app puts a random number `c` (32 B) where the phone's own backup keeps it: on an iPhone the synced keychain, on Android a single file in the phone's backup, and only if that is encrypted end to end. It comes back to an erased phone and along to a new one, as long as the person keeps the same Apple or Google account and restores. It counts as a third number in 6.1. An app that finds one takes it and makes none. Two that meet are both kept.
   - It says nothing: it is random, is no key, and stands for no account. Apple or Google can see at most that the app is installed, which their store knows.
   - Android's backup is off for this app today (`allowBackup="false"`), for good reason. It would have to go on for this one file, with a test that lists what a backup holds.
   - A family with one Apple account is one person to it: as with a shared phone, contacts stay contacts, V's own family is left out, and "let in anyway" helps the others.
2. **The network remembers how old an account is.** An account that is clearly older than the quarrel wasn't made because of it. A changed app can claim anything but this, since what others have written down long ago can't be changed afterwards. How it works stands in 6.3.1. Proven older than the block by 30 days or more: no quiet start. Younger: the chat says so, and that is never wrong: "This account can't show that it is older than your block of Tom."
3. **A friend introduces.** C taps "Introduce Ben to V", and C's app tells V in the session that the two have: "account X is coming". X is then let in as usual. It needs no new cryptography, and nobody can forge it who isn't C. If X turns out to be Tom, C's introductions count for nothing for a while (section 3).
4. **A quiet start.** While a block is younger than `SIGNS_WATCH` (90 days), a newcomer for whom nothing speaks (no alibi, no proof of age, not introduced, not met in person) is in at once, without a question, but quietly **until V writes back for the first time**:
   - The first message notifies. Further ones wait in the chat without a sound, 20 at most, text only. Links in them can't be tapped.
   - Calls don't ring and stand in the chat as missed. Pictures and files are not fetched. No invitation to a group gets through.
   - The chat says: "New here. None of your friends has known this account for long," or how old it can't show itself to be.
   - **V's answer is the yes.** There is nothing to tap and nothing to decide. "This is Tom" stands beside the text field.
   - All of it happens on V's device. The newcomer sees what one sees of somebody who hasn't answered yet.
   - *One part has to hold for everybody, always, or it would show that a block stands:* the keys by which V's devices can be **found** go out with V's first answer, not at the acceptance. Until then the newcomer has an address for messages and no more. (For orch: which keys, and what the first messages go by.) So a stranger, changed app or not, can't look where V is.
5. **"This is Tom"**, one tap in that chat: the account, its devices, its backup number and its way in go into the *same* record, and it is told. Unblocking *Tom* ends all of it.
6. **Two signs, no alibi and no proof of age:** waits, with the reason (section 5).
7. **After the second comeback** the app offers to be strict for 30 days: who has no alibi and isn't met in person waits for a yes, and a link can carry a **word** that V says on the phone or in person (HLD §5.3 item 3 has it for links for many). A link that was passed on is worth nothing without it. Offered, never switched on by itself.

So a comeback costs Tom a new phone, a new Apple or Google account, a new account here and a new link, and what he gets is one notification and some lines of text that nobody has to read.

**Looked at and left out:** *a list of blocked people for the whole network, or "blocked by three, warned for all"* (a weapon: a few people could silence anybody, and it shows who blocks whom); *guessing false accounts by the shape of the network of friends* (SybilLimit and its kind need the whole graph to be well connected and find a careful account badly; nobody here may see that graph anyway); *writing style* (too often wrong, section 5, and G4); *the place or the network* (nobody may learn that here); *a phone number or an identity card* (needs a server, and ends anonymity); *friends who report a new account of Tom's to V* (could be a choice of V's one day, as a hint and never as a block, but it makes friends into informers).

#### 6.3.1 The network's memory of time

The idea is old and proven (Haber and Stornetta; Maniatis and Baker, *timeline entanglement*, USENIX Security 2002): whoever holds a fingerprint of a day knows that everything in it existed on that day. Here each device holds its own, so nobody has to be trusted.

- **A fingerprint.** On about 8 drawn days a month an account sends `H(AGE, account_id ‖ nonce)`, 32 B with a new nonce each time, to 3 *collectors*, devices that are mostly on (anchors do it as part of what they give). It says nothing to them.
- **One root for all.** Collectors put what they got into a hash tree, exchange the roots, and put those into one more tree. So each honest root of a day covers nearly everybody. Roots cost postage, and devices pass them on when they meet.
- **Each device keeps 64 of a day's roots, by a lot that only it knows,** with the day on which *it* got them. Nobody can aim at what a device keeps. About 2 KB for such a day, thinned out later.
- **The proof.** V's invite bundle names some of its roots (4 B each) for a few fixed ages, say 1, 6 and 24 months, always and for everybody. P's request brings the hashes from its fingerprint up to one of them, about 700 B, always for the oldest age it can. V needs nothing but its own store to check.
- **What V learns:** that the account is older than 1, 6 or 24 months, not its birthday. (So a quiet start is measured by these steps, and a block that is 90 days old at most needs steps that fit, for orch.)
- **What it can't do:** see through an account that was made long ago and put aside. Whoever wants one has to know it months before a quarrel, use a changed app or another phone (6.1 finds it otherwise), and has it once. An old account that is bought is old.

**Tried** (`age.py`): devices that are on for a tenth or a third of the time, each with habits of its own. How many pairs have a proof after 1, 4 and 8 such days:

| Devices | On | Attacker's roots for each honest one | 1 | 4 | 8 |
|---|---|---|---|---|---|
| 20 | 30 % | none | 85 % | 97 % | **99 %** |
| 2000 | 30 % | none | 85 % | 97 % | **99 %** |
| 2000 | 10 % | none | 47 % | 80 % | **90 %** |
| 2000 | 10 % | 4 | 46 % | 78 % | 88 % |
| 2000 | 10 % | 20 | 25 % | 58 % | 73 % |
| 2000 | 10 % | 100 | 4 % | 15 % | 26 % |

**Flooding makes nobody older.** It only takes the proof from innocent people, who then have the quiet start that they would have had without all this.

**Whom it helps:** if the network doubles in a year, about 20 % of all accounts are younger than a block of 90 days ago (less the 30 days), and with them 8 % have no proof. So the quiet start would meet about 1 in 8 friends of friends in place of 4 in 10 *(a rough estimate: it multiplies two models)*.

**The price:** a new kind of traffic, a request that is about 700 B longer, and a memory that has to begin early: **an account can only prove the time since this was built in.** So the part that writes down fingerprints and roots should come long before the part that uses them.

### 6.4 A changed app

*(An owner: "we have to fix that loophole because the app is open source.")* Whoever changes their app can leave out the marks, skip the check, and claim what they like. This can't be prevented. **It can be made worthless:**

| What a changed app does | What it gets |
|---|---|
| Sends no marks or false ones, ignores "blocked" | is a stranger: a quiet start (6.3), on V's device, where it can't change anything |
| Uses the blocked account | refused by V: the account is proven by its key, not by the app |
| Claims an alibi | none: the lists came from the friends, before the block (section 4) |
| Claims to be older than it is | nothing: V's own roots of that time don't have it (6.3.1) |
| **Claims mutual contacts** | **today it works:** a token shows that somebody holds C's `intro_key`, and Tom has it from C since long ago. So a new account of his can come into *Known*. Cure: while a block stands, a mutual contact that the blocked person had as well lifts nobody into *Known* without an alibi. Better still, for good: C introduces by its own message to V (6.3, step 3), and tokens only sort. |
| Tries often | every try needs a link of its own from V or a friend, and burns it |
| Floods V with false marks | they push no real ones out (6.2) |
| Looks where V is | has nothing to look with before V's first answer (6.3) |

**Proof that an app is genuine.** The security chip of an Android phone or an iPhone can sign that this is the released app, unchanged, on a phone that wasn't tampered with. V's device could check that by itself against Google's or Apple's root certificate, no server needed. Not in this design, as it isn't the lock:
- PCs, builds of one's own and changed systems have no such proof. They would have to be let in as strangers anyway, and so would the changed app.
- There are known ways around it: chip keys that leaked, and requests passed on to an untouched phone.
- It rests on Google's and Apple's word, needs new cryptography for checking (P-256, P-384, RSA, X.509), and the same certificate shown to two contacts can tie two accounts on one phone together. Zero-knowledge proofs cure that, at about 300 KB each, against 5 KB for a request.

What it could add one day is convenience: a stranger with the proof could skip the quiet start.

### 6.5 What was tried against it

`docs/reports/blocking-models/marks.py`: 200 000 made-up lives after a block, with deleted apps, resets, sign-ins, new accounts, new phones and devices that were off, on unchanged apps.

| Who opens a link of V's | Account alone (today) | Marks only from devices that hear of the block | 6.1 and 6.2 | **With the backup number of 6.3** |
|---|---|---|---|---|
| The blocked account, on any device | stopped | stopped | stopped | **stopped** |
| A new account that shares a device with it, Android or PC, also after a reset | in | 40 % | stopped | **stopped** |
| The same, on a device without a hardware number (above all an erased iPhone) | in | 20 % | 33 % | **67 %** |
| New account, new phone, the same Apple or Google account | in | in | in | **51 %** |
| New account, new phone, nothing in common | in | in | in | in, with a quiet start |

"Stopped" in the first two rows is every single one of some 69 000 and 77 000, which is what the rules say and no more: the model finds holes in the rules, not in the code or in the phones. **The percentages rest on guesses:** that 7 of 10 phones bring their backup along, and 1 in 5 is set up with another Apple or Google account.

The model takes it that a hardware number is there and stays. For Android that is what developers of such libraries report, "in most cases", with single reports of numbers that aren't unique. **It has to be measured on real phones first.** Until then a hardware number counts only together with the model, and never one that is empty or known to be shared.

### 6.6 The price, to be known

- **A quiet start also meets innocent people,** for 90 days after a block: in the model 42 % of the friends of friends (no alibi) and everybody whom no friend knows, or about 12 % and 28 % once the network remembers ages (6.3.1). It costs them that a call doesn't ring before V has written back once.
- **Two accounts on one phone can be tied together by somebody whom both know.** V, with a changed app, could put a contact's marks into a link without blocking them, and see by the answer of step 3 that whoever has the link is on the same phone. That person sees "V has blocked you", so it isn't silent, but it is a loss for whoever keeps two names. Cure for step 3, for orch: the app leaves the marks only if its account or device was ever told of a block by V, and otherwise keeps to steps 1, 2 and 4. V then only sees that a link isn't used.
- **App stores** have rules about identifiers that can't be reset. Whether they allow this use has to be read closely before it is built.
- **A hardware number in an app that promises anonymity.** It never leaves the device, and what contacts get can't be compared between them. Still it is the first thing in the app that a user can't shake off by starting anew. An owner has said yes to it (2026-12-27), for blocking alone: no other part of the app may read it, and a test sees to that. Where it is missing, everything else here stands, and a reset phone counts like an erased iPhone.
- **A phone that was sold or lent** stops its next owner at V, and V's alone, until V sends a link with "let in anyway".
- **A backup restored on another phone** brings the account's `D`s with it. That is meant.

## 7. All of it together: what happens to a request

| | Never blocked anybody | While a block stands (signs: for 90 days after it) |
|---|---|---|
| Met in person, both scanned or nearby | in | in |
| One-time link, and an alibi, a proof of age or an introduction | in | in |
| One-time link, none of these, up to one sign | in | in at once, with a quiet start until the user writes back |
| One-time link, two signs or more, none of these | (no signs looked at) | waits for the user's yes, with the reason |
| Link for many | as today: the user decides | the same; with two signs or more it waits as a count, with the reason |
| **Any account that was ever on a device of a stopped one,** also after a reset | | stopped by its app, told "blocked"; the user has a count |
| The blocked account, proven | | is told "blocked"; the user sees only the used-up link |
| In the blocked account's name, unproven | | like any other claim |

## 8. What it can't do

- A second account that an honest friend had added long before the block, or an older account of the same person that isn't blocked (section 4).
- Somebody with a new account, another phone, another Apple or Google account and a new link, or with a changed app: nobody can know them. They can write a few lines until the user says "This is Tom", or for good if the user answers and doesn't notice.
- It tells the blocked person at once, who can then start looking for a way in sooner than silence would have let them. The owner decided so, knowing it.
- Groups: a blocked member still sees the group (HLD §5.6). What the signs and the notice mean there belongs to M5b.

## 9. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, sealed in their sessions before those are deleted; sent within 30 minutes of the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, at once, under a key that only the two sides can compute. Neither side can be recognised by it. A new account on a device that the blocked account was ever on is stopped, too. |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets a pointer to sections 3 to 5.

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one."

**M1a §8.5,** as a step 0: "Draw the block secret, make a notice for each device of the account with a session, and keep the finished envelopes with the way to those devices (section 2.2)." Step 2 stays as it is: every session goes. *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "one-time link: goes on as a claim (section 2.5)."

**Constants, for HLD §17, all proposals for the owners:** `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days, `SIGNS_WATCH` 90 days, `ALIBI_AGE` 30 days, `ALIBI_LIST` 24 entries of 12 B, one a month, `MARKS` 32 for a contact, `MARK_X` 12 bits, `BLOCKED_PLACES` 64 in an invite bundle, `DEVICES_EVER` 16, `QUIET_TEXTS` 20, `AGE_DAYS` 8 a month, `AGE_ROOTS` 64 a day, `AGE_LISTED` 8 for each such day.

**Wire:** content types for the notice, the list and the `r`; a sync op for `blocked_by`; a second token field in `RequestBody` (768 B, about two bundles more for each request); the secret in the `Block` op; the marks between contacts and the places in the invite bundle; the question to an anchor for a bell; labels for each. Each with vectors, a round-trip test and a fuzz target.

**Tests that have to be there:**

- G1, G2: over random requests, blocks and signs, no request or contact ever goes without the user's own command, and all that wait are in the count.
- G3: three runs, with the claimed account blocked, unknown, and a contact, until just before the manifest: the same frames, acknowledgements and tags. Two runs, with a guest who waits by the signs and one who doesn't: the same until the user answers.
- G3 on the network: a rotation after a block and one after a revocation can't be told apart, but for one more bundle like any other some time later.
- G5: without any block, no question and nothing waits, over the whole of `hp-netsim`. With a block, a newcomer without two signs is in at once, without a question.
- **Several devices:** an account with a phone and a PC, the PC off at the block: both are told, both are in V's bundles, and a new account on either is stopped. The same for a device linked after the block.
- **Devices:** a new account after a new installation, after a reset (with a hardware number played by the test), on a device that was taken off the account before the block, and on a third device of an account that touched a known one: all stopped. Another phone isn't. A contact who shares a phone with a blocked one stays a contact, also after opening a link, and junk answers push no early mark out. The hardware number is read in one place only, for the marks, and is in no log, no frame and no backup (only `D` is). An innocent account never is, over a million random ones.
- **A changed app,** played by the test: no marks, false marks, tokens made with an old `intro_key`, 1000 messages, calls, files, a group: one notification, 20 lines of text, nothing else, no way to find V's devices, and never in *Known*. The user's first answer ends all of it, and the newcomer's frames are the same with and without a block.
- **Age:** an account of yesterday can't show a month, with any app, any number of collectors of its own, and any roots, over a million tries; a true one can, on real devices with real habits. V's list of roots is there with and without a block.
- **Onlookers:** V's bundles before and after a block can't be told apart by who holds the link, and V can't see by their marks that two contacts share a phone (but for 1 in 4096).
- **Time:** the blocked side has the notice within 30 minutes, and the unblock within 2 minutes, while both are online.
- **Recognising** *(Stand-in)*: with everything that B has after a block, no filter, tag or frame of V's devices can be told from a stranger's once V's old tags have ended (4 days), and the same for V and B's devices.
- An unblock with somebody else's link, made with the right `s`: dropped, and the row stays.
- Two own devices, one offline: a block on one and an unblock on the other tell exactly once each.
- A stop at every step of a block, a notice and an unblock: told or not told, never half.
- The attacks of section 4, in the real code.

## 10. Open

1. **orch's owner** on telling at all (8106700190, point 1).
2. For orch: is the monthly list (section 4) worth it from the start, or only if the doors and the phone turn out not to be enough?
3. **Before the hardware number is built:** the app stores' rules on it, read closely, and a measurement on real phones and PCs: is it there, does it stay after a reset, is it ever the same on two.
4. For orch: 6.3.1 as a whole, above all what carries the roots, who may be a collector, and which steps of age; which keys may wait for V's first answer (6.3); the forged mutual contact (6.4), which is there today; the bell of 2.4; the marks of 6.1, above all giving them from the first contact; and the cure in 6.6.
5. All numbers of section 5 are from made-up people. Real ones can't be collected (G4), so the friend test is the place to ask.

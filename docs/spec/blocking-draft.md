# Blocking: the lock is on your door (draft)

**Status: a draft, version 7, 2026-12-29, by the Stand-in, with orch. An owner decided against two parts of version 4 (87293e7b): the quiet start of every newcomer, and a link for each person, and asked for a design that uses the network. What orch found in version 6 (8195183776) is in sections 3 and 4. Nothing is built before an owner has said yes to it.**

**What an owner asked for** (2026-12-27 and 2026-12-29): a blocked person always knows it, within 30 minutes, and hears at once when it ends; the block holds on every device of the account, and new accounts are made hard; no question for every new person; it works on **all systems**, not on Android alone; and it holds against a **changed app**, since the source is open.

**What changed against version 1.** The numbers of devices are gone (hardware, installation, backup), and so are the marks that contacts gave each other, the monthly lists, and the network's memory of ages. Section 9 says why. What takes their place is smaller, and the same on every system.

## 1. The idea

**A changed app can say anything and leave out anything. So nothing that a newcomer's app says of itself counts, neither for them nor against them.** *(The helper came to the same by itself, 8193997938.)* What has to hold runs on the devices of the person who blocks (V).

**And nobody innocent notices anything** (an owner): one link does for everybody, and whoever comes by it can write, ring and send at once. *One exception, for 90 days after somebody blocked has come back:* the calls of a newcomer whom no friend has known for long don't ring until V has tapped once. The newcomer sees a call that nobody picks up.

| Layer | Works on | A changed app |
|---|---|---|
| A. The account is locked out and told (section 2) | all systems | can't get around it |
| B. A block replaces V's link, and one tap ends a comeback (section 3) | all systems | needs the new link each time |
| C. After a comeback, friends' devices vouch for newcomers; V is asked about the others, and they aren't told (section 3.2) | all systems | can't forge a word |
| D. V's devices go to nobody blocked, and to nobody whom V hasn't answered (section 4) | all systems | can't get around it |
| E. The device remembers that it was blocked (section 5) | all systems, how well differs | leaves it out |

**What it promises**, each with a test in section 8:

- **G1. Only the user blocks.** The app never blocks, declines, holds back or deletes anybody by itself, and no guess decides anything.
- **G2. No innocent person is lost for good.** Somebody with V's old link reads that it was replaced. Somebody on a device that a blocked person used is told by their app, and V has a link that lets them in (section 5).
- **G3. Nobody is told that V has blocked somebody** but the blocked person and an app on a device of theirs. Whoever comes by the link sees the same whether V has blocked anybody or not, and whether V is asked about them or not *(orch)*. That V's link has changed can be seen by who has the old one. It can change for any reason, and the app gives none.
- **G4. V learns nothing about anybody's devices,** and nobody leaves a trace for the case that they are blocked one day.
- **G5. A comeback takes the new link, each time.**
- **G6. V's devices go to nobody whom V has blocked or hasn't answered,** so such a person doesn't learn V's address. *That V is there* a newcomer can see, as every contact can: their messages are acknowledged at once *(orch)*.

**What nobody can promise.** Without a central office that checks passports, one person can always be many accounts: Douceur, *The Sybil Attack* (IPTPS 2002). So "immune" can't mean that Tom with a new account is always recognised. It can mean this, and that is what is built here: the blocked account never comes back; a new one needs a person who lets it in; one tap ends it; and after the first comeback each further one uses up a friend, whom V sees by name.

**What it doesn't promise** *(the price of the owner's decision)*: the first time, somebody who gets hold of the new link with a new account and another phone is a contact like any other until V notices. They can ring and send files. They don't see V's address before V has answered (section 4).

## 2. Being told

### 2.1 The rule

**The blocked person is told, and nobody else.** In a request the account is only a claim (M1a §6.5, §6.9). If "blocked" went to whoever writes a name, a stranger could ask through a list of accounts and learn whom this user has blocked. So nobody hears it who hasn't proven the account.

### 2.2 At a block

In the transaction of M1a §8.5:

1. Draw a **block secret** `s` (32 random bytes), or, if the account belongs to somebody who is blocked already ("This is Tom", section 3.1), take that one's. It goes into the `Block` op, so every own device and the backup have it. Where several `Block`s stand, the newest one's counts, as for the rest of the row (M5a §4.3).
2. For each device of the account that has a session, make one notice, `BLOCK_NOTICE { kind = blocked, s }`, as an ordinary own message. Only the device where the user blocked does so, never one that hears it by sync.
3. **The sessions go at once, as today.** What stays is the finished envelope of each notice and the way to that device (`tag_key`, mailbox keys), in rows of their own, sealed. The envelope is sent again once a day, at a drawn time, **by V's anchor and never by V's device itself** (section 4), each time under the cover of its day (M1b §6.7), so nobody can tie two of them together. It ends with the acknowledgement, at the latest after `BLOCK_TOLD_FOR` (30 days).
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
- **An account with several devices.** The block is on the account, so it holds for all of them from the first moment. Each device with a session has a notice of its own, and the row `blocked_by` goes to the others by sync, so one that was off or had no session hears it from its own. A device that is linked later gets the row with the account. A device that signs in to the account by the 24 words has it from the backup.
- **The device keeps a note of it as well,** so that a new account on it is stopped, too (section 5).

### 2.4 At an unblock

The contact and the sessions are gone by then, so only `s` is needed:

- **Two ways at once, and neither side can recognise the other by a filter** (an owner: at once, not within a week).
  - *At B's anchors.* B registers `tag(w)` there **with the mark "held"**: the anchor serves the tag to B, and always announces it as one whose client is away (`IH_held`), whether B is there or not. V's anchor takes the object there (section 4), since B can announce a place of B's choice under `tag(w)`, and V's device would otherwise bring it to B's own address. From there it is pushed to B at once, or when B comes back. B shows the tag in its filter on the links to its anchors only.
    *(orch, 8194200554, point 7, in place of a "bell", which the anchor would have had to look up once a minute for each row for a year: one announcement in half an hour in place of 30 lookups, and no new question.)*
  - *What V learns by it:* relays that serve B, as every contact does, and not B's device or whether it is on. An anchor of B's that is V's own device by chance sees more; V can't choose to be one.
  - *In passing.* V also sends the object as an ordinary bundle under the same tag. B doesn't say in its filter that it listens for it, but looks through whatever it carries for others. So it works on a LAN without the internet, too.
- `tag(w) = derive_key(BLOCK_TAG, s ‖ w)[0..8]` for the week `w`, and a key `derive_key(BLOCK_SEAL, s ‖ w)` for one object: `kind = unblocked`, and either nothing or the seed of a fresh one-time link. Nobody without `s` can tell it from any other bundle.
- **The user chooses:** "Unblock" or "Unblock and invite again". Without the second, talking again takes a new invite, as today.
- **The link has to be that account's** *(Stand-in)*. `s` is on every device of both sides and in the backup, so whoever gets hold of one could say "unblocked" and add a link of their own, and B would take the stranger for V. So B's app takes a link from an unblock only if its inviter **proves** (manifest) to be the account of that row. Otherwise it goes, and the row stays.
- It stays parked for `BLOCK_TOLD_FOR` (30 days), as an unblock has to reach devices that are off for long. B deletes `s` once it has it, in the account and in the device's note. V keeps the newest three that ended, for a year, for who missed it (section 5).
- A later block draws a new `s`. A block without a secret (an unproven request, a group member without a session) has nobody to tell, and its unblock is silent.

### 2.5 A request in the name of a blocked account

It runs as any other claim (M1a §6.9): accepted, acknowledged, held under `P`. The user isn't told that it came. When a manifest **proves** the account, `BLOCK_NOTICE { blocked, s }` goes back in that session, and the session and `P` go. This user's manifest, prekeys and key set are never sent. Without a proof it ends as every claim does.

- **If V lets newcomers in only after a yes** (section 3): as today, dropped and counted. No requester gets a reply before the user accepts, so it looks like any request that waits.
- **A block of an unproven request** tells nobody until that account is proven, or a request in a friend's name would get the friend a notice. The app offers to decline first (8094416473).

### 2.6 What the user sees before blocking

"**Block** *Name*? They will be told, and your link changes, so they can't come back by it." Below it, small: "Keep my link" (section 3).

## 3. One link, and a block replaces it

### 3.1 The link

- **V has one link for everybody.** Whoever opens it is V's contact as soon as their account is proven, without V doing anything. That is new: today such a link asks V each time (HLD §5.3, D11), and only a one-time link doesn't. One-time links stay, for who wants one.
  - *A limit, for safety:* `AUTO_IN_MAX` (20) newcomers a day come in by themselves. More than that wait for V's yes. Otherwise a robot with a link from a web page makes itself a thousand contacts, each with V's keys.
  - *A switch* "Ask me first" on the link, for who puts it on a web page. Off by default.
- **A block replaces the link,** at once and by itself. Tom knew the old one, so a new account of Tom's can't come in by it.
  - Everybody who is in stays in, and notices nothing.
  - Whoever opens the old link later reads: "This link is no longer valid. Ask *Vera* for the new one." For that something signed with the link's key has to stay at the anchors, since a bundle that is gone looks like a V who is offline *(orch)*: V's anchors keep it for `ENDED_KEPT` (90 days). After that the app says "*Vera* can't be reached by this link. Ask for a new one."
  - V's app says "Your link is new" and offers to share it. In the block dialog V can choose "Keep my link", for a printed one, say. Then Tom can come back by it.
  - It is done as a revocation is today: the anchors drop the bundle (`DropBundle`), and what is still under way under the old tag ends. All of V's devices take the new link by sync, in the same op as the block, so two devices don't make two.
- **"This is Tom."** One tap on a contact puts the account into the record of somebody who is blocked. It is blocked and told like the first one, with the same block secret *(orch)*, so all of Tom's accounts are one row wherever there is a limit, and unblocking *Tom* ends it for all of them. The link is replaced again. If V guessed wrong, the other person hears "blocked", and V can undo it.
- **A hint for V, and for V alone:** "New since you blocked *Tom*", for 30 days after a block, at everybody who comes in, with the button "This is Tom". Beside it, if it is so: the same name as a contact or as somebody blocked (UTS 39's skeleton, one letter apart). It holds nobody back, nobody else sees it, and nothing in what goes out depends on it. *(Version 1 let guesses hold people back: two of three would have been innocent.)*
### 3.2 After a comeback, the network knows

The one thing that a new account can't make up is other people. Tom can have a thousand accounts, but none of them has been in Clara's contacts since before the block, unless Clara's phone says so.

**What happens.** From the first "This is Tom" on, for `GUARD_FOR` (90 days since the last comeback):

| Who comes with the link | On V's side | On their side |
|---|---|---|
| Somebody whom a friend of V's has had as a contact **since before the block** | as ever | as ever |
| Somebody else | with the first message one line more: "*Ben* is new, and none of your friends has known them for long. *It's fine* / *This is Tom*". **Until V taps, the chat doesn't ring,** and one notification does for all its messages | **as ever:** connected, delivered, and a call that nobody picks up |

*(orch's idea. In version 6 Ben read "Waiting for Vera", and everybody with a link and a new account could have seen by it that somebody had come back to V.)* Writing back or ringing Ben ends the asking as well. **"It's fine" ends the asking and nothing else:** V's keys don't go out with it, or a changed app would get them without a word from V, and see by that that V is being asked *(orch)*. Without a comeback V is never asked. V can switch the asking off, or on for good.

**How the word is made** *(replaces the 48 tokens of M1a §7.2)*:

1. **V gives each contact C a key of its own,** with V's key set: `vk = keyed_hash(vouch_master_V, C ‖ C's manifest version)`. V stores nothing for it, and nobody but V and C has it. A device that C revokes, a stolen phone say, can't vouch on *(orch)*. `vouch_master_V` stays at a block and is in V's backup.
2. **C's word for V about X** is `H(vk, "vouch" ‖ X ‖ quarter ‖ seed ‖ step)[0..15]` and the step under a mask from `vk`: 16 B, bound to X's account. The step says for how long X has been C's contact when the table was made: under a quarter, 1, 2, or 4 quarters and more. Not the month, which nobody needs to know *(orch)*.
3. **Once a quarter C's device gives each contact X a table** in which X finds C's word for *every* contact V of C's, unless V or C has it switched off (`intro_permitted`). X looks up an account id. If that is a contact of C's, the word comes out, else random bytes, **and X can't tell which.** So X doesn't learn who C's contacts are, and C isn't asked and doesn't learn whom X joins. It is an oblivious key-value store (Garimella and others, CRYPTO 2021, ePrint 2021/883): `row(key) · table = word`, over GF(2), with 40 columns to spare. Two sizes, 256 and 1 024 places: 4 752 B and 17 040 B.
   - *Only over a bound link,* on a drawn day of the quarter, and it waits for one *(orch)*. Otherwise it would cost stamps: 11 minutes of work on a phone of 2018 for 120 contacts.
   - *C's device with the lowest id* of those that were on lately makes it. If two do, no harm is done.
   - **Each table has a new random seed.** Tried: without one, X compares two tables and finds 50 of 50 contacts of C's. *The same with a seed that C's devices work out from a shared secret (orch's other cure):* as soon as one device has a contact more than the other, 50 of 50.
4. **Whoever joins sends 256 places** of 24 B (`seed ‖ word`) in the session, after the first messages, always, filled up with random ones: 6 146 B. V's device tries each against its contacts' keys, for two quarters. 120 contacts: 61 440 hashes. Until they are there, V's screen shows the line if V is asking, and takes it away when a word counts.

**What counts:** the word is bound to this account; it shows a friendship from before the block, also at the step's shortest; it is from who is V's contact *now*, by C's present manifest; and not from who vouched for a comeback before ("burnt", kept by V alone, silently, until V takes it back).

- **A new account of Tom's** has no such word, whoever adds it as a contact now. Clara believing Tom's story doesn't help him: her app says "for less than a quarter".
- **What gets through:** an account that Tom made before the block and that a friend of V's has had since then; or a friend who helps him with a changed app. Each time V taps "This is Tom" and sees on whose word it came. **So comebacks that V isn't asked about are at most one more than the friends who are burnt.**
- **By hand:** C can tap "Introduce Ben to V" for somebody C met lately. Then the word says so, and V reads "*Clara* introduces *Ben*". That counts as before the block, and burns like it.
- **V reads "a friend of yours has known them for long",** and who it is only on a tap: Ben and Clara may have reasons *(orch)*.

**What it costs in privacy:**
- V learns that X and C are contacts, and one of four steps. Today V learns the first, and Tom can make it up: whoever has C's `intro_key`, so each contact of C's, can do it for any account.
- X learns whether C has more than 256 contacts, and nothing else.
- V could make up such a word, having every `vk`. So it proves nothing to anybody else *(orch)*.
- 0.6 MB a quarter at 120 contacts, 8.5 MB at 500.

**Two things around it that must change** *(orch)*, or contacts who come in by themselves do damage:
- **The backup** gets the step of each friendship (`BackupContact`). A restore gives every contact today's date, and C's words would be worth nothing for a year.
- **A contact to whom V has never written comes last in the backup,** and isn't chosen as a mailbox. A backup holds about 1 250 contacts, the newest first: 60 days of a robot with 20 accounts a day, and V's old friends would be gone after a restore.

**Tried:** `docs/reports/blocking-models/witness.py` makes the tables with real sizes: five ways to use Clara's word for another account, none works; what isn't in the table looks like a coin; in 57 100 cases no friendship passes for older than it is, and 5.6 % of the older ones aren't recognised, so V is asked. `network.py` attacks the rules in 60 000 made-up worlds of two years, in which Tom has older accounts, helpers with changed apps, and comes back every month: no promise broken. Take out one of the first five rules and one breaks. The friendships in it are made up, so it says nothing about how often V is asked about an innocent person. **In the first months few newcomers will share a friend, and V will be asked about most.**

### 3.3 If that isn't enough

- **A word** *(for who is being pestered)*: V says a word on the phone or in person, and the link is worth nothing without it (HLD §5.3, item 3). V switches it on by hand. With it, nobody gets in whom V hasn't spoken to.

**An open one-time link shows where V is, before anybody asks for anything** *(the helper, 8193997938, 2a)*: V announces its address under `invite_knock` while the link is open. The same goes for V's one link if it ever knocked, so it doesn't: requests go by the anchor. For one-time links it is an item of its own, with a price to be measured first *(orch, 8194020112)*.

## 4. V's devices go to nobody whom V has blocked or hasn't answered

*(orch, 8194426160, and the Stand-in, by going through the places where `hp-net` opens a link, by reading only.)*

**A newcomer can do everything at once, but the way goes by anchors until V has answered.** V's answer is a message, a reaction, a call, or picking one up. Then V's keys go out, and the direct way opens. *(orch: "the difference between 'somebody may write to me' and 'somebody knows where I live'".)* It holds for everybody, always, so it doesn't show a block.

| Before V's answer | What one notices |
|---|---|
| Messages | nothing |
| A call | rings as ever. When V picks up, the direct way opens: about a second more *(orch's estimate; to be measured)* |
| A picture, a file | is fetched by a relay, not from the newcomer, so a large one is slower |
| V's address | isn't to be seen |

- **It pays a second time at a block:** who was never answered has no key of V's. No key change, no message to all the contacts, no four days of old tags. Who comes back ten times costs V ten taps, and V's friends nothing.
- *The parts are worked out in version 4 (87293e7b, section 4, "The keys wait"),* with orch's cures: "not answered yet" is a state of the contact, asked for by one function that all paths to "all contacts" use; it is in the `ContactAdded` op, the device link and the backup; the newcomer writes to a tag of its own that all of V's devices hear.
- *Without the limits of version 4:* no five texts, nothing that waits.

| How a device comes to somebody | What changes |
|---|---|
| It looks for every contact's presence, knocks, punches and dials (`SetContacts`); after a restore it reads the contact's beacon | only for contacts whom V has answered |
| Every minute it asks the DHT who holds something under its tags (`IH_held`), and connects to **whoever says "I do"** | it asks only for the tags of the set that stands, and for none while a blocked person still knows that set. **Being cured in `main` now**, since everybody with a public link can use this today |
| It has something for somebody and connects to **whoever says that they are that one's anchor**: the notice of a block once a day for up to 30 days, an unblock, a receipt for a newcomer | **V's anchor takes it there** |

- **"Take it there"** is a request to an anchor, with a bundle: look the tag up, connect, hand it over, and pass the acknowledgement back, as V's device would have done. Tom then sees an anchor of V's.
  - *Limits (orch, 8194679218):* a relay counts for the **target**: one try for each address in 10 minutes, whoever asks, and a cap on all such tries in an hour. A limit for each client would be none, since clients cost nothing.
  - *The price (orch):* the anchor sees that this client sends to that tag. Today V's device goes itself, and no relay sees both ends. And by chance V's anchor can be Tom's own; then Tom sees V's address.
  - A device without any anchor sends such things in passing only.

## 5. The device remembers

For the many who don't change their app. It costs nobody else anything, and V learns nothing from it.

- **A note.** When a notice (2.3) arrives, the app keeps a note in the account and in a safe place of the device: `{ H(NOTE, V), s, day }`, 52 B, at most 32, with the same rule as in 2.3 for who makes room. `s` is the block secret that the notice brought. **Only a device of somebody blocked ever has one.** There is no number of a device any more, nobody else stores anything, and nothing is sent to V.
- **An account that is made on that device takes the note,** and has it on its other devices from then on. One that only signs in there doesn't, so a guest isn't touched. The account of a contact of V's never is.
- **Whoever opens a link of V's with a note is stopped, unless V's invite says that this block is over.** That matters when Tom gets hold of the new link. The app says "*V* has blocked you", or on another account "*V* has blocked somebody who used Hushpeer on this device", and doesn't join.
  - The unblock (2.4) deletes the note. For who missed it, V's invite has 3 places of 4 B, `H(ENDED, s ‖ nonce)[0..4]`, for the newest three blocks that ended in the last year, with the nonce of the sealed invite, new at each sealing, and random ones where there are fewer. **So V decides, not the note,** and a link that V gives out after an unblock works.
  - **A block changes nothing in any invite** *(in place of version 2's 64 places for blocks that stand, which showed by a new sealing when V blocks; orch, point 4)*. Invites also carry V's mailbox tags, which a key change renews. So every invite is sealed anew once a day at a drawn time, for everybody, always, and never at another; until then the old tags do, which V listens on for four days.
  - Without `s`, nobody can tell a place from a random one. It takes 12 B: the invite grows from 7 185 B to 7 197 B, which is still within `INVITE_BUNDLE_MAX` (7 200) and 8 items of the DHT, and goes in 20 pieces in place of 19.
  - V isn't told that somebody was stopped. Otherwise V could find out with a prepared link that two people share a device *(orch, 8150068230, point 2)*.
- **Somebody else on that device** (a sister, the buyer of a used phone) reads what to do: ask V for a link with "let in anyway". One of its three places is `H(ENDED, zeros ‖ nonce)`, which every note takes as its own.
- **Where it lies, and what it survives:**

| | App deleted and installed again | Reset, or a new phone |
|---|---|---|
| iPhone, iPad, Mac: one keychain item, synced | yes *(not written down by Apple in what I could read; to be measured)* | yes, with the same Apple account and synced keychain |
| Android: one file in the phone's own backup, only where that is encrypted end to end (screen lock) | with the backup on | with the same Google account, if restored |
| Android without Google's backup | no | no |
| Windows, Linux: a file in the user's profile, sealed with the system's key store | yes | no |

  No library of Google's is needed for that. *To be measured on real devices, before it's promised to anybody.* Android's backup is off in this app today (`allowBackup="false"`); it would be on for this one file, with a test that lists what a backup holds.
- **The trace it leaves:** whoever has the unlocked device **and** V's unlocked store can see that somebody whom V blocked used that device. It is there for blocked people only, and ends with an unblock or, without a backup, with a reset. Nobody else leaves any.

## 6. All of it together

| Who comes | Unchanged app | Changed app |
|---|---|---|
| The blocked account, any device, any system, also years later | refused, told | refused |
| A new account with the link of before the block | the link is dead | the link is dead |
| A new account with the new link, on a device that heard of the block | stopped by the app, told | in, until V taps "This is Tom" |
| A new account with the new link, another phone | in, until V taps "This is Tom" | the same |
| … once V has tapped "This is Tom" | in, but silent: V is asked, and it ends with a tap. Tom sees a contact who doesn't pick up | the same |
| … with an account from before the block that a friend of V's has had since then | in, and V sees on whose word; that friend's word doesn't count after that | the same |
| … while the link has a word | not in without the word | the same |
| An innocent newcomer with the new link | in at once, always. After a comeback V may be asked about them, which they don't notice | |
| An innocent newcomer with the old link | asks V for the new one | |

**So a comeback costs Tom the new link, each time, from V or from a friend of V's. For V it is one tap,** and the link is new again.

**Tried:** `docs/reports/blocking-models/comeback.py`, 200 000 made-up lives after a block, unchanged apps. The blocked account: stopped every time. A new account on a device that still has the note: stopped every time (42 600 lives). No guest's account ever took a note along. In all, 43 % of the new accounts on a device of the blocked person are stopped by the note, against 93 % with version 1's marks (the same lives, run once). The others: the device never heard of the block, it was reset without a backup, or the app was deleted on an Android without one. **How often people do such things is made up,** so the shares only say where the gaps are. It doesn't know the replaced link, which stops an unchanged and a changed app alike. *(`door.py` tested the quiet start and is in 87293e7b.)*

## 7. What it can't do

- **Know a new person.** Somebody with a new account, another phone or a changed app, and the new link, from V who believes their story or from a friend who passed it on, is a stranger to everybody. They are in until V notices, and then one tap ends it.
- A device that the account was taken off *before* the block, or that never heard of it, isn't recognised (version 1 did that).
- A second account that is V's contact already is a contact. The app can only show how it came.
- **For up to four days after a block** (`AKS_OLD_LISTEN`) V's devices still listen on the old tags, for contacts who haven't the new ones. Whoever was blocked can see in the DHT by these whether V's devices are online, since anchors announce a tag of a linked client and of one that is away differently (`IH_tag`, `IH_held`), and how many sealed messages still come under them. *Cure (orch agrees: for every old tag, always):* they are registered with the mark "held" (2.4) from the key change on, and V's device doesn't go to whoever says to hold something under them (section 4). Then only the number of messages is left, and that ends as the contacts take the new keys.
- A second block within an hour of the first waits up to an hour for its key change (`KEY_ROTATION_BATCH`).
- A blocked person who is told can start looking for a way in sooner. The owner decided so, knowing it.
- **Groups:** a blocked member still sees the group (HLD §5.6), and a new account in a group that both are in reaches V without a link (HLD §10.5). M5b has to say what V sees of it there; "This is Tom" works there as well.

## 8. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, sealed in their sessions before those are deleted; sent within 30 minutes of the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, at once, under a key that only the two sides can compute. Neither side can be recognised by it. The device keeps a note, so a new account on it is stopped by the app. |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets: "A block binds an account. Whoever comes back with a new one needs the new link (§5.3)."

**HLD §5.3** and D11 get section 3: one link that lets people in by itself, up to `AUTO_IN_MAX` a day, and that a block replaces; and for *Known* that a token sorts and the contact's own word lifts.

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one." **M1a §8.5,** as a step 0: "Draw the block secret, make a notice for each device of the account with a session, and keep the finished envelopes with the way to those devices (section 2.2)." Step 2 stays: every session goes. Step 4 becomes: "Request a rotation, if the account ever had an address key set of this one." *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "goes on as a claim (section 2.5)."

**Constants, for HLD §17, proposals for the owner:** `GUARD_FOR` 90 days, `ENDED_KEPT` 90 days, `VOUCH_SLOTS` 256, `VOUCH_TABLE` 256 or 1 024 places and 40 to spare, `AUTO_IN_MAX` 20 a day, `TAKE_THERE_EVERY` one try for each address in 10 minutes, `ENDED_PLACES` 3 of 4 B, `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days, `HINT_FOR` 30 days, `WORD_TRIES` 3.

**Wire:** content types for the notice, `vk`, the table and the 256 words (`INTRO_TOKENS` go from the request, which gets 768 B shorter); a sync op for `blocked_by`; the secret and the new link in the `Block` op; the 3 places in the invite; the mark "held" in `Register`; a frame to an anchor, "take it there"; the content of the unblock object; an invite that names the account it is for; labels `NOTE`, `ENDED`, `BLOCK_TAG`, `BLOCK_SEAL`. Each with vectors, a round-trip test and a fuzz target. No new primitive, and no new dependency.

**Tests that have to be there:**

- **A changed app,** played by the test against the real engine: the blocked account by every way in, the old link with a new account, claims to be somebody else, 1 000 joins in a day. Refused, dead, unproven, and `AUTO_IN_MAX` of them in.
- **A block replaces the link** once, also with two devices of V's that block at the same moment, one of them offline. Contacts stay. A join under way with the old link ends, and the joiner reads why. With "Keep my link" nothing changes.
- **"This is Tom"** on a contact and on somebody not proven yet: blocked, told, one record, a new link; undone by one unblock.
- **Where V is, after a block:** the blocked person waits on every knock, and announces an address of their own under every tag they know: the old link's, V's old ones, the unblock's. Over a day, a second block within the hour, a restore, 30 days of notices and an unblock, no packet of V's devices comes there. The test lists every place in the code that opens a link, and fails when one is added that isn't on it.
- **The hint** stands on V's screen, and what goes out is the same with it and without.
- **Friends' words:** `network.py`'s promises against the real engine; vectors for word and table; a table with 256 random contacts can't be told from random bytes; two tables of one quarter have nothing in common; a word for another account, another quarter, from a revoked device, from a blocked, removed or burnt contact: V is asked.
- **G3:** the joiner's side of everything that is sent, and when, is the same with a comeback and without, with a word and without, before V's tap and after it, but for the call that isn't picked up.
- **Before V's answer** no packet of V's devices goes to the newcomer: text, call, file, restart, restore, a second device.
- **G1, G2:** over random joins and blocks no contact, request or text goes without the user's own command.
- **The note:** a new account after a new installation, after a restore, on a second device of an account that took the note: stopped. A guest, a contact on the same device, another phone: not. After an unblock, by the notice or only by a fresh link: in, also after two later unblocks of others, and with "let in anyway". After ten comebacks and one unblock of the same person: one place. No note on a device of somebody who was never blocked, and none in a log or a frame.
- **Time:** the blocked side has the notice within 30 minutes, and the unblock within 2 minutes, while both are online.
- **Recognising:** with everything that a blocked person has, no filter, tag or frame of V's devices can be told from a stranger's once V's old tags have ended, and the same for V and the blocked person's devices.
- An unblock with somebody else's link, made with the right `s`: dropped, and the row stays.
- Two own devices, one offline: a block on one and an unblock on the other tell exactly once each.
- A stop at every step of a block, a notice, a note and an unblock: told or not told, never half.

## 9. What was dropped, and why

| | Why |
|---|---|
| **A hardware number** *(an owner had said yes to it)* | An iPhone has none, and Apple forbids making one; Google Play has rules against tying such numbers to people. A changed app sends a false one. And it is a proof, for good, that this phone once held that account *(orch)*. So it costs everybody's privacy and stops only those who don't change their app |
| A number in the phone's backup, and marks between all contacts *(an owner had said yes to the first)* | The note does the same job without a number, for blocked people only |
| **Friends share whom they have blocked** | It would tell others whom V has blocked (G3), and a few people could shut somebody out everywhere |
| **V asks the friends whether they know X** | It would tell all of them that X has come to V |
| **A quiet start for every newcomer, and a link for each person** (version 4) | An owner decided against both: nobody innocent should notice anything |
| **The network's memory of ages** *(an owner had said yes to it)* | One fingerprint can make any number of accounts old *(the helper tried it, 8193997938, 2b)*, so old accounts can be made in bulk and given away. Every device would pay for it with traffic and show collectors its address. And most people who come by a link have installed the app that very day, so "new account" says nothing about them. If ever, then as a line for V to read, and measured first |
| Monthly lists of acquaintances (alibi) | Were needed to let innocent people past a guess. No guess holds anybody back any more |
| Signs that hold somebody back | Wrong too often: two of three flagged people would be innocent (version 1, section 5). They are lines to read now |
| A proof by the phone's chip that the app is genuine | PCs, own builds and free Androids have none, and a request can be passed on to an untouched phone |
| A shared list of blocked people | A weapon in the hands of a few, and it shows who blocks whom |
| More work for the sender | A day of a phone's work for honest people is minutes on a rented PC |
| One credential for each person | Needs somebody who issues it |

*(The models `alibi_*.py`, `signs.py`, `age.py`, `marks.py` and `pestering.py` belong to version 1 and are in its commit, 8786d61.)*

## 10. Open

1. **For the owner:** yes or no to all of this. Above all: a link that lets everybody in by itself, that a block replaces it, and the asking after a comeback, which starts by itself.
2. A joiner looks up the link's tag and connects to whoever announces it, so somebody with the link can see the addresses of the people who open it. *Cure (orch): the joiner's own anchor fetches the bundle, by "take it there".*
3. To be measured first: the first call by an anchor and the change to the direct way; a file by a relay; the notes on real devices (section 5); the first contact without a knock.

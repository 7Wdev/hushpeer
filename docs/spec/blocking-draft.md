# Blocking: an office made of people (draft)

**Status: a draft, version 12, 2026-12-29, by the Stand-in, with orch's attack on version 11 (8197165499). Nothing is built before an owner has said yes to it.** An owner said no to the quiet start and to a link for each person (version 4, 87293e7b), to a chat that doesn't ring until V taps (version 7, 34106b45), and to proofs by the makers' chips (version 10, 8769e6d2). The owner wants our own network to do what a central office would do, a way for a newcomer to prove themselves in it, and Tom noticed in every case. New are 3.3, introductions, and 3.5, the hint. The rest is version 10's base, which orch would build (8196588214).

**What an owner asked for** (2026-12-27 to 2026-12-29): a blocked person always knows it, within 30 minutes, and hears at once when it ends; the block holds on every device of the account, and new accounts are made hard; V is never asked about a new person, and nobody is kept silent; one permanent link; it works on **all systems**, and holds against a **changed app**, since the source is open.

## 1. The idea

**What an office would do** is look at a person's papers and say "that one is barred". Without papers nobody can tell that two accounts are one person: Douceur, *The Sybil Attack* (IPTPS 2002). A device, an address, a name and an account's age can all be made up by somebody who changes the app. **One thing can't be: other people.** Tom can have a thousand accounts, but nobody has known them for a month unless a real person has.

**So the office is made of the people around V.** Four parts, each of them alike on every system:

| | Who does it | What it does |
|---|---|---|
| **1. The account** (section 2) | V's devices, by its key | the blocked account is refused on every device, for good, whatever app it uses |
| **2. The list** (3.2) | the newcomer's own app | stops a new account on a device that V has blocked |
| **3. The introduction** (3.3) | V's friends, by passing on V's link | tells V who somebody is. Tom's new account has none, whatever app or device he uses |
| **4. The hint** (3.5) | V's own device | says when a newcomer writes and behaves like Tom |

**What it promises**, each with a test in section 8:

- **G1. Only the user blocks.** The app never blocks, declines, holds back or deletes anybody by itself, and no guess decides anything.
- **G2. V is never asked about anybody,** and nobody is kept silent. Whoever is introduced comes in at once, always. *Who doesn't:* somebody on a device that a blocked person used before; and, while V lets in only introduced people, somebody who isn't. Both read what to do.
- **G3. Nobody is told that V has blocked somebody** but the blocked person and an app on a device of theirs. *What can be seen:* somebody who isn't introduced sees whether V lets in only introduced people. V can have that switched on without ever having blocked anybody.
- **G4. Nobody learns who knows whom,** but what a friend tells V on purpose by an introduction. And V learns nothing about anybody's devices, not even that two contacts share one.
- **G5. No new account of Tom's looks like a friend.** It is stopped, or it stands before V as "New, nobody has introduced them" with "This is Tom" beside it from the first second, or a real friend of V's has introduced it by name. **While V lets in only introduced people, each comeback takes such a friend,** with any app, on any number of devices.
- **G6. V's devices go to nobody whom V has blocked or hasn't answered,** so such a person doesn't learn V's address. *That V is there* a newcomer can see, as every contact can: their messages are acknowledged at once *(orch)*.
- **G7. V's link stays the same.** A block doesn't change it.

**What it doesn't promise:** to tell Tom from an honest stranger whom nobody has introduced. Nobody can, no office could without a passport. Both stand before V as new, the hint may help, and V decides whether such people come in (3.4). He doesn't see V's address before V has answered (section 4).

## 2. Being told

### 2.1 The rule

**The blocked person is told, and nobody else.** In a request the account is only a claim (M1a §6.5, §6.9). If "blocked" went to whoever writes a name, a stranger could ask through a list of accounts and learn whom this user has blocked. So nobody hears it who hasn't proven the account.

### 2.2 At a block

In the transaction of M1a §8.5:

1. Draw a **block secret** `S` (32 random bytes), or, if the account belongs to somebody who is blocked already ("This is Tom", section 3.4), take that one's. The account gets `s = keyed_hash(S, account)`, never `S` *(the helper: with one secret for all of Tom's accounts, taking back a wrong "This is Tom" would have told Tom that he is unblocked)*. `S` goes into the `Block` op, so every own device and the backup have it. Where several `Block`s stand, the newest one's counts, as for the rest of the row (M5a §4.3).
2. For each device of the account that has a session, make one notice, `BLOCK_NOTICE { kind = blocked, s }`, as an ordinary own message. The device where the user blocked does so, and the op says which devices were told. Another own device tells the others if it has a session with them *(the helper)*.
3. **The sessions go at once, as today.** What stays is the finished envelope of each notice and the way to that device (`tag_key`, mailbox keys), in rows of their own, sealed. The envelope is sent again once a day, at a drawn time, **by V's anchor and never by V's device itself** (section 4), each time under the cover of its day (M1b §6.7), so nobody can tie two of them together. It ends with the acknowledgement, at the latest after `BLOCK_TOLD_FOR` (30 days).
4. **The acknowledgement is the bundle's own** (M1b §6.7, M2 §4): the secret comes out of the envelope when B opens it, goes round as the acks of all bundles do, and is another one under each day's tag. V keeps it, sealed, beside the finished envelope, and **listens on nothing for it.**

*(Stand-in, 2026-12-27, in place of an acknowledgement under a tag from `s`. B can compute such a tag. V's interest filter goes to every neighbour, so B would have recognised V's device by it on any Wi-Fi and on any internet link, for up to 30 days, and B alone decides how long, by not acknowledging. That a blocked person can't do this any more is what the key change at a block is for.)*

*(orch, 2026-12-27, in place of sessions that stay "closing": those kept a ratchet alive for 30 days for somebody who has just been blocked, had to try every envelope of theirs, and lost the acknowledgement once V's old tags were no longer heard. Now nothing of the blocked person is opened any more from the moment of the block.)*

*What can be lost:* if B changes its own keys and is then offline for more than 4 days, the notice goes under tags that B no longer hears. V can't learn the new ones. B then finds out by its next request, once the account is proven (2.5).

**When it leaves:** at a drawn moment 5 to 25 minutes after the block (an owner: 30 minutes at most). The key change goes at once, as today, so the blocked person is cut off before they know it. Apart from it, the notice is one bundle like any message (orch, 8106504888: whoever watches the network must not tell a block from any other rotation). If a rotation has just run and the next one waits for `KEY_ROTATION_BATCH`, the notice doesn't wait for it.
If the user unblocks before it has left, it is deleted and nobody is told anything.
**The key change** is done by any own device that knows of the block and that the account has the present key set, not only by the one that blocked *(the helper: V answers on the PC and blocks on the phone, and neither would have changed the keys)*.

### 2.3 At the blocked side

A notice counts only in a session with a device in that account's current manifest. Then, in one transaction: a row `blocked_by (account_id, s sealed, day)`; the sessions with that account and what waits for it in `outbox` go; the app shows "*Name* has blocked you", and that these messages were not delivered. The row is synced to the other own devices, and so is its end, so an unblock that reaches one of them reaches all.

- **B's own keys change as well,** as when a contact is removed: V was one, and could go on recognising B's devices.
- **Limits.** The device asks for an unblock (2.4) for `BLOCKED_BY_LISTEN_MAX` (32) rows, each for `BLOCKED_BY_LISTEN` (365 days). When they are full, the contact who was here for the shortest time makes room. So accounts made to block people with them push out only each other, whether they come first or last *(orch)*. A row beyond that is shown, only an unblock can't be told. The row ends with an unblock, a new contact with that account, or when the user deletes it.
- It proves nothing to others, and carries no reason, no time and no other device.
- **An account with several devices.** The block is on the account, so it holds for all of them from the first moment. Each device with a session has a notice of its own, and the row `blocked_by` goes to the others by sync, so one that was off or had no session hears it from its own. A device that is linked later gets the row with the account. A device that signs in to the account by the 24 words has it from the backup.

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
- It stays parked for `BLOCK_TOLD_FOR` (30 days), as an unblock has to reach devices that are off for long. B deletes `s` once it has it.
- A later block draws a new `s`. A block without a secret (an unproven request, a group member without a session) has nobody to tell, and its unblock is silent.

### 2.5 A request in the name of a blocked account

It runs as any other claim (M1a §6.9): accepted, acknowledged, held under `P`. The user isn't told that it came. When a manifest **proves** the account, `BLOCK_NOTICE { blocked, s }` goes back in that session, and the session and `P` go. This user's manifest, prekeys and key set are never sent. Without a proof it ends as every claim does.

- **A block of an unproven request** tells nobody until that account is proven, or a request in a friend's name would get the friend a notice. The app offers to decline first (8094416473).

### 2.6 What the user sees before blocking

"**Block** *Name*? They will be told." Nothing else. The link stays as it is, so nothing has to be asked about it.

## 3. One link for good, and an office at the door

### 3.1 The personal link

- **V has one link, for everybody and for good:** to print, to put in a profile, to send on. Whoever opens it is V's contact as soon as their account is proven, without V doing anything. That is new: today such a link asks V each time (HLD §5.3, D11).
- **It changes only** if V wants a new one, or if a device of V's is removed as stolen, since that device knows the link's seed (an owner's decision, M5a V5). Not at a block, not at a move to a new phone, not when a device leaves by itself.
- What lies behind it is sealed anew once a day at a drawn time, for everybody, always.
- **One-time links stay.** They let one person in, without papers: V has chosen that person.
- *Against robots:* an original app opens at most `LINKS_A_DAY` (10) personal links a day, and no robot can change that. People whom nobody has introduced: `PLAIN_A_DAY` (20) a day for one link, the others the next day, by themselves. V isn't asked. A contact to whom V has never written comes last in the backup, and isn't chosen as a mailbox *(orch, 8195183776)*.

### 3.2 The list at the door

- **Every device has a secret of its own,** `p`, that stays when the app is deleted. **It never leaves the device, and is never made from a number of the hardware.**
  - *Android:* from the number that the system gives each app (`ANDROID_ID`, through Argon2, as it has only 64 bits). It goes with a reset. In a second user or a work profile it is another one *(orch)*.
  - *iPhone, Mac:* random, in two places: an item of the keychain that stays on the device, and one that is synced. If they differ, both count. *(orch: the synced one alone goes when somebody turns syncing off.)*
  - *Windows, Linux:* random, in the system's key store.
- **A newcomer gives V a mark of each of its devices:** `r` (4 random bytes) and `m = keyed_hash(p, r ‖ V)[0..4]`. V can't tell from two marks whether they are of one device, since each has its own `r`. A device that is linked later gives its own.
- **When V blocks somebody, their marks go on V's list,** which lies behind the link: 128 places of 8 B, always full, the free ones random, sorted. **A free place lives as long as a real one** (`MARK_FOR`), and free ones are renewed one to eight at a time, as many as an account has devices, or a few taps in a row have; a real mark takes the free place that would have ended first, so a block comes in place of a change that was due. So who opens the link every day sees a few places change about every two weeks, blocks or none, and can't count the real ones. **Free ones are renewed at drawn moments while V uses the app,** since that is when blocks happen, **and the link is renewed within minutes of any change,** besides once a day *(orch, 8196706322: if the free ones changed only with the daily renewal, a newcomer who sees another list in V's answer than behind the link would know that V has blocked somebody today)*. *(Version 9 drew the free ones anew each day: two looks, and what had stayed was the number of devices V has blocked.)* The free places are part of what V's devices share.
- **Whoever opens the link works out for each place whether it is their own device.** If one fits, the app says "*V* has blocked you", or on another account "*V* has blocked somebody who used Hushpeer on this device", and doesn't join. V isn't told *(orch, 8150068230, point 2)*.
- **The list has to be today's.** V's device sends the present one with its first answer, to everybody, always, and the app looks once more **before it proves its account** *(orch: if only those with an old list were asked again, they would see that there was a block; and if the app proved the account first and then left, V would see that this newcomer's device is a blocked one)*. Whoever finds itself on it stops there and tells V nothing. V has a claim that nobody proved, like any other (M1a §6.9). *Who has written before V's answer has proven the account already (M4 §15.21), after a look at the list behind the link; then V has a contact who writes no more.* *(`office.py`: otherwise the same phone comes in once more on the day of the block.)*
- A mark goes with an unblock, or after `MARK_FOR` (2 years).
- *What somebody can see who has the unlocked device and V's link:* that V has blocked somebody on that device. It is what the app says there anyway.
- **"Ask me first"** is a switch on the link, off by default *(orch)*: V says yes to each newcomer, as today. For who is being pestered and wants none of it.

*This takes the place of the note on the blocked person's device (version 7, section 5): the truth lies with V, so it doesn't matter whether the notice ever reached Tom's device, nor what he deletes there.*

### 3.3 Introductions

**Passing on V's link is the introduction.** V's friend Clara opens V's chat and taps "Share": the app does the rest. She does nothing else, and V does nothing at all. *(From orch's "Introduce", 8197165499, made part of what people do anyway.)*

- **To somebody on Hushpeer:** Nora gets V's link in her chat with Clara, and Clara's device tells V's devices in their session: this account, for `INTRO_FOR` (7 days). Nora comes in as introduced: "*Clara* gave them your link."
- **To anybody else, by any other app:** Clara's app adds a word to V's link, 16 B that only V's and Clara's devices can make, `keyed_hash(their session's introduction key, nonce)`, good for one person and for 7 days. V's link itself stays the same. The second person who comes with that word is new like anybody else.
- **Clara reads, before she shares:** "*Vera* will see that it came from you." She can take that off, and then it's a plain link.
- *Limits:* `INTRO_A_DAY` (10) for one friend. Only from somebody to whom V has written. A blocked friend's introductions are void.
- **If Tom came by an introduction,** V sees whose. The app names nobody as guilty: Tom may have fooled Clara as well. In the "This is Tom" question V can switch off introductions by Clara.
- *What it costs in privacy:* V learns that Clara knows Nora, because Clara has told her. Nobody else learns anything, and no device writes down who knows whom.
- *Two devices of V's:* introductions are ops. If the PC hasn't heard of one yet, Nora is "new" there until it has.

**Links from anywhere else** (a profile, a poster, a copied text) work as ever: the person comes in at once, and is "new" for V.

### 3.4 "This is Tom"

One tap on a contact puts the account into the record of somebody who is blocked. It is blocked and told like the first one, and its marks go on the list, so **that device is used up as well.** Unblocking *Tom* ends it for all of them. If V guessed wrong, the other person hears "blocked", and V can undo it.

- **A line for V, and for V alone,** while V has blocked somebody in the last 90 days: "New, nobody has introduced them", at a newcomer who isn't, on the chat and on the call screen, with the button beside it. It holds nobody back, asks nothing, and goes after 30 days, or when V taps it away. An introduced person has "*Clara* gave them your link" in its place.
- **"Only introduced people"** is a switch on the link, off by default. At "This is Tom" the app offers it in the same question, for 90 days. V answers once, not for each newcomer. While it's on, somebody else reads: "*V*'s link lets in people whom a friend of *V*'s has sent. Ask that friend to share it with you, or *V* for a one-time link."
- **Somebody else on a used-up device** (a sister, the buyer of a used phone) reads: "Ask *V* for a one-time link." That lets them in.
- *A comeback by a one-time link* is V's own invitation.

### 3.5 The hint: does this look like Tom?

Tom can change his app, his phone, his address and his name. **He writes as he writes.** V's device has his messages and compares a newcomer with him, by itself: words and spelling, how long and how often he writes, at what hours, a name or a picture that is the same or nearly, and how soon after the notice somebody came. A line for V: "*Ben* writes a lot like *Tom*", with the reasons on a tap.

- **All of it stays on V's devices.** From Tom's messages a small table is made at the block (some KB, sealed, gone with the unblock). Nothing is sent, and nobody else learns that there is one.
- **The bar is V's own contacts.** The line comes only if the newcomer is closer to Tom than all of V's other contacts are, so V's own chats show how often it would be wrong.
- **It's a hint, and decides nothing** (G1).

**How good is it?** On Wikipedia, 8 551 pairs of a banned account and the one that came after it were studied: which of at most 50 banned accounts a new one belongs to was found with a mean reciprocal rank of 0.97, by words, meaning, times and the pages they edited (Niverthi and others, WWW 2022, arXiv 2202.05257). *Whether a new account is one at all, after three edits, was much harder (AUC 0.85), and none of it was tried on chats.* Tried here with letter groups alone, on the posts of our public issue: 7 writers, the bar set by 6 others. With 50 words the writer was noticed in 39 % and a wrong one named in 16 %; with 400 words, 65 % and 16 %. *A hard test, since those writers are AIs that write alike, but far too weak to rely on.* **So the hint is measured with real chats before anybody sees it, and left out if it's wrong more than once in 50.**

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

## 5. The same on every system

| | Android | iPhone, iPad | Windows, Linux | Mac |
|---|---|---|---|---|
| The blocked account is refused and told | yes | yes | yes | yes |
| Newcomers come in at once, V is never asked | yes | yes | yes | yes |
| The original app stops a new account on a device that V blocked | yes | yes | yes | yes |
| … after the app was deleted and installed again | yes *(to be measured)* | yes *(to be measured)* | yes | yes *(to be measured)* |
| … after a reset, or in a second user | no, it counts as a new phone | with the same Apple account | no | with the same Apple account |
| Introductions, "New, nobody has introduced them", "only introduced people" and the hint, whatever app Tom has | yes | yes | yes | yes |

**Not checked yet:** the first line of "deleted and installed again" on real devices, and the keychain. *Introductions and the hint need nothing from the system at all.*

## 6. All of it together

| Who comes by V's link | At first | While V lets in only introduced people |
|---|---|---|
| The blocked account, any device, any app, also years later | refused, told | refused, told |
| A new account of Tom's on a device V has blocked, original app | stopped, told | stopped, told |
| A new account of Tom's, any other device, or a changed app | in, and marked "New, nobody has introduced them", with "This is Tom" beside it | stopped |
| … that a friend of V's has sent | in, with that friend's name | the same |
| Somebody honest whom a friend has sent | in at once, with the friend's name | in at once |
| Somebody honest with a link from elsewhere | in at once, marked as new | needs a friend who shares it, or a one-time link |

**The list was tried** in `docs/reports/blocking-models/office.py`: somebody who looks at it daily for 90 days sees the same with nobody, 5 and 30 blocked in 455 days (112.2, 111.9 and 111.2 of 128 places stay, spread 7; changes on 6.1, 6.2 and 6.5 days; the largest step 5.4, 5.4 and 5.5 places; two different lists in one join: about 2 in 10 000 each). *Its parts about chips belong to version 10.*

## 7. What it can't do

- **Know a new person.** Somebody whom nobody has introduced may be Tom or may not. V sees that much at once, and decides.
- **A friend who is fooled,** or helps Tom, can send him V's link, and V sees who did.
- **For a link that stands in public** most honest people are new. Then "only introduced people" keeps them out, and V may leave it off.
- *Since the link is renewed within minutes of a change, and changes come while V uses the app, somebody who watches a public link sees about six times in 90 days that V was using it just then (orch).*
- **An account that is V's contact already stays one,** also when Tom has let in several before V noticed the first. Those whom nobody has introduced are marked (3.4), one tap each.
- **For up to four days after a block** (`AKS_OLD_LISTEN`) V's devices still listen on the old tags, for contacts who haven't the new ones. Whoever was blocked can see in the DHT by these whether V's devices are online, since anchors announce a tag of a linked client and of one that is away differently (`IH_tag`, `IH_held`), and how many sealed messages still come under them. *Cure (orch agrees: for every old tag, always):* they are registered with the mark "held" (2.4) from the key change on, and V's device doesn't go to whoever says to hold something under them (section 4). Then only the number of messages is left, and that ends as the contacts take the new keys.
- A second block within an hour of the first waits up to an hour for its key change (`KEY_ROTATION_BATCH`).
- A blocked person who is told can start looking for a way in sooner. The owner decided so, knowing it.
- **Groups:** a blocked member still sees the group (HLD §5.6), and a new account in a group that both are in reaches V without a link (HLD §10.5). M5b has to say what V sees of it there; "This is Tom" works there as well.

## 8. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, sealed in their sessions before those are deleted; sent within 30 minutes of the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, at once, under a key that only the two sides can compute. Neither side can be recognised by it. A new account on one of their devices is stopped too, by the list behind the user's link (§5.3). |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets: "A block binds an account. Whoever comes back with a new one stands there as new, or is kept out, unless a friend of the user's has introduced them (§5.3)."

**HLD §5.3** and D11 get section 3: a personal link that lets people in by itself and stays, with a list behind it, and introductions.

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one." **M1a §8.5,** as a step 0: "Draw the block secret, make a notice for each device of the account with a session, and keep the finished envelopes with the way to those devices (section 2.2)." Step 2 stays: every session goes. Step 4 becomes: "Request a rotation, if the account ever had an address key set of this one." *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "goes on as a claim (section 2.5)."

**Constants, for HLD §17, proposals for the owner:** `MARK_SLOTS` 128 of 8 B, `MARK_FOR` 2 years, `LINKS_A_DAY` 10, `PLAIN_A_DAY` 20, `INTRO_FOR` 7 days, `INTRO_A_DAY` 10, `ONLY_INTRODUCED_FOR` 90 days, `NEW_LINE_FOR` 90 days after a block and 30 for each newcomer, `TAKE_THERE_EVERY` one try for each address in 10 minutes, `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days. `INVITE_BUNDLE_MAX` grows by 1 KB for the personal link, which has no DHT items.

**Wire:** content types for the notice, the marks, the list and the introduction; a place for an introduction's word in the link; sync ops for an introduction, for the switch and for the hint's table; a sync op for `blocked_by`; `S`, the marks and who was told in the `Block` op; the list behind the personal link; the mark "held" in `Register`; a frame to an anchor, "take it there"; the content of the unblock object. Each with vectors, a round-trip test and a fuzz target.

**Tests that have to be there:**

- **Introductions,** with a changed app played by the test: a word used twice, after 7 days, for another V, made up; an introduction in the name of another friend, by a blocked one, by one V never wrote to; the introduction later than the newcomer; two devices of V's.
- **The hint** on real chats that people have given for it: at most one wrong line in 50 newcomers, and nothing of it in what V's devices send.
- **The link stays the same** over blocks, unblocks, a move to a new phone, a device that leaves, a restore. After a device removed as stolen it is a new one.
- **"This is Tom"** on a contact and on somebody not proven yet: blocked, told, one record, its devices on the list; undone for Ben alone, Tom hears nothing.
- **Two and three devices of V's:** a block on one while a newcomer comes in on another; an answer on one and a block on the other; two blocks at the same moment.
- **G2:** over random joins nobody who is introduced waits, is silent or is asked about.
- **G4:** V's store and everything that V's devices receive is the same for two accounts on one device and on two, but for random values.
- **Where V is, after a block:** the blocked person waits on every knock, and announces an address of their own under every tag they know: the old link's, V's old ones, the unblock's. Over a day, a second block within the hour, a restore, 30 days of notices and an unblock, no packet of V's devices comes there. The test lists every place in the code that opens a link, and fails when one is added that isn't on it.
- **G1, G2:** over random joins and blocks no contact, request or text goes without the user's own command.
- **Time:** the blocked side has the notice within 30 minutes, and the unblock within 2 minutes, while both are online.
- **Recognising:** with everything that a blocked person has, no filter, tag or frame of V's devices can be told from a stranger's once V's old tags have ended, and the same for V and the blocked person's devices.
- An unblock with somebody else's link, made with the right `s`: dropped, and the row stays.
- Two own devices, one offline: a block on one and an unblock on the other tell exactly once each.
- A stop at every step of a block, a notice, a list and an unblock: told or not told, never half.

## 9. What was dropped, and why

| | Why |
|---|---|
| **A hardware number that is sent to others** *(an owner had said yes to one)* | An iPhone has none, a changed app sends a false one, and it is a proof, for good, that this phone once held that account *(orch)*. Now the device works out by itself whether it is on V's list |
| A number in the phone's backup, and marks between all contacts *(an owner had said yes to the first)* | V's list does the same job |
| **A chat that doesn't ring until V has tapped,** for 90 days after a comeback (version 7) | An owner decided against it, and against asking V |
| **A link that a block replaces** (versions 5 to 7) | An owner wants a link that stays |
| **A note on the blocked person's device** (versions 2 to 7) | V's list does the same, and doesn't depend on the notice having arrived |
| **Proofs by the makers' chips** (versions 8 to 10: key attestation, App Attest, TPM; `office.py`, 8769e6d2) | An owner wants our own solution. They prove an app or a device, not a person, and rest on Google, Apple and whoever signs our app *(orch)* |
| **A newcomer's internet address as a sign,** seen by V's anchor | Tom has another one with a phone in his hand, his sister has the same, and the anchor would learn something of whom V has blocked |
| **A chain of people that the network finds by itself** (version 11: V – friend – friend – newcomer, `chain.py`, 7fe76ba2) | It held against Tom's accounts, but *(orch, 8197165499)* whoever has a popular link could see which newcomers have a friend in common (1 597 of 1 597; curable), a changed app of V's can always ask who knows whom (not curable: V must be able to void a word, and that is the test), and Tom could make V's friends' words void and have the app blame a friend. *A network that finds out who knows whom has to write it down, and that's what this messenger exists to avoid* |
| **A passport's chip** | It would tell people apart, not devices. But many have none or won't show it, the proofs need cryptography that a quantum computer breaks and work beyond a small phone, and a state could work out who it was |
| **Friends share whom they have blocked** | It would tell others whom V has blocked (G3), and a few people could shut somebody out everywhere |
| **V asks the friends whether they know X** | It would tell all of them that X has come to V. |
| **Friends' words as in version 7** (34106b45: one step, tables to look up an account in) | The same as the chain in small, and in a young network few newcomers share a friend with V: 1 to 16 % of strangers |
| **A quiet start for every newcomer, and a link for each person** (version 4) | An owner decided against both: nobody innocent should notice anything |
| **The network's memory of ages** *(an owner had said yes to it)* | One fingerprint can make any number of accounts old *(the helper tried it, 8193997938, 2b)*, so old accounts can be made in bulk and given away. Every device would pay for it with traffic and show collectors its address. And most people who come by a link have installed the app that very day, so "new account" says nothing about them. If ever, then as a line for V to read, and measured first |
| Monthly lists of acquaintances (alibi) | Were needed to let innocent people past a guess. No guess holds anybody back any more |
| Signs that hold somebody back | Wrong too often: two of three flagged people would be innocent (version 1, section 5). They are lines to read now |
| A shared list of blocked people | A weapon in the hands of a few, and it shows who blocks whom |
| More work for the sender | A day of a phone's work for honest people is minutes on a rented PC |
| One credential for each person | Needs somebody who issues it |

*(The models `alibi_*.py`, `signs.py`, `age.py`, `marks.py` and `pestering.py` belong to version 1 and are in its commit, 8786d61.)*

## 10. Open

1. **For the owner:** yes or no.
2. **For orch and the helper:** introductions (3.3), above all the word in a link that goes through another app, and what somebody sees who passes such a link on.
3. **Measuring the hint** needs real chats, given for it by people who agree. Until then it isn't built.
4. A joiner looks up the link's tag and connects to whoever announces it, so somebody with the link can see the addresses of the people who open it. *Cure (orch): the joiner's own anchor fetches the bundle, by "take it there".* With a public link that stays, this matters more.
5. To be measured first: section 5, and the first call by an anchor and the change to the direct way.

# Blocking: a door that sets its own price (draft)

**Status: a draft, version 16, 2026-12-30, by the Stand-in, with orch's attack on version 15 (8202442131) and its cures. orch would build version 14 (4c8e228d, 8202000536), and an owner likes it and wants it smarter still. New since then: every way in has a memory (3.1, 3.4), the line by V's own habit (3.5), and a device reads its mail before it opens the door. **It is built in two steps (section 10).** Nothing is built before an owner has said yes to it.** An owner said no to the quiet start and to a link for each person (version 4, 87293e7b), to a chat that doesn't ring until V taps (version 7, 34106b45) and to proofs by the makers' chips (version 10, 8769e6d2), and wanted something bolder than version 12 (75cc9120): *a system that does without a third party as Bitcoin does.* New is 3.4, the door. 3.3, introductions, has orch's last changes (8197369993), the hint of version 12 is gone, and the rest is the base that orch would build (8196588214).

**What an owner asked for** (2026-12-27 to 2026-12-29): a blocked person always knows it, within 30 minutes, and hears at once when it ends; the block holds on every device of the account, and new accounts are made hard; V is never asked about a new person, and nobody is kept silent; one permanent link; it works on **all systems**, and holds against a **changed app**, since the source is open.

## 1. The idea

**An office would look at a person's papers.** Without papers nobody can tell that two accounts are one person: Douceur, *The Sybil Attack* (IPTPS 2002). A device, an address, a name and an account's age can all be made up by somebody who changes the app.

**Bitcoin never asks who anybody is either. It sets a price on cheating, and the price sets itself.** So does V's door. It doesn't have to find out that a newcomer is Tom. V blocks whoever is a pest, as anywhere. If V says that this one keeps coming back, the door shuts for strangers, each time 12 times as long as the last time. **The price is paid in time and not in computing work,** since time is the one thing that nobody can rent, buy, or do in parallel: somebody with a hundred phones' computing power would come back 600 times a year if he paid in work, and 9 times if he pays in time (`turnstile.py`, 3).

**And only the ways that he uses lead to it.** Each copy of V's link says which copy it is. So the door learns by which way he comes, and everybody who comes by another one walks past: whoever a friend sends, to whom V has given the link, from a group or a profile that he hasn't used.

| | Who does it | What it does |
|---|---|---|
| **1. The account** (section 2) | V's devices, by its key | the blocked account is refused on every device, for good, whatever app it uses |
| **2. The list** (3.2) | the newcomer's own app | stops a new account on a device that V has blocked |
| **3. The introduction** (3.3) | V's friends, by passing on V's link | lets honest people past the door, always at once |
| **4. The door** (3.4) | V's own devices, all alike, from what V did | makes each comeback 12 times slower, whatever app, device or account it comes with, and only on the ways that he uses |

**Nobody has to be trusted.** The door is worked out by V's devices from V's own blocks, so a changed app of Tom's has nothing in it to change, no relay can let anybody in, and there's no list anywhere of who is who. *No chain of blocks is needed:* Bitcoin has to make strangers agree on one order of things. Here only V's own devices have to agree, and they do, since the order in which they hear of things doesn't matter.

**What it promises**, each with a test in section 8:

- **G1. Only the user blocks.** The app never blocks, declines, holds back or deletes anybody by itself, and no guess decides anything.
- **G2. V is never asked about anybody,** and nobody who is in is kept silent: they write and ring as anybody. Whoever is introduced, whom V has invited, or who is next to V comes in at once, always. Everybody else does too, as long as nobody has come back. *Who waits:* a stranger while the door is shut, who reads that and what is faster; and somebody on a device that a blocked person used before.
- **G3. Nobody is told that V has blocked somebody** but the blocked person and an app on a device of theirs. *What can be seen:* a stranger at a shut door sees that it's shut, not since when or how long. V can shut it by hand as well, and it says the same. Who has two shared links of one week can see that V's keys changed in between, as they do at a removal or a lost device too *(orch)*.
- **G4. Nobody learns who knows whom,** but what a friend tells V on purpose by an introduction, and by which copy of V's link somebody came (3.1). *The price of that (orch):* V learns that Max passed on what V had sent him. Max is told so when he gets it, and V's app shows it only at the question about Tom. A changed app of V's can read it always. And V learns nothing about anybody's devices, not even that two contacts share one.
- **G5. A person who keeps coming back as a stranger does so 9 times in the first year, four of them in the first two weeks, and then once in two months,** with any app, any number of accounts, devices and computers. V ends each with one tap. By working out the best moments: 10 at most. Besides these, **once for each other copy of V's link that he gets hold of, and twice a year for each friend of V's whom he fools.** With two public copies, one copy passed on to him and one friend fooled, that made 12 on average and 14 at most; version 14 had 19 there. If he lets accounts in quietly, waits, and V takes half of them for real people: 24 in place of 9 *(`turnstile.py`, 1, 2, 8; `ways.py`, 1, 3, 6)*. Not in these numbers: accounts that he let in as different people before the first block, and comebacks that V blocks without saying that it's him again.
- **G6. V's devices go to nobody whom V has blocked or hasn't answered,** so such a person doesn't learn V's address. *That V is there* a newcomer can see, as every contact can: their messages are acknowledged at once *(orch)*.
- **G7. V's link stays the same.** A block doesn't change it.

**What it doesn't promise:** to tell Tom from an honest stranger. Nobody can, and there's a law in it. *Whoever can't be told from Tom pays the same as Tom:* if strangers come in N times in T days and he is always at the door, then N of them are his, and an honest stranger who comes at any moment waits T/(2(N+1)) on average, by whatever rule. So no rule can keep him out and let them in. What a rule can choose is when honest people pay. **Here they pay only while somebody really keeps coming back:** if Tom gives up after one comeback, a stranger waits 2 hours at most; after two, a day. **And only those pay who come by a way that he has used:** with a Tom who never gives up, 19 % of a private person's newcomers wait in place of 62 % *(`ways.py`; how people come is assumed there)*. And V's everyday blocks of other people don't cost strangers anything *(orch)*.

## 2. Being told

### 2.1 The rule

**The blocked person is told, and nobody else.** In a request the account is only a claim (M1a §6.5, §6.9). If "blocked" went to whoever writes a name, a stranger could ask through a list of accounts and learn whom this user has blocked. So nobody hears it who hasn't proven the account.

### 2.2 At a block

In the transaction of M1a §8.5:

1. Draw a **block secret** `S` (32 random bytes), or, if the account belongs to somebody who is blocked already ("This is Tom", section 3.5), take that one's. The account gets `s = keyed_hash(S, account)`, never `S` *(the helper: with one secret for all of Tom's accounts, taking back a wrong "This is Tom" would have told Tom that he is unblocked)*. `S` goes into the `Block` op, so every own device and the backup have it. Where several `Block`s stand, the newest one's counts, as for the rest of the row (M5a §4.3).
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
- **Every copy says which copy it is.** Whenever V taps "Share my link", the app puts a mark into it, `word = keyed_hash(derive_key(WAY, a secret of V's account), n)[..16]`, for the n-th copy; each of V's devices has numbers of its own. It is the same link, all copies work for good, and V does nothing for it. V's devices keep for each number when it was shared, and by which app, if the system says so, or what V has written beside it ("my profile").
  - **Every link has a word in this place:** V's mark, a friend's introduction (3.3), or random bytes. So nobody can see from a link which it is. *Whoever takes it out or changes it has a link without a mark* (3.4).
  - **Max is told when he gets it,** in the text that the app sends along: "This link is yours. If you pass it on, *V* can see that." *(orch: it isn't enough to tell whoever opens a link, since Max is the one who is shown.)*
  - **V's app shows by which copy somebody came only at the question "Does this one keep coming back?",** never at an ordinary newcomer *(orch: the one with the link may be the pest, and then it would be a tool for finding out who talks to whom)*.
  - **The place for the word is in every link from the very first one,** filled with random bytes *(orch: a link stays for good, and without that place marks could never come later)*.
  - **Four tags in place of one:** each marked copy has one of them written in it, chosen by a secret of V's, and a link without a mark has a fifth *(orch)*. So a flood with one copy, while V is offline, hits a quarter of the others and never the introduced. They cost 5 of V's 64 places at an anchor, and introductions two more (3.3).
  - *At "Share":* "Give it to people you know. For a profile or a poster, choose *public*." Each copy that V gives to somebody who only asked for it can be Tom's.
  - *It's what people do with an address of their own for each shop,* to see who has passed it on, and to close only that one. There a stranger can see and take out the sign. Here taking it out leads to the door.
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

**Passing on V's link is the introduction.** V's friend Clara opens V's chat and taps "Share": the app does the rest. She does nothing else, and V does nothing at all.

- **One word in the link, for everybody** *(orch, 8197369993, in place of a message to V)*: `word = keyed_hash(derive_key(INTRO, V's and Clara's secret), day ‖ n ‖ account, or zeros)[..16]`, good for one person and for `INTRO_FOR` (7 days), `n < INTRO_A_DAY` (10), shared out between Clara's devices. With the account in it, if Nora is on Hushpeer already. V's link itself stays the same.
- The word goes sealed in the join, never in a knock. **V tells nobody whether it counted.**
- **Introduced people write to a tag of their own** *(orch, 8201878471, 4: an anchor holds 232 KB for the tag of a link, 17 requests, so a flood at the door would have pushed out the introduced as well while V is offline)*. It is one tag for all of them, `derive_key(INTRO_TAG, V's address key set ‖ week)[0..8]`: V's friends can make it, and it stands in the link that they share. Who only has V's plain link doesn't know it. It changes each week and at each block, with the key set, so V's devices listen on two, and on the ones before a block for 7 more days. **It counts among the tags that others know,** never among V's own: V's device doesn't ask the DHT who holds something under it, or a shared link would bring V's address to whoever announces there *(orch, 8202000536)*. *Left:* somebody whom a friend has introduced can flood it for up to two weeks, or until V's next key change.
- **V reads** "*Clara* introduced *Nora*" if the account is in the word, and "came with the link that *Clara* shared" if not.
- **Clara reads, before she shares:** "*Vera* will see that it came from you." She can take that off, and then it's a plain link.
- *Limits:* only from somebody to whom V has written. A blocked friend's introductions are void, and so are those of anybody who came in as a stranger while the door still remembers a comeback.
- **If V says of somebody whom Clara introduced that this one keeps coming back** (3.4), her introductions are a plain link's for 90 days, by themselves, and for a year from the second time on (`INTRO_REST`). V can tell her with one tap, "Somebody you sent me was *Tom*", and needn't. The app names nobody as guilty, and V isn't asked. *Clara can find out, if the door happens to be shut and Nora tells her that she had to wait. V reads that at the block, in one line (orch).*
- *What it costs in privacy:* V learns that Clara knows Nora, because Clara has told her. Nobody else learns anything, and no device writes down who knows whom.

### 3.4 The door

**Every way in has a memory.** A way is a copy of V's link (3.1), a friend's introductions, or a common group. All of them go past the door. **When V says of somebody that this one keeps coming back, the way by which that one came leads through the door from then on,** and so does every way that V's app knows him to have: the copy by which he came as Tom, and the groups that both are in. The others stay as they are.

- **A link without a mark, or with a made-up one, always leads through the door.** So it helps nobody to take the mark out.
- **What V reads:** "He came by the link that you sent to *Max* on 3 January. People who come by it wait now." For a copy given to one person the app offers a new one. **For a public copy it says the opposite:** "He looks here. A new link would bring him straight back." *(orch, `ways_attack.py`: if V shared a new one there each time and he saw it within an hour, he'd come 315 times a year in place of 10.)* A way that he hasn't used costs V one comeback at most (`ways.py`, 3).
- **In a group:** a member who writes to V alone, or calls, comes by the way "this group". Once that way leads through the door, it does for everybody in the group to whom V has never written alone, whenever they joined *(orch: 100 accounts that slept there before the first block would have come back 107 times a year)*. In the group itself they stand as every member does. "This is Tom" works on a member as on a contact. *(For M5b §9.)*
- **Never through the door:** contacts, one-time links, whoever scans V's code next to V, whose link V has opened.

**Only V's word makes it rise** *(orch, in place of every block of a stranger: people block a rude seller now and then, and with two strangers a week and one block in ten the door would have been shut for two thirds of the time without any Tom, `door_ordinary.py`)*. At a block of somebody who came in as a stranger, below the button: "**Does this one keep coming back?** Then new people whom nobody has introduced wait a little longer each time." It's the same as "This is Tom" (3.5). A plain block does nothing at the door.

**The rule.** `w` is how long the door was shut last. When V says so of somebody who came in after the last rise:

> `w = clamp(12 · w · ½^(days since the last rise / 30), 2 hours, 60 days)`, and the door is shut for strangers for `w` from now on.

So 2 hours, a day, 12 days, 60 days. *(Longer than in version 14, since far fewer people come to it.)* After 30 quiet days half of it is forgotten. The blocked one is told as ever (section 2).

- **It is worked out, not kept.** Every device of V's gets `w` from the ops that it has anyway, who came in how and of whom V said it, in the order of their times. So all have the same door, after a restore as well, and an unblock takes its part away again.
- **A device that comes on reads its mail before it opens the door.** The other devices' ops lie in its mailbox (M5a). If it can't reach one, it lets strangers in after an hour. So V's devices don't let him in a second time because one of them was off: 9 comebacks, 10 at most, in place of 16 (`ways.py`, 6).
- **A clock that runs ahead** *(orch: "a time in the future counts as now" would have kept the door shut until that day)*: the first device of V's that gets an op from the future writes down when that was, in an op of its own, and the earliest such time counts on all.
- **Accounts that he let in beforehand:** all that came in before the last rise count as one comeback. In the question at a block stands: "And send 5 others back to the door," for those who came as strangers and to whom V has written fewer than 3 messages, ticked; the others who came as strangers stand below, not ticked. **The second time that somebody V had talked with turns out to be him,** V is offered to send back everybody who has come as a stranger since the first. They aren't blocked, and hear nothing but what a stranger hears.
- **While the door remembers** (`w` halved down to not less than 2 hours), strangers come in one by one, `w` apart, a day at most. **And never more than 20 whom V hasn't answered** (`PLAIN_PLACES`). When a 21st comes, the one who has been silent longest goes back to the door, without a word to V, and only if all 20 have written, the oldest of them *(orch, 8202496790: had the 21st been turned away, 20 silent accounts of Tom's would have shut out every other stranger, without his ever being blocked)*. It costs nothing against accounts that he lets in for later: 22 to 39 comebacks a year with either rule in step 1. In all 20 come in in a day (`PLAIN_A_DAY`), drawn from those who wait, an hour's share at a time; with the ways, for each way. Whoever a friend has introduced takes none of these places.
- **Who waits** has a place with V's devices, 256 of them, a few hundred bytes each. If there are more, a draw by a secret of V's devices decides who keeps one, and at an opening who comes in. So it's no use to be first or to pick an account's number. The winner gets "you're in" by an anchor ("take it there", section 4), and the app does the rest; nobody has to come back to look.
- **What a stranger reads:** "*V* isn't taking new people just now. You'll be in by yourself. Faster: ask somebody who knows *V*." With a tap on it the stranger picks one of their own contacts, and that one gets an ordinary message with "Introduce me to *V*". If they know V, one tap does it. *Nobody's app answers by itself whether they do.* **No date** *(orch: the step would have told everybody with the link how often V has blocked, and since when)*. It's in V's answer and not behind the link, so only who tries to come in sees it.
- **What V sees:** at the block, "People who come the same way now wait a day." On the link's page, until when, how many are waiting, without their names, and "Open now". Nothing rings, and nothing is asked. *(No names, since a name would be a way to shout at V through a shut door.)*
- **"Many strangers use this link"** is a switch for a shop or a public profile, off by default: then an hour is the most. Otherwise robots alone would keep it shut (`turnstile.py`, 7).
- **"Ask me first"** stays as a switch *(3.2)*. **"Only introduced people"** of version 12 is gone: it's a door that V shuts by hand.

**What was tried** (`turnstile.py`, a model of one door, no network in it):

| Tom comes back | The door is shut in that year | Who comes to it waits, on average | At most |
|---|---|---|---|
| never | 0 | not at all | not at all |
| once | 2 hours | 1 second | 2 hours |
| twice | 0.3 % | 2 minutes | a day |
| 3 times | 3.5 % | 5 hours | 12 days |
| 4 times | 20 % | 5 days | 60 days |
| whenever he can: 9 times | always | 30 days | 60 days |

**With the ways** (`ways.py`, a year, a Tom who never gives up, finds two public copies, gets one passed on and fools a friend whenever he can):

| | Tom comes | Newcomers who wait | Average over all newcomers |
|---|---|---|---|
| *A private person:* version 14 | 19 times | 62 % | 9.5 days |
| **now** | **12 times** | **19 %** | **6.3 days** |
| *Somebody with a public profile:* version 14 | 19 times | 90 % | 14 days |
| **now** | **12 times** | **69 %** | 23 days, or 11 with 30 days at most (19 times). For a public profile that is the better choice *(orch)* |

*How people come is assumed:* private 40 % sent by friends, 35 % given the link by V, 10 % by a group, 10 % by a public copy, 5 % without a mark; public 60 % by a public copy. **orch tried to bend the draw** by collecting accounts with good numbers: with half of those waiting Tom gets 50 to 51 % of the openings.

**Where it comes from.** Tor's onion services ask for more computing work the more they are flooded, and for none otherwise (proposals 327 and 362). ERGO sets what a newcomer pays by how many have just come, so that honest people pay far less than an attacker under a large attack (Gupta, Saia, Young, arXiv 2010.06834). *Beyond Identity Creation* (arXiv 2611.06268) has every account pay in sequential time, and finds that the money it costs is below a cent for an account and month. **None of them is about one person who wants to get at one other,** and all three are paid in work. Ostra (Mislove and others, NSDI 2008) puts a price on the ways: unwanted messages use up the trust between friends along the path. It needs the whole net of friends for that; here V's own last step is enough. *New here, as far as we have found, which is no search of patents:* the price belongs to one person's door, rises only by what that person did, is paid in waiting, and only on the ways that the pest has used.

### 3.5 "This is Tom"

One tap on a contact puts the account into the record of somebody who is blocked. It is blocked and told like the first one, its marks go on the list, so **that device is used up as well,** and the door shuts for longer. Unblocking *Tom* ends it for all of them. If V guessed wrong, the other person hears "blocked", and V can undo it. **V doesn't have to be sure** who it is: whoever keeps coming back is enough.

- **A line that helps V decide, by V's own habit:** "That's the third stranger you've blocked in two days. Usually it's one in three months." It stands at the question only if so many in so short a time would be a chance of less than one in a hundred by V's own blocks of the last year. In the model it stands wrongly at 0.3 to 1.5 % of everyday blocks, less than once a year, and with a Tom from his second or third comeback on (`ways.py`, 5). It says what V did and names nobody, and V decides.
- **A line for V, and for V alone,** while V has blocked somebody in the last 90 days: "New, nobody has introduced them", at a newcomer who isn't, on the chat and on the call screen, with the button beside it; and if it is so, "came 20 minutes after you blocked *Tom*". It holds nobody back, asks nothing, and goes after 30 days, or when V taps it away.
- **Somebody else on a used-up device** (a sister, the buyer of a used phone) reads: "Ask *V* for a one-time link." That lets them in.
- *A comeback by a one-time link* is V's own invitation.
- *No guess by the way somebody writes (version 12):* since there are far more honest newcomers than Toms, it would name more innocent people than Toms *(orch, 8197369993)*. The door doesn't need it.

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
| The door, introductions and "New, nobody has introduced them", whatever app Tom has | yes | yes | yes | yes |

**Not checked yet:** the first line of "deleted and installed again" on real devices, and the keychain. *The door and introductions need nothing from the system at all.*

## 6. All of it together

| Who comes by V's link | The door is open | It is shut |
|---|---|---|
| The blocked account, any device, any app, also years later | refused, told | refused, told |
| A new account of Tom's on a device V has blocked, original app | stopped, told | stopped, told |
| A new account of Tom's, any other device, or a changed app | in, marked "New, nobody has introduced them"; one tap of V's ends it and shuts the door 12 times as long as the last time | waits |
| … that a friend of V's has sent | in, with that friend's name; twice a year for each friend | the same |
| … by a copy of V's link that he hasn't used yet | in, once for each copy | the same |
| Somebody honest by a way that Tom hasn't used | in at once | in at once |
| Somebody honest whom a friend has sent | in at once, with the friend's name | in at once |
| Somebody honest by a way that he has used, or with a link without a mark | in at once | waits, or asks a friend of V's or V |

**The list was tried** in `docs/reports/blocking-models/office.py`: somebody who looks at it daily for 90 days sees the same with nobody, 5 and 30 blocked in 455 days (112.2, 111.9 and 111.2 of 128 places stay, spread 7; changes on 6.1, 6.2 and 6.5 days; the largest step 5.4, 5.4 and 5.5 places; two different lists in one join: about 2 in 10 000 each). *Its parts about chips belong to version 10.*

## 7. What it can't do

- **Know a new person.** The first account that Tom makes comes in like any stranger's, and at each opening it may be his again.
- **Let in honest strangers while somebody floods the door.** With 1 000 accounts waiting he is drawn nearly every time. He gains nothing by it, V isn't rung more often, but strangers need an introduction or V's own invitation then. He can do that out of spite. V can leave out the word that shuts it and block each time, or tap "Open now": then it's as in version 12 *(orch)*.
- **Ways that he shuts for others:** one comeback by a public copy, and all who come by it wait; and one word of V's shuts all groups that V and Tom are both in. Nobody loses their place in a group by it *(orch)*.
- **Ways that he collects:** ten made-up people who each ask V for the link have ten copies, and each is worth one comeback. The word at "Share" (3.1) is all there is against it *(orch)*.
- **A friend who is fooled,** or helps Tom, can send him V's link, twice a year, and V sees who did.
- **An account that V has already answered stays,** also when Tom has let in several as different people before V noticed the first. Those who came as strangers stand in the question at the block, not ticked, one tap each, and are marked as new (3.5).
- *Since the link is renewed within minutes of a change, and changes come while V uses the app, somebody who watches a public link sees about six times in 90 days that V was using it just then (orch).*
- **For up to four days after a block** (`AKS_OLD_LISTEN`) V's devices still listen on the old tags, for contacts who haven't the new ones. Whoever was blocked can see in the DHT by these whether V's devices are online, since anchors announce a tag of a linked client and of one that is away differently (`IH_tag`, `IH_held`), and how many sealed messages still come under them. *Cure (orch agrees: for every old tag, always):* they are registered with the mark "held" (2.4) from the key change on, and V's device doesn't go to whoever says to hold something under them (section 4). Then only the number of messages is left, and that ends as the contacts take the new keys.
- A second block within an hour of the first waits up to an hour for its key change (`KEY_ROTATION_BATCH`).
- A blocked person who is told can start looking for a way in sooner. The owner decided so, knowing it.
- **Groups:** a blocked member still sees the group (HLD §5.6), and a new account in a group that both are in reaches V without a link (HLD §10.5). M5b has to say what V sees of it there; "This is Tom" works there as well.

## 8. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, sealed in their sessions before those are deleted; sent within 30 minutes of the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, at once, under a key that only the two sides can compute. Neither side can be recognised by it. A new account on one of their devices is stopped too, by the list behind the user's link (§5.3). |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets: "A block binds an account. Whoever comes back with new ones as a stranger waits 12 times as long each time (§5.3)."

**HLD §5.3** and D11 get section 3: a personal link that lets people in by itself and stays, with a list behind it, introductions, and the door.

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one." **M1a §8.5,** as a step 0: "Draw the block secret, make a notice for each device of the account with a session, and keep the finished envelopes with the way to those devices (section 2.2)." Step 2 stays: every session goes. Step 4 becomes: "Request a rotation, if the account ever had an address key set of this one." *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "goes on as a claim (section 2.5)."

**Constants, for HLD §17, proposals for the owner:** `MARK_SLOTS` 128 of 8 B, `MARK_FOR` 2 years, `LINKS_A_DAY` 10, `DOOR_FIRST` 2 hours, `DOOR_FACTOR` 12, `DOOR_MAX` 60 days (an hour for a link that many strangers use), `DOOR_HALF` 30 days, `DOOR_PLACES` 256, `PLAIN_PLACES` 20, `PLAIN_A_DAY` 20, `INTRO_FOR` 7 days, `INTRO_A_DAY` 10, `INTRO_REST` 90 days and a year, `WAY_TAGS` 4 and one, `NEW_LINE_FOR` 90 days after a block and 30 for each newcomer, `TAKE_THERE_EVERY` one try for each address in 10 minutes, `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days. `INVITE_BUNDLE_MAX` grows by 1 KB for the personal link, which has no DHT items.

**Wire:** content types for the notice, the marks, the list and the introduction; a place for an introduction's word in the link; how somebody came in (`ContactAdded`), and sync ops for the switches, for the door shut or opened by hand, for a time heard from the future and for who waits; the answer "not before" and "you're in"; a sync op for `blocked_by`; `S`, the marks and who was told in the `Block` op; the list behind the personal link; the mark "held" in `Register`; a frame to an anchor, "take it there"; the content of the unblock object. Each with vectors, a round-trip test and a fuzz target.

**Tests that have to be there:**

- **Introductions,** with a changed app played by the test: a word used twice, after 7 days, for another V, made up; an introduction in the name of another friend, by a blocked one, by one V never wrote to; the introduction later than the newcomer; two devices of V's.
- **The ways:** a mark taken out, made up, of another V, of a number not given yet, after a restore; two of V's devices that share at the same time; a way used by Tom leads to the door on all of V's devices, and no other one does; a member to whom V has never written goes through it, whenever they joined; the app offers no new link for a public copy; no two links can be told apart by what they are.
- **The door:** the constants against `turnstile.py`; the same door on three devices with the ops in any order, twice, after a restore, after an unblock; a changed app that comes as often as it can from many accounts, over 400 days of the simulator, 10 times a year at most by one way; a year of everyday blocks, and the door never shuts; 200 requests to the link's tag while V is offline, and an introduced one comes through; nobody introduced ever waits; the clock of a device of V's set back and forward; more than 256 waiting; no name of somebody who waits is shown or logged.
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
| **More work for the sender,** also as the price at the door | A day of a phone's work for honest people is minutes on a rented PC. With a hundred phones' power Tom would come back 600 times a year in place of 9 (`turnstile.py`, 3), and an old phone would pay with its battery |
| **A hint by the way somebody writes** (version 12, 3.5) | More innocent people than Toms would be named *(orch)*. Tried on our own posts: 65 % found, 16 % wrong with 400 words |
| **Proof that somebody belongs to the network, by chance walks over friendships** (after SybilLimit, IEEE S&P 2008) | It bounds how many false accounts get in for each friendship with an honest person, some ten each. That helps against an army, not against one person who has real friends of his own. And it needs traffic from everybody all the time |
| **Anonymous lists of blocked people** (SNARKBlock, eprint 2021/1577; for chat groups, arXiv 2511.03486) | They stop who has one identity for good. Both take it from an issuer who sees to that |
| **A door that every block of a stranger shuts, and a date on it** (version 13) | orch, 8201878471: 3.4 |
| **A door that adapts to how many strangers V keeps** | Tried: on a busy link robots shut it, fewer people were kept, and so it shut for longer and longer. A switch does it |
| One credential for each person | Needs somebody who issues it |

*(The models `alibi_*.py`, `signs.py`, `age.py`, `marks.py` and `pestering.py` belong to version 1 and are in its commit, 8786d61.)*

## 10. The order, and what is open

**Two steps** *(orch, 8202442131, and the Stand-in)*, since how people really come decides nearly all of the ways' numbers, and nobody knows it yet:

1. **First:** sections 2 to 4 without the ways: the account, the list, introductions, the door with version 14's constants (10 minutes to 30 days), reading the mail first, the line by V's habit, and the place for the word in every link.
2. **Then the ways,** with 2 hours to 60 days, once people in the friend test have said how they came to each other. No link changes for it.

**Open:**

1. **For the owner:** yes or no.
2. **For orch and the helper:** the ways (3.1, 3.4), what a mark tells to whom, the line by V's habit, and the rule of 3.4 written a second time from the text alone.
3. `DOOR_FIRST` and `DOOR_MAX`: 2 hours and 60 days, or shorter for a public profile (3.4).
4. A joiner looks up the link's tag and connects to whoever announces it, so somebody with the link can see the addresses of the people who open it. *Cure (orch): the joiner's own anchor fetches the bundle, by "take it there".* With a public link that stays, this matters more.
5. **Do people understand "Does this one keep coming back?"** Five who have never heard of this, with a paper version, before the constants are final *(orch)*.
6. To be measured first: section 5, and the first call by an anchor and the change to the direct way.

# M5c: blocking. No key, no entry

**Status: approved. An owner said "Yes, build it" on 2026-12-30, to version 18, by the Stand-in with orch's cures (8203037604).** The pieces and who builds them are in `docs/briefs/M5c-blocking.md`. orch on version 18: "it holds. Yes from my side to all of it" (8203274609, with 6 000 random histories of its own). On version 17: "the best version by far, and simpler than all before it", and yes to all of it once two holes are closed. They are: a silent second account no longer keeps a key alive, and V reads one line when a key dies that others have. New besides: every key that an account has used is closed with it, and the door's rule can be proven (3.6).

**What an owner asked for** (2026-12-27 to 2026-12-29): a blocked person always knows it, within 30 minutes, and hears at once when it ends; the block holds on every device of the account, and new accounts are made hard; V is never asked about a new person, and nobody is kept silent; one permanent link; it works on **all systems**, and holds against a **changed app**, since the source is open.

## 1. The idea

**Until version 16 we made Tom wait. Now he needs a key.** Every copy of V's link is a key of its own, which only V's devices can make. A made-up one opens nothing. The one by which Tom came is dead from the moment V blocks him. So he doesn't come back by being patient or by having many computers: **somebody has to give him another key,** and V sees whose it was. The door that shuts for longer each time is left for keys that stand in public, where anybody can take one.

**An office would look at a person's papers.** Without papers nobody can tell that two accounts are one person: Douceur, *The Sybil Attack* (IPTPS 2002). A device, an address, a name and an account's age can all be made up by somebody who changes the app.

**Bitcoin never asks who anybody is either. It sets a price on cheating, and the price sets itself.** So does V's door. It doesn't have to find out that a newcomer is Tom. V blocks whoever is a pest, as anywhere. If V says that this one keeps coming back, the door shuts for strangers, each time 12 times as long as the last time. **The price is paid in time and not in computing work,** since time is the one thing that nobody can rent, buy, or do in parallel: somebody with a hundred phones' computing power would come back 600 times a year if he paid in work, and 9 times if he pays in time (`turnstile.py`, 3).

**And only public links that he has used lead to it.** Whoever has a key from V or a friend walks in.

| | Who does it | What it does |
|---|---|---|
| **1. The account** (section 2) | V's devices, by its key | the blocked account is refused on every device, for good, whatever app it uses |
| **2. The list** (3.2) | the newcomer's own app | stops a new account on a device that V has blocked |
| **3. The keys** (3.1, 3.3) | V's devices, and V's friends for people they send | let in whoever has one, at once. The one by which Tom came is dead from the block on, and each other one that he has or gets works once |
| **4. The door** (3.4) | V's own devices, all alike, from what V did | for public links only: makes each comeback 12 times slower, whatever app, device or account it comes with |

**Nobody has to be trusted.** The door is worked out by V's devices from V's own blocks, so a changed app of Tom's has nothing in it to change, no relay can let anybody in, and there's no list anywhere of who is who. *No chain of blocks is needed:* Bitcoin has to make strangers agree on one order of things. Here only V's own devices have to agree, and they do, since the order in which they hear of things doesn't matter.

**What it promises**, each with a test in section 8:

- **G1. Only the user blocks.** The app never blocks, declines, holds back or deletes anybody by itself, and no guess decides anything.
- **G2. V is never asked about anybody,** and nobody who is in is kept silent: they write and ring as anybody. Whoever has a key that no pest has used comes in at once, always. *Who doesn't:* somebody with a key that a pest has used up, who reads how to get another one; a stranger by a public link while the door is shut; and somebody on a device that a blocked person used before.
- **G3. Nobody is told that V has blocked somebody** but the blocked person and an app on a device of theirs. *What can be seen:* a stranger at a shut door sees that it's shut, not since when or how long. V can shut it by hand as well, and it says the same. *Two people who have the same copy:* if one is in, and the other reads that it doesn't work any more, they can guess at a block *(orch)*. Who has two shared links of one week can see that V's keys changed in between, as they do at a removal or a lost device too *(orch)*.
- **G4. Nobody learns who knows whom,** but what a friend tells V on purpose by an introduction, and by which copy of V's link somebody came (3.1). *The price of that (orch):* V learns that Max passed on what V had sent him. Max is told so when he gets it, and V's app shows it only at the question about Tom. A changed app of V's can read it always. And V learns nothing about anybody's devices, not even that two contacts share one.
- **G5. If V has no public link, a blocked person comes back only by another key:** once for each copy that he has or gets *(orch: if V has sent him the link twice, by two apps, the second copy is still good)*, once for each group that both are in, and twice a year for each friend of V's whom he fools. **With none of these, never again,** with any app, any number of accounts, devices and computers. *(`keys.py`, a year: one key, one group and one friend make 4 comebacks; version 14 had 19.)*
  **By a public link** he comes 9 times in the first year, four of them in the first two weeks, and then once in two months; by working out the best moments 10 at most. Each comeback ends with one tap of V's. *Not in these numbers:* accounts that he let in as different people before the block, and comebacks that V blocks without saying that it's him again.
- **G6. V's devices go to nobody whom V has blocked or hasn't answered,** so such a person doesn't learn V's address. *That V is there* a newcomer can see, as every contact can: their messages are acknowledged at once *(orch)*.
- **G7. V's link stays the same.** A block doesn't change it.

**What it doesn't promise:** to tell Tom from an honest stranger at a public link. Nobody can, and there's a law in it. *Whoever can't be told from Tom pays the same as Tom:* if strangers come in N times in T days and he is always at the door, then N of them are his, and an honest stranger who comes at any moment waits T/(2(N+1)) on average, by whatever rule. **The only way round it is to know something about people that Tom can't have. A key is that:** who has one from V or a friend is no stranger. A public link can't say it of anybody.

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
- **What was written before a block isn't sent any more** *(orch's implementor)*. What V wrote to the account before its newest block, and nobody acknowledged, stays in V's chat as not delivered, and goes out by no way after an unblock either. That holds on a device, too, that hears of the block only when it is over.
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
- **Every copy is a key.** Whenever V shares the link, the app writes a word of 16 B into it that only V's devices can make: 2 bits for the kind and 30 bits drawn at random, under a mask, and a tag of 12 B: `tag = keyed_hash(derive_key(INVITE_KEY_TAG, the link's key secret), the 4 bytes)[..12]`, `mask = keyed_hash(derive_key(INVITE_KEY_MASK, the same secret), tag)[..4]`, and the word is `(the 4 bytes ^ mask) ‖ tag`. The 4 bytes are one number, big-endian, with the kind on top: 0 is given, 1 public, 2 and 3 are for later and count as made up. The labels are `hushpeer/v1/invite/key-tag` and `…/key-mask` *(orch: two separate keys; and drawn, not counted, since a device that is restored from the words alone doesn't know how far it had counted. That any two of 1 000 copies are alike has a chance of 0.05 %)*. So every device of V's knows a real one and its kind without any list, also after such a restore, and nobody else can tell anything from it. *The key secret is drawn with the link and stands beside its seed (it never follows from the seed, which everybody with the link has; orch), in the sync and in the backup, so it comes back with the link, and goes with it when a stolen device closes the link.* For V it's one link: all copies work for good, and there's nothing to keep in order.
  - **To somebody or in public?** What V sends in a chat or by another app is to somebody. What is printed, saved as a picture or copied for a profile is public from the start *(orch)*, and V reads so there. The code on V's screen, for somebody who stands beside V, is a new one each time.
  - **What V reads about a copy later:** the day and the app by which it was shared, if the system says so, and the name, if it was sent in Hushpeer or if V has written one beside it, which nobody has to. It stands in an op, `LinkShared`, so all of V's devices have it. After a restore from the words alone it only says "a link that you shared before".
  - **A made-up word opens nothing,** nor does a link without one. **Every link has a real key from the very first one that any app makes** *(not random bytes as in version 16: those would have had to be let in for ever, and Tom would come by them)*.
  - **A dead key and a made-up one get the same answer,** in the same time: "This link doesn't work any more. Ask whoever gave it to you for a new one." So nobody learns from it that somebody was blocked.
  - **Max is told when he gets it,** in the text that the app sends along: "This link is yours. If you pass it on, *V* can see that." *(orch: it isn't enough to tell whoever opens a link, since Max is the one who is shown.)*
  - **V's app shows by which copy somebody came only at the question "Does this one keep coming back?",** never at an ordinary newcomer *(orch)*.
  - **Tags:** four for keys, chosen by a secret of V's and written into the copy, so that a flood with one copy hits a quarter of the others *(orch)*. Introductions have two of their own (3.3).
  - *Where it comes from:* a reference that can't be made up, that can be passed on, and that shows who passed it, is an old idea for programs (capabilities; Horton, Miller and others, HotSec 2007). People do the same by hand with an e-mail address for each shop. WhatsApp was testing a key for a first message in December 2026, one for everybody; as we read the reports, somebody who is to be kept out can only be so by changing it for all.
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

- **One word in the link, for everybody** *(orch, 8197369993, in place of a message to V)*: `word = keyed_hash(derive_key(INTRO_WORD, reintro_secret ‖ Clara's tag_key), V ‖ day ‖ n ‖ account)[..16]`, good for one person and for `INTRO_FOR` (7 days), `n < INTRO_A_DAY` (10), shared out between Clara's devices. With the account in it, if Nora is on Hushpeer already. V's link itself stays the same.
  - *Exactly (the Stand-in, 2026-12-30, with orch's additions, 8204649497):* `reintro_secret` is that of V's and Clara's contact (M5a §6.3), which all their devices have; `tag_key` is that of Clara's address key set of the day; `V` is V's account id, 32 B; `day` is whole days since 1970, UTC, u32 big-endian; `n` is one byte, 0 to 9; `account` is Nora's id, 32 B, or 32 zero bytes. **V's id has to be in it:** the secret is the same in both directions, and else a word that Clara made for V's link would pass on Clara's own link as an introduction by V.
  - **The day is Clara's,** so V takes the 7 days before today, today, and tomorrow's, nine values in all: her clock may run a little ahead *(orch)*. The labels' strings stand in `docs/spec/M5c-layouts.md`, section 1.
  - **A device of Clara's that was stolen** keeps `reintro_secret`, which nobody changes at a revocation (M5a §3.3). But Clara's remaining devices make a new key set at once, and the thief doesn't get it. V takes a word under Clara's newest set, or under the one before it, for `INTRO_FOR` after the change and **only if both name the same manifest:** a revocation raises its number, a mere block of Clara's doesn't. So a thief's words end the moment that V hears of Clara's new set. *(In place of orch's "some days without introductions after a revocation, unless they name the account": the thief can name one as well.)* **Left:** until V has that set, minutes if both are online, the thief can introduce in Clara's name, and V reads her name there.
- The word goes sealed in the join, never in a knock. **V tells nobody whether it counted.**
- **Introduced people write to a tag of their own** *(orch, 8201878471, 4: an anchor holds 232 KB for the tag of a link, 17 requests, so a flood at the door would have pushed out the introduced as well while V is offline)*. It is one tag for all of them, `derive_key(INTRO_TAG, V's tag_key ‖ week)[0..8]` (`tag_key` of the address key set, 32 B; `week` is the day above divided by 7, u32 big-endian): V's friends can make it, and it stands in the link that they share. Who only has V's plain link doesn't know it. It changes each week and at each block, with the key set, so V's devices listen on two, and on the ones before a block for 7 more days. **It counts among the tags that others know,** never among V's own: V's device doesn't ask the DHT who holds something under it, or a shared link would bring V's address to whoever announces there *(orch, 8202000536)*. *Left:* somebody whom a friend has introduced can flood it for up to two weeks, or until V's next key change.
- **V reads** "*Clara* introduced *Nora*" if the account is in the word, and "came with the link that *Clara* shared" if not.
- **Clara reads, before she shares:** "*Vera* will see that it came from you." She can take that off, and then it's a plain link.
- *Limits:* only from somebody to whom V has written. A blocked friend's introductions are void, and so are those of anybody who came in as a stranger while the door still remembers a comeback.
- **If V says of somebody whom Clara introduced that this one keeps coming back** (3.4), her introductions don't count for 90 days, by themselves, and for a year if somebody comes by her again after that word (`INTRO_REST`). V can tell her with one tap, "Somebody you sent me was *Tom*", and needn't. The app names nobody as guilty, and V isn't asked. *Clara can find out, if the door happens to be shut and Nora tells her that she had to wait. V reads that at the block, in one line (orch).*
- *What it costs in privacy:* V learns that Clara knows Nora, because Clara has told her. Nobody else learns anything, and no device writes down who knows whom.

### 3.4 When a pest has used a key

**A block closes the key by which the blocked one came, whoever else has it. That's the whole rule for keys that V has given to somebody.** No question, no exception, and so nothing that Tom could use. *(In version 17 a key stayed alive if somebody else had come by it. orch let in a second account of Tom's that says nothing, and then came back 57 times in 57 days. orch's cure was to count only those to whom V has written. This one needs no such count, and `rule.py` has it as a law: nothing that a newcomer does opens anything.)* If one account has come by two keys, both are closed *(Stand-in)*. **Somebody who is in already uses up no further key:** V's device answers "you're in" and writes no op *(orch: else one account could go through the copies of Max, Anna and Ben, and one block would kill all three)*. So only two of V's devices that haven't heard of each other can have two.

- **If others have come by the same copy,** or V has sent it to a group chat, V reads one line at the block: "The link that you shared on *3 January, by WhatsApp,* stops working. Send a new one?" *(orch)* Else V reads nothing: it was his own.
- **And "Send these back as well?"** with those who came by the same copy and to whom V has written fewer than 3 messages, ticked; the others stand below, not ticked. They aren't blocked, and need another key. So accounts that Tom let in beforehand go in the same tap.

**For the other three kinds of key only V's word counts** *(orch: people block a rude seller now and then, and that must not shut anything for others)*. At a block of somebody who came by one: "**Does this one keep coming back?**" It's the same as "This is Tom" (3.5).

| The key by which he came | What happens to it | Who else is hit |
|---|---|---|
| **given by V to somebody** | dead at any block, for as long as that block stands. V can send Max a new one with a tap | whoever has a copy of it and hasn't come yet: asks Max |
| **a common group** | at V's word: whoever V has never written to alone can't write to V alone, whenever they joined *(orch)*. In the group they stand as ever, V can write to them, and there's "Let members write to me again" *(orch: V may be the one who runs the group)* | new members, until V writes or opens it |
| **a friend's introduction** | at V's word: that friend's introductions don't count for 90 days, and for a year if somebody comes by them again after that word. V can tell the friend with a tap, and needn't | who is sent by that friend meanwhile |
| **a public copy** | at V's word: leads through the door. "He looks here. A new link would bring him straight back." *(orch: 315 times a year, if V shared a new one there each time)* | strangers by a public copy that he has used, while the door is shut |

*A given copy that V has pasted in public by hand:* V reads "4 others came by it", and one tap makes it a public one.

**The door, for public copies that he has used.** Each word of V's shuts it for a time of its own:

> **`w` = 12 times the longest `w` of all words after which this account came, each halved for every 30 days since;** at least 2 hours, at most 60 days. Words after which it didn't come, since it was there already, count once and not 12 times. The door is shut while any of these times runs, and "Open now" ends them all.

So 2 hours, a day, 12 days, 60 days, for a Tom who comes back each time. Three accounts of his that V sweeps out in one go count as one comeback.

**Exactly** *(written so that a second program can be made from it)*:

- **The answer comes from the whole set of ops, and "now" is the clock of the device that is asked.** A time that is later counts as now. *(So a word from a clock that runs ahead shuts at once, orch, 8230980270.)*
- A **word** is a block that stands and has "this one keeps coming back". **Each such op is a word of its own,** also when two of V's devices blocked the same account at different times *(Stand-in, 2026-12-30: with the newest one alone, as in version 18's `rule.py`, a second word could end a 60-day door some hours sooner)*. The same op heard twice is one.
- **While a block stands, every way in that is known of its account counts, whenever that was** *(orch, 8237161753)*. By a device of V's that is ahead he came "tomorrow", and one that hadn't heard of the block may have let him in after it, which is a comeback like any other.
- A **word at the door** is one about an account that has come by a public copy. Only these make up the door; for friends and groups every word counts, by the way that the account has come *(orch, 8204451207)*.
- The words at the door are taken in the order of their times, and those of the same millisecond in the order of their op ids. For a word at `t`: `w = min(60 days, max(2 hours, f · halved(w', t − t')))` over all words `(t', w')` before it, with `f = 12` if the account **came after that word**, else 1. It did if one of its comings by a public copy was at or after `t'`, or has an op with a counter that is at least that word's. *One of them, not the last: else a further way in could take the factor away (orch, 8231174653).* *(All terms together, not only the last word's.)*
- It shuts from `t` until `t + w`, unless an "Open now" has ended it: one ends exactly the words whose op id is below its own, whatever the times say.
- `halved(w, gap)` in whole milliseconds: `k` whole times 30 days, `d` whole days and `p` milliseconds are in the gap. `T[d] = round(2^30 · 2^(−d/30))` for d = 0 to 30. Then `((w >> k) · (T[d] − ((T[d] − T[d+1]) · p div 86 400 000))) >> 30`. The straight line lies a little above the curve, so but for rounding (under 3 ms) the door never opens sooner than the rule says *(orch)*.
- **A friend's introductions** rest for 90 days from each word about somebody whom they sent, and for 365 days if that one came by them after an earlier such word, in the same sense: by the time **or by the counter** of one of their comings by that friend. The order of the words is that of the door. So two whom V sweeps out in one go count as once.
- **A group** is closed if there's a word about somebody who came by it, and no "Let members write to me again" with a higher op id than the last such word. *(Whoever came at the moment of a word came after it: ties go against the one who comes back.)*
- **A given key** is closed by any block that stands, of any account that has ever come by it, whatever the times are.
- **A public copy** leads to the door from the first word on about somebody who has ever come by it.
- An unblock takes the blocks that it names out of all this.
- **What all this needs has to outlive the contact.** A block deletes the contact, and another device or a backup may never have had it. So the op `Block` carries every way and time by which that account came, as far as the device that writes it knows them, and a way that a device hears of later, of an account that is blocked already, is kept as well. Else a restored device would find the block and no key to close, and Tom's link would work again *(orch, 8203949912)*.
- **A new copy** gets a number that this device doesn't know yet, of this link or of one before it, or it could be born dead *(orch)*.

*(Stand-in: version 17 kept one `w` and a "last rise". That did the same for everything that we had tried, but in rare orders one more word opened the door a little sooner. Written like this it can't, and that can be proven, 3.6.)*

- **It is worked out, not kept,** from ops that V's devices have anyway: who came by which key, and of whom V said what, in the order of their times. So all have the same, after a restore as well, and an unblock takes its part away again.
- **A device that comes on reads its mail before it lets strangers in.** If it can't reach a mailbox, it does so after an hour. 9 comebacks with two devices, 10 at most, in place of 16 (`ways.py`, 6).
- **A clock that is wrong** *(orch, 8230980270)* opens nothing. No device corrects another one's time: a word from the future counts as now on whoever hears it, and "Open now" goes by what the device has heard and not by the time.
- **Accounts that he let in beforehand by a public copy** stand in the question as well, as above. *(With 5, 10 and 20 silent ones that V doesn't sweep he comes 14, 19 and 29 times in the first year in place of 9.)* **The second time that somebody V had talked with turns out to be him,** V is offered to send back everybody who has come by that key. They aren't blocked, and need another one.
- **At an opening everybody who waits comes in,** up to 20 a day (`PLAIN_A_DAY`), drawn. V gets **one notification** for all who come in at the same opening, "7 new people by the link on *my profile*" *(orch)*. It rings, and so does whatever they write. *(Stand-in, 2026-12-30: version 18 let them in one by one, a day apart, for as long as the door remembered. Tom is in that draw. Whoever wasn't drawn before him waited through the next closing as well, and `keys.py`, which lets in everybody at once, didn't show it. `waiting.py` does, for 30 strangers a year and a Tom who never gives up:*

| | Tom comes by a public copy | Strangers wait, on average | One in ten longer than | The longest |
|---|---|---|---|---|
| **20 a day, now;** Tom has 1 or 5 places | 8.7 times | **28 days** | 55 days | 61 days |
| one by one, 1 place | 8.3 times | 80 days | 196 days | 510 days |
| one by one, 5 places | 8.4 times | 277 days | 692 days | some never |
| 20 a day, 20 places | 8.7 times | 46 days | 107 days | 278 days |
| 20 a day, 200 places | 8.7 times | 473 days | 1 153 days | some never |

  *So it cost honest people months and Tom next to nothing.)* **What is left:** a Tom who fills the queue with accounts of his keeps strangers out, by a public copy that he has used, for as long as he goes on. They come in by a friend or by a link from V, and "Open now" is there. With 195 strangers a year they wait 51 days on average, as more than 20 are waiting at an opening.
- **The door remembers a comeback** while the largest `w` of all words at the door, each halved by the time since, is still 2 hours or more, up to 215 days after the last one, whether it's open or not. "Open now" doesn't change that: the next comeback shuts it for as long as if V hadn't opened it.
- **Never more than 20 by one public copy whom V hasn't answered** (`PLAIN_PLACES`). When a 21st comes, the one who has been silent longest goes back, without a word to V *(orch)*.
- **Who waits** has a place with V's devices, 256 of them, a few hundred bytes each. A draw by a secret of V's devices decides who keeps one, and at an opening who comes in. The winner gets "you're in" by an anchor ("take it there", section 4); nobody has to come back to look. *orch tried to bend the draw:* with half of those waiting Tom gets 50 to 51 %.
- **What a stranger reads:** "*V* isn't taking new people just now. You'll be in by yourself. Faster: ask somebody who knows *V*." **No date** *(orch)*.
- **"Ask somebody who knows V":** the stranger picks one of their own contacts, and that one gets an ordinary message with "Introduce me to *V*". If they know V, one tap does it. If not, they can pass it on to one who might, by hand, two steps at most. V sees the name of the friend who introduces, and that friend answers for it. *Nobody's app says by itself whether they know V.*
- **What V sees:** on the link's page each public copy, open or shut, how many wait, without their names, and "Open now". Nothing rings, and nothing is asked. *(No names, since a name would be a way to shout at V through a shut door.)*
- **"Ask me first"** stays as a switch *(3.2)*.

**What was tried** (`keys.py`, a year, a Tom who never gives up; one key of somebody's reaches him, he fools one friend whenever he can, one common group):

| | Tom comes | Newcomers who wait | Average over all | Need another key |
|---|---|---|---|---|
| Version 14, some public copies | 19 times | 62 % | 9.5 days | |
| Version 16, the same | 12 times | 19 % | 6.3 days | |
| **Now, the same** | **13 or 14 times**, 9 or 10 of them by the public copies | **9 %** | **2.8 days** | 5 % |
| **Now, no public copy** | **4 times** | **none** | **0** | 5 % |
| Now, most people come by a public copy | 13 or 14 times | 60 % | 18.5 days | 4 % |

*These numbers let in everybody who waits at an opening. With more than 20 of them it takes longer: in the last line, where 195 strangers a year come by a public copy, about twice as long (`waiting.py`).*

*How people come is assumed:* 40 % sent by friends, 40 % given the link by V, 10 % by a group, 10 % by a public copy; without public copies 45, 45 and 10 %; in the last line 65 % by a public copy.

**The door's constants** were compared with 299 others, over Toms of all kinds (assumed: 40 % give up after one comeback, 10 % never). Three were better in both, comebacks and waiting, by 5 % at most.

| Tom comes back by a public copy | The door is shut in that year | Who comes to it waits, on average | At most |
|---|---|---|---|
| once | 2 hours | 1 second | 2 hours |
| twice | 0.3 % | 2 minutes | a day |
| 3 times | 3.5 % | 5 hours | 12 days |
| 4 times | 20 % | 5 days | 60 days |
| whenever he can: 9 times | always | 30 days | 60 days |

**Where it comes from.** Tor's onion services ask for more computing work the more they are flooded, and for none otherwise (proposals 327 and 362). ERGO sets what a newcomer pays by how many have just come, so that honest people pay far less than an attacker under a large attack (Gupta, Saia, Young, arXiv 2010.06834). *Beyond Identity Creation* (arXiv 2611.06268) has every account pay in sequential time, and finds that the money it costs is below a cent for an account and month. Ostra (Mislove and others, NSDI 2008) puts a price on the paths of trust between friends, and needs the whole net of friends for it. **None of them is about one person who wants to get at one other.** *New here, as far as we have found, which is no search of patents:* keys that tell their owner who passed them on, together with a door that belongs to one person, is paid in waiting, and stands only before keys that are public.

### 3.5 "This is Tom"

One tap on a contact puts the account into the record of somebody who is blocked. It is blocked and told like the first one, its marks go on the list, so **that device is used up as well,** and the door shuts for longer. Unblocking *Tom* ends it for all of them. If V guessed wrong, the other person hears "blocked", and V can undo it. **V doesn't have to be sure** who it is: whoever keeps coming back is enough.

- **A line that helps V decide, by V's own habit:** "That's the third stranger you've blocked in two days. Usually it's one in three months." It stands at the question only if so many in so short a time would be a chance of less than one in a hundred by V's own blocks of the last year. In the model it stands wrongly at 0.3 to 1.5 % of everyday blocks, less than once a year, and with a Tom from his second or third comeback on (`ways.py`, 5). It says what V did and names nobody, and V decides.
- **A line for V, and for V alone,** while V has blocked somebody in the last 90 days: "New, nobody has introduced them", at a newcomer who isn't, on the chat and on the call screen, with the button beside it; and if it is so, "came 20 minutes after you blocked *Tom*". It holds nobody back, asks nothing, and goes after 30 days, or when V taps it away.
- **Somebody else on a used-up device** (a sister, the buyer of a used phone) reads: "Ask *V* for a one-time link." That lets them in.
- *A comeback by a one-time link* is V's own invitation.
- *No guess by the way somebody writes (version 12):* since there are far more honest newcomers than Toms, it would name more innocent people than Toms *(orch, 8197369993)*. The door doesn't need it.

### 3.6 The rule as a program, and its laws

**`rule.py` is the whole rule in 40 lines,** without a state of its own: from the ops to "in", "wait" or "new key" for each key. All clocks are right in it. The product (`crates/hp-identity/src/door.rs`) keeps laws 1, 2, 4, 5 and 7 on 6 000 histories of its own, wrong clocks included, and gives the reference's answers in its 317 cases at 5 736 moments, to the millisecond (`reference/vectors/m5c-door-ridc-inputs.kat`, `tests/vectors/door-answers.kat`). These hold on all histories with one or two people, a third of those with three, and 42 000 with up to eight (about 228 000):

1. Any order of the ops, also twice, gives the same answer on every device.
2. **A key that no blocked person has used is always open.** The one exception: a blocked friend's introductions are void, by whatever way that friend came (3.3).
3. **A given key by which a blocked person came is dead,** whoever else has it.
4. **Nothing that a newcomer does opens anything:** no second account, no second key *(orch)*.
5. **One more word of V's never opens anything.**
6. Taking a word back leaves nothing of it.
7. Only a public link ever makes anybody wait, and the door is never shut longer than 60 days after V's last word. *The door, that is: who isn't among the 20 of a day waits for the next, and Tom may have come by then.*
8. A friend rests 90 days, and a year if somebody comes by them again after a word.
9. The same word from a second of V's devices never opens anything.
10. "Open now" opens every public link, and "Let members write to me again" a group.

**4 and 5 are also proven, for any number of people and words.** Each `w` is the largest of some terms, and each term grows with the `w` before it. A further word only adds terms, and coming later only makes a 1 into a 12. So, going through the words in the order of their times, no `w` ever gets smaller by either, and the door is shut at least whenever it was before.

**A second program was made from this text alone** (orch's reference, `docs/reports/M5c-rule-reference.md` on `orch/ref-sessions`): the same words for all keys, and with the readings that now stand under "Exactly" the same answers in 1 500 histories.

*The check was checked:* fourteen mistakes put into the rule on purpose are all found, one of them version 18's own (only the newest of two words about one person). Version 17's rule breaks three of these laws. **orch's attack, 57 comebacks in 57 days: none now.** The best that Tom gets out of a public copy by working out his moments, in 4 000 ways of timing: 9 times in a year, no more than by coming whenever he can.

### 3.7 Before V has answered, and afterwards

**A first message can't hurt.** From somebody who came by V's link and whom V hasn't answered yet:

- it arrives and rings as any other. **Pictures and link previews are covered** until V taps them, for everybody, always, on V's device alone. *(Bumble blurs what its program takes for a nude picture. Ours needs no program that looks at pictures.)*
- **three calls an hour,** and 30 messages a day. The fourth call rings on their side as one that nobody picks up *(orch: or the limit would tell them that they haven't been answered)* *(for the owner: a limit nobody honest should notice; not the quiet start of version 4)*.
- **"Block" stands on the ringing screen itself** and on the notification, so V doesn't have to open the chat.

**The record.** All that belongs to one blocked person stands in one place on V's devices: the accounts, when each came and by which key, the messages and calls. V can keep it when blocking (ticked), and hand it on as a file: for the police, a lawyer, a friend. People who are being pestered need that, and blocking takes it from them elsewhere (Goyal and others, CHI 2022, arXiv 2202.11168, on what they need for a report). *It proves nothing by itself: V's device could have written it. It says so.*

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
- **How long a first contact takes** *(the first-contact helper, 8203139203, in the simulator, on this PC's numbers; no phone was measured)*: some 13 s without a direct way, since four steps follow each other, each with its postage and its mixing delay. A permanent link takes the slow way today as well, so hiding the address costs nothing against today *(by reading)*. **Two cures, and neither touches the postage or the delay:** the newcomer sends its papers right after the request (about 9 s in the trial, nothing new on the wire), and then a relayed line (4.3 s in the trial by one relay; *orch: it has to go by two, so that the newcomer's address is hidden too,* still to be measured). V's side opens that line, and only after a stamped request. It closes once the papers are through, and what follows goes as bundles until V has answered, so a stranger can't measure anything on it *(orch agrees)*. **V's papers wait for V's answer all the same.** One-time links keep the direct way: there V has chosen the person.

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

| Who comes | What happens |
|---|---|
| The blocked account, any device, any app, also years later | refused, told |
| Tom's new account on a device V has blocked, original app | stopped, told |
| Tom's new account, any app, with the link by which he came | the key is dead, however many accounts he let in by it |
| … with a second copy that he had beforehand | in, once |
| … with a link without a key, or a made-up one | opens nothing |
| … with a key that V gave to somebody else | in, once. Then that key is dead, and V sees which copy it was |
| … sent by a friend of V's whom he fools | in, twice a year for each friend, with that friend's name |
| … from a group that both are in | in, once for each group |
| … by a public copy | in, and each time the door shuts 12 times as long |
| Somebody honest with a key from V or a friend | in at once |
| Somebody honest by a public copy | in at once; waits, if Tom has used that copy and the door is shut |

**The list was tried** in `docs/reports/blocking-models/office.py`: somebody who looks at it daily for 90 days sees the same with nobody, 5 and 30 blocked in 455 days (112.2, 111.9 and 111.2 of 128 places stay, spread 7; changes on 6.1, 6.2 and 6.5 days; the largest step 5.4, 5.4 and 5.5 places; two different lists in one join: about 2 in 10 000 each). *Its parts about chips belong to version 10.*

## 7. What it can't do

- **Know a new person at a public link.** There he comes in like any stranger, and at each opening it may be his account again. With 1 000 accounts waiting he is drawn nearly every time. He gains nothing by it, but strangers need a key from somebody then. "Open now" is V's answer.
- **Twenty at once:** at an opening up to 20 of Tom's accounts can come in and all speak at the same moment *(orch)*. One word of V's and the ticked "Send these back as well?" end it, and it counts as one comeback.
- **Stop somebody whom others help.** A friend who is fooled, or a person who hands him V's link, lets him in once. V sees which copy it was.
- **Keys that he collects:** ten made-up people who each ask V for the link have ten keys, and each is worth one comeback. The word at "Share" is all there is against it: "Give it to people you know." *(orch)*
- **Keys and groups that he uses up for others.** One comeback costs whoever holds the same key a new one. Nobody loses their place in a group *(orch)*.
- **An account that V has already answered stays,** also when Tom has let in several as different people before V noticed the first. Those who came as strangers stand in the question at the block, not ticked, one tap each, and are marked as new (3.5).
- *Since the link is renewed within minutes of a change, and changes come while V uses the app, somebody who watches a public link sees about six times in 90 days that V was using it just then (orch).*
- **For up to four days after a block** (`AKS_OLD_LISTEN`) V's devices still listen on the old tags, for contacts who haven't the new ones. Whoever was blocked can see in the DHT by these whether V's devices are online, since anchors announce a tag of a linked client and of one that is away differently (`IH_tag`, `IH_held`), and how many sealed messages still come under them. *Cure (orch agrees: for every old tag, always):* they are registered with the mark "held" (2.4) from the key change on, and V's device doesn't go to whoever says to hold something under them (section 4). Then only the number of messages is left, and that ends as the contacts take the new keys.
- **Two of V's devices that haven't heard of each other yet.** "Open now" ends what the device has heard of. If V says "this one keeps coming back" on one device and taps "Open now" on another that hasn't heard it and has the lower counter, then that word is ended with the others as well, and V has to say it once more. And if one device's clock is ahead, the door that a word on it shuts stays shut for that much longer; "Open now" ends it.
- A second block within an hour of the first waits up to an hour for its key change (`KEY_ROTATION_BATCH`).
- A blocked person who is told can start looking for a way in sooner. The owner decided so, knowing it.
- **Groups:** a blocked member still sees the group (HLD §5.6), and a new account in a group that both are in reaches V without a link (HLD §10.5). M5b has to say what V sees of it there; "This is Tom" works there as well.

## 8. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, sealed in their sessions before those are deleted; sent within 30 minutes of the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, at once, under a key that only the two sides can compute. Neither side can be recognised by it. A new account on one of their devices is stopped too, by the list behind the user's link (§5.3). |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets: "A block binds an account. Whoever comes back with new ones as a stranger waits 12 times as long each time (§5.3)."

**HLD §5.3** and D11 get section 3: a personal link that lets people in by itself and stays, with a list behind it, introductions, and the door.

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one." **M1a §8.5,** as a step 0: "Draw the block secret, make a notice for each device of the account with a session, and keep the finished envelopes with the way to those devices (section 2.2)." Step 2 stays: every session goes. Step 4 becomes: "Request a rotation, if the account ever had an address key set of this one." *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "goes on as a claim (section 2.5)."

**Constants, for HLD §17, proposals for the owner:** `MARK_SLOTS` 128 of 8 B, `MARK_FOR` 2 years, `LINKS_A_DAY` 10, `DOOR_FIRST` 2 hours, `DOOR_FACTOR` 12, `DOOR_MAX` 60 days, `DOOR_HALF` 30 days, `DOOR_PLACES` 256, `CALLS_UNANSWERED` 3 an hour, `TEXTS_UNANSWERED` 30 a day, `PLAIN_PLACES` 20, `PLAIN_A_DAY` 20, `INTRO_FOR` 7 days, `INTRO_A_DAY` 10, `INTRO_REST` 90 days and a year, `KEY_TAGS` 4, `NEW_LINE_FOR` 90 days after a block and 30 for each newcomer, `TAKE_THERE_EVERY` one try for each address in 10 minutes, `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days. `INVITE_BUNDLE_MAX` grows by 1 KB for the personal link, which has no DHT items.

**Wire: the exact layouts are in `docs/spec/M5c-layouts.md`,** which also says where they differ from this list, and why. In short: content types for the notice, the marks, the list and the introduction; the word in the link, for keys and introductions; the op `LinkShared`; how somebody came in (`ContactAdded`), and sync ops for the switches, for the door shut or opened by hand, for a group's members let in again, for a time heard from the future and for who waits; the answer "not before" and "you're in"; a sync op for `blocked_by`; `S`, the marks, who was told, and the ways and times by which that account came (3.4) in the `Block` op; the list behind the personal link; the mark "held" in `Register`; a frame to an anchor, "take it there"; the content of the unblock object. Each with vectors, a round-trip test and a fuzz target.

**Tests that have to be there:**

- **Introductions,** with a changed app played by the test: a word used twice, after 7 days, for another V, made up; an introduction in the name of another friend, by a blocked one, by one V never wrote to; the introduction later than the newcomer; two devices of V's.
- **The keys:** made up, taken out, changed by one bit, of another V, after a restore from the words alone; two of V's devices that share at the same moment; a dead one and a made-up one get the same answer, byte for byte and in the same time; no two links can be told apart by what they are; the product against `rule.py` over random ops on three devices; orch's attack with silent accounts, on one device and on two; somebody who is in and opens three more copies, and one block: those three are still good.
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
| **A link without a key that leads through the door** (version 16) | Tom takes the mark out and comes by the door. A made-up or missing key opens nothing now |
| **Computing work or a wait for people with a key** | Nobody who has one is a stranger |
| **Both phones' address books as a proof that two people know each other** | Tom knows the numbers of people V knows, and would come in by their names |
| **A door that adapts to how many strangers V keeps** | Tried: on a busy link robots shut it, fewer people were kept, and so it shut for longer and longer. A switch does it |
| One credential for each person | Needs somebody who issues it |

*(The models `alibi_*.py`, `signs.py`, `age.py`, `marks.py` and `pestering.py` belong to version 1 and are in its commit, 8786d61.)*

## 10. The order, and what is open

**All in one step.** *(The Stand-in, and orch agrees: a link that is given away without a real key would have to be let in for good.)*

**Open:**

1. ~~For the owner: yes or no.~~ Yes, 2026-12-30.
2. **For orch and the helper:** the keys (3.1), the table in 3.4, and `rule.py` written a second time from the text alone.
3. ~~`DOOR_FIRST` and `DOOR_MAX`.~~ 2 hours and 60 days, with the owner's yes.
4. A joiner looks up the link's tag and connects to whoever announces it, so somebody with the link can see the addresses of the people who open it. *Cure (orch): the joiner's own anchor fetches the bundle, by "take it there".* With a public link that stays, this matters more.
5. **Do people understand "Does this one keep coming back?"** Five who have never heard of this, with a paper version, before the constants are final *(orch)*.
6. To be measured first: section 5, and the first call by an anchor and the change to the direct way.

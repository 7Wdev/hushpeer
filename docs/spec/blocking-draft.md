# Blocking: the lock is on your door (draft)

**Status: a draft, version 4, 2026-12-29, by the Stand-in. Version 2 (3ba2ca51) replaced 8786d61; version 3 (95333df9) cured what orch found in it (8194200554); version 4 cures what orch found in that (8194426160), and three ways of the same kind.** Nothing of it is built, and nothing on `main` depends on it. To be built after M5a, together with the UI (orch, issue #1, 8106700190). Blocking is 7Wdev's to decide (8181755459).

**What an owner asked for** (2026-12-27 and 2026-12-29): a blocked person always knows it, within 30 minutes, and hears at once when it ends; the block holds on every device of the account, and new accounts are made hard; no question for every new person; it works on **all systems**, not on Android alone; and it holds against a **changed app**, since the source is open.

**What changed against version 1.** The numbers of devices are gone (hardware, installation, backup), and so are the marks that contacts gave each other, the monthly lists, and the network's memory of ages. Section 9 says why. What takes their place is smaller, and the same on every system.

## 1. The idea

**A changed app can say anything and leave out anything. So nothing that a newcomer's app says of itself counts, neither for them nor against them.** *(The helper came to the same by itself, 8193997938.)* Every rule that has to hold runs on the devices of the person who blocks (V), and rests on three things that nobody else can make:

1. **V's keys.** An account proves itself by its key. A blocked one is refused on every device and with every app.
2. **V's links.** Nobody reaches V without a way in that V, or a friend of V's, gave away. Accounts are free; ways in are not.
3. **V's own acts.** Until V writes back, a newcomer can do very little, whoever they are.

| Layer | Works on | A changed app |
|---|---|---|
| A. The account is locked out and told (section 2) | all systems | can't get around it |
| B. A way in is for one person (section 3) | all systems | can't get around it |
| C. Every newcomer starts quietly (section 4) | all systems | can't get around it |
| D. The device remembers that it was blocked (section 5) | all systems, how well differs | leaves it out, and is then a newcomer at B and C |

**What it promises**, each with a test in section 8:

- **G1. Only the user blocks.** The app never blocks, declines, holds back or deletes anybody by itself, and no guess decides anything.
- **G2. No innocent person is lost.** The one exception is somebody on a device that a blocked person used: their app tells them, and V has a link that lets them in (section 5).
- **G3. Nobody outside notices** whether, whom, or that V has blocked. The exceptions are the blocked person and an app on a device of theirs.
- **G4. V learns nothing about anybody's devices,** and nobody leaves a trace for the case that they are blocked one day.
- **G5. A changed app gets no more than a stranger with an unchanged one:** one notification and at most five short items for each way in, 4 KB in all, until V writes back.
- **G6. V's devices go to nobody whom V hasn't answered, or has blocked** (section 4.1). So no such person learns V's address, or when V is there.

## 2. Being told

### 2.1 The rule

**The blocked person is told, and nobody else.** In a request the account is only a claim (M1a §6.5, §6.9). If "blocked" went to whoever writes a name, a stranger could ask through a list of accounts and learn whom this user has blocked. So nobody hears it who hasn't proven the account.

### 2.2 At a block

In the transaction of M1a §8.5:

1. Draw a **block secret** `s` (32 random bytes), or, if the account belongs to somebody who is blocked already ("This is Tom", section 4), take that one's. It goes into the `Block` op, so every own device and the backup have it. Where several `Block`s stand, the newest one's counts, as for the rest of the row (M5a §4.3).
2. For each device of the account that has a session, make one notice, `BLOCK_NOTICE { kind = blocked, s }`, as an ordinary own message. Only the device where the user blocked does so, never one that hears it by sync.
3. **The sessions go at once, as today.** What stays is the finished envelope of each notice and the way to that device (`tag_key`, mailbox keys), in rows of their own, sealed. The envelope is sent again once a day, at a drawn time, **by V's anchor and never by V's device itself** (4.1), each time under the cover of its day (M1b §6.7), so nobody can tie two of them together. It ends with the acknowledgement, at the latest after `BLOCK_TOLD_FOR` (30 days).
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
  - *At B's anchors.* B registers `tag(w)` there **with the mark "held"**: the anchor serves the tag to B, and always announces it as one whose client is away (`IH_held`), whether B is there or not. V's anchor takes the object there (4.1), since B can announce a place of B's choice under `tag(w)`, and V's device would otherwise bring it to B's own address. From there it is pushed to B at once, or when B comes back. B shows the tag in its filter on the links to its anchors only.
    *(orch, 8194200554, point 7, in place of a "bell", which the anchor would have had to look up once a minute for each row for a year: one announcement in half an hour in place of 30 lookups, and no new question.)*
  - *What V learns by it:* relays that serve B, as every contact does, and not B's device or whether it is on. An anchor of B's that is V's own device by chance sees more; V can't choose to be one.
  - *In passing.* V also sends the object as an ordinary bundle under the same tag. B doesn't say in its filter that it listens for it, but looks through whatever it carries for others. So it works on a LAN without the internet, too.
- `tag(w) = derive_key(BLOCK_TAG, s ‖ w)[0..8]` for the week `w`, and a key `derive_key(BLOCK_SEAL, s ‖ w)` for one object: `kind = unblocked`, and either nothing or the seed of a fresh one-time link. Nobody without `s` can tell it from any other bundle.
- **The user chooses:** "Unblock" or "Unblock and invite again". Without the second, talking again takes a new invite, as today.
- **The link has to be that account's** *(Stand-in)*. `s` is on every device of both sides and in the backup, so whoever gets hold of one could say "unblocked" and add a link of their own, and B would take the stranger for V. So B's app takes a link from an unblock only if its inviter **proves** (manifest) to be the account of that row. Otherwise it goes, and the row stays.
- It stays parked for `BLOCK_TOLD_FOR` (30 days), as an unblock has to reach devices that are off for long. B deletes `s` once it has it, in the account and in the device's note. V keeps the newest three that ended, for a year, for who missed it (section 5).
- A later block draws a new `s`. A block without a secret (an unproven request, a group member without a session) has nobody to tell, and its unblock is silent.

### 2.5 A request in the name of a blocked account

- **One-time link:** it runs as any other claim (M1a §6.9): accepted, acknowledged, held under `P`. The user isn't told that it came. When a manifest **proves** the account, `BLOCK_NOTICE { blocked, s }` goes back in that session, and the session and `P` go. This user's manifest, prekeys and key set are never sent. Without a proof it ends as every claim does. The link is used up, so the app says at that link: "Used by somebody you blocked. Make a new one for *Anna*?"
- **Reusable link:** as today, dropped and counted. No requester gets a reply before the user accepts, so it looks like any request that waits.
- **A block of an unproven request** tells nobody until that account is proven, or a request in a friend's name would get the friend a notice. The app offers to decline first (8094416473).

### 2.6 What the user sees before blocking

"**Block** *Name*? They will be told." Nothing else. A way in is one link for one person (section 3), so none is left open that has to be asked about.

## 3. A way in is for one person

- **One link for each "Share".** The app makes a new one-time link each time and asks for whom ("For *Anna*", can be left empty). When somebody comes by it, V reads "New: by the link you made for *Anna*", and not only the name that the newcomer chose. Nobody but V sees the label.
- **"It's me."** After joining, the newcomer's app offers one button: *Tell them in the chat where you got the link*. It puts a second link there, `hushpeer://ok/…`, 16 bytes: `derive_key(ECHO, x ‖ invite_seed)[0..16]`, where `x` is a secret of the two's own session setup. V taps it, and V's app asks: "Where did you tap this?" *I don't know* / *In the chat where I sent the link for Anna*. With the second, the contact is marked "confirmed from your chat". It counts only once the account is proven (M1a §6.9).
  - Whoever got the link passed on can't write in V's chat with Anna. So this finds a link that went astray, whoever has it, also when nobody was ever blocked.
  - **It confirms, and opens nothing** *(orch, point 6)*. The quiet start (section 4) goes on until V writes back. Otherwise Tom could have Anna paste "a code" into her chat with V. Such a link can be opened from any page or text, too. So V's app asks where it came from, and its first answer is "I don't know", which changes nothing.
  - Everybody is offered it, always, and it never holds anybody up. Its absence is shown ("not confirmed") and decides nothing.
  - It carries no account id, so the other app's operator learns no more than from the invite itself. Who runs that chat, or has taken it over, can fake it; the safety code remains the real check.
- **A friend introduces.** C taps "Introduce Ben to V". C's app tells V in the session that the two have, and shows C "sent", and nothing more, whether V says yes, says no or never looks *(orch)*. V sees "Clara would like to introduce Ben. Clara has known this account for more than a month" (or "for less than a month", nothing finer), and on V's yes sends back through C a link that **only Ben's account** can use. It can't be forged by anybody who isn't C.
  - The 48 tokens of a request (M1a §7.2) then only *sort*: "says they know Clara". V can tap "Ask Clara". *Known* needs Clara's own word. That cures the forged mutual contact, which works today, for good *(agreed with orch, 8150068230, point 4; to be built as an item of its own)*.
  - If somebody whom Clara introduced turns out to be somebody blocked, V's app says so at Clara's next introduction. Clara isn't told.
- **A link for many** (printed, on a web page) asks V for each request, as it does today, without a sound and without the name.
- **A link with a word.** For who is being pestered: V says a word on the phone or in person, and the link is worth nothing without it. It exists for links for many (HLD §5.3, item 3) and is checked on V's device. For a one-time link, three wrong words close it. The app offers it after the second return of the same person, and never switches it on by itself. **With it, nobody gets in at all whom V hasn't spoken to.**
- **A block closes the way that person came by.** A one-time link is used up anyway. For a link for many the app offers a new one, as today.

**An open one-time link shows where V is, before anybody asks for anything** *(found by the helper, 8193997938, 2a; read in `poll_invites`: V announces its address under `invite_knock` for as long as the link is open)*. That is today's design, for everybody, and hits hardest who is being looked for. Proposed cure, the same for everybody and always:

- No knock and no punch for an invite as long as V has an anchor; the request goes by the anchor, as with a link for many. Only a device without any anchor knocks, so that a small network without relays still works.
- The invite's tag is registered with the mark "held" (2.4). Otherwise whoever has the link sees in the DHT whether V's device is online, since anchors announce the tag of a client that is there and of one that is away differently.
- The invite's tag goes into V's filter on the links to anchors only (`SetPrivateTags`, today for relays with links for many). On a LAN V picks the request up in passing. Otherwise whoever has the link recognises V's device on any Wi-Fi.
- *The price is open:* the first contact goes over an anchor and not directly, and orch guesses that it takes noticeably longer than today's 3 to 6 s. **To be measured before it's decided.** An item of its own, whatever becomes of blocking *(orch, 8194020112)*.

## 4. Every newcomer starts quietly

**Until V writes back for the first time, a newcomer can write to V and nothing else. This holds for everybody, always, whether V has ever blocked somebody or not.**

| Before V's answer | |
|---|---|
| First text | one notification, which names the way in and nothing that the newcomer wrote: "New: by the link you made for *Anna*" |
| Texts | `QUIET_ITEMS` (5) and `QUIET_BYTES` (4 KB, the name included) **in all, for the account**, not for each device. An edit, a reaction, a new name count as well. No further notification. In the list of chats stands "New, by the link for *Anna*"; the name and the texts show when V opens the chat |
| More than that | is handled as what an unproven claim sends beyond its room (M1a §6.9, `Taken::NoRoom`): opening it is undone, and nothing is acknowledged. V may answer on day 20, and a bundle lives for 72 h, or 14 days at a mailbox, so **the newcomer's app sends whatever has no acknowledgement again when the answer comes** *(orch)*. So nothing is lost |
| Calls | don't ring. The chat shows that somebody called |
| Pictures, files | aren't fetched. Links in a text can't be tapped |
| Groups | no invitation gets through |
| V's keys | **aren't given out** (below), so V's devices can't be found |
| Read, typing | aren't sent |
| Receipts | for those five items, and for the identity that the join brought, its setup included: **once each**. The newest manifest, prekey record and key set of the newcomer, and new setups, are taken, at most `QUIET_CONTROL` (8) a day in all, **and nothing says so** before V's answer: no `DELIVERED`, and the bundle's own `ack_t` (M1b §6.7) doesn't go out either *(orch, 8194426160: it goes round and shows when V's device is on)*. *Its price:* carriers hold those bundles until they expire, and the newcomer's app sends them again |

- Nothing shows, and nothing counts, before the account is proven (M1a §6.9).
- **V's answer is the yes.** A message, a reaction, a call, "Say hello", or having scanned each other in person. Nothing else ends it: no code, no guess, no age, no friend's word. Those are lines for V to read.
- **The newcomer's app says so, to everybody:** "*Vera* hasn't answered yet. Calls and pictures go through after the first answer."
- **What honest people notice:** somebody who sends a link gets a first text and writes back; from then on all is as today. The one who notices is a newcomer who calls or sends pictures before a single word came back.
- **It hides a block.** Since it is always there, nobody can tell by it that V has blocked somebody.
- *Not everybody wants this: orch's owner would rather have newcomers ring and send files at once (8194020112).*

**The keys wait** *(which ones: orch, 8150068230, point 3)*. The whole address key set goes out with V's first answer, and not when the contact becomes final.

- **"Not answered yet" is a state of the contact, and every path to "all contacts" asks for it** *(orch, 8194200554, point 1)*: a key change, what is due to a device, the push and the beacon's object after a restore, the choice of mailboxes and guardians. One function gives the list, and nobody else selects contacts by `provisional = 0` (18 places today). The state is in the `ContactAdded` op, in the record that a new device is linked with, and in the backup; its end is an op of its own.
- **A tag of their own.** Until then the newcomer writes to `derive_key(QUIET_TAG, reintro_secret ‖ V's account id ‖ week)[0..8]`: the id of who listens, or the tag would be the same both ways *(orch)*. V listens for the week before and the week after as well. The bundles' cover (M1b §6.7) is a kind of its own, with `derive_key(QUIET_COVER, reintro_secret ‖ V's account id)` as its secret. Both sides have `reintro_secret` from the request on (M5a §6.3), V's other devices get it with `ContactAdded`, and it is in the backup. So:
  - **all of V's devices hear the newcomer,** not only the one that made the link *(orch's consequence a)*, and a device that restored the account does, too;
  - a setup may go under it, since every device of V's listens there, so the newcomer has a session with each of them before the answer;
  - whoever else has the link can't count the newcomer's messages *(orch's consequence b)*, and the invite is done with as soon as the account is proven;
  - it is registered with the mark "held" and shown to anchors only, so the newcomer can't see by it whether V is there, nor recognise V's device on a Wi-Fi. All it shows is that V hasn't been there for `ANCHOR_HOLD_MAX` (72 h), when anchors let a tag go.
- V answers by the newcomer's own key set, which V has.
- V's devices listen for at most `QUIET_NEWCOMERS` (16) at once, the newest, each for `QUIET_LISTEN` (30 days). After that V can still write first.
- **So a block before the first answer costs nothing.** The newcomer has no key of V's. No key change, no message to all the other contacts, and no four days in which old tags are still listened on. Who comes back ten times costs V ten taps, and V's 500 contacts nothing.

### 4.1 V's device goes to nobody whom V hasn't answered

*(orch, 8194426160, found the first three: keeping V's keys back stops Tom from finding V, but V's device has Tom's, and goes to Tom by itself. Whoever it comes to sees its address, and when it is on. The Stand-in found the others by going through the places where `hp-net` opens a link, by reading only.)*

**The rule holds for somebody not answered yet, and again from a block on.** Everything by which V's device goes to somebody leaves them out:

| How a device comes to somebody | What changes |
|---|---|
| It looks for every contact's presence, knocks, punches and dials (`SetContacts`) | contacts whom V has answered, only |
| On a link that is there, it offers and proves itself (M4 §15.15) | the same |
| After a restore it reads the contact's beacon and fetches from the places named there; it takes an anchor or a mailbox from a contact | the same |
| Every minute it asks the DHT who holds something under its tags (`IH_held`), and connects to **whoever says "I do"** | it asks only for tags that nobody but its own devices and its answered contacts know. **Never for the tag of an open invite, a newcomer's, one from a block secret, or one of a key set that a block ended.** For those it goes back to the anchors it had itself in the last 72 h, which it remembers |
| It has something for somebody and connects to **whoever says that they are that one's anchor** (`IH_tag`, `IH_held`): a receipt, the notice of a block once a day for up to 30 days, an unblock | **V's anchor takes it there** |

- **"Take it there"** is a request to an anchor, with a bundle: look the tag up, connect, hand it over, and pass the acknowledgement back, as V's device would have done. Only for the anchor's own clients, at most `TAKE_THERE_MAX` (32) bundles a day for each. Tom then sees an anchor of V's, which Tom can find anyway. The anchor learns what Tom's anchor learns today: that a bundle under some tag comes from this client. It can't tell a receipt for a newcomer, which everybody has, from a notice or an unblock.
- *What to look at:* somebody can announce a stranger's address under a tag, and so have an anchor knock there. That is one attempt to connect for each bundle, as V's own device makes today, and the limit is for each client.
- A device without any anchor sends such things in passing only.
- **The fourth row isn't about blocking.** Everybody who has a public link can do that today, and M4 §9.2 promises that they can't learn the inviter's address. It should be mended now, as an item of its own.

**"This is Tom."** One tap in such a chat puts the account into the record of somebody who is blocked. It is blocked and told like the first one, **with the same block secret** *(orch, point 8)*, so all of Tom's accounts are one row wherever there is a limit, and unblocking *Tom* ends it for all of them. If V guessed wrong, the other person hears "blocked", and V can undo it. (That person then has Tom's secret until the unblock. All it is good for is to tell Tom falsely that the block is over; V's devices refuse Tom all the same.)

**Lines for V to read** (they decide nothing, G1): the same name as a contact or as somebody blocked (UTS 39's skeleton, one letter apart); by the same friend as somebody blocked; not confirmed from the chat where the link was sent; Clara's word. They stand on V's screen only.

## 5. The device remembers

For the many who don't change their app. It costs nobody else anything, and V learns nothing from it.

- **A note.** When a notice (2.3) arrives, the app keeps a note in the account and in a safe place of the device: `{ H(NOTE, V), s, day }`, 52 B, at most 32, with the same rule as in 2.3 for who makes room. `s` is the block secret that the notice brought. **Only a device of somebody blocked ever has one.** There is no number of a device any more, nobody else stores anything, and nothing is sent to V.
- **An account that is made on that device takes the note,** and has it on its other devices from then on. One that only signs in there doesn't, so a guest isn't touched. The account of a contact of V's never is.
- **Whoever opens a link of V's with a note is stopped, unless V's invite says that this block is over.** The app says "*V* has blocked you", or on another account "*V* has blocked somebody who used Hushpeer on this device", and doesn't join.
  - The unblock (2.4) deletes the note. For who missed it, V's invite has 3 places of 4 B, `H(ENDED, s ‖ nonce)[0..4]`, for the newest three blocks that ended in the last year, with the nonce of the sealed invite, new at each sealing, and random ones where there are fewer. **So V decides, not the note,** and a link that V gives out after an unblock works.
  - **A block changes nothing in any invite** *(in place of version 2's 64 places for blocks that stand, which showed by a new sealing when V blocks; orch, point 4)*. Invites also carry V's mailbox tags, which a key change renews. So every invite is sealed anew once a day at a drawn time, for everybody, always, and never at another; until then the old tags do, which V listens on for four days.
  - Without `s`, nobody can tell a place from a random one. It takes 12 B: the invite grows from 7 185 B to 7 197 B, which is still within `INVITE_BUNDLE_MAX` (7 200) and 8 items of the DHT, and goes in 20 pieces in place of 19.
  - V isn't told that somebody was stopped. Otherwise V could find out with a prepared link that two people share a device *(orch, 8150068230, point 2)*. The link stays unused, so Anna can still take it.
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
| A new account on a device that heard of the block | stopped by the app, told | a newcomer (section 4) |
| A new account, another phone | a newcomer | a newcomer |
| … with V's link for many | waits for V's yes, without a sound | the same |
| … with a link that Anna passed on | a newcomer, "by the link for *Anna*, not confirmed" | the same |
| … saying it's Clara's friend, an old account, a genuine app | nothing; V can ask Clara | nothing |
| … while V uses links with a word | not in | not in |
| … without any link | no way in at all | no way in at all |
| An innocent newcomer | in, quietly until V writes back | |

**So a comeback costs Tom a new story for V or for a friend of V's, each time, and all it brings is one notification without a word of Tom's in it, and five lines.** For V it is one tap, and for everybody else nothing.

**Tried** (`docs/reports/blocking-models/`):

- `door.py`: 200 000 random attacks by a changed app, from eight devices, in any order, while V changes keys, restores the account, or is talked into tapping a code, and while the attacker waits to be found, or says in the DHT to hold something for V or to be the way to the newcomer. None gets more than section 4 allows, none sees more of V's devices than one sign for each of the five items, V's device goes to none of them, before an answer or after a block, none is better off by a claim, none can tell by what it gets, or by V's public invite, whether V has blocked somebody, and nothing an honest newcomer wrote is lost. **Then each of the 25 rules is taken away once, and each time a promise breaks:** none of them is there for nothing, and the checks aren't blind. *(Version 2 of it had 14 rules, and orch found by reading what it didn't ask: the paths to all contacts, the receipts, the bytes, then the address and the bundles' own acks. It shows only what somebody thought of.)*
- `comeback.py`: 200 000 made-up lives after a block, unchanged apps. The blocked account: stopped every time. A new account on a device that still has the note: stopped every time (42 600 lives). No guest's account ever took a note along. In all, 43 % of the new accounts on a device of the blocked person are stopped, against 93 % with version 1's marks (the same lives, run once; not in the script any more). The others: the device never heard of the block, it was reset without a backup, or the app was deleted on an Android without one. **How often people do such things is made up,** so the shares only say where the gaps are.
- Both test the rules, not code or phones.

## 7. What it can't do

- **Know a new person.** Somebody with a new account, another phone or a changed app, and a link that V gave them because V believes their story is a stranger to everybody. If V writes back, they are in, until V notices.
- A device that the account was taken off *before* the block, or that never heard of it, isn't recognised (version 1 did that).
- A second account that is V's contact already is a contact. The app can only show how it came.
- **For up to four days after a block** (`AKS_OLD_LISTEN`) V's devices still listen on the old tags, for contacts who haven't the new ones. Whoever was blocked can see in the DHT by these whether V's devices are online, since anchors announce a tag of a linked client and of one that is away differently (`IH_tag`, `IH_held`), and how many sealed messages still come under them. *Cure (orch agrees: for every old tag, always):* they are registered with the mark "held" (2.4) from the key change on, and V's device doesn't go to whoever says to hold something under them (4.1). Then only the number of messages is left, and that ends as the contacts take the new keys.
- A second block within an hour of the first waits up to an hour for its key change (`KEY_ROTATION_BATCH`).
- A blocked person who is told can start looking for a way in sooner. The owner decided so, knowing it.
- **Groups:** a blocked member still sees the group (HLD §5.6), and a new account in a group that both are in reaches V without a link (HLD §10.5). M5b needs section 4 there: somebody whom V hasn't answered shows in the group, and can't ring, send files to be fetched, or write to V alone.

## 8. Text, constants and tests

**HLD §5.6, in place of "They are not told":**

> | They are told, and nobody else | One notice to the blocked account's devices, sealed in their sessions before those are deleted; sent within 30 minutes of the block, apart from the key change. Who only claims the account learns nothing. An unblock is told too, at once, under a key that only the two sides can compute. Neither side can be recognised by it. The device keeps a note, so a new account on it is stopped by the app. |

*Repeat requests* gets: "…are dropped in the *Blocked* lane; through a one-time link they are answered like any claim, and told once the account is proven." *Limit* gets: "A block binds an account. Whoever comes back with a new one needs a new way in, and starts as every newcomer does (§5.3)."

**HLD §5.3** gets the table of section 4, for one-time and reusable links alike, and *Known* the rule of section 3 (a token sorts, the contact's own word lifts).

**M1a §8.4,** in place of "so the blocked account learns nothing (HLD §5.6) and remaining contacts cannot tell why": "so nobody can tell from it why. The blocked account hears of the block by its own notice (§8.5), never by this one." **M1a §8.5,** as a step 0: "Draw the block secret, make a notice for each device of the account with a session, and keep the finished envelopes with the way to those devices (section 2.2)." Step 2 stays: every session goes. Step 4 becomes: "Request a rotation, if the account ever had an address key set of this one." *Unblocking* gets section 2.4. **M1a §6.5,** step 6: "one-time link: goes on as a claim (section 2.5)." **M1a §6.7 and §6.9:** the address key set goes with the first answer.

**Constants, for HLD §17, proposals for the owner:** `QUIET_ITEMS` 5, `QUIET_BYTES` 4 096, `QUIET_CONTROL` 8 a day, `QUIET_LISTEN` 30 days, `QUIET_NEWCOMERS` 16, `TAKE_THERE_MAX` 32 a day, `ENDED_PLACES` 3 of 4 B, `BLOCKED_BY_LISTEN_MAX` 32, `BLOCKED_BY_LISTEN` 365 days, `BLOCK_TOLD_FOR` 30 days, `WORD_TRIES` 3.

**Wire:** content types for the notice, the introduction and its answer; a sync op for `blocked_by` and one for "answered"; "not answered yet" in the `ContactAdded` op, in the `Contact` record of a device link and in the backup; the secret in the `Block` op; the 3 places in the invite; the mark "held" in `Register`; a frame to an anchor, "take it there"; a kind of its own for the cover of a newcomer's tag; the content of the unblock object; an invite that names the account it is for; labels `ECHO`, `NOTE`, `ENDED`, `QUIET_TAG`, `QUIET_COVER`, `BLOCK_TAG`, `BLOCK_SEAL`. Each with vectors, a round-trip test and a fuzz target. No new primitive, and no new dependency. **Against version 1 it is less:** no marks between contacts (1 KB for each), no monthly lists, no second token field in a request, no roots of ages, no question to anchors for a bell.

**Tests that have to be there:**

- **A changed app,** played by the test, as in `door.py` but against the real engine: eight devices, 1 000 texts, edits, names, calls, files, a group, tokens made with an old `intro_key`, false echoes, claims to be somebody else. One notification without a word of theirs, five items and 4 KB, nothing fetched, no key, never in *Known*. **The same over a key change of V's, a restore of V's, a device linked to V's account, and an own device of V's that hears of the newcomer by sync.** Every place in the code that selects contacts is on a list, and the test fails when one is added that doesn't use the function.
- **When V is there:** the newcomer sends new key sets, manifests and texts over a day in which V's devices come and go, and compares what comes back and what the DHT says of every tag it knows: nothing depends on V's devices being on but one receipt for each of the five. The newcomer also registers V's tag for them at V's own anchor, and sees nothing there of whether V's device is linked *(orch)*.
- **Where V is:** the newcomer publishes presence, waits on every knock, names a relay of their own in the beacon, and announces that relay under every tag they know: the invite's, their own, V's old ones after a block, the unblock's. Over a day, a key change, a restore, a block with its 30 days of notices, and an unblock, no packet of V's devices comes there. The test lists every place in the code that opens a link, and fails when one is added that doesn't ask.
- **G3:** the same newcomer at V with a block standing, without one, and with a block of the very person the newcomer resembles: the same frames, tags and acknowledgements. V's public invite, fetched every hour for a month, changes at the same moments with blocks and without.
- **G1, G2:** over random requests, blocks and answers no contact, request or text goes without the user's own command, and what was over the limit arrives after the answer.
- **A block before the first answer** sends nothing to V's other contacts, and the newcomer has no key of V's. After an answer: one key change, as today.
- **Several devices of V's:** the newcomer's first texts are on all of them, the limit holds over all of them together, and an answer from any one ends the quiet start on all.
- **The note:** a new account after a new installation, after a restore, on a second device of an account that took the note: stopped. A guest, a contact on the same device, another phone: not. After an unblock, by the notice or only by a fresh link: in, also after two later unblocks of others, and with "let in anyway". After ten comebacks and one unblock of the same person: one place. No note on a device of somebody who was never blocked, and none in a log or a frame.
- **Echo:** the right one confirms, and opens nothing; another account's, one for another link, and one before the proof don't confirm.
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
| **The network's memory of ages** *(an owner had said yes to it)* | One fingerprint can make any number of accounts old *(the helper tried it, 8193997938, 2b)*, so old accounts can be made in bulk and given away. Every device would pay for it with traffic and show collectors its address. And most people who come by a link have installed the app that very day, so "new account" says nothing about them. If ever, then as a line for V to read, and measured first |
| Monthly lists of acquaintances (alibi) | Were needed to let innocent people past a guess. No guess holds anybody back any more |
| Signs that hold somebody back | Wrong too often: two of three flagged people would be innocent (version 1, section 5). They are lines to read now |
| A proof by the phone's chip that the app is genuine | PCs, own builds and free Androids have none, and a request can be passed on to an untouched phone |
| A shared list of blocked people | A weapon in the hands of a few, and it shows who blocks whom |
| More work for the sender | A day of a phone's work for honest people is minutes on a rented PC |
| One credential for each person | Needs somebody who issues it |

*(The models `alibi_*.py`, `signs.py`, `age.py`, `marks.py` and `pestering.py` belong to version 1 and are in its commit, 8786d61.)*

## 10. Open

1. **For the owner:** the quiet start for everybody, always, or only for 90 days after a block (then it shows a block to anybody who tries a call, and G3 falls; orch calls "for everybody" the honest version, 8194200554)?
2. For orch, to attack: "take it there" (4.1), the one new thing in version 4. **And one that is left:** a joiner looks up the invite's tag and connects to whoever announces it, so somebody with a public link can see the addresses of the people who open it. V isn't touched by it. A cure could be that the bundle comes from the DHT first and names V's anchors under V's signature; it has its own price when the anchors change.
3. To be measured first: the first contact without a knock (section 3); the notes on real devices (section 5).
4. `QUIET_ITEMS` is a guess. The friend test is the place to ask.

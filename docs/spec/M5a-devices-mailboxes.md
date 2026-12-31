# M5a spec: multi-device (link, sync, revoke) and mailboxes

**Status: approved by the owner, 2026-12-12 (answers in §12). Q5's rules (§5.3) are the stand-in's and Cloud helper's design, confirmed by orch on 2026-12-16.** Drafted on 2026-12-12 by the Cloud helper from `docs/briefs/M5a-devices-mailboxes.md` (written by the stand-in in orch's place). Orch was away; the choices that are not the owner's were marked *provisional, for orch*, and orch confirmed the §12 list on 2026-12-16 (issue #1). The few layouts still marked wait for orch's word. Product choices, privacy choices and HLD §17 constants are the owner's: they are listed in §12 with the owner's answers.

**Basis.**
- `HLD.md` §1.1 (D2, D3, D5, D17, D20), §5.1, §5.4–§5.6, §6.3, §7.1, §7.4, §8.1, §8.4, §13, §16 (row M5, multi-device half), §17.
- `docs/ALGORITHMS.md` §6 (store management) and §10 (mailbox selection).
- What is built: `docs/spec/M1a-store-and-identity.md` (keys, store, manifests, address key sets), `docs/spec/M1b-session.md` (fan-out with `self_sync`), `docs/spec/M4-net.md` §15.8 (the backup at the anchors), `docs/spec/M4c-crypto.md` (suite `0x02`).

**The owner's decisions of 2026-12-12, recorded here as given (not reopened):**
1. M5 is split. M5a is this spec: multi-device and mailboxes. M5b, groups (`hp-group`, HLD §10), comes after and builds on it. The README stays at `M5 / M12` until both are done.
2. Mailboxes are built in M5a. The account-state backup moves into the mailboxes' persisted store and replaces the M4 stopgap at the anchors. This spec says whether the stopgap stays as a fallback (§12, Q3).
3. History copy on linking is included. The user chooses at link time. History goes only over the direct link between the two devices. This spec proposes the default (§12, Q1).
4. Tests run in `hp-sim`/`hp-netsim` and on real devices: this PC and the owner's Galaxy S24 Ultra on the same Wi-Fi, `hp-cli` over USB adb. `hp-cli` prints the link code that the QR will show later. The phone is cleaned after every session.
5. Security first: no risky shortcut for speed; every speed-up states its security effect; no §17 constant changes without the owner.
6. Every new stored object and wire object carries a version that a later account-migration mechanism (after M10) can read.
7. Orch confirmed the provisional choices on 2026-12-16; any still open are marked here and in HANDOFF.

The brief also binds D2 (QR device-to-device transfer), D3 (full multi-device in version 1), D5 (contacts act as mailboxes, several per recipient), D17 (no switch for mailbox duty) and D20 (mailboxes automatic and mutual, no prompts, 100 MB per owner).

---

## 0. Deviations from `HLD.md` (to be recorded in the HLD in the same change as the code)

| # | HLD | This spec | Why |
|---|---|---|---|
| V1 | §5.4: "The new device connects directly, runs HLink (§7.1) bound to that hash" | HLink (the Noise-shaped handshake for non-QUIC links) is M6 and does not exist. In M5a the new device connects over the existing **QUIC LAN link** (TLS 1.3, `X25519MLKEM768` only, M3) and runs a **device-link handshake** inside it (§2.3): two X-Wing encapsulations, one to the existing device's committed key and one to the new device's ephemeral key, bound to the code's commitment. The new device proves knowledge of the code before the existing device reveals its key. | The commitment and the post-quantum key exchange are what §5.4 asks of HLink here; the QUIC link already gives a hybrid channel. Adding HLink to QUIC would be a second, unneeded handshake. When BLE arrives (M6), the same device-link handshake runs inside HLink. |
| V2 | §5.4: the new device receives "the wrapped AIK and `root_seed`" | Only `root_seed` moves (inside the device-link session). The AIK is never stored anywhere (M1a §2.1): every device re-derives it from `root_seed`. The new device seals `root_seed` under its **own** account unlock key (AUK), in its own vault, with its own passphrase. | M1a's key hierarchy. Moving a wrapped blob would move the old device's vault format and passphrase. |
| V3 | §5.4: history "as a database snapshot sent as a flow" | History moves as **history records** (conversations, messages, reactions, graph edges), not as a database file (§2.7). | A file snapshot would copy the old device's ratchet sessions, skipped keys, prekey seeds and outbox. Two devices sharing one ratchet state break forward secrecy and the ratchet itself. |
| V4 | §5.4 revocation "rotates the address key set" with §8.2's batching (M1a §8.2: at most one rotation per `KEY_ROTATION_BATCH`) | A revocation **rotates at once**, outside the batch window; the next ordinary rotation then waits a full batch from it. | A revoked device knows the current keys. Waiting up to an hour leaves it able to compute the account's tags for that hour. No constant changes. |
| V5 | §5.4: revocation "re-issues active invite links' prekeys" | The same, **plus** the owner's choice of Q4 (§12) for reusable links: new prekeys do not take the invite seeds away from the revoked device, and invite bundles carry no signature (M1a §6.3), so it could still publish a bundle that names itself. Single-use links are revoked. | §5 states the attack. |
| V6 | §8.4: "The account gives each mailbox i a key `mbox_key_i` and gives all its contacts the list" | Unchanged. Changing the mailbox list publishes a new address key set version that keeps `tag_key`, `addr_key` and `intro_key` and changes only the mailbox keys (a *mailbox update*, §4.3). It is batched with rotations under `KEY_ROTATION_BATCH`. | M1a §8.4's payload already carries the mailbox keys; a version is the only way contacts learn a newer list. The notice looks the same as a rotation's, so a contact cannot tell which it is (as M1a §8.4 requires for rotations). |
| V7 | §5.5: the backup "is replicated to the user's mailboxes" | Mailboxes hold a larger backup, **version 2** (up to `BACKUP_V2_MAX`, §6.2): the contact list with each contact's address key set, own address key set, mailbox assignments, blocklist, reusable invite seeds, settings. Whether the M4 anchor copy (version 1, blocklist first) stays as a fallback is Q3. | The anchor copy is limited to one cached invite bundle (7 200 B); a mailbox stores on disk with a 100 MB quota. |
| V8 | ALGORITHMS §10, `meet(c)`: "radio encounters" | Until radio links exist (M6), a LAN link to a device of c counts as an encounter. | Without it, `meet` is 0 for everyone in M5a and the overlap rule has nothing to spread. |
| V9 | §5.4: linking "connects directly" (no transport named) | **LAN only in M5a** (no internet path for linking; the owner, Q2). For M6 the owner allows linking over Bluetooth (BLE, inside HLink) for the account state, **without history**. | Both devices are in the same place to show and read the code. An internet path needs a rendezvous through the DHT or an anchor, which would show third parties a fresh, short-lived identity at the moment of a link. |
| V10 | §7.4: whoever holds bundles for a tag announces `IH_held` for it | A mailbox **does not** announce `IH_held` for the owner's mailbox tags. The owner reaches its mailboxes by the M4 contact race (they are its contacts). A mailbox announces `IH_held` only for the owner's **recovery tag** (§6.1), which only the owner can compute, from `root_seed`. *For the owner, Q8.* | Every contact of the owner holds all of its mailbox keys (M1a §8.4), so it can compute the mailbox tags, look up `IH_held` in the DHT and get the mailbox device's own address: a device of another contact, possibly a stranger to it, often a phone at home. HLD §7.4's rule for own tags (announce through a relay, never from one's own address) shows the intent. |
| V11 | §5.1, §7.2, §8.1: the address key set holds `tag_key`, `addr_key`, `intro_key` and the mailbox keys; presence is per device; the account tag carries content chunks only | **The account beacon (§6.3):** the address key set gains `beacon_pub` (and takes format 0x02, §7.4). Every account publishes one more BEP-44 item per epoch, signed by a new account-level key `BK`, which is not the AIK and can only publish a pointer. Its manifest object is cached at its anchors. A `ReintroNotice` (one bundle) is addressed like a chunk, to the account tag and the mailbox tags. *Approved by the owner (Q9, 2026-12-12).* | The owner's 10-minute restore target for a full backup on 2018 chips. A push that needs a stamp per contact device cannot meet it at the slow end; a pull that contacts start on demand can, with no stamp on its path. |
| V12 | §6.4: a device can "request gaps from any device that has them (the peer's or its own)"; M1b §8 rule 4 sends a gap request to the peer's devices and to own other devices | **No gap requests towards contacts** (§4.5): a gap request goes only between own devices, and a `GAP_REQUEST` from a contact is ignored. *Step 6b; orch, 2026-12-16.* | Each answer names older parents, so a restored account (with a stolen phrase, say) could ask its contacts for a whole conversation, step by step. |
| V13 | §7.1: the LAN `node_key` changes every 15 minutes | **Held while a device link is under way** (§2.2), then changed at once. *The owners, 2026-12-22.* No constant changes. | A change closes the session's link 5 s later and the code's hints name an endpoint that is then gone: the link failed whenever a change fell between the code and the end of the copy. |

Nothing else in the HLD changes. The manifest, the prekey record, the bundle, the invite bundle and the HLink design stay as they are.

---

## 1. Scope

**In scope:**
- **`hp-wire`:** the new wire objects of §7 (each with a version byte, a fuzz target and golden vectors), new content types, `CHANNEL_DEVLINK`, and new constants in `consts.rs`.
- **`hp-crypto`:** new labels (§7.6). No new primitive: X-Wing, BLAKE3, ChaCha20-Poly1305 / XChaCha20-Poly1305 and the AIK triple signature are all built.
- **`hp-identity`:** the device-link state machine (pure, §2), manifest building for an added device, revocation (§3), the sync state machine (§4), mailbox selection and assignment (§5), the backup version 2 (§6).
- **`hp-store`:** main migration 8 and relay migration 2 (§7.7).
- **`hp-session`:** sync content to own devices (§4.1); sessions with a new own device.
- **`hp-route`, `hp-net`, `hp-node`:** the device-link driver on `CHANNEL_DEVLINK`, mailbox duty in the router's store, mailbox handover, held announcements, the backup at the mailboxes, the restore lookup.
- **`hp-api`, `hp-cli`:** the commands and events of §8.
- **Tests:** §9.

**Out of scope:** groups (M5b), trusted-contact recovery (M12), every UI crate, BLE and HLink (M6), the account-migration mechanism (after M10; decision 6 only keeps the door open), linking over the internet (Q2).

---

## 2. Linking a new device

Words used below: **E** is a device the account already has (the existing device). **N** is the new device. N runs a node with no account yet.

### 2.1 The code (the later QR)

E's user starts a link (`Command::LinkDevice`, §8). E draws an ephemeral X-Wing key pair `(sk_E, pk_E)`, opens its LAN listener if it is not open, and shows the code. `hp-cli` prints the text form.

`LinkCode`, version `0x01` (`hp-wire`; not key-carrying, so no `suite_id`):

| Offset | Len | Field | Rules |
|---|---|---|---|
| 0 | 1 | `ver` | `0x01` |
| 1 | 32 | `commit` | `BLAKE3(DEVLINK_COMMIT ‖ pk_E)` (plain hash with the label as prefix) |
| 33 | 4 | `expires_min` | Unix minutes: `floor(now_ms / 60 000) + 10` (`LINK_CODE_LIFETIME`, §7.5). The code is expired once `floor(now_ms / 60 000) ≥ expires_min`, so it lives between 9 and 10 minutes (Q-M5a-10) |
| 37 | 1 | `hint_count` | `1..=4` |
| 38 | var | hints | each `family (1: 4 or 6) ‖ addr (4 or 16) ‖ port (2)` |

- Text form: `hushpeer-link:` followed by base64url without padding. Parsing rejects an unknown `ver`, a count out of range, a family other than 4 or 6, a zero port, a hint that is not a LAN address (below), an IPv4 hint after an IPv6 one, a hint given twice, and trailing bytes.
- Hints are E's local link addresses: IPv4 10/8, 172.16/12, 192.168/16, 169.254/16 and loopback 127/8; IPv6 fc00::/7 and loopback ::1. A public or CGNAT address is never put in a code. IPv6 link-local (fe80::/10) is not used: a hint carries no scope id, and such an address may be built from the interface's MAC address. Loopback lets two nodes on one machine (the simulator, tests) link; a loopback dial stays on N's machine. At most 4: IPv4 first, then IPv6. A listener on every address (`0.0.0.0`, the default) is named by the addresses of the LAN interfaces (M3 §3.2) of its family, the default route's first, as they are when the code is made.
- One code is good for **one** link session (§2.4). It expires after `LINK_CODE_LIFETIME`. E keeps `sk_E` in memory only, in a zeroizing type, and wipes it when the code ends.

### 2.2 Connection

N's user enters the code (`Command::JoinWithCode`, §8). N dials the hints in order with the M3 LAN dial (QUIC, `X25519MLKEM768`, masked datagrams), 250 ms apart and without giving up on the earlier ones, until one link is up (below). N answers only a LAN link that it dialed itself: `Hello` holds the code's proof, so a link that another device opened to N gets nothing. The link is an ordinary link of the link manager: it carries no account identity. Device-link messages travel on a new frame channel, `CHANNEL_DEVLINK = 0x03`, with the M4 net-message part header (`msg_type`, `msg_seq`, `part`, `parts`), so a message may span several frames.

- E accepts device-link messages only while it has a live code, with one exception: while E holds a resume entry (§2.7, from the commit point until the final `HistoryAck` or the end of `HISTORY_RESUME`), it accepts `ResumeHello`, and only that type, whether or not a code is live (orch, Q-M5a-27). Otherwise the channel's messages are dropped without an answer.
- **E hears this channel on LAN links only** (V9), `ResumeHello` included: a message on an internet link or through a peer's relay is dropped before its proof is looked at, so it gets no answer and counts neither toward `LINK_HELLO_RATE` nor as a wrong proof (§2.6). *Until 2026-12-30 only N looked at the kind of link.*
- The router and the net channel keep running on that link as on any LAN link. N has no account, so it has no interest filter and no tags.
- **Which address is E's** (the stand-in, 7950716312; orch, 2026-12-22; node-local, RFC 8305's connection attempt delay). A PC can list a VPN's or a virtual adapter's address first, and an address on the LAN can belong to another device that runs the app.
  - N says `Hello` on the first link that comes up. Links to other hints that come up meanwhile wait and get nothing; they are closed once E's `Offer` has opened the code's commitment. E sees one `Hello`, so two addresses of E never look like a code known twice.
  - If a link gives no `Offer` within half of `LINK_OFFER_TIMEOUT` (10 s) and there is another address to try, or if the other end closes it, N closes it and goes on with the next one, with a fresh key and nonce. If none is left, the link ends as before: `CodeExpired` when a device answered the link and not the code, `Unreachable` when none did.
  - N knows E's node from the `Offer` on. **A resume (§2.7) goes to that node only**, or to the one E has after a restart (§2.7), on whichever side opened the link: with discovery on, E may find N first. The hints are dialed again 250 ms apart, a round every 10 s.
- **N announces nothing before its account is open.** Its link manager runs without mDNS until then; discovery starts when the store is in place (§2.5 step 6), without a restart.
- **The LAN identity is held while a link is under way** (V13; the owners, 2026-12-22). The code names E's current endpoint, and the session runs on a link that a rotation (`NODE_KEY_ROTATION`, 15 min on the LAN; M3 §2.6) closes after its 5 s overlap. So neither changes until the link is over:
  - **E** holds from `LinkDevice` until the code has expired, the session has failed or was cancelled, or, after the commit point, the final `HistoryAck` came, N was removed, or the resume window (`HISTORY_RESUME`) ended.
  - **N** holds from `JoinWithCode` until the link has failed or its history copy is over.
  - **When it is over, the identity changes at once,** whatever its age. If nobody joins, that is when the code is cancelled or runs out, `LINK_CODE_LIFETIME` at the latest.
  - **Links in a row** do not keep one identity: a new code changes it first, also when it replaces an unused one, and names the new endpoint. Only while a session or a history copy runs does a new code keep the identity, since the change would cut that copy; it changes once both are over.
  - Nothing is stored: a node that stops starts with a new identity, as always. Internet links have their own `node_key` and are not touched.
  - **What it costs:** a listener on the LAN can tie the two devices' traffic together for longer than 15 minutes, for as long as the link and its history copy take.

### 2.3 Handshake

Messages (all `ver = DEVLINK_VERSION` = `0x02`; layouts in §7.2). `‖` is concatenation; `th_k` is the BLAKE3 hash of every device-link message so far, in order, each as `msg_type ‖ body` (§7.2).

1. **N → E `Hello`:** `pk_N` (a fresh ephemeral X-Wing key, 1 216 B) ‖ `nonce_N` (16 B) ‖ `proof = BLAKE3-keyed(derive_key(DEVLINK_HELLO, commit), pk_N ‖ nonce_N)` (32 B).
   - E checks `proof` in constant time against its live code's `commit`. A wrong proof is dropped silently and counted (§2.6).
   - **The first valid `Hello` binds the code.** A second valid `Hello` from another link while the session is not finished aborts the session on both sides with `CodeSeenTwice` (§2.6), and the code is burned.
2. **E → N `Offer`:** `pk_E` (1 216 B) ‖ `ct_1 = XWing.Encaps(pk_N)` (1 120 B) ‖ `nonce_E` (16 B).
   - N checks `BLAKE3(DEVLINK_COMMIT ‖ pk_E) == commit`, else it aborts (`BadCommit`). Then `ss_1 = XWing.Decaps(sk_N, ct_1)`.
3. **N → E `Accept`:** `ct_2 = XWing.Encaps(pk_E)` (1 120 B) ‖ `mac_N` (32 B).
   - Keys: `prk = derive_key(DEVLINK_KEY, commit ‖ th_3' ‖ ss_1 ‖ ss_2)`, where `th_3'` is the hash of `Hello`, `Offer` and the `Accept` up to `ct_2`.
   - `mac_N = BLAKE3-keyed(derive_key(DEVLINK_MAC_N, prk), th_3')`.
   - E decapsulates `ss_2`, derives `prk`, checks `mac_N` in constant time, else aborts (`BadMac`).
4. **E → N `Confirm`:** `mac_E = BLAKE3-keyed(derive_key(DEVLINK_MAC_E, prk), th_4')` (32 B), where `th_4'` covers messages 1–3. N checks it, else aborts.
5. Both derive:
   - `k_EN = derive_key(DEVLINK_SEAL_EN, prk)`, `k_NE = derive_key(DEVLINK_SEAL_NE, prk)`: ChaCha20-Poly1305 keys for the sealed phase, one per direction. Nonce, associated data and counter rules: §7.2.
   - `th_hs` = the hash of messages 1–4 as encoded; kept for the session's associated data (§7.2).
   - `resume_secret = derive_key(DEVLINK_RESUME, prk)`, kept by both until the history copy ends (§2.7).
   - **Short code** `sas = derive_key(DEVLINK_SAS, prk)`, read as a big-endian u64, modulo 10⁶, shown as 6 digits.
   - `ss_1`, `ss_2`, `sk_N`, `sk_E` and `prk` are wiped once the values above exist.

**Byte-level readings** (orch's Python reference, `reference/session/devlink*.py` and `reference/vectors/m5a-devlink.kat`, agrees with Rust on every byte; orch, 2026-12-16):
- **Labels** (Q-M5a-1). In `commit` the label is its ASCII bytes (`hushpeer/v1/devlink/commit`, 26 B) with no length prefix, then `pk_E`, as M1b's `TH1` uses its prefix. Every `derive_key` takes its label as the BLAKE3 derive-key context and gives 32 B.
- **`th_3'`** (Q-M5a-2) = `BLAKE3(0x01 ‖ Hello body ‖ 0x02 ‖ Offer body ‖ 0x03 ‖ ver ‖ ct_2)`: `Accept`'s `msg_type`, its `ver` byte, then `ct_2`.
- **Random draws** (Q-M5a-8). E draws the `sk_E` seed (32) for the code, then at the first valid `Hello` `nonce_E` (16) and the encapsulation seed for `ct_1` (64), and at a resume `nonce_E'` (16). N draws the `sk_N` seed (32), `nonce_N` (16), at `Offer` the seed for `ct_2` (64), and at a resume `nonce_N'` (16). The order of draws is free: nothing depends on it.
- **Plain or sealed `Abort`** (Q-M5a-17). A side "has keys" once it has derived `k_EN` and `k_NE`: E when `mac_N` has checked, N when `mac_E` has. E aborting on a bad `mac_N`, and N on a bad `mac_E` or a bad commit, send a plain `Abort`; every later abort is sealed.
- **A second valid `Hello` after the commit point** (Q-M5a-16) gets no answer, since the code is used (§2.6), and aborts nothing. Before the commit point both sessions abort: the first with its plain or sealed `Abort`, the second with a plain one. E burns the code at the commit point.

**What this gives.** Only the holder of `sk_E` (the device that showed the code) can learn `ss_2`, so N talks to the right E, by a post-quantum KEM and a BLAKE3 commitment. Only the holder of `sk_N` can learn `ss_1`. E does not yet know that its peer is the device the user is holding: that is what the short code is for (§2.4).

### 2.4 Confirmation on both devices

Sealed messages from here on (`Sealed { ctr, ct }`, §7.2). **No account detail reaches N before E's user has typed the digits.**

1. **N shows the 6 digits** right after `Confirm`, with "type these on your other device". N knows nothing about the account yet and needs nothing from E to show them.
2. **E's user types the 6 digits shown on N** into E (`Command::ConfirmLink { digits, copy_history, auth }`, §8), with the user authentication of §3.5. E compares in constant time.
   - Three wrong entries abort the session (`WrongDigits`) and burn the code.
   - `copy_history` is the user's choice for this link. It defaults to on in `hp-api` and `hp-cli` (Q1, the owner); the UI milestone asks each time, with on preselected.
   - The authentication unlocks the account slot of E's vault, which E needs for `root_seed` and the AIK.
3. **E → N `AccountHello`** (sealed), sent only after step 2 succeeds: the account's display name, the number of devices in the current manifest, E's device label (§2.8), and `node_again`, the LAN node id by which N finds E after a restart of E's app (§2.7).
4. **N's user** sees the account name and E's label and accepts or declines (`Command::ConfirmJoin { accept }`). N sends `JoinAnswer { accept, label_N }` (sealed), with the label its user gave the new device.
5. Only after an accepting `JoinAnswer` does E send `DeviceOffer` (§2.5).

Typing the digits on E, rather than comparing two screens, was confirmed by orch on 2026-12-16: with comparing, a user in a hurry can accept a session whose N shows nothing. With typing, E cannot accept unless the user reads the digits from a device that ran this very session. Whoever wins the handshake with a stolen code therefore learns nothing about the account: it never sees the right digits typed on E.

### 2.5 What moves, and the commit point

After both confirmations:

1. **N → E `DeviceOffer`** (sealed): N's new device entry (`device_id`, `dsk_pub`, `dik_pub`, generated by N from its own RNG, M1a §4) and N's first signed prekey record (signed by N's DSK). E checks the `device_id` rules of M1a §4 (not all zero, not in the current manifest, not in its `revoked` list), that the account has fewer than `MANIFEST_MAX_DEVICES` devices, and the prekey record's signature. N sends `added_at = 0`, and E refuses any other value with `BadRecord` (Q-M5a-11): E sets the field itself.
2. **E** builds manifest `version = max(stored + 1, now_s)` (M1a A2) with N added (`added_at = now_s`) and signs it with the AIK. It is **not published yet**.
3. **E → N `AccountState`** (sealed, a stream of state records, §7.3), in this order:
   1. `root_seed` (32 B; N re-derives the AIK and checks that `BLAKE3(0x02 ‖ aik_pub)` equals the manifest's `account_id`, else it aborts with `BadAccount`);
   2. the new manifest; right after it `LinkedBy`, E's own `device_id` (the device that sends this stream; orch, issue #1, 7925413089 and 7925670810): exactly once and the very next record after the manifest, a device of that manifest and not N, else N aborts with `BadRecord`. N uses it for the link-time marks of §4.4 (every other manifest device but E is marked on the transferred kind 6 rows) and does not store it. Then the prekey record of every own device;
   3. own address key sets (the current one and any old one still listened on, M1a §8.3);
   4. contacts: per contact its row (name, nickname, verified flag, origin), its stored manifest, its prekey records, its newest two address key sets;
   5. the blocklist;
   6. invites: every open invite with its seed, kind, options, state, label and maker (`creator_device_id`), and a reusable invite's prekey seeds. A single-use invite's prekey seeds are never sent: its invite seed may go, so N can show and revoke the link, but a single-use secret that opens a request exists on one device only, so the link is answered exactly once (orch);
   7. settings (§8.3);
   8. mailboxes: the account's own mailbox assignments (§5.3) and the owners the account serves (§5.4), with their keys;
   9. the sync state (§4.2: the clock, the newest op per key, the `sync_gone` rows of §4.4, contact tombstones) and the own device labels (§2.8);
   10. `End { count, hash }`: `count` is the number of records before `End`, the `Padding` records included; `End` itself is not counted (Q-M5a-3). The hash covers the same records.

   The stream is padded with `Padding` records so that its total length is a multiple of 64 KiB (a LAN observer sees the size in steps of 64 KiB, not the contact count). **Total length** is the sum of the record encodings (`kind ‖ ver ‖ len ‖ body`), `End` included; the `StateRecords` framing and the AEAD tags are not counted (Q-M5a-4). If the gap is smaller than one record header (1 to 5 B), one more step of 64 KiB is added. The padding may be cut into any number of consecutive `Padding` records (Rust uses records of at most 32 KiB), and N accepts any cut; only their total is fixed.

   **Packing** (Q-M5a-5, for `StateRecords` and `HistoryRecords`): greedy. Records go in order into as few messages as fit, and a new message starts only when the next record would not fit in `DEVLINK_SEALED_PLAIN_MAX`.

   **Never sent:** ratchet sessions, skipped keys, own signed prekey seeds, E's device keys, outbox rows, held envelopes, fragments, lanes of received requests, the relay store, `engine_state`.
4. **N** writes everything into a temporary sibling directory (`<dir>.creating-<16 hex>`, the M1a C4 rule), with its own vault: it wraps its own DMK and AUK with the passphrase its user gave N, and seals `root_seed` under its AUK. It checks the `End` count and hash, commits, and sends `Stored { hash }` (sealed). **N renames the directory into place only when E confirms that it got `Stored`**: by a `HistoryRecords`, a `HistoryEnd` or a `ResumeOffer` (orch, 2026-12-16). Nothing else confirms it. An `Abort`, sent or received by N, before N has renamed its directory makes N delete it and report that linking failed (a hash that does not match, an idle timeout crossing `Stored`); after the rename, N stays linked and reports "history copy incomplete" (orch, 2026-12-16). If N hears nothing that confirms within `HISTORY_RESUME` (resume attempts included, §2.7), it deletes the directory and reports the failure. So no half-linked N survives a lost `Stored`.
5. **Commit point.** E decides at `Stored`: either it accepts it (the matching hash) and publishes, or it sends `Abort`, never both. **Once it has published, E never undoes the publish and never drops N without a revocation** (orch, 2026-12-16): a bad message from N after that still gets a sealed `Abort` (`BadRecord` or `BadMac`) and E drops the resume entry at once (a resume is for drops), but whether E offers removal is the confirmation rule's (step 7), and removal is an ordinary revocation (§3.2). **One transaction, on an unchanged manifest** (orch, 2026-12-22): E stores the new manifest, the publish mark (`manifest_publish_pending`), N's prekey record, N's label and N's marks (§4.3) together or not at all, and only if its own stored manifest is still the one the new manifest was built on at the `DeviceOffer`. If that changed (the user removed a device meanwhile, or a newer own manifest arrived), or if the transaction fails, E stores nothing, publishes nothing and sends `Abort` (`Internal`); the user links again. **Security:** without the check, a link under way would put back a device the user had just removed. Until `Stored`, E keeps of the state it sent only the kind 6 rows, which the marks need; the rest, `root_seed` first, is wiped once it is sealed. On `Stored` with the matching hash, E stores the new manifest and publishes it: by fan-out to every contact (content `MANIFEST` 0x10, with N's prekey record, content `PREKEY` 0x11), and to its other own devices. Contacts accept it by M1a §5.3 and from then on encrypt to N as well (M1b fan-out).
6. **Sessions of N.** N sets up a session to every own device (starting with E, over the device link as an ordinary route link) and to every contact device, each by the M1b setup with the stored prekey records. Contacts' devices learn N's prekey record from step 5. N never shares a ratchet with E.
   - **A setup that comes before the manifest that lists N** (orch's ruling on the L1 race, 2026-12-17). A device that receives a completed contact-mode setup claiming a device of an account it already knows (a contact's, or its own account), where that account's stored manifest does not list the device yet, **holds it instead of refusing it**. It reads only the identity block (as for the refusal, `K1` only), keeps the setup's bytes sealed, derives no session key and sends nothing, not even the fragments' routing acks. It opens the setup only when that account's next accepted manifest lists the device, with every check of M1b §3.4 as for any setup (prekey, identity, key confirmation, `seen_setup`); the held envelopes the new session opens follow. Each is held for at most `HISTORY_RESUME`. The hold's bounds (orch, 2026-12-17): at most one setup per (account, claimed device); at most `SETUP_HOLD_MAX` (64) in all; at most `SETUP_HOLD_PER_SENDER` (16) per sending contact, counted by the account of the bound link (M4 §15.15) the setup's last fragment came on (a setup that came on no bound link counts only against the 64). When a bound is reached, the new setup is not held and nothing held is pushed out; a second, different setup for a pair already held is treated the same (result `HoldFull`). **Every setup whose identity block opens and that gives no session takes such a place, whatever the reason and whoever it names** *(the Stand-in, issue #1, 8093602026 point 1; orch, 2026-12-26)*: one in an unknown or blocked name, one that names a listed device and fails a check, and one that is held. The place is kept for `HISTORY_RESUME` from the arrival, also when the held setup itself goes before that; it is free at once only if the held setup opens. Before, only a setup in a contact's name took one, so a contact could fill its 16 places with claims in somebody's name, let an accomplice's new device send a setup over the same link, and see whether that one was held: then the name was unknown here. With a device that the contact really has, it could ask the other way round. The places aren't stored: after a restart none is taken, for any name. A setup from a device of an account that is not known, or is blocked, is refused with `UnknownInitiator` as before; a revoked device's held setup goes, and so does every held setup of a contact that is removed (here or by an own device's `ContactRemoved`), blocked, or dropped while provisional, whether or not there is a session with the device; none of them opened, so their fragments may come again and are judged as a new setup's. A held setup is a sealed `held_setup` row (§7.7) and survives a restart; `HISTORY_RESUME` from its arrival stays its limit (`hp-session` `Device::open_held_setups`, called by `hp-node` whenever `known` is rebuilt after a manifest is accepted; `hp-node` passes the bound link's account with each envelope, `Device::deliver_from`). **The router treats every setup that opened as consumed,** whatever became of it: a session, held, refused, no place in the hold *(orch, issue #1, 8015953990 point 2; `Device::setup_opened`)*. It was for this device, and nobody else can use it. Before, one that was refused went on being carried and listed, and one that was held did not. So a contact could send a setup in the name of any account and see from the next summary whether that account is a contact here. Nothing is trusted earlier: the hold only waits for the same manifest check, and the bounds stop a contact, or anyone claiming one, from filling the store.
   - **A setup that can be sent again.** When a completed setup gives no session (it is refused, finds no place, **or is held**), the `seen_envelope` entries of its fragments are deleted; those of a held one are written when it opens. *(Of a held one too since 2026-12-26, the Stand-in, 8093602026 point 1: while they stayed, a contact that sent the same fragments again saw from its share of the pending objects, or as a mailbox from `MAILBOX_FETCHED`, whether the setup was held, so whether the account that it names is a contact here. And a mailbox dropped the copies of what was only held.)* A setup's fragments are deterministic (the object id is derived from the setup), so the sender's re-send of the same setup gives the same envelopes, and they are taken again; the last fragment of a setup that gave no session is not marked seen. Before, such a re-send was dropped as a replay, on `main` too. A replay of a refused setup costs the receiver one decapsulation again, as any new setup does; `seen_setup` still stops a setup that opened from opening twice.
   - **A contact's device that an own device's op gives** (the session rule; orch 7931981588, confirmed 7949035427 and 7951587530). When an own other device's op (§4.4: a `ContactAdded`, kind 1, or a `ContactPrekey`, kind 2) gives this device a device of a contact that it can set up with, that is a device listed in the contact's stored manifest with a stored (verified) prekey record, and this device has no session with it, this device sets one up as N does here, by the M1b setup in contact mode. **A prekey record accepted late counts too** (orch, 7949644726 and 7966065250): when a contact's manifest, also the one that confirms a provisional contact, lets in a record that waited for it (`IdentityEvent::PrekeysAcceptedLate`, M1a §5.4), the same check runs for that contact. **A record that ran out**, made `SPK_ROTATION` + `SPK_GRACE` (14 days) ago or more, gets no setup, since a device that was on since has deleted its secret (M1a §5.4): nothing is sent, and the newer record starts the rule again when it comes, or the next start does. The device that learned of the contact by the op does it; the contact's other side needs nothing new. A setup that reaches the contact before the manifest that lists this device is kept by the contact's L1 hold above. Never for a blocked or removed contact, or one still provisional, and never for an own device. No mark is kept: at every start the same check runs over every device of every contact without a session (orch, 7969007365), from the first engine tick on, when the app is usable, `START_SETUP_CONTACTS_PER_TICK` contacts a tick. **A failed commit loses no setup** (orch, 7972740741): the setups' outbox rows wait apart, sealed once, until a commit has written them, so a session is never stored without its setup queued; the start check pauses meanwhile, and a stop then stores neither, so the next start sets up again. *Built:* `hp-node::engine::contact_setups`, run by `repair_step` for the accounts of the `ContactAdded` and `ContactPrekey` effects, by `Live::late_prekeys` for a late record, and by `Live::start_setups` for every contact after a start.
7. **History, and the end of the link** (§2.7): E always ends with `HistoryEnd { count }`, with `count` 0 when no history is copied, and N answers with the final `HistoryAck { upto = count }`. **E counts N as confirmed** on anything N can only send once it is confirmed: any `HistoryAck`, or any message from N's device that opens in a normal session (step 6; N sets one up with E first). A `Resume` does not count. Only if none has come by the end of `HISTORY_RESUME` does E tell its user that the new device did not confirm, and offer to remove it (a revocation, §3); if one comes later, E withdraws the offer (the Stand-in and orch, 2026-12-16). A session message needs the device keys that E itself put in the manifest, so nobody else can fake the confirmation; so a lost final ack never makes E offer to remove a working device.

### 2.6 Failures

| Case | What happens |
|---|---|
| Code expired, or used | E answers nothing on `CHANNEL_DEVLINK`. N reports `CodeExpired` after `LINK_OFFER_TIMEOUT` (§7.5) with no `Offer`. |
| No hint reachable | N reports `Unreachable` when the last hint's dial has had its time (10 s after it began). |
| Wrong proof | Dropped silently and counted. It never burns the code: a wrong proof cannot succeed against a 256-bit `commit`, and burning would give any LAN device a free way to stop linking. E checks at most `LINK_HELLO_RATE` (4) `Hello`s per second per link and drops the rest unchecked. After `LINK_BAD_HELLO_MAX` (8) wrong proofs within one code's life, E shows `CodeAttacked`; the code stays live and the user may cancel it. Every `Hello` on a link counts toward the rate, valid or not, over a rolling second; one over the rate is dropped unchecked and not counted as a wrong proof; `CodeAttacked` shows once, when the 8th wrong proof is counted (Q-M5a-18). |
| A second valid `Hello` | Both sessions abort with `CodeSeenTwice` and E shows that another device knew the code. |
| `BadCommit`, `BadMac`, a sealed message that does not open, a wrong counter, an unknown, malformed or out-of-order message | Abort, both sides. No retry with the same code. The reason (Q-M5a-9): `BadCommit` for a `pk_E` that is not the committed one; `BadMac` for a bad `mac_N` or `mac_E`, a sealed message that does not open, and a counter that is not the next one; `BadRecord` for anything malformed, unknown (a `msg_type`, `ver`, inner type or record kind) or out of order, plain or sealed. |
| User declines on N or E; three wrong digit entries; `auth` refused | Abort. E wipes the unpublished manifest. |
| Timeouts | From `Hello` to both confirmations: `LINK_CONFIRM_TIMEOUT` (2 min). "Both confirmations" are the right digits typed on E and an accepting `JoinAnswer`; both sides enforce it, E from its first valid `Hello`, N from sending `Hello` (Q-M5a-12). Any later gap with no message: `LINK_TRANSFER_IDLE` (30 s). Then abort. |
| Link lost before `Stored` | Abort. Nothing was published by E. N deletes its temporary directory (a leftover one is removed at the next start, as M1a C4). The user starts again with a new code. |
| Link lost after `Stored` | E has published; N has not renamed its directory until E confirms (§2.5 step 4). N resumes (§2.7), with or without history; a `ResumeOffer` confirms `Stored`. No confirmation within `HISTORY_RESUME`: N deletes its directory and reports the failure, and E, having heard nothing that confirms N (§2.5 step 7), offers its user to remove the new device. |
| E's manifest already has 8 devices | E refuses at `DeviceOffer` with `TooManyDevices`; the user must revoke a device first. |
| E's own manifest changed since the `DeviceOffer` (the user removed a device, another own device's newer manifest arrived) | At `Stored` E stores nothing and aborts (`Internal`): the manifest it built would undo the change. The user starts again. While a revocation is being signed (§3.2) and `Stored` arrives, the one that commits first stands: the link aborts, or the revocation gets `Error { Busy }`. |
| Crash of E between `Stored` and publishing | On restart E finds the stored manifest unpublished (`manifest_publish_pending`, §7.7) and publishes it. |
| Crash of N between the rename and its session set-ups (§2.5 step 6) | On restart N finds `link_setup_pending` (§7.7), which was written with its account, and sets up a session with every own and contact device it has none with. The commit that writes the set-ups clears the mark. |
| The commit of N's session set-ups fails (a storage error, no restart) | The set-ups' outbox rows are kept in memory and go in the next commit, together with their sessions, so a session is never stored without its set-up (the next start would skip it). `link_setup_pending` stays until that commit. A device forgotten meanwhile gets none. |
| Either device, or both, stops during the history copy (a crash, or the system ends the app) | The copy goes on at the next start, if `HISTORY_RESUME` has not passed since its last commit (§2.7, "After a restart"). If it has, or the other device no longer has its half, N stays linked and marks its history as not whole: `HistoryCopied { complete: false }` at that start and at every later one. N before its rename is not covered: its directory goes, as when `Stored` is lost. |
| E cannot take the history snapshot after the commit point | E sends `HistoryEnd(0)`: N is confirmed and linked, with no history. E's user is told that the copy is not complete. |
| E's own manifest changes between `DeviceOffer` and `Stored` (the user removes a device, or another own device's newer manifest arrives) | At the commit point E finds that the stored manifest is not the one the new one was built on. It stores and publishes nothing and aborts (`Internal`): the change stands, and the user links again with a new code. |

"Abort" sends `Abort { reason }` (sealed when keys exist, plain before) and closes the session; it never closes the link itself, which other traffic may use.

### 2.7 History copy

When `copy_history` is on, after the commit point E sends `HistoryRecord`s (sealed, §7.3) over the same session, **newest first**. N is usable from the commit point, and the chat list works as soon as the first round is in. The owner, 2026-12-12: "for message history i know it will take time, just try to keep it as fast as possible".

1. **The order is fixed at the commit point.** E reads one snapshot: the conversations, ordered by last activity, newest first: the last message that the user sees, or else when the contact was added (as in the backup, §6.2). Messages whose `expires_ms` has passed are not sent; disappearing timers keep their absolute `expires_ms`. An edit expires with the message it edited: it is sent with the earlier of the two `expires_ms`, and not at all once that message has expired on E, since the edit holds the text that was to disappear.
2. **Tails first.** In the first round, for each conversation in that order, E sends its row, then its newest `HISTORY_TAIL` (50) messages, newest first, each with its reactions and parent edges.
3. **Then the rest**, newest first, round-robin across the conversations in batches of `HISTORY_TAIL`.
4. **Seek.** When the user opens a conversation whose older part is not copied yet, N sends `HistorySeek { conv_id }` (sealed, §7.2). E then sends the rest of that conversation next, after the records already in flight.
   - The flow-control window bounds the wait to those records: at most `HISTORY_AHEAD_MAX`, about 1 s at 5 MB/s. So no second stream is needed.
   - There is one seek at a time, and a new one replaces it.
   - A seek for a conversation already done, or not in the copy, is ignored.

- **Any order works on N.** Each `Message` and `Reaction` carries its own `graph_pos`, and each `ParentEdge` names its parent. A parent edge whose parent has not arrived yet is kept as pending, as for a message delivered out of order (M1b), and is resolved when the parent arrives.
- **Acknowledgements.** N stores records as they come, in transactions, and acknowledges each transaction (`HistoryAck { upto }`, sealed). `upto` counts records in the order E sent them, seeks included. E keeps that order, so a resume (below) is unchanged.
  - **When N commits and acknowledges** (orch, from the Stand-in's deadlock find, 2026-12-16): at `HISTORY_TXN_RECORDS` records, or at `HISTORY_AHEAD_MAX / 2` (2 MiB) of record encodings past the last ack, whichever comes first. Without the second rule, 500 large records fill E's window before N's transaction is full, both sides wait, and a resume repeats the stall.
  - **Never inside a message** (issue #1, 8005789664): an ack that is due before a message's last `MessageMore` piece comes right after that piece. So `upto` always stands between two whole items, and N needs nothing but its store to go on from there. It adds at most one message to what E sends past the last ack, far below the window. A `Resume` or a `HistoryAck` whose `upto` is inside a message is `BadRecord`.
  - **How N counts** (Q-M5a-29): record by record, the encodings `kind ‖ ver ‖ len ‖ body`. N acknowledges right after the record that brings the count to 2 MiB or more, and that ends an item. The count starts again at 0 after every ack and after a drop. The 2 MiB is written as half of `HISTORY_AHEAD_MAX`, never as a number of its own, so the two cannot drift apart.
- **The end** (orch, Q-M5a-6). After its last history record, E sends `HistoryEnd { count }` (sealed, §7.2), where `count` is the position of the last history record in E's order, the same number `upto` uses, so a record sent again after a resume counts once (0 when `copy_history` is off: then `HistoryEnd` is E's first message after `Stored`). N commits everything up to `count`, then sends the final `HistoryAck { upto = count }`, shows how many conversations were copied in full, and wipes `resume_secret`. E counts the link as done on that ack and wipes `resume_secret` and the resume entry. A `HistoryEnd` whose `count` is not the position of the last record N got aborts with `BadRecord`.
- **N's writes** (the ≥ 5 MB/s target, D2) run as a pipeline: receive, open on a worker thread, then one writer thread.
  - Each acknowledged batch is one transaction, with prepared statements and inserts in key order.
  - The database is WAL with `synchronous=NORMAL`, never `OFF`. A crash loses at most the unacknowledged batch, which the resume sends again.
  - Step 6 measures 500 against 5 000 records per transaction and keeps the faster as `HISTORY_TXN_RECORDS`.
- **No compression.** The copy has no padding, so compressed sizes would show something of the content to anyone watching the LAN.
- **Flow control** (orch's reading Q-M5a-28, confirmed). E counts the encodings (`kind ‖ ver ‖ len ‖ body`) of the history records it has sent past the last acknowledged one, and sends a `HistoryRecords` message only if all its records fit within `HISTORY_AHEAD_MAX` (4 MiB). A message is never split to fit. `HistoryEnd`, `Abort` and the message framing are not counted. A message is at most `DEVLINK_SEALED_PLAIN_MAX`, so one always fits once N has acknowledged everything. After a resume, the count starts again from `Resume.upto`.
- **Resume:** if the link drops after `Stored`, with or without history (Q-M5a-14 as changed by orch: E keeps the resume entry until the final ack in both cases), N re-dials the same hints within `HISTORY_RESUME` (5 min), and here too sends `ResumeHello` only on a LAN link that it dialed: by then it is a full node with links to others. The window starts at each drop and starts again at the next one (Q-M5a-13). A resume **never reuses a key or a nonce**: it runs with fresh keys and counters from 0.
  1. N draws a fresh `nonce_N'` (16 B) and sends `ResumeHello { nonce_N', resume_id }` (plain, §7.2), with `resume_id = BLAKE3-keyed(derive_key(DEVLINK_RESUME_ID, resume_secret), nonce_N')[0..16]`. No fixed session id is ever sent: the id changes with every resume, and only a holder of `resume_secret` can make one.
  2. E finds the session whose `resume_secret` gives that `resume_id` (it tries its few live copies, in constant time each). It refuses a `nonce_N'` it has already seen for that session (it keeps every `nonce_N'` until the copy ends), so a replayed `ResumeHello` gets no answer. Otherwise E draws `nonce_E'` (16 B) and sends `ResumeOffer { nonce_E' }`. A valid `ResumeHello` ends E's old session for that copy at once and replaces it, even while E still thinks the old link is up (N may see a drop 30 s before E's link times out; orch, 2026-12-16). Only a holder of `resume_secret` can make one, so nobody else can cut a copy off this way.
  3. Both derive `prk' = derive_key(DEVLINK_RESUME_KEY, resume_secret ‖ nonce_N' ‖ nonce_E')`, then `k_EN' = derive_key(DEVLINK_SEAL_EN, prk')` and `k_NE' = derive_key(DEVLINK_SEAL_NE, prk')`, and wipe `prk'`. Counters start at 0 in both directions; the associated data uses `th_r = BLAKE3(th_hs ‖ 0x07 ‖ ResumeHello body ‖ 0x08 ‖ ResumeOffer body)` (each message as `msg_type ‖ body`) in place of `th_hs`. Every resume starts from `th_hs`, never from an earlier `th_r` (Q-M5a-7). Because `nonce_E'` is fresh, even a `ResumeHello` replayed before E saw it gives keys that only N can use.
  4. N sends `Resume { upto }` sealed under the new keys (`upto` 0 when nothing is stored yet); E continues from `upto`, and ends with `HistoryEnd` as above. A first sealed message that does not open aborts the resume.
  - After `HISTORY_RESUME` with no resume, the copy ends and both wipe `resume_secret`. If N had already confirmed `Stored`, it shows how many conversations were copied in full; if not, it deletes its directory (§2.5 step 4). E offers removal only by the confirmation rule (§2.5 step 7).
- **After a restart** (the Stand-in's phone, issue #1, 8005764887; orch, 8005789664). Android ends apps in the background, so both ends keep in their store what a resume needs, until the final `HistoryAck` or the end of `HISTORY_RESUME`:
  - **N** (`history_in`, §7.7): `resume_secret` (sealed), `th_hs`, E's device id and node id, the code's hints, and `upto` with the number of conversations. It writes the row into its new store before it sends `Stored`, and `upto` in the transaction of each commit. So its `Resume` says exactly what its store has. The last commit deletes the row.
  - **E** (`history_out`, `history_out_conv`): `resume_secret` (sealed), `th_hs`, every `nonce_N'` it has answered, its LAN port, the conversations in the copy's order, and how far each one is with N: the place (`received_ms`, `sent_ms`, id) of the last message that N has acknowledged in it. The row is written in the transaction of the commit point, a place with each ack, and a nonce before its `ResumeOffer` goes out.
  - **E goes on behind those places**, in the same order: what is left of the tails first, then the rest. It reads the messages again, those of the commit point only (`max_rowid`), and leaves out what expired or was deleted meanwhile, as at any load. If E stopped between N's commit and its own write, N gets those messages a second time and leaves them out, as it does with every message it has. Positions go on from N's `upto`, whatever E had.
  - **A link that has gone silent** *(the Stand-in's phone test, issue #1, 8097626356; orch, 2026-12-26)*. An app that is killed says no goodbye, so N holds its link for up to 30 s although E is back within a second. If another LAN link to E's node is up, N ends the session on the link in use and sends its `ResumeHello` on the other one once nothing has come for 2 s (`LINK_SILENT_MS`, node-local), and at once if the other link is to the node that E has after a restart and the one in use isn't. Without a second link to E nothing changes. Nobody else can bring it about: the second link needs E's key, and the resume `resume_secret`, as at any drop.
  - **Finding each other.** After a restart E's LAN identity is the Ed25519 key whose RFC 8032 secret key is the 32 B `derive_key(DEVLINK_RESUME_NODE, dik_seed ‖ resume_secret)`, with `dik_seed` E's own (M1a §4, the 32 B X-Wing seed), at the port its code named if that is still free. The node id is its public key; what else belongs to a LAN identity is random at each start, as always (M3). This and the setup of a session are the only places where `dik_seed` is used, each under labels of its own. **Only E can make the seed.** N has `resume_secret` too, so with that alone it could pose as E's node (issue #1, 8015293637). E names the node id in its `AccountHello` (N checks only that it isn't zero: a wrong one makes the resume fail and nothing else), before N has anything to store, so a stop of E at any later point is covered. N sends its `ResumeHello` to that node or the one of the link, and to no other. With discovery on, N finds E also at another port. E holds this identity until the copy is over, as before (§2.2). If two copies are open when E stops, the identity is that of the copy whose commit point was later; the other new device's history then ends as not whole.
  - **What comes twice** after a stop of E between N's commit and E's own write: a conversation's row, a message, a reaction and a parent edge that N has already are left out by their key, each on its own. They still count in `upto`. A seek is kept by neither end: E goes on in the order above, and N sends the seek again if its user still waits for that conversation.
  - **The window** is 5 min here too, counted from the last commit (N; at first the one that wrote its account) or the last ack (E; at first the commit point), since neither can know when it was stopped.
  - **The end.** With the final ack both rows go. When the window passes, the copy breaks or the other device is removed, the secret is deleted at once. E's row stays, without it, as long as N has not confirmed: E then offers the removal of §2.5 step 7 at each start. N's row stays for good, as the mark that its history is not whole. Asking for the rest again is not in M5a.
  - **Security.** The secret is sealed under the device key like a session's state, for minutes, and opens nothing but the rest of this copy: no account key, and no message that was sent before (each session of the copy has its own keys, and `resume_secret` with a recorded `ResumeHello` and `ResumeOffer` gives those of a resume, so it must go with the copy). It is never in a backup or in a device link's transfer. Someone on the LAN sees E's node id change at the restart, as at any start, and can't tell from it that a copy goes on; the port, which can stay the same, ties the two starts of E together, which the same address does anyway.
- History is never sent through a relay, an anchor, a mailbox or the internet; only on the device link.

### 2.8 Device labels

A device label is a short user-given name ("work laptop"), normalised by M1a §9, at most 32 bytes. It is **never** in the manifest or any object a contact sees. It is stored in `own_device` (§7.7) and synchronised between own devices (§4). `hp-cli` takes it as an argument.

### 2.9 Threats

| Who | Can | Cannot |
|---|---|---|
| Someone who sees the code (a shoulder, a camera, a screenshot) | Within `LINK_CODE_LIFETIME`, from the same LAN, send a valid `Hello` and reach the digit step on E. If they win the race against N, N's own `Hello` aborts both sessions (`CodeSeenTwice`), or N shows no digits. | Make E accept without the user typing digits that only a device in this session shows. Impersonate E to N (no `sk_E`). Learn anything sealed. |
| Someone on the LAN without the code | See that two devices exchanged masked QUIC datagrams, and roughly how much (in 64 KiB steps for the account state; the history size is visible). Send junk to E's listener (dropped and rate-limited; after 8 wrong proofs E shows `CodeAttacked`, and the code still works). | Produce a valid `Hello` (needs the 256-bit `commit`). Impersonate E to N. Read the transfer: QUIC with `X25519MLKEM768`, and inside it the two X-Wing secrets. |
| A quantum adversary recording the LAN | Nothing beyond the above: every key in the path has a post-quantum part (X-Wing twice, `X25519MLKEM768` underneath); E is authenticated by a hash commitment, N by the digits typed by the user. | |
| A malicious new device the user chose to link | Everything an own device has. Out of scope: the user decided. | |

---

## 3. Revocation, and moving to a new phone

### 3.1 Command

`Command::RevokeDevice { device, auth }` on any own device. `device` is a device id from `Event::OwnDevices` (§8). `auth` is the user authentication of §3.5.

### 3.2 Steps (one transaction, then the sends)

1. Unlock the account slot with `auth`; derive the AIK.
2. Build the manifest `version = max(stored + 1, now_s)` without the device, with its id added to `revoked` (M1a §5.1). A full `revoked` list (32) fails with `TooManyRevoked` (M1a: the account needs a new account; Q6 lists this).
3. Rotate the address key set **at once** (V4): new `tag_key`, `addr_key`, `intro_key`, and **new keys for every mailbox** (the revoked device knows the old ones); the mailbox update of §4.3 is folded in. The old set is listened on for `AKS_OLD_LISTEN` epochs as before (M1a §8.3).
4. Invites (Q4 "Replace them"; orch's rulings 7812318125 and 7812439098, the Stand-in's 7812342121): every open invite, single-use and reusable, is revoked: state 4, its seed, access key, bundle, prekey seeds and stored requests deleted, and an `InviteRevoked` (§4.2) made for each in this transaction, for the own devices of the new manifest (so the maker of a single-use link stops answering it too). The reusable ones are reported to the user (`replaced_links`) to re-share as new links, made by the revoker, which stay open everywhere.
   - **Another own device that applies this manifest** (it removes a device) closes in the same transaction the open links, both kinds, that the removed device made, or any device of the manifest's `revoked` list, and the ones it made itself, since it cannot know which of its invite ops the removed device already took by sync. Each gets an `InviteRevoked` and is reported to the user as the revoker reports its links. Links made by another current device are left alone: that device does the same for its own. (A device that leaves by itself is the exception: the reusable links stay open, §3.4.) There is no rotation of a reusable link by a "chooser" device.
   - **An invite op whose maker is revoked:** an `InviteCreated` or `InviteChanged` whose `creator_device_id` the current own manifest lists as revoked is stored (its `sync_lww` row) with the link revoked: no seed, no access key; an `InvitePrekey` for such a link stores no seed. So a link that the removed device made, or re-sent, before or after the revocation never opens on a device that has the manifest, in either order of arrival.
   - A request to a link closed this way is refused like one to any revoked link.
5. Delete the sessions, skipped keys and prekey record of the revoked device (M1a §5.3, "devices that disappeared").
6. Commit. Then send by fan-out: the manifest to every contact and own device; the address key set notice (M1a §8.4) to every contact except blocked ones; to each mailbox a `MailboxAsk` with its new key (§5.3).
7. Contacts accept the manifest by M1a §5.3: they delete the revoked device's sessions and stop encrypting to it.

`hp-node` re-posts the backup (§6) after a revocation.

**Engine order (R1; ruling of orch and the Stand-in on the project issue, 2026-12-17).** The AIK's SLH-DSA signature is most of a revocation's time (about 4 s of a debug build's engine time unloaded, over 60 s under load), and while the engine was busy with it contacts kept their sessions with the revoked device. `hp-node` therefore runs the steps above in this order, none left out:

1. *Command step* (engine thread): unlock the account slot with the command's own `auth` (step 1, the root seed only), take the current own manifest and the hash of its stored bytes (`account::revocation_base`; a device not listed is refused here; this device itself is the leave of §3.4), draw the signature's randomness from the engine's injected generator, and hand the root seed, the manifest and that randomness to a blocking thread. The engine answers other commands meanwhile. Nothing is stored and nothing is sent in this step.
2. *Off the engine thread:* derive the AIK, sign the revoking manifest (step 2), wipe the root seed, the AIK and the randomness; only the signed manifest (public) comes back (`EngineInput::RevocationSigned`).
3. *Manifest step* (the engine step that takes it): steps 3 to 5 in one transaction (`account::commit_revocation`), which first checks that the stored own manifest still hashes to the base and that the signed one verifies as this account's and is exactly the revocation of that device; then the revoked device's sessions, queued rows and built bundles go, and the manifest (with the prekey records, by its `manifest_publish_pending` mark) is queued to every contact and own device. Only the manifest's sends are released by this step's commit; `Event::DeviceRevoked` answers the command when that commit succeeds. The revoked device can read nothing sent after this commit. If the commit fails (a storage error), nothing of the revocation is sent: the revocation itself is stored, the set stays held, the manifest's rows (sealed once) wait in memory and each later tick retries only the commit, sealing nothing again (a newer own manifest replaces the waiting rows, rows to a device forgotten meanwhile go, and after a stop the mark publishes the manifest again from the stored sessions; Stand-in, issue #1, 7947132685, and orch: sealing at each retry lost a message counter per send, and past `MAX_SKIPPED_KEYS` a contact refused the manifest; `hp-node` tests `revoke_step_tests::a_revocations_manifest_commit_failing_for_1200_ticks_seals_the_manifest_once`, `a_newer_own_manifest_while_the_manifest_commit_fails_replaces_the_waiting_rows`, `a_waiting_manifest_row_goes_with_its_device`), and the command is told once (`Error { Storage }`) that the revocation is pending; `DeviceRevoked` follows with the commit that succeeds, and step 4 only after it (ruling of orch on the project issue, 2026-12-21; `hp-node` tests `revoke_step_tests::a_failed_commit_of_the_revocations_manifest_step_holds_the_set_until_the_manifest_is_committed` and `a_revocations_manifest_commit_that_keeps_failing_sends_nothing_until_it_succeeds`, an injected storage error at the commit).
4. *Set step* (the next tick): the new address key set goes to the contacts by its `rotation_unsent` mark, naming the revoking manifest; the router listens on the new tags. After a restart with neither sent (step 3's commit failed, then the node stopped), the held set is not in memory any more, and both marks are: both go in one commit at the first tick's check, the manifest first (§2.6 start-up order), so no set leaves before its manifest. If that commit fails too, nothing leaves and both marks stay; the same step is written again at each tick (M3 §5.2), and the good commit sends both, the manifest's rows before the set's, each once, nothing to the revoked device (orch, issue #1, 7928421406; `hp-node` test `revoke_step_tests::a_failed_manifest_commit_then_a_failed_first_commit_after_a_restart_sends_both_at_the_next_good_commit_manifest_first`).
5. *What the set owes* (step 6d): its `AksUpdate` op (kind 7), a `MailboxChoice` op (kind 15) per asked or active slot, and the `MailboxAsk`s with the new keys go in the set step too, after the set. Each part is marked in the revocation's own transaction (`rotation_unsent.aks_op`, `mailbox_ops`, `mailbox_asks`: the set version that owes it) and built from the rows that stand when it is made; no body is kept. The asks' mark is cleared by the commit that writes their outbox rows (the set's commit), an op's once the op is stored. So a stop at any point, or a failed commit of the set step, loses none: the next minute's check, or the first one after a start, sends what is still owed, and nothing twice when nothing was lost.
   - **Order.** The ops are stored at once and leave by themselves (§4.4), so none is made while the set is held, and while an own manifest is marked as unpublished and its rows are not yet queued (after a start, before the first check; after a failed commit of a step that had them, until the next check) no op is made and the repair sends nothing: what it heard waits. The set, the asks and the ops queued after the manifest's rows are in their commit, behind them. `hp-node` sends no set while an own manifest is still marked as unpublished, except in one commit behind its rows (test `after_a_stop_with_nothing_sent_no_op_leaves_before_the_manifest`).
   - **The mailbox duty timers** (§5.2: the choice, the mailbox update, idle releases) wait at such a time too and run at a later check, or an op of a new set would leave before the manifest.
   - An ordinary rotation and a mailbox update mark what they owe in the same way (a mailbox update only its `AksUpdate`: it changes no mailbox key). If another own device's set wins meanwhile (§4.3), the lost set's `AksUpdate` is no longer owed. Nor does an ask or a `MailboxChoice` op go with a key that only the lost set had: a newer set dropped it (§4.3), and its mailbox gets its next key by that set's ops, or when the keys are settled. (`hp-node` tests `revoke_step_tests::a_stop_before_the_set_step_still_sends_the_asks_and_the_ops_after_a_restart` and the six after it.)

One revocation at a time: a second `RevokeDevice` while one is being signed gets `Error { Busy }`. If the own manifest changed while the signature was made (an own device's newer manifest arrived), the commit refuses it (`StaleVersion`, nothing changed) and the command gets `Error { Busy }` ("revoke again"); a stale manifest is never committed. A stop during step 2 leaves no revocation (nothing was stored; the user revokes again). A stop between steps 3 and 4 sends the set at the first tick of the next start, once, and not the manifest again (`hp-node` tests `revoke_step_tests`, crash point `MainCommit` right after step 3's commit).

### 3.3 What a revoked device can still do

Stated plainly, because the root of the account is shared by every device (HLD §5.1, §5.4):

- **If its vault stays locked** (the device was lost or stolen, and its passphrase is not known): nothing new. It cannot open the account slot, so it has neither `root_seed` nor the AIK. Its old sessions are dropped by contacts. It knows the old address key set and the old mailbox keys, which step 3 replaced; it can still compute the old tags for the `AKS_OLD_LISTEN` window, and it still knows contacts' address key sets, so it could send junk to contacts' tags (it costs postage, and the contacts' devices drop it at trial decryption).
- **If its vault is open to the attacker** (the passphrase is known, or the device was taken unlocked): it holds `root_seed`, so it can sign a newer manifest that adds a new device of its own and revokes the honest ones. Contacts would accept the higher version (M1a §5.3). Revocation **cannot** protect against this. The only way out is a new account, or an AIK change, which is the account-migration work after M10. The UI must say this when a device is revoked (M5a has no UI; `Event::DeviceRevoked` carries the flag `root_exposed_if_unlocked = true` for the UI to word).
- **Its own address key set.** The set it made last is one it knows. On a tie of `aks_version` the lower `device_id` wins (§4.3), so without more its set could beat the revoker's. A set made by a device that is no longer in the current own manifest never wins, and a stored one loses to any set from a current device (`sync::aks_wins`, Stand-in's review of step 3).
- **Far-future versions (open, for orch).** A received `aks_version` is taken whatever the receiver's clock says. A check that refused versions more than `PREKEY_FUTURE_SKEW` ahead (`aks::version_not_future`, step 5) was taken out again after the Stand-in's review of step 5: versions follow the own clock (`max(v + 1, now_s)`, M1a A2), so once the clock ran a year fast and the keys rotated, every later set was a year ahead, contacts refused it, and after the next block or revocation they kept the old set until the account was out of reach (probe q1). The window this leaves: a stolen device that is still running, before its contacts take the revoking manifest, can hand them a set with a version far ahead (up to `u64::MAX`), which beats every later set by version, so messages to the account go to tags the stolen device knows. Own devices are not affected (the rule above). Today an account on `main` has only one device, so the window cannot be used yet. *Proposal (Stand-in, for orch):* put the `manifest_version` into the `AddressKeySet` and compare `(manifest_version, aks_version)`. A revocation always raises the manifest version, and only the AIK signs a manifest, so the revoker's set beats everything the revoked device made, whatever the clocks say; a contact keeps a set that names a newer manifest than it has until that manifest arrives, and after a revocation the version can start again from `now_s`. Cost: 8 B, a new set format byte and new golden vectors (the current format was never released).
- **Every `reintro_secret`.** It keeps the `reintro_secret` of every contact (§6.3), so it can still answer a contact device's `ReintroHello` probe and so recognise that device on a link, by the live handshake. It learns no keys from it and cannot make the contact accept a manifest the account did not sign. Contacts' secrets are not rotated on a revocation (*provisional, for orch*: a rotation would need a message to each contact; recorded as a residual).
- **Reusable invite links:** see Q4.

### 3.4 Moving to a new phone

Link N from E (§2), then revoke E: either on N (`RevokeDevice { device: E }`), or on E itself (`RevokeDevice { device: self }`, "leave"). A device that revokes itself ("leave"):

1. publishes the new manifest (§3.2);
2. **crypto-erases first:** replaces `vault.bin` atomically with a vault that has neither the device master key slot nor the account unlock key slot, so the wrapped DMK and AUK are gone and every sealed column becomes unreadable, whatever flash keeps;
3. then deletes the sealed columns (`root_seed`, device keys, prekey seeds, address key sets, sessions) in one transaction with `PRAGMA secure_delete = ON`, followed by a `TRUNCATE` checkpoint of the WAL;
4. reports `Event::Left`.

Flash may still keep old blocks of the database; they hold only sealed values whose keys were destroyed in step 2. Deleting the files is left to the user (M1a C4: the node never deletes its directory on its own).

**As built** (`hp-identity::leave`, `hp-node`; orch's rulings on issue #1, 7987658193 point 1 and 8005355588 points 4 to 7). The four steps above say what happens; this says when, and what a stop in between leaves. E leaves, N is a device that stays. What no ruling covers is marked *provisional, for orch*.

- **The last device is refused:** `Error { NotAllowed }`, nothing signed or stored. A manifest lists at least one device, and ending an account is another action, which must not happen by leaving.
- **The command** takes R1's path (§3.2, engine order): its own passphrase, the signature off the engine thread, then a commit that checks the base again. `Error { Busy }` while another revocation is signed, or while an own manifest or address key set made here is not yet in the outbox: E's leave must not delay the revocation of a stolen device, or be lost with it. A second command while E is leaving gets `Busy`, and so does a leave while a new device is being linked here (from its `Hello` to the commit point): the link would end in an account that E is no part of. A link code that is only shown is cancelled by the leave's commit.
- **The commit** stores the manifest without E, with its `manifest_publish_pending` mark, and keeps the one from before. Nothing is deleted. E is *leaving* from here on. That needs no new state: its own manifest no longer lists it (a received manifest that drops this device is never applied, §3.6), so a restart goes on. E makes **no** address key set, since a set by a device outside the manifest never wins (§4.3), and no prekey, mailbox choice, backup post, contact or join any more. Nor does it read or publish the account beacon or look for a backup (§6.3; orch, 2026-12-28): its beacon would name the manifest without it, and contacts would have that before a device that stays does. The app may only read (`ListConversations`, `LoadMessages`, `ShowPhrase`, `Stats`) or end the leave (`EraseNow`); other commands get `Error { NotAllowed }`.
- **The wait before the manifest goes.** Whoever takes the manifest drops its sessions with E, so it opens nothing more from E, and the manifest can overtake what E sent earlier. It therefore goes only once
  - **every** own device that stays has everything: no sync op waits for it (a `Block`, say), no forward (§4.5 rule A), no own address key set it has not confirmed (§4.3), nothing to be sealed for it anew, no history copy (§2.7), and no bundle it could acknowledge and has not. The ids that E would offer N day by day are forwarded at once;
  - no message written on E is still unacknowledged by every device of its contact.

  **A device has everything only once it has shown so since the leave** *(the Stand-in, issue #1, 8116426101)*. One that was off for more than 72 h before the leave has lost what E sent it then, and nothing at E waits for it any more. So E asks each device that stays, with the round of the repair (§4.4) and nothing new on the wire: it queues its `AksUpdate` op for that device once more (at most every `SYNC_DIGEST_GAP`), and the device answers a round with its digests. E compares them with its own. Of every kind whose hashes differ it sends that device all it has, through `sync_pending`, and waits for it as for any op. Only then the device can count as complete. The digests need not become equal, since the other device may make ops of its own meanwhile: what counts is that what E has is there. Which devices have answered is in `settings` (`leave_heard`), so a restart keeps it. This holds for ops. A message copy or a forward that expired before the leave, with no op for it, is not found this way.

  **After `BUNDLE_MAX_LIFETIME` (72 h) since the commit E goes on anyway,** and the event says which devices may not have everything. Only once at least one of the devices that stay has everything *(confirmed by the Stand-in, 8116426101)*. Without that a `Block` made on E could be lost for the whole account, and a device that cannot take E's ops cannot take its manifest either, so no receipt would come. If none ever has everything, "erase now" (below) is the only end. A chunk is never acknowledged, so chunks still on their way are not waited for; they stay in E's outbox until it erases itself.

  **After those 72 h E takes nothing new from others** *(the Stand-in, 8116426101)*. While E waits it takes messages, and for 30 days after N was linked each becomes a forward for N. A contact who writes more often than N's acks come back so kept E from ever being done. Now a contact's message or setup is refused with nothing changed and no ack, and E sends no receipts (`Device::own_only`). What was taken before still goes on to N. The contact keeps the rest, and sends it to N when it takes the manifest (§4.5 rule B). What own devices send is taken as before. The time is read from the store, so a restart keeps it.

  **What expires on its way while E waits is not taken for arrived:** an op, a message or a forward to an own device goes to it again, sealed anew (§4.3), so E goes on waiting for that device and names it. Otherwise E would count a device that is off as complete just before the 72 h end. What had expired *before* the leave E learns from the round above.
- **Until then E shows others the manifest from before.** What E tells an own device or a contact's device of the account's manifest for another reason (an own device that is behind, a session made anew) is the one that still lists E: the new one would end the sessions before what waits has gone.
- **E sends its manifest to its own devices only; N publishes it.** No contact gets it from E. If contacts had it and N never took it, they would refuse N's next manifests (`Conflict`, then `RevivedDevice`), and a later revocation would not reach them. The rows are sealed once and kept by a failed commit, as a revocation's (R1), and `Event::DeviceRevoked { device: E }` answers the command with the commit that has them. From here E acknowledges nothing it receives, since it could hand it on no more: a contact's message stays unacknowledged, and the contact sends it to N when it takes the manifest (§4.5 rule B).
- **N takes over.** N takes the manifest only from a device of its current manifest, as any own manifest (step 6a). If that device revoked itself with it, N does what the revoker owes, all in the transaction that stores the manifest: it marks the manifest as unpublished, so it goes to every contact and own device from N; a rotation is due at once, outside the batch window (V4), with new keys for every mailbox; the open single-use links that E made and N's own are closed, as for any own manifest that removes a device (§3.2 step 4), the reusable ones stay open (below); E's sessions, rows and prekey record go; and the receipts for E are stored. Then R1's order: the manifest in an engine step of its own, the new set after its commit. With several devices left, each that takes it from E does this, and §4.3 settles which set stands. If N has no session with E, it could not answer: it does not take the manifest, which comes again.
- **Shared links stay** *(the owner's decision, given by the Stand-in, issue #1, 8116808955)*. When a device leaves by itself, the account's reusable links keep working. A revocation by another device closes every open link, as before (Q4).
  - *Only a leave that came from E itself counts:* the manifest removes E and nobody else, and it came in the own session with E. N notes that in the transaction that takes it (`settings` `left_by_themselves`). A manifest that removes E and that another device brings closes the links, and so does one that also revokes a device.
  - *One device takes E's reusable links over,* the one with the lowest `device_id` of those that stay, so all come to the same one without a word. It is their maker from then on (`creator_device_id`), also for an op of such a link that comes late.
  - *New prekeys at once* (V5): each device that stays makes new ones for its own reusable links and those it took over, at its next invite tick, whatever their age. A setup made with the old ones opens for the usual grace (`REUSABLE_PREKEY_GRACE`), so a request on its way is not lost.
  - *E gives its links up at the commit.* It listens for no invite any more, and it takes its bundles off its anchors (`DropBundle`): an anchor serves an invite's tag for one client only, so N could not put its own there. *With the bundle goes the tag* (`Unregister`; orch, 2026-12-28): the bundle alone had given E the tag at the anchor, and `DropBundle` leaves it with E. A tag among E's registered ones goes with those; a link made just before the leave was not among them yet, so N's bundle was refused for as long as E was linked. *And N sends its bundle again* when an anchor that had refused the tag takes it: an anchor refuses a `CacheBundle` without a word. The sealed bundles that E put on the links' LAN tags (M3 §5.6) go on travelling for up to 72 h, and they name E as the device to set up with. E calls them back with their own acks: each has an ack secret that E alone has (kept sealed in its outbox row), and a leaving E gives it to the router as if a receiver had. No wire format changes. Whoever carries such a bundle drops it when the ack comes, and carries the ack on.
  - *E's single-use links close.* Their prekeys exist on E alone (§2.5, record 6), so nobody else could answer.
  - *What stays:* a new person who got E's bundle before the ack, or from a carrier that the ack hasn't reached, sets up with E, and nobody answers. Opening the link again helps once the ack has come, and in any case 72 h after the link was made, when those bundles have expired. N puts no bundle of its own on the LAN tag, so a joiner without internet gets none from it, as with any link older than 72 h.
  - **The risk that stays open:** E knows the links' seeds, and invite bundles carry no signature (V5). An E that only pretends to erase itself could go on publishing a bundle that names itself, and take the requests of new people. It needs the unlocked account for that, and whoever has that can do worse. The user's way out: N shows that E left, and each link can be closed there, as always.
- **The receipt** is one `DELIVERED` (`0x06`) in the own conversation, from N to E alone, with `count` 1 and as its id the first 8 bytes of the manifest's BLAKE3. Its layout is not new, its place is (§7.4). It is needed because nothing else tells E: a manifest goes as chunks, which nobody acknowledges, and N's session with E ends with it. E takes it only while leaving, only from a session with a device of its stored manifest, and only for that manifest.
  - **Seven receipts, for days 0, 1, 2, 4, 8, 16 and 29** (`LEAVE_RECEIPT_DAYS`), since E may be off when N answers. Each is a message of its own, sealed in the commit that takes the leave under the tag E listens on that day, and covered for that tag there (M1b §6.7). After it N forgets the session and the keys, so nothing secret is kept: what waits in `leave_receipt` (§7.7) is a finished bundle but for its postage, which is made when it goes. No bytes go twice, and no two receipts share a tag. If E is behind the own address key set (§4.3), the tags are those of the set E has.
  - **It goes on its day,** `t_d = commit + d × 24 h`, with a life of 72 h from then, less the drawn part of up to 6 h (§5.3), like any bundle without a mailbox tag. Its slots 1 to 4 are random: nobody acknowledges it, so carriers keep it until it expires. If N was off and several are due, only the newest goes. The expiry was fixed at the leave with the rest of the bundle; only the postage is made when it goes, over `bundle_id`, which covers the expiry (M0 §6.2).
  - **What this leaves** (*provisional, for orch*): E listens on the tag of day *d* at least on the days *d* to *d* + 3 (M1b §6.7), and each receipt lives no longer than that, up to 6 h less at the end. Counted from N's commit, an E that comes back before day 7, or on days 8 to 10, 16 to 18 or 29 to 31, finds one. Otherwise it waits for the next: an E back on day 20 ends on day 29. After about day 32 none comes and only "erase now" is left. More days, or mailbox tags on the receipts (they live 30 days there), would close the gaps. A receipt that N has not sent yet is lost if N leaves or is erased first.
- **The app is told** by `Event::LeaveWaiting { devices, messages, told }`, when what it names changes and at each start. With `told: false` the manifest has not gone: `devices` lack something, and `messages` is the number of messages of this device that are on their way and that no contact's device has. With `told: true` it has gone, and the two say what was still missing then (kept over a restart); `messages` then also counts those whose bundles expired unacknowledged, if they were written at most 72 h before the commit or since.
- **"Erase now"** (`Command::EraseNow { auth }`) ends the leave without a receipt, at any time after its commit. Also while the storage takes nothing and on a full disk (M3 §5.2): it needs the vault's file alone, for which the reserve's room is given up if need be. A leave that waits for a receipt goes no further meanwhile, and a receipt counts once the step that records it is written. It asks for the passphrase again (confirmed by the Stand-in, 8116426101), as `RevokeDevice` does, and gives `Error { NotAllowed }` with a wrong one or on a device that is not leaving. No other device may know of the leave then: the own devices and the contacts go on listing E until one of the own devices removes it, and what `LeaveWaiting` named is lost if it has not arrived. The app must say so before. A stop between the command and the erasure forgets the command, and the leave goes on.
- **The end.** The receipt is recorded in the commit that takes it. Only then, at the next tick: step 2, step 3, `Left`. Until then E keeps everything, for however long, and sends the manifest to its own devices again once a day (`SYNC_DIGEST_EVERY`) and at each start.
  - *Step 2:* both slots of `vault.bin` hold the single byte 0, which no vault makes; the file's format is unchanged. `Store::open` answers `Left` for it, and a start on such a directory reports `Started { has_account: false }`, then `Left`.
  - *Step 3* also deletes every other row with a sealed column, the tags and covers of replaced sets, the interim routes, what a history copy and the outbox still held, the hashes of the envelopes seen with their late ack secrets (M1b §6.7), the counts per session, the mailbox rows (this account's and its duty), every bucket of `relay.db`, and its notes of own bundles. A test fails if a table is neither on the list of those emptied nor on that of those kept, or if a sealed value is left. In memory the account goes, and with it a device link's keys and a history copy under way; a new link into the directory is refused (`AlreadyExists`). **Messages, contacts and the other unsealed rows are not deleted, but nobody can read them either:** both databases are encrypted under keys made from the DMK (M1a §2.1). So a leave ends the history on that device; the UI must say so before, and offer the history copy (§2.7).
- **Stops:** before the commit there is no leave. After it, the next start waits, sends and goes on. After the manifest's rows, they are in the outbox. After N's commit, N's receipts wait in its store, and one whose bundle was not yet built is the same one after a restart. After the receipt's commit, the next tick erases. After step 2, the rows not yet deleted are unreadable, and the next start reports `Left`. If step 2 fails (a full disk), nothing is deleted, the app is told once, and it is tried again.

**Tests:** `hp-node` `leave_tests` (with the crash points `CrashAt::Leave`: `a_crash_at_any_step_of_a_leave_is_continued_or_harmless` for E, `a_crash_at_n_loses_neither_the_manifest_nor_the_receipt` for N), `hp-identity/tests/leave.rs`, and `hp-netsim` R3 (§9.1).

*Open, for orch:*
- **Two manifests at once.** If E leaves while another own device changes the manifest, each refuses the other's (`StaleVersion`, `RevivedDevice`), as for any two concurrent manifest changes today. If N revokes E at the same time, no receipt comes, and the user ends it with "erase now".
- **How many single-use links close** should be said before the user confirms the leave (the Stand-in, 8116808955 point 3). The API has no place for it yet; it belongs to the app's commands (§8).
- **What no op carries yet:** a contact, a link or a setting made on E after N was linked reaches N only if its op kind is built (§4.4). Until then a leave loses it. With the op built, the wait above covers it.
- **The old `vault.bin`:** the replacement is a new file, so flash may keep the old one's blocks; its wrapped keys then depend on the vault alone (the passphrase, or the platform's key store). A platform vault should delete its own key too; `KeyVault` has no call for that.
- **Mailbox buckets:** what E held for the owners it serves goes with it. Their other mailboxes and the senders still have it, and N keeps the duty.

### 3.5 "After user authentication" on `hp-cli`

On a phone the platform vault will ask for biometrics or the device PIN (a later milestone). Until then the vault is the passphrase vault (M1a §2.2), and `hp-cli` starts with the passphrase from a file or stdin (`FixedAuth`), which unlocks the device slot at start.

For `ConfirmLink`, `RevokeDevice`, `EraseNow` and `ShowPhrase` (the last by orch, 8217466412), the command carries **its own** passphrase in `api::Secret` (a wiped handle like `api::Phrase`; its `Debug` prints nothing). The engine unwraps the **account** slot with that passphrase, never with the one given at start. A wrong passphrase gives `Error { NotAllowed }` and changes nothing. `hp-cli` reads it from the command's JSON field `auth`. Confirmed by orch for M5a only (2026-12-16): this makes a test script hold the passphrase, which is accepted for tests only. **It must not survive into the app**: the platform vaults replace it, and HANDOFF lists it for the UI milestone.

---
### 3.6 Own devices watch the account beacon

This is the defence against someone who has the phrase, or an open vault (§3.3, second bullet). Revocation cannot keep such a person out, but the owner can at least learn of them.

- Every own device reads its own account's beacon (§6.3) once each epoch, and again right after any `AksUpdate`. It reads under each key set it still listens on.
- If the beacon shows a manifest version above this device's own, the device fetches the object and checks it (§6.3). It then waits `BEACON_ALERT_WAIT` for that manifest to arrive by own-device sync (§4), since a link or a revocation made on another own device gets there that way.
- If it does not arrive, or if the manifest drops this device or adds one that own sync never announced, the device raises `Event::AccountChangedElsewhere { added, removed }`, and does so once per manifest version.
  - The UI words it as "your account changed on a device you don't know".
  - It offers to revoke the unknown devices, which needs user authentication (§3.5) and is the usual `RevokeDevice` (§3.2).
- A restore done by the owner shows the same alert on an old device that is still running, which is correct: that device was dropped. The alert never revokes anything by itself.
- Reading the beacon each epoch adds one DHT get per device per 6 h, the same as reading one contact's presence.
- **As built** (`hp-node::engine::beacon`; the notes marked so are *provisional, for orch*):
  - The read is the one that comes before each publication (§6.3, step 2), so it runs every `PRESENCE_REPUBLISH` too, not only once in an epoch. The device publishes under a set only what is not older than what it read there: a beacon that names a manifest version above its own is left alone. Otherwise an old phone that is still on would hide the restored one from every contact.
  - The wait of `BEACON_ALERT_WAIT` is in memory: a stop begins it again. That the user was told is in the store (`beacon_alert`, §7.7), so a version is told of once.
  - Of two versions seen within the wait the higher one counts. An own manifest at this device's version with other devices counts as one from elsewhere.
  - `RevokeDevice` takes a device of the alert that this device's own manifest doesn't list. The new manifest gets a version above the alert's and lists the devices this device knew, without the revoked one. So every device that came only with the unknown manifest goes with it (*provisional, for orch*: the other way is to keep those the user did not name).

## 4. Own-device sync

### 4.1 What is already built, and what is new

- **Messages** (M1b §7.1–§7.4): a message is sent to every device of the peer's manifest **and** to every own other device, with `self_sync = 1` and `conv_peer` set. Receiving own devices store it as sent by the account. This is how sent messages appear on the other devices. M5a adds no format, only tests (§9).
  - **Content longer than one bundle** goes to an own device as a pointer and chunks. **Each own device gets chunks of its own, sealed under a `ck` of its own** (M1b §7.2), and they go under **that device's tag**, like the pointer (orch's rulings, issue #1, 7972913017 and 7975901764; step 8). The contact's devices share one `ck`, and their chunks go once to the contact's account tag, as before.
    - Not on the own account tag: the sending device listens on it too, so its router keeps such a bundle as its own mail and it never leaves. Letting the router send it would show the author, because a neighbour knows whose filter lists the tag.
    - Not the same chunks for all: a chunk shows its `content_id`, so equal chunks under two tags would show a carrier that both devices, or the device and the contact, belong to one conversation.
    - Cost: one more sealing and one copy per own device (at most 7). *Residual:* a carrier that sees the bundles of one send for several receivers can still guess that they belong together by their equal number and their time.
  - **The receiving own device applies it as the one that wrote it does** (the stand-in, 7952089202): a message is shown and announced to the app, an edit, a delete for everyone, a reaction and a disappearing timer take effect, and an own message sent under a timer expires at the same time on both. So no text stays on one own device that is gone from the other. Only from a session with a device of the current own manifest. No receipt is sent for it, it is not forwarded (§4.5), and link bindings and identity objects keep their own paths. An own device can no more edit or delete a contact's message than the account can.
  - **Which timer covers a message** (HLD §6.5; orch, 2026-12-22): the one it was sent under, whatever order they arrive in. That is the last `DISAPPEARING` before it in the graph's order that is its ancestor, or, when the graph does not say, whose time is not later than the message's `sent_ms`.
    - **A timer's time** is its `sent_ms`, but never later than it was received here (`received_ms`; a copied message keeps the one of the device it was copied from). A clock that runs ahead cannot date a timer past the messages that follow it. *Residual:* two own devices that received such a timer at different times can disagree about a message that was sent between the two and does not descend from it.
    - **The search is one pass** over the messages from the first timer that can matter, for one message or for all of a commit, and has no limit to the ancestry (the stand-in, 7970252755; orch). So its result does not depend on whether the message or the timer came first, and its time grows with the messages, not with messages times timers: a contact chooses both. 200 timers dated ahead and 2 000 messages held a commit up for 86.5 s before, and take 8 ms now.
    - **Any message that comes late** can change the timer of the messages from the place on where the order changed, and of none before it. It can be the link by which one descends from a timer. It can also move a timer: one that turned the disappearing off, and stood before a message only by its time, stands behind it once a parent of that timer comes, dated later; then an earlier timer covers the message. What was read, has no expiry and is under a timer by the new order gets its expiry then (review, 7977729065).
    - A contact's message expires that long after it is read. The chat's timer at the reading does not matter.
    - An own message from another own device expires as it does there.
    - A timer that comes late gives its expiry to the messages that were sent under it and have none: a contact's that was already read, from the reading, and an own other device's, from sending. If that time is over, the message goes at the next expiry pass. A message written before the timer, or after it was turned off again, gets none. An expiry that is set is never moved.
    - **A store that was linked or restored** may lack the message that set a chat's timer. It keeps the timer that each chat had then (`conversation.timer_base_s`, set by the import alone), and that covers every message that no timer's message here covers, also an own one from another own device. Once the history copy has brought a timer's message of the chat, the base goes: the messages decide, and one written before the timer has none. In any other store such a message does not expire. *Residual, recorded (orch, 2026-12-22):* a device linked from one that was itself linked without the history gets the timer the chat has now, not that one's base. If the timer changed between the two links, an unread message sent under the older one has no expiry there. Closing it would send the base over the link, a change of format.
    - The conversation's timer is that of the last `DISAPPEARING` in the graph's order: an older one that comes late does not undo a newer one.
- **No bytes that a carrier can read ever go under two different tags** (orch's rule, 7976020374). It binds every new way of sending. An envelope, a chunk's `content_id` or a setup piece's `object_id` under a second tag links that tag to the first: a device to its account, a device to a contact's message, or a new address key set to the old one, which undoes a block for whoever knows the old key. So whatever has to go again under another tag is sealed anew (§4.3).
  - **A setup to an own device that is due again** (M1b §3.7 rule 4) goes as the same bytes only under the tag under which it first went, so only in that tag epoch, and not once the device is addressed by another key. The setup's rows in the outbox show it (`Live::setup_place`):
    - *The tag is the same:* the same bytes again.
    - *It has arrived:* one routing ack of any of its fragments shows it, since their secrets come from the setup's own. It never goes again, and the session goes on. Only an ack counts (a purge well before the bundle's expiry, as in §4.5): rows go by an expiry, or when they are sealed anew, too.
    - *Another tag, or no row left without an ack:* nothing goes while a setup's bundles are still on their way to that device. Once they have expired, what still waits for it goes again, sealed anew. If the setup's session is the one in use, that happens in a new session; otherwise in the one in use, since the device has answered in it or its setup is still due itself. The old setup never goes again.
  - **When a device confirms the own set** (§4.3) but hasn't answered in the session that is in use, what goes again goes in a new session: the setup of the one in use went under the old key.
  - **A setup to a device that is behind the own set** goes under the key that device knows, also when it goes along with something that waits (M1b §3.7 rules 5 to 7): the device can only confirm the set in a session it has. In the outbox it is a setup (kind 1), also beside an `AksUpdate`, so a newer set's first send doesn't take its place.
  - **Open, for contacts:** the setup to a contact's device is still sent again as the same bytes, under the tag of each day, until the device answers (at most 9 times in the 3 days after the last envelope, M1b §3.7 rule 4). A carrier could follow that one receiver over those days. **Closed with the cover** (M1b §6.7, 2026-12-25): each copy is covered under the tag of its own day.
  - **Closed by the cover** (M1b §6.7, 2026-12-24): an envelope looks different under every tag and in every bundle, for whoever doesn't have the `tag_key`. *Built 2026-12-25; the rules here all stay (orch):* a contact has the `tag_key` and takes the cover off what it carries, so against a contact as the carrier only they hold.
- **Read state, how it travels** (orch, 2026-12-22). With receipts on, `READ` goes to everyone as one message of the conversation. With receipts off it goes to own devices only, with **no parents**, and **enters no graph**, on the sending device or the receiving one: otherwise the next message would name it as a parent, and the contact would see that something was kept from it. The contact gets the same envelopes, at the same steps, with the same parents, whether the user reads or not.
  - The receiver keeps exactly this out of the graph: a `READ` with no parents, `self_sync = 1` and `conv_peer` set, from the session's own peer device, a device of the current own manifest (`Event::OwnRead`). A `READ` with receipts on always has parents, since the message that was read is in the graph. A contact's `READ` is a message like any other, whatever its parents.
  - The messages count as read on the other device at `sent_ms`, the time of reading (never later than its own clock): a disappearing one counts from then, and that device never reports them, also not after receipts are turned on.
  - **With receipts off it goes only over a direct link** to that own device (the stand-in, 7970252755; orch), as `Flow` frames on that link alone, outside the router. A bundle that leaves at the moment of reading would tell the neighbour who carries it, perhaps the contact, that something was read. So every own other device first gets a mark in `identity_due` (§4.5) with the time of the first `READ` it lacks. Once there is a link that is known to be to that device, and a session in which it has answered (else the setup would go again, as a bundle, or the device could not open the frame), with no new session due and no copy of another session's setup that may still go with the next message (M1b §3.7 rules 4 to 7; `Device::sends_no_setup`), it gets everything that was read since, each message with its own time: the earliest first, in parts of `RULE_B_RESEND_MAX`, each part once the last one has left this device.
    - **The mark's time** is the earliest reading it lacks, also when the clock was set back since.
    - **Which link:** one whose node key is the one in that device's signed presence (§4.4, as for a `SyncList`). **Internet links only, for now:** a LAN identity is not tied to a device until the own-device link binding is there.
    - **The mark goes** when the link has stood for `LINK_IDLE_TIMEOUT` + `LINK_KEEPALIVE` (40 s) after the last frame has left the queue of that link, which can take a minute for a long list: nobody confirms a frame, and a dead link can look alive for that long. On another link all of it goes again, which changes nothing at a device that has it.
    - **The price:** what was read, and so the start of a disappearing message's timer, reaches the other device only when the two are linked directly. With receipts on nothing changes: the contact is told anyway.
- **A receipt that comes before its message** is kept until the message is there (`pending_receipt`, §7.7): the contact's `DELIVERED` and `READ`, and what an own device read. At most `PENDING_EDITS_MAX` per conversation, the contact's and the own devices' counted apart, so a contact cannot push out ours. The contact's `READ` is neither kept nor used with receipts off. They go with the contact.
- **Read state:** `MarkRead` writes the reading in the same transaction as the `READ`'s outbox rows (receipts on) or the own devices' marks (off), so no stop leaves a message read that nobody is told of. It sends `READ` (0x07) to own other devices with `self_sync = 1` **always**, and to the peer only when read receipts are on. A `READ` from an own device is applied even when read receipts are off: M1b §9.2's "ignored if the user has turned read receipts off" is about the peer's receipts, and the build makes that explicit with a test.
- **Delivery state:** the peer's `DELIVERED` and `READ` reach every device of the sending account by the peer's fan-out, so every own device updates the message's state. A message from another own device starts as Carried: it has left that device.
- **New: `SYNC` (content type `0x15`).** Everything that is not a message travels as one `SyncOp` (§7.4) per change, sent only to own other devices (`self_sync = 1`, `conv_peer` = own `account_id`, which no conversation uses). A `SyncOp` from any account other than one's own is dropped.

Sync bundles are addressed to the receiving own device's device tag and up to 3 of the account's own mailbox tags (§5), so an own device that is offline gets them from the mailboxes like any message.

*Open, for orch: found in the review of step 6d, not fixed.* As built, an own other device is addressed under the **current** own set, and the `AksUpdate` op that carries a new set is itself addressed under that new set. The other own device does not know that set yet: its filter lists none of its tags, and a copy that reaches it by spraying is stored as a stranger's (checked at the router). So after a rotation the other own devices do not learn the new set from an ordinary bundle, on a link or from a mailbox. Proposed, with no wire change: while the previous own set is still listened on here (`AKS_OLD_LISTEN`), bundles to own other devices carry the device tag of the **previous** set in slot 0 and the mailbox tags of the current one in slots 1 to 3. A device that missed the rotation knows slot 0 (its own set's tags are taken for 31 epochs back) and learns the new set; a device that has the new set listens on the old one for the same time, and later knows the mailbox tags, once its current mailbox keys are recognised as the held ones are (§5.2). A mailbox hands them over by the owner's previous tag key (§5.4). The cost: for those 4 epochs a revoked device or a blocked contact, which knows the previous set, can still tell that a bundle is for an own device, as it can for late bundles of contacts. A device that missed two rotations, or gets nothing for longer than the mailbox hold, needs another way in (a rendezvous from `root_seed`, or linking again): not designed.

### 4.2 Order and conflicts

- **Sync clock:** each device keeps `counter` (u64). A new op gets `counter = max(own counter, every counter seen) + 1`. An op's identity is `(counter, device_id)`; ops are totally ordered by `counter`, then `device_id`.
- **Overflow:** a received op whose `counter` is `SYNC_COUNTER_MAX` (2⁶³) or more, or more than `SYNC_COUNTER_JUMP` (2³²) above the highest counter this device has seen, is refused and dropped, and the clock does not move. A device never makes an op past `SYNC_COUNTER_MAX`. So no own device, faulty or not, can push the clock to `u64::MAX`.
- **Sender:** a `SyncOp` is accepted only from a session with a device in the **current** own manifest, and only if the op's `device_id` is that device. Ops from a revoked device, even ones that arrive late, are dropped.
- **Last writer wins** per object key: an op is applied only if its `(counter, device_id)` is greater than the one stored for that key (`sync_lww`, §7.7). Ops can arrive in any order and more than once.
- **Block wins over a concurrent unblock** (security first): each `Block` is a row of its own, and an `Unblock` names the op id of the `Block` it undoes and undoes only that `Block` (§4.3, block state). An unblock made without knowledge of a block therefore leaves that block standing.
- **Contact removal** is a tombstone kept for 90 days, so an older `ContactUpdate` arriving late does not bring the contact back.
- **A dropped op still moves the clock** (orch, issue #1, 7800012353). A received op is checked in this order: the sender, then the counter checks above, which move the clock to its counter, then the rules of its kind. So an op dropped by any later rule still moves the clock: a body that lacks what its kind needs, a kind whose body is not built yet, an op naming the own account where another one is needed, one a newer removal guards, one whose contact or invite is missing, one that loses by last writer wins, and an `AksUpdate` refused because its maker is revoked (§4.3). Only a message that does not parse, fails the sender check or fails the counter checks leaves the clock where it was. `syncsm` and `syncstore` both follow this, with a test each.

| Op (`kind`) | Key | Effect on the receiving device |
|---|---|---|
| `ContactAdded` | `account_id` | Store the contact, its manifest and its newest address key sets (carried in the op). Then set up sessions to its devices when it first sends to them (M1b). Its manifest does here what any newer manifest of the contact does (M1a §5.3, §4.5): the devices it drops go with their sessions and what waits for them, and what they never acknowledged goes to the contact's other devices. It also settles requests that claim to be this contact (M1a §6.9). |
| `ContactPrekey` | `account_id`, `device_id` | One prekey record of the contact, checked against its stored manifest as M1b checks a record from the contact itself. One op per record, because a `ContactAdded` with 8 records would not fit one content object (§7.4). *Provisional, for orch.* |
| `ContactUpdate` | `account_id` | Nickname, verified flag. |
| `ContactRemoved` | `account_id` | Delete the contact and its sessions, what §4.5 keeps for it (B9), and the finished join by its invite; a join under way by a new invite of it stays, with its session (M1a §6.9); tombstone. |
| `Block` / `Unblock` | `account_id ‖ counter ‖ device_id`: a `Block`'s own op id, or the id of the `Block` an `Unblock` names (§4.3) | M1a §8.5 locally (a join under way with the account ends too), without a second rotation: the device that blocked requests the rotation, and the new address key set arrives by `AksUpdate`. |
| `AksUpdate` | own `account_id` | The new own address key set (rotation or mailbox update); highest `aks_version` wins, the counter is ignored for it. |
| `InviteCreated` / `InviteChanged` | `invite_tag` | Store or update the invite with its seed, options, state and label. One whose maker (`creator_device_id`) the current own manifest lists as revoked is stored revoked, without its seed or access key (§3.2 step 4). |
| `InvitePrekey` | `invite_tag`, `prekey_id` | One prekey seed of a **reusable** invite, one op each (as `ContactPrekey`). Never made for a single-use invite, and dropped if one arrives for an invite stored as single-use: invite seed yes, prekey seed never (orch). No seed is stored for a revoked link or one whose maker is revoked. |
| `InviteRevoked` | `invite_tag` | Revoke. |
| `RequestDone` | `request_id` | A request on a reusable link was answered on another own device: drop it from the lanes here. |
| `Setting` | setting id | `ReadReceipts`, `LinkPreviews`, `DisappearDefault`, `DisplayName` (the account's name, also sent to contacts as today). |
| `ConversationSetting` | `conv_id` | Disappearing timer (the peer still gets `DISAPPEARING` as today). It has no effect once a `DISAPPEARING` of that conversation is here: then the messages decide (§4.1), also those of the contact, for which there is no op. |
| `MailboxChoice` | slot | Own mailbox assignments (§5.2). |
| `MailboxExclude` | `account_id` | The user's exclusion list (§5.1). |
| `MailboxDuty` | owner `account_id` | An owner this account now serves, with its key, or its release. |
| `DeviceLabel` | `device_id` | A label of an own device. |
| `BackupPosted` | week | The week a backup was last posted, so devices do not each post (§6.1). Only the newest week's op is kept, and beside it each own device's last post (`backup_post`), since one that loses to a higher op can still cover a change of its maker. An op is ignored when its week is more than one ahead of the receiver's own, or its `posted_ms` lies after its week: a device whose clock is far ahead must not hold up the others' posts. |
| `ContactPresence` | `account_id` | ALGORITHMS §10 inputs for one contact (§5.2), merged by OR of the bits. *Provisional, for orch.* |

**Single-use invites** are answered only by the device that created them; the other devices store them so they can show and revoke them. Two devices both answering one single-use invite would make two contacts out of one link. Reusable invites are answered by any device; `RequestDone` removes the request from the other devices' lanes.

### 4.3 The address key set and block state across devices

The address key set is one per account. Any device may start a rotation (block, revocation, intro toggle) or a mailbox update. When two devices rotate concurrently, the higher `aks_version` wins on every device; on equal versions, the set from the lower `device_id` wins, and the other device keeps listening on its set for `AKS_OLD_LISTEN` epochs like any old set (no message to it is lost). Only the winning set is sent to contacts; a device whose set lost sends nothing more for it. A set made by a device that is no longer in the current own manifest never wins, and a stored set made by such a device loses to any set from a current device, whatever the versions (§3.3). An `AksUpdate` whose maker the current own manifest lists as revoked is refused, also when no kind 7 row is stored (orch's ruling on Q-6d-3, 2026-12-17; scenario `aks_revoked_maker` of `m5a-sync.kat`); the clock still moves (§4.2). As built (§4.4), a set that loses the tie at its own pair is not kept, since the store holds one own set per version; its mailbox keys are listened on for `AKS_OLD_LISTEN` instead (Q-6d-4).

**How a new set reaches the other own devices** (step 8; orch's rulings on issue #1, 7972913017 and 7973979922). A device listens on the tags of the set it knows, for as long as that is its newest one. So once an own set changes `tag_key` (a block, a revocation, an own device's set that wins), nothing under the new tags reaches an own device that has only the old set, the `AksUpdate` with the new one included. The rules:

- **What a device knows.** For each own other device that has not yet shown that it holds the set that stands, this device keeps the `tag_key` of the set that the other last confirmed (`own_aks_lag`, §7.7). The row is written in the transaction that replaces the set. A device that is behind already keeps its older key: after several changes it still knows only the first. A mailbox update keeps `tag_key`, so it makes no row. No row means that the device is up to date.
- **What goes under the old key:** only the newest `AksUpdate`, to that device's tag under the kept key, with the setup or chunks that its session message needs. If the new set names a newer own manifest than the kept set did (a revocation), that `MANIFEST` goes first in the same send, or the set could not stand there (step 6a) and the device could never confirm. These bundles carry no mailbox tags, which would tie the old device tag to the new mailbox keys.
- **Everything else for that device waits:** waiting ops, digests, message copies, forwards. The rows stay in `outbox` without a bundle and are built under the new set once the device is up to date.
- **With a live link known to go to that device,** the `AksUpdate` goes on it as `Flow` frames, like a `SyncList` (§4.4), under no tag at all. If the link goes down before the confirmation and no bundle was sent, it goes as bundles. The store notes that it went on a link alone (`own_aks_lag.on_link`): this device can stop before it sees that the link was dead, and then sends it as bundles at its next start, not a day later *(in place, 2026-12-24)*.
- **Sending again:** when a link to the device comes up, when its digest shows another set, and otherwise once a day until it confirms (`hp-node`, no protocol value). A newer set's first send replaces the older one's rows.
- **Confirmation:** a `SyncDigest` whose kind 7 digest equals this device's own, or an `AksUpdate` with the very set that stands. A device that takes an `AksUpdate`, or holds that set already, answers at once with a `SyncDigest`, outside the pace of §4.4. A set that still waits for its manifest is not shown until it stands.
- **No loop.** A digest that differs in kind 7 makes a device send its set once for that pair of digests, as the stop does for lists (Q-S4). So a device that never takes the set is sent it at most once for its answer, and then daily.
- **The sender of a set has it.** When a received set replaces the own one, the device that sent it gets no row. Every other one does.
- **Two devices that both changed the set.** Each sends its own set under the key both know. The set that loses tells the winner's device what its maker knows now: the kept key becomes that of the losing set, and the winning set goes again under it.
- **What was written under the old set goes again.** When a device is known to hold the set that stands (it confirmed it, or its set was taken here), what it has not acknowledged and was built before goes again under the set that stands, **sealed anew** (§4.1's rule; orch, 7976020374). Without this, a device that was away for longer than `AKS_OLD_LISTEN` and wrote under the set it knew would never reach the others with it.
  - Each `outbox` row for an own device notes what its send carries (`own_ref`, §7.7): a message, a forward, a sync op, an offer of ids, or the own records. It is a reference, never content.
  - If any row for the device was built, all of them are dropped, also the ones not built yet: the chunks of one content show that they belong together. In the same transaction, a sync op goes back to `sync_pending` and the rest to `own_again`. So a stop loses nothing, and nothing goes under the old tag afterwards. The mark for this is made in the transaction of the confirmation (`own_rebuild`). At a start this comes first, before the own bundles of the last run go back to the router (§5.3): none of those under the old tag is taken up again, also when a stranger had it.
  - They go in the order they first went, once the device is up to date and a session to it exists. While there is none, only a new session's setup goes, and what waits for that device takes no other device's place (at most 64 go in one step). A message keeps its id. The own manifest and prekey records go as they stand now. In place of a digest or a list, a new round starts (§4.4).
  - The old envelopes may still arrive, before or after. The device takes the message once, with no second event.
  - The receiver can't skip more than `MAX_SKIPPED_KEYS` messages of a session. When more than half as many are dropped, everything goes in a new session; the old one still opens what the device sent in it.
- **A revocation in between:** the revoked device's row goes in the revocation's own transaction, and nothing is addressed to it. A device that holds the new set but not yet the manifest it names passes the set to nobody, because the manifest it holds still lists the revoked device.
- **Old keys** are kept in `own_aks_lag` only while a listed own device needs them, and go with its confirmation or its revocation. Nothing for a contact ever goes under an own old set.
- **Residual.** Until a device confirms, whoever knows the old `tag_key` (a blocked contact, a revoked device) can recognise the daily `AksUpdate` bundle as one for that own device. They learn that this account has a device that is behind, they can swallow the copy they carry, and they cannot read it. It ends with the confirmation.
- **Residual.** Two devices that both changed the set while apart, each for longer than `AKS_OLD_LISTEN`, no longer listen on the set both knew. They find each other again only over a direct link, or through a third own device that holds either set.

**Mailbox keys across devices** (step 6d, orch). A new own set never has a mailbox key that a newer own set has dropped. The new set (kind 7) and the `MailboxChoice` ops with its new keys (kind 15) reach another own device N in any order, and an op can be missing for long. Before, N compared its `mailbox_own` rows with the set, took the difference for a change made on N, and published a newer set with the old keys: that undid a block or a revocation for the mailboxes.
- **Dropped keys.** Every mailbox key that leaves the own set is held (§5.2), and so are the keys of another own device's set that lost here (contacts may have got that set). A row whose key is held and is not in the set that stands is marked (`mailbox_own.dropped`). The mark is kept in the row until the row gets another key or the set that stands has the key, so it does not end with the hold. A marked key is in no new set, no `MailboxAsk` and no `MailboxChoice` op, and an answer to its ask is ignored.
- **What N publishes** (`account::mailbox_update`). A mailbox accepted on N goes into the set at once, with the set's other keys, whatever is missing. A key of the set for which N has no row stays in the set: its op is on its way. A row that another own device's op brought (`mailbox_own.op_ms`) is that device's to publish. If such a row stands while the set has a key without a row, a rotation's ops came before its set, and N makes no set at all, since that set would undo the rotation.
- **Settling.** `KEY_ROTATION_BATCH` (1 h) after the set, the last such op or the last block came, whatever is still open is settled by the own device that runs the choice (§5.2), and there the rows count. A marked row gets a new key, which goes to the mailbox and into the set as after a rotation. A key of the set without a row goes. Without this, two devices that rotate at once could end with one's set and the other's ops, and that mailbox would stay lost until the next rotation.
- **A `Block` from another own device** frees the blocked mailbox's slot, but N does not take the key out of the set at once: the device that blocked rotates, and a set of N's with the old tag key could win over that one. A removed contact's key is held as a released one, and goes with the next mailbox update.
- **A set that undoes a rotation.** N can make a set (for a mailbox accepted there) before it hears of E's rotation, and that set can win by its version. Its tag key is an older one, or it shares a mailbox key with a set of another tag key; no rotation's own set does either. The device that knows the rotation then asks for another one (`rotation_state.pending_since_ms`, batched as any). *Residuals:* contacts blocked by the first rotation can compute the account's tags until then, at most about an hour while that device runs. A device that knows the rotation only as a set that lost does not rotate, so if the device that made it never comes back, nothing does. And if the old sets and held keys are all gone (an own device that was away for more than `AKS_OLD_LISTEN` epochs and has no mailboxes makes a set), the undoing is not seen. *Open, for orch:* a set could name the rotation it is based on; that is a change of the set's format.
- **A new device** gets no held keys (§2.5), so it cannot tell a mailbox E has just accepted from a dropped key. At the link it marks every row whose key is not in the set. E publishes the former, and the mark goes.
- **Schema:** migration 8 changed in place (`mailbox_own.dropped`, `mailbox_own.op_ms`): development stores are made again. (`hp-identity` tests in `syncstore.rs`, from `an_own_device_never_publishes_mailbox_keys_that_a_newer_own_set_dropped` on.)

**Block state** (orch's ruling on the Block keys, 7808384432, 7808489675 and 7808670964, after the S2 property test; it replaces the rule of 2026-12-16, under which a concurrent block could be lost: 107 of the S2 test's 800 runs).
- **Keys.** Each `Block` (kind 5) is a `sync_lww` row of its own, keyed by `account_id (32) ‖ counter (8) ‖ device_id (16)` of its own op id, and stores its `blocked_ms` and `source`. Each `Unblock` (kind 6) is a row keyed by `account_id ‖` the id of the `Block` it names. So one `Block` has at most one `Unblock` row; two `Unblock`s of the same `Block` (two devices undid it) keep the newer, by last writer wins. Both keys are 56 B (`SYNC_BLOCK_KEY_LEN`). A received op whose key does not name its own id (kind 5) or the `Block` its body names (kind 6) is dropped.
- **Blocked** means: some `Block` of the account has no `Unblock` naming it. Order of arrival does not matter: an `Unblock` that arrives before its `Block` is stored, and the `Block` is undone when it comes.
- **The blocklist row** shows the newest standing `Block`'s `blocked_ms` and `source`, so it is the same on every device. With no `Block` standing the row goes. An account blocked before sync ops were made has no `Block` row, and its blocklist row is left alone.
- **Unblocking** here makes one `Unblock` for each `Block` that stands on this device, all in one transaction with the blocklist change.
- **A block not seen before.** After an unblock, a `Block` from another device that this one had not seen blocks the account again, and the node is told (`Event::Blocked { blocked: true }`), as for any block.
- **A block closes what was before it** (Stand-in and orch, 2026-12-30). An account's *cut* is the greatest op id among its `Block` rows and the `Block`s that its `Unblock` rows name (one with an id below the `Unblock`'s own). It stays after the block is undone.
  - An op of kinds 1 to 3 with an id below the cut is dropped and leaves no row, as below a `ContactRemoved`. Nothing is sent back: the digests of kinds 5 and 6 bring what the sender lacks.
  - When a stored `Block` or `Unblock` raises the cut, the account's rows of kinds 1 to 3 below it go, with the orphan rule of §4.4. If no `ContactAdded` row is left, the contact goes too, also when nothing stands: an `Unblock` that comes before its `Block` does the same as both in their order.
  - When the last `Block` that stands is undone, **every** row of kinds 1 to 3 of the account goes. What came during the block had no effect, and its row would look applied. The next round brings it again if another device has it, now with its effect.
  - *Why:* without the last rule, somebody who was unblocked and added again never came back on the other own devices, and equal digests hid it. Without the first one, a device that was off, or a late copy, made somebody a contact again whom the user had blocked and unblocked and not added, with the keys and so the address.
  - *Nothing has to guard once the pair is in `sync_gone`.* It shrinks only after 90 days and once every own device has shown that it holds the `Unblock`, and with it the cut: so no device has an older row left, and no copy is on its way for longer than 30 days.
- **A `Block` needs no hash key.** A `Block` or `Unblock` made here is new, so it is never checked against `sync_gone`, and an account without `sync_hash_key` can block.
- **Example** (it flips the rule of 2026-12-16): blocks 5 and 7. One device undoes 7 (op 9). Another, which never saw 7, undoes 5 (op 10). Each `Block` has an `Unblock` naming it, so the account is unblocked, in all 24 orders of arrival. Without op 10, block 5 stands and the account is blocked.
- **Security:** a block made without knowledge of an unblock always stands (the S2 property test, 800 random orders of concurrent block and unblock on 2 to 4 devices), and all devices end in the same state. The cost is that the user may have to unblock once more.
- **Cleanup** (Q-S18 to Q-S20). An `Unblock` row gets a tombstone time like a removal (§4.4). It shrinks to `sync_gone` once `SYNC_TOMBSTONE` is over **and** every own other device has shown it holds it, and its `Block`, if one came, shrinks with it, each under its own `key_hash(kind, key)`. A lone `Unblock` shrinks alone, under the named `Block`'s key (Q-S20). "Shown" is kept as marks, not times (Q-S19): storing a kind 6 row marks it for each other device of the current own manifest (`sync_mark`, §7.7); when a peer's kind 6 digest equals this device's own at a comparison, all marks for that peer go. A revoked device's marks go with its `sync_pending` rows (§3.2). Linking follows the commit point (§4.4, link-time marks; orch, 2026-12-17). Marks are not synced.
- **An op of a gone pair** (Q-S17, Q-S18, Q-S20): a `Block` or `Unblock` whose key has a kind 6 `sync_gone` row (or a `Block` whose key has a kind 5 one) is dropped, whatever its id, and `sync_gone` stays as it is. For a `Block`, the stored `Unblock` is sent back under its stored id, once per key per round, as a removal is (§4.4); an `Unblock` gets nothing back. A lone `Unblock` left no kind 5 row; a later copy of its `Block` then stores a kind 5 `sync_gone` row under its own `key_hash(5, key)` and its own id (Q-S20 as changed by orch, 2026-12-17), so that device's kind 5 digest ends equal to its peers' (reference scenario `late_block_after_shrink`, both orders). A second copy adds nothing; the block state is unchanged.
- **An `AksUpdate` from a revoked maker** (orch's ruling on Q-6d-3) is refused, whether a kind 7 row is stored or not.

### 4.4 Lost ops (step 6b; not yet on main)

*Step 6b's design (issue #1, orch's rulings of 2026-12-16), written down before its code reaches `main`, so that an independent implementation can be built from this text alone. The pure rules are `hp-identity::syncrepair` and `hp-wire::sync` on the step 6 branch; the node's part (when to send, `sync_pending`, rebuilding ops) is `hp-identity::syncstore` and `hp-node::repair`, with op bodies built so far for kinds 1 to 18 (an op of another kind is dropped with no `sync_lww` row, so the repair brings it once its body is built). Kinds 1, 2, 8 to 14 (opkinds, issue #1, orch 7807451951): each local change of §4.1 makes its op in the change's own transaction, and a `ContactAdded` is made once the contact is complete (final, with its manifest and a usable address key set). A `ContactAdded` or `ContactPrekey` applied here that gives a contact's device this device can set up with and has no session with makes it set one up (§2.5 step 6, the session rule). An invite op carries the tag its own seed makes, or it is dropped with no `sync_lww` row; so is an invite op past the link's expiry, and an `InvitePrekey` past its `delete_after_ms` or for an invite stored as single-use. A reusable link's prekey is rotated only by the device that made it, so two devices never make two seeds under one `prekey_id`; the others take its `InvitePrekey`s and seal the bundle with their own account. A `RequestDone` row is kept for `INVITE_LIFETIME`, and a request with its `request_id` is not stored again meanwhile. Step 6d's bodies: a kind 7 op carries this device's current own set and is applied only if it wins against the stored row by the order below (the maker in the current manifest; equal pairs from two makers to the lower BLAKE3, the same maker never); the set it names becomes the own current set, the set it supersedes is listened on for `AKS_OLD_LISTEN` and its mailbox keys are held to recognise. A set that loses at the same pair is dropped too, since the store keeps one own set per version, but its mailbox keys are held as after a rotation: listened on until `AKS_OLD_LISTEN` ends, then recognised for `MAILBOX_HOLD_EPOCHS` more (orch's ruling on Q-6d-4, 2026-12-17). A stored set with a higher pair is dropped, and its mailbox keys are held to recognise. A kind 7 op whose maker the current own manifest lists as revoked is refused, with or without a stored kind 7 row (Q-6d-3). A kind 15 op is keyed by its slot; a released slot goes as "A released mailbox" below says, and two rows for one slot follow §5.2's "Store rules". Kind 17 is keyed by the owner's `account_id`. A kind 7, 15 or 17 op whose body lacks what its kind needs (a set whose `beacon_pub` is not made from its `beacon_seed`; an asked or active row with no account or key; a released row that is not all zeros but its slot; a duty with no key) is dropped with no `sync_lww` row. Kind 20 is merged as §5.2's "Store rules" say (*open for orch:* whether it keeps a `sync_lww` row). Which events make these ops (a rotation, the mailbox choice, a duty, the daily presence) is the driver's part. Kind 7 leans on step 6a, also not yet on `main`: the address key set format `0x03` with its `manifest_version` (§7.4), and the `(manifest_version, aks_version)` order with ties to the lower BLAKE3 of the set, which replaces §4.3's tie to the lower `device_id`. Golden vectors (`sync_digest`, `sync_list`, `sync_list_aks`, `sync_list_empty`) come with the code. An independent Python reference, built from this text and orch's rulings, is on `main`: `reference/session/sync_*.py`, with `reference/vectors/m5a-sync.kat`; its readings are `reference/QUESTIONS.md` Q-S1 to Q-S16, and this text follows them. 6b's Rust is diffed against its `.kat`.*

`SYNC` ops have no parents, so a gap request never asks for one. Two parts repair a lost op: an op waits until it has left, and own devices compare what they hold when they meet. Both work from the state, so nothing new is kept at rest but device ids, kinds, keys and keyed hashes.

**Nothing here is random** (orch's point 7). There is no nonce, salt or random draw. Every byte below follows from the stored state, the sync clock, the time and the peer's messages, so two implementations given the same inputs make the same bytes.

**An op waits until it has left** (`sync_pending (to_device, kind, key)`, §7.7).
- Making an op adds a row for each own other device of the current manifest; a newer op for the same `(kind, key)` keeps the one row. A command's op is made in the same transaction as the command's own change (a `Block` with the blocklist row, an `Unblock` with its removal), so no stop leaves a change the other devices never learn of; if the op cannot be made, nothing changes and the command fails. A `Block` or `Unblock` is made even before `sync_hash_key` exists (an older account whose key the next unlock makes): only a kind a removal guards needs the key, and its rows wait until the repair has it (the Stand-in's review of 6b, point 3).
- A revoked own device's rows go with it, as its `own_device` row does; a contact's manifest never deletes them (point 4).
- When a session to that device can send, the op is rebuilt from the state at its key with the id stored in `sync_lww`, sent, and the row deleted in the same transaction as the session state. No op bytes are stored. An `Unblock` names the id stored with its row (the special kinds, below).
- **Order:** a device's waiting ops for one peer leave in ascending kind order, then by key, so a `ContactAdded` goes before its `ContactPrekey` and an `InviteCreated` before its `InvitePrekey`. Lists and re-sent ops go in ascending kind order too.
- A row whose key no longer has a `sync_lww` row (a removal deleted it meanwhile, below) is deleted without a send (Q-S12).
- **A released mailbox** (orch's ruling 7788362695, with 7788431187). A `sync_lww` row of kind 15 for a slot with no `mailbox_own` row means that slot was released. Its rebuilt `MailboxChoice` is the own mailbox row (§7.3) with that `slot`, state 3, and the account all zeros and the key always zeros (the held key has no slot, so it cannot be named). `asked_ms` and `listen_until_epoch` are zeros as well. The receiver applies it by last writer wins, and moves the key from its own `mailbox_own` row for that slot to a held listen row, as at a release made there (§5.2). With no such row, it only stores the `sync_lww` row.
- Kinds 21 and 22 never get a row (the table's `CHECK` allows kinds 1 to 20).

**The key hash** (orch's point 1).
- `sync_hash_key = derive_key(SYNC_KEY_HASH, root_seed)`: BLAKE3 in key-derivation mode with the context string `hushpeer/v1/sync/key-hash`, over the 32 B `root_seed`, 32 B of output. It is made where `root_seed` is at hand anyway (account creation, linking on the new device, restore), so every own device has the same key and it is never sent. It is stored sealed under the device key in `account.sync_hash_key_sealed` (§7.7).
- `key_hash(kind, key) = BLAKE3-keyed(sync_hash_key, kind ‖ key)[..8]`: BLAKE3 in keyed mode with `sync_hash_key` as the key, over one byte `kind` followed by the key's bytes, with no length in between (each kind's key has a fixed length, below); the first 8 bytes of the output (`SYNC_KEY_HASH_LEN`). With the kind inside, one key has unrelated hashes in different kinds.
- A key hash is never logged or printed (`ListEntry`'s `Debug` leaves it out).
- **The key bytes** are §4.2's keys, each field as it is in the op's body, integers big-endian. *`syncstore::key_of` builds the keys of the kinds whose bodies are built (6b); this table is §4.2's Key column written as bytes.*

| kind | Key | Bytes |
|---|---|---|
| 1 `ContactAdded`, 3 `ContactUpdate`, 4 `ContactRemoved` | the contact's `account_id` | 32 |
| 5 `Block`, 6 `Unblock` | `account_id ‖ counter (8) ‖ device_id (16)`: the `Block`'s own op id, or the `Block` the `Unblock` names (§4.3) | 56 |
| 2 `ContactPrekey` | `account_id ‖ device_id` (the record's device) | 48 |
| 7 `AksUpdate` | the own `account_id` | 32 |
| 8 `InviteCreated`, 9 `InviteChanged`, 11 `InviteRevoked` | `invite_tag` | 8 |
| 10 `InvitePrekey` | `invite_tag ‖ prekey_id (4)` | 12 |
| 13 `Setting` | the setting id (§7.3) | 1 |
| 14 `ConversationSetting` | `conv_id` | 16 |
| 15 `MailboxChoice` | `slot` | 1 |
| 16 `MailboxExclude` | the excluded `account_id` | 32 |
| 17 `MailboxDuty` | the owner's `account_id` | 32 |
| 18 `DeviceLabel` | `device_id` | 16 |
| 12, 19, 20 | `request_id` (16), `week` (4), `account_id` (32): kept in `sync_lww` and `sync_pending`, never hashed | — |

**Entries** (orch's point 2). A device has one entry per key it holds, for each kind of `DIGEST_KINDS`: kinds 1 to 11 and 13 to 18, 17 kinds, in ascending order. Integers here and in both bodies below are big-endian, as everywhere in `hp-wire`.
- **Kinds other than 7**, from a `sync_lww` row `(kind, key, counter, device_id)`: `key_hash(kind, key) (8) ‖ counter (8) ‖ device_id (16)`, 32 B. The counter and device are the stored op's id; `device_id` is the device that made the op.
- **Kinds 4, 5, 6 and 11**, also from a `sync_gone` row: `key_hash (8) ‖ counter (8) ‖ device_id (16)` as stored. It is byte for byte the entry of the `sync_lww` row it replaced, so shrinking a deletion (or a `Block` and its `Unblock`, §4.3) never changes a digest.
- **Kind 7**, at most one entry: for the own set that stands (§4.3), `key_hash(7, own account_id) (8) ‖ manifest_version (8) ‖ aks_version (8) ‖ device_id (16)`, 40 B. The set's version pair stands in place of the counter, and `device_id` is the device that made the set. The `AksUpdate` op's own counter is not listed.
- **Every entry:** `counter` in `1..SYNC_COUNTER_MAX`; for kind 7, both versions at least 1; `device_id` not all zero. A stored row that breaks this, or a second kind 7 entry, is a corrupt store, and no digest or list is made.
- **Order:** one kind's entries sorted by their bytes, ascending (unsigned, byte by byte), so by `key_hash`, then the counter or the pair, then `device_id`. An exact repeat is kept once. Two different entries may share a `key_hash` when two keys of one kind collide.

**`SyncDigest` (kind 21)** (orch's point 3).
- `digest(kind) = derive_key(SYNC_DIGEST, kind ‖ e₁ ‖ … ‖ eₙ)[..16]`: BLAKE3 in key-derivation mode with the context string `hushpeer/v1/sync/digest`, over one byte `kind` and that kind's entries in the order above, joined with no count or length; the first 16 bytes of the output (`SYNC_DIGEST_LEN`). A kind with no entries is hashed over the byte `kind` alone, so each kind has its own empty digest.
- **Body:** `count (1) = 17 ‖ (kind (1) ‖ digest (16)) × 17`, every kind of `DIGEST_KINDS` exactly once, in ascending order: 290 B, 320 B as a `SyncOp`. One size, one encoding.
- **Parser:** a `count` other than 17 is `OutOfRange(SyncLen)`; a kind byte that is not the one due at its place (left out, swapped, repeated, or not a digest kind) is `OutOfRange(SyncKind)`; a short body is `Truncated` and an extra byte `TrailingBytes` (in a `SyncOp`, `len` must equal the rest: `OutOfRange(SyncLen)`).

**`SyncList` (kind 22)** (orch's point 2).
- **Body:** `kind (1) ‖ page (1) ‖ pages (1) ‖ n (2) ‖ entry × n ‖ pad`, with entries as above: 32 B each, 40 B for kind 7.
- **Padding** (the Stand-in, orch 7788431187): `pad` is zero bytes after the `n` entries, up to the next multiple of `SYNC_LIST_PAD` (64) entries of that kind's size. An empty page is padded to 64 entries too, so it does not show that there are none. Kind 7 is not padded, since it has at most one entry. The padding is always there, over a link too, so each list has one encoding. It costs at most 63 entries, 2 016 B, per page.
- **Pages:** a kind's sorted entries are cut into pages of `SYNC_LIST_MAX` (1 984, which is 31 × 64) entries, or 1 for kind 7. Page `i` (numbered from 0) holds entries `i × max` to `(i + 1) × max − 1`. A kind with no entries is one empty page (`page = 0`, `pages = 1`, `n = 0`). A list of more than 255 pages (more than 505 920 entries of one kind) is never made. A sender has at most one kind 7 entry, so its kind 7 list is one page.
- **Parser,** in this order:
  - `kind` not in `DIGEST_KINDS`: `OutOfRange(SyncKind)`;
  - `pages = 0` or `page ≥ pages`: `OutOfRange(SyncListPage)`;
  - `n` above the kind's page size (1 984; 1 for kind 7): `OutOfRange(SyncLen)`;
  - a page that is not the last with `n` below the page size, or the last of several pages (`pages > 1`) with `n = 0`: `OutOfRange(SyncListPage)`;
  - fewer than `n` entries' bytes left: `Truncated`, before any entry is read;
  - for each entry: a counter of 0 or at least `SYNC_COUNTER_MAX` is `OutOfRange(SyncCounter)`; a kind 7 version of 0 is `OutOfRange(SyncListEntry)`; an all-zero `device_id` is `OutOfRange(Device)`; an entry not strictly above the one before it (an exact repeat included) is `OutOfRange(SyncListOrder)`. Not `Duplicate` or `NotSorted`: one rule covers both.
  - the padding, after the entries are read (Q-S10): the body must be exactly `5 + padded(n) × entry size` bytes long, where `padded(n)` is `n` rounded up to a multiple of 64, and 64 for `n = 0` (kind 7: `n`). Too short is `Truncated`; a non-zero byte in the pad is `OutOfRange(SyncListPad)`, a new name; then any byte beyond is `TrailingBytes`.
- **Sizes:** the header is 5 B. A full page (1 984 entries, no pad) is 63 493 B, 63 523 B as a `SyncOp`, within one content payload (65 535 B). A page of up to 64 entries, an empty one included, is 2 053 B, 2 083 B as a `SyncOp`. A kind 7 page is 75 B as a `SyncOp`, an empty kind 7 list 35 B.
- **Joining** (`hp-identity`): the pages of one list may arrive in any order. The receiver needs every page from 0 to `pages − 1` exactly once, all of the same `kind` and the same `pages`, and the entries strictly ascending across the pages too. Otherwise the whole list is dropped (`InvalidInput("sync list pages")`, or `InvalidInput("sync list order")` for an entry out of order across pages). Neither the parser nor the join refuses a kind 7 list of several one-entry pages; no sender makes one, and the comparison below treats it as a shared key hash.

**Comparing two lists** (orch's point 4). A device that holds the peer's whole list of one kind compares it with its own entries of that kind (`syncrepair::compare`). It finds which of its own ops to re-send, and whether the peer holds something newer.

*Greater* (`entry_greater`), for two entries `a` and `b` under one key hash:
- **Every kind but 7:** `a` is greater if `(counter, device_id)` of `a` is greater: the counter as a number, then `device_id` byte by byte. The makers' manifest standing does not matter: an op keeps its maker's id.
- **Kind 7** (§4.3, `sync::aks_order`), with the device ids of the current own manifest: if `a`'s maker is not in it, `a` is not greater. Otherwise, if `b`'s maker is not in it, `a` is greater. Otherwise the greater `(manifest_version, aks_version)` pair is greater, compared as numbers, `manifest_version` first. On equal pairs, `a` is greater if its maker differs from `b`'s (see the special kinds below), and not greater if it is the same maker.

*The table*, per key hash, from the point of view of the device that compares (it is the same rule on both sides, for both orders of arrival):

| Under one key hash | It re-sends | It marks "the peer holds newer" |
|---|---|---|
| one entry each, its own greater | its own op | no |
| one entry each, the peer's greater | nothing | yes |
| one entry each, neither greater (the same entry; kind 7: one maker, or both makers gone) | nothing | no |
| only its own entry | its own op | no |
| only the peer's entry | nothing | yes |
| more than one entry on either side (two keys share the hash) | each of its own entries that the peer does not hold exactly | yes, if the peer holds an entry it does not hold exactly |

- **Deleted:** a deletion (`ContactRemoved`, `InviteRevoked`) is an op like any other in the table, whether its row is still in `sync_lww` or shrunk to `sync_gone`. The ops it overrides (a `ContactAdded` or `InviteCreated` for the same key) are in other kinds, so they are compared there; a deletion's effect comes from the usual receive rules.
- **The output:** the entries to re-send, sorted by their bytes ascending and cut to the lowest `SYNC_RESEND_MAX` (256), with a flag that more were due; the rest wait for a later round. Then the "peer holds newer" mark.

**The rounds, and when** (orch's point 3).
- **Triggers:** a device sends its `SyncDigest` to an own device when a link to that device comes up, once a day (`SYNC_DIGEST_EVERY`), and after being offline longer than `BUNDLE_MAX_LIFETIME` or after a restore. "A link comes up" is meant: M1b sessions outlive links, so a session coming up is not a trigger (the Stand-in, orch 7788362695).
- **Pending ops first** (orch 7788362695): the digest to a peer goes once no `sync_pending` row is left for that peer, or `SYNC_DIGEST_GAP` (1 h) after the link to it came up, whichever is first, so an op that cannot drain never blocks the repair. Otherwise the digests would often differ only because the waiting ops had not landed yet, and whole lists would go out for nothing.
- **Coalescing:** at most one digest per peer device per `SYNC_DIGEST_GAP` (1 h), whatever triggered it, except the digest that answers an `AksUpdate` (§4.3), which goes at once. A trigger within the hour is not lost: it sends one digest when the hour ends, at `last digest to that peer + SYNC_DIGEST_GAP`, the first moment the pace allows (Q-S9), if a link to that peer is up then. However many triggers came within the hour, one digest goes. Sending a list counts the same way, per peer device and per kind: at most one list of a kind to a peer per hour. A send is allowed if none was recorded for that peer (and kind), or if `now_ms ≥ last + SYNC_DIGEST_GAP`. A clock that went back by up to `PREKEY_FUTURE_SKEW` counts as no time passed; a recorded time more than `PREKEY_FUTURE_SKEW` ahead of the clock (it ran fast) counts as due now (`hp_identity::due`). The same holds for the hour after a link came up (pending ops first), a held or cut digest's due time (due now once more than an hour plus the skew ahead), and the daily trigger's stored time `sync_daily_ms` (due now once more than a day plus the skew ahead, also across a restart) (the Stand-in's review of 6b, point 2). The record is kept in memory only (`RepairPace`): it starts empty at every start, and a revoked device's entries are forgotten.
- **A round** starts, per peer, when a device sends a `SyncDigest` to that peer or receives one from it (Q-S16). The once-marks of a round (the kind 7 re-send and the send-backs of `sync_gone`) are cleared then. A digest held back by the pace starts no round. So a round of A's and one of B's that overlap on one link can each re-send once.
  1. A sends its digest to B.
  2. B makes its own digest. For each kind whose 16 bytes differ, in ascending kind order, B sends A its whole list of that kind, every page, if the pace and the stop allow. If kind 7 differs, B also re-sends its own set once (Q-S11).
  3. A joins the pages and compares. It re-sends the ops the table names. If it marked "the peer holds newer", it sends B its own list of that kind, if the pace and the stop allow.
  4. B compares that list with its own entries in turn and re-sends the ops the table names.
- **Lists go only over a live link** to that own device (the Stand-in, orch 7788362695), never through a mailbox, so no mailbox counts the owner's contacts by the size of a list. A list that the round calls for while no link to that device is up is not sent. The digest has one fixed size, so it may always go through a mailbox.
  - **Link-only** (orch's ruling, 2026-12-17): a list on the live-link route never falls back to a mailbox. It is never a bundle: its session messages and content chunks go as `Flow` frames on that link alone (the newest live link to that device), outside the router, so it is never offered to a carrier nor held for a mailbox. The message goes before the chunks it names, because a receiver takes a chunk in a `Flow` frame only then (M3 §6.7). They leave after the commit that stores the session state they were sealed with, and are dropped if the link goes down first. A list dropped so never left, so its stop (below) is lifted; the pace stays, and the next round sends it again. The seven-day path below is the only way a list reaches a mailbox. Digests and re-sent ops keep the ordinary path.
  - **Two own devices that are never online together:** once a device has had no live link to that own device for `SYNC_LIST_MAILBOX_AFTER` (7 days), a list to it may go through a mailbox. Lists are always padded (above), so a mailbox sees a kind's count only to within 64 entries, at a few extra chunks.
  - **Security:** a list reaches a mailbox only after 7 days without a link, and always padded, so it shows a kind's count only to within 64 entries, coarser than the backup's about 40 (§6.2).
  - **A clock that ran fast:** a time the last link went down (or the run started) more than `PREKEY_FUTURE_SKEW` ahead of the clock becomes now, so the seven days start again rather than end early (point 2).
  - **At each start** the seven days restart (a device that never saw a link to that own device counts from the start of this run), and so does the repair's memory (the pace, the stops, the due digests, the rounds). Acceptable for M5a (orch, 2026-12-17), since the daily digest still runs: a device restarted more often than every seven days sends no list through a mailbox, and two own devices that are never online together then converge only through the ops each makes and the digests.
- **The cut:** when a comparison cut its re-sends at `SYNC_RESEND_MAX`, the device sends one digest to that peer when the hour ends, at `max(now, last digest to that peer + SYNC_DIGEST_GAP)` (Q-S9), so the rest goes in the next round without waiting for the daily trigger. The limit of one digest per hour stays.
- **The header:** a `SyncDigest` or `SyncList` is a `SyncOp` whose `counter` is the sender's clock as it stands, not advanced, and whose `device_id` is the sender's own. A device whose clock is 0 sends neither (it has made and seen no op, and a counter of 0 cannot be encoded). The receiver runs the usual checks of §4.2 on the header (`SyncClock::accept`): the session's device is in the current own manifest and is the header's `device_id`, then the counter checks. A refused header drops the message. An accepted one moves the receiver's clock to the header's counter, as any accepted op does. Nothing else is stored: no `sync_lww` row, no `sync_pending` row.

**Re-sending.**
- A re-sent op carries **its original id** (the `counter` and `device_id` stored in `sync_lww`). It is never minted again. Its body is rebuilt from the state at its key now.
- **Sender** (orch, 7768363794): the session's device must be in the current own manifest, as for any op. A re-sent op's `device_id` may differ from the session's device: it must then be in the current own manifest or in that manifest's `revoked` list, and is otherwise dropped. *On the step 6 branch, `sync::sender_ok` still requires the op's `device_id` to be the session's device; 6b widens it so.*
- The receiver then applies the op by the usual rules (§4.2: the counter checks, last writer wins, block wins, tombstones), so a re-sent op that is no longer newest changes nothing.
- **An entry that cannot be rebuilt:** a `sync_gone` row keeps no key, so a list alone cannot re-send its op, and the entry is skipped. Two rules cover it (orch's rulings 7788289776, Q-S2, Q-S3, Q-S8):
  - **The send-back.** Only an op can name a key against `sync_gone`, since a list carries `key_hash(kind, key)` and a gone row holds `key_hash(4 or 11, key)`. When a device drops an op of kinds 1 to 3 (8 to 10) because a `sync_gone` row has the greater id (the rule above), the peer has just handed it the key. It sends back the matching `ContactRemoved` (`InviteRevoked`) under the gone row's `(counter, device_id)`, with a body built from the op's key, so the old removal wins there too. It goes at once on that session, outside `SYNC_RESEND_MAX`, `sync_pending` and the pacing; its id may be a revoked device's, which the sender rule allows. At most one send-back per key per round (below): a second dropped op for the same key in that round sends nothing. It is bounded by what the peer sends, since only an incoming op starts it. A kind 4 (11) list entry equal to the gone entry needs nothing.
  - **Kind 7 has a stop of its own** (orch, 7973979922): a device re-sends its own set for a differing kind 7 digest once per pair of digests, until the stops are cleared.
  - **The stop** (Q-S4), as a backstop: per (peer, kind), a device remembers the pair (own digest, peer digest) from when it last sent that peer a list of that kind, and sends no list of that kind while the pair is unchanged. A local change alters the own digest, so it ends the stop by itself. The daily trigger, being offline past `BUNDLE_MAX_LIFETIME` and a restore clear the memory; a link coming up does not. A list for a live link that was dropped before it left (above, link-only) lifts its own stop. It is kept in memory only.
  - So a device off for 91 days loses the removed contact after one exchange, and the rounds then stop (scenario `off_91_days`).
- **Known residue** (the Stand-in, orch 7788670091): after more than 90 days, a kind 4 or 11 digest can differ for good, when one device holds a `sync_gone` row and another never heard of that contact or link. It is harmless: the stop above limits it to about one small list a day. Letting a list create the gone row was tried and made more runs fail, so it is left as it is.

**Applying ops, as the repair needs them** (orch's rulings Q-S1, Q-S13 and 7788670091; 6b: `syncstore::apply_op`).
- **A removal** (`ContactRemoved`, `InviteRevoked`) that is applied deletes that key's `sync_lww` rows of kinds 1 to 3 (or 8 to 10) with a lower op id. A contact or link added again later, by a newer op, is kept. A removal has its effect (the contact, or the link, deleted here) only if no kind 1 (or kind 8) row is left for its key after these deletions: an older removal that arrives after a newer `ContactAdded` (or `InviteCreated`) is stored, and deletes nothing (the Stand-in's `si_r1`, orch 7807451951).
- **Orphan rows:** after a removal is applied, if no kind 1 row is left for that `account_id`, its kind 2 and 3 rows are deleted too, whatever their ids. The same goes for `InviteRevoked`, with kind 8 as the row to check and kinds 9 and 10 as the rows to delete. Without this, a concurrent `ContactUpdate` with a higher id than the removal would stay with no contact behind it, and kind 3 would differ for good (the Stand-in's fuzz; scenario `orphan_update`).
- **What an op needs:** kinds 2 and 3 need a kind 1 row for the account, and kinds 9 and 10 a kind 8 row for the invite. Kinds 5 and 6 need none, since a block can name a requester who is not a contact. An op dropped because its contact or invite is missing leaves **no** `sync_lww` row; otherwise the digests would match and it would never be repaired.
- **A removal guards its key:** an op of kinds 1 to 3 (or 8 to 10) is dropped if the newest removal of its key, a kind 4 (or 11) row in `sync_lww` or a `sync_gone` row under `key_hash(4, account_id)` (or `key_hash(11, invite_tag)`), has a greater op id.

**The special kinds** (orch's point 5).
- **`Block` and `Unblock` are never minted again.** An `Unblock` names the `(counter, device_id)` of the `Block` it undoes, and undoes only that `Block` (§4.3, block state). A `Block` minted again with a new id would be named by no `Unblock`, so a block the user had undone would come back. Re-sent with its original id, it is the same op, and the stored `Unblock` still names it. A `Block` made by a device that has since been revoked keeps that device's id, which the sender rule above allows.
- **An `Unblock` row stores the id it names** (the Stand-in's review, orch's ruling 7788362695): the `sync_lww` row of kind 6 keeps the named `Block`'s `(counter, device_id)` in its `undoes` column (§7.7). A rebuilt `Unblock`, on the `sync_pending` path and in a re-send alike, names that stored id, never the `Block` stored at its key now. Otherwise this could happen: A blocks X (op 5) and unblocks (op 6, naming 5); before op 6 leaves for C, B blocks X again (op 7); an `Unblock` rebuilt from the stored `Block` would name 7, and C would unblock X. Tested in both orders of arrival, on both paths. **Security:** this closes a way to lose a block; a rebuilt `Unblock` can only name what the user actually undid.
- **Kind 7 (`AksUpdate`)** is compared by the set's `(manifest_version, aks_version)` pair and its maker, never by the counter.
  - The set's maker must be in the current own manifest. A set made by a device no longer in it never wins, and loses to any set from a current device, whatever the versions.
  - **Equal pairs from two different current makers:** a list carries no set bytes, so neither side can tell which set wins. Each side counts its own entry as greater. A side that sees a differing kind 7 digest, or a peer's kind 7 list that the comparison says to re-send (its own entry is greater, or only it has one; orch 7791405273), re-sends its own set once in that round, whether or not it marked "the peer holds newer" (Q-S11), so a round that only one side starts converges too (scenario `aks_tie_one_side`). The receiver of a set ranks the two sets by the lower BLAKE3 of their 318 B `AddressKeySet` encodings (the public form, never the own form with `beacon_seed`; `sync::aks_wins`, `aks_tie_wins`, compared in constant time). Afterwards both devices hold the winner, and their kind 7 entries match.
  - The re-sent op is the stored `AksUpdate` with its original id and the own set as its body. The `device_id` of a kind 7 entry is that op's `device_id`, so the maker survives the repair (Q-S15).
- **Deletions are kept for good.** A `ContactRemoved` or `InviteRevoked` older than `SYNC_TOMBSTONE` (90 days) shrinks to `sync_gone (kind, key_hash, counter, device_id)`, with the key left out. It shrinks when `now_ms ≥ tombstone_until_ms`, which is the time it was applied plus `SYNC_TOMBSTONE`, on each device's own clock (Q-S14). The table holds kinds 4 and 11, and 5 and 6 for a `Block` and its `Unblock` (§4.3, cleanup), and it is the clear mark of a shrunk row, so its `key_hash` is never read as an 8 B invite tag. Two keys that share a `key_hash` keep two rows. A `ContactAdded`, `ContactPrekey` or `ContactUpdate` is dropped if `key_hash(4, its account_id)` has a `sync_gone` row with a greater op id, and an `InviteCreated`, `InviteChanged` or `InvitePrekey` likewise against `key_hash(11, its invite_tag)` (6b; no code yet), and the removal is sent back (above). So a device that was off longer cannot bring the contact or the link back, while a contact added again later, by a newer op, is kept.
- **Link-time marks** (orch, 2026-12-17). At the commit point N holds exactly E's kind 6 rows, as E exported them (§2.5 step 3.9), so neither side needs N to show them again. N, importing the state, marks every other device of the new manifest **except E** on each transferred kind 6 row; N knows E by the `LinkedBy` record (§7.3, kind 23), never by a label. E, accepting its own new manifest, adds **no** mark for N on its kind 6 rows; only a kind 6 row stored or replaced on E after the export, which N did not get, marks N. Kind 6 rows stored after the commit point mark every own other device, N and E included, as any row does. The transfer also carries the `sync_gone` rows (`SyncGone`, §7.3), so N's kind 4, 5, 6 and 11 digests equal E's from the start, and a pair that E and the others shrink later shrinks on N too.
- **Kinds 12, 19 and 20 are not in the digest**, and a list of them is refused by the parser. `RequestDone` and `BackupPosted` expire, so one device would keep re-sending what another has just deleted. `ContactPresence` is merged rather than last-writer-wins and is sent daily, so digests would almost never match. Losing one of them does little harm. Rows of the other kinds are deleted only at a time written in the op itself (such as an invite prekey's `delete_after_ms`), so all devices drop them together.

**Edge rules** (orch's point 6).
- **Revoked devices:** a `SyncDigest` or `SyncList` over a session with a device not in the current own manifest, or whose header names another device, is dropped. In a list, an entry of any kind but 7 made by a revoked device counts like any other, since an op keeps its maker's id. A kind 7 entry by such a maker never wins. Its re-sent op is taken by the sender rule above (a maker in the `revoked` list), and one whose maker is in neither list is dropped. `RepairPace` forgets a revoked device.
- **Counters:** a list entry's counter must be in `1..SYNC_COUNTER_MAX`, or the page is refused (`OutOfRange(SyncCounter)`). The comparison does not apply `SYNC_COUNTER_JUMP`. A re-sent op meets every counter check of §4.2 when it arrives, so an op more than `SYNC_COUNTER_JUMP` above the receiver's clock is dropped there, and the clock does not move. A device never makes an op, or a header, at or past `SYNC_COUNTER_MAX`.
- **Duplicates:** an entry repeated within a page, or out of order there, is `OutOfRange(SyncListOrder)`, and the page is dropped. Across pages, a repeated or misordered entry or a page received twice makes the join drop the whole list. A device's own exact repeats are removed before it digests or lists.
- **Shared key hashes:** the last row of the table. The side that notices re-sends each op under that hash that the peer does not hold, and each side applies what arrives by the usual rules, so the newest op for each key wins on both.

**What the keyed hash protects:** a copied disk or a locked device shows nothing about removed contacts or revoked links. Someone who opens the vault can test a known `account_id` against the hashes, because the running device must be able to do so too.

### 4.5 Messages that reach only one own device (step 6b; not yet on main)

**No gap requests towards contacts** (a deviation from M1b §8 rule 4 and HLD §6.4, §0 V12; orch's ruling of 2026-12-16, 7783238366). M1b §8 rule 4 sends a gap request for missing parents to the peer's devices as well as to own other devices. M5a does not build it towards contacts: a gap request goes only between own devices, and a `GAP_REQUEST` from a contact is ignored, with a test. The reason: each answer names older parents, so someone who restores an account (with a stolen phrase, say) could ask its contacts for a whole conversation, step by step. Rule 4 is not built today (nothing writes `graph_gap`), so nothing is exposed now.

The messages that a contact sends only to the existing device while a new one is linked, and those queued for a device that is removed, reach the account's other devices by two rules that orch approved on 2026-12-16 (7783238366, 7783376974), with the format orch approved later (the `forward` flag, `HAVE_IDS` and both ways to recognise the ack): **A**, the existing device forwards them, and **B**, undelivered messages follow the account. Code: `hp-session` (`Device::forward_to`, `send_offer_to`, `resend_to`, `Event::Offer`), `hp-node::forward`.

**The format** (`hp-wire` 0.1.1, vectors `dm_forward_inline`, `dm_forward_pointer`, `content_have_ids`).
- **`DeviceMessage.flags` bit 2, `forward`** (M1b §7.1). Valid only with bits 0 (`self_sync`, with `conv_peer`) and 1 (`resend`, with `orig_device`) set and an Inline or Pointer body; anything else is `OutOfRange(Flags)`, and bits 3 to 7 stay `ReservedNonZero`. The layout is unchanged: `dtype ‖ flags ‖ conv_peer ‖ orig_device ‖ body`. The body is the contact's content object, byte for byte; a long one goes as chunks to that device and a Pointer, as own delivery does (§4.1).
- **`HAVE_IDS` (`0x1B`)**: `n (1, 1..=HAVE_IDS_MAX = 40) ‖ ids (8 B each)`, no trailing bytes. Between own devices only (`self_sync = 1`, `conv_peer` set, `forward = 0`), never in a graph, never shown. A `HAVE_IDS` from a contact, or in the own conversation, is dropped.
- **`GAP_REQUEST` (`0x09`)** between own devices about a contact's conversation (`self_sync = 1`, `conv_peer` = the contact) is the answer to a `HAVE_IDS`. It never enters a graph either. A contact's `GAP_REQUEST` keeps the M1b path and is answered by nothing (above).

**Rule A, the new device N** takes a forward only if all of these hold: it comes from a session with an own device (the session's own peer device); `conv_peer` is not the own account and not blocked; `orig_device` is a device of `conv_peer`'s current manifest, or of a manifest N got with its link that a newer one has dropped since (`link_contact_device`, kept until `BUNDLE_MAX_LIFETIME_MAILBOX` after N's own `added_at`); and the content type is one a peer may send (`TEXT`, `REPLY`, `REACTION`, `EDIT`, `DELETE`, `DISAPPEARING`, `TEXT_PREVIEW`; `peer_may_send`). Its `message_id` is computed with `(conv_peer, orig_device)`, the id N would get from the contact itself, so N drops duplicates by id, and the sender of the message is the contact: who may edit or delete is checked against it, so a forwarded edit or delete of a message that is not that contact's own is never applied, and one whose target N does not hold yet is held like any early edit (orch's addition at that approval). `sent_ms` stays the original's; the receive time is N's own.

**Rule A, the existing device E.**
- **Start:** at the publish of an own manifest, each own other device that it lists with `added_at` within `BUNDLE_MAX_LIFETIME_MAILBOX` and that never started (`forward_device`) starts: a link's new device does, a revocation's or a restore's publish lists none. Every device of every final contact is then watched for it (`forward_watch`), and the message id of the `MANIFEST` object sent to each contact is kept. A device the contact adds later is watched from its first message. *Provisional, for orch:* the start is at the publish, which follows the commit point at once; step 6c's link driver may call `forward::start` at its commit point instead.
- **The ack** of the manifest by a contact device D is one of two (corrected 2026-12-22, Stand-in):
  - its routing ack of that `MANIFEST` object, if the object went in one bundle (purged well before its row's expiry: at least `MBOX_EXPIRY_JITTER` + 1 min, since the router reports an expiry and an ack alike). A manifest too long for one bundle goes as a pointer for each device and pieces that nobody acknowledges; the ack of the pointer says nothing of the pieces.
  - a message of D that shows D knew N: it, or an earlier message of D that it descends from (bounded to 512 ancestors), names as a parent the `MANIFEST` object or a message N wrote. D names only messages it holds, and reads one of N's only over a session with N.

  *Descent alone is not enough:* E's next message names the manifest as its parent and, being one bundle, overtakes a manifest of about 54. D's answer to it descends from a manifest D does not have yet. E stopped forwarding there, and D's messages of the next seconds waited for the daily offer (step 6c's test `messages_sent_right_after_the_link_reach_the_new_device` failed in 8 of 8 runs with the old rule, and passed in 16 of 16 with this one). When in doubt E goes on forwarding, and N drops what it has.

  *For a minute after the ack* (`ACK_GRACE_MS`) E still forwards at once, the message that is the ack included. D holds the manifest object, and can name it as a parent, a moment before it has applied it (some 20 ms), and what D writes in between goes to E only.

  *Deviation from the approved post:* "its first message sent with N among the recipients" cannot be seen, since no message lists its recipients (the Stand-in, 7783353617).
- **Before the ack and for a minute after it**, each message that E gets from that device (from the session's own peer device, not a re-send or a forward) is forwarded to N at once. A device that never acknowledges is forwarded to for `SYNC_TOMBSTONE` (90 upkeep days, below).
- **For `BUNDLE_MAX_LIFETIME_MAILBOX` after the ack** (30 upkeep days, below), E keeps the ids it gets from that device (`forward_offer`) and offers them to N in one round per conversation at most every `HAVE_IDS_EVERY` (1 day): every id not yet offered, oldest first, in as many `HAVE_IDS` of up to `HAVE_IDS_MAX` ids as it takes, so a conversation busier than 40 messages a day loses none (B5, 7801677280). N answers each with a `GAP_REQUEST` listing the ids it lacks, and E forwards those. E answers a `GAP_REQUEST` only from a current own device that is still watched for that contact, and only with messages held from that contact of the types above. A last round stamped later than the clock now reads (made while it ran fast) holds the next round back no longer.
- **Upkeep order** (B6): at each upkeep tick the day's offers go first, then the windows that ended are closed (`forward::round`). So the ids kept before a stop longer than the window are offered once before they go.
- **The windows count upkeep days** (B7; orch, 7804116956), not the time since a stored date: each watch counts the days since its start, or since its ack (`forward_watch.days`, back to 0 at the ack), and ends at 90 (no ack) or 30 (after it). A day counts at the first upkeep tick at least a day after the tick that last counted (`forward_day.last_ms`, one row); a tick whose clock reads earlier than that moves it back and counts nothing. So the windows count days the app has really seen, at most one a day: a clock that runs fast for a while counts one day, a link made under a slow clock is not old once the clock is right, and a device that was off counts one day when it starts. The cost is that a device off for weeks keeps its windows that much longer, which only sends a few more offers and forwards to an own device.
- **A contact removed or blocked** (B9): its watches, its ids waiting to be offered, the forwards of its messages and the re-sends to it waiting (`forward_out` by `conv_account`), and its devices a link's forward may name (`link_contact_device`) are deleted in the transaction that removes or blocks it: `account::block`, the `ContactRemoved` and `Block` ops (`syncstore`), and the drop of a provisional contact. Nothing waiting for it goes out if it is added again.
- Forwards wait in `forward_out` until the session with N exists, and leave with the commit that writes their outbox rows, as `sync_pending` does (§4.4), so a stop loses none and sends none twice for long. A revoked device is forgotten.

**Rule B, on a contact.** *How often (orch, 2026-12-31):* a contact's manifests set the rule off once per `KEY_ROTATION_BATCH` (1 h), the first at once; what comes within the hour waits (`settings`, key `rule_b`) and goes in one round to the devices of the manifest that stands then. Without it a contact who puts a new device in the place of the last one again and again had the texts stamped for each. The bound is no harder one because only texts of the last days go that the user wrote to this very contact and that nobody there acknowledged, a handful in life. When a contact's newer manifest drops devices, this device sends its own messages in that conversation again, unchanged (same content object, same id), to each device of the new manifest: those within `BUNDLE_MAX_LIFETIME_MAILBOX` that no device of that account acknowledged (no routing ack, `message.acked`; no Delivered receipt), the newest `RULE_B_RESEND_MAX` (500), and only to a device with no outbox row for it still waiting. A message edited since is skipped, since its stored object is no longer the one sent and its id comes from its first content (`graph.rs`); its `EDIT`, an ordinary message of its own, still goes, and the new device shows it in the edited message's place (below). So does an edit replaced by a later one: only the edit in force goes. The re-sent rows name the message, so their routing ack marks it acknowledged. Receivers drop duplicates by id. No own device gets a copy, and nothing is new on the wire.

**A send to a listed device with no session waits** (the stand-in, 7945506131; orch, 2026-12-22). A device that a stored manifest lists may have no session with this one yet: an own device just linked, a contact's new device, one whose prekey record is not here. What this device sends meanwhile was dropped for it (`NoSession`), and nothing brought it later. Nothing changes on the wire.
- **Messages and receipts** (`TEXT`, `REPLY`, `TEXT_PREVIEW`, `REACTION`, `EDIT`, `DELETE`, `DISAPPEARING`, `DELIVERED`, `READ`): the id goes into `forward_out` for each such device, in the commit that stores the message, and the message goes once the session is there: to a contact's device as rule B's re-sends do (kind 2), to an own device as the copy it would have got (kind 3: `self_sync` with `conv_peer`, no `forward` and no `resend` flag, `Device::copy_to_own`). Same id, same content. If that commit fails, the message is stored and sent nowhere and does not wait either.
- **Order:** they leave in the order they were written, so a reaction, an edit or a delete comes after its message. Only ids are stored; the text is read when the message goes, so one deleted, expired or edited meanwhile does not go, and its `DELETE` or `EDIT` does.
- **Bounds**, as rule B's: the newest `RULE_B_RESEND_MAX` for each device, for `BUNDLE_MAX_LIFETIME_MAILBOX`. The rows go when the device leaves its account's manifest and when the contact is removed or blocked.
- **The identity objects** (`MANIFEST`, `PREKEY`, `ADDRESS_KEY_SET`) leave a mark instead (`identity_due`: account, device, which of the three), so at most three for a device. Once there is a session the device gets the **current** one, never the one of then: first the manifest, then the prekey records of the own devices (not its own), then the key set, then the waiting messages. It goes as the message the account's other devices got when this device sent them that very object, else as a new one, whose ack rule A then waits for. A mark is set only for an own device or for a contact that is neither provisional nor blocked, and only for a device in the stored manifest. The device that a link has just added gets none: it has the manifest and the records from the link. *(2026-12-29:)* a contact without a manifest here gets a mark for whatever devices its first manifest names, and an ask to a mailbox that reached none of its devices leaves one too (§6.3 step 3).
- **What an own device read** (§4.1) leaves the fourth kind of mark, for own devices only. It is in no graph, so it cannot wait in `forward_out`.
- **The own address key set** never goes to an own device this way: it travels as `AksUpdate` (§4.3). *Open: nothing makes that op yet (the op kinds' step).*
- **R1** (§3.2): while a revocation's manifest has not had its commit, nothing of this goes.

**No text goes out, or stays, after its message** (HLD §6.5; orch, 2026-12-22). An `EDIT` is a message with a row of its own, and that row held the edited text after the message it edited was deleted or had disappeared. Now an edit's row keeps its text only while that edit is in force, or while it waits for its message.
- **When a message is deleted for everyone or expires,** the row of every edit of it, whoever sent it, gets the marker (the content object of a `DELETE` naming the row's own id, as a deleted message's row has; the row keeps its id, `sent_ms` and parents), and a held copy goes from `pending_edit`.
- **When an edit is applied,** the earlier edits of that message get the marker. The edit in force keeps its text: a device that lacks it may still need it.
- **An edit that is not applied** (its message is deleted or has expired, its sender may not make it, or it is too late) gets the marker in the transaction that stores it. So does one that a history copy brings after its message was deleted on N, or under a later edit that N got live.
- **In memory too:** right after the commit, the message graph takes the stored object of each row whose content was replaced (an edited message, or a marker), so no text stays in memory once it is gone from the store. The object has the same `sent_ms` and parents, so ids, order and gaps do not change, and the graph is the one the next start would load.
- **What goes out again** (a forward, the answer to a gap request, a re-send of rule B) is checked against the store when it is sent: a message that was deleted, has expired or was edited since is not sent, and its row leaves `forward_out`. So rule A treats an edited message as rule B does: its edit in force goes, and N shows it in the message's place (below).
- A message's edits are found by `message.edit_of` (migration 8, §7.7), written when an edit is stored.

**An edit whose target is not here** (B8; a visible change the owner approved, orch 7804437732; receiving side only, nothing new on the wire). An `EDIT` whose target this device does not hold is held as before (`pending_edit`) and is also shown as a message: its own row (`message.stand_in_for` = the target's id), so the edit's text, from the edit's sender, marked edited, at the edit's place in the order and with its `sent_ms`. No text is copied anywhere, and no replaced text is kept (HLD §6.5).
- Of several edits of one target from one sender, the last to arrive is shown, since held edits are applied in arrival order (`arrived_ms`, then the order they were held) and so it is the one the target shows when each may change it.
- **What names the missing message is about the edit shown in its place** (the stand-in, 7945506131; orch, 2026-12-22). A reaction to it, received or copied, before or after the edit came, shows there, and a reply to it leads there. A reaction, a reply, an edit or a delete that the user makes on what is shown names the message, never the edit: that is what the other devices have. A delete that named the edit would leave the message's text on them. Reactions are stored under the message, so they stay when a later edit takes the place or the message itself comes, and go when the shown edit expires.
- When the target arrives, the shown row goes (`Event::MessageRemoved`): the held edits apply as before, so the target shows edited if an edit may change it (same sender, within `EDIT_WINDOW`, as `apply_edit` checks), and unchanged if none may.
- A `DELETE` of the missing target from the edit's sender removes the shown row, and that sender's held edits of it go from the hold, their rows keeping the deleted marker in place of their text: the delete wins if the target is that sender's, and neither applies if it is not. A later edit of it from that sender is not shown, and goes the same way.
- The conversation's disappearing timer counts from the edit's `sent_ms`; when it ends the row shows as expired and its held copy goes too. A shown edit is not marked read (only messages are).
- **After a history copy** (§2.7; the stand-in's point 5): N holds the copied edits and deletes whose target it lacks, oldest first, and shows in the target's place what E shows: each sender's last edit, or none if that sender deleted the target. The copied row keeps the `expires_ms` it came with. The API gets `MessageChanged`, not `MessageReceived`: an old message is not announced.

**Tests** (`hp-node`, `engine::forward_tests`; `hp-session/tests/forward.rs`): a contact offline through the whole link writes to E days later and N gets the message once; moving to a new phone, the messages queued for the old one reach the new one exactly once; a message reaching E after the ack reaches N once by `HAVE_IDS` and `GAP_REQUEST`; a contact's `GAP_REQUEST` to E is ignored; a forwarded edit or delete of N's own message is never applied. The review's (issue #1, 7801677280; the Stand-in's probes `si_f1` to `si_f6`): a busy chat offers every id before the window ends (B5); ids kept before a long stop are still offered (B6); one fast tick does not end the forwarding, and a link made under a slow clock still forwards (B7), with a fast tick that counts one day while the offers go on; a block drops what waits for the blocked contact (B9; and in `hp-identity/tests/syncstore.rs`, a removal or a block applied from an op); an edited message reaches the new phone as its edit, shown (B8; `view.rs`: shown with its timer, the target allowed, not allowed, several edits, a delete).

**Security:** a forward reaches only a current own device, and N trusts its sender's name only from its own device, which already gave it the whole history. No new field reaches a contact or a mailbox: a mailbox sees an ordinary own-device bundle. Rule B re-sends only to the contact's current devices what they could already read.

### 4.6 How own devices recognise each other on a link: the pair-key proof

(orch, issue #1, 7980774432, on the design in 7980715415.)

On the internet a device knows an own device's link by the node key in its signed presence (§4.4). On a LAN the node identity changes every 15 minutes and says nothing. So nothing told two own devices beside each other that they were, and everything between them was stamped as for strangers: one minting for each message, seconds each on a phone. Now each pair of own devices shares a key, and proves with it on every link that they are at its two ends.

**The frame.** A link-control frame on `CHANNEL_PAIR = 0x05` (§7.2a), on every link of every kind, before the route messages, and one more every `PAIR_FRAME_EVERY` (15 min), whatever the device has to prove. It has `PAIR_SLOTS` (8) slots of 16 B in random order:
- `lb = derive_key(ROUTE_LINK_BINDING, link_secret ‖ 0x03)[..16]`, where `link_secret` is the TLS exporter's (M4 §15.15 uses kinds `0x00` and `0x01`),
- `slot = keyed_hash(pair_key, role (1) ‖ n (4, BE) ‖ lb)[..16]`: role 1 for the end that dialed, 2 for the end that accepted; `n` counts that end's frames on the link from 0. `n`'s low 16 bits go in the part header's `msg_seq`; a gap closes the link.
- One slot for each own other device of the current own manifest, the rest random.

A malformed frame closes the link. At most `PAIR_CHECK_RATE` (4) a second are checked; every one is counted, and one that is not checked ends the proof.

**A link is proven** to be to own device `d` when the other end's newest frame has a slot under a key shared with `d`, and this end's newest frame had a slot for `d`. It ends when the link goes down, when a newer frame does not fit, and in the step that takes an own manifest without `d`, before any frame of that step goes out.

**What a proof turns on.** The link becomes a *bound link* to that device, as `LINK_BINDING` does for a contact's (M4 §15.15): bundles for `d` go on it without postage, on that link alone, and need no tag in the other end's interest filter to be taken by its session. Also:
- The own address key set goes first to a device that is behind it (§4.3), as `Flow` frames on that link, under no tag. Two devices whose sets both changed while they were apart have no tag in common, and this brings them to one set before anything else needs one.
- `READ`s kept back with receipts off (§4.1) and the lists of the repair (§4.4) go on it, as on any link known to be to `d`.
- The digest that a new link asks for (§4.4) waits a random 5 to 30 s, so that nobody who counts packets nearby sees which frame fitted.
- **The token bucket stays** on a proven link (`SetBucketed`), in both directions, against a flood from a device that was stolen and is not revoked yet. A contact's bound internet link has none (ALGORITHMS §6); its bound LAN link keeps it, as an own device's does (M4 §15.15, 2026-12-26).

A proof never opens content: what comes over the link has to open in the session, as on any link. `LINK_BINDING` is not sent to own devices any more, and one from an own device is ignored.

**The keys.** One key for each pair of own devices, 32 random bytes, made by the one with the lower `device_id`. It goes to the other inside their session, as content type `PAIR_KEY` (`0x1D`, §7.4), in the own conversation, straight from that device; it is never a sync op, since those reach the third device too.
1. The maker stores the key and the message's outbox rows in one commit, and sends the message again until it is confirmed: after a day (`PAIR_KEY_REPEAT`), then after two, four and eight, and every eight days from there (`PAIR_KEY_REPEAT_MAX`), so that a device that is off for a month costs 5 messages with their minting, not 30. As soon as anything comes from that device the wait is a day again, counted from the last message: it goes at once if that is longer ago. A message that was dropped with old envelopes goes again now, and changes no wait (orch, issue #1, 7996796099).
2. The other end stores the key and its confirmation's rows in one commit. It takes only a key made later than those it holds, and keeps two (`PAIR_KEYS_HELD`). The same key again is confirmed again.
3. The maker's slots are under the newest confirmed key (the very first at once), the other end's under its newest. Both accept both. A slot that fits under the new key confirms it too, and the older one goes.
4. Every `PAIR_KEY_ROTATION` (7 days) the maker makes a new one, once the last is confirmed. An unconfirmed key is never replaced, so two devices that are apart for weeks still share one.
5. A key is in no backup, no device-link transfer and no list. Its device's rows go in the transaction that stores an own manifest without that device; all of them, when it does not list this one.
6. Nothing goes to an own device before an own manifest that still waits (§3.2, R1).

**What each party sees.**
- A stranger, a contact and a relay see 8 random slots of every device at the same times, also of one with no other device and of one with no account. They learn nothing about how many devices anyone has *from the frame*. A neighbour linked to two own devices within one hour still sees it in their interest filters (M2 C1).
- **The work is the same for all:** 7 keyed hashes to send and `PAIR_TRIES` (14) to check, dummies included, each compared with every slot in constant time and with no early exit.
- **Relaying, echoing and repeating prove nothing:** the slots depend on the link's secret, the role and the number.
- **Forging** a slot succeeds with about 2⁻¹²¹ for each frame. The keys are symmetric, of 256 bits, and travel in the session: post-quantum as it is.
- **A stolen device** is proven until its revocation, as its session is trusted until then. After it, each device deletes that key in the commit that takes the manifest; one that was off answers it until then, as with tags. It never had the keys of the others among themselves.
- **A copied store** can pose as the device with its keys for up to 7 days, longer while the other end is off. It draws sealed copies, and holds copies back from others for a while (L); it reads nothing.
- The amount of traffic still shows a busy pair to someone who watches the Wi-Fi.

**A key that comes while a link is up** counts from the next frame on, up to 15 minutes later, or on the next link. An answer sooner would show that something came.

**Tests:** `hp-wire/tests/pair_wire.rs` (vectors, both parsers), fuzz targets `pair_frame` and `pair_key`; `hp-identity` `pair.rs` and `tests/pair.rs` (equal work with 0 and 7 devices, a relayed, echoed and repeated frame, a stop at each commit, the change of keys, revocation, no transfer and no backup); `hp-node` `engine::pairing::tests` (two engines on a LAN link: proven, everything without postage; both sets changed while apart; the digest's wait; a revoked device; a relay between them; a device without an account).

---

## 5. Mailboxes

### 5.1 Who can be whose mailbox

A mailbox is a **contact account**, not a device. Every device of the mailbox account holds what it receives for the owner and hands it over, so the owner's bundles survive any one of its devices going off. Duty is automatic and mutual (D20): no prompt on either side, and no setting or command turns it off (D17). The user can **exclude** contacts from being their own mailboxes (`Command::ExcludeMailbox { conv, excluded }`), never refuse to serve.

### 5.2 Choosing (owner side; ALGORITHMS §10)

Daily, and when a chosen mailbox has had no device reachable for 72 h, one own device (the one with the lowest `device_id` among those that saw the account's newest sync op in the last 24 h) scores the contacts by ALGORITHMS §10 and picks the top `MAILBOXES_MAX` (5) not excluded, not blocked, not provisional.

- **Inputs, kept per contact account** (`contact_presence`, §7.7): an hour ring of 14 days (336 bits) with a bit set when any device of the contact answered or was seen; a ring of daily encounter counts (V8: LAN links count until radio exists); a ring of hours with an unmetered internet link. Own devices merge their rings by OR through `SyncOp`s once a day.
- **Asking:** for each newly chosen contact, the device draws `mbox_key` (32 B) and sends `MailboxAsk { slot, key, quota }` (content `0x16`, §7.4) to every device of that contact. The first device of the contact to answer settles it: `MailboxAnswer { slot, accept | full }` (`0x17`). Only after `accept` does the key go into the address key set (a mailbox update, V6). `full` means the contact's total cap is reached (§5.4): the owner takes the next contact. No answer within 72 h counts as `full` for that day.
- **Replacing:** a dropped mailbox gets `MailboxRelease { slot }` (`0x18`). The owner keeps listening on its tags for `MAILBOX_HOLD_EPOCHS` (31) epochs, because the old mailbox keeps what it holds until expiry (ALGORITHMS §10). Its slot is free at once (orch, 2026-12-16): with all 5 slots in use, the new mailbox is asked in the same plan. The release's op is made before the slot gets its new row (2026-12-26): made after it, it took the new row, held its key as one that is gone, and the new mailbox's `accept` was ignored, so the slot had no mailbox until the next rotation (`hp-identity` test `a_mailbox_that_takes_a_released_slot_serves_once_it_accepts`).
- **Held mailbox keys** (`mailbox_key_held`, migration 8; orch, 2026-12-16). Own mailbox keys that are no longer in the current set, kept only for what mailboxes still hold:
  - **Listen rows:** a released mailbox's key moves here, and is in the interest filter until the end of the release's epoch + `MAILBOX_HOLD_EPOCHS` − 1. The mailbox keys of an own set that lost the tie at its pair (§4.4, Q-6d-4) come here too, listened on until `AKS_OLD_LISTEN` ends and then recognise only until `MAILBOX_HOLD_EPOCHS` after that. At most `MAILBOXES_MAX` (5); at the cap the oldest goes.
  - **Recognise rows:** a superseded own set is deleted when its listening ends (M1a §8.3), and its mailbox keys move here, kept until that end + `MAILBOX_HOLD_EPOCHS`. They are never in the interest filter and never listened on: a bundle under them that reaches the device (from a mailbox, on a bound link, step 6/7) is still recognised. A listen row whose listening ends becomes a recognise row. At most `AKS_HELD_MAX` (32); at the cap the oldest goes.
  - **A block or a revocation** (any rotation that one of them starts) ends every listen row's listening at `AKS_OLD_LISTEN` epochs from then at the latest; the row then counts as recognise-only until its own end.
  - **As built (step 6d).** `account::held_mailbox_keys` goes to the router (`Input::SetHeldMailboxKeys`) with the extra tags: at start, after a rotation or a received set, and at each new epoch. A bundle that reaches the device with a mailbox tag of a held key in slots 0 to 3 (the epochs of §5.4 "Listening"), and with no tag of the device itself, goes to the session, whichever link it came on. One that the session cannot open (another own device's) is stored and carried on like any other. A blocked contact has no session, so nothing of it is opened. The keys are in no interest filter and at no anchor; the store deletes them at the end of their hold and the router drops them with the next set. *Open, for orch:* listen rows are **not** put in the interest filter either, against "is in the interest filter" above. The released mailbox finds the owner's devices by their device tags (D′), so nothing it holds needs that, and a filter with the mailbox tags would draw other own devices' bundles by case D, whose last copy would leave its carrier for the wrong device.
  - Held keys are not sent to a new device (§2.5) and are not in the backup: what a mailbox holds under them was sealed for the devices of that time. A version 2 backup's released mailbox rows (state 3, §7.3) become listen rows on restore.
- **Rate:** mailbox updates are batched with rotations, at most one per `KEY_ROTATION_BATCH`. Which keys an update may publish while another own device's set or ops are missing here is in §4.3 ("Mailbox keys across devices").
- **Store rules (step 6d, `hp-identity::mailbox_store`; decided where this section was open, confirmed by orch, issue #1, 7799952809):**
  - The choice runs every `MAILBOX_CHOICE_EVERY` (1 day) after the last one on this device, and earlier when an asked row is `MAILBOX_ANSWER_WAIT` (72 h) old, when an active mailbox has no hour seen in the last `MAILBOX_UNREACHABLE` (72 h), or when the user has excluded one of the mailboxes (§5.1). A contact silent for `MAILBOX_UNREACHABLE` is not a candidate, so the choice replaces such a mailbox. A `full` answer, or an ask unanswered for `MAILBOX_ANSWER_WAIT`, keeps that contact out for `MAILBOX_FULL_FOR` (1 day), in memory only (after a restart it may be asked once more); a `full` answer runs the choice again at once.
  - **The first answer settles the ask** (orch, 8005355588). Every device of the contact answers an ask, and they can differ (a phone at its cap, a desktop with room). `full` counts unless an `accept` has come since the newest ask to that mailbox (`mailbox_own.accepted`): the row's state alone does not tell, since a rotation asks an *active* mailbox again with a new key, and if that is answered `full`, nobody serves the new key. The mark is set by the `accept`, or by another own device's op that makes the asked row active, and every new ask clears it. It is not in any wire object. *Residuals:* a new own device doesn't have the mark and counts a late `full`; an `accept` of an older ask that arrives after a newer one counts as its answer if it was sent less than a day before that one, since the answer names only the slot (see "An `accept` that was given to an older ask"). (`hp-identity` tests `a_full_answer_after_an_accept_of_the_same_ask_changes_nothing` and `a_full_answer_counts_again_after_a_rotation_asked_with_a_new_key`.)
  - **An `accept` that is read late** (orch, issue #1, 8022094850, point 2). An `accept` for an ask that is `MAILBOX_ACCEPT_WITHIN` (6 d) old or more does not count: the key goes into no set, and the owner asks again. The mailbox's days (§5.4, "A duty that the owner no longer counts on") begin with its answer at the earliest, so before the seventh day after the ask it cannot have ended the duty; the day between is for the new set's way. The choice counts an ask as unanswered after 72 h anyway, so this is for an owner that was off and reads the `accept` before its choice runs.
    - The slot keeps its account and its **key** *(provisional, for orch)*; the row gets a new `asked_ms` with a `MailboxChoice` op, and counts as unanswered. Every own device reads the `accept`, and two that ask again then ask for the same. A mailbox that still serves, or that ended the duty, accepts the same key as any ask (§5.4).
    - `accept: false` waiting behind the late `accept` counts for the new ask, and the owner takes another contact. Before it, it has already done that, and the `accept` finds the slot taken.
    - An `asked_ms` more than `PREKEY_FUTURE_SKEW` ahead of the clock (it ran fast when the owner asked) says nothing about the ask's age, so that `accept` does not count either.
    - Only for a row that is asked. An active mailbox that a rotation asked again has its new key in the published set already, so the mailbox's days do not run.
    - **An `accept` that was given to an older ask** (orch, issue #1, 8105419355, section 2). The answer names only the slot, but the session gives the time at which the contact sent it (`sent_ms`). An `accept` sent more than `MAILBOX_ANSWER_SKEW` (1 d) before the newest ask belongs to an older one and is ignored: it neither makes the row active nor settles what a rotation asked. So the second late `accept` of a contact with two devices doesn't answer the new ask, nor does an own other device's op for the new ask turn the old `accept`, read after it, into an answer. The newest ask is the row's `asked_ms`, or later the time at which this device gave the row a new key (`mailbox_own.rekeyed_ms`: an active row's `asked_ms` is the time of its `accept`, and a rotation leaves it). `accept: false` always counts, whatever its time. An `asked_ms` in the future says nothing about this either; the rule above decides.
    - *Residuals.* The day is for the two clocks. A mailbox whose clock is more than a day behind the owner's loses its place: its `accept` never counts, and after `MAILBOX_ANSWER_WAIT` another contact is asked. An owner whose clock runs more than a day ahead ignores every `accept` so, until its clock is right (its tags fit nobody's then, either). An old `accept` sent less than a day before the new ask still counts for it. Where another own device rotated, this one has the new key by an op that names no time for the ask, so there an old `accept` can still settle it (only the mark `accepted`, on this device). With one own device that took the `accept` in time and another that was off, the late one's op makes the row an asked one again until the mailbox's next `accept`; the published key stays in the set. And a clock that went back makes an ask look younger; the mailbox's row, kept for `MAILBOX_HOLD_EPOCHS`, then takes the duty up again when the set comes (§5.4).
    - Tests: `hp-identity` `a_late_accept_and_the_false_after_it_leave_the_slot_to_another_contact`, `a_late_accept_whose_false_was_lost_asks_the_same_mailbox_again`, `an_accept_counts_until_just_before_six_days_after_the_ask`, `an_accept_for_an_ask_from_the_future_does_not_count`, `asking_again_clears_the_mark_of_an_earlier_accept`, `a_late_ask_again_by_an_own_other_device_takes_no_published_key_away`, `a_second_late_accept_is_not_the_answer_to_the_new_ask`, `an_old_accept_read_after_an_own_devices_new_ask_does_not_count`, `an_accept_counts_if_it_was_sent_at_most_a_day_before_the_ask`, `an_old_accept_does_not_settle_what_a_rotation_asked`; `hp-node` `an_owner_that_reads_an_accept_ten_days_late_asks_again_and_is_served`.
  - Each slot the choice changes gets a `MailboxChoice` op (kind 15): an asked row (state 1, `asked_ms` = now), or a released slot's body (state 3, §4.4). `accept` makes the row active with `asked_ms` = the accept's time (§6.4's `since_ms`); its key reaches the address key set by a mailbox update (a new set version with the same tag, address, intro and beacon keys and the active slots' keys), batched with rotations. A choice's rows, their ops and the time of the choice are one transaction: a row that a stop left without its op would show in no digest, and the own devices would disagree for good. So are a duty, its op and its quota.
  - Two own devices' rows for one slot naming different accounts: the newer `asked_ms` stands, a tie to the lower account id (orch's ruling). A device that receives the losing row does not store it and makes its own row again with a new op id, so every own device ends on the same row by last writer wins. The device that took the winning row releases the other account's key into a listen row and sends it `MailboxRelease`. Rows naming the same account: last writer wins (orch's ruling); when the key differs, the mailbox is asked again with the kept key. One account in two slots: the row with the older `asked_ms` goes (a tie: the higher slot).
  - **The driver (step 6d chunk E, `hp-node::duty`).** The choice runs on the chooser, with the engine's rotation check (once a minute): this device counts the own devices of the current manifest from which it heard a `SYNC` in the last 24 h, as it can tell (in memory). Its asks and releases go to every device of each contact; an answer goes to `on_answer`. A contact's ask, answer or release that a main commit took survives a stop, with what it makes this device send (§7.7, `identity_pending`). `mailbox_update` runs with the same check, before the rotation, and a new set it makes gets its `AksUpdate` op (kind 7). A rotation or a revocation made here gets its `AksUpdate` op, a `MailboxChoice` op (kind 15) per slot asked again, and the `MailboxAsk`s with the new keys (`Live::after_own_set`), owed by marks in the store until they are made or sent (§3.2, engine order 5; for a restore's new set: §6.3 step 3). A contact is seen (`record_seen`, once an hour, unmetered when it came over an internet link and the device is not metered) when a message, an ack or a control object of it arrives or a link binds to one of its devices, and met (`record_met`) when that link is a LAN link (V8). The presence ops go to the own other devices once a day (the time kept in `settings`).
  - Presence (kind 20) is sent once a day per contact with rings and merged by OR (`Presence::merge_received`), also when its op is older than one already merged; a ring ahead of this device's clock is ignored. As built (chunk B) it has no `sync_lww` row and is not repaired by §4.4. *Open for orch:* chunk C stored a `sync_lww` row for it (last writer wins on the row only) so that a lost one waits in `sync_pending` and is re-sent; the two cannot both hold.

### 5.3 Senders

Unchanged from HLD §8.4: a sender puts the recipient device's tag plus up to 3 of the recipient's mailbox tags (chosen per bundle) in the tag slots. Mailbox bundles get an expiry of up to `BUNDLE_MAX_LIFETIME_MAILBOX` (30 d); strangers still clamp to 72 h. The invite bundle's mailbox rows (M1a §6.3, C6) are filled from the current mailbox keys.

**The strangers' clamp** (orch's ruling, 2026-12-23; `hp-route`). It is on what a device stores, never on the bundle, whose header `bundle_id` and the postage cover:

| Copy | Kept until |
|---|---|
| relay copy (a foreign bundle carried for others, or one of an own tag that did not open) | its header expiry, at most `BUNDLE_MAX_LIFETIME` (72 h) after it arrived at this device |
| mailbox copy | arrival + `BUNDLE_MAX_LIFETIME_MAILBOX` (30 d) |
| an anchor's hold for a client (M4 §6.1, §6.3) | its header expiry |
| an own bundle at its author | its header expiry; from 72 h after its first hand-over to a stranger for its recipient alone ("The author's own 72 h") |

- A copy that changes its place takes that place's time. A relay copy whose tag becomes served is a hold, and a relay copy again when the tag is not served any more; its 72 h always count from its arrival.
- A restart does not extend a copy: `relay.db` holds its stored expiry, written again when it changes. A hold is persisted as a relay copy (M4), so at a start it is a relay copy, for at most 72 h from that start, until its client registers again.

**The author's own 72 h** (orch's ruling, 2026-12-23; `hp-route`). The author keeps its own bundle for the header's 30 days. Offered and listed for all that time, it told a neighbour who wrote it: no relay holds one bundle that long. So:

1. **They begin** when the bundle first goes to a stranger: the first send on a link by any case but D and D′. Not at the build: a message written during days without a neighbour stays as deliverable as before. A later hand-over, a refusal or a lost link does not move them. The router keeps the time (`Held::given_ms`) for every own bundle, whatever its header.
2. **When they end**, at the tick at which a relay that got the bundle then would drop it, the bundle leaves the store (`Stores::aside`). From then on the summary, the free store in `Hello`, duplicates, evictions and acks are those of a relay that no longer has it. In particular:
   - it is omitted from every summary, unless it was handed over whole in the last 6 h: then it stays listed for the rest of them, as a relay lists a released bundle (`SUMMARY_RELEASED_S`);
   - a neighbour that gives it back gives it to a relay: it is stored, listed and handed on as a foreign bundle, for 72 h of its own;
   - its ack is not asked for, except from the peer that has just had it by D. One that a peer pushes is passed on as gossip, and ends the bundle at its author.
3. **The author still gives it by D**, to a peer whose interest filter holds one of its tags (its recipient, a mailbox of it, their anchor), until its ack or its header's end; not while Paused, and it looks up nobody's anchor for it (as for a bundle handed over whole, M4 §14.1). It counts against the own store; a full one drops the oldest such bundle for a new one.
4. **A restart** makes no difference between an author and a relay either (orch's ruling, 2026-12-23). Before, the outbox gave an own bundle to the router again with all its copies, and a relay's came back with what was left.
   - **What is written:** from the first hand-over, what is left of an own bundle has a row in `relay.db` (table `own`, §7.7): when it was given, its copies, whether its last copies went over, and where it is: held, aside (point 2) or dropped by a full store. The bundle itself stays in the outbox. The row changes in the same transaction as the relayed bundles' rows, so a stop, or a power cut that takes the last transactions of `relay.db` (`synchronous = NORMAL`), takes the same from both.
   - **When:** before the frames that show it leave (M3 §5.2). If the transaction fails, the frames wait for the next one and no more are taken from the router. The app is told once, not at each new try. When what could not be written is gone by itself (its ack came), nothing waits any more.
   - **A hand-over not confirmed yet** is written as what would come back if the link ended now (M4 §14.1: one copy after L, none after F), for both. An anchor's hold keeps its row until its ack or its expiry, without a copy to give once a client has had it (M4 §6.1).
   - **At a start** the rows of both kinds go to the router in the order in which they were written, an own bundle as `Input::OwnAgain` with what was kept. The 72 h go on; past them it is for D alone from the first moment; one that a full store dropped does not come back. An own bundle without a row was, as far as `relay.db` knows, given to nobody and has all its copies.
   - **The row ends with the bundle:** its ack, its header's end, a dropped device or a block. Only the engine deletes it, and only once the outbox row has gone, so after the main commit; the start deletes the rows that a stop in between left. The other way round, a stop after an ack brought the author back with all its copies. A main commit that fails keeps the ended bundles for the next one.
   - **A clock that was ahead** at the hand-over: the 72 h go from the start, as for a relay's copy, and are written again. When the outbox and `relay.db` disagree after a power cut, the bundle goes on as the older of the two says, so it is never lost by that: an author, like a relay, may then give copies twice. Both have then forgotten the hand-over; what tells an author before its hand-over (its bundle goes ahead of relayed ones, M4 §14.1 "Not closed by it") tells it here too, until the next one.

Tests: `hp-route/tests/stays.rs` (`past_72_h_an_author_shows_no_more_than_a_relay_whose_72_h_ended` compares every frame of an author and of a relay past the 72 h, after L, F and R, with the bundle given back and with its ack; four more), `hp-node` `engine::given_tests`. For the restart: `an_author_that_stops_at_any_step_comes_back_as_a_relay_does` stops an author and a relay at each step of a hand-over by L, F and R (before the transaction, after it, after the frames), also with `relay.db` one transaction behind and with a store that overflows, and compares what each neighbour is given afterwards, in order (after L with a lost transaction without other bundles, for the reason in point 4). No sender builds a longer header than 72 h yet (step 7), so until then the 72 h do not show; point 4 applies to every bundle.

*Open, for orch* (nothing here is built):

- **A chain of relays.** The 72 h are per device: a relay that hands a copy on in its 71st hour gives the next one 72 h of its own. HLD §8.1 calls 72 h "the maximum bundle lifetime on strangers' devices" and does not say whether it is the total. The total is bounded by the header expiry (30 d) and `hops_left` (32) only. A relay cannot read the bundle's age, only its header expiry; and one that dropped its copy after 72 h takes the bundle again if another device offers it.
- **A bundle listed but never given.** The 72 h begin at the first hand-over, as ruled, but a summary shows the bundle before that. A neighbour that takes nothing (it says it is paused or full, or claims one of the bundle's tags and so gets it by D) starts nothing, and sees it listed for more than 72 h. Counting from the first summary that lists it to a peer without its tags would close this. The cost: an author whose only neighbours for 72 h are paused or full then stops offering it to strangers.
- **D past the 72 h.** A peer that claims the recipient's tag (it must know it: a contact of the recipient, a mailbox) still gets the bundle from the author, at a time when most relays have dropped it. One sight proves nothing, because of the chain above; two sights more than 72 h apart do. Accepted with the ruling.
- **For step 7.** A device listens on its tags of 4 days (`TAG_LISTEN_EPOCHS`), so after them the author's D reaches only the recipient's mailboxes (31 days), not the device itself.

**A sender's own bundle handed to a mailbox (Q5, the owner: allowed, with the sender's identity hidden).** The owner allows a sender to hand its own bundle for an owner to a mailbox of that owner, under rules that keep the mailbox from inferring "the peer on this link is the sender". *Orch confirmed these rules and their constants on 2026-12-16: ordering and expiry only, no waiting.* They change only what the sending node does with its own bundles; nothing new is sent and no wire format changes.

1. **The case (`Dm`).** A node's own bundle `x` matches a neighbour's interest filter **only** in a mailbox-tag slot, not in the recipient device's tag slot. The sender built `x`, so its router knows which slot matched. A handover to the owner's own device (its device tag matches) stays case D, as today: that device learns the sender when it decrypts anyway.
2. **No own-first position.** In case `Dm`, `x` is queued as if carried: it is not placed by `place_own` (M4c decision 5) and gets `own_traffic_first = 1` in ALGORITHMS §4.3. It goes in the carried half of the deficit round-robin, at a random place among the carried bundles of its class (a draw from the node's `Rng`).
3. **Never early on a busy link (ordering only).** While other bundles are queued for that link, `x` is not among the first `MBOX_HANDOVER_SKIP` (4) bundles sent on it. When nothing else is queued, `x` goes at once: the rule never adds waiting.
4. **No extra direct copy.** `x` follows the forwarding decision of ALGORITHMS §4 like any bundle, with no hold. If another carrier has already taken a copy of `x`, the sender does not also hand `x` to that mailbox directly: the copy reaches it through others, and the extra send would only cost bytes.
5. **Expiry jitter.** Every bundle gets an expiry of its lifetime minus a jitter drawn uniformly from 0 to `MBOX_EXPIRY_JITTER` (6 h), rounded as today; with a lifetime below 72 h, from 0 to a twelfth of it. A fresh bundle's expiry then does not show its making time to the minute; the cost is up to 6 h of the lifetime and no delay. *(Until 2026-12-24 only a bundle that carries mailbox tags. Without them the expiry was the making time + 72 h to the minute, so two copies of a setup showed the time between them; orch, issue #1, 8021316714.)* The bundle has no sender field, and its postage and size are unchanged.
6. **No timing defences in M5a** (the owner, 2026-12-12: "random delays will be introduced in the mixnet part not now"). No random delay and no fixed hold is added to a handover. Timing defences (random delays, cover traffic) belong to the mixnet, milestone M8.
7. **What stays.** Paths and mailboxes vary: a sender meets one of up to 5 mailboxes, through whichever carriers are near, and the owner's anchors (`IH_tag`, then held) and the sender's own resends still deliver.

**Built (step 6d, router side, `hp-route`).** How the rules above map to the router:

- Rule 1: `Case::Dm` (class 0) is chosen when the node's own bundle matches the peer's interest filter, but not in its first tag slot (the recipient device's tag). A match on the device tag stays case D.
- Rule 2: a `Dm` bundle never enters contact step 4 or `place_own`. It waits in the link's list and is placed into the carried queue at a random index among the class-0 carried entries, or before the first later-class entry when there are none.
- Rule 3: "the first 4" counts bundles sent on the link since it came up. A `Dm` bundle that comes up for sending too early, while other bundles are queued, is set aside without using the carried turn. It goes as soon as 4 bundles have been sent or nothing else is queued.
- Rule 4: "another carrier has already taken a copy" means the mailbox device acked `x`: its summary vector lists `x` (orch's ruling). The existing summary-vector filter already drops `x` then, so no new code was needed. Test M8 keeps this as a guard.
- Rule 5: the jitter is `hp_route::drawn_expiry_ms` (a draw from the node's `Rng`). The sender's use of it, and the mailbox tags in slots 1 to 3, are wired by the node, not the router.

**Built (step 6d chunk E, node side).** A bundle built for an account (slot 0 from the account's or a device's address, not a stored tag) of the usual lifetime, to an account whose current set has mailbox keys, carries up to 3 of its mailboxes' tags ("Which day's tags", below): up to 3 mailboxes are drawn per bundle (a partial shuffle from the node's `Rng`), one for each of slots 1 to 3; the slots left over stay random. Slot 4 is still the ack commitment. Such a bundle's expiry is its making time plus `BUNDLE_MAX_LIFETIME_MAILBOX`, less the jitter (rule 5).

**Which day's tags** (Q-6d-1, variant C; orch's ruling, 2026-12-23; the spare slots, 2026-12-24). A mailbox lists the owner's mailbox tags of today and the next 3 epochs. The tag of each drawn mailbox is of **build epoch + 3**, the last day it lists. With fewer than 3 mailboxes the spare slots are random:

| Mailboxes | Slot 1 | Slot 2 | Slot 3 |
|---|---|---|---|
| 1 | M1, + 3 | random | random |
| 2 | M1, + 3 | M2, + 3 | random |
| 3 to 5 | M1, + 3 | M2, + 3 | M3, + 3 |

- *Why.* Each of the mailboxes can then be found on the build day and the 3 days after it, about as long as a stranger may carry the bundle. Before (build epoch, + 1, + 2 in the three slots) the first mailbox could be found on the build day only. No tag is recognisable for longer than the 4 days of HLD §14.
- *Nothing comes back on another day.* All bundles of a day share slot 0, and the next day's have another. The spare slots used to hold the same mailboxes' tags of build epoch + 2 and + 1, which are there again in the next days' bundles. So whoever carried one bundle of each day could tie slot 0 to that of the next day, and so on without an end, for every recipient with 1 or 2 mailboxes (Cloud helper, issue #1, 8021258166; orch, 8021316714).
- *No two slots of a bundle are equal,* so one bundle doesn't show how many mailboxes there are. Several of the same day do, with either rule: what they have in common in slots 1 to 3 is the mailboxes.
- *Not epoch + 4 as well,* for a sender whose clock is ahead: a mailbox that lists it shows each of its tags for 5 days, one more than HLD §14 says.
- *Measured* (`hp-sim m9`, 100 devices, 7 days, 1,200 messages): with absences of up to 3 days no carrier meets a mailbox of the recipient that its filter does not show it (173 such pairs before). After a 4-day absence it loses as many messages as the old rule.
- *A sender whose clock is ahead* makes tags that no mailbox lists or accepts yet. An hour costs nothing measurable. A day costs **42 minutes more in the median** than the old rule (759 against 717 minutes, seed 1), on top of the about 11 hours that such a clock costs under every rule, since the recipient's own tag in slot 0 is of tomorrow too. No message was lost. A clock a day behind costs nothing more than before.
- (`hp-node` tests `duty::tests::no_slot_ties_one_day_to_another`, `each_mailboxs_tag_is_of_the_last_day_it_lists`, `every_tag_is_listed_on_the_day_of_the_build`.)

**Built again when nobody has seen it** (orch, issue #1, 7994988137). Variant C's tags are listed on the bundle's first four days. A device that wrote a message and met nobody for longer than that came back with tags that no mailbox lists. So before a link comes up, each own bundle that nobody can have seen, and that was built on an earlier day, is built again: the same envelope in a new bundle, with today's tags, expiry and postage, in the same outbox row (whose `created_ms` becomes now). A row of a shorter lifetime than the usual keeps its own end. A row that is addressed by a stored tag stays as it is, since such a tag has no day.
- **"Nobody can have seen it" is strict:** no case handed it over, no summary listed it, no `GatewayIds` named it and no `AckRequest` held its commitment, on any link, whether or not anything arrived. The same envelope in two bundles that others saw would link the tags of both.
- **The mark is written first.** Once a frame that leaves would show the bundle, its row in `relay.db` says so (`own.place = 3`, "shown only"), in the transaction before that frame, as for a hand-over (`OwnKept`). So a stop never makes a shown bundle unseen. The row changes nothing else: all its copies are there, and its 72 h have not begun.
- A bundle without postage, for one bound link (M4 §15.15), has no such row: it is built again at every start as before.
- **The cost:** one minting for each such message, when the device is back: 187 on 26 of 100 devices in the run below, 14 on the busiest.
- **Measured** (`hp-sim m9`, 100 devices, 7 days, 1 200 messages, absences of 4 days; variant C): without it 41 of 1 200 were lost with seed 1 and 35 with seed 2; with it 0 and 2. Those two had left their author already, and their recipient was away. With the sender's clock a day ahead 0 were lost, a day behind 1 (87 without it). With nobody away, 3 mintings and no change.

**Never a tag that this device serves** (orch's condition). A mailbox M lists the mailbox tags of an owner V that it serves in its interest filter. A bundle of M's own with one of those tags, given to anybody but V's devices, would show that M wrote it. So the draw leaves out every mailbox key under which M's account has a duty, whoever the owner (`duty::not_served`, compared in constant time). The slots go to the recipient's other mailboxes. With none left, the bundle is one to an account without mailboxes: random slots and the usual 72 h lifetime.
- Released duties and duties whose quota holds nothing count too, as long as their row stands. The filter lists nothing for them, but a neighbour may have kept an older filter, and nothing is lost: M takes nothing more under that key.
- (`hp-node` test `duty_tests::no_own_bundle_carries_a_mailbox_tag_that_this_device_serves`: to V, to another contact whose set has the key, and to one that is not concerned.)
- *Residuals:* a contact that gives M another contact's mailbox keys as its own takes that contact's mailbox copies out of M's messages (at most those of that mailbox). A bundle built before the duty began can carry a tag for the rest of its lifetime. Once a released duty's row is deleted, or a new ask has replaced its key, a bundle to V built before V's new set reaches M can carry a tag that an older filter of M listed. A contact of V, which knows V's mailbox keys, sees that a bundle to V lacks the tags of one of them, or has none and the shorter lifetime when M is V's only mailbox: its sender may be a mailbox of V.
- Rule 6: no delays or holds are added.

Test M8 (§9.2) checks the rules. M9 measures what a mailbox can still guess, as the baseline that milestone M8 must improve.

### 5.4 Serving (mailbox side)

On `MailboxAsk` from a contact (not blocked, not provisional):

- **Accept** unless the device's mailbox storage is at `MAILBOX_TOTAL_CAP` (1 GiB phone, 4 GiB desktop, and never more than 10 % of free disk). Accepting creates a relay-store bucket of kind 3 (owner) with quota `min(quota, MAILBOX_QUOTA_PER_OWNER)` (100 MB): a larger `quota` in the ask is clamped, never honoured. It also creates a `MailboxDuty` sync op so the account's other devices serve too.
- **Listening:** the device accepts bundles under the owner's mailbox tags of the current epoch, the previous `MAILBOX_HOLD_EPOCHS − 1` and the next `TAG_LISTEN_EPOCHS − 1` (3), whether or not its interest filter lists them. Its interest filter on links lists the current epoch's and the next 3 (orch Q-6d-1: the filter keeps its 48-tag cap; a sender's tags are of build epoch + 1 to + 3, §5.3, so a fresh bundle matches the filter for up to 4 days, and an older one is still taken when it is offered). Its tag registrations at anchors are **not** extended: a mailbox's anchor would otherwise learn the owner's mailbox tags as served by this device.
- **A tag that is not valid yet.** A sender whose clock is ahead, by minutes near midnight, makes a tag of a day that the mailbox does not accept yet. The mailbox takes such a bundle as any relay does, for 72 h. The day's tags count from the first input of the new day, not from the first tick (2026-12-25). When the epoch changes and one of the bundle's mailbox tags becomes valid, the bundle goes into the bucket of each owner that it matches, as if it came at that moment: with the owner's quota and eviction order, its postage, and 30 days from then. One that is already in another owner's bucket joins theirs. What a bucket refuses stays a relay's copy, with a relay's time.
  - Before, it stayed a relay's copy and went after 72 h, and an owner away for longer never got it from this mailbox. The first tag of each mailbox is now of the last day it lists (§5.3), so every such bundle would meet this.
  - The day a bundle came is read from its stored time, so a restart over midnight changes nothing.
  - A copy carried since before the duty is not moved ("Only a bucket's copy is the mailbox's", below), except one that came before its tag was valid, and one whose header ends within the 72 h. Own bundles never are.
  - (`hp-route` tests `a_bundle_that_came_a_day_early_goes_into_the_bucket_when_its_tag_is_valid` and the five after it.)
- **Storing:** bundles for those tags go to the owner's bucket in `relay.db` (persisted, `synchronous = NORMAL`, M1a §3.3), never to the strangers' store. Admission and eviction as ALGORITHMS §6: within the owner's quota, lowest postage first, then oldest. Over the total cap the **fullest** bucket gives up its lowest one, so an owner that fills the mailbox pushes out nobody who has less *(the Stand-in, issue #1, 8106368005; before, the lowest bundle of all buckets went)*; a bundle that is in another bucket too stays there. Bundles are held until acknowledged or until `MAILBOX_HOLD_EPOCHS` epochs after arrival, whichever comes first. Invite-tag bundles held for an owner get a small quota of their own inside the owner's 100 MB (HLD §7.4), with everything else whose slot 0 the mailbox doesn't know (next point).
- **Written: what has changed** *(2026-12-27; the relay store as a whole, also strangers' copies and what `relay.db` keeps of own bundles, §5.3)*. The router keeps a list of the bundles whose rows in `relay.db` are no longer what they should be, and a relay transaction goes through this list only. Before, the driver's question whether there is anything to write (after every step, so four times a second with nothing going on) and each transaction compared everything held with a copy of what was written. The format, what is written and its order are the same.
  - **The mark.** Each held bundle has the copies and the time that its rows say, or that it has no row (6 bytes, in place of two maps over everything). Of a bundle that a mailbox carries on, each of the two copies has its own mark ("What slot 0 doesn't name as the owner's goes on as well", below): the relay's for its one row, the buckets' for the owners' rows. Whoever changes a bundle names it first (`Stores::touch`). At the end of the step only the named ones are compared with their mark: one that differs is on the list, with the rows it has; one that is again as written leaves it.
  - **What follows from that.** A bundle that came and went between two transactions leaves neither a row nor a deletion. A failed transaction puts back the marks and the list as they were, so everything in it is due again. At a start each row read back sets its bundle's mark, and a bundle that has to go again for one read later is on the list as a deletion. A full disk is a row of failed transactions: everything stays due until one is through. A row that the store's own cap refuses counts as written, as before.
  - **An idle step doesn't grow with what is held.** A tick looks for ended bundles only once the first of them ends, which it notes; it then goes through everything, at most once a minute. What the router keeps beside the bundles is cleared only when a bundle has left.
  - *Measured* (release, a shared and loaded machine with 4 cores, median of 41; 20,000 / 200,000 bundles held):

    | | before | after |
    |---|---|---|
    | idle: tick | 0.15 / 3.5 ms | under 1 µs |
    | idle: is there anything to write | 2.2 / 37 ms | under 0.1 µs |
    | one new bundle: ask and list its change | 6.3 / 100 ms | 1 µs |
    | everything new at once | 16 / 199 ms | 20–30 / 290–326 ms |
    | memory for each stranger's bundle, written | 1,246 bytes | 1,136 bytes |
    | the same before its first transaction | 1,125 bytes | 1,199 bytes |

  - (`hp-route` `router/persist_tests.rs`: 16 random runs of 3,000 steps beside the old comparison of everything, with two copies of a bundle that a mailbox carries on, evictions from the fullest bucket and disks that are full for a while; the cases above one by one; and an idle step with 200 and 20,000 bundles.)
- **The mailbox checks the cover before it stores** *(M1b §6.7; orch, 8022243490 point 3)*. Otherwise anybody copies the tags of a bundle that goes by, puts anything behind them and fills the owner's quota for 30 days. The owner's device couldn't even name such a bundle in `MAILBOX_FETCHED`, since it never gets the cover off. The mailbox has the owner's `tag_key` and manifest, so it knows the owner's device and account tags of every day it accepts:
  - **Slot 0 is one of these and the cover fits:** into the bucket, as above.
  - **Slot 0 is one of these and the cover doesn't fit:** never into the bucket. It's a stranger's bundle like any other, taken and carried on as one. So nobody can tell from the answer what the mailbox found.
  - **Slot 0 is another tag:** it can't be checked. That's a request or what a joiner sends under an invite's tag, a reply, a bundle under an old set's later tags (below), and one under a set of the owner's that the mailbox doesn't have yet. *(That last case isn't empty: every rotation makes new mailbox keys, and `MailboxAsk` with the new key and the set itself go to the mailbox as two messages. When the ask comes first, the mailbox lists the new mailbox tags and still has the old `tag_key`.)* They go on as a stranger's too ("What slot 0 doesn't name", below), except those under an old set's later tags. All of these share a small part of the quota, `MAILBOX_UNCHECKED_QUOTA` (1 MiB for each owner, out of its 100 MB; about 1 900 bundles, or some 25 joiners with their requests and manifests), lowest postage first, then oldest. When the mailbox takes a newer set, it looks at this part once more: what fits now moves to the rest of the bucket, and what has a tag it knows now and doesn't fit goes.
  - **At most two bundles with the same content** *(orch, 8022590840 point 1)*. Whoever carries a genuine bundle can put its five tags and its payload into a new header with a postage of its own, as often as they like, and each such copy passes the cover. So of all bundles with the same tags and payload the bucket keeps **the one that expires last and the one with the most postage bits,** often the same one. A new one takes the place of either only if it's better in that one's own respect; with a tie the older one stays. The expiry counts at most up to the mailbox's own bound. What is neither isn't stored, and goes on like a stranger's.
    - *Why both:* a copy that expires in five minutes and has one bit more must not end the genuine one, nor may many copies that each last a little longer. The one with the most postage stays because the bucket gives up the lowest postage first.
    - *Tests:* the genuine one with 30 days, then the five-minute copy with more postage, and in the other order: the owner gets the envelope after an hour. Then a hundred copies, each lasting longer than the one before: the owner still gets it, and the bucket holds two.
    - The key for this is a hash over the five tags and the payload. The first ack of the owner's device clears both, since they have the same slot 4.
  - *The cost:* one derivation and two keyed hashes for each bundle.
  - *After a restart* everything in the buckets counts as unchecked until the duties are set, and is then checked as above.
  - *It sees no more than now:* it is a contact of the owner, so it has the `tag_key`.
- **Bundles under a replaced set** *(orch, 8022243490 point 4)*. The mailbox takes a bundle under the owner's previous `tag_key` only for the epochs up to that set's replacement + `AKS_OLD_LISTEN` + 1, as the owner itself has rows for them (M1b §6.7). It uses the previous set's `tag_key`, which it has anyway (a contact's newest two sets are stored, M1a §8.3), and only for these epochs. *(In place; finished rows were planned, but the set stays stored for the hand-over below, so they would have protected nothing.)* What is under a later day's tag of the old set is of a contact that was away over the rotation. The owner has no row for it, so it could never be opened; its writer builds it again under the new set (M1b §6.7). The mailbox doesn't check such a bundle, so it comes into the small part until it expires. (It has the previous `tag_key`, so it does know the name, and the bundle is not carried on: "What slot 0 doesn't name", below.) Keeping the later tags as well would only be one more thing to steal *(orch, 8022590840 point 4)*.
- **Handover:** when a link to a device of the owner is up (any link: LAN, internet contact link, relayed), the router offers the held bundles whose tags are in that device's interest filter, as for any delivery (ALGORITHMS §3–§4). Over the internet the two are contacts, so the M4 contact race links them. The mailbox **does not** announce `IH_held` for the owner's mailbox tags (V10, Q8): every contact of the owner can compute them and would learn the mailbox device's address from the DHT.
- **The owner's keys change** (step 6d). The router's duty holds the owner's current tag key and the devices of its manifest. When a set or a manifest of an owner with a duty here (serving or released) is taken, the router gets the duties again at once, with a set that waited for that manifest counted too; another contact's set or manifest causes no router step (`hp-node` tests `duty_tests::a_served_owners_new_set_reaches_the_router_and_its_bundles_are_handed_over`, `a_served_owners_new_device_gets_what_its_mailbox_holds`, `a_contact_that_is_not_served_sets_no_duties`). The next rule covers what is held under the owner's previous set.
- **What is held under the owner's previous set** (step 6d; the other end is §5.2 "Held mailbox keys"). The duty also has the tag key of the owner's previous set (`MailboxDuty::prev_tag_keys`), taken from the sets already stored: a contact's newest two are kept (M1a §8.3), so nothing is kept longer than before. It serves only to hand over; nothing new is taken under it.
  - Slot 0 is looked up under the current and the previous tag key. A device's claim (its device tag of the current epoch in the interest filter) counts under the key the bundle was made with **or a newer one**. So a device with the new set collects what came under the old one, and one that missed the rotation, however long offline, collects what came under its set. A device that knows only the old key, such as a contact blocked since, gets nothing made under the new one; what it can claim under the old one it could already compute.
  - *Open, for orch, a design:* with two changes of the tag key within the hold, or a rotation and then a mailbox update (which uses up one of the two stored sets), the older key is gone, and the bundles under it stay in the bucket until they expire. Keeping more of a contact's sets would keep keys longer than M1a §8.3 allows. Proposed instead: before a set is pruned, the mailbox writes to each `relay.db` row of that owner which device slot 0 names (or "the account"), and D′ uses that. It needs no key and no wire change, only a column.
- **A bucket's copy leaves by D′ only** (review of step 6d). Whatever its tags say today (the owner asked again with a new mailbox key, or released the mailbox), it is not sprayed, not handed over by L, F, G or D, and not listed as wanting a sketch. Before, such a copy was treated as any relay's: any contact of the owner that claimed one of its tags on a link, or a neighbour whose reach filter had it, took the last copy out of the owner's bucket.
- **Acks** from any owner device delete the bundle on every mailbox device that holds it (the ack is carried like any ack).
- **Contribution (§7.4):** mailbox duty follows the table: full in the full and hold-only states; "hold what is stored, no transfers" below 20 % battery, in battery saver or when throttled (no handover and no new bundles accepted, but nothing is dropped); suspended means nothing runs. There is no other switch.
- **Built (step 6d, router side).** The relay-store mailbox buckets are keyed by the owner's account id (`MailboxDuty.owner`). A bucket's quota is `min(quota, MAILBOX_QUOTA_PER_OWNER)`, and a lower quota trims the bucket at once (lowest key first, as ALGORITHMS §6). `Router::mailbox_ask` answers `full` only for an owner it does not serve yet, when one more item would pass `MAILBOX_TOTAL_CAP`. An owner it already serves gets the accept. Bundles restored from `relay.db` stay in their owner's bucket before the duties are set, and the duties then trim them. Dropping a duty deletes its bucket. The node registers only `Router::own_listen_tags` at its anchors; `Router::duty_tags` go only into the link interest filter, for the current epoch and the next 3; the accepted tags reach back `MAILBOX_HOLD_EPOCHS` (orch Q-6d-1). The router always gets the whole duty set (orch Q-6d-5): `SetDuties` after every change, and the same set with every `SetSources` (a new own set, made here or received). A released duty stays in it with `MailboxDuty::serving = false`: its tags are neither advertised nor accepted, and what it holds is still handed over until it is forgotten.
- **Owners with the same keys** (review of step 6d; *provisional, for orch*). Every contact of an owner V knows V's mailbox keys, tag key and device ids. A contact A of both V and the mailbox can give V's mailbox key in its own `MailboxAsk`, and put V's tag key and device ids in its own address key set and manifest. The mailbox cannot tell which of the two copied, so it never refuses a duplicate key (A could keep V out that way) and lets neither owner win a tag. Each owner is served as if the other were not:
  - **Accepting.** A bundle matches every serving owner with a mailbox tag in slots 0 to 3, whichever slot (a sender's slots hold tags of up to 3 mailboxes of V, and A can give any of their keys). It is accepted if at least one of these owners' buckets takes it.
  - **Buckets.** It goes into the bucket of **each** of them that takes it, under that owner's own quota and eviction order. So V's bucket holds what it would hold without A: a zero, small or full quota of A refuses nothing for V, and a flood evicts nothing from V's bucket that it would not evict today. V's quota holds as before. The router holds the bundle once and counts it once against the total cap; `relay.db` has one row in each owner's bucket.
  - **Ending.** An eviction, a lower quota, a release and a block take a bundle out of that owner's bucket only. It is deleted when no bucket has it, or at once everywhere on its ack, its expiry or an eviction for the total cap.
  - **Handing over (D′).** To a device of any owner whose bucket has the bundle: the device named in slot 0, or for an account tag each of the owner's devices. D′ never deletes the copy; only the ack does, and its secret comes from opening the bundle, which needs V's session. A's devices can therefore take copies they cannot read, and V's still get theirs.
  - **Account tags** (orch's condition). A bundle for the owner's account goes to each of its devices once. A hand-over is recorded only on a link that is **proven** to be to that device: a bound link (M4 §15.15), where the device showed inside its session that it holds the link's secret. The engine tells the router which contact device each bound link is to (`Input::SetLinkDevices`); nothing of it is logged. The record names the device, not its place in the owner's manifest, which moves when a device is revoked.
    - On any other link the peer only claims the device's tags, as every contact of the owner can. It is offered the bundle once on that link, whatever its summaries say, and nothing is recorded. If it refuses the bundle (`Refused`), it is offered again there, at most 4 times in all. If the link is proven later, what went on it counts as handed over to that device.
    - A device that comes on several unproven links (a LAN link whose exchange was not real or got lost, M4 §15.15) can get a bundle once on each, unless its summary lists it. Repeats cost bytes; a wrong record would lose the bundle for that device.
    - What a link remembers is only of bundles still held, and goes with the link.
    - (`hp-route` tests `a_claim_of_a_devices_tag_does_not_count_as_a_hand_over_to_it` and the four after it; `hp-node` test `duty_tests::a_hand_over_counts_only_on_the_owner_devices_bound_link`.)
  - **Neither fills nor empties** (test `a_copying_contact_neither_fills_nor_empties_the_owners_share`). V's bucket and what V's devices get are the same with and without A: with A's quota at 0, small or full, after A's release, block, quota of nothing or new key, after A's devices collected everything, and after an eviction. *Residual, as before this review:* at the device's **total** cap the lowest bundle of all owners goes, so owners who together fill the cap can evict V's bundles of lower postage (§5.6 says that existing owners keep their quota; *open, for orch*).
  - **What A learns.** A is V's contact, so it knows V's tag key, device ids and mailbox keys, and can compute V's tags of every epoch. Without any duty, a device of A that lists V's device tag in its interest filter on a link with the mailbox gets, by D′, copies of V's bundles for that device and for the account: sealed envelopes, with their number, size class, postage, expiry and time. A's duty with the same keys gives A's devices the same bundles and no others while V's bucket holds them (test `a_copying_contact_gets_no_more_than_by_claiming_the_owners_tags`). It adds two things, neither of them content: bundles that V's quota evicted stay in A's bucket within A's quota, and at a mailbox that does **not** serve V, A's duty collects V's passing bundles for A over the hold, where a claim would show only those the device carries at that moment. A can learn the first kind of thing about V from its own links too; the second is the price of never refusing a duplicate key.
- **An owner with quota 0 matches nothing** (orch's condition). A serving duty whose clamped quota is smaller than one stored bundle (0 most of all) takes no tag: it is not advertised, and a bundle with its mailbox tags is a relay copy like any other, which the device carries on. What its bucket holds is not trimmed; it is kept and handed over, as for a released duty. `MailboxAsk { quota: 0 }` is still answered `accept`: the asker gets what it asked for, a refusal (`full`) would be false, and this software never asks for less than `MAILBOX_QUOTA_PER_OWNER`.
- **What slot 0 doesn't name as the owner's goes on as well** *(orch, 8004985413 point 3; built 2026-12-26)*. A contact A of V can give V's mailbox key, with a real quota, to a mailbox M that does not serve V. V's bundles then went into A's bucket, and what is in a bucket is not carried on: M swallowed them. So:
  - **The rule.** If slot 0 of a bundle is no device tag and no account tag of any owner whose bucket it may go into, under any key that the mailbox has of them, then the buckets take their copy **and** the bundle goes on as a relay's, with the copies it came with, for a relay's 72 h or its header's expiry. If slot 0 names one of these owners, everything is as above: a real bundle of the owner's stays. That holds also for a tag of the previous set of a day after its end, which the mailbox knows as a name and does not check.
  - **Two copies, not one with two roles.** The relay's copy is an ordinary entry of the relay store: admitted, charged, given away (L, F, G, R, D), expired, evicted and written to `relay.db` as at a device that serves nobody. The bucket's copy is *beside* it (`Stores::beside`): in the owners' buckets under their quotas, in the small part for what can't be checked, for D′ alone. It shows nowhere else: not in a summary, an `AckRequest`, a sketch request or `Hello`, and it doesn't make a second arrival a duplicate. An ack ends both, and an ack for it alone is passed on like one for a bundle that is not here. Each has its own row in `relay.db`; bit 1 of the blob's flags marks the bucket's.
  - **What a neighbour can tell.** All that it sees of such a bundle is computed from the state that a device without a duty would have, so M's frames are the same, in number, order and content, but for the interest filter (`hp-route` test `a_neighbour_sees_what_a_device_that_serves_nobody_would_send`: both side by side over five days, with restarts, pauses, a full store, acks, a new set and the end of the duty). Two things are left, and neither says *whom* M serves:
    - *From the filter, as before:* who carries a bundle whose slots 1 to 3 match M's filter while slot 0 doesn't knows that M is a mailbox of somebody (§5.5).
    - *From the filter together with what goes on:* the bundle goes on, so M doesn't know its slot 0; it stays, so M does. It was to be had before for one postage stamp, with a copy of the tags and other bytes behind them, since a cover that doesn't fit is carried on (above). At a mailbox that has V's key from A it says "not V's". At an honest one it says that the owner's new set has not come yet. What came in that time goes on for its 72 h after the set is here, so nothing shows when it came.
  - **The owner whose new set hasn't come yet** loses nothing: its bundles are in its bucket as before, and travel as well. When the set comes, the bucket's copy is looked at again with the rest of the small part.
  - **A gets no more than before:** the same bundles, in the same small part of its quota.
  - A copy *beside* whose other mailbox tag becomes valid at midnight joins the bucket of the owner of that tag, also when the relay's copy is gone.
  - Bundles to a stored tag (requests, replies, what a joiner sends under an invite's tag) carry no mailbox tags today, so none of them gets here. If they get mailbox tags one day, they would go on at an honest mailbox while messages stay, and a neighbour could tell the two apart: that has to be decided together with those tags.
  - If A also copies V's tag key and device ids, slot 0 names A's devices, and the bundle stays. D′ then hands it to V's own devices whenever they meet the mailbox.
  - *Tests:* `hp-route` `tests/carried_on.rs`; `hp-node` `a_bundle_that_came_before_the_owners_set_is_in_the_bucket_and_goes_on_over_a_restart`.
- **Only a bucket's copy is the mailbox's.** A mailbox device's own bundles for an owner it serves, and copies it carried before the duty, are in no bucket. They are sent on like any other bundle, whatever mailbox tags they have.
- **Release:** on `MailboxRelease`, the device stops accepting new bundles for the owner and keeps what it holds until expiry. An owner not seen for `MAILBOX_OWNER_IDLE` (60 d) is released by the mailbox itself (it frees space for others).
- **A duty that the owner no longer counts on** (orch, issue #1, 8005549779, point 4). A lost `MailboxRelease`, or a lost `MailboxAsk` with a new key after a rotation, would leave a duty that nobody ends, or an owner who counts on a mailbox that doesn't serve its key. So the owner's address key sets decide:
  - With each ask it accepts, the mailbox notes the owner's highest set, by its pair `(manifest_version, aks_version)`, that it holds then. A set carries no time, and one sent again is no higher.
  - **A higher set that doesn't name the duty's key** begins the days of `MAILBOX_UNNAMED_FOR` (7 d); more such sets don't begin them anew. A still higher one that names the key ends them. With no higher set nothing begins: an owner that has been away since the answer has not published the key yet. `MAILBOX_OWNER_IDLE` stays for that.
  - **At their end** the mailbox sends `MailboxAnswer { slot, accept: false }` once, by the own device that would run the choice (§5.2), and then releases the duty as for an idle owner. A stop between the two sends it again.
  - A set higher than the one that began the days, naming the key, takes up again a duty that ended this way, with an op for the own other devices, and as for an ask only for a final contact and with room under the total cap. Never one that the owner released, also if the release came after the end. The row of such a duty stays for `MAILBOX_HOLD_EPOCHS` after its end, also with an empty bucket, which a mailbox whose key was never published always has: the owner may have read the `accept` late, and its set may be on its way that long. Nothing is served with the row. Another ask, also the same one again, begins everything anew.
  - **The owner's side** is in §5.2 ("An `accept` that is read late"): an `accept` that it reads 6 days after its ask or later does not count, because the duty may have ended this way by then, and it asks again.
- **Store rules (step 6d, `hp-identity::mailbox_store`; decided where this section was open, confirmed by orch, issue #1, 7799952809):**
  - "At `MAILBOX_TOTAL_CAP`" means the bytes held in every owner bucket (kind 3) reach `min(platform cap, MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT of the free disk)`; the free disk is read at the start and every `MAILBOX_FREE_DISK_EVERY` (1 h). An owner already served is never refused, and a released one asks like a new one.
  - **One cap for the asks and for what is kept** (orch, 8005355588). The driver gives its cap to the router (`Input::SetMailboxCap`): the platform's before anything is read back from `relay.db`, then the one by the free disk, at the start and at each reading. Before, the router held 1 GiB on every platform, whatever the disk had. A cap that has shrunk below what is held drops none of it. The total then does not grow: a new bundle takes the place of the lowest one, or is refused, as at the cap today. **For now the platform's cap is 256 MiB on a phone and 1 GiB on a desktop** (node-local; orch, 8028580938), below `MAILBOX_TOTAL_CAP`: the router keeps every bundle it holds in memory, and 4 GiB of them would take a computer down. The lower cap goes once bundles are read from `relay.db` when they are sent. (`hp-route` test `a_cap_set_later_lets_more_in_and_a_shrunk_one_drops_nothing`, `hp-node` test `the_router_and_the_store_keep_the_total_cap_of_the_driver`.)
  - **Lower until the router needs less memory** *(orch, issue #1, 8105419355, on the Cloud helper's measurements; node-local, 2026-12-27)*. The router keeps every bundle that it holds in memory, about 1.5 KB for each, which counts as 544 bytes here. So until that is less, a phone holds at most 100 MiB for mailbox owners (one full one) and 64 MiB as a relay, and a desktop 300 MiB for owners and the full `RELAY_STORE_DEFAULT` as a relay: at worst about 0.44 and 1.35 GB. After a full disk what it carries as a relay has a lower cap for a time (M1a §2.9); the owners' buckets stay. With the caps from before (256 MiB and 1 GiB for owners, 200 MiB as a relay on both) it was 1.2 and 3.5 GB. The numbers of HLD §17 stay the goal.
  - **`relay.db`'s own total cap** is what its rows take at most for the relay quota and the platform's mailbox cap together (`RelayStore::set_cap`, at the start). It was `RELAY_STORE_DEFAULT` (200 MiB) for everything, the size of the relay quota alone: past it, what the router took for an owner was held in memory only and lost at a restart, and the stored bytes could never reach the cap that `full` goes by. The router keeps the quotas; the store's are the backstop. *Residual:* a bundle in several owners' buckets has a row in each, so copies of that kind can still reach the backstop; then a row is refused, and after a restart the bundle is in the other buckets only.
  - A duty's `accepted_ms` is the accepted ask's `sent_ms`, never later than the mailbox's clock. An ask from a served owner replaces the slot and key only if its `sent_ms` (so bounded) is not older; the same slot and key again is accepted with no new op. The duty row keeps the asked quota, clamped to `MAILBOX_QUOTA_PER_OWNER` (orch Q-6d-2, `mailbox_duty.quota`), and the owner's bucket gets it; a newer ask with another quota changes it. It is not synced: the kind 17 body (82 B) has no room for it, so another own device serving the owner from a synced duty uses `MAILBOX_QUOTA_PER_OWNER` until an ask reaches it. Syncing it would change the kind 17 layout (a wire change).
  - A sighting of the owner moves `last_owner_seen_ms`, and a `MailboxDuty` op carries it to the other own devices at most once per `MAILBOX_SEEN_SYNC_EVERY` (1 day), so none releases the owner as idle. A `MailboxRelease` naming another slot than the held one changes nothing. Neither does one whose `sent_ms` (never later than the mailbox's clock) is not later than the duty's `accepted_ms`: bundles arrive in any order, and a late release must not end the duty of a newer ask. In the same millisecond the ask wins, because a duty kept for nothing costs a little space, while one ended by mistake loses bundles the owner counts on ("Clocks", below). A released duty is deleted, with its bucket, once the bucket holds nothing unexpired; each own device does that by its own bucket.
  - **Clocks.** Both times are the `sent_ms` of the own device that made the object, but never later than their arrival at the mailbox. An equal time ends nothing, and takes the ask. When the owner's device clocks agree with the mailbox's, the order of making decides. When one own device's clock is ahead, its objects count from their arrival (or up to that much too late):
    - *Its ask counts too late.* A release that another own device makes after that ask, but before the ask has arrived, is ignored. The duty goes on, and no contact sends under its key for long, since the owner's set no longer names it; what still comes expires. It does **not** end by `MAILBOX_OWNER_IDLE` while the mailbox sees the owner, since each sighting of the contact moves `last_owner_seen_ms`; it ends at the owner's next release, a block, or 60 days after the owner was last seen. An ask made by another own device in that time is ignored in the same way and gets no answer; the owner counts it as `full` after `MAILBOX_ANSWER_WAIT`.
    - *Its release counts too late.* If it arrives after an ask that another own device made later, but by less than the clock difference, it ends the newer duty. The mailbox keeps what it holds and takes nothing new. The owner still names it in its set and is not told: the daily choice asks no mailbox that is kept. The owner's next ask, at its next rotation at the latest, takes the duty up again; until then its other mailboxes hold the bundles.
    - A clock that is behind only makes its own objects lose to newer ones: an ask or release of it that is older than the duty changes nothing.
    - *Open, for orch:* asking the active mailboxes again with the same key at each daily choice would end the second case within a day (the same slot, key and quota is answered with no new op). It needs no wire change; it costs one object per mailbox device a day.
  - A block of the owner deletes the duty and the owner's bucket at once (test M5), however it gets here: made here, synced (`Block`), or in a restored list (version 1 `restore_blocklist`, version 2 `begin_restore_v2` and `replace_restore_v2`). A device linked by copy starts with no duty.
  - **Removing the contact does the same** (`ContactRemoved`; orch's ruling, 2026-12-23): nothing is kept for somebody who is no contact any more. Its app sees the mailbox as silent and chooses another after `MAILBOX_UNREACHABLE`. A `MailboxDuty` op for a removed owner that arrives later, from an own device that had not heard of the removal, starts no duty. An owner that becomes a contact again is served from its next ask.

### 5.5 What a mailbox learns

The mailbox account is already the owner's contact. Contacts already know the owner's `account_id`, its manifest (so how many devices it has), its address key set (so `tag_key` and **all** its mailbox keys), and, when they link over the internet, its addresses (M4).

| A mailbox learns, in addition | It does not learn |
|---|---|
| That the owner chose it. | Any device's address from the DHT for a mailbox tag (V10: no `IH_held` for those tags). |
| How many bundles arrive for the owner, of what kind (message or symbol), and when; and since it knows `tag_key`, which of the owner's devices each is for. | Who sent them: bundles carry no sender, except in the residual below (Q5). |
| When each owner device collects, and over which link. | Any content: every bundle is sealed per session. |
| The owner's recovery tag for each week it holds a backup (§6.2), so it can link those weeks. | The backup's content (sealed under `backup_key`). |

A **stranger** that carries a bundle sees 5 tags it cannot tell apart (HLD §8.4: mailbox tags look like device tags). A DHT observer sees `IH_held` only for recovery tags (V10), which only the owner can compute, and `IH_tag` for them at the anchors of a mailbox behind a NAT (§6.3).

**Residuals, not removed in M5a:**

- **Who is a mailbox of the owner.** Every contact of the owner holds all of its mailbox keys and can compute the tags. A contact that links to any device can test that device's interest filter for those tags, and so learn that the device is a mailbox of the owner. This holds for the mailbox itself too, about other contacts it meets. HLD §10.3 states the same limit for group tags. V10 removes the DHT path; the link path stays.
- **A sender's own bundle (Q5).** Without care, a sender that hands its own bundle for the owner to a device whose interest filter matches one of the owner's mailbox tags tells that mailbox "this contact writes to the owner", because the bundle arrives first-hand on a link with that contact. The owner allows the handover, with the rules of §5.3 to hide it, none of which adds delay: no own-first position, not early on a busy link, no extra direct copy and expiry jitter. Test M9 measures what a mailbox can still guess; timing defences come with the mixnet. A mailbox that meets the sender alone, again and again, may still learn something over time; the mixnet (milestone M8) is the place to remove that.

### 5.6 Abuse limits

- Per owner: 100 MB, and postage at the normal minimum for anything not from an authenticated contact session. Filling one owner's 100 MB with 22-bit postage costs about 200 000 bundles of minting (about 17 h of a phone's CPU).
- Per device: the total cap; new owners are refused past it (`full`), existing owners keep their quota.
- A blocked account's `MailboxAsk` is ignored, and blocking or removing an owner ends its duty and deletes its bucket (M1a §8.5 is extended). The duty's row and the bucket are in two files: a bucket that a stop between the two left behind goes at the next start, before the router gets the stored bundles (`mailbox_store::drop_ownerless_buckets`).
  - The duty ends in the block's own transaction, and the bucket goes after it, from `relay.db`. An error there changes nothing about the block: it is stored, so it is carried out and the app hears of it. The router's own changes take the bundles out too.
  - The backup kept for it (its `Recovery` bucket, §6.1) goes with the same call, for a block and for a removal, by whatever way it comes: here, by an own device's op, or by a blob or a version 1 copy found in a restore. If the deletion fails, or the app stops before it, the first upkeep after a start, then one a day, deletes what is still kept for an account that is blocked, or that is neither a contact nor served (`mailbox_store::drop_ownerless_backups`). *A duty that ends in any other way (a release, §5.4) leaves the backup until its own hold ends.*
- Per-neighbour token buckets (ALGORITHMS §6) apply to mailbox traffic as to any other.

---

## 6. The account-state backup in the mailboxes

### 6.1 Posting

**When.** The backup is posted in full only when its contents change. A change is a contact added or removed, a block, an unblock, a rotation, a mailbox change, an invite created or revoked, or a setting. There is at most one post per `KEY_ROTATION_BATCH`, so posts are never more frequent than before (the stand-in, 2026-12-12).

An unchanged backup is not posted again. Each week (`week_of`, M4 §15.8), the device sends each mailbox a `MailboxBackupRetag { from_week, to_week, piece_tags }` (content `0x1A`). It moves the stored pieces to the new week's `piece_tag`s, so the tags still change every week, and it renews the hold.
- A mailbox moves its set only if it is exactly that many pieces of `from_week`, from the very post the retag names (below); otherwise it changes nothing. Either way it says what it holds.
- So that such a mailbox (one that lost its store) gets the backup back, the backup is posted in full again once `BACKUP_FULL_REPOST` (28 days) has passed since the last full post.

**How a device knows what to post, and when it need not** (orch, 2026-12-22; `hp-identity::posting`).
- **No "changed" mark.** A device keeps digests of what the last post held and compares them with its contents now, at a start and at the periodic check. That survives a stop at any point and misses no kind of change. The digests cover everything before contacts are left out for the size, in a canonical order, without the post's order, its week, or the contacts' order by activity: a chat alone never causes a post, so a mailbox does not learn when the user is active.
- **Two digests.** What the user decides (the list above) is posted as said there. What moves by itself (a contact's new address key set, devices or name, an invite's work level and prekeys) is posted too, but alone at most once a day; it goes along with any other post. So a restore is at most about a day behind.
- **Another own device's change** waits for that device's post. A full post covers it when it is higher, by its op, than any full post known here when the change was applied; or, when the maker's post arrived before its change, when that post was the highest known then and its counter is above the change's. A lower post does not count: a restore picks the higher one, which may lack the change. A retag covers nothing, since it moves old contents; only a full post's `posted_ms` lies in its own week, so the two can be told apart. A revoked maker's change still waits.
- **Two posts at the same time** then end in one more: neither blob has both changes, the holder of the higher one finds the other's change not covered, and posts again with both.
- **This device's own change** is any difference that neither a post nor another device's change explains. No other device's post covers it. An error here can only post once too often.
- **A device just linked** waits for a post as after another device's change.
- **A post's name** is its device and its `sent_ms`, which is above every `posted_ms` known, so its week is the week of `sent_ms`: at the turn of a week that can be the next one already.
- **A revoked device's last post** is forgotten in the transaction that drops the device.
- **When and by whom** (orch, 2026-12-22; `hp-node::backup_post`). k is a device's rank by `device_id` among the own devices, from 1; an account with one device waits for no rank. Never within one `KEY_ROTATION_BATCH` of the last post:
  - this device's own change: at once;
  - another device's change that no post covers: one `KEY_ROTATION_BATCH` after it was applied here if this device made the highest full post it knows, otherwise k + 1 of them;
  - what moves by itself: a day after the last post, and `BACKUP_FULL_REPOST` after the last one in any case, each k batches later;
  - the weekly retag: k batches after the turn of the week, unless a change of this device's own is about to be posted.
- **Only with a mailbox in reach.** With no active mailbox that can be sent to now, nothing is made and no op goes out. The change stays, and what is posted later is the newest contents.
- **A post that cannot be made** (an error of the store, or contents over the size limit after every contact made room) is tried again at the next check, one `KEY_ROTATION_BATCH` later or at the next change, not at every step: each try reads all contents and takes an op id.
- **One sealed blob per post,** kept (`backup_out`) until a newer post takes its place, also when every active mailbox holds it (orch, 7969634348): one that loses it gets it again. So a stop loses nothing, and every mailbox gets the same blob, a mailbox reached after a turn of the week under the new week's tags. What each mailbox confirmed, and under which name, is kept (`backup_mailbox`), and a retag starts from the week it confirmed.
- **A mailbox that says it holds another set, or none,** does not hold the post, and its confirmation is forgotten.
  - *It refused a retag:* it gets the whole post at once, if this device has the blob. If another own device made the post, this one has no blob: to one that holds another set it can only offer the retag again.
  - *It says "none" to a retag, and another own device made the post* (the stand-in, 8116426101): it lost its store, and would stay without the backup until the next change, up to `BACKUP_FULL_REPOST`. So the device whose retag was refused makes a new full post, at once, by all the rules above (not while a restore searches, not when a newer post is known by then). It's a post like any other: the other mailboxes get it too.
    - *At most one for each mailbox and week.* `backup_none` keeps the week of the last one, over a stop. A mailbox that says "none" to that post as well gets it again only once in the next week; a change of the contents goes to it as always.
    - *Residual:* the other own devices learn of the post by `BackupPosted`, which waits for the first confirmation. If no mailbox at all keeps anything, each own device comes to its own post, so such a mailbox gets up to one a week from each of them.
  - *It refused a post:* the post goes again one `KEY_ROTATION_BATCH` later, on whatever link there is then, not with every new link: a mailbox that is full, or serves this account no more, would else be sent up to 512 KiB on every link.
  - *At most one try for each post and week follows an answer at once,* whatever the answers say, so a mailbox that lies gets the post twice an hour at most.
  - An answer about nothing it was given counts for nothing. Of a mailbox account with several devices, one that has nothing does not undo what another one confirmed for this week.
- **`BackupPosted` is made with the first mailbox's confirmation,** in the same transaction, not when the post is handed over: until then no mailbox may hold it, and the other own devices must not stand down for it. Its counter is taken before the sealing, since the blob holds it. A post that no mailbox confirmed by the turn of the week, or whose contents have changed since, is followed by a new one, also when they changed back.
- *Residual (recorded):* a third device posts without having heard a change, another one hears the change and then that post, and the third goes away before it can post again. The change counts as covered though the blob lacks it, until the next change or the repost after `BACKUP_FULL_REPOST`. Closing it would need a post to say which ops it knew.

**Sealing and order, so the retag is safe** (the stand-in's review of `c8a6a22`, 2026-12-12; *provisional, for orch*). M4 put the week's tag in the associated data, which breaks two ways once pieces move to later weeks: a retagged blob would no longer open, and a mailbox given the new tags could serve an older blob (one from before a block) under every later week's tags. So for version 2:
- **No week in the seal.** The associated data is `NET_RECOVERY_BACKUP ‖ 0x02 ‖ account_id`, the label as the ASCII bytes of `hushpeer/v1/net/recovery-backup`, without a length. The version and the account are bound, so a v2 blob can't pass as v1 or as another account's. The v1 anchor copy keeps M4's tag associated data and is never retagged.
- **The order is inside the seal.** `AccountBackupV2` starts with `seq (8) ‖ seq_device (16) ‖ made_week (4)` (§7.4).
  - `(seq, seq_device)` is the `(counter, device_id)` of the post's own `BackupPosted` sync op. That op takes the next Lamport tick (§4.2), so every own device agrees on the order with no extra counter. Two posts at the same counter are ordered by `device_id`, as sync orders all ops.
  - `made_week` is `week_of` when the blob was made: `floor((unix_days + 3) / 7)`, so weeks begin on Mondays, and the one of 1970-01-01 is week 0.
- **The restorer chooses by order, never by the tag's week** (§6.3 step 1).
  - It starts from the first blob that opens.
  - A later blob with a greater `(seq, seq_device)` replaces it whole, not entry by entry, so removals and unblocks in the newer blob win too. Actions the user takes after the restore stay on top.
  - A blob found under a week earlier than its `made_week` is discarded, because only a mailbox could have moved it there.
- **The restored device posts above the lost one** (orch, 2026-12-22). In the restore's transaction the sync clock moves to `max(seq, now_s)`, and to `now_s` at least when the search ends, found or not. So a later restore picks this device's post, also over a newer blob that this one never found. `now_s` counts at most `SYNC_COUNTER_JUMP − 1` here, so a clock far ahead cannot make ops that another device refuses. For the same reason a restored account's first address key set has version `now_s`, not 1 (M1a A2): contacts of the lost device may hold a set of it already.
- *Residual (recorded):* a mailbox that kept an older blob can serve it, and if it is the only one that answers, the restorer cannot know of a newer one. M4 has the same limit. Five mailboxes and 14 weeks of lookback make it unlikely. A v1 anchor copy from a later week than the chosen blob's `made_week` still adds its blocks (blocks are only added, never removed, by this), so an anchor can undo a rollback of the blocklist.

**What a mailbox carries** (the sealed size is the padded plaintext + 28 B):

| Contacts | One full post | Each week, unchanged |
|---|---|---|
| 100 | 48 KiB (7 pieces) | 65 B |
| 650 | 272 KiB (39 pieces) | 321 B |
| 1 240, the most that fits | 512 KiB (73 pieces) | 593 B |

*(Corrected 2026-12-29; calculated from `encoded_len`, with a name of 12 B and 1.5 devices for each contact. A contact takes 386 B, its name and nickname, and 16 B for each device: 415 B with a name of 5 B, 422 B with 12 B, 430 B with 20 B. So 512 KiB hold about 1 260, 1 240 or 1 215 contacts, and not the 1 300 that stood here.)*

- Most at once: one full post an hour (`KEY_ROTATION_BATCH`), so at most 12 MiB a day at 512 KiB, while the account keeps changing.
- An account whose state changes 3 times a week posts about 13 full copies a month (about 6.5 MiB a month at 512 KiB), against about 17 under the old rule, which posted weekly as well as after each change.
- An unchanged account posts 1 full copy a month and 3 retags, against 4 full copies before.
- *Privacy:* a mailbox learns that the backup changed in a given hour, or did not change that week. The old rule already posted after every change, so it showed the same.

One own device posts the backup:

- to each mailbox, as pieces: the sealed blob is cut into `BackupPiece`s of at most `BACKUP_PIECE_MAX` (7 200 B, what one `BundleReply` can carry), at most `BACKUP_PIECES_MAX` (73), and each is sent as `MailboxBackup { week, piece_tag, piece }` (content `0x19`, one piece per content object) over the session. `piece_tag(week, i) = keyed_hash(derive_key(IDENTITY_BACKUP_PIECE, root_seed), week_be4 ‖ u8(i))[..8]`, a new label, so piece tags never equal the version 1 recovery tag. The mailbox keeps the newest week's pieces per owner in its owner bucket (charged to the 100 MB), each filed under its `piece_tag`, until 90 days after the week ends (`RECOVERY_BACKUP_HOLD`), and announces `IH_held` only for piece 0's tag (V10 unchanged). *Provisional, for orch.*
  *Security:* a piece is a cut of the sealed blob and unreadable alone; only the whole blob is authenticated, so a forged or missing piece makes that week fail the AEAD and the restorer skips it. The mailbox sees up to 37 tags a week instead of 1, but it already links them, because they arrive together from the owner;
- and, if Q3 keeps the fallback, to the anchors as in M4 (the version 1 blob).

**The way to a mailbox** (step 6e; orch's rulings on issue #1, 7938602668, 7945543850 and 7969634348).
- **Over a live bound link only.** A post's pieces and a retag go as `Flow` frames on a direct link that is bound to a device of the mailbox (M4 §15.15), sealed for that device alone. They never become outbox rows, so they need no stamp, and no carrier and no other mailbox ever gets one.
- **A link that drops takes the rest of the post with it.** The post is handed over again on the next link, whole, until the mailbox confirms it.
- **Below everything else.** The link's writer sends these frames only when no other frame waits. The owner seals 4 pieces at a time (node-local), the next 4 when the last have left, so a dropped link costs a few message keys and a newer post does not wait behind an older one.
- **The binding.** The exchange on every link binds a mailbox's links as any contact's (M4 §15.15, addendum "the exchange"; orch, 8028724370, 2026-12-26). Nothing is sent for a mailbox alone, so a link doesn't show that its other end is one. Before, a device offered each internet link to its mailboxes in a stamped message. A mailbox that has given the binding up (M4 §15.15, "A binding that only one end has") reads no post on that link, so the post stays unconfirmed and goes again on the next one.
- **`sent_ms` names the post.** Every piece's content object carries the time the post was made as its `sent_ms`, and a retag carries the time of the post it moves. `(week, post_ms, posting device)` orders the posts at the mailbox.
- **A device whose clock is behind** *(orch, 8023138057)*. A mailbox takes a post up to a week ahead of its clock. After one made by a fast clock, it refuses every later post of the owner's other devices until their clocks get there, and its answer names the time that it holds. So a device that has something newer posts to that mailbox with `max(now, held post_ms + 1)`.
  - Only if the held time, and its week, are at most a week ahead of its own clock: then the mailbox still takes it. Else the post goes again under its own time, an hour later.
  - For that mailbox alone, so that one which lies about the time moves nobody else's. It is the same blob; only the `sent_ms` of its pieces, and their week if the time asks for it, are other ones there. A retag to that mailbox names that time too, and the next post goes above it from the start.
  - The account's own order does not move: the blob keeps its `seq`, and `BackupPosted` names the time the post was made.
  - At once if the held time lies in the future. If it does not, another own device posted at about the same time, and its `BackupPosted` is probably on its way: this device waits one `KEY_ROTATION_BATCH`, and then posts above it only if it has not heard of it.
  - *Residual (recorded):* only the device that made the post knows the name it has at such a mailbox. When another own device makes the weekly retag, that mailbox refuses it, and the pieces stay under the older week's tags until the maker's next retag or anybody's next post. A restore looks back `RECOVERY_LOOKBACK_WEEKS` weeks, so it still finds them.
  - *Open, for the restore's search (§6.3 step 1):* a post whose time lies in the next week has the next week's tags, so until the week turns a search of this week and the ones before does not find it. The search should also look one week ahead, which is as far as a mailbox takes a post.

**The mailbox's side.**
- It puts a post together in memory, one per link, dropped with its link, at most 8 at once (node-local). Every piece's index, count and size are checked before it is kept.
  - **No owner takes the places of the others** *(orch, 8023138057)*. At most 2 of the 8 are one owner's: its newest post takes the place of its oldest. And when all 8 are taken, one that had no new piece for 60 s gives its place up, the one that has been quiet for the longest (both numbers node-local). What gives its place up is no longer kept, but counted on and answered like any refused post. Before, one owner with 8 links and a piece on each kept everybody else's backups out for as long as the links stayed.
  - A piece counts from any link that it comes on in the session, not only from one that is bound here already: the owner can know that a link is bound before the mailbox does. With the exchange each end's value goes ahead of the pieces, but a frame can be lost or come late, and after a first contact the answer is a message with postage, which the pieces overtake.
- A whole post takes the place of the held one, in one step, if it is greater in the order above and fits the quota. What a mailbox holds is never a mixture of two posts.
- It refuses a post of an account it does not serve, one that is not greater, one whose week or time is more than a week ahead of its own clock (a device whose clock runs fast must not shut out the owner's others), one whose hold is over, one that does not fit, and one that comes while 8 others are being put together.
- A retag moves the held set only if `post_ms`, the week and the number of pieces are those of the set. The posting device is not compared, since another own device may retag. An older set moved to a newer week would otherwise shut out a newer post that comes late.
- **It answers every whole post and every retag, a refused one too,** with `MailboxBackupHeld { week, post_ms, count }` (content `0x1C`): the set it holds now, all zero for none. The answer goes to the posting device, on the link the post came on; as a message if that link is not bound at the mailbox. The owner takes one only from an active own mailbox. Without an answer to a refused post, the owner would send it again on every link.
- Backup pieces and retags that come any other way than on a live link are dropped.

*Security:* the mailbox learns nothing that the pieces did not show it. A lying mailbox can say that it holds a set it dropped; it could always drop one silently.
*A mailbox that is met only on a LAN* gets the backup too since the exchange binds LAN links (2026-12-26; *provisional, for orch*). Until then it got none, which was recorded here as a residual.

The device that posts is the one that made the change; the weekly post is made by the device with the lowest `device_id` that is online that week (the `BackupPosted` sync op stops the others).

### 6.2 Backup version 2

`AccountBackupV2` (§7.4), sealed as `nonce ‖ ChaCha20-Poly1305(backup_key, nonce, NET_RECOVERY_BACKUP ‖ 0x02 ‖ account_id, ·)` (§6.1: no week in the associated data), at most `BACKUP_V2_MAX` = 512 KiB before sealing (the padded plaintext; sealed, it is at most 512 KiB + 28 B). A backed-up contact carries its newest address key set (318 B, with Q9's `beacon_pub`), so a contact is about 415 to 430 B. 512 KiB then holds about 1 215 to 1 260 contacts (§6.1); HLD §5.5's 150 B per contact would have given 3 500. The size is the owner's, 2026-12-12: "double", from 256 KiB:

- version `0x02`;
- the post's order and week: `seq`, `seq_device`, `made_week` (§6.1);
- the own address key set (current);
- per contact: `account_id`, display name, nickname, verified flag, its newest address key set, its device ids (16 B each) and its `reintro_secret` (32 B, §6.3);
- the blocklist;
- the own mailbox assignments (slot, contact, key);
- reusable invite seeds with their options and labels (the format takes any state; a device puts in the open ones only);
- settings;
- the `manifest_floor` (the newest own manifest version, M1a §0.4, C5).

If the contacts do not fit, the newest-active contacts are kept and the blob says how many were left out. A contact is as active as the last message in its chat that the user sees (a text, a reply, a text with a preview, or an edit shown in place of a message that is not here), or else as recent as its adding. What a device sends to every contact by itself, like a new address key set, does not count: it would put all of them level *(corrected 2026-12-29)*. No messages, no sessions, no device keys, no `root_seed`.

**Padding.** Before sealing, the blob is padded with zero bytes to the next multiple of `BACKUP_V2_STEP` (16 KiB). A mailbox then sees the contact count only to within about 40 contacts (16 KiB at about 400 B each), not exactly, week after week.

### 6.3 Restoring

After `RestoreAccount` (M4 §15.8), the new device looks for 14 weeks of recovery tags (`RECOVERY_LOOKBACK_WEEKS`) as in M4: `FetchBundle` on its anchor links and on links whose peer showed a valid relay hello, `IH_tag` and `IH_held` lookups, for up to `RESTORE_SEARCH_MS`. A mailbox that strangers can reach (a relay) announces `IH_held` for piece 0's tag, a mailbox behind a NAT is found through its anchors (below); and every mailbox serves each piece it holds like an anchor serves a cached bundle, to whoever names its tag; the restorer reads `count` from piece 0 and fetches pieces 1 to `count − 1` by their tags from the same holder, joins them and opens the blob. Among version 2 blobs the greatest `(seq, seq_device)` wins, whatever week's tags it was found under (§6.1). A version 2 blob wins over any version 1 blob; a version 1 blob from a later week than the chosen blob's `made_week` only adds its blocks.

**The lookups.** 14 weeks have 28 tags and 56 infohashes. They are looked up side by side, 12 at once, the newest week first and in it piece 0 before the version 1 copy, and a holder is dialed as soon as it is found (M4 §6.1). One after another they took about 4 min on a DHT with the real one's times.

**What the search asks of whom** (`hp-node::backup_restore`; its numbers are node-local). A piece alone proves nothing, only the whole blob is authenticated, so a holder may lie:
- At most 4 sets are collected at once, one per holder and 2 of the same post, and at most 32 first pieces wait. That bounds the memory.
- At most 128 of the largest blobs (67 MB) are taken in one search. This is given out in ten shares, one at the start and one after each tenth of `RESTORE_SEARCH_MS`; what a share leaves goes to the next. Whoever burns it burns the present share only, and an honest holder that comes on later has its turn at the next.
- The next place goes to the holder that lied least, then to the one that had the fewest places, then to the first that came.
- A piece that is not there, from a holder that gave the set's first one, is a lie. The holder then waits 5 s, twice as long each time, at most 320 s. It is never shut out: an honest mailbox seems to lie when a newer post takes the place of the one being fetched.
- A set that does not open, or has a piece that does not fit, is no lie: an honest mailbox gives what another of its owners filed (below). That set (the hash of its first piece) waits 5 s at this holder, twice as long each time, at most 320 s. The holder's other sets wait 5 s, and twice as long after every fourth. Such sets count as places the holder had.
- Slowness is no lie. A late set keeps its place until another holder needs it, and has more time at each further try.
- **Several sets under one tag** (issue #1, 8129350510). Every mailbox of an account knows its piece tags, and a mailbox does not check whose tags an owner files under. So a bad mailbox M that is also an owner at an honest one, B, can file a set of its own there under the account's tags. B must not show that one only:
  - **B gives the owners turns, on each link for itself.** At every question for a first piece it is the next owner's turn. A further piece comes from the set whose first piece was asked for last on that link, and if that one has no such piece (or has given it already), from the one before. The turns go down the owners' bucket numbers, so an owner that leaves and comes again does not jump ahead. They are in memory only, at most 28 tags a link, and go with the link (`engine/serving.rs`, `Turns`).
  - **What a client cached at B as its anchor under the same tag** (`CacheBundle`: any client, any tag) has turns with the held set in the same way, and the further pieces come from where the first did (`hp-net::node::recovery`). Otherwise M would not even have to be an owner there; and the other way round an owner could hide an invite.
  - **The restorer asks no first piece between the pieces of a set:** the rounds leave out a holder's first pieces while a set is fetched from it, or is the next to be. When a set is done, opened or not, or a first piece is of no use, the restorer asks the same holder for the first piece again, until it gets one that it has not tried, or all have had their turn (at most 64 questions). A set that waited while its holder gave another first piece is asked for again before it is fetched.
  - So `k` sets of others cost `k` tries: 1 min of waiting for 8, 2 min 20 s for 12, 5 min for 16, and their traffic. From about 20 on they outlast the search. An old blob of the account that M files again costs a try too, and does not hide the newest.
  - *The memory of what did not open is per holder, never for all.* The hash is the first piece's only, and M holds the true one: it could give that with a forged rest, and the restorer would refuse the true set everywhere.
  - *What it shows:* whoever knows a tag and asks for it again and again on one link learns how many sets lie under it there, not whose. Only the account's own devices and mailboxes know the tags, or whoever these told, and there is more than one set only if one of them filed it. The DHT sees one `IH_held` as before.
- *Residual:* a holder is a link. Somebody who knows the tags (a mailbox does) and comes back on new links again and again starts anew each time, and can keep an honest holder waiting.

**A mailbox behind a NAT is found through its own anchor** (orch, issue #1, 8196938879; `hp-net` `node/passing.rs`). It must not announce itself: its address would be in the DHT (V10), and strangers can't reach it there. But it has anchors, relays that speak for its other tags already.
1. **The mailbox B registers the tag of piece 0 of each backup it holds at its anchors,** with a plain `Register` (M4 §6.1). They announce it as every client's tag, and can't tell it from one. A relay registers none, since it announces them itself.
   - *Apart from B's own tags.* They aren't among the tags B listens for, so they are neither in its interest filter nor among those it asks holders for. A tag that is B's own as well, because an owner filed under it, stays B's own: it is registered as such, and isn't given up with the backup.
   - *Room.* B's own tags come first. The backups' have what is left of `ANCHOR_CLIENT_TAGS_MAX` (64) beside them, the pieces of B's manifest object and a few to spare: about 25 to 40. If B has more, each of its anchors has others of them.
2. **The restored device R finds the anchor** by `IH_tag`, as it finds any holder, checks its relay hello and asks it with `FetchBundle`. For the further pieces it says that they are such: `FetchPiece { first, tag }`, with the tag under which this holder gave the first one. A holder that has them itself answers as before.
3. **The anchor passes the question on** if a linked client registered the tag: `AskClient { ask, tag }`, and B's `ClientReply { ask, tag, bundle }` goes back to R as a `BundleReply`. A `FetchPiece` goes to the client that gave `first` on that link, since nobody registers the tags of pieces 1 to n.
   - *Why R names the first tag.* If the anchor passed on whatever comes next on the link, B would hear what else R asks this relay for. After the restore that is the pieces of its contacts' manifest objects, whose tags B can work out for the contacts that it has too: it would learn whom both know.
   - *`ask` is R's number at B,* drawn at random, and all that B learns of R. B gives its owners' sets in turn to each asker (above, *Several sets under one tag*), and everybody who comes by one anchor comes on one link. Without the number they would take each other's turns. A bad mailbox that is an owner at B could file forged pieces under the account's further tags, come by the same anchor again and again, and have them mixed into R's set each time.
   - *Several clients with one tag* take turns on each link, first piece by first piece, the one that registered first first, and with them what the anchor itself has under the tag (a cached bundle, a held backup). Any client may register any tag, so nobody can hide another. Whoever has nothing, or is gone, is followed by the next; so is one that doesn't answer for 10 s.
   - *An invite's tag* (`REG_RESERVED_INVITE_TAG`) is never passed on: its bundle is at the anchor or nowhere.
   - *B answers `AskClient` with pieces of the backups it holds,* and with nothing else it has. It answers whoever asks, as it does for a `FetchBundle`: a tag names the piece, and that is all it takes.
   - *A question can be lost with a link of B's.* The anchor sends it again over the link that took its place, and when R asks again after 4 s or more.
4. **Bounds** (implementation constants). At most 4 links have a place at one client; one that others wait for keeps it for a minute at most.
   - ***Only an answer with something in it gives a place*** (orch, 8201444963). A client's own tags are registered at the anchor as well, and its contacts know them. Whoever asks for those hears "nothing" and keeps nobody out, however many links ask and how fast. It isn't enough to take the place back after the "nothing": five links that ask again at once always have a question on its way. Without a place a link has at most 4 questions open at a client.
   - A "nothing" doesn't take an earned place away. Otherwise a co-mailbox could hand the 4 places round among many links of its own, and B, which remembers the turns of 64 askers on a link, would forget R's: R would be given pieces of two sets.
   - What a link was promised by a client counts as an answer that waits for it (M4 §5), so at most 64 pieces are under way for it. The anchor keeps none of them. A question that finds no place gets no answer and is asked again, since a "nothing" would send R away.
- **What each learns.**
  - R and the DHT: that a relay speaks for somebody who has the backup, as before for a relay that has it. Not who, and no address.
  - *The anchor: that its client B holds a backup,* once somebody asks for it, and the size of it. It sees B's address anyway, and it sees R's. It can't tell whose backup it is, nor open it.
  - B: that somebody looks for that backup now, as a mailbox that is asked itself.
  - A stranger that names tags at random hears "nothing" at once, the same whether clients are there or not, and no client hears of it. Whoever knows a tag that a client registered for itself, such as a contact, can tell by the time an answer takes that the client is linked here; `IH_tag` says so already.
- *Its cost:* the tags of the backups count among an anchor's 2,000 (`LISTEN_TAGS_MAX`), 3 to 5 more for a client with as many owners.
- *Residuals.* A co-mailbox knows the tags, and with them it can
  - register them at the same anchor, on many links, and give a first piece and nothing after it: each of these costs R a lie of that anchor, 5 s and twice as long each time, so 7 of them outlast the search there. B's other anchors and the other mailboxes are not affected, unless it does it there too;
  - ask B by its anchor again and again, and use up its connection and data, as it can on a link of its own;
  - register one as an invite's at an anchor before B does (M4 §6.1), and keep B's registration out there.
  Whoever knows a tag that B registered for itself, such as a contact, can have up to 4 small questions a link at B at once by its anchor, each answered with "nothing".
  An anchor can say that nobody has anything. R then has B's other anchors, and the other mailboxes'.

From a version 2 blob the device restores the blocklist (as M4), its own address key set and mailbox assignments (it keeps listening on the old tags, so contacts' new messages reach it), the contact list, invites and settings, and raises its manifest version above `manifest_floor`.

**Contacts after a restore: the target.** The owner, 2026-12-12: at most **10 minutes from the end of the phrase entry until every contact in the backup can message the restored device R, and R can message it**. That holds for a full backup ("about 1 300 contacts", 1.5 devices each; about 1 250 fit, §6.1), on the S24 and on the 2018 farm chips (M4c A6). Further rules:
- The 22-bit postage stays.
- Nothing adds a delay.
- Nothing lowers security or privacy.
- Paths are chosen by ALGORITHMS §15 and §9.

The design takes the stand-in's **account beacon**, which has contacts pull and needs no stamp for each contact. It adds a **push in the background** for an old device that is still running. *The owner approved the beacon on 2026-12-12 (Q9). Orch confirmed its layouts and its other constants on 2026-12-16.*

From the backup, R has:
- its own address key set, with `beacon_seed`;
- every contact's address key set, with `beacon_pub`;
- every contact's device ids;
- every contact's `reintro_secret`.

R does not have the contacts' manifests or prekey records, and contacts do not know R's new device.

**The account beacon.** Every account keeps one pointer to its current devices. Only holders of its address key set can find or read the pointer.

- **The key.** `BK` is the Ed25519 key whose seed is `derive_key(IDENTITY_BEACON, beacon_seed)`.
  - `beacon_seed` is 32 random bytes, drawn with each new address key set version.
  - It goes to own devices only (`AksUpdate`, the link transfer) and into the backup (§7.4). Contacts receive `beacon_pub` in the address key set.
  - `BK` is not the AIK, which HLD §5.1 keeps for adding and revoking devices. `BK` can only publish a pointer.
  - It is held in the device slot, so a running device republishes it with no user authentication.
- **The item.** One BEP-44 mutable item per account per 6 h epoch, blinded as presence is (HLD §7.2): `pk = h · BK_pub`, with `h = H(IDENTITY_BEACON_BLIND ‖ addr_key ‖ BK_pub ‖ epoch)`.
  - Its value is `AccountBeacon` (§7.4), padded to `BEACON_VALUE_LEN` (512 B). It is sealed with XChaCha20-Poly1305 under `derive_key(IDENTITY_BEACON_SEAL, addr_key ‖ epoch_be8)`, with a fresh random 24 B nonce on each publication.
  - It holds the manifest version and an `ObjectRef` (the object key, the object's hash and its piece count), plus up to 3 anchors.
  - Any running own device republishes it as it republishes presence. A DHT put needs no postage.
- **The manifest object** (`ManifestObject`, §7.4). It holds the current manifest and one signed prekey record per device.
  - It is sealed under a random 32 B `object_key`, new on every change, and cut into pieces of at most `BACKUP_PIECE_MAX`.
  - Each piece is cached at each own device's anchors with `CacheBundle`, under `object_tag(i) = keyed_hash(derive_key(IDENTITY_MANIFEST_OBJECT, object_key), u8(i))[..8]`.
  - The anchors hold it for `RESTORE_BEACON_HOLD`, renewed while the account is in use, and within `ANCHOR_HOLD_QUOTA`. An 8-device object with the longest manifest is 86 663 B in 13 pieces.
  - It costs no postage: an anchor holds for its registered client, as M4 parks the backup.
  - Every own device also serves it on any link (`FetchBundle` by tag); one that is a relay only to those who know it ("As built" below, *A relay*).
  - A new object is made when the manifest changes or a prekey record rotates.

**The restore, step by step** (R; ALGORITHMS §15 plans each step's path):

1. **Start at once.** R uses the first backup blob that opens and does not wait out `RESTORE_SEARCH_MS` (10 min). A blob found later with a greater `(seq, seq_device)` replaces it whole (§6.1); R's own changes since the restore stay on top (orch, 2026-12-22; `hp-identity::restore`):
   - **Three states are compared:** the *base* (the blob the restore stands on), the store now, and the newer blob. What the user changed since the base wins: a block or unblock, a contact added or removed, a nickname, the verified flag, a reusable invite made, revoked or relabelled, a setting. Everything else follows the newer blob, so what it no longer holds goes. If in doubt whether the user blocked an account, the block stays. A contact the user made since the restore does not undo a block that a blob brings: the app could not show that the account was blocked, so making it decided nothing. The contact goes, the app names it, and only an unblock by the user stands against the blob.
   - **With no base:** a user who acts before the first blob arrives (an invite accepted, a block) keeps all of it, and that blob goes in by the same rules.
   - **The next base** is the newer blob with the user's decisions taken out, so that they still show when a third blob comes, even one that agreed with them in between.
   - **Keys.** Every replacement makes a new own set above every set held. The blob's set is listened on for `RESTORE_BEACON_HOLD`, this device's last one as after a rotation. The mailboxes are the blob's, with new keys, but never an account that is blocked or gone; a mailbox that the newer blob dropped is released (§5.2). Of a contact's address key sets the highest stays the current one.
   - **The manifest** changes only when the blob's `manifest_floor` is not below the current version. Only then is the AIK needed. If the user does not unlock it, nothing changes, and the blob waits in `restore_state` for the next unlock.
   - **What goes with an account.** An account that a blob or a version 1 copy blocks loses all it had here, as at an own device's block (M1a §8.5): sessions, requests, a join under way (§2.5), the duty. A contact that a blob no longer holds goes as at a removal: a join under way with it keeps its session.
   - **A version 1 copy** does not end the search. Its blocks go in only if it is from a later week than the chosen blob, and never one the user undid. They are kept apart (`restore_state.v1_blocks`), so that a version 2 blob from the same or a later week takes out those it does not hold, unless the user made them.
   - **R posts no backup until the search ends.** It would overwrite one it has not found yet.
     - **R links no device until then either** (`ErrorKind::Restoring`; the app says that it still looks for the backup). The new device would know nothing of the search, and could post over what R has not found yet.
     - So the search ends in every case: at its deadline, with nothing found too, and without the account's keys. The deadline is never further away than `RESTORE_SEARCH_MS`, whatever the clock did. Only a blob that waits for an unlock keeps it longer: `LinkDevice`, `ShowPhrase` and a start ask for the unlock, and a blob that does not go in although it was given is dropped.
   - **Nothing is written where it is heard.** What a holder answers is kept in memory, and the next tick applies it. No tick runs so far while a commit waits (M3 §5.2), and what the storage refuses is tried again.
   - **The app** hears `RestoreApplied { contacts, left_out, newer }`, `RestoreRemoved` for each contact that went, `BackupRestored { blocked }` as in M4, `RestoreWaitsForUnlock`, and `RestoreSearchEnded { found }`.
   - The search, its base and a waiting blob are in the store (`restore_state`, §7.7), so a restart does not end it. The row is written with the restored account and deleted in the transaction that ends the search.
2. **New device.** R makes its device keys, its manifest and its prekey record. The manifest's version is above `manifest_floor`, and it carries one AIK triple signature: 0.15 s on the S24, about 0.8 s on a 2018 A53.
3. **New address key set.** R rotates at once to version v + 1 (V4, §3.2), with a new `beacon_seed`, and sends v + 1 in each session as it forms. For `RESTORE_BEACON_HOLD` it also:
   - keeps listening on version v's tags, registered at its anchors;
   - keeps publishing the beacon under v, with v's `beacon_seed`.
   This lets contacts that hold only v find R and write to it. R publishes **no presence under v**, so a holder of v does not learn R's address.
   - **As built (2026-12-29; orch).** When the set is made, no contact's manifest is here, so no device is known that it could be due to.
     - *The debt.* The restore's own transaction marks the set as due to every contact without a manifest: an `identity_due` row (§4.5) whose device is all zeros. The transaction that stores the contact's first manifest puts one row for each of its devices in its place. So it outlasts a stop, the end of the push and a manifest that comes late.
     - *When it goes:* in the first session with that device, whoever begins it. It is the set that stands then, so of several made meanwhile the newest goes, once.
     - *The same for whatever else goes to every contact* while one has no device here: a new own manifest and prekey record (a device linked or revoked meanwhile), and the `MailboxAsk`s to the backup's mailboxes. Without the ask a mailbox would go on under the lost device's key, and it would count as active, so nobody would ask it again. The manifest and records that the restore itself makes are not due: no session comes about without them.
     - *A `MailboxRelease` leaves no mark.* The new set does not name that mailbox, which ends its duty (§5.4).
     - *The backup's mailboxes keep their places* (orch, 2026-12-29): they count as heard from at the restore, and `MAILBOX_UNREACHABLE` (72 h) runs from there; the next choice is a day off. That is the normal rule and no more: one that stays silent goes at the first choice after that. Without it a new device, which has heard from nobody, would release them all at its first choice (§5.2), within the first minute.
4. **Publish.** R caches its manifest object and publishes its beacon under v and v + 1. From now on, a contact that looks finds R.
5. **Pull.** R reads every contact's beacon, `REINTRO_PARALLEL` (32) at a time, fetches its manifest object, checks it (below), and stores the manifest and prekey records.
   - It goes in backup order, most active first (§7.4).
   - On a metered link (ALGORITHMS §8), it pulls only the `REINTRO_PARALLEL` most active contacts. It pulls each of the others when its chat is opened, when it writes, or once the link is unmetered.
   - R can now message every contact, online or not. Its first message to a device sets up an M1b session from the stored prekey record.
     *As built (2026-12-29):* what the user writes to a device that has no session makes one at once, by the session rule (§2.5 step 6). What R sends by itself does not, or it would set up every contact.
     *Not with somebody met just now* (orch, 2026-12-29). The other devices of a new contact learn of this account from the one that made the contact, some seconds later. Until then they refuse a setup (`UnknownInitiator`), and what is sealed in that session waits for the setup's next copy, 10 min. They set a session up themselves as soon as they know (§2.5 step 6). So for `SETUP_RESEND` (10 min) after a contact was made here by an invite, either way, what the user writes waits in `forward_out` for their session. If none has come by then, this device sets it up. This holds for the devices that the contact had when the two met. One that it got later, a linked or a restored one, took this account over with the rest, so it gets its session at once.
   - **A contact whose beacon is not found is read again until its manifest is here** (orch, 2026-12-30). A lookup on the DHT finds nothing now and then although the item is there: 3 of 40 on one PC on one day (`docs/spikes/dht-punch.md`), a rough number. And a contact may only just be publishing it: when all relays start again at once, its beacon came up to 28 s after the restored device had looked (M6's relay case, traced). Read once, such a contact stayed without keys until somebody wrote, and nothing said so.
     - *While the pull goes on,* for 10 min from its begin (`RESTORE_SEARCH_MS`, as the search for the backup): at the end of the queue, the first time at the earliest 10 s after its read has ended, then 30 s after each. Sooner, most likely the same nodes would be asked. The `REINTRO_PARALLEL` most active keep their turn ahead of the others, also of those not read yet (otherwise a missed one of them waits for the whole first round, longer than its 2 min).
     - *After that* 5 min after its last read, then 15 min, 1 h, 2 h, 4 h and 8 h, and then once a day, as long as no manifest of it is here (orch, 2026-12-30). These reads are only the second net: a contact that is off gets the notice and comes by itself.
     - *A start* goes on with it: 1 h after the last read and more and more rarely from there, so that an app that starts often doesn't begin with 5 min each time; or 30 s if the pull itself was not through.
     - *On a metered link* only the `REINTRO_PARALLEL` most active, and each other one whose chat is opened.
     - *The notices don't wait for it* (step 6): the pull counts as over once each contact was read. A contact that is not found because it is off needs the notice.
     - *Its cost:* in the end two lookups a day for each contact without a manifest, and at most two an hour if the app starts often. How much data and battery one takes wasn't measured.
     - *A new internet node* (another network, for instance) begins the reads that were under way anew. Before, their contacts were lost to the pull until the next start.
   - **What the user writes to a contact without a manifest here has it read at once** (orch, 2026-12-30), whatever its last read was, before all others and on a metered link too; then again after 10 s, 30 s, 2 min, 5 min, 15 min, 1 h, 2 h, 4 h and 8 h, and then once a day, while the message waits, over a restart too. Before, such a message had nobody read: it has no row in the outbox while no device of the contact is known, so cases (b) and (c) below never saw it. It lay there until the contact wrote, and nothing said so. For what the user writes, `BEACON_ACK_WAIT` holds only once a device of the contact is known.
   - **What a read brings is used at once** (orch, 2026-12-30). The first answer of a lookup comes after about 0.25 s, its end after 2.5 to 3 s in the median, and a read has two. So an object that is here and checked is applied while its read's lookups go on, and the read makes room for the next contact.
     - It isn't the last word: a beacon with a higher manifest version that the lookups still bring is fetched, and its manifest replaces the first by the rule for any newer manifest (M1a §5.3).
     - At most 64 reads go on at once, 32 of them without their object yet (*provisional, for orch:* each lookup asks dozens of nodes, and what a home router bears of that wasn't measured).
     - The own beacon is still read to the end before it is published: its number has to be above the highest there.
   - A contact that is not found is also pulled when it writes, and gets the push below.
   - **A device that is behind blames nobody for it** (2026-12-30): the waits for a holder (10 s), for a lookup (20 s), for the backup's pieces (above) and for the push's steps end by the time up to which this device has taken in what came, not by the clock. On the slowest phone an answer lay up to 15 s in the queue, and its holder was given up although it had answered.
     - At most 60 s behind the clock (`HEARD_MAX_MS`). A device further behind than that blames others again, as before, a minute later. A contact lost so is read again (above).
   - **Each manifest that arrives costs the same, however many contacts there are** (2026-12-30): the engine looks again at the contact whose manifest or prekey record came, not at all of them. With 1 250 contacts the look at all took 272 ms on a PC, for each of them, and 57 to 85 % of the engine's work during the pull.
     *As built (2026-12-29; orch):* its setup is held (§2.5) although no manifest of it is here, and the beacon is read by case (d) below. Before, it was refused with `UnknownInitiator`: the session layer knew a contact by its devices only.
     - Only for a final contact that is not blocked. Any other unknown name is refused as before, and nobody hears a difference.
     - Nothing in it is proven: any contact can claim to be another one. So a claim takes one of the places of §2.5, with their bounds, and pushes out nothing that is held. Once the manifest is here a false claim fails its check and goes, and the contact's own setup opens when it is sent again, whichever came first.
     - A setup that found no place is a reason to read the beacon too. Otherwise a false claim in the name of the contact's own device, made while its beacon could not be found, would keep the contact out: its setup would find the place taken, and nothing would look again.
     - However many claims come, they have a contact's beacon read once in `BEACON_ACK_WAIT`, and they put off none of the repeated reads above.
   - **As built** (steps 2, 4 and 5; `hp-node::engine::beacon`, `hp-identity::beacon_store`, `hp-net::node::beacon`; what the text above leaves open is *provisional, for orch*):
     - *Order.* The anchors get the object's pieces before a beacon names it, and nothing is published before there is an anchor. *A relay* takes anchors for its own object, as it does for a reusable invite (M4 §6.2; orch, 2026-12-29), so its beacon names other relays and never its own address. All relays are in the swarm, so a reader of the beacon could ask each of them for the object, and one that has it and is not named would be the account's own device. So a relay gives its own object only on the link of a contact's or an own device (by the node key that the device published, or by the binding it proved in the session; a tag that somebody claims is none), and on a link where it has made an `Offer` (step 6). Anybody else gets the answer for a tag that nobody ever used, for each piece, and the tag is not even looked at. The relay announces none of these tags, and neither its interest filter nor its served tags have them. The same object posted here by a client (another own device has this relay for its anchor, and its beacon says so) is served and announced as any other. A relay is never its own anchor. When it has neither an object nor a reusable invite any more, it looks for no new anchors, and the links to those it has stay until they go down, as after its last reusable invite. The pieces of the object before it stay for 10 minutes more, for whoever read the older item.
     - *One object for each change.* `beacon_object` (§7.7) keeps the object over a stop. It is made anew only when the manifest or an own prekey record changes, and not while an own device's record is missing here.
     - *Several own devices* each make an object of the same contents, under their own random keys. All take the one with the lower hash as soon as they read it, so a contact fetches one object, not one for each device.
     - *`seq`* is the higher of the time in seconds and the highest number found + 1.
     - *The backup's set v* is published under until `RESTORE_BEACON_HOLD` is over or the next rotation, whichever is first (`beacon_old`). A set is rotated so that somebody who holds it finds this account no more.
     - *A read* takes the set that stands and two epochs, this one and the one before: a device that was on until an hour ago may not have published in this one. The first item that opens is enough to begin the fetch. A piece is asked of up to two holders at once, of links to that account first and then of the anchors the beacon names; a holder that does not answer within 10 s is passed over.
     - *What comes* is applied as a received manifest and received prekey records (M1a §5.3, §5.4), in the main commit's order (`identity_pending`). What the user wrote to a contact without a known device goes out after that.
     - *A stop during the pull:* contacts that have no manifest and were never read (`beacon_read`) are pulled at the next start, and those that were not found are read again as above.
6. **Push in the background.** This is for an old device that is still running with its account slot locked (§3.3, first bullet). Contacts' races to it still succeed, so they would never look at the beacon. The push is not on the 10-minute path.
   - It runs the live handshake below with every contact device it can reach.
   - It sends one `ReintroNotice` to each contact that has a device it did not reach.
   - **As built** (`hp-node::engine::push`; orch confirmed the choices on 2026-12-28):
     - *Internet links only.* R says hello on a link whose node key is the one that the contact's own device has published, and on no other. On a LAN a device is known by its tag alone, and every contact of that device can claim it: a hello there would tell the claimer whom R knows. C looks at nothing of this channel on a LAN link either. A contact in the same network gets the notice, which goes over the LAN too. On a relayed link (tier 5) the engine does not know whose it is, so the notice serves there as well.
     - *No link has to be bound for it,* and none gets bound by it.
     - *Reached* is a device that gave a valid answer, or that has a session with R which it began or has spoken in: a contact that found R by the beacon and wrote needs no push.
     - *When a race ends:* 15 s after R knows the contact's manifest and has an anchor, as in case (a) below, or when its handshake is over. A contact whose beacon was not found has no race.
     - *When a notice goes:* once the pull is over, so that no stamp is minted before it, and once the beacon stands, since C needs the anchors for the object. So a device without an anchor sends none. At most 32 wait for their stamp at a time, in backup order.
     - *A hello* goes at most twice on a link, 30 s apart. A handshake ends `LINK_OFFER_TIMEOUT` after its last step, at both ends.
     - *Several devices of R's account:* the handshake does not say which one R is. C makes the setup for the first in the manifest that it has no session with. If that was another one, R cannot open it, but C has the manifest, which is what the push is for. C sets up a session with the others in bundles.
     - *The answer's setup* goes again if C made one before that R has not answered, so an answer that got lost costs nothing. It leaves after the commit that stores the session.
     - *What C keeps for a peer:* one handshake for each link; one notice for each contact, the newest. R keeps the parts of one answer, and only after its offer.
     - *A stop* on R's side: who is left is in `restored_device`, and a contact goes from there after the commit of its session or notice. A stop in between costs another handshake or notice.
     - *A notice waits at C* in `identity_pending` (§7.7) until its object is here. It is asked for again after 2 min, then twice as long each time, up to 1 h, for `RESTORE_BEACON_HOLD`. Then C sets a session up with R.
     - *An offer names no version.* An object older than the stored manifest is not taken, and its device gets no answer: that is what a lost phone could offer, since it has the secret too.

**Contacts look on demand, never by a periodic sweep.** A contact device reads an account's beacon in five cases:
- (a) its race to every known device of that account fails;
- (b) it is about to send by bundles, and its last read of that beacon is older than one epoch;
- (c) a message to that account has had no acknowledgement for `BEACON_ACK_WAIT`;
- (d) a setup arrives from a device of that account that is not in its stored manifest;
- (e) a `ReintroNotice` or a `ReintroOffer` arrives, which carries the `ObjectRef` itself, so no beacon read is needed.

*As built (provisional, for orch):* in (a) to (c) only what the user writes counts (text, reply, reaction, edit, delete, timer), not what a device sends by itself: a new address key set goes to every contact, and would read every beacon. (a) counts as failed when 15 s after the user wrote no link to any device of that account is up. One contact's beacon is read at most once in `BEACON_ACK_WAIT`, whatever its messages do. The repeated reads of a contact that was not found (step 5) go on by themselves and don't count here: one that comes on right after such a read, and writes, is read at once, not 2 min later. Case (c) reads it once for each newest message and then once an epoch, as long as one waits. The beacon of a contact that is blocked, or not proven yet (M1a §6.9), is never read. Case (e) is `Live::fetch_from`: an offer's object comes over the offer's own link, a notice's from a link that is bound to R's account or from the anchors that it names.

If the version is newer, the device fetches the object, checks it, and accepts the manifest by M1a §5.3, which drops the lost devices. It then sends to the new device.

**Checking an object** (contacts and R alike):
1. It opens under `object_key`, and its BLAKE3 equals the hash in the `ObjectRef`.
2. The manifest verifies by M1a §5.2: the AIK triple signature, an `account_id` equal to the stored one, and a version above the stored one (for R's pull, above none). An equal version is taken only when the manifest bytes are exactly the stored ones: the object is remade when a prekey record rotates, so a contact holding an old record gets the fresh one while that device is off. Then nothing of the manifest is stored, and only prekey records newer than the stored ones are kept (M1a §5.4). A beacon or notice at the stored version is worth a fetch only when its `object_hash` differs from the last object fetched for that account (`beacon::worth_a_fetch`; *provisional, for orch*: a replayed older object costs one fetch).
3. Each prekey record is signed by a device key in that manifest (M1b).

Anything else is discarded, and the stored manifest stays. A beacon, a notice or an object can therefore only point to a manifest that the account itself signed. A forged or replayed beacon can hide the account (a denial of service) but cannot change who it is.

**The live handshake** (`CHANNEL_REINTRO = 0x04`, with the M4 net-message part header, §7.4).

Let `k_pair = derive_key(IDENTITY_REINTRO_LINK, reintro_secret)` and `lb = derive_key(ROUTE_LINK_BINDING, link_secret ‖ 0x02)[..16]`. Kind `0x02` is new, so `lb` never equals the value M4 decision 2 sends. Both ends of the link can compute `lb`, and nobody else can.

R has each contact's manifest from the pull, so it races that contact's devices by ALGORITHMS §9, with up to `REINTRO_PARALLEL` contacts at once, most active first. On each link that comes up:

1. R → C `ReintroHello { nonce_R (16), probe (16) }`, with `probe = keyed_hash(k_pair, 0x01 ‖ lb ‖ nonce_R)[..16]`.
2. C computes the probe for every contact it holds a `reintro_secret` for, all of them, each compared in constant time.
   - If one matches, C answers `ReintroProof { nonce_C (16), mac_C (32) }`, with `mac_C = keyed_hash(k_pair, 0x02 ‖ lb ‖ nonce_R ‖ nonce_C)`.
   - If none matches, C drops it with no answer, as a device that is not a contact would.
   - C checks at most `LINK_HELLO_RATE` (4) hellos a second per link and drops the rest unchecked. One check is about 1 300 keyed hashes, under 1 ms.
3. R checks `mac_C` in constant time, or aborts. It then sends `ReintroOffer { mac_R (32), ObjectRef }`, with `mac_R = keyed_hash(k_pair, 0x03 ‖ lb ‖ nonce_R ‖ nonce_C ‖ ObjectRef)`.
4. C checks `mac_R`, fetches the object's pieces from R over the same link (`FetchBundle` by tag), checks the object and accepts the manifest.
5. C sends `ReintroAnswer { mac_A (32), setup_len (4), setup }`, with `mac_A = keyed_hash(k_pair, 0x04 ‖ lb ‖ nonce_R ‖ nonce_C ‖ BLAKE3(setup))`.
   - `setup` is an M1b setup to R's new device, made from its prekey record.
   - `setup_len = 0` means that C already has a session with that device.
6. R checks `mac_A`, then opens the setup exactly as M1b opens one that arrived in fragments.

Both directions now work over the link with no bundle and no stamp. Any failed check aborts the handshake on that link with no answer, and the link stays up for other traffic.

A probe made without the secret matches nothing, so C's silence tells the prober nothing, not even whether the two accounts are contacts. Every MAC binds `lb` and both nonces, so a handshake replayed on another link, or later, fails.

**The notice.** A `ReintroNotice` (§7.4) is one bundle per contact. It keeps `Reintroduce`'s associated data (suite, version, the sender's `account_id` and the recipient's) and a random nonce. A replayed notice can only point at a manifest no newer than one the contact already holds, so the higher version wins and the replay does nothing.
- It is sealed under `derive_key(REINTRODUCE, reintro_secret)`.
- It carries the `ObjectRef`, the manifest version and up to 3 anchors.
- It is addressed like a content chunk (M2 C1): slot 0 is the contact's account tag, and slots 1 to 3 are its mailbox tags. So every device of the contact, and its mailboxes, get the same bundle (§0 V11). Slot 4 is random and nobody acknowledges it, as with a chunk (M2 §4.2): the ack of the device that has it first would end it at the anchor and at every relay before the others had it (M4 §6.1).
- It is minted with the burst path (M4c speed-ups g and j, on the GPU where there is one), in backup order (most active first), as soon as that contact's race ends with a device unreached.
- A contact device that opens it first tries R's devices (ALGORITHMS §9; on a link, it waits for R's hello for `LINK_OFFER_TIMEOUT`). Otherwise it fetches the object from the anchors, checks it, accepts it, and sets up an M1b session to R the usual way. That setup is the contact's work, not R's.
- The notice carries the object's location itself, so an old phone that hides the beacon cannot hide the notice.
- A contact with no `reintro_secret` (contacts made before migration 8, §7.7) gets no notice and no handshake. It still finds R by the beacon.

**Messages that R writes before a contact's manifest is known** are queued until the pull or the push brings it. They are never sent under `reintro_secret` or any other long-term key, because that would lose the forward secrecy that M1b sessions give.

**`reintro_secret`.** A 32-byte secret per pair of accounts, known only to those two accounts:

- Both sides derive it locally, with no wire change, from the session set up by the **contact request that created the contact** (the request's setup, on the joiner's side and on the inviter's): `reintro_secret = derive_key(REINTRO_SECRET, S ‖ TH)`, where `S` and `TH` are that setup's 128-byte output and its transcript hash (M1b §3.2 step 9 for Alice, the same values on Bob's side). A contact made again later (after a removal or an unblock, by a new request) gets a new `reintro_secret` from its new request.
- *As built (2026-12-28):* the inviter takes it when it opens the request; it waits with the request on a reusable link, stands with the unproven contact, and goes to the contact when the claim is proven (M1a §6.9). The joiner keeps one for each request it sends (`join_secret`, §7.7), since another invite of the same account, or a link opened again after its join was over (M1a §6.6), makes a new request while the inviter may have accepted the one before. The contact gets that of the newest request that was answered, with the inviter's address key set and before the own other devices hear of the contact. A request that is only sent again is the same setup, and so has the same secret. *Provisional, for orch:* if one side still had the other as a contact, the new request's secret takes the old one's place there. That side's own other devices keep the old one, since a stored `ContactAdded` is not made again; they find a restored account by its beacon.
- Until 2026-12-28 nothing made it: a contact from before has none, on any branch.
- It is stored sealed in the `contact` row on both sides (§7.7), carried to the account's other devices in the `ContactAdded` sync op and in the link transfer, and kept in backup V2.
- Contacts made before migration 8 (test accounts only so far, M4c decision 2) have none. They get no notice and no handshake, and still find the account by its beacon.

**Numbers** (estimates from the M4c farm rates, to be measured by M10; for 1 300 contacts and 1 950 contact devices, slightly more than a full backup holds (§6.1); a 2018 A53 is scaled from the S24 cores 0–1 row, M4c A8):

| Step | S24 | Slowest 2018 chip (4 × A53, CPU only) |
|---|---|---|
| Find and open the backup | M6: p50 ≤ 30 s ⚑ | the same |
| New device (keys, manifest, AIK triple signature) | about 0.3 s | about 2 s |
| Publish (object at the anchors, beacon) | about 2 s (network) | the same |
| **Contacts can message R** | **under 1 min after the phrase** | **under 1 min** |
| Pull: beacons (32 at a time, 0.25 s each) | about 10 s | the same |
| Pull: objects (about 30 MB) and their checks (about 7 ms a contact on an A53) | about 30 s on Wi-Fi | about 30–60 s, plus 3 s of CPU on 4 cores |
| **R can message every contact** | **about 1 min** | **about 1.5–2 min** |
| One first message to a contact without a link, 1 device (22 stamps) | 0.1 s with the GPU, 1.5 s on 4 CPU threads | 4.1 s (fast end) to 8.4 s (slow end) |
| The same, 2 devices (44 stamps) | 0.2 s with the GPU, 3.0 s on 4 CPU threads | 8.1 s (fast end) to 16.9 s (slow end) |
| Background push: live handshakes | 0 stamps | 0 stamps |
| Background push: notices to the unreached contacts | ≤ 1 300 stamps: about 5 s with the GPU, about 1.5 min on 4 CPU threads | 4 min (fast end) to 8.3 min (slow end) |

- The **10-minute target is met on every chip, whoever is online**, as the target is worded above: every contact *can* message R, and R *can* message it. The pull needs no stamp, and neither does a message to a contact with a direct link.
- **R's first message to a contact device without a link costs 22 stamps** *(corrected 2026-12-29; this text said "no stamp on its path")*: 19 for the fragments of the setup that it takes along (M1b §6.4), 1 for the message, and 2 for R's new address key set, which is due to the same device (step 3). Counted in the simulator (M10); each is a bundle of its own. The table has the time.
- **To write to all 1 300 contacts at once,** none of them with a link, takes 1 950 × 22 = 42 900 stamps. *Calculated from the stamp rates in the table, not measured, and without the network:* 2.8 min on the S24 with the GPU, 50 min on its 4 CPU threads, 2 h 10 min at the fast end and 4 h 35 min at the slow end of 2018. The 32 most active contacts (48 devices, 1 056 stamps): 4 s, 1.2 min, 3.2 min and 6.7 min. This has no target: **the owner decided on 2026-12-29 that it is enough that R and its contacts *can* write to each other** within the 10 min, the 32 most active within 2 min. M10 (§9.2) reports it as a number without a pass mark.
  - *An idea for later, not built:* R sends each contact one stamped bundle only, as the notice is, and the contact makes the setup when it is back. The price: R's message waits for the contact's answer.
- A contact can message R at its next send: within about 1 min, the time for its race to the old devices to fail (15 s, 40 s for tier 4) plus one beacon read and one object fetch.
- The push is background work. A chip at the slow end of its 2018 range finishes it in about 8 min.
- Contacts the owner talks to most come first at every step.

**What the restore reveals:**
- **To a DHT node:** the publisher's IP next to one more opaque, rotating key per account, as with presence today. Beacon reads come from many addresses; with "hide my IP" they go over Tor (tier 6).
- **A residual, to a DHT node that stores the beacon** (orch, 2026-12-29). It sees the address that put the item, so it learns that this address publishes *some* beacon. If it can also read this one, as a contact can, or whoever has a contact's lost phone, it learns whose address that is. This holds for every device, and it weighs more for a relay, whose address is public and stays the same. An idea for later, not built: the put goes by way of an anchor.
- **A residual, to an anchor that can read the beacon** (orch, 2026-12-29). The publisher's link and the tags of its object come together at its anchors. So a reader of the beacon who runs one of the anchors that it names learns the publisher's address, a relay's too.
- **A residual, to a DHT node during R's pull** (the stand-in, 2026-12-12). R reads up to 1 300 beacons in about a minute, so a node that stores several of them sees one IP read many opaque keys at once.
  - The keys are blinded per epoch, so the node cannot tell whose they are.
  - Once a mix circuit is up, R sends these reads through the mix exit (`DhtProxyGet`), as presence reads do (M4 §7.2).
  - Reads in the first minute, before a circuit exists, may go direct. No wait is added for this (the owner's rule: no delays before M8).
- **To an anchor:** that its client cached a few pieces under random tags.
- **To a carrier:** a notice is one message-kind bundle to a contact's account and mailbox tags, like any other.
- **To a holder of the address key set (a contact):** the manifest and the anchors, which contacts receive anyway; that the account restored from its phrase; and, on a direct link (tier 2), the new device's address.
- **Residual: a single relay** (orch, 2026-12-29). Where a network has only one relay, an account whose devices are all relays, that one, has no anchor and so no beacon: a restored contact finds it by its own message only, and its own restore is found by nobody. It ends when a second relay is there.
- **To a removed contact or a revoked device:** nothing new after the next rotation. Its key set no longer finds the beacon.
- **To nobody else:** whether the two accounts are contacts.

V10 holds: nobody announces `IH_held` for a mailbox tag or a contact address. Anchors hold only the object pieces, under their random tags.

*Post-quantum note:* BEP-44 signs with Ed25519 only, as presence does today. A quantum attacker could forge the pointer, but never the manifest, which carries the AIK triple signature (Ed25519, ML-DSA-65 and SLH-DSA; all three must verify). So the worst it can do is hide the account, as with presence. The beacon value, the object, the notice and the handshake are sealed or MACed with symmetric keys only (XChaCha20-Poly1305, keyed BLAKE3), which harvest-now-decrypt-later does not threaten.

*Cost to an account in normal use:* one DHT put per 6 h epoch, and one object at the anchors (about 23 KB for one device), remade when a prekey record rotates (`SPK_ROTATION`, 7 days).

### 6.4 The interface between steps 6d and 6e (agreed on issue #1, 7797045695)

Step 6d (mailbox duty, §5 and §6.3 steps 2 to 6) and step 6e (backup posting, §6.1 and §6.2, and the restore lookup, §6.3 step 1) are built in parallel against this seam. The names are orch's; the types are as built on `claude/m5a-step6d`.

| Where | Item | State |
|---|---|---|
| `hp-identity::account` | `current_mailboxes(&Store) -> Result<Vec<OwnMailbox>>`, `OwnMailbox { slot: u8, account_id: [u8; 32], active: bool, since_ms: u64 }`: the `mailbox_own` rows, asked and active, in slot order, never a blocked account's. `since_ms` is `asked_ms`; 6d's `accept` sets it to the accept's time. | built |
| `hp-identity::account` | `begin_restore_v2(store, account, keys, &AccountBackupV2, now_ms, rng) -> Result<RestoredV2>`: the first blob that opened, a thin wrapper of `restore_v2` (a fresh store only). | built |
| `hp-identity::account` | `replace_restore_v2(..)`, with `Option<&AccountKeys>`: a later blob with a greater `(seq, seq_device)` replaces the restore whole, the user's own changes since on top (§6.3 step 1). Also the first blob, when the store is no longer fresh. `NeedsUnlock` without the keys when `restore::needs_manifest` says so. Its `RestoredV2` also names the mailboxes to release and the contacts that went. | built (6e) |
| `hp-identity::restore` | `state`, `needs_manifest`, `keep_newer`, `add_v1_blocks`, `end_search`: the search under way (`restore_state`). | built (6e); called by `hp-node::engine::restoring` |
| `hp-identity::restore` | `restored_devices(&Store, &account) -> Result<Vec<[u8; 16]>>`: the devices of a contact as the restore's blob names them, for the push of §6.3 step 6 and for a contact whose beacon was not found. Only contacts that the blob brought have any; a newer blob's replace them; they go with the contact, at a block, and after `RESTORE_BEACON_HOLD`. `restored_accounts(&Store)`: the contacts whose push has not ended, in backup order. `forget_restored_devices(&mut Store, &account)`, `end_push(&mut Store, &[account])`: it has. | built (6e); called by `hp-node::engine::push` |
| `hp-store::RelayStore` | `store_set(owner, quota, week, post_ms, &device, &[(tag, bytes)], now_ms, expires_ms) -> Result<(bool, Option<HeldSet>)>`: one whole post, in one transaction, in place of the held one; whether it was stored, and what is held now. `HeldSet { week, post_ms, device, count }`, in the owner's bucket of kind 5 (`Recovery`). Stored only if (`week`, `post_ms`, `device`) is greater than the held set's. Refused, and nothing changes: a week more than one ahead of this device's own; a `post_ms` that lies after `week`; no piece, more than `BACKUP_PIECES_MAX`, an empty one or one over `BACKUP_PIECE_MAX`; over the quota or the total cap. A held set that is itself more than a week ahead (stored under a clock that ran fast) gives way to any. | built (6e), for the transport to call |
| `hp-store::RelayStore` | `retag_set(owner, post_ms, from_week, to_week, &[tag], now_ms, expires_ms) -> Result<Option<HeldSet>>`: moves the held set to `to_week`'s tags and renews its hold, if it is that very post under `from_week` with as many pieces, and `to_week` is later and at most one ahead of this device's own. The device is not compared: another own device may retag. Returns what is held now. | built (6e) |
| `hp-store::RelayStore` | `held_set(owner, now_ms) -> Result<Option<HeldSet>>`: what is held. An expired set is none, here and in the two above. | built (6e) |
| `hp-store::RelayStore` | `piece_by_tag(&tag, now_ms) -> Result<Option<Vec<u8>>>`: the unexpired piece under `tag` in any recovery bucket, the oldest one's. Not for a restorer, who would see one owner's only. | built |
| `hp-store::RelayStore` | `filed_under(&tag, now_ms) -> Result<Vec<(i64, u8)>>`: every owner that has a piece under `tag` (its bucket's number, and the piece's place in its set), the newest first; `filed_piece(&tag, (owner, index), now_ms) -> Result<Option<Vec<u8>>>`: that piece. What a restorer is answered from, by turns (§6.3). | built |
| `hp-node` `Live` | `on_mailboxes_changed()`: the backup's contents are looked at again. | built |
| `hp-node` `engine` | `backup_route(bound, &OwnMailbox) -> Option<u64>`: the newest live link bound to a device of the mailbox. Another number than before means that what was handed over may be lost. | built (6e A) |
| `hp-node` `Live` | `send_to_mailbox(&OwnMailbox, sent_ms, &[(ctype, payload)], now, rng) -> Result<(), MailboxSendError>`: a whole post (a `MailboxBackup` per piece) or one `MailboxBackupRetag`, on the live bound links only, in the place of what still waits of an earlier one; the same one again on the same link is not sent twice, unless the mailbox refused it. `NotAllowed`: not an active own mailbox, or not such objects; `NoLink`: no bound link. | built (6e A) |
| `hp-node` `Live` | `on_backup_confirmed(from, week, post_ms, count, now)`: what an active own mailbox says it holds; the posting takes it (`Poster::answered`). | built (6e) |
| `hp-node` `backup_post::Mailboxes` | `route(&OwnMailbox) -> Option<u64>`: `backup_route`, for the posting. `hand_over(&OwnMailbox, HandOver) -> bool`: a whole post (`week`, `sent_ms`, the pieces with their tags) or a retag, which `Live::backup_step` gives to `send_to_mailbox`. | built (6e) |
| `hp-node` `backup_keep` | `Keeper`: an owner's post put together in memory, then `RelayStore::store_set`; a retag; the answer. | built (6e B, C) |

Orch's rulings that go with it:
- An anchor registration carries only this device's own tags, never the mailbox tags of an owner it serves (§5.4). *For 6d:* `Router::listen_tags` also lists the duties' mailbox tags, and the engine gives that list to the internet node as its tags (`SetMyTags`); 6d gives the node the own tags only.
- A mailbox has taken a post once it says so (`MailboxBackupHeld`, §6.1). *This replaces "once a device of the mailbox account acknowledges it": a routing ack does not say that a post was kept.*
- A newer backup replaces the older one whole (§6.1), at the restorer and at the mailbox. A mailbox never holds a part of a post: the pieces are put together in memory and stored in one transaction (orch, 7969634348).
- A BEP-44 put (the beacon) uses `seq` = the highest seen + 1.

Test M6 (§9.2) is written against this seam: `hp-netsim` `tests/app.rs` `m6_recovery_from_the_mailboxes`, `#[ignore]` until 6d and 6e are in.

---

## 7. Storage and wire

### 7.1 Rules (decision 6)

- Every new wire object starts with a version byte (`0x01`), preceded by `suite_id = 0x02` when it carries keys or signatures. Decoders reject unknown versions and suites, out-of-range lengths and trailing bytes, and allocate no more than their input. Each new type gets a fuzz target and golden vectors in the commit that adds it.
- Every new table has a `ver INTEGER NOT NULL DEFAULT 1` column, or a format byte inside each sealed value, so a later migration can read old rows.
- No existing wire layout changes. The `hp-wire` version bump rule (CLAUDE.md) applies to the new types.

### 7.2 Device-link messages (`CHANNEL_DEVLINK = 0x03`)

The part header carries the message type (`channel ‖ msg_type ‖ msg_seq ‖ part ‖ parts`, as the net channel, §2.2). Each message body: `ver (1) = DEVLINK_VERSION ‖ fields`; the type is not repeated in the body. **`DEVLINK_VERSION` is `0x02`** (orch, 2026-12-16: `HistoryEnd` and its rules change the protocol). The same byte is every body's `ver`, the sealed associated data's `ver`, the `ver` in `th_3'` and each state and history record's `ver` (§7.3). `0x01` is accepted nowhere; it was never released. `LinkCode` keeps its own version `0x01`, since its layout does not change. The transcript hash `th_k` (§2.3) takes each message as `msg_type ‖ body`. An unknown `msg_type`, an unknown `ver` or a body of the wrong size aborts the session with `BadRecord` (§2.6). Plain types before keys exist; `Sealed` after. Sizes are of the body.

| type | Name | Fields after `ver` | Body |
|---|---|---|---|
| `0x01` | `Hello` | `pk_N (1216) ‖ nonce_N (16) ‖ proof (32)` | 1 265 B |
| `0x02` | `Offer` | `pk_E (1216) ‖ ct_1 (1120) ‖ nonce_E (16)` | 2 353 B |
| `0x03` | `Accept` | `ct_2 (1120) ‖ mac_N (32)` | 1 153 B |
| `0x04` | `Confirm` | `mac_E (32)` | 33 B |
| `0x05` | `Abort` | `reason (1)` (plain, before keys only) | 2 B |
| `0x06` | `Sealed` | `ctr (8) ‖ len (4) ‖ ct (len)`; `ctr < 2³²`; `16 ≤ len ≤ DEVLINK_SEALED_CT_MAX` and `len` = the rest of the body | 29 B to 61 469 B |
| `0x07` | `ResumeHello` | `nonce_N' (16) ‖ resume_id (16)` (§2.7) | 33 B |
| `0x08` | `ResumeOffer` | `nonce_E' (16)` | 17 B |

`Abort.reason`: `1` Declined, `2` WrongDigits, `3` AuthRefused, `4` Timeout, `5` TooManyDevices, `6` BadAccount, `7` BadRecord, `8` CodeSeenTwice, `9` BadCommit, `10` BadMac, `11` Cancelled, `12` Internal; any other value is rejected.

**Size of a sealed message.** A device-link message is at most `ROUTE_MSG_PARTS_MAX` (64) parts of an M frame: `DEVLINK_MSG_MAX` = 64 × (1 003 − 8) = 63 680 B. So one `Sealed` carries at most `DEVLINK_SEALED_PLAIN_MAX` = 60 KiB of plaintext (the earlier "≤ 1 MiB" could not be carried). A larger state item is split into several records (§7.3); a stream needs no record over 60 KiB.

**The sealed phase (`Sealed`):**

- **Keys:** `k_EN` for E → N, `k_NE` for N → E (§2.3), or the resume keys (§2.7).
- **Nonce** (12 B): `dir (1) ‖ 0x000000 (3) ‖ ctr (8, big-endian)`, with `dir = 0x01` for E → N and `0x02` for N → E.
- **Associated data** (42 B): `ver (1) ‖ dir (1) ‖ ctr (8) ‖ th (32)`, where `th` is `th_hs` (§2.3), or `th_r` after a resume (§2.7).
- **Counters:** each direction starts at 0 and adds 1 per message. The receiver accepts only exactly the next counter: a lower one (a replay) or a higher one (a gap) aborts the session. Reaching 2³² messages in one direction aborts, and the decoder rejects `ctr ≥ 2³²`. So a key and nonce pair is never used twice.

**Inside `Sealed`** (the plaintext): `inner_type (1) ‖ body`, at most `DEVLINK_SEALED_PLAIN_MAX`. Names and labels are padded to a fixed size, so `AccountHello` and `JoinAnswer` do not show their lengths.

| inner | Name | Way | Body | Plaintext |
|---|---|---|---|---|
| `0x01` | `AccountHello` | E → N | `name_len (1) ‖ name (64, zero padded) ‖ device_count (1, 1..=8) ‖ label_len (1) ‖ label (32, zero padded) ‖ node_again (32, not zero)` | 132 B |
| `0x02` | `JoinAnswer` | N → E | `accept (1: 0 or 1) ‖ label_len (1) ‖ label (32, zero padded)`; a declining answer has `label_len = 0` | 35 B |
| `0x03` | `DeviceOffer` | N → E | `device entry (3 224: device_id ‖ dsk_pub ‖ dik_pub ‖ added_at, as in the manifest) ‖ prekey record (6 860)`; `device_id` not zero and equal to the record's | 10 085 B |
| `0x04` | `StateRecords` | E → N | `count (2, ≥ 1) ‖ records` (§7.3) | up to 60 KiB |
| `0x05` | `Stored` | N → E | `hash (32)`, the `End` hash | 33 B |
| `0x06` | `HistoryRecords` | E → N | `count (2, ≥ 1) ‖ records` (§7.3) | up to 60 KiB |
| `0x07` | `HistoryAck` | N → E | `upto (8)`: records stored so far, counted from 1; the final ack's `upto` equals `HistoryEnd.count`, so it is 0 when no history was copied | 9 B |
| `0x08` | `Resume` | N → E | `upto (8)`, first under the resume keys; 0 when nothing is stored yet | 9 B |
| `0x09` | `Abort` | either | `reason (1)` | 2 B |
| `0x0A` | `HistorySeek` | N → E | `conv_id (16, not zero)` (§2.7) | 17 B |
| `0x0B` | `HistoryEnd` | E → N | `count (8)`: the position of the last history record in E's order (as `upto`), 0 when none (§2.7). E's last message of every link | 9 B |

Names and labels are bytes, as display names in M1a: the receiver normalises them (M1a §9). Padding bytes must be zero.

### 7.2a The pair frame (`CHANNEL_PAIR = 0x05`)

One message, `msg_type = 0x01`, always in one part (`part = 0`, `parts = 1`), with the same part header: `ver (1) = PAIR_LINK_VERSION = 0x01 ‖ slot (16) × 8`, so the frame's body is `PAIR_FRAME_LEN` = 137 B and fits an S frame. Any other length, type, part, `parts` or `ver` closes the link. The slots are opaque; what they are is in §4.6.

### 7.3 `StateRecord` and `HistoryRecord`

**Framing.** `kind (1) ‖ ver (1) = DEVLINK_VERSION (0x02, §7.2) ‖ len (4) ‖ body`, several to a `StateRecords` or `HistoryRecords` message (`count (2, ≥ 1)`). `hp-wire::devlink` checks the kind, `ver`, `len` and the zeros of `Padding`; `hp-wire::devrecord` (`StateItem`, `HistoryItem`) checks each kind's body. A body that fails either aborts the session with `BadRecord`. Bodies reuse the existing encodings (manifest, prekey record, `AddressKeySet` payload) and add only fields. Integers are big-endian. A time or epoch of `0` means "none". Names and labels are bytes, `len (1) ‖ bytes`, zero padded to a fixed size (the receiver normalises them, M1a §9), so a record's size does not show their lengths. Every padding or unused field must be zero. Every buffer that holds a record is sized once and wiped when dropped. `Debug` prints no secret and nothing the user typed (only lengths).

**Stream order** (§2.5 step 3), checked by the receiver (`hp-identity`), not by `hp-wire`: kinds come in the order of the table (so `LinkedBy`, kind 23, right after `OwnManifest`, and `SyncGone`, kind 22, between `SyncLww` and `SyncTombstone`), except that a contact's records (`5`–`8`) and an invite's (`10`–`11`) come together, the row first. `Padding` comes just before `End`; `End` is last, and its hash covers the encoding (`kind ‖ ver ‖ len ‖ body`) of every record before it, padding included.

**State kinds:**

| kind | name | body | size |
|---|---|---|---|
| 1 | `RootSeed` | `root_seed (32)` | 32 |
| 2 | `OwnManifest` | the new manifest, as signed | manifest |
| 23 | `LinkedBy` | `device_id (16, not zero)`: E's own device, the one that sends this stream. Exactly once, the very next record after `OwnManifest` (order: `RootSeed`, `OwnManifest`, `LinkedBy`, `OwnPrekey`, …); it must be a device of that manifest and not N, else `BadRecord`, and a body that is not 16 B is `BadRecord`. N uses it for the link-time marks (§4.4: N marks every other manifest device except E on the transferred kind 6 rows) and does not store it. Only a device link carries it, never a backup. **Numbered 23**, after `SyncGone`, so no kind before it moves. Added in place in `0x02` (vector `devrec_linked_by`: `17 02 00000010 b2b3…c1`; orch's ruling, issue #1, 7925413089 and 7925670810) | 16 |
| 3 | `OwnPrekey` | one own device's prekey record | 6 860 |
| 4 | `OwnAks` | `listen_until_epoch (8; 0 = current set) ‖ OwnAddressKeySet (342)` (§7.4: the set and its `beacon_seed`) | 350 |
| 5 | `Contact` | `account_id (32) ‖ name (1 + 64) ‖ nickname (1 + 64; empty = none) ‖ flags (1: bit 0 verified, 1 provisional, 2 origin invite, 3 reintroduce secret; others zero) ‖ provisional_until_ms (8) ‖ claimed_device_id (16) ‖ claimed_dik_hash (16) ‖ origin_invite_tag (8) ‖ added_ms (8) ‖ reintro_secret (32)`; a field whose flag is off is all zero; `provisional_until_ms` and `reintro_secret` are not zero when their flag is on | 251 |
| 6 | `ContactManifest` | the contact's stored manifest | manifest |
| 7 | `ContactPrekey` | `account_id (32) ‖ prekey record (6 860)` | 6 892 |
| 8 | `ContactAks` | `account_id (32) ‖ AddressKeySet (310)`; the newest two per contact | 342 |
| 9 | `Block` | `account_id (32) ‖ blocked_ms (8) ‖ source (1: 1 contact, 2 group member, 3 request)` | 41 |
| 10 | `Invite` | `invite_tag (8) ‖ kind (1: 1 single-use, 2 reusable) ‖ seed (32) ‖ has_access (1) ‖ access_key (32; zero if none; reusable only) ‖ label (1 + 64) ‖ created_ms (8) ‖ expiry_min (4; 0 = none) ‖ state (1: 1 open, 2 used, 3 expired, 4 revoked) ‖ min_work (1) ‖ creator_device_id (16, not zero)`. The sealed bundle is not sent: N builds its own. The creator answers a single-use invite (§4.2). | 169 |
| 11 | `InvitePrekey` | `invite_tag (8) ‖ prekey_id (4) ‖ created_s (8) ‖ seed (32) ‖ superseded_ms (8) ‖ delete_after_ms (8)`; N derives the public key from the seed | 68 |
| 12 | `Setting` | `id (1) ‖ value`: `1` read receipts (1: 0 or 1), `2` link previews (1: 0 or 1), `3` default disappearing time (4, seconds; 0 = off), `4` display name (1 + 64) | 2–66 |
| 13 | `ConversationSetting` | `conv_id (16, not zero) ‖ peer (32) ‖ disappearing_s (4; 0 = off)` | 52 |
| 14 | `MailboxOwn` | `slot (1, 0..=4) ‖ account_id (32) ‖ key (32) ‖ state (1: 1 asked, 2 active, 3 released) ‖ asked_ms (8) ‖ listen_until_epoch (8)`. Since the held-key table (§5.2) no device sends state 3; a state 3 row read from a link transfer is dropped, and one from a backup becomes a held listen row | 82 |
| 15 | `MailboxExclude` | `account_id (32)` | 32 |
| 16 | `MailboxDuty` | `owner (32) ‖ key (32) ‖ slot (1, 0..=4) ‖ accepted_ms (8) ‖ last_owner_seen_ms (8) ‖ state (1: 1 serving, 2 released)` | 82 |
| 17 | `SyncClock` | `counter (8)`, below `SYNC_COUNTER_MAX` | 8 |
| 18 | `SyncLww` | `kind (1, 1..=20) ‖ key_len (1, 1..=56) ‖ key ‖ counter (8, below SYNC_COUNTER_MAX) ‖ device_id (16, not zero) ‖ tombstone_until_ms (8) ‖ undoes (24) ‖ blocked_ms (8) ‖ source (1)`. `undoes` is the row's `sync_lww.undoes` (§4.4): `counter (8, BE) ‖ device_id (16)` of the `Block` an `Unblock` names. For kind 6 it is a valid op id (counter 1 to `SYNC_COUNTER_MAX` − 1, device not zero); for every other kind it is all zero. A record breaking either rule (a zero `undoes` on kind 6, a non-zero one on another kind, or a kind 6 `undoes` with a zero counter, a counter at or above `SYNC_COUNTER_MAX` or a zero device) is refused as malformed. Orch's ruling 7794265843: `DEVLINK_VERSION` `0x02` was never released, so the record changed in place, with its golden vectors (`devrec_sync_lww`, `devrec_sync_lww_unblock`). The kind is an op kind, 1 (`ContactAdded`) to 20 (`ContactPresence`), never a repair message's 21 or 22 (Q-M5a-30). `key_len` goes to 56 (`SYNC_LWW_KEY_MAX`), so that a `ContactPrekey` row, keyed by `account_id ‖ device_id` (§4.2), and a `Block` or `Unblock` row, keyed by `account_id ‖ counter ‖ device_id` (§4.3), go with the transfer; the key is never shortened (orch's ruling on Q-M5a-31, vector `devrec_sync_lww_prekey`). A kind 5 or 6 record's key is 56 B and names an op id: for kind 5 the record's own `(counter, device_id)`, for kind 6 its `undoes`; any other is refused as malformed (orch's ruling on the Block keys, 7808384432; changed in place in `0x02`, vectors `devrec_sync_lww_block` and `devrec_sync_lww_unblock`). `blocked_ms` and `source` are a kind 5 row's own (§4.3), `source` 1 to 3; for every other kind both are zero, and a record with either non-zero on another kind, or a kind 5 record with `source` outside 1 to 3, is refused as malformed (orch, 2026-12-17; changed in place in `0x02`, vectors `devrec_sync_lww`, `devrec_sync_lww_prekey`, `devrec_sync_lww_block` and `devrec_sync_lww_unblock`). The new device stores them as they come and never takes them from elsewhere: two standing `Block`s of one account keep their own times (before, both took the blocklist row's) | 68–123 |
| 22 | `SyncGone` | `kind (1: 4, 5, 6 or 11) ‖ key_hash (8) ‖ counter (8, 1 to SYNC_COUNTER_MAX − 1) ‖ device_id (16, not zero)`: one `sync_gone` row (§4.4) as stored, `key_hash` under the account's `sync_hash_key`, which N derives from `root_seed` as E does, so the rows stay valid and N's kind 4, 5, 6 and 11 digests equal E's (orch, 2026-12-17; without it a new device's kind 6 digest differs from the others' and their marks for it never clear). Any other kind, a counter of 0 or at or above `SYNC_COUNTER_MAX`, or a zero device is refused as malformed. **Numbered 22**, after `End`, so no kind before it moves, but it comes in the stream **right after the `SyncLww` rows** (before `SyncTombstone`); E sends the rows ordered by kind, `key_hash`, counter, then `device_id`. Added in place in `0x02` (vector `devrec_sync_gone`) | 33 |
| 19 | `SyncTombstone` | `account_id (32) ‖ until_ms (8)`: a removed contact | 40 |
| 20 | `DeviceLabel` | `device_id (16, not zero) ‖ label (1 + 32) ‖ last_seen_ms (8)` | 57 |
| 21 | `End` | `count (4) ‖ hash (32)` | 36 |
| 0xFF | `Padding` | zero bytes, any length, so the stream reaches a multiple of `DEVLINK_STATE_PAD_STEP` | any |

`Contact` carries `reintro_secret` because migration 8 stores it per contact (§6.3). `INVITE_LABEL_MAX` (64) is new. A label longer than 64 bytes is **refused when the invite is made** (`hp-identity` `create_invite` returns `InvalidInput`, and `hp-api` returns the error), never cut later. The record keeps its 64 B field (the stand-in, 2026-12-12).

**History kinds** (§2.7; no padding):

| kind | name | body | size |
|---|---|---|---|
| 1 | `Conversation` | `conv_id (16, not zero) ‖ kind (1: 1 one-to-one) ‖ peer (32) ‖ disappearing_s (4)` | 53 |
| 2 | `Message` | `conv_id (16, not zero) ‖ message_id (8) ‖ sender_account (32) ‖ sender_device (16) ‖ sent_ms (8) ‖ received_ms (8) ‖ content_type (1) ‖ state (1) ‖ delivery (1, 0..=3) ‖ flags (1: bit 0 edited, 1 deleted) ‖ read_ms (8) ‖ expires_ms (8) ‖ graph_pos (8) ‖ body_len (4) ‖ body`, the first `≤ body_len` bytes of the body | 120 + body |
| 3 | `MessageMore` | `conv_id (16) ‖ message_id (8) ‖ offset (4) ‖ data (≥ 1)`: more of a body longer than one `Sealed` holds (a body is up to 64 KiB, a `Sealed` 60 KiB) | 28 + data |
| 4 | `Reaction` | `conv_id (16, not zero) ‖ target (8) ‖ account (32) ‖ op (1: 1 add, 2 remove) ‖ graph_pos (8) ‖ emoji_len (1, ≥ 1) ‖ emoji` | 66 + emoji |
| 5 | `ParentEdge` | `conv_id (16, not zero) ‖ message_id (8) ‖ parent_id (8)` | 32 |

The receiver checks that each message's `MessageMore` pieces follow it, in order, with no gap, and end at `body_len`. Messages whose `expires_ms` has passed are not sent.

### 7.4 New content types (M1b §9.2) and objects

| Code | Name | Body (ver `0x01`) | Sent to |
|---|---|---|---|
| `0x15` | `SYNC` | `SyncOp`: `ver ‖ kind (1) ‖ counter (8) ‖ device_id (16) ‖ len (4) ‖ body`; for `Unblock`, the body starts with the undone op's `(counter, device_id)`. From step 6b (not yet on main) `ver` is `0x02`, which kinds 21 and 22 need; `ver = 0x01` was never released and is then refused (`UnknownVersion`) | own other devices only |
| `0x16` | `MAILBOX_ASK` | `slot (1) ‖ key (32, non-zero) ‖ quota (8)`; a `quota` above `MAILBOX_QUOTA_PER_OWNER` is clamped (§5.4) | every device of the chosen contact |
| `0x17` | `MAILBOX_ANSWER` | `slot (1) ‖ answer (1: 1 accept, 2 full)` | every device of the owner |
| `0x18` | `MAILBOX_RELEASE` | `slot (1)` | every device of the mailbox |
| `0x19` | `MAILBOX_BACKUP` | `week (4) ‖ piece_tag (8) ‖ len (2) ‖ BackupPiece` (§6.1) | a mailbox's device, on a live bound link only |
| `0x1A` | `MAILBOX_BACKUP_RETAG` | `from_week (4) ‖ to_week (4) ‖ count (1, 1..=BACKUP_PIECES_MAX) ‖ piece_tag (8) × count`, with `to_week > from_week` and distinct tags (§6.1) | a mailbox's device, on a live bound link only |
| `0x1B` | `HAVE_IDS` | `n (1, 1..=HAVE_IDS_MAX) ‖ ids (8 B each)` (§4.5; step 6b) | one own other device, with `self_sync = 1` and `conv_peer` set |
| `0x1C` | `MAILBOX_BACKUP_HELD` | `week (4) ‖ post_ms (8) ‖ count (1, 0..=BACKUP_PIECES_MAX)`, `week` and `post_ms` zero exactly when `count` is (§6.1; step 6e) | the device that posted or retagged |
| `0x1D` | `PAIR_KEY` | `00 ‖ made_ms (8) ‖ key (32, non-zero)` gives a key, `01 ‖ made_ms (8)` confirms it (§4.6). No `ver` byte: the first byte is the kind | one own other device, in the own conversation, inline |
| `0x1E` | `MAILBOX_FETCHED` | `count (1, 1..=50) ‖ bundle_id (16) × count`, in any order (M1b §6.7) | the mailbox's device that brought them, as `Flow` frames on its bound link only |

**A new place for `DELIVERED` (`0x06`, M1b §9.2; layout unchanged):** the own conversation, as the receipt for the manifest by which an own device leaves (§3.4). `count` is 1 and the id is the first 8 bytes of that manifest's BLAKE3. Sent to the leaving device only. It is taken only by a device that is leaving, from a session with an own device that stays, for that manifest; anywhere else in the own conversation it is dropped. The own conversation carries nothing else of the receipts.

A content payload is at most 65 535 B (u16), Pointer content included, so every body above fits one: the largest `SyncOp` is a full `SyncList` page, 63 523 B (step 6b); the largest other is a `ContactAdded` with 8 devices and two address key sets, 40 499 B (40 515 B with step 6a's set format `0x03`).

**`SyncOp` bodies** (`hp-wire::sync`; each reuses the matching state record layout of §7.3, so a field means the same in a link transfer and in a sync op; *provisional, for orch*):

| kind | Op | Body |
|---|---|---|
| 1 | `ContactAdded` | `ContactRow (251) ‖ manifest_len (4) ‖ manifest ‖ aks_count (1, 1..=2) ‖ AddressKeySet × aks_count`, newest first; at most 40 405 B |
| 2 | `ContactPrekey` | `account_id (32) ‖ prekey record (6 860)` |
| 3 | `ContactUpdate` | `account_id (32) ‖ nickname (1 + 64) ‖ verified (1)` |
| 4 | `ContactRemoved` | `account_id (32)` |
| 5 | `Block` | `account_id (32) ‖ blocked_ms (8) ‖ source (1: 1 contact, 2 group member, 3 request)` |
| 6 | `Unblock` | `undone counter (8) ‖ undone device_id (16) ‖ account_id (32)` |
| 7 | `AksUpdate` | `OwnAddressKeySet (342)` (§7.4) |
| 8, 9 | `InviteCreated`, `InviteChanged` | invite row (169, §7.3) |
| 10 | `InvitePrekey` | `invite_tag (8) ‖ prekey_id (4) ‖ created_s (8) ‖ seed (32) ‖ superseded_ms (8) ‖ delete_after_ms (8)` |
| 11 | `InviteRevoked` | `invite_tag (8)` |
| 12 | `RequestDone` | `request_id (16)` |
| 13 | `Setting` | `id (1) ‖ value` (§7.3) |
| 14 | `ConversationSetting` | `conv_id (16) ‖ peer (32) ‖ disappearing_s (4; 0 off)` |
| 15 | `MailboxChoice` | own mailbox row (82, §7.3) |
| 16 | `MailboxExclude` | `account_id (32) ‖ excluded (1)` |
| 17 | `MailboxDuty` | mailbox duty row (82, §7.3) |
| 18 | `DeviceLabel` | `device_id (16) ‖ label (1 + 32)` |
| 19 | `BackupPosted` | `week (4) ‖ posted_ms (8)` |
| 20 | `ContactPresence` | `account_id (32) ‖ hours (42) ‖ meets (14) ‖ unmetered (42) ‖ ring_hour (8)` |
| 21 | `SyncDigest` (§4.4; step 6b, not yet on main) | `count (1) = 17 ‖ (kind (1) ‖ digest (16)) × count`: every kind of `DIGEST_KINDS` (1–11, 13–18) exactly once, in ascending order; 290 B. The header's `counter` is the sender's clock as it stands. Never stored |
| 22 | `SyncList` (§4.4; step 6b, not yet on main) | `kind (1, a digest kind) ‖ page (1) ‖ pages (1, ≥ 1, > page) ‖ n (2) ‖ entry × n ‖ pad`; an entry is `key_hash (8) ‖ counter (8, 1..SYNC_COUNTER_MAX) ‖ device_id (16, non-zero)`, for kind 7 `key_hash (8) ‖ manifest_version (8, ≥ 1) ‖ aks_version (8, ≥ 1) ‖ device_id (16, non-zero)`; entries strictly ascending by their bytes (a repeat is `OutOfRange(SyncListOrder)`); every page but the last holds exactly `SYNC_LIST_MAX` (1 984) entries (kind 7: one), and the last of several is not empty; `pad` is zero bytes up to the next multiple of 64 entries (an empty page to 64; kind 7 none), checked exactly. A full page is 63 523 B as an op. Sent only over a live link, or through a mailbox after 7 days without one. Never stored |

The parser checks `ver`, the kind (1 to 20; to 22 from step 6b), `1 ≤ counter < SYNC_COUNTER_MAX`, a non-zero `device_id`, `len` equal to the rest, and each body's own rules; it rejects trailing bytes. The receiver rules that need state (§4.2) are `hp-identity`'s.

- **`BackupPiece`** (§6.1): `ver (1) = 0x02 ‖ index (1) ‖ count (1, 1..=BACKUP_PIECES_MAX) ‖ data`, at most `BACKUP_PIECE_MAX`. Every piece but the last is full (`BACKUP_PIECE_DATA_MAX` = 7 197 B of data); the last is not empty. Joining refuses a missing, repeated or mismatched piece.

- **`AccountBackupV2`** (§6.2): `ver (1) = 0x02 ‖ seq (8, 1..SYNC_COUNTER_MAX) ‖ seq_device (16, non-zero) ‖ made_week (4) ‖ body_len (4) ‖ body ‖ pad` (the header is 33 B; §6.1 says what the first three are), where `body` is counted sections, each `section (1) ‖ count (2) ‖ entries`, and `pad` is zero bytes up to the next multiple of `BACKUP_V2_STEP`. The parser requires every pad byte to be zero and the total to be exactly the next multiple of the step (one backup, one encoding). Sealed as §6.2 says, with no week in the associated data. Sections, each once and in this order: 1 own address key set (count 1, as `OwnAddressKeySet`, 342 B), 2 contacts, 3 blocks (`account_id ‖ blocked_ms ‖ source`), 4 mailboxes (own mailbox rows, at most 5, distinct slots), 5 reusable invites (invite rows, kind 2 only), 6 invite prekeys (as `InvitePrekey`), 7 settings, 8 `manifest_floor (8)` (count 1), 9 `left_out (4)` (count 1). A contact: `account_id (32) ‖ name_len (1) ‖ name ‖ nick_len (1) ‖ nickname ‖ flags (1: 1 verified, 2 has reintro_secret) ‖ AddressKeySet (310) ‖ device_count (1, 1..=8) ‖ device_id (16) × device_count (distinct, non-zero) ‖ reintro_secret (32, non-zero, if flag 2)`. Names are length-prefixed here, since the whole blob is padded. *Provisional, for orch.*
- **`AddressKeySet`** (M1a §8.4) gains `beacon_pub (32)` (§6.3), appended before its 2 trailing zero bytes, so it grows from 278 to 310 B, and its format byte goes from `OBJECT_FMT_V1` to `AKS_FMT_V2` = 0x02. A format-1 set (the 278-byte layout) is refused with `UnknownFormat`, so an old set is never read at the new offsets; format 1 was never released. Every record that carries one grows by 32 B: `OwnAks`, `ContactAks`, `AksUpdate` and the backup's contacts. The account's own set also travels with its `beacon_seed (32)`, which never goes to a contact: in `OwnAks`, in `AksUpdate`, in the link transfer and in backup section 1, each as `AddressKeySet (310) ‖ beacon_seed (32)`. `beacon_pub` must equal the public key made from `beacon_seed`; a decoder that has both checks it (`hp-identity` does, in constant time, when it loads an own row). A zero `beacon_pub` or `beacon_seed` is rejected. In the store, an own row seals the own set and a contact's row the set. **It grew once more** *(§4.3; written down here on 2026-12-28, the reference implementor's question 18)*: `manifest_version (8, u64 BE, ≥ 1)`, the version of the own manifest that the set was made under, follows `aks_version`. So a set is 318 B, an own set 350 B, and the format byte is `AKS_FMT_V3` = 0x03; formats 1 and 2 are refused, and the sizes above are those of format 2. The whole layout: `suite 0x02 (1) ‖ fmt 0x03 (1) ‖ aks_version (8) ‖ manifest_version (8) ‖ effective_epoch (8) ‖ tag_key (32) ‖ addr_key (32) ‖ intro_permitted (1) ‖ intro_key (32) ‖ mbox_count (1) ‖ 5 × mbox_key (32) ‖ beacon_pub (32) ‖ 0x0000`, so `beacon_pub` is at 284..316.
- **`ObjectRef`** (65 B): `object_key (32) ‖ object_hash (32, BLAKE3 of the sealed object) ‖ piece_count (1, 1..=MANIFEST_OBJECT_PIECES_MAX)`. `object_key` is non-zero.
- **`AccountBeacon`** (the BEP-44 value, §6.3): `nonce (24) ‖ XChaCha20-Poly1305(plain)`, with AD = `0x02 ‖ 0x10 ‖ epoch_be8`, where `plain` = `ver (1) = 0x01 ‖ manifest_version (8) ‖ ObjectRef (65) ‖ anchor_count (1, 0..=3) ‖ anchors (as the presence record's anchor entries, M0 §6.7) ‖ zeros`, padded to `BEACON_VALUE_LEN` (512 B); `manifest_version` is non-zero and every pad byte is zero. The sealed value is 552 B, within BEP-44's 1 000 B.
- **`ManifestObject`** (§6.3): `nonce (24) ‖ XChaCha20-Poly1305(object_key, plain)`, with AD = `0x02 ‖ 0x11 ‖ account_id (32)`, where `plain` = `ver (1) = 0x01 ‖ manifest_len (4) ‖ manifest ‖ count (1, = the manifest's devices) ‖ (record_len (4) ‖ prekey record) × count`, in the manifest's device order (each record's `device_id` is that device's; `record_len` is `PREKEY_RECORD_LEN` for now). The sealed object is at least one device's size and at most `MANIFEST_OBJECT_MAX`; a fetcher refuses pieces whose count is not the `ObjectRef`'s `piece_count`. It is cut into pieces in the `BackupPiece` format (§6.1), piece `i` under `object_tag(i)`.
- **`ReintroNotice`** (§6.3): `suite (1) = 0x02 ‖ ver (1) = 0x02 ‖ nonce (24) ‖ XChaCha20-Poly1305(manifest_version (8, non-zero) ‖ ObjectRef (65) ‖ anchor_count (1, 0..=3) ‖ anchors ‖ zeros)`, the plaintext padded with zeros to three anchors (`REINTRO_NOTICE_PLAIN_LEN` = 224 B), so every notice is `REINTRO_NOTICE_LEN` = 266 B and the anchor count does not show in its size (*provisional, for orch*: it costs nothing, since a fragment is as long anyway), under `derive_key(REINTRODUCE, reintro_secret)`, with AD = `0x02 ‖ 0x02 ‖ sender account_id (32) ‖ recipient account_id (32)`, so it cannot be reflected to its sender or replayed to another contact. The nonce is random. A notice replayed to the same contact can only point at a manifest that contact has already seen, or an older one, and the higher version wins (M1a §5.3), so a replay changes nothing. It is exactly one Fragment of type `0x16` (M1b §6.4; `count = 1`, `total_len = 266`; a parser refuses more) in one message-kind bundle with postage, addressed like a content chunk (slot 0 the account tag, slots 1 to 3 the mailbox tags; §0 V11). `ver = 0x01` (the earlier `Reintroduce`) is retired and accepted nowhere; it was never released.
- **Reintroduction handshake** on `CHANNEL_REINTRO = 0x04`, with the M4 net-message part header (§6.3). Each body is `ver (1) = 0x01 ‖ fields`. A wrong size, an unknown type or an unknown `ver` ends the handshake on that link with no answer.
  *In parts* (the reference's Q-RP-1 to 8; orch, 2026-12-29): each part is one link-control frame (type `0x05`) of an M link, with the body `0x04 ‖ msg_type (1) ‖ msg_seq (2) ‖ part (2) ‖ parts (2) ‖ data`.
  - *One way to cut a message:* every part but the last holds 995 B (`FRAME_M_CAP` − 8), the last 1 to 995 B. Only a `ReintroAnswer` may have more than one part, and at most 8.
  - *`msg_seq`* counts this channel's messages of one direction of a link, from 0. It only says which parts belong together: a receiver does not check where it begins, nor that none is missing.
  - *What ends the handshake, and never the link:* a part out of order or twice, a part of another `ReintroAnswer` in between, a wrong number of parts, a part without data or not full in the middle, an unknown type. (M2 §6.1, by which a gap closes the link, is for the route channel: its state would be wrong afterwards.)
  - *What may come between two parts of an answer:* frames of other channels, bundles, and the one-part messages of a handshake the other way, since both ends can be restored devices. Each is taken by itself.
  - *A message that nobody waits for* changes nothing: a `ReintroProof` without an own hello, an offer without an own proof, an answer without an own offer. A hello is always looked at, and one that fits begins C's side anew.
  - S links don't carry the handshake, and on a LAN link nothing of the channel is looked at.

| type | Name | Way | Fields after `ver` | Body |
|---|---|---|---|---|
| `0x01` | `ReintroHello` | R → C | `nonce_R (16) ‖ probe (16)` | 33 B |
| `0x02` | `ReintroProof` | C → R | `nonce_C (16) ‖ mac_C (32)` | 49 B |
| `0x03` | `ReintroOffer` | R → C | `mac_R (32) ‖ ObjectRef (65)` | 98 B |
| `0x04` | `ReintroAnswer` | C → R | `mac_A (32) ‖ setup_len (4) ‖ setup`; `setup_len = 0` means "already have a session"; otherwise exactly `SETUP_CONTACT_LEN` (7 176 B since the cover, M1b §6.4; 7 184 B before), one contact-mode M1b setup, parsed in full | 37 B or 7 213 B |

The type travels only in the part header, as on the device-link channel (`hp-wire::reintro`). `REINTRO_MSG_MAX` = 7 213 B; a body over it is refused before parsing. *Provisional, for orch:* the setup is fixed to the contact mode, the only one made from a prekey record, so its size is one of two values.


### 7.5 New constants (`hp-wire/src/consts.rs`)

None of the HLD §17 constants changes. New ones: the owner decided those marked §17 (Q7); the others are implementation constants, confirmed by orch on 2026-12-16:

| Constant | Value | Kind |
|---|---|---|
| `LINK_CODE_LIFETIME` | 10 min | §17 (owner) |
| `LINK_CONFIRM_TIMEOUT` | 2 min | implementation |
| `LINK_TRANSFER_IDLE` | 30 s | implementation |
| `LINK_BAD_HELLO_MAX` | 8 (shows `CodeAttacked`; never burns) | implementation |
| `LINK_HELLO_RATE` | 4 per second per link | implementation |
| `LINK_SAS_DIGITS` | 6 | §17 (owner) |
| `HISTORY_RESUME` | 5 min | implementation |
| `SETUP_HOLD_MAX` | 64 places for setups that opened without a session, at most one per (account, claimed device), each for `HISTORY_RESUME` (§2.5 step 6) | implementation (orch, 2026-12-17) |
| `SETUP_HOLD_PER_SENDER` | 16 of these places per sending contact, by the account of the bound link the setup came on (§2.5 step 6) | implementation (orch, 2026-12-17) |
| `START_SETUP_CONTACTS_PER_TICK` | 8 contacts the session rule's start check looks at per engine tick of 250 ms (§2.5 step 6) | implementation (*provisional, for orch*) |
| `MAILBOX_OWNER_IDLE` | 60 d | §17 (owner) |
| `MAILBOX_UNNAMED_FOR` | 7 d until a duty ends whose key the owner's newer sets don't name (§5.4) | implementation (orch, 2026-12-23) |
| `BACKUP_V2_MAX` | 512 KiB (the owner, 2026-12-12: "double") | §17 (owner) |
| `BACKUP_V2_STEP` | 16 KiB | implementation |
| `BACKUP_PIECE_MAX` | 7 200 B (= `INVITE_BUNDLE_MAX`; one `BundleReply`) | implementation |
| `BACKUP_PIECES_MAX` | 73 (follows from the two above) | implementation |
| `BACKUP_FULL_REPOST` | 28 days: an unchanged backup is posted in full again (§6.1) | implementation |
| `RESTORE_BEACON_HOLD` | 31 days: the old key set's beacon and tags after a restore (§6.3); also the manifest object's hold at an anchor, renewed while in use | §17 (the owner's, Q9, 2026-12-12) |
| `REINTRO_PARALLEL` | 32 contacts at once (the restore's pull and push) | implementation |
| `BEACON_VALUE_LEN` | 512 B (the sealed `AccountBeacon` is 552 B) | implementation |
| `BEACON_ACK_WAIT` | 2 min: no acknowledgement, so read the beacon (§6.3, case c) | implementation |
| `MANIFEST_OBJECT_MAX` | 96 KiB (8 devices: 86 663 B), so 14 pieces at most | implementation |
| `MANIFEST_OBJECT_PIECES_MAX` | 14 (`MANIFEST_OBJECT_MAX` in pieces of `BACKUP_PIECE_MAX`) | implementation |
| `BEACON_ALERT_WAIT` | 10 min: own sync's grace before the beacon alert (§3.6) | §17 (the owner's, Q9, 2026-12-12) |
| `HISTORY_TAIL` | 50 messages per conversation per round (§2.7) | implementation |
| `SYNC_TOMBSTONE` | 90 d | implementation |
| `SYNC_COUNTER_MAX` | 2⁶³ | implementation |
| `SYNC_COUNTER_JUMP` | 2³² | implementation |
| `SYNC_KEY_HASH_LEN` | 8 B (§4.4; step 6b) | implementation |
| `SYNC_DIGEST_LEN` | 16 B (§4.4; step 6b) | implementation |
| `SYNC_LIST_MAX` | 1 984 entries per `SyncList` page, 31 × 64 (§4.4; step 6b) | implementation (orch, 2026-12-16) |
| `SYNC_LIST_PAD` | 64 entries: every `SyncList` page except kind 7's is padded to a multiple of it (§4.4; step 6b) | implementation (orch, 2026-12-16) |
| `SYNC_LIST_MAILBOX_AFTER` | 7 d without a live link before a list may go through a mailbox (§4.4; step 6b; name provisional) | implementation (orch, 2026-12-16) |
| `SYNC_RESEND_MAX` | 256 ops re-sent per round (§4.4; step 6b) | implementation (orch, 2026-12-16) |
| `SYNC_DIGEST_EVERY` | 1 day (§4.4; step 6b) | implementation (orch, 2026-12-16) |
| `SYNC_DIGEST_GAP` | 1 h: one digest per peer device, one list round per kind per peer (§4.4; step 6b) | implementation (orch, 2026-12-16) |
| `HAVE_IDS_MAX` | 40 ids per `HAVE_IDS` (= the `GAP_REQUEST` limit; §4.5; step 6b) | implementation |
| `HAVE_IDS_EVERY` | 1 day: one `HAVE_IDS` per conversation at most this often (§4.5; step 6b) | implementation |
| `RULE_B_RESEND_MAX` | 500 messages re-sent per dropped-device manifest per conversation (§4.5; step 6b) | implementation |
| `MBOX_HANDOVER_SKIP` | 4 bundles (ordering only; never adds waiting) | implementation (Q5 rules) |
| `MBOX_EXPIRY_JITTER` | 6 h | implementation (Q5 rules) |
| `MAILBOX_CHOICE_EVERY` | 1 day (§5.2; step 6d) | implementation |
| `MAILBOX_UNCHECKED_QUOTA` | 1 MiB for each owner, out of its `MAILBOX_QUOTA_PER_OWNER`: bundles whose slot 0 the mailbox can't check (§5.4) | implementation |
| `MAILBOX_ANSWER_WAIT` | 72 h: an unanswered ask counts as `full` (§5.2) | implementation |
| `MAILBOX_ACCEPT_WITHIN` | 6 d = `MAILBOX_UNNAMED_FOR` less a day: an `accept` for an older ask does not count, and the mailbox is asked again (§5.2) | implementation (orch, 2026-12-24) |
| `MAILBOX_ANSWER_SKEW` | 1 d: an `accept` sent longer than this before the ask belongs to an older one (§5.2) | implementation (orch, 2026-12-26) |
| `MAILBOX_UNREACHABLE` | 72 h: a silent contact is not chosen, a silent mailbox is replaced (§5.2, ALGORITHMS §10) | implementation |
| `MAILBOX_FULL_FOR` | 1 day: a `full` contact is not chosen again (§5.2; step 6d) | implementation |
| `MAILBOX_SEEN_SYNC_EVERY` | 1 day: a duty's newest owner sighting goes to own devices (§5.4; step 6d) | implementation |
| `MAILBOX_FREE_DISK_EVERY` | 1 h: the free disk is read for the mailbox cap (§5.4; step 6d) | implementation |
| `PAIR_SLOTS`, `PAIR_SLOT_LEN` | 8 slots of 16 B in a pair frame (§4.6) | implementation (orch, 2026-12-23) |
| `PAIR_KEYS_HELD` | 2 keys for each own other device (§4.6) | implementation (orch, 2026-12-23) |
| `PAIR_TRIES` | 14 = 2 × 7 keyed hashes for each frame checked (§4.6) | implementation (follows) |
| `PAIR_KEY_ROTATION` | 7 days (§4.6) | implementation (orch, 2026-12-23) |
| `PAIR_KEY_REPEAT` | 1 day: a key not confirmed yet is sent again (§4.6); the wait doubles while nothing comes from that device | implementation (orch, 2026-12-23) |
| `PAIR_KEY_REPEAT_MAX` | 8 days: the longest such wait (§4.6) | implementation (orch, 2026-12-23) |
| `PAIR_FRAME_EVERY` | 15 min (§4.6) | implementation (orch, 2026-12-23) |
| `PAIR_CHECK_RATE` | 4 pair frames checked a second on a link (§4.6) | implementation (orch, 2026-12-23) |
| `LEAVE_RECEIPT_DAYS` | days 0, 1, 2, 4, 8, 16 and 29 after a leave (§3.4) | implementation (orch, 2026-12-23) |
| `DEVICE_LABEL_MAX` | 32 B | implementation |
| `INVITE_LABEL_MAX` | 64 B (an invite's label in a state record) | implementation |
| `REACTION_EMOJI_MAX` | 255 B (a reaction in a history record) | implementation |
| `LINK_OFFER_TIMEOUT` | 20 s (§2.6; was named `LINK_DIAL_TIMEOUT`) | implementation |
| `LINK_DIGIT_TRIES` | 3 | implementation |
| `HISTORY_TXN_RECORDS` | 500 | implementation |
| `HISTORY_AHEAD_MAX` | 4 MiB | implementation |
| `DEVLINK_SEALED_PLAIN_MAX` | 60 KiB (§7.2) | implementation |
| `DEVLINK_STATE_PAD_STEP` | 64 KiB (§2.5) | implementation |

### 7.6 New labels (`hp_crypto::labels`)

`hushpeer/v1/devlink/commit`, `…/devlink/hello`, `…/devlink/key`, `…/devlink/mac-n`, `…/devlink/mac-e`, `…/devlink/seal-en`, `…/devlink/seal-ne`, `…/devlink/sas`, `…/devlink/resume`, `…/devlink/resume-id`, `…/devlink/resume-key`, `…/devlink/resume-node` (§2.7), `hushpeer/v1/identity/reintroduce`, `hushpeer/v1/identity/reintro-secret`, `hushpeer/v1/identity/backup-piece` (§6.1), `hushpeer/v1/identity/beacon`, `…/identity/beacon-blind`, `…/identity/beacon-seal`, `…/identity/manifest-object`, `…/identity/reintro-link` (§6.3), `hushpeer/v1/sync/key-hash` (`SYNC_KEY_HASH`), `…/sync/digest` (`SYNC_DIGEST`) (§4.4; step 6b). Each is added to `labels::ALL` and to the label uniqueness test.

### 7.7 Migrations

**Main database, migration 8:**

```sql
ALTER TABLE device_self ADD COLUMN label TEXT;
ALTER TABLE contact ADD COLUMN reintro_secret_sealed BLOB;   -- §6.3; NULL for contacts made before migration 8
CREATE TABLE join_secret (id INTEGER PRIMARY KEY AUTOINCREMENT, inviter_account BLOB NOT NULL CHECK (length(inviter_account) = 32),   -- §6.3 (in place, 2026-12-28): the joiner's reintro_secret of each
  setup_id BLOB NOT NULL UNIQUE CHECK (length(setup_id) = 16), secret_sealed BLOB NOT NULL, ver INTEGER NOT NULL DEFAULT 1);   -- request not answered yet, at most 4 for an inviter; sealed as its contact column
ALTER TABLE contact ADD COLUMN claimed_account_id BLOB CHECK (claimed_account_id IS NULL OR length(claimed_account_id) = 32);   -- M1a §6.9 (in place, 2026-12-24): the account an unproven contact claims to be
CREATE TABLE held_content (          -- M1a §6.9 (in place): what an unproven session brought, until its claim is proven
  session_id BLOB NOT NULL REFERENCES session(session_id) ON DELETE CASCADE, n INTEGER NOT NULL,   -- n: the order of arrival
  content_sealed BLOB NOT NULL, arrived_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (session_id, n));
CREATE TABLE own_device (            -- labels and last sight of own devices (synced)
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),
  label TEXT, last_seen_ms INTEGER, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE sync_clock (id INTEGER PRIMARY KEY CHECK (id = 1), counter INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE sync_lww (              -- newest op applied per key (§4.2)
  kind INTEGER NOT NULL, key BLOB NOT NULL, counter INTEGER NOT NULL,
  device_id BLOB NOT NULL CHECK (length(device_id) = 16), tombstone_until_ms INTEGER,
  undoes BLOB,                       -- step 6b (§4.4), in place: kind 6 only, the named Block's counter (8, BE) ‖ device_id (16)
  blocked_ms INTEGER, source INTEGER, -- §4.3 (in place): kind 5 only, the Block's body, the same on every device
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (kind, key),
  CHECK ((kind = 6) = (undoes IS NOT NULL)), CHECK (undoes IS NULL OR length(undoes) = 24),
  CHECK ((kind = 5) = (blocked_ms IS NOT NULL)), CHECK ((kind = 5) = (source IS NOT NULL)), CHECK (source IS NULL OR source IN (1, 2, 3)),
  CHECK (kind NOT IN (5, 6) OR length(key) = 56));   -- a Block's own op id, or the Block an Unblock names, after the account
-- step 6b (§4.4; not yet on main), in migration 8 in place:
ALTER TABLE account ADD COLUMN sync_hash_key_sealed BLOB;  -- 32 B sync_hash_key, sealed under the device key; made at creation, linking and restore
CREATE TABLE sync_pending (          -- an op that has not yet left for an own device; no op bytes
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),
  kind INTEGER NOT NULL CHECK (kind BETWEEN 1 AND 20), key BLOB NOT NULL CHECK (length(key) >= 1),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (to_device, kind, key));
CREATE TABLE sync_gone (             -- a deletion older than SYNC_TOMBSTONE, shrunk to key_hash and op id, kept for good
  kind INTEGER NOT NULL CHECK (kind IN (4, 5, 6, 11)),   -- ContactRemoved, InviteRevoked; a Block and its Unblock, or a lone Unblock (§4.3)
  key_hash BLOB NOT NULL CHECK (length(key_hash) = 8), counter INTEGER NOT NULL CHECK (counter >= 1),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (kind, key_hash, counter, device_id));
CREATE TABLE sync_mark (             -- §4.3 (in place, Q-S19): an Unblock row (kind 6, by its key) that own device
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),   -- to_device has not yet shown it holds: it may not shrink to sync_gone
  key BLOB NOT NULL CHECK (length(key) = 56),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (to_device, key));
CREATE TABLE manifest_publish_pending (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE link_setup_pending (id INTEGER PRIMARY KEY CHECK (id = 1),   -- §2.5 step 6 (in place, orch 2026-12-21): this device was
  ver INTEGER NOT NULL DEFAULT 1);   -- linked and its session set-ups are not in the outbox yet; written with its account, cleared by their commit
-- step 6b (§4.5; not yet on main), in migration 8 in place: forwards to a new own device (rule A), re-sends (rule B)
CREATE TABLE forward_device (device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16), since_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);   -- own devices whose forwarding started, once each
CREATE TABLE forward_watch (         -- per new own device and contact device
  new_device BLOB NOT NULL, account_id BLOB NOT NULL, device_id BLOB NOT NULL, since_ms INTEGER NOT NULL,
  manifest_msg BLOB,                 -- the MANIFEST object's message id sent to that contact
  acked_ms INTEGER,                  -- NULL: forward at once; else offer ids for BUNDLE_MAX_LIFETIME_MAILBOX after the ack
  offered_ms INTEGER NOT NULL DEFAULT 0,
  days INTEGER NOT NULL DEFAULT 0,   -- B7: upkeep days since the start, or since the ack; the window, in days
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (new_device, account_id, device_id));
CREATE TABLE forward_day (id INTEGER PRIMARY KEY CHECK (id = 1),   -- B7: the upkeep tick that last counted a day
  last_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE forward_offer (new_device BLOB NOT NULL, account_id BLOB NOT NULL, message_id BLOB NOT NULL,
  received_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (new_device, account_id, message_id));
CREATE TABLE forward_out (           -- kind 1 a forward to an own device, 2 an own message to a contact device, 3 one to an own device
  kind INTEGER NOT NULL CHECK (kind IN (1, 2, 3)), to_account BLOB NOT NULL, to_device BLOB NOT NULL,
  conv_account BLOB NOT NULL, message_id BLOB NOT NULL, until_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (kind, to_account, to_device, message_id));
CREATE TABLE own_pair_key (          -- §4.6: the keys this device shares with each own other device, the newest two
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  made_ms INTEGER NOT NULL, key_sealed BLOB NOT NULL,       -- 32 B under the device key; row_key = device_id ‖ u64(made_ms)
  confirmed INTEGER NOT NULL CHECK (confirmed IN (0, 1)),   -- the other end has shown that it holds it
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (device_id, made_ms));
CREATE TABLE identity_due (          -- a device that had no session when an identity object was sent gets the current one later
  to_account BLOB NOT NULL, to_device BLOB NOT NULL, what INTEGER NOT NULL CHECK (what IN (7, 16, 17, 18, 22)),   -- the content type; READ (7): own devices only; MAILBOX_ASK (22): contacts only; to_device zeros: every device of a contact without a manifest here (§6.3 step 3)
  since_ms INTEGER NOT NULL DEFAULT 0,   -- READ: the first one missed
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (to_account, to_device, what));
CREATE TABLE pending_receipt (       -- §4.1: a receipt whose message is not here yet
  conv_id BLOB NOT NULL, target BLOB NOT NULL, kind INTEGER NOT NULL CHECK (kind IN (2, 3, 4)),   -- 2 delivered, 3 read (the contact's), 4 read on an own device
  at_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (conv_id, target, kind));
ALTER TABLE conversation ADD COLUMN timer_base_s INTEGER;   -- §4.1: the chat's timer when this store was linked or restored
CREATE INDEX message_timer ON message (conv_id, graph_pos) WHERE content_type = 8;   -- §4.1: which timer a message was sent under
CREATE TABLE link_contact_device (account_id BLOB NOT NULL, device_id BLOB NOT NULL, until_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id));
-- in place (orch, issue #1, 7977809607): outbox is rebuilt as it was, with out_id INTEGER PRIMARY KEY AUTOINCREMENT,
-- so that a row's number, by which the engine names it in memory, is never given twice
ALTER TABLE message ADD COLUMN acked INTEGER NOT NULL DEFAULT 0;   -- a routing ack from a device of the conversation's account
ALTER TABLE message ADD COLUMN stand_in_for BLOB;   -- B8: an EDIT shown in place of its missing target (the target's id)
CREATE INDEX message_stand_in ON message (conv_id, stand_in_for) WHERE stand_in_for IS NOT NULL;   -- looked up for every message that arrives or is copied
ALTER TABLE message ADD COLUMN edit_of BLOB;   -- the message an EDIT edits; the migration fills it for the edits already stored
ALTER TABLE message ADD COLUMN reply_to BLOB;   -- the message a REPLY answers; the migration fills it, and takes the copied text (M1b §9.2 before hp-wire 0.1.2) out of the replies already stored
CREATE INDEX message_reply_to ON message (conv_id, reply_to) WHERE reply_to IS NOT NULL;   -- the replies to give the app again when a message changes
CREATE INDEX message_edit_of ON message (conv_id, edit_of) WHERE edit_of IS NOT NULL;   -- a message's edits, when it is deleted, expires or is edited again
CREATE TABLE mailbox_own (           -- this account's mailboxes. row_key = u8(slot)
  slot INTEGER PRIMARY KEY CHECK (slot BETWEEN 0 AND 4),
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  key_sealed BLOB NOT NULL, state INTEGER NOT NULL,   -- 1 asked, 2 active (a released key moves to mailbox_key_held)
  dropped INTEGER NOT NULL DEFAULT 0,  -- step 6d, in place: 1: a newer own set dropped this key (§4.3)
  op_ms INTEGER,                       -- step 6d, in place: when another own device's op brought the row; NULL: made here (§4.3)
  accepted INTEGER NOT NULL DEFAULT 0, -- in place: 1: an accept has come since the newest ask (§5.2)
  asked_ms INTEGER NOT NULL, listen_until_epoch INTEGER, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE mailbox_key_held (      -- own mailbox keys kept after a release or a rotation (§5.2). row_key = u64(id)
  id INTEGER PRIMARY KEY, key_sealed BLOB NOT NULL,
  mode INTEGER NOT NULL CHECK (mode IN (1, 2)),   -- 1 listen (a released mailbox's key), 2 recognise only
  listen_until_epoch INTEGER,                     -- mode 1: last epoch in the interest filter
  hold_until_epoch INTEGER NOT NULL,              -- last epoch kept
  since_epoch INTEGER NOT NULL);                  -- when it took its mode; at a cap the oldest goes
CREATE TABLE mailbox_exclude (account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE mailbox_duty (          -- owners this account serves. row_key = owner account_id
  owner BLOB PRIMARY KEY CHECK (length(owner) = 32),
  key_sealed BLOB NOT NULL, slot INTEGER NOT NULL, accepted_ms INTEGER NOT NULL,
  last_owner_seen_ms INTEGER NOT NULL, state INTEGER NOT NULL,   -- 1 serving, 2 released
  quota INTEGER NOT NULL DEFAULT 104857600,   -- step 6d (Q-6d-2), in place: the asked quota, clamped; not synced
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE contact_presence (      -- ALGORITHMS §10 inputs, 14 days
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  hours BLOB NOT NULL CHECK (length(hours) = 42), meets BLOB NOT NULL CHECK (length(meets) = 14),
  unmetered BLOB NOT NULL CHECK (length(unmetered) = 42), ring_hour INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_state (          -- §6.1 (step 6e, in place): what the last post known here held, as digests
  id INTEGER PRIMARY KEY CHECK (id = 1),
  user_digest BLOB, drift_digest BLOB, pieces INTEGER,   -- 32 B, 32 B, the piece count; all NULL: linked, no post known yet
  seen_user BLOB NOT NULL,           -- the user digest that posts and other own devices' changes explain
  full_counter INTEGER,              -- the op of this device's last full post
  drift_since_ms INTEGER,            -- since when drift_digest is known to differ
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_heard (          -- §6.1 (step 6e, in place): another own device's change that no post is known to cover
  maker BLOB PRIMARY KEY CHECK (length(maker) = 16), counter INTEGER,   -- its last op; NULL: it came without one
  heard_ms INTEGER NOT NULL,         -- when the first of it was applied here
  known_counter INTEGER, known_device BLOB,   -- the highest full post known when the last of it was
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_post (           -- §6.1 (step 6e, in place): each own device's last BackupPosted op
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16), counter INTEGER NOT NULL,
  week INTEGER NOT NULL, posted_ms INTEGER NOT NULL,
  full_counter INTEGER, full_ms INTEGER,   -- its last full post
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_out (            -- §6.1 (step 6e, in place): the full post this device made last
  id INTEGER PRIMARY KEY CHECK (id = 1), counter INTEGER NOT NULL, device_id BLOB NOT NULL,   -- its op's id
  post_ms INTEGER NOT NULL, week INTEGER NOT NULL, user_digest BLOB NOT NULL, drift_digest BLOB NOT NULL,
  pieces INTEGER NOT NULL, sealed BLOB NOT NULL,
  announced INTEGER NOT NULL,        -- 1 once a mailbox confirmed it and its BackupPosted op is made
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_retag (id INTEGER PRIMARY KEY CHECK (id = 1), post_ms INTEGER NOT NULL,   -- §6.1: this device's retag under way
  from_week INTEGER NOT NULL, to_week INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_mailbox (        -- §6.1: the post each mailbox last confirmed to this device, and its week
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32), post_ms INTEGER NOT NULL,
  sent_ms INTEGER NOT NULL,          -- the time that names it there: post_ms, or a later one (a device whose clock is behind)
  week INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_none (           -- §6.1: the last full post made because this mailbox said "none" to a retag (the stand-in, 8116426101; in place). In no backup or device link's transfer
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  week INTEGER NOT NULL, post_ms INTEGER NOT NULL,         -- this device's week then, or when the mailbox last refused one; that post
  refused INTEGER NOT NULL DEFAULT 0 CHECK (refused IN (0, 1)),   -- 1: it said "none" to that post too
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE restore_state (id INTEGER PRIMARY KEY CHECK (id = 1),   -- §6.3 step 1 (step 6e, in place): the search under way
  deadline_ms INTEGER NOT NULL,
  seq INTEGER, seq_device BLOB, made_week INTEGER,   -- the blob the restore stands on; all NULL: none found yet
  base_sealed BLOB,                  -- that blob without the user's decisions, sealed with the store's sealer
  newer_sealed BLOB,                 -- a newer blob that waits for the account slot to be unlocked
  v1_blocks BLOB NOT NULL DEFAULT x'',   -- blocks only a version 1 copy brought: week (4, BE) ‖ account_id each
  ver INTEGER NOT NULL DEFAULT 1);   -- and CHECKs: the lengths; seq, seq_device, made_week and base_sealed together
CREATE TABLE restored_device (       -- §6.3 step 6 (step 6e, in place): the devices of the contacts a restore's blob brought, as the blob names them; they go
  account_id BLOB NOT NULL CHECK (length(account_id) = 32), device_id BLOB NOT NULL CHECK (length(device_id) = 16),   -- with the contact
  until_epoch INTEGER NOT NULL,            -- last epoch kept: RESTORE_BEACON_HOLD, as the blob's own key set
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id)) WITHOUT ROWID;
CREATE TABLE sync_tombstone_contact (account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  until_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE rotation_unsent (       -- own keys rotated whose notice to contacts is not yet in the outbox
  id INTEGER PRIMARY KEY CHECK (id = 1),
  spk_id INTEGER, aks_version INTEGER,
  aks_op INTEGER, mailbox_ops INTEGER, mailbox_asks INTEGER,   -- step 6d, in place: the set version that still owes it (§3.2)
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE own_aks_lag (           -- §4.3 (step 8): own devices not yet known to hold the own set that stands
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),
  tag_key_sealed BLOB NOT NULL,      -- the tag key of the set it last confirmed
  manifest_version INTEGER NOT NULL, -- the own manifest that set names
  sent_ms INTEGER,                   -- when the newest AksUpdate last went to it
  on_link INTEGER NOT NULL DEFAULT 0, -- in place: 1: it went on a live link alone, so no row of it is in the outbox
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE own_rebuild (           -- §4.3 (step 8): own devices with outbox rows built under an older own set
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),
  ver INTEGER NOT NULL DEFAULT 1);
ALTER TABLE outbox ADD COLUMN own_ref BLOB;   -- §4.3: what a row for an own other device carries
CREATE TABLE own_again (             -- §4.3: what goes to an own device again, sealed anew
  id INTEGER PRIMARY KEY,            -- in the order it first went
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),
  own_ref BLOB NOT NULL, until_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1, UNIQUE (to_device, own_ref));
-- §2.7 (in place; orch, issue #1, 8005789664): a history copy over a restart of either end. Never in
-- a backup or a device link's transfer. The secrets are sealed under the device key and go with the
-- end of the copy, of HISTORY_RESUME, or of either device.
CREATE TABLE history_out (           -- E: a copy to a device it linked. row_key = device_id
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),
  secret_sealed BLOB,                -- resume_secret, 32 B; NULL once the copy is over, while the device hasn't confirmed
  th_hs BLOB NOT NULL CHECK (length(th_hs) = 32),
  seen BLOB NOT NULL DEFAULT x'' CHECK (length(seen) % 16 = 0),   -- every nonce_N' it has answered
  port INTEGER NOT NULL,             -- E's LAN port at the link, which the code names
  what INTEGER NOT NULL CHECK (what IN (0, 1, 2, 3)),   -- 0 no history wanted, 1 wanted and not listed yet,
                                     -- 2 listed in history_out_conv, 3 it could not be listed
  max_rowid INTEGER NOT NULL DEFAULT 0,      -- 2: no message after this row belongs to the copy
  confirmed INTEGER NOT NULL DEFAULT 0 CHECK (confirmed IN (0, 1)),
  last_ms INTEGER NOT NULL,          -- the last ack (at first the commit point): HISTORY_RESUME runs from here
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE history_out_conv (      -- its conversations, and up to where N has each
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  rank INTEGER NOT NULL, conv_id BLOB NOT NULL CHECK (length(conv_id) = 16),
  sent INTEGER,                      -- how many of its messages N has; NULL: not its row either
  last_received_ms INTEGER, last_sent_ms INTEGER,   -- the place of the last of them in the copy's order
  last_id BLOB CHECK (last_id IS NULL OR length(last_id) = 8),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (device_id, rank));
CREATE TABLE history_in (            -- N: its copy. Written with its account, gone with the copy's last commit
  id INTEGER PRIMARY KEY CHECK (id = 1),
  secret_sealed BLOB,                -- resume_secret, 32 B; NULL: the copy ended before its end, and the history isn't whole
  th_hs BLOB NOT NULL CHECK (length(th_hs) = 32),
  from_device BLOB NOT NULL CHECK (length(from_device) = 16),   -- E
  e_node BLOB NOT NULL CHECK (length(e_node) = 32),             -- E's LAN identity at the link
  e_node_again BLOB NOT NULL CHECK (length(e_node_again) = 32), -- and after a restart of its app
  hints BLOB NOT NULL,               -- the code's addresses, each as in a code
  upto INTEGER NOT NULL DEFAULT 0, conversations INTEGER NOT NULL DEFAULT 0,
  last_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
-- a message that the copy wrote: 1 + its position in E's graph, which graph_pos keeps only until N
-- orders the conversation itself; 0: not copied. The last commit needs both
ALTER TABLE message ADD COLUMN copied INTEGER NOT NULL DEFAULT 0;
CREATE TABLE held_setup (            -- §2.5 step 6: a setup held until its device is listed
  setup_id BLOB PRIMARY KEY CHECK (length(setup_id) = 16),
  setup_sealed BLOB NOT NULL, arrived_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE prekey_waiting (        -- M1a §5.4: a prekey record that came before its manifest
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  created_s INTEGER NOT NULL, record_sealed BLOB NOT NULL, received_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id));
ALTER TABLE session ADD COLUMN quiet_days INTEGER CHECK (quiet_days IS NULL OR quiet_days >= 0);   -- M1b §3.7 rule 2
CREATE TABLE session_day (id INTEGER PRIMARY KEY CHECK (id = 1),   -- the tick that last counted a day on quiet_days
  last_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE session_number (        -- M1b §3.7 rules 1 and 7: per peer device
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  highest INTEGER NOT NULL CHECK (highest >= 0), renew INTEGER NOT NULL DEFAULT 0 CHECK (renew IN (0, 1)),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id));
CREATE TABLE identity_sent (         -- M1a §5.4: own identity objects that a contact's device never said it has
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  ctype INTEGER NOT NULL CHECK (ctype IN (16, 17, 18)),
  message_id BLOB NOT NULL CHECK (length(message_id) = 8),
  sends INTEGER NOT NULL DEFAULT 1 CHECK (sends IN (1, 2)), shown INTEGER NOT NULL DEFAULT 0 CHECK (shown IN (0, 1)),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id, ctype));
-- the main commit and the identity ops (review point B1, orch's rulings; in place). row_key = u64_be(id) ‖ u8(op) ‖ peer ‖ u8(ctype) ‖ from_device (if set)
CREATE TABLE identity_pending (
  id INTEGER PRIMARY KEY CHECK (id >= 1),
  op INTEGER NOT NULL DEFAULT 0 CHECK (op IN (0, 1, 2, 3, 4, 5, 6)),   -- 0 a control object, 1 a contact request, 2 a peer's acknowledgement, 3 a request on a reusable link the user accepted, 4 a contact's mailbox object, 5 a mailbox object owed to peer, 6 a contact's ReintroNotice (§6.3 case e; in place)
  peer BLOB NOT NULL CHECK (length(peer) = 32),            -- ops 1 and 3: zeros
  ctype INTEGER NOT NULL CHECK ((op = 0 AND ctype IN (16, 17, 18)) OR (op IN (1, 2, 3, 6) AND ctype = 0) OR (op IN (4, 5) AND ctype IN (22, 23, 24))),   -- MANIFEST, PREKEY, ADDRESS_KEY_SET; MAILBOX_ASK, MAILBOX_ANSWER, MAILBOX_RELEASE
  from_device BLOB CHECK (from_device IS NULL OR (op = 0 AND length(from_device) = 16)),
  payload_sealed BLOB NOT NULL,
  sends INTEGER NOT NULL DEFAULT 0 CHECK (sends BETWEEN 0 AND 7 OR (sends = 8 AND op = 5)),   -- 1 own identity, 2 join queue, 4 the request's acknowledgement, 8 the object itself (op 5)
  tries INTEGER NOT NULL DEFAULT 0 CHECK (tries >= 0),     -- the starts at which the op was begun and not ended (the stand-in, 8116426101; in place)
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE beacon_object (         -- §6.3 step 2: this account's manifest object as its anchors hold it. None of the four beacon tables is in a backup or a device link's transfer
  id INTEGER PRIMARY KEY CHECK (id = 1), manifest_version INTEGER NOT NULL,
  content_hash BLOB NOT NULL CHECK (length(content_hash) = 32),   -- of the ManifestObject: another one is made when it changes
  key_sealed BLOB NOT NULL,          -- object_key; row key u8(1)
  object BLOB NOT NULL,              -- the sealed ManifestObject
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE beacon_read (           -- §6.3: when a contact's beacon was last read, and the last object taken from it
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32), read_ms INTEGER NOT NULL,
  object_hash BLOB CHECK (object_hash IS NULL OR length(object_hash) = 32), ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE beacon_old (            -- §6.3 step 3: a restore's set v, published under until then and only while the set with beacon key with_pub stands
  aks_version INTEGER PRIMARY KEY, until_epoch INTEGER NOT NULL,
  with_pub BLOB NOT NULL CHECK (length(with_pub) = 32), ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE beacon_alert (          -- §3.6: the newest own manifest the user was told of
  id INTEGER PRIMARY KEY CHECK (id = 1), manifest BLOB NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
```

`prekey_waiting` (M1a §5.4, "A record that comes before its manifest", added in place): the sealed value is the record's bytes as received, under the row key `account_id ‖ device_id`. A row is written by `receive_prekey`, at most `MANIFEST_MAX_DEVICES` per account, and deleted in the transaction of the manifest that checks it, after `SPK_ROTATION`, with its contact, on a block, or when its device is revoked.

`own_aks_lag` and `own_rebuild` (step 8, added in place): §4.3. The sealed value of `own_aks_lag` is the 32 B `tag_key`, under the row key `device_id`. Both rows go when the device is revoked, and so do its rows in `own_again`, which otherwise last for `BUNDLE_MAX_LIFETIME_MAILBOX`. `own_ref` (node-local) is one byte for the kind and the reference: 1 a new session, 2 an own message and 3 a forward (the contact's `account_id` ‖ `message_id`), 4 a sync op (kind ‖ key, §4.4), 5 an offer or gap request (content type ‖ `account_id` ‖ ids), 6 the own manifest and its devices' prekey records, 7 a digest or list, 8 a pair key or its confirmation (§4.6; the maker sends what is not confirmed again). A newly linked device starts with neither: what it sends to a device that is still behind reaches it once that device has the new set from another own device. A restore (§6.3) must write a row for each device it keeps and whose set it replaces.

`session.quiet_days` and `session_day` (M1b §3.7 rule 2, added in place; orch, 7972740741): the days counted on a session since its peer device sent its newest message in another one, `NULL` while it did not, and the tick that last counted one. Not secret: both only say when a session was last used, as `last_recv_ms` does.

`session_number` (M1b §3.7 rules 1 and 7, added in place; orch, 7980649143 and 7981283274): `highest` is the greatest number of any session this device had with that peer device, `renew` says that the next envelope there goes in a new session. A row is written in the commit that adds the session, and deleted with the contact (but not while a join under way keeps a session with that device), on a block, or when the device is revoked. It isn't deleted with a session. Not secret: a number is about the time a session was started. A store without the row counts from the numbers of the sessions it holds; those made before have 0.

`fragment.first_ms` (M1b §6.4, added in place; orch, 8014992807): when the first fragment of the row's object came; the object ends `FRAGMENT_OBJECT_LIFE` after it. For rows from before it is their `arrived_ms`.

`identity_sent` (M1a §5.4, "Until the contact has it", added in place; orch, 7980649143): the id of the newest own manifest (`ctype` 16), prekey record (17) and address key set (18) sent to a contact's device that no receipt came for; `sends` 2 once it went again, `shown` 1 once the device has shown since the last sending that it is there. Not secret: the object itself is a row of `message`.

`held_setup` (the L1 hold, added in place): the sealed value holds the claimed account and device, the setup's object id, fragment count and tag, its arrival, the account of the bound link it came on (if any) and the setup's bytes; the setup id is computed again from the bytes on load and must match the key. The row is written in the commit that takes the setup's last fragment and deleted in the commit that opens or drops it.

`leave_receipt` (§3.4, added in place at the end; orch, 8005355588): on a device that stays, the receipts for an own device that left: the tag and the day of each, its envelope, its finished bundle without postage and its expiry. Nothing in it is secret. `released` is 1 once its `outbox` row was written; the row stays until its expiry, so that a stop before the bundle is stored gives the same bundle.

```sql
CREATE TABLE leave_receipt (
  tag BLOB PRIMARY KEY CHECK (length(tag) = 8),   -- the leaver's device tag of its day: slot 0
  leaver BLOB NOT NULL CHECK (length(leaver) = 16),
  envelope BLOB NOT NULL CHECK (length(envelope) = 400),
  bundle BLOB NOT NULL CHECK (length(bundle) = 480),
  due_ms INTEGER NOT NULL, expires_ms INTEGER NOT NULL,
  released INTEGER NOT NULL DEFAULT 0 CHECK (released IN (0, 1)),   -- 1: it is in the outbox, or was
  ver INTEGER NOT NULL DEFAULT 1);
```

`rotation_unsent` (the upkeep, reviewer's point B4, added in place): `spk_tick` and `rotation_tick` set the new prekey's id or set's version in the rotation's own transaction, and the commit that writes the notices' `outbox` rows clears exactly that value. While a value is set, the upkeep sends the record or set again to every final contact, so a stop between the two commits loses nothing. A value that no longer names the newest prekey or the current own set (a newer rotation, a revocation or a restore came since) is never sent and is cleared.

`identity_pending` (the PC agent's review of step 6, point B1, issue #1 comment 7801677280; orch's ruling 7804116956; added in place). The engine's main commit (M3 §5.2) stores a bundle's session state, which marks its envelope as seen; a received `MANIFEST`, `PREKEY` or `ADDRESS_KEY_SET` was applied only after it, by the identity op in its own transaction. A stop in between lost the object for good: the bundle came again but was a duplicate, so a contact's revocation (a stolen device kept in its stored manifest), prekey record or address key set, or an own other device's manifest or record (step 6a), stayed unapplied until the next one. Now:
- The main commit writes each such object (a contact's, or an own other device's from the own conversation) to `identity_pending`, with the peer account, the type and the sending device the op is given (§4.3's rule for sets; step 6a's for own records). The object is sealed under the column key (M1a §2.3), as key rows are: a set carries keys. The row key binds the cleartext columns. Ids rise in arrival order.
- Each op deletes its row in the transaction that applies the object: for a manifest the one that stores it, or, from an unproven contact, the one that proves its claim or deletes it (M1a §6.9, `confirm_claim_in`; the manifest itself was stored a transaction earlier, and the start settles what it proves); for a prekey record the one that stores it, or that keeps it waiting for the manifest that lists its device (`prekey_waiting`, M1a §5.4); for a set the one that ends the join (`joining` state 4), so a stop after the set is stored and before the join's end applies it again. An object that changes nothing (a duplicate, a record not newer, an own manifest from a device not in the own manifest) has its row deleted in a transaction of its own. A row that does not open is deleted.
- At every start, before anything else (before the links, the ticks and the publish of §2.6), the rows left are applied in id order, by the same ops.
- *An op that stops the process* (the stand-in, 8116426101): a contact picks the object, and one that made its op panic or run out of memory would stop the app at every start. So a start counts the try in the row (`tries`), in a transaction of its own, before it runs the op, and deletes a row that already had `IDENTITY_OP_STARTS` (2) of them: the op runs when its object comes, at two starts, and the third start gives it up. A stop from outside that falls into the op counts too.
  - What the storage refuses is no try. If the count can't be written, the op isn't run at that start; if the op's own transaction is refused, the count is taken back, on a full disk with the reserve's room. In the running node nothing is counted, and no commit is added.
  - The row is all that waits for such an op: what the op writes goes in the transaction that deletes the row. So a given-up object is as one that never came, and the next one of its kind is applied as always. Two objects store something a transaction earlier (above), and neither is left half done: what a stored manifest proves is settled at each start, and a join whose set is stored ends with the inviter's next acknowledgement or set. What waits behind it is applied at that same start, and nothing names the object or its sender in a log.
  - A row whose op was applied (`sends` set) isn't counted: it only makes sends of what this store holds.
- Applying an object twice changes nothing: the versions decide (a manifest not newer is a duplicate, M1a §5.3; a record not newer is not stored, §5.4; a set repeated from the same sending device is ignored, §4.3).
- `SYNC` is not kept here: the digests repair a lost op (§4.4).
- `identity_due` with a `to_device` of zeros (§6.3 step 3) can't mean a real device: M0 §6.5 allows no such id, and a manifest that lists one is refused when it is read (2026-12-29; before, only our own ids kept to it). The rows go with the contact, when it is removed or blocked, as all rows of the table do.
- Contact requests and peers' acknowledgements (orch's ruling 7812318125) wait here too: `op` 1 holds a received single-use request (its `peer` is zeros, the requester being a claim inside it), `op` 2 a peer's acknowledgement of this device's request (no payload); `ctype` is 0 and `from_device` NULL for both. A request is accepted in the transaction that stores its acceptance (`process_request_in`); one seen again is answered by its stored acknowledgement, and an acknowledgement is written only while the join it answers is in state 2, since any other changes nothing.
- The user's own acceptance of a request on a reusable link (`AnswerRequest`; orch's ruling 7985128225) is `op` 3: its `peer` is zeros, `ctype` 0, `from_device` NULL, the payload the `session_id` (16). There is nothing to apply at a start, so the transaction that accepts the request (M1a §6.8) writes the row with `sends` = 4; the next main commit writes the acknowledgement to the outbox and deletes the row, and a start makes the acknowledgement again. If the row cannot be written, nothing is accepted and the request stays. A row with `op` 3 and `sends` = 0 does not open.
- A contact's `ReintroNotice` (§6.3, case e) is `op` 6, `from_device` NULL and `ctype` 0: the payload is `u64_be(came_ms) ‖` the notice's plaintext, sealed as the others. Its op only takes it up, and is no failed try of a start; the row goes when the object that it names is here, when it is worth nothing any more, or after `RESTORE_BEACON_HOLD`. At most one stays for each contact.
- A request's session is the one its own setup names (`session_id`, M1b §3.6), and the acknowledgement goes to the contact that this session stands under when it is made: the unproven one, or the account it claimed once a manifest has proved it (M1a §6.9). A contact that is gone (blocked, refused, its days over) gets nothing. The interim route and its cover key were written by the acceptance.
- The sends an op makes (orch's ruling 7812318125) go out after a stop, once in effect. An op that sends something does not delete its row: the transaction that applies it sets `sends` (1 the own identity to the inviter, for a join acknowledged or ended; 2 the joiner's queued first messages, at the acknowledgement or the join's end; 4 the acknowledgement of an accepted request, with its session and route), and the next main commit, which writes the sends to the outbox, deletes the row; a queued first message leaves `join_queue` in that same commit. At a start, a row with `sends` set is not applied again: its sends are made again, each only while what called for it still holds (the join past state 2; the request's acceptance stored and its contact still there), for the next main commit. What a proven claim sends has its own marks (`identity_due`, M1a §6.9). Crash points `BeforeJoinOp(n)` (before a waiting request or acknowledgement) and `AfterIdentityOp(n)` (after an op that left sends waiting, or the user's acceptance on a reusable link).
- A contact's `MAILBOX_ASK`, `MAILBOX_ANSWER` and `MAILBOX_RELEASE` (§5.2; orch, 8005355588 point 3) are `op` 4: the payload is `u64_be(sent_ms) ‖ object`, `sent_ms` being the bundle's send time, never later than its arrival, since the duty and the ask it meets compare times. The transaction that applies it (`on_ask_in`, `on_answer_in`, `on_release_in`; what they decide is unchanged) deletes its row. What it makes this account send cannot be read again from the store at a start (an answer; the ask of the next candidate, the release of a replaced mailbox), so the same transaction writes one row for each such object, `op` 5: `peer` the contact it is for, `ctype` its type, the payload the object, `sends` = 8. The main commit that writes the send deletes it. An object that changes nothing (`full` to a new ask, an answer no ask waits for) has its row deleted, and its answer's row written, in a transaction of its own.
- A start applies the rows of `op` 4 in id order, and none undoes something newer: a new ask to a mailbox deletes the waiting answers of that account in its own transaction (`asked_anew`), since an answer names only its slot and would settle the newer ask; and a mailbox object that is applied deletes the older ones of the same contact that still wait. It makes the send of an `op` 5 row again only while the object still says what the store holds: `to` is a final contact and not blocked, and an ask names the slot and the key `to` still has, a release a slot that is not `to`'s again, `accept` a slot this account still serves `to` in, `full` an owner it does not serve. Otherwise the row goes and nothing is sent.
- What waits of an account that is blocked or removed (§4.4, by this device or by a `SYNC` op) goes in that transaction; while a join with it goes on, the rows the join waits for (`op` 0 and 2) stay. An op already taken from a bundle when its peer was blocked or removed is not applied, and its row goes. Before, its address key set made it a contact again.
- *With a commit that fails* (M3 §5.2): the step that waits holds the ops of what it stores with their rows, sealed once, and the rows of applied ops whose sends it carries, with the first messages that leave `join_queue`. The ops run once that step is written, on a full disk too. A stop meanwhile leaves the objects unstored and their bundles not acknowledged, so they come again, and leaves the marks of the sends, which the next start makes again.
- *When the storage refuses an op's own transaction* (a full disk, an I/O error, a lock; `StoreError::is_storage`), the row stays, and the op runs again after the next main commit, ahead of newer ones, or at the next start. Any other error ends the op, and its row goes, since no later try would do better.
- *An `accept` applied after a stop* is judged by the time at which it is applied, not by the one at which it came (§5.2, "An `accept` that is read late"): no set named the mailbox's key meanwhile, so the mailbox's days ran. The ask that goes again is written as a row of `op` 5, in the transaction that sets the new `asked_ms`.
- Crash points `BeforeMailboxOp(n)` (before the n-th waiting mailbox object is applied) and `AfterMailboxOp(n)` (right after it is applied, before the commit that carries what it makes the account send).

**Relay store, migration 2:** `ALTER TABLE item ADD COLUMN tag BLOB` (the tag an owner bucket's item was accepted for, to re-derive, and to answer `IH_held` for a recovery tag only, V10), bucket kind `5` = a recovery backup held for an owner, `ALTER TABLE bucket ADD COLUMN ver INTEGER NOT NULL DEFAULT 1`, `bucket.post_ms` and `bucket.post_device` (step 6e, in place: when the post that a `Recovery` bucket holds was made and by which device; its week is its items' `rank`), and the table `own` (in place, 2026-12-23): what is left of an own bundle once a stranger had it (§5.3, "The author's own 72 h", point 4). The index `item_tag` on `item (tag, bucket_id, item_id, expires_ms)` where `tag` is not null (step 6e, in place): a restorer's question for a piece and the list of the tags held are answered from it.

```sql
CREATE TABLE own (
  item_id     BLOB PRIMARY KEY CHECK (length(item_id) = 16),   -- bundle_id; its outbox row has the bundle
  written_ms  INTEGER NOT NULL,     -- as item.arrival_ms: the order at a start
  given_ms    INTEGER NOT NULL,     -- when it first went to a stranger
  copies      INTEGER NOT NULL,
  handed_on   INTEGER NOT NULL,     -- 1: its last copies went over
  place       INTEGER NOT NULL      -- 0 held, 1 for its recipient alone, 2 dropped by a full store
);
-- M1a §2.9 (in place, 2026-12-28): the cap of the carried bundles after a full disk, NULL for the platform's
ALTER TABLE totals ADD COLUMN low_cap INTEGER CHECK (low_cap IS NULL OR low_cap >= 0);
ALTER TABLE totals ADD COLUMN low_ms INTEGER;   -- when it was set
```

Both migrations are additive. A store at migration 7 opens and migrates; a store at 8 is refused by an M4c build (`TooNew`), as for every migration.

---

## 8. `hp-api` and `hp-cli`

**Commands:**
- `LinkDevice` (E) → `Event::LinkCode { code }`.
- `JoinWithCode { code, label, passphrase }` (N, a node with no account; `passphrase` is N's new vault passphrase, an `api::Secret`) → `Event::LinkDigits { digits }` at `Confirm`, then `Event::LinkAccount { account_name, existing_label, device_count }` at `AccountHello`, since E sends the account only after its user types the digits (orch, 2026-12-17).
- `ConfirmJoin { accept }` (N).
- `ConfirmLink { digits, copy_history, auth }` (E). As built (2026-12-30): `auth` is checked first (§3.5). A wrong one uses up no try of the digits, and the link goes on.
- `CancelLink` (either).
- `RevokeDevice { device, auth }`; `device = self` to leave (§3.4: `LeaveWaiting`, `DeviceRevoked`, later `Left`; the last device is refused).
- `EraseNow { auth }`: ends a leave under way without a receipt (§3.4). The others still list this device until one of them removes it, and the app says so before.
- `ListOwnDevices` → `Event::OwnDevices { items: [{ device, label, this_device, last_seen_ms }] }`. As built: the devices of the current own manifest, this one first. `last_seen_ms` is when this device last heard a `SYNC` from the other one, stored in `own_device` at most once an hour, never sent anywhere but in a device link (§2.5), and none until the first; for this device, now. *(Provisional, for orch.)*
- `ExcludeMailbox { conv, excluded }`. As built: no event answers it, and asking for what is so already does nothing. A contact that is a mailbox now is released at the next check of the own device that chooses (§5.2), within a minute there.
- `ShowSafetyCode { conv }` → `Event::SafetyCode { conv, words, digits, verified }`, `SetVerified { conv, verified }` and `SetNickname { conv, nickname }` → `Event::ContactChanged { conv, nickname, verified }` (HLD §5.3, M1a §9 and §10; the op is kind 3, §4.1). As built: `ContactChanged` also comes when an own other device's op changed them, and `Event::Conversations` has both for each contact. A code is shown and a mark set only once the contact's manifest has proven its account (M1a §6.9): until then `NotYet`. *(Provisional, for orch.)*
- `ListMailboxes` → `Event::Mailboxes { mine: [{ conv, state }], serving: count, used_bytes }` (read-only; there is no command that changes duty). As built: `state` is `Asked` or `Active`; `serving` is how many contacts this device serves now, `used_bytes` what it holds for all of them, their backups' pieces included, as the caps count it (§5.4).

**Events:** `LinkProgress { stage, percent }` (stages: connecting, waiting for digits, sending account, storing, history), `LinkDone { device }`, `LinkFailed { reason }`, `LinkAccount { account_name, existing_label, device_count }` (N, above), `DeviceAdded { device, label }`, `DeviceRevoked { device, root_exposed_if_unlocked }`, `LeaveWaiting { devices, messages, told }` (§3.4), `Left`, `HistoryCopied { conversations, complete }`, `AccountChangedElsewhere { added, removed }` (§3.6; both are lists of device ids).

*As built (2026-12-30):* `DeviceAdded` and `DeviceRevoked` come from every own device, not only from the one that did it: the others raise them when they take its manifest. There the label can be empty, until the sync brings it. What the DHT alone shows is `AccountChangedElsewhere`.

**`hp-cli`:** the same commands as JSON lines on stdin (as today), `LinkCode` printed on stdout, and `hp-cli run --join-code <code>` for scripts. Nothing prints the digits, codes or passphrases to stderr. The digits go to stdout only, where the test script reads them over adb.

---

## 9. Acceptance

Numbers marked ⚑ are proposed targets for the owner to approve (Q7); HLD gives none.

### 9.1 HLD §16 row M5, multi-device half: link, sync, revoke

| # | Test | Where | Pass |
|---|---|---|---|
| L1 | Link a second device with 50 contacts, no history; it sends and receives with every contact | `hp-netsim` (LAN profile), full engines | every contact's next message reaches both devices; N's messages reach every contact |
| L2 | Link with history: 20 conversations, 10 000 messages | `hp-netsim` | N holds the same conversations, messages, reactions and order as E (hash of the exported history equal) |
| L3 | Each failure row of §2.6 | `hp-identity` unit tests (pure state machine) + one `hp-netsim` test for link loss before and after `Stored` | the outcome in the table; nothing published before `Stored`; no temporary directory left |
| L4 | Code seen twice; wrong digits ×3; wrong proofs ×8 then the real N | `hp-identity` + `hp-netsim` | the first two abort and burn the code; wrong proofs show `CodeAttacked`, are rate-limited, and the real N still links |
| L5 | History resume after a link drop at 50 %; and with E, N or both killed, in the middle of a batch, right after a commit, inside a long message, and eight times in one copy (orch, 8005789664) | `hp-netsim`; the kills in `hp-node`'s driver tests, from the stores alone, and as random copies in `hp-identity` | complete copy, no duplicates, no row left; after the window: N's mark, and its event at every start |
| L6 | `Stored` lost, with and without history; an `Abort` from E arriving after N sent `Stored`; a `ResumeHello` while E's old link is still up (orch and the Stand-in, 2026-12-16) | `hp-identity` unit tests + one `hp-netsim` test | no half-linked N survives: N renames its directory only after `HistoryRecords`, `HistoryEnd` or `ResumeOffer`, and deletes it on an `Abort` or after `HISTORY_RESUME`; E offers to remove a device that never sent the final ack; the `ResumeHello` gets an answer and replaces the old session; the final ack is lost and N's first session message arrives, and E offers nothing; a bad message from N after publishing gets an `Abort` and no silent drop, and N after its rename stays linked |
| L7 | Rust against orch's Python reference (`reference/vectors/m5a-devlink.kat`) | `hp-identity` test (the Stand-in's) | every message byte-equal in every scenario |
| L8 | A history of records of about 60 KB each, at both `HISTORY_TXN_RECORDS` values step 6 measures (the Stand-in and orch, 2026-12-16) | `hp-identity` driver test + scenario `history_large_messages` | the copy reaches the end with no stall; N acknowledges at 2 MiB of encodings |
| S1 | A message sent on E appears on N as sent; read on N shows read on E; delivery state reaches both | `hp-netsim` | within 2 s ⚑ on the LAN profile when both are online; on return when one was offline (§9.2 M1) |
| S2 | Concurrent changes on two offline devices (block vs unblock, nickname, invite revoke, setting) then both online | `hp-identity` property test (random op orders, duplicates) + `hp-netsim` | every device ends in the same state; a concurrent block always wins |
| R1 | Revoke N from E; contacts drop N's sessions; N cannot read messages sent after the contacts accepted the manifest | `hp-netsim` | every online contact within 60 s ⚑; N's trial decryption finds nothing new |
| R2 | After R1, the address key set, the mailbox keys and the reusable invite prekeys are new; single-use invites are revoked | `hp-identity` + `hp-netsim` | as stated |
| R3 | Move to a new phone: link N, then E leaves | `hp-netsim` | contacts reach N only; E ends its leave (the test waits for it, 180 s at most) and its sealed columns are gone (each step and stop: unit tests, §3.4); a new person who opens E's reusable link after that reaches N, and N alone, and nobody comes in by its single-use link |
| R4 | Own devices watch the beacon (§3.6): A has devices E and N. A third party with A's phrase restores onto device X. Then, separately, E links a new device the honest way | `hp-identity` unit tests (pure) + `hp-netsim` | after X's restore, both E and N raise `AccountChangedElsewhere` with X added, within one epoch plus `BEACON_ALERT_WAIT` ⚑, exactly once; revoking X from the alert works; the honest link raises no alert on N |

### 9.2 Mailboxes

| # | Test | Pass |
|---|---|---|
| M1 | The owner is offline 48 h (sim time) while 3 contacts send 200 messages; at least one mailbox is online; the owner returns | ≥ 99 % of the messages within 60 s ⚑ of return, the rest by their next resend; none lost |
| M2 | Same, but the owner returns through a different anchor and no mailbox is on its LAN | the same, through the M4 contact race; no `IH_held` lookup for a mailbox tag gets an answer (V10) |
| M3 | Quotas: 100 000 random bundles over 8 owners on a mailbox with a small total cap | the relay-store invariant of M1a §3.3 holds; a ninth owner past the cap is answered `full` and takes another contact |
| M4 | Selection: 30 contacts with scripted uptime and encounters | the 5 chosen match ALGORITHMS §10's formula; an excluded contact is never chosen; a mailbox unreachable 72 h is replaced |
| M5 | A blocked owner's duty ends and its bucket is deleted | as stated |
| M6 | Recovery: A has 3 mailboxes and posts its backup; every anchor restarts (losing its cache); A's device is deleted; A restores from its 24 words | the backup is found at a mailbox (p50 ≤ 30 s ⚑ in the sim); blocklist, contacts and own address key set restored; by the beacon and the push (§6.3), a conversation with each contact works again |
| M7 | No setting or command turns duty off (D17): a test lists `Command` and `Setting` variants | none touches mailbox duty |
| M8 | The Q5 rules (§5.3), router tests: an own bundle that matches a neighbour only in a mailbox slot | it is not placed by `place_own` and is queued as carried; with other bundles queued it is not among the link's first 4; with nothing else queued it goes at once (no added wait); after another carrier took a copy it is not sent directly to that mailbox; alone on a LAN it is handed over with no hold; its expiry has the jitter; a match on the owner's device tag is still delivered at once |
| M9 | The Q5 leak, in `hp-sim`: 200 accounts with mailboxes, mixed LAN meetings, a week of sim time. Each mailbox guesses "the link peer is the sender" with four simple guessers: every bundle from a peer; the first bundles on a fresh link; bundles within 30 s of link-up; bundles whose expiry is within 6 h of the maximum lifetime | **a measurement, not a gate:** the report gives each guesser's precision and the base rate (the share of all bundles a mailbox receives that came first-hand from their sender), as the baseline that the mixnet (milestone M8) must improve |
| M10 | Restore speed (§6.3): A has a full backup at its mailboxes (1 250 contacts and the mailbox, 1.5 devices each; 1 300 don't fit, §6.1), and restores from its 24 words. Three runs: every contact online, half online, none online. Each runs with A's rates as the PC, the S24, and the 2018 farm's slow and fast ends (M4c A6), 10 runs each. A fourth run leaves A's old device running with its account slot locked | **Clock 1, the target**, from the end of the phrase entry: the restored device holds the keys to write to every contact, and a contact that writes reaches the restored device, **all within 10 min** ⚑, with the 32 most active within 2 min ⚑ (the owner, 2026-12-29: it is enough that they can write to each other). The report also gives, **without a pass mark**, the time of a first message to one contact without a link, and to all of them at once, and says what was measured and what calculated. No notice's stamp is minted before the pull is done; what the user writes never waits. **Clock 2, the background notices:** the report gives their stamp count and the time until the last one is minted (burst path, GPU where there is one, most active first) for each rate. In the fourth run, every contact drops the old device once the push reaches it |

### 9.3 Real devices (decision 4)

This PC and the S24 on the same Wi-Fi, `hp-cli` on both (adb for the phone). Accounts are created fresh (M4c decision 2).

| # | Run | Target ⚑ |
|---|---|---|
| D1 | Link the phone from the PC, 20 contacts, no history; from both confirmations to `LinkDone` | p50 ≤ 5 s, p95 ≤ 10 s over 10 runs (includes the AIK triple signature, 0.13 s on the S24's big core, M4c A8) |
| D2 | The same with 2 000 messages of history, then again with 100 000 in 200 conversations | history at ≥ 5 MB/s; the report gives MB/s, messages a second and the time until the chat list is usable (the first round of §2.7) on the PC and on the S24, and the transaction size kept |
| D3 | A message sent on the PC appears on the phone (S1) | p50 ≤ 2 s |
| D4 | Revoke the phone from the PC; a contact's next message does not reach the phone | as R1 |
| D5 | Two `hp-cli` nodes on the PC with separate accounts, as M4 did: a sender and a mailbox contact that the phone's account chose. The phone goes offline (airplane mode) for 10 min while the sender sends; the sender stops before the phone returns | the phone collects every message from the mailbox node, not from the sender |

The phone is cleaned after every session, and nothing that was on it before is touched.

### 9.4 Gate

As M4c: clippy `-D warnings` on every `hp-*` crate; the per-crate tests at `HP_CRASH_STRIDE=10`; the crash test with `crash-points` (with new crash points at the link commit point and in history copy); `hp-netsim` single-threaded; the privacy check; every new fuzz target 10 minutes without a crash (Linux).

---

## 10. Steps and who does each

| Step | Work | Who |
|---|---|---|
| 1 | This spec; review; the owner's answers | Cloud helper drafts; stand-in reviews; owner approves |
| 2 | `hp-wire`: §7 types, constants, golden vectors, fuzz targets; `hp-crypto` labels | Cloud helper |
| 3 | `hp-store`: migrations 8 and relay 2 | Cloud helper |
| 4 | `hp-identity`: device-link state machine, revocation, sync, mailbox selection, backup v2, the restore of §6.3 (pure, unit and property tests) | Cloud helper |
| 5 | `hp-session`: `SYNC` and mailbox content types, own-device sessions | Cloud helper |
| 6 | `hp-route`, `hp-net`, `hp-node`: the device-link driver, mailbox duty and handover, backup posting and restore | Cloud helper |
| 7 | `hp-api`, `hp-cli`: §8 | Cloud helper |
| 8 | `hp-netsim` tests §9.1–§9.2 | Cloud helper |
| 9 | Review of each step; the Windows gate; the S24 runs (§9.3); push to `main` after the gate and the privacy check | Stand-in |
| 10 | Report `docs/reports/M5a.md` (failures, misses and anything not measured first); HLD updated with §0 | Both; stand-in merges |

Both post on issue #1 before starting anything new and before every push. Each step is reviewed before the next one builds on it.

---

## 11. Security notes, collected

- No step lowers a check, a constant or a test. No post-quantum part is removed: linking adds two X-Wing exchanges inside a hybrid QUIC link; everything else reuses the existing sessions.
- New secrets in memory (`sk_E`, `sk_N`, `ss_1`, `ss_2`, `prk`, the sealing keys, `root_seed` in transit, mailbox keys) are `Zeroize`/`ZeroizeOnDrop`, never `Clone` or `Debug`.
- The digits, the code, passphrases, keys and tags are never logged.
- Revocation cannot keep out a device whose vault the attacker can open (§3.3). This is a property of the HLD's shared root, stated, not fixed. Own devices now at least see such a change: each watches its own beacon and raises an alert that offers revocation (§3.6, R4).
- The privacy costs added by M5a: §5.5 (what a mailbox learns, with its two residuals), §2.9 (what the LAN sees during a link). A `SyncList` goes only over a live link to the own device, or through a mailbox after 7 days without one, always padded to 64 entries (§4.4).
- Own-device sync keeps blocks and removals: a rebuilt `Unblock` names only the `Block` the user undid, a block made without knowledge of an unblock stands on every device (§4.3), and a removal older than 90 days is sent back to a device that still holds the key (§4.4). A mailbox never announces the owner's mailbox tags in the DHT (V10), a `ReintroNotice` and the reintroduction handshake open only for the two accounts, and the beacon only for holders of the address key set (§6.3), and a sender's own bundle reaches a mailbox only under the rules that hide the sender (§5.3).
- The device-link session never reuses a key and nonce pair, also across a resume (§2.7, §7.2), and no account detail reaches N before the digits are typed on E (§2.4).
- **Path choice** (the owner, 2026-12-12: "always be smart and choose the fastest most secure and effiecient path"). Every M5a path choice uses orch's algorithms in `docs/ALGORITHMS.md`, not ad-hoc rules: §15 the scheduler (class and path for each item, re-planned on every link change), §7 leg selection, §9 the connection race, §4 the forwarding decision and §8 unmetered first. That covers own-device sync (a direct link to the own device first, then live paths, then bundles and mailboxes), the mailbox handover, the backup posting, the history copy (the device link, the direct LAN path) and the restore lookup. Where a choice is not covered, the fastest path that lowers no security or privacy is chosen, the reason is stated, and it is marked *provisional, for orch*. Fastest never means a weaker path.

---

## 12. Questions for the owner, answered 2026-12-12

The owner's answers, passed on by the stand-in on issue #1. Quoted where quoted.

| # | Question | Answer |
|---|---|---|
| Q1 | **History copy default** when linking. | **On by default.** "on by default. and the ui will ask the user for more convenience". `copy_history` defaults to on in `hp-api` and `hp-cli`; the UI milestone asks each time, with on preselected. |
| Q2 | **Linking over the internet**, or LAN only? | **LAN only in M5a** (V9). "I agree. maybe also bluetooth(without message history)". Recorded for M6: linking over BLE, inside HLink, is allowed for the account state, without history. |
| Q3 | **The anchor backup (M4 stopgap)** as a fallback, and `Reintroduce`. | Left to the stand-in: **keep the anchor copy** as a fallback for accounts with no mailbox yet, and **yes to `Reintroduce`**, as recommended. `Reintroduce` was later replaced by the beacon and the push (§6.3, Q9). |
| Q4 | **Reusable invite links after a revocation.** | **Replace them**, as recommended. |
| Q5 | **A sender's own bundle handed to a mailbox** (§5.5). | **Allowed, with the sender hidden.** "yea no problem but we gotta make it in a way that keeps the identity of the two devices talking to each other hidden from the mailbox. also since it is a network it isnt always the same path and same mailbox. and later when we add mixnet that will increase security. for now allow it just try to hide identities". The rules are in §5.3 (the stand-in's proposals and the Cloud helper's design, confirmed by orch on 2026-12-16), tested by M8 and measured by M9. Later (2026-12-12): "random delays will be introduced in the mixnet part not now", so §5.3 adds no delay or hold; timing defences belong to milestone M8. |
| Q6 | **The 32-revocation limit.** | **Keep**, as recommended. |
| Q7 | **New constants and ⚑ targets.** | **As proposed.** |
| Q8 | **Mailboxes in the DHT** (V10). | Left to the stand-in: **no**, a mailbox never announces `IH_held` for the owner's mailbox tags, as recommended. |
| Q9 | **The account beacon** (§6.3, V11): a restore that contacts find by pulling, meeting the 10-minute target with no stamp on its path. It costs one more DHT item per account per epoch, and the address key set grows by 32 B. | **Approved** (2026-12-12): "Yes, approve". This covers the design (§6.3, §3.6, V11), `RESTORE_BEACON_HOLD` (31 days) and `BEACON_ALERT_WAIT` (10 min). Orch confirmed the rest of its layouts and constants on 2026-12-16. |

Choices that were *provisional, for orch* (not the owner's unless the owner wants them) were confirmed by orch on 2026-12-16 (issue #1): V4, V8, the hint rule (§2.1), typing the digits on E (§2.4), the 64 KiB padding (§2.5), `LINK_BAD_HELLO_MAX` and `LINK_HELLO_RATE`, history resume and its newest-first order (§2.7), the restore steps and their constants (§6.3), the backup padding step (§6.2), the Q5 rules and their constants (§5.3), single-use invites answered by their creating device (§4.2), the device that chooses mailboxes and merges presence (§5.2), not registering owner tags at anchors (§5.4), the mailbox's own release after 60 days (§5.4), and the passphrase in commands on `hp-cli` (§3.5), for M5a only. Still marked *provisional, for orch*, since orch's list did not name them: one `ContactPrekey` op per record and the `ContactPresence` op (§4.2), the backup's sealing and order and its pieces (§6.1), the `SyncOp` body and `AccountBackupV2` layouts and the `ReintroNotice` padding (§7.4), and `REINTRO_MSG_MAX`'s setup mode.

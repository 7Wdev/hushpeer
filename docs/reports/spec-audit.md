# What stands in the specs and was never built

For orch's question in 8201803626 (issue #1), 30 December 2026. Code: read on `orch/train-5` 35f5cce8, tried on b6a02ebc. `main` e52497cb has the seven of part A too, by comparing the source; the readers compared the rest with `main` 6b641ab6.

**How it was made.** Four readers went through M1a with M1b, M2 with M3 and HLD §1 to §9 and §13 to §17, M4, and M5a, rule by rule, and looked for the code and the test of each. The worst findings were then tried. *Tried* means a test in this branch that fails today; everything else is **by reading only**. Groups (M5b) and blocking (M5c) aren't built yet by plan, so they aren't in here. Corrected since: 3, 4 and 5 (`claude/spec-cures`), 1, 2, 7 and 17 (`claude/net-faults`), 6 (`claude/m5a-safety-code`).

**The tests.** All that show a fault are `#[ignore]`d, with the number here. `cargo test -p hp-net -- --ignored open_faults` and so on; whoever cures one takes `ignore` away.

**Whom it reaches today.** The app's own screens don't use the engine yet (no `hp-*` in the UI crates), so it's those who run `hp-cli` or the test builds.

## A. Tried: seven faults, three of them cured here and the others on their own branches

*Cured since, on `claude/net-faults`: 1, 2 and 7, and 17 of the list below. The text below is as it was found.*

### 1. One DHT node can make a device flood somebody else, or send into its own network
- **Rule:** HLD §7.3: "Forged entries cost a few probe packets and fail the handshake."
- **Code:** `hp-net` `dht.rs` `get_peers`, `get_peers_each` hand on every address in every answer, and `node.rs` `punch` sends each of them 1,252 B every 200 ms for 5 s. Nobody looks at how many there are, or whether they're public. For an open single-use link `run` (`InviteFound`) also dials each, about 70 times in 35 s. `n0-mainline` 0.8.0 filters local addresses among *nodes* only, not among the peers found.
- **Tried:** the product's own `start`, with one made-up DHT node on the loopback. The knock: 14 answers of about 1 KB brought 10.0 MB in 20 s to 100 ports of somebody who has nothing to do with it. An open link: 7 answers, 40.2 MB. All 100 were hit in both.
- **Who can:** whoever runs a DHT node that the device asks on its way. No key, no contact, no link. The victim sees the user's address as the sender.
- **Beside it:** 7579697881 says that the knock can't be pointed elsewhere, because the DHT records the announcer's own address. That holds for an honest storing node only.
- *Idea:* public unicast addresses only and a small number for each lookup, at `DhtApi` for the real DHT (the simulator's addresses are private ones).

### 2. A contact can point a device's punches at anybody
- **Rule:** M4 §4.5: "A holder of B's address key, which means a contact, cannot point B's punches at a third party", because the *anchor* writes the address.
- **Code:** `node.rs` `on_net_msg`, `PunchForward`: tier 3 never looks at which link it came on. The invite punch does (`on_invite_punch`).
- **Tried:** 200 of 200 acted on, from a link that is no anchor's, in a device without any anchor.
- **Who can:** a contact with a link. One message of some 200 B brings up to 125 KB to the address it names, and 1,024 of them fit into two minutes (calculated).
- *Watch out in the cure:* anchors of before count too (`past`), and a link that has just come back may not be in `anchors` yet.

### 3. A web page can crash the writer's app through its link preview
- **Rule:** HLD §15: no indexing on what comes from the network without a check.
- **Code:** `hp-node` `preview.rs` `dechunk`: `i + size`, with `size` from the page. `ffffffffffffffff` wraps round, and the slice panics. Release builds have `panic = "abort"`, so the app ends.
- **Tried:** the test panics in debug. The same function alone, built with `-O` and `panic=abort`, ends with SIGABRT.
- **Who can:** whoever runs a web site whose address somebody types or pastes, with previews on, as they are at first. Nothing leaks.
- **Cured** (`claude/spec-cures`, 2026-12-30): a size is taken for no more than what came, and nothing in `dechunk` is indexed or added up any more. `a_made_up_chunk_size_is_no_panic` passes, and `a_chunked_body_is_joined_and_its_sizes_are_not_believed` is new: until then no test had a chunked page at all.

### 4. The old device takes a linking hello over the internet
- **Rule:** M5a V9, §2.9: linking on the LAN only, so that who sees the code can act "from the same LAN" only.
- **Code:** `engine/linking.rs` `devlink_link_event`: every device-link frame goes to `ELink::on_frame`, whatever link it came on. Only the *new* device checks for the LAN.
- **Tried:** a hello with the code on a link of kind `Internet`: the old device answers and is in a session. *By reading, not tried:* the same for `PeerRelay` and `ResumeHello`.
- **Who can:** somebody far away who has the code (a picture of it "for support"), a link to the device, and gets its user to type six digits. The digits still stand in between, so it isn't silent. What's at stake is the whole account.
- **Cured** (`claude/spec-cures`, 2026-12-30): the old device hears device-link frames only on links that came up as the LAN's; from any other it gives no answer and counts no wrong proof. Now tried for `Internet` and `PeerRelay`, with `Hello` and `ResumeHello`: `the_old_device_takes_a_hello_on_the_lan_only`, `the_old_device_goes_on_with_a_copy_on_the_lan_only`; without the check both fail.
- **What stays, by reading:** "the LAN's" means that the link came to the LAN endpoint. That listens on every address, and nobody looks at where a link comes from. So a device with a public address and no firewall, or with that port forwarded, takes a link from anywhere as the LAN's.

### 5. One byte tells every neighbour who wrote a bundle
- **Cured** (2026-12-30, `claude/spec-cures`, orch's rule): the author sends 32, and whoever hands on a 32 takes one off in 1 of 16 cases (`hp-route` `router.rs` `send_bundle`, `FIRST_HOP_ONE_IN`, provisional; spec M2 §7.2). Test: `tests/hops.rs`. **Open: `copies`,** see the last point.
- **Rule:** HLD §9.1: "a device's own first transmission is indistinguishable from a relay transmission". The mailbox rules of M5a §5.3 rest on it.
- **Code, before:** every own bundle started with `hops_left` = 32 (`outbound.rs`), and every hand-over counted one down. So its author sent 31, and a relay 30 at most.
- **Tried:** author, relay, neighbour in a row: 31 and 30.
- **Who can:** whoever has a link: an anchor, a mailbox, a neighbour on the LAN. With the tag beside it, it reads "this device writes to that tag".
- **Why no test saw it:** `stays.rs` gives author and relay the same header, and M9 doesn't look at hops.
- **Measured** (2026-12-30, orch's idea of 8205451265; `hp-sim m9`, seeds 1, 2, 3: 200 accounts, 7 days, 2 400 messages; 100.0 % delivered in all three, as before). A guesser names the peer as the author. The table has the best one that finds at least half of what came first-hand, and how much better than the base rate that is.

| Rule | At the recipient's mailboxes (base 5.1 to 5.7 %) | At any other device (base 18.4 to 20.0 %) |
|---|---|---|
| **before** | **100 %** right, 18 to 20 times the base | **100 %**, 5 times |
| the author sends 32, whoever hands on a 32 takes one off in 1 of 4 cases | 10.2 to 10.9 %, 1.9 to 2.0 times | 30.1 to 31.5 %, 1.6 times |
| 1 of 8 | 7.0 to 7.9 %, 1.4 times | 23.7 to 25.4 %, 1.3 times |
| **1 of 16** | **6.1 to 6.7 %, 1.2 times** | **20.9 to 22.7 %, 1.1 times** |
| the same with the author counting like the rest, 1 of 16 | 6.1 to 6.8 %, 1.2 times | 21.1 to 22.7 %, 1.1 times |
| the start drawn from 25 to 32, one off each time | 14.1 to 15.1 %, 2.6 to 2.8 times; and certain for 11 to 18 % | 30.6 to 35.4 %, 1.7 to 1.9 times; and certain for 12 to 13 % |
| the start drawn from 17 to 32 | 9.2 to 10.3 %, 1.8 times | 25.4 to 26.4 %, 1.3 to 1.4 times |

  - **1 of 16 is the best of these.** At a mailbox it gives a guesser a little more than the expiry does already (1.18 to 1.19 times the base, against 1.08 to 1.13).
  - *It costs nothing here:* no copy came near 0 (at most 13 of the 32 used, 22 before), so not one hand-over changes, nor what arrives. The rules are worked out beside one run; three of them were also run for real in the router, in a small run, with the same hand-overs.
  - A drawn start value is worse, since the highest value is the author's for certain.
  - *Not measured:* what many bundles to one tag from one neighbour say together.
- **`copies` says it too, which nobody had seen.** An author's first spray carries 4. Of the bundles that came to a stranger with a 4, 99.0 to 99.5 % were the author's own (2 445 of 2 458, 2 466 of 2 484, 2 464 of 2 489), and that's 28 % of all that authors hand to strangers. A 2 is the author's in half of the cases. A mailbox always sees 1, so there it says nothing. **The cure of `hops_left` alone leaves this open,** and a cure costs copies or time, so it needs measuring of its own.

### 6. A message that waits still goes to somebody who was blocked after it was written
- **Rule:** M5a §5.3: a row ends with "its ack, its header's end, a dropped device or a block".
- **Code:** `account::block_rows` leaves the `outbox` alone, and `Command::Block` tells the router only `DropDuty`. For a revoked *device* both are done.
- **Tried:** a message built and stamped for B, who is off; then the block. The row stays, and the router goes on looking for a way to B. *By reading:* a set of address keys that waits goes the same way.
- **Cured on `claude/m5a-report-2`** (30 December 2026, orch's ruling 8205451265: it's a rule of M5a, so not with M5c). The test runs now, for a block made here and one heard from an own device.

### 7. An invite's place at an anchor lasts 3 days, not 7
- **Rule:** M4 §15.4: 7 days (`ANCHOR_HOLD_MAX_RESERVED`).
- **Code:** `node.rs`, `Register`: the client's next registration of all its tags, as a rule within seconds, gives the invite's tag the ordinary 72 h.
- **Tried:** 7.00 days, and 3.00 after the next registration.
- **What it costs:** a reusable link is dead from the third day on that its maker is away. `past` counts on the 7 days as well (8195827974).

## B. By reading only: safety and privacy

| | Rule | What the code does | What it opens, and to whom | How sure |
|---|---|---|---|---|
| 8 | M1a §7.4, §9.3, HLD §5.3: a stranger's request is only counted, without its name; a name like a contact's gets a warning | `engine.rs`, `RequestOutcome::Stored`: each request goes to the app with its name; lane and `same_name_as` are dropped | Whoever has a public link can call themselves exactly like a contact, and the app can't warn. *M5c changes this place too* | 95 % |
| 9 | HLD §5.3, M1a §10: compare a safety code, mark as verified, give a nickname | `safety_words`, `safety_digits` have no caller; no command | Nobody can find out that a link was swapped on its way | 95 %; whether it's an oversight, 40 %. **Cured** on `claude/m5a-safety-code`, 30 December |
| 10 | M5a §8, §3.5: `ConfirmLink` carries the passphrase | It uses the one given at the start (known in HANDOFF as a deviation, no ruling found) | A minute with the unlocked app is enough to link a device | 95 %. **Cured** on `claude/m5a-safety-code`, 30 December |
| 11 | M5a §8: `DeviceAdded`, `DeviceRevoked` | Only the device that did it says so. The other own devices stay silent. It was built on `claude/wip-m5a-step7`, with a test, and never joined | With 4 or 10, the owner's other devices don't warn | 93 % |
| 12 | M4 §2.3, HLD §7.1: the internet node key changes every 24 h | Made once at the start. `NODE_KEY_ROTATION_INTERNET` has no user (M4 §14.2 says "not built", and nobody took it up) | Relays and strangers know a device again for weeks; somebody blocked who knows its anchors can see when it's on | 95 %, 85 % for the last |
| 13 | HLD §6.5: a default for new chats that disappear | Stored, synced, backed up, never applied | Who sets it believes that new chats vanish | 95 % |
| 14 | HLD §13, M3 §6.3: skipped keys go with the chat's timer | They stay for 30 days | Who kept the bundle and gets the open device can read it | 90 % |
| 15 | M1a §7.2: a request proves mutual contacts | `make_tokens(&[], …)`: made-up ones always. No access word either | Honest requests never get into the *Known* lane; only changed apps do. *For M5c* | 97 % |
| 16 | M1a §8.2: "let my contacts show me as a mutual contact" can be turned off | No setting | Small as long as 15 stands | 95 % |
| 17 | M5a §6.1: a backup held for somebody goes 90 days after its week | `RelayStore::expire` has no caller | Old sealed backups stay for good on friends' devices | 90 % |
| 18 | M1a §5.3: two manifests of one version are reported | `ManifestConflict` is raised, and nobody listens | The one sign of a stolen root key stays in the database | 90 % |
| 19 | M4 §3.2: no presence while `Suspended` | `tick` doesn't know the level | Small | 90 % |
| 20 | M1b §11: the log is cleared when the app goes to the background | Only at the shutdown | The last deleted keys stay readable a little longer | 90 % |

## C. Relays

**21. No product build can become a relay.** The probe of M4 §3.4 exists in `hp-wire` only, and `NetConfig::relay` is "tests only". So in a real network there are no anchors: no holding for who is off, no tier 3 or 5, no parked backups, and a reusable link does nothing over the internet. And whoever starts three changed nodes in three networks is everybody's only choice. HANDOFF and M4 §14.5 say "not yet"; neither the M4 report nor `M4-acceptance-gaps.md` does. **It should stand on the list before the friend test.**

**What is missing on the day the role is switched on** (all by reading):
- `RELAY_RATE_CAP` isn't enforced (known, 8203139203): the constant has no user. Nor have the two caps for metered networks.
- `RELAY_DAILY_CAP` counts for each circuit and not for the day. 16 circuits on one link are 32 GB, and new ones after them.
- Battery, metered and roaming never reach `hp-net`. A roaming phone would go on relaying; a paused mailbox takes new mail (M5a §5.4 says no).
- The weekly relay key is made once at the start, so after two weeks no new client takes that relay.
- A relay registers its own tags nowhere, so nobody but a mailbox holds anything for it while it's off.

## D. By reading only: reliability

- **An account restored without a backup, with a slow clock, stays shut out:** the "your manifest is out of date" answer (`0x13`, M1b §9.2) is neither sent nor read. 85 to 95 %.
- **A relayed link is never replaced by a direct one** (M4 §4.1, §4.6), and only the *first* of a contact's anchors is ever asked. 88 to 95 %.
- **IPv6 is read once at the start** (M4 §3.2), so it's dead after a change of network. 90 %.
- **Every link is kept alive every 10 s,** not 25 or 55 s (M4 §2.3): some 22 MB a day for each, calculated. 93 %.
- **Nobody takes a neighbour's bundle to the internet** (HLD §7.4, D1). 90 %.
- **An older presence replaces a newer one** (M4 §3.2). 85 %.
- **PCP and NAT-PMP aren't there,** though the M4 report lists them as built, with NAT classes and `ResumeAt`. 98 %.
- **Invites never name a mailbox.** M5a §5.3 says that they do and §5.4 that they don't: it needs a ruling. 93 %.
- **Device labels never leave the device that made the link** (M5a §2.8), so a device to revoke may have no name. 93 %.
- **After a revocation nobody hears which reusable links were closed** (M5a §3.2). 95 %.
- **A mailbox's limit of 10 % of the free disk never applies,** since no platform gives the figure (M5a §5.4). 97 %.
- **`HistorySeek` is never sent** (M5a §2.7): an opened chat waits for its turn. 97 %.
- **Edits for a message that never comes are kept for good,** not for 30 days (M1b §9.2). 88 %.
- **The test S2 over `hp-netsim`,** "a block wins on every device", is still ignored, though what it waited for is built.

## E. Every place that goes to an address

`crates/hp-net/tests/places.rs` has them all, by function, with who can choose the address and what they learn. It fails when one is added, moved or taken away. It reads the source and knows a call by its name, so a call under a new name needs a line in `CALLS`. *Checked* with a made-up place: it was named.

**The addresses that somebody else can choose, the worst first**

| Place | Who can choose it | What they learn | Known since |
|---|---|---|---|
| The knock (`poll_knocks`, `punch`) | any DHT node asked, any contact | the address; it sends, unchecked: **fault 1** | new |
| An open single-use link (`poll_invites`, `InviteFound`) | any DHT node asked, whoever has the link | the address and a live link: **fault 1** | the link: blocking draft; the DHT nodes: new |
| `PunchForward`, tier 3 | any contact | the address: **fault 2** | new |
| Opening a link (`fetch`) | whoever has the link, any DHT node asked | the address of who opens it | 8203168316 |
| Writing (`seek`) | whoever knows the tag, any DHT node asked | the sender's address | 8198191634, "take it there" |
| Restoring (`fetch_recovery`) | any DHT node asked | the address of a device that restores | new, small: the tags come from the 24 words |
| Fetching own mail (`tick_tags`) | contacts, any DHT node asked | the address. Not while somebody blocked knows the set | 29 December |
| Choosing anchors (`dial_relays`) | whoever announces as a relay | the address, *before* the proof of work is checked | 8198325896, for the choice |
| A contact's presence (`dial_now`, `knock_dial`) | the contact: any address, IPv4 and IPv6, unchecked | that the device is on. Up to 70 connections in 35 s each round, to whatever address it names | new, for the third party |
| A contact's anchors (`send_to_anchor`) | the contact: any address | the anchor learns who wants to reach whom | M4 §4.3, for what an anchor learns |
| Anchors of before (`visit_past`) | whoever has that address now | the address; no tags without a valid hello | 8197076264 |
| The last known addresses (`dial_last_known`) | whoever has that address now | that somebody tried | M4 §4.1 |
| mDNS (`consider`) | anybody on the same network: also an address outside it | the address and the LAN node key | new, small: `Gate` bounds it |
| UPnP (`portmap::map`) | whoever answers first on the network, with any URL | the address there and its port | new, small |
| The linking code (`dl_outs`) | whoever made the code | the new device's address | M5a §2.9 |
| The link preview (`fetch_blocking`) | whoever wrote the web address | the address; public ones only | M3 §5.9 |

**Where strangers are answered:** every incoming internet link is taken, without a limit (the LAN has `Gate`). On it, `FetchBundle` gives a single-use invite's bundle to whoever knows its tag, `Register` is refused by whoever is no relay, `RelayIncoming` is accepted from *any* link up to 16 at once (M4 §4.6 means an anchor's), and a `RelayHello` costs a restoring device 64 MiB of Argon2id each time.

## F. Safety rules with code and without a test

Found by grep. **Seven tests for six of them are in now** (2026-12-30, `claude/spec-cures`), all pass, and each fails when its rule is taken out:

| Rule | Test |
|---|---|
| M1a §6.5: a request in the inviter's own name is dropped | `hp-identity` `a_request_in_the_inviters_own_name_is_dropped` |
| M1b §5.9: at most `PQ_UNSEALED_CHAINS_MAX` chains stay unsealed | `hp-session` `of_the_chains_that_were_never_sealed_eight_are_kept_and_the_lowest_goes_first` |
| M4 §4.1: a dial that meets another node is closed (a contact's address, a knock's, the last known ones) | `hp-net` `a_dial_that_meets_another_node_is_closed` |
| M3 §2.6: the same on the LAN | `hp-link` `a_node_that_answers_in_anothers_name_gets_no_link` |
| M4 §4.3: a relay without a valid hello is no anchor | `hp-net` `a_relay_without_a_valid_hello_is_no_anchor` |
| M4 §15.28: an invite punch counts from an anchor's link only | `hp-net` `an_invite_punch_counts_from_an_anchors_link_only` |
| M4 §15.15: at most 4 streams of a link wait for their circuit | `hp-net` `few_streams_are_held_before_their_circuit_is_opened` |

- **Still without one:** a circuit ends at its cap. The cap is 2 GB and stands in the function, and part C has it changed (for the device and the day), so the test belongs to that.
- **Corrected:** what a contribution level *does* in the router is tested (`hp-route` `tests/router.rs`, `stays.rs`). This list had it wrong.

## G. What was not read

M0 §8 to §12, HLD §10 to §12 against the code, HLD §18 and §19, `hp-crypto`, and in parts `hp-session`, `hp-store`, `forward.rs`, `linkhistory.rs`, `linkresume.rs`, the restore and the leave. M4c's code was only looked at here and there, and of M4 the router rules of §15.13 to §15.33 by their constants and tests alone. So this list isn't complete.

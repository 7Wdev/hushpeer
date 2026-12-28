# Hushpeer — Algorithms

Companion to `HLD.md`. The HLD says what the system does; this document fixes **how each decision is computed**, with the measurements that justify the choices. Where the two differ, this document wins for algorithms and the HLD wins for behaviour and decisions; §0.2 lists what this document changed in the HLD.

Status of each algorithm is marked: **[tested]** simulated or benchmarked here, **[analysed]** sized by calculation only, **[specified]** straightforward, to be covered by unit tests. Anything marked [analysed] must be simulated in `hp-sim` before it is relied on.

## 0. Summary

### 0.1 Measurements (2026-11-28)

**A1. Routing with the real mechanism.** Same model as HLD T2 (200 devices, 8 communities, 30 m range, 12 h, 400 messages to recipients in another community, 3 seeds), but routing sees only filters and sketches, never identities; 5 mailboxes per account, 3 mailbox tags per bundle; acknowledgements spread by gossip.

| Online devices | Protocol | Delivered | Median delay | Transmissions / message |
|---|---|---|---|---|
| 0% | spray-and-wait, 8 copies | 72.0% | 110 min | 7.6 |
| 0% | epidemic flooding | 100% | 36 min | 108.8 |
| 0% | idealised hush (exact identities and timers) | 98.6% | 107 min | 30.0 |
| 0% | **hush, this document's parameters** | **98.8%** | 105 min | **25.9** |
| 10% | hush | 98.8% | 93 min | 24.2 |
| 30% | hush | 99.1% | 47 min | 17.6 |
| 0%, easier mobility (15% roaming) | hush / spray-and-wait / epidemic | 99.3% / 88.0% / 100% | 102 / 110 / 35 min | 27.7 / 7.7 / 108.5 |

The blinded mechanism loses nothing against exact knowledge. False-positive hand-overs: 0.00 per message.

Parameter sweep (0% online), one parameter varied from the base:

| Parameter | Values → delivered / transmissions per message | Chosen |
|---|---|---|
| Heard-sketch size (bits) | 2^11: 96.5% / 59 · 2^12: 97.3% / 55 · 2^13: 97.8% / 42 · 2^14: 98.3% / 32 · 2^15: 98.5% / 29 | 2^15 on every link (M2 scale result; see §2) |
| Time bucket | 5 min: 98.3% / 35 · 15 min: 98.3% / 32 · 30 min: 98.4% / 28 · 60 min: 97.9% / 24 | 30 min |
| Second-hand knowledge (merging neighbours' sketches) | off: 98.2% / 29 · on: 98.8% / 51 | off |
| Spray copies | 4: 93.2% / 21 / 143 min · 8: 98.3% / 32 / 109 min · 16: 99.6% / 45 / 81 min | 8 (12 for high priority) |
| Mailbox tags per bundle | 1: 98.0% / 25 · 3: 98.3% / 32 · 5: 98.7% / 35 | 3 |
| Tag epoch × epochs listened | 6 h × 13: 98.3% / 32, filter 310 bits · 12 h × 7: 98.5% / 29, 168 bits · 24 h × 4: 98.2% / 29, 96 bits | 24 h × 4 |
| Interest-filter size | 2^13: 97.8%, 0.01 false hand-overs/msg · 2^14 and above: 98.3%, 0.00 | 2^15 |
| Filter salt period | 30 min: 97.5% · 60 min: 98.3% · 120 min: 98.1% | 60 min |
| Focus margin (buckets) | 0: 98.3% / 32 · 1: 98.2% / 26 · 2: 97.8% / 24 | 0 with 30-min buckets |

**A2. Cost of the per-contact decisions** (real BLAKE3; desktop / Galaxy S25 Ultra big core / phone efficiency cores).

| Operation | Desktop | Phone | Phone, efficiency cores |
|---|---|---|---|
| Derive a tag; derive its 4 filter positions | 0.08 µs each | 0.15 / 0.19 µs | — |
| Build own interest filter (96 tags), once per hour | 15 µs | 22 µs | 15 µs |
| Encode / decode an interest filter (390 B on the wire) | 1.0 / 1.4 µs | 3.4 / 5.2 µs | — |
| Scan 2 000 distinct carried tags against a neighbour's filter and both heard sketches | 10 µs | 53 µs | 136 µs |
| Same, 100 000 distinct tags (a full 200 MB relay store) | 2.8 ms | 3.9 ms | 3.8 ms |
| Recompute cached positions hourly, 100 000 tags | 7.8 ms | 12.8 ms | 8.8 ms |
| Relay-store index, evict lowest + insert, 400 000 entries | 0.12 µs | 0.23 µs | — |
| Duplicate check by `bundle_id` among 400 000 | 6 ns | 12 ns | — |
| Session lookup by hint, 2 000 sessions | 10 ns | 10 ns | — |
| Postage verify | 0.07 µs | 0.08 µs | — |
| Postage mint, 18 bits | 18 ms | 18 ms | 18 ms |

A device with a full relay store decides everything about a new neighbour in under 4 ms. Radio airtime, not computation, is the limit; the algorithms below therefore minimise bytes exchanged.

**A3. Path (leg) selection**, 10 simulated minutes, 200 seeds, 5 samples/s.

| Scenario | HLD v1.0 rule: switches | Rule of §7: switches | Time to first upgrade | Mean delay vs. perfect choice |
|---|---|---|---|---|
| Relay 120 ms, direct 40 ms appears | 1.0 | 1.0 | 1.8 s | 40.3 / 40.0 ms |
| 120 ms vs 110 ms (difference too small to matter) | 3.9 | 1.0 | — | 112.9 / 105.7 |
| 120 ms vs 92 ms | 1.2 | 1.0 | 2.2 s | 92.6 / 91.2 |
| Two equal noisy paths | 13.5 | 1.4 | — | 79.9 / 68.8 |
| Direct path congested 20 s every 2 min | 9.0 | 11.1 | — | 77.1 / 69.9 |
| Direct path dead 15 s every 3 min | — | 10.2 | — | 53.9 / 46.1 |

### 0.2 Changes this document makes to the HLD (already applied there)

1. **Filters are salted per hour, not per link** (§1). Per-link salts made it impossible to combine what a node heard from several neighbours. Cost: a node that connects to the same device twice within one hour can recognise it by its filter, even across the 15-minute link-identity rotation.
2. **Tag epoch 24 h, 4 epochs listened** (was 6 h × 13). Same delivery, filters a third of the size.
3. **Heard sketch** (§2) replaces the HLD's "horizon set with last-heard times". Second-hand knowledge is not shared.
4. **Live reachability limited to 2 links** (§5; was 4 hops), and not used at all where filters are saturated.
5. **Postage**: 22 bits for message bundles and 16 for symbol bundles (was 18 and 12). 18 bits takes 18 ms on a phone, not the 0.25 s the HLD assumed.
6. **Leg selection** (§7): two-speed estimator, damped margin, fast escape and return.
7. **Unmetered-first** rule (§8) and the contribution policy as a function.

---

## 1. Tags, filter positions, interest filter [tested]

```
tag(key, kind, ctx, epoch) = BLAKE3_keyed(key, kind ‖ ctx ‖ u64_be(epoch))[0..8]  epoch = unix_time / 86400
                             kind = "dev" (ctx = 16 B device_id) | "acct" | "mbox" | "grp" (ctx empty), each a fixed-length ASCII code
                             "acct" is listened for by every device of the account; it carries only content chunks (M2 approval C1).
                             Two devices of one account met within one salt hour share its 4 positions; they already share
                             their mailbox-duty and group tags, so this links nothing new.
                             invite, reply and recovery tags are constants and do not use this function (HLD §5.3, §5.5)
salt_key(period)           = BLAKE3_derive("hushpeer/v1/route/salt", u64_be(period))   period = unix_time / 3600
positions(tag, period)     = let h = BLAKE3_keyed(salt_key(period), tag)
                             p[i] = u16_be(h[2i..2i+2]) & 0x7FFF      for i in 0..4      (15-bit positions)
```

- **Interest filter** `I`: 32 768 bits, 4 positions per tag. Contents: for the current epoch and the 3 before it, the device's own device tag, the mailbox tag of every owner it serves, the group tags of its groups and of its owners' groups, any invite, reply or recovery tags it is listening for.
- Rebuilt at the start of every period (22 µs for 96 tags).
- **On the wire**: the sorted list of set positions, Golomb-Rice coded: parameter `r = floor(log2(0.69 · 32768 / n))`, each gap as `gap >> r` one-bits, a zero bit, then `r` low bits. 96 tags → 381 positions → 390 B, one S frame. If the coded form would exceed 4 096 B the dense bitmap is sent instead.
- **A filter that is nearly full counts as none (M5a; orch, 2026-12-23).** It matches nearly every bundle: its sender would be given them all by D, the cases L, G and R would stop for them, nobody would look for their recipients' anchors, and the node's own `R1` would fill up.
  - *Receiver:* more than `INTEREST_BITS_MAX` = 8 192 bits (25 %; by chance 1.6 % of bundles match such a filter) is as if no filter was sent, and the link's earlier one goes too. The link stays. The filters of one link may set `INTEREST_BITS_PERIOD_MAX` = 16 384 bits together within one salt period; a later one is ignored. Otherwise a new filter every second would come to a full one.
  - *Sender:* at most `LISTEN_TAGS_MAX` = 2 000 tags (about 7 200 bits): the own ones first, then the owners', then the anchor clients' (M4 §6.1).
  - *What is left to a forger:* 2 048 tags of its choice in each filter, as before, and by chance at most 23 % of the bundles per link and hour.
- **Folding**: a filter of 2^15 bits is reduced to 2^b bits by `position & (2^b − 1)`. All filters in the system use the same position function, so any filter can be folded to a smaller size and OR-ed with others of that size. No filter is ever expanded.
- A node's clock may be off; a node accepts and answers for the current period ±1 and builds `I` for the period its neighbour announces.

## 2. Heard sketch [tested]

Purpose: let a carrier ask "has this neighbour recently been near a device that listens for tag T?" without either side learning who that device is.

- Four Bloom filters `H[0..3]`, 32 768 bits each (unfolded; M2), one per half-hour bucket, newest first. `H[0]` covers the current half hour. Each bucket belongs to exactly one salt period and is tested with that period's positions.
- **Update**: on every contact, OR the neighbour's interest filter into `H[0]` (0.4 µs). Nothing else is ever merged in; a neighbour's own heard sketch is used for the decision of §4 and then discarded. (A1: merging it in doubled transmissions for no gain.)
- **Rotation**: every 30 minutes `H[3]` is dropped, the others shift, `H[0]` starts empty.
- **Recency** of tag `T` at a node = the smallest `b` such that `H[b]` contains `T`, or 4 if none. Lower is fresher. Usefulness window: 2 buckets by default (`b ≤ 1`); buckets 2–3 exist so that a contact starting just after a rotation still sees one hour.
- **On the wire**: each bucket Golomb-Rice coded or dense, whichever is smaller, **unfolded at 2^15 on every link**; at most 16.4 KB in total (35 S frames). M2 measured why: folded sketches saturate at devices that meet many neighbours, and focus then follows false recency (at 2 000 devices, 7% of focus moves were backed by a real contact when folded, 76% unfolded; delivery 51% → 65% and transmissions 208 → 47 per message, for +78% bytes per contact). A1 is unaffected.
- **A bucket that is more than 35 % full says nothing** (`HEARD_SATURATION`; M5a), in the own sketch and in a neighbour's: a sketch with every bit set would claim that its sender has just met everybody, and draw last copies by F. Four filters at the limit of §1 fill a bucket to 68 %. In M2's runs with unfolded sketches the guard changed nothing (`docs/reports/M2.md`, round 3).
- Sent **only on request**: a node asks for a neighbour's sketch only if it holds at least one bundle in the focus phase (§4, case F). The reply is cached for the duration of the contact and at most 5 minutes.

## 3. Contact procedure [specified; byte budget from A2]

When a link comes up (after the handshake of HLD §7.1), both sides run the same steps. Each step is cut short if the link drops; the order puts the most valuable bytes first.

| Step | Sent | Typical size |
|---|---|---|
| 1 | `Hello{period, caps: frame size, uplink, metered, battery class, store free: yes or no}` | 16 B |
| 2 | Ack offer: a Bloom filter of the `ack_commit`s this node holds acks for, newest first within the budget (10 bits each; M5a: it fills its frame, M2 §3.6). The peer tests the commits of the bundles it carries and asks for the matches; this node sends those 16 B `ack_secret`s; the peer hashes each against the bundle before purging. How much it may ask for, and of what: M2 §4.4. Every contact is a first contact: link identities rotate, so there is no "since last seen". | ≤ 0.5 KB + 16 B per match |
| 3 | Interest filter `I` | 0.4 KB |
| 4 | Bundles the peer's `I` matches (case D below), ordered by priority, then oldest first; those that were there before the link wait for the peer's first step 5 (§4.4) | — |
| 5 | Summary vector: Bloom filter of the `bundle_id`s this node holds that are candidates for the peer (10 bits each, 7 hashes, salted with the link's session key; M5a: it fills its frame, M2 §3.6) | one frame (0.5 or 1 KB) at least, 2.5 KB per 2 000 |
| 6 | Heard sketch, only if requested (§2) | 1–8 KB |
| 7 | Remaining transfers in the order of §4.3 | — |

Steps 2–3 are repeated when their content changes while the link stays up (a new period, new acks). Steps 5–7 are re-evaluated every 30 s on a standing link.

## 4. Forwarding decision [tested: A1, re-measured in M2]

**No revisits (M2):** the summary vector of §3 step 5 also lists the `bundle_id`s the node released in the last 6 h, so case S never hands a bundle back to an earlier holder.

### 4.1 State kept by a carrier

- **Bundle store**: `bundle_id → {bytes, copies, expiry, priority, postage_bits, received_from, flags}`; index on `bundle_id` (hash map) and an eviction index (§6).
- **Tag table**: `tag → [bundle_id]` over all distinct tags in stored bundles, with each tag's 4 positions cached for the current and previous period. Recomputed lazily when the period changes (12.8 ms for 100 000 tags). Every per-neighbour decision iterates distinct tags, not bundles.
- **Ack table**: `ack_commit → (ack_secret, expiry)`, holding only acks verified against a bundle this node held (or acks it produced as the recipient). The expiry is that bundle's expiry, so no expiry travels with an ack and an unverified value is never stored.
- `mine(tag)`: whether the tag is in this node's own interest filter (it is the recipient, a mailbox, or a false positive).

### 4.2 Decision for one bundle `x` held by `A` when neighbour `B` is present

Evaluate in this order; the first case that applies decides.

```
P  purge     if A knows ack(x) or x.expiry ≤ now                    → delete x
S  skip      if x ∈ B.summary_vector or x.received_from == B        → nothing
D  deliver   if any tag of x ∈ B.I and not mine(any tag of x)
                 send x to B with copies = 1
                 if x.copies > 1: x.copies -= 1   else: keep x (one copy) until its ack or expiry
                 (keeping the last copy: M2 measurement, 95.5% → 98.2% delivered at 0% online for +6.7 tx/msg;
                  a carrier cannot tell a mailbox from the recipient, so otherwise mailboxes absorb last copies)
L  live      if some tag of x ∈ B.R1 (§5: one of B's neighbours listens for it) and B.R1 is not saturated
                 send x to B with all copies; keep x with 0 copies   (B then delivers by case D)
G  gateway   if B.uplink and no tag of x matched D or L on any current neighbour
             and (B.unmetered or no unmetered uplink neighbour is currently connected)     (§8)
             and not x.flags.uplinked
                 send a copy with copies = 1; x.flags.uplinked = true
R  spray     if x.copies > 1 and not mine(any tag of x)
                 give = x.copies / 2;  send x to B with copies = give;  x.copies -= give
F  focus     if x.copies == 1 and not mine(any tag of x)
                 a = min over x.tags of recency(A.H, tag);  b = same for B.H
                 if b ≤ 1 and b + FOCUS_MARGIN < a:  send x to B with copies = 1; keep x with 0 copies
H  hold      otherwise keep x
```

Notes:

- **A bundle handed over whole stays (M5a; orch, 2026-12-23).** After L and F the holder, the author or any relay, keeps the bundle with 0 copies: only D still sends it, until its ack or its expiry. When the link ends before the peer's summary confirmed the hand-over, one copy comes back after L, none after F. The author behaves as a relay from then on, and 72 h after its first hand-over to a stranger it shows the bundle no longer, as a relay whose copy has gone; it still gives it by D. Rules, numbers and residuals: M4 spec §14.1 and M5a spec §5.3.
- **Mailboxes need no special code.** A mailbox's interest filter contains the tags it serves, so `mine()` is true and the bundle is held (cases D, R and F are all guarded by `not mine`). It leaves only by case D to the real owner (whose filter also matches) and by P. *(As built in M5a: by D′ to the owner's devices; and a bundle whose slot 0 names none of the owner's devices nor its account is carried on as well, as by any relay, M5a spec §5.4.)*
- **A mailbox recognises its owner** exactly, not by filter: it holds the owner's keys and checks the neighbour's device tag after the owner proves it inside a session. Bundles are handed over, then acknowledged, then purged.
- **False positives are harmless**: the receiver of a case-D bundle that cannot decrypt it simply becomes its carrier with one copy.
- **Recipients acknowledge** every bundle they decrypt. The ack returns over the same contact and spreads by step 2 of §3.
- Initial `copies`: 8; 12 for priority-0 bundles (call offers, contact requests).
- Internet-side delivery (tag delivery through anchors, HLD §7.4) is case D with "B" being the anchor or holder found by the tag lookup.

### 4.3 Transmit order within a contact

Contacts are short, so what goes first matters. Sort all pending transfers by the key:

```
( class,                       0 = D deliver, 1 = L live, 2 = G gateway, 3 = R spray, 4 = F focus
  priority,                    from the bundle header, 0 highest
  own_traffic_first,           0 if this node originated the bundle, else 1
  −postage_bits,
  expiry )                     soonest first
```

At most half of each contact's bytes go to bundles this node did not originate while its own are waiting, and at most half to its own while others are waiting (deficit round-robin between the two queues), so relaying cannot starve the user and the user cannot starve the relay duty (HLD D17).

### 4.4 Timing and duplicate rules [added in M3, measured on A1 and on PC↔phone]

These rules were found on real links in M3 (M3 spec §14). With them, A1 is 98.0% / 28.4 tx at 0% online, 99.1% / 30.0 at 10% and 99.5% / 24.4 at 30%, and PC↔phone first contact takes 5–12 s.

- **Consumed counts as released.** A bundle this node's own session consumed enters the released set (§4, G1). Bundles waiting for the session are listed in the summary vector.
  - Exception: a bundle on a tag the node *shares* (the LAN bundle of an invite it is joining) goes back to the relay store, so other openers still receive it.
- **Released ids are duplicates.** An incoming bundle whose id is in the released set is refused.
- **Decide on arrival.** These are decided alone, at once, and appended to the matching queue of every link that has a plan. They do not wait for the periodic re-evaluation (CONTACT_REEVALUATE):
  - a new own bundle;
  - a stored foreign bundle, at the first tick after its mix delay ends.
- **Fresh bundles skip a stale summary.** A bundle that cannot be in a peer's summary vector skips that summary's Bloom test. That is a bundle with `eligible_at > summary_at + MIX_DELAY_MAX`, whoever wrote it. A hit there can only be a false positive, and it would hold the bundle until the next summary.
- **A stranger's summary counts for own bundles too (M5a; stand-in and orch, issue #1).** Until then an own bundle that was not sent yet, or was created after the summary, skipped the Bloom test on every link. Nothing limits what a summary claims. So a neighbour whose filter had every bit set got every bundle this device wrote, and none that it carried: an origin test for anybody within reach of a link.
  - **Rule:** what only an author knows about its bundle counts for D and D′ alone, where a relay's bundle has the like (never sent on any link; made or eligible after the summary). For L, G, R and F an own bundle is tested as a relayed one is.
  - **A peer that claims everything** gets nothing for others, but for what became sendable more than `MIX_DELAY_MAX` after its last claim. That goes for own and relayed bundles alike, in the same share and at the same times (59.4 % and 60.2 % with a claim every 5 s, 12 000 of each; standard deviation 0.5).
  - **Why a limit on the filter's fill does not do:** the peer picks its size, and in a small one an honest fill reaches 69 %. Up to 7 % of the author's bundles would still be claimed by chance and come anyway.
  - **What the exception was for** was the false positives: one held an own bundle for up to 30 s. Filters fill their frame now (M2 §3.6), and they are 1 in 50 000 for up to 198 items. *What it costs:* toward a stranger that lists more than 791, an own bundle written before its summary waits up to 30 s in 1 case in 120. The recipient itself never does.
  - **A1, seeds 1 to 3, with and without:** 99.7 % both, at 23.9 and 23.9 transfers a message (0 % online), 26.5 and 26.4 (10 %), 21.7 and 21.8 (30 %); the same bytes per contact.
- **Case D skips a summary that came during the mix delay (M4 §15.15; provisional, for orch to confirm).** A bundle addressed to the peer skips the summary's Bloom test when it was still in its mix delay when that summary arrived (`eligible_at > summary_at`), the same test as for own bundles: this node could not have sent it before. At most one duplicate. Before this rule and the next, a false positive held one of a relayed first contact's 13 request fragments at its anchor for 36–123 s in 6 of 32 runs.
- **Held back by a summary alone (M4 §15.15; provisional).** A bundle addressed to the peer whose only obstacle is the peer's summary is decided again when the next summary arrives, with the re-sent ones below. A false positive in the next summary is independent: the filter's size changes from one to the next.
- **A new link waits for the peer's first summary (M5a; orch's ruling, issue #1).** Contact step 4 sends D and D′ before it knows what the peer has. After a link was replaced (a crossing dial, a rotation of the link identity) that was everything the node keeps for that peer, again: in `hp-netsim` about 67 bundles, all refused as duplicates, which took the peer's 64 tokens, and the pieces it lacked waited more than 10 s.
  - **Rule:** a bundle that could be sent before the link came up (`eligible_at < link up`) waits until the peer's first summary has been read, at most `FIRST_SUMMARY_WAIT` (2 s, an implementation constant, not HLD §17). Then step 4 goes on as before.
  - **What goes at once:** a bundle that became sendable since the link came up, a new own one or another's whose mix delay ended. It cannot have gone to this peer on an earlier link. Before, one that came between the peer's interest filter and its summary waited for the summary.
  - **L, G, R and F** never go before the first summary. A copy that comes back when another link ends did, by L or R, until this rule.
  - **Refused for want of tokens** before the first summary: offered again without waiting; the peer has said that it lacks it.
  - **The price:** a message from before the link goes when the peer's summary is there, no longer when its interest filter is. That is at most one round trip more, and one way when both ends come up at once.
  - **The limit counts per link**, and over links that end before a summary came it adds up per bundle, so links that keep ending early cannot hold a bundle for ever. No timer: every pull asks, and the node pulls at every tick (250 ms).
  - **A peer learns nothing from the wait.** Only the bundle's age and the link's decide, alike for an own and a relayed bundle, and never whether it was sent before. A rule by "never sent" would save the round trip, but a peer that keeps its summary back could then read from the timing which bundles this node has already given to someone.
  - **Never sent on any link, addressed to the peer (D, D′):** skips the summary's Bloom test, for another's bundle too (before, own ones only). It used to go ahead of the summary; now a false positive would hold it for 30 s. At most one duplicate, as before. Forgotten at a restart for another's bundle. **Residual:** a peer whose summary claims everything gets just the bundles for it that were never sent; before, it got just the own ones among them, which told it their author. By L, G, R and F it told the author too, until a stranger's summary counted for own bundles as well (above).
  - **Why 2 s:** from link up to the first summary, A1 (Bluetooth rate, 45 752 link ends, no radio latency) took 51 ms at the median and 81 ms at most; two nodes over loopback, debug builds on a loaded machine, 21–75 ms (6 link ends). A round trip comes on top. 2 s leaves room for a slow relayed path, and is short beside the 8 s that 64 wrongly sent bundles cost at `TOKEN_RATE_M`.
  - **A1, seed 1, 0 % online:** 99.2 % at **23.1** transfers a message, against 99.2 % at 25.6; median 96.2 min both times. Case D 4.76 a message, against 7.29. Without the exception for bundles never sent it is 21.9. At 30 % online: 99.2 % at 21.7, against 23.6.
- **No re-send before a newer summary.** Each link keeps the ids sent on it since the peer's last summary, and does not send them again on that link. When a newer summary arrives, the set is cleared and those bundles are decided again at once.
- **Refusal signal (M4):** a receiver that refuses bundles for want of tokens names them in `Refused` (route `0x0C`); the sender re-decides only those.
- **Unsent own bundles skip the summary test (M4), for D and D′ only (M5a, above).** An own bundle never yet sent on any link cannot be in any peer's summary.
- **Deferred delete (M4).** After an L or F hand-over, and for R's given copies, the sender parks the copies instead of deleting them.
  - If the peer's next summary lists the bundle, the parked copies are deleted.
  - If the next summary does not list it, they are restored and decided again.
  - If the link ends first, the hand-over counts as done, except that a bundle whose last copies went by L has one copy again (M5a, §4.2 Notes). Restoring all copies on link end was measured at 99.7% delivered but about 1.9× tx (A1), which misses the tx gates.
  - Symbol bundles are deleted at once, because summaries do not list them.
- **A paused node announces it (M4).** It sends Hello with `store_free_kib = 0`, and sends it again when it enters or leaves Paused. Toward a peer at 0, only D and D′ are used, never L, G, R or F. With these rules, A1 is 98.2% / 28.9 tx, 99.2% / 30.6 and 99.6% / 24.7.
- **Not adopted:** re-offering after a 5 s expiry. It cut the LAN p95 latency from 26–29 s to 8–15 s, but it cost 3.3 points of delivery on radio, and it broke relaying through a node that had been paused. The intended fix (M4) is a refusal signal: the receiver names the ids it refused for want of tokens.

## 5. Live reachability [analysed, not yet simulated]

For live paths (HLD §8.5) a node needs to know which tags are reachable right now through which neighbour.

- `R1(n)` = OR of the interest filters of n's currently connected neighbours, folded to 2^14.
- A node sends its `R1` to each neighbour when it changes, at most every 20 s. `R1` is never forwarded further. A node therefore knows, for each neighbour B: tag T is at B itself (`T ∈ B.I`, 1 link) or at one of B's neighbours (`T ∈ B.R1`, 2 links). **The live horizon is 2 links.** Longer live paths are not attempted; beyond 2 links, delivery is by bundles. This matches the call policy of HLD §12 (voice over at most 2 Bluetooth hops).
- **Saturation guard**: a filter whose fill ratio exceeds 50% is treated as "unknown" (not as "matches everything"). Sizing: each device contributes about 380 set bits; `R1` over 8 neighbours has fill 17% (false-positive rate 0.08%); over 30 neighbours 50% (6%). In crowds the live horizon therefore shrinks to direct neighbours automatically, which is where it is least needed.
- A `PathProbe` (HLD §8.5) goes to a neighbour B with `T ∈ B.R1`, and B passes it to its neighbour whose `I` matches; hop limit 2. A false positive ends in a dead end and a timeout of 2 s, after which the sender falls back to bundles.

## 6. Store management [specified; index cost from A2]

- **Eviction key** (lowest evicted first): `(priority_rank, postage_bits, remaining_lifetime_bucket, arrival_sequence)` where `priority_rank` is 0 for symbol bundles of the highest media layers and rises to the maximum for message bundles, so media quality is shed before messages (HLD §11). Ordered map; 0.23 µs per evict-and-insert on the phone.
  - **Exception (M5a; orch, 2026-12-23): a bundle with 0 copies goes before every other, whatever its rank**, so a message bundle handed over whole goes before a symbol bundle. Reason: its copies are at another device, and its holder keeps it only in case that hand-over was lost; before M5a the holder deleted it at the hand-over. With a full store more arrives, not less (`check4`, §16 item 4).
  - **An anchor's holds** (M5a, M4 §6.1): one that a client of its tag has had goes before those that nobody has had, in that client's quota or on that reserved tag.
- **Three stores with separate quotas**: own outgoing (never evicted, only expired; one handed over whole is evicted where a relay's would be, §4.2 Notes), mailbox duty (per-owner quota, then total cap), strangers' relay store. A bundle is charged to exactly one.
- **Admission**: reject if postage is below the minimum for its kind, if it is a duplicate, if its ack is known, or if it would evict something with a higher key.
- **Per-neighbour fairness**: a token bucket per link identity (burst 64 bundles, refill 8 per second on M links, 2 per second on S links). Bundles arriving over an authenticated contact session bypass it. Those from an own other device whose pair key proved the link (M5a §4.6) need no postage either, but keep to the bucket. So do those of a contact on a LAN link that is bound (M4 §15.15). A contact that keeps asking for more than the bucket gives, on a bound link of either kind, loses the link's binding.
- **Acks**: 16 B each plus expiry; at most 50 000 kept (800 KB), oldest expiry dropped first.

## 7. Leg selection [tested: A3]

Per leg, two estimators, updated from every acknowledged media packet on the active leg and from probes on other legs (5 probes/s while a leg is a candidate, 1 probe/s while it is standby):

```
on sample rtt:   jit  = (1−α)·jit + α·|rtt − srtt|;   srtt = (1−α)·srtt + α·rtt;   loss = (1−α/2)·loss
on missing:      loss = (1−α/2)·loss + α/2;   silent += 1          (silent resets on any sample)
delay = srtt + jit          score = delay + 400 ms · loss + penalty
```

`slow` uses α = 1/32, `fast` uses α = 1/4. `penalty` = 15 ms if the leg is metered (own side or reported by the peer or relay), 10 ms if it keeps a radio awake that would otherwise sleep.

```
margin(x) = max(0.2·x, 30 ms)

ELECTIVE UPGRADE   candidate.slow.score < active.slow.score − margin(active.slow.score) · 2^min(e, 4)
                   held for 2 s, and no switch in the last 10 s
                   e = number of elective switches in the last 120 s          (flap damping)
                   → probe, overlap, switch as in HLD §7.6

ESCAPE             active is silent for 300 ms, or
                   active.fast.delay > 1.5 · active.slow.delay + 30 ms and
                   candidate.fast.delay < active.fast.delay − margin(active.fast.delay)
                   held for 400 ms, and the candidate is not silent
                   → switch immediately (no probe; overlap if the old leg still delivers)
                   remember the old leg as `preferred`; 3 s hold

RETURN             the preferred leg's fast.score < active.fast.score − margin(active.fast.score)
                   held for 3 s → switch with overlap; clear `preferred`; 3 s hold
```

Escapes and returns do not count toward `e`. With only one leg, ESCAPE degenerates to the failover of HLD §7.6.

## 8. Contribution policy and unmetered-first [specified]

```
fn contribution(state) -> Level {
    if state.roaming                                   { return Level::RadioOnly }
    if state.battery < 20% && !state.charging
       || state.battery_saver || state.thermal_throttled { return Level::Paused }
    if state.battery < 50% && !state.charging          { return Level::SignalAndHold }
    Level::Full { caps: if state.metered { METERED_CAPS } else { UNMETERED_CAPS } }
}
```

Evaluated on every OS power or network event and every 60 s. Changes take effect on new work; work in progress finishes unless the new level is `Paused`.

**Unmetered-first** is one rule applied at every choice point. Given candidates `C` for a role:

```
usable    = { c ∈ C : c is reachable now and within its caps }
unmetered = { c ∈ usable : !c.metered }
choose from unmetered if it is non-empty, otherwise from usable
```

| Choice point | Candidates | Then choose by |
|---|---|---|
| Uplink for a bundle (§4.2 case G) | currently connected neighbours with `uplink` | best battery class, then longest contact so far |
| Anchor | relays from the swarm | own contacts first, then prefix diversity, then lowest RTT |
| Mix hop, data relay | relays | HLD §9.3; never metered for cover traffic |
| Which mailbox hands over | mailboxes holding the bundle that reach the owner | first to connect; a metered mailbox defers 60 s to give an unmetered one the chance |
| Own interface for relayed traffic | the device's interfaces | unmetered interface whenever one is up |

A device learns whether a peer is metered from the `Hello` of §3 or the relay's capability reply; the flag is self-declared and affects only preference, never correctness.

## 9. Connection race scheduling [specified]

Tiers of HLD §7.3 are started staggered so a fast success does not waste radio and battery on slow ones:

| Start | Tiers |
|---|---|
| 0 ms | 0 (local links), 1 (last known addresses), 2 (presence record → direct) |
| 0 ms | 3 (anchor-signalled punch), if the peer's record lists an anchor |
| +300 ms without success | 5 (peer relay through an anchor) |
| +1 s | 4 (DHT knock) |
| +3 s | 6 (Tor), or at 0 ms if "hide my IP" is set or UDP is known to be blocked |

On the first success the flow starts. Attempts for tiers ranked better than the winner continue to completion or their own timeout (15 s; 40 s for tier 4); worse-ranked attempts are cancelled, except one relayed leg kept as standby during calls. Presence-record lookups are cached for 10 minutes and refreshed in the background while a conversation is open.

## 10. Mailbox selection [specified; as built in M5a]

Daily, and when a mailbox has been unreachable for 72 h, each account scores its contacts and picks the top 5 not excluded by the user:

```
score(c) = 0.5 · uptime(c) + 0.3 · meet(c) + 0.2 · internet(c) − 0.3 · overlap(c, chosen)

uptime(c)   fraction of the last 14 days' hours in which any device of c answered or was seen
meet(c)     min(1, radio encounters with c in the last 14 days / 14)
internet(c) fraction of contacts with c that were over an unmetered internet path
overlap     1 if c is in the same encounter cluster as an already chosen mailbox, else 0
            (cluster: contacts usually met within the same hour as each other)
```

The overlap term spreads mailboxes across the user's social circles, which is what makes several mailboxes worth more than one. A replaced mailbox keeps what it holds until expiry and is still listened for during that time.

**As built (M5a, `hp-identity::mailbox`; confirmed by orch, 2026-12-16).** These are the definitions later versions must reproduce, so that every device of an account, on every platform, picks the same mailboxes:

- **Inputs, per contact account** (M5a §5.2, `contact_presence`, synced as `ContactPresence`):
  - `hours`: 336 bits, one per hour of the last 14 days. Bit `i` is the hour `ring_hour − i` (byte `i / 8`, bit `i % 8`, least significant first). Set when any device of the contact answered or was seen in that hour.
  - `unmetered`: the same layout. Set when that hour's contact was over an unmetered internet link.
  - `meets`: 14 daily counts, one byte each, saturating at 255. `meets[d]` is the day `ring_hour / 24 − d`. An encounter is a radio link, and until radio exists (M6) a LAN link (M5a V8).
  - `ring_hour`: the hour since the Unix epoch of bit 0. Moving the ring to a later hour shifts the bits and the days; whatever falls past 14 days is dropped. An event for an hour before the ring is ignored.
- **Merge** of two devices' rings for one contact: both are moved to the later `ring_hour`; then `hours` and `unmetered` by OR, and `meets` day by day by the larger count. A sum would count one encounter twice and would depend on how often the rings were merged; the larger count gives the same rings in any order, and again when repeated.
- **A clock that ran fast** (Stand-in's review of step 5). A ring whose `ring_hour` is more than `PREKEY_FUTURE_SKEW` (rounded up to one hour) ahead of the clock starts again empty when the device brings it to the clock (`Presence::at`), and a ring received from another own device that is that far ahead is not merged (`Presence::merge_received`), so one device's fast clock does not spread to the others. The merge itself stays a pure function of the two rings.
- **Terms**, in integer thousandths, each rounded down:
  - `uptime(c)` = set bits of `hours` × 1000 / 336;
  - `meet(c)` = min(1000, sum of `meets` × 1000 / 14);
  - `internet(c)` = set bits of (`hours` AND `unmetered`) × 1000 / set bits of `hours`, and 0 when `hours` is empty;
  - `overlap(c, chosen)` = 1000 if `c` is in the same cluster as any already chosen mailbox, else 0. **Cluster:** two contacts whose `hours`, moved to the same `ring_hour`, share more than half of their union (`2 · |a AND b| > |a OR b|`, and the union is not empty).
- **Score** in millionths: `500·uptime + 300·meet + 200·internet − 300·overlap`.
- **Pick:** greedy. The candidates (not excluded, not blocked, not provisional, not `full` or silent for 72 h today) are sorted by `account_id`, duplicates dropped; then, up to `MAILBOXES_MAX` times, the highest score given the ones already chosen is taken. A tie goes to the lower `account_id`.
- **Which device picks** (M5a §5.2): the lowest `device_id` among the own devices that saw the account's newest sync op in the last 24 h. Because the merge is order-free and the score is integer, any device that holds the same merged rings picks the same mailboxes (test `two_own_devices_fed_the_same_presence_in_any_order_choose_the_same_mailboxes`).
- **Slots:** a kept mailbox keeps its slot (so its key and tags do not change); a dropped one is released and its slot is free at once; new ones take the free slots, lowest first (M5a §5.2).

## 11. Relay selection for anchors and circuits [specified]

Candidates come from the relay swarm (HLD §7.4). Keep a table of up to 200 known relays with: first seen, last success, RTT, metered flag, prefix. Apply unmetered-first (§8), then:

- **Anchors** (2–3): relays of own contacts first; then draw two at random from different prefixes and keep the one with the lower RTT (power of two choices), repeating until the set is full. Replace an anchor after 3 failed keep-alives.
- **Guard**: HLD §9.3. **Middle and exit**: uniform random among relays first seen at least 24 h ago, subject to prefix diversity; uniform choice is deliberate, since choosing by performance would let an adversary attract traffic by being fast.

## 12. Media scheduling [specified; coding gain from HLD T3, T4]

- **Goodput estimate** to a recipient: exponentially weighted mean (weight 1/4 per report) of `bytes acknowledged / elapsed` from deficit reports (HLD §11.1 item 5), kept per path class (direct, mailbox/contacts, strangers).
- **Promotion**: start layer `k+1` over the mesh when `goodput · 600 s ≥ size(k+1)` and layer `k` is at least 80% acknowledged. Re-evaluated on every report.
- **Dealing symbols**: round-robin over currently connected neighbours weighted by their link rate, never more than `K/4` symbols of one object to one neighbour while others are available, so the loss of one carrier costs at most a quarter of the object.
- **Repair**: on a deficit report asking for `d` more symbols, send `d + max(2, d/20)` fresh symbols, continuing the symbol index where it left off.
- **Fast path**: on a direct flow, send the missing systematic symbols in index order, with `ResumeAt` after a break.

## 13. Group log ordering [specified]

Every member must derive the same state from the same set of operations.

```
1. Verify each operation's signature and that its predecessors are present; park it otherwise.
2. Order: repeatedly take, among operations whose predecessors are all placed, the one with the
   smallest (depth, operation_hash), where depth = 1 + max depth of predecessors.
3. Replay in that order. An operation is applied only if its author had the required role in the state
   produced by its own predecessors (HLD §10.4) and it is not voided by rule 4; otherwise it is recorded
   as rejected and has no effect.
4. Concurrency (neither operation is an ancestor of the other):
   - an operation by X is void if a concurrent applied operation removes, demotes or mutes X
     and was issued by someone entitled to do so;
   - Remove(X) beats a concurrent Add(X);
   - two concurrent SetProfile or SetPolicy: the one later in the order of step 2 wins.
5. State is recomputed from the last checkpoint whenever a newly arrived operation sorts before the tip.
   A checkpoint is taken every 64 operations; replay of 64 operations costs 64 hybrid-signature
   verifications ≈ 4.5 ms on the phone (HLD T1), and verified operations are cached so replay verifies nothing twice.
```

## 14. Request lanes and flood detection [specified]

- Lanes of HLD §5.3 are three bounded stores. *Others* is an ordered map keyed by `(work_level, arrival)`; when full, the lowest key is evicted.
- A request is classified in this order: blocked account → drop; valid access word → *Known*; any mutual-contact token matches → *Known*; else *Others*. Token check: compute the expected token for each own contact once per request (one keyed hash each, 0.15 µs), put them in a set, look up the 48 received tokens.
- **Flood detector** per link: hourly counts of *Others* requests in a 7-day ring. Trigger when the last 24 h exceed `max(20, 5 · mean daily count of the previous 6 days)`. Clear after 72 consecutive hours below half the trigger.

## 15. Scheduler: which class and path for an item [specified]

For each outgoing item the scheduler picks the first row whose condition holds, and re-plans on every link change.

| Item | Condition | Action |
|---|---|---|
| Call media | a flow leg exists | datagrams on the active leg (§7) |
| Anything | recipient device is a direct neighbour (radio or LAN) | send on that link |
| Message, receipt, signalling | a live path (§5) or a flow to the recipient exists | send on it, and also emit bundles if no ack arrives in 5 s |
| Message, receipt, signalling | internet available | mix circuit → tag delivery (HLD §7.4, §9.2); in parallel hand bundles to radio neighbours per §4 |
| Message, receipt, signalling | otherwise | bundles per §4 |
| Media layer ≤ 256 KB | no flow to recipient | symbols as bundles (§12) |
| Media layer > 256 KB | flow to recipient exists | stream over the flow |
| Media layer > 256 KB | otherwise | wait; contacts and mailboxes only, up to 8 MB (HLD §11) |
| Typing indicator | a flow exists | send; otherwise drop |

Per conversation, items are sent in causal order; across conversations, by priority and then by age.

## 16. What to verify in `hp-sim` (M2)

1. A1 reproduced by the production `hp-route` code: ≥ 97% delivered at ≤ 35 transmissions per message with 0% online; ≥ 98% at ≤ 27 with 30% online (relaxed from ≤ 25 by the owner, 2026-11-30, after M2 measured 99.5% at 26.4).
2. §5 live reachability: false dead-ends below 5% of probes at 8 neighbours; horizon correctly collapses under saturation.
3. §4.3 fairness: with a relay store full of strangers' bundles, the node's own messages still leave within the first half of a 10-second contact.
4. §6 eviction never drops a message bundle that has a copy left while a symbol bundle of lower rank is stored. One with 0 copies may go (§6, the exception): `check4` gives 46.8 % delivered against 39.5 % before, with 37 such evictions (64 bundles of relay store, 20 symbol bundles a step).
5. Sensitivity to clock error of ±10 minutes between devices: delivery within 1 point of the synchronised result.
6. Scale: 2 000 devices at the same density, to confirm sketch fill and byte budgets hold.

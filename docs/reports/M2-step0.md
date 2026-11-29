# M2 step 0: port check and the acknowledgement design

Date: 2026-11-29. Brief: `docs/briefs/M2-route-sim.md`, step 0. No spec written yet.

## Findings first

1. **The spike did not build as checked in.** It lies inside the workspace directory but had no `[workspace]` table, so cargo refused it. I added an empty `[workspace]` table to `spikes/route-sim/Cargo.toml`. I also added a `trace-hash` mode (the only use of the new `blake3` dependency there), which leaves the other modes unchanged.
2. **A1 reproduces exactly.** `cargo run --release -- final` gives every A1 number of `docs/ALGORITHMS.md` §0.1, to the rounding shown there. Two runs are byte-identical.
3. **The port is exact.** `hp-sim`'s contact traces have the same BLAKE3 as the spike's for all six A1 traces (seeds 1–3 with 5 % roaming, 101–103 with 15 %). This holds on Windows and on Linux (WSL), for both the spike and the port.
4. **Decision 5 (acknowledgements) has four problems, set out below.** Two are flaws that need a decision:
   - **4a.** Content chunks are shared by every recipient device, so they need more than 4 routing tags, and one device's ack would purge them for the others.
   - **4b.** ALGORITHMS §3 step 2's per-peer ack exchange cannot work with rotating link identities. Its Bloom-filter form cannot carry verifiable acks at all.

   Two are gaps the spec can fill:
   - **4c.** An ack must carry an expiry.
   - **4d.** Junk acks can push out real ones.

   Otherwise four routing tags are enough for every M2 bundle kind.

## 1. The spike's numbers against A1

`spikes/route-sim`, `cargo run --release -- final`, 43 s per run on the desktop:

```
variant                                        onl    deliv  med min  tx/msg  fp/msg    fill  sketchB  Ibits
snw L=8                                         0%    72.0%    110.3     7.6    0.00    0.0%        0      0
epidemic                                        0%   100.0%     36.4   108.8    0.00    0.0%        0      0
hush-ideal                                      0%    98.6%    106.8    30.0    0.00    0.0%        0      0
FINAL: 24h x4, 30min bkt x2, 2^14 sketch        0%    98.8%    104.9    25.9    0.00    8.0%     3100     96
snw L=8                                        10%    73.5%     99.3     7.4    0.00    0.0%        0      0
epidemic                                       10%   100.0%     15.9   106.2    0.00    0.0%        0      0
hush-ideal                                     10%    98.5%     96.5    27.7    0.00    0.0%        0      0
FINAL: 24h x4, 30min bkt x2, 2^14 sketch       10%    98.8%     93.2    24.2    0.00    8.0%     3100     96
snw L=8                                        30%    78.6%     47.3     6.3    0.00    0.0%        0      0
epidemic                                       30%   100.0%      5.8    92.4    0.00    0.0%        0      0
hush-ideal                                     30%    99.2%     49.8    19.3    0.00    0.0%        0      0
FINAL: 24h x4, 30min bkt x2, 2^14 sketch       30%    99.1%     47.3    17.6    0.00    8.0%     3100     96
final, sketch 2^13                              0%    98.2%    105.0    26.6    0.00   15.2%     2650     96
final, margin 1                                 0%    98.1%    101.8    21.1    0.00    8.0%     3100     96
final, window 4 (2h)                            0%    98.8%    105.8    26.8    0.00    8.0%     3100     96
final, L=12                                     0%    99.4%     89.2    33.0    0.00    8.0%     3100     96
final, L=16                                     0%    99.8%     81.2    38.5    0.00    8.0%     3100     96
EASY roam 15%: snw                              0%    88.0%    110.1     7.7
EASY roam 15%: epidemic                         0%   100.0%     35.2   108.5
EASY roam 15%: FINAL                            0%    99.3%    101.7    27.7
```

| A1 row (ALGORITHMS §0.1) | A1 | Spike now |
|---|---|---|
| 0 %, spray-and-wait 8 | 72.0 % / 110 min / 7.6 | 72.0 % / 110.3 / 7.6 |
| 0 %, epidemic | 100 % / 36 / 108.8 | 100.0 % / 36.4 / 108.8 |
| 0 %, idealised hush | 98.6 % / 107 / 30.0 | 98.6 % / 106.8 / 30.0 |
| 0 %, hush | 98.8 % / 105 / 25.9 | 98.8 % / 104.9 / 25.9 |
| 10 %, hush | 98.8 % / 93 / 24.2 | 98.8 % / 93.2 / 24.2 |
| 30 %, hush | 99.1 % / 47 / 17.6 | 99.1 % / 47.3 / 17.6 |
| easier mobility: hush / snw / epidemic | 99.3 / 88.0 / 100 %; 102 / 110 / 35 min; 27.7 / 7.7 / 108.5 | 99.3 / 88.0 / 100.0 %; 101.7 / 110.1 / 35.2; 27.7 / 7.7 / 108.5 |
| §2: sketch folded to 2^13 | 98.2 %, 26.6 | 98.2 %, 26.6 |

No difference. The spike iterates `HashMap`s with Rust's random per-process seed, yet two runs printed identical output.

## 2. The port of the trace generator

`crates/hp-sim` (new; workspace member; opt-level 3): `model.rs` holds `Rng` (SplitMix64), `trace`, `trace_sized` (devices, area and steps as parameters, for the 2 000-device run), and `trace_hash`. Every draw and every floating-point operation is the spike's, in the same order. The only change is the container that finds nearby pairs: an ordered map instead of the spike's `HashMap`. The pairs are sorted afterwards in both, so the result does not depend on it.

Hash encoding, the same on both sides: for each step `u32_be(pair count)`, then `u16_be(a) ‖ u16_be(b)` per pair; then `u8(home)` per device. BLAKE3.

```
seed 1 roam 0.05: 4320 steps, 197130 contact pairs, trace 87d0532d51105952e4bd7345d8580b2bfac985b1107ec8113e76468949a65778
seed 2 roam 0.05: 4320 steps, 250553 contact pairs, trace c4e8b7b36715beca004a979baba92ad252174ee65472c710501553c0ae4e0261
seed 3 roam 0.05: 4320 steps, 253782 contact pairs, trace a119abdc8edf56185405a3f9234f9f1fab486304cf6d8414559d995555bee617
seed 101 roam 0.15: 4320 steps, 164828 contact pairs, trace 4c123944cdc90c87fd685a6100ec60f4eacd523115815da43985b9c6926f8090
seed 102 roam 0.15: 4320 steps, 185953 contact pairs, trace 3739e2978bee5b168a459a4318209fe52171ff4ffb9865fd86cb5e78b83cf745
seed 103 roam 0.15: 4320 steps, 174802 contact pairs, trace e6c528b92d4e4f578d42d530da83debfbcfb39bd3944b4232bd87b6a46a6f0bb
```

These are the spike's `trace-hash` output on Windows. The spike on Linux, and `cargo test -p hp-sim --release` (`tests/port.rs`) on both Windows and Linux, print the same six lines. The test asserts the pair counts and hashes. Clippy is clean on `hp-sim`.

The model uses `ln`, `sqrt` and `cos` from the platform's maths library. The hashes agree on Windows (MSVC) and Linux (glibc). Android and Apple targets are not checked; the simulator only needs to run on desktops.

## 3. Decision 5 (acknowledgements) against HLD §8.3–§8.4 and ALGORITHMS §3–§4

The design: the sender derives a 16 B `ack_secret` per bundle and puts `ack_commit = BLAKE3(ack_secret)[0..8]` in tag slot 5, so routing uses at most 4 real tags. The ack is `ack_secret`; a carrier hashes it and purges the bundle whose slot 5 matches. For a ratchet envelope, `ack_secret = DERIVE("hushpeer/v1/session/ack", mk, 16)`.

What holds:

- **Only the two ends can produce the ack.** `mk` exists only at the sender and the recipient, and the derivation is one-way, so publishing `ack_secret` reveals nothing about `mk`.
- **A mailbox cannot ack early** (it has no `mk`). It holds the bundle until the owner has decrypted and acked it.
- **A device that decrypts the same envelope twice** no longer has `mk` the second time. It answers from the ack it stored the first time.
- **Undecryptable or held envelopes** (no session yet, skip limit) are not acked, and their copies keep travelling. That is correct.
- **Fan-out to several devices** produces one envelope per device, each with its own `mk`, so a separate bundle and a separate ack.
- **Forging an ack** for a given commit needs a second preimage of a 64-bit truncated hash, about 2^64 BLAKE3 evaluations, to purge one bundle. Accidental collisions are negligible: 50 000 acks against 400 000 stored bundles at 2^-64 is about 10^-9 per node.
- **Routing skips slot 5**, since its position is fixed. It never tests the commit against filters, so it causes no false hand-overs.
- **Four routing tags are enough for these bundles:**
  - a message to one device: device tag plus 3 mailbox tags. That is A1's chosen 3, and mailboxes differ per copy;
  - self-sync to an own device: the same shape;
  - a contact request: `invite_tag` plus up to 3 of the inviter's mailbox tags;
  - a reply on a reusable link: `reply_tag`;
  - group bundles: not acknowledged, and M5.

Problems:

**4a. Content chunks break both "4 tags" and "one ack per recipient" (flaw).**
- M1b §7.2 sends each chunk **once** for all recipient devices. The pointer that reaches each device names the shared `content_id` and `CK`.
- A chunk bundle must therefore reach every recipient device: up to 8 peer devices plus the sender's own other devices. That is more device tags than 4 slots hold, even before mailbox tags.
- An `ack_secret` derived from `CK` would let the first recipient to finish purge the chunks network-wide before the others have them. This is the same problem decision 5 already names for groups.
- Options, for the orchestrator:
  1. Send chunks per recipient device, each copy tagged for that device with its own ack. Cost: one set of chunk bundles per device, which multiplies large-message traffic by the number of devices.
  2. Send chunks once with several device tags, up to 4 routing slots, and split the recipients into groups of at most 4 per chunk copy. Never ack chunks; they expire like group bundles. The pointer, which is per device and acked, tells the sender each device got the message; carriers then hold chunks until expiry.
  3. Option 2, but derive the chunk ack from all recipients' acks, for example purge once the pointer acks of all recipients have been seen. Carriers cannot link pointer acks to chunks without learning the relation, so this leaks.

  I suggest option 2 for M2. It needs nothing new on the wire and matches the group rule.

**4b. The ack exchange of ALGORITHMS §3 step 2 cannot work as written (flaw).**
- It sends "new acknowledgements since this peer was last seen", and on first contact a Bloom filter of all live acks.
- Peers have no stable identity: `node_key` and the Bluetooth address rotate every 15 minutes (HLD §7.1), and a carrier must not keep per-device history anyway. So in practice every contact is a first contact.
- A Bloom filter of acks cannot carry a verifiable ack. If it holds the `ack_secret`s, the receiver cannot test it: it knows only the commits of its own bundles. If it holds the commits, anyone can insert a commit taken from a bundle's slot 5, and purging on it would let any carrier cancel any bundle. That breaks "only the recipient can produce an ack".
- A sound exchange, for the spec:
  - A sends a Bloom filter of the `ack_commit`s it holds acks for (recent ones first, within a byte budget);
  - B tests the commits of the bundles it carries and asks for the matching ones;
  - A answers with the 16 B `ack_secret`s, and B verifies each by hashing before purging.
- Cost: 10 bits per ack in the filter, plus 16 B per requested ack.
- B's request tells A which bundles B carries, but only among those A already knows are acked, and the summary vector of step 5 already shows as much. A1 spread acks by exchanging the full sets, which is what the sim will measure against.

**4c. An ack must carry an expiry (gap).** ALGORITHMS §4.1 keeps an ack "until the bundle it cancels would have expired". A carrier that never held the bundle does not know when that is.
- Either the ack carries the bundle's `expiry` (4 B, so 20 B per ack instead of 16);
- or carriers keep every ack for a fixed `BUNDLE_MAX_LIFETIME` (72 h). But mailboxes hold bundles for 30 days, and an ack dropped after 72 h would no longer purge a mailbox copy that reaches a carrier later.

I suggest carrying the expiry.

**4d. Junk acks can push out real ones (gap).** A random 16 B value is a well-formed ack for no bundle; a carrier cannot tell it from an ack for a bundle it never saw. The ack table is capped at 50 000, oldest expiry dropped first, so a neighbour can flush the table with junk.
- Mitigation: count acks against the per-link token bucket of §6, and keep acks that matched a stored bundle in preference to unmatched ones.

Smaller points, for the spec:
- **Setup fragments and contact-request fragments** need an `ack_secret` from a secret both ends hold. `setup_id` and `object_id` are public hashes of the bytes, so they won't do. Use a derivation from the setup's shared secret (`S` of M1b §3.2), so the inviter can ack a contact request once it opened it.
- **HLD §8.4 says `ack_id = H(bundle_id ‖ secret in payload)`.** Decision 5 replaces this; HLD §8.4 and ALGORITHMS §3 (ack sizes, the Bloom form) need the same change.
- **HLD §6.5 calls the "Delivered" receipt (a content object in the session) the acknowledgement that lets carriers purge.** With decision 5, the bundle-level ack does that job and the receipt only tells the sender. The text should say so.

## Files

- `spikes/route-sim/Cargo.toml`: `[workspace]` table, `blake3` dependency.
- `spikes/route-sim/src/main.rs`: `trace-hash` mode.
- `crates/hp-sim/` (new): `Cargo.toml`, `src/lib.rs`, `src/model.rs`, `tests/port.rs`.
- `Cargo.toml`: workspace member, workspace dependency, release profile for `hp-sim`.

Nothing committed.

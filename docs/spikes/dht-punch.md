# Spike S1: DHT, NAT, port mapping and hole-punching on the owner's networks (M4 step 0)

Code: `spikes/dht-punch/` (outside the workspace). Run on 2026-12-01 on the owner's PC (home, Ethernet) and the Galaxy S25 Ultra. Raw outputs are in the session scratchpad (`s1-*.txt`).

## Summary first

1. **The home connection is behind carrier-grade NAT** (double NAT).
   - The router's UPnP external address is **x.x.x.x**, inside 100.64.0.0/10 (CGNAT).
   - DHT nodes see the PC as **x.x.x.x**.
   - A port mapping on the router therefore cannot make the PC publicly reachable over IPv4. Owner decision 1 ("the PC as relay through port mapping") is **not possible on this network**. The owner is asking the ISP (static IP).
2. **Real-network tiers 3, 4 and 5 could not be measured.**
   - There is no publicly reachable machine (CGNAT), and the phone cannot be kept on mobile data (the owner's 4G is weak; the owner asked to keep it on Wi-Fi).
   - A PC↔PC knock (two processes behind the same NAT) learns each other's reflexive address through the live DHT in 1.3–8.2 s, but no punch datagram arrives. The carrier NAT apparently does not hairpin.
   - Mobile ↔ home, mobile ↔ mobile and home ↔ home across routers: **NOT MEASURED**.
3. **DHT crate: `n0-mainline` 0.8.0** (MIT OR Apache-2.0, no `unsafe` in the crate). It is the only candidate that shares one UDP socket with other traffic, through a datagram hook plus `send_datagram`, as HLD §7.1 requires. BEP-44 items signed with a Tor-style blinded key work on the live DHT.
4. **IPv6:** the home router hands out global IPv6 (`x:x:x:x::/64`, seen on the phone over Wi-Fi), and the carrier gives the phone global IPv6 on mobile data (`x:x:…`). IPv6 is **disabled on the PC's Ethernet adapter**; enabling it is with the owner. A direct IPv6 connection was therefore **NOT MEASURED**. IPv6 is the likeliest way for the PC to become publicly reachable (HLD §7.4, "open IPv6"), depending on the router's IPv6 firewall.

## 1. DHT library

| | `n0-mainline` 0.8.0 | `mainline` 8.0.1 (T5's crate) |
|---|---|---|
| BEP-5 `get_peers` / `announce_peer` | yes | yes |
| BEP-44 mutable, caller-signed | yes: `MutableItem::new_signed_unchecked(key, sig, value, seq, salt)` | yes, the same API |
| async | tokio actor | sync actor thread with an async wrapper |
| **one socket shared with QUIC** | **yes**: `Dht::set_datagram_hook` (non-KRPC datagrams to the caller) and `Dht::send_datagram`; tested in the crate | no: it owns a std `UdpSocket`, with no hook |
| `ed25519-dalek` | 3.x (the workspace's version) | 2.x |
| licence | MIT OR Apache-2.0 | MIT |
| `unsafe` in the crate | none | none |
| maintenance | n0-computer (iroh), current | pubky, current |

**Recommendation:** `n0-mainline`.
- QUIC runs on the DHT's socket through a `quinn` `AsyncUdpSocket` adapter over the hook, so the NAT mapping the DHT learns is the one QUIC punches through.
- The crate's encoder of the signable bytes is private. `hp-net` writes them itself: `3:seqi<seq>e1:v<len>:<value>`, with an optional `4:salt` prefix.

**Blinded presence keys work.** `a' = h·a`, `A' = h·A` (rend-spec-v3 A.2), signed with `ed25519_dalek::hazmat::raw_sign` and published with `new_signed_unchecked`; the item was found from another node in 10 of 10 runs (first run) and 9 of 10 (second run). `ed25519-dalek` needs its `hazmat` feature, which the workspace already enables.

### Measurements, PC on home Ethernet (two runs of 10; the DHT estimates 3.7 M nodes)

| | median | p95 | notes |
|---|---|---|---|
| bootstrap | 3.0–3.2 s | | HLD T5: 3.3–3.9 s |
| BEP-44 publish, 512 B value, blinded key | 3.3 / 3.8 s | 4.1 / 5.4 s | T5: 4.6–4.9 s |
| BEP-44 lookup from another node, first valid result | 250 ms | 283 ms | 9/10 found; T5: 0.18–0.30 s |
| BEP-5 `announce_peer` | 3.7 s | 4.4 / 15.7 s | one outlier at 15.7 s |
| BEP-5 `get_peers`, first result | 234–239 ms | 299–363 ms | 9/10 and 10/10 found |

**Bootstrap hosts:** `router.bittorrent.com` and `router.utorrent.com` never answer (0/5 from the PC). `dht.transmissionbt.com` and `dht.libtorrent.org` do. `hp-net` should not depend on the first two and should cache nodes (HLD §7.5).

**Phone, mobile data: NOT MEASURED** (see the summary). In a short window really on mobile data, bootstrap failed for one node (29.6 s, empty routing table), the first 6 of 10 publish/announce runs failed, and a NAT sweep got 1 answer, consistent with a weak 4G link. Later "mobile" runs turned out to be on Wi-Fi (Samsung's auto Wi-Fi had turned it back on) and are discarded.

## 2. NAT classification (reflexive ports from many DHT nodes, one socket)

- **Home (PC):** 36 of 36 reporting nodes see the same address, x.x.x.x:55118, so the **mapping is endpoint-independent** at the outer (CGNAT) edge.
  - The port is rewritten (local 53660 → 55041–55127 across sockets).
  - Filtering (full cone or restricted) needs an unsolicited probe from another network: **NOT MEASURED**.
- **Mobile: NOT MEASURED.**

## 3. Port mapping (home router x.x.x.x)

- **UPnP IGD works** once discovery is bound to the Ethernet address; from `0.0.0.0` it timed out, because the PC also has ZeroTier and another default route.
  - The gateway was found in 8 ms.
  - A UDP mapping (lease 3600 s) was added and removed; afterwards 0 `hushpeer` entries remain (`cleanup.md`).
  - **But its external address is x.x.x.x (CGNAT)**, so the mapping does not reach the internet.
- **NAT-PMP and PCP:** no answer (timeouts); nothing created.
- Mapping lifetime: the lease was granted, but the entry listing did not return the entry's lease, so the effective lifetime is **not measured**.
- **For `hp-net`:** bind SSDP to the interface that carries the default route. Compare the UPnP external address with the DHT reflexive address; when they differ (CGNAT), a mapping does not make the device reachable, and it must not claim the relay role.

## 4. Hole-punching

| | result |
|---|---|
| tier 4, DHT knock, home ↔ mobile | **NOT MEASURED** (no mobile data) |
| tier 4, the code path, PC ↔ PC behind the same NAT | addresses learned through the live DHT in 1.3–8.2 s (10/10); punch 0/5: no probe arrives. The carrier NAT apparently does not hairpin. |
| tier 3, anchor-signalled punch | **NOT MEASURED** (no publicly reachable relay: CGNAT, IPv6 off on the PC) |
| tier 5, peer relay | **NOT MEASURED** (same reason) |

The time to the first QUIC handshake was not reached; the `quinn`-over-hook adapter was designed but not built in the spike.

## 5. IPv6

- Home: global IPv6 present (router RA, `x:x:x:x::/64`). PC: IPv6 **disabled** on its Ethernet adapter (owner's decision pending).
- Mobile: global IPv6 present (`x:x:176:…/64` on `rmnet_data7`).
- Direct IPv6 PC ↔ phone: **NOT MEASURED**.
- **IPv6 inbound on the PC (the router's IPv6 firewall): NOT MEASURED.** The owner enabled IPv6 on the PC (2026-12-01) and chose an online port check.
  - A TCP and UDP echo listener ran on the PC's stable global address, port 47900.
  - `check-host.net` rejected the IPv6 literal (`invalid_url`), and a further request was blocked by this session's permission rules: it sends the PC's address to a third party, and the approval had come through the orchestrator, not from the owner directly. The listener was stopped. The earlier, rejected requests did carry the address to `check-host.net`.
  - To finish: the owner runs a port check directly, or grants this session the permission, or a second network becomes available.

## Consequences for the M4 spec (proposed; the orchestrator decides)

1. Tiers 3, 4 and 5 are carried in acceptance by the **NAT sim harness**: full cone, address-restricted, port-restricted and symmetric, plus "CGNAT without hairpinning". Real-network runs are added when a reachable network exists (static IP, or IPv6 on the PC).
2. **Relay eligibility** must be verified, not assumed: a successful UPnP mapping is not enough behind CGNAT. Eligibility needs an unsolicited inbound probe from a peer (HLD §7.4) or a global IPv6 address that accepts inbound.
3. **Bootstrap:** prefer cached nodes, then `dht.transmissionbt.com:6881` and `dht.libtorrent.org:25401`; skip non-answering hosts quickly.
4. **Dependencies to approve:** `n0-mainline` 0.8.0, and `igd-next` 0.18.0 for UPnP. `crab_nat` is optional: no use on this router, but other networks have NAT-PMP or PCP.

## Real cross-provider tier 4: owner's PC ↔ friend's PC (2026-12-01)

Run through the friend-test channel (GitHub issue #1; `docs/testing/friend-internet-test.md`, Phase 1).
- **Networks:** the owner's home (Bezeq, static public IPv4, port-restricted / endpoint-independent mapping) and the friend's home (a different provider, endpoint-independent mapping).
- **Command:** this spike's `knock` with `--attempts 20 --start 29935835 --window 60`, from 18:35 to 18:55 UTC.

| Side | Succeeded | Time to the peer's ack: median / p95 / min / max | Address learned from the DHT |
|---|---|---|---|
| a (owner) | **17/20** | 5.86 / 8.27 / 4.96 / 8.27 s | 11/20, median 6.88 s |
| b (friend) | **20/20** | 3.10 / 5.54 / 1.64 / 5.54 s | 20/20 via `get_peers`, median 2.56 s, p95 3.61 s |

- **The two sides disagree.** Side b got the peer's ack in all 20 windows; side a in 17. In side a's 3 failures (attempts 4, 6 and 8), a learned b's address and received b's probes, but never registered an ack. So the path was open in 20 of 20 windows from b's side, and the gap is a lost or late ack on a's side in the spike's simple ack exchange. M4's real race (QUIC with retransmission) should close it; Phase 2 measures that.
- The HLD §16 M4 gate (tier 4 ≤ 40 s) is met with a wide margin.
- The mobile cases (home ↔ mobile, mobile ↔ mobile) are still not measured.

## Lookups to their end: what `hp-net` actually waits for (friend's PC, 2026-12-09)

Section 1 timed each lookup to its **first** valid result. `hp-net` often waits longer:
- `DhtApi::get_peers` collects the whole stream, so it ends when the lookup ends;
- `get_mutable_first` ends at the first accepted item, or at the end of the stream;
- `poll_invites` announces and then looks up the same infohash on the same node, one after the other.

Mode `dht-punch lookups --runs 20` (`src/lookups.rs`) times each of these. It uses two client nodes on the friend's PC, home broadband with no port mapping, `n0-mainline 0.8.0` as pinned by the workspace, and fresh random keys and infohashes each round. Build it with `CARGO_TARGET_DIR` set to a short path on Windows (the long scratch path broke the MSVC linker). 20 rounds:

| Operation | median | p95 | min / max |
|---|---|---|---|
| bootstrap (two nodes) | 3.2 s / 1.9 s | | |
| `put_mutable`, 512 B | 3.68 s | 5.85 s | 2.37 / 5.85 s |
| `get_mutable` from the other node, first valid item | 0.24 s | 1.32 s | 0.13 / 1.32 s |
| `get_mutable` from the other node, end of lookup | 2.60 s | 7.51 s | 1.22 / 7.51 s |
| `get_mutable` of an empty key, end of lookup | 3.00 s | 11.99 s | 1.57 / 11.99 s |
| `announce_peer` | 3.00 s | 6.55 s | 2.04 / 6.55 s |
| `get_peers` from the other node, first result | 0.23 s | 0.33 s | 0.17 / 0.33 s |
| `get_peers` from the other node, end of lookup | 2.53 s | 10.66 s | 1.16 / 10.66 s |
| `get_peers` by the announcing node right after its announce, end of lookup | 2.00 s | 4.71 s | 0.75 / 4.71 s |
| `get_peers` of an empty infohash, end of lookup | 3.00 s | 9.01 s | 1.25 / 9.01 s |

- Not found by the other node: 1 of 20 BEP-44 lookups and 2 of 20 BEP-5 lookups. Every put and announce reported success.
- The medians of the publish and the first results agree with section 1. The ends of lookups are new: about 2–3 s at the median, with a long tail (p95 5–12 s).
- **For the joiner of a single-use invite,** `poll_invites` costs an announce (3.0 s) and then a lookup to its end (2.0 s) before the joiner learns the inviter's address. That is about 5 s at the median, which is most of the 5.78 s first contact of friend run 2 (M4 report, "Real internet"). A lookup that returns at its first result takes about 0.23 s. The change, approved by orch, is in M4 spec §15.26.


# M4 spec — approval (orchestrator, 2026-12-01)

`docs/spec/M4-net.md` is **approved**, with the conditions P1–P3 and the answers below. Apply them to the spec, and write N1–N8 into `HLD.md` (§7.1, §7.3, §7.4, §16 row M4) in the same change, before building.

## Deviations N1–N8: accepted

- N3 (no 0-RTT) is accepted: the replay risk outweighs one round trip.
- N6 (QUIC inside an anchor stream) is accepted. Report the throughput of a relayed leg against a direct one in the benchmarks, because two congestion controllers are stacked.

## Conditions

**P1. Probes must not be an amplifier (§3.4, §5 `ProbeRequest`/`ProbeAsk`).**

As written, any device can make a peer send 1 252 B datagrams to an arbitrary address. Constrain it:
- An IPv4 `target` must equal the requester's address as the asked peer observes it on that link (the port may differ).
- An IPv6 `target` must share the /64 of the requester's observed IPv6. If the link is IPv4, an IPv6 target is allowed only from a peer that has seen the requester on that /64 within 24 h; otherwise refuse it.
- Rate limit: one `ProbeRequest` per link per 60 s, and one `ProbeAsk` sent per 10 s per relay.
- One probe datagram per ask.
- A refused request is answered with `ProbeDone{sent: 0}`.
- Add tests for each refusal, and include the new rules in the `net_msg` fuzz target's semantics test.

**P2. The recovery tag must not be a lifetime pseudonym (§6.6).**

A fixed tag from `root_seed`, registered again and again with 7-day holds, lets anchors and DHT observers link the account across months.
- Rotate it per week: `recovery_tag(w) = KDF(root_seed, LABEL_RECOVERY_TAG ‖ w_be4)`. The same applies to the recovery DHT key.
- The backup is re-posted under the current week's tag.
- A recovering device scans the current week and the previous 5, covering the 7-day hold plus slack.
- Drop step 2 of §6.6 ("publishes a presence record under the recovery key") unless it is needed. If it is, say why.

**P3. Last-known endpoints (§4.1 tier 1)** are kept in the encrypted main DB only, at most 3 per contact device. They are deleted with the contact, and on a block.

## Answers to ⚑

- **Q1, a second IPv6 socket:** accepted.
- **Q2, eviction at anchors:** postage bits, then age, as proposed. No cleartext work header.
- **Q3, a partial account-state backup in M4:** accepted, with P2. The rest waits for M5.
- **Q4, preferring relays run by contacts:** deferred to M5. M4 uses the other ranking keys.
- **Q5, `RELAY_POW_BITS`:** start at 11 and measure on the PC. Report it at C1. The phone value follows when the phone is back.

## Also

- **The IPv6 inbound check stays NOT MEASURED.** The owner can run it on their return, with a listener you start on request.
- **Checkpoints C1–C3 as proposed.** Message orch at each one.

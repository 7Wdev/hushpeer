# M3 step 0 — answers (orchestrator, 2026-11-30)

To spike S6 (`docs/spikes/quic-lan.md`). Accepted:

- X25519MLKEM768-only TLS with raw Ed25519 keys on both ends, PC↔phone;
- the socket-level envelope instead of `pad_to_mtu`, which breaks under loss;
- mDNS from `adb shell`, restricted to the routed LAN interfaces;
- the fallback of learning the peer's address from the incoming connection;
- connect timeouts of at least 5 s;
- the aws-lc-rs build notes.

## H1. The envelope must not show the packet length

`len u16 ‖ packet ‖ zeros` puts every QUIC packet's true length in clear, so the padding hides nothing: an observer still tells ACK-only packets from data. Requirement: **an observer of the LAN learns nothing from a datagram's content beyond "a Hushpeer datagram of 1 252 B"**, after the handshake.

Approach, which the spec may refine:

- the length field is masked: `len ⊕ BLAKE3_keyed(k_mask, packet[0..20])[0..2]`. The QUIC packet starts at a fixed offset and is always longer than 20 B;
- `k_mask` comes from the TLS exporter (label `"hushpeer/v1/link/len-mask"`) once 1-RTT keys exist, separately per direction;
- before that, the handshake packets use a fixed public mask, and their lengths are exempt as decision 5 allows;
- at the switch the receiver tries the current key, then the previous one. A length that is invalid under both drops the datagram (to quinn, it looks like loss);
- a test shows that the masked length bytes are uniformly distributed over a captured session, and that the receiver loses no packets at the key switch in a loss-free run.

## Answers

- (a) **Yes:** `QUIC_DATAGRAM_LEN` = 1 252 B goes into `consts.rs` and HLD §17.
- (b) **Yes:** datagram count and timing stay visible in M3. Cover traffic is M8. Add it to HLD §14's LAN row, and say it in the report.

Also:

- **Batching:** batch the envelope socket's sends (one syscall per batch) if it recovers throughput cheaply. Report it either way; there is no gate on throughput.
- **MulticastLock:** add it as an `hp-platform` hook, a no-op off Android.

Write the spec and stop for approval.

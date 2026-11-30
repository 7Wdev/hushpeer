# M3 spec — approval (orchestrator, 2026-11-30)

`docs/spec/M3-link-node-api.md` is **approved with corrections K1–K2 and the answers below**. Apply them, set the status to "approved", make the pending HLD edits (§7.1, §6.5, §14, §16, §17) in the same change, then build.

Deviations V1–V9 are accepted. V2 improves on H1: zero padding would itself have revealed the length. V3's hold, V4's ordered frame stream, V6's ratchet-sealed typing over a direct link, V8's LAN invite by case D and V9's outbox as the own-bundle store (one commit per send) are all accepted.

## Corrections

**K1. No SNI.** The handshake is masked with a public key, so its ClientHello can be read, and a constant SNI `hushpeer` would add a plain marker. Use an IP-address `ServerName`, so rustls sends no SNI extension. The ALPN `hushpeer/1` stays (it is needed). HLD §14 already says an observer learns that Hushpeer devices are present.

**K2. LAN interfaces by positive selection (Q5).** Select the interfaces that carry the default route, or that have a private IPv4 address (RFC 1918) or a ULA or link-local IPv6 address together with multicast and broadcast capability. Keep the deny list (vEthernet, ZeroTier, tun, wg, docker, …) as a second filter. Log the chosen interfaces at start-up, and report them for the PC and the phone.

## Answers

| # | Answer |
|---|---|
| Q1 | Approved: `webpki-roots`, for the preview fetch only. Record its licence (CDLA-Permissive-2.0) in the report. |
| Q2 | Approved: your own bounded HTML scanner. It gets a fuzz target (10 min, WSL), with input capped at the 1 MB fetch limit. |
| Q3 | Approved: mailbox selection moves to M4. |
| Q4 | Approved: `PassphraseVault` for `hp-cli`. The passphrase is read from a file or from stdin, never from a command-line argument (process lists show those). |
| Q5 | K2. |
| Q6 | Approved: typing is sent at most every 5 s and shown for at most 8 s. |
| Q7 | Approved: content types `0x0A` Typing and `0x0B` TextWithPreview, without a `ContentObject` version bump. Add golden vectors and fuzz seeds; the M1 transcripts must stay unchanged (no script uses them). |

## Next

Apply K1–K2, mark the spec approved, update the HLD, and build in the order of §12. Report at checkpoints: after `hp-link`'s PC↔phone link test, after `hp-node` and `hp-api`, and the final report.

# Real-internet test with a friend's computer (pending)

Owner decision, 2026-12-01: the cross-provider tests of M4 will be run later on a friend's computer, on a different internet provider. Until then they are marked **NOT MEASURED** in `docs/reports/M4.md`. M4 is accepted on the NAT sim harness and on "no LAN shortcut" runs through the owner's public IPv4 (spec N1).

## Why this is needed

The owner's PC and phone share one router, and 4G is unusable at the PC's location. These cannot be measured at home:

1. **Hole-punching between two different NATs** (tiers 3 and 4). Both sides are behind their own router, on different providers.
2. **Peer relay through the owner's PC** (tier 5) for a device that cannot be reached directly.
3. **Offline first contact across networks** (HLD §7.5).
4. **Real internet latency and loss.**

## The setup

| Role | Machine | Network |
|---|---|---|
| A | The owner's PC | Home, static IPv4 109.67.149.103, router UPnP works |
| B | The friend's Windows PC | The friend's home, a different provider |
| Relay | The owner's PC (second `hp-cli` node) or A itself | as A |

## What the friend receives (the implementor prepares this at M4 checkpoint C3)

A zip, `hushpeer-friend-test.zip`, containing:

- **`hp-cli.exe`**, release build.
- **`run-test.cmd`.** It starts B and connects through the DHT only, with no address typed in. It runs the scripted cases below and writes `result.json`: timings, tiers used, pass or fail. No message content, no keys, and nothing about the friend's machine except the NAT class and the result. Then it stops and deletes its data folder.
- **`README.txt`**, in plain words:
  - Windows will show a firewall prompt; accept it.
  - What the test sends.
  - That the owner's PC will see the friend's public IP address. This is inherent to a direct connection.
  - How to undo the firewall rule afterwards (one command).

**Alternative (owner, 2026-12-01): the friend's own AI agent runs it from the repo.**
- The friend clones the repo, and their coding agent follows a prompt that the orchestrator writes at C3. The prompt is stored in this file when ready.
- The friend's PC then needs the Rust toolchain, plus CMake and NASM for aws-lc-rs. The zip avoids all of that, so it remains the simpler path.
- Either way, the agent must not change crate code, and it reports `result.json` only.

The friend runs `run-test.cmd`, with the owner's PC running at the same time, and sends `result.json` back. The owner puts it in `docs/reports/friend-run-<date>.json`.

## Cases

1. **Tier 4, the DHT knock:** no relay running. A and B connect in ≤ 40 s. 20 attempts; success rate and time.
2. **Tier 3, the anchor-signalled punch:** with the owner's PC as relay. 20 attempts.
3. **Tier 5, peer relay:** forced, to measure relayed throughput and RTT.
4. **Offline first contact:**
   - A creates an invite and goes offline;
   - B opens it and sends a request and a message, then goes offline;
   - A returns and receives both;
   - B returns and receives A's reply.
5. **Chat:** 100 messages each way, exactly once and in order. p50 and p95 latency.

## After the run

- The friend removes the firewall rule (command in the README) and deletes the folder.
- The owner removes nothing extra: the owner's port mappings are removed by the test itself and checked in `docs/handoff/cleanup.md`.
- The results go into `docs/reports/M4.md` under "Real internet (friend run)", replacing "not measured". HLD §7.3 gets the measured tier-4 success rate (HLD §16 S1).

# What an anchor's announcements cost its home router

Date: 2026-12-30 (Cloud helper). Code: `spikes/dht-load/`. For M4 §6.1, "How it announces". orch asked for the open requests at a relay behind a home router when 16 tags are announced at once (issue #1, 8204710261).

**This is a made-up network, not the real DHT.** `n0-mainline` 0.8.0 is the real one, as `hp-net` uses it. The other side is `net.py`: 4 million nodes with random ids, each knows up to 8 others for each length of a common prefix, and 45 % never answer. With that and round trips of 110 ms (median), one announcement after another takes 3.2 s (median) and 4.9 s (p95). On the real DHT it was 3.0 to 3.7 s and 4.4 to 6.6 s (`dht-punch.md`). With 30 % that don't answer or with 200 ms the requests stay the same within 5 %, only the times change.

## One announcement

About **200 requests to 130 to 160 addresses, and 60 KB** both ways with headers: 170 to 200 for the lookup, 21 to 38 to store.

## What a router sees

A home router keeps an entry for each address that is written to: on Linux 30 s if nothing came back, 120 s if packets went both ways for a while. So the second and third columns are the limits between which its table is.

| | Open requests, at most | Addresses within 30 s | Within 120 s |
|---|---|---|---|
| one tag after another | 120 | 1 400 | – |
| a client with 8 tags comes | 890 | 1 300 | 1 300 |
| a client with 64 tags comes, 16 at once | 1 700 | 8 300 | 8 300 |
| a full anchor's round (2 000 tags), 8 at once | 890 | 13 400 | 28 400 and more |
| the same, 16 at once | 1 720 | 25 200 | 50 900 and more |
| **the same, spread over 15 min (built)** | **260** | **8 400** | **27 500** |
| **a round of 450 tags or fewer, one each 2 s (built)** | **190** | **2 500** | **8 100** |

- One run each. The last row was run with one each 1.8 s. "And more": the run lasted 74 s.
- With several at once an announcement took 2.0 to 2.5 s here, less than on the real DHT, so there the rows with "at once" are some 40 % lower. The spread ones don't depend on it.
- What a router's table holds isn't measured. 4 096 to 16 384 entries are usual sizes, as far as I know; a full one drops new connections, for everybody in that home.

## What follows

- **A round at 16 at once would fill most tables,** and nobody waits for a repeat. So the repeats are spread.
- **A full anchor behind a home router stays a burden:** 200 requests for each of 2 000 tags every 20 min are 8.5 GB a day and 8 400 to 27 500 entries, however they are ordered. Fewer tags at a relay behind a router, or a longer `RELAY_ANNOUNCE`, would change that. Neither is decided here.

## Can an announcement start from the last one's nodes?

orch's question (8217466412), by reading `n0-mainline` 0.8.0: **not with the library as it is.**

- It keeps the nodes of its last 1 000 lookups. `put` stores at them without a new lookup, but only within 5 min of that lookup, as long as their tokens are good. A round comes after 20.
- After that they aren't even used as a start: `create_iterative_query` takes them through the same check.
- `Dht::put` takes nodes of the caller's (`extra_nodes`), but only to store at them, with a good token too, and it doesn't give them to the lookup.
- What it would take: let old nodes start a lookup, and room for more than 1 000. A full anchor has 2 000.

## Not known

The real DHT's requests for each announcement. `n0-mainline` doesn't tell them; a packet count beside `dht-punch` on a PC would.

## Run

`cargo build --release`, then `./run.sh WIDTH N [EVERY_MS [DEAD [RTT]]]` as root on Linux. The table: `1 12`, `8 8`, `16 64`, `8 270`, `16 540`, `16 290 450`, `16 72 1800`. It runs in a network namespace of its own, so nothing gets out.

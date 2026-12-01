# Hushpeer real-internet test: friend's side (Phase 2, partial)

This tests the actual app between two computers on different internet providers. There is no server: the two computers find each other through the public BitTorrent DHT and connect directly.

## What it does (about 10 minutes)

1. Builds `hp-cli` from this repository.
2. Creates a throwaway test account in a temporary folder.
3. Opens the owner's single-use invite **over the internet only**. There is no LAN, and no address is typed in. This is the invite's DHT "knock".
4. **Chat:** sends 100 short test messages ("f 0" to "f 99") and receives the owner's 100. It measures the round trip by the owner's echoes.
5. Restarts its node and reconnects through the DHT (presence, the connection race), then checks 10 more round trips.
6. Writes `result.json`, deletes the test folder, and stops.

## What `result.json` contains

Timings, message counts, which connection tiers worked, and pass or fail. **No IP addresses, no keys, no message content.** It is safe to post on the public issue.

The owner's computer will see your public IP address during the test, because a direct connection needs it. Nothing records it.

## Prerequisites (Windows)

- Rust (`cargo`); stable is fine.
- CMake and NASM, needed by the `aws-lc-rs` crypto crate.
- Perl (Strawberry Perl), needed to build the vendored OpenSSL of the encrypted database (SQLCipher).
- Install all three with `winget install Kitware.CMake NASM.NASM StrawberryPerl.StrawberryPerl`, then open a new terminal so they are on `PATH`.
- The script builds into `C:\hpt`, a short path, because some build scripts fail on Windows with long paths (`CARGO_TARGET_DIR=C:\hpt`).

## Run

1. Save the invite link the owner posted into a file, for example `link.txt`. A link is single-use and works only once.
2. Start the owner's side first (see below). Then, from the repository root in PowerShell:
   `.\tools\friend\run-friend.ps1 -LinkFile link.txt`
3. Windows asks to allow `hp-cli` through the firewall: allow it (private and public networks).
4. When it ends, post the contents of `result.json` on the issue.

## Afterwards: undo

- The test folder is already deleted.
- Remove the firewall rule in an admin PowerShell:
  `Get-NetFirewallRule -PolicyStore PersistentStore -Direction Inbound | Where-Object { ($_ | Get-NetFirewallApplicationFilter).Program -like 'C:\hpt\*' } | Remove-NetFirewallRule`
- Delete `C:\hpt` if you like; it holds only the build.
- If your router supports UPnP, the node mapped one UDP port for the test and removed it at the end. If the test was interrupted, the mapping expires by itself within 2 hours.

## Owner's side

On the owner's PC: `.\tools\friend\run-owner.ps1`. It writes the invite link to `owner-link.txt`, which is posted to the friend, and waits. Result: `owner-result.json`.

## Not in this partial run

The anchor-signalled punch (tier 3), the peer relay (tier 5), and the offline first contact. They need anchors, which are being built.

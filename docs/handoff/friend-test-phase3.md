# Friend test, Phase 3: the exact commands (prepared 2026-12-10)

Phase 3 runs the Phase 2 harness (`hp-cli friend-test`, `docs/testing/friend-internet-test.md`) again, on a build with everything since Phase 2. That covers:
- the node cache (spec §15.27);
- re-link levers (c), (d) and (e) (§15.29, §15.31);
- InvitePunch (§15.28) and the tier-3 hardening (§4.5);
- the first-message fix (§15.21);
- the 4d fix (§15.33).

The goal is the real-network numbers for first contact and re-link, with stage times.

## What changed since Phase 2, and what both sides need

- **Both sides need a build from `ea05fe9` or later; use `main` at `6d2350e` or later.** `NET_VERSION` is 2 since InvitePunch: a version-1 peer refuses version-2 net bodies, so a Phase 2 build cannot talk to a Phase 3 build.
- The result files are version 2 (`"version": 2`). For each phase (`net_phase1`, `net_phase2`, and the owner's `net`) they add:
  - `bootstrap_ms`, `cached_nodes`, `lookup_ms` and `dial_ms`;
  - `stage_ms`: when the node became ready, learned its reflexive address, published, found the contact, dialed, accepted and linked, in ms since the node started.
- Case 3, the 10 round trips after the re-link, now reads the echoes while sending. The 3 s artefact of Phase 2 is gone.
- Neither result file has an address, a key, a link or message content.

## Checked on the owner's PC (2026-12-10, `6d2350e`)

Both roles ran on this PC against each other, with 10 messages each way (two current builds, version 2): PASS.
- Contact 3.7 s at the friend's side, 4.3 s at the owner's.
- 10/10 each way, in order, no duplicates.
- Re-link 1.97 s, through presence and IPv6.
- Both files have every stage time listed above.

**Not exercised on one PC:** tier 1 after the restart (the last known endpoint, §15.29).
- The friend's side kept one endpoint and the restarted node was given it, as the trace shows ("last known endpoints given to the internet node: 1").
- But the endpoint is the owner's public IPv4 address and UPnP port, which a second node on the same PC cannot reach back: the router does not hairpin.
- Between two real networks that is the address to dial, so Phase 3 is where tier 1 is first measured: `net_phase2.dialed_ok_fail_by_tier` should show `LastKnown`.

## Friend's side (the friend's agent)

From the repository root in PowerShell:

1. `git pull`, then check `git log --oneline -1` shows `6d2350e` or later. The prerequisites are as in Phase 2 (`tools/friend/README.md`); nothing new.
2. Post "ready for Phase 3" on issue #1.
3. Wait for the owner's invite link. It comes **privately**, never on the issue: a single-use link is consumed by whoever opens it first. Save it as `link.txt` **outside the repository**.
4. Run: `.\tools\friend\run-friend.ps1 -LinkFile <folder outside the repo>\link.txt`
   - It builds into `C:\hpt` (the first build takes several minutes), runs the test (about 5 minutes), writes `result.json`, and deletes the test data.
   - Allow `hp-cli` through the firewall when Windows asks.
5. Run `python tools/privacy-check.py --message result.json`, then post the contents of `result.json` on the issue.
6. Delete `link.txt`, and remove the firewall rule with the command the script prints.

## Owner's side (orch, on the owner's PC)

From the repository root in PowerShell, after the friend's agent posts "ready for Phase 3":

1. `git pull`, then check `git log --oneline -1` shows `6d2350e` or later.
2. `cargo build --release -p hp-cli`
3. `.\tools\friend\run-owner.ps1`
   - Within about 10 s it writes the single-use invite link to `owner-link.txt` and then waits, by default up to 120 min.
   - Send the link to the friend **privately**, not on the issue. Delete `owner-link.txt` once it is sent; the script also deletes it at the end.
   - Result: `owner-result.json` (untracked; it holds no address, key or link).
   - The script removes its own UPnP mapping and test data.
4. Run `python tools/privacy-check.py --message owner-result.json`, then post it on the issue.
5. Copy both result files to `docs/reports/` (as `friend-run-<date>-p3.json` and `owner-run-<date>-p3.json`) for the commit, and add a "Real internet, Phase 3" section to `docs/reports/M4.md`.

## What to look at in the results

- **First contact:** `contact_ms_after_open` (friend), against p50 ≤ 5 s and p95 ≤ 8 s. `net_phase1.stage_ms` splits it.
- **Re-link:** `relink.ms_after_restart`, against p50 ≤ 1 s and p95 ≤ 3 s; one run.
  - `net_phase2.dialed_ok_fail_by_tier` shows whether tier 1 (`LastKnown`) or presence linked.
  - `net_phase2.stage_ms.contact_linked` gives the time.
- **Chat:** 100/100 each way, in order, no duplicates. `relink.round_trip_ms_p50` is now a real round trip.
- **Version:** both files say `"version": 2`.

## Not covered by this harness

The anchor-signalled punch with the owner's PC as a relay, a forced peer relay (tier 5), and offline first contact (test plan cases 2–4) are not scripted in `hp-cli friend-test`. They are shown in the simulator only (`docs/reports/M4.md`).

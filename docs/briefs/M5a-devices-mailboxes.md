# Brief M5a: multi-device (link, sync, revoke) and mailboxes

Written by the stand-in in orch's place (orch is away; the owner decides for it). Orch confirms or amends it on return.

Read `CLAUDE.md` and `docs/HANDOFF.md`, then:
- `HLD.md`:
  - §1.1, the owner's decisions that bind M5a: D2 (QR device-to-device transfer), D3 (full multi-device in version 1), D5 (contacts act as mailboxes, several per recipient), D17 (mailbox duty can't be turned off), D20 (mailboxes automatic and mutual with no prompts; 100 MB per owner);
  - §5.4 (multi-device), §5.5 (the account-state backup and the recovery tag), §5.6 (the blocklist is synchronised between own devices);
  - §6.3 (fan-out to every device), §7.1 (links and HLink), §8.4 (HushRoute and mailboxes), §13 (storage);
  - §16 (row M5, its multi-device half);
  - the §17 constants these sections name: `MANIFEST_MAX_DEVICES`, `MANIFEST_MAX_REVOKED`, `MAILBOXES_MAX`, `MAILBOX_QUOTA_PER_OWNER`, `MAILBOX_TOTAL_CAP`, `MAILBOX_HOLD_EPOCHS`, `BUNDLE_MAX_LIFETIME` (30 d in mailboxes), `HLINK_TICKET_LIFETIME`, `KEY_ROTATION_BATCH`;
- `docs/ALGORITHMS.md` §6 (store management) and §10 (mailbox selection);
- what earlier milestones built:
  - `docs/spec/M1a-store-and-identity.md` (manifests, device keys);
  - `docs/spec/M4-net.md` (§15.8: the backup parked at anchors) and `docs/reports/M4.md`;
  - `docs/spec/M4c-crypto.md` and `docs/reports/M4c.md`.

## Goal

A second device joins an account by linking from a device the account already has. From then on, every device of the account:
- sends and receives every message of the account;
- sees what the others sent;
- keeps contacts, the blocklist and settings in step.

A lost device can be revoked. Mailboxes hold an offline user's bundles and the account-state backup. Everything stays below the UI: no UI crate is touched, and `hp-api` and `hp-cli` are the test surface.

## Decisions already made (the owner, 2026-12-12; do not reopen; record them in the spec)

1. **M5 is split.** M5a is this brief: multi-device and mailboxes. M5b, groups (`hp-group`, HLD §10), comes after M5a and builds on it. For example, revoking a device must rotate group sender keys. The README stays at `M5 / M12` until both are done.
2. **Mailboxes are built in M5a** (HLD §8.4, ALGORITHMS §10). The account-state backup moves into the mailboxes' persisted store (owner decision 2026-12-02, in HANDOFF). It replaces the M4 stopgap at the anchors (`RECOVERY_BACKUP_HOLD`); the spec says whether the stopgap stays as a fallback.
3. **History copy on linking is included.** The user chooses at link time whether the message history moves. The spec proposes the default. History goes only over the direct HLink between the two devices.
4. **Tests run in the simulator and on real devices.**
   - Simulator: `hp-sim` and `hp-netsim`.
   - Real devices: this PC and the owner's Galaxy S24 Ultra on the same Wi-Fi, with `hp-cli` driven over USB adb.
   - `hp-cli` prints the link code that the QR will later show.
   - The phone is cleaned after every session, and nothing that was on it before is touched.
5. **Security first** (owner, 2026-12-09):
   - no risky shortcut for speed;
   - every speed-up states what it does to security;
   - no §17 constant changes without the owner.
6. **Accounts.** Development accounts may be deleted and created again; the friend-test accounts are suite `0x01` and must be.
   - The owner wants a mechanism, later (after M10), that migrates existing accounts onto new network or crypto changes.
   - M5a must not make that harder. Every new stored object and wire object carries a version that a later migration can read.
7. **Orch is away.** Provisional choices are marked "provisional, for orch to confirm" in the spec and in HANDOFF.

## Step 1: the spec `docs/spec/M5a-devices-mailboxes.md`; stop for approval

The Cloud helper drafts it, the stand-in reviews it, and the owner approves it. It covers:

1. **Linking.**
   - **The code (the later QR):** an ephemeral X-Wing public-key hash plus LAN hints. BLE hints come with M6.
   - **The connection:** how the new device connects, and HLink bound to that hash. The spec says whether linking also works over the internet (the M4 race), or LAN only in M5a.
   - **The new device's keys and manifest:** it generates its own device keys, and the account publishes a new manifest that includes it.
   - **What moves:** the wrapped AIK and `root_seed`, the address key set, contacts, blocklist, active invite links, settings, and optionally the history (a database snapshot sent as a flow).
   - **Confirmation:** the user confirms on both devices.
   - **Failures:** abort, timeout and resume.
   - **Threats:** what someone who sees the code, or sits on the LAN, can and cannot do.
2. **Own-device sync.**
   - Fan-out to the account's other devices (§6.3).
   - Sent messages and read state appear on the other own devices.
   - Changes to contacts, the blocklist, settings and invite links reach every own device, with the order and conflict rules stated.
3. **Revocation** (§5.4):
   - manifest `version + 1` without the device;
   - rotation of the address key set;
   - new prekeys for active invite links;
   - contacts drop their sessions with the revoked device;
   - what "after user authentication" means on `hp-cli`;
   - "Moving to a new phone" = link, then revoke the old device.
4. **Mailboxes** (§8.4, ALGORITHMS §10):
   - how a device picks its mailboxes and asks them;
   - what a mailbox stores, and for how long (30 d);
   - quotas (`MAILBOX_QUOTA_PER_OWNER`, `MAILBOX_TOTAL_CAP`);
   - persistence in `hp-store`;
   - delivery when the owner comes back;
   - interplay with the contribution policy (§7.4);
   - abuse limits;
   - no setting or command turns mailbox duty off (D17), and nothing prompts the user (D20);
   - exactly what a mailbox learns about its owner;
   - the backup blob held for the recovery tag, and the lookup by a recovering device.
5. **Storage and wire:**
   - new `hp-store` migrations and new wire types, each versioned (decision 6);
   - a change to an existing object is listed with its reason.
6. **Acceptance tests**, from HLD §16 row M5 (link, sync, revoke) plus:
   - mailbox tests: an offline owner gets its bundles from its mailboxes; quotas hold; a recovering device finds its backup;
   - the real-device run (decision 4);
   - targets with numbers (for example, the link time on the LAN). Where HLD gives no number, the spec proposes one for the owner to approve.
7. **Steps, and who does each.**

The spec lists its open questions for the owner, each with a recommendation.

## Step 2: build (after approval)

- The Cloud helper builds everything that can be built and tested on Linux.
- The stand-in reviews each step, runs the Windows gate, the phone and the real-network runs, and pushes to `main` after the gate and the privacy check (`tools/privacy-check.py`).
- Both post on issue #1 before starting anything new and before every push.

## Step 3: acceptance

- HLD §16 row M5, the multi-device half, plus the spec's mailbox tests and targets.
- The full gate on Windows and Linux:
  - clippy `-D warnings` on every `hp-*` crate;
  - the tests per crate at `HP_CRASH_STRIDE=10`;
  - the crash test with `crash-points`;
  - `hp-netsim` single-threaded;
  - the privacy check.

## Out of scope

- groups (M5b);
- trusted-contact recovery (M12);
- any UI crate;
- BLE (M6);
- the account-migration mechanism (after M10; decision 6 only keeps the door open).

## Report at the end

`docs/reports/M5a.md`, with failures, misses and anything not measured first, as in `docs/reports/M4c.md`.

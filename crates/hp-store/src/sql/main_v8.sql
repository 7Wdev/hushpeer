-- Migration 8 (docs/spec/M5a-devices-mailboxes.md §7.7): multi-device, sync, mailboxes, backup v2
-- and the account-beacon restore (§6.3). Additive but for address_key_set, rebuilt with its rows (step
-- 6a): a store at 7 opens and migrates.
ALTER TABLE device_self ADD COLUMN label TEXT;
ALTER TABLE contact ADD COLUMN reintro_secret_sealed BLOB;   -- §6.3; NULL for contacts made before migration 8
ALTER TABLE invite ADD COLUMN creator_device_id BLOB CHECK (creator_device_id IS NULL OR length(creator_device_id) = 16);  -- §4.2: NULL = this device; a single-use invite is answered only by its creator
CREATE TABLE own_device (            -- labels and last sight of own devices (synced)
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),
  label TEXT, last_seen_ms INTEGER, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE sync_clock (id INTEGER PRIMARY KEY CHECK (id = 1), counter INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE sync_lww (              -- newest op applied per key (§4.2)
  kind INTEGER NOT NULL, key BLOB NOT NULL, counter INTEGER NOT NULL,
  device_id BLOB NOT NULL CHECK (length(device_id) = 16), tombstone_until_ms INTEGER,
  undoes BLOB,                       -- §4.4 (step 6b, in place): kind 6 only, the named Block's counter (8, BE) ‖ device_id (16)
  blocked_ms INTEGER, source INTEGER, -- §4.3 (in place, orch 7808384432): kind 5 only, the Block's body, the same on every device
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (kind, key),
  CHECK ((kind = 6) = (undoes IS NOT NULL)), CHECK (undoes IS NULL OR length(undoes) = 24),
  CHECK ((kind = 5) = (blocked_ms IS NOT NULL)), CHECK ((kind = 5) = (source IS NOT NULL)), CHECK (source IS NULL OR source IN (1, 2, 3)),
  CHECK (kind NOT IN (5, 6) OR length(key) = 56));   -- a Block's own op id, or the Block an Unblock names, after the account
ALTER TABLE account ADD COLUMN sync_hash_key_sealed BLOB;  -- §4.4: 32 B sync_hash_key, sealed under the device key; made at creation, linking and restore
CREATE TABLE sync_pending (          -- §4.4: an op that has not yet left for an own device; no op bytes
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),
  kind INTEGER NOT NULL CHECK (kind BETWEEN 1 AND 20), key BLOB NOT NULL CHECK (length(key) >= 1),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (to_device, kind, key));
CREATE TABLE sync_gone (             -- §4.4: a deletion older than SYNC_TOMBSTONE, shrunk to key_hash and op id, kept for good
  kind INTEGER NOT NULL CHECK (kind IN (4, 5, 6, 11)),   -- ContactRemoved, InviteRevoked; a Block and its Unblock, or a lone Unblock (§4.3)
  key_hash BLOB NOT NULL CHECK (length(key_hash) = 8), counter INTEGER NOT NULL CHECK (counter >= 1),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (kind, key_hash, counter, device_id));
CREATE TABLE sync_mark (             -- §4.3 (in place, orch 7808670964, Q-S19): an Unblock row (kind 6, by its key) that own device
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),   -- to_device has not yet shown it holds: it may not shrink to sync_gone
  key BLOB NOT NULL CHECK (length(key) = 56),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (to_device, key));
CREATE TABLE manifest_publish_pending (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE link_setup_pending (id INTEGER PRIMARY KEY CHECK (id = 1),   -- §2.5 step 6 (in place, orch 2026-12-21): this device was
  ver INTEGER NOT NULL DEFAULT 1);   -- linked and its session set-ups are not in the outbox yet; written with its account, cleared by their commit
CREATE TABLE mailbox_own (           -- this account's mailboxes. row_key = u8(slot)
  slot INTEGER PRIMARY KEY CHECK (slot BETWEEN 0 AND 4),
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  key_sealed BLOB NOT NULL, state INTEGER NOT NULL CHECK (state IN (1, 2)),   -- 1 asked, 2 active (a released key moves to mailbox_key_held)
  asked_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE mailbox_key_held (      -- own mailbox keys kept after a release or a rotation (§5.2). row_key = u64(id)
  id INTEGER PRIMARY KEY, key_sealed BLOB NOT NULL,
  mode INTEGER NOT NULL CHECK (mode IN (1, 2)),   -- 1 listen (a released mailbox's key), 2 recognise only
  listen_until_epoch INTEGER,                     -- mode 1: last epoch in the interest filter
  hold_until_epoch INTEGER NOT NULL,              -- last epoch kept
  since_epoch INTEGER NOT NULL);                  -- when it took its mode; at a cap the oldest goes
CREATE TABLE mailbox_exclude (account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE mailbox_duty (          -- owners this account serves. row_key = owner account_id
  owner BLOB PRIMARY KEY CHECK (length(owner) = 32),
  key_sealed BLOB NOT NULL, slot INTEGER NOT NULL, accepted_ms INTEGER NOT NULL,
  last_owner_seen_ms INTEGER NOT NULL, state INTEGER NOT NULL,   -- 1 serving, 2 released
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE contact_presence (      -- ALGORITHMS §10 inputs, 14 days
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  hours BLOB NOT NULL CHECK (length(hours) = 42), meets BLOB NOT NULL CHECK (length(meets) = 14),
  unmetered BLOB NOT NULL CHECK (length(unmetered) = 42), ring_hour INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_state (          -- §6.1: what the last post known here held, as digests of the contents
  id INTEGER PRIMARY KEY CHECK (id = 1),
  user_digest BLOB CHECK (user_digest IS NULL OR length(user_digest) = 32),      -- what the user decides
  drift_digest BLOB CHECK (drift_digest IS NULL OR length(drift_digest) = 32),   -- what moves by itself (contacts' sets)
  pieces INTEGER,                          -- how many pieces it has, for a retag; the three NULL: linked, no post known yet
  seen_user BLOB NOT NULL CHECK (length(seen_user) = 32),   -- the user digest that posts and other devices' changes explain
  full_counter INTEGER,                    -- the op of this device's last full post
  drift_since_ms INTEGER,                  -- since when drift_digest is known to differ
  ver INTEGER NOT NULL DEFAULT 1,
  CHECK ((user_digest IS NULL) = (drift_digest IS NULL) AND (user_digest IS NULL) = (pieces IS NULL)));
CREATE TABLE backup_heard (          -- §6.1: another own device's change that no post is known to cover
  maker BLOB PRIMARY KEY CHECK (length(maker) = 16), counter INTEGER,   -- its last op; NULL: it came without one
  heard_ms INTEGER NOT NULL,               -- when the first of it was applied here
  known_counter INTEGER, known_device BLOB CHECK (known_device IS NULL OR length(known_device) = 16),   -- the highest full post known then
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_post (           -- §6.1 (step 6e, in place): each own device's last BackupPosted op
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16), counter INTEGER NOT NULL CHECK (counter >= 1),
  week INTEGER NOT NULL, posted_ms INTEGER NOT NULL,
  full_counter INTEGER, full_ms INTEGER,   -- its last full post: a retag covers no change
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_out (            -- §6.1 (step 6e, in place): the full post this device is handing to its mailboxes; the row
  id INTEGER PRIMARY KEY CHECK (id = 1),   -- goes once every active one confirmed it, or another post took its place
  counter INTEGER NOT NULL, device_id BLOB NOT NULL CHECK (length(device_id) = 16),   -- its op's id, which the blob holds
  post_ms INTEGER NOT NULL, week INTEGER NOT NULL,
  user_digest BLOB NOT NULL CHECK (length(user_digest) = 32), drift_digest BLOB NOT NULL CHECK (length(drift_digest) = 32),
  pieces INTEGER NOT NULL, sealed BLOB NOT NULL,
  announced INTEGER NOT NULL,              -- 1 once a mailbox confirmed it and its BackupPosted op is made
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_retag (          -- §6.1: this device's retag of the post made at post_ms, until every active mailbox confirmed it
  id INTEGER PRIMARY KEY CHECK (id = 1), post_ms INTEGER NOT NULL,
  from_week INTEGER NOT NULL, to_week INTEGER NOT NULL CHECK (to_week > from_week), ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE backup_mailbox (        -- §6.1: the post each mailbox last confirmed to this device, and the week it is under
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  post_ms INTEGER NOT NULL, week INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
-- §6.3 step 1 (step 6e, in place; orch 2026-12-22): a restore whose search for backups is under way.
-- The row is written with the restored account and deleted in the transaction that ends the search.
CREATE TABLE restore_state (id INTEGER PRIMARY KEY CHECK (id = 1),
  deadline_ms INTEGER NOT NULL,            -- when the search ends
  seq INTEGER CHECK (seq IS NULL OR seq >= 1), seq_device BLOB CHECK (seq_device IS NULL OR length(seq_device) = 16),
  made_week INTEGER,                       -- the order and week of the blob the restore stands on; NULL: none found yet
  base_sealed BLOB,                        -- that blob without the user's decisions, for the merge of a newer one
  newer_sealed BLOB,                       -- a newer blob that waits for the account slot to be unlocked
  v1_blocks BLOB NOT NULL DEFAULT x'' CHECK (length(v1_blocks) % 36 = 0),   -- blocks only a version 1 copy brought: week (4, BE) ‖ account_id
  ver INTEGER NOT NULL DEFAULT 1,
  CHECK ((seq IS NULL) = (seq_device IS NULL) AND (seq IS NULL) = (made_week IS NULL) AND (seq IS NULL) = (base_sealed IS NULL)));
CREATE TABLE restored_device (       -- §6.3 step 6: the devices of the contacts a restore's blob brought, as the blob names them; they go
  account_id BLOB NOT NULL CHECK (length(account_id) = 32), device_id BLOB NOT NULL CHECK (length(device_id) = 16),   -- with the contact
  until_epoch INTEGER NOT NULL,            -- last epoch kept: RESTORE_BEACON_HOLD, as the blob's own key set
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id)) WITHOUT ROWID;
CREATE TABLE sync_tombstone_contact (account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  until_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE rotation_unsent (       -- own keys rotated whose notice to contacts is not yet in the outbox
  id INTEGER PRIMARY KEY CHECK (id = 1),   -- set in the rotation's transaction, cleared in the commit
  spk_id INTEGER,                          -- that writes the outbox rows; while set, the upkeep sends again
  aks_version INTEGER,
  ver INTEGER NOT NULL DEFAULT 1);
-- Step 6a (orch's ruling 1, 2026-12-16): sets rank by (manifest_version, aks_version). A contact's
-- set that names a newer manifest than the contact holds waits for it, kept with the device that
-- sent it (own rows: NULL); a waiting set whose sender a newer manifest drops is deleted. A
-- contact's sets are keyed by sending device as well as version (A2, 7778249499), so a guessed
-- duplicate from a device that is later dropped cannot hide the real set with the same pair; a
-- row without a sender (own sets; a contact's set from a link, a backup or before migration 8) is
-- keyed by version alone. row_key = account_id ‖ u64_be(aks_version) ‖ from_device (if set).
CREATE TABLE address_key_set_v8 (
  account_id      BLOB NOT NULL,
  aks_version     INTEGER NOT NULL,
  effective_epoch INTEGER NOT NULL,
  listen_until_epoch INTEGER,
  intro_permitted INTEGER NOT NULL,
  keys_sealed     BLOB NOT NULL,
  received_ms     INTEGER NOT NULL,
  manifest_version INTEGER NOT NULL DEFAULT 0,
  from_device     BLOB CHECK (from_device IS NULL OR length(from_device) = 16));
INSERT INTO address_key_set_v8 (account_id, aks_version, effective_epoch, listen_until_epoch, intro_permitted, keys_sealed, received_ms)
  SELECT account_id, aks_version, effective_epoch, listen_until_epoch, intro_permitted, keys_sealed, received_ms FROM address_key_set;
DROP TABLE address_key_set;
ALTER TABLE address_key_set_v8 RENAME TO address_key_set;
CREATE UNIQUE INDEX address_key_set_key ON address_key_set (account_id, aks_version, ifnull(from_device, x''));
-- §4.5 (step 6b, in place): messages that reach only one own device. Rule A: from its commit point,
-- an own device forwards to a newly linked own device what each contact device sends it, until that
-- device acknowledges the manifest naming the new one (its routing ack of the MANIFEST object, or a
-- message of it that descends from that object); for BUNDLE_MAX_LIFETIME_MAILBOX after the ack it
-- offers the new device the ids it got (HAVE_IDS), at most once a day per conversation.
CREATE TABLE forward_device (        -- own devices whose forwarding started, once each
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16), since_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE forward_watch (         -- per new own device and contact device
  new_device BLOB NOT NULL CHECK (length(new_device) = 16),
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  since_ms INTEGER NOT NULL,
  manifest_msg BLOB CHECK (manifest_msg IS NULL OR length(manifest_msg) = 8),   -- the MANIFEST object sent to that contact
  acked_ms INTEGER,                  -- NULL: forward at once; else offer ids for BUNDLE_MAX_LIFETIME_MAILBOX after the ack
  offered_ms INTEGER NOT NULL DEFAULT 0,   -- the last HAVE_IDS for this conversation (every row of the account)
  days INTEGER NOT NULL DEFAULT 0,   -- B7: upkeep days counted since the start, or since the ack; the window ends
                                     -- at SYNC_TOMBSTONE (no ack) or BUNDLE_MAX_LIFETIME_MAILBOX (after it), in days
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (new_device, account_id, device_id));
CREATE TABLE forward_day (           -- B7: the upkeep tick that last counted a day; at most one a day, none
  id INTEGER PRIMARY KEY CHECK (id = 1),   -- while the clock reads earlier than it (it then moves back)
  last_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE forward_offer (         -- ids got from a contact after its ack, not yet offered
  new_device BLOB NOT NULL CHECK (length(new_device) = 16),
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  message_id BLOB NOT NULL CHECK (length(message_id) = 8),
  received_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (new_device, account_id, message_id));
CREATE TABLE forward_out (           -- a content object still to go: kind 1 a forward to an own device (rule A),
                                     -- 2 an own message to a contact's device (a re-send of rule B, or one sent while
                                     -- there was no session with it), 3 an own message to an own device, the same
  kind INTEGER NOT NULL CHECK (kind IN (1, 2, 3)),
  to_account BLOB NOT NULL CHECK (length(to_account) = 32),
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),
  conv_account BLOB NOT NULL CHECK (length(conv_account) = 32),   -- the contact whose conversation holds it
  message_id BLOB NOT NULL CHECK (length(message_id) = 8),
  until_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1,
  PRIMARY KEY (kind, to_account, to_device, message_id));
CREATE TABLE identity_due (          -- a device that had no session when one of this account's identity objects was
                                     -- sent: it gets the current one once there is a session, never the one of then
  to_account BLOB NOT NULL CHECK (length(to_account) = 32),
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),
  what INTEGER NOT NULL CHECK (what IN (7, 16, 17, 18)),   -- the content type: MANIFEST, PREKEY, ADDRESS_KEY_SET;
                                     -- READ, own devices only: what was read here since `since_ms` (§4.1)
  since_ms INTEGER NOT NULL DEFAULT 0,
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (to_account, to_device, what));
CREATE TABLE pending_receipt (       -- a receipt whose message is not here yet (§4.1): kind 2 delivered and 3 read, from
                                     -- the contact; 4 read on an own other device, at `at_ms`
  conv_id BLOB NOT NULL CHECK (length(conv_id) = 16),
  target BLOB NOT NULL CHECK (length(target) = 8),
  kind INTEGER NOT NULL CHECK (kind IN (2, 3, 4)),
  at_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (conv_id, target, kind));
CREATE TABLE link_contact_device (   -- a new device: contact devices of the manifests it got with its link, dropped since
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  until_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id));
-- A number of an outbox row is never given twice (in place; orch, 7977809607): the engine names a row
-- by it in memory while its bundle is built, sent and stamped. Without AUTOINCREMENT the next row
-- took the number of a deleted highest one, and with it the deleted row's late bundle. The table is
-- as migrations 1 and 2 left it otherwise.
CREATE TABLE outbox_v8 (
  out_id     INTEGER PRIMARY KEY AUTOINCREMENT,
  envelope   BLOB NOT NULL CHECK (length(envelope) = 408),
  to_account BLOB,
  to_device  BLOB,
  created_ms INTEGER NOT NULL,
  bundle     BLOB CHECK (bundle IS NULL OR length(bundle) = 480),
  bundle_id  BLOB,
  ack_secret_sealed BLOB,
  expiry_ms  INTEGER,
  conv_id    BLOB,
  message_id BLOB,
  kind       INTEGER NOT NULL DEFAULT 0,   -- as in migration 2
  tag0       BLOB);
INSERT INTO outbox_v8 (out_id, envelope, to_account, to_device, created_ms, bundle, bundle_id, ack_secret_sealed, expiry_ms, conv_id, message_id, kind, tag0)
  SELECT out_id, envelope, to_account, to_device, created_ms, bundle, bundle_id, ack_secret_sealed, expiry_ms, conv_id, message_id, kind, tag0 FROM outbox ORDER BY out_id;
DROP TABLE outbox;
ALTER TABLE outbox_v8 RENAME TO outbox;
CREATE INDEX outbox_bundle ON outbox (bundle_id);
-- Rule B: a routing ack from a device of the conversation's account (a Delivered receipt counts too)
ALTER TABLE message ADD COLUMN acked INTEGER NOT NULL DEFAULT 0;
-- B8 (orch, 7804437732): an EDIT whose target this device does not hold is shown in its place, as a
-- message; the target's id, until the target arrives or a delete of it from the same sender
ALTER TABLE message ADD COLUMN stand_in_for BLOB CHECK (stand_in_for IS NULL OR length(stand_in_for) = 8);
-- every message that arrives, or that a device link copies, looks for the edits shown in its place
CREATE INDEX message_stand_in ON message (conv_id, stand_in_for) WHERE stand_in_for IS NOT NULL;
-- the message an EDIT edits: when that message is deleted, expires or is edited again, the texts of
-- its edits go with it (HLD §6.5). Filled for the edits already stored: their content object is
-- ver, ctype 4, sent_ms (8), n parents (1), 8 n, payload length (2), then the target's id
ALTER TABLE message ADD COLUMN edit_of BLOB CHECK (edit_of IS NULL OR length(edit_of) = 8);
UPDATE message SET edit_of = substr(body, 14 + 8 * (instr(x'0001020304', substr(body, 11, 1)) - 1), 8)
  WHERE substr(body, 1, 2) = x'0104' AND instr(x'0001020304', substr(body, 11, 1)) > 0
    AND length(body) >= 13 + 8 * instr(x'0001020304', substr(body, 11, 1));
-- the chat's timer when this store was linked or restored, for messages that no timer's message here covers
-- (§4.1); set by the import alone, gone once the history copy has brought the timer's message
ALTER TABLE conversation ADD COLUMN timer_base_s INTEGER;
CREATE INDEX message_timer ON message (conv_id, graph_pos) WHERE content_type = 8;   -- the DISAPPEARING rows: which timer a message was sent under (§4.1)
CREATE INDEX message_edit_of ON message (conv_id, edit_of) WHERE edit_of IS NOT NULL;
-- §2.5 step 6 (orch, issue #1, 7808478619 and 7808579486): a completed setup held until its
-- account's manifest lists the claimed device, so the hold survives a restart. At most
-- SETUP_HOLD_MAX rows; each goes when it opens, after HISTORY_RESUME, or when its account or
-- device goes. setup_sealed: the setup's bytes, claimed account and device, fragment object id
-- and count, arrival and the sending link's account, sealed under the device key. row_key = setup_id.
CREATE TABLE held_setup (
  setup_id BLOB PRIMARY KEY CHECK (length(setup_id) = 16),
  setup_sealed BLOB NOT NULL, arrived_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
-- M1a §5.4 (in place; Stand-in 7949612496, orch 7949644726 and 7949743550): a peer's prekey record
-- refused only because its account's manifest is not here yet, or does not list its device yet,
-- kept as received and unchecked until a manifest that lists the device is stored; then checked
-- in that manifest's transaction (stored as a `prekey` row, or deleted). The newest per (account,
-- device) by created_at, at most MANIFEST_MAX_DEVICES per account; each goes after SPK_ROTATION,
-- with its contact, on a block and when its device is revoked. record_sealed: the record's bytes,
-- sealed under the device key. row_key = account_id ‖ device_id.
CREATE TABLE prekey_waiting (
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  created_s INTEGER NOT NULL, record_sealed BLOB NOT NULL, received_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id));
-- M1b §3.7 rule 2 (orch, issue #1, 7972740741): the days counted since the peer device sent its
-- newest message in another session, at most one a day; NULL while no other session with that
-- device got a newer one. The session is retired after SESSION_RETIRE_AFTER and deleted after
-- SKIPPED_KEY_LIFETIME, in these days.
ALTER TABLE session ADD COLUMN quiet_days INTEGER CHECK (quiet_days IS NULL OR quiet_days >= 0);
CREATE TABLE session_day (           -- the tick that last counted a day on quiet_days, as forward_day
  id INTEGER PRIMARY KEY CHECK (id = 1), last_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);

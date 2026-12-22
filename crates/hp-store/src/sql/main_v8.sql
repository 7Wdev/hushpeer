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
CREATE TABLE backup_state (id INTEGER PRIMARY KEY CHECK (id = 1),
  last_week INTEGER, last_post_ms INTEGER, ver INTEGER NOT NULL DEFAULT 1);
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
-- A REPLY names the message it answers, and its row does too: a quote is built from this device's own copy
-- of that message, so what is shown of a reply changes with it.
ALTER TABLE message ADD COLUMN reply_to BLOB CHECK (reply_to IS NULL OR length(reply_to) = 8);
-- The replies already stored carry up to 64 B of the message they answer (hp-wire 0.1.1: target 8, a length,
-- that text, then the reply's own). The copied text goes; it could be of a deleted message. In a body: ver,
-- ctype 2, sent_ms (8), n parents (1), 8 n, payload length (2), the payload. `n` and the lengths are read, and
-- the new length written, by a byte's place in a table of bytes, as SQL has no other way
CREATE TEMP TABLE reply_fix AS
  SELECT rowid AS id, body, 12 + 8 * (instr(x'0001020304', substr(body, 11, 1)) - 1) AS at
  FROM message WHERE substr(body, 1, 2) = x'0102' AND instr(x'0001020304', substr(body, 11, 1)) > 0;
CREATE TEMP TABLE byte AS
  WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i < 255) SELECT i, unhex(printf('%02x', i)) AS b FROM n;
UPDATE message SET (body, reply_to) = (
  SELECT CAST(substr(f.body, 1, f.at - 1) || hi.b || lo.b || substr(f.body, f.at + 2, 8) || substr(f.body, f.at + 11 + el.i) AS BLOB), substr(f.body, f.at + 2, 8)
  FROM reply_fix f
  JOIN byte el ON el.b = substr(f.body, f.at + 10, 1)
  JOIN byte hi ON hi.i = (length(f.body) - f.at - 2 - el.i) / 256
  JOIN byte lo ON lo.i = (length(f.body) - f.at - 2 - el.i) % 256
  WHERE f.id = message.rowid)
  WHERE rowid IN (SELECT f.id FROM reply_fix f JOIN byte el ON el.b = substr(f.body, f.at + 10, 1) WHERE length(f.body) > f.at + 10 + el.i);
DROP TABLE reply_fix;
DROP TABLE byte;
CREATE INDEX message_reply_to ON message (conv_id, reply_to) WHERE reply_to IS NOT NULL;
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

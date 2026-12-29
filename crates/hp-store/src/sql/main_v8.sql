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
  asked_ms INTEGER NOT NULL,
  -- step 6d, in place (§4.3): 1: an own set had this key and a newer one dropped it; no own set gets
  -- it again, and no op or ask carries it. Goes with the key.
  dropped INTEGER NOT NULL DEFAULT 0 CHECK (dropped IN (0, 1)),
  -- when another own device's op brought the row as it is; NULL: made here. That device publishes it.
  op_ms INTEGER,
  -- in place (§5.2, orch 8005355588): 1: an accept has come since the newest ask, so a full answer
  -- (another device of that contact) changes nothing. Every new ask sets it to 0.
  accepted INTEGER NOT NULL DEFAULT 0 CHECK (accepted IN (0, 1)),
  -- in place (§5.2, orch 8105419355): when this device gave the row a new key and asked again. asked_ms
  -- of an active row is the time of its accept, not of that ask. 0: not since the row was written.
  rekeyed_ms INTEGER NOT NULL DEFAULT 0,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE mailbox_key_held (      -- own mailbox keys kept after a release or a rotation (§5.2). row_key = u64(id)
  id INTEGER PRIMARY KEY, key_sealed BLOB NOT NULL,
  mode INTEGER NOT NULL CHECK (mode IN (1, 2)),   -- 1 listen (a released mailbox's key), 2 recognise only
  listen_until_epoch INTEGER,                     -- mode 1: last epoch in the interest filter
  hold_until_epoch INTEGER NOT NULL,              -- last epoch kept
  since_epoch INTEGER NOT NULL);                  -- when it took its mode; at a cap the oldest goes
CREATE TABLE own_aks_lag (           -- own devices that have not shown yet that they hold the own set that stands
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),   -- (§4.3; orch, 7972913017). row_key = device_id
  tag_key_sealed BLOB NOT NULL,      -- the tag key of the set it last confirmed: only AksUpdate (and the manifest a newer set needs) goes under it
  manifest_version INTEGER NOT NULL, -- the own manifest that set names
  sent_ms INTEGER,                   -- when the newest AksUpdate last went to it
  on_link INTEGER NOT NULL DEFAULT 0 CHECK (on_link IN (0, 1)),  -- in place: 1: it went on a live link alone, so no row of it is in the outbox
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE own_rebuild (           -- own devices known to hold the own set that stands, with rows built under an older one
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),   -- (§4.3; orch, 7973979922): sent again, then the mark goes
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE own_again (             -- §4.3 (orch, 7976020374): what was dropped with its outbox rows and goes again, sealed anew
  id INTEGER PRIMARY KEY,            -- in the order it was sent
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),
  own_ref BLOB NOT NULL,             -- as in outbox: a reference, never content
  until_ms INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1, UNIQUE (to_device, own_ref));
CREATE TABLE mailbox_exclude (account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE mailbox_duty (          -- owners this account serves. row_key = owner account_id
  owner BLOB PRIMARY KEY CHECK (length(owner) = 32),
  key_sealed BLOB NOT NULL, slot INTEGER NOT NULL, accepted_ms INTEGER NOT NULL,
  last_owner_seen_ms INTEGER NOT NULL, state INTEGER NOT NULL,   -- 1 serving, 2 released
  quota INTEGER NOT NULL DEFAULT 104857600,   -- step 6d (Q-6d-2), in place: min(asked, MAILBOX_QUOTA_PER_OWNER); not synced
  -- in place (issue #1, 8005549779, point 4), not synced: the owner's highest set (manifest_version,
  -- aks_version) held when the ask was accepted, and since when a higher one that doesn't name the
  -- duty's key has been here (MAILBOX_UNNAMED_FOR; the pair is that one's then); NULL: none has
  set_manifest INTEGER NOT NULL DEFAULT 0, set_version INTEGER NOT NULL DEFAULT 0, unnamed_ms INTEGER,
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
CREATE TABLE backup_out (            -- §6.1 (step 6e, in place): the full post this device made last, for its mailboxes; it stays
  id INTEGER PRIMARY KEY CHECK (id = 1),   -- until another post takes its place, for a mailbox that loses it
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
  post_ms INTEGER NOT NULL,
  sent_ms INTEGER NOT NULL,                -- the time that names it there: post_ms, or a later one (a device whose clock is behind)
  week INTEGER NOT NULL, ver INTEGER NOT NULL DEFAULT 1);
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
  -- step 6d, in place: what the own set of that version still owes (NULL: nothing), made in the
  -- rotation's transaction too: its AksUpdate op, the MailboxChoice ops of its new mailbox keys,
  -- and the MailboxAsks with them (cleared in the commit that writes their outbox rows)
  aks_op INTEGER, mailbox_ops INTEGER, mailbox_asks INTEGER,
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
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),   -- zeros: every device of a contact whose manifest is
                                     -- not here yet; the transaction that stores the manifest names them
  what INTEGER NOT NULL CHECK (what IN (7, 16, 17, 18, 22)),   -- the content type: MANIFEST, PREKEY, ADDRESS_KEY_SET;
                                     -- READ, own devices only: what was read here since `since_ms` (§4.1);
                                     -- MAILBOX_ASK, contacts only: what `mailbox_own` asks it for by then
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
-- as migrations 1 and 2 left it otherwise, with own_ref.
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
  tag0       BLOB,
  own_ref    BLOB);   -- step 8: a row for an own other device: what its send carries (§4.3)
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
-- M1b §3.7 rules 1 and 7 (orch, issue #1, 7980649143 and 7981283274), per peer device: the highest
-- number of any session with it, and whether the next envelope there goes in a new session, since
-- the peer has forgotten one. Outlives the sessions; goes with the contact, on a block and when the
-- device is revoked. row_key = account_id ‖ device_id.
CREATE TABLE session_number (
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  highest INTEGER NOT NULL CHECK (highest >= 0), renew INTEGER NOT NULL DEFAULT 0 CHECK (renew IN (0, 1)),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id));
-- M1a §5.4 (orch, issue #1, 7980649143): the newest own manifest, prekey record and address key set
-- sent to a contact's device that no receipt of that device came for. It goes again once nothing of
-- it is left in the outbox: once by itself (sends 1), then only when the device has shown since
-- that it is there. Goes at its receipt, with the contact, on a block and when the device is
-- revoked. row_key = account_id ‖ device_id ‖ u8(ctype).
CREATE TABLE identity_sent (
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  ctype INTEGER NOT NULL CHECK (ctype IN (16, 17, 18)),
  message_id BLOB NOT NULL CHECK (length(message_id) = 8),
  sends INTEGER NOT NULL DEFAULT 1 CHECK (sends IN (1, 2)), shown INTEGER NOT NULL DEFAULT 0 CHECK (shown IN (0, 1)),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (account_id, device_id, ctype));
-- §4.6 (in place; issue #1, 7980715415, orch 7980774432): the keys this device shares with each own
-- other device, by which two own devices prove a link to each other. The newest and, until that is
-- confirmed, the one before it (PAIR_KEYS_HELD). made_ms names the key; the device with the lower id
-- makes it. confirmed: the other end has shown that it holds the key. key_sealed: 32 B under the
-- device key. sent_ms: when the maker last sent it; tries: how often it was sent again since
-- anything came from that device (PAIR_KEY_REPEAT). Never in a backup or a device link's transfer;
-- deleted in the commit that takes a manifest without the device.
-- row_key = device_id ‖ u64(made_ms).
CREATE TABLE own_pair_key (
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  made_ms INTEGER NOT NULL, key_sealed BLOB NOT NULL,
  confirmed INTEGER NOT NULL CHECK (confirmed IN (0, 1)),
  sent_ms INTEGER NOT NULL DEFAULT 0, tries INTEGER NOT NULL DEFAULT 0 CHECK (tries >= 0),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (device_id, made_ms));
-- M1b §6.6 (in place; issue #1, 8006041028, orch 8006059138): held chunks, one row for each envelope,
-- since up to HELD_CHUNKS_PER_INDEX different ones may wait for one index until the pointer tells
-- which is the author's. hash: BLAKE3(envelope)[0..16], as in seen_envelope; arrived_ms: when the
-- content's first chunk came. The rows before had no count, without which none can be opened, so
-- they go: content of which some chunks came before the migration and some after isn't completed.
DROP TABLE held_chunk;
CREATE TABLE held_chunk (
  hash BLOB PRIMARY KEY CHECK (length(hash) = 16),
  content_id BLOB NOT NULL CHECK (length(content_id) = 16),
  envelope BLOB NOT NULL CHECK (length(envelope) = 408), arrived_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
-- M1b §6.4 (in place; orch, issue #1, 8014992807): when a pending object's first fragment came. It ends
-- FRAGMENT_OBJECT_LIFE after it.
ALTER TABLE fragment ADD COLUMN first_ms INTEGER NOT NULL DEFAULT 0;
UPDATE fragment SET first_ms = arrived_ms;
-- §2.7 (in place; orch, issue #1, 8005789664): a history copy over a restart of either end. Never in
-- a backup or a device link's transfer. The secrets are sealed under the device key and go with the
-- end of the copy, of HISTORY_RESUME, or of either device.
CREATE TABLE history_out (           -- E: a copy to a device it linked. row_key = device_id
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),
  secret_sealed BLOB,                -- resume_secret, 32 B; NULL once the copy is over, while the device hasn't confirmed
  th_hs BLOB NOT NULL CHECK (length(th_hs) = 32),
  seen BLOB NOT NULL DEFAULT x'' CHECK (length(seen) % 16 = 0),   -- every nonce_N' it has answered
  port INTEGER NOT NULL,             -- E's LAN port at the link, which the code names
  what INTEGER NOT NULL CHECK (what IN (0, 1, 2, 3)),   -- 0 no history wanted, 1 wanted and not listed yet,
                                     -- 2 listed in history_out_conv, 3 it could not be listed
  max_rowid INTEGER NOT NULL DEFAULT 0,      -- 2: no message after this row belongs to the copy
  confirmed INTEGER NOT NULL DEFAULT 0 CHECK (confirmed IN (0, 1)),
  last_ms INTEGER NOT NULL,          -- the last ack (at first the commit point): HISTORY_RESUME runs from here
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE history_out_conv (      -- its conversations, and up to where N has each
  device_id BLOB NOT NULL CHECK (length(device_id) = 16),
  rank INTEGER NOT NULL, conv_id BLOB NOT NULL CHECK (length(conv_id) = 16),
  sent INTEGER,                      -- how many of its messages N has; NULL: not its row either
  last_received_ms INTEGER, last_sent_ms INTEGER,   -- the place of the last of them in the copy's order
  last_id BLOB CHECK (last_id IS NULL OR length(last_id) = 8),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (device_id, rank));
CREATE TABLE history_in (            -- N: its copy. Written with its account, gone with the copy's last commit
  id INTEGER PRIMARY KEY CHECK (id = 1),
  secret_sealed BLOB,                -- resume_secret, 32 B; NULL: the copy ended before its end, and the history isn't whole
  th_hs BLOB NOT NULL CHECK (length(th_hs) = 32),
  from_device BLOB NOT NULL CHECK (length(from_device) = 16),   -- E
  e_node BLOB NOT NULL CHECK (length(e_node) = 32),             -- E's LAN identity at the link
  e_node_again BLOB NOT NULL CHECK (length(e_node_again) = 32), -- and after a restart of its app
  hints BLOB NOT NULL,               -- the code's addresses, each as in a code
  upto INTEGER NOT NULL DEFAULT 0, conversations INTEGER NOT NULL DEFAULT 0,
  last_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
-- a message that the copy wrote: 1 + its position in E's graph, which graph_pos keeps only until N
-- orders the conversation itself; 0: not copied. The last commit needs both
ALTER TABLE message ADD COLUMN copied INTEGER NOT NULL DEFAULT 0;
-- M1a §6.9 (orch, issue #1, 8005696475): an accepted request's contact, session and rows stand under
-- an account id of their own (contact.account_id, 32 random bytes, never sent) until a manifest of
-- the account it claims lists its device with its DIK; then they stand under that account. NULL in
-- any other row.
ALTER TABLE contact ADD COLUMN claimed_account_id BLOB CHECK (claimed_account_id IS NULL OR length(claimed_account_id) = 32);
CREATE INDEX contact_claim ON contact (claimed_account_id) WHERE claimed_account_id IS NOT NULL;
-- What such a session brought besides its manifest and link bindings: kept, sealed under the device
-- key, until the claim is proven, then taken in order (n); it goes with the session. At most
-- UNPROVEN_HELD_MAX a session, UNPROVEN_HELD_TOTAL in all, and the bytes of each. row_key =
-- session_id ‖ u64_be(n).
CREATE TABLE held_content (
  session_id BLOB NOT NULL CHECK (length(session_id) = 16), n INTEGER NOT NULL,
  content_sealed BLOB NOT NULL, arrived_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (session_id, n));
-- The envelope of 400 B and its cover (M1b §6.4 to §6.7, 2026-12-24). What an older version kept of
-- envelopes on their way is in a layout that nobody reads any more, so it goes: outgoing ones, held
-- ones, fragments and chunks. The messages themselves stay.
DROP TABLE outbox;
CREATE TABLE outbox (
  out_id     INTEGER PRIMARY KEY AUTOINCREMENT,
  envelope   BLOB NOT NULL CHECK (length(envelope) = 400),   -- without a cover
  to_account BLOB,
  to_device  BLOB,
  created_ms INTEGER NOT NULL,
  bundle     BLOB CHECK (bundle IS NULL OR length(bundle) = 480),
  bundle_id  BLOB,
  ack_secret_sealed BLOB,            -- of the envelope; what goes round is made from it and slot 0
  expiry_ms  INTEGER,
  conv_id    BLOB,
  message_id BLOB,
  kind       INTEGER NOT NULL DEFAULT 0,
  tag0       BLOB,
  own_ref    BLOB);
CREATE INDEX outbox_bundle ON outbox (bundle_id);
DROP TABLE held_envelope;
CREATE TABLE held_envelope (
  hash BLOB PRIMARY KEY CHECK (length(hash) = 16),
  envelope BLOB NOT NULL CHECK (length(envelope) = 400),
  arrived_ms INTEGER NOT NULL, tag INTEGER NOT NULL DEFAULT 0,
  slot0 BLOB CHECK (slot0 IS NULL OR length(slot0) = 8),     -- its bundle's first tag, for its ack
  invite INTEGER NOT NULL DEFAULT 0 CHECK (invite IN (0, 1)),   -- it came under an invite's tag
  ver INTEGER NOT NULL DEFAULT 1);
DROP TABLE held_chunk;
CREATE TABLE held_chunk (
  hash BLOB PRIMARY KEY CHECK (length(hash) = 16),
  content_id BLOB NOT NULL CHECK (length(content_id) = 16),
  envelope BLOB NOT NULL CHECK (length(envelope) = 400), arrived_ms INTEGER NOT NULL,
  invite INTEGER NOT NULL DEFAULT 0 CHECK (invite IN (0, 1)),
  ver INTEGER NOT NULL DEFAULT 1);
DROP TABLE fragment;
CREATE TABLE fragment (              -- one of an object that isn't complete (§6.4)
  hash BLOB PRIMARY KEY CHECK (length(hash) = 16),
  envelope BLOB NOT NULL CHECK (length(envelope) = 400),
  n INTEGER NOT NULL,                -- its place in the order of arrival
  arrived_ms INTEGER NOT NULL,
  tags BLOB NOT NULL CHECK (length(tags) % 17 = 0 AND length(tags) <= 136),   -- for each tag that its bundles
                                     -- came under: tag (8) ‖ u64(place of the first under it) ‖ u8(how many)
  ver INTEGER NOT NULL DEFAULT 1);
-- The keys of the cover for the tag of an interim route (k_s ‖ k_e, 64 B, sealed; row key = tag). An
-- older route has none, and nothing can be sent on it.
DELETE FROM contact_route;
ALTER TABLE contact_route ADD COLUMN cover_sealed BLOB;
-- The joiner's reply_key (M1a §6.6), 32 B, sealed; row key = inviter_account.
ALTER TABLE joining ADD COLUMN reply_key_sealed BLOB;
-- The joiner's reintro_secret (M5a §6.3) of each request that is not answered yet, the newest four for an
-- inviter. Sealed as contact.reintro_secret_sealed of the inviter, where that of the answered one goes.
-- In no backup or device link's transfer.
CREATE TABLE join_secret (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  inviter_account BLOB NOT NULL CHECK (length(inviter_account) = 32),
  setup_id BLOB NOT NULL UNIQUE CHECK (length(setup_id) = 16),   -- session.setup_id of the request's session
  secret_sealed BLOB NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
-- The tags of replaced own sets for each day on which a bundle for them can have been built, and the
-- finished keys of their covers (hp-identity::covers); 74 rows at most for a set. Gone 31 days after
-- their day. Never in a backup or a device link's transfer. row_key = tag.
CREATE TABLE own_old_tag (
  tag BLOB PRIMARY KEY CHECK (length(tag) = 8),
  kind INTEGER NOT NULL CHECK (kind IN (1, 2)),   -- 1 this device's tag, 2 the account's
  epoch INTEGER NOT NULL,
  keys_sealed BLOB NOT NULL,                      -- k_s ‖ k_e
  ver INTEGER NOT NULL DEFAULT 1);
-- The ack secret of an envelope whose first copy came in a bundle that had no use for it (M1b §6.7):
-- given to the first copy that has, and gone with that. Sealed, row key = hash. NULL for nearly all.
ALTER TABLE seen_envelope ADD COLUMN late_ack_sealed BLOB;
-- The main commit and the identity ops (the PC agent's review, issue #1 point B1; orch's rulings,
-- in place): a received MANIFEST, PREKEY or ADDRESS_KEY_SET (a contact's, or an own other
-- device's), a contact request or a peer's acknowledgement is written here by the main commit
-- that stores its envelope as seen. The transaction that applies it deletes the row, or, when
-- the op sends something (orch's ruling 7812318125), sets `sends`; the next main commit, which
-- writes those sends to the outbox, deletes it. At a start, rows with `sends` = 0 are applied
-- and the others' sends are made again, before anything else.
-- The user's own acceptance of a request on a reusable link writes its row itself, with `sends`
-- set (orch's ruling 7985128225).
-- A contact's mailbox object (op 4, M5a §5) too: the transaction that applies it deletes the row and
-- writes one (op 5, sends = 8) for each mailbox object it makes this account send.
-- peer is zeros for ops 1 and 3: the requester is a claim (M1a §6.9). Never in a backup or a
-- device link's transfer.
-- row_key = u64_be(id) ‖ u8(op) ‖ peer ‖ u8(ctype) ‖ from_device (if set).
CREATE TABLE identity_pending (
  id INTEGER PRIMARY KEY CHECK (id >= 1),
  op INTEGER NOT NULL DEFAULT 0 CHECK (op IN (0, 1, 2, 3, 4, 5, 6)),   -- 0 a control object, 1 a contact request, 2 a peer's acknowledgement, 3 a request on a reusable link the user accepted, 4 a contact's mailbox object, 5 a mailbox object owed to peer, 6 a contact's ReintroNotice, until its object is here (M5a §6.3 case e)
  peer BLOB NOT NULL CHECK (length(peer) = 32),            -- ops 1 and 3: zeros
  ctype INTEGER NOT NULL CHECK ((op = 0 AND ctype IN (16, 17, 18)) OR (op IN (1, 2, 3, 6) AND ctype = 0) OR (op IN (4, 5) AND ctype IN (22, 23, 24))),   -- MANIFEST 0x10, PREKEY 0x11, ADDRESS_KEY_SET 0x12; MAILBOX_ASK 0x16, MAILBOX_ANSWER 0x17, MAILBOX_RELEASE 0x18
  from_device BLOB CHECK (from_device IS NULL OR (op = 0 AND length(from_device) = 16)),
  payload_sealed BLOB NOT NULL,
  sends INTEGER NOT NULL DEFAULT 0 CHECK (sends BETWEEN 0 AND 7 OR (sends = 8 AND op = 5)),   -- applied; waiting for the main commit: 1 the own identity to peer, 2 peer's join queue, 4 the request's acknowledgement, 8 the object itself (op 5)
  tries INTEGER NOT NULL DEFAULT 0 CHECK (tries >= 0),     -- the starts at which the op was begun and not ended (the stand-in, 8116426101)
  ver INTEGER NOT NULL DEFAULT 1);
-- M5a §6.1 (the stand-in, 8116426101): the last full post made because this mailbox said that it holds
-- nothing of another own device's post: at most one a week. In no backup or device link's transfer.
CREATE TABLE backup_none (
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  week INTEGER NOT NULL,                                   -- this device's week then, or when the mailbox last refused one
  post_ms INTEGER NOT NULL,                                -- that post, or the one last refused
  refused INTEGER NOT NULL DEFAULT 0 CHECK (refused IN (0, 1)),   -- 1: it said "none" to that post too
  ver INTEGER NOT NULL DEFAULT 1);
-- M5a §6.3 step 2: this account's manifest object as its anchors hold it, and the digest of what is
-- in it. It is made again only when that changes. Sealed, row key = u8(1). None of the four beacon
-- tables is in a backup or a device link's transfer.
CREATE TABLE beacon_object (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  manifest_version INTEGER NOT NULL,
  content_hash BLOB NOT NULL CHECK (length(content_hash) = 32),
  key_sealed BLOB NOT NULL,                                -- object_key
  object BLOB NOT NULL,                                    -- the sealed ManifestObject
  ver INTEGER NOT NULL DEFAULT 1);
-- §6.3: when a contact's beacon was last read, and the hash of the last object taken from it.
CREATE TABLE beacon_read (
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  read_ms INTEGER NOT NULL,
  object_hash BLOB CHECK (object_hash IS NULL OR length(object_hash) = 32),
  ver INTEGER NOT NULL DEFAULT 1);
-- §6.3 step 3: the own set of a restore's backup, under which the beacon is published too, until
-- that epoch and only while the set with beacon key with_pub stands (the next rotation ends it).
CREATE TABLE beacon_old (
  aks_version INTEGER PRIMARY KEY,
  until_epoch INTEGER NOT NULL,
  with_pub BLOB NOT NULL CHECK (length(with_pub) = 32),
  ver INTEGER NOT NULL DEFAULT 1);
-- §3.6: the newest own manifest that own-device sync did not bring and the user was told of.
CREATE TABLE beacon_alert (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  manifest BLOB NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
-- M4 §6.1: the anchors this device had, newest first, and when each last was one: it goes back to
-- them for what waits under tags that others know, too. Sealed, row key = u8(n). In no backup and in
-- no device link's transfer.
CREATE TABLE past_anchor (
  n INTEGER PRIMARY KEY CHECK (n BETWEEN 0 AND 255),
  addr_sealed BLOB NOT NULL,
  last_ms INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
-- M5a §3.4: the receipts for an own device that left, sealed and covered in the transaction that took
-- its manifest, one for each of its days (LEAVE_RECEIPT_DAYS). Nothing in them is secret and no key
-- is kept for them: the bundle is finished but for its postage. Each goes into the outbox on its day,
-- and its row stays until it expires, so that a stop before the bundle is stored builds the same one.
CREATE TABLE leave_receipt (
  tag BLOB PRIMARY KEY CHECK (length(tag) = 8),   -- the leaver's device tag of its day: slot 0
  leaver BLOB NOT NULL CHECK (length(leaver) = 16),
  envelope BLOB NOT NULL CHECK (length(envelope) = 400),
  bundle BLOB NOT NULL CHECK (length(bundle) = 480),
  due_ms INTEGER NOT NULL, expires_ms INTEGER NOT NULL,
  released INTEGER NOT NULL DEFAULT 0 CHECK (released IN (0, 1)),   -- 1: it is in the outbox, or was
  ver INTEGER NOT NULL DEFAULT 1);

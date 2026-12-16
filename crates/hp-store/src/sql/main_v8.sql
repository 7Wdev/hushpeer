-- Migration 8 (docs/spec/M5a-devices-mailboxes.md §7.7): multi-device, sync, mailboxes, backup v2
-- and the account-beacon restore (§6.3). Additive only: a store at 7 opens and migrates.
ALTER TABLE device_self ADD COLUMN label TEXT;
ALTER TABLE contact ADD COLUMN reintro_secret_sealed BLOB;   -- §6.3; NULL for contacts made before migration 8
ALTER TABLE invite ADD COLUMN creator_device_id BLOB CHECK (creator_device_id IS NULL OR length(creator_device_id) = 16);  -- §4.2: NULL = this device; a single-use invite is answered only by its creator
ALTER TABLE address_key_set ADD COLUMN hold_until_epoch INTEGER;  -- §5.2: an old own set with mailbox keys is kept (not listened on) until then
CREATE TABLE own_device (            -- labels and last sight of own devices (synced)
  device_id BLOB PRIMARY KEY CHECK (length(device_id) = 16),
  label TEXT, last_seen_ms INTEGER, ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE sync_clock (id INTEGER PRIMARY KEY CHECK (id = 1), counter INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE sync_lww (              -- newest op applied per key (§4.2)
  kind INTEGER NOT NULL, key BLOB NOT NULL, counter INTEGER NOT NULL,
  device_id BLOB NOT NULL CHECK (length(device_id) = 16), tombstone_until_ms INTEGER,
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (kind, key));
CREATE TABLE manifest_publish_pending (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL,
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE mailbox_own (           -- this account's mailboxes. row_key = u8(slot)
  slot INTEGER PRIMARY KEY CHECK (slot BETWEEN 0 AND 4),
  account_id BLOB NOT NULL CHECK (length(account_id) = 32),
  key_sealed BLOB NOT NULL, state INTEGER NOT NULL,   -- 1 asked, 2 active, 3 released
  asked_ms INTEGER NOT NULL, listen_until_epoch INTEGER, ver INTEGER NOT NULL DEFAULT 1);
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

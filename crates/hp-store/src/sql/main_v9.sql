-- Migration 9 (M5c, docs/spec/M5c-layouts.md §4, §6): blocking. A store from before it that holds an account is
-- refused (schema.rs), so sync_lww and sync_pending are made anew here with nothing in them.
DROP TABLE sync_lww;
CREATE TABLE sync_lww (              -- newest op applied per key (M5a §4.2)
  kind INTEGER NOT NULL, key BLOB NOT NULL, counter INTEGER NOT NULL,
  device_id BLOB NOT NULL CHECK (length(device_id) = 16), tombstone_until_ms INTEGER,
  undoes BLOB,                       -- kind 6 only, the named Block's counter (8, BE) ‖ device_id (16)
  blocked_ms INTEGER, source INTEGER, -- kind 5 only, as in its body: for the blocklist
  body_sealed BLOB,                  -- the whole op as it is encoded, for the kinds whose body stands nowhere else.
                                     -- row_key = u8(kind) ‖ key
  stored_ms INTEGER,                 -- kind 24 only: when this device stored it, by its own clock (MARK_EVERY)
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (kind, key),
  CHECK ((kind = 6) = (undoes IS NOT NULL)), CHECK (undoes IS NULL OR length(undoes) = 24),
  CHECK ((kind = 5) = (blocked_ms IS NOT NULL)), CHECK ((kind = 5) = (source IS NOT NULL)), CHECK (source IS NULL OR source IN (1, 2, 3)),
  CHECK (kind NOT IN (5, 6) OR length(key) = 56),   -- a Block's own op id, or the Block an Unblock names, after the account
  CHECK ((kind IN (5, 23, 24, 26, 27, 28, 29, 31)) = (body_sealed IS NOT NULL)), CHECK ((kind = 24) = (stored_ms IS NOT NULL)),
  CHECK (kind BETWEEN 1 AND 20 OR kind BETWEEN 23 AND 39));
DROP TABLE sync_pending;
CREATE TABLE sync_pending (          -- M5a §4.4: an op that has not yet left for an own device; no op bytes
  to_device BLOB NOT NULL CHECK (length(to_device) = 16),
  kind INTEGER NOT NULL CHECK (kind BETWEEN 1 AND 20 OR kind BETWEEN 23 AND 39), key BLOB NOT NULL CHECK (length(key) >= 1),
  ver INTEGER NOT NULL DEFAULT 1, PRIMARY KEY (to_device, kind, key));
-- 1: this contact came in by itself and the user has not answered yet (layouts §6). 0 with everybody whom the
-- user has invited or let in
ALTER TABLE contact ADD COLUMN unanswered INTEGER NOT NULL DEFAULT 0 CHECK (unanswered IN (0, 1));
-- a personal link's secret for the word in each copy (M5c §3.1). row_key = u64(invite_id), as its seed's; goes with it
ALTER TABLE invite ADD COLUMN key_secret_sealed BLOB CHECK (key_secret_sealed IS NULL OR kind = 2);
CREATE TABLE clock_latest (          -- layouts §4: the latest time that this device's clock has ever shown
  id INTEGER PRIMARY KEY CHECK (id = 1), latest_ms INTEGER NOT NULL,
  fallen INTEGER NOT NULL DEFAULT 0 CHECK (fallen IN (0, 1)),   -- the clock fell below it and is not confirmed since
  ver INTEGER NOT NULL DEFAULT 1);
CREATE TABLE clock_word (            -- what an old friend's messages said of this clock, by this clock
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  agreed_ms INTEGER, ahead_ms INTEGER,   -- when one last was dated within PREKEY_FUTURE_SKEW of it, and further ahead
  ver INTEGER NOT NULL DEFAULT 1, CHECK (agreed_ms IS NOT NULL OR ahead_ms IS NOT NULL));

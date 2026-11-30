-- Migration 2 (docs/spec/M3-link-node-api.md §4, §5.3, §6): the per-row session layer (decision 7),
-- the outbox as the own-bundle store (V9), message rendering state, reactions, settings.

-- outbox: an envelope, then its built bundle, kept until the routing ack or expiry (V9)
ALTER TABLE outbox ADD COLUMN bundle BLOB CHECK (bundle IS NULL OR length(bundle) = 480);
ALTER TABLE outbox ADD COLUMN bundle_id BLOB;
ALTER TABLE outbox ADD COLUMN ack_secret_sealed BLOB;
ALTER TABLE outbox ADD COLUMN expiry_ms INTEGER;
ALTER TABLE outbox ADD COLUMN conv_id BLOB;
ALTER TABLE outbox ADD COLUMN message_id BLOB;
ALTER TABLE outbox ADD COLUMN kind INTEGER NOT NULL DEFAULT 0;   -- 0 ratchet message, 1 setup fragment, 2 request fragment, 3 invite bundle
ALTER TABLE outbox ADD COLUMN tag0 BLOB;                          -- invite and request bundles: the tag to address
CREATE INDEX outbox_bundle ON outbox (bundle_id);

-- message rendering (§6)
ALTER TABLE message ADD COLUMN edited INTEGER NOT NULL DEFAULT 0;
ALTER TABLE message ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0;
ALTER TABLE message ADD COLUMN read_ms INTEGER;
ALTER TABLE message ADD COLUMN delivery INTEGER NOT NULL DEFAULT 0; -- 0 queued, 1 carried, 2 delivered, 3 read
ALTER TABLE message ADD COLUMN graph_pos INTEGER NOT NULL DEFAULT 0;

CREATE TABLE reaction (
  conv_id   BLOB NOT NULL,
  target    BLOB NOT NULL CHECK (length(target) = 8),
  account   BLOB NOT NULL CHECK (length(account) = 32),
  emoji     TEXT NOT NULL,
  op        INTEGER NOT NULL,          -- 1 add, 2 remove (the latest in graph order wins)
  graph_pos INTEGER NOT NULL,
  PRIMARY KEY (conv_id, target, account, emoji)
);

CREATE TABLE settings (key TEXT PRIMARY KEY, value BLOB NOT NULL);

-- the session layer as rows (decision 7); `session` and the M1b §12 tables already exist
ALTER TABLE held_envelope ADD COLUMN tag INTEGER NOT NULL DEFAULT 0;
CREATE TABLE held_chunk (
  content_id BLOB NOT NULL CHECK (length(content_id) = 16),
  idx        INTEGER NOT NULL,
  data       BLOB NOT NULL,
  arrived_ms INTEGER NOT NULL,
  PRIMARY KEY (content_id, idx)
);
ALTER TABLE fragment ADD COLUMN obj INTEGER NOT NULL DEFAULT 0;
ALTER TABLE fragment ADD COLUMN last_tag INTEGER NOT NULL DEFAULT 0;

-- an invite this device opened (joiner side, M3 §5.6); the link is sealed (it holds the seed)
CREATE TABLE joining (
  inviter_account BLOB PRIMARY KEY CHECK (length(inviter_account) = 32),
  link_sealed     BLOB NOT NULL,
  reply_tag       BLOB NOT NULL CHECK (length(reply_tag) = 8),
  state           INTEGER NOT NULL,      -- 1 waiting for the bundle, 2 request sent, 3 acknowledged, 4 done
  bundle          BLOB,                  -- the opened invite bundle (public keys), once received
  created_ms      INTEGER NOT NULL
);
-- the tag to address a contact by until its address key set is known (M3 §5.6)
CREATE TABLE contact_route (
  account_id BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  tag        BLOB NOT NULL CHECK (length(tag) = 8),
  until_ms   INTEGER NOT NULL
);

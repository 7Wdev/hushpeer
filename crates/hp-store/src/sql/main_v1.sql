-- Generated from docs/spec/M1a-store-and-identity.md §3.2 by extract_sql.py; edit the spec, not this file.
CREATE TABLE schema_version (version INTEGER NOT NULL);

-- Own account (one row). row_key = account_id.
CREATE TABLE account (
  id              INTEGER PRIMARY KEY CHECK (id = 1),
  account_id      BLOB NOT NULL CHECK (length(account_id) = 32),
  aik_pub         BLOB NOT NULL CHECK (length(aik_pub) = 1984),
  root_seed_sealed BLOB NOT NULL,          -- sealed under AUK (not column_key)
  display_name    TEXT NOT NULL,           -- normalised (§9)
  created_ms      INTEGER NOT NULL
);

-- This device (one row). row_key = device_id.
CREATE TABLE device_self (
  id              INTEGER PRIMARY KEY CHECK (id = 1),
  device_id       BLOB NOT NULL CHECK (length(device_id) = 16),
  dsk_seed_sealed BLOB NOT NULL,           -- 64 B: ed seed ‖ ML-DSA ξ
  dik_seed_sealed BLOB NOT NULL,           -- 32 B X-Wing seed
  created_ms      INTEGER NOT NULL
);

-- Own signed prekeys. row_key = u32_be(spk_id).
CREATE TABLE own_spk (
  spk_id          INTEGER PRIMARY KEY,
  created_s       INTEGER NOT NULL,
  record          BLOB NOT NULL,           -- signed prekey record, 4619 B (M0 §6.6)
  seed_sealed     BLOB NOT NULL,           -- 32 B X-Wing seed
  superseded_ms   INTEGER,                 -- when the next SPK was created
  delete_after_ms INTEGER                  -- superseded_ms + SPK_GRACE
);

-- Manifests of every known account, own included. One row per account: the accepted one.
CREATE TABLE manifest (
  account_id      BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  version         INTEGER NOT NULL,
  bytes           BLOB NOT NULL,           -- 8 625–31 705 B
  hash            BLOB NOT NULL CHECK (length(hash) = 32),   -- BLAKE3(bytes)
  received_ms     INTEGER NOT NULL
);
CREATE TABLE manifest_conflict (            -- Q8 evidence
  account_id BLOB NOT NULL, version INTEGER NOT NULL, bytes BLOB NOT NULL, received_ms INTEGER NOT NULL,
  PRIMARY KEY (account_id, version, bytes)
);

-- Newest prekey record per peer device.
CREATE TABLE prekey (
  account_id      BLOB NOT NULL,
  device_id       BLOB NOT NULL CHECK (length(device_id) = 16),
  spk_id          INTEGER NOT NULL,
  created_s       INTEGER NOT NULL,
  record          BLOB NOT NULL,
  PRIMARY KEY (account_id, device_id),
  FOREIGN KEY (account_id) REFERENCES manifest(account_id) ON DELETE CASCADE
);

-- Contacts. row_key = account_id.
CREATE TABLE contact (
  account_id      BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  display_name    TEXT NOT NULL,           -- as received, normalised (§9)
  name_skeleton   TEXT NOT NULL,           -- UTS #39 skeleton of display_name, for §9.3
  nickname        TEXT,                    -- local, normalised
  nickname_skeleton TEXT,
  verified        INTEGER NOT NULL DEFAULT 0,  -- safety code compared, or mutual QR (M5)
  provisional     INTEGER NOT NULL DEFAULT 0,  -- 1 until the requester's manifest proves its claim (§6.9)
  provisional_until_ms INTEGER,            -- deleted at this time if still provisional
  claimed_device_id BLOB,                  -- device authenticated by the setup (provisional contacts)
  claimed_dik_hash BLOB,                   -- BLAKE3(dik_pub)[0..16] authenticated by the setup
  origin_invite   INTEGER,                 -- invites.invite_id, NULL if not via an own invite
  added_ms        INTEGER NOT NULL
);

-- Address key sets: own (account_id = own) and each contact's. row_key = account_id ‖ u64_be(aks_version).
CREATE TABLE address_key_set (
  account_id      BLOB NOT NULL,
  aks_version     INTEGER NOT NULL,
  effective_epoch INTEGER NOT NULL,        -- first tag epoch in which it is used (§8.3)
  listen_until_epoch INTEGER,              -- own sets only: last epoch still listened on (§8.3)
  intro_permitted INTEGER NOT NULL,        -- 0/1: "let my contacts show me as a mutual contact"
  keys_sealed     BLOB NOT NULL,           -- AddressKeySet payload of §8.4 (tag, addr, intro, mbox keys)
  received_ms     INTEGER NOT NULL,
  PRIMARY KEY (account_id, aks_version)
);

CREATE TABLE blocklist (
  account_id      BLOB PRIMARY KEY CHECK (length(account_id) = 32),
  blocked_ms      INTEGER NOT NULL,
  source          INTEGER NOT NULL         -- 1 contact, 2 group member, 3 request
);
CREATE TABLE rotation_state (               -- one row (§8.2)
  id INTEGER PRIMARY KEY CHECK (id = 1),
  last_rotation_ms INTEGER,                -- NULL before the first rotation
  pending_since_ms INTEGER                 -- NULL when nothing is pending
);

-- Own invites. row_key = u64_be(invite_id).
CREATE TABLE invite (
  invite_id       INTEGER PRIMARY KEY,
  kind            INTEGER NOT NULL CHECK (kind IN (1, 2)),
  seed_sealed     BLOB NOT NULL,           -- 32 B invite_seed
  invite_tag      BLOB NOT NULL UNIQUE CHECK (length(invite_tag) = 8),
  access_key_sealed BLOB,                  -- 32 B, reusable with an access word only
  label           TEXT,                    -- user's note "where I shared it"
  created_ms      INTEGER NOT NULL,
  expiry_min      INTEGER NOT NULL,        -- u32 Unix minutes as in the link; 0 = none (reusable)
  state           INTEGER NOT NULL,        -- 1 open, 2 used (single-use), 3 expired, 4 revoked
  min_work        INTEGER NOT NULL,        -- current advertised work level (reusable)
  bundle_sealed   BLOB NOT NULL            -- current sealed invite bundle (§6.3), for re-caching in M4
);
-- row_key = u64_be(invite_id) ‖ u32_be(prekey_id).
CREATE TABLE invite_prekey (
  invite_id       INTEGER NOT NULL REFERENCES invite(invite_id) ON DELETE CASCADE,
  prekey_id       INTEGER NOT NULL,
  created_s       INTEGER NOT NULL,
  pub             BLOB NOT NULL CHECK (length(pub) = 1216),
  seed_sealed     BLOB NOT NULL,
  superseded_ms   INTEGER,
  delete_after_ms INTEGER,
  PRIMARY KEY (invite_id, prekey_id)
);
-- Single-use: the winning request (§6.7). Kept for INVITE_LIFETIME after use, then deleted.
CREATE TABLE invite_used (
  invite_id       INTEGER PRIMARY KEY REFERENCES invite(invite_id) ON DELETE CASCADE,
  requester_id    BLOB NOT NULL CHECK (length(requester_id) = 32),
  dik_hash        BLOB NOT NULL CHECK (length(dik_hash) = 16),   -- BLAKE3(dik_pub)[0..16] of the winner (C2)
  request_id      BLOB NOT NULL CHECK (length(request_id) = 16),
  reply           BLOB NOT NULL,           -- the acknowledgement, re-sent to the same device (C2)
  used_ms         INTEGER NOT NULL
);
-- Received requests on reusable links (lanes, §7). row_key = request_id.
CREATE TABLE request (
  request_id      BLOB PRIMARY KEY CHECK (length(request_id) = 16),
  invite_id       INTEGER NOT NULL REFERENCES invite(invite_id) ON DELETE CASCADE,
  requester_id    BLOB NOT NULL CHECK (length(requester_id) = 32),  -- claimed (C1)
  dik_hash        BLOB NOT NULL CHECK (length(dik_hash) = 16),      -- authenticated by the setup (C2)
  lane            INTEGER NOT NULL CHECK (lane IN (1, 2)),   -- 1 Known, 2 Others
  work_level      INTEGER NOT NULL,
  arrival_ms      INTEGER NOT NULL,
  size            INTEGER NOT NULL,        -- bytes of body_sealed, for the 25 MB accounting
  display_name    TEXT NOT NULL,           -- normalised; shown only per §9.4
  name_skeleton   TEXT NOT NULL,
  matched         BLOB,                    -- account_ids of matched mutual contacts, 32 B each
  body_sealed     BLOB NOT NULL,           -- request body and the session state it created (M1b)
  UNIQUE (invite_id, requester_id, dik_hash)   -- one live request per authenticated device (§7.3, C2)
);
CREATE INDEX request_evict ON request (invite_id, lane, work_level, arrival_ms);
CREATE TABLE flood_state (                  -- §7.6, per reusable invite
  invite_id       INTEGER PRIMARY KEY REFERENCES invite(invite_id) ON DELETE CASCADE,
  ring            BLOB NOT NULL CHECK (length(ring) = 672),  -- 168 hourly u32_be counts
  ring_hour       INTEGER NOT NULL,        -- absolute hour index of the newest bucket
  protected       INTEGER NOT NULL,
  quiet_hours     INTEGER NOT NULL,
  min_work_prev   INTEGER NOT NULL,        -- min_work before the last change (7.3: 24 h floor)
  min_work_changed_ms INTEGER NOT NULL     -- when min_work last changed; 0 = never
);
-- Requests this device sent, for the escalation schedule (§7.5). row_key = u64_be(out_id).
CREATE TABLE outgoing_request (
  out_id          INTEGER PRIMARY KEY,
  inviter_id      BLOB NOT NULL CHECK (length(inviter_id) = 32),
  link_sealed     BLOB NOT NULL,           -- the invite payload (holds invite_seed)
  work_level      INTEGER NOT NULL,
  last_sent_ms    INTEGER NOT NULL,
  acked           INTEGER NOT NULL DEFAULT 0
);

-- Sessions (layout of the state: M1b). row_key = session_id.
CREATE TABLE session (                      -- amended by M1b §12
  session_id      BLOB PRIMARY KEY CHECK (length(session_id) = 16),  -- derived from the setup (M1b §3.6)
  setup_id        BLOB NOT NULL UNIQUE CHECK (length(setup_id) = 16),
  peer_account_id BLOB NOT NULL CHECK (length(peer_account_id) = 32),
  peer_device_id  BLOB NOT NULL CHECK (length(peer_device_id) = 16),
  status          INTEGER NOT NULL,        -- 1 initiated, 2 established, 3 retired (M1b §3.7)
  state_version   INTEGER NOT NULL,        -- serialisation version (M1b §5.10)
  state_sealed    BLOB NOT NULL,
  last_recv_ms    INTEGER NOT NULL DEFAULT 0,
  updated_ms      INTEGER NOT NULL
);
CREATE INDEX session_peer ON session (peer_account_id, peer_device_id);
-- Skipped message keys and skipped header keys (M1b). row_key = session_id ‖ u8(chain) ‖ u64_be(epoch) ‖ u32_be(n).
CREATE TABLE skipped_key (
  session_id      BLOB NOT NULL REFERENCES session(session_id) ON DELETE CASCADE,
  chain           INTEGER NOT NULL,        -- 1 classical, 2 post-quantum (M1b defines)
  epoch           INTEGER NOT NULL,
  n               INTEGER NOT NULL,
  key_sealed      BLOB NOT NULL,
  expires_ms      INTEGER NOT NULL,        -- stored + 30 days (M1b)
  PRIMARY KEY (session_id, chain, epoch, n)
);
CREATE INDEX skipped_expiry ON skipped_key (expires_ms);

-- Conversations and messages (content types and graph rules: M1b §5, §6).
CREATE TABLE conversation (
  conv_id         BLOB PRIMARY KEY CHECK (length(conv_id) = 16),
  kind            INTEGER NOT NULL,        -- 1 one-to-one (groups: M8)
  peer_account_id BLOB,
  disappearing_s  INTEGER                  -- NULL = off
);
CREATE TABLE message (
  conv_id         BLOB NOT NULL REFERENCES conversation(conv_id) ON DELETE CASCADE,
  message_id      BLOB NOT NULL CHECK (length(message_id) = 8),
  sender_account_id BLOB NOT NULL,
  sender_device_id BLOB NOT NULL,
  sent_ms         INTEGER NOT NULL,
  received_ms     INTEGER NOT NULL,
  content_type    INTEGER NOT NULL,
  body            BLOB NOT NULL,           -- content bytes (SQLCipher only)
  state           INTEGER NOT NULL,        -- queued, sent, delivered, read … (M1b)
  expires_ms      INTEGER,
  PRIMARY KEY (conv_id, message_id)
);
CREATE TABLE message_parent (
  conv_id BLOB NOT NULL, message_id BLOB NOT NULL, parent_id BLOB NOT NULL CHECK (length(parent_id) = 8),
  PRIMARY KEY (conv_id, message_id, parent_id),
  FOREIGN KEY (conv_id, message_id) REFERENCES message(conv_id, message_id) ON DELETE CASCADE
);
CREATE TABLE graph_gap (                    -- referenced but not held (M1b gap requests)
  conv_id BLOB NOT NULL, message_id BLOB NOT NULL CHECK (length(message_id) = 8), first_seen_ms INTEGER NOT NULL,
  PRIMARY KEY (conv_id, message_id)
);
CREATE TABLE seen_envelope (                -- duplicate rejection (M1b): envelope hash → seen time
  hash BLOB PRIMARY KEY CHECK (length(hash) = 16), seen_ms INTEGER NOT NULL
);
CREATE TABLE outbox (                       -- envelopes written before release (§2.8; M1b §12)
  out_id     INTEGER PRIMARY KEY,
  envelope   BLOB NOT NULL CHECK (length(envelope) = 408),
  to_account BLOB,
  to_device  BLOB,
  created_ms INTEGER NOT NULL
);
CREATE TABLE seen_setup (setup_id BLOB PRIMARY KEY, until_ms INTEGER NOT NULL);           -- M1b §3.6, C3
CREATE TABLE held_envelope (hash BLOB PRIMARY KEY, envelope BLOB NOT NULL, arrived_ms INTEGER NOT NULL);  -- M1b §6.5
CREATE TABLE fragment (object_id BLOB, idx INTEGER, count INTEGER, total_len INTEGER, data BLOB, arrived_ms INTEGER, PRIMARY KEY (object_id, idx));  -- M1b §6.4
CREATE TABLE pending_content (content_id BLOB PRIMARY KEY, ck_sealed BLOB, content_hash BLOB, content_len INTEGER, count INTEGER, conv_id BLOB, sender_account BLOB, sender_device BLOB, flags INTEGER, arrived_ms INTEGER);  -- M1b §7, C4
CREATE TABLE pending_edit (conv_id BLOB, message_id BLOB, target BLOB, body BLOB, arrived_ms INTEGER, PRIMARY KEY (conv_id, message_id));  -- M1b §9.2
-- M1 build: the whole session layer of the device as one sealed blob (deviation recorded in the M1 report).
CREATE TABLE engine_state (id INTEGER PRIMARY KEY CHECK (id = 1), blob_sealed BLOB NOT NULL, saved_ms INTEGER NOT NULL);

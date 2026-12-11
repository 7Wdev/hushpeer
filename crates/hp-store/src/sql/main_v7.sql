-- Migration 7 (docs/spec/M4c-crypto.md D1, D4, D5): suite 0x02. The AIK public key is 2 016 B
-- (Ed25519 ‖ ML-DSA-65 ‖ SLH-DSA-SHA2-128s), and invite prekeys are XWH keys of 3 457 B
-- (X-Wing ‖ HQC-1). SQLite cannot change a CHECK, so both tables are rebuilt; nothing references
-- them and they have no index. Suite 0x01 is retired (owner, Q1, 2026-12-09): a store that holds
-- a suite-0x01 account or invite prekey fails this migration and is refused, and the account must
-- be created again.
CREATE TABLE account_v7 (
  id              INTEGER PRIMARY KEY CHECK (id = 1),
  account_id      BLOB NOT NULL CHECK (length(account_id) = 32),
  aik_pub         BLOB NOT NULL CHECK (length(aik_pub) = 2016),
  root_seed_sealed BLOB NOT NULL,          -- sealed under AUK (not column_key)
  display_name    TEXT NOT NULL,           -- normalised (§9)
  created_ms      INTEGER NOT NULL
);
INSERT INTO account_v7 (id, account_id, aik_pub, root_seed_sealed, display_name, created_ms)
  SELECT id, account_id, aik_pub, root_seed_sealed, display_name, created_ms FROM account;
DROP TABLE account;
ALTER TABLE account_v7 RENAME TO account;

CREATE TABLE invite_prekey_v7 (
  invite_id       INTEGER NOT NULL REFERENCES invite(invite_id) ON DELETE CASCADE,
  prekey_id       INTEGER NOT NULL,
  created_s       INTEGER NOT NULL,
  pub             BLOB NOT NULL CHECK (length(pub) = 3457),
  seed_sealed     BLOB NOT NULL,
  superseded_ms   INTEGER,
  delete_after_ms INTEGER,
  PRIMARY KEY (invite_id, prekey_id)
);
INSERT INTO invite_prekey_v7 (invite_id, prekey_id, created_s, pub, seed_sealed, superseded_ms, delete_after_ms)
  SELECT invite_id, prekey_id, created_s, pub, seed_sealed, superseded_ms, delete_after_ms FROM invite_prekey;
DROP TABLE invite_prekey;
ALTER TABLE invite_prekey_v7 RENAME TO invite_prekey;

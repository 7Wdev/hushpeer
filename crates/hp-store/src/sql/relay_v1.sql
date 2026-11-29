-- Generated from docs/spec/M1a-store-and-identity.md §3.3 by extract_sql.py; edit the spec, not this file.
CREATE TABLE schema_version (version INTEGER NOT NULL);
CREATE TABLE bucket (
  bucket_id   INTEGER PRIMARY KEY,
  kind        INTEGER NOT NULL,     -- 1 general hold per client, 2 reserved invite tag, 3 mailbox owner, 4 carried (M2)
  owner       BLOB NOT NULL,        -- client key, tag or owner id, opaque to hp-store
  quota       INTEGER NOT NULL,     -- bytes
  used        INTEGER NOT NULL,     -- bytes, maintained in the same transaction as item changes
  UNIQUE (kind, owner)
);
CREATE TABLE item (
  bucket_id   INTEGER NOT NULL REFERENCES bucket(bucket_id) ON DELETE CASCADE,
  item_id     BLOB NOT NULL CHECK (length(item_id) = 16),   -- bundle_id
  rank        INTEGER NOT NULL,     -- eviction order inside the bucket: lowest evicted first (caller-defined)
  arrival_ms  INTEGER NOT NULL,
  expires_ms  INTEGER NOT NULL,
  bytes       BLOB NOT NULL,
  PRIMARY KEY (bucket_id, item_id)
);
CREATE INDEX item_evict ON item (bucket_id, rank, arrival_ms);
CREATE INDEX item_expiry ON item (expires_ms);
CREATE TABLE totals (id INTEGER PRIMARY KEY CHECK (id = 1), used INTEGER NOT NULL, cap INTEGER NOT NULL);

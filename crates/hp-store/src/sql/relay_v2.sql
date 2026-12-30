-- Relay migration 2 (docs/spec/M5a-devices-mailboxes.md §7.7). Additive only.
-- item.tag: the tag an owner bucket's item was accepted for, to re-derive it and to answer IH_held
-- for a recovery tag only (V10); NULL for every item stored before this migration.
-- Bucket kind 5 = a recovery backup held for an owner (no CHECK on kind, so no rebuild).
ALTER TABLE item ADD COLUMN tag BLOB;
ALTER TABLE bucket ADD COLUMN ver INTEGER NOT NULL DEFAULT 1;
-- What is left of an own bundle once a stranger had it (M5a, HLD §9; in place, orch, 7980782650). It is
-- here and not in the outbox so that it is written in one transaction with the relayed bundles: a
-- stop, or a power cut that takes the last transactions, takes the same from both.
CREATE TABLE own (
  item_id     BLOB PRIMARY KEY CHECK (length(item_id) = 16),   -- bundle_id; its outbox row has the bundle
  written_ms  INTEGER NOT NULL,     -- as item.arrival_ms: the order at a start
  given_ms    INTEGER NOT NULL,     -- when it first went to a stranger
  copies      INTEGER NOT NULL,
  handed_on   INTEGER NOT NULL,     -- 1: its last copies went over
  place       INTEGER NOT NULL      -- 0 held, 1 for its recipient alone, 2 dropped by a full store, 3 shown only (no stranger had it; the other columns are 0)
);
-- A recovery bucket holds one whole post (step 6e, in place): when it was made, and by which device.
-- Its week is its items' rank. NULL in every other bucket.
ALTER TABLE bucket ADD COLUMN post_ms INTEGER CHECK (post_ms IS NULL OR post_ms >= 0);
ALTER TABLE bucket ADD COLUMN post_device BLOB CHECK (post_device IS NULL OR length(post_device) = 16);
-- A restorer asks for pieces by their tags, and the internet node learns all of them (step 6e, in
-- place): both answered from the index alone, since `tag` lies behind the piece in the row.
CREATE INDEX item_tag ON item (tag, bucket_id, item_id, expires_ms) WHERE tag IS NOT NULL;
-- The lower cap of what is carried for strangers after a full disk (M1a §2.9), in the bytes that the
-- router counts, and when it was set. NULL: the platform's cap.
ALTER TABLE totals ADD COLUMN low_cap INTEGER CHECK (low_cap IS NULL OR low_cap >= 0);
ALTER TABLE totals ADD COLUMN low_ms INTEGER;

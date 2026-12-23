-- Relay migration 2 (docs/spec/M5a-devices-mailboxes.md §7.7). Additive only.
-- item.tag: the tag an owner bucket's item was accepted for, to re-derive it and to answer IH_held
-- for a recovery tag only (V10); NULL for every item stored before this migration.
-- Bucket kind 5 = a recovery backup held for an owner (no CHECK on kind, so no rebuild).
ALTER TABLE item ADD COLUMN tag BLOB;
ALTER TABLE bucket ADD COLUMN ver INTEGER NOT NULL DEFAULT 1;
-- A recovery bucket holds one whole post (step 6e, in place): when it was made, and by which device.
-- Its week is its items' rank. NULL in every other bucket.
ALTER TABLE bucket ADD COLUMN post_ms INTEGER CHECK (post_ms IS NULL OR post_ms >= 0);
ALTER TABLE bucket ADD COLUMN post_device BLOB CHECK (post_device IS NULL OR length(post_device) = 16);

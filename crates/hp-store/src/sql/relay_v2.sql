-- Relay migration 2 (docs/spec/M5a-devices-mailboxes.md §7.7). Additive only.
-- item.tag: the tag an owner bucket's item was accepted for, to re-derive it and to answer IH_held
-- for a recovery tag only (V10); NULL for every item stored before this migration.
-- Bucket kind 5 = a recovery backup held for an owner (no CHECK on kind, so no rebuild).
ALTER TABLE item ADD COLUMN tag BLOB;
ALTER TABLE bucket ADD COLUMN ver INTEGER NOT NULL DEFAULT 1;

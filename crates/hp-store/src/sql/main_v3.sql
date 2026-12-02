-- M4 §6.3, the requester's re-send schedule (M4 spec §15.7): a sent request keeps its setup
-- message and the secret its fragment acks derive from, so it can be sent again, with more work
-- on a reusable link, when no fragment was acknowledged within REQUEST_RETRY_ESCALATE.
ALTER TABLE joining ADD COLUMN request_ms INTEGER NOT NULL DEFAULT 0;   -- last send of the request
ALTER TABLE joining ADD COLUMN work_level INTEGER NOT NULL DEFAULT 0;   -- its work level
ALTER TABLE joining ADD COLUMN setup BLOB;                               -- the setup message
ALTER TABLE joining ADD COLUMN setup_secret_sealed BLOB;                 -- sealed; the fragment acks

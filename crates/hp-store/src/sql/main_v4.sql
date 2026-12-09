-- Migration 4 (docs/spec/M4-net.md §15.21): first messages (HLD §5.3). Messages a joiner writes
-- while the join waits for the inviter's bundle are queued here, and sent in the new session right
-- after the contact request. Bodies under SQLCipher, as `message.body`.
CREATE TABLE join_queue (
  seq             INTEGER PRIMARY KEY,
  inviter_account BLOB NOT NULL CHECK (length(inviter_account) = 32),
  content_type    INTEGER NOT NULL,
  payload         BLOB NOT NULL,
  created_ms      INTEGER NOT NULL
);

-- Migration 6 (docs/spec/M4-net.md §4.1 tier 1, condition P3; §15.27 lever (d)): a contact
-- device's last known endpoints, dialed at start-up before any DHT step. P3: kept only here (the
-- encrypted main database), at most 3 per contact device and at most 24 h old (enforced where
-- they are written), and deleted with the contact (the cascade covers every deletion, a block
-- included). `addr` is an IPv4 (6 bytes) or IPv6 (18 bytes) address and port, big-endian;
-- `node_key` is the device's internet node key at that address.
CREATE TABLE contact_endpoint (
  account_id  BLOB NOT NULL REFERENCES contact(account_id) ON DELETE CASCADE,
  device_id   BLOB NOT NULL CHECK (length(device_id) = 16),
  node_key    BLOB NOT NULL CHECK (length(node_key) = 32),
  addr        BLOB NOT NULL CHECK (length(addr) IN (6, 18)),
  seen_ms     INTEGER NOT NULL,
  PRIMARY KEY (account_id, device_id, addr)
);

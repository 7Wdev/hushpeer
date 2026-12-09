-- Migration 5 (docs/spec/M4-net.md §3.1): the DHT node cache. Up to 64 nodes of the DHT routing
-- table, refreshed while online, used first at the next bootstrap. `addr` is an IPv4 address and
-- port (6 bytes, big-endian); these are public DHT nodes, never contacts.
CREATE TABLE net_nodes (
  addr     BLOB PRIMARY KEY CHECK (length(addr) = 6),
  seen_ms  INTEGER NOT NULL
);

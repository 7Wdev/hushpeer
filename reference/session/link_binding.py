"""M4 §15.15: the link binding value, computed from orch's statement of the rule (2026-12-23),
without reading M4 §15.15 on the newer branches.

Each end of an internet link derives a key per end from the link's secret:
    K_kind = derive_key("hushpeer/v1/route/link-binding", link_secret ‖ kind)   (32 B)
with kind one byte: 0 for the end that dialed, 1 for the end that accepted. A device's value is
    keyed_hash(K_kind, account_id (32) ‖ device_id (16))[..16]
Both are BLAKE3's (kat.py checks hash, derive_key and keyed_hash on official vectors).

Usage: python link_binding.py     prints the vector of orch's inputs and checks it.
"""

import sys

import prims

ROUTE_LINK_BINDING = "hushpeer/v1/route/link-binding"


def binding_key(link_secret, kind):
    assert len(link_secret) == 32 and kind in (0, 1)
    return prims.derive(ROUTE_LINK_BINDING, link_secret + bytes([kind]), 32)


def binding_value(link_secret, kind, account_id, device_id):
    assert len(account_id) == 32 and len(device_id) == 16
    return prims.keyed_hash(binding_key(link_secret, kind), account_id + device_id)[:16]


# orch's inputs; the expected values are this reference's own, computed before any comparison
LINK_SECRET = bytes(range(32))
ACCOUNT_ID = b"\xa1" * 32
DEVICE_ID = b"\xd1" * 16
EXPECTED = {
    0: "c1a14dcac9c7a1bc0097e0464694bef9",
    1: "c1e941c8c2db9e33dd72b39bd78bfdbc",
}


def main():
    bad = 0
    for kind in (0, 1):
        k = binding_key(LINK_SECRET, kind)
        v = binding_value(LINK_SECRET, kind, ACCOUNT_ID, DEVICE_ID)
        ok = v.hex() == EXPECTED[kind]
        bad += not ok
        print(f"kind {kind} ({'dialed' if kind == 0 else 'accepted'}): key {k.hex()}  value {v.hex()}  "
              f"{'ok' if ok else 'FAIL'}")
    # the two ends' values differ, and a value depends on every input
    v0 = binding_value(LINK_SECRET, 0, ACCOUNT_ID, DEVICE_ID)
    others = [binding_value(LINK_SECRET, 1, ACCOUNT_ID, DEVICE_ID),
              binding_value(bytes(32), 0, ACCOUNT_ID, DEVICE_ID),
              binding_value(LINK_SECRET, 0, b"\xa2" * 32, DEVICE_ID),
              binding_value(LINK_SECRET, 0, ACCOUNT_ID, b"\xd2" * 16)]
    sep = all(o != v0 for o in others)
    bad += not sep
    print(f"every input changes the value: {'ok' if sep else 'FAIL'}")
    print(f"{bad} failures")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())

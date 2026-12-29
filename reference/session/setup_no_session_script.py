"""Writes the inputs of a script for M1b §6.4 'A completed setup that gives no session' (Q-CB-12,
orch/review-fixes f003c013), for orch to take into m1-scripts/s8. Inputs only, no sums.

    python setup_no_session_script.py [--held-id] [out.hps]     default: ../s8-proposed/setup_gives_no_session.hps

--held-id adds the last section, a prekey whose secret is replaced under a held id (orch, 2026-12-26).

The devices and the request body are those of s8/types_and_tags (orch, gen.py).
"""

import os
import sys

A = "a1" * 32
B = "b2" * 32
C = "c3" * 32
HEAD = [
    "hushpeer-m1-script 1",
    "name setup_gives_no_session",
    "seed 809",
    "now 1764000000000",
    f"device A1 account {A} device_id {'11' * 16} dik_seed {'21' * 32} spk_id 1 spk_seed {'31' * 32}",
    f"device B1 account {B} device_id {'13' * 16} dik_seed {'23' * 32} spk_id 7 spk_seed {'33' * 32}",
    f"device C1 account {C} device_id {'15' * 16} dik_seed {'25' * 32} spk_id 9 spk_seed {'35' * 32}",
]
# M1a §6.6, 936 B: version 2, kind 1 (single-use), requester C1's account, no name, a reply_key
# that isn't zero, no access mac, no tokens
BODY = (bytes([2, 1]) + bytes.fromhex(C) + bytes(1 + 64) + bytes(range(1, 33)) + bytes(1 + 32 + 1 + 768 + 3))
assert len(BODY) == 936
SETUP = 19       # fragments of a contact setup (7 176 B)
REQUEST = 25     # of a contact request (9 326 B)


class Script:
    def __init__(self):
        self.lines = list(HEAD)
        self.t = 1764000000000
        self.refs = 0

    def note(self, text):
        self.lines.append("# " + text)

    def op(self, text, dt=1):
        self.t += dt
        self.lines.append(f"{self.t} {text}")

    def emits(self, n):
        first = self.refs
        self.refs += n
        return range(first, first + n)


HELD_ID = "--held-id" in sys.argv


def main():
    args = [a for a in sys.argv[1:] if a != "--held-id"]
    out = args[0] if args else os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "s8-proposed", "setup_gives_no_session.hps")
    s = Script()
    s.note("a setup whose prekey is gone: all its fragments become unseen, the last one included, and come in again")
    s.op("setup A1 B1")
    first = s.emits(SETUP)
    s.op(f"prekey B1 spk_id 8 spk_seed {'38' * 32}")
    s.op("prekey_delete B1 spk_id 7")
    for r in first:
        s.op(f"deliver {r} B1 via link 1")
    s.op("pending B1")
    for r in first:
        s.op(f"deliver {r} B1 via link 1")
    s.op("pending B1")
    s.note("a good one after it: its fragments stay seen")
    s.op("setup A1 B1")
    good = s.emits(SETUP)
    for r in good:
        s.op(f"deliver {r} B1 via link 1")
    for r in (good[0], good[-1]):
        s.op(f"deliver {r} B1 via link 1")
    s.op("pending B1")
    s.note("a made-up setup that doesn't decode: the same, twice")
    for _ in range(2):
        s.op("pieces B1 object 0123456789abcdef count 3 pieces 3 via link 2")
        s.op("pending B1")
    s.note("a contact request: B1 has the invite tag from here on")
    s.op(f"invite_setup C1 B1 psk {'5a' * 32} body {BODY.hex()}")
    req = s.emits(REQUEST)
    s.note("a made-up request that doesn't decode never gets as far as a setup: its fragments stay seen but the last")
    for _ in range(2):
        s.op(f"pieces B1 object fedcba9876543210 count {REQUEST} pieces {REQUEST} type 14 via link 3")
        s.op("pending B1")
    s.note("the setup inside a request whose prekey is gone: unseen, twice; then a good request")
    s.op(f"prekey B1 spk_id 10 spk_seed {'3a' * 32}")
    s.op("prekey_delete B1 spk_id 8")
    for _ in range(2):
        for r in req:
            s.op(f"deliver {r} B1 via link 4")
        s.op("pending B1")
    s.op(f"invite_setup C1 B1 psk {'5a' * 32} body {BODY.hex()}")
    req2 = s.emits(REQUEST)
    for r in req2:
        s.op(f"deliver {r} B1 via link 4")
    s.op(f"deliver {req2[-1]} B1 via link 4")
    s.op("pending B1")
    if HELD_ID:
        # second version (orch, 2026-12-26): `prekey` with an id that is already held replaces its
        # secret (§13.2), so the setup's identity block doesn't open
        s.note("a prekey whose secret was replaced under the same id: the identity block doesn't open; unseen, twice; then a good one")
        s.op("setup A1 B1")
        bad = s.emits(SETUP)
        s.op(f"prekey B1 spk_id 10 spk_seed {'3b' * 32}")
        for _ in range(2):
            for r in bad:
                s.op(f"deliver {r} B1 via link 5")
            s.op("pending B1")
        s.op(f"prekey B1 spk_id 11 spk_seed {'3c' * 32}")
        s.op("setup A1 B1")
        good = s.emits(SETUP)
        for r in good:
            s.op(f"deliver {r} B1 via link 5")
        s.op(f"deliver {good[-1]} B1 via link 5")
        s.op("pending B1")
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with open(out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(s.lines) + "\n")
    print(out, len(s.lines), "lines")


if __name__ == "__main__":
    main()

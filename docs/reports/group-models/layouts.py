"""The sizes in docs/spec/M5b-layouts.md, worked out from the fields, and a round trip of an operation's bytes.   python layouts.py
Not product code. No cryptography: keys, tags and signatures are only counted."""
KEY, SIG, TAG, REF, ANCHOR = 32 + 1952, 64 + 3309, 16, 65, 50               # Ed25519 + ML-DSA-65; AEAD tag; ObjectRef; one anchor
co = lambda parents, payload: 1 + 1 + 8 + 1 + 8 * parents + 2 + payload     # a content object (M1b 9.1)
PART = 8 + 1 + 1 + 8 + 4                                                    # seq, part, parts, state_tag, secret_id
anchors = lambda n: 1 + n * ANCHOR
checks = []
def is_(what, got, want): checks.append(got == want); print(f"{'ok  ' if got == want else 'BAD '}{what:66}{got:7}")
# --- 0x17 and the device message 0x06
big = 387 - TAG - 64 - 2 - PART; small = 265 - 1 - 1 - 8 - PART
is_("0x17: type, arc, hint, sealed", 1 + 4 + 8 + 387, 400)
is_("content bytes in one 0x17", big, 283); is_("  text with one parent", big - co(1, 0), 262)
is_("content bytes in one 0x06", small, 233); is_("  text with one parent", small - co(1, 0), 212)
is_("  in an answer to a gap request", small - 16, 217)
is_("the longest content in parts, 0x17 (8)", 8 * big, 2264); is_("the longest content in parts, 0x06 (8), cut at 217", 8 * (small - 16), 1736); is_("pieces of the largest object on a link", -(-98304 // 7197), 14)
# --- control objects: each in one part, also in a small group
ctl = {"OpNotice": 32 + REF + anchors(2), "SenderKey": 4 + 4 + 32 * 3 + 8, "Hello": 32 + 32 + 8 + 4 + 1, "Ask, 24 ids of 8 B": 2 + 24 * 8,
       "Ask, 6 ids of 32 B": 2 + 6 * 32, "Heads, 4 and 8": 8 + 8 + 1 + 1 + 4 * 32 + 1 + 8 * 8, "Secret": 32 + 32 + 32, "Welcome": 32 + REF + anchors(2), "MailboxGroupKey": 1 + 1 + 1 + 32 + 32}
for n, want in zip(ctl, (198, 112, 77, 194, 194, 211, 96, 198, 67)):
    is_(n, ctl[n], want); checks.append(co(0, ctl[n]) <= small)
is_("the largest of them fits a 0x06 (left over)", small - co(0, max(ctl.values())), 9)
# --- an operation
head = lambda p: 1 + 1 + 32 + 32 + 16 + 8 + 8 + 1 + 32 * p + 1 + 2
is_("an operation without parents and body", head(0) + KEY + SIG, 5459)
body = {"Create, name of 20 B": 16 + 1 + 1 + 4 + 21 + 2 + 1, "Add, one by hand": 1 + 104 + 1, "Add, 16": 1 + 16 * 104 + 1, "Add, one by a link": 1 + 104 + 1 + 12, "Remove, 2 devices": 32 + 1 + 8 + 1 + 2 * 16,
        "Leave, 2 devices": 9 + 2 * 16, "SetRole to member, 2 devices": 33 + 1 + 9 + 2 * 16, "SetRole to member with their keys": 33 + 1 + 96 + 9 + 2 * 16, "SetRole to admin, 2 devices": 33 + 1 + 96, "SetRole to admin, 8 devices": 33 + 1 + 384, "Mute, 2 devices": 32 + 8 + 8 + 1 + 2 * 16, "SetPolicy, 498 devices": 3 + 8 + 2 + 498 * 16, "TransferOwner, 2 devices": 40 + 1 + 96, "Accept": 32,
        "Devices, 2": 1 + 32 + REF + anchors(2) + 1 + 2 * 48 + 1, "RotateSecret": 64}
for n, want in zip(body, (46, 106, 1666, 118, 74, 41, 75, 171, 130, 418, 81, 7981, 137, 32, 297, 64)): is_("  body of " + n, body[n], want)
is_("a first Devices, with the join key's pair", head(1) + body["Devices, 2"] + 2 * (KEY + SIG), 11145)
is_("the largest: SetPolicy, 2 000 devices, 8 parents", head(8) + 3 + 8 + 2 + 2000 * 16 + KEY + SIG, 37728)
# --- the welcome
person = 32 + 1 + 1 + 8 + 32 + 1 + REF + anchors(2) + 1 + 2 * 48
is_("one member of 2 devices in the state object", person, 338); is_("250 of them", 250 * person, 84500)
is_("an operation in the log object (Add, one, one parent)", 2 + 32 + head(1) + 106, 274)
is_("one group in the backup", 32 + 32 + 32 + 65 + 8 + 1, 170)
is_("the door's notice, one fragment", 2 + 24 + 32 + 8 + REF + anchors(3) + TAG, 298)
# --- a round trip
import struct, os, random
def enc(o):
    b = struct.pack(">BB32s32s16sQQB", 2, 1, o["group"], o["account"], o["device"], o["mv"], o["at"], len(o["parents"])) + b"".join(o["parents"])
    return b + struct.pack(">BH", o["kind"], len(o["body"])) + o["body"] + o["key"] + o["sig"]
def dec(b):
    s, f, g, a, d, mv, at, n = struct.unpack_from(">BB32s32s16sQQB", b); p = 99
    if (s, f) != (2, 1) or n > 8: raise ValueError
    ps = [b[p + 32 * i:p + 32 * i + 32] for i in range(n)]; p += 32 * n
    if ps != sorted(set(ps)): raise ValueError
    k, ln = struct.unpack_from(">BH", b, p); p += 3
    if len(b) != p + ln + KEY + SIG: raise ValueError
    return dict(group=g, account=a, device=d, mv=mv, at=at, parents=ps, kind=k, body=b[p:p + ln], key=b[p + ln:p + ln + KEY], sig=b[p + ln + KEY:])
g = random.Random(1); ok = 0
for _ in range(2000):
    o = dict(group=os.urandom(32), account=os.urandom(32), device=os.urandom(16), mv=g.randrange(2**63), at=g.randrange(2**48), parents=sorted(os.urandom(32) for _ in range(g.randrange(9))), kind=g.randrange(1, 18), body=os.urandom(g.choice([0, 32, 33, 1666])), key=os.urandom(KEY), sig=os.urandom(SIG))
    b = enc(o); ok += dec(b) == o
    for bad in (b[:-1], b + b"\0"):
        try: dec(bad); ok -= 1
        except (ValueError, struct.error): pass
is_("operations that come back as they went, 2 000", ok, 2000)
print("all as the document says" if all(checks) else "NOT as the document says")

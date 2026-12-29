"""An admin with a changed app takes back everything it ever did: a Leave (or the revocation of an own device) that is dated back."""
from log_rules import *
def world():
    c = Op("O", 1, "create"); ops = [c]; h = c
    for who in ("A", "B", "M", "V"):
        h = Op("O", 1, "add", who, parents=[h]); ops.append(h)
    h = Op("O", 1, "role", "A", ADMIN, [h]); ops.append(h); old = h
    h = Op("A", 1, "remove", "V", parents=[h]); ops.append(h)                 # A throws V out
    h = Op("A", 1, "mute", "M", parents=[h]); ops.append(h)
    h = Op("A", 1, "add", "N", parents=[h]); ops.append(h)                    # and lets N in
    for i in range(20):                                                       # weeks go by, everybody has seen it
        w = ("O", "B", "N")[i % 3]
        o = Op(w, 1, "name", None, f"n{i}", [h]) if w == "O" else Op(w, 1, "seen", "x", None, [h], i); ops.append(o); h = o
    return ops, old, h
for rules in ("hld", "m5b"):
    ops, old, h = world(); before = state(ops, rules)[0]
    lv = Op("A", 1, "leave", parents=[old]); rv = Op("A", 2, "revoke", "A", 1, [old])
    a, b = state(ops + [lv], rules)[0], state(ops + [rv], rules)[0]
    print(rules, "before        ", show(before), "muted", sorted(before.mute))
    print(rules, "Leave, old    ", show(a), "muted", sorted(a.mute))
    print(rules, "own device rev", show(b), "muted", sorted(b.mute))
    # the honest case: the phone is lost, and the device that revokes it hadn't been on for the last weeks
    print(rules, "V, whom A had removed, is a member again:", "V" in a.role, "/", "V" in b.role)
# the owner's transfer of old, dated back, to void the own demotion or removal of an admin
c = Op("O", 1, "create"); ops = [c]; h = c
for who in ("A", "M", "N", "P"): h = Op("O", 1, "add", who, parents=[h]); ops.append(h)
h = Op("O", 1, "role", "A", ADMIN, [h]); ops.append(h); old = h
h = Op("O", 1, "remove", "A", parents=[h]); ops.append(h)
for i, w in enumerate("MNP"): h = Op(w, 1, "seen", "x", None, [h], i); ops.append(h)
t = Op("O", 1, "transfer", "M", parents=[old])
s = state(ops + [t], "m5b")[0]; print("owner's transfer dated back (no Seen, no Accept in the model):", show(s))

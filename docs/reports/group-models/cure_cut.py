from log_cure import *
def base():
    c = Op("O", 1, "create"); ops = [c]; h = c
    for who in ("A", "B", "M", "N"): h = Op("O", 1, "add", who, parents=[h]); ops.append(h)
    h = Op("O", 1, "role", "A", ADMIN, [h]); ops.append(h); return ops, h
for name in ("leave", "revoke"):
    ops, h = base(); real = Op("A", 1, "remove", "N", parents=[h])
    end = Op("A", 1, "leave", parents=[real]) if name == "leave" else Op("A", 2, "revoke", "A", 1, [real])
    late = Op("A", 1, "remove", "M", parents=[h], salt=1); cut = Op("O", 1, "cut", "A", parents=[end])
    z = Op("A", 1, "add", "Z", parents=[h], salt=2); y = Op("A", 1, "role", "Z", ADMIN, [z]); x = Op("Z", 1, "remove", "B", parents=[y])
    a = state(ops + [real, end, late, z, y, x], "m5b")[0]; b = state(ops + [real, end, late, z, y, x, cut], "m5b")[0]
    print(f"{name:7} late Remove(M) and a hidden helper: {show(a)}  | after the owner's cut: {show(b)}")

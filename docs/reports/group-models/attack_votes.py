from log_rules import *
c = Op("O", 1, "create"); ops = [c]; h = c
people = ["A", "B", "M", "N", "P", "Q", "R"]
for who in people: h = Op("O", 1, "add", who, parents=[h]); ops.append(h)
h = Op("O", 1, "role", "A", ADMIN, [h]); ops.append(h)
t1 = Op("O", 1, "transfer", "M", parents=[h]); ops += [t1] + [Op(w, 1, "seen", t1.h, parents=[t1]) for w in people if w != "M"]
print("the group was given to M, all others have seen it:", show(state(ops, "m5b")[0]))
fake = []; g = h
for i in range(8): g = Op("O", 1, "add", f"Z{i}", parents=[g]); fake.append(g)          # dated back to when O was the owner
t2 = Op("O", 1, "transfer", "Z0", parents=[g]); fake += [t2] + [Op(f"Z{i}", 1, "seen", t2.h, parents=[t2]) for i in range(1, 8)]
print("O adds 8 made-up members, dated back, and gives it to one of them:", show(state(ops + fake, "m5b")[0]))

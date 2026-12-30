"""Runs the M5a §4.4 lost-op repair vectors and writes ../vectors/m5a-sync.kat.

Usage: python sync_vectors.py [--heard-ahead]    (deterministic; nothing here is random, §4.4)

Version 3 (M5c-layouts a65adaa8 §4 and §7, orch 2026-12-30): SYNC_VERSION 3 in every header, and
the digest has M5c's kinds 23 to 27, 29 and 31 as well: 24 kinds. With --heard-ahead, kind 28 too
(25 kinds), should HeardAhead stay. The scenarios of parts 5 and 6 use kinds 1 to 20 only: the
store rules of M5c's kinds are not in sync_sm.

Parts:
  1. key_hash for every hashed kind, under a fixed root_seed;
  2. entries and digests: every kind's empty digest, a digest over sample entries, a SyncDigest;
  3. SyncList encodings: a short list, a kind 7 list, an empty list, a two-page list;
  4. compare: every row of §4.4's table, the kind 7 order, a key_hash collision (crafted entries,
     Q-S7), and the 256 cut;
  5. scenarios between own devices, each run in both arrival orders, ending in matching digests.

Format: M0 §9.2 KAT records (`name = hex`, `text:` for text, `int:` for numbers). SyncDigest and
SyncList messages are given in full as SyncOp bytes (above 4096 B as SHA3-256 and length). Ops of
kinds 1-20 are given by kind, key and id (Q-S6).
"""

import os
import sys

if "--heard-ahead" in sys.argv:
    os.environ["HP_HEARD_AHEAD"] = "1"

import prims
import sync_wire as W
from sync_repair import compare, entry_greater
from sync_sm import Device, block_key, key_op_id

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.normpath(os.path.join(HERE, "..", "vectors", "m5a-sync.kat"))
T0 = 1_766_000_000_000
BIG = 4096
HOUR, DAY = W.SYNC_DIGEST_GAP_MS, W.SYNC_DIGEST_EVERY_MS


def pat(tag, n):
    return bytes((tag * 37 + i * 11 + 1) % 256 for i in range(n))


ROOT_SEED = pat(1, 32)
ACCT = pat(2, 32)                                  # the own account_id
DEV = {n: bytes([0xA0 + i]) + pat(10 + i, 15) for i, n in enumerate("ABCD")}
X, Y = pat(3, 32), pat(4, 32)                      # contacts' account_ids


class Kat:
    def __init__(self):
        self.recs = []

    def add(self, comment, **kv):
        lines = [f"# {comment}"] if comment else []
        for k, v in kv.items():
            if isinstance(v, (bytes, bytearray)):
                lines.append(f"{k} = {bytes(v).hex()}")
            elif isinstance(v, int):
                lines.append(f"{k} = int:{v}")
            else:
                lines.append(f"{k} = text:{v}")
        self.recs.append("\n".join(lines))

    def bytes_rec(self, comment, name, b, **kv):
        if len(b) > BIG:
            self.add((comment or "message") + " (as SHA3-256)", **kv, **{name + "_len": len(b), name + "_sha3": prims.sha3_256(b)})
        else:
            self.add(comment, **kv, **{name: b})


# ---- 1-3: bytes ---------------------------------------------------------------------------------

def sample_keys():
    return {1: (X,), 2: (X, DEV["C"]), 3: (X,), 4: (X,), 5: (X, 5, DEV["A"]), 6: (X, 5, DEV["A"]), 7: (ACCT,), 8: (pat(5, 8),),
            9: (pat(5, 8),), 10: (pat(5, 8), 7), 11: (pat(5, 8),), 13: (2,), 14: (pat(6, 16),), 15: (3,),
            16: (Y,), 17: (Y,), 18: (DEV["B"],),
            # M5c's kinds (M5c-layouts §4)
            23: (X, T0, 1, pat(8, 4) + bytes(28)), 24: (X, DEV["C"]), 25: (X,), 26: (0x40000123,),
            27: (bytes(32), T0), 28: (5, 9, DEV["B"], DEV["A"]), 29: (), 31: (Y, pat(9, 8), 1)}


def part_bytes(kat):
    kat.add("===== part 1: key_hash (§4.4)", part="key_hash")
    shk = W.sync_hash_key(ROOT_SEED)
    kat.add("root_seed and sync_hash_key = derive_key(hushpeer/v1/sync/key-hash, root_seed)",
            root_seed=ROOT_SEED, sync_hash_key=shk)
    for kind, fields in sample_keys().items():
        if kind not in W.KEY_LEN:
            continue
        k = W.key_bytes(kind, *fields)
        kat.add(None, kind=kind, key=k, key_hash=W.key_hash(shk, kind, k))
    kat.add("one key, two kinds: unrelated hashes", kind_a=1, kind_b=3,
            key_hash_a=W.key_hash(shk, 1, X), key_hash_b=W.key_hash(shk, 3, X))

    kat.add("===== part 2: digests", part="digest")
    for kind in W.DIGEST_KINDS:
        kat.add(None, kind=kind, empty_digest=W.digest(kind, []))
    ents = W.sort_entries(3, [W.entry(W.key_hash(shk, 3, k), c, DEV[d]) for k, c, d in
                              ((X, 5, "A"), (Y, 9, "B"), (pat(7, 32), 2, "A"), (X, 5, "A"))])
    kat.add("kind 3, three entries (one exact repeat removed), sorted", kind=3, entries=b"".join(ents),
            digest=W.digest(3, ents))
    ds = {k: W.digest(k, ents if k == 3 else []) for k in W.DIGEST_KINDS}
    body = W.encode_digest_body(ds)
    kat.add(f"SyncDigest body ({len(body)} B, {len(W.DIGEST_KINDS)} kinds) and SyncOp (kind 21, counter 41, device A)", body=body,
            op=W.encode_op(W.K_DIGEST, 41, DEV["A"], body))

    kat.add("===== part 3: SyncList encodings", part="list")
    p = W.encode_list_pages(3, ents)
    kat.add("kind 3, one page (3 entries, padded to 64)", page=p[0], op=W.encode_op(W.K_LIST, 41, DEV["A"], p[0]))
    e7 = W.entry_aks(W.key_hash(shk, 7, ACCT), 3, 5, DEV["B"])
    p7 = W.encode_list_pages(7, [e7])
    kat.add("kind 7, one entry (40 B), 75 B as a SyncOp", page=p7[0], op=W.encode_op(W.K_LIST, 41, DEV["A"], p7[0]))
    pe = W.encode_list_pages(18, [])
    kat.add("kind 18, empty: page 0 of 1, n 0, padded to 64 entries", page=pe[0], op=W.encode_op(W.K_LIST, 41, DEV["A"], pe[0]))
    big = W.sort_entries(14, [W.entry(W.key_hash(shk, 14, pat(100 + i % 200, 15) + bytes([i // 200])), 1 + i, DEV["A"])
                              for i in range(1985)])
    pb = W.encode_list_pages(14, big)
    for i, b in enumerate(pb):
        kat.bytes_rec(f"kind 14, 1985 entries, page {i} of {len(pb)}", "op", W.encode_op(W.K_LIST, 41, DEV["A"], b),
                      kind=14, page=i, pages=len(pb), n=be2(b))
    kat.add("the 1985 entries, joined", entries_sha3=prims.sha3_256(b"".join(big)), digest=W.digest(14, big))


def be2(b):
    return int.from_bytes(b[3:5], "big")


# ---- 4: compare ---------------------------------------------------------------------------------

def part_compare(kat):
    kat.add("===== part 4: compare (§4.4 table), from the comparing device's side", part="compare")
    shk = W.sync_hash_key(ROOT_SEED)
    man = {DEV["A"], DEV["B"]}
    h = lambda k, kind=3: W.key_hash(shk, kind, k)                                       # noqa: E731
    e = lambda k, c, d, kind=3: W.entry(h(k, kind), c, DEV[d])                             # noqa: E731
    a7 = lambda mv, av, d: W.entry_aks(h(ACCT, 7), mv, av, DEV[d])                          # noqa: E731
    hc = bytes(8)                                          # a crafted shared key hash (collision, Q-S7)
    ec = lambda c, d, tail=b"": W.entry(hc, c, DEV[d])                                    # noqa: E731
    cases = [
        ("one entry each, own greater", 3, [e(X, 5, "A")], [e(X, 4, "B")]),
        ("one entry each, peer greater", 3, [e(X, 5, "A")], [e(X, 5, "B")]),
        ("one entry each, the same", 3, [e(X, 5, "A")], [e(X, 5, "A")]),
        ("only own", 3, [e(X, 5, "A")], []),
        ("only the peer's", 3, [], [e(X, 5, "A")]),
        ("an op of a revoked maker counts like any other (kind 3)", 3, [e(X, 9, "C")], [e(X, 5, "A")]),
        ("kind 7: greater pair wins", 7, [a7(3, 6, "A")], [a7(3, 5, "B")]),
        ("kind 7: manifest_version first", 7, [a7(3, 1, "A")], [a7(2, 9, "B")]),
        ("kind 7: equal pairs, two current makers: each counts its own greater", 7, [a7(3, 5, "A")], [a7(3, 5, "B")]),
        ("kind 7: equal pairs, one maker: neither", 7, [a7(3, 5, "A")], [a7(3, 5, "A")]),
        ("kind 7: own maker not current loses to any pair", 7, [a7(9, 9, "C")], [a7(1, 1, "B")]),
        ("kind 7: peer maker not current never wins", 7, [a7(1, 1, "A")], [a7(9, 9, "D")]),
        ("kind 7: both makers gone: neither", 7, [a7(1, 1, "C")], [a7(9, 9, "D")]),
        ("collision: two own entries, peer holds one of them", 3, [ec(4, "A"), ec(7, "B")], [ec(4, "A")]),
        ("collision: two own entries, peer holds a newer third", 3, [ec(4, "A"), ec(7, "B")], [ec(9, "A")]),
        ("collision: one own entry, peer holds two (one the same)", 3, [ec(4, "A")], [ec(4, "A"), ec(7, "B")]),
        ("collision: both hold the same two", 3, [ec(4, "A"), ec(7, "B")], [ec(4, "A"), ec(7, "B")]),
    ]
    for title, kind, own, peer in cases:
        own, peer = sorted(own), sorted(peer)
        rs, more, newer = compare(kind, own, peer, man)
        kat.add(title, kind=kind, manifest=b"".join(sorted(man)), own=b"".join(own), peer=b"".join(peer),
                resend=b"".join(rs), more=int(more), peer_newer=int(newer))
    own = sorted(W.entry(h(pat(200 + i, 32)), 1 + i, DEV["A"]) for i in range(300))
    rs, more, newer = compare(3, own, [], man)
    kat.add("300 own entries the peer lacks: the lowest 256 by bytes, more = 1", kind=3,
            own_sha3=prims.sha3_256(b"".join(own)), resend_sha3=prims.sha3_256(b"".join(rs)),
            resend_count=len(rs), more=int(more), peer_newer=int(newer))
    assert len(rs) == 256 and more
    # entry_greater spot checks
    assert entry_greater(7, a7(3, 5, "A"), a7(3, 5, "B"), man) and entry_greater(7, a7(3, 5, "B"), a7(3, 5, "A"), man)


# ---- 5: scenarios -------------------------------------------------------------------------------

class Net:
    def __init__(self, devices):
        self.d = {x.dev: x for x in devices}
        self.queue, self.log = [], []
        self.now = T0
        self.drop = None         # (frm, to, item) -> True loses an op on its way; None loses nothing

    def name(self, dev):
        return self.d[dev].name if dev in self.d else dev.hex()[:8]

    def push(self, frm, outs):
        for to, item in outs:
            self.queue.append((frm.dev, to, item))

    def run(self):
        while self.queue:
            frm, to, item = self.queue.pop(0)
            if self.drop is not None and item[0] == "op" and self.drop(frm, to, item):
                self.log.append((self.now, frm, to, ("lost",) + item[1:]))
                continue
            self.log.append((self.now, frm, to, item))
            if to in self.d:
                self.push(self.d[to], self.d[to].recv(frm, item, self.now))

    def op(self, x, kind, key, val, deliver_to=(), lose_to=()):
        """x makes an op; it leaves for every own other device (pending rows cleared): delivered to
        deliver_to, lost to lose_to."""
        op = x.make(kind, key, val, self.now)
        for d in x.pending:
            x.pending[d].discard((kind, op[2]))         # op[2]: the stored key (56 B for kinds 5, 6)
        for n in deliver_to:
            self.queue.append((x.dev, DEV[n], op))
        for n in lose_to:
            self.log.append((self.now, x.dev, DEV[n], ("lost",) + op[1:]))
        self.run()
        return op

    def link(self, a, b, order):
        """A link comes up between a and b; both send pending ops and a digest, in `order`."""
        first, second = (a, b) if order == 0 else (b, a)
        self.push(first, first.link_up(second.dev, self.now))
        self.push(second, second.link_up(first.dev, self.now))
        self.run()

    def advance(self, ms):
        self.now += ms
        for x in self.d.values():
            self.push(x, x.tick(self.now))
        self.run()


def converged(devs):
    ds = [x.digests() for x in devs]
    return all(d == ds[0] for d in ds)


def write_scenario(kat, name, order, title, net, devs, extra=None):
    kat.add(f"===== scenario {name}, order {order}: {title}", scenario=name, order=order)
    for i, (t, frm, to, item) in enumerate(net.log):
        kv = dict(step=i, t_ms=t - T0, frm=net.name(frm), to=net.name(to))
        if item[0] == "bytes":
            kat.bytes_rec(None, "message", item[1], **kv)
        else:
            tag, kind, key, counter, dev, val = item
            kat.add("an op lost on its way" if tag == "lost" else None, **kv, op_kind=kind, op_key=key,
                    op_counter=counter, op_device=dev, lost=int(tag == "lost"))
    for x in devs:
        for t, what in x.events:
            kat.add(None, party=x.name, t_ms=t - T0, event=what)
        for k, d in x.digests().items():
            kat.add(None, party=x.name, final_kind=k, final_digest=d)
        kat.add(None, party=x.name, final_clock=x.clock)
    for k, v in (extra or {}).items():
        kat.add(None, **{k: v})


def devices(names, manifest=None, revoked=()):
    man = [DEV[n] for n in (manifest or names)]
    return [Device(n, DEV[n], ACCT, ROOT_SEED, man, [DEV[r] for r in revoked]) for n in names]


def run_both(kat, name, title, build):
    finals = []
    for order in (0, 1):
        net, devs, extra = build(order)
        assert converged(devs), (name, order)
        finals.append([x.digests() for x in devs])
        write_scenario(kat, name, order, title, net, devs, extra)
        print(f"{name} order {order}: converged, {len(net.log)} messages")
    assert finals[0] == finals[1], name


def sc_lost_update(order):
    a, b = devices("AB")
    net = Net([a, b])
    net.op(a, 1, X, "contact X", deliver_to="B")
    net.op(a, 3, X, "nickname 1", lose_to="B")
    net.op(b, 18, DEV["B"], "label phone", lose_to="A")
    net.link(a, b, order)
    assert b.lww[(3, X)]["val"] == "nickname 1" and a.lww[(18, DEV["B"])]["val"] == "label phone"
    return net, [a, b], None


def sc_unblock_after_revoke(order):
    a, b, d = devices("ABD")
    net = Net([a, b, d])
    blk = key_op_id(net.op(d, 5, X, "block (D)", deliver_to="A", lose_to="B")[2])
    net.op(a, 6, X, blk, lose_to="BD")
    for x in (a, b):                                     # D is revoked
        x.revoke(DEV["D"])
    net.link(a, b, order)
    assert not b.blocked(X) and not a.blocked(X)
    # control: an op over D's own session is dropped, since D is not in the manifest
    net.queue.append((DEV["D"], DEV["B"], ("op", 5, block_key(X, (99, DEV["D"])), 99, DEV["D"], "late block (D)")))
    net.run()
    assert not b.blocked(X)
    return net, [a, b], {"x_blocked_on_B": int(b.blocked(X))}


def sc_block_newer_than_unblock(order):
    """block 5, unblock 6 naming 5, another device blocks 7; B lost 5 and 6 (order 0) or 7 (order 1)."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    lose5 = "B" if order == 0 else ""
    blk = key_op_id(net.op(a, 5, X, "block (A)", deliver_to="C" + ("" if lose5 else "B"), lose_to=lose5)[2])
    net.op(a, 6, X, blk, deliver_to="C" + ("" if lose5 else "B"), lose_to=lose5)
    net.op(c, 5, X, "block (C)", deliver_to="A" + ("B" if lose5 else ""), lose_to="" if lose5 else "B")
    net.link(a, b, 0)
    assert a.blocked(X) and b.blocked(X) and c.blocked(X)
    return net, [a, b, c][:2], {"x_blocked_on_B": int(b.blocked(X))}


def sc_aks_tie(order):
    a, b = devices("AB")
    net = Net([a, b])
    net.op(a, 1, X, "contact X", deliver_to="B")      # both clocks at 1
    sa, sb = pat(50, 318), pat(51, 318)
    net.op(a, 7, ACCT, (3, 5, sa), lose_to="B")
    net.op(b, 7, ACCT, (3, 5, sb), lose_to="A")
    net.link(a, b, order)
    win = sa if prims.blake3(sa) < prims.blake3(sb) else sb
    assert a.lww[(7, ACCT)]["val"][2] == win and b.lww[(7, ACCT)]["val"][2] == win
    return net, [a, b], {"set_a": sa, "set_b": sb, "winner_blake3": prims.blake3(win)}


def sc_off_91_days(order):
    a, b = devices("AB")
    net = Net([a, b])
    net.op(a, 1, X, "contact X", deliver_to="B")
    net.op(a, 3, X, "nickname", deliver_to="B")
    net.op(a, 4, X, "removed", lose_to="B")          # B is off; the removal never reaches it
    net.advance(91 * DAY)                            # A shrinks the removal to sync_gone
    assert a.gone and (4, X) not in a.lww
    net.push(b, b.trigger(net.now, "offline"))       # B was off past BUNDLE_MAX_LIFETIME
    net.link(a, b, order)
    assert (1, X) not in b.lww and (4, X) in b.lww
    return net, [a, b], None


def sc_quiet(order):
    """A holds a sync_gone row B never saw: the lists cannot fix it; the round stops; a daily trigger
    sends it once again; a local change on B ends the stop."""
    a, b = devices("AB")
    net = Net([a, b])
    net.op(a, 1, X, "contact X", lose_to="B")
    net.op(a, 4, X, "removed", lose_to="B")
    net.op(a, 18, DEV["A"], "label", deliver_to="B")
    net.advance(91 * DAY)
    net.link(a, b, order)
    for x in (a, b):
        x.link_down({a: b, b: a}[x].dev)
    net.advance(HOUR)
    net.link(a, b, order)                            # the same pair of digests: no list
    net.advance(DAY)
    for x in (a, b):
        net.push(x, x.trigger(net.now, "daily"))    # the stop is cleared: one list exchange again
    net.run()
    net.advance(HOUR)
    for x in (a, b):
        x.link_down({a: b, b: a}[x].dev)
    net.link(a, b, order)                            # quiet again
    net.op(b, 4, Y, "removed (B)", lose_to="A")      # a local change in kind 4: the stop ends
    net.advance(HOUR)
    for x in (a, b):
        x.link_down({a: b, b: a}[x].dev)
    net.link(a, b, order)
    # kind 4 never matches (A's sync_gone row cannot be rebuilt); every other kind does
    da, db = a.digests(), b.digests()
    assert da[4] != db[4] and all(da[k] == db[k] for k in W.DIGEST_KINDS if k != 4)
    return net, [a, b], None


def sc_paging_and_cut(order):
    a, b = devices("AB")
    net = Net([a, b])
    for i in range(2100):
        net.op(a, 14, pat(300 + i % 250, 15) + bytes([i // 250]), f"timer {i}", lose_to="B")
    net.link(a, b, order)
    rounds = 0
    while not converged([a, b]) and rounds < 20:
        net.advance(HOUR)
        rounds += 1
    assert sum(1 for k in b.lww if k[0] == 14) == 2100
    return net, [a, b], {"rounds_after_the_first": rounds}


def converged_except(devs, kind):
    ds = [x.digests() for x in devs]
    return all(all(d[k] == ds[0][k] for k in W.DIGEST_KINDS if k != kind) for d in ds)


def sc_aks_tie_one_side(order):
    """Ruling on Q-S11: the link is up and quiet; both devices then make sets with equal pairs, each
    lost to the other; a day later only one side's daily trigger starts a round. Order 0: A starts;
    order 1: B starts. One of the two starters holds the losing set; both orders converge."""
    a, b = devices("AB")
    net = Net([a, b])
    net.op(a, 1, X, "contact X", deliver_to="B")
    net.link(a, b, 0)                                 # digests match: nothing to repair
    net.advance(2 * HOUR)
    sa, sb = pat(50, 318), pat(51, 318)
    net.op(a, 7, ACCT, (3, 5, sa), lose_to="B")
    net.op(b, 7, ACCT, (3, 5, sb), lose_to="A")
    net.advance(DAY)
    starter = a if order == 0 else b
    net.push(starter, starter.trigger(net.now, "daily"))
    net.run()
    win = sa if prims.blake3(sa) < prims.blake3(sb) else sb
    assert a.lww[(7, ACCT)]["val"][2] == win and b.lww[(7, ACCT)]["val"][2] == win
    return net, [a, b], {"starter": starter.name, "starter_set_wins": int(starter.lww[(7, ACCT)]["val"][2] ==
                         (sa if starter is a else sb))}


def sc_orphan_update(order):
    """The stand-in's smallest case: an update (3, hi) against a removal (3, lo) of the same contact,
    made apart, where the update's device id is the higher. Here B (0xA1...) updates and A (0xA0...)
    removes. Without the orphan rule the kind 3 row stays on B with no contact behind it."""
    a, b = devices("AB")
    assert b.dev > a.dev
    net = Net([a, b])
    net.op(a, 1, X, "contact X", deliver_to="B")          # counter 1
    net.op(a, 18, DEV["A"], "label", deliver_to="B")      # counter 2
    net.op(b, 3, X, "nickname (B)", lose_to="A")          # (3, B)
    net.op(a, 4, X, "removed (A)", lose_to="B")           # (3, A)
    net.link(a, b, order)
    for x in (a, b):
        assert not any(k[0] in (1, 2, 3) and k[1][:32] == X for k in x.lww), x.name
    return net, [a, b], {"update_id": "(3, B)", "removal_id": "(3, A)"}


def part_block_orders(kat):
    """The stand-in's BlockState case, in all 24 arrival orders on a device that receives the four
    ops: blocks 5 (A) and 7 (C); C undoes 7 (op 9); A, which never saw 7, undoes 5 (op 10). Q-S17
    (orch, 2026-12-17, replacing the morning's ruling): each Unblock cancels the Block it names, so
    both Blocks are undone and X ends unblocked in every order."""
    import itertools
    kat.add("===== part 6: block state, all 24 arrival orders (Q-S17, orch 2026-12-17)", part="block_orders")
    b5, b7 = block_key(X, (5, DEV["A"])), block_key(X, (7, DEV["C"]))
    ops = [("op", 5, b5, 5, DEV["A"], "block"), ("op", 5, b7, 7, DEV["C"], "block"),
           ("op", 6, b7, 9, DEV["C"], (7, DEV["C"])), ("op", 6, b5, 10, DEV["A"], (5, DEV["A"]))]
    for i, (_, kind, key, c, d, val) in enumerate(ops):
        kat.add(None, op=i, op_kind=kind, op_key=key, op_counter=c, op_device=d,
                **({"names_counter": val[0], "names_device": val[1]} if kind == 6 else {}))
    results = set()
    for perm in itertools.permutations(range(4)):
        (b,) = devices("B", manifest="ABC")
        for i in perm:
            b.recv(ops[i][4], ops[i], T0)
        results.add(b.blocked(X))
        kat.add(None, arrival="".join(str(i) for i in perm), x_blocked=int(b.blocked(X)))
    assert results == {False}


def sc_pending_unblock_target(order):
    """§4.4 'An Unblock row stores the id it names', on the sync_pending path: A blocks X and unblocks
    it (naming A's Block); before the Unblock leaves for C, B blocks X again. A's pending Unblock is
    rebuilt with the stored target, A's Block, never B's newer Block, so C does not unblock X.
    Order 0: C has B's Block before A's link to C comes up. Order 1: B's Block is lost to C; on the
    link from A, the pending Unblock arrives first (C's newest Block is still A's, so for a moment X is
    unblocked on C), then A's digest round re-sends B's Block with B's id, and X is blocked again.
    Q-S17: C's only Block then is A's, which the Unblock names; B's Block is a row of its own."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    net.op(a, 1, X, "contact X", deliver_to="BC")
    blk_a = key_op_id(net.op(a, 5, X, "block (A)", deliver_to="BC")[2])
    unb = a.make(6, X, blk_a, net.now)                 # waits in A's sync_pending for C
    for d in (DEV["B"],):
        a.pending[d].discard((6, unb[2]))
    net.queue.append((a.dev, DEV["B"], unb))
    net.run()
    net.op(b, 5, X, "block (B)", deliver_to="A" + ("C" if order == 0 else ""), lose_to="" if order == 0 else "C")
    assert (6, unb[2]) in a.pending[DEV["C"]] and [key_op_id(k)[1] for k in a.live_blocks(X)] == [DEV["B"]]
    net.link(a, c, 0)                                  # A's pending Unblock leaves for C, rebuilt
    sent = [it for (_, frm, to, it) in net.log if it[0] == "op" and it[1] == 6 and frm == a.dev and to == c.dev]
    assert sent and sent[-1][5] == blk_a, "the rebuilt Unblock names the stored target"
    if order == 1:
        resent = [it for (_, frm, to, it) in net.log if it[0] == "op" and it[1] == 5 and frm == a.dev
                  and to == c.dev and it[4] == DEV["B"]]
        assert resent, "A re-sends B's Block to C in the same round"
    assert a.blocked(X) and b.blocked(X) and c.blocked(X)
    for x, y in ((a, b), (a, c), (b, c)):
        x.link_down(y.dev)
        y.link_down(x.dev)
    net.advance(HOUR)
    net.link(a, b, 0)
    net.link(a, c, 0)
    net.link(b, c, 0)
    return net, [a, b, c], {"x_blocked_on_C": int(c.blocked(X)), "unblock_names_counter": blk_a[0],
                            "unblock_names_device": blk_a[1]}


def sc_aks_revoked_maker(order):
    """Ruling on Q-6d-3: an AksUpdate whose maker the current own manifest lists as revoked is
    refused, even when no kind 7 row is stored. D made a set with the higher pair before it was
    revoked; B, which holds no kind 7 row, gets D's op and A's op over A's session. Order 0: D's
    arrives first and is refused, leaving B with no row; then A's is taken. Order 1: A's arrives
    first and is taken; D's is then refused."""
    a, b, d = devices("ABD")
    net = Net([a, b, d])
    op_d = d.set_aks(9, 9, pat(60, 318), net.now)       # made by D before its revocation
    for x in (a, b):
        x.revoke(DEV["D"])
    net.op(a, 7, ACCT, (3, 5, pat(61, 318)), lose_to="B")
    r = a.lww[(7, ACCT)]
    op_a = ("op", 7, ACCT, r["id"][0], r["id"][1], r["val"])
    assert (7, ACCT) not in b.lww
    first, second = (op_d, op_a) if order == 0 else (op_a, op_d)
    net.queue.append((a.dev, b.dev, first))
    net.run()
    after_first = b.lww.get((7, ACCT))
    if order == 0:
        assert after_first is None, "a revoked maker's set is refused with no row stored"
    else:
        assert after_first["id"] == r["id"]
    net.queue.append((a.dev, b.dev, second))
    net.run()
    assert b.lww[(7, ACCT)]["id"] == r["id"] and b.lww[(7, ACCT)]["val"] == r["val"]
    assert a.lww[(7, ACCT)]["id"] == r["id"]
    net.link(a, b, 0)
    return net, [a, b], {"b_row_after_first": 0 if after_first is None else 1,
                         "b_set_maker": "A", "revoked_pair": "(9, 9)", "current_pair": "(3, 5)"}


def sc_older_block_survives(order):
    """Q-S17, the Cloud helper's case: B (device 1) blocks Y and unblocks it, naming its own Block,
    while A (device 0) blocks Y with a smaller id. A's Block is named by no Unblock, so Y ends blocked
    on every device. Order 0: C has B's Block and Unblock first, and A's Block comes by repair.
    Order 1: C has A's Block first, and B's pair comes by repair."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    blk_a = key_op_id(net.op(a, 5, Y, "block (A)", deliver_to="C" if order == 1 else "",
                             lose_to="B" + ("" if order == 1 else "C"))[2])
    blk_b = key_op_id(net.op(b, 5, Y, "block (B)", deliver_to="C" if order == 0 else "",
                             lose_to="A" + ("" if order == 0 else "C"))[2])
    assert blk_a < blk_b, "A's Block has the smaller (counter, device_id)"
    net.op(b, 6, Y, blk_b, deliver_to="C" if order == 0 else "", lose_to="A" + ("" if order == 0 else "C"))
    assert c.blocked(Y) == (order == 1) and not b.blocked(Y)
    net.link(a, b, 0)
    net.link(a, c, 0)
    net.link(b, c, 0)
    assert a.blocked(Y) and b.blocked(Y) and c.blocked(Y)
    assert all([key_op_id(k) for k in x.live_blocks(Y)] == [blk_a] for x in (a, b, c))
    return net, [a, b, c], {"y_blocked_everywhere": 1, "live_block_counter": blk_a[0], "live_block_device": blk_a[1]}


def sc_unblock_waits_for_match(order):
    """Q-S19 (the stand-in's revision, orch 2026-12-17): A blocks X (B and C get it) and unblocks it;
    the Unblock is lost to both. Storing it put a mark for B and for C on A's row. 91 days later the
    pair is past SYNC_TOMBSTONE but keeps both marks, so it stays whole; repair rebuilds and
    re-sends the Unblock, and X is unblocked everywhere. A digest from each whose kind 6 equals A's
    clears that peer's mark; with no mark left, A's pair moves to sync_gone.
    Order 0: A meets B first; order 1: A meets C first."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    blk = key_op_id(net.op(a, 5, X, "block (A)", deliver_to="BC")[2])
    unb = net.op(a, 6, X, blk, lose_to="BC")
    net.advance(91 * DAY)
    assert (6, unb[2]) in a.lww and (5, unb[2]) in a.lww, "past 90 days, kept whole: marks left"
    assert a.lww[(6, unb[2])]["marks"] == {DEV["B"], DEV["C"]}
    assert b.blocked(X) and c.blocked(X) and not a.blocked(X)
    first, second = (b, c) if order == 0 else (c, b)
    net.link(a, first, 0)
    net.link(a, second, 0)
    assert not a.blocked(X) and not b.blocked(X) and not c.blocked(X)
    assert a.lww[(6, unb[2])]["marks"] == {DEV["B"], DEV["C"]}, "the digests before the repair did not match kind 6"
    for x in (b, c):
        a.link_down(x.dev)
        x.link_down(a.dev)
    net.advance(2 * HOUR)
    net.link(a, first, 0)
    assert a.lww[(6, unb[2])]["marks"] == {second.dev}, "one peer's mark cleared; the other's left"
    net.link(a, second, 0)
    net.advance(HOUR)
    assert (6, unb[2]) not in a.lww and (5, unb[2]) not in a.lww, "both matched: A's pair shrinks"
    assert (6, unb[2]) in b.lww and (6, unb[2]) in c.lww, "B and C keep theirs for 90 days from their own copy"
    return net, [a, b, c], {"x_blocked_anywhere": int(any(x.blocked(X) for x in (a, b, c))),
                            "a_pair_in_sync_gone": 1}


def sc_late_block_after_shrink(order):
    """Q-S20 as changed (the Cloud helper's choice, orch 2026-12-17): B blocks X, delivered to A and
    lost to C; A unblocks it, delivered to B and C. On the links to C every re-sent Block is lost too,
    so C holds only the Unblock, while every kind 6 digest matches and clears the marks. 91 days later
    A and B move their pairs to sync_gone and C its lone Unblock: kind 5 differs (C has no gone kind 5
    row), though X is unblocked everywhere. Then a held copy of B's Block reaches C. C drops it, stores
    it as a gone kind 5 row, and sends the Unblock back; the kind 5 digests now agree.
    Order 0: the held copy comes from B; order 1: from A."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    held = net.op(b, 5, X, "block (B)", deliver_to="A", lose_to="C")
    net.op(a, 6, X, key_op_id(held[2]), deliver_to="BC")
    net.drop = lambda frm, to, it: to == c.dev and it[1] == 5
    net.link(a, c, 0)
    net.link(b, c, 0)
    net.drop = None
    net.link(a, b, 0)
    assert not any(x.lww[(6, held[2])]["marks"] for x in (a, b, c)), "every kind 6 digest matched"
    assert (5, held[2]) not in c.lww, "C never got the Block"
    for x, y in ((a, b), (a, c), (b, c)):
        x.link_down(y.dev)
        y.link_down(x.dev)
    net.advance(91 * DAY)
    assert not a.lww and not b.lww and not c.lww
    assert sorted(g[0] for g in a.gone) == sorted(g[0] for g in b.gone) == [5, 6]
    assert [g[0] for g in c.gone] == [6] and c.digests()[5] != a.digests()[5]
    src = b if order == 0 else a
    net.queue.append((src.dev, c.dev, held))            # the held copy, delivered late
    net.run()
    assert sorted(g[0] for g in c.gone) == [5, 6] and c.digests()[5] == a.digests()[5]
    assert not any(x.blocked(X) for x in (a, b, c))
    return net, [a, b, c], {"held_copy_from": src.name, "c_gone_kind_5": 1}


# ---- 7: M5c's storage rules (M5c-layouts §4, a65adaa8, without HeardAhead; orch 2026-12-30) --------
Z = pat(10, 32)                                    # a third account
V2 = pat(11, 32)                                   # an account that blocked us
PERSONAL = pat(12, 8)                              # the invite tag of V's personal link


def came(acct, t, way, number=5):
    by = W.u32(number) + bytes(28) if way in (1, 2) else (X if acct != X else Y)
    return W.key_bytes(23, acct, t, way, by)


def net_unblock(net, x, acct, deliver_to=(), lose_to=()):
    for op in x.unblock(acct, net.now):
        for d in x.pending:
            x.pending[d].discard((6, op[2]))
        for n in deliver_to:
            net.queue.append((x.dev, DEV[n], op))
        for n in lose_to:
            net.log.append((net.now, x.dev, DEV[n], ("lost",) + op[1:]))
    net.run()


def has(devs, kind, key):
    return [(kind, key) in x.lww for x in devs]


def sc_m5c_came_outlives(order):
    """X comes by a given key on A; A removes X (lost to C); B lets X in again by a one-time link (no
    Came) and blocks it; A unblocks. The Came stays on all three throughout: a removal neither guards
    nor deletes it, and it outlives the end of the block. Order 0: B meets C first; order 1: A meets C."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    net.op(a, 1, X, "contact X", deliver_to="BC")
    k = came(X, net.now, 1)
    net.op(a, 23, k, ("came", 1), deliver_to="BC")
    net.op(a, 4, X, "removed", deliver_to="B", lose_to="C")
    assert has([a, b, c], 23, k) == [True] * 3, "the removal leaves the Came"
    net.link(b, c, 0) if order == 0 else net.link(a, c, 0)
    assert (4, X) in c.lww and has([a, b, c], 23, k) == [True] * 3
    net.advance(HOUR)
    net.op(b, 1, X, "contact X again", deliver_to="AC")
    net.op(b, 5, X, "block (B)", deliver_to="AC")
    assert all(x.blocked(X) for x in (a, b, c)) and has([a, b, c], 23, k) == [True] * 3
    net_unblock(net, a, X, deliver_to="BC")
    assert not any(x.blocked(X) for x in (a, b, c)) and has([a, b, c], 23, k) == [True] * 3
    return net, [a, b, c], {"came_rows": sum(has([a, b, c], 23, k))}


def sc_m5c_came_kept_by_key(order):
    """V's personal link stands. X comes by its given key and is removed (lost to C until repair).
    91 days later the removal is in sync_gone on all: only the key keeps the Came now, and it stays.
    When V gives the link up (InviteRevoked), the Came goes, with no sync_gone row. Order 0: A meets
    C first; order 1: B meets C first."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    net.op(a, 8, PERSONAL, ("personal", 1), deliver_to="BC")
    net.op(a, 1, X, "contact X", deliver_to="BC")
    k = came(X, net.now, 1)
    net.op(a, 23, k, ("came", 1), deliver_to="BC")
    net.op(a, 4, X, "removed", deliver_to="B", lose_to="C")
    net.link(a, c, 0) if order == 0 else net.link(b, c, 0)
    for x in (a, b, c):
        for y in (a, b, c):
            if x is not y:
                x.link_down(y.dev)
    net.advance(91 * DAY)
    assert all((4, X) not in x.lww for x in (a, b, c)), "the removal is in sync_gone on all"
    assert has([a, b, c], 23, k) == [True] * 3 and all(x._lives(23, k) == "key" for x in (a, b, c))
    net.op(a, 11, PERSONAL, "given up", deliver_to="BC")
    assert has([a, b, c], 23, k) == [False] * 3, "no personal link: nothing keeps it"
    return net, [a, b, c], {"came_rows": 0}


def sc_m5c_came_before_contact(order):
    """A lets X in; the ContactAdded is lost to C, the Came reaches it: C drops it and keeps no row.
    Repair sends kind 1 before kind 23, so C has both after one round. Order 0: B meets C first;
    order 1: A meets C first."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    net.op(a, 1, X, "contact X", deliver_to="B", lose_to="C")
    k = came(X, net.now, 4)
    net.op(a, 23, k, ("came", 4), deliver_to="BC")
    assert has([a, b, c], 23, k) == [True, True, False], "C: nothing keeps X, no row"
    net.link(b, c, 0) if order == 0 else net.link(a, c, 0)
    assert has([a, b, c], 23, k) == [True] * 3 and (1, X) in c.lww
    return net, [a, b, c], None


def sc_m5c_blocked_by_end(order):
    """V2 blocked us and ended it: A hears the end (state 2), which reaches B and is lost to C. C,
    away, then hears the notice late and writes "it stands" (state 1) with a higher id, lost to both.
    When C meets A (order 0) or B (order 1), its "stands" is dropped against the end, and the end
    deletes C's own: only the end is left anywhere."""
    a, b, c = devices("ABC")
    net = Net([a, b, c])
    sid = pat(13, 8)
    end, stands = V2 + sid + W.u8(2), V2 + sid + W.u8(1)
    net.op(a, 31, end, None, deliver_to="B", lose_to="C")
    net.advance(HOUR)
    net.op(c, 31, stands, None, lose_to="AB")
    assert (31, stands) in c.lww
    net.link(c, a, 0) if order == 0 else net.link(c, b, 0)
    for x in (a, b, c):
        for y in (a, b, c):
            if x is not y:
                x.link_down(y.dev)
    net.advance(2 * HOUR)
    net.link(a, b, 0)
    net.link(b, c, 0)
    net.link(a, c, 0)
    assert has([a, b, c], 31, stands) == [False] * 3 and has([a, b, c], 31, end) == [True] * 3
    return net, [a, b, c], None


def sc_m5c_answered_with_removal(order):
    """B answers X (lost to A); A removes X with a higher id, which reaches B and deletes B's Answered
    as it does kinds 2 and 3. No Answered row is left when they meet, in either order."""
    a, b = devices("AB")
    net = Net([a, b])
    net.op(a, 1, X, "contact X", deliver_to="B")
    net.op(b, 25, X, None, lose_to="A")
    net.op(a, 4, X, "removed", deliver_to="B")
    assert has([a, b], 25, X) == [False, False]
    net.link(a, b, order)
    assert has([a, b], 25, X) == [False, False] and (4, X) in a.lww and (4, X) in b.lww
    return net, [a, b], None


def sc_m5c_came_cut(order):
    """CAME_KEPT_MAX cut to 2 for the vector. V's personal link stands; X, Y and Z come by a key, one
    after another, and are removed. After 91 days only the key keeps their Cames: the two newest by
    at_ms stay (Y's and Z's). Order 1: Z's Came is lost to C, which keeps X's and Y's until repair
    brings Z's Came, and then C drops X's."""
    a, b, c = devices("ABC")
    for x in (a, b, c):
        x.came_kept_max = 2
    net = Net([a, b, c])
    net.op(a, 8, PERSONAL, ("personal", 1), deliver_to="BC")
    ks = {}
    for acct in (X, Y, Z):
        lost = "C" if (order == 1 and acct == Z) else ""
        net.op(a, 1, acct, "contact", deliver_to="BC")
        ks[acct] = came(acct, net.now, 1 if acct != Y else 2, number=7)
        net.op(a, 23, ks[acct], ("came",), deliver_to="B" if lost else "BC", lose_to=lost)
        net.op(a, 4, acct, "removed", deliver_to="BC")
        net.advance(HOUR)
    net.advance(91 * DAY)
    if order == 1:
        assert has([c], 23, ks[X]) == [True] and has([c], 23, ks[Z]) == [False]
    net.link(a, b, 0)
    net.link(b, c, 0)
    net.link(a, c, 0)
    for acct, want in ((X, False), (Y, True), (Z, True)):
        assert has([a, b, c], 23, ks[acct]) == [want] * 3, (acct.hex()[:4], has([a, b, c], 23, ks[acct]))
    return net, [a, b, c], {"came_kept_max": 2}


def sc_m5c_door_list(order):
    """A and B change the door list at once (DoorList, key one zero byte): the higher id wins on all.
    Also LinkShared and DoorOpened as rows of their own."""
    a, b = devices("AB")
    net = Net([a, b])
    net.op(a, 29, bytes(1), "list of A", lose_to="B")
    net.op(b, 29, bytes(1), "list of B", lose_to="A")
    net.op(a, 26, W.u32(0x123), "shared by WhatsApp", lose_to="B")
    net.op(b, 27, bytes(32) + W.u64(T0), None, lose_to="A")
    net.link(a, b, order)
    assert a.lww[(29, bytes(1))]["val"] == b.lww[(29, bytes(1))]["val"] == "list of B"
    assert (26, W.u32(0x123)) in b.lww and (27, bytes(32) + W.u64(T0)) in a.lww
    return net, [a, b], None


def part_m5c(kat):
    kat.add("===== part 7: M5c's storage rules (M5c-layouts s.4 at a65adaa8, without HeardAhead)", part="m5c")
    run_both(kat, "m5c_came_outlives", "a Came outlives a removal and the end of a block", sc_m5c_came_outlives)
    run_both(kat, "m5c_came_kept_by_key", "after the removal is in sync_gone the key keeps the Came while the "
             "personal link stands, and it goes when the link is given up", sc_m5c_came_kept_by_key)
    run_both(kat, "m5c_came_before_contact", "a Came before its ContactAdded leaves no row; repair brings both",
             sc_m5c_came_before_contact)
    run_both(kat, "m5c_blocked_by_end", "BlockedBy: the end (state 2) guards and deletes a late 'it stands'",
             sc_m5c_blocked_by_end)
    run_both(kat, "m5c_answered_with_removal", "Answered goes with kinds 1 to 3 under a removal",
             sc_m5c_answered_with_removal)
    run_both(kat, "m5c_came_cut", "CAME_KEPT_MAX (2 here): the newest by at_ms, then key, of the Cames that only "
             "their key keeps", sc_m5c_came_cut)
    run_both(kat, "m5c_door_list", "DoorList, LinkShared, DoorOpened: the newest id wins", sc_m5c_door_list)


def main():
    kat = Kat()
    part_bytes(kat)
    part_compare(kat)
    part_block_orders(kat)
    run_both(kat, "lost_update", "a lost ContactUpdate and a lost DeviceLabel are re-sent with their ids",
             sc_lost_update)
    run_both(kat, "unblock_after_revoke", "D blocks X, A unblocks naming D's block, D is revoked; B lost both; "
             "A re-sends D's Block (D in the revoked list) and the Unblock: X unblocked; a late op over D's own "
             "session is dropped", sc_unblock_after_revoke)
    run_both(kat, "block_newer_than_unblock", "block 5 (A), unblock 6 naming 5, block 7 (C); order 0: B lost 5 "
             "and 6; order 1: B lost 7; X stays blocked", sc_block_newer_than_unblock)
    run_both(kat, "aks_tie", "A and B make sets with equal (manifest_version, aks_version); each re-sends its "
             "set once; both keep the lower BLAKE3", sc_aks_tie)
    run_both(kat, "pending_unblock_target", "A blocks X and unblocks it; before the Unblock leaves for C, B "
             "blocks X again; A's pending Unblock is rebuilt naming A's Block (the stored target), so X ends "
             "blocked on every device; order 0: C has B's Block first; order 1: B's Block is lost to C and A's "
             "round re-sends it right after the pending Unblock", sc_pending_unblock_target)
    run_both(kat, "orphan_update", "an update (3, B) against a removal (3, A) of contact X, B's device id the "
             "higher: the removal deletes the kind 3 row whatever its id, since no kind 1 row is left",
             sc_orphan_update)
    run_both(kat, "aks_tie_one_side", "equal kind 7 pairs while the link is up; a day later only one side "
             "starts a round (order 0: A, order 1: B); each side that sees kind 7 differ re-sends its set "
             "once; both keep the lower BLAKE3", sc_aks_tie_one_side)
    run_both(kat, "off_91_days", "B off 91 days misses ContactRemoved, which A shrank to sync_gone; B re-sends "
             "ContactAdded; A sends back the removal under its stored id", sc_off_91_days)
    quiet = []
    for order in (0, 1):
        net, devs, _ = sc_quiet(order)
        write_scenario(kat, "quiet_after_no_change", order, "kind 4 cannot be repaired (sync_gone without a "
                       "key); after one exchange that changes nothing the lists stop; the daily trigger and a "
                       "local change start them again", net, devs)
        quiet.append([x.digests() for x in devs])
        print(f"quiet_after_no_change order {order}: {len(net.log)} messages")
    assert quiet[0] == quiet[1]
    run_both(kat, "paging_and_cut", "2100 lost ConversationSetting ops: a two-page list, 256 re-sent per round, "
             "a digest at the end of each hour", sc_paging_and_cut)
    run_both(kat, "aks_revoked_maker", "D's AksUpdate (pair (9, 9)), made before D was revoked, and A's (pair "
             "(3, 5)) reach B, which holds no kind 7 row; order 0: D's first, refused, no row; order 1: A's "
             "first; in both B keeps A's set (ruling on Q-6d-3)", sc_aks_revoked_maker)
    run_both(kat, "older_block_survives", "B blocks Y and unblocks it, naming its own Block; A blocks Y "
             "with a smaller id; Y ends blocked on A, B and C (Q-S17); order 0: C has B's pair first; "
             "order 1: C has A's Block first", sc_older_block_survives)
    run_both(kat, "unblock_waits_for_match", "A's Unblock is lost to B and C; 91 days later A's pair stays "
             "whole until each of B and C has matched A's kind 6 digest, so repair re-sends it and X is "
             "unblocked everywhere (Q-S19); order 0: A meets B first; order 1: C first",
             sc_unblock_waits_for_match)
    run_both(kat, "late_block_after_shrink", "B's Block never reaches C before every pair shrinks; a held "
             "copy then reaches C, which stores it as a gone kind 5 row and sends the Unblock back, so the "
             "kind 5 digests agree (Q-S20 as changed); order 0: the copy comes from B; order 1: from A",
             sc_late_block_after_shrink)
    part_m5c(kat)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("# M5a §4.4 lost-op repair vectors (reference/session/sync_vectors.py)\n\n")
        f.write("\n\n".join(kat.recs) + "\n")
    print(f"{len(kat.recs)} records -> {OUT}")


if __name__ == "__main__":
    main()

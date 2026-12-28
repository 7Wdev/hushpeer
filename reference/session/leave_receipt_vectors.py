"""Vectors for the receipts to a device that leaves its account (M5a §3.4 "The receipt", "Seven
receipts", §7.4 `DELIVERED`; the cover of M1b §6.7; docs of origin/orch/train-3 beae223), with the
reference's readings Q-LR-1 to Q-LR-9 as orch ruled them (6: slot 4 random; 9: t_d = commit + d × 24 h, j in ms).

    python leave_receipt_vectors.py [inputs_path [results_path]]
        defaults: ../vectors/m5a-leave-receipt-inputs.kat,
                  ../transcripts/m5a-leave-receipt/m5a-leave-receipt-results.kat
        (and the results as `<case> <name>=<value>` lines in the .txt beside it)

A1 (N) stays and A2 (E) leaves; both are devices of one account. The inputs hold an M1 script,
which a harness (M1b §13) runs first, so that N and E have an established session. Then, at the
commit time, N seals the seven receipts as the next seven ratchet messages in its session in use
with E, in day order, and builds each one's bundle without postage. E takes the cover off each one
with its device tag of that day and opens it in its session. Two cases: the session is the one N
started, or the one E started.
"""

import os
import sys

import cover_vectors as cv
import harness
import prims
import ratchet
from prims import u8, u16, u32, u64

TEST_DRBG = "hushpeer/v1/test/drbg"
LEAVE_RECEIPT_DAYS = (0, 1, 2, 4, 8, 16, 29)      # M5a §7.5
DAY_MS = 86_400_000
LIFETIME_MS = 259_200_000                         # BUNDLE_MAX_LIFETIME, 72 h
JITTER_MAX_MS = 21_600_000                        # MBOX_EXPIRY_JITTER, 6 h
BUNDLE_HOPS_INITIAL = 32
SPRAY_COPIES = 8
CLASS_MSG_P2 = (2 << 5) | 0                       # priority 2, kind msg (M0 §6.2)
MANIFEST_LEN = 2027 + 3224 + 1 + 16 + 3373        # 1 device and 1 revoked (M0 §6.5): 8 641 B

ACCOUNT = "a1" * 32
HEADER = """hushpeer-m1-script 1
name leave_receipt_{n}
seed {seed}
now 1766923200000
device A1 account {acc} device_id 11111111111111111111111111111111 dik_seed 2121212121212121212121212121212121212121212121212121212121212121 spk_id 1 spk_seed 3131313131313131313131313131313131313131313131313131313131313131
device A2 account {acc} device_id 12121212121212121212121212121212 dik_seed 2222222222222222222222222222222222222222222222222222222222222222 spk_id 1 spk_seed 3232323232323232323232323232323232323232323232323232323232323232
"""
T0 = 1766923200000            # 12:00 UTC of epoch 20 450, so the start of a day and commit + d × 24 h differ


def script(n, seed, starter, other):
    """`starter` sets the session up, `other` opens it and answers once in the own conversation,
    `starter` opens the answer."""
    return (HEADER.format(n=n, seed=seed, acc=ACCOUNT) + f"{T0 + 1} setup {starter} {other}\n"
            + "".join(f"{T0 + 2 + i} deliver {i} {other}\n" for i in range(19))
            + f"{T0 + 30} send {other} {ACCOUNT} text 6869\n{T0 + 31} deliver 19 {starter}\n")


CASES = [("n_started", 911, "A1", "A2", "the session is the one N (A1) started; E (A2) answered"),
         ("e_started", 912, "A2", "A1", "the session is the one E (A2) started; N (A1) answered")]
COMMIT_MS = T0 + 60_000       # the commit at N that takes the leave


def pattern(name, L):
    return prims.derive(TEST_DRBG, b"m5a-leave-receipt|" + name.encode(), L)


def device_tag(tag_key, device_id, epoch):
    """M0 §2.9: BLAKE3_keyed(tag_key, "dev" ‖ device_id ‖ u64(epoch))[0..8]."""
    return prims.keyed_hash(tag_key, b"dev" + device_id + u64(epoch), 32)[:8]


def receipt_content(manifest, sent_ms):
    """Q-LR-1, Q-LR-2: DELIVERED, count 1, id = BLAKE3(manifest)[0..8], no parents."""
    payload = u8(1) + prims.blake3(manifest)[:8]
    return u8(0x01) + u8(0x06) + u64(sent_ms) + u8(0) + u16(len(payload)) + payload


def bundle_without_postage(expiry_min, tags, payload):
    """M0 §6.2 (Q-LR-8): the postage nonce is zero until it is minted; bundle_id doesn't cover it."""
    assert len(tags) == 40 and len(payload) == 408
    head = u8(0x01) + u8(CLASS_MSG_P2) + u8(BUNDLE_HOPS_INITIAL) + u8(SPRAY_COPIES) + u32(expiry_min)
    bid = prims.blake3(head[0:2] + head[4:8] + tags + payload)[:16]
    b = head + bid + bytes(8) + tags + payload
    assert len(b) == 480
    return bid, b


def expiry_inputs(commit_ms):
    """Q-LR-9 as ruled: t_d = commit + d × 24 h, j in ms from 0 to 6 h both included,
    expiry = floor((t_d + 72 h − j) / 60 000); the epoch is floor(t_d / 24 h) = e0 + d (Q-LR-5)."""
    out = []
    for d in LEAVE_RECEIPT_DAYS:
        t_d = commit_ms + d * DAY_MS
        j = int.from_bytes(pattern(f"jitter|{d}", 8), "big") % (JITTER_MAX_MS + 1)
        assert t_d // DAY_MS == commit_ms // DAY_MS + d
        out.append((d, t_d // DAY_MS, t_d, j, (t_d + LIFETIME_MS - j) // 60_000))
    return out


def numbered(prefix, recs):
    count, seen, out = {}, {}, []
    for k, _ in recs:
        count[k] = count.get(k, 0) + 1
    for k, v in recs:
        seen[k] = seen.get(k, 0) + 1
        out.append((f"{prefix}{k}" + (f"_{seen[k]}" if count[k] > 1 else ""), v.hex()))
    return out


def build_case(name, seed, starter, other, comment):
    text = script(name, seed, starter, other)
    h = harness.Harness(text=text)
    h.run()
    N, E = h.devices["A1"], h.devices["A2"]
    sN = h.active_session(N, (E.account, E.device_id))
    sE = h.active_session(E, (N.account, N.device_id))
    assert sN.status == "established" and sE.status == "established"
    assert sN.mine == (starter == "A1")
    h.now = COMMIT_MS
    tag_key = pattern("tag_key|" + name, 32)
    manifest = pattern("manifest|" + name, MANIFEST_LEN)
    c = receipt_content(manifest, COMMIT_MS)
    dm = u8(0x01) + u8(0x01) + N.account + c                                   # Q-LR-3
    exp = expiry_inputs(COMMIT_MS)
    spares = {d: pattern(f"spare|{name}|{d}", 32) for d in LEAVE_RECEIPT_DAYS}   # slots 1..4 (Q-LR-6)

    inputs = [("case", "text:" + name), ("op", "text:leave_receipts"), ("stays", "text:A1"), ("leaves", "text:A2"),
              ("session_started_by", "text:" + starter), ("commit_ms", COMMIT_MS), ("tag_key", tag_key.hex()),
              ("manifest", manifest.hex())]
    inputs += [(f"script_{i:02d}", "text:" + line) for i, line in enumerate(text.rstrip("\n").split("\n"))]
    for d, e, t_d, j, x in exp:
        inputs += [(f"day{d}_spare_tags", spares[d].hex()), (f"day{d}_release_ms", t_d), (f"day{d}_drawn_ms", j),
                   (f"day{d}_expiry_min", x)]

    results = [("case", "text:" + name), ("receipt_id", prims.blake3(manifest)[:8].hex()), ("content", c.hex()),
               ("dm", dm.hex()), ("session_id", sN.session_id.hex())]
    sealed = []
    for d, e, t_d, j, x in exp:                                                  # Q-LR-4: day order
        n = ratchet.pieces_for(sN.st, len(dm))
        assert n is not None
        recs = []
        env = ratchet.encrypt(sN.st, dm, n, N.rng, h.now, recs)
        mk = dict(recs)["mk"]
        sealed.append((d, e, x, n, env, recs, mk))
    for d, e, x, n, env, recs, mk in sealed:
        tag = device_tag(tag_key, E.device_id, e)                                # Q-LR-5
        tags = tag + spares[d]                                                   # Q-LR-6: slot 4 random too
        K, s, payload = cv.cover(1, tag_key, E.device_id, e, tags, env)          # Q-LR-7
        bid, bundle = bundle_without_postage(x, tags, payload)
        p = f"day{d}_"
        results += [(p + "epoch", e), (p + "pieces", n)] + numbered(p + "send_", recs)
        results += [(p + "envelope", env.hex()), (p + "tag", tag.hex()), (p + "tags", tags.hex()),
                    (p + "k_s", K[:32].hex()), (p + "k_e", K[32:].hex()), (p + "s", s.hex()),
                    (p + "payload", payload.hex()), (p + "bundle_id", bid.hex()), (p + "bundle", bundle.hex())]
        # E: the cover off with its tag of that day, then its session (in day order)
        got = cv.uncover(1, tag_key, E.device_id, e, bundle[32:72], bundle[72:])
        assert got == env
        opened = ratchet.open_header(sE.st, got)
        assert opened is not None
        kind, hk, H = opened
        new_st, plain, rrecs = ratchet.decrypt(sE.st, kind, hk, H, got, E.rng, h.now)
        assert plain == dm
        sE.st = new_st
        results += numbered(p + "recv_", rrecs)
    assert len({r[4] for r in sealed}) == 7                                      # no bytes go twice
    return (comment, inputs), (comment, results)


HEAD = """# M5a §3.4, the receipts for a device that leaves its account (docs of origin/orch/train-3 beae223; the
# reference's readings Q-LR-1..9 as orch ruled them). Generated by reference/session/leave_receipt_vectors.py; the results
# are in a file of their own, made by each side apart.
#
# A1 (N) stays, A2 (E) leaves, one account. A harness (M1b §13) runs the script `script_00` .. first.
# Then, at `commit_ms`, N seals the seven receipts as the next seven ratchet messages in its session in
# use with E (M1b §5.7), in the order of LEAVE_RECEIPT_DAYS (0, 1, 2, 4, 8, 16, 29); only the ratchet
# draws from N's generator. Each is then built as a bundle without postage; E takes each cover off and
# opens it in its session, in day order.
#   id = BLAKE3(manifest)[0..8]; content = 01 ‖ 06 ‖ u64 commit_ms ‖ 00 ‖ u16 9 ‖ 01 ‖ id;
#   dm = 01 (Inline) ‖ 01 (self_sync) ‖ account_id (the own conversation) ‖ content;
#   epoch e_d = commit_ms / 86 400 000 + d; slot 0 = E's device tag of e_d under tag_key (M0 §2.9);
#   slots 1..4 = day<d>_spare_tags (nobody acknowledges a receipt, so slot 4 is random too);
#   cover kind 1, tag_key, ctx E's device_id, epoch e_d (M1b §6.7);
#   bundle = 01 ‖ 40 ‖ 20 ‖ 08 ‖ u32 day<d>_expiry_min ‖ bundle_id ‖ 8 zero bytes (no postage) ‖ tags ‖ payload,
#   bundle_id = BLAKE3(b[0..2] ‖ b[4..8] ‖ b[32..480])[0..16].
#   day<d>_release_ms = t_d = commit_ms + d × 86 400 000, so e_d = floor(t_d / 86 400 000);
#   day<d>_expiry_min (an input) was made as floor((t_d + 259 200 000 − day<d>_drawn_ms) / 60 000),
#   with day<d>_drawn_ms in 0..=21 600 000.
#   Results: receipt_id, content, dm, session_id; then for each day: epoch, pieces, send_<KEY> (N's
#   checkpoints, M1b §13.3), envelope, tag, tags, k_s, k_e, s, payload,
#   bundle_id, bundle, recv_<KEY> (E's); a KEY name that comes twice is numbered _1, _2.
"""


def write(path, head, items):
    os.makedirs(os.path.dirname(path) or ".", exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(head)
        for comment, kv in items:
            f.write("\n")
            if comment:
                f.write(f"# {comment}\n")
            for k, v in kv:
                f.write(f"{k} = {v}\n")


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ip = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "vectors", "m5a-leave-receipt-inputs.kat")
    rp = sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "..", "transcripts", "m5a-leave-receipt",
                                                            "m5a-leave-receipt-results.kat")
    ins, res = [], []
    for case in CASES:
        i_, r_ = build_case(*case)
        ins.append(i_)
        res.append(r_)
    write(ip, HEAD, ins)
    write(rp, "# results of the Python reference for m5a-leave-receipt-inputs.kat\n", res)
    lines = [f"{kv[0][1].removeprefix('text:')} {k}={str(v).removeprefix('text:')}" for _, kv in res for k, v in kv[1:]]
    with open(os.path.splitext(rp)[0] + ".txt", "w", encoding="utf-8", newline="\n") as f:
        f.write("".join(l + "\n" for l in lines))
    print(len(lines), "lines;", ip, rp)


if __name__ == "__main__":
    main()

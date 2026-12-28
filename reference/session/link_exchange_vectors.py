"""Vectors for the exchange that proves every link (M4 §15.15, addendum "the exchange"; docs of
claude/m5a-bind-exchange 6edb8bd), with the reference's readings Q-LB-1 to Q-LB-5.

    python link_exchange_vectors.py [inputs_path [results_path]]
        defaults: ../vectors/m4-link-exchange-inputs.kat, ../transcripts/m4-link-exchange/m4-link-exchange-results.kat
        (and the results as `<case> <name>=<value>` lines in the .txt beside it)

The session is the M1 harness's (M1b §13): the inputs hold an M1 script, which a harness runs
first. Then the dialer A1 makes its offer and the acceptor B1 its answer, each as the next ratchet
message in its session in use with the other, and each side opens the other's. Two cases: the
session is the one the dialer started, or the one the acceptor started (orch, 2026-12-28).
"""

import os
import sys

import harness
import link_binding as lb
import prims
import ratchet
from prims import u8, u16, u64

HEADER = """hushpeer-m1-script 1
name link_exchange_{n}
seed {seed}
now 1766880000000
device A1 account a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1 device_id 11111111111111111111111111111111 dik_seed 2121212121212121212121212121212121212121212121212121212121212121 spk_id 1 spk_seed 3131313131313131313131313131313131313131313131313131313131313131
device B1 account b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2 device_id 13131313131313131313131313131313 dik_seed 2323232323232323232323232323232323232323232323232323232323232323 spk_id 7 spk_seed 3333333333333333333333333333333333333333333333333333333333333333
"""


def script(n, seed, starter, other):
    """`starter` sets the session up, `other` opens it and answers once, `starter` opens the answer."""
    acc = {"A1": "a1" * 32, "B1": "b2" * 32}
    return (HEADER.format(n=n, seed=seed) + f"1766880000001 setup {starter} {other}\n"
            + "".join(f"{1766880000002 + i} deliver {i} {other}\n" for i in range(19))
            + f"1766880000030 send {other} {acc[starter]} text 6869\n1766880000031 deliver 19 {starter}\n")


CASES = [("dialer_started", 901, "A1", "B1", "A1 dials B1, and the session is the one A1 started"),
         ("acceptor_started", 902, "B1", "A1", "A1 dials B1, and the session is the one B1 started")]


FRAME_CAP = 1003         # an M frame (M0 §6.1); the exchange goes as M frames only (orch, Q-LB-1)


def content_binding(kind, value):
    """M1b §9.1, §9.2 type 0x14; in a Flow frame sent_ms 0 and no parents (M4 §15.15)."""
    payload = u8(kind) + value
    return u8(0x01) + u8(0x14) + u64(0) + u8(0) + u16(len(payload)) + payload


def flow_frame(env):
    """Q-LB-1: ver 01 ‖ type 04 (flow data) ‖ flags 00 ‖ len = 400 ‖ the envelope ‖ zeros to cap."""
    return u8(0x01) + u8(0x04) + u8(0x00) + u16(len(env)) + env.ljust(FRAME_CAP, b"\0")


def numbered(prefix, recs):
    """KEY records under their names; a name that comes twice (rk_ec: both halves of a DH step) is numbered."""
    count = {}
    for k, _ in recs:
        count[k] = count.get(k, 0) + 1
    seen, out = {}, []
    for k, v in recs:
        seen[k] = seen.get(k, 0) + 1
        out.append((f"{prefix}{k}" + (f"_{seen[k]}" if count[k] > 1 else ""), v.hex()))
    return out


def seal_and_open(h, frm, to, dm):
    """frm's next ratchet message to `to` in its session in use; `to` opens it in its session."""
    s = h.active_session(frm, (to.account, to.device_id))
    n = ratchet.pieces_for(s.st, len(dm))
    recs = []
    env = ratchet.encrypt(s.st, dm, n, frm.rng, h.now, recs)
    r = h.active_session(to, (frm.account, frm.device_id))
    opened = ratchet.open_header(r.st, env)
    assert opened is not None
    kind, hk, H = opened
    new_st, got, rrecs = ratchet.decrypt(r.st, kind, hk, H, env, to.rng, h.now)
    assert got == dm
    r.st = new_st
    return s, n, env, recs, rrecs


def build_case(name, seed, starter, other, comment):
    text = script(name, seed, starter, other)
    h = harness.Harness(text=text)
    h.run()
    A, B = h.devices["A1"], h.devices["B1"]                                    # A1 dialed the link
    s0 = h.active_session(A, (B.account, B.device_id))
    assert s0.status == "established" and h.active_session(B, (A.account, A.device_id)).status == "established"
    assert s0.mine == (starter == "A1")
    link_secret = prims.derive("hushpeer/v1/test/drbg", b"m4-link-exchange|link_secret|" + name.encode(), 32)
    k0, k1 = lb.binding_key(link_secret, 0), lb.binding_key(link_secret, 1)
    v_dialer = lb.binding_value(link_secret, 0, A.account, A.device_id)
    v_acceptor = lb.binding_value(link_secret, 1, B.account, B.device_id)
    inputs = [("case", "text:" + name), ("op", "text:exchange"), ("link_secret", link_secret.hex()),
              ("dialer", "text:A1"), ("acceptor", "text:B1"), ("session_started_by", "text:" + starter)]
    inputs += [(f"script_{i:02d}", "text:" + line) for i, line in enumerate(text.rstrip("\n").split("\n"))]
    results = [("case", "text:" + name), ("k0", k0.hex()), ("k1", k1.hex()),
               ("value_dialer", v_dialer.hex()), ("value_acceptor", v_acceptor.hex())]
    for part, frm, to, kind, value in (("offer", A, B, 0, v_dialer), ("answer", B, A, 1, v_acceptor)):
        c = content_binding(kind, value)
        dm = u8(0x01) + u8(0x00) + c                                           # Q-LB-2: Inline, flags 0
        s, n, env, recs, rrecs = seal_and_open(h, frm, to, dm)
        assert lb.binding_value(link_secret, kind, frm.account, frm.device_id) == dm[-16:]   # Q-LB-5
        results += [(f"{part}_session_id", s.session_id.hex()), (f"{part}_content", c.hex()), (f"{part}_dm", dm.hex()),
                    (f"{part}_pieces", n)]
        results += numbered(f"{part}_send_", recs)
        results += [(f"{part}_hint", env[1:9].hex()), (f"{part}_envelope", env.hex()), (f"{part}_frame", flow_frame(env).hex())]
        results += numbered(f"{part}_recv_", rrecs)
    return (comment, inputs), (comment, results)


def build():
    ins, res = [], []
    for case in CASES:
        i_, r_ = build_case(*case)
        ins.append(i_)
        res.append(r_)
    return ins, res


HEAD = """# M4 §15.15, the exchange that proves every link (docs of claude/m5a-bind-exchange 6edb8bd; the
# reference's readings Q-LB-1..5). Generated by reference/session/link_exchange_vectors.py; the results
# are in a file of their own, made by each side apart.
#
# A harness (M1b §13) runs the script `script_00` .. first. Then the dialer makes its offer and the
# acceptor its answer, each as the next ratchet message in its session in use with the other (M1b §5.7),
# at the script's last time, and each side opens the other's.
#   k_kind = derive_key(route/link-binding, link_secret ‖ kind); value = keyed_hash(k, account_id ‖ device_id)[..16],
#   kind 0 with the dialer's ids, 1 with the acceptor's;
#   content = 01 ‖ 14 ‖ u64 sent_ms 0 ‖ 00 parents ‖ u16 17 ‖ kind ‖ value; dm = 01 (Inline) ‖ 00 ‖ content;
#   frame = the M link frame's plaintext (M0 §6.1): 01 ‖ 04 ‖ 00 ‖ u16 400 ‖ envelope ‖ zeros to 1003, without the
#   link's AEAD. The dialer is A1 in both cases; `session_started_by` says whose setup the session is.
#   Results: k0, k1, value_dialer, value_acceptor; then for offer and answer: session_id, content, dm, pieces,
#   send_<KEY> (the sender's checkpoints, M1b §13.3), hint, envelope, frame, recv_<KEY> (the receiver's);
#   a KEY name that comes twice (rk_ec, both halves of a DH step) is numbered _1, _2.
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
    ip = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "vectors", "m4-link-exchange-inputs.kat")
    rp = sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "..", "transcripts", "m4-link-exchange", "m4-link-exchange-results.kat")
    ins, res = build()
    write(ip, HEAD, ins)
    write(rp, "# results of the Python reference for m4-link-exchange-inputs.kat\n", res)
    lines = [f"{kv[0][1].removeprefix('text:')} {k}={str(v).removeprefix('text:')}" for _, kv in res for k, v in kv[1:]]
    with open(os.path.splitext(rp)[0] + ".txt", "w", encoding="utf-8", newline="\n") as f:
        f.write("".join(l + "\n" for l in lines))
    print(len(lines), "lines;", ip, rp)


if __name__ == "__main__":
    main()

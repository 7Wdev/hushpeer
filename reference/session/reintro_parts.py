"""The reintroduction handshake in parts on a link (M5a §6.3 "The live handshake", §7.4; the part
header of M2 §6.1 by M4 §5; the link frame of M0 §6.1), with orch's rulings on the reference's
Q-RP-1 to Q-RP-8 (2026-12-29). Text read at orch/train-3 2ce6ced3.

    python reintro_parts.py              the tests
    python reintro_parts.py vectors [inputs_path [results_path]]
        defaults: ../vectors/m5a-reintro-parts-inputs.kat,
                  ../transcripts/m5a-reintro-parts/m5a-reintro-parts-results.kat (and a .txt beside it)

The frame (Q-RP-1): an M0 link-control frame, M size only (Q-RP-8):
    ver 01 ‖ type 05 ‖ flags 00 ‖ len u16 ‖ body (cap 1003, zero after len)
    body = channel 04 ‖ msg_type u8 ‖ msg_seq u16 ‖ part u16 ‖ parts u16 ‖ data
The joiner, from an empty state, for one direction of one link:
  - a frame that is not a well-formed M0 link-control frame is refused (M0 §6.1: `len` 1..=cap, the
    bytes after `len` zero, ver 01, flags 00); a frame of another type or channel isn't this channel's
    and is passed over (Q-RP-7);
  - a part is refused when: its header is incomplete; msg_type is not 1..4; parts = 0 or part >= parts;
    it has no data; a Hello, Proof or Offer has parts != 1, or an Answer parts > 8 (Q-RP-3); a part that
    isn't the last holds other than 995 B (Q-RP-2); an Answer's part comes that is not the next of the
    Answer being joined, with its msg_seq and parts (another Answer's part, a repeat, a gap, a part > 0
    with none being joined);
  - a Hello, Proof or Offer (one part) between two parts of an Answer is taken by itself (Q-RP-6 b);
  - msg_seq is not checked between messages (Q-RP-5): it says only which parts belong together;
  - a message that is whole is refused if its size isn't its type's (Hello 33, Proof 49, Offer 98,
    Answer 37 with setup_len 0 or 7 213 with setup_len 7 176; REINTRO_MSG_MAX 7 213, Q-RP-4) or its
    ver isn't 01, or an Offer's ObjectRef breaks §7.4 (object_key all zero, piece_count outside
    1..=MANIFEST_OBJECT_PIECES_MAX = 14). The setup inside an Answer is not parsed here.
Nothing on this channel closes the link (Q-RP-6): a refusal ends the handshake on that link.
"""

import os
import sys

import prims
from prims import u8, u16

FRAME_VER = 0x01
FRAME_CONTROL = 0x05
CAP_M = 1003
PLAIN_M = 5 + CAP_M                 # 1 008
CHANNEL_REINTRO = 0x04
HEADER = 8
PART_DATA = CAP_M - HEADER          # 995
HELLO, PROOF, OFFER, ANSWER = 1, 2, 3, 4
NAMES = {HELLO: "Hello", PROOF: "Proof", OFFER: "Offer", ANSWER: "Answer"}
SIZES = {HELLO: (33,), PROOF: (49,), OFFER: (98,), ANSWER: (37, 7213)}
SETUP_CONTACT_LEN = 7176
REINTRO_MSG_MAX = 7213
MANIFEST_OBJECT_PIECES_MAX = 14     # M5a §7.5
ANSWER_PARTS_MAX = -(-REINTRO_MSG_MAX // PART_DATA)     # 8
BODY_VER = 0x01


class Refused(Exception):
    pass


def frame(body, frame_type=FRAME_CONTROL):
    assert 1 <= len(body) <= CAP_M
    return u8(FRAME_VER) + u8(frame_type) + u8(0) + u16(len(body)) + body.ljust(CAP_M, b"\0")


def part_body(msg_type, msg_seq, part, parts, data, channel=CHANNEL_REINTRO):
    return u8(channel) + u8(msg_type) + u16(msg_seq) + u16(part) + u16(parts) + data


def split(msg_type, msg_seq, body):
    """Q-RP-2: parts of exactly 995 B but the last, parts = ceil(len / 995)."""
    assert 1 <= len(body) <= REINTRO_MSG_MAX
    parts = -(-len(body) // PART_DATA)
    return [frame(part_body(msg_type, msg_seq, i, parts, body[i * PART_DATA:(i + 1) * PART_DATA])) for i in range(parts)]


def check_whole(msg_type, body):
    if len(body) not in SIZES[msg_type] or body[0] != BODY_VER:
        raise Refused("size or ver")
    if msg_type == OFFER:
        # ver ‖ mac_R (32) ‖ ObjectRef: object_key (32, not zero) ‖ object_hash (32) ‖ piece_count (1..=14), §7.4
        if not any(body[33:65]) or not 1 <= body[97] <= MANIFEST_OBJECT_PIECES_MAX:
            raise Refused("ObjectRef")
    if msg_type == ANSWER:
        setup_len = int.from_bytes(body[33:37], "big")
        if setup_len != len(body) - 37 or setup_len not in (0, SETUP_CONTACT_LEN):
            raise Refused("setup_len")


class Joiner:
    def __init__(self):
        self.answer = None          # (msg_seq, parts, next_part, data) of the Answer being joined

    def take(self, f):
        """One frame's plaintext; returns a list of (msg_type, body) made whole by it; raises Refused."""
        if len(f) != PLAIN_M or f[0] != FRAME_VER or f[2] != 0:
            raise Refused("frame")
        n = int.from_bytes(f[3:5], "big")
        if f[1] != FRAME_CONTROL:
            return []                                     # another frame type: not this channel's
        if not 1 <= n <= CAP_M or any(f[5 + n:]):
            raise Refused("frame len or padding")         # M0 §6.1
        body = f[5:5 + n]
        if body[0] != CHANNEL_REINTRO:
            return []                                     # another channel (Q-RP-7)
        if n < HEADER:
            raise Refused("header")
        t, seq = body[1], int.from_bytes(body[2:4], "big")
        part, parts = int.from_bytes(body[4:6], "big"), int.from_bytes(body[6:8], "big")
        data = body[HEADER:]
        if t not in NAMES:
            raise Refused("msg_type")
        if parts == 0 or part >= parts:
            raise Refused("part, parts")
        if not data:
            raise Refused("no data")
        if parts > (ANSWER_PARTS_MAX if t == ANSWER else 1):
            raise Refused("parts for the type")
        if part < parts - 1 and len(data) != PART_DATA:
            raise Refused("short part")
        if t != ANSWER:
            check_whole(t, data)
            return [(t, data)]
        if self.answer is None:
            if part != 0:
                raise Refused("no part 0")
            self.answer = (seq, parts, 0, b"")
        a_seq, a_parts, a_next, a_data = self.answer
        if (seq, parts, part) != (a_seq, a_parts, a_next):
            raise Refused("not the next part of the Answer")
        a_data += data
        if part < parts - 1:
            self.answer = (a_seq, a_parts, a_next + 1, a_data)
            return []
        self.answer = None
        check_whole(ANSWER, a_data)
        return [(ANSWER, a_data)]


def run(frames):
    """A case: ('whole', [(type, body), ...]) or ('refused', index of the first refused frame, the whole ones before)."""
    j, got = Joiner(), []
    for i, f in enumerate(frames):
        try:
            got += j.take(f)
        except Refused:
            return ("refused", i, got)
    return ("whole", got)


# ---- the bodies of the two handshake cases (m5a-reintro-inputs.kat; equal on both sides) ---------------

def handshake_bodies():
    import m5a_backup_vectors as bv
    ins, res = bv.part_reintro()
    out = {}
    for (_, kv) in res:
        d = dict(kv)
        if d["case"].startswith("text:handshake"):
            out[d["case"][5:]] = {k: bytes.fromhex(d[k]) for k in ("hello", "proof", "offer", "answer")}
    return out


def pattern(name, L):
    return prims.derive("hushpeer/v1/test/drbg", b"m5a-reintro-parts|" + name.encode(), L)


def answer_body(setup):
    return u8(BODY_VER) + pattern("mac_a", 32) + len(setup).to_bytes(4, "big") + setup


# ---- the refusal cases ---------------------------------------------------------------------------------

def refusal_cases():
    A = answer_body(pattern("setup", SETUP_CONTACT_LEN))                 # 7 213 B, 8 parts
    a = split(ANSWER, 1, A)
    hello = u8(BODY_VER) + pattern("hello", 32)
    offer = handshake_bodies()["handshake_with_setup"]["offer"]          # a valid ObjectRef (orch, 2026-12-29)
    with_count = lambda c: offer[:97] + u8(c)
    short = answer_body(b"")
    P = lambda t, s, i, n, d: frame(part_body(t, s, i, n, d))
    A_data = [A[i * PART_DATA:(i + 1) * PART_DATA] for i in range(8)]
    pad_bad = bytearray(split(HELLO, 0, hello)[0]); pad_bad[-1] = 1
    cases = [
        ("answer_whole", "an Answer with a setup in 8 parts", a),
        ("answer_one_part", "an Answer without a setup, one part", split(ANSWER, 1, short)),
        ("short_part_in_the_middle", "part 3 of 8 holds 994 B (its last byte left out), the others as they are",
         a[:3] + [P(ANSWER, 1, 3, 8, A_data[3][:994])] + a[4:]),
        ("hello_between_answer_parts", "a Hello between parts 3 and 4 of an Answer: both whole, the Hello first",
         a[:4] + split(HELLO, 0, hello) + a[4:]),
        ("offer_between_answer_parts", "an Offer between parts 0 and 1 of an Answer", a[:1] + split(OFFER, 5, offer) + a[1:]),
        ("two_answers_interleaved", "part 0 of an Answer, then part 0 of another (msg_seq 2)",
         a[:1] + split(ANSWER, 2, A)[:1] + a[1:]),
        ("msg_seq_jumps", "Hello msg_seq 0, Offer 7, Answer 3, Hello 3: msg_seq isn't checked between messages",
         split(HELLO, 0, hello) + split(OFFER, 7, offer) + split(ANSWER, 3, short) + split(HELLO, 3, hello)),
        ("nine_parts", "an Answer whose parts is 9", [P(ANSWER, 1, 0, 9, A_data[0])]),
        ("answer_of_7_parts", "an Answer of 7 full parts (6 965 B): refused when whole, at its last part",
         [P(ANSWER, 1, i, 7, A_data[i]) for i in range(7)]),
        ("answer_8_full_parts", "an Answer of 8 full parts (7 960 B): refused when whole",
         [P(ANSWER, 1, i, 8, (A + pattern("more", 8 * PART_DATA - len(A)))[i * PART_DATA:(i + 1) * PART_DATA]) for i in range(8)]),
        ("part_without_data", "a Hello part with len 8", [P(HELLO, 0, 0, 1, b"")]),
        ("header_incomplete", "a frame of this channel with len 5", [frame(u8(CHANNEL_REINTRO) + bytes(4))]),
        ("nonzero_after_body", "a Hello frame with a byte 01 after its body (M0 §6.1)", [bytes(pad_bad)]),
        ("repeated_part", "part 2 of an Answer twice", a[:3] + a[2:3] + a[3:]),
        ("skipped_part", "part 2 of an Answer missing", a[:2] + a[3:]),
        ("answer_without_part_0", "an Answer that begins at part 1", a[1:]),
        ("parts_changes", "part 1 of an Answer says parts 7", a[:1] + [P(ANSWER, 1, 1, 7, A_data[1])] + a[2:]),
        ("parts_zero", "a Hello with parts 0", [P(HELLO, 0, 0, 0, hello)]),
        ("part_not_below_parts", "a Hello with part 1 of 1", [P(HELLO, 0, 1, 1, hello)]),
        ("hello_in_two_parts", "a Hello whose parts is 2", [P(HELLO, 0, 0, 2, hello)]),
        ("unknown_msg_type", "msg_type 5", [P(5, 0, 0, 1, hello)]),
        ("unknown_ver", "a Hello whose ver is 02", split(HELLO, 0, u8(2) + hello[1:])),
        ("wrong_size_hello", "a Hello of 34 B", split(HELLO, 0, hello + b"\0")),
        ("setup_len_wrong", "an Answer of 37 B with setup_len 7 176", split(ANSWER, 1, short[:33] + SETUP_CONTACT_LEN.to_bytes(4, "big"))),
        ("offer_piece_count_0", "an Offer whose ObjectRef has piece_count 0", split(OFFER, 1, with_count(0))),
        ("offer_piece_count_15", "an Offer whose ObjectRef has piece_count 15, one over MANIFEST_OBJECT_PIECES_MAX",
         split(OFFER, 1, with_count(MANIFEST_OBJECT_PIECES_MAX + 1))),
        ("offer_object_key_zero", "an Offer whose ObjectRef has an all-zero object_key",
         split(OFFER, 1, offer[:33] + bytes(32) + offer[65:])),
        ("other_frames_between", "a route-channel control frame and a keep-alive frame between parts of an Answer",
         a[:4] + [frame(u8(0x01) + u8(0x07) + bytes(6)), u8(FRAME_VER) + u8(0x01) + u8(0) + u16(0) + bytes(CAP_M)] + a[4:]),
    ]
    return cases


def result_lines(r):
    if r[0] == "whole":
        got, tail = r[1], []
    else:
        got, tail = r[2], [f"refused {r[1]}"]
    return [f"whole {t} {prims.blake3(b).hex()}" for t, b in got] + tail


# ---- the handshake vector -------------------------------------------------------------------------------

def handshake_vectors():
    ins, res = [], []
    for name, b in handshake_bodies().items():
        msgs = [("R", HELLO, 0, b["hello"]), ("C", PROOF, 0, b["proof"]), ("R", OFFER, 1, b["offer"]), ("C", ANSWER, 1, b["answer"])]
        ins.append((f"the bodies of {name} (m5a-reintro-inputs.kat)",
                    [("case", "text:" + name), ("op", "text:handshake_frames")]
                    + [(f"{NAMES[t].lower()}_body", body.hex()) for _, t, _, body in msgs]))
        r = [("case", "text:" + name)]
        for way, t, seq, body in msgs:
            fs = split(t, seq, body)
            assert run(fs) == ("whole", [(t, body)])
            p = NAMES[t].lower() + "_"
            r += [(p + "from", "text:" + way), (p + "msg_type", t), (p + "msg_seq", seq), (p + "parts", len(fs))]
            r += [(f"{p}frame_{i}", f.hex()) for i, f in enumerate(fs)]
        res.append((None, r))
    for name, comment, fs in refusal_cases():
        ins.append((comment, [("case", "text:" + name), ("op", "text:join")] + [(f"frame_{i:02d}", f.hex()) for i, f in enumerate(fs)]))
        res.append((None, [("case", "text:" + name)] + [(f"result_{i}", "text:" + l) for i, l in enumerate(result_lines(run(fs)))]))
    return ins, res


HEAD = """# M5a §6.3 and §7.4, the reintroduction handshake in parts on a link (docs of orch/train-3 2ce6ced3;
# orch's rulings on the reference's Q-RP-1..8, 2026-12-29). Generated by reference/session/reintro_parts.py;
# the results are in a file of their own, made by each side apart.
#
# Every frame is the plaintext of an M link frame (M0 §6.1), 1 008 B, before the link's encryption:
#   01 ‖ 05 (link control) ‖ 00 ‖ u16 len ‖ body ‖ zeros to 1 003;
#   body = 04 (CHANNEL_REINTRO) ‖ msg_type ‖ u16 msg_seq ‖ u16 part ‖ u16 parts ‖ data;
#   every part but the last holds 995 B; parts = ceil(len / 995); only an Answer has more than one, at most 8.
# op = handshake_frames: the four bodies of a case; R sends Hello (msg_seq 0) and Offer (1), C sends Proof (0)
#   and Answer (1). Results per message: <type>_from, _msg_type, _msg_seq, _parts, _frame_<i>.
# op = join: frames of one direction, from an empty state. Results, in order: `whole <msg_type> <BLAKE3 of the
#   body>` for each message that became whole, then `refused <i>` at the first refused frame (0-based), where
#   the case ends. Frames of another type or channel are passed over. The state rules of the handshake (who
#   waits for what) are not in these cases.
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


def vectors(argv):
    here = os.path.dirname(os.path.abspath(__file__))
    ip = argv[0] if argv else os.path.join(here, "..", "vectors", "m5a-reintro-parts-inputs.kat")
    rp = argv[1] if len(argv) > 1 else os.path.join(here, "..", "transcripts", "m5a-reintro-parts", "m5a-reintro-parts-results.kat")
    ins, res = handshake_vectors()
    write(ip, HEAD, ins)
    write(rp, "# results of the Python reference for m5a-reintro-parts-inputs.kat\n", res)
    lines = [f"{kv[0][1].removeprefix('text:')} {k}={str(v).removeprefix('text:')}" for _, kv in res for k, v in kv[1:]]
    with open(os.path.splitext(rp)[0] + ".txt", "w", encoding="utf-8", newline="\n") as f:
        f.write("".join(l + "\n" for l in lines))
    print(len(lines), "lines;", ip, rp)


# ---- tests ----------------------------------------------------------------------------------------------

def tests():
    expect = {
        "answer_whole": ("whole", [ANSWER]),
        "answer_one_part": ("whole", [ANSWER]),
        "short_part_in_the_middle": ("refused", 3, []),
        "hello_between_answer_parts": ("whole", [HELLO, ANSWER]),
        "offer_between_answer_parts": ("whole", [OFFER, ANSWER]),
        "two_answers_interleaved": ("refused", 1, []),
        "msg_seq_jumps": ("whole", [HELLO, OFFER, ANSWER, HELLO]),
        "nine_parts": ("refused", 0, []),
        "answer_of_7_parts": ("refused", 6, []),
        "answer_8_full_parts": ("refused", 7, []),
        "part_without_data": ("refused", 0, []),
        "header_incomplete": ("refused", 0, []),
        "nonzero_after_body": ("refused", 0, []),
        "repeated_part": ("refused", 3, []),
        "skipped_part": ("refused", 2, []),
        "answer_without_part_0": ("refused", 0, []),
        "parts_changes": ("refused", 1, []),
        "parts_zero": ("refused", 0, []),
        "part_not_below_parts": ("refused", 0, []),
        "hello_in_two_parts": ("refused", 0, []),
        "unknown_msg_type": ("refused", 0, []),
        "unknown_ver": ("refused", 0, []),
        "wrong_size_hello": ("refused", 0, []),
        "setup_len_wrong": ("refused", 0, []),
        "other_frames_between": ("whole", [ANSWER]),
        "offer_piece_count_0": ("refused", 0, []),
        "offer_piece_count_15": ("refused", 0, []),
        "offer_object_key_zero": ("refused", 0, []),
    }
    fails = 0
    cases = refusal_cases()
    assert {c[0] for c in cases} == set(expect)
    for name, comment, fs in cases:
        r = run(fs)
        got = (r[0], [t for t, _ in r[1]]) if r[0] == "whole" else (r[0], r[1], [t for t, _ in r[2]])
        ok = got == expect[name]
        fails += not ok
        print(("ok  " if ok else "FAIL"), name, "" if ok else f"{got} != {expect[name]}")
    # splitting: sizes, and a round trip of every size from 1 to the bound
    for L in (1, 994, 995, 996, 1990, 7213):
        fs = split(ANSWER, 9, pattern(f"len{L}", L))
        assert len(fs) == -(-L // PART_DATA) and all(len(f) == PLAIN_M for f in fs)
        assert len(fs) <= ANSWER_PARTS_MAX
        assert all(len(f[5 + HEADER:5 + int.from_bytes(f[3:5], "big")]) == PART_DATA for f in fs[:-1])
    for L in range(1, REINTRO_MSG_MAX + 1, 97):
        body = pattern(f"rt{L}", L)
        data = b"".join(f[5 + HEADER:5 + int.from_bytes(f[3:5], "big")] for f in split(ANSWER, 0, body))
        assert data == body
    b = handshake_bodies()["handshake_with_setup"]
    assert [len(split(t, 0, b[k])) for t, k in ((HELLO, "hello"), (PROOF, "proof"), (OFFER, "offer"), (ANSWER, "answer"))] == [1, 1, 1, 8]
    print("splitting: ok")
    print(f"{len(cases)} join cases, {fails} failures")
    return fails


if __name__ == "__main__":
    if sys.argv[1:2] == ["vectors"]:
        vectors(sys.argv[2:])
    else:
        sys.exit(1 if tests() else 0)

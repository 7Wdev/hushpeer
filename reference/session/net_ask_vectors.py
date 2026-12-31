"""Vectors of the net messages AskClient (0x13), ClientReply (0x14) and FetchPiece (0x15), and of
FetchBundle (0x06) and BundleReply (0x07) as a control, from the text alone: M4 §5 and M5a §6.3 of
orch/train-5 (5d4f3895), with M5c's changes (M5c-layouts on claude/m5c): NET_VERSION 4, and
INVITE_BUNDLE_MAX 8 224 (an invite bundle with the 128 marks).

    python net_ask_vectors.py [results_path]
        prints `<case> <name>=<value>` lines, and writes them to results_path if given

A line gives the message type (it goes in the part header's `msg_type`, M2 §6.1, not in the body)
and the body: `NET_VERSION` (4) ‖ the fields of the §5 table. Integers are big-endian (M0's
spec-wide rule; M4 §5 does not restate it). A body longer than 320 B is given by its length and
SHA-256 only; its bytes follow the pattern of the case.

Readings where the text is silent (see the message to orch):
- R-1 `ask` u32 big-endian.
- R-2 the bundle of BundleReply and ClientReply is 1..=8 224 B: `INVITE_BUNDLE_MAX` (M5c-layouts:
  8 224; it was 7 200 = `BACKUP_PIECE_MAX`, M5a §7.5, "what one BundleReply can carry"), and "a
  bundle is never empty on the wire" (M4 §15.4, upkeep B3). §5 bounds only CacheBundle's `len`.
- R-3 `found` is 0 or 1; anything else is malformed.
- R-4 with `found` 0 nothing follows; trailing bytes are malformed (M0, the M3 rule of §5).
"""

import hashlib
import sys

NET_VERSION = 4
BUNDLE_MAX = 8224

ASK_CLIENT, CLIENT_REPLY, FETCH_PIECE = 0x13, 0x14, 0x15
FETCH_BUNDLE, BUNDLE_REPLY = 0x06, 0x07
NAMES = {ASK_CLIENT: "AskClient", CLIENT_REPLY: "ClientReply", FETCH_PIECE: "FetchPiece",
         FETCH_BUNDLE: "FetchBundle", BUNDLE_REPLY: "BundleReply"}

ASK = 0x01020304
TAG = bytes(range(0x11, 0x19))
FIRST = bytes(range(0x21, 0x29))


def pattern(n):
    return bytes(i % 251 for i in range(n))


def reply_fields(found, bundle):
    if not found:
        return b"\x00"
    return b"\x01" + len(bundle).to_bytes(2, "big") + bundle


def encode(t, **f):
    v = bytes([NET_VERSION])
    if t == ASK_CLIENT:
        return v + f["ask"].to_bytes(4, "big") + f["tag"]
    if t == CLIENT_REPLY:
        return v + f["ask"].to_bytes(4, "big") + f["tag"] + reply_fields(f["found"], f.get("bundle", b""))
    if t == FETCH_PIECE:
        return v + f["first"] + f["tag"]
    if t == FETCH_BUNDLE:
        return v + f["tag"]
    if t == BUNDLE_REPLY:
        return v + f["tag"] + reply_fields(f["found"], f.get("bundle", b""))
    raise ValueError(t)


class Malformed(Exception):
    pass


def decode(t, body):
    """Strict decoding by readings R-1..R-4; returns the fields or raises Malformed."""
    if len(body) < 1:
        raise Malformed("empty")
    if body[0] != NET_VERSION:
        raise Malformed("version")
    b, out = body[1:], {}

    def take(n, what):
        nonlocal b
        if len(b) < n:
            raise Malformed("short " + what)
        x, b = b[:n], b[n:]
        return x

    if t in (ASK_CLIENT, CLIENT_REPLY):
        out["ask"] = int.from_bytes(take(4, "ask"), "big")
    if t == FETCH_PIECE:
        out["first"] = take(8, "first")
    out["tag"] = take(8, "tag")
    if t in (CLIENT_REPLY, BUNDLE_REPLY):
        found = take(1, "found")[0]
        if found not in (0, 1):
            raise Malformed("found")
        out["found"] = found
        if found:
            n = int.from_bytes(take(2, "len"), "big")
            if n == 0:
                raise Malformed("len 0")
            if n > BUNDLE_MAX:
                raise Malformed(f"len over {BUNDLE_MAX}")
            out["bundle"] = take(n, "bundle")
    if b:
        raise Malformed("trailing")
    return out


def cases():
    """(case, type, body, expected: 'ok' or the refusal)"""
    P300 = pattern(300)
    good = [
        ("ask_client", ASK_CLIENT, dict(ask=ASK, tag=TAG)),
        ("client_reply_nothing", CLIENT_REPLY, dict(ask=ASK, tag=TAG, found=0)),
        ("client_reply_300", CLIENT_REPLY, dict(ask=ASK, tag=TAG, found=1, bundle=P300)),
        (f"client_reply_{BUNDLE_MAX}", CLIENT_REPLY, dict(ask=ASK, tag=TAG, found=1, bundle=pattern(BUNDLE_MAX))),
        ("client_reply_1", CLIENT_REPLY, dict(ask=ASK, tag=TAG, found=1, bundle=pattern(1))),
        ("fetch_piece", FETCH_PIECE, dict(first=FIRST, tag=TAG)),
        ("fetch_bundle", FETCH_BUNDLE, dict(tag=TAG)),
        ("bundle_reply_nothing", BUNDLE_REPLY, dict(tag=TAG, found=0)),
        ("bundle_reply_300", BUNDLE_REPLY, dict(tag=TAG, found=1, bundle=P300)),
        (f"bundle_reply_{BUNDLE_MAX}", BUNDLE_REPLY, dict(tag=TAG, found=1, bundle=pattern(BUNDLE_MAX))),
    ]
    out = [(n, t, encode(t, **f), "ok") for n, t, f in good]
    enc = {n: b for n, _, b, _ in out}

    def v2(b):
        return b"\x02" + b[1:]

    def found_len(prefix, found, n, data):
        return prefix + bytes([found]) + n.to_bytes(2, "big") + data

    V = bytes([NET_VERSION])
    ca = V + ASK.to_bytes(4, "big") + TAG               # ClientReply up to `found`
    br = V + TAG                                        # BundleReply up to `found`
    M1 = BUNDLE_MAX + 1
    over = f"len over {BUNDLE_MAX}"
    bad = [
        # the three new types
        ("ask_client_v2", ASK_CLIENT, v2(enc["ask_client"]), "version"),
        (f"ask_client_v{NET_VERSION + 1}", ASK_CLIENT, bytes([NET_VERSION + 1]) + enc["ask_client"][1:], "version"),
        ("ask_client_short", ASK_CLIENT, enc["ask_client"][:-1], "short tag"),
        ("ask_client_trailing", ASK_CLIENT, enc["ask_client"] + b"\x00", "trailing"),
        ("ask_client_only_version", ASK_CLIENT, V, "short ask"),
        ("client_reply_v2", CLIENT_REPLY, v2(enc["client_reply_300"]), "version"),
        ("client_reply_nothing_v2", CLIENT_REPLY, v2(enc["client_reply_nothing"]), "version"),
        ("client_reply_len0", CLIENT_REPLY, found_len(ca, 1, 0, b""), "len 0"),
        (f"client_reply_len{M1}", CLIENT_REPLY, found_len(ca, 1, M1, pattern(M1)), over),
        ("client_reply_len65535", CLIENT_REPLY, found_len(ca, 1, 65535, pattern(65535)), over),
        ("client_reply_300_trailing", CLIENT_REPLY, enc["client_reply_300"] + b"\x00", "trailing"),
        ("client_reply_300_short", CLIENT_REPLY, enc["client_reply_300"][:-1], "short bundle"),
        ("client_reply_nothing_trailing", CLIENT_REPLY, enc["client_reply_nothing"] + b"\x00", "trailing"),
        ("client_reply_nothing_with_bundle", CLIENT_REPLY, found_len(ca, 0, 300, P300), "trailing"),
        ("client_reply_found2", CLIENT_REPLY, found_len(ca, 2, 300, P300), "found"),
        ("client_reply_found2_alone", CLIENT_REPLY, ca + b"\x02", "found"),
        ("client_reply_foundff", CLIENT_REPLY, found_len(ca, 0xFF, 300, P300), "found"),
        ("client_reply_no_found", CLIENT_REPLY, ca, "short found"),
        ("client_reply_no_len", CLIENT_REPLY, ca + b"\x01", "short len"),
        ("client_reply_half_len", CLIENT_REPLY, ca + b"\x01\x01", "short len"),
        ("fetch_piece_v2", FETCH_PIECE, v2(enc["fetch_piece"]), "version"),
        ("fetch_piece_short", FETCH_PIECE, enc["fetch_piece"][:-1], "short tag"),
        ("fetch_piece_trailing", FETCH_PIECE, enc["fetch_piece"] + b"\x00", "trailing"),
        ("fetch_piece_first_only", FETCH_PIECE, V + FIRST, "short tag"),
        # the control types
        ("fetch_bundle_v2", FETCH_BUNDLE, v2(enc["fetch_bundle"]), "version"),
        ("fetch_bundle_short", FETCH_BUNDLE, enc["fetch_bundle"][:-1], "short tag"),
        ("fetch_bundle_trailing", FETCH_BUNDLE, enc["fetch_bundle"] + b"\x00", "trailing"),
        ("bundle_reply_v2", BUNDLE_REPLY, v2(enc["bundle_reply_300"]), "version"),
        ("bundle_reply_len0", BUNDLE_REPLY, found_len(br, 1, 0, b""), "len 0"),
        (f"bundle_reply_len{M1}", BUNDLE_REPLY, found_len(br, 1, M1, pattern(M1)), over),
        ("bundle_reply_300_trailing", BUNDLE_REPLY, enc["bundle_reply_300"] + b"\x00", "trailing"),
        ("bundle_reply_300_short", BUNDLE_REPLY, enc["bundle_reply_300"][:-1], "short bundle"),
        ("bundle_reply_nothing_trailing", BUNDLE_REPLY, enc["bundle_reply_nothing"] + b"\x00", "trailing"),
        ("bundle_reply_found2", BUNDLE_REPLY, found_len(br, 2, 300, P300), "found"),
        ("bundle_reply_no_found", BUNDLE_REPLY, br, "short found"),
        # an empty body, for each type
        *[(f"{NAMES[t].lower()}_empty", t, b"", "empty")
          for t in (ASK_CLIENT, CLIENT_REPLY, FETCH_PIECE, FETCH_BUNDLE, BUNDLE_REPLY)],
    ]
    return out + bad


def main():
    lines = []
    for name, t, body, want in cases():
        try:
            got = decode(t, body)
            res = "ok"
        except Malformed as e:
            got, res = None, str(e)
        assert res == want, (name, res, want)
        if res == "ok":
            assert encode(t, **got) == body, name
        lines.append(f"{name} type=0x{t:02x}")
        lines.append(f"{name} len={len(body)}")
        if len(body) <= 320:
            lines.append(f"{name} body={body.hex()}")
        else:
            lines.append(f"{name} sha256={hashlib.sha256(body).hexdigest()}")
        lines.append(f"{name} result={'accept' if res == 'ok' else 'refuse (' + res + ')'}")
    text = "\n".join(lines) + "\n"
    sys.stdout.write(text)
    if len(sys.argv) > 1:
        with open(sys.argv[1], "w", encoding="ascii", newline="\n") as fh:
            fh.write(text)
    print(len(cases()), "cases,", len(lines), "lines", file=sys.stderr)


if __name__ == "__main__":
    main()

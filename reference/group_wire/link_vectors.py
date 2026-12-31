"""Vectors for the link operations of docs/spec/M5b-layouts.md §4.2 (tenth draft 9a6633dc: the rows
for kinds 2 and 15 to 17) and docs/spec/M5b-groups.md §9.1, from the text alone, in the form of
layout_vectors.py (m5b-layouts.txt), whose helpers and conventions it uses.

    python link_vectors.py [results_path [inputs_path]]

- `CreateLink` (15) `link_id (8) ‖ approval (1: 1 required, 2 none) ‖ max_uses (2, 0 = without
  limit) ‖ expiry_min (4, 0 = without end) ‖ joins_per_hour (1, at least 1)`; `RevokeLink` (16) and
  `OpenDoor` (17) `link_id (8)`.
- `Add` with `by_link` = 1: `count` 1, then `link_id (8) ‖ came_by (4)`.
- `came_by` = the word's 4 plain bytes ^ KEYED(DERIVE(GROUP_CAME, key secret, 32), account_id)[0..4].
  READINGS: GROUP_CAME's text is "hushpeer/v1/group/came-by" (§7 lists `came-by` under M5b-2; the
  name GROUP_CAME itself is paired with no string). "The word's 4 plain bytes" are the copy's number,
  u32 = kind << 30 | 30 random bits, before the mask: the word of M5c-layouts §1 and M5c §3.1, made
  "with the same code" (groups §9.1) under the link's key secret.
- R.<name>: a body that a decoder must refuse, and the rule.

The file says its own inputs (`input <NAME>=<value>`), as the others do; the inputs file is the same
without the results.
"""
from __future__ import annotations

import os
import sys

import layout_vectors as LV
from layout_vectors import DERIVE, KEYED, u8, u16, u32, u64, pat

lines = []
INPUTS = []


def I(name, value):
    INPUTS.append(f"input {name}={value.hex() if isinstance(value, bytes) else value}")
    return value


def out(row, name, value):
    lines.append(f"{row} {name}={LV.fmt(value)}")


def inp(row, **fields):
    for k, v in fields.items():
        lines.append(f"{row} in.{k}={v if isinstance(v, str) else LV.fmt(v)}")


# --- inputs: those of m5b-layouts.txt that are used here (same values), and new ones -----------
GROUP_ID = I("GROUP_ID", LV.GROUP_ID)
ACCOUNT_V = I("ACCOUNT_V", LV.ACCOUNT_V)
ACCOUNT_N = I("ACCOUNT_N", LV.ACCOUNT_N)
DEVICE = I("DEVICE", LV.DEVICE)
AT_MS = I("AT_MS", LV.AT_MS)
PARENT_1 = I("PARENT_1", LV.PARENT_1)
PARENT_2 = I("PARENT_2", LV.PARENT_2)
MAN_H = I("MAN_H", LV.MAN_H)
OP_SEED = I("OP_SEED", LV.OP_SEED)
JOIN_SEED = I("JOIN_SEED", LV.JOIN_SEED)
ACCOUNT_W = I("ACCOUNT_W", pat(0xC4, 32))          # a second newcomer by the same copy
MAN_H_W = I("MAN_H_W", pat(0x1B, 32))
JOIN_SEED_W = I("JOIN_SEED_W", pat(0xA8, 32))
LINK_ID = I("LINK_ID", pat(0x4C, 8))
LINK_ID_2 = I("LINK_ID_2", pat(0x5C, 8))
KEY_SECRET = I("KEY_SECRET", pat(0x6E, 32))         # the link's key secret (groups §9.1)
R30_GIVEN = I("R30_GIVEN", 0x0123ABCD)              # 30 random bits of a copy for somebody
R30_PUBLIC = I("R30_PUBLIC", 0x2ABC0123)            # and of a public one

INVITE_KEY_TAG = "hushpeer/v1/invite/key-tag"        # M5c §3.1, as M5c-layouts' vectors have them
INVITE_KEY_MASK = "hushpeer/v1/invite/key-mask"


def b3derive(ctx, data, n=32):
    return LV._b3.blake3(data, derive_key_context=ctx).digest(length=n)


def sign_op(row, kind, body, fields, account=ACCOUNT_V):
    f = LV.op_fields(kind, body, account, GROUP_ID, [PARENT_2, PARENT_1])
    inp(row, suite="02", fmt="01", group_id="GROUP_ID", account="ACCOUNT_V" if account == ACCOUNT_V else "?",
        device="DEVICE", manifest_version=3, at_ms="AT_MS", parents="PARENT_1 PARENT_2", kind=kind)
    inp(row, **{f"body.{k}": v for k, v in fields.items()})
    inp(row, key="the pair of OP_SEED", signature="M0 hybrid, label op-sig, rnd zero")
    okh = DERIVE("op-key", LV.OP_KEY.vk, 32)
    op_hash = DERIVE("op", f + okh, 32)
    whole = f + LV.OP_KEY.vk + LV.OP_KEY.sign(LV.label("op-sig"), op_hash)
    out(row, "body", body)
    out(row, "fields", f)
    out(row, "op_hash", op_hash)
    out(row, "op", whole)


def create_link(link_id, approval, max_uses, expiry_min, jph):
    return link_id + u8(approval) + u16(max_uses) + u32(expiry_min) + u8(jph)


def check_create(body):
    """The decoder's checks of a CreateLink body; None if good."""
    if len(body) != 16:
        return "length"
    if body[8] not in (1, 2):
        return "approval not 1 or 2"
    if body[15] < 1:
        return "joins_per_hour below 1"
    return None


def check_add(body):
    """The decoder's checks of the by_link part of an Add body; None if good."""
    count = body[0]
    by_link = body[1 + 104 * count]
    if by_link == 1 and count != 1:
        return "by_link 1 with count other than 1"
    if by_link not in (0, 1):
        return "by_link not 0 or 1"
    tail = len(body) - (2 + 104 * count)
    if tail != (12 if by_link == 1 else 0):
        return "length"
    return None


def main():
    rows = [
        ("CreateLink_approval", create_link(LINK_ID, 1, 20, 7 * 24 * 60, 5),
         dict(link_id="LINK_ID", approval=1, max_uses=20, expiry_min=10080, joins_per_hour=5)),
        ("CreateLink_open", create_link(LINK_ID_2, 2, 0, 0, 1),
         dict(link_id="LINK_ID_2", approval=2, max_uses="0 (without limit)", expiry_min="0 (without end)",
              joins_per_hour=1)),
    ]
    for name, body, fields in rows:
        assert check_create(body) is None
        sign_op(f"4.2.15.{name}", 15, body, fields)
    sign_op("4.2.16.RevokeLink", 16, LINK_ID, dict(link_id="LINK_ID"))
    sign_op("4.2.17.OpenDoor", 17, LINK_ID, dict(link_id="LINK_ID"))

    # §9.1: the copies (words) and came_by
    words = {}
    for kind, r30, name in ((0, R30_GIVEN, "given"), (1, R30_PUBLIC, "public")):
        plain = u32((kind << 30) | r30)
        tag = LV.KEYED(b3derive(INVITE_KEY_TAG, KEY_SECRET), plain)[:12]
        mask = LV.KEYED(b3derive(INVITE_KEY_MASK, KEY_SECRET), tag)[:4]
        word = bytes(a ^ b for a, b in zip(plain, mask)) + tag
        row = f"9.1.word_{name}"
        inp(row, key_secret="KEY_SECRET", kind=kind, r30=f"R30_{name.upper()}",
            labels="hushpeer/v1/invite/key-tag, key-mask (M5c s.3.1, with the link's key secret)")
        out(row, "number", plain)
        out(row, "word", word)
        words[name] = plain
    ck = DERIVE("came-by", KEY_SECRET, 32)
    inp("9.1.came_key", key_secret="KEY_SECRET", label="hushpeer/v1/group/came-by (GROUP_CAME; reading)")
    out("9.1.came_key", "value", ck)
    came = {}
    for acc, an in ((ACCOUNT_N, "ACCOUNT_N"), (ACCOUNT_W, "ACCOUNT_W")):
        for wn in ("given", "public"):
            pad = KEYED(ck, acc)[:4]
            cb = bytes(a ^ b for a, b in zip(words[wn], pad))
            row = f"9.1.came_by_{wn}_{an}"
            inp(row, number=f"9.1.word_{wn} number", account=an, came_key="9.1.came_key",
            back="came_by ^ the same pad gives the number again")
            out(row, "pad", pad)
            out(row, "came_by", cb)
            came[(an, wn)] = cb
            back = bytes(a ^ b for a, b in zip(cb, KEYED(ck, acc)[:4]))
            assert back == words[wn]
            out(row, "back", back)
    assert came[("ACCOUNT_N", "given")] != came[("ACCOUNT_W", "given")]

    # the Add by the link
    jk = LV.join_pair(JOIN_SEED)
    jkh = DERIVE("op-key", jk.vk, 32)
    jkw = LV.join_pair(JOIN_SEED_W)
    jkhw = DERIVE("op-key", jkw.vk, 32)
    inp("4.1.join_key_hash", seed="JOIN_SEED", note="as in m5b-layouts.txt")
    out("4.1.join_key_hash", "value", jkh)
    inp("4.1.join_key_hash_W", seed="JOIN_SEED_W")
    out("4.1.join_key_hash_W", "value", jkhw)
    for acc, an, mh, mhn, jh, jhn in ((ACCOUNT_N, "ACCOUNT_N", MAN_H, "MAN_H", jkh, "4.1.join_key_hash"),
                                       (ACCOUNT_W, "ACCOUNT_W", MAN_H_W, "MAN_H_W", jkhw, "4.1.join_key_hash_W")):
        body = u8(1) + acc + u64(3) + mh + jh + u8(1) + LINK_ID + came[(an, "given")]
        assert check_add(body) is None and len(body) == 1 + 104 + 1 + 12
        sign_op(f"4.2.02.Add_by_link_{an}", 2, body,
                dict(count=1, account=an, manifest_version=3, manifest_hash=mhn, join_key_hash=jhn,
                     by_link=1, link_id="LINK_ID", came_by=f"9.1.came_by_given_{an}"))

    # what a decoder must refuse
    good = create_link(LINK_ID, 1, 20, 10080, 5)
    two = u8(2) + ACCOUNT_N + u64(3) + MAN_H + jkh + ACCOUNT_W + u64(3) + MAN_H_W + jkhw
    refusals = [
        ("15.approval_0", "4.2.15.CreateLink_approval with approval = 0", check_create, good[:8] + u8(0) + good[9:]),
        ("15.approval_3", "4.2.15.CreateLink_approval with approval = 3", check_create, good[:8] + u8(3) + good[9:]),
        ("15.joins_per_hour_0", "4.2.15.CreateLink_approval with joins_per_hour = 0", check_create, good[:15] + u8(0)),
        ("02.by_link_count_2", "an Add of ACCOUNT_N and ACCOUNT_W (count 2, ascending) with by_link = 1, LINK_ID and "
         "9.1.came_by_given_ACCOUNT_N", check_add, two + u8(1) + LINK_ID + came[("ACCOUNT_N", "given")]),
    ]
    for name, change, chk, body in refusals:
        why = chk(body)
        assert why is not None, name
        row = f"R.{name}"
        inp(row, change=change, body=body.hex())
        out(row, "refused", why)

    head = ["# M5b-layouts s.4.2 kinds 2 (by_link) and 15 to 17, and M5b-groups s.9.1's came_by, tenth draft (9a6633dc),",
            "# vectors with their inputs. Reference implementor. Conventions as m5b-layouts.txt (528f59b2): DERIVE(name, x, n)",
            "# = BLAKE3 derive_key with context hushpeer/v1/group/<name>; KEYED = BLAKE3 keyed; operations signed with M0's",
            "# hybrid sign(label op-sig, op_hash), ML-DSA rnd = 32 zero bytes. GROUP_CAME read as hushpeer/v1/group/came-by.",
            "# A value longer than 320 B is given as 'len <n> sha256 <hex>'."]
    text = "\n".join(head + INPUTS + lines) + "\n"
    for c, r in (("\u2016", "||"), ("\u00d7", "x"), ("\u00a7", "s."), ("\u2013", "-"), ("\u2026", "...")):
        text = text.replace(c, r)
    ins = "\n".join(head + INPUTS + [l for l in lines if " in." in l]) + "\n"
    rpath = sys.argv[1] if len(sys.argv) > 1 else None
    ipath = sys.argv[2] if len(sys.argv) > 2 else None
    for path, t in ((rpath, text), (ipath, ins)):
        if path:
            with open(path, "w", encoding="ascii", newline="\n") as fh:
                fh.write(t)
    if not rpath:
        sys.stdout.write(text)


if __name__ == "__main__":
    main()

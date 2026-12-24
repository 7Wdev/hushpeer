"""Vectors for the envelope cover and the fragment list (M1b §6.4, §6.7; text `claude/m1b-cover` 492eedd).

Two files, so that each side computes the results on its own:
  - the inputs (committed): `reference/vectors/m1b-cover-inputs.kat`;
  - the results (kept back until the Rust side has its own): by default
    `reference/transcripts/m1b-cover/m1b-cover-results.kat`, which git ignores.

    .venv/Scripts/python cover_vectors.py [inputs_path [results_path]]

Every input is written out; how it was made (TEST_DRBG patterns) doesn't matter to a reader.
A failure case names the case it starts from and one change, so the inputs never depend on a result.
"""

import hmac
import os
import sys

import prims
from prims import u8, u16, u64

ENVELOPE_COVER = "hushpeer/v1/session/envelope-cover"
SESSION_ACK_TAG = "hushpeer/v1/session/ack-tag"
SESSION_FRAGMENT = "hushpeer/v1/session/fragment"
SESSION_OBJECT_ID = "hushpeer/v1/session/object-id"
TEST_DRBG = "hushpeer/v1/test/drbg"
INVITE_REPLY = "hushpeer/v1/invite/reply"

ENVELOPE_LEN = 400
FRAGMENT_DATA_LEN = 390
FRAGMENT0_ROOM = 387
FRAGMENT_HASH_LEN = 12
COUNT_MAX = 33

# §6.7: which envelope types may come under which kind of tag (the table "What may come under which tag")
TYPES_FOR_KIND = {1: {0x11, 0x13, 0x16}, 2: {0x12, 0x16}, 3: {0x14, 0x11, 0x12}, 4: {0x11, 0x12}, 5: {0x15}}
FRAGMENT_TYPES = (0x13, 0x14, 0x15, 0x16)


def pattern(name, L):
    return prims.derive(TEST_DRBG, b"cover-vectors|" + name.encode(), L)


# ---- §6.7 the cover --------------------------------------------------------------------------

def cover_key(kind, secret, ctx, epoch):
    assert len(secret) == 32 and len(ctx) == 16
    K = prims.derive(ENVELOPE_COVER, u8(kind) + secret + ctx + u64(epoch), 64)
    return K[:32], K[32:]


def cover(kind, secret, ctx, epoch, tags, envelope):
    assert len(tags) == 40 and len(envelope) == ENVELOPE_LEN
    k_s, k_e = cover_key(kind, secret, ctx, epoch)
    s = prims.keyed_hash(k_s, tags + envelope, 8)
    stream = prims.keyed_hash(k_e, s, ENVELOPE_LEN)
    return k_s + k_e, s, s + bytes(a ^ b for a, b in zip(envelope, stream))


def uncover(kind, secret, ctx, epoch, tags, payload):
    """§6.7 'Taking it off': the envelope, or None if s doesn't fit."""
    assert len(tags) == 40 and len(payload) == 8 + ENVELOPE_LEN
    k_s, k_e = cover_key(kind, secret, ctx, epoch)
    s = payload[:8]
    stream = prims.keyed_hash(k_e, s, ENVELOPE_LEN)
    env = bytes(a ^ b for a, b in zip(payload[8:], stream))
    good = prims.keyed_hash(k_s, tags + env, 8)
    return env if hmac.compare_digest(good, s) else None


def reply_tag(reply_key):
    """M1a §6.6: reply_tag = derive_key::<32>(INVITE_REPLY, reply_key)[0..8]."""
    assert len(reply_key) == 32
    return prims.derive(INVITE_REPLY, reply_key, 32)[:8]


def ack_t(ack_secret, slot0):
    assert len(ack_secret) == 16 and len(slot0) == 8
    t = prims.derive(SESSION_ACK_TAG, ack_secret + slot0, 16)
    return t, prims.blake3(t)[:8]


# ---- §6.4 the fragment list ------------------------------------------------------------------

def count_for(total_len):
    # 1 if total_len <= 387, else 1 + ceil((total_len - 387) / 378)
    return 1 if total_len <= 387 else 1 + -(-(total_len - 387) // 378)


def h_i(typ, i, data390):
    assert len(data390) == FRAGMENT_DATA_LEN
    return prims.derive(SESSION_FRAGMENT, u8(typ) + u8(i) + data390, FRAGMENT_HASH_LEN)


def object_id_of(frag0):
    assert len(frag0) == ENVELOPE_LEN
    return prims.derive(SESSION_OBJECT_ID, frag0[0:1] + frag0[9:], 8)


def fragments(typ, obj, pad=b"\0"):
    """Split an object into its fragments (§6.4). `pad` fills what follows total_len: zero, or
    something else for a case of non-zero padding."""
    total = len(obj)
    assert 1 <= total
    c = count_for(total)
    assert c <= COUNT_MAX and (typ != 0x16 or c == 1)
    first = FRAGMENT0_ROOM - FRAGMENT_HASH_LEN * (c - 1)
    room = first + FRAGMENT_DATA_LEN * (c - 1)
    body = obj + (pad * (room - total))[: room - total]
    parts = [body[first + FRAGMENT_DATA_LEN * (i - 1): first + FRAGMENT_DATA_LEN * i] for i in range(1, c)]
    hashes = [h_i(typ, i, p) for i, p in enumerate(parts, 1)]
    head = u8(typ) + bytes(8) + u8(0) + u8(c) + u16(total) + b"".join(hashes) + body[:first]
    oid = prims.derive(SESSION_OBJECT_ID, head[0:1] + head[9:], 8)
    f0 = head[:1] + oid + head[9:]
    rest = [u8(typ) + oid + u8(i) + p for i, p in enumerate(parts, 1)]
    return oid, hashes, [f0] + rest


def check_fragment(tag_kind, frag, frag0=None):
    """§6.4 'The order of the checks', steps 2-5, for one fragment; `frag0` is the fragment 0 of a
    checked object (None: unchecked). Gives 'fits', 'held unchecked', 'Malformed' or 'undecryptable'."""
    typ, oid, idx = frag[0], frag[1:9], frag[9]
    if len(frag) != ENVELOPE_LEN or typ not in FRAGMENT_TYPES:
        return "Malformed"
    if typ not in TYPES_FOR_KIND[tag_kind]:
        return "Malformed"                                  # step 2
    if idx > 32 or (typ == 0x16 and idx != 0):
        return "Malformed"                                  # step 3
    if idx == 0:                                            # step 4
        c, total = frag[10], int.from_bytes(frag[11:13], "big")
        if not (1 <= c <= COUNT_MAX) or total < 1 or count_for(total) != c or (typ == 0x16 and c != 1):
            return "Malformed"
        if object_id_of(frag) != oid:
            return "undecryptable"
        if c == 1 and any(frag[13 + total:]):
            return "Malformed"                              # padding of a single fragment
        return "fits"
    if frag0 is None:
        return "held unchecked"                             # step 6: its limits and the shares
    c = frag0[10]
    if oid != frag0[1:9] or typ != frag0[0]:
        return "another object"
    if idx >= c or h_i(typ, idx, frag[10:]) != frag0[13 + FRAGMENT_HASH_LEN * (idx - 1): 13 + FRAGMENT_HASH_LEN * idx]:
        return "undecryptable"                              # step 5
    return "fits"


def assemble(frags):
    """The object from all its fragments, cut to total_len; 'Malformed' if the padding isn't zero."""
    f0 = frags[0]
    c, total = f0[10], int.from_bytes(f0[11:13], "big")
    body = f0[13 + FRAGMENT_HASH_LEN * (c - 1):] + b"".join(f[10:] for f in frags[1:])
    if any(body[total:]):
        return None
    return body[:total]


# ---- the cases ---------------------------------------------------------------------------------

def hx(b):
    return b.hex()


def flip(b, byte, mask=1):
    b = bytearray(b)
    b[byte] ^= mask
    return bytes(b)


def build():
    """Returns (inputs, results): lists of (comment, [(key, value)])."""
    inputs, results = [], []
    epoch = 20446
    tag_key = pattern("tag_key", 32)
    device_id = pattern("device_id", 16)
    seed = pattern("invite seed", 32)
    reply_key = pattern("reply_key", 32)
    zero16 = bytes(16)

    kinds = [
        ("cover_device_tag", "a device tag: tag_key, ctx = device_id, the tag's epoch", 1, tag_key, device_id, epoch, 0x11),
        ("cover_account_tag", "an account tag: the same tag_key, ctx zero", 2, tag_key, zero16, epoch, 0x12),
        ("cover_invite_tag", "an invite tag (a contact request): the seed, epoch 0", 3, seed, zero16, 0, 0x14),
        ("cover_reply_tag", "a reply tag: reply_key, epoch 0", 4, reply_key, zero16, 0, 0x11),
        ("cover_lan_tag", "the LAN tag of an invite bundle: the same seed as the invite tag, another kind", 5, seed, zero16, 0, 0x15),
    ]
    made = {}
    for name, what, kind, secret, ctx, ep, typ in kinds:
        tags = pattern(name + " tags", 40)
        env = u8(typ) + pattern(name + " envelope", ENVELOPE_LEN - 1)
        K, s, payload = cover(kind, secret, ctx, ep, tags, env)
        assert uncover(kind, secret, ctx, ep, tags, payload) == env
        made[name] = (kind, secret, ctx, ep, tags, env, payload)
        inputs.append((f"{name}: {what}", [("case", "text:" + name), ("op", "text:cover"), ("kind", str(kind)),
                       ("secret", hx(secret)), ("ctx", hx(ctx)), ("epoch", str(ep)), ("tags", hx(tags)), ("envelope", hx(env))]))
        results.append((name, [("case", "text:" + name), ("k_s", hx(K[:32])), ("k_e", hx(K[32:])), ("s", hx(s)), ("payload", hx(payload))]))

    # the same envelope in another bundle: one spare slot drawn anew
    kind, secret, ctx, ep, tags, env, _ = made["cover_device_tag"]
    tags2 = tags[:16] + pattern("other slot 2", 8) + tags[24:]
    K, s, payload = cover(kind, secret, ctx, ep, tags2, env)
    inputs.append(("cover_same_envelope_other_slot2: the envelope of cover_device_tag, slot 2 drawn anew",
                   [("case", "text:cover_same_envelope_other_slot2"), ("op", "text:cover"), ("kind", str(kind)), ("secret", hx(secret)),
                    ("ctx", hx(ctx)), ("epoch", str(ep)), ("tags", hx(tags2)), ("envelope", hx(env))]))
    results.append(("", [("case", "text:cover_same_envelope_other_slot2"), ("k_s", hx(K[:32])), ("k_e", hx(K[32:])), ("s", hx(s)), ("payload", hx(payload))]))

    # §13.3a: one other tag in slot 3; a large epoch (past 32 bits, and the largest of 64)
    tags3 = tags[:24] + pattern("other slot 3", 8) + tags[32:]
    extra = [("cover_same_envelope_other_slot3", "the envelope of cover_device_tag, slot 3 drawn anew", kind, secret, ctx, ep, tags3, env),
             ("cover_epoch_2_32", "cover_device_tag's inputs with epoch 2^32", kind, secret, ctx, 1 << 32, tags, env),
             ("cover_epoch_max", "cover_device_tag's inputs with epoch 2^64 - 1", kind, secret, ctx, (1 << 64) - 1, tags, env)]
    for name, what, k, sec, cx, e, tg, en in extra:
        K, s_, payload = cover(k, sec, cx, e, tg, en)
        inputs.append((f"{name}: {what}", [("case", "text:" + name), ("op", "text:cover"), ("kind", str(k)), ("secret", hx(sec)),
                       ("ctx", hx(cx)), ("epoch", str(e)), ("tags", hx(tg)), ("envelope", hx(en))]))
        results.append(("", [("case", "text:" + name), ("k_s", hx(K[:32])), ("k_e", hx(K[32:])), ("s", hx(s_)), ("payload", hx(payload))]))

    # reply_tag from reply_key (M1a §6.6), for the reply_key of cover_reply_tag and one more
    for name, what, rk in [("reply_tag_of_cover_reply_key", "the reply_key of cover_reply_tag", reply_key),
                           ("reply_tag_other", "another reply_key", pattern("other reply_key", 32))]:
        inputs.append((f"{name}: {what}", [("case", "text:" + name), ("op", "text:reply_tag"), ("reply_key", hx(rk))]))
        results.append(("", [("case", "text:" + name), ("reply_tag", hx(reply_tag(rk)))]))

    # taking it off: the right inputs, and one change each
    other_device = pattern("other device_id", 16)
    changes = [
        ("uncover_device_ok", "cover_device_tag", "nothing", None),
        ("uncover_account_ok", "cover_account_tag", "nothing", None),
        ("uncover_invite_ok", "cover_invite_tag", "nothing", None),
        ("uncover_reply_ok", "cover_reply_tag", "nothing", None),
        ("uncover_lan_ok", "cover_lan_tag", "nothing", None),
        ("uncover_slot0_changed", "cover_device_tag", "tags byte 0 xor 01", ("tags", 0)),
        ("uncover_slot1_changed", "cover_device_tag", "tags byte 8 xor 01", ("tags", 8)),
        ("uncover_slot4_changed", "cover_device_tag", "tags byte 39 xor 80", ("tags", 39, 0x80)),
        ("uncover_s_bit", "cover_device_tag", "payload byte 0 xor 01", ("payload", 0)),
        ("uncover_body_bit", "cover_device_tag", "payload byte 200 xor 10", ("payload", 200, 0x10)),
        ("uncover_last_bit", "cover_device_tag", "payload byte 407 xor 80", ("payload", 407, 0x80)),
        ("uncover_day_after", "cover_device_tag", "epoch + 1", ("epoch", 1)),
        ("uncover_day_before", "cover_device_tag", "epoch - 1", ("epoch", -1)),
        ("uncover_kind_account_for_device", "cover_device_tag", "kind 2 (ctx as given)", ("kind", 2)),
        ("uncover_kind_lan_for_invite", "cover_invite_tag", "kind 5", ("kind", 5)),
        ("uncover_kind_invite_for_lan", "cover_lan_tag", "kind 3", ("kind", 3)),
        ("uncover_other_device", "cover_device_tag", "ctx = " + hx(other_device), ("ctx", other_device)),
        ("uncover_ctx_zero_for_device", "cover_device_tag", "ctx zero", ("ctx", zero16)),
        ("uncover_secret_bit", "cover_reply_tag", "secret byte 31 xor 01", ("secret", 31)),
    ]
    for name, base, change, how in changes:
        kind, secret, ctx, ep, tags, env, payload = made[base]
        if how:
            what = how[0]
            if what == "tags":
                tags = flip(tags, how[1], how[2] if len(how) > 2 else 1)
            elif what == "payload":
                payload = flip(payload, how[1], how[2] if len(how) > 2 else 1)
            elif what == "epoch":
                ep += how[1]
            elif what == "kind":
                kind = how[1]
            elif what == "ctx":
                ctx = how[1]
            elif what == "secret":
                secret = flip(secret, how[1])
        got = uncover(kind, secret, ctx, ep, tags, payload)
        inputs.append((f"{name}: take off the payload of {base}, with this change: {change}",
                       [("case", "text:" + name), ("op", "text:uncover"), ("from", "text:" + base), ("change", "text:" + change)]))
        results.append(("", [("case", "text:" + name), ("fits", "text:" + ("yes" if got is not None else "no"))]
                        + ([("envelope", hx(got))] if got is not None else [])))

    # ack_t
    a1, a2 = pattern("ack_secret 1", 16), pattern("ack_secret 2", 16)
    slot_d, slot_d1 = pattern("slot0 day d", 8), pattern("slot0 day d+1", 8)
    for name, what, sec, slot in [("ack_t_day_d", "one envelope's ack_secret under the tag of day d", a1, slot_d),
                                  ("ack_t_day_d1", "the same ack_secret under the tag of day d + 1", a1, slot_d1),
                                  ("ack_t_other_secret", "another envelope under the tag of day d", a2, slot_d)]:
        t, c = ack_t(sec, slot)
        inputs.append((f"{name}: {what}", [("case", "text:" + name), ("op", "text:ack_t"), ("ack_secret", hx(sec)), ("slot0", hx(slot))]))
        results.append(("", [("case", "text:" + name), ("ack_t", hx(t)), ("ack_commit", hx(c))]))

    # the fragment list: objects of each type, and the edges of count
    objects = [
        ("object_setup_contact", 0x13, 7176, "a contact setup, 19 fragments"),
        ("object_contact_request", 0x14, 9326, "a contact request, 25 fragments"),
        ("object_invite_bundle", 0x15, 7185, "an invite bundle, 19 fragments"),
        ("object_reintro_notice", 0x16, 266, "a ReintroNotice, one fragment"),
        ("object_387", 0x13, 387, "387 B: one fragment, full"),
        ("object_388", 0x13, 388, "388 B: two fragments"),
        ("object_765", 0x13, 765, "765 B: two fragments, full"),
        ("object_766", 0x13, 766, "766 B: three fragments"),
        ("object_longest", 0x13, 12483, "12 483 B, the longest: 33 fragments"),
        ("object_one_byte", 0x14, 1, "1 B"),
    ]
    objs = {}
    for name, typ, L, what in objects:
        obj = pattern(name, L)
        oid, hashes, frags = fragments(typ, obj)
        assert len(frags) == count_for(L) and assemble(frags) == obj
        assert all(check_fragment({0x13: 1, 0x14: 3, 0x15: 5, 0x16: 2}[typ], f, frags[0]) == "fits" for f in frags)
        objs[name] = (typ, obj, frags)
        inputs.append((f"{name}: {what}", [("case", "text:" + name), ("op", "text:fragments"), ("type", "%02x" % typ), ("object", hx(obj))]))
        res = [("case", "text:" + name), ("count", str(len(frags))), ("object_id", hx(oid))]
        res += [("h", hx(h)) for h in hashes]
        res += [("fragment", hx(f)) for f in frags]
        results.append(("", res))

    # checks of single fragments against a checked object (§6.4 'The order of the checks')
    typ, obj, frags = objs["object_setup_contact"]
    checks = [
        ("check_fragment_ok", 1, "fragment 5, as it is", 5, None),
        ("check_fragment0_ok", 1, "fragment 0, as it is", 0, None),
        ("check_fragment_bit", 1, "fragment 5, byte 300 xor 01", 5, ("byte", 300)),
        ("check_fragment_type_not_for_tag", 1, "fragment 5 with type 0x14 (byte 0 = 14), under a device tag", 5, ("set", 0, 0x14)),
        ("check_fragment_index_moved", 1, "fragment 5 with index 6 (byte 9 = 06)", 5, ("set", 9, 6)),
        ("check_fragment_index_beyond_count", 1, "fragment 5 with index 19 (byte 9 = 13)", 5, ("set", 9, 19)),
        ("check_fragment_index_33", 1, "fragment 5 with index 33 (byte 9 = 21)", 5, ("set", 9, 33)),
        ("check_fragment0_list_bit", 1, "fragment 0, byte 20 (in the list) xor 01", 0, ("byte", 20)),
        ("check_fragment0_data_bit", 1, "fragment 0, byte 399 xor 01", 0, ("byte", 399)),
        ("check_fragment0_count", 1, "fragment 0 with count 20 (byte 10 = 14)", 0, ("set", 10, 20)),
        ("check_fragment0_total_len", 1, "fragment 0 with total_len 7192 (bytes 11-12 = 1c18): 20 fragments' worth", 0, ("set2", 11, 7192)),
        ("check_setup_under_invite_tag", 3, "fragment 5 under an invite tag (kind 3)", 5, None),
        ("check_setup_under_account_tag", 2, "fragment 5 under an account tag (kind 2)", 5, None),
    ]
    for name, tk, what, i, how in checks:
        f = frags[i]
        if how:
            if how[0] == "byte":
                f = flip(f, how[1])
            elif how[0] == "set":
                f = f[:how[1]] + bytes([how[2]]) + f[how[1] + 1:]
            elif how[0] == "set2":
                f = f[:how[1]] + u16(how[2]) + f[how[1] + 2:]
        got = check_fragment(tk, f, None if i == 0 else frags[0])
        inputs.append((f"{name}: object_setup_contact, {what}, against its fragment 0, tag kind {tk}",
                       [("case", "text:" + name), ("op", "text:check"), ("from", "text:object_setup_contact"), ("tag_kind", str(tk)),
                        ("change", "text:" + what)]))
        results.append(("", [("case", "text:" + name), ("result", "text:" + got)]))

    # an object whose padding isn't zero: its own list fits, the whole is Malformed
    obj = pattern("object_bad_padding", 7000)
    oid, hashes, bad = fragments(0x13, obj, pad=b"\x01")
    assert all(check_fragment(1, f, bad[0]) == "fits" for f in bad) and assemble(bad) is None
    inputs.append(("object_bad_padding: 7 000 B of type 13, padded with 01 bytes instead of zero (19 fragments, each fits its list)",
                   [("case", "text:object_bad_padding"), ("op", "text:fragments"), ("type", "13"), ("object", hx(obj)), ("padding", "01")]))
    results.append(("", [("case", "text:object_bad_padding"), ("count", str(len(bad))), ("object_id", hx(oid))]
                    + [("h", hx(h)) for h in hashes] + [("fragment", hx(f)) for f in bad] + [("result", "text:Malformed")]))
    return inputs, results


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


INPUTS_HEAD = """# M1b §6.4 and §6.7 vectors, the inputs (text `claude/m1b-cover` 492eedd). Generated by
# reference/session/cover_vectors.py. The results are in a file of their own, made by each side apart.
#
# Integers are decimal, bytes hex; `tags` is slots 0 to 4, 8 B each, in order.
#
# op = cover:     K = DERIVE(ENVELOPE_COVER, u8(kind) ‖ secret ‖ ctx ‖ u64_be(epoch), 64); results k_s, k_e, s, payload.
# op = uncover:   the payload of case `from`, taken off with that case's inputs and one `change`
#                 (to tags, payload, epoch, kind, ctx or secret); results fits (yes/no) and the envelope if yes.
# op = reply_tag: reply_tag = DERIVE(INVITE_REPLY, reply_key, 32)[0..8] (M1a §6.6).
# op = ack_t:     ack_t = DERIVE(SESSION_ACK_TAG, ack_secret ‖ slot0, 16), ack_commit = BLAKE3(ack_t)[0..8].
# op = fragments: the object split by §6.4 (padding zero unless `padding` says another byte); results count,
#                 object_id, h_1 .. h_(count-1) in order, the fragments in order, and `result` if the whole isn't valid.
# op = check:     one fragment of case `from`, with one `change`, checked by §6.4's order (steps 2 to 5) against that
#                 object's fragment 0 (a fragment 0 by itself), under a tag of `tag_kind`; result is fits,
#                 Malformed or undecryptable. Step 2 uses the table of §6.7 for the receiving role.
"""

RESULTS_HEAD = """# M1b §6.4 and §6.7 vectors, the results of the Python reference, for reference/vectors/m1b-cover-inputs.kat.
# Kept back until the Rust side has made its own.
"""


def lines(results):
    """Orch's form for comparing by sum: one line for each result, `<case> <name>=<value>`, in the order of
    the inputs, within a case in the header's order; repeated names numbered (h_1 .., fragment_0 ..)."""
    out = []
    for _, kv in results:
        case = kv[0][1].removeprefix("text:")
        n = {"h": 1, "fragment": 0}
        for k, v in kv[1:]:
            if k in n:
                i = n[k]
                n[k] = i + 1
                k = f"{k}_{i}"
            out.append(f"{case} {k}={v.removeprefix('text:')}")
    return "".join(l + "\n" for l in out)


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ip = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "vectors", "m1b-cover-inputs.kat")
    rp = sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "..", "transcripts", "m1b-cover", "m1b-cover-results.kat")
    inputs, results = build()
    write(ip, INPUTS_HEAD, inputs)
    write(rp, RESULTS_HEAD, results)
    assert [kv[0] for _, kv in inputs] == [kv[0] for _, kv in results]
    with open(os.path.splitext(rp)[0] + ".txt", "w", encoding="utf-8", newline="\n") as f:
        f.write(lines(results))
    print(len(inputs), "cases;", ip, rp)


if __name__ == "__main__":
    main()

"""The 16-byte words of M5c-blocking.md, from §3.1 and §3.3 alone: first built from 814ce468,
the labels, kinds and byte order then set to what 3017f557 says.

Key word (§3.1): 2 bits for the kind and 30 bits drawn at random, under a mask, and a tag of 12 B:
    tag  = keyed_hash(derive_key(KEY_TAG,  key_secret), the 4 bytes)[..12]
    mask = keyed_hash(derive_key(KEY_MASK, key_secret), tag)[..4]

Readings (the text doesn't say; each is a question in the report):
- K-1 "the 4 bytes" under the tag are the plain ones (kind and random), not the masked ones: the mask
  is made from the tag, so a tag over the masked bytes would go round in a circle.
- K-2 the 4 bytes are u32 big-endian (M0's rule), the kind in the top 2 bits: plain = kind << 30 | r.
- K-3 the word is masked 4 bytes ‖ tag 12 bytes, in that order.
- K-4 kinds: 0 given, 1 public; 2 and 3 "are for later and count as made up" (3017f557).
- K-5 the labels: hushpeer/v1/invite/key-tag and …/key-mask (3017f557; 814ce468 named them only).
  K-1 to K-3 are what 3017f557 says too.
- K-6 derive_key = BLAKE3 derive-key mode with the label as context, 32 B (M0 §2.8);
  keyed_hash = BLAKE3 keyed mode.

Introduction word (§3.3): keyed_hash(derive_key(INTRO, V's and Clara's secret),
    day ‖ n ‖ account, or zeros)[..16]
- I-1 day = u32 big-endian days since 1970-01-01 UTC; n = u8; account 32 B, or 32 zero bytes.
- I-2 the label INTRO: placeholder.
"""
from __future__ import annotations

import hmac
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "session"))
import prims  # noqa: E402

LABEL_KEY_TAG = "hushpeer/v1/invite/key-tag"
LABEL_KEY_MASK = "hushpeer/v1/invite/key-mask"
LABEL_INTRO = "hushpeer/v1/block/intro"            # placeholder (I-2)

KINDS = {0: "given", 1: "public"}           # 2 and 3: for later, made up


def derive_key(label, secret):
    return prims.derive(label, secret, 32)


def _tag(key_secret, plain4):
    return prims.keyed_hash(derive_key(LABEL_KEY_TAG, key_secret), plain4)[:12]


def _mask(key_secret, tag):
    return prims.keyed_hash(derive_key(LABEL_KEY_MASK, key_secret), tag)[:4]


def make_word(key_secret, kind, r30):
    assert len(key_secret) == 32 and 0 <= kind < 4 and 0 <= r30 < 1 << 30
    plain = ((kind << 30) | r30).to_bytes(4, "big")
    tag = _tag(key_secret, plain)
    masked = bytes(a ^ b for a, b in zip(plain, _mask(key_secret, tag)))
    return masked + tag


def read_word(key_secret, word):
    """(kind, r30) of a real word, or None for a made-up one (or a word of another length)."""
    if len(word) != 16:
        return None
    masked, tag = word[:4], word[4:]
    plain = bytes(a ^ b for a, b in zip(masked, _mask(key_secret, tag)))
    if not hmac.compare_digest(_tag(key_secret, plain), tag):
        return None
    v = int.from_bytes(plain, "big")
    if v >> 30 not in KINDS:
        return None
    return v >> 30, v & ((1 << 30) - 1)


def intro_word(pair_secret, day, n, account=None):
    assert len(pair_secret) == 32 and 0 <= n < 256
    body = day.to_bytes(4, "big") + bytes([n]) + (account if account is not None else bytes(32))
    return prims.keyed_hash(derive_key(LABEL_INTRO, pair_secret), body)[:16]


def read_intro(pair_secret, word, today, account, intro_for=7, a_day=10):
    """(day, n, named) if the word is one of this friend's, of the last `intro_for` days (today
    included), for this account or for nobody; else None."""
    for day in range(today, today - intro_for, -1):
        for n in range(a_day):
            for acc in (account, None):
                if hmac.compare_digest(intro_word(pair_secret, day, n, acc), word):
                    return day, n, acc is not None
    return None

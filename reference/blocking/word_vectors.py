"""Ten key words (M5c §3.1) from given inputs, by the readings of word.py, and what reading them
gives. Then two refusals for each: one bit changed, and the same word under another secret.

    python word_vectors.py [results_path]

Inputs (for the other side to use):
    secret A = 00 01 02 ... 1f          secret B = 20 21 ... 3f       (32 B each)
    cases: (secret, kind, r30) as in CASES below
Labels: "hushpeer/v1/invite/key-tag", "hushpeer/v1/invite/key-mask" (3017f557). Words of kind 2
and 3 have a good tag but are read as made up.
"""
import sys

import word as W

SA = bytes(range(32))
SB = bytes(range(0x20, 0x40))

CASES = [
    ("w01", SA, 0, 0),
    ("w02", SA, 0, 1),
    ("w03", SA, 0, (1 << 30) - 1),
    ("w04", SA, 1, 0x12345678 & ((1 << 30) - 1)),
    ("w05", SA, 2, 0x0ABCDEF0 & ((1 << 30) - 1)),
    ("w06", SA, 3, 0x2AAAAAAA),
    ("w07", SB, 0, 0),
    ("w08", SB, 1, 0x15555555),
    ("w09", SB, 2, 123456789),
    ("w10", SB, 3, (1 << 30) - 1),
]


def main():
    lines = []
    for name, sec, kind, r in CASES:
        w = W.make_word(sec, kind, r)
        plain = ((kind << 30) | r).to_bytes(4, "big")
        tag = w[4:]
        lines += [f"{name} secret={'A' if sec == SA else 'B'}",
                  f"{name} kind={kind}",
                  f"{name} r30={r}",
                  f"{name} plain={plain.hex()}",
                  f"{name} tag={tag.hex()}",
                  f"{name} mask={W._mask(sec, tag).hex()}",
                  f"{name} word={w.hex()}"]
        want = (kind, r) if kind in W.KINDS else None
        assert W.read_word(sec, w) == want
        flipped = bytes([w[0] ^ 0x01]) + w[1:]
        assert W.read_word(sec, flipped) is None
        other = SB if sec == SA else SA
        assert W.read_word(other, w) is None
        lines += [f"{name} read={kind},{r}" if want else f"{name} read=refused (kind {kind})",
                  f"{name} bit0_flipped={flipped.hex()} read=refused",
                  f"{name} other_secret read=refused"]
    text = "\n".join(lines) + "\n"
    sys.stdout.write(text)
    if len(sys.argv) > 1:
        with open(sys.argv[1], "w", encoding="ascii", newline="\n") as fh:
            fh.write(text)


if __name__ == "__main__":
    main()

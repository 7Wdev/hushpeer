"""Ten introduction words and ten INTRO_TAGs (M5c §3.3 of 97f676f3), from given inputs.

    python intro_vectors.py [results_path]

Labels: placeholders, since §3.3 names INTRO_WORD and INTRO_TAG only:
    "hushpeer/v1/invite/intro-word", "hushpeer/v1/invite/intro-tag".
Inputs:
    reintro secret R1 = 40 41 ... 5f, R2 = 60 61 ... 7f; V's id V1 = a0 a1 ... bf, V2 = c0 ... df;
    Nora's id N = e0 e1 ... ff, or none (32 zero bytes); tag_key K1 = 10 11 ... 2f, K2 = 30 ... 4f.
"""
import sys

import word as W

R1, R2 = bytes(range(0x40, 0x60)), bytes(range(0x60, 0x80))
V1, V2 = bytes(range(0xA0, 0xC0)), bytes(range(0xC0, 0xE0))
N = bytes(range(0xE0, 0x100))
K1, K2 = bytes(range(0x10, 0x30)), bytes(range(0x30, 0x50))
DAY = 20817                                  # 2026-12-30

WORDS = [
    ("i01", R1, V1, DAY, 0, None),
    ("i02", R1, V1, DAY, 0, N),
    ("i03", R1, V1, DAY, 9, N),
    ("i04", R1, V1, DAY - 6, 3, None),
    ("i05", R1, V2, DAY, 0, None),             # another V, the same pair secret
    ("i06", R2, V1, DAY, 0, None),
    ("i07", R2, V2, 0, 0, None),
    ("i08", R2, V2, 0xFFFFFFFF, 9, N),
    ("i09", R1, V1, 19358, 5, N),              # 2023-01-01
    ("i10", R2, V1, DAY + 1, 1, N),
]
TAGS = [("t01", K1, DAY), ("t02", K1, DAY - DAY % 7), ("t03", K1, DAY - DAY % 7 + 6),
        ("t04", K1, DAY - DAY % 7 + 7), ("t05", K1, 0), ("t06", K1, 6), ("t07", K1, 7),
        ("t08", K2, DAY), ("t09", K2, 0xFFFFFFFF), ("t10", K2, 19358)]
NAMES = {R1: "R1", R2: "R2", V1: "V1", V2: "V2", K1: "K1", K2: "K2"}


def main():
    lines = []
    for name, r, v, day, n, acc in WORDS:
        w = W.intro_word(r, v, day, n, acc)
        lines += [f"{name} secret={NAMES[r]} v={NAMES[v]} day={day} n={n} account={'N' if acc else 'zeros'}",
                  f"{name} input={(v + day.to_bytes(4, 'big') + bytes([n]) + (acc or bytes(32))).hex()}",
                  f"{name} word={w.hex()}"]
        if day >= 6:
            assert W.read_intro(r, v, w, day, acc or N) == (day, n, acc is not None)
            other = V2 if v == V1 else V1
            assert W.read_intro(r, other, w, day, acc or N) is None      # not for another V
    for name, k, day in TAGS:
        lines += [f"{name} tag_key={NAMES[k]} day={day} week={day // 7}",
                  f"{name} tag={W.intro_tag(k, day).hex()}"]
    text = "\n".join(lines) + "\n"
    sys.stdout.write(text)
    if len(sys.argv) > 1:
        with open(sys.argv[1], "w", encoding="ascii", newline="\n") as fh:
            fh.write(text)


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Generates the M1 conversation scripts (docs/spec/M1b-session.md §13.2) into this directory.

Scripts are inputs shared by the Rust session layer and the independent reference: they are not
code of either. Run from this directory with `python3 -I gen.py`. The generator tracks only what
it needs to number envelopes (§13.2 `<ref>`): it assumes short texts (inline, one envelope per
recipient session), contact setups of 7 fragments and invite setups of 13, two content chunks for
the 600-byte texts of the `pointer_*` scripts, and no setup re-sends except where a script waits
`SETUP_RESEND` on purpose.

M4c (suite 0x02, docs/spec/M4c-crypto.md; S7 §9.3, §9.7): a contact setup is 7 184 B = 19 fragments
and an invite setup's contact request 9 310 B = 24 fragments (were 7 and 13). With the cover
(2026-12-24, M1b §6.4): 7 176 B = 19 and 9 326 B = 25. A re-send repeats the
fragments of the setup that was actually sent. Three scripts are new: `rekey_two_epochs`,
`rekey_loss_reorder` and `late_epoch29_after_31` (M4c spec §3 item 9).
"""

import os
import random

HERE = os.path.dirname(os.path.abspath(__file__))
MIN = 60_000
SETUP_RESEND = 10 * MIN
CONTACT_SETUP_FRAGMENTS = 19   # 7 176 B: 387 B in the first, 378 in each other
INVITE_SETUP_FRAGMENTS = 25    # 9 326 B


def h(b):
    return b.hex()


ACC = {"A": bytes([0xA1]) * 32, "B": bytes([0xB2]) * 32}
DEVICES = {
    "A1": ("A", bytes([0x11]) * 16, bytes([0x21]) * 32, 1, bytes([0x31]) * 32),
    "A2": ("A", bytes([0x12]) * 16, bytes([0x22]) * 32, 1, bytes([0x32]) * 32),
    "B1": ("B", bytes([0x13]) * 16, bytes([0x23]) * 32, 7, bytes([0x33]) * 32),
    "B2": ("B", bytes([0x14]) * 16, bytes([0x24]) * 32, 3, bytes([0x34]) * 32),
}


class S:
    def __init__(self, name, seed, devices, now=1_764_000_000_000, rule5=True):
        self.name, self.seed, self.devs, self.t = name, seed, devices, now
        self.lines = ["hushpeer-m1-script 1", f"name {name}", f"seed {seed}", f"now {now}"]
        if not rule5:
            self.lines.append("rule5 off")
        for d in devices:
            a, did, dik, spk_id, spk = DEVICES[d]
            self.lines.append(f"device {d} account {h(ACC[a])} device_id {h(did)} dik_seed {h(dik)} spk_id {spk_id} spk_seed {h(spk)}")
        self.n = 0  # envelopes emitted so far
        self.sendable = set()  # (from, to) pairs with a session that can send
        self.initiated = {}  # (from, to) -> time of the last setup emission, until a reply is received
        self.setup_frags = {}  # (from, to) -> number of fragments of that setup

    def at(self, dt=1):
        self.t += dt
        return self.t

    def _emit(self, k):
        refs = list(range(self.n, self.n + k))
        self.n += k
        return refs

    def setup(self, a, b, invite=False):
        t = self.at()
        if invite:
            psk = bytes([0x5A]) * 32
            body = bytes([2, 1]) + ACC[DEVICES[a][0]] + bytes(99 - 34) + bytes([0x7E]) * 32 + bytes(936 - 131)  # RequestBody suite 0x02 (M4c D4), its reply key at 99
            self.lines.append(f"{t} invite_setup {a} {b} psk {h(psk)} body {h(body)}")
            refs = self._emit(INVITE_SETUP_FRAGMENTS)
        else:
            self.lines.append(f"{t} setup {a} {b}")
            refs = self._emit(CONTACT_SETUP_FRAGMENTS)
        self.setup_frags[(a, b)] = len(refs)
        self.sendable.add((a, b))
        self.initiated[(a, b)] = t
        return refs

    def established(self, a, b):
        """`b` has processed `a`'s setup: `b` can now send to `a`."""
        self.sendable.add((b, a))

    def replied(self, a, b):
        """`a` decrypted a message from `b`: `a`'s initiated session is established."""
        self.initiated.pop((a, b), None)

    def send(self, frm, acc, text, chunks=0):
        t = self.at()
        self.lines.append(f"{t} send {frm} {h(ACC[acc])} text {h(text.encode())}")
        out = {}
        recips = [d for d in self.devs if d != frm and (DEVICES[d][0] == acc or DEVICES[d][0] == DEVICES[frm][0])]
        recips.sort(key=lambda d: (ACC[DEVICES[d][0]], DEVICES[d][1]))
        chunk_refs = self._emit(chunks) if chunks and any((frm, r) in self.sendable for r in recips) else []
        for r in recips:
            if (frm, r) in self.sendable:
                refs = []
                since = t - self.initiated.get((frm, r), t)
                # the copy goes after a drawn time, up to a quarter more (M1b §6.7)
                assert not SETUP_RESEND <= since < SETUP_RESEND * 5 // 4, self.name
                if since >= SETUP_RESEND * 5 // 4:
                    refs += self._emit(self.setup_frags[(frm, r)])
                    self.initiated[(frm, r)] = t
                refs += self._emit(1)
                out[r] = refs
        return out, chunk_refs

    def deliver(self, ref, to, dt=1):
        self.lines.append(f"{self.at(dt)} deliver {ref} {to}")

    def drop(self, ref):
        self.lines.append(f"{self.at(0)} drop {ref}")

    def tick(self, d, dt):
        self.lines.append(f"{self.at(dt)} tick {d}")

    def write(self):
        with open(os.path.join(HERE, self.name + ".hps"), "w", encoding="utf-8", newline="\n") as f:
            f.write("\n".join(self.lines) + "\n")


def pair(s, a="A1", b="B1", invite=False):
    for r in s.setup(a, b, invite):
        s.deliver(r, b)
    s.established(a, b)


def chat(s, rounds, a="A1", b="B1", burst=(1, 1), shuffle=None, dup=0.0, loss=0.0, rng=None):
    """Alternating bursts; returns nothing. With `shuffle`, deliveries are reordered within that window."""
    rng = rng or random.Random(s.seed)
    pending = []
    for i in range(rounds):
        for who, other in ((a, b), (b, a)):
            for k in range(rng.randint(*burst)):
                out, _ = s.send(who, DEVICES[other][0], f"{who} {i}.{k}")
                for r in out.get(other, []):
                    pending.append((r, other))
        if shuffle:
            # deliver what is older than the window, in random order within it
            while len(pending) > shuffle:
                j = rng.randrange(min(len(pending), shuffle))
                r, to = pending.pop(j)
                if rng.random() >= loss:
                    s.deliver(r, to)
                    if rng.random() < dup:
                        s.deliver(r, to)
        else:
            for r, to in pending:
                if rng.random() >= loss:
                    s.deliver(r, to)
                    if rng.random() < dup:
                        s.deliver(r, to)
            pending = []
    rng.shuffle(pending)
    for r, to in pending:
        s.deliver(r, to)
    s.replied(a, b)


def main():
    out = []
    s = S("inorder_chat", 1, ["A1", "B1"]); pair(s); chat(s, 30); out.append(s)
    s = S("one_sided_burst", 2, ["A1", "B1"]); pair(s)
    for i in range(160):
        o, _ = s.send("A1", "B", f"burst {i}")
        s.deliver(o["B1"][0], "B1")
    chat(s, 10); out.append(s)
    s = S("burst_reversed", 3, ["A1", "B1"]); pair(s)
    refs = [s.send("A1", "B", f"r {i}")[0]["B1"][0] for i in range(120)]
    for r in reversed(refs):
        s.deliver(r, "B1")
    chat(s, 5); out.append(s)
    s = S("reorder_window50_epochs", 4, ["A1", "B1"]); pair(s); chat(s, 150, burst=(1, 3), shuffle=50); out.append(s)
    s = S("duplicates", 5, ["A1", "B1"]); pair(s); chat(s, 60, dup=1.0); out.append(s)
    s = S("duplicates_and_reorder", 6, ["A1", "B1"]); pair(s); chat(s, 100, burst=(1, 2), shuffle=20, dup=0.3); out.append(s)
    for i, loss in enumerate([0.1, 0.2, 0.35, 0.5]):
        s = S(f"loss_{int(loss * 100)}pct", 10 + i, ["A1", "B1"]); pair(s); chat(s, 200, burst=(1, 3), loss=loss); out.append(s)
    s = S("loss_and_reorder", 14, ["A1", "B1"]); pair(s); chat(s, 200, burst=(1, 3), shuffle=50, loss=0.2, dup=0.05); out.append(s)
    # both sides start at once and keep replying (C5)
    s = S("simultaneous_start", 15, ["A1", "B1"])
    ra = s.setup("A1", "B1"); rb = s.setup("B1", "A1")
    for r in ra:
        s.deliver(r, "B1")
    for r in rb:
        s.deliver(r, "A1")
    chat(s, 40); s.replied("B1", "A1"); out.append(s)
    # messages arrive before the setup completes (held, §6.5)
    s = S("held_before_setup", 16, ["A1", "B1"])
    frags = s.setup("A1", "B1"); s.established("A1", "B1")
    early = [s.send("A1", "B", f"early {i}")[0]["B1"][0] for i in range(5)]
    for r in early:
        s.deliver(r, "B1")
    for r in frags:
        s.deliver(r, "B1")
    chat(s, 10); out.append(s)
    # the setup is lost; after SETUP_RESEND the next send carries it again (§3.7 rule 5)
    s = S("setup_resend", 17, ["A1", "B1"])
    s.setup("A1", "B1")
    first = s.send("A1", "B", "first")[0]["B1"]
    s.at(SETUP_RESEND * 5 // 4)
    second = s.send("A1", "B", "after resend")[0]["B1"]
    for r in second:
        s.deliver(r, "B1")
    for r in first:
        s.deliver(r, "B1")
    s.established("A1", "B1"); chat(s, 5); out.append(s)
    # skipped-key limit: 2001 messages skipped, then within the limit
    s = S("skip_limit", 18, ["A1", "B1"], rule5=False); pair(s)
    refs = [s.send("A1", "B", f"s {i}")[0]["B1"][0] for i in range(2003)]
    s.deliver(refs[2002], "B1")   # needs 2002 skips: rejected
    s.deliver(refs[1999], "B1")   # needs 1999 skips: accepted
    s.deliver(refs[2002], "B1")   # now within the limit
    s.deliver(refs[5], "B1")      # from the skipped store
    chat(s, 3); out.append(s)
    # a skipped key expires after 30 days (§5.9)
    s = S("skipped_expiry", 19, ["A1", "B1"]); pair(s)
    refs = [s.send("A1", "B", f"x {i}")[0]["B1"][0] for i in range(4)]
    s.deliver(refs[3], "B1")
    s.tick("B1", 31 * 24 * 60 * MIN)
    s.deliver(refs[1], "B1")      # expired: undecryptable
    chat(s, 3); out.append(s)
    # a 600-byte text goes as a pointer with two content chunks (§7.2), chunks before and after
    s = S("pointer_content", 20, ["A1", "B1"]); pair(s)
    o, ch = s.send("A1", "B", "P" * 600, chunks=2)
    s.deliver(ch[0], "B1"); s.deliver(o["B1"][0], "B1"); s.deliver(ch[1], "B1")
    chat(s, 3)
    o, ch = s.send("B1", "A", "Q" * 600, chunks=2)
    s.deliver(o["A1"][0], "A1"); s.deliver(ch[1], "A1"); s.deliver(ch[0], "A1")
    chat(s, 3); out.append(s)
    # invite mode (§3.4 via a contact request)
    s = S("invite_mode", 21, ["A1", "B1"]); pair(s, invite=True); chat(s, 20); out.append(s)
    # two accounts with two devices each: fan-out to every device and to own devices (§7.2)
    s = S("multi_device_fanout", 22, ["A1", "A2", "B1", "B2"])
    for a, b in [("A1", "B1"), ("A1", "B2"), ("A1", "A2"), ("A2", "B1"), ("A2", "B2"), ("B1", "B2")]:
        pair(s, a, b)
    rng = random.Random(22)
    for i in range(60):
        frm = rng.choice(["A1", "A2", "B1", "B2"])
        acc = "B" if DEVICES[frm][0] == "A" else "A"
        o, _ = s.send(frm, acc, f"{frm} says {i}")
        dels = [(r, to) for to, rs in o.items() for r in rs]
        rng.shuffle(dels)
        for r, to in dels:
            s.deliver(r, to)
    out.append(s)
    # one message held back while the post-quantum ratchet advances several epochs, delivered last
    s = S("late_across_epochs", 23, ["A1", "B1"]); pair(s)
    late = s.send("A1", "B", "held back")[0]["B1"][0]
    chat(s, 200, burst=(1, 3))
    s.deliver(late, "B1")
    chat(s, 3); out.append(s)
    # M4c (spec §3 item 9): the HQC rekey of the Braid in epochs 30, 60, ...
    # two rekey epochs crossed (the Braid reaches epoch 61 or more)
    s = S("rekey_two_epochs", 24, ["A1", "B1"]); pair(s); chat(s, 480, burst=(1, 3)); out.append(s)
    # loss, reordering and duplicates through the first rekey epoch: plain rounds up to about
    # epoch 29, then a lossy, reordering phase that covers the whole of epoch 30, then plain again
    s = S("rekey_loss_reorder", 25, ["A1", "B1"]); pair(s)
    chat(s, 200, burst=(1, 3), rng=random.Random(2500))
    chat(s, 160, burst=(1, 3), shuffle=8, loss=0.2, dup=0.05, rng=random.Random(2501))
    chat(s, 40, burst=(1, 3), rng=random.Random(2502)); out.append(s)
    # A1's messages of the rounds around epoch 29 are held back and delivered after epoch 31 or later
    s = S("late_epoch29_after_31", 26, ["A1", "B1"]); pair(s)
    chat(s, 170, burst=(1, 3))
    held = []
    for i in range(40):
        held.append(s.send("A1", "B", f"held {i}")[0]["B1"][0])
        chat(s, 1, burst=(1, 2), rng=random.Random(2600 + i))
    chat(s, 60, burst=(1, 3), rng=random.Random(2699))
    for r in held:
        s.deliver(r, "B1")
    chat(s, 3, rng=random.Random(2700)); out.append(s)
    for s in out:
        s.write()
    print(len(out), "scripts")


if __name__ == "__main__":
    main()

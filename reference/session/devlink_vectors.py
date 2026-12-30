"""Runs the M5a device-link scenarios and writes ../vectors/m5a-devlink.kat.

Usage: python devlink_vectors.py            (deterministic; prints one line per scenario)

Every message is written as `msg_type ‖ body`, with the sealed phase's counter, nonce,
associated data and plaintext; every key derived along the way; every value drawn from the
DRBGs (so a Rust test can inject them); and the events each side reports. Format: M0 §9.2 KAT
records (`name = hex`, `text:` for text, `int:` for numbers).
"""

import os
import sys

if "--heard-ahead" in sys.argv:             # kind 28 as an Op record kind too
    os.environ["HP_HEARD_AHEAD"] = "1"

import devlink as D
import prims
import sync_wire as W
from devlink_sm import E, N, pattern, E_DEVICE, N_DEVICE

C_DEVICE = pattern(0x0C, 16)                  # a third own device

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.normpath(os.path.join(HERE, "..", "vectors", "m5a-devlink.kat"))
T0 = 1_766_000_000_000                       # a fixed start time (ms)
BIG = 4096                                   # sealed messages above this are written with a SHA3-256
HINTS = [(4, bytes([127, 0, 0, 1]), 47001), (6, bytes(15) + b"\x01", 47001)]   # loopback only


# --- synthetic content (§7.3 sizes and framing; meaning is hp-identity's) -------------------------

def state_records(labels=None):
    """`labels`: the DeviceLabel rows as (device_id, label); default one row, "work laptop"."""
    r = D.record
    labels = labels or [(pattern(20, 16), b"work laptop")]
    recs = [
        r(1, pattern(1, 32)),                         # RootSeed
        r(2, pattern(2, 16513)),                      # OwnManifest (suite 0x02, two devices: size as one, synthetic)
        r(3, pattern(3, 6860)),                       # OwnPrekey (E)
        r(4, D.u64(0) + pattern(4, 342)),             # OwnAks (current set)
        r(12, bytes([1, 1])),                         # Setting: read receipts on
        r(12, bytes([3]) + D.u32(0)),                 # Setting: default disappearing off
        r(17, D.u64(7)),                              # SyncClock
        # SyncLww (§7.3 row 18) and SyncGone (row 22), right after them in sorted order
        *sync_records(),
    ] + [r(20, d + bytes([len(lb)]) + lb.ljust(32, b"\0") + D.u64(T0)) for d, lb in labels]   # DeviceLabel
    return recs


SYNC_X = pattern(0x58, 32)                    # a contact's account_id
SYNC_DEV = pattern(0xE0, 16)                  # the own device that made the ops
SYNC_BLOCK_KEY = SYNC_X + D.u64(5) + SYNC_DEV  # Q-S17: account_id ‖ counter ‖ device_id of the Block
DV_UNBLOCK_KEY = SYNC_BLOCK_KEY                # the transferred kind 6 row's key (its Block's key)


SYNC_S = pattern(0x53, 32)                    # the Block's S (never zero)


def block_op(account, blocked_ms, source, S, counter, device):
    """M5c-layouts §4 kind 5 with its header: account ‖ blocked_ms ‖ source ‖ again (0) ‖ S ‖
    told_count (0) ‖ 8 free places."""
    body = account + D.u64(blocked_ms) + D.u8(source) + D.u8(0) + S + D.u8(0) + bytes(128)
    return W.encode_op(5, counter, device, body)


def came_op(account, at_ms, number, counter, device):
    """Kind 23: a given key (way 1): by = the number ‖ 28 zero bytes; day, n and named zero."""
    body = account + D.u64(at_ms) + D.u8(1) + D.u32(number) + bytes(28) + bytes(6)
    return W.encode_op(23, counter, device, body)


def sync_bodies():
    """The synthetic sync bodies, by vector name: a ContactPrekey row (48 B key), the Unblock that
    names Block (5, SYNC_DEV) (56 B key), one SyncGone, and (DEVLINK_VERSION 3, M5c-layouts §6) the
    Block itself and a Came as Op records."""
    return {
        "devrec_sync_lww_prekey": (18, D.encode_sync_lww(2, SYNC_X + pattern(0xD1, 16), 3, SYNC_DEV, 0)),
        "devrec_sync_lww_unblock": (18, D.encode_sync_lww(6, SYNC_BLOCK_KEY, 6, SYNC_DEV, 0, (5, SYNC_DEV))),
        "devrec_sync_gone": (22, D.encode_sync_gone(4, pattern(0x4B, 8), 2, SYNC_DEV)),
        "devrec_op_block": (24, block_op(SYNC_X, T0, 1, SYNC_S, 5, SYNC_DEV)),
        "devrec_op_came": (24, came_op(SYNC_X, T0 - 1000, 0x123, 4, SYNC_DEV)),
    }


def sync_records():
    """SyncLww, then SyncGone (sorted), then the Op records (by kind and key: 5 before 23)."""
    b = sync_bodies()
    return ([D.record(*b[n]) for n in ("devrec_sync_lww_prekey", "devrec_sync_lww_unblock", "devrec_sync_gone")]
            + [D.record(22, D.encode_sync_gone(6, pattern(0x6B, 8), 4, SYNC_DEV))]
            + [D.record(*b[n]) for n in ("devrec_op_block", "devrec_op_came")])


def part_records(kat):
    """The §7.3 record vectors by name: record = kind (1) ‖ ver (1) ‖ len (4) ‖ body."""
    kat.add("===== record vectors (§7.3 rows 18, 22, 23 and 24; Q-S17, orch 2026-12-18 and 2026-12-21; "
            "DEVLINK_VERSION 3, M5c-layouts §6)", part="records")
    for name, (kind, body) in sync_bodies().items():
        D.check_record_body(D.record(kind, body))
        kat.add(None, name=name, record_kind=kind, body_len=len(body), record=D.record(kind, body))
    kat.add("LinkedBy (kind 23): E's own device_id, the very next record after OwnManifest; counted in End",
            name="devrec_linked_by", record_kind=D.REC_LINKED_BY, body_len=16, record=D.record(D.REC_LINKED_BY, E_DEVICE))
    kat.add("an input of these vectors: the new manifest's device list, which N checks LinkedBy against. The "
            "reference's OwnManifest body is synthetic, so the list is given here; the Rust side reads it from "
            "the real manifest. Scenario linked_by_third_device_same_label uses E, C, N",
            manifest_device_e=E_DEVICE, manifest_device_n=N_DEVICE, manifest_device_c=C_DEVICE)


def pat_x(seed, n):
    """The Rust side's input pattern: byte i = rotl8(((i·31) + seed) mod 256, 3) XOR (i >> 8)."""
    rot = lambda x: ((x << 3) | (x >> 5)) & 0xFF   # noqa: E731
    return bytes(rot(((i * 31) + seed) % 256) ^ (i >> 8) for i in range(n))


def cross_bodies():
    """The four record vectors built from the Rust side's inputs (orch, 2026-12-18). Version 3: the
    Block is an Op record (24), with one new input, its S = pat(0x53, 32)."""
    key = pat_x(0x41, 32) + D.u64(98) + pat_x(0x4D, 16)
    return {
        "devrec_op_block": (24, block_op(pat_x(0x41, 32), 1770000000013, 2, pat_x(0x53, 32), 98, pat_x(0x4D, 16))),
        "devrec_sync_lww_unblock": (18, D.encode_sync_lww(6, key, 100, pat_x(0x4C, 16), 1770000000012,
                                                          (98, pat_x(0x4D, 16)))),
        "devrec_sync_gone": (22, D.encode_sync_gone(6, pat_x(0x4F, 8), 102, pat_x(0x50, 16))),
        "devrec_sync_lww_prekey": (18, D.encode_sync_lww(2, pat_x(0x42, 48), 101, pat_x(0x4E, 16), 0)),
    }


def part_cross(kat):
    kat.add("===== cross record vectors from the Rust side's inputs (pat: rotl8(((i*31)+seed) mod 256, 3) "
            "xor (i >> 8)); bodies compared, framing ver 0x03", part="cross_records")
    for name, (kind, body) in cross_bodies().items():
        D.check_record_body(D.record(kind, body))
        kat.add(None, name=name, record_kind=kind, body_len=len(body), body=body, record=D.record(kind, body))


def history_records(n_conv=3, per_conv=400, body_len=400):
    recs = []
    for c in range(n_conv):
        conv = bytes([0x70 + c]) * 16
        recs.append(D.record(1, conv + b"\x01" + bytes([0xB0 + c]) * 32 + D.u32(0)))
    for i in range(per_conv):
        for c in range(n_conv):
            conv = bytes([0x70 + c]) * 16
            body = f"message {i} in conversation {c} ".encode().ljust(body_len, b".")
            msg = (conv + D.u64(i * 16 + c) + bytes([0xB0 + c]) * 32 + bytes([0x11]) * 16 + D.u64(T0 - i * 1000)
                   + D.u64(T0 - i * 1000 + 50) + b"\x01" + b"\x02" + b"\x03" + b"\x00" + D.u64(0) + D.u64(0)
                   + D.u64(i) + D.u32(len(body)) + body)
            recs.append(D.record(2, msg))
    return recs


def history_records_long(n_conv=2, per_conv=40, long_len=65_000, part=61_000):
    """Like history_records, but every message but each third has a body of long_len: a `Message`
    with its first `part` bytes, then one `MessageMore` with the rest (§7.3; a Sealed holds 60 KiB)."""
    recs = []
    for c in range(n_conv):
        conv = bytes([0x70 + c]) * 16
        recs.append(D.record(1, conv + b"\x01" + bytes([0xB0 + c]) * 32 + D.u32(0)))
    for i in range(per_conv):
        for c in range(n_conv):
            conv = bytes([0x70 + c]) * 16
            mid = D.u64(i * 16 + c)
            blen = 400 if i % 3 == 2 else long_len
            body = f"message {i} in conversation {c} ".encode().ljust(blen, b".")
            first = body if blen <= part else body[:part]
            msg = (conv + mid + bytes([0xB0 + c]) * 32 + bytes([0x11]) * 16 + D.u64(T0 - i * 1000)
                   + D.u64(T0 - i * 1000 + 50) + b"\x01" + b"\x02" + b"\x03" + b"\x00" + D.u64(0) + D.u64(0)
                   + D.u64(i) + D.u32(blen) + first)
            recs.append(D.record(2, msg))
            if blen > part:
                recs.append(D.record(3, conv + mid + D.u32(part) + body[part:]))
    return recs


# --- network ------------------------------------------------------------------------------------

class Net:
    def __init__(self, name, e, n):
        self.name, self.e, self.n = name, e, n
        self.queue = []          # (to, link, msg_type, body)
        self.log = []            # (from, link, msg_type, body)
        self.now = T0

    def send(self, frm, outs):
        for link, mt, body in outs:
            to = "N" if frm == "E" else "E"
            if link.startswith("x"):              # an attacker's link: messages to it are logged, not delivered
                to = "X"
            self.log.append((frm, link, mt, body))
            self.queue.append((to, link, mt, body))

    def inject(self, frm, link, mt, body, to):
        self.log.append((frm, link, mt, body))
        self.queue.append((to, link, mt, body))

    def step(self):
        to, link, mt, body = self.queue.pop(0)
        if to == "E":
            self.send("E", self.e.recv(link, mt, body, self.now))
        elif to == "N":
            self.send("N", self.n.recv(link, mt, body, self.now))

    def run(self, limit=None):
        k = 0
        while self.queue and (limit is None or k < limit):
            self.step()
            k += 1
        return k

    def deliver_history(self, k):
        """Deliver queued messages until N has received k more sealed messages in its history phase."""
        got = 0
        while self.queue and got < k:
            to, link, mt, body = self.queue[0]
            if to == "N" and mt == D.SEALED and self.n.phase in ("wait_history", "wait_confirm_stored"):
                got += 1
            self.step()

    def drop(self, link):
        self.queue = [q for q in self.queue if q[1] != link]
        self.e.link_dropped(link, self.now)
        self.n.link_dropped(self.now)

    def advance(self, ms):
        self.now += ms
        self.send("E", self.e.tick(self.now))
        self.send("N", self.n.tick(self.now))


# --- output -------------------------------------------------------------------------------------

class Kat:
    def __init__(self):
        self.recs = []

    def add(self, comment, **kv):
        lines = [f"# {comment}"] if comment else []
        for k, v in kv.items():
            if isinstance(v, (bytes, bytearray)):
                lines.append(f"{k} = {bytes(v).hex()}")
            elif isinstance(v, int):
                lines.append(f"{k} = int:{v}")
            else:
                lines.append(f"{k} = text:{v}")
        self.recs.append("\n".join(lines))

    def scenario(self, net, title, parties, digest_plaintexts=False):
        """digest_plaintexts: plaintexts above BIG are written as length and SHA3-256 too. Used only
        by the scenarios whose history exceeds HISTORY_AHEAD_MAX, to keep the file small."""
        self.add(f"===== scenario {net.name}: {title}", scenario=net.name)
        for p in parties:
            for what, v in p.drawn:
                self.add(f"{p.name} draws {what}", party=p.name, input=v)
        for i, (frm, link, mt, body) in enumerate(net.log):
            if len(body) > BIG:
                self.add(None, step=i, frm=frm, link=link, msg_type=mt, message_len=len(body) + 1,
                         message_sha3=prims.sha3_256(D.enc(mt, body)))
            else:
                self.add(None, step=i, frm=frm, link=link, msg_type=mt, message=D.enc(mt, body))
        for p in parties:
            for t in p.trace:
                _, direction, ctr, nonce, ad, plain, body = t
                if digest_plaintexts and len(plain) > BIG:
                    self.add(f"{p.name} sealed, dir {direction:#04x} (plaintext and body as SHA3-256)", party=p.name,
                             dir=direction, ctr=ctr, nonce=nonce, ad=ad, plaintext_len=len(plain),
                             plaintext_sha3=prims.sha3_256(plain), body_len=len(body), body_sha3=prims.sha3_256(body))
                elif len(body) > BIG:
                    self.add(f"{p.name} sealed, dir {direction:#04x} (body as SHA3-256)", party=p.name, dir=direction,
                             ctr=ctr, nonce=nonce, ad=ad, plaintext=plain, body_len=len(body),
                             body_sha3=prims.sha3_256(body))
                else:
                    self.add(f"{p.name} sealed, dir {direction:#04x}", party=p.name, dir=direction, ctr=ctr,
                             nonce=nonce, ad=ad, plaintext=plain, body=body)
            for what, v in p.keys:
                self.add(None, party=p.name, key=what, value=v)
            for now, what, detail in p.events:
                self.add(None, party=p.name, t_ms=now - T0, event=f"{what}{': ' + detail if detail else ''}")


def link_code_and_parties(seed, labels=None, **ekw):
    e = E(seed, T0, HINTS, state_records=state_records(labels), **ekw)
    return e, D.link_code_text(e.code)


# --- scenarios -----------------------------------------------------------------------------------

def handshake(net, e, n, link="L1"):
    net.send("N", n.hello(link, net.now))
    net.run()


def s_history_two_drops(kat):
    e, code = link_code_and_parties(501, history_records=history_records())
    n = N(502, code, T0)
    net = Net("history_two_drops", e, n)
    handshake(net, e, n)
    net.advance(5_000)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.deliver_history(6)                                    # about 690 records: N has acknowledged 500
    net.drop("L1")                                            # drop 1 during history
    up1 = n.stored
    net.advance(60_000)
    net.send("N", n.resume_hello("L2", net.now))
    first_resume_hello = net.log[-1]
    net.deliver_history(5)                                    # N reaches 1 000 acknowledged
    net.drop("L2")                                            # drop 2 during history
    up2 = n.stored
    net.advance(30_000)
    net.inject("X", "L3", D.RESUME_HELLO, first_resume_hello[3], "E")   # replay of the first ResumeHello
    net.run()
    net.send("N", n.resume_hello("L3", net.now))
    net.run()
    assert 0 < up1 < up2 < len(e.history_records), (up1, up2)
    assert n.phase == "done" and e.session["phase"] == "done", (n.phase, e.session["phase"])
    assert sum(1 for ev in n.events if ev[1] == "N shows digits") == 1   # a resumed N shows no digits
    kat.scenario(net, f"full link with history ({len(e.history_records)} records); the link drops twice "
                      f"(resumes from {up1} and {up2}); a replayed ResumeHello gets no answer", [e, n])
    return net


def s_wrong_digits(kat, tries_wrong):
    e, code = link_code_and_parties(510 + tries_wrong)
    n = N(520 + tries_wrong, code, T0)
    net = Net(f"wrong_digits_{tries_wrong}", e, n)
    handshake(net, e, n)
    wrong = f"{(int(n.shown_sas) + 1) % 10 ** 6:06d}"
    for _ in range(tries_wrong):
        net.advance(2_000)
        net.send("E", e.type_digits(wrong, net.now))
    if tries_wrong < D.LINK_DIGIT_TRIES:
        net.send("E", e.type_digits(n.shown_sas, net.now))
    net.run(limit=1)
    kat.scenario(net, f"{tries_wrong} wrong digit entries"
                 + (", then the right ones" if tries_wrong < 3 else ": WrongDigits, code burned"), [e, n])


def s_bad_proofs(kat):
    e, code = link_code_and_parties(530)
    n = N(531, code, T0)
    net = Net("bad_proofs", e, n)
    junk = bytes([1]) + pattern(9, 1216) + pattern(8, 16) + pattern(7, 32)
    for i in range(5):                                        # 5 within one second: the 5th is unchecked
        net.inject("X", "x1", D.HELLO, junk, "E")
    net.run()
    for i in range(4):
        net.advance(1_100)
        net.inject("X", "x1", D.HELLO, junk, "E")
        net.run()
    handshake(net, e, n)
    assert n.shown_sas is not None
    kat.scenario(net, "wrong proofs: rate limit, CodeAttacked after 8, the code still links", [e, n])


def s_code_seen_twice(kat):
    e, code = link_code_and_parties(540)
    n = N(541, code, T0)
    thief = N(542, code, T0)
    thief.name = "X"
    net = Net("code_seen_twice", e, n)
    net.send("X", [(l, mt, b) for l, mt, b in thief.hello("x2", net.now)])
    net.queue[-1] = ("E",) + net.queue[-1][1:]
    net.run()
    handshake(net, e, n)
    kat.scenario(net, "a second valid Hello: both sessions abort with CodeSeenTwice, code burned", [e, n, thief])


def s_bad_commit(kat):
    e, code = link_code_and_parties(550)
    impostor, _ = link_code_and_parties(551)
    impostor.commit = e.commit                                # it knows the code, not sk_E
    n = N(552, code, T0)
    net = Net("bad_commit", impostor, n)
    handshake(net, impostor, n)
    kat.scenario(net, "an impostor that saw the code answers with its own pk_E: N aborts BadCommit", [impostor, n])


def s_bad_mac(kat):
    e, code = link_code_and_parties(560)
    n = N(561, code, T0, tamper_accept=True)
    net = Net("bad_mac", e, n)
    handshake(net, e, n)
    kat.scenario(net, "a wrong mac_N: E aborts BadMac (plain Abort)", [e, n])


def s_declined(kat):
    e, code = link_code_and_parties(570)
    n = N(571, code, T0, accept=False)
    net = Net("declined", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.run()
    kat.scenario(net, "N's user declines: JoinAnswer accept 0, E aborts Declined", [e, n])


def s_too_many(kat):
    e, code = link_code_and_parties(580, full=True)
    n = N(581, code, T0)
    net = Net("too_many_devices", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.run()
    kat.scenario(net, "E's manifest already has 8 devices: TooManyDevices at DeviceOffer", [e, n])


def s_timeouts(kat):
    # (a) the code expired before N used it: E answers nothing, N reports CodeExpired
    e, code = link_code_and_parties(590)
    n = N(591, code, T0)
    net = Net("timeout_offer", e, n)
    net.advance(D.LINK_CODE_LIFETIME_MIN * D.MIN)
    handshake(net, e, n)
    net.advance(D.LINK_OFFER_TIMEOUT + 1)
    kat.scenario(net, "the code expired: no Offer; N reports CodeExpired after LINK_OFFER_TIMEOUT", [e, n])
    # (b) the digits are never typed: Timeout after LINK_CONFIRM_TIMEOUT, sealed Abort
    e, code = link_code_and_parties(592)
    n = N(593, code, T0)
    net = Net("timeout_confirm", e, n)
    handshake(net, e, n)
    net.advance(D.LINK_CONFIRM_TIMEOUT + 1)
    net.run()
    kat.scenario(net, "no digits typed within LINK_CONFIRM_TIMEOUT: E aborts Timeout (sealed)", [e, n])
    # (c) the link drops during history and N comes back after HISTORY_RESUME: no resume
    e, code = link_code_and_parties(594, history_records=history_records(1, 40))
    n = N(595, code, T0)
    net = Net("timeout_resume", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    while e.session["phase"] != "wait_final_ack":             # up to the commit point
        net.step()
    net.drop("L1")                                            # before any history reaches N
    net.advance(D.HISTORY_RESUME + 1)
    net.send("N", n.resume_hello("L2", net.now))
    net.run()
    kat.scenario(net, "the link drops during history and N comes back after HISTORY_RESUME: no resume",
                 [e, n])


def s_drop_before_stored(kat):
    e, code = link_code_and_parties(600, history_records=history_records(1, 10))
    n = N(601, code, T0)
    net = Net("drop_before_stored", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.run(limit=3)                                          # AccountHello, JoinAnswer, DeviceOffer
    net.drop("L1")
    net.advance(10_000)
    kat.scenario(net, "the link drops during the state transfer: abort, nothing published, no resume", [e, n])


def _to_stored(net, e, n):
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    while n.phase != "wait_confirm_stored":                   # N has sent Stored
        net.step()


def s_stored_lost(kat, with_history):
    e, code = link_code_and_parties(610 + with_history, history_records=history_records(1, 30),
                                    copy_history=with_history)
    n = N(620 + with_history, code, T0)
    net = Net("stored_lost_" + ("with_history" if with_history else "no_history"), e, n)
    _to_stored(net, e, n)
    net.drop("L1")                                            # Stored never reaches E
    net.advance(20_000)
    net.send("N", n.resume_hello("L2", net.now))              # E holds no resume entry: no answer
    net.run()
    net.advance(D.HISTORY_RESUME)
    assert n.phase == "failed" and not n.renamed and e.session["phase"] == "aborted"
    kat.scenario(net, "Stored is lost" + (" (history on)" if with_history else " (history off)")
                 + ": E never commits; N's ResumeHello gets no answer; after HISTORY_RESUME N deletes its "
                   "directory", [e, n])


def s_history_end_lost_no_history(kat):
    e, code = link_code_and_parties(630, copy_history=False)
    n = N(631, code, T0)
    net = Net("history_end_lost_no_history", e, n)
    _to_stored(net, e, n)
    net.step()                                                # E gets Stored and sends HistoryEnd { 0 }
    net.drop("L1")                                            # ... which is lost
    net.advance(15_000)
    net.send("N", n.resume_hello("L2", net.now))
    net.run()
    assert n.phase == "done" and n.renamed and e.session["phase"] == "done"
    kat.scenario(net, "history off, HistoryEnd { 0 } lost: the resume confirms Stored (ResumeOffer), "
                      "Resume { 0 }, HistoryEnd { 0 } again, final HistoryAck { 0 }", [e, n])


def s_linked_by_third_device_same_label(kat):
    """The stand-in's case (a): three own devices, all labelled "phone". The link works, and N marks
    the third device C on the transferred kind 6 row, not E: LinkedBy names E, labels play no part."""
    e, code = link_code_and_parties(660, labels=[(E_DEVICE, b"phone"), (C_DEVICE, b"phone")],
                                    label_e=b"phone", copy_history=False)
    n = N(661, code, T0, label_n=b"phone", manifest_devices=(E_DEVICE, C_DEVICE, N_DEVICE))
    net = Net("linked_by_third_device_same_label", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.run()
    assert n.phase == "done" and n.renamed and e.session["phase"] == "done"
    assert n.linked_by_rule.linked_by == E_DEVICE
    assert n.k6_marks == [(DV_UNBLOCK_KEY, [C_DEVICE])], n.k6_marks
    kat.scenario(net, "three own devices all labelled phone: LinkedBy names E, so N marks the third device "
                      "(not E) on the transferred kind 6 row; the link completes", [e, n])


def s_cut_after_linked_by(kat):
    """The stand-in's case (b): the stream is cut right after LinkedBy (E's knob ends a message there).
    The link drops: N ends with nothing stored, and E publishes nothing."""
    e, code = link_code_and_parties(670, copy_history=False, split_after=D.REC_LINKED_BY)
    n = N(671, code, T0)
    net = Net("cut_after_linked_by", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    while n.linked_by_rule.linked_by is None:
        net.step()
    assert n.phase == "wait_state" and [r[0] for r in n.state_recs] == [1, 2, D.REC_LINKED_BY]
    net.drop("L1")
    net.advance(10_000)
    assert n.phase == "aborted" and not n.renamed and n.state_recs == [] and n.k6_marks is None
    assert not e.published
    kat.scenario(net, "the state stream cut right after LinkedBy: the link drops, N ends with nothing stored "
                      "(temporary directory deleted), E publishes nothing", [e, n])


def s_linked_by_names_n(kat):
    """E (a test knob) names N in LinkedBy: N refuses the stream with BadRecord before Stored."""
    e, code = link_code_and_parties(680, copy_history=False, linked_by=N_DEVICE)
    n = N(681, code, T0)
    net = Net("linked_by_names_n", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.run()
    assert n.phase == "aborted" and not n.renamed and not e.published
    assert any(w == "abort" and d == "BadRecord" for _, w, d in n.events)
    kat.scenario(net, "LinkedBy names N: N aborts with BadRecord, nothing stored, nothing published", [e, n])


def s_abort_after_stored(kat):
    e, code = link_code_and_parties(640, history_records=history_records(1, 30), abort_after_stored=True)
    n = N(641, code, T0)
    net = Net("abort_after_stored", e, n)
    _to_stored(net, e, n)
    net.run()
    assert n.phase == "aborted" and not n.renamed
    kat.scenario(net, "E aborts after Stored (sealed Cancelled): N deletes its directory; no linked N", [e, n])


def s_resume_while_link_up(kat):
    e, code = link_code_and_parties(650, history_records=history_records(2, 300))
    n = N(651, code, T0)
    net = Net("resume_hello_while_link_up", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.deliver_history(3)
    n.link_dropped(net.now)                                   # N thinks L1 is dead; E still has it up
    net.advance(2_000)
    net.send("N", n.resume_hello("L2", net.now))
    net.run()                                                 # E's in-flight L1 messages reach N and are ignored
    assert n.phase == "done" and e.session["phase"] == "done" and e.session["link"] == "L2"
    kat.scenario(net, "a valid ResumeHello on a new link while the old one is up: the old session ends at once; "
                      "messages still arriving on the old link are ignored", [e, n])


def _settle_E(net):
    """Deliver to E everything N has sent so far (one direction, in order); E's replies queue behind."""
    to_e = [q for q in net.queue if q[0] == "E"]
    net.queue = [q for q in net.queue if q[0] != "E"]
    for to, link, mt, body in to_e:
        net.send("E", net.e.recv(link, mt, body, net.now))


def s_post_publish_bad_message(kat, after_ack):
    e, code = link_code_and_parties(660 + after_ack, history_records=history_records(2, 6000))
    n = N(670 + after_ack, code, T0)
    name = "post_publish_bad_message_" + ("after_ack" if after_ack else "before_ack")
    net = Net(name, e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.deliver_history(6 if after_ack else 2)
    _settle_E(net)
    # N sends a sealed message that is out of order in the history phase (a JoinAnswer)
    bad = bytes([D.I_JOIN_ANSWER, 1, 0]) + bytes(32)
    net.send("N", [(n.link, D.SEALED, n.seal.seal(D.DIR_NE, bad, n.trace))])
    net.queue.insert(0, net.queue.pop())                      # E sees it before N's later messages
    net.run()                                                 # N gets E's in-flight window, then the Abort
    net.advance(D.HISTORY_RESUME + 1)
    assert e.published and e.resume is None and n.renamed and e.n_confirmed == after_ack
    assert n.phase == "aborted"
    kat.scenario(net, "after publishing, N sends an out-of-order sealed message: E aborts (BadRecord) and drops "
                 "the resume entry; " + ("N had acknowledged, so it stays an own device" if after_ack else
                 "N never acknowledged, so after HISTORY_RESUME E offers to remove it")
                 + "; N, renamed, stays linked with the history incomplete", [e, n], digest_plaintexts=True)


def s_n_abort_after_renamed(kat):
    e, code = link_code_and_parties(680, history_records=history_records(2, 400))
    n = N(681, code, T0)
    net = Net("n_abort_after_renamed", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.deliver_history(6)                                    # N has acknowledged 500
    _settle_E(net)
    net.send("N", n.abort_now(D.CANCELLED, net.now))          # N's user cancels the history copy
    net.queue.insert(0, net.queue.pop())
    net.run()
    net.advance(D.HISTORY_RESUME + 1)
    assert n.renamed and n.phase == "aborted" and e.n_confirmed and e.resume is None
    kat.scenario(net, "N aborts after renaming (its user cancels the history copy): N stays linked with the "
                      "history incomplete; E keeps N (it had acknowledged)", [e, n])


def s_history_large_messages(kat):
    # one conversation of 200 messages of about 60 KB each: one record per HistoryRecords message.
    # E's 4 MiB window holds about 69 records, far fewer than HISTORY_TXN_RECORDS, so without the
    # 2 MiB ack rule the copy would stall.
    recs = history_records(1, 200, body_len=59_800)
    e, code = link_code_and_parties(690, history_records=recs)
    n = N(691, code, T0)
    net = Net("history_large_messages", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.run()
    acks = [p for (_, d, _, _, _, p, _) in n.trace if d == D.DIR_NE and p[0] == D.I_HISTORY_ACK]
    assert n.phase == "done" and e.session["phase"] == "done" and len(acks) > 2
    assert max(len(r) for r in recs) <= D.DEVLINK_SEALED_PLAIN_MAX - 3
    kat.scenario(net, "about 200 history records of ~60 KB each, copied to the end: N acknowledges every 2 MiB "
                      "(HISTORY_AHEAD_MAX/2) of records, before HISTORY_TXN_RECORDS, so E's 4 MiB window never "
                      "stalls; acks at " + ", ".join(str(int.from_bytes(p[1:9], "big")) for p in acks),
                 [e, n], digest_plaintexts=True)


def s_history_restart_n_long_messages(kat):
    # §2.7 (bb33762, 0379f98): bodies over 60 KiB go as a Message and a MessageMore; an ack that is
    # due inside a message comes right after its last piece; N's app restarts during the copy and
    # resumes from its store, towards E's node_again.
    recs = history_records_long()
    e, code = link_code_and_parties(700, history_records=recs)
    n = N(701, code, T0)
    net = Net("history_restart_n_long_messages", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.deliver_history(100)
    up1 = n.stored
    net.queue = [q for q in net.queue if q[1] != "L1"]
    e.link_dropped("L1", net.now)
    n.restart(net.now)
    net.advance(30_000)
    net.send("N", n.resume_hello("L2", net.now))
    net.run()
    acks = [int.from_bytes(p[1:9], "big") for (_, d, _, _, _, p, _) in n.trace if d == D.DIR_NE and p[0] == D.I_HISTORY_ACK]
    assert n.phase == "done" and e.session["phase"] == "done", (n.phase, e.session["phase"])
    assert 0 < up1 < len(recs) and all(a >= len(recs) or recs[a][0] != 3 for a in acks)
    assert any(w == "ack due inside a message: it waits for the last piece" for _, w, _ in n.events)
    kat.scenario(net, f"{len(recs)} history records, most messages 65 000 B as a Message and a MessageMore; acks "
                      "only between whole items (" + ", ".join(map(str, acks)) + f"); N restarts at {up1} "
                      "and resumes from its store towards node_again", [e, n], digest_plaintexts=True)


def s_resume_inside_a_message(kat):
    # §2.7 (bb33762): a Resume whose upto is inside a message is BadRecord
    recs = history_records_long(1, 6)
    e, code = link_code_and_parties(710, history_records=recs)
    n = N(711, code, T0)
    net = Net("resume_inside_a_message", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    net.deliver_history(2)
    net.drop("L1")
    inside = next(i for i, r in enumerate(recs) if r[0] == 3)
    n.resume_upto_skew = inside - n.stored                    # a test knob: N names a place inside a message
    net.advance(30_000)
    net.send("N", n.resume_hello("L2", net.now))
    net.run()
    assert any(w == "abort" and "BadRecord" in d for _, w, d in e.events) or \
        any("BadRecord" in d for _, w, d in n.events), (e.events[-3:], n.events[-3:])
    kat.scenario(net, f"N's Resume names upto {inside}, the place of a MessageMore: E aborts with BadRecord",
                 [e, n], digest_plaintexts=True)


def s_ack_inside_a_message(kat):
    # Q-M5a-35 (orch, 2026-12-24): a HistoryAck whose upto is inside a message is BadRecord
    recs = history_records_long(1, 60)
    e, code = link_code_and_parties(720, history_records=recs)
    n = N(721, code, T0)
    net = Net("ack_inside_a_message", e, n)
    handshake(net, e, n)
    net.send("E", e.type_digits(n.shown_sas, net.now))
    n.ack_upto_skew = -1                                        # N names the place just before its own
    net.run()
    acks = [int.from_bytes(p[1:9], "big") for (_, d, _, _, _, p, _) in n.trace if d == D.DIR_NE and p[0] == D.I_HISTORY_ACK]
    assert acks and recs[acks[0]][0] == 3, acks
    assert any(w == "abort" and "BadRecord" in d for _, w, d in e.events), e.events[-3:]
    kat.scenario(net, f"N's first HistoryAck names upto {acks[0]}, the place of a MessageMore: E aborts with BadRecord",
                 [e, n], digest_plaintexts=True)


def main():
    kat = Kat()
    s_history_two_drops(kat)
    s_wrong_digits(kat, 2)
    s_wrong_digits(kat, 3)
    s_bad_proofs(kat)
    s_code_seen_twice(kat)
    s_bad_commit(kat)
    s_bad_mac(kat)
    s_declined(kat)
    s_too_many(kat)
    s_timeouts(kat)
    s_drop_before_stored(kat)
    s_stored_lost(kat, True)
    s_stored_lost(kat, False)
    s_history_end_lost_no_history(kat)
    s_abort_after_stored(kat)
    s_resume_while_link_up(kat)
    s_post_publish_bad_message(kat, True)
    s_post_publish_bad_message(kat, False)
    s_n_abort_after_renamed(kat)
    s_history_large_messages(kat)
    s_history_restart_n_long_messages(kat)
    s_resume_inside_a_message(kat)
    s_ack_inside_a_message(kat)
    s_linked_by_third_device_same_label(kat)
    s_cut_after_linked_by(kat)
    s_linked_by_names_n(kat)
    part_records(kat)
    part_cross(kat)
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    with open(OUT, "w", encoding="utf-8", newline="\n") as f:
        f.write("# M5a device-link vectors of the Python reference (docs/spec/M5a-devices-mailboxes.md §2, §7.2-§7.3).\n"
                "# Generated by reference/session/devlink_vectors.py; every input is listed. Readings: reference/QUESTIONS.md Q-M5a-*.\n\n")
        f.write("\n\n".join(kat.recs) + "\n")
    print(f"{len(kat.recs)} records -> {OUT}")


if __name__ == "__main__":
    main()

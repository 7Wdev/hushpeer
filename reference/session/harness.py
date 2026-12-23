"""M1 harness of M1b §13: runs a `.hps` script and writes the `.hpt` transcript.

Usage: python harness.py <script.hps> <out.hpt>
"""

import heapq
import sys

import prims
import ratchet
import sessions
from prims import u8, u16, u32, u64

SESSION_SETUP = "hushpeer/v1/session/setup"
SESSION_SETUP_ID = "hushpeer/v1/session/setup-id"
SESSION_CONTENT = "hushpeer/v1/session/content"
SESSION_CONTENT_ID = "hushpeer/v1/session/content-id"
SESSION_MESSAGE_ID = "hushpeer/v1/session/message-id"
SESSION_OBJECT_ID = "hushpeer/v1/session/object-id"

DAY = 24 * 3600 * 1000
SETUP_RESEND = 10 * 60 * 1000
SEEN_ENVELOPE_LIFETIME = 30 * DAY
BUNDLE_MAX_LIFETIME = 72 * 3600 * 1000
HELD_ENVELOPES_MAX = 1000
FRAGMENT_DATA_LEN = 393
CONTENT_CHUNK_DATA_LEN = 370
SESSIONS_PER_PEER_DEVICE = 2

SUITE = 0x02                 # M4c spec D4: suite 0x02 (XWH prekeys, AIK triple signature)
CONTACT_SETUP_LEN = 7184     # M4c: S7 §9.3
INVITE_SETUP_LEN = 9280
CT_S_LEN = 5553              # XWH ciphertext


class Session:
    def __init__(self, session_id, setup_id, peer, status, seq):
        self.session_id = session_id
        self.setup_id = setup_id
        self.peer = peer  # (account, device_id)
        self.status = status  # "initiated", "established", "retired"
        self.created_seq = seq
        self.last_dec_seq = None
        self.last_recv_ms = 0
        self.st = ratchet.RatchetState()
        self.setup_frags = None  # Alice: the fragment envelopes of the setup, for re-sending
        self.setup_last_emit_ms = None
        # M1b §3.7 rules 2, 3, 6 (sessions.py)
        self.mine = False
        self.renewal = False
        self.quiet_days = None
        self.leaving = False
        self.leave_days = 0
        self.spk_gen = None
        self.num = 0                 # rule 6 v2: the session's number
        self.forgotten = False       # v3: the peer has forgotten it (`known`)
        self.carried = 0             # v3: envelopes sent in it (not F)
        self.resend_k = 0            # v3: which copy of the setup comes next
        self.setup_first_ms = None   # v3: when the setup first went
        self.since_setup = 0         # rule 6 v2: envelopes sent since its setup last went


class Device:
    def __init__(self, name, account, device_id, dik_seed, spk_id, spk_seed, seed):
        self.name = name
        self.account = account
        self.device_id = device_id
        self.dik = prims.XWingKey(dik_seed)
        self.spk_id = spk_id
        self.spk = prims.XWHKey(spk_seed)       # M4c: the signed prekey is an XWH key
        self.spks = {spk_id: self.spk}          # every prekey held (a `prekey` line adds a newer one)
        self.spk_gen = 0                        # how many newer prekeys came after the first
        self.session_day = None                 # M5a §7.7 session_day.last_ms (M1b §3.7 rule 2)
        self.max_num = {}                       # rule 6 v2: peer -> highest session number known
        self.clock_off = 0                      # rule 6 v2: this device's clock minus the script's
        self.renew_next = set()                 # v3 knob: peers whose next envelope renews
        self.rng = prims.Drbg(seed, name)
        self.sessions = []
        self.seq = 0
        self.seen_envelope = {}  # hash -> arrived_ms
        self.seen_setup = set()
        self.fragments = {}  # object_id -> {"obj", "count", "total_len", "data": {idx: bytes}, "arrived_ms"}
        self.held = []  # [(ref, env, arrived_ms)]
        self.chunks = {}  # content_id -> {index: env}
        self.pending_ptr = {}  # content_id -> pointer info
        self.graph = {}  # conv peer account -> Conversation
        self.invite_psk = None  # psk of this device's invite (invite_setup lines)

    def next_seq(self):
        self.seq += 1
        return self.seq


# --- content objects (M1b §9.1) -------------------------------------------------------------

def content_text(sent_ms, parents, text):
    return u8(1) + u8(1) + u64(sent_ms) + u8(len(parents)) + b"".join(parents) + u16(len(text)) + text


def parse_content(c):
    if len(c) < 13 or c[0] != 1:
        raise ValueError("content")
    pc = c[10]
    if pc > 4:
        raise ValueError("parent count")
    parents = [c[11 + 8 * i:19 + 8 * i] for i in range(pc)]
    if len(set(parents)) != pc:
        raise ValueError("parents not distinct")
    off = 11 + 8 * pc
    plen = int.from_bytes(c[off:off + 2], "big")
    if len(c) != off + 2 + plen:
        raise ValueError("content length")
    return {"ctype": c[1], "sent_ms": int.from_bytes(c[2:10], "big"), "parents": parents, "payload": c[off + 2:]}


class Conversation:
    """The messages of one conversation and their display order (M1b §8)."""

    def __init__(self):
        self.msgs = {}  # message_id -> (c, sent_ms, parents)
        self._order = []

    def add(self, mid, c, sent_ms, parents):
        self.msgs[mid] = (c, sent_ms, parents)
        self._order = None

    def order(self):
        """Kahn's algorithm, ties by (sent_ms, message_id); missing parents count as placed."""
        if self._order is not None:
            return self._order
        indeg = {}
        children = {}
        for mid, (c, sent, parents) in self.msgs.items():
            held = [p for p in parents if p in self.msgs]
            indeg[mid] = len(held)
            for p in held:
                children.setdefault(p, []).append(mid)
        heap = [(self.msgs[m][1], m) for m, d in indeg.items() if d == 0]
        heapq.heapify(heap)
        out = []
        while heap:
            _, m = heapq.heappop(heap)
            out.append(m)
            for ch in children.get(m, []):
                indeg[ch] -= 1
                if indeg[ch] == 0:
                    heapq.heappush(heap, (self.msgs[ch][1], ch))
        assert len(out) == len(self.msgs), "cycle"
        self._order = out
        return out

    def heads_for_send(self):
        """Held messages with no held child; at most the 4 latest in display order, ascending."""
        has_child = set()
        for c, sent, parents in self.msgs.values():
            for p in parents:
                if p in self.msgs:
                    has_child.add(p)
        return [m for m in self.order() if m not in has_child][-4:]


# --- fragments (M1b §6.4) -------------------------------------------------------------------

def fragment(obj_type, obj):
    oid = prims.derive(SESSION_OBJECT_ID, obj, 8)
    count = (len(obj) + FRAGMENT_DATA_LEN - 1) // FRAGMENT_DATA_LEN
    assert 1 <= count <= 64
    out = []
    for i in range(count):
        data = obj[FRAGMENT_DATA_LEN * i:FRAGMENT_DATA_LEN * (i + 1)].ljust(FRAGMENT_DATA_LEN, b"\0")
        out.append(b"\x01\x03" + u8(obj_type) + oid + u8(i) + u8(count) + u16(len(obj)) + data)
    assert all(len(f) == 408 for f in out)
    return out


# --- the harness ----------------------------------------------------------------------------

class Harness:
    def __init__(self, path=None, renew=False, text=None, orders=True, rule6="v1"):
        if text is None:
            text = open(path, encoding="utf-8").read()
        self.lines = text.split("\n")
        self.renew = renew          # M1b §3.7 rule 6 (the scripts of §13 so far run without it)
        self.v2 = rule6 in ("v2", "v3")   # orch's second version of rule 6 (sessions.py)
        self.v3 = rule6 == "v3"           # as stated after the Rust side's review
        self.setup_num = {}         # v2: setup_id -> number (stands for the number sealed in F)
        self.setup_known = {}       # v3: setup_id -> known (likewise)
        self.events = []            # (device, what, session id): not part of the transcript
        self.ref_to = {}            # ref -> recipient device name (fragments, ratchet envelopes)
        self.last_line = 0
        self.orders = orders        # False: no ORDER or FINAL records (long runs of sessions_sim.py only)
        self.out = []
        self.refs = []
        self.devices = {}
        self.order_names = []
        self.name = None
        self.seed = None
        self.now = None
        self.line = 0

    # records
    def rec(self, dev, kind, *rest):
        self.out.append(" ".join([str(self.line), dev.name, kind] + [str(x) for x in rest]))

    def keys(self, dev, recs):
        for name, val in recs:
            self.rec(dev, "KEY", name, val.hex())

    def emit(self, dev, env, to=None):
        assert len(env) == 408
        ref = len(self.refs)
        self.refs.append(env)
        if to is not None:
            self.ref_to[ref] = to.name
        self.rec(dev, "EMIT", ref, env.hex())
        return ref

    # device lookup
    def device_by_id(self, account, device_id):
        for d in self.devices.values():
            if d.account == account and d.device_id == device_id:
                return d
        return None

    def run(self):
        for i, raw in enumerate(self.lines, start=1):
            self.feed(i, raw)
        return self.finish()

    def finish(self):
        # M1-review D4: after the last script line, the full order of every conversation
        self.line = self.last_line
        for n in (self.order_names if self.orders else []):
            d = self.devices[n]
            for conv in sorted(d.graph):
                self.rec(d, "FINAL", conv.hex(), *[m.hex() for m in d.graph[conv].order()])
        return ["hushpeer-m1-transcript 1", f"script {self.name} seed {self.seed}"] + self.out

    def feed(self, i, raw):
        self.line = i
        line = raw.split("#", 1)[0].strip()
        if not line:
            return
        w = line.split()
        if w[0] == "hushpeer-m1-script":
            assert w[1] == "1"
            return
        if w[0] == "name":
            self.name = w[1]
            return
        if w[0] == "seed":
            self.seed = int(w[1])
            return
        if w[0] == "now":
            self.now = int(w[1])
            return
        if w[0] == "rule6":
            # orch's ruling on Q-SES-15: a header line `rule6 on`; `rule6 v2` is the proposal's
            assert w[1] in ("on", "v2", "v3")
            self.renew = True
            self.v2 = w[1] in ("v2", "v3")
            self.v3 = w[1] == "v3"
            return
        if w[0] == "device":
            kv = dict(zip(w[2::2], w[3::2]))
            d = Device(w[1], bytes.fromhex(kv["account"]), bytes.fromhex(kv["device_id"]),
                       bytes.fromhex(kv["dik_seed"]), int(kv["spk_id"]), bytes.fromhex(kv["spk_seed"]), self.seed)
            self.devices[d.name] = d
            self.order_names.append(d.name)
            return
        self.last_line = i
        t = int(w[0])
        assert t >= self.now, "t_ms must be nondecreasing"
        self.now = t
        before = self.snapshot_orders()
        verb = w[1]
        if verb == "setup":
            self.do_setup(self.devices[w[2]], self.devices[w[3]], invite=None)
        elif verb == "invite_setup":
            kv = dict(zip(w[4::2], w[5::2]))
            self.do_setup(self.devices[w[2]], self.devices[w[3]],
                          invite=(bytes.fromhex(kv["psk"]), bytes.fromhex(kv["body"])))
        elif verb == "send":
            assert w[4] == "text"
            self.do_send(self.devices[w[2]], bytes.fromhex(w[3]), bytes.fromhex(w[5]))
        elif verb == "deliver":
            self.do_deliver(int(w[2]), self.devices[w[3]])
        elif verb == "drop":
            pass
        elif verb == "tick":
            self.do_tick(self.devices[w[2]])
        elif verb == "prekey":
            # reference proposal (Q-SES-15): <t> prekey <D> spk_id <u32> spk_seed <hex32>; a newer
            # prekey record of D, known to every device at once (C8); D keeps the older ones
            kv = dict(zip(w[3::2], w[4::2]))
            D = self.devices[w[2]]
            D.spk_id = int(kv["spk_id"])
            D.spk = prims.XWHKey(bytes.fromhex(kv["spk_seed"]))
            D.spks[D.spk_id] = D.spk
            D.spk_gen += 1
        elif verb == "forget":
            # sessions_sim only: <t> forget <D>; D lost every session and what it knew of them
            D = self.devices[w[2]]
            D.sessions, D.max_num, D.held, D.fragments, D.seen_setup = [], {}, [], {}, set()
        elif verb == "clock":
            # sessions_sim only: <t> clock <D> offset_ms <int>; D's clock for v2 numbers
            self.devices[w[2]].clock_off = int(w[4])
        elif verb == "prekey_delete":
            # reference proposal (Q-SES-15): <t> prekey_delete <D> spk_id <u32>
            D = self.devices[w[2]]
            D.spks.pop(int(w[4]), None)
        else:
            raise ValueError(f"line {i}: unknown verb {verb}")
        self.write_orders(before)

    # ORDER records -------------------------------------------------------------------------
    def snapshot_orders(self):
        snap = {}
        if not self.orders:
            return snap
        for n in self.order_names:
            d = self.devices[n]
            for conv, g in d.graph.items():
                snap[(n, conv)] = g.order()
        return snap

    def write_orders(self, before):
        if not self.orders:
            return
        for n in self.order_names:
            d = self.devices[n]
            for conv in sorted(d.graph):
                order = d.graph[conv].order()
                if before.get((n, conv)) != order:
                    # M1-review D4: count and BLAKE3(ids in display order)[0..16]
                    self.rec(d, "ORDER", conv.hex(), len(order), prims.blake3(b"".join(order))[:16].hex())

    # setup (M1b §3.2, §3.3) ----------------------------------------------------------------
    def do_setup(self, A, B, invite, renewal=False):
        mode = 0x02 if invite else 0x01
        psk = invite[0] if invite else b""
        if invite:
            B.invite_psk = psk  # B created the invite; its prekey is B's spk (M1b §13.2)
        spk_id = B.spk_id
        SPK_B = B.spk.pk
        DIK_B = B.dik.pk
        rng = A.rng
        recs = []
        ek = rng.draw(32)
        EK_A = prims.x25519_base(ek)
        eseed = rng.draw(64)
        m_hqc = rng.draw(16)
        salt = rng.draw(16)
        ct_s, ss_s = prims.xwh_encaps(SPK_B, eseed, m_hqc, salt)     # M4c step 2
        ct_d, ss_d = prims.xw_encaps(DIK_B, rng.draw(64))
        TH1 = prims.blake3(b"hushpeer/v1/session/th1" + u8(mode) + u32(spk_id) + EK_A + ct_s + ct_d + SPK_B + DIK_B)
        lb = SESSION_SETUP_ID.encode()
        K1 = prims.hkdf(bytes(32), ss_s + ss_d + psk, u8(len(lb)) + lb + TH1, 32)
        if invite:
            I = A.device_id + A.dik.pk + invite[1]
            assert len(I) == 2144
        else:
            I = A.account + A.device_id
        E = prims.aead_seal(K1, bytes(12), TH1, I)
        dh1 = prims.x25519(ek, prims.xw_x25519_pub(SPK_B))
        dh2 = prims.x25519(A.dik.sk_x, prims.xw_x25519_pub(SPK_B))
        TH = prims.blake3(b"hushpeer/v1/session/th" + TH1 + E + A.dik.pk)
        S = prims.kdf_m0(SESSION_SETUP, dh1 + ss_s + ss_d + dh2 + psk, TH, 128)
        SKec, SKscka, HK_A, NHK_B = S[0:32], S[32:64], S[64:96], S[96:128]
        recs += [("th1", TH1), ("k1", K1), ("th", TH), ("sk_ec", SKec), ("sk_scka", SKscka), ("hk_a", HK_A), ("nhk_b", NHK_B)]
        sess_state = ratchet.RatchetState()
        sess_state.session_ad = TH
        ratchet.init_alice(sess_state, SKec, SKscka, prims.xw_x25519_pub(SPK_B), HK_A, NHK_B, rng, self.now, recs)
        # F: a Setup device message with no content
        dm = b"\x04\x00"
        n = ratchet.pieces_for(sess_state, len(dm))
        F = ratchet.encrypt(sess_state, dm, n, rng, self.now, recs)
        setup = (u8(SUITE) + u8(1) + u8(mode) + u32(spk_id) + EK_A + ct_s + ct_d + E + F)
        assert len(setup) == (INVITE_SETUP_LEN if invite else CONTACT_SETUP_LEN)
        setup_id = prims.blake3(setup)[:16]
        session_id = prims.blake3(b"hushpeer/v1/session/sid" + setup_id)[:16]
        self.keys(A, recs)
        if invite:
            req = (u8(SUITE) + u8(1) + u8(1) + bytes(8) + u8(0) + u64(0) + u64(0) + u16(len(setup)) + setup)
            frags = fragment(0x02, req)
        else:
            frags = fragment(0x01, setup)
        for f in frags:
            self.emit(A, f, B)
        s = Session(session_id, setup_id, (B.account, B.device_id), "initiated", A.next_seq())
        s.st = sess_state
        s.setup_frags = frags
        s.setup_last_emit_ms = self.now
        s.mine = True
        s.renewal = renewal
        s.spk_gen = B.spk_gen
        peer = (B.account, B.device_id)
        known = A.max_num.get(peer, 0)
        s.num = max(known + 1, (self.now + A.clock_off) // 1000)
        A.max_num[peer] = s.num
        self.setup_num[setup_id] = s.num
        self.setup_known[setup_id] = known
        s.setup_first_ms = self.now
        self.add_session(A, s)
        if renewal:
            self.events.append((A.name, "renew", session_id.hex()))
        return s

    @property
    def mode6(self):
        """What sessions.py is told: False (v1), True (v2) or "v3"."""
        return "v3" if self.v3 else self.v2

    def peer_sessions(self, dev, peer):
        return [x for x in dev.sessions if x.peer == peer]

    def add_session(self, dev, s):
        """M1b §3.7 rule 3: a third session makes one leave; a fourth deletes the leaving one."""
        same = self.peer_sessions(dev, s.peer)
        if self.v3:
            if len(same) >= SESSIONS_PER_PEER_DEVICE + 1:
                v = sessions.fourth_victim_v3(same, s)
                if v is not s:
                    dev.sessions.remove(v)
                self.events.append((dev.name, "delete-fourth", v.session_id.hex()))
                if v is s:
                    return
            dev.sessions.append(s)
            sessions.set_leaving_v3(self.peer_sessions(dev, s.peer), self.events, dev.name)
            return
        if self.v2:
            # the smallest of all four goes at once, the new one too if it is the smallest (a late setup)
            dev.sessions.append(s)
            if len(same) >= SESSIONS_PER_PEER_DEVICE + 1:
                v = min(same + [s], key=sessions.key_v2)
                dev.sessions.remove(v)
                self.events.append((dev.name, "delete-fourth", v.session_id.hex()))
            sessions.set_leaving_v2(self.peer_sessions(dev, s.peer), self.events, dev.name)
            return
        if len(same) >= SESSIONS_PER_PEER_DEVICE + 1:
            victims = [x for x in same if x.leaving] or [sessions.leave_choice(same)]
            dev.sessions.remove(victims[0])
            self.events.append((dev.name, "delete-fourth", victims[0].session_id.hex()))
        dev.sessions.append(s)
        sessions.set_leaving(self.peer_sessions(dev, s.peer), self.events, dev.name)

    def open_setup(self, B, setup):
        """M1b §3.4. Returns (result, records, session or None, dm)."""
        if len(setup) < 7 or setup[0] != SUITE or setup[1] != 1 or setup[2] not in (1, 2):
            return "Malformed", [], None, None
        mode = setup[2]
        if len(setup) != (CONTACT_SETUP_LEN if mode == 1 else INVITE_SETUP_LEN):
            return "Malformed", [], None, None
        spk_id = int.from_bytes(setup[3:7], "big")
        if spk_id == 0:
            return "Malformed", [], None, None
        setup_id = prims.blake3(setup)[:16]
        if setup_id in B.seen_setup:
            return "dup", [], None, None
        spk = B.spks.get(spk_id)
        if spk is None:
            return "NoPrekey", [], None, None
        EK_A = setup[7:39]
        ct_s = setup[39:39 + CT_S_LEN]                       # 39..5592
        ct_d = setup[5592:6712]
        elen = 64 if mode == 1 else 2160
        E = setup[6712:6712 + elen]
        F = setup[6712 + elen:]
        assert len(F) == 408
        ss_s = prims.xwh_decaps(spk, ct_s)                    # M4c step 2
        ss_d = prims.xw_decaps(B.dik, ct_d)
        TH1 = prims.blake3(b"hushpeer/v1/session/th1" + u8(mode) + u32(spk_id) + EK_A + ct_s + ct_d + spk.pk + B.dik.pk)
        lb = SESSION_SETUP_ID.encode()
        psk = b""
        if mode == 2:
            if B.invite_psk is None:
                return "NoPrekey", [], None, None
            psk = B.invite_psk
        K1 = prims.hkdf(bytes(32), ss_s + ss_d + psk, u8(len(lb)) + lb + TH1, 32)
        try:
            I = prims.aead_open(K1, bytes(12), TH1, E)
        except prims.AeadFail:
            return "BadIdentityBlock", [], None, None
        if mode == 1:
            acc, dev_id = I[0:32], I[32:48]
            A = self.device_by_id(acc, dev_id)
            if A is None:
                return "UnknownInitiator", [], None, None
            DIK_A_pub = A.dik.pk
        else:
            dev_id, DIK_A_pub, body = I[0:16], I[16:1232], I[1232:2144]
            acc = body[2:34]  # requester_id (a claim, M1a §6.5; the harness knows every device)
            A = self.device_by_id(acc, dev_id)
            assert A is not None and A.dik.pk == DIK_A_pub
        try:
            dh1 = prims.x25519(spk.sk_x, EK_A)
            dh2 = prims.x25519(spk.sk_x, prims.xw_x25519_pub(DIK_A_pub))
        except prims.NonContributory:
            return "NonContributory", [], None, None
        TH = prims.blake3(b"hushpeer/v1/session/th" + TH1 + E + DIK_A_pub)
        S = prims.kdf_m0(SESSION_SETUP, dh1 + ss_s + ss_d + dh2 + psk, TH, 128)
        SKec, SKscka, HK_A, NHK_B = S[0:32], S[32:64], S[64:96], S[96:128]
        recs = [("th1", TH1), ("k1", K1), ("th", TH), ("sk_ec", SKec), ("sk_scka", SKscka), ("hk_a", HK_A), ("nhk_b", NHK_B)]
        session_id = prims.blake3(b"hushpeer/v1/session/sid" + setup_id)[:16]
        s = Session(session_id, setup_id, (acc, dev_id), "established", 0)
        s.st.session_ad = TH
        ratchet.init_bob(s.st, SKec, SKscka, {"s": spk.sk_x, "pub": spk.pk_x}, HK_A, NHK_B, self.now)
        # key confirmation: F as a ratchet message of this session only
        if F[0] != 1 or F[1] != 1:
            return "KeyConfirmationFailed", [], None, None
        opened = ratchet.open_header(s.st, F)
        if opened is None:
            return "KeyConfirmationFailed", [], None, None
        kind, hk, H = opened
        try:
            new_st, dm, frecs = ratchet.decrypt(s.st, kind, hk, H, F, B.rng, self.now)
        except ratchet.DecryptFail:
            return "KeyConfirmationFailed", [], None, None
        s.st = new_st
        s.created_seq = B.next_seq()
        s.last_dec_seq = B.next_seq()
        s.last_recv_ms = self.now
        B.seen_setup.add(setup_id)
        return "ok", recs + frecs, s, dm

    # sending (M1b §7.2) --------------------------------------------------------------------
    def active_session(self, D, peer):
        if self.v3:
            return sessions.send_session_v3(self.peer_sessions(D, peer))
        if self.v2:
            return sessions.send_session_v2(self.peer_sessions(D, peer))
        return sessions.send_session(self.peer_sessions(D, peer))

    def session_for_send(self, D, r):
        """Rule 6: a due session, or a never answered one whose peer has a newer prekey, goes on in a
        new session whose setup is emitted here, before the content's chunks and envelopes (Q-SES-13)."""
        s = self.active_session(D, (r.account, r.device_id))
        if not self.renew or s is None:
            return s
        L = self.peer_sessions(D, s.peer)
        newer_prekey = s.mine and not sessions.heard(s) and s.spk_gen is not None and r.spk_gen > s.spk_gen
        due = sessions.due_v3(s) if self.v3 else sessions.due_v2(s) if self.v2 else sessions.due(s, L)
        if self.v3 and s.peer in D.renew_next:
            D.renew_next.discard(s.peer)
            due = True
        if due or newer_prekey:
            s = self.do_setup(D, r, invite=None, renewal=True)
        return s

    def do_send(self, D, account, text):
        conv = account
        g = D.graph.setdefault(conv, Conversation())
        parents = g.heads_for_send()
        c = content_text(self.now, parents, text)
        mid = prims.derive(SESSION_MESSAGE_ID, D.account + D.device_id + c, 8)
        g.add(mid, c, self.now, parents)
        self.rec(D, "MSG", mid.hex(), c.hex())
        recips = [d for n, d in self.devices.items()
                  if d is not D and (d.account == account or d.account == D.account)]
        recips.sort(key=lambda d: (d.account, d.device_id))
        plan = []
        for r in recips:
            s = self.session_for_send(D, r)
            plan.append((r, s))

        def inline_dm(r):
            own = r.account == D.account
            return b"\x01" + (b"\x01" + account if own else b"\x00") + c

        inline = all(ratchet.pieces_for(s.st, len(inline_dm(r))) is not None for r, s in plan if s is not None)
        # chunks: sealed once for the peer's devices, and once more under a ck of its own for each
        # own other device (orch, issue #1, 7975901764), so that no chunk goes under two tags
        ptr = {}
        reader = lambda r: (r.account, r.device_id if r.account == D.account else None)
        for r, s in plan:
            if inline or s is None or reader(r) in ptr:
                continue
            CK = D.rng.draw(32)
            self.rec(D, "KEY", "ck", CK.hex())
            K_c = prims.derive(SESSION_CONTENT, CK, 32)
            content_id = prims.derive(SESSION_CONTENT_ID, CK, 16)
            count = (len(c) + CONTENT_CHUNK_DATA_LEN - 1) // CONTENT_CHUNK_DATA_LEN
            for i in range(count):
                data = c[CONTENT_CHUNK_DATA_LEN * i:CONTENT_CHUNK_DATA_LEN * (i + 1)].ljust(CONTENT_CHUNK_DATA_LEN, b"\0")
                head = b"\x01\x02" + content_id + u16(i) + u16(count)
                self.emit(D, head + prims.aead_seal(K_c, bytes(8) + u32(i), head, data))
            ptr[reader(r)] = CK + prims.blake3(c) + u32(len(c)) + u16(count)
        for r, s in plan:
            if s is None:
                self.rec(D, "NOSESSION", r.name)
                continue
            if self.v3:
                # every own session that is unanswered, carried envelopes and isn't leaving, each by
                # its own count; the one in use carries this envelope
                s.carried += 1
                for x in sorted(self.peer_sessions(D, s.peer), key=lambda x: x.created_seq):
                    if sessions.wants_resend_v3(x) and sessions.resend_due_v3(x, self.now):
                        for f in x.setup_frags:
                            self.emit(D, f, r)
                        x.setup_last_emit_ms = self.now
                        sessions.resend_after_v3(x, self.now)
                again = False
            elif self.v2:
                again = (s.mine and not sessions.heard(s) and s.setup_frags is not None
                         and (self.now - s.setup_last_emit_ms >= SETUP_RESEND
                              or s.since_setup >= sessions.V2_RESEND_ENVELOPES))
            else:
                again = s.status == "initiated" and self.now - s.setup_last_emit_ms >= SETUP_RESEND
            if again:
                for f in s.setup_frags:
                    self.emit(D, f, r)
                s.setup_last_emit_ms = self.now
                s.since_setup = 0
            s.since_setup += 1
            own = r.account == D.account
            flags = b"\x01" + account if own else b"\x00"
            dm = (b"\x01" + flags + c) if inline else (b"\x02" + flags + ptr[reader(r)])
            n = ratchet.pieces_for(s.st, len(dm))
            assert n is not None
            recs = []
            env = ratchet.encrypt(s.st, dm, n, D.rng, self.now, recs)
            self.keys(D, recs)
            self.emit(D, env, r)

    # receiving -----------------------------------------------------------------------------
    def do_deliver(self, ref, D):
        env = self.refs[ref]
        h = prims.blake3(env)[:16]
        if h in D.seen_envelope:
            self.rec(D, "RECV", ref, "dup")
            return
        if len(env) != 408 or env[0] != 1 or env[1] not in (1, 2, 3):
            self.rec(D, "RECV", ref, "Malformed")
            return
        typ = env[1]
        if typ == 3:
            self.deliver_fragment(ref, D, env, h)
        elif typ == 2:
            self.deliver_chunk(ref, D, env, h)
        else:
            self.deliver_ratchet(ref, D, env, h)

    def deliver_fragment(self, ref, D, env, h):
        obj, oid, idx, count, total = env[2], env[3:11], env[11], env[12], int.from_bytes(env[13:15], "big")
        data = env[15:408]
        if (obj not in (1, 2) or not (1 <= count <= 64) or idx >= count
                or not ((count - 1) * FRAGMENT_DATA_LEN < total <= count * FRAGMENT_DATA_LEN)):
            self.rec(D, "RECV", ref, "Malformed")
            return
        if idx == count - 1:
            used = total - (count - 1) * FRAGMENT_DATA_LEN
            if any(data[used:]):
                self.rec(D, "RECV", ref, "Malformed")
                return
        fo = D.fragments.setdefault(oid, {"obj": obj, "count": count, "total_len": total, "data": {}, "arrived_ms": self.now})
        if fo["obj"] != obj or fo["count"] != count or fo["total_len"] != total:
            self.rec(D, "RECV", ref, "Malformed")
            return
        if idx in fo["data"]:
            if fo["data"][idx] != data:
                self.rec(D, "RECV", ref, "Malformed")
                return
        fo["data"][idx] = data
        if len(fo["data"]) < count:
            D.seen_envelope[h] = self.now
            self.rec(D, "RECV", ref, "held")
            return
        whole = b"".join(fo["data"][i] for i in range(count))[:total]
        del D.fragments[oid]
        if prims.derive(SESSION_OBJECT_ID, whole, 8) != oid:
            self.rec(D, "RECV", ref, "Malformed")
            return
        if obj == 1:
            setup = whole
        else:
            # ContactRequest (M1a §6.4): 30 B header, then the setup
            if len(whole) < 30 or whole[0] != SUITE or whole[1] != 1:
                self.rec(D, "RECV", ref, "Malformed")
                return
            slen = int.from_bytes(whole[28:30], "big")
            if len(whole) != 30 + slen:
                self.rec(D, "RECV", ref, "Malformed")
                return
            setup = whole[30:]
        result, recs, s, dm = self.open_setup(D, setup)
        self.keys(D, recs)
        if result != "ok":
            self.rec(D, "RECV", ref, result)
            return
        D.seen_envelope[h] = self.now
        # rule 6: a renewal also at a receiver that had already heard the sender in another session
        s.renewal = any(sessions.heard(x) for x in self.peer_sessions(D, s.peer))
        s.num = self.setup_num.get(s.setup_id, 0)
        if self.v3:
            if s.num >= sessions.NUM_LIMIT:
                self.rec(D, "RECV", ref, "Malformed")
                return
            known = self.setup_known.get(s.setup_id, 0)
            for x in self.peer_sessions(D, s.peer):
                if x.num > known and (not x.mine or sessions.heard(x)) and not x.forgotten:
                    x.forgotten = True
                    self.events.append((D.name, "forgotten", x.session_id.hex()))
                    if sessions.KNOBS["v3_renew_on_forget"]:
                        D.renew_next.add(s.peer)
        D.max_num[s.peer] = max(D.max_num.get(s.peer, 0), s.num)
        self.add_session(D, s)
        if s not in D.sessions:
            self.rec(D, "RECV", ref, "ok")
            return
        sessions.opened(s, self.peer_sessions(D, s.peer), self.events, D.name, self.mode6)
        self.rec(D, "RECV", ref, "ok")
        self.process_dm(D, s, dm)
        # retry held ratchet envelopes against the new session, in arrival order
        for item in list(D.held):
            href, henv, _ = item
            opened = ratchet.open_header(s.st, henv)
            if opened is None:
                continue
            D.held.remove(item)
            kind, hk, H = opened
            try:
                new_st, hdm, hrecs = ratchet.decrypt(s.st, kind, hk, H, henv, D.rng, self.now)
            except ratchet.DecryptFail:
                continue
            self.accept(D, s, new_st)
            self.keys(D, hrecs)
            self.rec(D, "RECV", href, "ok")
            self.process_dm(D, s, hdm)

    def accept(self, D, s, new_st):
        s.st = new_st
        s.last_dec_seq = D.next_seq()
        s.last_recv_ms = self.now
        sessions.opened(s, self.peer_sessions(D, s.peer), self.events, D.name, self.mode6)

    def deliver_ratchet(self, ref, D, env, h):
        sessions = sorted(D.sessions, key=lambda s: -s.last_recv_ms)
        for s in sessions:
            opened = ratchet.open_header(s.st, env)
            if opened is None:
                continue
            kind, hk, H = opened
            try:
                new_st, dm, recs = ratchet.decrypt(s.st, kind, hk, H, env, D.rng, self.now)
            except ratchet.DecryptFail:
                self.rec(D, "RECV", ref, "undecryptable")
                return
            self.accept(D, s, new_st)
            D.seen_envelope[h] = self.now
            self.keys(D, recs)
            self.rec(D, "RECV", ref, "ok")
            self.process_dm(D, s, dm)
            return
        if len(D.held) >= HELD_ENVELOPES_MAX:
            D.held.pop(0)
        D.held.append((ref, env, self.now))
        D.seen_envelope[h] = self.now
        self.rec(D, "RECV", ref, "held")

    def deliver_chunk(self, ref, D, env, h):
        content_id, idx, count = env[2:18], int.from_bytes(env[18:20], "big"), int.from_bytes(env[20:22], "big")
        if count < 1 or idx >= count:
            self.rec(D, "RECV", ref, "Malformed")
            return
        D.chunks.setdefault(content_id, {}).setdefault(idx, (env, self.now))
        D.seen_envelope[h] = self.now
        self.rec(D, "RECV", ref, "held")
        self.try_pointer(D, content_id)

    def try_pointer(self, D, content_id):
        p = D.pending_ptr.get(content_id)
        if p is None:
            return
        have = D.chunks.get(content_id, {})
        if any(i not in have for i in range(p["count"])):
            return
        K_c = prims.derive(SESSION_CONTENT, p["CK"], 32)
        data = b""
        for i in range(p["count"]):
            env = have[i][0]
            try:
                data += prims.aead_open(K_c, bytes(8) + u32(i), env[0:22], env[22:408])
            except prims.AeadFail:
                return
        del D.pending_ptr[content_id]
        del D.chunks[content_id]
        c = data[:p["content_len"]]
        if prims.blake3(c) != p["content_hash"]:
            return
        self.deliver_content(D, p["sender"], p["conv"], c)

    def process_dm(self, D, s, dm):
        """M1b §7.1, §7.4."""
        dtype, flags = dm[0], dm[1]
        off = 2
        conv_peer = None
        if flags & 1:
            conv_peer = dm[off:off + 32]
            off += 32
        if flags & 2:
            off += 16  # orig_device; not used by the harness (no gap requests)
        body = dm[off:]
        pa, pd = s.peer
        if dtype == 3 or (dtype == 4 and not body):
            return  # Ack, or a Setup with no content: nothing for the graph
        if pa != D.account:
            assert not (flags & 1)
            conv = pa
        else:
            assert flags & 1
            conv = conv_peer
        if dtype in (1, 4):
            parse_content(body)
            self.deliver_content(D, (pa, pd), conv, body)
        elif dtype == 2:
            CK, chash, clen, count = body[0:32], body[32:64], int.from_bytes(body[64:68], "big"), int.from_bytes(body[68:70], "big")
            assert len(body) == 70
            content_id = prims.derive(SESSION_CONTENT_ID, CK, 16)
            D.pending_ptr[content_id] = {"CK": CK, "content_hash": chash, "content_len": clen, "count": count,
                                         "sender": (pa, pd), "conv": conv, "arrived_ms": self.now}
            self.try_pointer(D, content_id)

    def deliver_content(self, D, sender, conv, c):
        info = parse_content(c)
        mid = prims.derive(SESSION_MESSAGE_ID, sender[0] + sender[1] + c, 8)
        g = D.graph.setdefault(conv, Conversation())
        if mid in g.msgs:
            return
        g.add(mid, c, info["sent_ms"], info["parents"])
        self.rec(D, "MSG", mid.hex(), c.hex())

    # expiry (M1b §5.9, §6.3-§6.5) ----------------------------------------------------------
    def do_tick(self, D):
        now = self.now
        for s in D.sessions:
            ratchet.tick(s.st, now)
        groups = {}
        for s in D.sessions:
            groups.setdefault(s.peer, []).append(s)
        for s in sessions.tick(D, groups, now, self.events, self.mode6):
            D.sessions.remove(s)
        D.seen_envelope = {h: t for h, t in D.seen_envelope.items() if now - t <= SEEN_ENVELOPE_LIFETIME}
        D.fragments = {k: v for k, v in D.fragments.items() if now - v["arrived_ms"] <= BUNDLE_MAX_LIFETIME}
        D.held = [x for x in D.held if now - x[2] <= BUNDLE_MAX_LIFETIME]
        for cid in list(D.chunks):
            D.chunks[cid] = {i: v for i, v in D.chunks[cid].items() if now - v[1] <= BUNDLE_MAX_LIFETIME}
            if not D.chunks[cid]:
                del D.chunks[cid]


def main():
    h = Harness(sys.argv[1])
    out = h.run()
    with open(sys.argv[2], "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out) + "\n")


if __name__ == "__main__":
    main()

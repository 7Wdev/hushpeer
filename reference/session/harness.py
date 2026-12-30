"""M1 harness of M1b §13: runs a `.hps` script and writes the `.hpt` transcript.

Usage: python harness.py <script.hps> <out.hpt>
"""

import heapq
import sys

import cover_vectors as cv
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
SEEN_ENVELOPE_LIFETIME = 30 * DAY
BUNDLE_MAX_LIFETIME = 72 * 3600 * 1000
HELD_ENVELOPES_MAX = 1000
FRAGMENT_OBJECTS_MAX = 64
FRAGMENT_OBJECTS_PER_LINK = 16          # §6.4 (f224c451): the share of one bringer
FRAGMENT_OBJECTS_ACCOUNTS = 48          # §6.4 (d41b7d9): what accounts own together
FRAGMENT_OBJECT_LIFE = 144 * 3600 * 1000  # §6.4 (d41b7d9): an object ends 144 h after its first fragment
DRAW_WEIGHT = 720720                    # §6.4: w = 720720 / min(n, 16), lcm(1..16)
HELD_CHUNKS_PER_INDEX = 4               # §6.6: while the pointer isn't here
PENDING_CONTENT_MAX = 768 * 1024        # §6.6: for each author, 400 B a pointer and a chunk
CONTENT_OBJECT_MAX_LEN = 65580          # §6.6, §9.1: 13 + 4 x 8 + 65 535
BUNDLE_MAX_LIFETIME_MAILBOX = 30 * 24 * 3600 * 1000

# the cover (M1b §6.1, §6.4-§6.7, text 3363617; the two sizes approved by the owner 2026-12-24)
ENVELOPE_LEN = 400
CONTENT_CHUNK_DATA_LEN = 363
FRAGMENT_OBJECTS_INVITES = 32           # §6.4: requests (0x14) and invite bundles (0x15), places of their own
HELD_ENVELOPES_INVITES = 128            # §6.5: what came under an invite's tag, half from one bringer
HELD_CHUNKS_INVITES = 1500              # §6.6: the same for chunks
HELD_FRAGMENTS_PER_INDEX = 4            # §6.4: while fragment 0 isn't here
FRAGMENTS_UNCHECKED_MAX = 64            # §6.4: in one unchecked object
T_RATCHET, T_CHUNK, T_SETUP, T_REQUEST, T_BUNDLE, T_REINTRO = 0x11, 0x12, 0x13, 0x14, 0x15, 0x16
FRAGMENT_TYPES = (T_SETUP, T_REQUEST, T_BUNDLE, T_REINTRO)
# §6.7: what may come under which tag (by the receiving device's role, Q-CB-2), and §13.2: the tag
# that belongs to a type when a script says no `under`
TYPES_UNDER = {"device": {T_RATCHET, T_CHUNK, T_SETUP, T_REINTRO}, "account": {T_CHUNK, T_REINTRO},   # 0x12 under a device tag: ce7f0df3
               "invite": {T_REQUEST, T_RATCHET, T_CHUNK}, "reply": {T_RATCHET, T_CHUNK}, "lan": {T_BUNDLE}}
UNDER_FOR_TYPE = {T_RATCHET: "device", T_SETUP: "device", T_REINTRO: "device", T_CHUNK: "account",
                  T_REQUEST: "invite", T_BUNDLE: "lan"}

SUITE = 0x02                 # M4c spec D4: suite 0x02 (XWH prekeys, AIK triple signature)
CONTACT_SETUP_LEN = 7176     # M4c S7 §9.3, 8 B less since the cover (M1b §6.4)
INVITE_SETUP_LEN = 9296      # the same, with the 936 B request body (M1a §6.6)
REQUEST_BODY_LEN = 936       # M1a §6.6 (912 before 2026-12-24)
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
        # M1b §3.7 (sessions.py)
        self.mine = False
        self.number = 0              # rule 1, from F
        self.known = 0               # rule 7, from F
        self.quiet_days = None       # rule 2
        self.rule2_retired = False
        self.leaving = False         # rule 3
        self.leave_days = 0
        self.forgotten = False       # rule 7
        self.carried = 0             # rule 4: envelopes carried after F
        self.step = 0                # rule 4: k
        self.copy_ms = None          # rule 4: when the setup last went (orch: stored with the session)
        self.copy_x = 0              # rule 4 (§6.7 point 3): the 8 drawn bytes for the next copy's time
        self.last_carried_ms = None  # proposal for L1: when it last carried an envelope
        self.spk_gen = None          # rule 6: which prekey record of the peer its setup named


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
        self.highest = {}                       # M5a §7.7 session_number.highest, per peer device
        self.renew = set()                      # M5a §7.7 session_number.renew (rule 7)
        self.clock_off = 0                      # sessions_sim only: this device's clock minus the script's
        self.rng = prims.Drbg(seed, name)
        self.sessions = []
        self.seq = 0
        self.seen_envelope = {}  # hash -> arrived_ms
        self.seen_setup = set()
        # §6.4 (3363617): pending objects. Unchecked ones by (type, object_id, bringer), checked ones by
        # (type, object_id, CHECKED); see Harness.deliver_fragment for the fields
        self.fragments = {}
        self.arrivals = 0  # a counter of kept fragments, for "the one that came first"
        self.held = []  # [(ref, env, arrived_ms, pool, bringer)]: pool "main" (1000) or "invite" (128, §6.5)
        self.chunks = {}  # content_id -> {"first_ms", "items": [(index, env, hash, pool, bringer)]}: no pointer yet (§6.6)
        self.requester = False  # Q-CB-2: D_from of an invite_setup (it has the reply tag)
        self.pending_ptr = {}  # content_id -> pointer info, with "have": {index: (data, hash)} (§6.6)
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


# --- the Setup device message (M1b §7.1) -------------------------------------------------------

def parse_setup_dm(dm, own):
    """F's device message: `0x04 ‖ flags ‖ [conv_peer 32] ‖ number u64 ‖ known u64 ‖ [content]`.
    Returns (number, known, content) with content None, c, or (conv_peer, c) from an own device;
    None if it is not a valid Setup."""
    if len(dm) < 2 or dm[0] != 0x04 or dm[1] & ~0x01:
        return None   # bits 1 (resend) and 2 (forward) have no meaning for a Setup (Q-SES-F-6)
    off, conv_peer = 2, None
    if dm[1] & 1:
        if len(dm) < 34:
            return None
        conv_peer, off = dm[2:34], 34
    if len(dm) < off + 16:
        return None
    number = int.from_bytes(dm[off:off + 8], "big")
    known = int.from_bytes(dm[off + 8:off + 16], "big")
    if not (1 <= number < sessions.SESSION_NUMBER_LIMIT) or not known < number:
        return None
    rest = dm[off + 16:]
    if not rest:
        return (number, known, None) if conv_peer is None else None
    try:
        parse_content(rest)
    except ValueError:
        return None
    if own != (conv_peer is not None):
        return None   # §7.4: content from an own device needs self_sync = 1, from a contact 0
    return number, known, (rest if conv_peer is None else (conv_peer, rest))


# --- fragments (M1b §6.4) -------------------------------------------------------------------

def parse_via(w):
    """m1-scripts/s6: `via account <hex32>` (a bound link of that account) or `via link <u64>`."""
    if not w:
        return None
    assert w[0] == "via" and len(w) == 3
    if w[1] == "account":
        a = bytes.fromhex(w[2])
        assert len(a) == 32
        return ("account", a)
    assert w[1] == "link"
    return ("link", int(w[2]))


def parse_tail(w):
    """`[via account <hex32> | via link <u64>] [under <kind>]` (§13.2, m1-scripts/s6)."""
    bringer, under = None, None
    if w and w[0] == "via":
        bringer, w = parse_via(w[:3]), w[3:]
    if w and w[0] == "under":
        assert w[1] in TYPES_UNDER, f"under: no such kind {w[1]}"
        under, w = w[1], w[2:]
    assert not w, f"unexpected {w}"
    return bringer, under


def made_up_fragments(typ, label, count):
    """§13.2 `pieces`: an object of total_len 387 + 378 (count - 1), the label and zeros, split as
    in §6.4. A count beyond 33 has no such object (its list doesn't fit in fragment 0): the line is
    refused (Q-CB-9)."""
    assert typ in FRAGMENT_TYPES, "pieces: type must be 13 to 16"
    assert 1 <= count <= cv.COUNT_MAX and (typ != T_REINTRO or count == 1), "pieces: no such count (Q-CB-9)"
    total = 387 + 378 * (count - 1)
    return fragment(typ, label + bytes(total - 8))


def is_account(owner):
    return owner is not None and owner[0] == "account"

def fragment(typ, obj):
    """§6.4 (3363617): fragment 0 with the list of h_i, then fragments 1 .. count-1."""
    _, _, frags = cv.fragments(typ, obj)
    assert all(len(f) == ENVELOPE_LEN for f in frags)
    return frags


CHECKED = "checked"


def pool_of(typ):
    """§6.4: requests and invite bundles have places of their own."""
    return "invite" if typ in (T_REQUEST, T_BUNDLE) else "main"


def bringer_key(b):
    """§6.4: between two objects with the same object_id, by type, then by bringer: accounts (as
    bytes) before links (as numbers), and nobody's last."""
    if b is None:
        return (2, 0)
    return (0, b[1]) if b[0] == "account" else (1, b[1])


# --- the harness ----------------------------------------------------------------------------

class Harness:
    def __init__(self, path=None, text=None, orders=True):
        if text is None:
            text = open(path, encoding="utf-8").read()
        self.lines = text.split("\n")
        self.rule5 = True           # orch's ruling: a header line `rule5 off` (skip_limit only)
        self.events = []            # (device, what, session id): not part of the transcript
        self.ref_to = {}            # ref -> recipient device name (fragments, ratchet envelopes)
        self.ref_session = {}       # ref -> session id of a ratchet envelope (sessions_sim only)
        self.forgotten_ids = {}     # device name -> session ids lost by `forget` (sessions_sim only)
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
        assert len(env) == ENVELOPE_LEN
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
        if w[0] == "rule5":
            assert w[1] == "off"
            self.rule5 = False
            return
        if w[0] == "now":
            self.now = int(w[1])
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
            bringer, under = parse_tail(w[4:])
            self.do_deliver(int(w[2]), self.devices[w[3]], bringer=bringer, under=under)
        elif verb == "deliver_changed":
            # m1-scripts/s6: <t> deliver_changed <ref> <D_to> byte <n> xor <hex2> [via ...] [under ...]
            assert w[4] == "byte" and w[6] == "xor"
            bringer, under = parse_tail(w[8:])
            env = bytearray(self.refs[int(w[2])])
            assert int(w[5]) < len(env), "deliver_changed: no such byte (Q-CB-9)"
            env[int(w[5])] ^= int(w[7], 16)
            # Q-CB-10: without `under`, the tag that belongs to the type as it was emitted
            self.do_deliver(int(w[2]), self.devices[w[3]], env=bytes(env), bringer=bringer,
                            under=under or UNDER_FOR_TYPE.get(self.refs[int(w[2])][0]))
        elif verb == "pieces":
            # §13.2 (3363617): <t> pieces <D_to> object <hex16> count <n> pieces <which> [type <hex2>]
            # [wrong <hex2>] [via ...] [under ...]: fragments of a made-up object of total_len
            # 387 + 378 (n - 1), its first 8 bytes the label and all others zero
            assert w[3] == "object" and w[5] == "count" and w[7] == "pieces"
            label, count, which = bytes.fromhex(w[4]), int(w[6]), w[8]
            assert len(label) == 8
            rest = w[9:]
            typ, wrong = T_SETUP, 0
            while rest and rest[0] in ("type", "wrong"):
                if rest[0] == "type":
                    typ = int(rest[1], 16)
                else:
                    wrong = int(rest[1], 16)
                rest = rest[2:]
            bringer, under = parse_tail(rest)
            if "-" in which:
                i, j = (int(x) for x in which.split("-"))
                idxs = range(i, j + 1)
            else:
                idxs = range(int(which))
            frags = made_up_fragments(typ, label, count)
            oid = frags[0][1:9]
            for i in idxs:
                env = bytearray(frags[i])
                env[-1] ^= wrong
                self.do_deliver(f"{oid.hex()}:{i}", self.devices[w[2]], env=bytes(env), bringer=bringer,
                                under=under or UNDER_FOR_TYPE.get(typ))
        elif verb == "pending":
            # m1-scripts/s6 (Q-CB-5): <t> pending <D>; every pending object in the draw's order,
            # with the number of fragments it holds
            D = self.devices[w[2]]
            objs = sorted(D.fragments, key=lambda k: self.draw_key(D, k))
            self.rec(D, "PENDING", len(objs), *[f"{k[1].hex()}:{self.held_count(D.fragments[k])}" for k in objs])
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
            # sessions_sim only: <t> forget <D>; D loses its sessions and session_number (M5a §7.7), as
            # when a contact is removed and added again. Held envelopes, fragments, seen_envelope and
            # seen_setup aren't a contact's, so they stay (Q-SES-F-9)
            D = self.devices[w[2]]
            self.forgotten_ids.setdefault(D.name, set()).update(x.session_id for x in D.sessions)
            D.sessions, D.highest, D.renew = [], {}, set()
        elif verb == "clock":
            # sessions_sim only: <t> clock <D> offset_ms <int>; D's clock for session numbers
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
    def do_setup(self, A, B, invite, why="setup"):
        """M1b §3.2; the number and `known` of §3.7 rule 1 go in F. None: the number would be 2^62
        or more, so no session is started (nothing is drawn or emitted)."""
        peer = (B.account, B.device_id)
        known = A.highest.get(peer, 0)
        number = sessions.next_number(known, (self.now + A.clock_off) // 1000)
        if number is None:
            self.events.append((A.name, "number-limit", peer[1].hex()))
            return None
        mode = 0x02 if invite else 0x01
        psk = invite[0] if invite else b""
        if invite:
            # Q-CB-1: the request body has 936 B since 2026-12-24 (M1a §6.6); an older one is refused
            assert len(invite[1]) == REQUEST_BODY_LEN, "invite_setup: the body must have 936 B (Q-CB-1)"
            B.invite_psk = psk  # B created the invite; its prekey is B's spk (M1b §13.2)
            A.requester = True  # Q-CB-2: A has the reply tag from here on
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
            assert len(I) == 16 + 1216 + REQUEST_BODY_LEN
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
        # F: a Setup device message, `number u64 ‖ known u64` and no content (§7.1)
        dm = b"\x04\x00" + u64(number) + u64(known)
        n = ratchet.pieces_for(sess_state, len(dm))
        F = ratchet.encrypt(sess_state, dm, n, rng, self.now, recs)
        # §6.7 point 3 (3363617): the last draw of making a session, right after F is encrypted: the
        # 8 bytes behind the time to the setup's first copy
        copy_x = int.from_bytes(rng.draw(8), "big")
        setup = (u8(SUITE) + u8(1) + u8(mode) + u32(spk_id) + EK_A + ct_s + ct_d + E + F)
        assert len(setup) == (INVITE_SETUP_LEN if invite else CONTACT_SETUP_LEN)
        setup_id = prims.blake3(setup)[:16]
        session_id = prims.blake3(b"hushpeer/v1/session/sid" + setup_id)[:16]
        self.keys(A, recs)
        if invite:
            req = (u8(SUITE) + u8(1) + u8(1) + bytes(8) + u8(0) + u64(0) + u64(0) + u16(len(setup)) + setup)
            frags = fragment(T_REQUEST, req)
        else:
            frags = fragment(T_SETUP, setup)
        for f in frags:
            self.emit(A, f, B)
        s = Session(session_id, setup_id, peer, "initiated", A.next_seq())
        s.st = sess_state
        s.setup_frags = frags
        s.copy_ms = self.now
        s.copy_x = copy_x
        s.mine = True
        s.spk_gen = B.spk_gen
        s.number, s.known = number, known
        A.highest[peer] = number
        A.renew.discard(peer)
        self.add_session(A, s)
        sessions.rule3(self.peer_sessions(A, peer), self.events, A.name)
        if why != "setup":
            self.events.append((A.name, "renew", session_id.hex(), why))
        return s

    def peer_sessions(self, dev, peer):
        return [x for x in dev.sessions if x.peer == peer]

    def add_session(self, dev, s):
        """M1b §3.7 rule 3: with SESSIONS_HELD_MAX held, the new one takes the place of one at once."""
        same = self.peer_sessions(dev, s.peer)
        if len(same) >= sessions.SESSIONS_HELD_MAX:
            v = sessions.held_max_victim(same)
            dev.sessions.remove(v)
            self.events.append((dev.name, "delete-held-max", v.session_id.hex()))
        dev.sessions.append(s)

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
        elen = 64 if mode == 1 else 16 + 1232 + REQUEST_BODY_LEN     # tag || dev_id || DIK_A || body
        E = setup[6712:6712 + elen]
        F = setup[6712 + elen:]
        assert len(F) == ENVELOPE_LEN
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
            dev_id, DIK_A_pub, body = I[0:16], I[16:1232], I[1232:1232 + REQUEST_BODY_LEN]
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
        if F[0] != T_RATCHET:
            return "KeyConfirmationFailed", [], None, None
        opened = ratchet.open_header(s.st, F)
        if opened is None:
            return "KeyConfirmationFailed", [], None, None
        kind, hk, H = opened
        try:
            new_st, dm, frecs = ratchet.decrypt(s.st, kind, hk, H, F, B.rng, self.now)
        except ratchet.DecryptFail:
            return "KeyConfirmationFailed", [], None, None
        setup_dm = parse_setup_dm(dm, acc == B.account)
        if setup_dm is None:
            return "Malformed", [], None, None   # §3.4 step 7: nothing is kept
        s.number, s.known, content = setup_dm
        s.st = new_st
        s.created_seq = B.next_seq()
        s.last_dec_seq = B.next_seq()
        s.last_recv_ms = self.now
        B.seen_setup.add(setup_id)
        return "ok", recs + frecs, s, content

    # sending (M1b §7.2) --------------------------------------------------------------------
    def active_session(self, D, peer):
        return sessions.in_use(self.peer_sessions(D, peer))

    def session_for_send(self, D, r):
        """Rules 5, 6 and 7: the next envelope goes in a new session, whose setup is emitted here,
        before a pointer's chunks and the envelopes (§13.4)."""
        peer = (r.account, r.device_id)
        s = self.active_session(D, peer)
        why = None
        if peer in D.renew:
            why = "rule7"
        elif self.rule5 and s is not None and sessions.due(s):
            why = "rule5"
        elif s is not None and sessions.unanswered(s) and s.spk_gen is not None and r.spk_gen > s.spk_gen:
            why = "rule6"
        if why is not None:
            n = self.do_setup(D, r, invite=None, why=why)
            if n is not None:
                return self.active_session(D, peer)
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
                head = u8(T_CHUNK) + content_id + u16(i) + u16(count)   # §6.6 (3363617)
                self.emit(D, head + prims.aead_seal(K_c, bytes(8) + u32(i), head, data))
            ptr[reader(r)] = CK + prims.blake3(c) + u32(len(c)) + u16(count)
        for r, s in plan:
            if s is None:
                self.rec(D, "NOSESSION", r.name)
                continue
            # rule 4: the copies of every setup that is due, smallest number first; none to an own
            # device, where the node decides (f224c451, §3.7 rule 4, §13.4)
            for x in sorted(self.peer_sessions(D, s.peer), key=sessions.key) if r.account != D.account else []:
                this = x is s
                if sessions.wants_copy(x, this) and sessions.copy_due(x, this, self.now):
                    for f in x.setup_frags:
                        self.emit(D, f, r)
                    self.draw_copy_x(D, x)
                    sessions.after_copy(x, this, self.now)
                    self.events.append((D.name, "copy", x.session_id.hex()))
            s.carried += 1
            s.last_carried_ms = self.now
            own = r.account == D.account
            flags = b"\x01" + account if own else b"\x00"
            dm = (b"\x01" + flags + c) if inline else (b"\x02" + flags + ptr[reader(r)])
            n = ratchet.pieces_for(s.st, len(dm))
            assert n is not None
            recs = []
            env = ratchet.encrypt(s.st, dm, n, D.rng, self.now, recs)
            self.keys(D, recs)
            self.ref_session[self.emit(D, env, r)] = s.session_id

    # receiving -----------------------------------------------------------------------------
    def has_row(self, D, under):
        """Q-CB-2: which kinds of tag a script's device has rows for."""
        if under in ("device", "account"):
            return True
        if under == "invite":
            return D.invite_psk is not None
        if under == "reply":
            return D.requester
        return D.invite_psk is None          # lan: a joiner waiting for a bundle, never the inviter

    def do_deliver(self, ref, D, env=None, bringer=None, under=None):
        """ref names the envelope in the records; env, if given, is what is delivered (a changed or
        made-up one); bringer: ("account", bytes) or ("link", int) or None (§6.4, m1-scripts/s6);
        under: the kind of tag in slot 0 (§13.2), by default the one that belongs to the type."""
        if env is None:
            env = self.refs[ref]
        if under is None:
            under = UNDER_FOR_TYPE.get(env[0])
        h = prims.blake3(env)[:16]
        # §6.4 the order of the checks: 1. (the cover, then) seen_envelope
        if h in D.seen_envelope:
            self.rec(D, "RECV", ref, "dup")
            return
        # 2. the type has to fit the tag by the table of §6.7 (Q-CB-2: and the device has the row)
        if (len(env) != ENVELOPE_LEN or under is None or not self.has_row(D, under)
                or env[0] not in TYPES_UNDER[under]):
            self.rec(D, "RECV", ref, "Malformed")
            return
        typ = env[0]
        pool = "invite" if under == "invite" else "main"   # §6.5, §6.6 (Q-CB-8)
        if typ in FRAGMENT_TYPES:
            self.deliver_fragment(ref, D, env, h, bringer)
        elif typ == T_CHUNK:
            self.deliver_chunk(ref, D, env, h, pool, bringer)
        else:
            self.deliver_ratchet(ref, D, env, h, pool, bringer)

    # fragments (§6.4, 3363617) ---------------------------------------------------------------
    #
    # D.fragments[(type, object_id, bringer)]  an unchecked object, its bringer's:
    #     {"frags": [(seq, idx, data, h, arrived_ms)], "arrived_ms", "last_new_ms"}
    # D.fragments[(type, object_id, CHECKED)]  a checked one:
    #     {"f0", "count", "total_len", "data": {idx: data}, "hashes": [h], "arrived_ms",
    #      "last_new_ms", "owner", "by": {bringer: n}}

    def owner_of(self, k, o):
        return o["owner"] if k[2] == CHECKED else k[2]

    def held_count(self, o):
        return len(o["data"]) if "data" in o else len(o["frags"])

    def draw_key(self, D, k):
        return (k[1], k[0], bringer_key(self.owner_of(k, D.fragments[k])))

    def weight_n(self, D, k):
        """§6.4: n of the weight. A checked object: its different fragments; an unchecked one: the
        different indices that all unchecked objects with its type and object_id have together."""
        o = D.fragments[k]
        if k[2] == CHECKED:
            return len(o["data"])
        return len({f[1] for kk, oo in D.fragments.items()
                    if kk[2] != CHECKED and kk[:2] == k[:2] for f in oo["frags"]})

    def make_place(self, D, typ, owner):
        """§6.4: the place of a new object of `owner` in the pool of its type."""
        pool = pool_of(typ)
        objs = [k for k in D.fragments if pool_of(k[0]) == pool]
        owned = [k for k in objs if self.owner_of(k, D.fragments[k]) == owner]
        if owner is not None and len(owned) >= FRAGMENT_OBJECTS_PER_LINK:
            self.drop_drawn(D, owned)
            return
        if pool == "main":
            accounts = [k for k in objs if is_account(self.owner_of(k, D.fragments[k]))]
            if is_account(owner) and len(accounts) >= FRAGMENT_OBJECTS_ACCOUNTS:
                per = {}
                for k in accounts:
                    per.setdefault(self.owner_of(k, D.fragments[k]), []).append(k)
                most = max(len(v) for v in per.values())
                if len(owned) >= most:
                    self.drop_drawn(D, owned)
                else:
                    self.drop_drawn(D, [k for v in per.values() if len(v) == most for k in v])
            elif len(objs) >= FRAGMENT_OBJECTS_MAX:
                cands = [k for k in objs if not is_account(self.owner_of(k, D.fragments[k]))]
                assert cands   # §6.4: "there always is one"
                self.drop_drawn(D, cands)
        elif len(objs) >= FRAGMENT_OBJECTS_INVITES:
            self.drop_drawn(D, objs)    # Q-CB-8: in the 32, accounts and links alike

    def drop_object(self, D, k):
        o = D.fragments.pop(k)
        for fh in (o["hashes"] if k[2] == CHECKED else [f[3] for f in o["frags"]]):
            D.seen_envelope.pop(fh, None)

    def drop_drawn(self, D, cands):
        """§6.4: which pending object goes is drawn. Candidates in the draw's order; weight
        720720 / min(n, 16); 8 bytes of the device's generator, big-endian, mod W."""
        cands = sorted(cands, key=lambda k: self.draw_key(D, k))
        ws = [DRAW_WEIGHT // min(self.weight_n(D, k), 16) for k in cands]
        x = int.from_bytes(D.rng.draw(8), "big") % sum(ws)
        for k, w in zip(cands, ws):
            if x < w:
                break
            x -= w
        self.drop_object(D, k)
        self.events.append((D.name, "fragment-object-drawn", k[1].hex()))

    def deliver_fragment(self, ref, D, env, h, bringer=None):
        typ, oid, idx = env[0], env[1:9], env[9]
        # 3. index <= 32, and 0 for a ReintroNotice
        if idx > 32 or (typ == T_REINTRO and idx != 0):
            self.rec(D, "RECV", ref, "Malformed")
            return
        if idx == 0:
            # 4. count and total_len, then object_id; either way not kept if it fails
            c, total = env[10], int.from_bytes(env[11:13], "big")
            if not (1 <= c <= cv.COUNT_MAX) or total < 1 or cv.count_for(total) != c or (typ == T_REINTRO and c != 1):
                self.rec(D, "RECV", ref, "Malformed")
                return
            if cv.object_id_of(env) != oid:
                self.rec(D, "RECV", ref, "undecryptable")
                return
            if c == 1 and any(env[13 + total:]):
                self.rec(D, "RECV", ref, "Malformed")
                return
            self.fragment_zero(ref, D, env, h, bringer)
            return
        ck = (typ, oid, CHECKED)
        o = D.fragments.get(ck)
        data = env[10:]
        if o is not None:
            # 5. a fragment of a checked object, compared with the list at once
            if idx >= o["count"] or cv.h_i(typ, idx, data) != o["f0"][13 + 12 * (idx - 1):13 + 12 * idx]:
                self.rec(D, "RECV", ref, "undecryptable")
                return
            # a new fragment (one that is here already is dup): whose it is (§6.4, Q-HB-1)
            if bringer is not None and bringer != o["owner"]:
                n = o["by"].get(bringer, 0) + 1
                if n > o["by"].get(o["owner"], 0):
                    pool = pool_of(typ)
                    objs = [k for k in D.fragments if pool_of(k[0]) == pool]
                    full = sum(1 for k in objs if self.owner_of(k, D.fragments[k]) == bringer) >= FRAGMENT_OBJECTS_PER_LINK
                    accounts = sum(1 for k in objs if is_account(self.owner_of(k, D.fragments[k])))
                    if not full and not (pool == "main" and is_account(bringer) and not is_account(o["owner"])
                                         and accounts >= FRAGMENT_OBJECTS_ACCOUNTS):
                        o["owner"] = bringer
            if bringer is not None:
                o["by"][bringer] = o["by"].get(bringer, 0) + 1
            o["data"][idx] = data
            o["last_new_ms"] = self.now
            o["hashes"].append(h)
            D.seen_envelope[h] = self.now
            if len(o["data"]) < o["count"]:
                self.rec(D, "RECV", ref, "held")
                return
            self.complete(ref, D, ck, h)
            return
        # 6. a fragment of an unchecked object, or of none yet: its limits and the shares
        uk = (typ, oid, bringer)
        u = D.fragments.get(uk)
        if u is not None:
            if (sum(1 for f in u["frags"] if f[1] == idx) >= HELD_FRAGMENTS_PER_INDEX
                    or len(u["frags"]) >= FRAGMENTS_UNCHECKED_MAX):
                self.rec(D, "RECV", ref, "HoldFull")
                return
        else:
            self.make_place(D, typ, bringer)
            u = D.fragments[uk] = {"frags": [], "arrived_ms": self.now, "last_new_ms": self.now}
        D.arrivals += 1
        u["frags"].append((D.arrivals, idx, data, h, self.now, bringer))
        u["last_new_ms"] = self.now          # Q-CB-6: every fragment that is kept is new
        D.seen_envelope[h] = self.now
        self.rec(D, "RECV", ref, "held")

    def fragment_zero(self, ref, D, env, h, bringer):
        """§6.4 'When fragment 0 comes' and fits its object_id: the unchecked objects end; of what
        fits the list the first for each index stays; the checked object is placed as a new one."""
        typ, oid, count = env[0], env[1:9], env[10]
        ck = (typ, oid, CHECKED)
        assert ck not in D.fragments   # the same fragment 0 is dup, another one doesn't fit oid
        parts = sorted((f for k, u in D.fragments.items() if k[2] != CHECKED and k[:2] == (typ, oid)
                        for f in u["frags"]), key=lambda f: f[0])
        for k in [k for k in D.fragments if k[2] != CHECKED and k[:2] == (typ, oid)]:
            del D.fragments[k]
        stay = {}
        for f in parts:
            seq, idx, data, fh, t, b = f
            if (idx < count and idx not in stay
                    and cv.h_i(typ, idx, data) == env[13 + 12 * (idx - 1):13 + 12 * idx]):
                stay[idx] = f
            else:
                D.seen_envelope.pop(fh, None)       # the rest goes and leaves seen_envelope
        D.arrivals += 1
        stay[0] = (D.arrivals, 0, env, h, self.now, bringer)
        # whose it is: most staying fragments, fragment 0 included; nobody's count for nobody; a tie
        # goes to the one whose first staying fragment came first (Q-CB-7)
        by, first = {}, {}
        for seq, idx, data, fh, t, b in stay.values():
            if b is not None:
                by[b] = by.get(b, 0) + 1
                first[b] = min(first.get(b, seq), seq)
        owner = min(by, key=lambda b: (-by[b], first[b])) if by else None
        o = {"f0": env, "count": count, "total_len": int.from_bytes(env[11:13], "big"),
             "data": {idx: (f[2] if idx else None) for idx, f in stay.items()},
             "hashes": [f[3] for f in stay.values()],
             "arrived_ms": min(f[4] for f in stay.values()), "last_new_ms": self.now,
             "owner": owner, "by": by}
        D.seen_envelope[h] = self.now
        if len(o["data"]) == count:
            # Q-CB-3: complete at once, so it takes no place and nothing is drawn
            D.fragments[ck] = o
            self.complete(ref, D, ck, h)
            return
        self.make_place(D, typ, owner)
        D.fragments[ck] = o
        self.rec(D, "RECV", ref, "held")

    def complete(self, ref, D, ck, h):
        """All count fragments are here: the object is put together, cut to total_len and handed
        on. Its fragments are deleted, whatever the result (Q-R4)."""
        o = D.fragments.pop(ck)
        typ = ck[0]
        whole = cv.assemble([o["f0"]] + [u8(typ) + ck[1] + u8(i) + o["data"][i] for i in range(1, o["count"])])
        D.seen_envelope.pop(h, None)     # the last one enters seen_envelope by the result
        if whole is None:
            self.rec(D, "RECV", ref, "Malformed")   # padding that isn't zero (§6.4)
            return
        if typ in (T_BUNDLE, T_REINTRO):
            # Q-CB-4: the harness has no M1a §6.3 and no M5a §6.3
            D.seen_envelope[h] = self.now
            self.rec(D, "RECV", ref, "ok")
            return
        if typ == T_SETUP:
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
        result, recs, s, content = self.open_setup(D, setup)
        self.keys(D, recs)
        if result != "ok":
            if result != "dup":
                # §6.4 (f003c013, Q-CB-12): a completed setup that gives no session leaves all its
                # fragments unseen, the last one included, whatever the reason; dup keeps them seen
                for fh in o["hashes"]:
                    D.seen_envelope.pop(fh, None)
            self.rec(D, "RECV", ref, result)
            return
        D.seen_envelope[h] = self.now
        # §3.4 step 8 (3839767): §3.7 rules 1, 7 and 3, in this order, then F's content. The held
        # maximum is rule 3's, so a session that rule 7 has just made leave is the first to make room.
        D.highest[s.peer] = max(D.highest.get(s.peer, 0), s.number)
        if sessions.KNOBS["rule7_before_rule3"]:
            if not sessions.KNOBS["held_max_after_rule7"]:
                self.add_session(D, s)
            forgot = sessions.rule7([x for x in self.peer_sessions(D, s.peer) if x is not s], s, s.known,
                                    self.events, D.name)
            if sessions.KNOBS["held_max_after_rule7"]:
                self.add_session(D, s)
            sessions.opened(s, self.peer_sessions(D, s.peer), self.events, D.name)
        else:
            self.add_session(D, s)
            L = self.peer_sessions(D, s.peer)
            sessions.opened(s, L, self.events, D.name)
            forgot = sessions.rule7(L, s, s.known, self.events, D.name)
        if forgot:
            D.renew.add(s.peer)
        self.rec(D, "RECV", ref, "ok")
        if content:
            self.content_dm(D, s, content)
        # retry held ratchet envelopes against the new session, in arrival order
        for item in list(D.held):
            href, henv = item[0], item[1]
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
        sessions.opened(s, self.peer_sessions(D, s.peer), self.events, D.name)

    def half_counts(self, D, bringer):
        """§6.5, §6.6 (78b36820): the half of the 1000 holds for a known bringer that isn't an own
        device (a bound link of D's own account)."""
        return bringer is not None and bringer != ("account", D.account)

    def deliver_ratchet(self, ref, D, env, h, pool="main", bringer=None):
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
        # §6.5 (3363617): what came under an invite's tag has places of its own, 128, at most half of
        # them from one bringer; the rest shares the 1000 (Q-CB-8)
        mine = [x for x in D.held if x[3] == pool]
        if pool == "invite":
            full = (len(mine) >= HELD_ENVELOPES_INVITES or bringer is not None and
                    sum(1 for x in mine if x[4] == bringer) >= HELD_ENVELOPES_INVITES // 2)
        else:
            # §6.5 (78b36820): at most half of the 1000 from one bringer, an own device excepted
            full = (len(mine) >= HELD_ENVELOPES_MAX or self.half_counts(D, bringer) and
                    sum(1 for x in mine if x[4] == bringer) >= HELD_ENVELOPES_MAX // 2)
        if full:
            # §6.4 (orch, 7989174512): no room, not kept and not marked as seen
            self.rec(D, "RECV", ref, "HoldFull")
            return
        D.held.append((ref, env, self.now, pool, bringer))
        D.seen_envelope[h] = self.now
        self.rec(D, "RECV", ref, "held")

    def deliver_chunk(self, ref, D, env, h, pool="main", bringer=None):
        content_id, idx, count = env[1:17], int.from_bytes(env[17:19], "big"), int.from_bytes(env[19:21], "big")
        if count < 1 or idx >= count:
            self.rec(D, "RECV", ref, "Malformed")
            return
        p = D.pending_ptr.get(content_id)
        if p is not None:
            # §6.6 (f224c451): the pointer is here; a chunk counts only once it opens
            data = self.open_chunk(p, env)
            if data is None:
                self.rec(D, "RECV", ref, "undecryptable")   # neither kept nor seen
                return
            D.seen_envelope[h] = self.now
            if idx not in p["have"]:
                p["have"][idx] = (data, h)
                p["last_new_ms"] = self.now
            self.rec(D, "RECV", ref, "held")
            self.pointer_progress(D, content_id)
            return
        # the pointer isn't here yet: 4 for each index (over both pools, Q-CB-8), 1000 of all contents
        # without a pointer; under an invite's tag 1500 instead, half from one bringer (§6.6, 3363617)
        c = D.chunks.get(content_id)
        if c is not None and sum(1 for it in c["items"] if it[0] == idx) >= HELD_CHUNKS_PER_INDEX:
            self.rec(D, "RECV", ref, "HoldFull")
            return
        mine = [it for v in D.chunks.values() for it in v["items"] if it[3] == pool]
        if pool == "invite":
            full = (len(mine) >= HELD_CHUNKS_INVITES or bringer is not None and
                    sum(1 for it in mine if it[4] == bringer) >= HELD_CHUNKS_INVITES // 2)
        else:
            # §6.6 (78b36820): the same half of the 1000 for one bringer, an own device excepted
            full = (len(mine) >= HELD_ENVELOPES_MAX or self.half_counts(D, bringer) and
                    sum(1 for it in mine if it[4] == bringer) >= HELD_ENVELOPES_MAX // 2)
        if full:
            self.rec(D, "RECV", ref, "HoldFull")
            return
        if c is None:
            c = D.chunks[content_id] = {"first_ms": self.now, "items": []}
        c["items"].append((idx, env, h, pool, bringer))
        D.seen_envelope[h] = self.now
        self.rec(D, "RECV", ref, "held")

    def open_chunk(self, p, env):
        """A chunk opens with the pointer's CK if its count is the pointer's and its index below it."""
        idx, count = int.from_bytes(env[17:19], "big"), int.from_bytes(env[19:21], "big")
        if count != p["count"] or idx >= p["count"]:
            return None
        try:
            return prims.aead_open(p["K_c"], bytes(8) + u32(idx), env[0:21], env[21:400])
        except prims.AeadFail:
            return None

    def drop_content(self, D, content_id):
        """A pending content goes before it is complete: its chunks leave seen_envelope (§6.3)."""
        p = D.pending_ptr.pop(content_id)
        for _, fh in p["have"].values():
            D.seen_envelope.pop(fh, None)
        self.events.append((D.name, "content-dropped", content_id.hex()))

    def pointer_progress(self, D, content_id):
        """After a pointer or a new chunk: deliver if complete; else the author's limit (§6.6)."""
        p = D.pending_ptr[content_id]
        if all(i in p["have"] for i in range(p["count"])):
            del D.pending_ptr[content_id]
            c = b"".join(p["have"][i][0] for i in range(p["count"]))[:p["content_len"]]
            if prims.blake3(c) != p["content_hash"]:
                return                                  # §7.2 step 4: a mismatch drops the message
            self.deliver_content(D, p["sender"], p["conv"], c)
            return
        author = p["sender"][0]
        mine = lambda: [cid for cid, q in D.pending_ptr.items() if q["sender"][0] == author]
        size = lambda: sum(ENVELOPE_LEN * (1 + len(D.pending_ptr[cid]["have"])) for cid in mine())
        while size() > PENDING_CONTENT_MAX:
            others = [cid for cid in mine() if cid != content_id]
            if not others:
                break
            self.drop_content(D, min(others, key=lambda cid: (D.pending_ptr[cid]["last_new_ms"], cid)))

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
        if dtype in (3, 4):
            return  # Ack; a Setup is valid only in F (§7.1): in a later message it is dropped
        if pa != D.account:
            assert not (flags & 1)
            conv = pa
        else:
            assert flags & 1
            conv = conv_peer
        if dtype == 1:
            parse_content(body)
            self.deliver_content(D, (pa, pd), conv, body)
        elif dtype == 2:
            CK, chash, clen, count = body[0:32], body[32:64], int.from_bytes(body[64:68], "big"), int.from_bytes(body[68:70], "big")
            assert len(body) == 70
            if clen > CONTENT_OBJECT_MAX_LEN:
                return                                  # §6.6: no content object is that long
            content_id = prims.derive(SESSION_CONTENT_ID, CK, 16)
            if content_id in D.pending_ptr:
                return
            p = D.pending_ptr[content_id] = {
                "CK": CK, "K_c": prims.derive(SESSION_CONTENT, CK, 32), "content_hash": chash,
                "content_len": clen, "count": count, "sender": (pa, pd), "conv": conv,
                "arrived_ms": self.now, "last_new_ms": self.now, "have": {}}
            # §6.6: each chunk held for it is tried; for each index the first that opens stays, in
            # the order they came; the others go and leave seen_envelope
            for idx, env, fh, _, _ in D.chunks.pop(content_id, {"items": []})["items"]:
                data = self.open_chunk(p, env)
                if data is not None and idx not in p["have"]:
                    p["have"][idx] = (data, fh)
                else:
                    D.seen_envelope.pop(fh, None)
            self.pointer_progress(D, content_id)

    def content_dm(self, D, s, c):
        """F's content (§3.4 step 8, §7.4): the content of a Setup follows the rule of Inline."""
        pa, pd = s.peer
        conv = pa
        if pa == D.account:
            conv, c = c
        self.deliver_content(D, (pa, pd), conv, c)

    def deliver_content(self, D, sender, conv, c):
        info = parse_content(c)
        mid = prims.derive(SESSION_MESSAGE_ID, sender[0] + sender[1] + c, 8)
        g = D.graph.setdefault(conv, Conversation())
        if mid in g.msgs:
            return
        g.add(mid, c, info["sent_ms"], info["parents"])
        self.rec(D, "MSG", mid.hex(), c.hex())

    def copies_by_itself(self, D):
        """§3.7 rule 4, by itself (3839767): at a tick, the copies whose time has come, of sessions
        that carried an envelope in the last 72 h (<=); by peer (account_id, device_id), and for each
        the smallest number first."""
        for x in D.sessions:
            if x.last_carried_ms is not None and self.now < x.last_carried_ms:
                x.last_carried_ms = self.now   # a clock read earlier starts the 72 h again
        peers = sorted({x.peer for x in D.sessions if x.peer[0] != D.account})   # none to an own device
        for peer in peers:
            r = self.device_by_id(*peer)
            for x in sorted(self.peer_sessions(D, peer), key=sessions.key):
                if (sessions.wants_copy(x, False) and x.last_carried_ms is not None
                        and self.now - x.last_carried_ms <= BUNDLE_MAX_LIFETIME
                        and sessions.copy_due(x, False, self.now)):
                    for f in x.setup_frags:
                        self.emit(D, f, r)
                    self.draw_copy_x(D, x)
                    sessions.after_copy(x, False, self.now)
                    self.events.append((D.name, "copy", x.session_id.hex(), "by-itself"))

    def draw_copy_x(self, D, x):
        """§6.7 point 3 (3363617): with each copy, right after its fragments are emitted."""
        x.copy_x = int.from_bytes(D.rng.draw(8), "big")

    # expiry (M1b §5.9, §6.3-§6.5) ----------------------------------------------------------
    def do_tick(self, D):
        now = self.now
        for s in D.sessions:
            ratchet.tick(s.st, now)
        groups = {}
        for s in D.sessions:
            groups.setdefault(s.peer, []).append(s)
        for s in sessions.tick(D, groups, now, self.events):
            D.sessions.remove(s)
        D.seen_envelope = {h: t for h, t in D.seen_envelope.items() if now - t <= SEEN_ENVELOPE_LIFETIME}
        age = "last_new_ms" if sessions.KNOBS["object_age_from_last_new"] else "arrived_ms"
        for k in [k for k, v in D.fragments.items() if now - v[age] > BUNDLE_MAX_LIFETIME
                  or now - v["arrived_ms"] > FRAGMENT_OBJECT_LIFE]:   # §6.4 (d41b7d9): 144 h from the first
            # §6.4 (build correction, 2026-12-23): their fragments leave seen_envelope in the same step
            self.drop_object(D, k)
        if sessions.KNOBS["held_expiry_unseen"]:
            # Q-FS-6 (orch's ruling, 2026-12-24; to be checked against the 39 first): an expired held
            # ratchet envelope leaves seen_envelope too
            for x in D.held:
                if now - x[2] > BUNDLE_MAX_LIFETIME:
                    D.seen_envelope.pop(prims.blake3(x[1])[:16], None)
        D.held = [x for x in D.held if now - x[2] <= BUNDLE_MAX_LIFETIME]
        # §6.6 (f224c451): a content's chunks without a pointer go 72 h after its first chunk; a
        # pointer, with its chunks, 30 d after the last new chunk or itself; both leave seen_envelope
        for cid in [c for c, v in D.chunks.items() if now - v["first_ms"] > BUNDLE_MAX_LIFETIME]:
            for _, _, fh, _, _ in D.chunks.pop(cid)["items"]:
                D.seen_envelope.pop(fh, None)
        for cid in [c for c, p in D.pending_ptr.items() if now - p["last_new_ms"] > BUNDLE_MAX_LIFETIME_MAILBOX]:
            self.drop_content(D, cid)
        # §3.7 rule 4 (3839767): the copies by themselves go at the end of the tick, after
        # everything that it deletes
        if sessions.KNOBS["copy_by_itself"]:
            self.copies_by_itself(D)


def main():
    h = Harness(sys.argv[1])
    out = h.run()
    with open(sys.argv[2], "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out) + "\n")


if __name__ == "__main__":
    main()

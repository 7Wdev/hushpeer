"""Drives the M1 harness (harness.py) line by line under a network model, for M1b §3.7.

Every run is also an M1 script (§13.2): `Sim.script()` returns its text, so a run can be handed to
the Rust side as is, and its transcript compared by checksum. The network model (loss, delay,
links that are down) only decides which `deliver` lines are written, and when; it draws from its
own `random.Random(seed)`, never from the devices' generators.

Results are counted from the transcript records and the harness's side events (not part of the
transcript): for each message, whether its envelope was delivered to a recipient, and whether that
recipient's graph got it.
"""

import heapq
import random

import harness
import sessions

MIN = 60_000
HOUR = 60 * MIN
DAY = 24 * HOUR

ACC = {"A": bytes([0xA1]) * 32, "B": bytes([0xB2]) * 32}
DEVICES = {   # as docs/spec/m1-scripts/gen.py
    "A1": ("A", bytes([0x11]) * 16, bytes([0x21]) * 32, 1, bytes([0x31]) * 32),
    "A2": ("A", bytes([0x12]) * 16, bytes([0x22]) * 32, 1, bytes([0x32]) * 32),
    "B1": ("B", bytes([0x13]) * 16, bytes([0x23]) * 32, 7, bytes([0x33]) * 32),
    "B2": ("B", bytes([0x14]) * 16, bytes([0x24]) * 32, 3, bytes([0x34]) * 32),
}


class Link:
    def __init__(self, loss=0.0, delay=(1, 1), up=True):
        self.loss, self.delay, self.up = loss, delay, up
        self.frag_up = True      # False: every fragment on this link is lost, the rest goes


class Sim:
    def __init__(self, name, seed, devices=("A1", "B1"), now=1_764_000_000_000, net_seed=None, orders=False):
        self.name = name
        self.t = now
        self.h = harness.Harness(text="", orders=orders)
        self.lines = []
        self.rng = random.Random(seed if net_seed is None else net_seed)
        self.devs = list(devices)
        self.links = {(a, b): Link() for a in devices for b in devices if a != b}
        self.queue = []      # (t, n, ref, to)
        self.qn = 0
        self.msgs = []       # (mid, sender, {recipient: envelope ref})
        self.delivered = {}  # (ref, to) -> times delivered
        self.emitter = {}    # ref -> sending device
        self._line("hushpeer-m1-script 1")
        self._line(f"name {name}")
        self._line(f"seed {seed}")
        self._line(f"now {now}")
        for d in devices:
            a, did, dik, spk_id, spk = DEVICES[d]
            self._line(f"device {d} account {ACC[a].hex()} device_id {did.hex()} dik_seed {dik.hex()} "
                       f"spk_id {spk_id} spk_seed {spk.hex()}")

    # script lines ---------------------------------------------------------------------------
    def _line(self, text):
        self.lines.append(text)
        self.h.feed(len(self.lines), text)

    def script(self):
        return "\n".join(self.lines) + "\n"

    def transcript(self):
        return "\n".join(self.h.finish()) + "\n"

    # time and the network -------------------------------------------------------------------
    def advance(self, t):
        """Deliver everything due up to t, in time order, then move the clock to t."""
        while self.queue and self.queue[0][0] <= t:
            tt, _, ref, to = heapq.heappop(self.queue)
            self.t = max(self.t, tt)
            self._line(f"{self.t} deliver {ref} {to}")
            self.delivered[(ref, to)] = self.delivered.get((ref, to), 0) + 1
        self.t = max(self.t, t)

    def wait(self, dt):
        self.advance(self.t + dt)

    def route(self, ref, frm, to, delay=None):
        ln = self.links[(frm, to)]
        if not ln.up or self.rng.random() < ln.loss:
            return
        if not ln.frag_up and self.h.refs[ref][0] in harness.FRAGMENT_TYPES:   # §6.1 (3363617): byte 0 is the type
            return
        lo, hi = ln.delay
        d = self.rng.randint(lo, hi)
        if delay is not None:
            d = delay
        heapq.heappush(self.queue, (self.t + d, self.qn, ref, to))
        self.qn += 1

    # actions ---------------------------------------------------------------------------------
    def send(self, frm, to_account, text=None, delay=None):
        """A Text to an account; returns its message id. delay: this one's envelopes take that long."""
        self.advance(self.t + 1)
        n0 = len(self.h.refs)
        o0 = len(self.h.out)
        text = text if text is not None else f"m{len(self.msgs)}".encode()
        self._line(f"{self.t} send {frm} {ACC[to_account].hex()} text {text.hex()}")
        new = list(range(n0, len(self.h.refs)))
        mid = None
        for rec in self.h.out[o0:]:
            w = rec.split()
            if w[1] == frm and w[2] == "MSG":
                mid = w[3]
                break
        env_for = {}
        for ref in new:
            self.emitter[ref] = frm
            to = self.h.ref_to.get(ref)
            assert to is not None, "texts are short: inline, no chunks"
            env_for[to] = ref        # the last one for a recipient is the message's envelope
            self.route(ref, frm, to, delay)
        self.msgs.append((mid, frm, env_for))
        return mid

    def setup(self, frm, to):
        self.advance(self.t + 1)
        n0 = len(self.h.refs)
        self._line(f"{self.t} setup {frm} {to}")
        for ref in range(n0, len(self.h.refs)):
            self.emitter[ref] = frm
            self.route(ref, frm, to)

    def tick(self, dev=None):
        for d in ([dev] if dev else self.devs):
            n0 = len(self.h.refs)
            self._line(f"{self.t} tick {d}")
            for ref in range(n0, len(self.h.refs)):     # §3.7 rule 4: copies that go by themselves
                self.emitter[ref] = d
                self.route(ref, d, self.h.ref_to[ref])

    def prekey(self, dev, spk_id, seed_byte):
        self._line(f"{self.t} prekey {dev} spk_id {spk_id} spk_seed {(bytes([seed_byte]) * 32).hex()}")

    def forget(self, dev):
        self._line(f"{self.t} forget {dev}")

    def clock(self, dev, offset_ms):
        self._line(f"{self.t} clock {dev} offset_ms {offset_ms}")

    def prekey_delete(self, dev, spk_id):
        self._line(f"{self.t} prekey_delete {dev} spk_id {spk_id}")

    def days(self, n, step=DAY, ticks=True):
        """Rest for n days, every device ticking once a step."""
        end = self.t + n * DAY
        while self.t + step <= end:
            self.wait(step)
            if ticks:
                self.tick()
        self.advance(end)

    def flush(self):
        """Deliver everything still queued."""
        if self.queue:
            self.advance(max(t for t, _, _, _ in self.queue))

    # results ---------------------------------------------------------------------------------
    def got(self):
        """(device, mid) pairs that reached a device's graph."""
        out = set()
        for rec in self.h.out:
            w = rec.split()
            if w[2] == "MSG":
                out.add((w[1], w[3]))
        return out

    def report(self, since=0):
        """Per (sender, recipient): sent, envelope delivered, received, and delivered-but-lost."""
        got = self.got()
        rows = {}
        lost = []
        for i, (mid, frm, env_for) in enumerate(self.msgs):
            if i < since:
                continue
            for to, ref in env_for.items():
                r = rows.setdefault((frm, to), [0, 0, 0, 0])
                r[0] += 1
                d = self.delivered.get((ref, to), 0) > 0
                g = (to, mid) in got
                r[1] += d
                r[2] += g
                if d and not g:
                    r[3] += 1
                    lost.append((i, frm, to, ref))
        return rows, lost

    def events(self, what=None):
        return [e for e in self.h.events if what is None or e[1] == what]

    def sessions_of(self, dev):
        D = self.h.devices[dev]
        return [(s.session_id.hex()[:8], s.number, s.status, "L" if s.leaving else "", "F" if s.forgotten else "",
                 s.quiet_days, s.st.ec["Ns"], s.st.ec["PN"]) for s in D.sessions]

    def sending(self, dev, peer):
        D = self.h.devices[dev]
        P = self.h.devices[peer]
        s = self.h.active_session(D, (P.account, P.device_id))
        return None if s is None else s.session_id.hex()[:8]

"""The two device-link state machines of M5a §2 (E: the existing device; N: the new one).

Both are driven explicitly: `recv(link, msg_type, body, now)` returns the messages to send as
`(link, msg_type, body)` and records events in `self.events`; `tick(now)` applies the timeouts.
All randomness comes from a prims.Drbg in a fixed order (READING, Q-M5a-8), and every drawn
value is logged in `self.drawn` so vectors can list it as an input.

Content of the account state and of the history is synthetic: records of the right kinds,
sizes and framing (§7.3) with fixed byte patterns, because their meaning is checked by
hp-identity, not by the device link. The device link's own rules are all implemented.
"""

import prims
from devlink import *  # noqa: F401,F403


def pattern(tag, n):
    return bytes((tag * 31 + i) % 256 for i in range(n))


class Party:
    def __init__(self, name, seed):
        self.name = name
        self.rng = prims.Drbg(seed, name)
        self.drawn = []          # (what, bytes)
        self.events = []         # (now, what, detail)
        self.keys = []           # (what, bytes) derived values, in order

    def draw(self, what, n):
        v = self.rng.draw(n)
        self.drawn.append((what, v))
        return v

    def event(self, now, what, detail=""):
        self.events.append((now, what, detail))

    def key(self, what, v):
        self.keys.append((what, v))


# ==========================================================================================
class E(Party):
    """The existing device. One live code; sessions per link; resume table after the commit."""

    def __init__(self, seed, now, hints, account_name=b"Alice", device_count=1, label_e=b"work laptop",
                 state_records=None, history_records=None, copy_history=True, full=False):
        super().__init__("E", seed)
        sk_seed = self.draw("sk_E seed (X-Wing secret key)", 32)
        self.xw = prims.XWingKey(sk_seed)
        self.pk_E = self.xw.pk
        self.commit = commit_of(self.pk_E)
        self.expires_min = now // MIN + LINK_CODE_LIFETIME_MIN   # READING (Q-M5a-10): floor(now)
        self.code = encode_link_code(self.commit, self.expires_min, hints)
        self.code_live = True
        self.bad_hellos = 0
        self.hello_times = {}            # link -> recent valid-or-not Hello times (rate limit)
        self.session = None              # dict for the bound session
        self.account_name, self.device_count, self.label_e = account_name, device_count, label_e
        self.state_records = state_records or []
        self.history_records = history_records or []
        self.copy_history = copy_history
        self.full = full
        self.resume = None               # resume entry after the commit point
        self.trace = []
        self.key("commit", self.commit)

    # -- helpers --
    def _abort(self, s, reason, now, out):
        """Send Abort (sealed if keys exist, else plain) and end the session."""
        if s.get("seal") is not None:
            out.append((s["link"], SEALED, s["seal"].seal(DIR_EN, u8(I_ABORT) + u8(reason), self.trace)))
        else:
            out.append((s["link"], ABORT, u8(VER) + u8(reason)))
        s["phase"] = "aborted"
        self.event(now, "abort", REASON_NAME[reason])
        if s["phase_code_burn"]:
            self.code_live = False

    def tick(self, now):
        out = []
        s = self.session
        if s and s["phase"] not in ("aborted", "done", "history", "stored"):
            if not s["confirmed_both"] and now - s["t_hello"] > LINK_CONFIRM_TIMEOUT:
                self._abort(s, TIMEOUT, now, out)
            elif s["confirmed_both"] and now - s["t_last"] > LINK_TRANSFER_IDLE:
                self._abort(s, TIMEOUT, now, out)
        if self.code_live and now // MIN >= self.expires_min:   # READING (Q-M5a-10)
            self.code_live = False
            self.event(now, "code expired")
        if self.resume and now - self.resume["t_drop"] > HISTORY_RESUME and not self.resume["live"]:
            self.event(now, "history copy ended (resume window over)", f"sent {self.resume['next']}")
            self.resume = None
        return out

    def link_dropped(self, link, now):
        s = self.session
        if s and s["link"] == link:
            if s["phase"] in ("history",) and self.resume is not None:
                self.resume["live"] = False
                self.resume["t_drop"] = now
                self.event(now, "link lost during history; resume possible")
            elif s["phase"] not in ("aborted", "done"):
                s["phase"] = "aborted"
                self.event(now, "link lost before Stored: abort, nothing published")

    # -- digits typed on E (§2.4) --
    def type_digits(self, digits, now, auth_ok=True):
        s, out = self.session, []
        if not s or s["phase"] != "wait_digits":
            return out
        if not auth_ok:
            self._abort(s, AUTH_REFUSED, now, out)
            return out
        if ct_eq(digits.encode(), s["sas"].encode()):
            self.event(now, "digits accepted")
            s["digits_ok"] = True
            name = self.account_name
            label = self.label_e
            plain = (u8(I_ACCOUNT_HELLO) + u8(len(name)) + name.ljust(64, b"\0") + u8(self.device_count)
                     + u8(len(label)) + label.ljust(32, b"\0"))
            out.append((s["link"], SEALED, s["seal"].seal(DIR_EN, plain, self.trace)))
            s["phase"] = "wait_join"
            s["t_last"] = now
        else:
            s["tries"] += 1
            self.event(now, "wrong digits", f"try {s['tries']} of {LINK_DIGIT_TRIES}")
            if s["tries"] >= LINK_DIGIT_TRIES:
                self._abort(s, WRONG_DIGITS, now, out)
        return out

    # -- receive --
    def recv(self, link, mt, body, now):
        out = []
        try:
            check_body(mt, body)
        except Malformed:
            if self.session and self.session["link"] == link and self.session["phase"] != "aborted":
                self._abort(self.session, BAD_RECORD, now, out)   # READING (Q-M5a-9)
            return out
        if mt == RESUME_HELLO:
            return self._resume_hello(link, body, now)
        s = self.session
        if mt == HELLO:
            return self._hello(link, body, now)
        if not s or s["link"] != link or s["phase"] == "aborted":
            return out                                   # no session on that link: drop
        if mt == ABORT:
            s["phase"] = "aborted"
            self.event(now, "peer aborted", REASON_NAME[body[1]])
            return out
        try:
            if s["phase"] == "wait_accept":
                if mt != ACCEPT:
                    raise Abort(BAD_RECORD, "out of order")
                return self._accept(s, body, now)
            if mt != SEALED or s["seal"] is None:
                raise Abort(BAD_RECORD, "out of order")
            plain = s["seal"].open(DIR_NE, body)
            s["t_last"] = now
            return self._sealed(s, plain, now)
        except Abort as a:
            self._abort(s, a.reason, now, out)
            return out

    def _hello(self, link, body, now):
        out = []
        if not self.code_live:
            return out                                   # §2.6: E answers nothing
        times = [t for t in self.hello_times.get(link, []) if now - t < 1000]
        if len(times) >= LINK_HELLO_RATE:
            self.event(now, "Hello dropped unchecked (rate limit)")
            return out
        self.hello_times[link] = times + [now]
        pk_N, nonce_N, proof = body[1:1217], body[1217:1233], body[1233:1265]
        if not ct_eq(b3k(hello_key(self.commit), pk_N + nonce_N), proof):
            self.bad_hellos += 1
            self.event(now, "wrong proof (dropped, counted)", str(self.bad_hellos))
            if self.bad_hellos == LINK_BAD_HELLO_MAX:
                self.event(now, "CodeAttacked shown; the code stays live")
            return out
        if self.session is not None:
            s = self.session
            if s["link"] != link and s["phase"] not in ("aborted", "done", "stored", "history"):
                # §2.3: a second valid Hello while the session is not finished
                self._abort(s, CODE_SEEN_TWICE, now, out)
                out.append((link, ABORT, u8(VER) + u8(CODE_SEEN_TWICE)))
                self.code_live = False
                self.event(now, "code burned: another device knew the code")
            return out
        # the first valid Hello binds the code
        nonce_E = self.draw("nonce_E", 16)
        eseed = self.draw("eseed for ct_1 = XWing.Encaps(pk_N)", 64)
        ct_1, ss_1 = prims.xw_encaps(pk_N, eseed)
        offer = u8(VER) + self.pk_E + ct_1 + nonce_E
        s = {"link": link, "phase": "wait_accept", "t_hello": now, "t_last": now, "seal": None,
             "msgs": [enc(HELLO, body), enc(OFFER, offer)], "ss_1": ss_1, "tries": 0,
             "confirmed_both": False, "phase_code_burn": True, "digits_ok": False}
        self.session = s
        self.key("proof key = derive_key(hello, commit)", hello_key(self.commit))
        self.key("ss_1", ss_1)
        out.append((link, OFFER, offer))
        return out

    def _accept(self, s, body, now):
        out = []
        ct_2, mac_N = body[1:1121], body[1121:1153]
        ss_2 = prims.xw_decaps(self.xw, ct_2)
        th3p = prims.blake3(b"".join(s["msgs"]) + u8(ACCEPT) + body[:1121])     # READING (Q-M5a-2)
        prk = prims.derive(L_KEY, self.commit + th3p + s["ss_1"] + ss_2, 32)
        if not ct_eq(b3k(prims.derive(L_MAC_N, prk, 32), th3p), mac_N):
            raise Abort(BAD_MAC)
        s["msgs"].append(enc(ACCEPT, body))
        th4p = prims.blake3(b"".join(s["msgs"]))
        mac_E = b3k(prims.derive(L_MAC_E, prk, 32), th4p)
        confirm = u8(VER) + mac_E
        s["msgs"].append(enc(CONFIRM, confirm))
        th_hs = prims.blake3(b"".join(s["msgs"]))
        d = derive_after_confirm(prk, th_hs)
        self.key("ss_2", ss_2)
        self.key("th_3'", th3p)
        self.key("prk", prk)
        self.key("th_4'", th4p)
        self.key("th_hs", th_hs)
        for k in ("k_EN", "k_NE", "resume_secret"):
            self.key(k, d[k])
        self.key("sas (6 digits, ASCII)", d["sas"].encode())
        s.update(sas=d["sas"], resume_secret=d["resume_secret"], th_hs=th_hs,
                 seal=SealState(d["k_EN"], d["k_NE"], th_hs), phase="wait_digits", t_last=now)
        del s["ss_1"]
        out.append((s["link"], CONFIRM, confirm))
        return out

    def _sealed(self, s, plain, now):
        out = []
        t = plain[0]
        if t == I_ABORT:
            s["phase"] = "aborted"
            self.event(now, "peer aborted", REASON_NAME.get(plain[1], plain[1]))
            return out
        if s["phase"] == "wait_join" and t == I_JOIN_ANSWER:
            if plain[1] == 0:
                raise Abort(DECLINED, "N declined")
            s["confirmed_both"] = True
            self.event(now, "N accepted", plain[3:3 + plain[2]].decode())
            s["phase"] = "wait_offer"
            return out
        if s["phase"] == "wait_offer" and t == I_DEVICE_OFFER:
            dev_id = plain[1:17]
            if dev_id == bytes(16) or plain[1 + 3224 + 2:1 + 3224 + 18] != dev_id:
                raise Abort(BAD_RECORD, "device_id")
            if self.full:
                raise Abort(TOO_MANY_DEVICES)
            self.event(now, "DeviceOffer accepted; manifest built, not published")
            stream, h = pad_state_stream(self.state_records)
            s["end_hash"] = h
            for p in records_messages(I_STATE, stream):
                out.append((s["link"], SEALED, s["seal"].seal(DIR_EN, p, self.trace)))
            s["phase"] = "wait_stored"
            self.key("state End hash", h)
            return out
        if s["phase"] == "wait_stored" and t == I_STORED:
            if not ct_eq(plain[1:33], s["end_hash"]):
                raise Abort(BAD_RECORD, "Stored hash")
            self.event(now, "commit point: manifest stored and published")
            if self.copy_history and self.history_records:
                s["phase"] = "history"
                self.resume = {"secret": s["resume_secret"], "seen": set(), "live": True, "next": 0,
                               "acked": 0, "t_drop": None, "th_hs": s["th_hs"]}
                out += self._send_history(s, now)
            else:
                s["phase"] = "done"
                self.event(now, "link complete (no history)")
            return out
        if s["phase"] == "history" and t == I_HISTORY_ACK:
            upto = int.from_bytes(plain[1:9], "big")
            if upto > self.resume["next"]:
                raise Abort(BAD_RECORD, "ack beyond sent")
            self.resume["acked"] = upto
            if upto == len(self.history_records):
                s["phase"] = "done"
                self.event(now, "history copy complete", str(upto))
                self.resume = None                          # both wipe resume_secret
            return out
        if s["phase"] == "resumed" and t == I_RESUME:
            upto = int.from_bytes(plain[1:9], "big")
            if upto > self.resume["next"]:
                raise Abort(BAD_RECORD, "resume beyond sent")
            self.resume["next"] = upto
            self.resume["acked"] = upto
            s["phase"] = "history"
            self.event(now, "resumed history", f"from record {upto + 1}")
            out += self._send_history(s, now)
            return out
        if t == I_HISTORY_SEEK:
            return out                                      # accepted; order of this reference unchanged
        raise Abort(BAD_RECORD, f"inner type {t} in phase {s['phase']}")

    def _send_history(self, s, now):
        """Send the rest of the history, at most HISTORY_AHEAD_MAX past the last acknowledgement."""
        out = []
        r = self.resume
        rest = self.history_records[r["next"]:]
        for p in records_messages(I_HISTORY, rest):
            out.append((s["link"], SEALED, s["seal"].seal(DIR_EN, p, self.trace)))
        r["next"] = len(self.history_records)
        return out

    def _resume_hello(self, link, body, now):
        out = []
        r = self.resume
        if r is None or r["live"]:
            return out                                       # nothing to resume: no answer
        if now - r["t_drop"] > HISTORY_RESUME:
            return out
        nonce_n2, rid = body[1:17], body[17:33]
        if not ct_eq(resume_id(r["secret"], nonce_n2), rid):
            return out
        if nonce_n2 in r["seen"]:
            self.event(now, "replayed ResumeHello: no answer")
            return out
        r["seen"].add(nonce_n2)
        nonce_e2 = self.draw("nonce_E' (resume)", 16)
        offer = u8(VER) + nonce_e2
        k_en, k_ne, prk2 = resume_keys(r["secret"], nonce_n2, nonce_e2)
        th_r = th_resume(r["th_hs"], body, offer)
        self.key("resume prk'", prk2)
        self.key("resume k_EN'", k_en)
        self.key("resume k_NE'", k_ne)
        self.key("th_r", th_r)
        s = self.session
        s.update(link=link, seal=SealState(k_en, k_ne, th_r), phase="resumed", t_last=now)
        r["live"] = True
        out.append((link, RESUME_OFFER, offer))
        return out


# ==========================================================================================
class N(Party):
    """The new device."""

    def __init__(self, seed, code_text, now, label_n=b"phone", accept=True, history_txn=HISTORY_TXN_RECORDS,
                 tamper_accept=False):
        super().__init__("N", seed)
        self.commit, self.expires_min, self.hints = parse_link_code_text(code_text)
        self.label_n, self.accept_join, self.txn = label_n, accept, history_txn
        self.tamper_accept = tamper_accept
        self.phase = "start"
        self.trace = []
        self.state_recs = []
        self.history_stored = 0
        self.history_pending = 0
        self.history_total_known = None   # READING (Q-M5a-6): set by the scenario
        self.resume_secret = None
        self.shown_sas = None
        self.t_hello = None

    def hello(self, link, now):
        sk_seed = self.draw("sk_N seed (X-Wing secret key)", 32)
        self.xw = prims.XWingKey(sk_seed)
        nonce_N = self.draw("nonce_N", 16)
        proof = b3k(hello_key(self.commit), self.xw.pk + nonce_N)
        body = u8(VER) + self.xw.pk + nonce_N + proof
        self.msgs = [enc(HELLO, body)]
        self.phase, self.link, self.t_hello, self.t_last = "wait_offer", link, now, now
        self.key("proof", proof)
        return [(link, HELLO, body)]

    def _abort(self, reason, now, out):
        if getattr(self, "seal", None) is not None:
            out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_ABORT) + u8(reason), self.trace)))
        else:
            out.append((self.link, ABORT, u8(VER) + u8(reason)))
        self.phase = "aborted"
        self.event(now, "abort", REASON_NAME[reason])

    def tick(self, now):
        out = []
        if self.phase == "wait_offer" and now - self.t_hello > LINK_OFFER_TIMEOUT:
            self.phase = "failed"
            self.event(now, "CodeExpired (no Offer within LINK_OFFER_TIMEOUT)")
        elif self.phase in ("wait_confirm", "shown_sas", "wait_user") and now - self.t_hello > LINK_CONFIRM_TIMEOUT:
            self._abort(TIMEOUT, now, out)
        elif self.phase in ("wait_state", "wait_history") and now - self.t_last > LINK_TRANSFER_IDLE:
            if self.phase == "wait_state":
                self._abort(TIMEOUT, now, out)
        return out

    def recv(self, link, mt, body, now):
        out = []
        try:
            check_body(mt, body)
        except Malformed:
            self._abort(BAD_RECORD, now, out)
            return out
        if mt == ABORT:
            self.phase = "aborted"
            self.event(now, "peer aborted", REASON_NAME[body[1]])
            return out
        try:
            if self.phase == "wait_offer" and mt == OFFER:
                return self._offer(body, now)
            if self.phase == "wait_confirm" and mt == CONFIRM:
                return self._confirm(body, now)
            if self.phase == "wait_resume_offer" and mt == RESUME_OFFER:
                return self._resume_offer(body, now)
            if mt == SEALED and getattr(self, "seal", None) is not None:
                plain = self.seal.open(DIR_EN, body)
                self.t_last = now
                return self._sealed(plain, now)
            raise Abort(BAD_RECORD, "out of order")
        except Abort as a:
            self._abort(a.reason, now, out)
            return out

    def _offer(self, body, now):
        out = []
        pk_E, ct_1, nonce_E = body[1:1217], body[1217:2337], body[2337:2353]
        if not ct_eq(commit_of(pk_E), self.commit):
            raise Abort(BAD_COMMIT)
        self.msgs.append(enc(OFFER, body))
        ss_1 = prims.xw_decaps(self.xw, ct_1)
        eseed = self.draw("eseed for ct_2 = XWing.Encaps(pk_E)", 64)
        ct_2, ss_2 = prims.xw_encaps(pk_E, eseed)
        th3p = prims.blake3(b"".join(self.msgs) + u8(ACCEPT) + u8(VER) + ct_2)
        prk = prims.derive(L_KEY, self.commit + th3p + ss_1 + ss_2, 32)
        mac_N = b3k(prims.derive(L_MAC_N, prk, 32), th3p)
        if self.tamper_accept:
            mac_N = bytes([mac_N[0] ^ 1]) + mac_N[1:]
        acc = u8(VER) + ct_2 + mac_N
        self.msgs.append(enc(ACCEPT, acc))
        self.prk, self.phase, self.t_last = prk, "wait_confirm", now
        return [(self.link, ACCEPT, acc)]

    def _confirm(self, body, now):
        th4p = prims.blake3(b"".join(self.msgs))
        if not ct_eq(b3k(prims.derive(L_MAC_E, self.prk, 32), th4p), body[1:33]):
            raise Abort(BAD_MAC)
        self.msgs.append(enc(CONFIRM, body))
        th_hs = prims.blake3(b"".join(self.msgs))
        d = derive_after_confirm(self.prk, th_hs)
        del self.prk
        self.seal = SealState(d["k_EN"], d["k_NE"], th_hs)
        self.th_hs, self.resume_secret = th_hs, d["resume_secret"]
        self.shown_sas = d["sas"]
        self.phase = "shown_sas"
        self.event(now, "N shows digits", d["sas"])
        return []

    def _sealed(self, plain, now):
        out = []
        t = plain[0]
        if t == I_ABORT:
            self.phase = "aborted"
            self.event(now, "peer aborted", REASON_NAME.get(plain[1], plain[1]))
            return out
        if self.phase == "shown_sas" and t == I_ACCOUNT_HELLO:
            name = plain[2:2 + plain[1]]
            self.event(now, "account shown", f"{name.decode()} / {plain[66]} device(s) / "
                       f"{plain[68:68 + plain[67]].decode()}")
            if not self.accept_join:
                out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_JOIN_ANSWER) + u8(0) + u8(0) + bytes(32), self.trace)))
                self.phase = "aborted"
                self.event(now, "user declined on N")
                return out
            ans = u8(I_JOIN_ANSWER) + u8(1) + u8(len(self.label_n)) + self.label_n.ljust(32, b"\0")
            dev_id = pattern(0x0D, 16)
            entry = dev_id + pattern(0x1D, 1984) + pattern(0x2D, 1216) + u64(0)   # READING (Q-M5a-11)
            prekey = bytes([0x02, 0x01]) + dev_id + pattern(0x3D, 6860 - 18)
            out.append((self.link, SEALED, self.seal.seal(DIR_NE, ans, self.trace)))
            out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_DEVICE_OFFER) + entry + prekey, self.trace)))
            self.phase = "wait_state"
            return out
        if self.phase == "wait_state" and t == I_STATE:
            for r in parse_records(plain):
                self.state_recs.append(r)
                if r[0] == STATE_END:
                    before = self.state_recs[:-1]
                    cnt, h = int.from_bytes(r[6:10], "big"), r[10:42]
                    if cnt != len(before) or not ct_eq(prims.blake3(b"".join(before)), h):
                        raise Abort(BAD_RECORD, "End count or hash")
                    if sum(len(x) for x in self.state_recs) % DEVLINK_STATE_PAD_STEP:
                        raise Abort(BAD_RECORD, "stream not a multiple of 64 KiB")
                    self.event(now, "state stored", f"{len(self.state_recs)} records")
                    out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_STORED) + h, self.trace)))
                    self.phase = "wait_history"
            return out
        if self.phase == "wait_history" and t == I_HISTORY:
            recs = parse_records(plain)
            for _ in recs:
                self.history_pending += 1
                if self.history_pending == self.txn or (
                        self.history_total_known == self.history_stored + self.history_pending):
                    self.history_stored += self.history_pending
                    self.history_pending = 0
                    out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_HISTORY_ACK) + u64(self.history_stored), self.trace)))
            if self.history_total_known == self.history_stored:
                self.event(now, "history complete", str(self.history_stored))
                self.phase = "done"
                self.resume_secret = None
            return out
        raise Abort(BAD_RECORD, f"inner type {t} in phase {self.phase}")

    # -- resume (§2.7) --
    def link_dropped(self, now):
        self.history_pending = 0           # records not in an acknowledged transaction are lost
        if self.phase == "wait_history":
            self.phase = "dropped"
            self.t_drop = now
            self.event(now, "link lost during history")
        elif self.phase not in ("done", "aborted"):
            self.phase = "aborted"
            self.event(now, "link lost before Stored: temporary directory deleted")

    def resume_hello(self, link, now):
        if self.phase != "dropped":
            return []
        if now - self.t_drop > HISTORY_RESUME:
            self.phase = "done"
            self.resume_secret = None
            self.event(now, "resume window over: the copy ends", f"{self.history_stored} records stored")
            return []
        nonce_n2 = self.draw("nonce_N' (resume)", 16)
        rid = resume_id(self.resume_secret, nonce_n2)
        body = u8(VER) + nonce_n2 + rid
        self.link, self.phase, self.last_resume_hello = link, "wait_resume_offer", body
        self.key("resume_id", rid)
        return [(link, RESUME_HELLO, body)]

    def _resume_offer(self, body, now):
        nonce_n2 = self.last_resume_hello[1:17]
        k_en, k_ne, _ = resume_keys(self.resume_secret, nonce_n2, body[1:17])
        th_r = th_resume(self.th_hs, self.last_resume_hello, body)
        self.seal = SealState(k_en, k_ne, th_r)
        self.phase = "wait_history"         # a resumed N shows no digits
        self.event(now, "resumed (no digits shown)", f"upto {self.history_stored}")
        return [(self.link, SEALED, self.seal.seal(DIR_NE, u8(I_RESUME) + u64(self.history_stored), self.trace))]

"""The two device-link state machines of M5a §2 (E: the existing device; N: the new one).

Both are driven explicitly: `recv(link, msg_type, body, now)` returns the messages to send as
`(link, msg_type, body)` and records events in `self.events`; `tick(now)` applies the timeouts.
All randomness comes from a prims.Drbg; the draw order is free (spec, Q-M5a-8), and every drawn
value is logged in `self.drawn` so vectors can list it as an input.

Rules of the spec delta of 2026-12-16 (orch): `HistoryEnd { count }` closes every link and is
answered by the final `HistoryAck`; N renames its directory only on `HistoryRecords`,
`HistoryEnd` or `ResumeOffer`, and deletes it on an `Abort` or when `HISTORY_RESUME` passes
unconfirmed; E keeps the resume entry until the final ack, with or without history; a valid
`ResumeHello` ends any old session and replaces it; anything else after `Stored` is BadRecord.

Content of the account state and of the history is synthetic: records of the right kinds,
sizes and framing (§7.3) with fixed byte patterns, because their meaning is checked by
hp-identity, not by the device link. The device link's own rules are all implemented.
"""

import prims
from devlink import *  # noqa: F401,F403


def pattern(tag, n):
    return bytes((tag * 31 + i) % 256 for i in range(n))


E_DEVICE = pattern(0x0E, 16)     # E's own device_id (LinkedBy's body)
E_DIK_SEED = pattern(0xD5, 32)   # E's DIK seed (M1a), a fixed input for node_again (§2.7)
N_DEVICE = pattern(0x0D, 16)     # N's device_id (its DeviceOffer)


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
    """The existing device: one live code, one session, and a resume entry after the commit."""

    def __init__(self, seed, now, hints, account_name=b"Alice", device_count=1, label_e=b"work laptop",
                 state_records=None, history_records=None, copy_history=True, full=False,
                 abort_after_stored=False, device_id=E_DEVICE, linked_by=None, split_after=None,
                 dik_seed=E_DIK_SEED):
        super().__init__("E", seed)
        self.dik_seed = dik_seed         # M1a's 32 B X-Wing seed of E's DIK: a fixed input (§2.7)
        self.device_id = device_id
        self.linked_by = device_id if linked_by is None else linked_by   # a test knob may lie
        self.split_after = split_after
        self.abort_after_stored = abort_after_stored
        sk_seed = self.draw("sk_E seed (X-Wing secret key)", 32)
        self.xw = prims.XWingKey(sk_seed)
        self.pk_E = self.xw.pk
        self.commit = commit_of(self.pk_E)
        self.expires_min = now // MIN + LINK_CODE_LIFETIME_MIN   # Q-M5a-10
        self.code = encode_link_code(self.commit, self.expires_min, hints)
        self.code_live = True
        self.bad_hellos = 0
        self.hello_times = {}
        self.session = None
        self.account_name, self.device_count, self.label_e = account_name, device_count, label_e
        self.state_records = state_records or []
        self.history_records = history_records or []
        self.copy_history = copy_history
        self.full = full
        self.resume = None               # the resume entry: from Stored until the final ack
        self.published = False
        self.n_confirmed = False         # a HistoryAck (or, later, a normal-session message) came from N
        self.removal_check_at = None     # orch ruling: offer removal only if N never confirmed
        self.trace = []
        self.key("commit", self.commit)

    def _abort(self, s, reason, now, out):
        if s.get("seal") is not None:
            out.append((s["link"], SEALED, s["seal"].seal(DIR_EN, u8(I_ABORT) + u8(reason), self.trace)))
        else:
            out.append((s["link"], ABORT, u8(VER) + u8(reason)))
        s["phase"] = "aborted"
        self.event(now, "abort", REASON_NAME[reason])
        self.code_live = False
        self._after_publish_end(now, "E aborted")

    def _after_publish_end(self, now, why):
        """After publishing, E never undoes the publish: it drops the resume entry (resume is for
        drops, not bad messages) and offers removal only if N never confirmed (orch ruling)."""
        if self.resume is not None:
            self.resume = None
            self.event(now, "resume entry dropped", why)
        if self.published and self.removal_check_at is None:
            self.removal_check_at = now + HISTORY_RESUME

    def tick(self, now):
        out = []
        s = self.session
        if s and s["phase"] in ("wait_accept", "wait_digits", "wait_join", "wait_offer", "wait_stored"):
            if not s["confirmed_both"] and now - s["t_hello"] > LINK_CONFIRM_TIMEOUT:
                self._abort(s, TIMEOUT, now, out)
            elif s["confirmed_both"] and now - s["t_last"] > LINK_TRANSFER_IDLE:
                self._abort(s, TIMEOUT, now, out)
        if self.code_live and now // MIN >= self.expires_min:
            self.code_live = False
            self.event(now, "code expired")
        r = self.resume
        if r and not r["live"] and now - r["t_drop"] > HISTORY_RESUME:
            self.resume = None
            self.event(now, "no final ack within HISTORY_RESUME", f"records sent {r['next']}")
            self._removal_verdict(now)
        if self.removal_check_at is not None and now >= self.removal_check_at:
            self.removal_check_at = None
            self._removal_verdict(now)
        return out

    def _removal_verdict(self, now):
        if self.n_confirmed:
            self.event(now, "N confirmed earlier: N stays an own device; history copy incomplete")
        else:
            self.event(now, "N never confirmed: E offers its user to remove the device (a revocation)")

    def link_dropped(self, link, now):
        s = self.session
        if not s or s["link"] != link:
            return
        if self.resume is not None and s["phase"] in ("history", "wait_final_ack", "resumed"):
            self.resume["live"] = False
            self.resume["t_drop"] = now
            s["phase"] = "dropped"
            self.event(now, "link lost after Stored; resume possible")
        elif s["phase"] not in ("aborted", "done"):
            s["phase"] = "aborted"
            self.code_live = False
            self.event(now, "link lost before Stored: abort, nothing published")

    def type_digits(self, digits, now, auth_ok=True):
        s, out = self.session, []
        if not s or s["phase"] != "wait_digits":
            return out
        if not auth_ok:
            self._abort(s, AUTH_REFUSED, now, out)
            return out
        if ct_eq(digits.encode(), s["sas"].encode()):
            self.event(now, "digits accepted")
            name, label = self.account_name, self.label_e
            seed, node_again = resume_node(self.dik_seed, s["resume_secret"])
            self.key("dik_seed_E (fixed input)", self.dik_seed)
            self.key("resume-node seed", seed)
            self.key("node_again", node_again)
            plain = (u8(I_ACCOUNT_HELLO) + u8(len(name)) + name.ljust(64, b"\0") + u8(self.device_count)
                     + u8(len(label)) + label.ljust(32, b"\0") + node_again)
            out.append((s["link"], SEALED, s["seal"].seal(DIR_EN, plain, self.trace)))
            s["phase"], s["t_last"] = "wait_join", now
        else:
            s["tries"] += 1
            self.event(now, "wrong digits", f"try {s['tries']} of {LINK_DIGIT_TRIES}")
            if s["tries"] >= LINK_DIGIT_TRIES:
                self._abort(s, WRONG_DIGITS, now, out)
        return out

    def abort_now(self, reason, now):
        """E's user cancels (or E fails) at any point."""
        out = []
        if self.session and self.session["phase"] not in ("aborted", "done"):
            self._abort(self.session, reason, now, out)
        return out

    def recv(self, link, mt, body, now):
        out = []
        s = self.session
        try:
            check_body(mt, body)
        except Malformed:
            if s and s["link"] == link and s["phase"] not in ("aborted", "done"):
                self._abort(s, BAD_RECORD, now, out)
            return out
        if mt == RESUME_HELLO:
            return self._resume_hello(link, body, now)
        if mt == HELLO:
            return self._hello(link, body, now)
        if not s or s["link"] != link or s["phase"] in ("aborted", "done", "dropped"):
            return out                                   # no session on that link: drop
        if mt == ABORT:
            s["phase"] = "aborted"
            self.event(now, "peer aborted", REASON_NAME[body[1]])
            self._after_publish_end(now, "N aborted")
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
            if s["link"] != link and s["phase"] in ("wait_accept", "wait_digits", "wait_join", "wait_offer", "wait_stored"):
                self._abort(s, CODE_SEEN_TWICE, now, out)
                out.append((link, ABORT, u8(VER) + u8(CODE_SEEN_TWICE)))
                self.event(now, "code burned: another device knew the code")
            return out
        nonce_E = self.draw("nonce_E", 16)
        eseed = self.draw("eseed for ct_1 = XWing.Encaps(pk_N)", 64)
        ct_1, ss_1 = prims.xw_encaps(pk_N, eseed)
        offer = u8(VER) + self.pk_E + ct_1 + nonce_E
        self.session = {"link": link, "phase": "wait_accept", "t_hello": now, "t_last": now, "seal": None,
                        "msgs": [enc(HELLO, body), enc(OFFER, offer)], "ss_1": ss_1, "tries": 0,
                        "confirmed_both": False}
        self.key("proof key = derive_key(hello, commit)", hello_key(self.commit))
        self.key("ss_1", ss_1)
        out.append((link, OFFER, offer))
        return out

    def _accept(self, s, body, now):
        ct_2, mac_N = body[1:1121], body[1121:1153]
        ss_2 = prims.xw_decaps(self.xw, ct_2)
        th3p = prims.blake3(b"".join(s["msgs"]) + u8(ACCEPT) + body[:1121])     # ... ‖ 0x03 ‖ ver ‖ ct_2
        prk = prims.derive(L_KEY, self.commit + th3p + s["ss_1"] + ss_2, 32)
        if not ct_eq(b3k(prims.derive(L_MAC_N, prk, 32), th3p), mac_N):
            raise Abort(BAD_MAC)
        s["msgs"].append(enc(ACCEPT, body))
        th4p = prims.blake3(b"".join(s["msgs"]))
        confirm = u8(VER) + b3k(prims.derive(L_MAC_E, prk, 32), th4p)
        s["msgs"].append(enc(CONFIRM, confirm))
        th_hs = prims.blake3(b"".join(s["msgs"]))
        d = derive_after_confirm(prk, th_hs)
        for what, v in (("ss_2", ss_2), ("th_3'", th3p), ("prk", prk), ("th_4'", th4p), ("th_hs", th_hs),
                        ("k_EN", d["k_EN"]), ("k_NE", d["k_NE"]), ("resume_secret", d["resume_secret"]),
                        ("sas (6 digits, ASCII)", d["sas"].encode())):
            self.key(what, v)
        s.update(sas=d["sas"], resume_secret=d["resume_secret"], th_hs=th_hs,
                 seal=SealState(d["k_EN"], d["k_NE"], th_hs), phase="wait_digits", t_last=now)
        del s["ss_1"]
        return [(s["link"], CONFIRM, confirm)]

    def _history_end(self, s):
        return (s["link"], SEALED, s["seal"].seal(DIR_EN, u8(I_HISTORY_END) + u64(len(self.history_records)), self.trace))

    def _send_rest(self, s, now):
        """Every record from the resume entry's `next`, then HistoryEnd (E's last message of every link).
        Flow control (§2.5): E sends at most HISTORY_AHEAD_MAX past the last acknowledged record.
        READING (Q-M5a-28): "past" counts record encodings, and a message is sent only if all of its
        records fit inside the window."""
        r = self.resume
        if "prefix" not in r:
            pre = [0]
            for rec in self.history_records:
                pre.append(pre[-1] + len(rec))
            r["prefix"] = pre
        r["acked"] = r["next"]
        r["pending"] = []
        o = r["next"]
        for p in records_messages(I_HISTORY, self.history_records[r["next"]:]):
            k = int.from_bytes(p[1:3], "big")
            r["pending"].append((p, k))
            o += k
        r["end_sent"] = False
        s["phase"] = "history"
        return self._pump(s)

    def _pump(self, s):
        out, r = [], self.resume
        pre = r["prefix"]
        while r["pending"]:
            p, k = r["pending"][0]
            if pre[r["next"] + k] - pre[r["acked"]] > HISTORY_AHEAD_MAX:
                break
            r["pending"].pop(0)
            out.append((s["link"], SEALED, s["seal"].seal(DIR_EN, p, self.trace)))
            r["next"] += k
        if not r["pending"] and not r["end_sent"]:
            out.append(self._history_end(s))
            r["end_sent"] = True
            s["phase"] = "wait_final_ack"
        return out

    def _sealed(self, s, plain, now):
        t = plain[0]
        if t == I_ABORT:
            s["phase"] = "aborted"
            self.event(now, "peer aborted", REASON_NAME.get(plain[1], plain[1]))
            self._after_publish_end(now, "N aborted")
            return []
        ph = s["phase"]
        if ph == "wait_join" and t == I_JOIN_ANSWER:
            if plain[1] == 0:
                raise Abort(DECLINED, "N declined")
            s["confirmed_both"] = True
            self.event(now, "N accepted", plain[3:3 + plain[2]].decode())
            s["phase"] = "wait_offer"
            return []
        if ph == "wait_offer" and t == I_DEVICE_OFFER:
            entry = plain[1:3225]
            dev_id = entry[:16]
            if dev_id == bytes(16) or plain[3225 + 2:3225 + 18] != dev_id:
                raise Abort(BAD_RECORD, "device_id")
            if entry[3216:3224] != bytes(8):                       # ruling on Q-M5a-11
                raise Abort(BAD_RECORD, "added_at not 0")
            if self.full:
                raise Abort(TOO_MANY_DEVICES)
            self.event(now, "DeviceOffer accepted; manifest built, not published")
            stream, h = pad_state_stream(with_linked_by(self.state_records, self.linked_by))
            s["end_hash"] = h
            out = [(s["link"], SEALED, s["seal"].seal(DIR_EN, p, self.trace))
                   for p in records_messages(I_STATE, stream, self.split_after)]
            s["phase"] = "wait_stored"
            self.key("state End hash", h)
            return out
        if ph == "wait_stored" and t == I_STORED:
            if not ct_eq(plain[1:33], s["end_hash"]):
                raise Abort(BAD_RECORD, "Stored hash")
            if self.abort_after_stored:
                self.event(now, "Stored received, but E's user cancels before publishing")
                raise Abort(CANCELLED, "after Stored, before publishing")
            self.event(now, "commit point: manifest stored and published")
            self.published = True
            self.resume = {"secret": s["resume_secret"], "seen": set(), "live": True, "next": 0,
                           "t_drop": None, "th_hs": s["th_hs"]}
            if not (self.copy_history and self.history_records):
                self.history_records = []
            return self._send_rest(s, now)
        if ph in ("history", "wait_final_ack") and t == I_HISTORY_ACK:
            upto = int.from_bytes(plain[1:9], "big")
            if upto > self.resume["next"]:
                raise Abort(BAD_RECORD, "ack beyond sent")
            if upto < len(self.history_records) and self.history_records[upto][0] == 3:
                raise Abort(BAD_RECORD, "ack inside a message")         # Q-M5a-35, orch 2026-12-24
            self.n_confirmed = True
            if ph == "wait_final_ack" and upto == len(self.history_records):
                s["phase"] = "done"
                self.resume = None                                   # resume_secret wiped
                self.event(now, "final ack: the link is done", str(upto))
                return []
            self.resume["acked"] = max(self.resume["acked"], upto)
            return self._pump(s)
        if ph == "resumed" and t == I_RESUME:
            upto = int.from_bytes(plain[1:9], "big")
            if upto > self.resume["next"]:
                raise Abort(BAD_RECORD, "resume beyond sent")
            if upto < len(self.history_records) and self.history_records[upto][0] == 3:
                raise Abort(BAD_RECORD, "resume inside a message")      # §2.7 (bb33762)
            self.resume["next"] = upto
            self.event(now, "resumed", f"from record {upto + 1}")
            return self._send_rest(s, now)
        if t == I_HISTORY_SEEK and ph in ("history", "wait_final_ack"):
            return []                                              # accepted; this reference keeps its order
        raise Abort(BAD_RECORD, f"inner type {t} in phase {ph}")

    def _resume_hello(self, link, body, now):
        r = self.resume
        if r is None:
            return []                                              # no resume entry: no answer
        if not r["live"] and now - r["t_drop"] > HISTORY_RESUME:
            return []
        nonce_n2, rid = body[1:17], body[17:33]
        if not ct_eq(resume_id(r["secret"], nonce_n2), rid):
            return []
        if nonce_n2 in r["seen"]:
            self.event(now, "replayed ResumeHello: no answer")
            return []
        r["seen"].add(nonce_n2)
        s = self.session
        if r["live"]:
            self.event(now, "valid ResumeHello while the old link is up: the old session ends", s["link"])
        nonce_e2 = self.draw("nonce_E' (resume)", 16)
        offer = u8(VER) + nonce_e2
        k_en, k_ne, prk2 = resume_keys(r["secret"], nonce_n2, nonce_e2)
        th_r = th_resume(r["th_hs"], body, offer)
        for what, v in (("resume prk'", prk2), ("resume k_EN'", k_en), ("resume k_NE'", k_ne), ("th_r", th_r)):
            self.key(what, v)
        s.update(link=link, seal=SealState(k_en, k_ne, th_r), phase="resumed", t_last=now)
        r["live"] = True
        return [(link, RESUME_OFFER, offer)]


# ==========================================================================================
class N(Party):
    """The new device."""

    def __init__(self, seed, code_text, now, label_n=b"phone", accept=True, history_txn=HISTORY_TXN_RECORDS,
                 tamper_accept=False, manifest_devices=(E_DEVICE, N_DEVICE)):
        super().__init__("N", seed)
        self.linked_by_rule = LinkedByRule(manifest_devices, N_DEVICE)
        self.k6_marks = None             # link-time marks per transferred kind 6 row (§4.4), from LinkedBy
        self.commit, self.expires_min, self.hints = parse_link_code_text(code_text)
        self.key("commit (from the code)", self.commit)
        self.label_n, self.accept_join, self.txn = label_n, accept, history_txn
        self.tamper_accept = tamper_accept
        self.phase = "start"
        self.trace = []
        self.state_recs = []
        self.received = 0                # history records received, by position in E's order
        self.stored = 0                  # records in acknowledged transactions
        self.since_ack = 0               # bytes of record encodings received past the last ack
        self.open_msg = None             # §7.3: a Message whose MessageMore pieces are still to come
        self.t_commit = None             # the last commit (§2.7: a restart's window counts from it)
        self.resume_upto_skew = 0        # a test knob: a Resume that names another place than the store
        self.ack_upto_skew = 0           # a test knob: a HistoryAck that names another place
        self.renamed = False             # the directory is in place
        self.resume_secret = None
        self.shown_sas = None
        self.t_hello = None
        self.seal = None
        self.link = None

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

    def _delete_dir(self, now, why):
        if self.renamed:
            self.event(now, "N stays linked; history copy incomplete", why)
        elif self.phase in ("wait_state", "wait_confirm_stored", "dropped_unconfirmed", "wait_resume_offer"):
            self.event(now, "temporary directory deleted; the link failed", why)
            self.state_recs, self.k6_marks = [], None

    def _abort(self, reason, now, out):
        if self.seal is not None:
            out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_ABORT) + u8(reason), self.trace)))
        else:
            out.append((self.link, ABORT, u8(VER) + u8(reason)))
        self._delete_dir(now, REASON_NAME[reason])
        self.phase = "aborted"
        self.event(now, "abort", REASON_NAME[reason])

    def abort_now(self, reason, now):
        """N's user cancels (or N fails) at any point."""
        out = []
        if self.phase not in ("aborted", "failed", "done"):
            self._abort(reason, now, out)
        return out

    def tick(self, now):
        out = []
        if self.phase == "wait_offer" and now - self.t_hello > LINK_OFFER_TIMEOUT:
            self.phase = "failed"
            self.event(now, "CodeExpired (no Offer within LINK_OFFER_TIMEOUT)")
        elif self.phase in ("wait_confirm", "shown_sas") and now - self.t_hello > LINK_CONFIRM_TIMEOUT:
            self._abort(TIMEOUT, now, out)
        elif self.phase == "wait_state" and now - self.t_last > LINK_TRANSFER_IDLE:
            self._abort(TIMEOUT, now, out)
        elif self.phase in ("dropped", "dropped_unconfirmed", "wait_resume_offer") and now - self.t_drop > HISTORY_RESUME:
            if self.renamed:
                self.event(now, "resume window over: the copy ends", f"{self.stored} records stored")
                self.phase = "done"
            else:
                self._delete_dir(now, "HISTORY_RESUME passed with Stored unconfirmed")
                self.phase = "failed"
            self.resume_secret = None
        return out

    def _link_time_marks(self, now):
        """§4.4 with orch's (a) plus (c): each transferred kind 6 SyncLww row is marked for every other
        device of the manifest except E (named by LinkedBy, which N does not store)."""
        others = sorted(self.linked_by_rule.devices - {N_DEVICE, self.linked_by_rule.linked_by})
        self.k6_marks = []
        for r in self.state_recs:
            if r[0] == REC_SYNC_LWW and r[6] == K_UNBLOCK:
                self.k6_marks.append((r[8:8 + r[7]], others))
        self.event(now, "link-time marks from LinkedBy", f"{len(self.k6_marks)} kind 6 rows marked for "
                   + (", ".join(d.hex()[:8] for d in others) or "no device"))

    def link_dropped(self, now):
        self.received = self.stored          # records outside an acknowledged transaction are lost
        self.since_ack = 0
        self.open_msg = None                 # the store ends between two whole items (§2.7)
        if self.phase in ("wait_history", "wait_confirm_stored", "wait_resume_offer"):
            self.phase = "dropped" if self.renamed else "dropped_unconfirmed"
            self.t_drop = now
            self.event(now, "link lost after Stored" + ("" if self.renamed else " (Stored not yet confirmed)"))
        elif self.phase not in ("done", "aborted", "failed"):
            self.phase = "aborted"
            self.event(now, "link lost before Stored: temporary directory deleted")
            self.state_recs, self.k6_marks = [], None

    def recv(self, link, mt, body, now):
        out = []
        if link != self.link:
            return out                       # an old link after a resume: ignored
        if self.phase in ("aborted", "failed", "done"):
            return out
        try:
            check_body(mt, body)
        except Malformed:
            self._abort(BAD_RECORD, now, out)
            return out
        if mt == ABORT:
            self._delete_dir(now, "plain Abort")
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
            if mt == SEALED and self.seal is not None and self.phase not in ("wait_resume_offer",):
                plain = self.seal.open(DIR_EN, body)
                self.t_last = now
                return self._sealed(plain, now)
            raise Abort(BAD_RECORD, "out of order")
        except Abort as a:
            self._abort(a.reason, now, out)
            return out

    def _offer(self, body, now):
        pk_E, ct_1 = body[1:1217], body[1217:2337]
        if not ct_eq(commit_of(pk_E), self.commit):
            self.key("commit of the received pk_E (does not match)", commit_of(pk_E))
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
        self.th_hs, self.resume_secret, self.shown_sas = th_hs, d["resume_secret"], d["sas"]
        self.phase = "shown_sas"
        self.event(now, "N shows digits", d["sas"])
        return []

    def _confirm_stored(self, now, by):
        if not self.renamed:
            self.renamed = True
            self.event(now, "Stored confirmed: directory renamed into place", by)

    def _sealed(self, plain, now):
        out = []
        t = plain[0]
        if t == I_ABORT:
            self._delete_dir(now, "sealed Abort")
            self.phase = "aborted"
            self.event(now, "peer aborted", REASON_NAME.get(plain[1], plain[1]))
            return out
        if self.phase == "shown_sas" and t == I_ACCOUNT_HELLO:
            if not any(plain[100:132]):
                raise Abort(BAD_RECORD, "node_again zero")       # §7.2: not zero
            self.e_node_again = plain[100:132]
            self.key("e_node_again (stored)", self.e_node_again)
            name = plain[2:2 + plain[1]]
            self.event(now, "account shown", f"{name.decode()} / {plain[66]} device(s) / "
                       f"{plain[68:68 + plain[67]].decode()}")
            if not self.accept_join:
                out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_JOIN_ANSWER) + u8(0) + u8(0) + bytes(32), self.trace)))
                self.phase = "aborted"
                self.event(now, "user declined on N")
                return out
            ans = u8(I_JOIN_ANSWER) + u8(1) + u8(len(self.label_n)) + self.label_n.ljust(32, b"\0")
            dev_id = N_DEVICE
            entry = dev_id + pattern(0x1D, 1984) + pattern(0x2D, 1216) + u64(0)    # added_at = 0
            prekey = bytes([0x02, 0x01]) + dev_id + pattern(0x3D, 6860 - 18)
            out.append((self.link, SEALED, self.seal.seal(DIR_NE, ans, self.trace)))
            out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_DEVICE_OFFER) + entry + prekey, self.trace)))
            self.phase = "wait_state"
            return out
        if self.phase == "wait_state" and t == I_STATE:
            if not hasattr(self, "state_order"):
                self.state_order = StateOrder()
            for r in parse_records(plain):
                check_record_body(r)
                self.state_order.feed(r)
                self.linked_by_rule.feed(r)
                self.state_recs.append(r)
                if r[0] == STATE_END:
                    before = self.state_recs[:-1]
                    cnt, h = int.from_bytes(r[6:10], "big"), r[10:42]
                    if cnt != len(before) or not ct_eq(prims.blake3(b"".join(before)), h):
                        raise Abort(BAD_RECORD, "End count or hash")
                    if sum(len(x) for x in self.state_recs) % DEVLINK_STATE_PAD_STEP:
                        raise Abort(BAD_RECORD, "stream not a multiple of 64 KiB")
                    self.event(now, "state written to the temporary directory", f"{len(self.state_recs)} records")
                    self.t_commit = now      # Q-M5a-35: before any history commit, a restart's window runs from here
                    self._link_time_marks(now)
                    out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_STORED) + h, self.trace)))
                    self.phase = "wait_confirm_stored"
            return out
        if self.phase in ("wait_confirm_stored", "wait_history") and t == I_HISTORY:
            self._confirm_stored(now, "HistoryRecords")
            self.phase = "wait_history"
            for rec in parse_records(plain):
                self._message_pieces(rec)
                self.received += 1
                self.since_ack += len(rec)
                # orch ruling 2026-12-16: commit at HISTORY_TXN_RECORDS records or at HISTORY_AHEAD_MAX/2
                # of record encodings past the last ack, whichever comes first, so E's window never stalls.
                # READING (Q-M5a-29): "at" 2 MiB means once the count reaches it (>=), record by record.
                # §2.7 (bb33762): never inside a message; a due ack comes right after its last piece.
                due = self.received - self.stored >= self.txn or self.since_ack >= HISTORY_AHEAD_MAX // 2
                if due and self.open_msg is not None and not getattr(self, "_waited", False):
                    self._waited = True
                    self.event(now, "ack due inside a message: it waits for the last piece", str(self.received))
                if due and self.open_msg is None:
                    self._waited = False
                    self.stored = self.received
                    self.since_ack = 0
                    self.t_commit = now
                    out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_HISTORY_ACK) + u64(self.stored + self.ack_upto_skew),
                                                                self.trace)))
            return out
        if self.phase in ("wait_confirm_stored", "wait_history") and t == I_HISTORY_END:
            self._confirm_stored(now, "HistoryEnd")
            count = int.from_bytes(plain[1:9], "big")
            if count != self.received:
                raise Abort(BAD_RECORD, f"HistoryEnd count {count} but {self.received} records")
            self.stored = self.received
            out.append((self.link, SEALED, self.seal.seal(DIR_NE, u8(I_HISTORY_ACK) + u64(count), self.trace)))
            self.resume_secret = None
            self.phase = "done"
            self.event(now, "history complete; final ack sent; resume_secret wiped", str(count))
            return out
        raise Abort(BAD_RECORD, f"inner type {t} in phase {self.phase}")

    def _message_pieces(self, rec):
        """§7.3: a message's MessageMore pieces follow it, in order, with no gap, and end at body_len."""
        kind, body = rec[0], rec[6:]
        if self.open_msg is not None:
            conv, mid, blen, have = self.open_msg
            if kind != 3 or body[0:16] != conv or body[16:24] != mid or int.from_bytes(body[24:28], "big") != have:
                raise Abort(BAD_RECORD, "MessageMore missing or out of order")
            have += len(body) - 28
            if len(body) <= 28 or have > blen:
                raise Abort(BAD_RECORD, "MessageMore past body_len")
            self.open_msg = None if have == blen else (conv, mid, blen, have)
        elif kind == 3:
            raise Abort(BAD_RECORD, "MessageMore without its message")
        elif kind == 2:
            blen, part = int.from_bytes(body[116:120], "big"), len(body) - 120
            if part > blen:
                raise Abort(BAD_RECORD, "Message longer than body_len")
            if part < blen:
                self.open_msg = (body[0:16], body[16:24], blen, part)

    def restart(self, now):
        """§2.7 (bb33762, 0379f98): N's app is ended and started again. What is left is its store's
        history_in row: resume_secret, th_hs, E's ids and node_again, upto. The window counts from
        the last commit, since N can't know when it was stopped."""
        self.link_dropped(now)
        if self.phase in ("dropped", "dropped_unconfirmed"):
            self.t_drop = self.t_commit if self.t_commit is not None else self.t_drop
            self.event(now, "N restarts: resumes from its store", f"upto {self.stored}")

    def resume_hello(self, link, now):
        if self.phase not in ("dropped", "dropped_unconfirmed"):
            return []
        if now - self.t_drop > HISTORY_RESUME:
            return self.tick(now)
        nonce_n2 = self.draw("nonce_N' (resume)", 16)
        rid = resume_id(self.resume_secret, nonce_n2)
        body = u8(VER) + nonce_n2 + rid
        self.link, self.last_resume_hello = link, body
        self.phase = "wait_resume_offer"
        self.key("resume_id", rid)
        if getattr(self, "e_node_again", None) is not None:
            self.event(now, "ResumeHello to E's node of the link or node_again", self.e_node_again.hex())
        return [(link, RESUME_HELLO, body)]

    def _resume_offer(self, body, now):
        nonce_n2 = self.last_resume_hello[1:17]
        k_en, k_ne, _ = resume_keys(self.resume_secret, nonce_n2, body[1:17])
        th_r = th_resume(self.th_hs, self.last_resume_hello, body)
        self.seal = SealState(k_en, k_ne, th_r)
        self._confirm_stored(now, "ResumeOffer")
        self.phase = "wait_history"          # a resumed N shows no digits
        self.event(now, "resumed (no digits shown)", f"upto {self.stored}")
        return [(self.link, SEALED, self.seal.seal(DIR_NE, u8(I_RESUME) + u64(self.stored + self.resume_upto_skew),
                                                    self.trace))]

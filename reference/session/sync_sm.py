"""One own device's sync state and its part in lost-op repair (M5a §4.2, §4.4), driven explicitly.

`recv(peer, item, now)` and the triggers return what to send as (peer, item). An item is either
("bytes", SyncOp encoding) for kinds 21 and 22, whose bytes are fixed by §4.4, or
("op", kind, key, counter, device_id, value) for an op of kinds 1-20, whose body is rebuilt from
the state by hp-identity (Q-S6: the vectors name these ops by kind, key and id, not by body bytes).

Rulings folded in (orch, 2026-12-16/17; Q-S1..Q-S7 and the six that followed):
- a removal deletes the overridden rows of its key (Q-S1);
- an op of kinds 1-3 (8-10) dropped against a sync_gone row with a greater id makes the holder
  send back the removal under the stored id, rebuilt with the op's key, at once (Q-S2, Q-S3);
- the stop after an exchange that changes nothing: per (peer, kind) the pair (own digest, peer
  digest) of the last list sent; no list while it is unchanged; cleared by the daily trigger, an
  offline past BUNDLE_MAX_LIFETIME and a restore (Q-S4);
- Q-S17 (orch, 2026-12-17, replacing the BlockState ruling): one row per Block, keyed
  account_id ‖ counter ‖ device_id (56 B), and one per Unblock, keyed account_id ‖ the id it
  undoes (56 B, so the same key as its Block). An Unblock cancels only the Block it names; X is
  blocked while any Block row of X has no Unblock row. One user unblock makes one Unblock per live
  Block. 90 days after its Unblock, the pair moves to sync_gone; blocked_ms and source are the
  newest live Block's;
- pending ops, lists and re-sends in ascending kind order; an op dropped for a missing contact or
  invite leaves no row;
- a suppressed digest trigger, or a 256-op cut, sends one digest at the end of the hour;
- on link up the pending ops go first, then the digest;
- a block closes what was before it (2026-12-30, §4.3): the cut of an account is the greatest id
  among its Blocks and those that its Unblocks name; kinds 1-3 below it are dropped and deleted, and
  when the last standing Block is undone every row of kinds 1-3 of the account goes. `contacts` is
  the effect: who is a contact on this device;
- lists only over a live link (the 7-day mailbox path is not modelled).

M5c's kinds (docs/spec/M5c-layouts.md §4 at a65adaa8, without HeardAhead; orch 2026-12-30):
- Came (23) and Mark (24) live while their account is a contact (a kind 1 row), a Block of it is
  known (its cut: a kind 5 row, or the Unblock that names it, not yet in sync_gone), or a ContactRemoved of it is
  not yet in sync_gone (a kind 4 row). A Came also lives while its key can still open the door:
  way 1 or 2, and a personal link of V's stands (a kind 8 row whose value says so). Of the Came
  rows that nothing but the key keeps, the CAME_KEPT_MAX newest stay, by at_ms and then by key.
  An op of these kinds for any other account leaves no row; ContactRemoved neither guards nor
  deletes them; when nothing keeps them any more they go, with no sync_gone row;
- Answered (25) goes with kinds 1 to 3 in everything: it needs the contact, a removal guards and
  deletes it, and with no ContactAdded row left it goes;
- BlockedBy (31): the state is in the key; a row with state 2 guards and deletes the one with 1;
- LinkShared (26), DoorOpened (27) and DoorList (29): rows of their own, the newest id wins.
"""

from sync_wire import *  # noqa: F401,F403
import sync_wire as W
from sync_repair import compare

# kinds that need a stored contact or invite, and the removal that guards each
NEEDS = {2: 1, 3: 1, 9: 8, 10: 8, 25: 1}
REMOVAL_OF = {1: 4, 2: 4, 3: 4, 8: 11, 9: 11, 10: 11, 25: 4}
COVERED_BY = {4: (1, 2, 3, 25), 11: (8, 9, 10)}
K_BLOCK, K_UNBLOCK = 5, 6
K_CAME, K_MARK, K_BLOCKED_BY = 23, 24, 31
BY_ACCOUNT = (K_CAME, K_MARK)
CAME_KEPT_MAX = 4096


def personal(val):
    """A kind 8 row's value that says the link is a personal one (the model's stand-in)."""
    return isinstance(val, tuple) and len(val) > 0 and val[0] == "personal"


def block_key(account_id, op_id):
    """Q-S17: the 56 B key of a Block row, and of the Unblock that names that Block."""
    return account_id + W.u64(op_id[0]) + op_id[1]


def key_op_id(key):
    return int.from_bytes(key[32:40], "big"), key[40:56]


def owner_key(kind, key):
    """The contact's account_id or the invite_tag that a key belongs to."""
    if kind in (1, 2, 3, 4, 25):
        return key[:32]
    if kind in (8, 9, 10, 11):
        return key[:8]
    return None


class Device:
    def __init__(self, name, device_id, account_id, root_seed, manifest, revoked=()):
        self.name, self.dev, self.acct = name, device_id, account_id
        self.shk = W.sync_hash_key(root_seed)
        self.clock = 0
        self.manifest, self.revoked = set(manifest), set(revoked)
        self.lww = {}            # (kind, key) -> {"id": (counter, dev), "val": ..., "until": ms or None}
        self.contacts = set()    # account_ids that are contacts here (the effect of kinds 1, 4, 5, 6)
        self.gone = set()        # (kind, key_hash, counter, dev)
        self.pending = {}        # peer -> set of (kind, key)
        self.links = {}          # peer -> time the link came up
        self.pace_digest, self.pace_list = {}, {}
        self.quiet = {}          # (peer, kind) -> (own digest, peer digest) of the last list sent
        self.due_digest = {}     # peer -> time of the end-of-hour digest
        self.pages = {}          # (peer, kind) -> [parsed pages]
        self.rounds = {}         # peer -> {"aks": set re-sent, "backs": {(kind, key)} sent back}; READING (Q-S16)
        self.events = []
        self.came_kept_max = CAME_KEPT_MAX

    def ev(self, now, what):
        self.events.append((now, what))

    # --- making ops ------------------------------------------------------------------------------
    def make(self, kind, key, val, now):
        if self.clock + 1 >= W.SYNC_COUNTER_MAX:
            raise ValueError("clock exhausted")
        self.clock += 1
        if kind == K_BLOCK and len(key) == 32:             # Q-S17: the key carries the Block's own id
            key = block_key(key, (self.clock, self.dev))
        elif kind == K_UNBLOCK and len(key) == 32:         # and an Unblock's, the id it undoes
            key = block_key(key, val)
        op = ("op", kind, key, self.clock, self.dev, val)
        out = self._apply(None, op, now, local=True)
        assert not out
        for d in self.manifest - {self.dev}:          # a row per own other device; a newer op keeps it
            self.pending.setdefault(d, set()).add((kind, key))
        return op

    def say_came(self, key, val, counter, now):
        """A Came under the counter that this device knew when the account came (M5c-layouts s.4 at
        e11e4680): not a new one, so the id may be below others of this device, shared by several
        Cames, or that of another op of it. The clock doesn't move."""
        assert counter <= max(1, self.clock)
        counter = max(1, counter)        # READING: a device that knew no op yet says 1 (M5a: counter >= 1)
        op = ("op", K_CAME, key, counter, self.dev, val)
        out = self._apply(None, op, now, local=True)
        assert not out
        if (K_CAME, key) in self.lww and self.lww[(K_CAME, key)]["id"] == (counter, self.dev):
            for d in self.manifest - {self.dev}:
                self.pending.setdefault(d, set()).add((K_CAME, key))
        return op

    def set_aks(self, mv, av, set318, now):
        return self.make(W.K_AKS, self.acct, (mv, av, set318), now)

    def unblock(self, account_id, now):
        """Q-S17 Q2: one user unblock makes one Unblock per live Block, in ascending key order."""
        return [self.make(K_UNBLOCK, account_id, key_op_id(k), now) for k in self.live_blocks(account_id)]

    # --- applying ops (§4.2 with §4.4's additions) -----------------------------------------------
    def _sender_ok(self, session_dev, op_dev):
        if session_dev is None:
            return True
        if session_dev not in self.manifest:
            return False
        return op_dev == session_dev or op_dev in self.manifest or op_dev in self.revoked

    def _accept_counter(self, counter):
        if counter >= W.SYNC_COUNTER_MAX or counter > self.clock + W.SYNC_COUNTER_JUMP:
            return False
        self.clock = max(self.clock, counter)
        return True

    def _removal_id(self, kind, key):
        """The newest removal op id that guards (kind, key): a held row or a sync_gone row."""
        rk = REMOVAL_OF.get(kind)
        if rk is None:
            return None, None
        ok = owner_key(kind, key)
        best, gone_hit = None, None
        r = self.lww.get((rk, ok))
        if r:
            best = r["id"]
        if rk == 4:
            cut = self.cut(ok)
            if cut is not None and (best is None or cut > best):
                best = cut
        kh = W.key_hash(self.shk, rk, ok)
        for g in self.gone:
            if g[0] == rk and g[1] == kh and (best is None or (g[2], g[3]) > best):
                best, gone_hit = (g[2], g[3]), g
        return best, gone_hit

    def _apply(self, session_dev, op, now, local=False):
        _, kind, key, counter, dev, val = op
        out = []
        if not local:
            if not self._sender_ok(session_dev, dev):
                self.ev(now, f"op kind {kind} dropped: sender")
                return out
            if not self._accept_counter(counter):
                self.ev(now, f"op kind {kind} dropped: counter")
                return out
        oid = (counter, dev)
        if kind in (K_BLOCK, K_UNBLOCK):
            bad = self._block_op_bad(kind, key, counter, dev, val)
            if bad:
                self.ev(now, f"op kind {kind} dropped: {bad}")
                return out
            g6 = None if local else self._gone_row(K_UNBLOCK, key)   # a fresh op's new id is never gone
            if not local and (g6 is not None or self._gone_row(kind, key) is not None):
                self.ev(now, f"op kind {kind} dropped: its pair is in sync_gone")
                if kind == K_BLOCK and g6 is not None and self._gone_row(K_BLOCK, key) is None:
                    # Q-S20 as changed (the Cloud helper's choice, orch 2026-12-17): stored as a gone
                    # kind 5 row, so the kind 5 digests agree with devices that held the pair
                    self.gone.add((K_BLOCK, W.key_hash(self.shk, K_BLOCK, key), counter, dev))
                    self.ev(now, "Block for a gone Unblock stored as a gone kind 5 row")
                if kind == K_BLOCK and g6 is not None and session_dev is not None:
                    backs = self._round(session_dev)["backs"]
                    if (K_UNBLOCK, key) in backs:
                        self.ev(now, "sync_gone hit: Unblock already sent back this round")
                    else:                                  # READING (Q-S18): as Q-S2, for the pair
                        backs.add((K_UNBLOCK, key))
                        out.append((session_dev, ("op", K_UNBLOCK, key, g6[2], g6[3], key_op_id(key))))
                        self.ev(now, "sync_gone hit: Unblock sent back under its stored id")
                return out
        if kind in REMOVAL_OF:
            rid, gone_hit = self._removal_id(kind, key)
            if rid is not None and rid > oid:
                self.ev(now, f"op kind {kind} dropped: removed by a newer op")
                if gone_hit is not None and session_dev is not None:
                    rk, ok = gone_hit[0], owner_key(kind, key)
                    backs = self._round(session_dev)["backs"]
                    if (rk, ok) in backs:                         # ruling on Q-S8: once per key per round
                        self.ev(now, f"sync_gone hit: removal (kind {rk}) already sent back this round")
                    else:
                        backs.add((rk, ok))
                        out.append((session_dev, ("op", rk, ok, gone_hit[2], gone_hit[3], None)))
                        self.ev(now, f"sync_gone hit: removal (kind {rk}) sent back under its stored id")
                return out
        if kind == K_BLOCKED_BY and key[40] == 1 and (K_BLOCKED_BY, key[:40] + b"\x02") in self.lww:
            self.ev(now, "BlockedBy (it stands) dropped: its end is held")
            return out
        if kind in BY_ACCOUNT and not self._lives(kind, key):
            self.ev(now, f"op kind {kind} dropped: nothing keeps its account (no row)")
            return out
        if kind in NEEDS and (NEEDS[kind], owner_key(kind, key)) not in self.lww:
            self.ev(now, f"op kind {kind} dropped: no contact or invite (no row)")
            return out
        if kind == W.K_AKS:
            self._apply_aks(op, now)
            return out
        cur = self.lww.get((kind, key))
        if cur is not None and cur["id"] >= oid:
            return out                                   # not newer: nothing changes
        until = now + W.SYNC_TOMBSTONE_MS if kind in COVERED_BY or kind == K_UNBLOCK else None
        blockish = kind in (K_BLOCK, K_UNBLOCK)
        cut_was, blocked_was = (self.cut(key[:32]), self.blocked(key[:32])) if blockish else (None, False)
        self.lww[(kind, key)] = {"id": oid, "val": val, "until": until}
        if kind == K_UNBLOCK:                              # Q-S19 (stand-in's revision): one mark per other device
            self.lww[(kind, key)]["marks"] = set(self.manifest - {self.dev})
        if kind in COVERED_BY:
            self._remove_below(kind, owner_key(kind, key), oid, now)
        if blockish:
            acct = key[:32]
            cut = self.cut(acct)
            if cut is not None and (cut_was is None or cut > cut_was):
                self._remove_below(4, acct, cut, now)
            if self.blocked(acct):
                self.contacts.discard(acct)
            elif blocked_was:
                for (k2, key2) in list(self.lww):
                    if k2 in COVERED_BY[4] and key2[:32] == acct:
                        del self.lww[(k2, key2)]
                        self.ev(now, f"kind {k2} row deleted: the block is over")
        if kind == 1 and not self.blocked(key):
            self.contacts.add(key)
        if kind == K_BLOCKED_BY and key[40] == 2 and self.lww.pop((K_BLOCKED_BY, key[:40] + b"\x01"), None):
            self.ev(now, "BlockedBy (it stands) deleted by its end")
        self._sweep_m5c(now)
        return out

    def _remove_below(self, removal, ok, oid, now):
        """What a removal with id `oid` deletes, and the contact with it if no kind 1 row is left."""
        for (k2, key2) in list(self.lww):
            if k2 in COVERED_BY[removal] and owner_key(k2, key2) == ok and self.lww[(k2, key2)]["id"] < oid:
                del self.lww[(k2, key2)]
        # orch ruling 2026-12-17 (the stand-in's fuzz): with no ContactAdded (InviteCreated) row
        # left for the key, its rows of kinds 2 and 3 (9 and 10) go too, whatever their ids
        head = COVERED_BY[removal][0]
        if (head, ok) not in self.lww:
            for (k2, key2) in list(self.lww):
                if k2 in COVERED_BY[removal][1:] and owner_key(k2, key2) == ok:
                    del self.lww[(k2, key2)]
                    self.ev(now, f"kind {k2} row with no kind {head} row left deleted (orphan)")
            if removal == 4:
                self.contacts.discard(ok)

    def cut(self, account_id):
        """The newest Block of the account known here: its row, or an Unblock's name for it."""
        ids = []
        for (k, key), r in self.lww.items():
            if k in (K_BLOCK, K_UNBLOCK) and key[:32] == account_id:
                named = key_op_id(key)
                if k == K_BLOCK or named < r["id"]:
                    ids.append(named)
        return max(ids, default=None)

    # --- M5c: what keeps a Came or a Mark ----------------------------------------------------------
    def _personal_link(self):
        return any(k == 8 and personal(r["val"]) for (k, _), r in self.lww.items())

    def _lives(self, kind, key):
        """True if the account keeps the row, "key" if only the Came's key does, else False."""
        acct = key[:32]
        if (1, acct) in self.lww or (4, acct) in self.lww:
            return True
        if self.cut(acct) is not None:          # its row, or an Unblock that names it (layouts §4)
            return True
        if kind == K_CAME and key[40] in (1, 2) and self._personal_link():
            return "key"
        return False

    def _sweep_m5c(self, now):
        key_only = []
        for (k, key) in list(self.lww):
            if k not in BY_ACCOUNT:
                continue
            why = self._lives(k, key)
            if not why:
                del self.lww[(k, key)]
                self.ev(now, f"kind {k} row: nothing keeps its account any more, deleted")
            elif why == "key":
                key_only.append(key)
        if len(key_only) > self.came_kept_max:
            key_only.sort(key=lambda kk: (kk[32:40], kk), reverse=True)
            for kk in key_only[self.came_kept_max:]:
                del self.lww[(K_CAME, kk)]
            self.ev(now, f"Came rows kept by their key alone: the {self.came_kept_max} newest stay")

    def _aks_greater(self, a, b):
        """a, b: (mv, av, maker, set318). §4.3 with step 6a's order; ties to the lower BLAKE3."""
        if a[2] not in self.manifest:
            return False
        if b[2] not in self.manifest:
            return True
        if (a[0], a[1]) != (b[0], b[1]):
            return (a[0], a[1]) > (b[0], b[1])
        if a[2] == b[2]:
            return False
        return W.prims.blake3(a[3]) < W.prims.blake3(b[3])

    def _apply_aks(self, op, now):
        _, _, key, counter, dev, (mv, av, s) = op
        if key != self.acct:
            return
        if dev in self.revoked:                         # ruling on Q-6d-3: refused, row or no row
            self.ev(now, f"AksUpdate refused: its maker {dev.hex()[:8]} is revoked")
            return
        new = (mv, av, dev, s)
        cur = self.lww.get((W.K_AKS, key))
        if cur is not None:
            c = cur["val"]
            if not self._aks_greater(new, (c[0], c[1], cur["id"][1], c[2])):
                return
            self.ev(now, f"own address key set replaced: ({mv}, {av}) by {dev.hex()[:8]}")
        self.lww[(W.K_AKS, key)] = {"id": (counter, dev), "val": (mv, av, s), "until": None}

    def _block_op_bad(self, kind, key, counter, dev, val):
        if len(key) != 56:
            return "key not 56 B"
        if kind == K_BLOCK:
            return None if key[32:] == W.u64(counter) + dev else "Block key does not carry its id"
        if not (isinstance(val, tuple) and len(val) == 2 and 1 <= val[0] < W.SYNC_COUNTER_MAX
                and len(val[1]) == 16 and val[1] != bytes(16)):
            return "undoes not a valid id"
        return None if key[32:] == W.u64(val[0]) + val[1] else "Unblock key does not carry undoes"

    def _gone_row(self, kind, key):
        kh = W.key_hash(self.shk, kind, key)
        for g in sorted(self.gone):
            if g[0] == kind and g[1] == kh:
                return g
        return None

    def _unblock_seen_by_all(self, row):
        """Q-S19 (the stand-in's revision, orch 2026-12-17): no mark is left on the Unblock row."""
        return not row["marks"]

    def _k6_rows(self):
        return [r for (k, _), r in self.lww.items() if k == K_UNBLOCK]

    def revoke(self, device_id):
        """Q-S19: a revoked device leaves the manifest, and its marks are dropped."""
        self.manifest.discard(device_id)
        self.revoked.add(device_id)
        for r in self._k6_rows():
            r["marks"].discard(device_id)

    def add_device(self, device_id, linked_here=False):
        """Q-S19: a newly linked device gets a mark on every kind 6 row that exists now. The device
        that linked it (E, at the commit point, linked_here=True) adds none: N holds exactly E's
        kind 6 rows then (orch, 2026-12-17, (a) plus (c))."""
        self.manifest.add(device_id)
        if device_id != self.dev and not linked_here:
            for r in self._k6_rows():
                r["marks"].add(device_id)

    def load_transfer(self, rows, gone, from_device):
        """N at the commit point: the sync_lww rows and sync_gone rows of E's state transfer.
        rows: {(kind, key): {"id", "val", "until"}}. Each kind 6 row is marked for every other
        device in the manifest except E, whose kind 6 rows N now holds exactly ((a) plus (c)).
        from_device is the body of the stream's LinkedBy record (§7.3 kind 23), which N checks and
        does not store; labels play no part (orch, 2026-12-21)."""
        for (kind, key), r in rows.items():
            row = {"id": r["id"], "val": r["val"], "until": r["until"]}
            if kind == K_UNBLOCK:
                row["marks"] = set(self.manifest - {self.dev, from_device})
            self.lww[(kind, key)] = row
            self.clock = max(self.clock, r["id"][0])
        self.contacts = {key for (kind, key) in self.lww if kind == 1 and not self.blocked(key)}
        self.gone |= set(gone)
        self._sweep_m5c(0)

    def live_blocks(self, account_id):
        """Block keys of the account with no Unblock row, ascending."""
        return sorted(k for (kind, k) in self.lww
                      if kind == K_BLOCK and k[:32] == account_id and (K_UNBLOCK, k) not in self.lww)

    def blocked(self, account_id):
        """Q-S17: blocked while any Block row of the account has no Unblock naming it."""
        return bool(self.live_blocks(account_id))

    def block_info(self, account_id):
        """Q-S17 Q5: blocked_ms and source come from the newest live Block (its value here)."""
        live = self.live_blocks(account_id)
        if not live:
            return None
        newest = max(live, key=lambda k: self.lww[(K_BLOCK, k)]["id"])
        return self.lww[(K_BLOCK, newest)]["val"]

    # --- shrinking --------------------------------------------------------------------------------
    def tick(self, now):
        for (k, key), r in list(self.lww.items()):
            if (k, key) not in self.lww:
                continue                                   # the Block of a pair shrunk above
            if k in COVERED_BY and r["until"] is not None and now >= r["until"]:
                self.gone.add((k, W.key_hash(self.shk, k, key), r["id"][0], r["id"][1]))
                del self.lww[(k, key)]
                self.ev(now, f"kind {k} row older than SYNC_TOMBSTONE shrunk to sync_gone")
            elif k == K_UNBLOCK and r["until"] is not None and now >= r["until"]:
                if not self._unblock_seen_by_all(r):
                    continue                               # Q-S19: kept whole, so repair can re-send it
                for k2 in (K_BLOCK, K_UNBLOCK):          # Q-S17 Q3: the pair moves together
                    r2 = self.lww.pop((k2, key), None)
                    if r2 is not None:
                        self.gone.add((k2, W.key_hash(self.shk, k2, key), r2["id"][0], r2["id"][1]))
                self.ev(now, "Block/Unblock pair 90 days after its Unblock shrunk to sync_gone")
        self._sweep_m5c(now)
        out = []
        for peer, t in sorted(self.due_digest.items()):
            if now >= t and peer in self.links:
                del self.due_digest[peer]
                out += self._try_digest(peer, now, "end of the hour")
        return out

    # --- entries and digests ------------------------------------------------------------------------
    def entries(self, kind):
        """(sorted entries, entry -> key or None for a sync_gone row)."""
        src = {}
        for (k, key), r in self.lww.items():
            if k != kind:
                continue
            kh = W.key_hash(self.shk, k, key)
            if k == W.K_AKS:
                e = W.entry_aks(kh, r["val"][0], r["val"][1], r["id"][1])
            else:
                e = W.entry(kh, r["id"][0], r["id"][1])
            src[e] = key
        for g in self.gone:
            if g[0] == kind:
                src.setdefault(W.entry(g[1], g[2], g[3]), None)
        return W.sort_entries(kind, list(src)), src

    def digests(self):
        return {k: W.digest(k, self.entries(k)[0]) for k in W.DIGEST_KINDS}

    # --- sending ------------------------------------------------------------------------------------
    def _rebuild(self, kind, key):
        r = self.lww[(kind, key)]
        return ("op", kind, key, r["id"][0], r["id"][1], r["val"])

    def _hdr(self, kind, body):
        return ("bytes", W.encode_op(kind, self.clock, self.dev, body))

    def link_up(self, peer, now):
        self.links[peer] = now
        out = []
        for kind, key in sorted(self.pending.pop(peer, set())):
            if (kind, key) in self.lww:
                out.append((peer, self._rebuild(kind, key)))
        return out + self._try_digest(peer, now, "link up")

    def link_down(self, peer):
        self.links.pop(peer, None)

    def trigger(self, now, why):
        """'daily', 'offline' (past BUNDLE_MAX_LIFETIME) or 'restore': clears the stops (Q-S4)."""
        self.quiet = {}
        out = []
        for peer in sorted(self.links):
            out += self._try_digest(peer, now, why)
        return out

    def _try_digest(self, peer, now, why):
        if self.clock == 0:
            return []
        last = self.pace_digest.get(peer)
        if last is not None and now < last + W.SYNC_DIGEST_GAP_MS:
            self.due_digest[peer] = last + W.SYNC_DIGEST_GAP_MS
            self.ev(now, f"digest to {peer.hex()[:8]} suppressed ({why}); one goes at the end of the hour")
            return []
        self.pace_digest[peer] = now
        self._new_round(peer)
        d = self.digests()
        return [(peer, self._hdr(W.K_DIGEST, W.encode_digest_body(d)))]

    def _round(self, peer):
        return self.rounds.setdefault(peer, {"aks": False, "backs": set()})

    def _new_round(self, peer):
        self.rounds[peer] = {"aks": False, "backs": set()}

    def _resend_aks(self, peer, now, why):
        """Ruling on Q-S11: a side that sees a differing kind 7 digest re-sends its own set once
        in that round, whether or not it marked 'the peer holds newer'."""
        r = self._round(peer)
        if r["aks"] or (W.K_AKS, self.acct) not in self.lww:
            return []
        r["aks"] = True
        self.ev(now, f"kind 7 differs: own set re-sent once this round ({why})")
        return [(peer, self._rebuild(W.K_AKS, self.acct))]

    def _send_list(self, peer, kind, own_d, peer_d, now):
        if peer not in self.links:
            return []
        last = self.pace_list.get((peer, kind))
        if last is not None and now < last + W.SYNC_DIGEST_GAP_MS:
            self.ev(now, f"list kind {kind} not sent: one went within the hour")
            return []
        if self.quiet.get((peer, kind)) == (own_d, peer_d):
            self.ev(now, f"list kind {kind} not sent: the last exchange changed nothing")
            return []
        self.pace_list[(peer, kind)] = now
        self.quiet[(peer, kind)] = (own_d, peer_d)
        ents = self.entries(kind)[0]
        return [(peer, self._hdr(W.K_LIST, p)) for p in W.encode_list_pages(kind, ents)]

    # --- receiving ----------------------------------------------------------------------------------
    def recv(self, peer, item, now):
        if item[0] == "op":
            return self._apply(peer, item, now)
        kind, counter, dev, body = W.parse_op_header(item[1])
        if peer not in self.manifest or dev != peer:
            self.ev(now, f"kind {kind} dropped: session device or header device")
            return []
        if not self._accept_counter(counter):
            self.ev(now, f"kind {kind} dropped: header counter")
            return []
        if kind == W.K_DIGEST:
            peer_d = W.parse_digest_body(body)
            self._new_round(peer)
            own = self.digests()
            if own[K_UNBLOCK] == peer_d[K_UNBLOCK]:          # Q-S19: equal at the moment they are compared
                for r in self._k6_rows():
                    r["marks"].discard(peer)
            out = []
            for k in W.DIGEST_KINDS:
                if own[k] != peer_d[k]:
                    if k == W.K_AKS:
                        out += self._resend_aks(peer, now, "digest")
                    out += self._send_list(peer, k, own[k], peer_d[k], now)
            return out
        if kind == W.K_LIST:
            p = W.parse_list_body(body)
            buf = self.pages.setdefault((peer, p[0]), [])
            buf.append(p)
            if len(buf) < p[2]:
                return []
            del self.pages[(peer, p[0])]
            try:
                k, theirs = W.join_pages(buf)
            except W.JoinError as e:
                self.ev(now, f"list dropped: {e.what}")
                return []
            return self._compare(peer, k, theirs, now)
        return []

    def _compare(self, peer, kind, theirs, now):
        own, src = self.entries(kind)
        resend, more, newer = compare(kind, own, theirs, self.manifest)
        out = []
        for e in resend:
            key = src[e]
            if key is None:
                self.ev(now, f"kind {kind}: a sync_gone entry cannot be rebuilt, skipped")
                continue
            if kind == W.K_AKS:
                out += self._resend_aks(peer, now, "list")
                continue
            out.append((peer, self._rebuild(kind, key)))
        if more:
            last = self.pace_digest.get(peer, now)
            self.due_digest[peer] = max(now, last + W.SYNC_DIGEST_GAP_MS)
            self.ev(now, f"kind {kind}: cut at {W.SYNC_RESEND_MAX}; a digest goes at the end of the hour")
        if newer:
            out += self._send_list(peer, kind, W.digest(kind, own), W.digest(kind, theirs), now)
        return out

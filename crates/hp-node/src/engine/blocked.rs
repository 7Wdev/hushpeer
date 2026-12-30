//! A commit that fails has taken nothing (M3 §5.2; orch, issue #1, 7975627787).
//!
//! What a step's commit takes from [`Live`] is one [`Step`]. When it can't be written, it waits
//! whole in `Live::unwritten`, sealed once, and the next try writes the same one. The sessions in
//! memory are that step's: whatever were sealed now would follow messages that no store knows and
//! nobody was sent. So nothing new happens meanwhile (`Live::blocked`): no command that writes, no
//! upkeep, no bundle opened, and no frame leaves.
//!
//! On a full disk the store gives up its reserve (M1a §2.9), and the step is written with that room.
//! The same rules hold from then on until the reserve is there again, but what removes something is
//! still carried out and written: a delete, a block, a revocation, an expiry.

use super::*;
use hp_net::node::NetEvent;
use hp_wire::consts::{BLOCKED_INPUTS_MAX, GIVEN_PER_STEP, STORE_RESERVE_EVERY};
use hp_wire::devlink::CHANNEL_DEVLINK;

/// What one commit writes, and the frames that wait for it.
pub(super) struct Step {
    pub(super) out: Vec<OutRow>,
    /// So many of the first rows go only while their session is there: a new device's set-ups, a
    /// revocation's manifest, the session rule's setups.
    pub(super) kept_rows: usize,
    pub(super) sent_manifest: Option<u64>,
    pub(super) arrivals: Vec<Arrived>,
    pub(super) built: Vec<(i64, Bundle, Vec<u64>)>,
    pub(super) purged: Vec<[u8; 16]>,
    pub(super) carried: Vec<[u8; 16]>,
    pub(super) sent_spk: Option<u32>,
    pub(super) sent_aks: Option<u64>,
    pub(super) sent_asks: account::SetOwed,
    pub(super) sent_link_setup: bool,
    pub(super) sync_sent: Vec<crate::repair::Sent>,
    pub(super) aks_sent: Vec<([u8; 16], u64, bool)>,
    pub(super) fwd_sent: Vec<crate::forward::Out>,
    pub(super) id_got: Vec<(DevKey, [u8; 8])>,
    pub(super) id_shown: BTreeSet<DevKey>,
    pub(super) again_sent: Vec<i64>,
    pub(super) waits: Vec<crate::forward::Out>,
    pub(super) id_sent: Vec<crate::forward::Due>,
    pub(super) id_missed: Vec<crate::forward::Due>,
    pub(super) own_reads: Vec<crate::forward::Reads>,
    pub(super) read_here: Vec<([u8; 16], Vec<[u8; 8]>, u64)>,
    pub(super) offers_sent: Vec<crate::forward::Offer>,
    /// Released only once the commit has stored the session state they were sealed with.
    pub(super) sync_frames: Vec<(u64, Vec<u8>)>,
    /// The effects known before the transaction.
    pub(super) fx: Vec<Effect>,
    pub(super) repos: Repos,
    pub(super) late: BTreeMap<[u8; 16], i64>,
    pub(super) pair_changes: Vec<hp_identity::pair::Change>,
    /// M5a §3.4, on a leaving device: a remaining own device holds the manifest without this one.
    pub(super) left_for_good: bool,
    /// And: what expires on its way goes again, since this device still waits.
    pub(super) leave_waits: bool,
    /// The identity ops of what this commit stores, each with its `identity_pending` row (M5a
    /// §7.7), and those rows, sealed once: the ops run only once the commit has written them.
    pub(super) ops: Vec<(IdOp, Option<i64>)>,
    pub(super) waiting: Vec<crate::idpending::NewRow>,
    /// The rows of ops applied before, whose sends are in `out`.
    pub(super) sends_due: Vec<i64>,
    /// The joins' first messages that are in `out`: they leave their queue.
    pub(super) join_sent: Vec<([u8; 32], i64)>,
}

/// Graph positions to write, by conversation.
pub(super) type Repos = Vec<([u8; 16], Vec<(i64, [u8; 8])>)>;

/// Whether the session of row `r` is there; a row to no device in particular needs none.
pub(super) fn to_session(dev: &Device, r: &OutRow) -> bool {
    match (&r.to_account, &r.to_device) {
        (Some(a), Some(d)) => dev.active_session(a, d).is_some(),
        _ => true,
    }
}

/// The storage doesn't take what it should.
#[derive(Default)]
pub(super) struct Blocked {
    /// Carried out once it does, in this order.
    later: Vec<EngineInput>,
    /// The disk is full: it ends only once the reserve could be written again.
    full: bool,
}

impl Blocked {
    /// Keeps `i` for later, a frame of a device link or an invite that was found, unless too many of
    /// them wait already.
    fn keep(&mut self, i: EngineInput) -> bool {
        let counts = |x: &&EngineInput| matches!(x, EngineInput::Link(_) | EngineInput::Net(NetEvent::InviteBundle(_)));
        let room = self.later.iter().filter(counts).count() < BLOCKED_INPUTS_MAX;
        if room {
            self.later.push(i);
        }
        room
    }

    /// Keeps what the network says about a contact's device, or about its own cache. Only the newest
    /// counts, so the one before it goes: it needs no room, and what others send takes none from it.
    fn keep_newest(&mut self, e: NetEvent) {
        let same = |x: &EngineInput| match (x, &e) {
            (EngineInput::Net(NetEvent::ContactPath { account: a, device_id: d, .. }), NetEvent::ContactPath { account, device_id, .. }) => (a, d) == (account, device_id),
            (EngineInput::Net(NetEvent::ContactEndpoint(a)), NetEvent::ContactEndpoint(b)) => (a.account, a.device_id) == (b.account, b.device_id),
            (EngineInput::Net(NetEvent::CacheStale), NetEvent::CacheStale) => true,
            _ => false,
        };
        self.later.retain(|x| !same(x));
        self.later.push(EngineInput::Net(e));
    }
}

/// The bundles for this device that came while the storage was blocked, in the order in which they
/// came. The router holds them (`Taken::NoRoom`).
#[derive(Default)]
pub(super) struct Unopened {
    order: BTreeMap<u64, [u8; 16]>,
    ids: BTreeSet<[u8; 16]>,
    next: u64,
}

impl Unopened {
    fn push(&mut self, id: [u8; 16]) {
        if self.ids.insert(id) {
            self.order.insert(self.next, id);
            self.next += 1;
        }
    }
    fn pop(&mut self) -> Option<[u8; 16]> {
        let id = self.order.pop_first()?.1;
        self.ids.remove(&id);
        Some(id)
    }
}

impl Engine {
    /// The step that waits is written again, unchanged, if anything asks for it (each tick does).
    /// `true` while one waits: there is no other commit then, and nothing leaves.
    pub(super) fn commit_waits(&mut self, now: u64) -> bool {
        let Some(live) = self.live.as_mut().filter(|l| l.unwritten.is_some()) else { return false };
        if live.dirty
            && let Some(mut step) = live.unwritten.take()
        {
            let (kept, mut i, mut left) = (step.kept_rows, 0, 0);
            let dev = &live.dev;
            step.out.retain(|r| {
                i += 1;
                let stays = i > kept || to_session(dev, r);
                left += usize::from(stays && i <= kept);
                stays
            });
            step.kept_rows = left;
            self.write_step(step, now);
        }
        true
    }

    /// The commit of `step` failed. The user is told once, not at each try.
    pub(super) fn not_written(&mut self, step: Box<Step>, e: &hp_store::StoreError) {
        let Some(live) = self.live.as_mut() else { return };
        live.unwritten = Some(step);
        self.block("commit", e);
        let Some(live) = self.live.as_mut() else { return };
        live.tell_held(&self.ev);
    }

    /// The storage is blocked from now on, if it isn't yet: `what` failed with `e`.
    pub(super) fn block(&mut self, what: &str, e: &hp_store::StoreError) {
        let Some(live) = self.live.as_mut() else { return };
        if live.blocked.is_none() {
            let _ = self.ev.send(Event::StorageBlocked { on: true });
            err(&self.ev, None, ErrorKind::Storage, &format!("{what}: {e:?}"));
            // no timer runs meanwhile, and nobody's typing is heard
            for (p, _) in live.typing_rx.drain() {
                let _ = self.ev.send(Event::Typing { conv: ConvId(conv_of(&p)), on: false });
            }
        }
        live.blocked.get_or_insert_default().full |= e.is_full();
    }

    /// Whether `e` says that the disk is full and there is room now: what strangers left here gave it
    /// back, or, if that is too little, the reserve.
    pub(super) fn use_reserve(&mut self, e: &hp_store::StoreError) -> bool {
        if !e.is_full() {
            return false;
        }
        if self.strangers_give(e) {
            return true;
        }
        let Some(live) = self.live.as_mut() else { return false };
        let freed = live.store.free_reserve();
        if freed {
            live.reserve_ms = self.plat.clock.now_ms();
            self.block("the disk is full", e);
        }
        freed
    }

    /// The reserve is made if it is missing, and it is tried only so often. `None`: not now.
    fn try_reserve(&mut self, now: u64) -> Option<Result<(), hp_store::StoreError>> {
        let live = self.live.as_mut()?;
        if now < live.reserve_ms.saturating_add(STORE_RESERVE_EVERY.as_millis() as u64) {
            return None;
        }
        live.reserve_ms = now;
        let r = if live.store.has_reserve() { Ok(()) } else { live.store.make_reserve(&mut *self.plat.rng) };
        // it is made after what strangers left here gave room
        if let Err(e) = &r
            && e.is_full()
            && self.strangers_give(e)
            && self.live.as_ref().is_some_and(|l| l.store.has_reserve())
        {
            return Some(Ok(()));
        }
        Some(r)
    }

    /// Whether the disk has no room for the reserve: then this node adds nothing to it (M1a §2.9).
    pub(super) fn no_reserve(&mut self, now: u64) -> bool {
        match self.try_reserve(now) {
            Some(Err(e)) if e.is_full() => {
                self.block("no room for the reserve", &e);
                true
            }
            Some(Err(e)) => {
                trace(format_args!("no reserve: {e:?}"));
                false
            }
            _ => false,
        }
    }

    /// What a commit on a full disk releases: what the app sees, and the identity work of the
    /// objects it stored. Nothing leaves.
    pub(super) fn released_on_full(&mut self, fx: Vec<Effect>, now: u64) {
        let Some(live) = self.live.as_mut() else { return };
        for f in fx {
            live.emit_effect(&f, &self.ev);
        }
        let Some(refresh) = self.run_ops(now) else { return };
        if refresh {
            self.refresh_contacts();
            self.refresh_extra_tags();
        }
        if let Some(live) = self.live.as_mut() {
            live.drop_stale_bindings(now, &mut *self.plat.rng);
            if live.dirty || !live.out.is_empty() || !live.sends_due.is_empty() {
                let _ = self.me.send(EngineInput::Tick);
            }
        }
    }

    /// The step that waited is written: what links did meanwhile, before anything is released.
    pub(super) fn storage_back(&mut self, now: u64) -> Vec<EngineInput> {
        let Some(live) = self.live.as_mut() else { return Vec::new() };
        let Some(b) = live.blocked.take_if(|b| !b.full) else { return Vec::new() };
        let _ = self.ev.send(Event::StorageBlocked { on: false });
        live.rebuild_unseen(now);
        let lost: BTreeSet<DevKey> = live.lost_bound.values().map(|(k, _)| *k).collect();
        for k in lost {
            live.rebind(&k, now, &mut *self.plat.rng);
        }
        // a step of its own for what came meanwhile
        live.dirty = true;
        b.later
    }

    /// Whether the storage is blocked: then a tick only tries the commit again, or, on a full disk,
    /// to make the reserve, and removes what is over.
    pub(super) fn blocked_tick(&mut self, now: u64) -> bool {
        let Some(live) = self.live.as_mut().filter(|l| l.blocked.is_some()) else { return false };
        if live.unwritten.is_some() || !live.disk_full() {
            live.dirty = true;
        } else if let Some(Ok(())) = self.try_reserve(now) {
            // the next commit ends it (`storage_back`)
            if let Some(live) = self.live.as_mut() {
                live.dirty = true;
                live.blocked.get_or_insert_default().full = false;
            }
        } else if let Some(live) = self.live.as_mut() {
            live.dirty |= view::expiry_due(live.store.conn(), now);
            live.store.maybe_checkpoint(now);
        }
        // what the router took meanwhile, a file of its own: a stop doesn't lose it. A full disk's
        // room isn't for what neighbours bring
        if let Some(live) = self.live.as_mut()
            && !live.disk_full()
            && live.router_has_changes()
        {
            let _ = live.persist_relay(now);
        }
        true
    }

    /// While the storage is blocked: what of `i` goes on as always. The rest is kept, refused or
    /// dropped here.
    pub(super) fn while_blocked(&mut self, i: EngineInput) -> Option<EngineInput> {
        let Some(live) = self.live.as_mut() else { return Some(i) };
        // on a full disk there is room for what removes something, while no step waits
        let room = live.unwritten.is_none() && live.disk_full();
        let Some(b) = live.blocked.as_mut() else { return Some(i) };
        match i {
            EngineInput::Command(id, c) => {
                let reads = matches!(
                    c,
                    Command::ShowPhrase { .. }
                        | Command::ListConversations
                        | Command::ListOwnDevices
                        | Command::ListMailboxes
                        | Command::ShowSafetyCode { .. }
                        | Command::LoadMessages { .. }
                        | Command::Stats
                        | Command::FetchPreview { .. }
                        | Command::Foreground(_)
                        | Command::CancelLink
                        // M5a §3.4: it needs the vault's file alone
                        | Command::EraseNow { .. }
                        | Command::Shutdown
                );
                // answered with `AlreadyExists`
                let refused = matches!(c, Command::CreateAccount { .. } | Command::RestoreAccount { .. } | Command::JoinWithCode { .. });
                #[cfg(feature = "sim")]
                let refused = refused || matches!(c, Command::DropDevlinkLink | Command::SimLan(_));
                let removes = matches!(
                    c,
                    Command::Delete { .. } | Command::Block { .. } | Command::RevokeDevice { .. } | Command::RevokeInvite { .. } | Command::AnswerRequest { accept: false, .. }
                );
                if reads || refused || (removes && room) {
                    return Some(EngineInput::Command(id, c));
                }
                // the messages stay unread; nobody hears of the typing
                if !matches!(c, Command::MarkRead { .. } | Command::SetTyping { .. }) {
                    err(&self.ev, Some(id), ErrorKind::Storage, "the storage can't be written: nothing is changed or sent until it can");
                }
                None
            }
            i @ EngineInput::RevocationSigned(..) if room => Some(i),
            // work of this device's own that is done once: at most one for each row or request
            i @ (EngineInput::Built(_) | EngineInput::Stamped(..) | EngineInput::RequestBuilt(..) | EngineInput::FirstRequestBuilt(..) | EngineInput::RevocationSigned(..)) => {
                b.later.push(i);
                None
            }
            EngineInput::Net(NetEvent::NodesCached(_)) => None,
            EngineInput::Net(e @ (NetEvent::ContactPath { .. } | NetEvent::ContactEndpoint(_) | NetEvent::CacheStale)) => {
                b.keep_newest(e);
                None
            }
            i @ EngineInput::Net(NetEvent::InviteBundle(_)) => {
                b.keep(i);
                None
            }
            EngineInput::Link(LinkEvent::Frame { id, plain }) => match Frame::decode(FrameSize::M, &plain[..]) {
                // what they carry comes again: typing, the sync lists, a backup on the next link
                Ok(Frame::Flow(_)) => None,
                Ok(Frame::Control(body)) if body.first() == Some(&CHANNEL_DEVLINK) => {
                    // only from a device that is being linked, or that this one is linked by: anybody
                    // can send such a frame (the stand-in, 8116574800). A new `Hello` or `ResumeHello`
                    // goes too: the other side starts again
                    let known = self.linking.e.links().contains(&id) || self.linking.n.as_ref().and_then(crate::devlink::NLink::link) == Some(id);
                    if known
                        && !b.keep(EngineInput::Link(LinkEvent::Frame { id, plain }))
                        && let Some(m) = &self.links
                    {
                        // the copy goes on over the next link
                        m.close(id);
                    }
                    None
                }
                _ => Some(EngineInput::Link(LinkEvent::Frame { id, plain })),
            },
            EngineInput::Link(LinkEvent::LowSent { id }) => {
                // the next pieces go with a later tick
                live.backups.low_sent(id);
                None
            }
            i => {
                if let EngineInput::Link(LinkEvent::Down { id, .. }) = &i {
                    b.later.retain(|x| !matches!(x, EngineInput::Link(LinkEvent::Frame { id: l, .. }) if l == id));
                    live.link_ended(*id);
                }
                Some(i)
            }
        }
    }

    /// The node stops: a step that waits is tried once more.
    pub(super) fn last_try(&mut self) {
        if let Some(live) = self.live.as_mut()
            && live.unwritten.is_some()
        {
            live.dirty = true;
        }
    }

    /// A checkpoint failed after a commit that counts (M1a §2.7): told once, until one works.
    pub(super) fn tell_checkpoint(&mut self, now: u64) {
        let full = |l: &Live| l.store.checkpoint_error().filter(|e| e.is_full()).map(|_| hp_store::StoreError::Io(std::io::ErrorKind::StorageFull.into()));
        if let Some(e) = self.live.as_ref().and_then(full)
            && self.use_reserve(&e)
            && let Some(live) = self.live.as_mut()
        {
            live.store.checkpoint_or_owe(now);
        }
        let Some(live) = self.live.as_mut() else { return };
        let failed = live.store.checkpoint_error();
        if let Some(e) = failed
            && !live.checkpoint_told
        {
            err(&self.ev, None, ErrorKind::Storage, &format!("checkpoint: {e:?}: what was deleted may still lie in the store's log; tried again"));
        }
        live.checkpoint_told = failed.is_some();
    }
}

impl Live {
    /// Tests only: how many inputs are kept for later.
    #[cfg(test)]
    pub(super) fn kept_inputs(&self) -> usize {
        self.blocked.as_ref().map_or(0, |b| b.later.len())
    }

    /// The disk is full, and the reserve given up or missing.
    pub(super) fn disk_full(&self) -> bool {
        self.blocked.as_ref().is_some_and(|b| b.full)
    }

    /// M5a §3.2, R1 (orch): a revocation whose manifest step waits; its command is told once.
    pub(super) fn tell_held(&mut self, ev: &mpsc::UnboundedSender<Event>) {
        if self.aks_held
            && let Some((cmd @ Some(_), _)) = self.revoke_answer.as_mut()
        {
            err(ev, cmd.take(), ErrorKind::Storage, "the revocation is stored, its manifest not yet queued: the commit is retried");
        }
    }

    /// Link `l` is down, or isn't its device's any more, while a step waits: its lists don't go.
    pub(super) fn drop_lists(&mut self, l: u64) {
        self.sync_frames.retain(|(x, _)| *x != l);
        if let Some(s) = self.unwritten.as_mut() {
            s.sync_frames.retain(|(x, _)| *x != l);
        }
    }

    /// Link `l` is down: a post that came on it goes no further here, also one whose step waits.
    pub(super) fn drop_posts(&mut self, l: u64) {
        let stays = |op: &IdOp| !matches!(op, IdOp::Backup(b) if b.link == l && b.ctype != ctype::MAILBOX_BACKUP_HELD);
        self.identity.retain(stays);
        self.ops_after.retain(|(op, _)| stays(op));
        if let Some(s) = self.unwritten.as_mut() {
            s.ops.retain(|(op, _)| stays(op));
        }
    }

    /// Link `l` went down while the storage is blocked: nothing that waits goes on it.
    fn link_ended(&mut self, l: u64) {
        self.drop_lists(l);
        self.frames.retain(|(x, _)| *x != l);
        self.low_frames.retain(|(x, _)| *x != l);
        let kept = &self.unopened.ids;
        self.recv_link.retain(|id, x| *x != l || !kept.contains(id));
    }

    /// A bundle for this device while the storage is blocked. It isn't opened: that would move a
    /// session on, or use a prekey up. The router keeps it as one that found no room: stored,
    /// not acknowledged, and offered as any relay's copy (M1b §6.3). One that has no postage is
    /// forgotten; its sender has it still, and offers it again.
    pub(super) fn leave_closed(&mut self, id: [u8; 16], now: u64, rng: &mut dyn CryptoRng) {
        if !self.router.is_unstamped(&id) {
            if let Some(l) = self.recv_link.get(&id) {
                let from = self.bound.get(l).map_or(Bringer::Link(*l), |k| Bringer::Account(k.0));
                self.no_room_by.insert(id, from);
            }
            self.unopened.push(id);
        }
        let outs = self.router.step(RIn::NoRoom { bundle_id: id }, now, rng);
        self.handle_router(outs, now, rng);
    }

    /// Opens what came while the storage was blocked, in its order, some in each step.
    pub(super) fn open_left(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        for _ in 0..GIVEN_PER_STEP {
            let Some(bundle_id) = self.unopened.pop() else { return };
            let outs = self.router.step(RIn::GiveAgain { bundle_id }, now, rng);
            self.handle_router(outs, now, rng);
        }
        self.dirty |= !self.unopened.ids.is_empty();
    }
}

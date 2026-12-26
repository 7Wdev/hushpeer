//! A commit that fails has taken nothing (M3 §5.2; orch, issue #1, 7975627787).
//!
//! What a step's commit takes from [`Live`] is one [`Step`]. When it can't be written, it waits
//! whole in `Live::unwritten`, sealed once, and the next try writes the same one. The sessions in
//! memory are that step's: whatever were sealed now would follow messages that no store knows and
//! nobody was sent. So nothing new happens meanwhile (`Live::blocked`): no command that writes, no
//! upkeep, no bundle opened, and no frame leaves.

use super::*;
use hp_wire::consts::{BLOCKED_INPUTS_MAX, GIVEN_PER_STEP};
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
}

impl Blocked {
    /// Keeps `i` for later, unless too much waits already.
    fn keep(&mut self, i: EngineInput) -> bool {
        let room = self.later.len() < BLOCKED_INPUTS_MAX;
        if room {
            self.later.push(i);
        }
        room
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
        if live.blocked.is_none() {
            live.blocked = Some(Blocked::default());
            let _ = self.ev.send(Event::StorageBlocked { on: true });
            err(&self.ev, None, ErrorKind::Storage, &format!("commit: {e:?}"));
            // no timer runs meanwhile, and nobody's typing is heard
            for (p, _) in live.typing_rx.drain() {
                let _ = self.ev.send(Event::Typing { conv: ConvId(conv_of(&p)), on: false });
            }
        }
        // M5a §3.2, R1 (orch): a revocation whose manifest step waits; its command is told once
        if live.aks_held
            && let Some((cmd @ Some(_), _)) = live.revoke_answer.as_mut()
        {
            err(&self.ev, cmd.take(), ErrorKind::Storage, "the revocation is stored, its manifest not yet queued: the commit is retried");
        }
    }

    /// The step that waited is written: what links did meanwhile, before anything is released.
    pub(super) fn storage_back(&mut self, now: u64) -> Vec<EngineInput> {
        let Some(live) = self.live.as_mut() else { return Vec::new() };
        let Some(b) = live.blocked.take() else { return Vec::new() };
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

    /// Whether the storage is blocked: then a tick only tries the commit again.
    pub(super) fn blocked_tick(&mut self, now: u64) -> bool {
        let Some(live) = self.live.as_mut().filter(|l| l.blocked.is_some()) else { return false };
        live.dirty = true;
        // what the router took meanwhile, a file of its own: a stop doesn't lose it
        if live.router_has_changes() {
            let _ = live.persist_relay(now);
        }
        true
    }

    /// While the storage is blocked: what of `i` goes on as always. The rest is kept, refused or
    /// dropped here.
    pub(super) fn while_blocked(&mut self, i: EngineInput) -> Option<EngineInput> {
        use hp_net::node::NetEvent as N;
        let Some(live) = self.live.as_mut() else { return Some(i) };
        let Some(b) = live.blocked.as_mut() else { return Some(i) };
        match i {
            EngineInput::Command(id, c) => {
                let reads = matches!(
                    c,
                    Command::ShowPhrase
                        | Command::ListConversations
                        | Command::LoadMessages { .. }
                        | Command::Stats
                        | Command::FetchPreview { .. }
                        | Command::Foreground(_)
                        | Command::CancelLink
                        | Command::Shutdown
                );
                // answered with `AlreadyExists`
                let refused = matches!(c, Command::CreateAccount { .. } | Command::RestoreAccount { .. } | Command::JoinWithCode { .. });
                #[cfg(feature = "sim")]
                let refused = refused || matches!(c, Command::DropDevlinkLink | Command::SimLan(_));
                if reads || refused {
                    return Some(EngineInput::Command(id, c));
                }
                // the messages stay unread; nobody hears of the typing
                if !matches!(c, Command::MarkRead { .. } | Command::SetTyping { .. }) {
                    err(&self.ev, Some(id), ErrorKind::Storage, "the storage can't be written: nothing is changed or sent until it can");
                }
                None
            }
            // work of this device's own that is done once: at most one for each row or request
            i @ (EngineInput::Built(_) | EngineInput::Stamped(..) | EngineInput::RequestBuilt(..) | EngineInput::FirstRequestBuilt(..) | EngineInput::RevocationSigned(..)) => {
                b.later.push(i);
                None
            }
            EngineInput::Net(N::NodesCached(_)) => None,
            i @ EngineInput::Net(N::ContactPath { .. } | N::ContactEndpoint(_) | N::CacheStale | N::InviteBundle(_)) => {
                b.keep(i);
                None
            }
            EngineInput::Link(LinkEvent::Frame { id, plain }) => match Frame::decode(FrameSize::M, &plain[..]) {
                // what they carry comes again: typing, the sync lists, a backup on the next link
                Ok(Frame::Flow(_)) => None,
                Ok(Frame::Control(body)) if body.first() == Some(&CHANNEL_DEVLINK) => {
                    if !b.keep(EngineInput::Link(LinkEvent::Frame { id, plain }))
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
    pub(super) fn tell_checkpoint(&mut self) {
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
    /// Link `l` is down, or isn't its device's any more, while a step waits: its lists don't go.
    pub(super) fn drop_lists(&mut self, l: u64) {
        self.sync_frames.retain(|(x, _)| *x != l);
        if let Some(s) = self.unwritten.as_mut() {
            s.sync_frames.retain(|(x, _)| *x != l);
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

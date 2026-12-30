//! M5a §6.3 on the internet node: the account beacon's items on the DHT, this account's manifest
//! object at its anchors, and the fetch of another account's.
//!
//! The node knows neither what an item says nor whose it is. The engine derives the keys, seals and
//! signs, and checks what comes back.
//!
//! - **A read** gives every item as it arrives, if its `seq` is above those before it: a reader acts
//!   on the first answer (about 250 ms), and a publisher needs the highest number.
//! - **The object** is parked at every anchor with the hold `RESTORE_BEACON_HOLD`, again every
//!   [`OBJECT_RENEW`], and given to whoever asks for a piece by its tag, on any link. A relay gives it on
//!   the links of its contacts and own devices only ([`Actor::own_piece`]).
//! - **An answer counts only from whom it was asked of**, once.

use super::*;
use hp_wire::consts::{MANIFEST_OBJECT_PIECES_MAX, REINTRO_PARALLEL, RESTORE_BEACON_HOLD};

/// The object's hold at the anchors is renewed this often while this device runs.
const OBJECT_RENEW: Duration = Duration::from_secs(7 * 24 * 3600);
/// A lookup on the DHT that has not ended by then ends here (its p95 is about 11 s, S1).
const READ_WAIT: Duration = Duration::from_secs(15);
/// An answer that comes later than this is nobody's.
const ANSWER_WAIT: Duration = Duration::from_secs(60);
/// Pieces asked for and not answered: as many as the fetches under way can want, from two holders
/// each.
const ASKED_MAX: usize = 2 * REINTRO_PARALLEL * MANIFEST_OBJECT_PIECES_MAX;

/// Of whom a piece is asked.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    /// An internet link that is up.
    Link(LinkId),
    /// An anchor that a beacon or a notice names; dialed if there is no link to it.
    Anchor(Anchor),
}

impl std::fmt::Debug for Holder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Link(l) => write!(f, "Link({l})"),
            Self::Anchor(_) => f.write_str("Anchor(..)"),
        }
    }
}

/// This device's anchors, for its beacon. `Debug` prints only their number.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Anchors(pub Vec<Anchor>);

impl std::fmt::Debug for Anchors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Anchors({})", self.0.len())
    }
}

/// The node key of who answered. `Debug` doesn't show it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct By(pub NodeId);

impl std::fmt::Debug for By {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("By(..)")
    }
}

#[derive(Default)]
pub(super) struct Objects {
    /// This account's object: its pieces by tag.
    own: Vec<([u8; 8], Vec<u8>)>,
    renewed_ms: u64,
    /// What was asked of whom, and until when an answer counts.
    /// And who has it, if the one asked has it fetched (`node/there.rs`).
    asked: HashMap<(NodeId, [u8; 8]), (u64, NodeId)>,
    /// The anchors the engine was told of.
    told: Anchors,
    /// The links on which the engine offered the object (`ShowObject`).
    shown: std::collections::HashSet<LinkId>,
}

impl Objects {
    pub(super) fn piece(&self, tag: &[u8; 8]) -> Option<Vec<u8>> {
        self.own.iter().find(|(t, _)| t == tag).map(|(_, b)| b.clone())
    }

    pub(super) fn link_down(&mut self, link: LinkId) {
        self.shown.remove(&link);
    }

    pub(super) fn any(&self) -> bool {
        !self.own.is_empty()
    }

    pub(super) fn has(&self, tag: &[u8; 8]) -> bool {
        self.own.iter().any(|(t, _)| t == tag)
    }
}

/// Looks up the items under `keys`, all at once.
fn read<D: DhtApi>(dht: D, ev: mpsc::UnboundedSender<NetEvent>, ask: u64, keys: Vec<[u8; 32]>) {
    tokio::spawn(async move {
        let mut set = tokio::task::JoinSet::new();
        for (at, key) in keys.into_iter().enumerate() {
            let (dht, ev) = (dht.clone(), ev.clone());
            set.spawn(async move {
                let mut best: Option<i64> = None;
                let each = move |i: &n0_mainline::MutableItem| {
                    if best.is_none_or(|b| i.seq() > b) {
                        best = Some(i.seq());
                        let _ = ev.send(NetEvent::BeaconItem { ask, at, seq: i.seq(), value: Sealed(i.value().to_vec()) });
                    }
                    // none ends the lookup: a later answer may have a higher number
                    false
                };
                let _ = tokio::time::timeout(READ_WAIT, dht.get_mutable_first(key, each)).await;
            });
        }
        while set.join_next().await.is_some() {}
        let _ = ev.send(NetEvent::BeaconEnd { ask });
    });
}

impl<D: DhtApi> Actor<D> {
    pub(super) fn read_beacon(&self, ask: u64, keys: Vec<[u8; 32]>) {
        read(self.dht.clone(), self.events.clone(), ask, keys);
    }

    pub(super) fn put_beacon(&self, item: n0_mainline::MutableItem) {
        let (dht, ev) = (self.dht.clone(), self.events.clone());
        tokio::spawn(async move {
            let ok = dht.put_mutable(item).await.is_ok();
            let _ = ev.send(NetEvent::BeaconPut { ok });
        });
    }

    /// This account's object is `own` now: what is new goes to every anchor, what is gone leaves it.
    pub(super) fn set_object(&mut self, own: Vec<([u8; 8], Vec<u8>)>) {
        let gone: Vec<[u8; 8]> = self.objects.own.iter().map(|(t, _)| *t).filter(|t| !own.iter().any(|(u, _)| u == t)).collect();
        let new: Vec<[u8; 8]> = own.iter().map(|(t, _)| *t).filter(|t| !self.objects.has(t)).collect();
        self.objects.own = own;
        // first the room, then what takes it (`ANCHOR_HOLD_QUOTA`)
        for t in &gone {
            self.tell_anchors(|| NetMsg::DropBundle { invite_tag: *t });
        }
        if !gone.is_empty() {
            self.tell_anchors(|| NetMsg::Unregister(gone.clone()));
        }
        if !new.is_empty() {
            for l in self.anchors.iter().map(|a| a.link).collect::<Vec<_>>() {
                self.post_object(l, &new);
            }
        }
    }

    /// The piece of this account's object under `tag`, for whoever asks on `link`.
    ///
    /// Every relay is in the swarm, and whoever can read the beacon can ask them all: one that has
    /// the object and is not named in the beacon would be the account's own device, and its address
    /// is what the beacon keeps to itself. So a relay gives the object to those who know it already:
    /// - on the link of a contact's or an own device, by the node key that the device published or by
    ///   the binding that it proved in the session (`by_link`), while it is one;
    /// - on a link where it offered the object itself (step 6).
    ///
    /// On any other link the tag is not even looked at, so neither the answer nor its time differs from
    /// those for a tag that this node has never heard of.
    pub(super) fn own_piece(&self, link: LinkId, tag: &[u8; 8]) -> Option<Vec<u8>> {
        let known = || self.objects.shown.contains(&link) || self.by_link.get(&link).is_some_and(|k| self.peers.contains_key(k));
        if self.relay.is_some() && !known() {
            return None;
        }
        self.objects.piece(tag)
    }

    pub(super) fn show_object(&mut self, link: LinkId) {
        if self.netlinks.contains_key(&link) {
            self.objects.shown.insert(link);
        }
    }

    /// Parks the pieces under `tags` at the anchor on `link`.
    fn post_object(&mut self, link: LinkId, tags: &[[u8; 8]]) {
        let hold = ((now_ms() + RESTORE_BEACON_HOLD.as_millis() as u64) / 60_000) as u32;
        let pieces: Vec<([u8; 8], Vec<u8>)> = self.objects.own.iter().filter(|(t, _)| tags.contains(t)).cloned().collect();
        for part in pieces.chunks(hp_wire::consts::REGISTER_MAX as usize) {
            let items = part.iter().map(|(t, _)| RegisterItem { tag: *t, hold_until_min: hold, flags: REG_RESERVED_INVITE_TAG | REG_INVITE_BUNDLE_FOLLOWS }).collect();
            self.send_net(link, NetMsg::Register(items));
        }
        for (t, b) in pieces {
            self.send_net(link, NetMsg::CacheBundle { invite_tag: t, bundle: b });
        }
    }

    /// The whole object to the anchor on `link`: a new one, or one that refused it before.
    pub(super) fn post_own_object(&mut self, link: LinkId) {
        let tags: Vec<[u8; 8]> = self.objects.own.iter().map(|(t, _)| *t).collect();
        if !tags.is_empty() {
            self.post_object(link, &tags);
        }
    }

    /// The hold renewed, and the engine told of the anchors if they changed.
    pub(super) fn tick_object(&mut self, now: u64) {
        let anchors = Anchors(self.anchors.iter().map(|a| Anchor { endpoint: Endpoint::ipv4(a.addr.ip().octets(), a.addr.port()), node_key: a.relay_node_key }).collect());
        if anchors != self.objects.told {
            self.objects.told = anchors.clone();
            let _ = self.events.send(NetEvent::Anchors(anchors));
        }
        if self.objects.renewed_ms == 0 {
            self.objects.renewed_ms = now;
        } else if now >= self.objects.renewed_ms.saturating_add(OBJECT_RENEW.as_millis() as u64) {
            self.objects.renewed_ms = now;
            for l in self.anchors.iter().map(|a| a.link).collect::<Vec<_>>() {
                self.post_own_object(l);
            }
        }
    }

    /// Asks `from` for the pieces under `tags`.
    pub(super) fn ask_object(&mut self, from: Holder, tags: Vec<[u8; 8]>) {
        let now = now_ms();
        self.objects.asked.retain(|_, (until, _)| *until > now);
        let peer = match from {
            Holder::Link(l) => self.netlinks.get(&l).map(|n| n.peer),
            // this device is the anchor
            Holder::Anchor(a) if a.node_key == self.node_key => {
                for t in tags {
                    let piece = self.cached.get(&t).map(|(_, _, b)| Sealed(b.clone()));
                    let _ = self.events.send(NetEvent::ObjectPiece { by: By(a.node_key), tag: Tag(t), piece });
                }
                return;
            }
            Holder::Anchor(a) => Some(a.node_key),
        };
        let Some(peer) = peer else {
            // a link of the local network, or one that is gone: it has no net channel, and whoever
            // asked goes on to the next holder at once
            for t in tags {
                let _ = self.events.send(NetEvent::ObjectPiece { by: By([0; 32]), tag: Tag(t), piece: None });
            }
            return;
        };
        for t in tags {
            if self.objects.asked.len() >= ASKED_MAX {
                return;
            }
            self.objects.asked.insert((peer, t), (now + ANSWER_WAIT.as_millis() as u64, peer));
            let m = NetMsg::FetchBundle { invite_tag: t };
            match from {
                Holder::Link(l) => self.send_net(l, m),
                Holder::Anchor(a) => self.send_to_anchor(a, m),
            }
        }
    }

    /// Whether `bundle` answers a question for an object's piece; the engine gets it then.
    pub(super) fn object_answer(&mut self, peer: NodeId, tag: [u8; 8], bundle: &Option<Vec<u8>>) -> bool {
        let Some((_, by)) = self.objects.asked.remove(&(peer, tag)) else { return false };
        let _ = self.events.send(NetEvent::ObjectPiece { by: By(by), tag: Tag(tag), piece: bundle.clone().map(Sealed) });
        true
    }

    /// The anchor `peer` is asked for the piece that `by` has under `tag`: whether an answer will count.
    pub(super) fn expect_piece(&mut self, peer: NodeId, tag: [u8; 8], by: NodeId) -> bool {
        let now = now_ms();
        self.objects.asked.retain(|_, (until, _)| *until > now);
        let ok = self.objects.asked.len() < ASKED_MAX;
        if ok {
            self.objects.asked.insert((peer, tag), (now + ANSWER_WAIT.as_millis() as u64, by));
        }
        ok
    }

    pub(super) fn no_piece(&mut self, peer: NodeId, tag: [u8; 8]) {
        self.objects.asked.remove(&(peer, tag));
    }
}

#[cfg(test)]
mod tests;

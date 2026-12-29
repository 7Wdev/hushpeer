//! M5a §6.3 step 1 on the internet node: a mailbox serves the pieces of the backups it holds, as
//! an anchor serves a cached bundle.
//!
//! The pieces are in the engine's store. This node knows their tags only, so that a question about
//! any other tag is answered here and costs the engine nothing; the piece itself comes from the
//! engine ([`NetEvent::PieceAsked`], [`NetCmd::SendPiece`]).
//!
//! `IH_held` is announced for a set's first piece and for nothing else (V10), and only by a node
//! that strangers can reach (a relay): an address behind a NAT would send a restorer nowhere. Any
//! other node registers these tags at its anchors, which speak for it (`passing`).
//!
//! And the restored device's: what came for its recovery tags goes to the engine with the link it
//! came on, since the other pieces are asked of that holder only.

use super::*;

/// The backups held here.
#[derive(Default)]
pub(super) struct Kept {
    /// The tags of all pieces, and of each set's first.
    tags: std::collections::HashSet<[u8; 8]>,
    first: Vec<[u8; 8]>,
    /// Where the last question for a first piece was answered from this anchor's cache, though it
    /// is held too: the next one there is the backup's.
    from_cache: std::collections::HashSet<(LinkId, [u8; 8])>,
    /// The links whose last first piece was a held one: the further ones are too. Any other link's
    /// question is for what a client cached, such as an invite.
    held_set: std::collections::HashSet<LinkId>,
}

impl Kept {
    /// What a link that is gone was given.
    pub(super) fn link_down(&mut self, link: LinkId) {
        self.from_cache.retain(|(l, _)| *l != link);
        self.held_set.remove(&link);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.first.is_empty()
    }

    pub(super) fn has(&self, tag: &[u8; 8]) -> bool {
        self.tags.contains(tag)
    }

    /// The tags of the sets' first pieces.
    pub(super) fn firsts(&self) -> &[[u8; 8]] {
        &self.first
    }

    /// What is announced for them.
    pub(super) fn infohashes(&self) -> impl Iterator<Item = [u8; 20]> + '_ {
        self.first.iter().map(tagdir::held_infohash)
    }
}

impl<D: DhtApi> Actor<D> {
    pub(super) fn set_kept(&mut self, tags: Vec<[u8; 8]>, first: Vec<[u8; 8]>) {
        if first != self.kept.first {
            // announced at the next tick, only what is new
            self.served_changed = true;
        }
        self.kept.tags = tags.into_iter().collect();
        self.kept.from_cache.retain(|(_, t)| first.contains(t));
        self.kept.first = first;
        // what is gone leaves the anchors, what is new goes there
        for l in self.anchors.iter().map(|a| a.link).collect::<Vec<_>>() {
            self.register_kept(l, false, |_| ());
        }
    }

    /// `FetchBundle` for `tag` on `link`: whether a held piece goes before what this anchor has in
    /// its cache under the same tag. Any client may cache anything under any tag, so a bad one that
    /// knows the tags of an owner's backup could hide it (M5a §6.3); and an owner may file under any
    /// tag, so the other way round it could hide what a client cached. So they take turns on each
    /// link, first piece by first piece, and the further pieces come from where the first did.
    pub(super) fn piece_before_cache(&mut self, link: LinkId, tag: &[u8; 8]) -> bool {
        if !self.kept.tags.contains(tag) {
            return false;
        }
        let cached = self.cached.contains_key(tag);
        if !self.kept.first.contains(tag) {
            return cached && self.kept.held_set.contains(&link);
        }
        let from_cache = cached && !self.kept.from_cache.remove(&(link, *tag));
        if from_cache {
            self.kept.from_cache.insert((link, *tag));
            self.kept.held_set.remove(&link);
        } else {
            self.kept.held_set.insert(link);
        }
        !from_cache
    }

    /// `FetchBundle` for `tag` on `link`: whether the engine answers it, as it is a held piece's.
    pub(super) fn ask_engine(&mut self, link: LinkId, tag: [u8; 8]) -> bool {
        let ours = self.kept.tags.contains(&tag);
        if ours {
            self.piece_asked(link, None, tag);
        }
        ours
    }

    /// Asks the engine for a held piece, for `link` or for whoever has the number `ask` there.
    pub(super) fn piece_asked(&mut self, link: LinkId, ask: Option<u32>, tag: [u8; 8]) {
        *self.pieces_out.entry(link).or_default() += 1;
        let _ = self.events.send(NetEvent::PieceAsked { link, ask, tag: Tag(tag) });
    }

    /// Asks `link` for further pieces of what it gave under `first`, or for first ones.
    pub(super) fn ask_pieces(&mut self, link: LinkId, first: Option<[u8; 8]>, tags: Vec<[u8; 8]>) {
        if self.recovery.is_empty() || !self.netlinks.contains_key(&link) {
            return;
        }
        for t in tags {
            self.pieces_asked.insert((link, t));
            self.send_net(
                link,
                match first {
                    None => NetMsg::FetchBundle { invite_tag: t },
                    Some(first) => NetMsg::FetchPiece { first, tag: t },
                },
            );
        }
    }

    /// Whether a `BundleReply` on `link` is an answer of the search: to a piece asked there, or to
    /// a recovery tag from where these are asked. On any other link it was not asked for, so each
    /// link that offers something has shown a relay's proof of work.
    pub(super) fn is_recovery(&mut self, link: LinkId, tag: &[u8; 8]) -> bool {
        self.pieces_asked.remove(&(link, *tag)) || (self.recovery.contains(tag) && (self.relay_peers.contains(&link) || self.anchors.iter().any(|a| a.link == link)))
    }
}

#[cfg(test)]
mod tests;

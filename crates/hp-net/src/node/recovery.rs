//! M5a §6.3 step 1 on the internet node: a mailbox serves the pieces of the backups it holds, as
//! an anchor serves a cached bundle.
//!
//! The pieces are in the engine's store. This node knows their tags only, so that a question about
//! any other tag is answered here and costs the engine nothing; the piece itself comes from the
//! engine ([`NetEvent::PieceAsked`], [`NetCmd::SendPiece`]).
//!
//! `IH_held` is announced for a set's first piece and for nothing else (V10), and only by a node
//! that strangers can reach (a relay): an address behind a NAT would send a restorer nowhere.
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
}

impl Kept {
    pub(super) fn is_empty(&self) -> bool {
        self.first.is_empty()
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
        self.kept = Kept { tags: tags.into_iter().collect(), first };
    }

    /// `FetchBundle` for `tag` on `link`: whether the engine answers it, as it is a held piece's.
    pub(super) fn ask_engine(&mut self, link: LinkId, tag: [u8; 8]) -> bool {
        let ours = self.kept.tags.contains(&tag);
        if ours {
            *self.pieces_out.entry(link).or_default() += 1;
            let _ = self.events.send(NetEvent::PieceAsked { link, tag: Tag(tag) });
        }
        ours
    }

    /// Asks `link` for further pieces.
    pub(super) fn ask_pieces(&mut self, link: LinkId, tags: Vec<[u8; 8]>) {
        if self.recovery.is_empty() || !self.netlinks.contains_key(&link) {
            return;
        }
        for t in tags {
            self.pieces_asked.insert((link, t));
            self.send_net(link, NetMsg::FetchBundle { invite_tag: t });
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

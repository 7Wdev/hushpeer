//! M5a §6.3 step 1 on the internet node: a mailbox serves the pieces of the backups it holds, as
//! an anchor serves a cached bundle.
//!
//! The pieces are in the engine's store. This node knows their tags only, so that a question about
//! any other tag is answered here and costs the engine nothing; the piece itself comes from the
//! engine ([`NetEvent::PieceAsked`], [`NetCmd::SendPiece`]).
//!
//! `IH_held` is announced for a set's first piece and for nothing else (V10), and only by a node
//! that strangers can reach (a relay): an address behind a NAT would send a restorer nowhere.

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
    pub(super) fn ask_engine(&self, link: LinkId, tag: [u8; 8]) -> bool {
        let ours = self.kept.tags.contains(&tag);
        if ours {
            let _ = self.events.send(NetEvent::PieceAsked { link, tag: Tag(tag) });
        }
        ours
    }
}

#[cfg(test)]
mod tests;

//! M5a §6.3 step 1 (step 6e), a mailbox's side: the internet node learns the tags of the backup
//! pieces held for the owners, announces the first ones, and gets a piece from the store when a
//! restorer asks for it by its tag. Whoever knows a piece's tag gets it, as with an anchor's
//! cached bundle; the piece alone opens to nothing.

use super::*;
use hp_net::node::NetCmd;
use hp_net::tagdir::{Sealed, Tag, Tags};

/// How often the tags are read again without a cause known here: a set that expired, or went with
/// its owner. The piece itself is refused at once.
const AGAIN_MS: u64 = ROTATION_CHECK_MS;

/// What the internet node knows of the pieces held here.
#[derive(Default)]
pub(super) struct Pieces {
    /// All tags, and the first pieces'. `None`: this internet node was told nothing yet.
    told: Option<(Vec<[u8; 8]>, Vec<[u8; 8]>)>,
    next_ms: u64,
}

impl Pieces {
    /// A set was stored or moved to other tags.
    pub(super) fn changed(&mut self) {
        self.next_ms = 0;
    }
    /// An internet node started: it knows nothing.
    pub(super) fn new_node(&mut self) {
        *self = Self::default();
    }
}

impl Live {
    /// What the internet node is to be told of the pieces held here now, if that is new to it.
    pub(super) fn kept_pieces(&mut self, now: u64) -> Option<NetCmd> {
        // also after a clock set back
        if now < self.pieces.next_ms && self.pieces.next_ms <= now.saturating_add(AGAIN_MS) {
            return None;
        }
        self.pieces.next_ms = now.saturating_add(AGAIN_MS);
        let held = match self.store.relay().recovery_tags(now) {
            Ok(v) => v,
            Err(e) => {
                trace(format_args!("the backups held: {e:?}"));
                return None;
            }
        };
        let first: Vec<[u8; 8]> = held.iter().filter(|(_, first)| *first).map(|(t, _)| *t).collect();
        let new: (Vec<[u8; 8]>, _) = (held.iter().map(|(t, _)| *t).collect(), first);
        if self.pieces.told.as_ref().map_or(new.0.is_empty(), |t| *t == new) {
            return None;
        }
        self.pieces.told = Some(new.clone());
        Some(NetCmd::SetKept { tags: Tags(new.0), first: Tags(new.1) })
    }

    /// The answer to a restorer's question on `link`.
    pub(super) fn piece_for(&mut self, link: u64, tag: Tag, now: u64) -> NetCmd {
        let piece = self.store.relay().piece_by_tag(&tag.0, now).unwrap_or_else(|e| {
            trace(format_args!("a backup piece: {e:?}"));
            None
        });
        NetCmd::SendPiece { link, tag, piece: piece.map(Sealed) }
    }
}

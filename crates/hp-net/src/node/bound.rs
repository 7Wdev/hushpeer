//! What waits for a link stays bounded (the Stand-in, issue #1, 8129323754).
//!
//! A peer that keeps its link up and reads nothing never empties the link's queue. So a message that
//! would put more into it is not handled while much waits there already: whoever reads its link is
//! answered however fast it asks, and whoever doesn't gets no more memory than this.
//!
//! What isn't handled isn't answered either, as if the message had been lost. A reply "not here"
//! would send a restorer away from a holder that has what it needs; without one it asks again.

use super::*;

/// `FetchBundle` is left unanswered while so many frames wait for the link: one question of one frame
/// brings an answer of up to [`PIECE_FRAMES`]. A restorer has at most 44 questions out for one holder
/// (28 pieces and 16 tags), so 352 frames.
pub(super) const ANSWERS_WAIT_MAX: usize = 512;
/// And every other message that puts a frame into a link's queue. Twice as many, so that whoever
/// fetches much can still register and open circuits.
pub(super) const CONTROL_WAIT_MAX: usize = 2 * ANSWERS_WAIT_MAX;
/// The frames of the largest `BundleReply` (7,200 B).
pub(super) const PIECE_FRAMES: usize = 8;

impl<D: DhtApi> Actor<D> {
    /// Whether `link` takes another control frame that a peer's message brings about.
    pub(super) fn link_has_room(&self, link: LinkId) -> bool {
        self.links.urgent_waiting(link) < CONTROL_WAIT_MAX
    }

    /// Whether `m`, which came on `link`, is handled now.
    pub(super) fn takes(&self, link: LinkId, m: &NetMsg) -> bool {
        match m {
            NetMsg::FetchBundle { .. } | NetMsg::FetchPiece { .. } | NetMsg::AskClient { .. } | NetMsg::FetchThere { .. } => {
                // the pieces the engine was asked for wait as well, in its store or on their way, and
                // what a client (`passing`) or another relay (`there`) was asked for
                let pieces = self.pieces_out.get(&link).copied().unwrap_or(0) + self.passing.open(link) + self.netlinks.get(&link).map_or(0, |n| self.there.open(&n.peer));
                self.links.urgent_waiting(link).saturating_add(pieces.saturating_mul(PIECE_FRAMES)) < ANSWERS_WAIT_MAX
            }
            // answered on the same link
            NetMsg::Register(_) | NetMsg::CacheBundle { .. } | NetMsg::RelayOpen { .. } | NetMsg::RelayIncoming { .. } | NetMsg::RelayAccept { .. } => self.link_has_room(link),
            _ => true,
        }
    }

    /// The engine's answer to `PieceAsked`.
    pub(super) fn send_piece(&mut self, link: LinkId, ask: Option<u32>, tag: [u8; 8], piece: Option<Vec<u8>>) {
        if let Some(n) = self.pieces_out.get_mut(&link) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                self.pieces_out.remove(&link);
            }
        }
        self.send_net(
            link,
            match ask {
                None => NetMsg::BundleReply { invite_tag: tag, bundle: piece },
                Some(ask) => NetMsg::ClientReply { ask, tag, bundle: piece },
            },
        );
    }
}

#[cfg(test)]
mod tests;

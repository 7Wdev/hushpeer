//! An invite link that is opened again (M1a §6.6, "Opened again").
//!
//! The join that it began goes on. A new one would have another reply key, and the inviter answers the
//! first request of a single-use link only, under the first key's tag: nobody would listen there any
//! more, and the link would be used up for nothing.

use super::*;
use hp_wire::consts::INVITE_LIFETIME;

/// Whether `link` is past its date.
pub(super) fn expired(link: &Invite, now: u64) -> bool {
    link.expiry != 0 && now / 60_000 > u64::from(link.expiry)
}

/// Whether nothing can come of a join by `link` any more that began at `created`.
/// - The inviter keeps nothing of an invite `INVITE_LIFETIME` after its date (M1a §6.7, §6.8).
/// - A reusable link's inviter may have declined, and nobody is told of that. So a request without a
///   result counts as declined after `INVITE_LIFETIME`.
fn over(link: &Invite, created: u64, now: u64) -> bool {
    let life = INVITE_LIFETIME.as_millis() as u64;
    let date = u64::from(link.expiry) * 60_000;
    (link.expiry != 0 && now >= date.saturating_add(life)) || (link.kind == InviteKind::Reusable && now >= created.saturating_add(life))
}

impl Live {
    /// Whether the join by this very invite is kept when its link is opened again: it is under way, or
    /// it is done and the link was for one contact only. "This very invite" is its seed: the
    /// same invite can be written in more than one way.
    pub(super) fn join_stands(&self, inv: &Invite, now: u64) -> bool {
        let row: Option<(Vec<u8>, i64, i64)> =
            self.store.conn().query_row("SELECT link_sealed, state, created_ms FROM joining WHERE inviter_account = ?1", [&inv.account_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        let Some((sealed, state, created)) = row else { return false };
        let Some(link) = open_link(&self.store, &sealed) else { return false };
        bool::from(link.seed.expose_secret().ct_eq(inv.seed.expose_secret()))
            && if state < 4 { !over(&link, created as u64, now) } else { link.kind == InviteKind::SingleUse }
    }

    /// The request of the join by `inv`, to go again at once with the bytes it had. `None` if there is
    /// none out that waits for its answer, or it is on its way out just now.
    pub(super) fn request_again(&self, inv: &Invite, now: u64) -> Option<Resend> {
        if self.resending.contains(&inv.account_id) || expired(inv, now) {
            return None;
        }
        let sql = "SELECT work_level, setup FROM joining WHERE inviter_account = ?1 AND state = 2 AND setup IS NOT NULL";
        let (work, setup): (i64, Vec<u8>) = self.store.conn().query_row(sql, [&inv.account_id[..]], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
        let invite_tag = hp_crypto::invite_tag(&SecretBytes::from_array(*inv.seed.expose_secret()));
        let sql = "SELECT EXISTS (SELECT 1 FROM outbox WHERE kind = 2 AND tag0 = ?1 AND bundle IS NULL)";
        let unstamped = self.out.iter().any(|r| r.kind == 2 && r.tag0 == Some(invite_tag)) || self.store.conn().query_row(sql, [&invite_tag[..]], |r| r.get(0)).unwrap_or(true);
        (!unstamped).then_some(Resend { inviter: inv.account_id, kind: inv.kind, invite_tag, work: work as u8, setup })
    }
}

#[cfg(test)]
mod tests;

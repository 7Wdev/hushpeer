//! Cut-offs (§6.5): which messages of somebody who was muted or removed, or who may not write in
//! a read-only group, are shown.

use super::op::{AccountId, Body, DeviceId, Role, Who};
use super::rules::Judged;

/// The highest `seq` of each device concerned, as the author of an operation had seen it. It closes:
/// nothing above it is heard. In an `Unmute`, and in a `SetPolicy` that opens the group again, it
/// opens: only what is above it is heard again.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Cutoffs {
    pub salt: [u8; 8],
    /// `(cut_id, seq)`, ascending, no `cut_id` twice.
    pub counters: Vec<([u8; 8], u64)>,
}

impl Cutoffs {
    /// A device that isn't on the list has 0.
    fn of(&self, id: &[u8; 8]) -> u64 {
        self.counters.binary_search_by(|(c, _)| c.cmp(id)).map_or(0, |i| self.counters[i].1)
    }
}

/// What a device does with one message of a group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hearing {
    /// It's taken, also if it comes late.
    Heard,
    /// It's above a cut-off: not taken, and taken away again where it was shown.
    Cut,
    /// Its device isn't one that may write now, and no cut-off says where that began. It isn't
    /// taken; what was shown stays.
    Late,
}

impl Judged<'_> {
    /// Whether the message `seq` of a device is heard. `cut_id` is `DERIVE(GROUP_CUT, salt ‖
    /// account ‖ device, 8)` (layouts §4.2).
    pub fn hears(
        &self,
        account: &AccountId,
        device: &DeviceId,
        seq: u64,
        cut_id: impl Fn(&[u8; 8], &AccountId, &DeviceId) -> [u8; 8],
    ) -> Hearing {
        let Some(&x) = self.log.account_numbers.get(account) else { return Hearing::Late };
        let above = |c: &Cutoffs| seq > c.of(&cut_id(&c.salt, account, device));
        let sees = |a: usize, b: usize| self.log.sees(a, b);
        let role = self.state().people.get(account).map(|p| p.role);
        let revoked = self.log.revokes.get(&(x, *device)).is_some_and(|d| d.iter().any(|&d| self.stands[d]));
        if role == Some(Role::Owner) {
            return if revoked { Hearing::Late } else { Hearing::Heard };
        }
        let mut late = revoked;
        let about = self.remaining_about(x);
        let body = |o: usize| &self.log.nodes[o].op.body;
        let taken_back = |r: usize| about.iter().any(|&q| body(q).gives() && sees(q, r));

        // A Remove or Leave closes until somebody lets them in again. A Mute closes until it ends,
        // and what was written up to there stays unheard.
        let mut gone = false;
        for &r in &about {
            match body(r) {
                Body::Remove { cutoffs, .. } | Body::Leave { cutoffs } if !taken_back(r) => {
                    if above(cutoffs) {
                        return Hearing::Cut;
                    }
                    gone = true;
                }
                Body::Mute { cutoffs, .. } if above(cutoffs) => {
                    let ended = about.iter().any(|&u| {
                        sees(u, r)
                            && match body(u) {
                                Body::Unmute { cutoffs, .. } | Body::Remove { cutoffs, .. } | Body::Leave { cutoffs } => above(cutoffs),
                                _ => false,
                            }
                    });
                    if !ended {
                        return Hearing::Cut;
                    }
                }
                _ => {}
            }
        }

        // a read-only group, for all but the owner and the admins
        if role != Some(Role::Admin) {
            let none = Cutoffs::default();
            let policies: Vec<(usize, Who, &Cutoffs)> = self
                .policies()
                .filter_map(|o| match body(o) {
                    Body::Create { write, .. } => Some((o, *write, &none)),
                    Body::SetPolicy { write: Some(w), cutoffs, .. } => Some((o, *w, cutoffs)),
                    _ => None,
                })
                .collect();
            for &(r, who, cutoffs) in &policies {
                if who == Who::All || policies.iter().any(|&(u, w, c)| w == Who::All && sees(u, r) && above(c)) {
                    continue;
                }
                if self.role_seen_by(x, r).is_none_or(|p| p < Role::Admin) {
                    if above(cutoffs) {
                        return Hearing::Cut;
                    }
                    continue;
                }
                // It says nothing about somebody who was an admin then. What took the role from
                // them since does: the loss of the role, a Remove or a Leave.
                let promoted = |d: usize| about.iter().any(|&q| matches!(body(q), Body::Promote { .. }) && sees(q, d));
                let since: Vec<&Cutoffs> = about
                    .iter()
                    .filter(|&&d| !promoted(d))
                    .filter_map(|&d| match body(d) {
                        Body::Demote { cutoffs, .. } | Body::Remove { cutoffs, .. } | Body::Leave { cutoffs } => Some(cutoffs),
                        _ => None,
                    })
                    .collect();
                if since.iter().any(|c| above(c)) {
                    return Hearing::Cut;
                }
                late |= since.is_empty();
            }
        }
        if late || (role.is_none() && !gone) {
            Hearing::Late
        } else {
            Hearing::Heard
        }
    }
}

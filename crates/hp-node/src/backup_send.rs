//! M5a §6.1 (step 6e, A), the owner's side of the backup's way to the mailboxes: what still has
//! to go to each mailbox device, and when.
//!
//! **Over a live bound link only.** A post's pieces and a retag go as `Flow` frames on the link
//! that a session bound to a device of the mailbox, sealed for that device alone: no stamp, no
//! outbox row, no carrier, and nothing left behind when the mailbox is away. A link that goes down
//! takes with it what was not sent; the posting (`Mailboxes::route` names the link) hands the
//! post over again on the next one, until the mailbox confirms it.
//!
//! **A little at a time, below messages.** Pieces are sealed [`WINDOW`] at a time, the next ones
//! when the last have gone to the link (`LinkEvent::LowSent`), and their frames wait behind every
//! other frame of it (`ManagerHandle::send_low`). So a link that drops costs a few message keys,
//! not a whole post's, and a newer post does not wait behind an older one.
//!
//! **After the commit** that stores the session state they were sealed with, as a `SyncList`'s
//! frames; a commit that fails puts the window back.
//!
//! Nothing here logs.

use std::collections::{BTreeMap, VecDeque};

use hp_wire::session::ctype;
use hp_wire::sync::{MailboxBackup, MailboxBackupRetag};

type Dev = ([u8; 32], [u8; 16]);
/// A content object to send: its type and payload (`MailboxBackup` or `MailboxBackupRetag`).
pub(crate) type Object = (u8, Vec<u8>);

/// Objects sealed at once for one link (node-local): 4 pieces are 84 frames, about 84 KiB.
pub(crate) const WINDOW: usize = 4;

/// What one mailbox device is being sent. It stays when all of it has gone, so that the same
/// thing is not sent twice on one link.
struct Transfer {
    link: u64,
    /// The time of the post, which all its objects carry.
    sent_ms: u64,
    /// The week its pieces are to be under.
    week: Option<u32>,
    /// The first object, which tells a post, its week and a retag of it apart.
    head: Object,
    queue: VecDeque<Object>,
    /// Sealed, and not yet known to be committed.
    window: Vec<Object>,
    /// The link still has frames of the last window.
    busy: bool,
    /// All of it went, and the mailbox does not hold it: the same may go again.
    refused: bool,
}

/// The transfers of one loaded account.
#[derive(Default)]
pub(crate) struct Transfers {
    by_dev: BTreeMap<Dev, Transfer>,
    /// `Flow` frames sealed in this iteration, for the commit to release.
    pub frames: Vec<(u64, Vec<u8>)>,
}

impl Transfers {
    /// `objects` (a whole post or one retag, made at `sent_ms`) is to go to mailbox device `to` on
    /// `link`, in place of whatever still waits for it. Nothing if they went on this link already,
    /// unless the mailbox refused them since.
    pub fn start(&mut self, to: Dev, link: u64, sent_ms: u64, objects: &[Object]) {
        let Some(head) = objects.first() else { return };
        if self.by_dev.get(&to).is_some_and(|t| t.link == link && t.sent_ms == sent_ms && t.head == *head && !t.refused) {
            return;
        }
        // frames of an older post may still be on their way there
        let week = match head.0 {
            ctype::MAILBOX_BACKUP => MailboxBackup::decode(&head.1).ok().map(|p| p.week),
            _ => MailboxBackupRetag::decode(&head.1).ok().map(|r| r.to_week),
        };
        let busy = self.by_dev.get(&to).is_some_and(|t| t.link == link && t.busy);
        self.by_dev.insert(to, Transfer { link, sent_ms, week, head: head.clone(), queue: objects.iter().cloned().collect(), window: Vec::new(), busy, refused: false });
    }

    /// The next objects to seal, for a device whose link has room: at most [`WINDOW`].
    pub fn next(&mut self) -> Option<(Dev, u64, u64, Vec<Object>)> {
        let (to, t) = self.by_dev.iter_mut().find(|(_, t)| !t.busy && t.window.is_empty() && !t.queue.is_empty())?;
        t.window = t.queue.drain(..t.queue.len().min(WINDOW)).collect();
        t.busy = true;
        Some((*to, t.link, t.sent_ms, t.window.clone()))
    }

    /// Whether `to` is being sent something, or was on its present link.
    pub fn has(&self, to: &Dev) -> bool {
        self.by_dev.contains_key(to)
    }

    /// Mailbox device `to` said that it holds the post made at `post_ms` under `week`: something
    /// else than it was given is a refusal. An answer that comes before all of the present transfer
    /// has left is about an earlier one.
    pub fn answered(&mut self, to: &Dev, week: u32, post_ms: u64) {
        if let Some(t) = self.by_dev.get_mut(to) {
            let holds = t.sent_ms == post_ms && t.week.is_none_or(|w| w == week);
            t.refused |= !holds && t.queue.is_empty() && t.window.is_empty();
        }
    }

    /// Nothing can be sealed for `to` (no session): given up until it is handed over again.
    /// Whether that leaves no transfer to any device of its account.
    pub fn give_up(&mut self, to: &Dev) -> bool {
        self.by_dev.remove(to);
        !self.by_dev.keys().any(|d| d.0 == to.0)
    }

    /// The commit of this iteration's frames: they leave, or their objects wait again.
    pub fn committed(&mut self, ok: bool) -> Vec<(u64, Vec<u8>)> {
        let frames = std::mem::take(&mut self.frames);
        if !ok {
            // none of them reaches its link, also those of a transfer that another replaced
            for t in self.by_dev.values_mut().filter(|t| frames.iter().any(|(l, _)| *l == t.link)) {
                t.busy = false;
            }
        }
        for t in self.by_dev.values_mut().filter(|t| !t.window.is_empty()) {
            if ok {
                t.window.clear();
            } else {
                for o in t.window.drain(..).rev() {
                    t.queue.push_front(o);
                }
            }
        }
        if ok { frames } else { Vec::new() }
    }

    /// The frames on `link` have gone. `true` if more may be sealed now.
    pub fn low_sent(&mut self, link: u64) -> bool {
        let mut more = false;
        for t in self.by_dev.values_mut().filter(|t| t.link == link && t.window.is_empty()) {
            t.busy = false;
            more |= !t.queue.is_empty();
        }
        more
    }

    /// `link` went down, and with it what was to go on it.
    pub fn link_down(&mut self, link: u64) {
        self.by_dev.retain(|_, t| t.link != link);
        self.frames.retain(|(l, _)| *l != link);
    }

    /// How many objects still wait for `to`.
    #[cfg(test)]
    pub fn waiting(&self, to: &Dev) -> usize {
        self.by_dev.get(to).map_or(0, |t| t.queue.len() + t.window.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const M: Dev = ([1; 32], [2; 16]);

    fn post(b: u8, n: u8) -> Vec<Object> {
        (0..n).map(|i| (b, vec![i])).collect()
    }

    /// The frames of a post that a newer one replaced in the same iteration never left when the
    /// commit fails: the newer one does not wait for them.
    #[test]
    fn a_failed_commit_leaves_nobody_waiting_for_frames_that_never_left() {
        let mut t = Transfers::default();
        t.start(M, 7, 10, &post(1, 9));
        assert_eq!(t.next().map(|x| (x.1, x.2, x.3)), Some((7, 10, post(1, 9)[..WINDOW].to_vec())));
        t.frames.push((7, vec![0]));
        t.start(M, 7, 11, &post(2, 2));
        assert!(t.next().is_none(), "the older window has the link");
        assert!(t.committed(false).is_empty());
        assert_eq!(t.next().map(|x| (x.2, x.3)), Some((11, post(2, 2))));
        // the same objects again in their order after a failed commit
        t.frames.push((7, vec![0]));
        assert!(t.committed(false).is_empty());
        assert_eq!(t.next().map(|x| x.3), Some(post(2, 2)));
        t.frames.push((7, vec![0]));
        assert_eq!(t.committed(true).len(), 1);
        assert!(!t.low_sent(7), "all of it has gone");
        assert!(t.next().is_none());
    }

    /// Two mailboxes, two links: one that goes down or has no session leaves the other alone.
    #[test]
    fn each_mailbox_has_its_own_transfer() {
        let n: Dev = ([3; 32], [4; 16]);
        let mut t = Transfers::default();
        t.start(M, 7, 10, &post(1, 9));
        t.start(n, 8, 10, &post(1, 9));
        assert_eq!([t.next().unwrap().0, t.next().unwrap().0], [M, n]);
        t.frames.extend([(7, vec![7]), (8, vec![8])]);
        t.link_down(7);
        assert_eq!(t.committed(true), vec![(8, vec![8])]);
        assert_eq!((t.waiting(&M), t.waiting(&n)), (0, 9 - WINDOW));
        assert!(!t.low_sent(7) && t.low_sent(8));
        t.give_up(&n);
        assert!(t.next().is_none() && !t.has(&n));
    }

    /// The same post goes twice on one link only after a refusal of the whole of it.
    #[test]
    fn a_post_goes_again_on_its_link_after_a_refusal_only() {
        let mut t = Transfers::default();
        let p = post(1, WINDOW as u8 + 1);
        t.start(M, 7, 10, &p);
        t.answered(&M, 0, 0);
        assert!(t.next().is_some());
        t.answered(&M, 0, 0);
        t.committed(true);
        t.answered(&M, 0, 0);
        t.start(M, 7, 10, &p);
        assert_eq!(t.waiting(&M), 1, "refusals of something else: it goes on");
        t.low_sent(7);
        assert!(t.next().is_some());
        t.committed(true);
        t.low_sent(7);
        t.start(M, 7, 10, &p);
        assert_eq!(t.waiting(&M), 0);
        t.answered(&M, 5, 10);
        t.start(M, 7, 10, &p);
        assert_eq!(t.waiting(&M), 0, "it holds it");
        t.answered(&M, 0, 0);
        t.start(M, 7, 10, &p);
        assert_eq!(t.waiting(&M), p.len());
    }

    /// A retag's answer must name the week it moves to: the set under the old one is a refusal.
    #[test]
    fn a_retag_goes_again_when_the_set_stayed_where_it_was() {
        let mut t = Transfers::default();
        let retag = MailboxBackupRetag { from_week: 5, to_week: 6, piece_tags: vec![[1; 8]] };
        let p = vec![(ctype::MAILBOX_BACKUP_RETAG, retag.encode().unwrap())];
        for (week, again) in [(6, 0), (5, 1)] {
            t.start(M, 7, 10, &p);
            t.next();
            t.committed(true);
            t.low_sent(7);
            t.answered(&M, week, 10);
            t.start(M, 7, 10, &p);
            assert_eq!(t.waiting(&M), again);
            t.link_down(7);
        }
    }
}

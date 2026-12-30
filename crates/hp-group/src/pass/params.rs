//! The numbers of spec §1.5 and §10. *All provisional* until `hp-sim` with anchors (piece S of
//! §12) has measured them. They stand here and not in `hp-wire`'s `consts.rs`, which piece 1 of
//! §12 has in hand; none is a constant of HLD §17, and they move there when the pieces are joined.

/// How long a helper has to take an arc that came by way of relays, before it goes to another one
/// (`GROUP_HAND_WAIT`), from when the copy left.
pub const GROUP_HAND_WAIT_MS: u64 = 4_500;
/// The same over a direct link, until "took" (`GROUP_SHARE_WAIT`).
pub const GROUP_SHARE_WAIT_MS: u64 = 1_000;
/// And until "served" (`GROUP_SERVED_WAIT`), both from when the arc was given.
pub const GROUP_SERVED_WAIT_MS: u64 = 15_000;
/// An arc is shared over links if its stamps would take longer than this.
pub const GROUP_SHARE_OVER_MS: u64 = 300;
/// How many arcs one is cut into for relays (`GROUP_PARTS`): for a device that makes a stamp in
/// less than `GROUP_PARTS_FAST_MS`, and for the others.
pub const GROUP_PARTS_FAST: usize = 24;
pub const GROUP_PARTS_SLOW: usize = 8;
pub const GROUP_PARTS_FAST_MS: u64 = 100;
/// An arc is good for this long after the message's `sent_ms` (rule 5).
pub const GROUP_ARC_LIFE_MS: u64 = 300_000;
/// A device is believed to be on for this long after its last ack.
pub const GROUP_ON_FOR_MS: u64 = 3_600_000;
/// `GROUP_RATE` (§3.3): so many messages of one device others pass on, in 10 min and in a day.
pub const GROUP_RATE: usize = 60;
pub const GROUP_RATE_MS: u64 = 600_000;
pub const GROUP_RATE_DAY: usize = 1_000;
pub const GROUP_RATE_DAY_MS: u64 = 86_400_000;
/// `GROUP_BLIND` (layouts §2.2): so many arcs of envelopes that don't open, for each group.
pub const GROUP_BLIND: usize = 10;
pub const GROUP_BLIND_MS: u64 = 600_000;

/// But no arc for relays has more devices in it than this: a helper that has a session with
/// few of them serves them by itself. Over a link such a helper takes no more either.
pub const GROUP_ARC_DEVICES: usize = 24;
/// Somebody who has a session with fewer than 1 in so many of the others asks nobody to serve an arc.
pub const GROUP_ASK_SHARE: usize = 8;
/// So many copies a device makes of one message that isn't its own, arcs included. *Nobody signs an
/// arc*, so without this one member could have everybody send anybody's message to all.
pub const GROUP_HELP_COPIES: usize = 96;
/// And so many stamps for others in a minute, for each group, and `GROUP_HELP_MORE` for each message
/// whose arc it has taken in that minute. Beyond it no arc is taken, and what is taken already waits.
pub const GROUP_HELP_RATE: usize = 96;
pub const GROUP_HELP_MORE: usize = 8;
pub const GROUP_HELP_RATE_MS: u64 = 60_000;
/// What is over is looked for so often, and only while something goes on.
pub const TIDY_MS: u64 = 60_000;

/// `GROUP_PARTS` for a device that takes `stamp_ms` for a stamp.
pub fn parts(stamp_ms: u64) -> usize {
    if stamp_ms < GROUP_PARTS_FAST_MS { GROUP_PARTS_FAST } else { GROUP_PARTS_SLOW }
}

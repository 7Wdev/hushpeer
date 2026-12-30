//! The log of a group (docs/spec/M5b-groups.md §6): which operations count, who owns the group,
//! who is in it, and which messages a mute or a removal cuts off.
//!
//! - [`Log`] holds the operations, parents first, and those that still wait for a parent.
//! - [`Log::judge`] applies §6.3 to all of them and gives a [`Judged`]: the reigns, the verdict on
//!   each operation, and the [`State`]. It is a function of the set of operations, of which
//!   `Accept` came first in each reign, of the order in which the `Devices` came, and of what
//!   sessions and manifests say of the keys ([`Keys`]). Where nobody lies about keys, the last two
//!   change nothing.
//! - [`Judged::hears`] applies the cut-offs of §6.5 to one message.
//!
//! Built from the tenth draft, the fifth of the layouts, §4.3 (whose key an operation needs), and the
//! four sentences of 8221547670 on issue #1; the third of them (rule 5(b)) in another form.
//!
//! **Not here:** hashes and signatures (the caller drops an operation whose hash or signature isn't
//! right), the tags of the layouts' §4.4, and `RotateSecret`, which §6.3 doesn't judge.

mod cut;
mod graph;
mod keys;
mod mask;
mod op;
mod rules;

pub use cut::{Cutoffs, Hearing};
pub use graph::{Inserted, Log, Refused, WAITING_BYTES_MAX, WAITING_MAX};
pub use keys::Keys;
pub use op::{AccountId, Added, Body, DeviceId, DeviceKeys, KeyHash, Op, OpHash, Role, Who};
pub use rules::{Judged, Level, Person, Reason, State, Verdict};

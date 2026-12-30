//! The log of a group (docs/spec/M5b-groups.md §6): which operations count, who owns the group,
//! who is in it, and which messages a mute or a removal cuts off.
//!
//! - [`Log`] holds the operations, parents first, and those that still wait for a parent.
//! - [`Log::judge`] applies §6.3 to all of them and gives a [`Judged`]: the reigns, the verdict on
//!   each operation, and the [`State`]. It is a function of the set of operations, of which
//!   `Accept` came first in each reign, and of the keys that are known; the order in which
//!   everything else came makes no difference.
//! - [`Judged::hears`] applies the cut-offs of §6.5 to one message.
//!
//! Built from the eighth draft, but for its key rule: what it adds to §6.3 for keys (rule 5(f), and
//! the keys in rules 1, 5(a), 5(b) and 6(c)) isn't here yet. Until the reference has tried it, the caller
//! says for each operation whether its key is known, and at which level.
//!
//! **Not here:** signatures (the caller drops an operation whose signature doesn't hold), whose key
//! signed an operation (the caller's [`Keys`]), the tags of the layouts' §4.4, and `RotateSecret`,
//! which §6.3 doesn't judge.

mod cut;
mod graph;
mod mask;
mod op;
mod rules;

pub use cut::{Cutoffs, Hearing};
pub use graph::{Inserted, Log, Refused, WAITING_BYTES_MAX, WAITING_MAX};
pub use op::{AccountId, Body, DeviceId, Op, OpHash, Role, Who};
pub use rules::{AllKnown, Judged, Keys, Level, Person, Reason, State, Verdict};

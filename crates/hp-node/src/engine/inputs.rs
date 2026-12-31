//! What waits for the engine, and what one round takes of it (M3 §5.2).
//!
//! Each round empties the channel into this queue. On a slow device it is long: during a restore's pull the
//! engine is busy without a break, a round takes 0.9 s at the slow end of the 2018 phones, and some 200 inputs
//! are left behind it, nearly all of them frames. A message of the user's stood in it twice, first as a
//! command and then as a bundle that has its stamp, for 2 to 3 of the 3 to 4 s that it took. So:
//!
//! - **What the user waits for goes ahead:** the app's commands ([`passes`]) and what comes back from minting,
//!   in the order they came. A round that has any takes them alone, so its commit is short.
//! - **Never two such rounds one after another while others wait.** The next one takes others too, with what
//!   goes ahead at its head.
//! - **A command that ends or takes away something passes nothing,** and no later command passes it. What came
//!   before it is taken in before it: a message of a contact that is about to be blocked, an acknowledgement
//!   before the node stops.

use std::collections::VecDeque;

use super::*;

/// How many inputs one round takes at most.
const ROUND_MAX: usize = 256;

#[derive(Default)]
pub(super) struct Inputs {
    ahead: VecDeque<EngineInput>,
    rest: VecDeque<EngineInput>,
    /// A tick waits. One is enough, however many came (a timer sends one every 250 ms, whether the last one
    /// was done or not), and it comes last in its round: what has come counts before a tick looks what didn't.
    tick: bool,
    /// How many commands are in `rest`: while there is one, no later command passes it.
    commands: usize,
    /// The last round took only what goes ahead, though others waited.
    passed: bool,
}

/// Whether the user waits for `c`, and nothing is lost if it is done before what came earlier. Whatever isn't
/// named here waits for its turn: so do all that stop, leave, revoke, block, restore or link something.
fn passes(c: &Command) -> bool {
    use Command as C;
    matches!(
        c,
        C::SendText { .. } | C::React { .. } | C::Edit { .. } | C::Delete { .. } | C::Forward { .. } | C::MarkRead { .. } | C::SetTyping { .. } | C::SetDisappearing { .. } | C::OpenInvite { .. } | C::CreateInvite { .. } | C::AnswerRequest { .. } | C::ListConversations | C::LoadMessages { .. } | C::FetchPreview { .. } | C::ShowSafetyCode { .. } | C::SetVerified { .. } | C::SetNickname { .. }
    )
}

impl Inputs {
    pub(super) fn put(&mut self, i: EngineInput) {
        match i {
            EngineInput::Tick => self.tick = true,
            EngineInput::Built(_) | EngineInput::Stamped(..) | EngineInput::RequestBuilt(..) | EngineInput::FirstRequestBuilt(..) => self.ahead.push_back(i),
            EngineInput::Command(_, ref c) if self.commands == 0 && passes(c) => self.ahead.push_back(i),
            _ => {
                self.commands += usize::from(matches!(i, EngineInput::Command(..)));
                self.rest.push_back(i);
            }
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.ahead.is_empty() && self.rest.is_empty() && !self.tick
    }

    /// What the next round takes.
    pub(super) fn take(&mut self) -> Vec<EngineInput> {
        let others = !self.rest.is_empty() || self.tick;
        let mut batch: Vec<EngineInput> = self.ahead.drain(..self.ahead.len().min(ROUND_MAX)).collect();
        let alone = !batch.is_empty() && others && !self.passed;
        self.passed = alone;
        if alone {
            return batch;
        }
        let n = self.rest.len().min(ROUND_MAX.saturating_sub(batch.len()).max(1));
        for i in self.rest.drain(..n) {
            self.commands -= usize::from(matches!(i, EngineInput::Command(..)));
            batch.push(i);
        }
        if std::mem::take(&mut self.tick) {
            batch.push(EngineInput::Tick);
        }
        batch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ConvId;

    fn text(n: u64) -> EngineInput {
        EngineInput::Command(n, Command::SendText { conv: ConvId([0; 16]), text: String::new(), reply_to: None, preview: None })
    }
    fn block(n: u64) -> EngineInput {
        EngineInput::Command(n, Command::Block { conv: ConvId([0; 16]) })
    }
    /// A frame or an event, cheap or not.
    fn other(n: u64) -> EngineInput {
        EngineInput::Link(LinkEvent::Down { id: n, reason: None })
    }
    fn stamped(n: i64) -> EngineInput {
        EngineInput::Stamped(n, [0; 16], [0; 8])
    }
    fn names(v: &[EngineInput]) -> Vec<String> {
        v.iter()
            .map(|i| match i {
                EngineInput::Command(n, Command::SendText { .. }) => format!("text {n}"),
                EngineInput::Command(n, Command::Block { .. }) => format!("block {n}"),
                EngineInput::Command(n, _) => format!("command {n}"),
                EngineInput::Stamped(n, ..) => format!("stamped {n}"),
                EngineInput::Link(LinkEvent::Down { id, .. }) => format!("other {id}"),
                EngineInput::Tick => "tick".into(),
                _ => "?".into(),
            })
            .collect()
    }
    fn waiting(v: impl IntoIterator<Item = EngineInput>) -> Inputs {
        let mut q = Inputs::default();
        v.into_iter().for_each(|i| q.put(i));
        q
    }

    /// The command and what is minted go in a round of their own, in the order in which they came, and the
    /// next round takes others, whatever has come meanwhile.
    #[test]
    fn what_the_user_waits_for_goes_ahead_and_every_second_round_takes_others() {
        let mut q = waiting((0..5_000).map(other).chain([text(1), EngineInput::Tick, stamped(2), text(3)]));
        assert_eq!(names(&q.take()), ["text 1", "stamped 2", "text 3"]);
        q.put(stamped(4));
        let next = names(&q.take());
        assert_eq!((next.len(), &next[0][..], &next[1][..], &next[256][..]), (257, "stamped 4", "other 0", "tick"));
        q.put(text(5));
        assert_eq!(names(&q.take()), ["text 5"]);
        assert_eq!(names(&q.take())[0], "other 255");
        assert!(!q.is_empty());
    }

    /// While nothing else waits, there is no second round to give way to.
    #[test]
    fn alone_in_the_queue_nothing_gives_way() {
        let mut q = waiting([text(1)]);
        assert_eq!(names(&q.take()), ["text 1"]);
        assert!(q.is_empty());
        q.put(text(2));
        q.put(other(1));
        assert_eq!(names(&q.take()), ["text 2"], "the last round kept nobody waiting");
        assert_eq!(names(&q.take()), ["other 1"]);
        assert!(q.is_empty() && q.take().is_empty());
    }

    /// A command that takes something away waits for all that came before it, and later commands wait for it.
    #[test]
    fn no_command_passes_one_that_takes_something_away() {
        let mut q = waiting([other(1), text(1), block(2), text(3), stamped(4), other(5)]);
        assert_eq!(names(&q.take()), ["text 1", "stamped 4"]);
        assert_eq!(names(&q.take()), ["other 1", "block 2", "text 3", "other 5"]);
        q.put(other(6));
        q.put(text(7));
        assert_eq!(names(&q.take()), ["text 7"], "nothing holds it any more");
        for c in [Command::Shutdown, Command::EraseNow { auth: crate::api::Secret::new("x".into()) }, Command::Foreground(false)] {
            let mut q = waiting([other(1), EngineInput::Command(9, c), text(1)]);
            assert_eq!(names(&q.take()), ["other 1", "command 9", "text 1"]);
        }
    }

    /// Of the ticks that lie in the queue a round takes one, after everything else, and leaves none.
    #[test]
    fn a_round_has_one_tick_and_it_comes_last() {
        let mut q = waiting([EngineInput::Tick, other(1), EngineInput::Tick, other(2), EngineInput::Tick]);
        assert_eq!(names(&q.take()), ["other 1", "other 2", "tick"]);
        assert!(q.is_empty());
        q.put(other(3));
        assert_eq!(names(&q.take()), ["other 3"], "none is made up");
    }
}

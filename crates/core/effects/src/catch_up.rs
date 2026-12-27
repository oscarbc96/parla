//! The bookkeeping around a catch-up: where each conversation's next one
//! starts, what a finished job feeds the reducer, and which starts a plan
//! used up. The planning and the paging themselves are `domain::sync`'s;
//! a host runs the jobs on its own executor.

use std::collections::HashMap;

use domain::sync::{CatchUp, CatchUpResult};
use domain::{ConversationCounts, ConversationId, Input, MessageTs, ProviderError};

/// Min-merges `from` into `into`: the older start wins.
pub fn merge_min(
    into: &mut HashMap<ConversationId, MessageTs>,
    from: &HashMap<ConversationId, MessageTs>,
) {
    for (c, ts) in from {
        match into.entry(c.clone()) {
            std::collections::hash_map::Entry::Occupied(mut e) => {
                if ts < e.get() {
                    e.insert(ts.clone());
                }
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(ts.clone());
            }
        }
    }
}

/// Forgets the start of every member conversation `counts` knows the latest
/// of: a plan was made for it, from here a failed job is `failed_catch_up`'s.
/// Without a `latest` nothing was planned and the start stays.
pub fn take_planned(
    starts: &mut HashMap<ConversationId, MessageTs>,
    counts: &[ConversationCounts],
    member_of: impl Fn(&ConversationId) -> bool,
) {
    for c in counts
        .iter()
        .filter(|c| c.latest.is_some() && member_of(&c.conversation))
    {
        starts.remove(&c.conversation);
    }
}

/// What a finished job feeds the reducer. `out` is `None` when the job did
/// not run to an answer (its task was dropped): a failure like any other.
/// `current` is false when the connection came back while it ran.
pub fn settled(
    job: &CatchUp,
    out: Option<Result<CatchUpResult, ProviderError>>,
    current: bool,
) -> Input {
    match out {
        Some(Ok(r)) if current => Input::CaughtUp(r),
        Some(Ok(r)) => Input::OutdatedCaughtUp(r),
        _ => Input::CatchUpFailed {
            conversation: job.conversation.clone(),
            after: job.after.clone(),
        },
    }
}

/// What a host remembers beside a queued job. When a push meets a job
/// already pending for its conversation the two become one, and their tags
/// merge (`newer` is the tag of the push).
pub trait Tag {
    fn merge(self, newer: Self) -> Self;
}

impl Tag for () {
    fn merge(self, _newer: Self) {}
}

/// The catch-up jobs a session still has to run, for one runner. At most one
/// job is pending (not yet started) per conversation: a push for a
/// conversation already pending keeps the older `after`. A job the runner has
/// taken is no longer here, so a later push queues again (messages posted
/// since its first page are not missed). FIFO otherwise; bounded by the
/// number of conversations.
///
/// The host starts a runner only when [`start`](Self::start) says so and the
/// runner [`pop`](Self::pop)s until the queue is empty, which also clears the
/// running flag in the same step, so there is never more than one runner and
/// never a pending job without one.
#[derive(Debug)]
pub struct CatchUpQueue<T = ()> {
    pending: std::collections::VecDeque<(CatchUp, T)>,
    running: bool,
}

impl<T> Default for CatchUpQueue<T> {
    fn default() -> Self {
        Self {
            pending: std::collections::VecDeque::new(),
            running: false,
        }
    }
}

impl<T: Tag> CatchUpQueue<T> {
    /// Queues `job`, or merges it into the pending job of its conversation.
    pub fn push(&mut self, job: CatchUp, tag: T) {
        if let Some(i) = self
            .pending
            .iter()
            .position(|(p, _)| p.conversation == job.conversation)
        {
            let (mut old, old_tag) = self.pending.remove(i).expect("position is in range");
            if job.after < old.after {
                old.after = job.after;
            }
            self.pending.insert(i, (old, old_tag.merge(tag)));
        } else {
            self.pending.push_back((job, tag));
        }
    }

    /// True once when a runner must be spawned: nothing is running and a job
    /// is pending. Marks the runner as running.
    #[must_use]
    pub fn start(&mut self) -> bool {
        if self.running || self.pending.is_empty() {
            return false;
        }
        self.running = true;
        true
    }

    /// The runner's next job. `None` means the queue is empty and the runner
    /// must end: the running flag is cleared here.
    pub fn pop(&mut self) -> Option<(CatchUp, T)> {
        let next = self.pending.pop_front();
        if next.is_none() {
            self.running = false;
        }
        next
    }

    /// Drops every pending job and the running flag (the session closed).
    pub fn clear(&mut self) {
        self.pending.clear();
        self.running = false;
    }

    /// How many jobs wait.
    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// A runner is active.
    pub fn is_running(&self) -> bool {
        self.running
    }
}

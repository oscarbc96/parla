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
pub fn settled(job: &CatchUp, out: Option<Result<CatchUpResult, ProviderError>>) -> Input {
    match out {
        Some(Ok(r)) => Input::CaughtUp(r),
        _ => Input::CatchUpFailed {
            conversation: job.conversation.clone(),
            after: job.after.clone(),
        },
    }
}

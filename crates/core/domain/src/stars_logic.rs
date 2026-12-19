//! Starred conversations: Parla's own set, persisted for an offline start, and
//! the provider's set when it keeps one (`Capabilities::conversation_stars`),
//! which is read at start-up and after a reconnect and pushed live.

use std::collections::HashSet;

use crate::calls::{Load, Loaded};
use crate::ids::ConversationId;
use crate::model::PersistOp;
use crate::reduce::{Changed, Effect};
use crate::state::WorkspaceState;

fn put(fx: &mut Vec<Effect>, conversation: ConversationId, starred: bool) {
    fx.push(Effect::Persist(PersistOp::LocalStarredPut {
        conversation,
        starred,
    }));
}

/// Asks the provider for its starred set, when it keeps one.
pub(crate) fn request(state: &WorkspaceState, fx: &mut Vec<Effect>) {
    if state.caps.conversation_stars {
        fx.push(Effect::Load(Load::Starred));
    }
}

/// `Loaded(Starred)`: the provider's set is the truth, except for ids written
/// this session (a snapshot may predate the write). The store mirrors the
/// changes; the provider is never called from here.
pub(crate) fn handle_loaded(
    state: &mut WorkspaceState,
    r: &Result<Loaded, (Load, crate::model::ProviderError)>,
    fx: &mut Vec<Effect>,
) {
    let Ok(Loaded::Starred(list)) = r else {
        return;
    };
    let mut next: HashSet<ConversationId> = list.iter().cloned().collect();
    for c in &state.starred_touched {
        if state.starred.contains(c) {
            next.insert(c.clone());
        } else {
            next.remove(c);
        }
    }
    state.starred_remote_loaded = true;
    if state.starred == next {
        return;
    }
    for c in state.starred.difference(&next) {
        put(fx, c.clone(), false);
    }
    for c in next.difference(&state.starred) {
        put(fx, c.clone(), true);
    }
    state.starred = next;
    fx.push(Effect::Changed(Changed::Conversations));
}

/// `Input::StarredLoaded`: the stored set. Before the provider's set it fills
/// memory (what the user changed since wins); after it, memory stands and the
/// store is corrected to match.
pub(crate) fn stored_loaded(
    state: &mut WorkspaceState,
    mut all: HashSet<ConversationId>,
    fx: &mut Vec<Effect>,
) {
    if state.starred_remote_loaded {
        for c in all.difference(&state.starred) {
            put(fx, c.clone(), false);
        }
        for c in state.starred.difference(&all) {
            put(fx, c.clone(), true);
        }
        return;
    }
    for c in &state.starred_touched {
        if state.starred.contains(c) {
            all.insert(c.clone());
        } else {
            all.remove(c);
        }
    }
    if state.starred != all {
        state.starred = all;
        fx.push(Effect::Changed(Changed::Conversations));
    }
}

/// `ProviderEvent::StarredChanged`: the provider's own state, so no call goes
/// back; an echo of a local change finds the set already so and does nothing.
pub(crate) fn event(
    state: &mut WorkspaceState,
    conversation: ConversationId,
    starred: bool,
    fx: &mut Vec<Effect>,
) {
    state.starred_touched.insert(conversation.clone());
    let changed = if starred {
        state.starred.insert(conversation.clone())
    } else {
        state.starred.remove(&conversation)
    };
    if changed {
        fx.push(Effect::Changed(Changed::Conversations));
        put(fx, conversation, starred);
    }
}

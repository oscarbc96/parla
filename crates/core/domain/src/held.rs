//! Which message windows a shown workspace keeps: the conversations opened
//! most recently and the ones popped out or in a split pane. Every other window is let go when a
//! conversation opens; opening it again fetches its newest page, as after
//! lean mode. Without this each visited conversation held its messages for
//! the life of the session (PAR-137).

use crate::ids::ConversationId;
use crate::state::WorkspaceState;

/// The most recently opened conversations whose windows are kept.
pub const MAX_HELD_WINDOWS: usize = 20;

/// `c` was opened: it becomes the newest recent one, and windows of
/// conversations neither recent nor held by a window or pane are dropped.
pub(crate) fn opened(state: &mut WorkspaceState, c: &ConversationId) {
    state.recent.retain(|r| r != c);
    state.recent.push_back(c.clone());
    while state.recent.len() > MAX_HELD_WINDOWS {
        state.recent.pop_front();
    }
    trim(state);
}

fn trim(state: &mut WorkspaceState) {
    if state.windows.len() <= MAX_HELD_WINDOWS {
        return;
    }
    let WorkspaceState {
        windows,
        recent,
        unfocused,
        pane_markers,
        opened,
        loading_older,
        history_pending,
        ..
    } = state;
    windows.retain(|c, _| {
        recent.contains(c)
            || unfocused.contains(c)
            || pane_markers.contains_key(c)
            || opened.as_ref() == Some(c)
            || loading_older.contains(c)
            || history_pending.contains(c)
    });
}

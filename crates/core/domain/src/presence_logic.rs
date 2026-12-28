//! Other people's presence (only those on screen are watched) and opening a
//! direct message with someone we have none with.

use std::collections::BTreeSet;

use crate::calls::{CallOutput, ProviderCall};
use crate::ids::{ConversationId, UserId};
use crate::model::{ConversationKind, PersistOp, ProviderError};
use crate::reduce::{Changed, Effect};
use crate::state::WorkspaceState;

/// How long a change of who is on screen settles before the provider is told
/// (scrolling or opening a profile in quick succession is one batch). Shared by
/// every client that debounces the watch.
pub const PRESENCE_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

/// The people to watch for the conversations `ids` on screen: the peer of each
/// direct message among them, never the signed-in user. Pure: the host (desktop,
/// web, phone) names what is on screen and the core decides who that means.
pub fn direct_peers<'a>(
    state: &WorkspaceState,
    ids: impl IntoIterator<Item = &'a ConversationId>,
) -> BTreeSet<UserId> {
    ids.into_iter()
        .filter_map(|id| state.conversations.get(id))
        .filter(|c| c.kind == ConversationKind::Direct)
        .filter_map(|c| c.peer.clone())
        .filter(|u| state.self_user.as_ref() != Some(u))
        .collect()
}

/// The people on screen changed: remember the set, drop what is no longer
/// watched (the map stays bounded by what is on screen) and tell the provider
/// once. Without `caps.presence_watch` nothing is kept or sent.
pub(crate) fn watch(state: &mut WorkspaceState, users: Vec<UserId>, fx: &mut Vec<Effect>) {
    if !state.caps.presence_watch {
        return;
    }
    let set: BTreeSet<UserId> = users.into_iter().collect();
    if set == state.presence_watch {
        return;
    }
    let before = state.presence.len();
    state.presence.retain(|u, _| set.contains(u));
    state.presence_watch = set;
    fx.push(Effect::Call(ProviderCall::WatchPresence(
        state.presence_watch.iter().cloned().collect(),
    )));
    if state.presence.len() != before {
        fx.push(Effect::Changed(Changed::Presence));
    }
}

/// A `Presence` event: kept for watched people only; a change signals the UI.
pub(crate) fn event(state: &mut WorkspaceState, user: UserId, active: bool, fx: &mut Vec<Effect>) {
    if !state.presence_watch.contains(&user) {
        return;
    }
    if state.presence.insert(user, active) != Some(active) {
        fx.push(Effect::Changed(Changed::Presence));
    }
}

/// `Input::OpenDirect`: ask the provider unless the direct message is known
/// and shown (the host then just navigates to it). A known but closed one is
/// shown again at once and the provider is asked too, so it reopens there.
pub(crate) fn open_direct(state: &mut WorkspaceState, user: UserId, fx: &mut Vec<Effect>) {
    let held = state
        .conversations
        .values_mut()
        .find(|c| c.kind == ConversationKind::Direct && c.peer.as_ref() == Some(&user));
    let ask = match held {
        None => true,
        Some(c) if !c.is_open => {
            c.is_open = true;
            fx.push(Effect::Persist(PersistOp::Conversations(vec![c.clone()])));
            fx.push(Effect::Changed(Changed::Conversations));
            true
        }
        Some(_) => false,
    };
    if ask && state.caps.open_direct {
        if state.open_direct_failed.as_ref() == Some(&user) {
            state.open_direct_failed = None;
            fx.push(Effect::Changed(Changed::Profile(user.clone())));
        }
        fx.push(Effect::Call(ProviderCall::OpenDirect(user)));
    }
}

/// `Input::OpenGroup`: the other people sorted, deduplicated and without the
/// signed-in user; one person is a direct message. A held group with exactly
/// these people is shown again (the host navigates to
/// [`WorkspaceState::group_direct_with`]); it needs no call while open, and a
/// closed one is also reopened at the provider.
pub(crate) fn open_group(state: &mut WorkspaceState, users: Vec<UserId>, fx: &mut Vec<Effect>) {
    let mut users: Vec<UserId> = users
        .into_iter()
        .filter(|u| state.self_user.as_ref() != Some(u))
        .collect();
    users.sort();
    users.dedup();
    match users.len() {
        0 => {}
        1 => open_direct(state, users.remove(0), fx),
        _ => {
            if let Some(id) = state.group_direct_with(&users).map(|c| c.id.clone()) {
                if let Some(c) = state.conversations.get_mut(&id)
                    && !c.is_open
                {
                    c.is_open = true;
                    fx.push(Effect::Persist(PersistOp::Conversations(vec![c.clone()])));
                    fx.push(Effect::Changed(Changed::Conversations));
                    // Shown again here; the provider reopens it there too.
                    if state.caps.group_direct {
                        fx.push(Effect::Call(ProviderCall::OpenGroup(users)));
                    }
                }
            } else if state.caps.group_direct {
                fx.push(Effect::Call(ProviderCall::OpenGroup(users)));
            }
        }
    }
}

/// `Input::CloseConversation`: a direct or group conversation is hidden at
/// once and the provider told; a failure shows it again (`call_finished`).
pub(crate) fn close_conversation(
    state: &mut WorkspaceState,
    id: ConversationId,
    fx: &mut Vec<Effect>,
) {
    if !state.caps.close_direct {
        return;
    }
    let Some(c) = state.conversations.get_mut(&id) else {
        return;
    };
    if !matches!(c.kind, ConversationKind::Direct | ConversationKind::Group) {
        return;
    }
    if c.is_open {
        c.is_open = false;
        fx.push(Effect::Persist(PersistOp::Conversations(vec![c.clone()])));
        fx.push(Effect::Changed(Changed::Conversations));
    }
    crate::unread::hold_open(state, &id, false);
    fx.push(Effect::Call(ProviderCall::CloseConversation(id)));
}

/// The answer of `OpenDirect` and `OpenGroup`: the conversation joins the list (shown, as the
/// person just asked for it, and theirs: they are in a direct message they
/// opened, whatever the answer says). A failed `OpenDirect` for the open
/// profile is flagged on it; any other failure changes nothing here.
pub(crate) fn call_finished(
    state: &mut WorkspaceState,
    call: &ProviderCall,
    result: &Result<CallOutput, ProviderError>,
    fx: &mut Vec<Effect>,
) {
    if let (ProviderCall::CloseConversation(id), Err(_)) = (call, result) {
        // The provider kept it open: show it again.
        if let Some(c) = state.conversations.get_mut(id)
            && !c.is_open
        {
            c.is_open = true;
            fx.push(Effect::Persist(PersistOp::Conversations(vec![c.clone()])));
            fx.push(Effect::Changed(Changed::Conversations));
        }
        return;
    }
    // A direct message opened from the profile on show that failed: the
    // profile says so, as nothing else changes.
    if let (ProviderCall::OpenDirect(u), Err(_)) = (call, result) {
        if state.open_profile.as_ref() == Some(u) {
            state.open_direct_failed = Some(u.clone());
            fx.push(Effect::Changed(Changed::Profile(u.clone())));
        }
        return;
    }
    let (ProviderCall::OpenDirect(_) | ProviderCall::OpenGroup(_), Ok(CallOutput::Conversation(c))) =
        (call, result)
    else {
        return;
    };
    let c = match state.conversations.get_mut(&c.id) {
        // Held: keep its read state, counts and mute; only show it and fill
        // what the held copy lacks.
        Some(held) => {
            held.is_open = true;
            held.is_member = true;
            if held.member_ids.is_empty() {
                held.member_ids = c.member_ids.clone();
            }
            if held.name.is_empty() {
                held.name = c.name.clone();
            }
            held.clone()
        }
        None => {
            let mut c = c.clone();
            c.is_open = true;
            c.is_member = true;
            state.conversations.insert(c.id.clone(), c.clone());
            c
        }
    };
    fx.push(Effect::Persist(PersistOp::Conversations(vec![c])));
    fx.push(Effect::Changed(Changed::Conversations));
}

//! Profiles (a bounded cache), and the optimistic writes of own status and
//! presence. Writes follow the DND pattern: an in-flight count per key, no
//! stored priors, and the truth is refetched when the last answer is in and
//! any write failed.

use crate::calls::{CallOutput, Load, Loaded, ProviderCall};
use crate::flight::{Flight, settle};
use crate::ids::UserId;
use crate::model::{Member, ProviderError};
use crate::people::{PresenceSetting, Profile, Status};
use crate::reduce::{Changed, Effect};
use crate::state::WorkspaceState;

/// The most profiles held; the oldest loaded are dropped first.
pub const PROFILE_CACHE: usize = 200;

/// In-flight optimistic writes of own status and presence.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProfileBook {
    status: Option<Flight>,
    presence: Option<Flight>,
}

/// A status is shown until its expiry (unix seconds).
pub fn status_visible(s: &Status, now: i64) -> bool {
    s.expires.is_none_or(|e| e > now)
}

/// The profile's wall clock at `now`, from its IANA zone name. `None` when
/// the zone is unknown or unnamed.
pub fn local_time(p: &Profile, now: jiff::Timestamp) -> Option<jiff::ZonedDateTime> {
    let tz = jiff::tz::TimeZone::get(p.tz.as_deref()?).ok()?;
    Some(now.to_zoned_datetime(tz))
}

impl WorkspaceState {
    /// The last load of `u`'s profile failed and nothing is cached for it.
    pub fn profile_load_failed(&self, u: &UserId) -> bool {
        self.profile_failed.contains(u)
    }

    /// The cached profile of `u` is known to be out of date (a reload is due).
    pub fn profile_is_stale(&self, u: &UserId) -> bool {
        self.profile_stale.contains(u)
    }
}

/// Asks for `user`'s profile, counting the request until it is answered.
fn request(state: &mut WorkspaceState, user: UserId, fx: &mut Vec<Effect>) {
    *state.profile_inflight.entry(user.clone()).or_insert(0) += 1;
    fx.push(Effect::Load(Load::Profile(user)));
}

/// One request for `u` was answered; true when none is left in flight.
fn answered(state: &mut WorkspaceState, u: &UserId) -> bool {
    match state.profile_inflight.get_mut(u) {
        Some(n) if *n > 1 => {
            *n -= 1;
            false
        }
        Some(_) => {
            state.profile_inflight.remove(u);
            true
        }
        None => true,
    }
}

/// Pushes `u` onto a bounded queue unless it is there.
fn remember(q: &mut std::collections::VecDeque<UserId>, u: &UserId) {
    if !q.contains(u) {
        q.push_back(u.clone());
        while q.len() > PROFILE_CACHE {
            q.pop_front();
        }
    }
}

/// Show a profile: load it unless cached; DND is always re-read. Opening
/// again after a failure is the retry: it asks again and shows loading.
pub(crate) fn open(state: &mut WorkspaceState, user: UserId, fx: &mut Vec<Effect>) {
    if !state.profiles.contains_key(&user) || state.profile_stale.contains(&user) {
        state.profile_failed.retain(|u| *u != user);
        request(state, user.clone(), fx);
    }
    if state.caps.dnd {
        fx.push(Effect::Load(Load::DndUsers(vec![user.clone()])));
    }
    state.open_profile = Some(user);
}

/// Opening a direct message: load the peer's profile (its time zone gives the
/// header's local time) unless the bounded cache holds it. Not for a self DM:
/// the own profile loads at bootstrap.
pub(crate) fn on_open_direct(
    state: &mut WorkspaceState,
    c: &crate::ids::ConversationId,
    fx: &mut Vec<Effect>,
) {
    let Some(conv) = state.conversations.get(c) else {
        return;
    };
    let (crate::model::ConversationKind::Direct, Some(peer)) = (&conv.kind, &conv.peer) else {
        return;
    };
    let peer = peer.clone();
    let cached = state.profiles.contains_key(&peer) && !state.profile_stale.contains(&peer);
    if state.self_user.as_ref() == Some(&peer) || cached {
        return;
    }
    request(state, peer, fx);
}

/// `ProfileChanged`: reload the profile on screen, keeping its copy (marked
/// stale until the replacement arrives); drop the cached copy of anyone else.
pub(crate) fn changed(state: &mut WorkspaceState, user: UserId, fx: &mut Vec<Effect>) {
    if state.open_profile.as_ref() == Some(&user) {
        let failed = state.profile_failed.len();
        state.profile_failed.retain(|u| *u != user);
        let cleared = state.profile_failed.len() != failed;
        if state.profiles.contains_key(&user) {
            remember(&mut state.profile_stale, &user);
        }
        request(state, user.clone(), fx);
        if cleared {
            fx.push(Effect::Changed(Changed::Profile(user)));
        }
        return;
    }
    let was = state.profiles.remove(&user).is_some();
    state.profile_order.retain(|u| *u != user);
    state.profile_stale.retain(|u| *u != user);
    if was {
        fx.push(Effect::Changed(Changed::Profile(user)));
    }
}

/// A `MemberUpdated` event is about to replace a member: keep an optimistic
/// own status that is still in flight, and copy the status into a cached
/// profile.
pub(crate) fn member_updated(state: &mut WorkspaceState, m: &mut Member, fx: &mut Vec<Effect>) {
    if state.profile_book.status.is_some()
        && state.self_user.as_ref() == Some(&m.id)
        && let Some(old) = state.members.get(&m.id)
    {
        m.status = old.status.clone();
    }
    if let Some(p) = state.profiles.get_mut(&m.id)
        && p.status != m.status
    {
        p.status = m.status.clone();
        fx.push(Effect::Changed(Changed::Profile(m.id.clone())));
    }
}

/// Set or clear own status, optimistic on the member and a cached profile.
/// Nothing is sent without a self user.
pub(crate) fn set_status(state: &mut WorkspaceState, s: Option<Status>, fx: &mut Vec<Effect>) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    state
        .profile_book
        .status
        .get_or_insert_with(Flight::default)
        .begin();
    if let Some(m) = state.members.get_mut(&me)
        && m.status != s
    {
        m.status = s.clone();
        fx.push(Effect::Changed(Changed::Members));
    }
    if let Some(p) = state.profiles.get_mut(&me)
        && p.status != s
    {
        p.status = s.clone();
        fx.push(Effect::Changed(Changed::Profile(me)));
    }
    fx.push(Effect::Call(ProviderCall::SetStatus(s)));
}

/// Set own presence, optimistic.
pub(crate) fn set_presence(state: &mut WorkspaceState, p: PresenceSetting, fx: &mut Vec<Effect>) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    state
        .profile_book
        .presence
        .get_or_insert_with(Flight::default)
        .begin();
    if state.presence_setting != Some(p) {
        state.presence_setting = Some(p);
        fx.push(Effect::Changed(Changed::Profile(me)));
    }
    fx.push(Effect::Call(ProviderCall::SetPresence(p)));
}

/// The answers of `ProviderCall::{SetStatus, SetPresence}`. Status: when the
/// last answer is in and any failed, the profile is refetched. Presence has
/// nothing to read the truth from, so it becomes unknown.
pub(crate) fn call_finished(
    state: &mut WorkspaceState,
    call: &ProviderCall,
    result: &Result<CallOutput, ProviderError>,
    fx: &mut Vec<Effect>,
) {
    match call {
        ProviderCall::SetStatus(_) => {
            let st = settle(&mut state.profile_book.status, result.is_err());
            if st.refetch
                && let Some(me) = state.self_user.clone()
            {
                request(state, me, fx);
            }
        }
        ProviderCall::SetPresence(_) => {
            let st = settle(&mut state.profile_book.presence, result.is_err());
            if st.refetch
                && state.presence_setting.take().is_some()
                && let Some(me) = state.self_user.clone()
            {
                fx.push(Effect::Changed(Changed::Profile(me)));
            }
        }
        _ => {}
    }
}

/// `Loaded(Profile)`: cache it (bounded), and sync the member's status.
/// While an own status write is in flight the optimistic value stands.
pub(crate) fn handle_loaded(
    state: &mut WorkspaceState,
    r: &Result<Loaded, (Load, ProviderError)>,
    fx: &mut Vec<Effect>,
) {
    let p = match r {
        Ok(Loaded::Profile(p)) => p,
        // Remember the failure so the panel can offer Retry: only when it is
        // the last answer awaited, for the open profile, with nothing cached
        // (a cached copy stays shown instead).
        Err((Load::Profile(u), _)) => {
            let last = answered(state, u);
            if last
                && state.open_profile.as_ref() == Some(u)
                && !state.profiles.contains_key(u)
                && !state.profile_failed.contains(u)
            {
                remember(&mut state.profile_failed, u);
                fx.push(Effect::Changed(Changed::Profile(u.clone())));
            }
            return;
        }
        _ => return,
    };
    answered(state, &p.user);
    state.profile_failed.retain(|u| *u != p.user);
    state.profile_stale.retain(|u| *u != p.user);
    let mut p = p.clone();
    let mine = state.self_user.as_ref() == Some(&p.user);
    let pinned = mine && state.profile_book.status.is_some();
    if pinned {
        if let Some(m) = state.members.get(&p.user) {
            p.status = m.status.clone();
        } else if let Some(old) = state.profiles.get(&p.user) {
            p.status = old.status.clone();
        }
    } else if let Some(m) = state.members.get_mut(&p.user)
        && m.status != p.status
    {
        m.status = p.status.clone();
        fx.push(Effect::Changed(Changed::Members));
    }
    let user = p.user.clone();
    state.profile_order.retain(|u| *u != user);
    state.profile_order.push_back(user.clone());
    state.profiles.insert(user.clone(), p);
    while state.profiles.len() > PROFILE_CACHE {
        let Some(i) = state
            .profile_order
            .iter()
            .position(|u| state.open_profile.as_ref() != Some(u))
        else {
            break;
        };
        if let Some(old) = state.profile_order.remove(i) {
            state.profiles.remove(&old);
            state.profile_stale.retain(|u| *u != old);
        }
    }
    fx.push(Effect::Changed(Changed::Profile(user)));
}

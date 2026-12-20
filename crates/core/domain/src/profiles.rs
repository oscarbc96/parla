//! Profiles (a bounded cache), and the optimistic writes of own status and
//! presence. Writes follow the DND pattern: an in-flight count per key, no
//! stored priors, and the truth is refetched when the last answer is in and
//! any write failed.

use std::sync::Arc;

use crate::calls::{CallOutput, Load, Loaded, ProviderCall};
use crate::flight::{Flight, settle};
use crate::ids::UserId;
use crate::model::{Member, ProviderError};
use crate::people::{
    MAX_PROFILE_FIELD_DEFS, PresenceSetting, Profile, ProfileEdit, ProfileField, ProfileFieldDef,
    ProfileWriteKind, Status,
};
use crate::reduce::{Changed, Effect};
use crate::state::WorkspaceState;

/// The most profiles held; the oldest loaded are dropped first.
pub const PROFILE_CACHE: usize = 200;

/// In-flight optimistic writes of own status and presence.
#[derive(Clone, Debug, Default)]
pub(crate) struct ProfileBook {
    status: Option<Flight>,
    presence: Option<Flight>,
    /// Profile saves, and photo writes (set or remove), in flight.
    save: Option<Flight>,
    photo: Option<Flight>,
    /// The last own-profile write that failed; cleared at the next write.
    write_failed: Option<ProfileWriteKind>,
    /// The workspace's editable custom fields, once loaded.
    defs: Option<Vec<ProfileFieldDef>>,
    defs_inflight: bool,
    /// The last load of the definitions failed (until asked again).
    defs_failed: bool,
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

/// "1 h", "1 h 30 min" or "45 min" for a positive span in minutes.
fn amount(minutes: i64, l: &i18n::Localizer) -> String {
    let (h, m) = (minutes / 60, minutes % 60);
    let mut a = i18n::FluentArgs::new();
    a.set("h", h);
    a.set("m", m);
    let id = match (h, m) {
        (0, _) => "profile-amount-min",
        (_, 0) => "profile-amount-h",
        _ => "profile-amount-hm",
    };
    l.format("i18n", id, Some(&a)).into_owned()
}

/// The place a time zone is named after: "Asia/Tokyo" is "Tokyo",
/// "America/Argentina/Buenos_Aires" is "Buenos Aires", "UTC" stays "UTC".
pub fn zone_place(tz: &str) -> String {
    tz.rsplit('/').next().unwrap_or(tz).replace('_', " ")
}

/// The person's wall clock, their zone's place and how far it is from
/// `mine`: "17:42 · Tokyo (8 hours ahead)". `None` when the profile has no
/// known zone. Shared by the desktop's profile panel and the phone apps.
pub fn local_time_line(
    p: &Profile,
    now: jiff::Timestamp,
    mine: &jiff::tz::TimeZone,
    clock: settings::Clock,
    l: &i18n::Localizer,
) -> Option<String> {
    let name = p.tz.as_deref()?;
    let tz = jiff::tz::TimeZone::get(name).ok()?;
    let theirs = now.to_zoned_datetime(tz.clone());
    let time = l.time(now, &tz, crate::timeline::hour_cycle(clock));
    let diff =
        (i64::from(theirs.offset().seconds()) - i64::from(mine.to_offset(now).seconds())) / 60;
    let offset = match diff {
        0 => l.format("i18n", "profile-offset-same", None).into_owned(),
        d => {
            let mut a = i18n::FluentArgs::new();
            a.set("amount", amount(d.abs(), l));
            let id = if d > 0 {
                "profile-offset-ahead"
            } else {
                "profile-offset-behind"
            };
            l.format("i18n", id, Some(&a)).into_owned()
        }
    };
    let mut a = i18n::FluentArgs::new();
    a.set("time", time);
    a.set("place", zone_place(name));
    a.set("offset", offset);
    Some(
        l.format("i18n", "profile-local-time", Some(&a))
            .into_owned(),
    )
}

impl WorkspaceState {
    /// The last load of `u`'s profile failed and nothing is cached for it.
    pub fn profile_load_failed(&self, u: &UserId) -> bool {
        self.profile_failed.contains(u)
    }

    /// Opening a direct message with `u` from the open profile failed, until
    /// the next try or until another profile is shown.
    pub fn open_direct_failed(&self, u: &UserId) -> bool {
        self.open_direct_failed.as_ref() == Some(u)
    }

    /// A profile save is in flight.
    pub fn profile_saving(&self) -> bool {
        self.profile_book.save.is_some()
    }

    /// A photo write (set or remove) is in flight.
    pub fn photo_busy(&self) -> bool {
        self.profile_book.photo.is_some()
    }

    /// The own-profile write that failed last, until the next write starts.
    pub fn profile_write_failed(&self) -> Option<ProfileWriteKind> {
        self.profile_book.write_failed
    }

    /// The workspace's editable custom profile fields; `None` until loaded
    /// (or when loading failed).
    pub fn profile_field_defs(&self) -> Option<&[ProfileFieldDef]> {
        self.profile_book.defs.as_deref()
    }

    /// The last load of the custom field definitions failed.
    pub fn profile_field_defs_failed(&self) -> bool {
        self.profile_book.defs_failed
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
    // Showing a profile again, the same one too, forgets a failed "Message".
    if let Some(failed) = state.open_direct_failed.take()
        && failed == user
    {
        fx.push(Effect::Changed(Changed::Profile(user.clone())));
    }
    state.open_profile = Some(user);
}

/// The host dropped every profile load in flight: each is answered as failed.
pub(crate) fn loads_dropped(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    state.profile_inflight.clear();
    let Some(u) = state.open_profile.clone() else {
        return;
    };
    if !state.profiles.contains_key(&u) && !state.profile_failed.contains(&u) {
        remember(&mut state.profile_failed, &u);
        fx.push(Effect::Changed(Changed::Profile(u)));
    }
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

/// The profile editor opened: load the custom field definitions unless held
/// (or already asked for).
pub(crate) fn edit_profile(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if !state.caps.profile_edit
        || state.profile_book.defs.is_some()
        || state.profile_book.defs_inflight
    {
        return;
    }
    state.profile_book.defs_inflight = true;
    state.profile_book.defs_failed = false;
    fx.push(Effect::Load(Load::ProfileFields));
}

fn set_opt(slot: &mut Option<Arc<str>>, v: &Arc<str>) -> bool {
    let new = (!v.is_empty()).then(|| v.clone());
    let changed = *slot != new;
    *slot = new;
    changed
}

/// The name shown for an own display name `own`: it, else the real name,
/// else the handle.
fn shown_name(own: &Arc<str>, real: &Arc<str>, handle: &str) -> Arc<str> {
    if !own.is_empty() {
        own.clone()
    } else if !real.is_empty() {
        real.clone()
    } else {
        Arc::from(handle)
    }
}

/// Save changes to the own profile: optimistic on the cached profile and the
/// member's names; the truth is refetched when the last save is answered.
pub(crate) fn save_profile(state: &mut WorkspaceState, e: ProfileEdit, fx: &mut Vec<Effect>) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    if !state.caps.profile_edit {
        return;
    }
    let book = &mut state.profile_book;
    book.write_failed = None;
    book.save.get_or_insert_with(Flight::default).begin();
    if let Some(m) = state.members.get_mut(&me) {
        let mut ch = false;
        if let Some(v) = &e.real_name
            && *m.real_name != **v
        {
            m.real_name = v.clone();
            ch = true;
        }
        if let Some(v) = &e.display_name {
            let shown = shown_name(v, &m.real_name, &m.handle);
            if *m.display_name != *shown {
                m.display_name = shown;
                ch = true;
            }
        }
        if let Some(v) = &e.title {
            ch |= set_opt(&mut m.title, v);
        }
        if ch {
            fx.push(Effect::Changed(Changed::Members));
        }
    }
    if let Some(p) = state.profiles.get_mut(&me) {
        if let Some(v) = &e.real_name {
            p.real_name = v.clone();
        }
        if let Some(v) = &e.display_name {
            let handle = state.members.get(&me).map_or("", |m| &*m.handle);
            p.display_name = shown_name(v, &p.real_name, handle);
            p.own_display_name = v.clone();
        }
        if let Some(v) = &e.title {
            set_opt(&mut p.title, v);
        }
        if let Some(v) = &e.pronouns {
            set_opt(&mut p.pronouns, v);
        }
        for (id, value) in &e.fields {
            let at = p.fields.iter().position(|f| f.id == *id);
            match (at, value.is_empty()) {
                (Some(i), true) => {
                    p.fields.remove(i);
                }
                (Some(i), false) => p.fields[i].value = value.clone(),
                (None, true) => {}
                (None, false) => {
                    let label = state
                        .profile_book
                        .defs
                        .as_ref()
                        .and_then(|d| d.iter().find(|d| d.id == *id))
                        .map_or_else(|| id.clone(), |d| d.label.clone());
                    p.fields.push(ProfileField {
                        id: id.clone(),
                        label,
                        value: value.clone(),
                    });
                }
            }
        }
    }
    fx.push(Effect::Changed(Changed::Profile(me)));
    fx.push(Effect::Call(ProviderCall::SetProfile(e)));
}

fn photo_write(state: &mut WorkspaceState, call: ProviderCall, fx: &mut Vec<Effect>) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    if !state.caps.profile_photo {
        return;
    }
    state.profile_book.write_failed = None;
    state
        .profile_book
        .photo
        .get_or_insert_with(Flight::default)
        .begin();
    fx.push(Effect::Changed(Changed::Profile(me)));
    fx.push(Effect::Call(call));
}

/// Set the own photo from a local file; not optimistic.
pub(crate) fn set_photo(
    state: &mut WorkspaceState,
    path: std::path::PathBuf,
    fx: &mut Vec<Effect>,
) {
    photo_write(state, ProviderCall::SetPhoto(path), fx);
}

/// Remove the own photo; not optimistic.
pub(crate) fn remove_photo(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    photo_write(state, ProviderCall::RemovePhoto, fx);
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
        ProviderCall::SetProfile(_) => {
            let err = result.is_err();
            let st = settle(&mut state.profile_book.save, err);
            if err {
                state.profile_book.write_failed = Some(ProfileWriteKind::Save);
            }
            write_settled(state, st.idle, fx);
        }
        ProviderCall::SetPhoto(_) | ProviderCall::RemovePhoto => {
            let err = result.is_err();
            let st = settle(&mut state.profile_book.photo, err);
            if err {
                state.profile_book.write_failed =
                    Some(if matches!(call, ProviderCall::SetPhoto(_)) {
                        ProfileWriteKind::Photo
                    } else {
                        ProfileWriteKind::RemovePhoto
                    });
            }
            write_settled(state, st.idle, fx);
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

/// A write of the own profile was answered: when it was the last of its
/// kind, refetch the own profile once and tell the UI.
fn write_settled(state: &mut WorkspaceState, idle: bool, fx: &mut Vec<Effect>) {
    let Some(me) = state.self_user.clone() else {
        return;
    };
    fx.push(Effect::Changed(Changed::Profile(me.clone())));
    if idle {
        request(state, me, fx);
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
        Ok(Loaded::ProfileFields(defs)) => {
            let mut defs = defs.clone();
            defs.truncate(MAX_PROFILE_FIELD_DEFS);
            state.profile_book.defs_inflight = false;
            state.profile_book.defs_failed = false;
            state.profile_book.defs = Some(defs);
            if let Some(me) = state.self_user.clone() {
                fx.push(Effect::Changed(Changed::Profile(me)));
            }
            return;
        }
        Err((Load::ProfileFields, _)) => {
            state.profile_book.defs_inflight = false;
            state.profile_book.defs_failed = true;
            if let Some(me) = state.self_user.clone() {
                fx.push(Effect::Changed(Changed::Profile(me)));
            }
            return;
        }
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
    // While an own save is in flight its optimistic values stand (a refetch
    // for another write may settle first); once none is, the loaded names
    // are the truth, which also undoes a rejected save.
    if mine && state.profile_book.save.is_some() {
        if let Some(old) = state.profiles.get(&p.user) {
            p.display_name = old.display_name.clone();
            p.own_display_name = old.own_display_name.clone();
            p.real_name = old.real_name.clone();
            p.title = old.title.clone();
            p.pronouns = old.pronouns.clone();
            p.fields = old.fields.clone();
        }
    } else if mine && let Some(m) = state.members.get_mut(&p.user) {
        let title = p.title.clone();
        if m.display_name != p.display_name || m.real_name != p.real_name || m.title != title {
            m.display_name = p.display_name.clone();
            m.real_name = p.real_name.clone();
            m.title = title;
            fx.push(Effect::Changed(Changed::Members));
        }
    }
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

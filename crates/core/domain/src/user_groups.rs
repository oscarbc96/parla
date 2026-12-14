//! User groups: named sets of people one mention reaches (`@eng`).

use std::collections::HashMap;
use std::sync::Arc;

use crate::ids::UserId;
use crate::model::PersistOp;
use crate::reduce::{Changed, Effect};
use crate::rich::Mention;
use crate::state::WorkspaceState;

/// One user group of the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserGroup {
    /// Provider id, what a group mention carries.
    pub id: Arc<str>,
    /// What follows the `@` (`eng`).
    pub handle: Arc<str>,
    /// Display name (`Engineering`).
    pub name: Arc<str>,
    pub member_count: u32,
    /// The signed-in user is in the group, so its mentions are theirs.
    pub is_member: bool,
    /// What the group is for; empty when none.
    pub description: Arc<str>,
}

/// Most members kept for the group on show; a longer list is cut.
pub const MAX_GROUP_MEMBERS: usize = 20_000;

/// The members of the one group on show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMembers {
    pub id: Arc<str>,
    /// `None` while loading (or after a failure, see `failed`).
    pub members: Option<Vec<UserId>>,
    /// The provider could not list the members.
    pub failed: bool,
}

/// The workspace's groups by id.
pub type UserGroups = HashMap<Arc<str>, UserGroup>;

/// Most groups kept per workspace, in memory and in the store.
pub const MAX_USER_GROUPS: usize = 2000;

/// Keeps the first [`MAX_USER_GROUPS`] by handle, so the cut is stable.
fn bounded(mut all: Vec<UserGroup>) -> Vec<UserGroup> {
    if all.len() > MAX_USER_GROUPS {
        all.sort_by(|a, b| a.handle.cmp(&b.handle).then_with(|| a.id.cmp(&b.id)));
        all.truncate(MAX_USER_GROUPS);
    }
    all
}

fn replace(state: &mut WorkspaceState, all: &[UserGroup]) {
    state.user_groups = all.iter().map(|g| (g.id.clone(), g.clone())).collect();
}

/// The provider's answer: replaces the set and persists it.
pub(crate) fn loaded(state: &mut WorkspaceState, all: Vec<UserGroup>, fx: &mut Vec<Effect>) {
    let all = bounded(all);
    replace(state, &all);
    state.user_groups_fresh = true;
    recount(state, fx);
    fx.push(Effect::Persist(PersistOp::UserGroups(all)));
    fx.push(Effect::Changed(Changed::Members));
}

/// Mentions of a group the user is in only count once the group is known:
/// recounts the conversations whose messages are held. A count never drops
/// below the provider's, which may cover messages the window does not hold.
fn recount(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    let held: Vec<_> = state.windows.keys().cloned().collect();
    let mut moved = false;
    for c in held {
        let Some(before) = state.conversations.get(&c).map(|x| (x.unread, x.mentions)) else {
            continue;
        };
        crate::unread::recompute(state, &c);
        if let Some(x) = state.conversations.get_mut(&c) {
            x.unread = before.0 || x.unread;
            x.mentions = x.mentions.max(before.1);
            moved |= x.mentions != before.1;
        }
    }
    if moved {
        fx.push(Effect::Changed(Changed::Conversations));
    }
}

/// What the store held: painted until the provider answers, never written back.
pub(crate) fn cached(state: &mut WorkspaceState, all: Vec<UserGroup>, fx: &mut Vec<Effect>) {
    if state.user_groups_fresh {
        return;
    }
    replace(state, &bounded(all));
    recount(state, fx);
    fx.push(Effect::Changed(Changed::Members));
}

/// Opens the member list of group `id`: one slot, replaced by the next call.
pub(crate) fn show(state: &mut WorkspaceState, id: Arc<str>, fx: &mut Vec<Effect>) {
    state.user_group_members = Some(GroupMembers {
        id: id.clone(),
        members: None,
        failed: false,
    });
    if state.caps.user_groups {
        fx.push(Effect::FetchUserGroupMembers(id));
    }
    fx.push(Effect::Changed(Changed::Members));
}

/// Closes the member list.
pub(crate) fn hide(state: &mut WorkspaceState, fx: &mut Vec<Effect>) {
    if state.user_group_members.take().is_some() {
        fx.push(Effect::Changed(Changed::Members));
    }
}

fn is_self(state: &WorkspaceState, u: &UserId) -> bool {
    state.self_user.as_ref() == Some(u)
}

/// The provider's member list: fills the slot when it still shows the group,
/// and brings the group's count and membership in line with it.
pub(crate) fn members_loaded(
    state: &mut WorkspaceState,
    id: &Arc<str>,
    mut members: Vec<UserId>,
    fx: &mut Vec<Effect>,
) {
    if state.user_group_members.as_ref().map(|m| &m.id) != Some(id) {
        return;
    }
    members.truncate(MAX_GROUP_MEMBERS);
    let mine = members.iter().any(|u| is_self(state, u));
    let n = members.len() as u32;
    if let Some(slot) = &mut state.user_group_members {
        slot.members = Some(members);
        slot.failed = false;
    }
    if let Some(g) = state.user_groups.get_mut(id) {
        let was_member = g.is_member;
        if g.member_count != n || g.is_member != mine {
            g.member_count = n;
            g.is_member = mine;
            fx.push(Effect::Persist(PersistOp::UserGroupUpsert(g.clone())));
        }
        if was_member != mine {
            recount(state, fx);
        }
    }
    fx.push(Effect::Changed(Changed::Members));
}

/// The member list could not be loaded.
pub(crate) fn members_failed(state: &mut WorkspaceState, id: &Arc<str>, fx: &mut Vec<Effect>) {
    if let Some(slot) = state.user_group_members.as_mut().filter(|m| &m.id == id) {
        slot.members = None;
        slot.failed = true;
        fx.push(Effect::Changed(Changed::Members));
    }
}

/// A group was created or updated.
pub(crate) fn changed(state: &mut WorkspaceState, g: UserGroup, fx: &mut Vec<Effect>) {
    if !state.user_groups.contains_key(&g.id) && state.user_groups.len() >= MAX_USER_GROUPS {
        return;
    }
    let was_member = state.user_groups.get(&g.id).is_some_and(|x| x.is_member);
    let mine = g.is_member;
    state.user_groups.insert(g.id.clone(), g.clone());
    fx.push(Effect::Persist(PersistOp::UserGroupUpsert(g)));
    if was_member != mine {
        recount(state, fx);
    }
    fx.push(Effect::Changed(Changed::Members));
}

/// A group was deleted.
pub(crate) fn removed(state: &mut WorkspaceState, id: &Arc<str>, fx: &mut Vec<Effect>) {
    let Some(g) = state.user_groups.remove(id) else {
        return;
    };
    if state.user_group_members.as_ref().map(|m| &m.id) == Some(id) {
        state.user_group_members = None;
    }
    fx.push(Effect::Persist(PersistOp::UserGroupRemove(id.clone())));
    if g.is_member {
        recount(state, fx);
    }
    fx.push(Effect::Changed(Changed::Members));
}

/// People joined or left a group. A group not known is ignored.
pub(crate) fn members_changed(
    state: &mut WorkspaceState,
    id: &Arc<str>,
    added: &[UserId],
    removed: &[UserId],
    fx: &mut Vec<Effect>,
) {
    if !state.user_groups.contains_key(id) {
        return;
    }
    let joined = added.iter().any(|u| is_self(state, u));
    let left = removed.iter().any(|u| is_self(state, u));
    let was_member = state.user_groups.get(id).is_some_and(|g| g.is_member);
    if let Some(g) = state.user_groups.get_mut(id) {
        g.member_count = g
            .member_count
            .saturating_add(added.len() as u32)
            .saturating_sub(removed.len() as u32);
        if joined && !left {
            g.is_member = true;
        } else if left && !joined {
            g.is_member = false;
        }
        fx.push(Effect::Persist(PersistOp::UserGroupUpsert(g.clone())));
    }
    if let Some(slot) = state.user_group_members.as_mut().filter(|m| &m.id == id)
        && let Some(list) = &mut slot.members
    {
        list.retain(|u| !removed.contains(u));
        for u in added {
            if !list.contains(u) && list.len() < MAX_GROUP_MEMBERS {
                list.push(u.clone());
            }
        }
    }
    // A held list is exact: a replayed or duplicate event does not drift the count.
    if let Some(n) = state
        .user_group_members
        .as_ref()
        .filter(|m| &m.id == id)
        .and_then(|m| m.members.as_ref())
        .map(|l| u32::try_from(l.len()).unwrap_or(u32::MAX))
        && let Some(g) = state.user_groups.get_mut(id)
        && g.member_count != n
    {
        g.member_count = n;
        fx.push(Effect::Persist(PersistOp::UserGroupUpsert(g.clone())));
    }
    if state.user_groups.get(id).is_some_and(|g| g.is_member) != was_member {
        recount(state, fx);
    }
    fx.push(Effect::Changed(Changed::Members));
}

/// `m` names a group the user belongs to.
pub(crate) fn mentions_my_group(mentions: &[Mention], groups: Option<&UserGroups>) -> bool {
    let Some(groups) = groups else {
        return false;
    };
    mentions.iter().any(|x| match x {
        Mention::Group(id) => groups.get(id).is_some_and(|g| g.is_member),
        _ => false,
    })
}

/// `text` with each `@<id>` of a group `mentions` names replaced by `@handle`
/// when the group is known (a label-less group token reads as its id).
pub fn resolve_group_text(text: &str, mentions: &[Mention], groups: &UserGroups) -> String {
    let mut out = text.to_string();
    for m in mentions {
        let Mention::Group(id) = m else { continue };
        let Some(g) = groups.get(id).filter(|g| !g.handle.is_empty()) else {
            continue;
        };
        let needle = format!("@{id}");
        let mut next = String::with_capacity(out.len());
        let mut rest = out.as_str();
        while let Some(i) = rest.find(&needle) {
            let end = i + needle.len();
            // A whole token only: `@S1x` is not `@S1`.
            let whole = !rest[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
            next.push_str(&rest[..i]);
            if whole {
                next.push('@');
                next.push_str(&g.handle);
            } else {
                next.push_str(&needle);
            }
            rest = &rest[end..];
        }
        next.push_str(rest);
        out = next;
    }
    out
}

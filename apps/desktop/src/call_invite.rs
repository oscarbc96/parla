//! Ringing more people into a running live call, and telling the caller who
//! declined. The picker is the channel invite's `InviteDialog`; what is pure
//! (who can be offered, which declines are new) lives here so it is tested
//! without a window.

use components::InviteRow;
use domain::{ConversationId, LiveCall, UserId, WorkspaceState};

/// Add people is offered for the live call of `c`: the provider can ring and
/// the call is running.
pub fn can_invite(st: &WorkspaceState, c: &ConversationId) -> bool {
    st.caps.live_call_invite && st.live_calls.contains_key(c)
}

/// The picker's rows for workspace people: not deleted, not bots,
/// not this user, and not `skip`ped. A person's name is the display name, else
/// the real name, else the handle; the handle is the second line when it
/// differs. Sorted by name.
pub fn invite_rows(st: &WorkspaceState, skip: impl Fn(&UserId) -> bool) -> Vec<InviteRow> {
    let mut people: Vec<InviteRow> = st
        .members
        .values()
        .filter(|m| !m.deleted && !m.is_bot && Some(&m.id) != st.self_user.as_ref() && !skip(&m.id))
        .map(|m| {
            let name = [&m.display_name, &m.real_name, &m.handle]
                .into_iter()
                .find(|n| !n.is_empty())
                .map_or_else(String::new, |n| n.to_string());
            let detail = if m.handle.is_empty() || *m.handle == *name {
                String::new()
            } else {
                format!("@{}", m.handle)
            };
            InviteRow {
                id: m.id.clone(),
                name: name.into(),
                detail: detail.into(),
            }
        })
        .collect();
    people.sort_by_key(|a| a.name.to_lowercase());
    people
}

/// Who the picker offers for `call`: everyone except those in it and those
/// still ringing. A person who declined can be rung again.
pub fn call_invite_rows(st: &WorkspaceState, call: &LiveCall) -> Vec<InviteRow> {
    invite_rows(st, |u| {
        call.participants.contains(u) || (call.invited.contains(u) && !call.declined.contains(u))
    })
}

/// The declines in `now` the caller has not been told about. `seen` holds the
/// call it was last told about and what it was told: the first sight of a call
/// only records it (a decline from before this window opened is not news), and
/// a different call replaces the record. Returns the new decliners in order.
pub fn new_declines<K: PartialEq + Clone>(
    seen: &mut Option<(K, Vec<UserId>)>,
    key: &K,
    now: &[UserId],
) -> Vec<UserId> {
    match seen {
        Some((k, told)) if k == key => {
            let fresh: Vec<UserId> = now.iter().filter(|u| !told.contains(u)).cloned().collect();
            // A person who joined after declining is no longer declined, so a
            // later decline is news again: the record follows `now`.
            *told = now.to_vec();
            fresh
        }
        _ => {
            *seen = Some((key.clone(), now.to_vec()));
            Vec::new()
        }
    }
}

/// Records who this client rang into the call `key` (the invite report's `added`). The record
/// is for one call: another call replaces it, so it never grows past one call's invitees.
pub fn note_rung<K: PartialEq + Clone>(
    rung: &mut Option<(K, Vec<UserId>)>,
    key: &K,
    added: &[UserId],
) {
    match rung {
        Some((k, who)) if k == key => {
            for u in added {
                if !who.contains(u) {
                    who.push(u.clone());
                }
            }
        }
        _ => *rung = Some((key.clone(), added.to_vec())),
    }
}

/// Who this client rang into the call `key`; empty for any other call.
pub fn rung_for<'a, K: PartialEq>(rung: &'a Option<(K, Vec<UserId>)>, key: &K) -> &'a [UserId] {
    match rung {
        Some((k, who)) if k == key => who,
        _ => &[],
    }
}

/// The decliners among `declined` that `rung` names: a decline of someone another
/// participant rang is not news to this caller.
pub fn declines_of_rung(declined: &[UserId], rung: &[UserId]) -> Vec<UserId> {
    declined
        .iter()
        .filter(|u| rung.contains(u))
        .cloned()
        .collect()
}

//! Huddle rooms and frames into neutral `domain` huddle types. The ring path (a join or
//! update frame that lists the signed-in user as a pending invitee) is verified for the join
//! only (2026-11-18 capture); the update ring is not captured.

use std::sync::Arc;

use domain::{
    ConversationId, InviteReport, LiveCall, LiveCallId, MessageTs, ProviderError, ProviderEvent,
    UserId,
};
use slack_api::{ApiError, Room};
use slack_realtime::huddle::HuddleEvent;

use crate::map::map_error;
use crate::provider::SlackProvider;

/// `None` when the room names no conversation (it could not be shown anywhere).
pub(crate) fn map_room(r: &Room) -> Option<LiveCall> {
    let channel = r.channels.iter().find(|c| !c.is_empty())?;
    // Declined is read from the unverified status text; a decliner is no longer pending.
    let declined = r.declined_invitees();
    let invited: Vec<&String> = r
        .pending_invitees
        .iter()
        .filter(|u| !declined.contains(u))
        .collect();
    Some(LiveCall {
        id: LiveCallId(Arc::from(r.id.as_str())),
        conversation: ConversationId(Arc::from(channel.as_str())),
        participants: r
            .participants
            .iter()
            .map(|u| UserId(Arc::from(u.as_str())))
            .collect(),
        started: r.date_start,
        created_by: r.created_by.as_deref().map(|u| UserId(Arc::from(u))),
        is_dm: r.is_dm_call,
        webinar: None,
        thread: r.thread_root_ts.as_deref().map(|t| MessageTs(t.into())),
        invited: invited
            .into_iter()
            .map(|u| UserId(Arc::from(u.as_str())))
            .collect(),
        declined: declined
            .into_iter()
            .map(|u| UserId(Arc::from(u.as_str())))
            .collect(),
    })
}

/// `rooms.notifyMember` answers that are about one person, not the whole call: the rest of
/// the people are still rung.
fn per_person(e: &ApiError) -> bool {
    matches!(e, ApiError::Slack { error, .. } if matches!(
        error.as_str(),
        "invalid_user"
            | "user_is_external_guest"
            | "cannot_invite_external"
            | "permission_denied"
            | "invite_failed"
    ))
}

impl SlackProvider {
    /// One `rooms.notifyMember` per person. A per-person error goes in the report; anything
    /// else (session, channel, call, network) stops the loop and is the call's error.
    pub(crate) async fn do_invite_to_live_call(
        &self,
        c: &str,
        users: &[UserId],
    ) -> Result<InviteReport, ProviderError> {
        let mut report = InviteReport::default();
        for (i, u) in users.iter().enumerate() {
            match self.sh.client.rooms_notify_member(c, &u.0).await {
                Ok(()) => report.added.push(u.clone()),
                Err(e) if per_person(&e) => report.failed.push((u.clone(), map_error(&e))),
                Err(e) => {
                    let err = self.sh.fail(&e);
                    // Nobody rung yet: the call's error. Otherwise the people already rung
                    // are reported as added, and this one and every untried person failed
                    // with that error (a retry must not ring the added ones again).
                    if report.added.is_empty() {
                        return Err(err);
                    }
                    report
                        .failed
                        .extend(users[i..].iter().map(|u| (u.clone(), err.clone())));
                    break;
                }
            }
        }
        Ok(report)
    }
}

/// `ring_for`: the signed-in user and, when the frame names one, the joining user (the fallback
/// caller when the room has no `created_by`). A room that lists the user as pending rings,
/// on a join and on an update (a later invite to a running huddle arrives as an update).
/// The mapper is stateless, so the same pending state can ring twice (an update that repeats
/// it); `domain` drops the repeat: one ring at a time, and none for a dismissed call.
fn room_events(r: &Room, ring_for: Option<(&str, Option<&str>)>) -> Vec<ProviderEvent> {
    let Some(h) = map_room(r) else {
        return Vec::new();
    };
    if !r.is_active() {
        return vec![ProviderEvent::LiveCallEnded {
            conversation: h.conversation,
            id: h.id,
            ended: r.date_end.max(r.date_start),
        }];
    }
    let ring = ring_for.and_then(|(me, caller)| {
        // A decliner is no longer pending (`h.invited` already drops them).
        if !h.invited.iter().any(|u| &*u.0 == me) {
            return None;
        }
        let from = r.created_by.as_deref().or(caller)?;
        Some(ProviderEvent::LiveCallRing {
            conversation: h.conversation.clone(),
            live_call: h.id.clone(),
            from: UserId(Arc::from(from)),
        })
    });
    let mut out = vec![ProviderEvent::LiveCallUpdated(h)];
    out.extend(ring);
    out
}

/// `me`: the signed-in user; without it nothing rings.
pub(crate) fn map_huddle(e: HuddleEvent, me: Option<&str>) -> Vec<ProviderEvent> {
    match e {
        HuddleEvent::RoomJoin { room, user } => {
            room_events(&room, me.map(|me| (me, Some(user.as_str()))))
        }
        HuddleEvent::RoomUpdate { room } => room_events(&room, me.map(|me| (me, None))),
        HuddleEvent::RoomLeave { room, .. } | HuddleEvent::Ended { room } => {
            room_events(&room, None)
        }
        // Advisory: only the displayed in-huddle flag. It never starts, ends or rings a huddle.
        HuddleEvent::UserHuddleChanged { user, in_huddle } => vec![ProviderEvent::InLiveCall {
            user: UserId(Arc::from(user.as_str())),
            active: in_huddle,
        }],
        HuddleEvent::InviteCancel { channel } => vec![ProviderEvent::LiveCallRingCancelled {
            conversation: ConversationId(Arc::from(channel.as_str())),
        }],
    }
}

//! The media relay for calls (spec 8.6): the relay itself is the
//! `server_media` crate; this module keeps what needs the server state
//! (the WebSocket route, the reports back into the calls and the call sync).

pub use server_media::{
    Attached, DEPARTURE_US, E2eeGate, HARD_ATTENDEES, HARD_BITRATE_KBPS, HARD_PACKET_BYTES,
    HARD_PEOPLE, HARD_SCREEN, HARD_VIDEO, Inbound, OrgCaps, Relay, RelayConfig, Stats,
    TICKET_TTL_US, TICKETS_PER_ORG, TicketData, Wire, WtConfig, filter, serve, sframe, wt,
};

pub mod ws;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use parla_server_ext::{BoxFuture, MediaRights, MediaSink};

use crate::state::AppState;
use crate::store::{Result, Storage, blocking, sql};

/// Where the relay reports back: the one entry point of the server for
/// `media_left` and `media_empty` (spec 8.6.3).
pub struct Reports {
    st: Weak<AppState>,
    /// Guests on a webinar's stage without the screen because the policy that
    /// allows it could not be read: `(org, call, user)`, and whether it failed
    /// again since the last try. Each has one task, [`screen_again`].
    unread: Unread,
}

type Unread = Arc<Mutex<HashMap<(String, String, String), bool>>>;

/// The wait before a guest screen policy that could not be read is read
/// again; it doubles to the longest.
const SCREEN_RETRY: Duration = Duration::from_secs(1);
const SCREEN_RETRY_MAX: Duration = Duration::from_secs(60);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Reads the policy again until it can be read or the guest is gone, and
/// gives the screen back when it allows it. Runs only after a failed read.
async fn screen_again(st: Weak<AppState>, unread: Unread, key: (String, String, String)) {
    let mut wait = SCREEN_RETRY;
    loop {
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(SCREEN_RETRY_MAX);
        lock(&unread).insert(key.clone(), false);
        // Asks `Reports::rights`, which marks the guest when it fails again;
        // without a live session it asks nothing.
        if let Some(relay) = st.upgrade().and_then(|st| st.features.relay()) {
            relay.restore_screen(&key.0, &key.1, &key.2).await;
        }
        let mut map = lock(&unread);
        if map.get(&key) != Some(&true) {
            map.remove(&key);
            return;
        }
    }
}

impl Reports {
    pub fn new(st: Weak<AppState>) -> Self {
        Self {
            st,
            unread: Unread::default(),
        }
    }

    /// The guest is on stage without the screen because of a failed read.
    fn screen_unread(&self, org: &str, room: &str, user: &str) {
        let key = (org.to_owned(), room.to_owned(), user.to_owned());
        if lock(&self.unread).insert(key.clone(), true).is_none() {
            tokio::spawn(screen_again(self.st.clone(), self.unread.clone(), key));
        }
    }

    /// Nothing could be read: a guest who waits for the screen waits on.
    fn still_unread(&self, org: &str, room: &str, user: &str) {
        let key = (org.to_owned(), room.to_owned(), user.to_owned());
        if let Some(failed) = lock(&self.unread).get_mut(&key) {
            *failed = true;
        }
    }
}

impl MediaSink for Reports {
    fn media_left(&self, org: &str, room: &str, user: &str) {
        let Some(st) = self.st.upgrade() else { return };
        let (org, room, user) = (org.to_owned(), room.to_owned(), user.to_owned());
        tokio::spawn(async move {
            let Some(ctx) = st.org_by_id(&org) else {
                return;
            };
            let (call, u) = (room.clone(), user.clone());
            if let Some(guest) = user.strip_prefix("guest:") {
                // A guest's media is the guest's presence: the departure rule
                // takes them out and closes their socket.
                let (g, c) = (guest.to_owned(), call.clone());
                let left = st
                    .commit(&ctx, move |s| sql(s).call_guest_media_left(&g, &c))
                    .await;
                if left.is_ok_and(|r| r.value.is_some()) {
                    st.guests.removed(&org, &call, guest);
                    let c = call.clone();
                    if let Ok(names) = st
                        .read(&ctx, move |s| sql(s).call_guest_participants(&c))
                        .await
                    {
                        let participants = names
                            .into_iter()
                            .map(|n| protocol::CallGuestParticipant {
                                user: n.user,
                                display_name: n.display_name,
                                guest: n.guest,
                            })
                            .collect();
                        st.guests.send_to_call(
                            &org,
                            &call,
                            crate::guests::frame(&protocol::CallGuestFrame::Participants {
                                call: call.clone(),
                                participants,
                            }),
                        );
                    }
                    // The guest came off the call's group roster: the call is
                    // announced again with it gone (design D 6.2).
                    let c = call.clone();
                    let _ = st.commit(&ctx, move |s| sql(s).touch_call(&c)).await;
                }
                return;
            }
            // The effects of `POST /calls/{id}/leave`. A call that is gone or
            // a person who already left is not an error here.
            let _ = st
                .commit(&ctx, move |s| sql(s).leave_call_of(&u, &call))
                .await;
        });
    }

    fn media_empty(&self, org: &str, room: &str) {
        let Some(st) = self.st.upgrade() else { return };
        let (org, room) = (org.to_owned(), room.to_owned());
        tokio::spawn(async move {
            let Some(ctx) = st.org_by_id(&org) else {
                return;
            };
            let _ = st.commit(&ctx, move |s| sql(s).end_call_of(&room)).await;
        });
    }

    fn is_participant<'a>(
        &'a self,
        org: &'a str,
        room: &'a str,
        user: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            let Some(st) = self.st.upgrade() else {
                return false;
            };
            let Some(ctx) = st.org_by_id(org) else {
                return false;
            };
            let (call, u) = (room.to_owned(), user.to_owned());
            blocking(&ctx.storage, move |s| sql(s).is_call_participant(&u, &call))
                .await
                .unwrap_or(false)
        })
    }

    fn rights<'a>(
        &'a self,
        org: &'a str,
        room: &'a str,
        user: &'a str,
        held: MediaRights,
    ) -> BoxFuture<'a, Option<MediaRights>> {
        Box::pin(async move {
            let st = self.st.upgrade()?;
            let ctx = st.org_by_id(org)?;
            let (call, u) = (room.to_owned(), user.to_owned());
            // A read that fails gives no rights: the ticket is refused, the
            // session cut. A guest policy that cannot be read only refuses
            // the screen, until it can be read (the second answer).
            let read = move |s: &(dyn Storage + 'static)| -> Result<(Option<MediaRights>, bool)> {
                let s = sql(s);
                if !s.is_call_participant(&u, &call)? {
                    return Ok((None, false));
                }
                let Some((role, ws)) = s.call_webinar_role(&call, &u)? else {
                    return Ok((Some(held), false));
                };
                let policy = if u.starts_with("guest:") {
                    s.call_guest_policy(&ws).map(|p| p.screen)
                } else {
                    Ok(true)
                };
                let unread = policy.is_err() && role != protocol::ROLE_ATTENDEE;
                let rights = crate::http::webinars::rights(&role, policy.unwrap_or(false));
                Ok((Some(rights), unread))
            };
            match blocking(&ctx.storage, read).await {
                Ok((rights, unread)) => {
                    if unread {
                        self.screen_unread(org, room, user);
                    }
                    rights
                }
                Err(_) => {
                    self.still_unread(org, room, user);
                    None
                }
            }
        })
    }
}

/// After a commit: the media sessions follow who is in each call that
/// changed. A person who left, was removed from the call or from its
/// conversation, or a call that ended, loses their media at once. Guests
/// are admitted separately: a `guest:<id>` stays while its guest row says
/// `admitted`, and their sockets follow the same events.
pub fn sync_calls(
    relay: &Relay,
    guests: &crate::guests::GuestHub,
    org: &str,
    s: &dyn Storage,
    events: &[crate::store::EventRow],
) {
    use parla_server_ext::MediaServer;
    let mut seen = std::collections::HashSet::new();
    for e in events {
        if e.kind == "conversation_deleted" {
            // A conversation's calls go with it and emit no `call_ended`:
            // a guest socket whose call is no longer live ends now.
            guests.retain_live(org, |call| sql(s).call_is_live(call).unwrap_or(false));
            continue;
        }
        if e.kind != "call_updated" && e.kind != "call_ended" {
            continue;
        }
        let Some(call) = e.payload["call"].as_str() else {
            continue;
        };
        if !seen.insert(call.to_owned()) {
            continue;
        }
        if e.kind == "call_ended" {
            // The store already marked the guests ended; the sockets say so
            // and close, and the call's media stops.
            guests.ended(org, call);
            relay.end(org, call);
            continue;
        }
        // A guest sees the people in the call, and nothing else.
        let names = sql(s).call_guest_participants(call).unwrap_or_default();
        guests.send_to_call(
            org,
            call,
            crate::guests::frame(&protocol::CallGuestFrame::Participants {
                call: call.to_owned(),
                participants: names
                    .into_iter()
                    .map(|n| protocol::CallGuestParticipant {
                        user: n.user,
                        display_name: n.display_name,
                        guest: n.guest,
                    })
                    .collect(),
            }),
        );
        let members = relay.members(org, call);
        if members.is_empty() {
            continue;
        }
        let active = sql(s).call_participants(call).unwrap_or_default();
        if active.is_empty() {
            relay.end(org, call);
            continue;
        }
        let admitted: Vec<String> = sql(s)
            .call_guest_ids(call)
            .unwrap_or_default()
            .into_iter()
            .map(|g| format!("guest:{g}"))
            .collect();
        for u in members {
            if u.starts_with("guest:") {
                if !admitted.contains(&u) {
                    relay.remove(org, call, &u);
                }
            } else if !active.contains(&u) {
                relay.remove(org, call, &u);
            }
        }
    }
}

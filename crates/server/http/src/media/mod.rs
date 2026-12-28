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

/// Guests on a webinar's stage without the screen because the policy that
/// allows it could not be read: `(org, call, user)`, and whether the read
/// failed again since the last try. Each has one task,
/// [`screen_again`](ScreenRetries::screen_again), which takes its entry away
/// when it ends. Empty while every read works.
#[derive(Default)]
pub struct ScreenRetries(Mutex<HashMap<Guest, bool>>);

type Guest = (String, String, String);

/// The wait before a guest screen policy that could not be read is read
/// again; it doubles to the longest.
const SCREEN_RETRY: Duration = Duration::from_secs(1);
const SCREEN_RETRY_MAX: Duration = Duration::from_secs(60);

impl ScreenRetries {
    fn guests(&self) -> MutexGuard<'_, HashMap<Guest, bool>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// How many guests wait for their policy to be read again, which is how
    /// many retry timers there are.
    pub fn len(&self) -> usize {
        self.guests().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The read of a guest on stage failed: it is tried again, unless they
    /// have no live session (one that opens asks on its own).
    fn failed(self: &Arc<Self>, relay: Arc<Relay>, guest: Guest) {
        let mut guests = self.guests();
        if let Some(again) = guests.get_mut(&guest) {
            *again = true;
        } else if let Some(gone) = relay.until_gone(&guest.0, &guest.1, &guest.2) {
            guests.insert(guest.clone(), true);
            tokio::spawn(self.clone().run(relay, guest, gone));
        }
    }

    /// Nothing could be read: a guest who waits for the screen waits on.
    fn still_failing(&self, guest: &Guest) {
        if let Some(again) = self.guests().get_mut(guest) {
            *again = true;
        }
    }

    /// Tries until a read works or the guest is gone.
    async fn run(
        self: Arc<Self>,
        relay: Arc<Relay>,
        guest: Guest,
        gone: impl Future<Output = ()> + Send + 'static,
    ) {
        let mut gone: BoxFuture<'static, ()> = Box::pin(gone);
        loop {
            tokio::select! {
                () = self.screen_again(&relay, &guest) => return,
                () = &mut gone => {}
            }
            // Someone who came back before this entry went is still waiting.
            let mut guests = self.guests();
            match relay.until_gone(&guest.0, &guest.1, &guest.2) {
                Some(next) => gone = Box::pin(next),
                None => {
                    guests.remove(&guest);
                    return;
                }
            }
        }
    }

    /// Reads the policy again until it can be read, and gives the screen back
    /// when it allows it; until then the guest shares none.
    async fn screen_again(&self, relay: &Relay, guest: &Guest) {
        let mut wait = SCREEN_RETRY;
        loop {
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(SCREEN_RETRY_MAX);
            if let Some(again) = self.guests().get_mut(guest) {
                *again = false;
            }
            // Asks `Reports::rights`, which marks the guest when it fails.
            relay.restore_screen(&guest.0, &guest.1, &guest.2).await;
            let mut guests = self.guests();
            if guests.get(guest) != Some(&true) {
                guests.remove(guest);
                return;
            }
        }
    }
}

/// Where the relay reports back: the one entry point of the server for
/// `media_left` and `media_empty` (spec 8.6.3).
pub struct Reports(pub Weak<AppState>);

impl MediaSink for Reports {
    fn media_left(&self, org: &str, room: &str, user: &str) {
        let Some(st) = self.0.upgrade() else { return };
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
        let Some(st) = self.0.upgrade() else { return };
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
            let Some(st) = self.0.upgrade() else {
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
            let st = self.0.upgrade()?;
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
            let guest = (org.to_owned(), room.to_owned(), user.to_owned());
            match blocking(&ctx.storage, read).await {
                Ok((rights, unread)) => {
                    if unread && let Some(relay) = st.features.relay() {
                        st.screen_retries.failed(relay, guest);
                    }
                    rights
                }
                Err(_) => {
                    st.screen_retries.still_failing(&guest);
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

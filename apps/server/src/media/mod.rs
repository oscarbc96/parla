//! The media relay for calls (spec 8.6): a media server inside the process,
//! behind the calls seam. It speaks the videocall-rs wire format between the
//! participants of one call, with the server's own tickets and permissions.
//! Rooms and sessions live in memory only; nothing about media is stored.

pub mod filter;
mod hub;
pub mod sframe;
mod wire;
pub mod ws;
pub mod wt;

use std::sync::Weak;

use parla_server_ext::{BoxFuture, MediaSink};

pub use hub::{
    Attached, DEPARTURE_US, HARD_ATTENDEES, HARD_BITRATE_KBPS, HARD_PACKET_BYTES, HARD_PEOPLE,
    HARD_SCREEN, HARD_VIDEO, OrgCaps, Relay, RelayConfig, Stats, TICKET_TTL_US, TICKETS_PER_ORG,
    TicketData, WtConfig,
};
pub use wire::{Inbound, Wire, serve};

use crate::state::AppState;
use crate::store::sql;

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
                            .map(|n| parla_protocol::CallGuestParticipant {
                                user: n.user,
                                display_name: n.display_name,
                                guest: n.guest,
                            })
                            .collect();
                        st.guests.send_to_call(
                            &org,
                            &call,
                            crate::guests::frame(&parla_protocol::CallGuestFrame::Participants {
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
            crate::store::blocking(&ctx.storage, move |s| sql(s).is_call_participant(&u, &call))
                .await
                .unwrap_or(false)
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
    s: &dyn crate::store::Storage,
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
            crate::guests::frame(&parla_protocol::CallGuestFrame::Participants {
                call: call.to_owned(),
                participants: names
                    .into_iter()
                    .map(|n| parla_protocol::CallGuestParticipant {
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

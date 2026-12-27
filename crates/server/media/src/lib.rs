//! The media relay for calls (spec 8.6): a media server inside the process,
//! behind the calls seam. It speaks the videocall-rs wire format between the
//! participants of one call, with the server's own tickets and permissions.
//! Rooms and sessions live in memory only; nothing about media is stored.

pub mod filter;
mod hub;
pub mod sframe;
mod wire;
pub mod wt;

pub use hub::{
    Access, Attached, DEPARTURE_US, E2eeGate, HARD_ATTENDEES, HARD_BITRATE_KBPS, HARD_PACKET_BYTES,
    HARD_PEOPLE, HARD_SCREEN, HARD_VIDEO, OrgCaps, Relay, RelayConfig, Stats, TICKET_TTL_US,
    TICKETS_PER_ORG, TicketData, WtConfig,
};
pub use wire::{Inbound, WRITE_WAIT, Wire, serve};

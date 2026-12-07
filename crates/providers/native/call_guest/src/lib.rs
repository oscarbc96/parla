//! The call guest logic (server spec 8.6.7, protocol 9.5.2), plain Rust tested on the host.
//!
//! [`model`] is the guest flow as a state machine, [`support`] decides whether the browser
//! can hold a call, [`strings`] holds every sentence. [`e2ee`] implements the frame
//! encryption hook on `call_crypto`, and [`group`] is the guest's MLS session over the guest
//! socket that feeds it keys (on when the call is encrypted). [`webinar`] holds a webinar's
//! frames and state: an attendee guest only watches, raises a hand, reacts and asks, until
//! brought on stage. The browser part (DOM, sockets, the upstream `videocall-client`) lives
//! with each page, not here.

pub mod e2ee;
pub mod group;
pub mod model;
pub mod strings;
pub mod support;
pub mod webinar;

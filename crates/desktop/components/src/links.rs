//! Link safety: only a short allowlist of schemes ever reaches the OS. The
//! rules live in `domain::links`, shared with the mobile clients.

pub use domain::links::{LinkAction, open_link};

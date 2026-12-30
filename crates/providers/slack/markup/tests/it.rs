//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod attachment_links;
mod blocks;
mod calls;
mod canvas_html;
mod drafts;
mod emoji;
mod encode;
mod legacy_actions;
mod mrkdwn;
mod outgoing;
mod report_blocks;

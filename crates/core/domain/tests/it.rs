//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod activity;
mod aggregate;
mod boundaries;
mod call_surface;
mod canvas;
mod caps;
mod channel_admin;
mod collections;
mod draft_spans;
mod fake_provider;
mod jump;
mod lean;
mod list_doc;
mod live_calls;
mod mark_read_queue;
mod mcp_surface;
mod members_lookup;
mod message_events;
mod model;
mod model_m2;
mod model_m3;
mod model_m3b;
mod native_call;
mod notify;
mod notify_extras;
mod notify_m3;
mod notify_overrides;
mod notify_text;
mod outbox;
mod presence;
mod previews_collapsed;
mod profile_edit;
mod profiles;
mod provider_keywords;
mod prune;
mod reactions;
mod reduce;
mod remind_when;
mod reminders;
mod reminders_local;
mod remote_drafts;
mod rich;
mod scheduling;
mod search_query;
mod sidebar_sections;
mod slash;
mod starred;
mod sync;
mod thread_follow;
mod threads;
mod typing;
mod unread;
mod user_groups;

//! The one integration test binary of this crate: every `tests/<name>.rs` is a
//! module here (cargo builds nothing else, `autotests = false`), so the tests
//! link once. This crate keeps the command line, the settings and the tests
//! that run the `parla-server` binary; the rest live in the crate they test.
//! Shared helpers are the `test_support` crate.

mod admin_records_cli;
mod calls_cli;
mod calls_media_cli;
mod cli;
mod config;
mod custom_cli;
mod email_posting_cli;
mod encryption;
mod export_import;
mod export_stream;
mod extraction;
mod file_content_cli;
mod import_channel_json;
mod lists_cli;
mod mail_cli;
mod perf;
mod profile_fields_cli;
mod sessions_cli;
mod support;
mod workspaces_cli;

//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod common;

mod caps;
mod composer_checks;
mod engine;
mod examples;
mod excalidraw;
mod host_api;
mod install;
mod lifecycle;
mod manifest;
mod media;
mod package;
mod slash;
mod views;
mod web;

//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod accounts;
mod accounts_m3;
mod call;
mod capture;
mod chooser;
mod native;
mod parse;
mod policy;
mod sequence;
mod store;
mod verify;

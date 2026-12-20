//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod edit;
mod idle_wakeups;
mod keymap;
mod load;
mod mcp;
mod paths;
mod plugins;
mod schema;
mod store;

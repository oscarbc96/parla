//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod common;

mod audit;
mod cli;
mod cli_install;
mod confirm_adapter;
mod docs;
mod global_limits;
mod ipc;
mod ipc_windows;
mod limits;
mod local;
mod more_read_tools;
mod neutral;
mod policy;
mod read_tools;
mod request_guards;
mod resources;
mod shim;
mod skeleton;
mod skill;
mod write_tools;

//! The crate's one integration test binary: one binary per crate instead of
//! one per file keeps link time down. Every `tests/*.rs` file must be listed
//! here as `mod <name>;` or its tests do not run (the exception: a file with
//! its own `[[test]]` entry in Cargo.toml).

mod accent;
mod base_theme;
mod borders;
mod depth;
mod focus_contrast;
mod high_contrast;
mod metrics;
mod motion;
mod radius;
mod reload;
mod sizes;
mod theme_accents;
mod themes;
mod typography;

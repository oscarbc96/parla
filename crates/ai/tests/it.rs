//! The crate's one integration test binary: every `tests/*.rs` file is
//! listed here as `mod <name>;` or its tests do not run.

mod agent;
mod anthropic;
mod common;
mod endpoint;
mod google;
mod ollama;
mod openai;
mod openai_cloud;
mod semantic;
mod tools;

//! Text extraction from uploaded files. The pure parsers, the child-process
//! isolation and the sandbox live in `parla_server_extract` (re-exported here
//! so `crate::extract::X` paths are unchanged); only the job that stores the
//! text, which needs the server's state and store, stays in this crate.

pub use parla_server_extract::*;

pub mod job;

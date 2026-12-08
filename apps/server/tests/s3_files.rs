//! The files tests of `files.rs` (three-step upload, sniffing, limits,
//! ranges, deletion, quota, orphans) on the object-store blob store: every
//! server of a test in a module named `s3_*` runs on an in-process S3.

#[allow(clippy::duplicate_mod)]
#[path = "files.rs"]
mod files;

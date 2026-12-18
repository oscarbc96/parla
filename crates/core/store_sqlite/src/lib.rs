//! Encrypted SQLite (SQLCipher) backend: per-workspace databases, keys from a
//! `KeySource`, forward-only migrations and one writer thread (`parla-store`).

mod app_db;
mod conn;
mod emoji;
mod err;
mod free_space;
mod key;
mod migrate;
mod notify_prefs;
mod reminders;
mod retention;
mod schedules;
mod search;
mod store_impl;
mod thread;
mod vectors;

pub use free_space::{FREE_SPACE_CHECK_MS, FreeSpace, SystemFreeSpace};
pub use key::{CachingKeySource, DbId, Key, KeySource, MemoryKeySource, entry_url};
#[cfg(feature = "test-support")]
pub use search::fts_query;
pub use thread::{SqliteConfig, SqliteStore};

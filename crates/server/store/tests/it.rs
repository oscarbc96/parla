//! The integration tests of the storage layer: one binary, one module per file.

mod account_records;
mod actions;
mod app_exchange;
mod host_records;
mod pg_timeouts;
mod pg_writes;
mod reaction_order;
mod retention_restart;
mod schema_dump;
mod sessions_open;
mod sign_in_records;
mod statements;
mod storage_backends;
mod store_basic;
mod store_order;
mod store_replay;
mod wal_checkpoint;
mod ws_purge_batches;

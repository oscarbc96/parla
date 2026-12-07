//! Every `store::contract` case against `SqliteStore`.

use std::sync::Arc;

use domain::NoExtCodec;
use settings::WorkspaceKey;
use store_sqlite::{MemoryKeySource, SqliteConfig, SqliteStore};

/// The temp dir lives as long as the store.
struct Fixture {
    store: SqliteStore,
    _dir: tempfile::TempDir,
}

impl std::ops::Deref for Fixture {
    type Target = SqliteStore;
    fn deref(&self) -> &SqliteStore {
        &self.store
    }
}

async fn sqlite() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::start(
        SqliteConfig {
            dir: dir.path().to_path_buf(),
            cache_mb: 8,
        },
        Arc::new(MemoryKeySource::default()),
    );
    // The contract uses workspaces "a" and "b".
    for id in ["a", "b"] {
        store
            .open(&WorkspaceKey::new("fake", id), Arc::new(NoExtCodec))
            .await
            .unwrap();
    }
    Fixture { store, _dir: dir }
}

store::contract_tests!(#[tokio::test], sqlite);
store::vector_contract_tests!(#[tokio::test], sqlite);

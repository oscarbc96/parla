//! A store on a database of its own, deleted when the test ends.

use std::ops::Deref;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use domain::NoExtCodec;
use store_indexeddb::IdbStore;

static NEXT: AtomicU32 = AtomicU32::new(0);

/// A name no other test (or an earlier run of the same browser profile) uses.
pub fn unique_name(test: &str) -> String {
    format!(
        "parla-test-{test}-{}-{}",
        NEXT.fetch_add(1, Ordering::Relaxed),
        (js_sys::Math::random() * 1e9) as u64
    )
}

pub struct Fixture {
    store: Option<IdbStore>,
    name: String,
}

impl Deref for Fixture {
    type Target = IdbStore;
    fn deref(&self) -> &IdbStore {
        self.store.as_ref().expect("the store is open")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Closing first lets the deletion run at once; it is not awaited.
        drop(self.store.take());
        IdbStore::delete_database_detached(&self.name);
    }
}

pub async fn fresh() -> Fixture {
    let name = unique_name("contract");
    let store = IdbStore::open(&name, Arc::new(NoExtCodec))
        .await
        .expect("open the database");
    Fixture {
        store: Some(store),
        name,
    }
}

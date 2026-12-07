use std::sync::Arc;

use futures::future::BoxFuture;
use native::{IdentityStore, SecretStore, call_key_entry};
use settings::WorkspaceKey;
use zeroize::Zeroizing;

/// A store that cannot write (a locked keychain).
struct Locked;

impl SecretStore for Locked {
    fn load<'a>(
        &'a self,
        _: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        Box::pin(std::future::ready(Ok(None)))
    }
    fn save<'a>(&'a self, _: &'a WorkspaceKey, _: &'a [u8]) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Err("keychain locked".into())))
    }
    fn delete<'a>(&'a self, _: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(std::future::ready(Ok(())))
    }
}

#[tokio::test]
async fn a_key_the_store_cannot_keep_fails_the_join() {
    let ws = WorkspaceKey::new("native", "w1");
    let store = IdentityStore {
        secrets: Some((Arc::new(Locked), call_key_entry(&ws))),
    };
    // A new key every start would loop on the server's 409.
    assert!(store.load_or_create("d1").await.is_err());
}

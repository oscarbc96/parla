//! Removing a workspace: the stored sign-in goes first, and the account row
//! stays while the store refuses to delete it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use domain::ProviderFactory as _;
use futures::future::BoxFuture;
use native::{MemorySecrets, NativeFactory, SecretStore};
use settings::WorkspaceKey;
use zeroize::Zeroizing;

/// A store that can refuse a delete, and that reports a missing item as an
/// error, as some keychains do.
#[derive(Default)]
struct Refusing {
    inner: MemorySecrets,
    refuses: AtomicBool,
}

impl SecretStore for Refusing {
    fn load<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
    ) -> BoxFuture<'a, Result<Option<Zeroizing<Vec<u8>>>, String>> {
        self.inner.load(ws)
    }

    fn save<'a>(
        &'a self,
        ws: &'a WorkspaceKey,
        secret: &'a [u8],
    ) -> BoxFuture<'a, Result<(), String>> {
        self.inner.save(ws, secret)
    }

    fn delete<'a>(&'a self, ws: &'a WorkspaceKey) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            if self.refuses.load(Ordering::SeqCst) {
                return Err("refused".to_string());
            }
            if self.inner.load(ws).await?.is_none() {
                return Err("not found".to_string());
            }
            self.inner.delete(ws).await
        })
    }
}

fn key(id: &str) -> WorkspaceKey {
    WorkspaceKey::new("native", id)
}

/// `w1` and `w2`, both signed in.
async fn signed_in(dir: &Path) -> (NativeFactory, Arc<Refusing>) {
    let row = |id: &str| {
        serde_json::json!({
            "workspace": format!("native/{id}"), "name": "Example",
            "address": "example.com", "user_id": "u1"
        })
    };
    let index = dir.join("native_accounts.json");
    let rows = serde_json::json!({ "v": 1, "accounts": [row("w1"), row("w2")] });
    std::fs::write(&index, rows.to_string()).unwrap();
    let secrets = Arc::new(Refusing::default());
    for id in ["w1", "w2"] {
        secrets.save(&key(id), b"secret").await.unwrap();
    }
    let rt = tokio::runtime::Handle::current();
    let store: Arc<dyn SecretStore> = secrets.clone();
    (NativeFactory::stored(rt, index, store), secrets)
}

#[tokio::test]
async fn a_refused_delete_keeps_the_row_and_a_retry_removes_it() {
    let dir = tempfile::tempdir().unwrap();
    let (f, secrets) = signed_in(dir.path()).await;
    secrets.refuses.store(true, Ordering::SeqCst);
    assert!(f.remove(&key("w1")).await.is_err());
    assert_eq!(f.accounts(), [key("w1"), key("w2")]);
    assert!(secrets.load(&key("w1")).await.unwrap().is_some());

    secrets.refuses.store(false, Ordering::SeqCst);
    f.remove(&key("w1")).await.unwrap();
    assert_eq!(f.accounts(), [key("w2")]);
    assert!(secrets.load(&key("w1")).await.unwrap().is_none());
    assert!(secrets.load(&key("w2")).await.unwrap().is_some());
}

/// A sign-in that is already gone is deleted, whatever the store says.
#[tokio::test]
async fn a_missing_sign_in_counts_as_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let (f, secrets) = signed_in(dir.path()).await;
    f.delete_sign_in(&key("w1")).await.unwrap();
    assert!(secrets.load(&key("w1")).await.unwrap().is_none());
    assert_eq!(f.accounts(), [key("w1"), key("w2")], "only the sign-in");
    f.remove(&key("w1")).await.unwrap();
    assert_eq!(f.accounts(), [key("w2")]);
}

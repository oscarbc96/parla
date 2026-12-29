//! Items under the old name `parla://workspace/{id}` are deleted once and
//! never read; the account signs in again under the shared name.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;

use settings::WorkspaceKey;
use slack_api::{SessionCookie, XoxcToken};
use slack_auth::*;
use url::Url;

/// Records every call; `fail` makes each delete an error.
#[derive(Default)]
struct RecordingKeychain {
    items: RefCell<HashMap<String, (String, Vec<u8>)>>,
    calls: RefCell<Vec<String>>,
    fail: std::cell::Cell<bool>,
}

impl sign_in::Keychain for &RecordingKeychain {
    async fn read(&self, url: &str) -> Result<Option<(String, Vec<u8>)>, sign_in::KeychainError> {
        self.calls.borrow_mut().push(format!("read {url}"));
        Ok(self.items.borrow().get(url).cloned())
    }
    async fn write(
        &self,
        url: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), sign_in::KeychainError> {
        self.calls.borrow_mut().push(format!("write {url}"));
        self.items
            .borrow_mut()
            .insert(url.to_string(), (account.to_string(), secret.to_vec()));
        Ok(())
    }
    async fn delete(&self, url: &str) -> Result<(), sign_in::KeychainError> {
        self.calls.borrow_mut().push(format!("delete {url}"));
        if self.fail.get() {
            return Err(sign_in::KeychainError::Failed("locked".to_string()));
        }
        self.items.borrow_mut().remove(url);
        Ok(())
    }
}

impl RecordingKeychain {
    fn with_old_items(ids: &[&str]) -> Self {
        let k = Self::default();
        for id in ids {
            k.items.borrow_mut().insert(
                format!("parla://workspace/{id}"),
                ("U0000001".to_string(), b"old".to_vec()),
            );
        }
        k
    }

    async fn clean(&self, dir: &Path) -> Result<usize, AuthError> {
        remove_legacy_items(
            &dir.join("accounts.json"),
            &dir.join(LEGACY_MARKER),
            async |url| {
                sign_in::Keychain::delete(&self, &url)
                    .await
                    .map_err(|e| e.to_string())
            },
        )
        .await
    }

    fn take_calls(&self) -> Vec<String> {
        self.calls.take()
    }
}

fn index(dir: &Path, ids: &[&str]) {
    AccountIndex::update(&dir.join("accounts.json"), |idx| {
        for id in ids {
            idx.upsert(Account {
                workspace: WorkspaceKey::new("slack", *id),
                name: "Example".to_string(),
                url: Url::parse("https://example.slack.com/").unwrap(),
                user_id: "U0000001".to_string(),
                enterprise_id: None,
                enterprise_name: None,
                icon_url: None,
            });
        }
    })
    .unwrap();
}

#[tokio::test]
async fn old_items_are_deleted_once_and_never_read() {
    let dir = tempfile::tempdir().unwrap();
    index(dir.path(), &["T0000001", "T0000002"]);
    let k = RecordingKeychain::with_old_items(&["T0000001", "T0000002"]);

    assert_eq!(k.clean(dir.path()).await.unwrap(), 2);
    assert_eq!(
        k.take_calls(),
        [
            "delete parla://workspace/T0000001",
            "delete parla://workspace/T0000002"
        ]
    );
    assert!(k.items.borrow().is_empty());

    // The next start has nothing left to do.
    assert_eq!(k.clean(dir.path()).await.unwrap(), 0);
    assert!(k.take_calls().is_empty());
}

#[tokio::test]
async fn an_old_item_does_not_sign_the_account_in() {
    let dir = tempfile::tempdir().unwrap();
    index(dir.path(), &["T0000001"]);
    let k = RecordingKeychain::with_old_items(&["T0000001"]);
    let ws = WorkspaceKey::new("slack", "T0000001");
    let store = KeychainStore::new(&k);
    assert!(store.load(&ws).await.unwrap().is_none());

    // Signing in again uses the new name, which the cleanup leaves alone.
    store
        .save(&WorkspaceCredentials {
            workspace: ws.clone(),
            user_id: "U0000001".to_string(),
            url: Url::parse("https://example.slack.com/").unwrap(),
            token: XoxcToken::parse("xoxc-0000000001-0000000002-0000000003-aaaa").unwrap(),
            cookie: SessionCookie::parse("d=xoxd-synthetic%2Fcookie; d-s=1700000000").unwrap(),
        })
        .await
        .unwrap();
    k.clean(dir.path()).await.unwrap();
    assert!(store.load(&ws).await.unwrap().is_some());
    assert_eq!(
        k.items.borrow().keys().collect::<Vec<_>>(),
        ["parla://account/slack/T0000001"]
    );
    assert!(
        !k.take_calls()
            .contains(&"read parla://workspace/T0000001".to_string())
    );
}

#[tokio::test]
async fn a_failed_delete_is_tried_again_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    index(dir.path(), &["T0000001", "T0000002"]);
    let k = RecordingKeychain::with_old_items(&["T0000001", "T0000002"]);
    k.fail.set(true);
    let e = k.clean(dir.path()).await.unwrap_err().to_string();
    assert!(!e.contains("T0000001"), "no workspace id in the error: {e}");
    assert_eq!(
        k.take_calls().len(),
        2,
        "one failure does not stop the rest"
    );

    k.fail.set(false);
    assert_eq!(k.clean(dir.path()).await.unwrap(), 2);
    assert!(k.items.borrow().is_empty());
}

#[tokio::test]
async fn without_accounts_nothing_is_touched_or_written() {
    let dir = tempfile::tempdir().unwrap();
    let k = RecordingKeychain::default();
    assert_eq!(k.clean(dir.path()).await.unwrap(), 0);
    assert!(k.take_calls().is_empty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

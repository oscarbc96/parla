use std::collections::HashMap;
use std::sync::Mutex;

use futures::FutureExt;
use native::{KEYCHAIN_ACCOUNT, KeychainSecrets, SecretStore, keychain_url};
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use sign_in::{ImmediateKeychain, Keychain, KeychainError};

#[derive(Default)]
struct Memory {
    items: Mutex<HashMap<String, (String, Vec<u8>)>>,
    fail: bool,
    stall: bool,
}

impl Keychain for &'static Memory {
    async fn read(&self, url: &str) -> Result<Option<(String, Vec<u8>)>, KeychainError> {
        if self.stall {
            std::future::pending::<()>().await;
        }
        if self.fail {
            return Err(KeychainError::Failed("locked".into()));
        }
        Ok(self.items.lock().unwrap().get(url).cloned())
    }

    async fn write(&self, url: &str, account: &str, secret: &[u8]) -> Result<(), KeychainError> {
        if self.fail {
            return Err(KeychainError::Failed("locked".into()));
        }
        self.items
            .lock()
            .unwrap()
            .insert(url.into(), (account.into(), secret.to_vec()));
        Ok(())
    }

    async fn delete(&self, url: &str) -> Result<(), KeychainError> {
        self.items.lock().unwrap().remove(url);
        Ok(())
    }
}

impl ImmediateKeychain for &'static Memory {}

fn ws() -> WorkspaceKey {
    WorkspaceKey {
        provider: ProviderId("native".into()),
        id: WorkspaceId("acct1".into()),
    }
}

fn leak(m: Memory) -> &'static Memory {
    Box::leak(Box::new(m))
}

#[test]
fn secrets_round_trip_in_the_shared_entry_layout() {
    let mem = leak(Memory::default());
    let store = KeychainSecrets::new(mem);
    store
        .save(&ws(), b"s3cret")
        .now_or_never()
        .unwrap()
        .unwrap();
    assert_eq!(
        mem.items.lock().unwrap().get(&keychain_url(&ws())),
        Some(&(KEYCHAIN_ACCOUNT.to_string(), b"s3cret".to_vec()))
    );
    let loaded = store.load(&ws()).now_or_never().unwrap().unwrap();
    assert_eq!(
        loaded.as_deref().map(|v| v.as_slice()),
        Some(&b"s3cret"[..])
    );
    store.delete(&ws()).now_or_never().unwrap().unwrap();
    assert!(store.load(&ws()).now_or_never().unwrap().unwrap().is_none());
}

#[test]
fn keychain_failures_come_back_as_their_text() {
    let store = KeychainSecrets::new(leak(Memory {
        fail: true,
        ..Memory::default()
    }));
    assert_eq!(
        store.load(&ws()).now_or_never().unwrap().unwrap_err(),
        "locked"
    );
    assert_eq!(
        store.save(&ws(), b"x").now_or_never().unwrap().unwrap_err(),
        "locked"
    );
}

#[test]
fn a_keychain_that_does_not_answer_is_an_error_not_a_hang() {
    let store = KeychainSecrets::new(leak(Memory {
        stall: true,
        ..Memory::default()
    }));
    assert_eq!(
        store.load(&ws()).now_or_never().unwrap().unwrap_err(),
        "keychain did not answer"
    );
}

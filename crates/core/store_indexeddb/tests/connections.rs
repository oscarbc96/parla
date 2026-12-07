//! Opening and deleting with other connections around: a connection that does
//! not close blocks an upgrade or a delete, and the answer is an error, not a
//! hang; a connection that is told another tab upgrades closes itself.

use std::sync::Arc;

use domain::NoExtCodec;
use settings::WorkspaceKey;
use store::{Store, StoreError};
use store_indexeddb::schema::{STEPS, Step, Upgrade};
use store_indexeddb::{IdbStore, is_blocked, is_unavailable, map_open_js_error, request};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_test::wasm_bindgen_test;
use web_sys::{DomException, IdbDatabase, IdbFactory};

use crate::support::unique_name;

fn v2(u: &Upgrade<'_>) -> Result<(), StoreError> {
    u.create_store("added_in_v2")?;
    Ok(())
}

const TWO: &[Step] = &[STEPS[0], v2];

/// A connection that ignores `versionchange`, as an old build or a stuck tab.
async fn stubborn(name: &str) -> IdbDatabase {
    let factory: IdbFactory = js_sys::Reflect::get(&js_sys::global(), &"indexedDB".into())
        .unwrap()
        .unchecked_into();
    let req = factory.open(name).unwrap();
    request(Ok(req.into()))
        .unwrap()
        .await
        .unwrap()
        .unchecked_into()
}

fn dom(name: &str) -> JsValue {
    DomException::new_with_message_and_name("m", name)
        .unwrap()
        .into()
}

#[wasm_bindgen_test]
async fn a_second_connection_that_stays_open_blocks_a_delete() {
    let name = unique_name("conn-delete");
    drop(IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap());
    let held = stubborn(&name).await;
    let err = IdbStore::delete_database(&name)
        .await
        .err()
        .expect("blocked");
    assert!(is_blocked(&err), "{err:?}");
    // Once the other connection closes the deletion goes through.
    held.close();
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn an_upgrade_blocked_by_a_second_connection_answers_blocked_and_is_cancelled() {
    let name = unique_name("conn-upgrade-blocked");
    drop(IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap());
    let held = stubborn(&name).await;
    let err = IdbStore::open_with(&name, Arc::new(NoExtCodec), TWO)
        .await
        .err()
        .expect("blocked");
    assert!(is_blocked(&err), "{err:?}");
    held.close();
    // The cancelled upgrade never committed version 2.
    let s = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    assert_eq!(s.schema_version(), 1);
    drop(s);
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
async fn an_upgrade_in_a_second_connection_closes_the_first() {
    let name = unique_name("conn-upgrade");
    let first = IdbStore::open(&name, Arc::new(NoExtCodec)).await.unwrap();
    // Another tab upgrades: the first connection closes, the upgrade is not blocked.
    let second = IdbStore::open_with(&name, Arc::new(NoExtCodec), TWO)
        .await
        .unwrap();
    assert_eq!(second.schema_version(), 2);
    let err = first
        .conversations(&WorkspaceKey::new("fake", "w1"))
        .await
        .err()
        .expect("closed");
    assert_eq!(err, StoreError::Closed);
    drop((first, second));
    IdbStore::delete_database(&name).await.unwrap();
}

#[wasm_bindgen_test]
fn no_usable_indexeddb_is_unavailable_not_closed() {
    for n in ["InvalidStateError", "SecurityError", "UnknownError"] {
        let e = map_open_js_error(&dom(n));
        assert!(is_unavailable(&e), "{n}: {e:?}");
        assert_ne!(e, StoreError::Closed);
    }
    assert!(matches!(
        map_open_js_error(&dom("VersionError")),
        StoreError::Migration(_)
    ));
}

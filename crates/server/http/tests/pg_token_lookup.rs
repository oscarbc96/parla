//! A token the store cannot look up is a server error, never a refused token:
//! clients end the session on a `401` (`PARLA_TEST_POSTGRES_URL`).

use std::sync::atomic::Ordering;

use server_http::store::StorageBackend;
use test_support as common;

use common::adm::pat_client;
use common::auth::start_with;
use common::pg::{TempDb, through_proxy};

/// Short limits an operator writes in the connection string.
const SHORT: &str = "connect_timeout=2&options=-c%20statement_timeout%3D2000\
%20-c%20idle_in_transaction_session_timeout%3D2000";

#[tokio::test(flavor = "multi_thread")]
async fn a_token_lookup_without_an_answer_is_a_server_error_not_an_ended_session() {
    let Some(db) = TempDb::create() else { return };
    let (cfg, net) = through_proxy(&db, SHORT);
    let srv = start_with(move |c| {
        c.actions.token_use = false;
        c.storage.backend = StorageBackend::Postgres;
        c.storage.postgres = Some(cfg);
    })
    .await;
    let alice = srv.client("alice").await;
    let (token, _) = pat_client(&srv, &alice, &["users_read"]).await;
    token.get("/v1/session").await.expect(200);
    srv.stranger().get("/v1/session").await.expect(401);
    net.down.store(true, Ordering::SeqCst);
    token.get("/v1/session").await.expect(503);
}

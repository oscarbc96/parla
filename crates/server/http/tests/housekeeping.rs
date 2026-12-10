//! Fallback: unknown paths under implemented families are plain 404s.

use test_support as common;

use common::http::TestServer;
use protocol::ErrorCode;

#[tokio::test]
async fn unknown_paths_under_implemented_families_are_not_found() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    for path in [
        "/v1/me/nothing-here",
        "/v1/devices/x/y/z",
        "/v1/permalinks/a/b/c",
        "/v1/admin/nothing-here",
    ] {
        a.get(path).await.expect_error(404, ErrorCode::NotFound);
    }
    for rest in [
        "/calls/a/b/c",
        "/admin/nothing-here",
        "/conversations/x/calls/y",
    ] {
        a.get(&a.wpath(rest))
            .await
            .expect_error(404, ErrorCode::NotFound);
    }
}

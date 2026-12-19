//! An upload from memory sends what an upload from a file sends, and the
//! download to memory refuses a body over the cap, against a mock server.

use std::sync::Arc;

use domain::{ChatProvider, ClientMsgId, ConversationId, ProviderFactory as _, Upload};
use native::{NativeAccount, NativeFactory};
use serde_json::json;
use settings::WorkspaceKey;
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

const BODY: &[u8] = b"hello from memory";

fn file(id: &str) -> serde_json::Value {
    json!({"id": id, "name": "notes.txt", "mime": "text/plain", "size": BODY.len(),
           "url": "/v1/files/f1/raw"})
}

async fn server() -> MockServer {
    let s = MockServer::start().await;
    let uri = s.uri();
    let get = |p: &'static str, body: serde_json::Value| {
        Mock::given(method("GET"))
            .and(path(p))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
    };
    get(
        "/.well-known/parla",
        json!({
            "protocol": {"versions": [1], "preferred": 1},
            "server": {"name": "s", "version": "0"},
            "organisation": {"id": "o", "name": "O"},
            "api_url": uri, "events_url": uri.replace("http", "ws"),
            "auth": {"issuer": uri, "client_id": "parla-desktop"}
        }),
    )
    .mount(&s)
    .await;
    get(
        "/v1/session",
        json!({"user": {"id": "u1", "handle": "ana"}, "device_id": "d1",
               "workspaces": [{"id": "w1", "name": "Acme"}]}),
    )
    .mount(&s)
    .await;
    Mock::given(method("GET"))
        .and(path_regex(r"^/v1/workspaces/w1/bootstrap$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "self": "u1", "workspace": {"id": "w1", "name": "Acme"},
            "epoch": "e", "seq": 0
        })))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path_regex(r"^/v1/workspaces/w1/files$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "file": file("f1"),
            "upload": {"url": format!("{uri}/blob/f1"), "method": "PUT", "headers": {}}
        })))
        .mount(&s)
        .await;
    Mock::given(method("PUT"))
        .and(path("/blob/f1"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path_regex(r"^/v1/workspaces/w1/files/f1/complete$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(file("f1")))
        .mount(&s)
        .await;
    Mock::given(method("POST"))
        .and(path_regex(r"^/v1/workspaces/w1/conversations/c1/messages$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "conversation": "c1", "ts": 1_000_000, "author": "u1", "files": [file("f1")]
        })))
        .mount(&s)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/files/f1/raw"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(BODY))
        .mount(&s)
        .await;
    s
}

async fn provider(s: &MockServer) -> Arc<dyn ChatProvider> {
    let key = WorkspaceKey::new("native", "w1");
    let a = NativeAccount::with_token(key.clone(), s.uri(), "tok".repeat(11));
    NativeFactory::new(tokio::runtime::Handle::current(), vec![a])
        .start(&key)
        .await
        .expect("provider starts")
}

/// The request bodies of the upload steps, in order: create, bytes, complete, post.
async fn bodies(s: &MockServer) -> Vec<(String, Vec<u8>)> {
    s.received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter(|r| r.method.as_str() != "GET")
        .map(|r| (format!("{} {}", r.method, r.url.path()), r.body))
        .collect()
}

async fn send(p: &dyn ChatProvider, up: Upload) {
    let m = p
        .upload(
            &ConversationId("c1".into()),
            None,
            vec![up],
            None,
            ClientMsgId("cm".into()),
        )
        .await
        .unwrap();
    assert_eq!(m.files.len(), 1);
}

#[tokio::test]
async fn an_upload_from_bytes_sends_what_an_upload_from_a_path_sends() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("notes.txt");
    std::fs::write(&src, BODY).unwrap();

    let a = server().await;
    let pa = provider(&a).await;
    send(
        &*pa,
        Upload::from_path(&src, "notes.txt", "text/plain", BODY.len() as u64),
    )
    .await;

    let b = server().await;
    let pb = provider(&b).await;
    send(
        &*pb,
        Upload::from_bytes(BODY.to_vec(), "notes.txt", "text/plain"),
    )
    .await;

    let (from_path, from_bytes) = (bodies(&a).await, bodies(&b).await);
    assert_eq!(from_path.len(), 4, "{from_path:?}");
    let put = from_bytes
        .iter()
        .find(|(k, _)| k == "PUT /blob/f1")
        .unwrap();
    assert_eq!(put.1, BODY);
    // The chain of requests, and every body of it, is the same.
    assert_eq!(from_path, from_bytes);
}

#[tokio::test]
async fn a_download_to_bytes_returns_the_body_and_refuses_one_over_the_cap() {
    let s = server().await;
    let p = provider(&s).await;
    let url = domain::RemoteUrl(format!("{}/v1/files/f1/raw", s.uri()).into());
    assert_eq!(p.fetch(&url, 1024).await.unwrap(), BODY);
    assert_eq!(
        p.fetch(&url, 5).await,
        Err(domain::ProviderError::TooLarge),
        "the cap holds, as the too-large error"
    );
}

#[tokio::test]
async fn a_chunked_download_without_a_length_is_cut_off_at_the_cap() {
    const BIG: &[u8] = b"0123456789abcdefghij";
    let s = server().await;
    // No Content-Length: the body is announced as chunked, so only the bytes
    // read can refuse it.
    Mock::given(method("GET"))
        .and(path("/v1/files/f2/raw"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("transfer-encoding", "chunked")
                .set_body_bytes(BIG),
        )
        .mount(&s)
        .await;
    let url = format!("{}/v1/files/f2/raw", s.uri());
    let probe = reqwest::get(&url).await.unwrap();
    assert_eq!(probe.content_length(), None, "the response has no length");
    let p = provider(&s).await;
    let url = domain::RemoteUrl(url.into());
    assert_eq!(p.fetch(&url, 1024).await.unwrap(), BIG);
    assert_eq!(
        p.fetch(&url, 5).await,
        Err(domain::ProviderError::TooLarge),
        "the cap holds on the bytes"
    );
}

/// Deleting an uploaded file is `DELETE /files/{id}` of the workspace; a
/// refusal comes back as an error and nothing else is called.
#[tokio::test]
async fn delete_file_calls_the_files_route_and_reports_a_refusal() {
    let s = server().await;
    Mock::given(method("DELETE"))
        .and(path("/v1/workspaces/w1/files/f9"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&s)
        .await;
    Mock::given(method("DELETE"))
        .and(path("/v1/workspaces/w1/files/f8"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "code": "forbidden", "message": "Not your file."
        })))
        .expect(1)
        .mount(&s)
        .await;
    let p = provider(&s).await;
    p.delete_file(&domain::FileId("f9".into())).await.unwrap();
    assert!(p.delete_file(&domain::FileId("f8".into())).await.is_err());
}

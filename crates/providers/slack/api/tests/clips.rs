//! The clip upload flow of the 2026-12-15 web-client capture: `files.getUploadURL`
//! (with `subtype`), a multipart POST with field `file`, `files.completeUpload`,
//! then one `files.share` (fixtures/clips).

use std::sync::Arc;
use std::time::Duration;

use slack_api::{
    ApiError, ClientConfig, ClipFile, FileHosts, SessionCookie, UploadContent, WebClient, XoxcToken,
};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/clips/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn client_for(api: &MockServer, hosts: &[&MockServer]) -> WebClient {
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&api.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    let mut fh = FileHosts::default();
    for h in hosts {
        fh = fh.with_test_authority(&h.address().to_string());
    }
    cfg.file_hosts = fh;
    WebClient::new(
        cfg,
        XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    )
    .unwrap()
}

fn json(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body, "application/json")
}

fn has(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}\r\n"))
}

fn lacks(req: &Request, name: &str) -> bool {
    !String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\""))
}

fn clip<'a>(bytes: &'a Arc<[u8]>) -> ClipFile<'a> {
    ClipFile {
        content: UploadContent::Bytes(bytes),
        name: "clip.mp4",
        mime: "video/mp4",
        subtype: Some("slack_video"),
    }
}

async fn mount_flow(api: &MockServer, files: &MockServer, in_thread: bool) {
    let upload_url = format!("{}/upload/v1/EXAMPLE", files.uri());
    Mock::given(method("POST"))
        .and(path("/api/files.getUploadURL"))
        .and(|r: &Request| {
            has(r, "filename", "clip.mp4")
                && has(r, "length", "5")
                && has(r, "subtype", "slack_video")
        })
        .respond_with(json(fixture("get_upload_url.json").replace(
            "https://files.example.test/upload/v1/EXAMPLEUPLOADTOKEN",
            &upload_url,
        )))
        .expect(1)
        .mount(api)
        .await;
    Mock::given(method("POST"))
        .and(path("/upload/v1/EXAMPLE"))
        .and(|r: &Request| {
            let body = String::from_utf8_lossy(&r.body);
            let ct = r
                .headers
                .get("content-type")
                .map(|v| v.to_str().unwrap_or_default().to_string())
                .unwrap_or_default();
            ct.starts_with("multipart/form-data")
                && body.contains("name=\"file\"; filename=\"clip.mp4\"")
                && body.contains("hello")
                && r.headers.get("cookie").is_none()
                && r.headers.get("authorization").is_none()
        })
        .respond_with(ResponseTemplate::new(200).set_body_string("OK - 5"))
        .expect(1)
        .mount(files)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.completeUpload"))
        .and(|r: &Request| {
            let body = String::from_utf8_lossy(&r.body);
            body.contains("name=\"files\"")
                && body.contains(r#""id":"F0000001""#)
                && body.contains(r#""title":"clip.mp4""#)
                && body.contains(r#""subtype":"slack_video""#)
        })
        .respond_with(json(fixture("complete_upload.json")))
        .expect(1)
        .mount(api)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.share"))
        .and(move |r: &Request| {
            has(r, "files", "F0000001")
                && has(r, "channel", "C0000001")
                && has(r, "broadcast", "false")
                && has(r, "client_msg_id", "cm-1")
                && has(r, "unfurl", "[]")
                && has(r, "blocks", CAPTION)
                && if in_thread {
                    has(r, "thread_ts", "1794500000.000100")
                } else {
                    lacks(r, "thread_ts")
                }
        })
        .respond_with(json(fixture("share.json")))
        .expect(1)
        .mount(api)
        .await;
}

/// The caption as the web client sends it: one `rich_text` section.
const CAPTION: &str = r#"[{"type":"rich_text","elements":[{"type":"rich_text_section","elements":[{"type":"text","text":"clip notes"}]}]}]"#;

#[tokio::test]
async fn clip_upload_runs_the_four_calls_and_returns_the_share_ts() {
    let (api, files) = (MockServer::start().await, MockServer::start().await);
    mount_flow(&api, &files, false).await;
    let bytes: Arc<[u8]> = Arc::from(&b"hello"[..]);
    let out = client_for(&api, &[&files])
        .upload_clips("C0000001", None, &[clip(&bytes)], Some(CAPTION), "cm-1")
        .await
        .unwrap();
    assert_eq!(out.ts, "1794500969.628009");
    assert_eq!(out.file_ids, ["F0000001"]);
    let order: Vec<String> = api
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|r| r.url.path().to_string())
        .collect();
    assert_eq!(
        order,
        [
            "/api/files.getUploadURL",
            "/api/files.completeUpload",
            "/api/files.share"
        ]
    );
}

#[tokio::test]
async fn clip_in_a_thread_sends_thread_ts() {
    let (api, files) = (MockServer::start().await, MockServer::start().await);
    mount_flow(&api, &files, true).await;
    let bytes: Arc<[u8]> = Arc::from(&b"hello"[..]);
    client_for(&api, &[&files])
        .upload_clips(
            "C0000001",
            Some("1794500000.000100"),
            &[clip(&bytes)],
            Some(CAPTION),
            "cm-1",
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn plain_file_in_a_clip_batch_carries_no_subtype() {
    let (api, files) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("POST"))
        .and(path("/api/files.getUploadURL"))
        .and(|r: &Request| has(r, "filename", "a.txt") && lacks(r, "subtype"))
        .respond_with(json(fixture("get_upload_url.json").replace(
            "https://files.example.test/upload/v1/EXAMPLEUPLOADTOKEN",
            &format!("{}/u", files.uri()),
        )))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("POST"))
        .and(path("/u"))
        .respond_with(ResponseTemplate::new(200).set_body_string("OK - 5"))
        .mount(&files)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.completeUpload"))
        .and(|r: &Request| !String::from_utf8_lossy(&r.body).contains("subtype"))
        .respond_with(json(fixture("complete_upload.json")))
        .expect(1)
        .mount(&api)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.share"))
        .respond_with(json(fixture("share.json")))
        .mount(&api)
        .await;
    let bytes: Arc<[u8]> = Arc::from(&b"hello"[..]);
    let plain = ClipFile {
        content: UploadContent::Bytes(&bytes),
        name: "a.txt",
        mime: "text/plain",
        subtype: None,
    };
    client_for(&api, &[&files])
        .upload_clips("C0000001", None, &[plain], None, "cm-1")
        .await
        .unwrap();
}

#[tokio::test]
async fn upload_url_on_a_foreign_host_is_refused_and_never_contacted() {
    let (api, evil) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("POST"))
        .and(path("/api/files.getUploadURL"))
        .respond_with(json(fixture("get_upload_url.json").replace(
            "https://files.example.test/upload/v1/EXAMPLEUPLOADTOKEN",
            &format!("{}/steal", evil.uri()),
        )))
        .mount(&api)
        .await;
    let bytes: Arc<[u8]> = Arc::from(&b"hello"[..]);
    let err = client_for(&api, &[])
        .upload_clips("C0000001", None, &[clip(&bytes)], None, "cm-1")
        .await
        .unwrap_err();
    assert!(matches!(err, ApiError::ForeignHost), "{err:?}");
    assert!(evil.received_requests().await.unwrap().is_empty());
}

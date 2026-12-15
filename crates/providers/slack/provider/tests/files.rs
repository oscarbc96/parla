//! Files: mapping, refresh on file events, host-checked download, upload.

use std::sync::Arc;
use std::time::Duration;

use domain::{
    ChatProvider, ClientMsgId, ConversationId, FileKind, ProviderError, ProviderEvent, RemoteUrl,
    Upload,
};
use futures::StreamExt;
use futures::stream::BoxStream;
use settings::{ProviderId, WorkspaceId, WorkspaceKey};
use slack::{SlackProvider, WsOptions, map_file};
use slack_api::{ClientConfig, SessionCookie, XoxcToken};
use slack_auth::WorkspaceCredentials;
use slack_realtime::fake_server::{FakeServer, Script, Step};
use url::Url;
use wiremock::matchers::{header_exists, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/../api/tests/fixtures/files/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn api_file(name: &str) -> slack_api::File {
    let v: serde_json::Value = serde_json::from_str(&fixture(name)).unwrap();
    serde_json::from_value(v["file"].clone()).unwrap()
}

fn json(body: &str) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(body.to_string(), "application/json")
}

fn creds(server: &MockServer) -> WorkspaceCredentials {
    WorkspaceCredentials {
        workspace: WorkspaceKey {
            provider: ProviderId("slack".into()),
            id: WorkspaceId("T0000001".into()),
        },
        user_id: "U0000001".into(),
        url: Url::parse(&server.uri()).unwrap(),
        token: XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        cookie: SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    }
}

fn cfg(server: &MockServer, hosts: &[&MockServer]) -> ClientConfig {
    let mut c = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    c.timeout = Duration::from_secs(5);
    c.retry_base_delay = Duration::from_millis(10);
    for h in hosts {
        c.file_hosts = c
            .file_hosts
            .clone()
            .with_test_authority(&h.address().to_string());
    }
    c
}

fn ws(server: Option<&FakeServer>) -> WsOptions {
    WsOptions {
        base: server.map(FakeServer::url),
        conn: Some(Arc::new(|c: &mut slack_realtime::conn::ConnConfig| {
            c.backoff_min = Duration::from_millis(10);
            c.backoff_max = Duration::from_millis(20);
        })),
    }
}

async fn base_mocks(server: &MockServer) {
    for (p, body) in [
        (
            "client.shouldReload",
            r#"{"ok":true,"should_reload":false,"recommended_version":"1794525555.123"}"#,
        ),
        (
            "auth.test",
            r#"{"ok":true,"url":"https://example.slack.com/","team":"Example","user":"alice","team_id":"T0000001","user_id":"U0000001"}"#,
        ),
        (
            "client.userBoot",
            r#"{"ok":true,"self":{"id":"U0000001","name":"alice"},"team":{"id":"T0000001","name":"Example","domain":"example","url":"https://app.slack.com/"},"channels":[{"id":"C1","name":"general","is_channel":true,"is_member":true}],"ims":[]}"#,
        ),
        (
            "users.list",
            r#"{"ok":true,"members":[],"response_metadata":{"next_cursor":""}}"#,
        ),
    ] {
        Mock::given(method("POST"))
            .and(path(format!("/api/{p}")))
            .respond_with(json(body))
            .mount(server)
            .await;
    }
}

/// Next event within 10 s.
async fn next(s: &mut BoxStream<'static, ProviderEvent>) -> ProviderEvent {
    tokio::time::timeout(Duration::from_secs(10), s.next())
        .await
        .expect("event in time")
        .expect("stream open")
}

#[test]
fn map_file_kinds_and_renditions() {
    let img = map_file(&api_file("info_image.json"));
    assert_eq!(img.kind, FileKind::Image);
    assert_eq!(&*img.id.0, "F0000001");
    assert_eq!(img.thumbs.len(), 4);
    assert_eq!(img.best_thumb(400).unwrap().width, 480);
    let anim = img.best_animated(360).expect("the animated rendition");
    assert_eq!((anim.width, anim.height), (360, 240));
    assert!(anim.url.0.ends_with("photo_360.gif"));
    assert!(img.download.as_ref().unwrap().0.contains("/download/"));
    assert!(img.video.is_none() && !img.tombstone);

    let pdf = map_file(&api_file("info_pdf.json"));
    assert_eq!(pdf.kind, FileKind::Pdf);
    assert_eq!(pdf.thumbs.len(), 1);
    assert!(pdf.animated.is_empty());

    let snip = map_file(&api_file("info_snippet.json"));
    assert_eq!(snip.kind, FileKind::Snippet);
    assert_eq!(snip.preview.as_deref(), Some("fn main() {}\n"));
    assert_eq!(
        snip.lines,
        Some(9),
        "total lines of the file, not of the preview"
    );
    // Without `lines`, the preview's lines plus `lines_more` are the whole file.
    let mut more = api_file("info_snippet.json");
    more.lines = None;
    more.lines_more = Some(8);
    assert_eq!(map_file(&more).lines, Some(9));

    let clip = map_file(&api_file("info_clip.json"));
    assert_eq!(clip.kind, FileKind::Video);
    let v = clip.video.unwrap();
    assert!(v.mp4_low.is_some() && v.mp4.is_some());
    assert_eq!(v.duration_ms, Some(3200));
    assert!(v.vtt.as_ref().is_some_and(|u| u.0.ends_with("clip.vtt")));
    assert_eq!(v.poster.unwrap().width, 1280);

    // Empty mimetype and filetype: the subtype decides.
    let audio = map_file(&api_file("info_audio_clip.json"));
    assert_eq!(audio.kind, FileKind::Audio);
    assert!(!audio.mime.is_empty());

    assert!(map_file(&api_file("info_tombstone.json")).tombstone);
}

#[tokio::test]
async fn messages_carry_files_and_file_change_refreshes() {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/client.counts"))
        .respond_with(json(r#"{"ok":true,"channels":[],"mpims":[],"ims":[]}"#))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.info"))
        .respond_with(json(&fixture("info_clip.json")))
        .expect(1)
        .mount(&server)
        .await;
    let msg = r#"{"type":"message","channel":"C1","user":"U0000002","text":"","ts":"1700000001.000100","files":[{"id":"F0000004","name":"Video clip.mp4","subtype":"slack_video","mimetype":"video/mp4","mode":"hosted"}]}"#;
    let ws_server = FakeServer::start(vec![Script {
        steps: vec![
            Step::Send(r#"{"type":"hello"}"#.into()),
            Step::Send(msg.into()),
            Step::Send(r#"{"type":"file_change","file_id":"F0000004"}"#.into()),
        ],
        ..Script::default()
    }])
    .await;
    let p = SlackProvider::start_with(
        creds(&server),
        cfg(&server, &[]),
        ws(Some(&ws_server)),
        &tokio::runtime::Handle::current(),
    );
    let mut ev = p.events();
    let mut posted = None;
    for _ in 0..30 {
        if let ProviderEvent::MessagePosted(m) = next(&mut ev).await {
            posted = Some(m);
            break;
        }
    }
    let posted = posted.expect("message posted");
    assert_eq!(posted.files.len(), 1);
    assert!(posted.files[0].video.is_none());
    // Only the file travels: never a whole (possibly stale) message.
    let mut changed = None;
    for _ in 0..30 {
        match next(&mut ev).await {
            ProviderEvent::FileChanged(f) => {
                changed = Some(f);
                break;
            }
            ProviderEvent::MessageUpdated(_) => {
                panic!("a file change must not replace the message")
            }
            _ => {}
        }
    }
    let changed = changed.expect("file changed");
    assert_eq!(changed.id, posted.files[0].id);
    let v = changed.video.as_ref().expect("renditions after refresh");
    assert!(v.mp4_low.is_some());
}

#[tokio::test]
async fn download_only_from_file_hosts_with_cookie() {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    let files = MockServer::start().await;
    let evil = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/f"))
        .and(header_exists("cookie"))
        .and(header_exists("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(&b"payload"[..]))
        .mount(&files)
        .await;
    let ws_server = FakeServer::start(vec![]).await;
    let p = SlackProvider::start_with(
        creds(&server),
        cfg(&server, &[&files]),
        ws(Some(&ws_server)),
        &tokio::runtime::Handle::current(),
    );
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("out");
    let n = p
        .download(&RemoteUrl(format!("{}/f", files.uri()).into()), &dest)
        .await
        .unwrap();
    assert_eq!(n, 7);
    let got = p
        .fetch(&RemoteUrl(format!("{}/f", files.uri()).into()), 100)
        .await
        .unwrap();
    assert_eq!(got, b"payload");
    let e = p
        .fetch(&RemoteUrl(format!("{}/f", files.uri()).into()), 3)
        .await
        .unwrap_err();
    assert_eq!(e, ProviderError::TooLarge, "over the limit is too large");

    // A host that is not allowed is refused and never contacted.
    let bad = RemoteUrl(format!("{}/f", evil.uri()).into());
    let e = p.download(&bad, &dir.path().join("bad")).await.unwrap_err();
    assert!(matches!(e, ProviderError::Localized(_)), "{e:?}");
    let e = p.fetch(&bad, 10).await.unwrap_err();
    assert!(matches!(e, ProviderError::Localized(_)), "{e:?}");
    assert!(evil.received_requests().await.unwrap().is_empty());
    assert!(!dir.path().join("bad").exists());
}

#[tokio::test]
async fn upload_shares_files_and_returns_the_message() {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    let files = MockServer::start().await;
    let upload_url = format!("{}/upload/v1/EXAMPLE", files.uri());
    Mock::given(method("POST"))
        .and(path("/api/files.getUploadURLExternal"))
        .respond_with(json(&fixture("get_upload_url.json").replace(
            "https://files.example.test/upload/v1/EXAMPLEUPLOADTOKEN",
            &upload_url,
        )))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/upload/v1/EXAMPLE"))
        .respond_with(ResponseTemplate::new(200))
        .mount(&files)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.completeUploadExternal"))
        .and(|r: &Request| String::from_utf8_lossy(&r.body).contains("C1"))
        .respond_with(json(&fixture("complete_upload.json")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.info"))
        .respond_with(json(&fixture("info_image.json").replace("C0000001", "C1")))
        .mount(&server)
        .await;
    let ws_server = FakeServer::start(vec![]).await;
    let p = SlackProvider::start_with(
        creds(&server),
        cfg(&server, &[&files]),
        ws(Some(&ws_server)),
        &tokio::runtime::Handle::current(),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("photo.png");
    std::fs::write(&path, b"hello").unwrap();
    let m = p
        .upload(
            &ConversationId("C1".into()),
            None,
            vec![Upload {
                source: domain::UploadSource::Path(path),
                name: "photo.png".into(),
                mime: "image/png".into(),
                size: 5,
                filetype: None,
                clip: None,
            }],
            Some("look"),
            ClientMsgId("cm1".into()),
        )
        .await
        .unwrap();
    assert_eq!(&*m.id.ts.0, "1794500969.628009");
    assert_eq!(&*m.id.conversation.0, "C1");
    assert_eq!(m.files.len(), 1);
    assert_eq!(m.files[0].kind, FileKind::Image);
    assert_eq!(&*m.text, "look");
    assert_eq!(m.client_msg_id.as_ref().unwrap().0.as_ref(), "cm1");
}

#[tokio::test]
async fn clip_upload_uses_the_clip_flow_and_takes_the_ts_from_the_share() {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    let files = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/files.getUploadURL"))
        .and(|r: &Request| String::from_utf8_lossy(&r.body).contains("slack_audio"))
        .respond_with(json(
            &r#"{"ok":true,"file":"F0000001","upload_url":"UPLOAD"}"#
                .replace("UPLOAD", &format!("{}/u", files.uri())),
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/u"))
        .respond_with(ResponseTemplate::new(200).set_body_string("OK - 3"))
        .mount(&files)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.completeUpload"))
        .respond_with(json(
            r#"{"ok":true,"files":[{"id":"F0000001","title":"clip.m4a"}]}"#,
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.share"))
        .and(|r: &Request| {
            let b = String::from_utf8_lossy(&r.body);
            b.contains("C1") && b.contains("cm1") && b.contains("rich_text")
        })
        .respond_with(json(r#"{"ok":true,"file_msg_ts":"1794500999.000100"}"#))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/files.info"))
        .respond_with(json(&fixture("info_image.json")))
        .mount(&server)
        .await;
    let ws_server = FakeServer::start(vec![]).await;
    let p = SlackProvider::start_with(
        creds(&server),
        cfg(&server, &[&files]),
        ws(Some(&ws_server)),
        &tokio::runtime::Handle::current(),
    );
    let m = p
        .upload(
            &ConversationId("C1".into()),
            None,
            vec![
                Upload::from_bytes(&b"m4a"[..], "clip.m4a", "audio/mp4")
                    .with_clip(domain::ClipKind::Audio),
            ],
            Some("notes"),
            ClientMsgId("cm1".into()),
        )
        .await
        .unwrap();
    assert_eq!(&*m.id.ts.0, "1794500999.000100");
    assert_eq!(&*m.text, "notes");
    assert_eq!(m.files.len(), 1);
    assert_eq!(m.client_msg_id.as_ref().unwrap().0.as_ref(), "cm1");
    // The External flow is not touched for a clip.
    let hit_external = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .any(|r| r.url.path().contains("External"));
    assert!(!hit_external);
}

fn canvas_info(download: &str) -> String {
    serde_json::json!({
        "ok": true,
        "file": {
            "id": "F0000001",
            "name": "Name 5",
            "title": "Lorem canvas",
            "filetype": "quip",
            "mimetype": "application/vnd.slack-docs",
            "mode": "quip",
            "url_private_download": download,
            "permalink": "https://files.example.test/file/1"
        }
    })
    .to_string()
}

#[test]
fn quip_and_canvas_files_are_canvases() {
    let mut f: slack_api::File = serde_json::from_value(serde_json::json!({
        "id": "F1", "filetype": "quip", "mimetype": "application/vnd.slack-docs"
    }))
    .unwrap();
    assert_eq!(map_file(&f).kind, FileKind::Canvas);
    f.filetype = Some("canvas".into());
    f.mimetype = None;
    assert_eq!(map_file(&f).kind, FileKind::Canvas);
}

#[tokio::test]
async fn canvas_reads_the_html_download() {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    let files = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/files.info"))
        .respond_with(json(&canvas_info(&format!("{}/dl/canvas", files.uri()))))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/dl/canvas"))
        .and(header_exists("cookie"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            "<div class=\"quip-canvas-content\"><h1>Hi</h1><p class=\"line\">there</p></div>",
            "text/html; charset=utf-8",
        ))
        .expect(1)
        .mount(&files)
        .await;
    let ws_server = FakeServer::start(vec![]).await;
    let p = SlackProvider::start_with(
        creds(&server),
        cfg(&server, &[&files]),
        ws(Some(&ws_server)),
        &tokio::runtime::Handle::current(),
    );
    let c = p.canvas(&domain::FileId("F0000001".into())).await.unwrap();
    assert_eq!(&*c.id.0, "F0000001");
    assert_eq!(&*c.title, "Lorem canvas");
    assert_eq!(
        c.web_url.as_deref(),
        Some("https://files.example.test/file/1")
    );
    assert_eq!(c.body.plain_text(), "Hi\nthere");
    assert!(matches!(c.body.blocks[0], domain::Block::Heading(_)));
}

#[tokio::test]
async fn conversation_canvas_reads_channel_properties() {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    let capture: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(format!(
            "{}/../api/tests/fixtures/canvas/conversations.info.json",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap(),
    )
    .unwrap();
    Mock::given(method("POST"))
        .and(path("/api/conversations.info"))
        .respond_with(json(&capture["response"]["body"]["json"].to_string()))
        .mount(&server)
        .await;
    let ws_server = FakeServer::start(vec![]).await;
    let p = SlackProvider::start_with(
        creds(&server),
        cfg(&server, &[]),
        ws(Some(&ws_server)),
        &tokio::runtime::Handle::current(),
    );
    let id = p
        .conversation_canvas(&ConversationId("C0000001".into()))
        .await
        .unwrap();
    assert_eq!(id, Some(domain::FileId("F0000001".into())));
}

#[tokio::test]
async fn delete_file_calls_files_delete_and_is_a_capability() {
    let server = MockServer::start().await;
    base_mocks(&server).await;
    Mock::given(method("POST"))
        .and(path("/api/files.delete"))
        .and(|r: &Request| {
            String::from_utf8_lossy(&r.body).contains("name=\"file\"\r\n\r\nF0000004")
        })
        .respond_with(json(r#"{"ok":true}"#))
        .expect(1)
        .mount(&server)
        .await;
    let ws_server = FakeServer::start(vec![]).await;
    let p = SlackProvider::start_with(
        creds(&server),
        cfg(&server, &[]),
        ws(Some(&ws_server)),
        &tokio::runtime::Handle::current(),
    );
    assert!(p.capabilities().delete_files);
    p.delete_file(&domain::FileId("F0000004".into()))
        .await
        .unwrap();
}

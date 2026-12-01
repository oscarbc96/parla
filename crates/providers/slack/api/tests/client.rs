use std::time::Duration;

use slack_api::{
    ApiError, AuthTest, ClientConfig, Priority, SessionCookie, WebClient, XoxcToken, method,
};
use url::Url;
use wiremock::matchers::{method as http_method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

const TOKEN: &str = "xoxc-1-2-3-abcdef";
const COOKIE: &str = "xoxd-secretcookie%2Fvalue";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/auth/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn config(server: &MockServer) -> ClientConfig {
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    cfg
}

fn client(cfg: ClientConfig) -> WebClient {
    WebClient::new(
        cfg,
        XoxcToken::parse(TOKEN).unwrap(),
        SessionCookie::parse(COOKIE).unwrap(),
    )
    .unwrap()
}

fn body_has(req: &Request, needle: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(needle)
}

#[tokio::test]
async fn sends_form_token_cookie_origin_ua() {
    let server = MockServer::start().await;
    Mock::given(http_method("POST"))
        .and(path("/api/auth.test"))
        .and(wiremock::matchers::header(
            "cookie",
            format!("d={COOKIE}").as_str(),
        ))
        .and(wiremock::matchers::header(
            "origin",
            "https://app.slack.com",
        ))
        .and(|req: &Request| {
            req.headers.get("user-agent").and_then(|v| v.to_str().ok())
                == Some(slack_api::DEFAULT_USER_AGENT)
        })
        .and(|req: &Request| {
            let ct = req
                .headers
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            ct.starts_with("multipart/form-data")
                && body_has(req, "name=\"token\"")
                && body_has(req, TOKEN)
        })
        .respond_with(ResponseTemplate::new(200).set_body_string(fixture("auth_test_ok.json")))
        .expect(1)
        .mount(&server)
        .await;
    client(config(&server)).auth_test().await.unwrap();
}

#[tokio::test]
async fn auth_test_parses() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(200).set_body_string(fixture("auth_test_ok.json")))
        .mount(&server)
        .await;
    let got: AuthTest = client(config(&server)).auth_test().await.unwrap();
    assert_eq!(got.team_id, "T0000001");
    assert_eq!(got.enterprise_id, None);
    assert!(!got.is_enterprise_install);
}

#[tokio::test]
async fn enterprise_auth_test_parses() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(fixture("enterprise_auth_test_ok.json")),
        )
        .mount(&server)
        .await;
    let got = client(config(&server)).auth_test().await.unwrap();
    assert_eq!(got.enterprise_id.as_deref(), Some("E0000001"));
    assert!(got.is_enterprise_install);
}

#[tokio::test]
async fn invalid_auth_maps_to_expired() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(fixture("auth_test_invalid_auth.json")),
        )
        .mount(&server)
        .await;
    let err = client(config(&server)).auth_test().await.unwrap_err();
    assert!(matches!(err, ApiError::InvalidAuth));
    assert!(err.is_auth());
}

#[tokio::test]
async fn redirect_to_sign_in_maps_to_invalid_auth() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/signin"))
        .mount(&server)
        .await;
    let err = client(config(&server)).auth_test().await.unwrap_err();
    assert!(matches!(err, ApiError::InvalidAuth));
}

#[tokio::test]
async fn rate_limit_reports_retry_after() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .mount(&server)
        .await;
    let err = client(config(&server)).auth_test().await.unwrap_err();
    assert!(matches!(
        err,
        ApiError::RateLimited { retry_after } if retry_after == Duration::ZERO
    ));
}

#[tokio::test]
async fn http_error_status() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let err = client(config(&server)).auth_test().await.unwrap_err();
    assert!(matches!(err, ApiError::Http { status: 500 }));
}

#[tokio::test]
async fn slack_error_keeps_needed() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(
                r#"{"ok":false,"error":"missing_scope","needed":"channels:read"}"#,
            ),
        )
        .mount(&server)
        .await;
    let err = client(config(&server)).auth_test().await.unwrap_err();
    match err {
        ApiError::Slack {
            method,
            error,
            needed,
        } => {
            assert_eq!(method, "auth.test");
            assert_eq!(error, "missing_scope");
            assert_eq!(needed.as_deref(), Some("channels:read"));
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn decode_error_has_pointer() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"ok":true,"url":"https://example-team.slack.com/","team":"T","user":"u","team_id":5,"user_id":"U1"}"#,
        ))
        .mount(&server)
        .await;
    let err = client(config(&server)).auth_test().await.unwrap_err();
    match err {
        ApiError::Decode {
            method, pointer, ..
        } => {
            assert_eq!(method, "auth.test");
            assert_eq!(pointer, "/team_id");
        }
        other => panic!("unexpected {other:?}"),
    }
}

/// A decode failure names where and what kind, never the value the server sent.
#[tokio::test]
async fn decode_error_message_omits_the_server_value() {
    #[derive(Debug, serde::Deserialize)]
    struct Numeric {
        #[allow(dead_code)]
        team_id: u64,
    }
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string(r#"{"ok":true,"team_id":"xoxc-SECRET"}"#),
        )
        .mount(&server)
        .await;
    let err = client(config(&server))
        .call::<Numeric>(method::AUTH_TEST, &[], Priority::User)
        .await
        .unwrap_err();
    let text = format!("{err} {err:?}");
    assert!(!text.contains("xoxc-SECRET"), "{text}");
    match err {
        ApiError::Decode {
            pointer, message, ..
        } => {
            assert_eq!(pointer, "/team_id");
            assert_eq!(message, "invalid type, expected u64");
        }
        other => panic!("unexpected {other:?}"),
    }
}

/// An unknown enum variant quotes the server's value; only the kind and the choices stay.
#[tokio::test]
async fn decode_error_message_omits_an_unknown_variant() {
    #[derive(Debug, serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Kind {
        A,
        B,
    }
    #[derive(Debug, serde::Deserialize)]
    struct Tagged {
        #[allow(dead_code)]
        kind: Kind,
        #[allow(dead_code)]
        name: String,
    }
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(r#"{"ok":true,"kind":"private, expected SECRET","name":"n"}"#),
        )
        .mount(&server)
        .await;
    let c = client(config(&server));
    let err = c
        .call::<Tagged>(method::AUTH_TEST, &[], Priority::User)
        .await
        .unwrap_err();
    let text = err.to_string();
    assert!(
        !text.contains("SECRET") && !text.contains("private"),
        "{text}"
    );
    assert!(
        text.contains("unknown variant, expected `a` or `b`"),
        "{text}"
    );

    // A missing field names only the struct's own field: kept as is.
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"ok":true,"kind":"a"}"#))
        .mount(&server)
        .await;
    let err = client(config(&server))
        .call::<Tagged>(method::AUTH_TEST, &[], Priority::User)
        .await
        .unwrap_err();
    assert!(err.to_string().contains("missing field `name`"), "{err}");
}

#[tokio::test]
async fn generic_call_uses_method_name() {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .and(|req: &Request| body_has(req, "name=\"a\""))
        .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"ok":true}"#))
        .expect(1)
        .mount(&server)
        .await;
    let v: serde_json::Value = client(config(&server))
        .call(method::AUTH_TEST, &[("a", "b")], Priority::User)
        .await
        .unwrap();
    assert_eq!(v["ok"], true);
}

#[test]
fn secrets_never_formatted() {
    let cfg = ClientConfig::for_workspace(&Url::parse("https://example-team.slack.com/").unwrap());
    let c = client(cfg.clone());
    let all = format!(
        "{c:?} {cfg:?} {:?} {:?}",
        ApiError::InvalidAuth,
        ApiError::Transport("connect".into())
    );
    assert!(!all.contains("xoxc"), "{all}");
    assert!(!all.contains("xoxd"), "{all}");
    assert!(!all.contains("secretcookie"), "{all}");
}

#[tokio::test]
async fn errors_do_not_echo_request() {
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut cfg =
        ClientConfig::for_workspace(&Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap());
    cfg.retry_base_delay = Duration::from_millis(10);
    let err = client(cfg).auth_test().await.unwrap_err();
    assert!(matches!(err, ApiError::Transport(_)));
    let text = format!("{err} {err:?}");
    assert!(!text.contains("xoxc") && !text.contains("xoxd") && !text.contains("secretcookie"));
    assert!(!text.contains(&port.to_string()), "{text}");
}

async fn reply_to<R: serde::de::DeserializeOwned>(body: &str) -> Result<R, ApiError> {
    let server = MockServer::start().await;
    Mock::given(path("/api/auth.test"))
        .respond_with(ResponseTemplate::new(200).set_body_string(body))
        .mount(&server)
        .await;
    client(config(&server))
        .call::<R>(method::AUTH_TEST, &[], Priority::User)
        .await
}

/// Perf guard: a reply decodes straight into its type, with no JSON tree in
/// between, so a raw field is the server's own bytes and not a re-serialised copy.
#[tokio::test]
async fn raw_fields_keep_the_wire_bytes() {
    #[derive(Debug, serde::Deserialize)]
    struct Raw {
        blocks: Box<serde_json::value::RawValue>,
    }
    let r: Raw = reply_to(r#"{"ok":true,"blocks":[ {"type" : "x", "u":"a\/b"} ]}"#)
        .await
        .unwrap();
    assert_eq!(r.blocks.get(), r#"[ {"type" : "x", "u":"a\/b"} ]"#);
}

/// The envelope is read leniently: only a literal `"ok":true` is success, the last
/// `ok` wins, and anything else is an error named by `error` when that is a string.
#[tokio::test]
async fn envelope_is_lenient_about_shape() {
    let slack_error = |r: Result<serde::de::IgnoredAny, ApiError>| match r {
        Err(ApiError::Slack { error, needed, .. }) => (error, needed),
        other => panic!("unexpected {other:?}"),
    };
    for body in [
        "[]",
        "7",
        r#""ok""#,
        "null",
        "{}",
        r#"{"ok":"true"}"#,
        r#"{"ok":1}"#,
        r#"{"ok":false,"error":{"code":1},"needed":[1]}"#,
        r#"{"ok":true,"ok":null}"#,
    ] {
        assert_eq!(
            slack_error(reply_to(body).await),
            ("unknown_error".to_string(), None),
            "{body}"
        );
    }
    assert_eq!(
        slack_error(reply_to(r#"{"error":"e1","needed":"n1","extra":{"ok":true}}"#).await),
        ("e1".to_string(), Some("n1".to_string()))
    );
    assert_eq!(
        slack_error(reply_to(r#"{"ok":true,"error":"first","error":"last","ok":false}"#).await),
        ("last".to_string(), None)
    );
    let last_ok = reply_to::<serde::de::IgnoredAny>(r#"{"ok":false,"ok":true}"#).await;
    assert!(last_ok.is_ok(), "{last_ok:?}");
    assert!(matches!(
        reply_to::<serde::de::IgnoredAny>(r#"{"error":"invalid_auth"}"#).await,
        Err(ApiError::InvalidAuth)
    ));
}

/// A reply that is not JSON reports the parser's own message at the root.
#[tokio::test]
async fn malformed_json_is_a_decode_error_at_the_root() {
    for body in [
        "",
        "not json",
        r#"{"ok":true,"team_id":"#,
        r#"{"ok":true,"team_id":"T1"} trailing"#,
        r#"{"ok":true,"team_id":[1,}"#,
    ] {
        let want = serde_json::from_str::<serde_json::Value>(body)
            .unwrap_err()
            .to_string();
        match reply_to::<AuthTest>(body).await {
            Err(ApiError::Decode {
                pointer, message, ..
            }) => {
                assert_eq!(pointer, "", "{body}");
                assert_eq!(message, want, "{body}");
            }
            other => panic!("unexpected {other:?} for {body}"),
        }
    }
}

/// Entries of `files` that do not decode are skipped; the rest keep their order.
#[test]
fn files_typed_skips_entries_that_do_not_decode() {
    let m: slack_api::types::Message = serde_json::from_str(
        r#"{"ts":"1.0","files":[{"id":"F0000001","name":"a.txt"},7,{"id":5},{"id":"F0000002"}]}"#,
    )
    .unwrap();
    let ids: Vec<_> = m.files_typed().into_iter().map(|f| f.id).collect();
    assert_eq!(ids, ["F0000001", "F0000002"]);
    let none: slack_api::types::Message =
        serde_json::from_str(r#"{"ts":"1.0","files":{"not":"a list"}}"#).unwrap();
    assert!(none.files_typed().is_empty());
}

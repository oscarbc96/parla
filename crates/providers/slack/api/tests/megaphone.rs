use slack_api::{ClientConfig, SessionCookie, SessionWarning, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn client(server: &MockServer) -> WebClient {
    let cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    WebClient::new(
        cfg,
        XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    )
    .unwrap()
}

async fn serve(server: &MockServer, name: &str) {
    Mock::given(method("POST"))
        .and(path("/api/megaphone.notifications.list"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(fixture(name), "application/json"))
        .expect(1)
        .mount(server)
        .await;
}

async fn warning(name: &str) -> SessionWarning {
    let server = MockServer::start().await;
    serve(&server, name).await;
    let w = client(&server).session_warning().await.unwrap();
    server.verify().await;
    w
}

#[tokio::test]
async fn banner_120_is_two_hours() {
    assert_eq!(
        warning("megaphone/expiry_120.json").await,
        SessionWarning::Within120
    );
}

#[tokio::test]
async fn banner_15_wins_over_120() {
    assert_eq!(
        warning("megaphone/expiry_15.json").await,
        SessionWarning::Within15
    );
}

#[tokio::test]
async fn unrelated_notifications_are_none() {
    assert_eq!(warning("megaphone/none.json").await, SessionWarning::None);
}

#[tokio::test]
async fn garbled_answer_is_none_not_an_error() {
    assert_eq!(
        warning("megaphone/garbage.json").await,
        SessionWarning::None
    );
}

#[tokio::test]
async fn minutes_left_per_warning() {
    assert_eq!(SessionWarning::None.minutes(), None);
    assert_eq!(SessionWarning::Within120.minutes(), Some(120));
    assert_eq!(SessionWarning::Within15.minutes(), Some(15));
}

#[tokio::test]
async fn auth_failure_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/megaphone.notifications.list"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw(r#"{"ok":false,"error":"invalid_auth"}"#, "application/json"),
        )
        .mount(&server)
        .await;
    assert!(client(&server).session_warning().await.is_err());
}

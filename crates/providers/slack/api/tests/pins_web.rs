//! Pins on the 2026-12-13 web-client capture (fixtures/pins-web,
//! docs/providers/slack/web-client/pins.md).

use std::time::Duration;

use serde_json::Value;
use slack_api::{ClientConfig, SessionCookie, WebClient, XoxcToken};
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn capture(name: &str) -> Value {
    let text = std::fs::read_to_string(format!(
        "{}/tests/fixtures/pins-web/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    serde_json::from_str(&text).unwrap()
}

fn client(server: &MockServer) -> WebClient {
    let mut cfg = ClientConfig::for_workspace(&Url::parse(&server.uri()).unwrap());
    cfg.timeout = Duration::from_secs(5);
    cfg.retry_base_delay = Duration::from_millis(10);
    WebClient::new(
        cfg,
        XoxcToken::parse("xoxc-1-2-3-abcdef").unwrap(),
        SessionCookie::parse("xoxd-secretcookie%2Fvalue").unwrap(),
    )
    .unwrap()
}

fn reply(cap: &Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_raw(
        cap["response"]["body"]["json"].to_string(),
        "application/json",
    )
}

/// The value of one captured request form field.
fn form(cap: &Value, name: &str) -> String {
    cap["request"]["body"]["form"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f[0] == name)
        .unwrap_or_else(|| panic!("no form field {name}"))[1]
        .as_str()
        .unwrap()
        .to_string()
}

fn has(req: &Request, name: &str, value: &str) -> bool {
    String::from_utf8_lossy(&req.body).contains(&format!("name=\"{name}\"\r\n\r\n{value}\r\n"))
}

#[tokio::test]
async fn pins_list_replays_the_capture() {
    let cap = capture("0007-pins.list.json");
    let channel = form(&cap, "channel");
    let item = &cap["response"]["body"]["json"]["items"][0];
    let ts = item["message"]["ts"].as_str().unwrap().to_string();
    let server = MockServer::start().await;
    let want = channel.clone();
    Mock::given(method("POST"))
        .and(path("/api/pins.list"))
        .and(move |r: &Request| has(r, "channel", &want))
        .respond_with(reply(&cap))
        .expect(1)
        .mount(&server)
        .await;
    let pins = client(&server).pins_list(&channel).await.unwrap();
    assert_eq!(channel, "C0000002");
    assert_eq!(pins.len(), 1);
    assert_eq!(pins[0].ts, ts);
    assert_eq!(pins[0].by.as_deref(), Some("U0000001"));
    assert_eq!(pins[0].at, item["created"].as_i64().unwrap());
}

#[tokio::test]
async fn pins_add_and_remove_replay_the_capture() {
    let add = capture("0005-pins.add.json");
    let remove = capture("0008-pins.remove.json");
    let server = MockServer::start().await;
    for (route, cap) in [("pins.add", &add), ("pins.remove", &remove)] {
        let (channel, ts) = (form(cap, "channel"), form(cap, "timestamp"));
        Mock::given(method("POST"))
            .and(path(format!("/api/{route}")))
            .and(move |r: &Request| has(r, "channel", &channel) && has(r, "timestamp", &ts))
            .respond_with(reply(cap))
            .expect(1)
            .mount(&server)
            .await;
    }
    let c = client(&server);
    c.pins_add(&form(&add, "channel"), &form(&add, "timestamp"))
        .await
        .unwrap();
    c.pins_remove(&form(&remove, "channel"), &form(&remove, "timestamp"))
        .await
        .unwrap();
}

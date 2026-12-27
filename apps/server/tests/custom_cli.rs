//! A custom build runs the stock command line with its own seams:
//! `cli::main_with_builder`.

use std::sync::Arc;
use std::time::Duration;

use axum::{Router, routing::get};
use parla_server_ext::RouterExt;

struct Hello;

impl RouterExt for Hello {
    fn name(&self) -> &str {
        "com.example.hello"
    }

    fn router(&self) -> Router {
        Router::new().route("/ping", get(|| async { "pong" }))
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn serve_runs_the_server_the_caller_customised() {
    let d = tempfile::tempdir().unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let base = format!("http://127.0.0.1:{port}");
    let config = d.path().join("parla-server.toml");
    std::fs::write(
        &config,
        format!(
            "[server]\nlisten = \"127.0.0.1:{port}\"\npublic_url = \"{base}\"\n\
             data_dir = \"data\"\n[auth]\ndev_tokens = \"alice=tok-alice\"\n"
        ),
    )
    .unwrap();
    let args = [
        "parla-server",
        "--config",
        config.to_str().unwrap(),
        "serve",
    ]
    .map(str::to_owned);
    let server = tokio::spawn(parla_server::cli::main_with_builder(args, |b| {
        b.router_ext(Arc::new(Hello))
    }));

    let client = reqwest::Client::new();
    let ready = tokio::time::timeout(Duration::from_secs(90), async {
        while client.get(format!("{base}/readyz")).send().await.is_err() {
            assert!(!server.is_finished(), "serve ended early");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    ready.await.expect("the server did not start");

    let r = client
        .get(format!("{base}/v1/ext/com.example.hello/ping"))
        .bearer_auth("tok-alice")
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "the custom route is served");
    assert_eq!(r.text().await.unwrap(), "pong");
    server.abort();
}

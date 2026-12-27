//! Calls (S 8.6.7, 8.6.10): the guest join page at
//! `<public_url>/call/<code>` (the call module of the browser bundle), its
//! assets, its headers, and guest links being off when the server has no
//! bundle with a call module (a build without the `web-client` feature).

use test_support as common;

use std::sync::Arc;

use common::http::{Client, Opts, Resp, TestServer};
use serde_json::json;
use server_http::media::{RelayConfig, WtConfig};
use server_http::web_client::WebClient;

/// A code of the shape the server makes (128 bits in base64url).
const CODE: &str = "AbCdEfGhIjKlMnOpQrStUv";
const INDEX: &str = "<!doctype html><title></title><script type=\"module\" src=\"assets/main-0123456789abcdef.js\"></script>";

/// A small stand-in for the built bundle: an app page and its call module
/// (`dist/call`).
fn page() -> Arc<WebClient> {
    Arc::new(
        WebClient::from_files(vec![
            ("index.html".to_owned(), b"<!doctype html>app".to_vec()),
            ("call/index.html".to_owned(), INDEX.as_bytes().to_vec()),
            (
                "call/assets/main-0123456789abcdef.js".to_owned(),
                b"import init from './x.js';".to_vec(),
            ),
            (
                "call/assets/parla_web_call_bg-0123456789abcdef.wasm".to_owned(),
                b"\0asm\x01\0\0\0".to_vec(),
            ),
            (
                "call/assets/style-0123456789abcdef.css".to_owned(),
                b"body{}".to_vec(),
            ),
            (
                "call/root/mic_encoder_worklet.js".to_owned(),
                b"class W{}".to_vec(),
            ),
            (
                "call/root/mic_encoder_bg.wasm".to_owned(),
                b"\0asm\x01\0\0\0".to_vec(),
            ),
        ])
        .expect("a valid bundle"),
    )
}

fn with_page(prefix: &str) -> Opts {
    let p = page();
    Opts {
        prefix: prefix.to_owned(),
        tweak: Box::new(move |cfg| {
            cfg.relay = Some(RelayConfig::default());
            cfg.web_client = Some(p);
        }),
    }
}

fn without_page() -> Opts {
    Opts {
        tweak: Box::new(|cfg| {
            cfg.relay = Some(RelayConfig::default());
            cfg.web_client = None;
        }),
        ..Opts::default()
    }
}

fn header<'a>(r: &'a Resp, name: &str) -> &'a str {
    r.headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// The server's origin and path, as the test client sees it.
fn origin(base: &str) -> String {
    let rest = base.split_once("://").map(|x| x.1).unwrap_or(base);
    let host = rest.split('/').next().unwrap_or(rest);
    format!("http://{host}")
}

#[tokio::test]
async fn the_page_is_served_with_a_strict_policy_and_no_cookie() {
    let srv = TestServer::start_with(with_page("")).await;
    let anon = Client::raw(&srv.base, "");
    let r = anon.get(&format!("/call/{CODE}")).await;
    r.expect(200);
    assert_eq!(String::from_utf8_lossy(&r.body), INDEX);
    assert!(header(&r, "content-type").starts_with("text/html"));
    assert_eq!(header(&r, "cache-control"), "no-store");
    assert_eq!(header(&r, "referrer-policy"), "no-referrer");
    assert_eq!(header(&r, "x-content-type-options"), "nosniff");
    assert!(r.headers.get("set-cookie").is_none());
    let csp = header(&r, "content-security-policy");
    let o = origin(&srv.base);
    let host = o.trim_start_matches("http://");
    for want in [
        "default-src 'none'",
        "style-src 'self'",
        "frame-ancestors 'none'",
        "form-action 'none'",
        "base-uri 'none'",
    ] {
        assert!(csp.contains(want), "{want} missing from {csp}");
    }
    assert!(!csp.contains("unsafe-inline"), "{csp}");
    // Scripts, worklets and workers all come from this site's files: no `blob:`
    // (the PCM worklet is a file, patch 0002 of the call module).
    let directive = |name: &str| {
        csp.split(';')
            .map(str::trim)
            .find(|d| d.split(' ').next() == Some(name))
            .unwrap_or_default()
            .to_owned()
    };
    assert_eq!(
        directive("script-src"),
        "script-src 'self' 'wasm-unsafe-eval'"
    );
    assert_eq!(directive("worker-src"), "worker-src 'self'");
    // Only the guest routes, the media and the page's own assets: never the
    // whole origin, so the page cannot reach routes an account cookie opens.
    let connect = csp
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("connect-src"))
        .expect("connect-src");
    for want in [
        format!("{o}/v1/call-guests/"),
        format!("ws://{host}/v1/call-guests/socket"),
        format!("ws://{host}/v1/media/"),
        format!("{o}/call/assets/"),
        format!("{o}/mic_encoder_bg.wasm"),
    ] {
        assert!(connect.contains(&want), "{want} missing from {connect}");
    }
    assert!(!connect.contains("'self'"), "{connect}");
    let perms = header(&r, "permissions-policy");
    assert!(perms.contains("camera=(self)") && perms.contains("microphone=(self)"));
}

/// The guest call page's `connect-src` with the relay's WebTransport address
/// set to `url`.
async fn call_connect_src(url: &str) -> (TestServer, String) {
    let rcgen::CertifiedKey { cert, signing_key } =
        rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (cert_file, key_file) = (dir.path().join("cert.pem"), dir.path().join("key.pem"));
    std::fs::write(&cert_file, cert.pem()).unwrap();
    std::fs::write(&key_file, signing_key.serialize_pem()).unwrap();
    let url = url.to_owned();
    let p = page();
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(move |cfg| {
            cfg.relay = Some(RelayConfig {
                webtransport: Some(WtConfig {
                    listen: "127.0.0.1:0".parse().unwrap(),
                    cert_file,
                    key_file,
                    url,
                }),
                ..RelayConfig::default()
            });
            cfg.web_client = Some(p);
        }),
        ..Opts::default()
    })
    .await;
    let r = Client::raw(&srv.base, "")
        .get(&format!("/call/{CODE}"))
        .await;
    r.expect(200);
    let connect = header(&r, "content-security-policy")
        .split(';')
        .map(str::trim)
        .find(|d| d.starts_with("connect-src"))
        .expect("connect-src")
        .to_owned();
    drop(dir);
    (srv, connect)
}

#[tokio::test]
async fn the_relay_address_reaches_the_call_page_policy_as_an_origin_only() {
    // A path and a query never get into the header; the port stays.
    let (_srv, connect) = call_connect_src("https://calls.example.org:4433/x?a=b").await;
    assert!(
        connect.ends_with(" https://calls.example.org:4433/v1/media/"),
        "{connect}"
    );
    assert!(
        !connect.contains("/x") && !connect.contains("a=b"),
        "{connect}"
    );
    // Not an https address: left out, never repaired.
    let (_srv, connect) = call_connect_src("http://calls.example.org:4433").await;
    assert!(!connect.contains("calls.example.org"), "{connect}");
}

#[tokio::test]
async fn hashed_assets_are_immutable_and_root_files_revalidate() {
    let srv = TestServer::start_with(with_page("")).await;
    let anon = Client::raw(&srv.base, "");
    let r = anon.get("/call/assets/main-0123456789abcdef.js").await;
    r.expect(200);
    assert_eq!(header(&r, "content-type"), "text/javascript; charset=utf-8");
    assert_eq!(
        header(&r, "cache-control"),
        "public, max-age=31536000, immutable"
    );
    assert!(header(&r, "content-security-policy").contains("default-src 'none'"));
    assert!(r.headers.get("set-cookie").is_none());
    let r = anon
        .get("/call/assets/parla_web_call_bg-0123456789abcdef.wasm")
        .await;
    r.expect(200);
    assert_eq!(header(&r, "content-type"), "application/wasm");
    let r = anon.get("/call/assets/style-0123456789abcdef.css").await;
    assert_eq!(header(&r, "content-type"), "text/css; charset=utf-8");

    // Upstream's library fetches these two from the root of the site.
    let r = anon.get("/mic_encoder_bg.wasm").await;
    r.expect(200);
    assert_eq!(header(&r, "content-type"), "application/wasm");
    assert_eq!(header(&r, "cache-control"), "no-cache");
    let etag = header(&r, "etag").to_owned();
    assert!(etag.starts_with('"'), "{etag}");
    let again = reqwest::Client::new()
        .get(format!("{}/mic_encoder_bg.wasm", srv.base))
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(again.status().as_u16(), 304);
    anon.get("/mic_encoder_worklet.js").await.expect(200);
}

#[tokio::test]
async fn unknown_assets_and_malformed_codes_are_not_found() {
    let srv = TestServer::start_with(with_page("")).await;
    let anon = Client::raw(&srv.base, "");
    anon.get("/call/assets/nope-0123456789abcdef.js")
        .await
        .expect(404);
    anon.get("/call/assets/..%2Findex.html").await.expect(404);
    anon.get("/call/not.a.code").await.expect(404);
    anon.get("/call/short").await.expect(404);
}

#[tokio::test]
async fn the_page_and_its_policy_follow_the_path_prefix() {
    let srv = TestServer::start_with(with_page("/parla")).await;
    let anon = Client::raw(&srv.base, "");
    let r = anon.get(&format!("/call/{CODE}")).await;
    r.expect(200);
    let csp = header(&r, "content-security-policy");
    assert!(csp.contains("/parla/v1/call-guests/"), "{csp}");
    assert!(csp.contains("/parla/call/assets/"), "{csp}");
    anon.get("/call/assets/main-0123456789abcdef.js")
        .await
        .expect(200);
}

#[tokio::test]
async fn without_a_page_guest_links_are_off() {
    let srv = TestServer::start_with(without_page()).await;
    let a = srv.client("alice").await;
    let caps = a.bootstrap().await.capabilities;
    assert!(caps.contains(&"calls_relay".to_owned()), "{caps:?}");
    assert!(!caps.contains(&"call_guests".to_owned()), "{caps:?}");

    // The address says so instead of serving a page that cannot work.
    let anon = Client::raw(&srv.base, "");
    let r = anon.get(&format!("/call/{CODE}")).await;
    r.expect(404);
    assert!(header(&r, "content-type").starts_with("text/html"));
    assert!(
        String::from_utf8_lossy(&r.body).contains("not available"),
        "{}",
        String::from_utf8_lossy(&r.body)
    );
    anon.get("/mic_encoder_bg.wasm").await.expect(404);
    // The way the app's address answers without a bundle: a hardened 404
    // (frame-ancestors 'none'), never a page that cannot work.
    assert!(header(&r, "content-security-policy").contains("frame-ancestors 'none'"));
    let app = anon.get("/app/").await;
    app.expect(404);
    assert!(header(&app, "content-security-policy").contains("frame-ancestors 'none'"));

    // Links cannot be made, and guest entry is unsupported.
    let g = a.conversation("general").await;
    let call = a.call_start(&g.id, &json!({})).await;
    call.expect(201);
    let call_id = call.json()["call"]["id"].as_str().unwrap().to_owned();
    let r = a
        .wpost(&format!("/calls/{call_id}/guest-links"), &json!({}))
        .await;
    r.expect(422);
    anon.post_json(
        &format!("/v1/call-guests/{CODE}"),
        &json!({ "display_name": "Ada" }),
    )
    .await
    .expect(422);
}

/// With the feature, the server carries the built bundle (`mise run
/// web:build`; the test is a no-op while there is none, or none with a call
/// module): its call page names its assets, and every one of them is served.
#[cfg(feature = "web-client")]
#[tokio::test]
async fn the_embedded_bundle_is_served_whole() {
    if WebClient::embedded().is_none_or(|c| c.call_page().is_none()) {
        return;
    }
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|cfg| cfg.relay = Some(RelayConfig::default())),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    assert!(
        a.bootstrap()
            .await
            .capabilities
            .contains(&"call_guests".to_owned())
    );
    let anon = Client::raw(&srv.base, "");
    let r = anon.get(&format!("/call/{CODE}")).await;
    r.expect(200);
    let body = String::from_utf8_lossy(&r.body).into_owned();
    let assets: Vec<&str> = body
        .split('"')
        .filter(|s| s.starts_with("assets/"))
        .collect();
    assert!(assets.len() >= 6, "{body}");
    assert!(assets.iter().any(|a| a.starts_with("assets/main-")));
    for asset in assets {
        anon.get(&format!("/call/{asset}")).await.expect(200);
    }
    let r = anon.get("/mic_encoder_bg.wasm").await;
    r.expect(200);
    assert_eq!(header(&r, "content-type"), "application/wasm");
    anon.get("/mic_encoder_worklet.js").await.expect(200);
}

/// F-6: the page keeps `Cross-Origin-Opener-Policy: same-origin` (the
/// account pages send another value, so anything it opens loses its
/// opener), is cross-origin isolated, and its files carry the same
/// embedder policy so its workers may start.
#[tokio::test]
async fn the_page_is_isolated_from_what_it_opens() {
    let srv = TestServer::start_with(with_page("")).await;
    let anon = Client::raw(&srv.base, "");
    let r = anon.get(&format!("/call/{CODE}")).await;
    r.expect(200);
    assert_eq!(header(&r, "cross-origin-opener-policy"), "same-origin");
    assert_eq!(header(&r, "cross-origin-embedder-policy"), "require-corp");
    for path in [
        "/call/assets/main-0123456789abcdef.js",
        "/call/assets/parla_web_call_bg-0123456789abcdef.wasm",
        "/mic_encoder_worklet.js",
        "/mic_encoder_bg.wasm",
    ] {
        let r = anon.get(path).await;
        r.expect(200);
        assert_eq!(
            header(&r, "cross-origin-embedder-policy"),
            "require-corp",
            "{path}"
        );
        assert_eq!(
            header(&r, "cross-origin-resource-policy"),
            "same-origin",
            "{path}"
        );
    }
    let csp = header(
        &anon.get(&format!("/call/{CODE}")).await,
        "content-security-policy",
    )
    .to_owned();
    // Workers load from this site only, and so do the worklets (files, patch
    // 0002 of the call module), which `script-src` governs: no `blob:`.
    assert!(csp.contains("worker-src 'self';"), "{csp}");
    assert!(
        csp.contains("script-src 'self' 'wasm-unsafe-eval';"),
        "{csp}"
    );
}

#[tokio::test]
async fn a_bad_link_and_a_server_without_guest_links_get_styled_pages() {
    for (opts, path) in [
        (with_page(""), "/call/short".to_owned()),
        (without_page(), format!("/call/{CODE}")),
    ] {
        let srv = TestServer::start_with(opts).await;
        let r = Client::raw(&srv.base, "").get(&path).await;
        r.expect(404);
        let body = String::from_utf8_lossy(&r.body);
        assert!(body.contains("class=\"card\""), "{path}: {body}");
        assert!(body.contains("--bg-app"), "{path}: {body}");
        let csp = header(&r, "content-security-policy");
        assert!(csp.contains("style-src 'sha256-"), "{path}: {csp}");
    }
}

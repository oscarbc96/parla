//! Token buckets per credential and per address, one tier per
//! route class, lazy refill, bounded memory.

use test_support as common;

use common::auth::{clock, start_clocked, start_with};
use common::http::Client;
use parla_server::ratelimit::Tier;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn writes_are_limited_per_token_with_retry_after() {
    let c = clock();
    let srv = start_clocked(c.clone(), |cfg| {
        cfg.rate_limits.write = Tier::new(3, 1.0);
    })
    .await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    for n in 0..3 {
        a.post_resp(&g.id, &json!({ "text": format!("m{n}") }))
            .await
            .expect(201);
    }
    let r = a.post_resp(&g.id, &json!({ "text": "m3" })).await;
    let e = r.expect_error(429, ErrorCode::RateLimited);
    assert_eq!(r.headers.get("retry-after").unwrap(), "1");
    assert_eq!(e.error.detail["retry_after_s"], 1);
    assert_eq!(e.error.detail["class"], "write");
    // Reads are another class; another token has its own bucket.
    a.history(&g.id, "").await;
    b.post_resp(&g.id, &json!({ "text": "bob" }))
        .await
        .expect(201);
    // The refill is worked out from the clock, with no timer.
    srv.advance(&c, 1);
    a.post_resp(&g.id, &json!({ "text": "again" }))
        .await
        .expect(201);
    a.post_resp(&g.id, &json!({ "text": "too soon" }))
        .await
        .expect_error(429, ErrorCode::RateLimited);
    srv.advance(&c, 60);
    for _ in 0..3 {
        a.post_resp(&g.id, &json!({ "text": "burst" }))
            .await
            .expect(201);
    }
    a.post_resp(&g.id, &json!({ "text": "burst" }))
        .await
        .expect_error(429, ErrorCode::RateLimited);
}

#[tokio::test]
async fn the_retry_after_covers_a_slow_refill() {
    let c = clock();
    let srv = start_clocked(c.clone(), |cfg| {
        cfg.rate_limits.write = Tier::new(1, 0.1);
    })
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.post_resp(&g.id, &json!({ "text": "1" }))
        .await
        .expect(201);
    let r = a.post_resp(&g.id, &json!({ "text": "2" })).await;
    r.expect_error(429, ErrorCode::RateLimited);
    assert_eq!(r.headers.get("retry-after").unwrap(), "10");
    srv.advance(&c, 9);
    a.post_resp(&g.id, &json!({ "text": "2" }))
        .await
        .expect_error(429, ErrorCode::RateLimited);
    srv.advance(&c, 1);
    a.post_resp(&g.id, &json!({ "text": "2" }))
        .await
        .expect(201);
}

#[tokio::test]
async fn an_address_is_limited_even_without_a_token() {
    let c = clock();
    let srv = start_clocked(c.clone(), |cfg| {
        cfg.rate_limits.read = Tier::new(2, 1.0);
        cfg.rate_limits.address_factor = 1;
    })
    .await;
    let anon = Client::raw(&srv.base, "");
    anon.get("/.well-known/parla").await.expect(200);
    anon.get("/.well-known/parla").await.expect(200);
    anon.get("/.well-known/parla")
        .await
        .expect_error(429, ErrorCode::RateLimited);
    srv.advance(&c, 1);
    anon.get("/.well-known/parla").await.expect(200);
}

#[tokio::test]
async fn address_buckets_are_larger_by_the_factor() {
    let c = clock();
    let srv = start_clocked(c.clone(), |cfg| {
        cfg.rate_limits.write = Tier::new(2, 1.0);
        cfg.rate_limits.address_factor = 2;
    })
    .await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    a.post_resp(&g.id, &json!({ "text": "1" }))
        .await
        .expect(201);
    a.post_resp(&g.id, &json!({ "text": "2" }))
        .await
        .expect(201);
    b.post_resp(&g.id, &json!({ "text": "3" }))
        .await
        .expect(201);
    b.post_resp(&g.id, &json!({ "text": "4" }))
        .await
        .expect(201);
    // Four writes used the address's bucket of four; each token has more of
    // its own, but the address is empty.
    let c2 = srv.client("carol").await;
    c2.post_resp(&g.id, &json!({ "text": "5" }))
        .await
        .expect_error(429, ErrorCode::RateLimited);
}

#[tokio::test]
async fn search_upload_and_auth_have_their_own_tiers() {
    let c = clock();
    let srv = start_clocked(c.clone(), |cfg| {
        cfg.rate_limits.search = Tier::new(2, 1.0);
        cfg.rate_limits.upload = Tier::new(2, 1.0);
        cfg.rate_limits.auth = Tier::new(2, 1.0);
        cfg.rate_limits.address_factor = 1;
    })
    .await;
    let a = srv.client("alice").await;
    let q = a.wpath("/search/messages?query=hello");
    a.get(&q).await.expect(200);
    a.get(&q).await.expect(200);
    let e = a.get(&q).await.expect_error(429, ErrorCode::RateLimited);
    assert_eq!(e.error.detail["class"], "search");
    // Ordinary reads are not charged to the search tier.
    a.get("/v1/session").await.expect(200);

    for _ in 0..2 {
        a.create_file_resp("a.txt", "text/plain", 1, None)
            .await
            .expect(201);
    }
    let e = a
        .create_file_resp("a.txt", "text/plain", 1, None)
        .await
        .expect_error(429, ErrorCode::RateLimited);
    assert_eq!(e.error.detail["class"], "upload");

    // The sign-in endpoints answer in the OAuth error format.
    let form = |s: &str| format!("grant_type=refresh_token&refresh_token={s}").into_bytes();
    let post = |s: &'static str| {
        let a = a.without_token();
        async move {
            let r = a
                .http
                .post(a.url("/oauth/token"))
                .header("content-type", "application/x-www-form-urlencoded")
                .body(form(s))
                .send()
                .await
                .unwrap();
            (
                r.status().as_u16(),
                r.headers()
                    .get("retry-after")
                    .map(|h| h.to_str().unwrap().to_owned()),
                r.json::<serde_json::Value>().await.unwrap_or_default(),
            )
        }
    };
    assert_eq!(post("a").await.0, 400);
    assert_eq!(post("b").await.0, 400);
    let (status, retry, body) = post("c").await;
    assert_eq!(status, 429);
    assert_eq!(retry.as_deref(), Some("1"));
    assert_eq!(body["error"], "rate_limited");
}

#[tokio::test]
async fn memory_is_bounded_by_the_cap() {
    let srv = start_with(|cfg| {
        cfg.rate_limits.cap = 8;
    })
    .await;
    let anon = Client::raw(&srv.base, "tok-nobody");
    for n in 0..60 {
        let c = Client::raw(&srv.base, &format!("bogus-{n}"));
        c.get("/v1/session")
            .await
            .expect_error(401, ErrorCode::Unauthenticated);
    }
    anon.get("/v1/session").await;
    assert!(
        srv.state.limiter.len() <= 8,
        "{} buckets kept",
        srv.state.limiter.len()
    );
    assert!(!srv.state.limiter.is_empty());
}

#[tokio::test]
async fn limits_can_be_turned_off() {
    let srv = start_with(|cfg| {
        cfg.rate_limits.write = Tier::new(1, 0.001);
        cfg.rate_limits.enabled = false;
    })
    .await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    for n in 0..5 {
        a.post_resp(&g.id, &json!({ "text": format!("{n}") }))
            .await
            .expect(201);
    }
    assert!(srv.state.limiter.is_empty());
}

#[tokio::test]
async fn frames_from_a_client_are_limited_per_socket() {
    let srv = start_with(|cfg| {
        cfg.rate_limits.socket = Tier::new(3, 0.001);
    })
    .await;
    let a = srv.client("alice").await;
    let mut ev = a.live().await;
    for _ in 0..8 {
        ev.send_text(r#"{"type":"ping"}"#).await;
    }
    assert_eq!(ev.close_code().await, Some(1008));
    // A fresh socket starts with a full bucket.
    let mut again = a.live().await;
    again.send_text(r#"{"type":"ping"}"#).await;
    let _ = again.frame().await;
}

#[tokio::test]
async fn defaults_let_a_busy_client_through() {
    let srv = start_with(|_| {}).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    for n in 0..120 {
        a.post_resp(&g.id, &json!({ "text": format!("{n}") }))
            .await
            .expect(201);
    }
    for _ in 0..200 {
        a.get("/v1/session").await.expect(200);
    }
}

/// A single organisation keeps its per-address limit on public file links
/// (120 lookups, then `429`).
#[tokio::test]
async fn public_file_lookups_are_limited_per_address() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let anon = Client::raw(&srv.base, "");
    for _ in 0..120 {
        anon.get("/public/files/unknown").await.expect(404);
    }
    anon.get("/public/files/unknown").await.expect(429);
    srv.advance(&c, 60);
    anon.get("/public/files/unknown").await.expect(404);
}

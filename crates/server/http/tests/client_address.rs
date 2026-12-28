//! The client's address behind a trusted proxy: what the records keep and what
//! the throttle counts by. A failed token exchange stands for every request,
//! they all read the address the same way.

use test_support as common;

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use axum::http::HeaderValue;
use common::auth::*;
use common::http::TestServer;

use super::sign_in_records::{behind_proxy, records};

const CLIENT: &str = "203.0.113.7";

/// Sends a token exchange that fails, with one `X-Forwarded-For` line per item
/// of `lines`; the status.
async fn fail(base: &str, lines: &[&[u8]]) -> u16 {
    let mut request = reqwest::Client::new()
        .post(format!("{base}/oauth/token"))
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", "parla-desktop"),
            ("refresh_token", "nope"),
        ]);
    for line in lines {
        request = request.header("x-forwarded-for", HeaderValue::from_bytes(line).unwrap());
    }
    request.send().await.unwrap().status().as_u16()
}

/// The address each failed exchange was recorded with, oldest first.
fn recorded(srv: &TestServer) -> Vec<Option<IpAddr>> {
    let failed = records(srv, "token_exchange.failed");
    failed.into_iter().map(|r| r.source_ip).collect()
}

/// The address recorded for one request with these header lines, sent through
/// a trusted proxy.
async fn through_proxy(lines: &[&[u8]]) -> Option<IpAddr> {
    let srv = start_with(behind_proxy).await;
    assert_eq!(fail(&srv.base, lines).await, 400);
    let got = recorded(&srv);
    assert_eq!(got.len(), 1, "{got:?}");
    got[0]
}

fn ip(s: &str) -> Option<IpAddr> {
    Some(s.parse().unwrap())
}

#[tokio::test]
async fn bytes_that_are_no_text_do_not_hide_the_hop_after_them() {
    assert_eq!(through_proxy(&[b"\xff, 203.0.113.7"]).await, ip(CLIENT));
}

#[tokio::test]
async fn the_last_header_line_is_the_nearest_hop() {
    let lines: [&[u8]; 2] = [b"198.51.100.9", b"203.0.113.7"];
    assert_eq!(through_proxy(&lines).await, ip(CLIENT));
    // A trusted hop on the last line leads to the line before it.
    let lines: [&[u8]; 3] = [b"198.51.100.9", b"10.0.0.1, 203.0.113.7", b"127.0.0.2"];
    assert_eq!(through_proxy(&lines).await, ip(CLIENT));
}

#[tokio::test]
async fn a_mapped_trusted_hop_is_not_the_client() {
    let line = b"203.0.113.7, ::ffff:127.0.0.2";
    assert_eq!(through_proxy(&[line]).await, ip(CLIENT));
}

/// On a `[::]` listener an IPv4 proxy arrives as `::ffff:127.0.0.1`.
#[tokio::test]
async fn an_ipv4_proxy_is_trusted_on_a_dual_stack_listener() {
    let srv = start_with(behind_proxy).await;
    let any = SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0));
    let listener = tokio::net::TcpListener::bind(any).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = server_http::app(srv.state.clone());
    let serving = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
    });
    let base = format!("http://127.0.0.1:{port}");
    assert_eq!(fail(&base, &[b"203.0.113.7"]).await, 400);
    serving.abort();
    assert_eq!(recorded(&srv), [ip(CLIENT)]);
}

#[tokio::test]
async fn a_client_the_proxy_does_not_name_is_unknown() {
    assert_eq!(through_proxy(&[]).await, None);
    // Only proxies in the header: none of them is the client.
    assert_eq!(through_proxy(&[b"127.0.0.3, 127.0.0.2"]).await, None);
}

#[tokio::test]
async fn an_unreadable_hop_is_unknown_and_nothing_left_of_it_is_used() {
    for hop in [
        &b"unknown"[..],
        b"",
        b"\xff",
        b"203.0.113.7:4711",
        b"[2001:db8::1]",
    ] {
        let line = [&b"198.51.100.9, "[..], hop].concat();
        assert_eq!(through_proxy(&[&line]).await, None, "{line:?}");
        let lines: [&[u8]; 2] = [b"198.51.100.9", hop];
        assert_eq!(through_proxy(&lines).await, None, "{lines:?}");
    }
}

#[tokio::test]
async fn unknown_clients_share_one_throttle_and_its_record_names_no_address() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |c| {
        behind_proxy(c);
        c.auth.throttle.free_address = 3;
    })
    .await;
    // What the client wrote must not give it a counter of its own.
    let mut refused = 0;
    for n in 0..10 {
        let line = format!("198.51.100.{n}, text{n}");
        refused += u64::from(fail(&srv.base, &[line.as_bytes()]).await == 429);
    }
    assert!(refused >= 5, "{refused}");
    assert_eq!(fail(&srv.base, &[]).await, 429);
    assert_eq!(fail(&srv.base, &[CLIENT.as_bytes()]).await, 400);

    srv.advance(&clk, 1000);
    assert_eq!(fail(&srv.base, &[]).await, 400);
    // The housekeeping of the start may have summarised the first refusals.
    let summaries = records(&srv, "sign_in.throttled");
    let attempts: u64 = summaries.iter().map(|r| r.counts["attempts"]).sum();
    assert_eq!(attempts, refused + 1, "{summaries:?}");
    assert!(summaries.iter().all(|r| r.source_ip.is_none()));
}

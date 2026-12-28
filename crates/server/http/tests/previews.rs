//! Link previews: the guarded fetcher's address rules, then the feature end
//! to end against a local test site, cards made by apps, and the image proxy.
//! Loopback is blocked by default; the end-to-end tests allow the test site by
//! name and port (the operator's allow list), and the security tests assert the
//! defaults refuse everything.

use test_support as common;

use common::apps::{count, got};
use common::auth::{start, start_with};
use common::auto::*;
use common::files_search::png;
use common::http::{Client, Opts, TestServer, event_type};
use common::site::{Reply, Site, start_site};
use protocol::{Block, ErrorCode, Message};
use serde_json::{Value, json};
use server_http::previews::fetch::{
    FetchConfig, FetchError, Fetcher, Kind, MAX_JSON_BYTES, Resolver,
};
use server_http::store::sql;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

type Fut<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

struct Fixed {
    map: Vec<(&'static str, Vec<IpAddr>)>,
    calls: Arc<AtomicUsize>,
}

impl Resolver for Fixed {
    fn resolve<'a>(&'a self, host: &'a str, _port: u16) -> Fut<'a, std::io::Result<Vec<IpAddr>>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let r = self
            .map
            .iter()
            .find(|(h, _)| *h == host)
            .map(|(_, a)| a.clone())
            .ok_or_else(|| std::io::Error::other("no such host"));
        Box::pin(async move { r })
    }
}

fn ip(s: &str) -> IpAddr {
    s.parse().unwrap()
}

fn page(title: &str) -> Reply {
    Reply::html(&format!(
        "<html><head><title>{title}</title></head><body>x</body></html>"
    ))
}

fn local_cfg(site: &Site) -> FetchConfig {
    FetchConfig {
        allow_hosts: vec!["127.0.0.1".into()],
        allow_ports: vec![site.port],
        ..FetchConfig::default()
    }
}

// ---------------------------------------------------------------- the defaults refuse

#[tokio::test]
async fn defaults_refuse_loopback_private_and_special_addresses() {
    let site = start_site(|_| page("secret")).await;
    let f = Fetcher::new(FetchConfig::default());
    let mut urls = vec![
        site.url("/"),
        "http://localhost/".to_owned(),
        "http://[::1]/".to_owned(),
        "http://[::ffff:127.0.0.1]/".to_owned(),
        "http://[::ffff:7f00:1]/".to_owned(),
        "http://[fd00::1]/".to_owned(),
        "http://[fe80::1]/".to_owned(),
        "http://2130706433/".to_owned(),
        "http://0x7f.1/".to_owned(),
        "http://017700000001/".to_owned(),
        "http://127.1/".to_owned(),
        "http://0.0.0.0/".to_owned(),
        "https://169.254.169.254/latest/meta-data/".to_owned(),
    ];
    for a in [
        "10.1.2.3",
        "172.16.0.9",
        "192.168.1.1",
        "100.64.0.1",
        "224.0.0.1",
    ] {
        urls.push(format!("http://{a}/"));
    }
    for u in urls {
        let e = f.fetch(&u, Kind::Html).await.expect_err(&u);
        assert!(
            matches!(e, FetchError::Address | FetchError::Port),
            "{u}: {e:?}"
        );
    }
    assert_eq!(site.count(), 0, "nothing reached the local site");
}

#[tokio::test]
async fn names_resolving_to_private_addresses_are_refused() {
    let calls = Arc::new(AtomicUsize::new(0));
    let f = Fetcher::new(FetchConfig::default());
    f.set_resolver(Arc::new(Fixed {
        map: vec![
            ("internal.example", vec![ip("10.0.0.5")]),
            ("mixed.example", vec![ip("93.184.216.34"), ip("127.0.0.1")]),
            ("v6.example", vec![ip("::1")]),
        ],
        calls: calls.clone(),
    }));
    for h in ["internal.example", "mixed.example", "v6.example"] {
        let e = f.fetch(&format!("http://{h}/"), Kind::Html).await;
        assert_eq!(e.unwrap_err(), FetchError::Address, "{h}");
    }
    let e = f.fetch("http://nowhere.example/", Kind::Html).await;
    assert_eq!(e.unwrap_err(), FetchError::Resolve);
}

#[tokio::test]
async fn schemes_ports_and_credentials_are_checked() {
    let f = Fetcher::new(FetchConfig::default());
    for (u, want) in [
        ("file:///etc/passwd", FetchError::Scheme),
        ("data:text/html,<title>x</title>", FetchError::Scheme),
        ("ftp://example.org/x", FetchError::Scheme),
        ("gopher://example.org/", FetchError::Scheme),
        ("javascript:alert(1)", FetchError::Scheme),
        ("http://user:pw@example.org/", FetchError::Credentials),
        ("http://example.org:8080/", FetchError::Port),
        ("https://example.org:22/", FetchError::Port),
        ("not a url", FetchError::BadUrl),
    ] {
        assert_eq!(f.fetch(u, Kind::Html).await.unwrap_err(), want, "{u}");
    }
}

#[tokio::test]
async fn the_servers_own_host_and_addresses_are_refused() {
    let f = Fetcher::new(FetchConfig {
        own_hosts: vec!["chat.example.org".into()],
        own_addrs: vec![ip("93.184.216.34")],
        ..FetchConfig::default()
    });
    f.set_resolver(Arc::new(Fixed {
        map: vec![("alias.example", vec![ip("93.184.216.34")])],
        calls: Arc::default(),
    }));
    for u in [
        "http://chat.example.org/",
        "http://CHAT.example.org./x",
        "http://alias.example/",
    ] {
        assert_eq!(
            f.fetch(u, Kind::Html).await.unwrap_err(),
            FetchError::Address,
            "{u}"
        );
    }
}

// ---------------------------------------------------------------- the fetcher at work

#[tokio::test]
async fn fetches_with_an_honest_plain_request() {
    let site = start_site(|_| page("Hello")).await;
    let f = Fetcher::new(local_cfg(&site));
    let got = f.fetch(&site.url("/a?b=1"), Kind::Html).await.unwrap();
    assert!(String::from_utf8_lossy(&got.body).contains("Hello"));
    let r = &site.requests()[0];
    assert_eq!(r.method, "GET");
    assert_eq!(r.path, "/a?b=1");
    let ua = r.header("user-agent").unwrap();
    assert!(ua.contains("Parla") && ua.contains("link preview"), "{ua}");
    for h in [
        "cookie",
        "authorization",
        "referer",
        "content-length",
        "transfer-encoding",
    ] {
        assert!(r.header(h).is_none(), "{h} must not be sent");
    }
    assert_eq!(r.header("accept-encoding"), Some("identity"));
}

#[tokio::test]
async fn the_resolved_address_is_pinned_and_resolved_once() {
    let site = start_site(|_| page("ok")).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let f = Fetcher::new(FetchConfig {
        allow_hosts: vec!["pinned.example".into()],
        allow_ports: vec![site.port],
        ..FetchConfig::default()
    });
    f.set_resolver(Arc::new(Fixed {
        map: vec![("pinned.example", vec![ip("127.0.0.1")])],
        calls: calls.clone(),
    }));
    let got = f
        .fetch(&format!("http://pinned.example:{}/", site.port), Kind::Html)
        .await
        .unwrap();
    assert_eq!(got.content_type, "text/html");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        site.requests()[0].header("host"),
        Some(format!("pinned.example:{}", site.port).as_str())
    );
}

#[tokio::test]
async fn redirects_are_followed_checked_and_limited() {
    let target = start_site(|_| page("secret")).await;
    let t = target.url("/secret");
    let site = start_site(move |r| match r.path.as_str() {
        "/ok" => Reply::redirect("/final"),
        "/final" => page("Final"),
        "/into-private" => Reply::redirect(&t),
        "/to-private-ip" => Reply::redirect("http://10.0.0.1/"),
        "/to-file" => Reply::redirect("file:///etc/passwd"),
        "/loop" => Reply::redirect("/loop"),
        _ => Reply::redirect("/loop"),
    })
    .await;
    // Only the name `pub.example` (resolving to loopback) is allowed, not the
    // address literal the redirect points at.
    let f = Fetcher::new(FetchConfig {
        allow_hosts: vec!["pub.example".into()],
        allow_ports: vec![site.port, target.port],
        ..FetchConfig::default()
    });
    f.set_resolver(Arc::new(Fixed {
        map: vec![("pub.example", vec![ip("127.0.0.1")])],
        calls: Arc::default(),
    }));
    let u = |p: &str| format!("http://pub.example:{}{p}", site.port);
    let got = f.fetch(&u("/ok"), Kind::Html).await.unwrap();
    assert_eq!(got.url.path(), "/final");
    for p in ["/into-private", "/to-private-ip"] {
        assert_eq!(
            f.fetch(&u(p), Kind::Html).await.unwrap_err(),
            FetchError::Address,
            "{p}"
        );
    }
    assert_eq!(target.count(), 0, "the redirect target was never contacted");
    assert_eq!(
        f.fetch(&u("/to-file"), Kind::Html).await.unwrap_err(),
        FetchError::Scheme
    );
    assert_eq!(
        f.fetch(&u("/loop"), Kind::Html).await.unwrap_err(),
        FetchError::TooManyRedirects
    );
    // 3 redirects are fine, a fourth is not.
    let chain = start_site(|r| {
        let n: usize = r.path.trim_start_matches('/').parse().unwrap_or(0);
        if n < 3 {
            Reply::redirect(&format!("/{}", n + 1))
        } else {
            page("end")
        }
    })
    .await;
    let f = Fetcher::new(local_cfg(&chain));
    assert!(f.fetch(&chain.url("/0"), Kind::Html).await.is_ok());
    let chain4 = start_site(|r| {
        let n: usize = r.path.trim_start_matches('/').parse().unwrap_or(0);
        if n < 4 {
            Reply::redirect(&format!("/{}", n + 1))
        } else {
            page("end")
        }
    })
    .await;
    let f = Fetcher::new(local_cfg(&chain4));
    assert_eq!(
        f.fetch(&chain4.url("/0"), Kind::Html).await.unwrap_err(),
        FetchError::TooManyRedirects
    );
}

#[tokio::test]
async fn a_json_document_is_whole_or_refused() {
    let site = start_site(|r| {
        let (ctype, len) = match r.path.as_str() {
            "/keys" => ("application/jwk-set+json; charset=utf-8", 100),
            "/full" => ("application/json", MAX_JSON_BYTES),
            "/big" => ("application/json", MAX_JSON_BYTES + 1),
            _ => ("text/html", 100),
        };
        Reply::with(ctype, vec![b' '; len])
    })
    .await;
    let f = Fetcher::new(local_cfg(&site));
    for (p, len) in [("/keys", 100), ("/full", MAX_JSON_BYTES)] {
        let got = f.fetch(&site.url(p), Kind::Json).await.unwrap();
        assert_eq!((got.body.len(), got.truncated), (len, false), "{p}");
    }
    for (p, want) in [
        ("/big", FetchError::TooLarge),
        ("/page", FetchError::ContentType),
    ] {
        let e = f.fetch(&site.url(p), Kind::Json).await.unwrap_err();
        assert_eq!(e, want, "{p}");
    }
}

#[tokio::test]
async fn bodies_content_types_and_time_are_capped() {
    let big = "<html><head><title>T</title></head><body>".to_owned() + &"x".repeat(2 * 1024 * 1024);
    let img_big = png(2000, 2000);
    let img_big_len = img_big.len();
    let site = start_site(move |r| match r.path.as_str() {
        "/big" => Reply::html(&big),
        "/json" => Reply::with("application/json", b"{\"a\":1}".to_vec()),
        "/svg" => Reply::with("image/svg+xml", b"<svg/>".to_vec()),
        "/html-as-image" => Reply::html("<title>x</title>"),
        "/slow" => page("slow").slow(Duration::from_secs(3)),
        "/img-big" => Reply::with("image/png", img_big.clone()),
        "/404" => Reply {
            status: 404,
            ..page("gone")
        },
        _ => page("x"),
    })
    .await;
    let f = Fetcher::new(FetchConfig {
        total_timeout: Duration::from_millis(400),
        max_html_bytes: 512 * 1024,
        max_image_bytes: img_big_len / 2,
        ..local_cfg(&site)
    });
    let got = f.fetch(&site.url("/big"), Kind::Html).await.unwrap();
    assert!(got.truncated);
    assert_eq!(got.body.len(), 512 * 1024);
    assert_eq!(
        f.fetch(&site.url("/json"), Kind::Html).await.unwrap_err(),
        FetchError::ContentType
    );
    assert_eq!(
        f.fetch(&site.url("/svg"), Kind::Image).await.unwrap_err(),
        FetchError::ContentType
    );
    assert_eq!(
        f.fetch(&site.url("/html-as-image"), Kind::Image)
            .await
            .unwrap_err(),
        FetchError::ContentType
    );
    assert_eq!(
        f.fetch(&site.url("/img-big"), Kind::Image)
            .await
            .unwrap_err(),
        FetchError::TooLarge
    );
    assert_eq!(
        f.fetch(&site.url("/404"), Kind::Html).await.unwrap_err(),
        FetchError::Status(404)
    );
    let t = std::time::Instant::now();
    assert_eq!(
        f.fetch(&site.url("/slow"), Kind::Html).await.unwrap_err(),
        FetchError::Timeout
    );
    assert!(
        t.elapsed() < Duration::from_secs(2),
        "the budget cut the wait"
    );
}

// ---------------------------------------------------------------- end to end

fn opts_for(site: &Site, tweak: impl FnOnce(&mut server_http::Config) + Send + 'static) -> Opts {
    let port = site.port;
    Opts {
        tweak: Box::new(move |c| {
            c.previews.allow_hosts = vec!["127.0.0.1".into()];
            c.previews.allow_ports = vec![port];
            tweak(c);
        }),
        ..Opts::default()
    }
}

type CardRow = (
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn cards(m: &Message) -> Vec<CardRow> {
    m.content
        .as_ref()
        .map(|c| {
            c.blocks
                .iter()
                .filter_map(|b| match b {
                    Block::Card {
                        title,
                        url,
                        description,
                        image_url,
                        site,
                    } => Some((
                        title.clone(),
                        url.clone(),
                        description.clone(),
                        image_url.clone(),
                        site.clone(),
                    )),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn wait_cards(c: &Client, conv: &str, ts: u64, n: usize) -> Message {
    for _ in 0..100 {
        let m = c.message(conv, ts).await;
        if cards(&m).len() >= n {
            return m;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("no {n} cards on the message");
}

fn rich_site() -> impl Fn(&common::site::Req) -> Reply + Send + Sync + 'static {
    let img = png(32, 16);
    move |r| match r.path.as_str() {
        "/article" => Reply::html(
            r#"<html><head><title>Plain title</title>
            <meta property="og:title" content="The &lt;b&gt;Article&lt;/b&gt;">
            <meta property="og:description" content="About things">
            <meta property="og:site_name" content="Example Times">
            <meta property="og:image" content="/img.png"></head></html>"#,
        ),
        "/img.png" => Reply::with("image/png", img.clone()),
        "/two" => page("Two"),
        "/three" => page("Three"),
        "/four" => page("Four"),
        "/other" => page("Other"),
        "/notitle" => Reply::html("<html><body>nothing</body></html>"),
        _ => Reply {
            status: 404,
            ..page("no")
        },
    }
}

#[tokio::test]
async fn a_posted_link_gets_a_card_with_a_proxied_image() {
    let site = start_site(rich_site()).await;
    let srv = TestServer::start_with(opts_for(&site, |_| {})).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let mut ws = a.events(None, None).await;
    ws.hello().await;
    let m = a
        .post(&g.id, &format!("read {}", site.url("/article")))
        .await;
    // The post answers at once, without cards; the update follows.
    assert!(cards(&m).is_empty());
    let mut seen = false;
    for _ in 0..30 {
        let ev = ws.event().await;
        if event_type(&ev.event) == "message_updated" {
            seen = true;
            break;
        }
    }
    assert!(seen, "message_updated after the card was attached");
    let m = a.message(&g.id, m.ts).await;
    let c = cards(&m);
    assert_eq!(c.len(), 1);
    let (title, url, desc, image, site_name) = &c[0];
    assert_eq!(title.as_deref(), Some("The Article"), "markup is stripped");
    assert_eq!(url, &site.url("/article"));
    assert_eq!(desc.as_deref(), Some("About things"));
    assert_eq!(site_name.as_deref(), Some("Example Times"));
    let image = image.clone().expect("image");
    assert!(
        image.starts_with(&srv.base),
        "the image is on the server's own origin: {image}"
    );
    // Another member sees it, and the image is served with the safe headers.
    let b = srv.client("bob").await;
    assert_eq!(cards(&b.message(&g.id, m.ts).await).len(), 1);
    let img = b.get(image.strip_prefix(&srv.base).unwrap()).await;
    img.expect(200);
    assert_eq!(img.body, png(32, 16));
    assert_eq!(img.headers["content-type"], "image/png");
    assert_eq!(img.headers["x-content-type-options"], "nosniff");
    assert_eq!(img.headers["content-security-policy"], "sandbox");
    // Clients without a token cannot read it.
    srv.stranger()
        .get(image.strip_prefix(&srv.base).unwrap())
        .await
        .expect(401);
    // History carries the card too, and a second post of the same link reuses
    // the cache: the page was fetched once.
    let again = a
        .post(&g.id, &format!("again {}", site.url("/article")))
        .await;
    wait_cards(&a, &g.id, again.ts, 1).await;
    let page_hits = site
        .requests()
        .iter()
        .filter(|r| r.path == "/article")
        .count();
    assert_eq!(page_hits, 1);
    let h = a.history(&g.id, "").await;
    assert!(h.messages.iter().any(|m| cards(m).len() == 1));
}

#[tokio::test]
async fn at_most_the_configured_number_of_links_get_cards() {
    let site = start_site(rich_site()).await;
    let srv = TestServer::start_with(opts_for(&site, |c| c.previews.max_links = 2)).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let text = format!(
        "{} {} {} {}",
        site.url("/two"),
        site.url("/three"),
        site.url("/four"),
        site.url("/other")
    );
    let m = a.post(&g.id, &text).await;
    let m = wait_cards(&a, &g.id, m.ts, 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let m2 = a.message(&g.id, m.ts).await;
    assert_eq!(cards(&m2).len(), 2);
    assert!(
        !site
            .requests()
            .iter()
            .any(|r| r.path == "/four" || r.path == "/other")
    );
}

#[tokio::test]
async fn editing_replaces_the_cards() {
    let site = start_site(rich_site()).await;
    let srv = TestServer::start_with(opts_for(&site, |_| {})).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, &site.url("/two")).await;
    wait_cards(&a, &g.id, m.ts, 1).await;
    a.edit_resp(
        &g.id,
        m.ts,
        &json!({"text": format!("now {}", site.url("/three"))}),
    )
    .await
    .expect(200);
    for _ in 0..100 {
        let c = cards(&a.message(&g.id, m.ts).await);
        if c.len() == 1 && c[0].0.as_deref() == Some("Three") {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the card did not follow the edit");
}

#[tokio::test]
async fn pages_without_a_title_or_description_make_no_card_and_are_not_retried() {
    let site = start_site(rich_site()).await;
    let srv = TestServer::start_with(opts_for(&site, |_| {})).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, &site.url("/notitle")).await;
    for _ in 0..100 {
        if site.count() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(cards(&a.message(&g.id, m.ts).await).is_empty());
    assert_eq!(site.count(), 1);
}

#[tokio::test]
async fn authors_and_admins_remove_a_preview_others_cannot() {
    let site = start_site(rich_site()).await;
    let srv = TestServer::start_with(opts_for(&site, |_| {})).await;
    let a = srv.client("alice").await; // owner
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let g = a.conversation("general").await;
    let p = |ts: u64| a.wpath(&format!("/conversations/{}/messages/{ts}/previews", g.id));
    let m1 = b.post(&g.id, &site.url("/two")).await;
    wait_cards(&b, &g.id, m1.ts, 1).await;
    c.delete(&p(m1.ts))
        .await
        .expect_error(403, protocol::ErrorCode::Forbidden);
    b.delete(&p(m1.ts)).await.expect(204);
    assert!(cards(&a.message(&g.id, m1.ts).await).is_empty());
    // Removing again is harmless, and an edit does not bring it back.
    b.delete(&p(m1.ts)).await.expect(204);
    b.edit_resp(
        &g.id,
        m1.ts,
        &json!({"text": format!("edited {}", site.url("/two"))}),
    )
    .await
    .expect(200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(cards(&a.message(&g.id, m1.ts).await).is_empty());
    // An admin removes someone else's card, one by link.
    let m2 = b
        .post(
            &g.id,
            &format!("{} {}", site.url("/three"), site.url("/four")),
        )
        .await;
    wait_cards(&b, &g.id, m2.ts, 2).await;
    let url = format!(
        "{}?url={}",
        p(m2.ts),
        site.url("/three").replace(':', "%3A").replace('/', "%2F")
    );
    a.delete(&url).await.expect(204);
    let left = cards(&a.message(&g.id, m2.ts).await);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0.as_deref(), Some("Four"));
}

#[tokio::test]
async fn the_server_switch_and_the_workspace_switch_turn_previews_off() {
    let site = start_site(rich_site()).await;
    // Server switch: no capability, no fetching.
    let off = TestServer::start_with(opts_for(&site, |c| c.previews.enabled = false)).await;
    let a = off.client("alice").await;
    assert!(
        !a.bootstrap()
            .await
            .capabilities
            .iter()
            .any(|c| c == "link_previews")
    );
    let g = a.conversation("general").await;
    let m = a.post(&g.id, &site.url("/two")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(cards(&a.message(&g.id, m.ts).await).is_empty());
    assert_eq!(site.count(), 0);
    // Workspace switch: admins only.
    let on = TestServer::start_with(opts_for(&site, |_| {})).await;
    let a = on.client("alice").await;
    let b = on.client("bob").await;
    assert!(
        a.bootstrap()
            .await
            .capabilities
            .iter()
            .any(|c| c == "link_previews")
    );
    let path = a.wpath("/admin/link-previews");
    b.send(
        reqwest::Method::PUT,
        &path,
        Some(br#"{"enabled":false}"#.to_vec()),
    )
    .await
    .expect(403);
    a.send(
        reqwest::Method::PUT,
        &path,
        Some(br#"{"enabled":false}"#.to_vec()),
    )
    .await
    .expect(200);
    assert_eq!(a.get(&path).await.json()["enabled"], false);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, &site.url("/two")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(cards(&a.message(&g.id, m.ts).await).is_empty());
    assert_eq!(site.count(), 0);
}

#[tokio::test]
async fn by_default_a_server_never_fetches_from_loopback() {
    let site = start_site(rich_site()).await;
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, &site.url("/article")).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(cards(&a.message(&g.id, m.ts).await).is_empty());
    assert_eq!(site.count(), 0);
}

#[tokio::test]
async fn permalinks_unfurl_per_viewer_and_never_over_http() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let leads = a.conversation("leads").await; // private: alice and bob
    let g = a.conversation("general").await;
    let secret = a.post(&leads.id, "The private plan").await;
    let link = format!("{}/m/{}", srv.base, secret.uuid);
    let m = a.post(&g.id, &format!("see {link}")).await;
    let m = wait_cards(&b, &g.id, m.ts, 1).await;
    let card = &cards(&m)[0];
    assert_eq!(card.2.as_deref(), Some("The private plan"));
    assert_eq!(card.1, link);
    assert_eq!(card.4.as_deref(), Some("#leads"));
    // Carol is not in the private channel: no card, no leak.
    let seen = c.message(&g.id, m.ts).await;
    assert!(cards(&seen).is_empty());
    assert!(
        !serde_json::to_string(&seen)
            .unwrap()
            .contains("private plan")
    );
    let h = c.history(&g.id, "").await;
    assert!(h.messages.iter().all(|m| cards(m).is_empty()));
    // After the target is deleted nobody sees it.
    a.delete_message(&leads.id, secret.ts).await.expect(204);
    assert!(cards(&b.message(&g.id, m.ts).await).is_empty());
}

#[tokio::test]
async fn deleting_a_message_drops_its_cards() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let site = start_site(rich_site()).await;
    let srv = TestServer::start_with(opts_for(&site, |_| {})).await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, &site.url("/two")).await;
    wait_cards(&a, &g.id, m.ts, 1).await;
    a.delete_message(&g.id, m.ts).await.expect(204);
    let db = rusqlite::Connection::open_with_flags(
        srv.dir.path().join("org.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let rows: i64 = db
        .query_row("SELECT COUNT(*) FROM link_cards", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
}

async fn subscribe(bot: &Client, rx: &Receiver, events: &[&str]) {
    bot.wpost(
        "/subscriptions",
        &json!({ "url": rx.url("/in"), "events": events }),
    )
    .await
    .expect(201);
}

/// Waits until `n` deliveries of `ty` arrived.
async fn wait_for(rx: &Receiver, ty: &str, n: usize) {
    for _ in 0..100 {
        if count(rx, ty) >= n {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("expected {n} {ty}, got {:?}", got(rx));
}

/// A tiny image host: `*.png` is a PNG, anything else plain text.
struct Images {
    port: u16,
}

impl Images {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

async fn start_images() -> Images {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = head.split(' ').nth(1).unwrap_or_default().to_owned();
                let (ty, body) = if path.ends_with(".png") {
                    ("image/png", png(16, 16))
                } else {
                    ("text/plain", b"nope".to_vec())
                };
                let h = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ty}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(h.as_bytes()).await;
                let _ = s.write_all(&body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    Images { port }
}

fn link_msg(host: &str) -> String {
    format!("look at https://{host}/doc/1 now")
}

async fn card_of(c: &Client, conv: &str, ts: u64) -> Vec<Value> {
    let m = serde_json::to_value(c.message(conv, ts).await).unwrap();
    m["content"]["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["type"] == "card")
        .cloned()
        .collect()
}

#[tokio::test]
async fn an_app_unfurls_links_on_approved_domains_and_the_card_replaces_the_server_one() {
    let rx = start_receiver(|_| Answer::ok()).await;
    let img = start_images().await;
    let srv = start_with({
        let (p1, p2) = (rx.port, img.port);
        move |c| {
            c.previews.allow_hosts = vec!["127.0.0.1".into()];
            c.previews.allow_ports = vec![p1, p2];
            c.deliveries.allow_hosts = vec!["127.0.0.1".into()];
            c.deliveries.allow_ports = vec![p1, p2];
            c.deliveries.allow_http = true;
        }
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "unfurler", Some(&g.id)).await;
    subscribe(&bot, &rx, &["link_shared"]).await;

    // Domains are validated and bounded.
    for bad in [
        "localhost",
        "Exa mple.com",
        "http://example.com",
        "1.2.3.4",
        "*.example.com",
    ] {
        bot.wput(
            &format!("/bots/{bot_id}/link-domains"),
            &json!({ "domains": [bad] }),
        )
        .await
        .expect(400);
    }
    let many: Vec<String> = (0..11).map(|n| format!("d{n}.example.com")).collect();
    bot.wput(
        &format!("/bots/{bot_id}/link-domains"),
        &json!({ "domains": many }),
    )
    .await
    .expect(413);
    // The app registers its own domain; it waits for an admin.
    let r = bot
        .wput(
            &format!("/bots/{bot_id}/link-domains"),
            &json!({ "domains": ["docs.example.com"] }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["items"][0]["state"], "pending");
    let m0 = b.post(&g.id, &link_msg("docs.example.com")).await;
    // Another person may not list or approve.
    b.wget(&format!("/bots/{bot_id}/link-domains"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.wpost(
        &format!("/bots/{bot_id}/link-domains/docs.example.com/approve"),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    bot.wpost(
        &format!("/conversations/{}/messages/{}/unfurl", g.id, m0.ts),
        &json!({ "links": [{ "url": "https://docs.example.com/doc/1", "title": "t" }] }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(count(&rx, "link_shared"), 0, "pending domains hear nothing");

    a.wpost(
        &format!("/bots/{bot_id}/link-domains/docs.example.com/approve"),
        &json!({}),
    )
    .await
    .expect(200);
    let all = a.wget("/link-domains").await.expect(200).json();
    assert_eq!(all["items"][0]["state"], "approved");
    let m = b.post(&g.id, &link_msg("docs.example.com")).await;
    // A look-alike host does not match.
    b.post(&g.id, &link_msg("docs.example.com.evil.net")).await;
    b.post(&g.id, &link_msg("xdocs.example.com")).await;
    wait_for(&rx, "link_shared", 1).await;
    let ev = got(&rx).remove(0).1;
    assert_eq!(ev["message_ts"], json!(m.ts));
    assert_eq!(ev["links"][0]["url"], "https://docs.example.com/doc/1");
    assert_eq!(ev["links"][0]["domain"], "docs.example.com");
    assert_eq!(count(&rx, "link_shared"), 1, "{:?}", got(&rx));

    let url = "https://docs.example.com/doc/1".to_owned();

    let path = format!("/conversations/{}/messages/{}/unfurl", g.id, m.ts);
    // Only the message's own links, only on approved domains, bounded fields.
    for bad in [
        json!({ "links": [{ "url": "https://docs.example.com/other", "title": "t" }] }),
        json!({ "links": [{ "url": "https://docs.example.com/doc/1" }] }),
        json!({ "links": [{ "url": "https://docs.example.com/doc/1", "title": "x".repeat(121) }] }),
        json!({ "links": [{ "url": "https://docs.example.com/doc/1", "text": "x".repeat(501) }] }),
        json!({ "links": [] }),
    ] {
        let s = bot.wpost(&path, &bad).await.status;
        assert!(s == 400 || s == 403, "{s} for {bad}");
    }
    let r = bot
        .wpost(
            &path,
            &json!({ "links": [{
                "url": url, "title": "Doc one", "text": "The first document",
                "image_url": img.url("/pic.png"),
            }] }),
        )
        .await;
    r.expect(200);
    let cards = card_of(&b, &g.id, m.ts).await;
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0]["title"], "Doc one");
    assert_eq!(cards[0]["description"], "The first document");
    assert_eq!(cards[0]["site"], "unfurler");
    let image = cards[0]["image_url"].as_str().unwrap();
    assert!(image.contains("/previews/"), "{image}");
    b.get(image.strip_prefix(&srv.base).unwrap())
        .await
        .expect(200);

    // The author removes it; the app cannot put it back.
    b.wdelete(&format!(
        "/conversations/{}/messages/{}/previews",
        g.id, m.ts
    ))
    .await
    .expect(204);
    assert!(card_of(&b, &g.id, m.ts).await.is_empty());
    bot.wpost(
        &path,
        &json!({ "links": [{ "url": url, "title": "again" }] }),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    // An image that is not an image is refused, a missing file too.
    let m2 = b.post(&g.id, &link_msg("docs.example.com")).await;
    let p2 = format!("/conversations/{}/messages/{}/unfurl", g.id, m2.ts);
    bot.wpost(
        &p2,
        &json!({ "links": [{ "url": url, "title": "t", "image_url": img.url("/nope.txt") }] }),
    )
    .await
    .expect(400);
    bot.wpost(
        &p2,
        &json!({ "links": [{ "url": url, "title": "t", "image_file": "f_missing" }] }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    // An uploaded image works too.
    let filebot = bot_client(
        &srv,
        &a,
        &bot_id,
        &test_support::sc::of(&[
            test_support::sc::READS,
            test_support::sc::WRITES,
            test_support::sc::FILES,
        ]),
    )
    .await;
    let f = filebot.upload("p.png", "image/png", png(8, 8)).await;
    bot.wpost(
        &p2,
        &json!({ "links": [{ "url": url, "title": "t", "image_file": f.id }] }),
    )
    .await
    .expect(200);
    assert!(
        card_of(&a, &g.id, m2.ts).await[0]["image_url"]
            .as_str()
            .unwrap()
            .contains("/previews/")
    );
    // An admin removes cards of someone else's message too.
    a.wdelete(&format!(
        "/conversations/{}/messages/{}/previews",
        g.id, m2.ts
    ))
    .await
    .expect(204);
    assert!(card_of(&a, &g.id, m2.ts).await.is_empty());
}

#[tokio::test]
async fn the_app_card_replaces_the_server_made_one_and_survives_later_fetch_rounds() {
    // Previews are off, so nothing but this test makes a server card.
    let srv = start_with(|c| c.previews.enabled = false).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "replacer", Some(&g.id)).await;
    a.wput(
        &format!("/bots/{bot_id}/link-domains"),
        &json!({ "domains": ["docs.example.com"] }),
    )
    .await
    .expect(200);
    let url = "https://docs.example.com/doc/1".to_owned();
    // Five links in a message: the fifth still counts as the message's.
    let text = format!(
        "{} https://a.example.net/1 https://a.example.net/2 https://a.example.net/3 https://a.example.net/4",
        url
    );
    let m = b.post(&g.id, &text).await;
    let ws = a.bootstrap().await.workspace.id;
    let seed = |urls: Vec<String>, title: &str| {
        let (ws, c, ts, t) = (ws.clone(), g.id.clone(), m.ts, title.to_owned());
        let st = srv.storage();
        async move {
            server_http::store::blocking(&st, move |s| {
                let res: Vec<_> = urls
                    .iter()
                    .map(|u| {
                        (
                            u.clone(),
                            Some(server_http::store::StoredCard {
                                title: Some(t.clone()),
                                ..Default::default()
                            }),
                        )
                    })
                    .collect();
                sql(s).preview_attach(&ws, &c, ts, &urls, &res)
            })
            .await
            .unwrap();
        }
    };
    seed(vec![url.clone()], "Server title").await;
    assert_eq!(card_of(&b, &g.id, m.ts).await[0]["title"], "Server title");
    bot.wpost(
        &format!("/conversations/{}/messages/{}/unfurl", g.id, m.ts),
        &json!({ "links": [{ "url": url, "title": "App title" }] }),
    )
    .await
    .expect(200);
    assert_eq!(card_of(&b, &g.id, m.ts).await[0]["title"], "App title");
    // A later server round does not bring its card back.
    seed(vec![url.clone()], "Server title again").await;
    let cards = card_of(&b, &g.id, m.ts).await;
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0]["title"], "App title");
    // Editing the link away drops the app card with it.
    b.patch_json(
        &b.wpath(&format!("/conversations/{}/messages/{}", g.id, m.ts)),
        &json!({ "text": "no link now" }),
    )
    .await
    .expect(200);
    seed(vec![], "x").await;
    assert!(card_of(&b, &g.id, m.ts).await.is_empty());
}

#[tokio::test]
async fn an_app_outside_the_conversation_cannot_unfurl_and_admin_domains_are_approved_at_once() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (bot_id, bot) = full_bot(&srv, &a, "outsider", None).await;
    // An admin registers for the bot: approved straight away.
    let r = a
        .wput(
            &format!("/bots/{bot_id}/link-domains"),
            &json!({ "domains": ["docs.example.com"] }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["items"][0]["state"], "approved");
    // A person who is neither owner nor admin cannot register for it.
    b.wput(
        &format!("/bots/{bot_id}/link-domains"),
        &json!({ "domains": ["x.example.com"] }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    let m = b.post(&g.id, &link_msg("docs.example.com")).await;
    bot.wpost(
        &format!("/conversations/{}/messages/{}/unfurl", g.id, m.ts),
        &json!({ "links": [{ "url": "https://docs.example.com/doc/1", "title": "t" }] }),
    )
    .await
    .expect_error(403, ErrorCode::NotMember);
    // A person is not an app.
    b.wpost(
        &format!("/conversations/{}/messages/{}/unfurl", g.id, m.ts),
        &json!({ "links": [{ "url": "https://docs.example.com/doc/1", "title": "t" }] }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn a_preview_image_is_served_only_to_readers_of_a_card_that_shows_it() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = start_with(|c| c.previews.enabled = true).await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let sha = "ab".repeat(32);
    let priv_ = a
        .post_json(
            &a.wpath("/conversations"),
            &json!({ "kind": "private", "name": "closed" }),
        )
        .await
        .expect(201)
        .json();
    let conv = priv_["id"].as_str().unwrap().to_owned();
    let m = a.post(&conv, "see https://example.test/x").await;
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute(
        "INSERT INTO preview_images (sha256, mime, size, created) VALUES (?1, 'image/png', 10, 1)",
        [&sha],
    )
    .unwrap();
    db.execute(
        "INSERT INTO link_cards (conversation, ts, url, pos, card_json, hidden, fetched)
         VALUES (?1, ?2, 'https://example.test/x', 0, ?3, 0, 1)",
        rusqlite::params![
            conv,
            m.ts as i64,
            json!({ "image_url": format!("{}/v1/workspaces/{}/previews/{sha}", srv.base, a.ws) })
                .to_string()
        ],
    )
    .unwrap();
    let path = a.wpath(&format!("/previews/{sha}"));
    let etag = format!("\"{sha}\"");
    let get = |cl: &Client| {
        let (u, p, t) = (cl.url(&path), cl.token.clone(), etag.clone());
        async move {
            reqwest::Client::new()
                .get(u)
                .bearer_auth(p)
                .header("if-none-match", t)
                .send()
                .await
                .unwrap()
                .status()
                .as_u16()
        }
    };
    assert_eq!(get(&a).await, 304);
    assert_eq!(get(&c).await, 404, "carol cannot read the private channel");
}

#[tokio::test]
async fn eviction_keeps_images_a_live_card_still_shows() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "link").await;
    let keep_sha = "cd".repeat(32);
    let db = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
    db.execute(
        "INSERT INTO link_cards (conversation, ts, url, pos, card_json, hidden, fetched)
         VALUES (?1, ?2, 'https://example.test/y', 0, ?3, 0, 1)",
        rusqlite::params![
            g.id,
            m.ts as i64,
            json!({ "image_url": format!("/v1/workspaces/w/previews/{keep_sha}") }).to_string()
        ],
    )
    .unwrap();
    let st = srv.storage();
    let rec = |sha: &str| server_http::store::PreviewImage {
        sha256: sha.to_owned(),
        mime: "image/png".into(),
        size: 1,
    };
    sql(&*st).preview_image_record(&rec(&keep_sha), 1).unwrap();
    sql(&*st)
        .preview_image_record(&rec(&"01".repeat(32)), 1)
        .unwrap();
    let gone = sql(&*st)
        .preview_image_record(&rec(&"02".repeat(32)), 1)
        .unwrap();
    assert!(!gone.contains(&keep_sha), "{gone:?}");
    assert!(sql(&*st).preview_image(&keep_sha).unwrap().is_some());
}

async fn start_counting_images() -> (u16, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h2 = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                break;
            };
            let hits = h2.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
                let _ = s.read(&mut buf).await.unwrap_or(0);
                hits.fetch_add(1, Ordering::SeqCst);
                let body = png(16, 16);
                let h = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(h.as_bytes()).await;
                let _ = s.write_all(&body).await;
                let _ = s.shutdown().await;
            });
        }
    });
    (port, hits)
}

#[tokio::test]
async fn the_image_proxy_asks_a_remote_host_once_for_the_same_address() {
    let (port, hits) = start_counting_images().await;
    let srv = start_with(move |c| {
        c.previews.allow_hosts = vec!["127.0.0.1".into()];
        c.previews.allow_ports = vec![port];
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (_, bot) = full_bot(&srv, &a, "pics", Some(&g.id)).await;
    let m = bot
        .post_resp(
            &g.id,
            &json!({ "text": "hello", "content": { "blocks": [
                { "type": "paragraph", "inlines": [{ "type": "text", "text": "hello" }] },
                { "type": "image", "url": format!("http://127.0.0.1:{port}/a.png") }] } }),
        )
        .await;
    m.expect(201);
    let ts = m.json()["ts"].as_u64().unwrap();
    let path = format!("/conversations/{}/messages/{ts}/images/0", g.id);
    for c in [&b, &a, &b] {
        let r = c.wget(&path).await;
        r.expect(200);
        assert_eq!(r.body, png(16, 16));
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1);
}

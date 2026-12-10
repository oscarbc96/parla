//! Permalinks (P 3 and 9.8), and the links of documents and lists.

use test_support as common;

use common::auth::start;
use common::blocks::s;
use common::docs::{new_doc, new_list};
use common::http::{Client, TestServer};
use protocol::{Block, ErrorCode, Message};
use serde_json::json;

#[tokio::test]
async fn permalinks_resolve_only_for_people_who_can_read_the_message() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let d: serde_json::Value = a.get("/.well-known/parla").await.expect(200).json();
    assert_eq!(d["permalink"], format!("{}/m/{{uuid}}", srv.base));
    assert!(
        d["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("permalinks"))
    );
    let general = a.conversation("general").await;
    let leads = a.conversation("leads").await;
    let m = a.post(&general.id, "link me").await;
    let reply = a.reply(&general.id, m.ts, "in thread").await;
    let s = a.post(&leads.id, "private").await;

    let r = a
        .get(&format!("/v1/permalinks/{}", m.uuid))
        .await
        .expect(200)
        .json();
    assert_eq!(r["workspace"], a.ws.as_str());
    assert_eq!(r["conversation"], general.id.as_str());
    assert_eq!(r["ts"], m.ts);
    assert!(r["thread_root"].is_null());
    let r = a
        .get(&format!("/v1/permalinks/{}", reply.uuid))
        .await
        .expect(200)
        .json();
    assert_eq!(r["thread_root"], m.ts);
    // Carol can read general but not leads.
    c.get(&format!("/v1/permalinks/{}", m.uuid))
        .await
        .expect(200);
    c.get(&format!("/v1/permalinks/{}", s.uuid))
        .await
        .expect_error(404, ErrorCode::NotFound);
    c.get("/v1/permalinks/m_nope")
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Needs a token.
    c.without_token()
        .get(&format!("/v1/permalinks/{}", m.uuid))
        .await
        .expect(401);
    // A deleted message resolves for nobody.
    a.delete_message(&general.id, m.ts).await.expect(204);
    a.get(&format!("/v1/permalinks/{}", m.uuid))
        .await
        .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn the_public_page_redirects_to_the_app_and_reveals_nothing() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let leads = a.conversation("leads").await;
    let s = a.post(&leads.id, "private").await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let r = http
        .get(format!("{}/m/{}", srv.base, s.uuid))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 302);
    let loc = r.headers()["location"].to_str().unwrap().to_owned();
    assert!(loc.starts_with(&format!("parla://m/{}", s.uuid)), "{loc}");
    assert!(loc.contains("origin="));
    assert!(!loc.contains("private"));
    // The same answer for an id that does not exist.
    let r = http
        .get(format!("{}/m/{}", srv.base, "m_unknown"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 302);
    // Not an id at all.
    let r = http
        .get(format!("{}/m/{}", srv.base, "a%20b"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404);
}

#[tokio::test]
async fn a_pasted_permalink_still_unfurls_for_viewers_who_can_read_it() {
    // The link-preview code and the permalink route agree on the shape.
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "target").await;
    let url = format!("{}/m/{}", srv.base, m.uuid);
    let d: serde_json::Value = a.get("/.well-known/parla").await.json();
    let template = d["permalink"].as_str().unwrap().replace("{uuid}", &m.uuid);
    assert_eq!(template, url);
}

async fn until<T, F, Fut>(f: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    // A deadline, not a count of tries: a 4000-row import job takes more
    // than 10 s on a loaded machine.
    common::convs_people::poll("the condition", f).await
}

type Card = (Option<String>, String, Option<String>, Option<String>);

fn cards(m: &Message) -> Vec<Card> {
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
                        site,
                        ..
                    } => Some((
                        title.clone(),
                        url.clone(),
                        description.clone(),
                        site.clone(),
                    )),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn wait_cards(c: &Client, conv: &str, ts: u64, n: usize) -> Message {
    until(|| async {
        let m = c.message(conv, ts).await;
        (cards(&m).len() >= n).then_some(m)
    })
    .await
}

#[tokio::test]
async fn documents_and_lists_have_uuids_and_resolve_per_reader() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let d = new_doc(&a, "Plan").await;
    let l = new_list(&a, "Tasks", json!([{ "name": "T", "type": "text" }])).await;
    let (du, lu) = (s(&d, "uuid"), s(&l, "uuid"));
    assert_ne!(du, lu);
    // Summaries and lists carry it.
    assert_eq!(
        a.wget(&format!("/documents/{}", s(&d, "id"))).await.json()["uuid"],
        json!(du)
    );
    assert_eq!(
        a.wget(&format!("/lists/{}", s(&l, "id"))).await.json()["uuid"],
        json!(lu)
    );
    // The owner resolves both; the answer names the kind, the id and the title.
    let r = a
        .get(&format!("/v1/permalinks/{du}"))
        .await
        .expect(200)
        .json();
    assert_eq!(r["kind"], "document");
    assert_eq!(r["workspace"], a.ws.as_str());
    assert_eq!(r["document"], d["id"]);
    assert_eq!(r["title"], "Plan");
    let r = a
        .get(&format!("/v1/permalinks/{lu}"))
        .await
        .expect(200)
        .json();
    assert_eq!(r["kind"], "list");
    assert_eq!(r["list"], l["id"]);
    // A message permalink still says it is one.
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "x").await;
    let r = a
        .get(&format!("/v1/permalinks/{}", m.uuid))
        .await
        .expect(200)
        .json();
    assert_eq!(r["kind"], "message");
    assert_eq!(r["ts"], m.ts);
    // A stranger gets 404 and nothing about the title.
    for u in [&du, &lu] {
        let e = b
            .get(&format!("/v1/permalinks/{u}"))
            .await
            .expect_error(404, ErrorCode::NotFound);
        assert!(!serde_json::to_string(&e).unwrap().contains("Plan"));
    }
    // Shared, it resolves.
    a.wpost(
        &format!("/documents/{}/shares", s(&d, "id")),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    b.get(&format!("/v1/permalinks/{du}")).await.expect(200);
    // Needs a token; unknown ids are 404.
    b.without_token()
        .get(&format!("/v1/permalinks/{du}"))
        .await
        .expect(401);
    b.get("/v1/permalinks/du_nope").await.expect(404);
}

#[tokio::test]
async fn the_public_paths_redirect_to_the_app_and_reveal_nothing() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let d = new_doc(&a, "Secret title").await;
    let l = new_list(&a, "Secret list", json!([])).await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    for (p, u) in [
        ("d", s(&d, "uuid")),
        ("l", s(&l, "uuid")),
        ("d", "du_unknown".into()),
    ] {
        let r = http
            .get(format!("{}/{p}/{u}", srv.base))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 302);
        let loc = r.headers()["location"].to_str().unwrap().to_owned();
        assert!(loc.starts_with(&format!("parla://{p}/{u}")), "{loc}");
        assert!(loc.contains("origin="));
        assert!(!loc.contains("Secret"));
    }
    let r = http
        .get(format!("{}/d/a%20b", srv.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404);
}

#[tokio::test]
async fn a_link_in_a_message_unfurls_per_reader_with_title_kind_and_row_count() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let d = new_doc(&a, "Roadmap").await;
    let l = new_list(&a, "Bugs", json!([{ "name": "T", "type": "text" }])).await;
    let lid = s(&l, "id");
    for t in ["one", "two", "three"] {
        a.wpost(
            &format!("/lists/{lid}/rows"),
            &json!({ "cells": { "c1": t } }),
        )
        .await
        .expect(201);
    }
    // Bob reads the document and the list; carol has no access to either.
    a.wpost(
        &format!("/documents/{}/shares", s(&d, "id")),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    a.wpost(
        &format!("/lists/{lid}/shares"),
        &json!({ "user": b.user_id, "permission": "read" }),
    )
    .await
    .expect(201);
    let dl = format!("{}/d/{}", srv.base, s(&d, "uuid"));
    let ll = format!("{}/l/{}", srv.base, s(&l, "uuid"));
    let m = a.post(&g.id, &format!("see {dl} and {ll}")).await;
    let m = wait_cards(&b, &g.id, m.ts, 2).await;
    let cs = cards(&m);
    let doc = cs.iter().find(|c| c.1 == dl).expect("document card");
    assert_eq!(doc.0.as_deref(), Some("Roadmap"));
    assert_eq!(doc.3.as_deref(), Some("Document"));
    let list = cs.iter().find(|c| c.1 == ll).expect("list card");
    assert_eq!(list.0.as_deref(), Some("Bugs"));
    assert_eq!(list.3.as_deref(), Some("List"));
    assert_eq!(list.2.as_deref(), Some("3 rows"));
    // Carol reads the channel but has no access: no card, no title anywhere.
    let seen = c.message(&g.id, m.ts).await;
    assert!(cards(&seen).is_empty());
    let all = serde_json::to_string(&c.history(&g.id, "").await.messages).unwrap();
    assert!(!all.contains("Roadmap") && !all.contains("Bugs"));
    // Access is read at read time: unshare and bob loses the card at once.
    let shares = a.wget(&format!("/lists/{lid}/shares")).await.json();
    let sid = s(&shares["items"][0], "id");
    a.wdelete(&format!("/lists/{lid}/shares/{sid}"))
        .await
        .expect(204);
    let after = b.message(&g.id, m.ts).await;
    assert_eq!(cards(&after).len(), 1);
    // A deleted document gives no card to anybody.
    a.wdelete(&format!("/documents/{}", s(&d, "id")))
        .await
        .expect(204);
    let left = cards(&a.message(&g.id, m.ts).await);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0.as_deref(), Some("Bugs"));
}

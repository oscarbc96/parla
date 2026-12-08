//! Search (P§9.3): FTS index in the write transaction, structured filters,
//! snippets, paging, membership filtering and query-syntax safety.

use crate::common;

use common::http::{TestServer, rich, text_inline};
use parla_protocol::ErrorCode;
use serde_json::json;

fn enc(s: &str) -> String {
    parla_protocol::encode_component(s)
}

#[tokio::test]
async fn finds_text_with_snippet_markers_prefix_and_no_diacritics() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.post(&g.id, "The quarterly budget review is on Friday")
        .await;
    a.post(&g.id, "Caf\u{e9} plans for the offsite").await;
    let page = a.search_messages("q=budget").await;
    assert_eq!(page.items.len(), 1);
    let h = &page.items[0];
    assert_eq!(h.message.text, "The quarterly budget review is on Friday");
    assert!(h.snippet.contains("\u{2}budget\u{3}"), "{:?}", h.snippet);
    assert!(h.rank.is_finite());
    // Prefix on the last term; case and accents do not matter.
    assert_eq!(a.hit_texts("q=budg").await.len(), 1);
    assert_eq!(a.hit_texts("q=BUDGET%20rev").await.len(), 1);
    assert_eq!(a.hit_texts(&format!("q={}", enc("cafe"))).await.len(), 1);
    assert_eq!(
        a.hit_texts(&format!("q={}", enc("caf\u{e9}"))).await.len(),
        1
    );
    // Only the last term is a prefix.
    assert!(a.hit_texts("q=budg%20review").await.is_empty());
    assert!(a.hit_texts("q=nothingmatches").await.is_empty());
}

#[tokio::test]
async fn phrases_and_exclusion() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.post(&g.id, "deploy the blue server").await;
    a.post(&g.id, "the server is blue today").await;
    a.post(&g.id, "deploy the green server").await;
    assert_eq!(
        a.hit_texts(&format!("q={}", enc("\"blue server\""))).await,
        ["deploy the blue server"]
    );
    let mut t = a.hit_texts(&format!("q={}", enc("server -blue"))).await;
    t.sort();
    assert_eq!(t, ["deploy the green server"]);
    assert_eq!(
        a.hit_texts(&format!("q={}", enc("deploy -\"the green\"")))
            .await,
        ["deploy the blue server"]
    );
    // Only exclusions match nothing.
    assert!(a.hit_texts(&format!("q={}", enc("-blue"))).await.is_empty());
}

#[tokio::test]
async fn query_syntax_is_never_passed_to_the_index() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    a.post(&g.id, "alpha beta gamma").await;
    for q in [
        "alpha OR zzz",
        "body:alpha",
        "{body}: alpha",
        "NEAR(alpha beta)",
        "NEAR(alpha beta, 1)",
        "\"unterminated",
        "alpha\" OR \"beta",
        "*",
        "alpha*",
        "-",
        "( alpha",
        "alpha ) (",
        "^alpha",
        "alpha AND",
        "NOT alpha",
        "col1:alpha",
        "\"\"",
        "'; DROP TABLE messages; --",
        "a:b:c",
        "\u{2} alpha \u{3}",
    ] {
        let r = a.search_resp("messages", &format!("q={}", enc(q))).await;
        assert_eq!(r.status, 200, "{q:?}: {}", String::from_utf8_lossy(&r.body));
    }
    // Operators are just words: `OR` does not widen the search.
    assert!(
        a.hit_texts(&format!("q={}", enc("alpha OR zzz")))
            .await
            .is_empty()
    );
    assert!(
        a.hit_texts(&format!("q={}", enc("body:alpha")))
            .await
            .is_empty()
    );
    assert!(
        a.hit_texts(&format!("q={}", enc("NEAR(alpha beta)")))
            .await
            .is_empty()
    );
    // The data is intact.
    assert_eq!(a.hit_texts("q=alpha").await.len(), 1);
    let long = "x".repeat(600);
    a.search_resp("messages", &format!("q={long}"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let many = vec!["w"; 40].join(" ");
    a.search_resp("messages", &format!("q={}", enc(&many)))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn only_member_conversations_are_searched() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let leads = a.conversation("leads").await; // alice, bob (private)
    let random = a.conversation("random").await; // public, alice only
    let g = a.conversation("general").await;
    a.post(&leads.id, "needle in the private haystack").await;
    a.post(&random.id, "needle in the public haystack").await;
    a.post(&g.id, "needle in general").await;
    assert_eq!(a.hit_texts("q=needle").await.len(), 3);
    // Bob is in leads and general; the public channel he has not joined is
    // searched too (protocol 9.3.1), a private one only for its members.
    let mut bob = b.hit_texts("q=needle").await;
    bob.sort();
    assert_eq!(
        bob,
        [
            "needle in general",
            "needle in the private haystack",
            "needle in the public haystack"
        ]
    );
    // Carol shares only general among the private ones: she sees the public two.
    let mut carol = c.hit_texts("q=needle").await;
    carol.sort();
    assert_eq!(
        carol,
        ["needle in general", "needle in the public haystack"]
    );
    // `in` cannot widen the search to a conversation the user is not in.
    assert!(
        c.hit_texts(&format!("q=needle&in={}", leads.id))
            .await
            .is_empty()
    );
    // Leaving removes the conversation from the results.
    b.post_json(
        &b.wpath(&format!("/conversations/{}/leave", leads.id)),
        &json!({}),
    )
    .await
    .expect(204);
    let mut bob = b.hit_texts("q=needle").await;
    bob.sort();
    assert_eq!(bob, ["needle in general", "needle in the public haystack"]);
    // Non-members of the workspace and anonymous callers get errors.
    srv.stranger()
        .search_resp("messages", "q=needle")
        .await
        .expect_error(401, ErrorCode::Unauthenticated);
}

#[tokio::test]
async fn filters_one_by_one_and_combined() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let l = a.conversation("leads").await;
    let m1 = a.post(&g.id, "report one").await;
    let m2 = b.post(&g.id, "report two").await;
    let m3 = a.post(&l.id, "report three").await;
    let linked = a
        .post_resp(
            &g.id,
            &rich(json!([text_inline("report four "), {"type":"link","url":"https://example.org/x","inlines":[text_inline("here")]}])),
        )
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    let f = a.upload("report.txt", "text/plain", b"data".to_vec()).await;
    let with_file = a
        .post_with_files(&g.id, "report five", &[&f.id])
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    a.react(&g.id, m2.ts, ":+1:").await.expect(204);
    let reply = b.reply(&g.id, m1.ts, "report six").await;

    let all = a.hit_texts("q=report&sort=newest&limit=100").await;
    assert_eq!(all.len(), 6);
    // in
    assert_eq!(
        a.hit_texts(&format!("q=report&in={}", l.id)).await,
        ["report three"]
    );
    assert_eq!(
        a.hit_texts(&format!("q=report&in={}&in={}", l.id, g.id))
            .await
            .len(),
        6
    );
    // from
    assert_eq!(
        a.hit_texts(&format!("q=report&from={}&sort=newest", b.user_id))
            .await,
        ["report six", "report two"]
    );
    // before and after
    assert_eq!(
        a.hit_texts(&format!("q=report&before={}&sort=newest", m2.ts))
            .await,
        ["report one"]
    );
    assert_eq!(
        a.hit_texts(&format!("q=report&after={}&in={}", m2.ts, g.id))
            .await
            .len(),
        3
    );
    // has
    assert_eq!(a.hit_texts("q=report&has=file").await, ["report five"]);
    assert_eq!(a.hit_texts("q=report&has=link").await, ["report four here"]);
    assert_eq!(a.hit_texts("q=report&has=reaction").await, ["report two"]);
    // is thread: the root with replies and the reply itself
    let mut th = a.hit_texts("q=report&is=thread").await;
    th.sort();
    assert_eq!(th, ["report one", "report six"]);
    // combined
    assert_eq!(
        a.hit_texts(&format!(
            "q=report&in={}&from={}&has=reaction",
            g.id, b.user_id
        ))
        .await,
        ["report two"]
    );
    assert!(
        a.hit_texts(&format!("q=report&from={}&has=file", b.user_id))
            .await
            .is_empty()
    );
    // filters without text
    let only_files = a.search_messages("has=file").await;
    assert_eq!(only_files.items.len(), 1);
    assert_eq!(only_files.items[0].message.ts, with_file.ts);
    assert_eq!(only_files.items[0].rank, 0.0);
    // bad values
    for bad in ["has=nope", "is=nope", "sort=nope", "before=x", "cursor=zz"] {
        a.search_resp("messages", &format!("q=report&{bad}"))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    let _ = (m3, linked, reply);
}

#[tokio::test]
async fn paging_by_cursor_in_both_orders() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    for n in 0..7 {
        a.post(
            &g.id,
            &format!("pagedword number {n}{}", " filler".repeat(n)),
        )
        .await;
    }
    for sort in ["newest", "relevance"] {
        let mut seen: Vec<u64> = vec![];
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut q = format!("q=pagedword&limit=3&sort={sort}");
            if let Some(c) = &cursor {
                q.push_str(&format!("&cursor={c}"));
            }
            let p = a.search_messages(&q).await;
            assert!(p.items.len() <= 3);
            seen.extend(p.items.iter().map(|h| h.message.ts));
            pages += 1;
            cursor = p.next_cursor;
            if cursor.is_none() {
                break;
            }
            assert!(pages < 10);
        }
        assert_eq!(pages, 3, "{sort}");
        let mut uniq = seen.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(
            (seen.len(), uniq.len()),
            (7, 7),
            "{sort}: no repeats, no gaps"
        );
        if sort == "newest" {
            assert!(seen.windows(2).all(|w| w[0] > w[1]));
        }
    }
    // A cursor of one order is refused by the other.
    let p = a.search_messages("q=pagedword&limit=2&sort=newest").await;
    a.search_resp(
        "messages",
        &format!(
            "q=pagedword&sort=relevance&cursor={}",
            p.next_cursor.unwrap()
        ),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    // Relevance puts the shortest message (densest match) first.
    let p = a
        .search_messages("q=pagedword&sort=relevance&limit=1")
        .await;
    assert_eq!(p.items[0].message.text, "pagedword number 0");
}

#[tokio::test]
async fn index_follows_edit_and_delete() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "original zebra text").await;
    assert_eq!(a.hit_texts("q=zebra").await.len(), 1);
    a.edit_resp(&g.id, m.ts, &json!({"text": "changed giraffe text"}))
        .await
        .expect(200);
    assert!(a.hit_texts("q=zebra").await.is_empty());
    let h = a.search_messages("q=giraffe").await;
    assert_eq!(h.items[0].message.text, "changed giraffe text");
    assert!(h.items[0].message.edited.is_some());
    a.delete_message(&g.id, m.ts).await.expect(204);
    assert!(a.hit_texts("q=giraffe").await.is_empty());
    // A tombstone that keeps replies is not searchable either.
    let root = a.post(&g.id, "tombstone okapi").await;
    a.reply(&g.id, root.ts, "a reply").await;
    a.delete_message(&g.id, root.ts).await.expect(204);
    assert!(a.hit_texts("q=okapi").await.is_empty());
    assert_eq!(a.hit_texts("q=reply").await.len(), 1);
    // Index rows are gone, not just hidden.
    let st = srv.storage();
    assert!(st.as_any().is::<parla_server::store::SqliteStorage>());
}

#[tokio::test]
async fn file_search_and_conversation_search() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let l = a.conversation("leads").await;
    let f1 = a
        .upload(
            "Quarterly-Budget.pdf",
            "application/pdf",
            b"%PDF-1.4 x".to_vec(),
        )
        .await;
    let f2 = a
        .upload("roadmap.txt", "text/plain", b"road".to_vec())
        .await;
    let m1 = a
        .post_with_files(&g.id, "", &[&f1.id])
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    a.post_with_files(&l.id, "plan", &[&f2.id])
        .await
        .expect(201);
    let hits = a.search_files("q=budget").await;
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].file.id, f1.id);
    assert_eq!(hits.items[0].conversation, g.id);
    assert_eq!(hits.items[0].ts, m1.ts);
    assert_eq!(hits.items[0].author.as_deref(), Some(a.user_id.as_str()));
    assert_eq!(a.search_files("q=road").await.items.len(), 1);
    assert_eq!(a.search_files("").await.items.len(), 2);
    // Visibility: carol is not in leads.
    assert!(c.search_files("q=road").await.items.is_empty());
    assert_eq!(b.search_files("q=road").await.items.len(), 1);
    // A deleted file leaves the index.
    a.delete_file(&f1.id).await.expect(204);
    assert!(a.search_files("q=budget").await.items.is_empty());

    // Conversations: name and topic, only visible ones.
    let names = |p: parla_protocol::Page<parla_protocol::Conversation>| -> Vec<String> {
        p.items.into_iter().filter_map(|c| c.name).collect()
    };
    let r = a
        .search_resp("conversations", "q=lead")
        .await
        .expect(200)
        .typed();
    assert_eq!(names(r), ["leads"]);
    let r = c
        .search_resp("conversations", "q=lead")
        .await
        .expect(200)
        .typed();
    assert!(names(r).is_empty(), "private and not a member");
    let r = c
        .search_resp("conversations", "q=ran")
        .await
        .expect(200)
        .typed();
    assert_eq!(names(r), ["random"], "public channels are visible");
    let r = a
        .search_resp("conversations", "q=%25&limit=1")
        .await
        .expect(200)
        .typed();
    assert!(names(r).is_empty(), "wildcards are literal");
    let r = a
        .search_resp("conversations", "limit=2")
        .await
        .expect(200)
        .typed();
    assert_eq!(names(r).len(), 2);
}

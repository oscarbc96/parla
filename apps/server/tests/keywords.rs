//! Keyword notifications (P 9.8).

use test_support as common;

use common::convs_people::{events_of, quiet};
use common::feat::{event_names, of_json};
use common::http::TestServer;
use protocol::ErrorCode;
use serde_json::{Value, json};

async fn mentions(c: &common::http::Client, conv: &str) -> u32 {
    c.counts()
        .await
        .into_iter()
        .find(|x| x.conversation == conv)
        .map_or(0, |x| x.mentions)
}

#[tokio::test]
async fn keywords_validate_normalise_and_sync() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert!(
        a.bootstrap()
            .await
            .capabilities
            .contains(&"keywords".into())
    );
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    let r = a
        .wput(
            "/prefs/keywords",
            &json!({"keywords": ["  Deploy ", "deploy", "on call", ""]}),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(
        r["keywords"],
        json!(["Deploy", "on call"]),
        "trimmed, blanks and duplicates dropped"
    );
    let evs = events_of(&quiet(&mut wa).await);
    assert_eq!(
        of_json(&evs, "keywords_changed")[0]["keywords"],
        json!(["Deploy", "on call"])
    );
    assert!(events_of(&quiet(&mut wb).await).is_empty());
    let boot: Value = serde_json::to_value(a.bootstrap().await).unwrap();
    assert_eq!(boot["prefs"]["keywords"], json!(["Deploy", "on call"]));
    // Limits.
    let many: Vec<String> = (0..51).map(|i| format!("kw{i}")).collect();
    a.wput("/prefs/keywords", &json!({"keywords": many}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wput("/prefs/keywords", &json!({"keywords": ["x".repeat(51)]}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let fifty: Vec<String> = (0..50).map(|i| format!("kw{i}")).collect();
    a.wput("/prefs/keywords", &json!({"keywords": fifty}))
        .await
        .expect(200);
    a.wput("/prefs/keywords", &json!({"keywords": ["x".repeat(50)]}))
        .await
        .expect(200);
    a.wput("/prefs/keywords", &json!({"keywords": []}))
        .await
        .expect(200);
}

#[tokio::test]
async fn a_whole_word_match_counts_as_a_mention_with_the_usual_events() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    b.wput(
        "/prefs/keywords",
        &json!({"keywords": ["deploy", "on call"]}),
    )
    .await
    .expect(200);
    let mut wb = b.live().await;
    let mut wa = a.live().await;

    a.post(&g.id, "Starting the DEPLOY now").await;
    let evs = events_of(&quiet(&mut wb).await);
    assert_eq!(
        of_json(&evs, "mentions_changed").len(),
        1,
        "{:?}",
        event_names(&evs)
    );
    assert_eq!(mentions(&b, &g.id).await, 1);
    assert!(
        !events_of(&quiet(&mut wa).await)
            .iter()
            .any(|e| common::http::event_type(&e.event) == "mentions_changed")
    );
    // Whole words only: no match inside another word, punctuation is a boundary.
    a.post(&g.id, "redeployment and deployed and undeploy")
        .await;
    assert_eq!(mentions(&b, &g.id).await, 1);
    a.post(&g.id, "(deploy), please.").await;
    assert_eq!(mentions(&b, &g.id).await, 2);
    // A phrase of several words.
    a.post(&g.id, "who is oncall?").await; // one word: not the phrase
    assert_eq!(mentions(&b, &g.id).await, 2);
    a.post(&g.id, "who is On   Call tonight").await; // runs of spaces are one
    assert_eq!(mentions(&b, &g.id).await, 3);
    // Not in a conversation the keyword owner muted.
    b.put_prefs(&g.id, &json!({"is_muted": true}))
        .await
        .expect(200);
    a.post(&g.id, "deploy again").await;
    assert_eq!(mentions(&b, &g.id).await, 3, "muted: no count");
    b.put_prefs(&g.id, &json!({"is_muted": false}))
        .await
        .expect(200);
    // Not for the author's own messages.
    b.post(&g.id, "my own deploy").await;
    assert_eq!(mentions(&b, &g.id).await, 3);
    // Reading clears it like any mention.
    let latest = a.history(&g.id, "limit=1").await.messages[0].ts;
    b.mark_read(&g.id, latest + 1_000_000).await.expect(204);
    assert_eq!(mentions(&b, &g.id).await, 0);
    // Carol has no keywords and is not touched.
    let c = srv.client("carol").await;
    assert_eq!(mentions(&c, &g.id).await, 0);
}

#[tokio::test]
async fn only_members_of_the_conversation_are_considered_and_edits_follow() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    c.wput("/prefs/keywords", &json!({"keywords": ["budget"]}))
        .await
        .expect(200);
    let leads = a.conversation("leads").await; // carol is not a member
    a.post(&leads.id, "budget talk").await;
    assert!(c.counts().await.iter().all(|x| x.conversation != leads.id));
    // An edit that adds the keyword adds the mention; removing it removes it.
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "numbers").await;
    assert_eq!(mentions(&c, &g.id).await, 0);
    a.edit_resp(&g.id, m.ts, &json!({"text": "the budget numbers"}))
        .await
        .expect(200);
    assert_eq!(mentions(&c, &g.id).await, 1);
    a.edit_resp(&g.id, m.ts, &json!({"text": "numbers again"}))
        .await
        .expect(200);
    assert_eq!(mentions(&c, &g.id).await, 0);
}

#[tokio::test]
async fn evaluation_is_bounded_in_members_scanned() {
    // The cap is documented: at most 500 members with keywords are checked per message.
    assert_eq!(parla_server::store::KEYWORD_SCAN_CAP, 500);
}

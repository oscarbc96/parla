//! Search modifiers as structured parameters (protocol 9.3.1).

use test_support as common;

use common::files_search::png;
use common::http::TestServer;
use protocol::ErrorCode;
use serde_json::json;

#[tokio::test]
async fn with_to_dm_reaction_and_mentions_narrow_messages() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let g = a.conversation("general").await;
    let dab = a.direct(&[&b.user_id]).await.expect(200).json();
    let dab = dab["id"].as_str().unwrap().to_owned();
    let dac = a.direct(&[&c.user_id]).await.expect(200).json();
    let dac = dac["id"].as_str().unwrap().to_owned();
    a.post(&dab, "budget to bob").await;
    b.post(&dab, "budget from bob").await;
    a.post(&dac, "budget to carol").await;
    let m = a.post(&g.id, "budget public").await;
    b.react(&g.id, m.ts, ":tada:").await.expect(204);
    a.post_inlines(
        &g.id,
        json!([
            common::http::text_inline("budget "),
            common::http::user_inline(&b.user_id)
        ]),
    )
    .await;
    let mut got = a.hit_texts(&format!("q=budget&with={}", b.user_id)).await;
    got.sort();
    assert_eq!(got, ["budget from bob", "budget to bob"]);
    assert_eq!(
        a.hit_texts(&format!("q=budget&to={}", b.user_id)).await,
        ["budget to bob"]
    );
    assert_eq!(a.hit_texts("q=budget&is=dm").await.len(), 3);
    assert_eq!(
        a.hit_texts("q=budget&has=reaction&reaction=tada").await,
        ["budget public"]
    );
    assert!(a.hit_texts("q=budget&reaction=party").await.is_empty());
    assert_eq!(b.hit_texts("q=budget&mentions=me").await.len(), 1);
    assert_eq!(
        a.hit_texts(&format!("q=budget&mentions={}", b.user_id))
            .await
            .len(),
        1
    );
    a.get(&a.wpath("/search/messages?is=bogus"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn files_filter_by_type() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let img = a.upload("plan.png", "image/png", png(10, 10)).await;
    a.post_with_files(&g.id, "an image", &[&img.id])
        .await
        .expect(201);
    let pdf = a
        .upload("plan.pdf", "application/pdf", b"%PDF-1.4\n%x\n".to_vec())
        .await;
    a.post_with_files(&g.id, "a pdf", &[&pdf.id])
        .await
        .expect(201);
    let all = a
        .get(&a.wpath("/search/files?q=plan"))
        .await
        .expect(200)
        .json();
    assert_eq!(all["items"].as_array().unwrap().len(), 2);
    let imgs = a
        .get(&a.wpath("/search/files?q=plan&type=image"))
        .await
        .expect(200)
        .json();
    assert_eq!(imgs["items"].as_array().unwrap().len(), 1);
    assert_eq!(imgs["items"][0]["file"]["name"], "plan.png");
    a.get(&a.wpath("/search/files?q=plan&type=weird"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

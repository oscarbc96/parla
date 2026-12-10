//! Saved-for-later `due` (P 9.4.1): one job per item fires at the due time,
//! to the owner only, and is cancelled when the item changes.

use test_support as common;

use common::convs_people::{SEC, T0, clock, events_of, quiet};
use common::http::TestServer;
use common::kept::{count, ev_json};
use serde_json::json;

#[tokio::test]
async fn due_fires_once_to_the_owner_and_adds_an_activity_item() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "look at this later").await;
    let (mut wa, mut wb) = (a.live().await, b.live().await);
    b.save_due(&g.id, m.ts, T0 + 600 * SEC).await.expect(200);
    let _ = quiet(&mut wb).await;
    srv.advance(&clk, 599);
    assert_eq!(count(&events_of(&quiet(&mut wb).await), "saved_due"), 0);
    srv.advance(&clk, 2);
    let evs = events_of(&quiet(&mut wb).await);
    let due: Vec<_> = evs
        .iter()
        .filter(|e| ev_json(e)["type"] == "saved_due")
        .collect();
    assert_eq!(due.len(), 1);
    assert_eq!(ev_json(due[0])["conversation"], g.id);
    assert_eq!(ev_json(due[0])["ts"], m.ts);
    assert_eq!(count(&events_of(&quiet(&mut wa).await), "saved_due"), 0);
    let act = b.activity("").await;
    let first = &act["items"][0];
    assert_eq!(first["type"], "reminder");
    assert_eq!(first["message"]["ts"], m.ts);
    // Once only.
    srv.advance(&clk, 3600);
    assert_eq!(count(&events_of(&quiet(&mut wb).await), "saved_due"), 0);
}

#[tokio::test]
async fn completing_moving_or_clearing_the_due_time_cancels_the_notice() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let (m1, m2, m3) = (
        a.post(&g.id, "one").await,
        a.post(&g.id, "two").await,
        a.post(&g.id, "three").await,
    );
    let mut wb = b.live().await;
    for m in [&m1, &m2, &m3] {
        b.save_due(&g.id, m.ts, T0 + 100 * SEC).await.expect(200);
    }
    b.save(&g.id, m1.ts, &json!({ "state": "done" }))
        .await
        .expect(200);
    b.save(&g.id, m2.ts, &json!({ "due": T0 + 500 * SEC }))
        .await
        .expect(200);
    b.unsave(&g.id, m3.ts).await.expect(204);
    let _ = quiet(&mut wb).await;
    srv.advance(&clk, 200);
    assert_eq!(count(&events_of(&quiet(&mut wb).await), "saved_due"), 0);
    srv.advance(&clk, 400);
    let evs = events_of(&quiet(&mut wb).await);
    assert_eq!(count(&evs, "saved_due"), 1);
}

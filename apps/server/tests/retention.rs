//! Retention purge (spec 8.7): per workspace and per conversation
//! `retention_days`, defaults per conversation type and for files. Old messages
//! and their files go; clients are told by one `conversation_updated`, not by an
//! event per message.

use crate::common;

use common::DAY;
use common::auth::*;
use common::convs_people::{
    clock, clock as b34_clock, collect_events, events_of, has, quiet, types,
};
use common::files_search::png;
use common::http::{Client, TestServer};
use common::kept::texts;
use parla_protocol::ErrorCode;
use parla_server::store::sql;
use serde_json::json;
use std::time::Duration;

#[tokio::test]
async fn workspace_retention_purges_old_messages_files_and_side_rows() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let f = a.upload("old.png", "image/png", png(20, 20)).await;
    let old = a
        .post_with_files(&g.id, "old budget", &[&f.id])
        .await
        .expect(201)
        .json();
    let old_ts = old["ts"].as_u64().unwrap();
    a.pin(&g.id, old_ts).await.expect(204);
    b.save(&g.id, old_ts, &json!({})).await.expect(200);
    b.react(&g.id, old_ts, "\u{1F44D}").await.expect(204);
    srv.advance(&clk, 20 * DAY);
    let young = a.post(&g.id, "young budget").await;
    let st = srv.storage();
    sql(&*st).set_workspace_retention(&a.ws, Some(30)).unwrap();
    assert_eq!(a.bootstrap().await.policies.retention_days, Some(30));
    let mut wb = b.live().await;
    srv.advance(&clk, 15 * DAY);
    // The retention job runs in the background: wait for its one
    // `conversation_updated`, then let the socket go quiet for the negative
    // assertions.
    let mut evs = collect_events(&mut wb, |evs| has(evs, "conversation_updated")).await;
    evs.extend(events_of(&quiet(&mut wb).await));
    assert!(
        !has(&evs, "message_deleted"),
        "no per-message events: {:?}",
        types(&evs)
    );
    assert!(!has(&evs, "file_deleted"));
    assert!(has(&evs, "conversation_updated"), "{:?}", types(&evs));
    let t = texts(&b, &g.id).await;
    assert!(
        t.contains(&"young budget".to_owned()) && !t.contains(&"old budget".to_owned()),
        "{t:?}"
    );
    assert_eq!(b.message(&g.id, young.ts).await.text, "young budget");
    b.get(&b.wpath(&format!("/conversations/{}/messages/{old_ts}", g.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Its file, pin, saved item, reactions and search entry are gone with it.
    a.content_resp(&f.id, "", &[])
        .await
        .expect_error(410, ErrorCode::Gone);
    assert!(
        a.pins(&g.id, "").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        b.saved("").await.expect(200).json()["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(a.hit_texts("q=budget").await, ["young budget"]);
    let files_dir = srv.dir.path().join("files");
    let blobs = walk(&files_dir);
    assert_eq!(blobs, 0, "the blob was swept");
    // A purge with nothing to remove is silent.
    let _ = quiet(&mut wb).await;
    srv.advance(&clk, 2 * 3600);
    assert!(quiet(&mut wb).await.is_empty());
}

fn walk(dir: &std::path::Path) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() { walk(&p) } else { 1 }
        })
        .sum()
}

#[tokio::test]
async fn a_conversation_setting_overrides_the_workspace_one() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let short = a.create_channel("short", "channel", &[]).await;
    let long = a.create_channel("long", "channel", &[]).await;
    let plain = a.create_channel("plain", "channel", &[]).await;
    for c in [&short, &long, &plain] {
        a.post(&c.id, "from day zero").await;
    }
    let st = srv.storage();
    let s = sql(&*st);
    s.set_workspace_retention(&a.ws, Some(30)).unwrap();
    s.set_conversation_retention(&short.id, Some(7)).unwrap();
    s.set_conversation_retention(&long.id, Some(365)).unwrap();
    // The override is on the conversation object.
    let sc = a.conversation_by_id(&short.id).await;
    assert_eq!(sc.policies.as_ref().and_then(|p| p.retention_days), Some(7));
    assert!(a.conversation_by_id(&plain.id).await.policies.is_none());
    srv.advance(&clk, 10 * DAY);
    wait_text_gone(&a, &short.id).await;
    assert_eq!(texts(&a, &long.id).await, ["from day zero"]);
    assert_eq!(texts(&a, &plain.id).await, ["from day zero"]);
    srv.advance(&clk, 25 * DAY);
    wait_text_gone(&a, &plain.id).await;
    assert_eq!(
        texts(&a, &long.id).await,
        ["from day zero"],
        "365 days, not 30"
    );
    // Clearing the override inherits again.
    s.set_conversation_retention(&long.id, None).unwrap();
    srv.advance(&clk, 2 * 3600);
    wait_text_gone(&a, &long.id).await;
}

async fn wait_text_gone(c: &common::http::Client, conv: &str) {
    for _ in 0..100 {
        if texts(c, conv).await.is_empty() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    panic!("messages still there");
}

#[tokio::test]
async fn a_thread_root_with_newer_replies_stays_as_a_tombstone() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let a = srv.client("alice").await;
    let g = a.create_channel("threads", "channel", &[]).await;
    let root = a.post(&g.id, "old root").await;
    srv.advance(&clk, 20 * DAY);
    let reply = a.reply(&g.id, root.ts, "young reply").await;
    let st = srv.storage();
    sql(&*st).set_workspace_retention(&a.ws, Some(30)).unwrap();
    srv.advance(&clk, 15 * DAY);
    for _ in 0..100 {
        if a.thread(&g.id, root.ts)
            .await
            .messages
            .iter()
            .any(|m| m.kind.as_str() == "deleted")
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    let t = a.thread(&g.id, root.ts).await;
    assert_eq!(t.messages[0].kind.as_str(), "deleted");
    assert_eq!(t.messages[1].ts, reply.ts);
    assert_eq!(a.message(&g.id, root.ts).await.reply_count, 1);
}

async fn texts_gone(c: &Client, conv: &str) -> bool {
    for _ in 0..100 {
        if common::kept::texts(c, conv).await.is_empty() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    }
    false
}

#[tokio::test]
async fn retention_has_separate_defaults_per_conversation_type_and_for_files() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let public = a.create_channel("ret-public", "channel", &[]).await;
    let private = a
        .create_channel("ret-private", "private", &[&b.user_id])
        .await;
    let kept_public = a.create_channel("ret-override", "channel", &[]).await;
    let keepers = a.create_channel("ret-files", "private", &[]).await;
    let dm = a.dm_with(&b).await;
    let file = a
        .upload("old.png", "image/png", common::files_search::png(20, 20))
        .await;
    for c in [&public.id, &private.id, &kept_public.id, &dm] {
        a.post(c, "from day zero").await;
    }
    a.post_with_files(&keepers.id, "with a file", &[&file.id])
        .await;
    srv.advance(&clk, 20 * DAY);
    // The per-conversation override still wins over the type default (set
    // first: the purge job may run as soon as a period exists).
    parla_server::store::sql(&*srv.storage())
        .set_conversation_retention(&kept_public.id, Some(365))
        .unwrap();
    // Validation: a number of days or null.
    for bad in [json!(0), json!(36_501), json!("x")] {
        a.patch_settings(&json!({ "retention_public_days": bad }))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    srv.client("bob")
        .await
        .patch_settings(&json!({ "retention_public_days": 5 }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let s = a
        .patch_settings(&json!({
            "retention_days": 100,
            "retention_public_days": 15,
            "retention_private_days": 60,
            "retention_direct_days": 10,
            "retention_files_days": 10,
        }))
        .await
        .expect(200)
        .json();
    assert_eq!(s["retention_public_days"], 15);
    assert_eq!(s["retention_files_days"], 10);
    assert_eq!(a.settings().await["retention_direct_days"], 10);
    srv.advance(&clk, 2 * 3600);
    assert!(texts_gone(&a, &public.id).await, "public: 15 days");
    assert!(texts_gone(&a, &dm).await, "direct: 10 days");
    assert_eq!(
        common::kept::texts(&a, &private.id).await,
        ["from day zero"]
    );
    assert_eq!(
        common::kept::texts(&a, &kept_public.id).await,
        ["from day zero"]
    );
    // The file is past its own period, its message is not past the private one.
    a.content_resp(&file.id, "", &[])
        .await
        .expect_error(410, ErrorCode::Gone);
    assert_eq!(common::kept::texts(&a, &keepers.id).await, ["with a file"]);
    // Clearing a type falls back to the workspace value (100 days: nothing yet).
    a.patch_settings(&json!({ "retention_private_days": null }))
        .await
        .expect(200);
    srv.advance(&clk, 2 * 3600);
    assert_eq!(
        common::kept::texts(&a, &private.id).await,
        ["from day zero"]
    );
    srv.advance(&clk, 90 * DAY);
    assert!(
        texts_gone(&a, &private.id).await,
        "workspace fallback: 100 days"
    );
}

async fn file_gone(c: &Client, id: &str) -> bool {
    for _ in 0..100 {
        if c.content_resp(id, "", &[]).await.status == 410 {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    false
}

#[tokio::test]
async fn file_retention_honours_overrides_all_carriers_and_pins() {
    let clk = b34_clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let plain = a.create_channel("plain", "channel", &[]).await;
    let over = a.create_channel("over", "channel", &[]).await;
    let pins = a.create_channel("pins", "channel", &[]).await;
    let later = a.create_channel("later", "channel", &[]).await;
    a.patch_conv(&over.id, &json!({ "retention_days": 365 }))
        .await
        .expect(200);
    let png = || common::files_search::png(20, 20);
    let f_plain = a.upload("plain.png", "image/png", png()).await;
    let f_over = a.upload("over.png", "image/png", png()).await;
    let f_pin = a.upload("pin.png", "image/png", png()).await;
    let f_multi = a.upload("multi.png", "image/png", png()).await;
    a.post_with_files(&plain.id, "p", &[&f_plain.id])
        .await
        .expect(201);
    a.post_with_files(&over.id, "o", &[&f_over.id])
        .await
        .expect(201);
    let pm: parla_protocol::Message = a
        .post_with_files(&pins.id, "pinned", &[&f_pin.id])
        .await
        .expect(201)
        .typed();
    a.pin(&pins.id, pm.ts).await.expect(204);
    a.post_with_files(&plain.id, "m1", &[&f_multi.id])
        .await
        .expect(201);
    srv.advance(&clk, 15 * DAY);
    // The same file carried again, by a message that is only a day old.
    a.post_with_files(&later.id, "m2", &[&f_multi.id])
        .await
        .expect(201);
    srv.advance(&clk, DAY);
    a.patch_settings(&json!({ "retention_files_days": 10 }))
        .await
        .expect(200);
    srv.advance(&clk, 2 * 3600);
    assert!(file_gone(&a, &f_plain.id).await, "the witness expires");
    for (f, why) in [
        (&f_over, "a conversation override wins"),
        (&f_pin, "a pinned message keeps its files"),
        (&f_multi, "a carrier that has not expired keeps the file"),
    ] {
        assert_eq!(a.content_resp(&f.id, "", &[]).await.status, 200, "{why}");
    }
}

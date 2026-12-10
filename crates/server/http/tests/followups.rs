//! Archived conversations, guest visibility,
//! conversation deletion cleaning the index and files, avatar URLs and
//! expired statuses.

use test_support as common;

use common::convs_people::{SEC, T0, clock, collect_events, has};
use common::files_search::png;
use common::http::TestServer;
use protocol::ErrorCode;
use serde_json::json;

fn db(srv: &TestServer) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(
        srv.dir.path().join("org.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap()
}

#[tokio::test]
async fn archived_conversations_refuse_changes_but_still_read_and_search() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("frozen", "channel", &[&b.user_id]).await;
    let mine = a.post(&ch.id, "alice wrote budget").await;
    let bobs = b.post(&ch.id, "bob wrote budget").await;
    b.react(&ch.id, mine.ts, "\u{1F44D}").await.expect(204);
    let f = b.upload("late.png", "image/png", png(8, 8)).await;
    a.patch_conv(&ch.id, &json!({"is_archived": true}))
        .await
        .expect(200);
    // Edit, delete by a non-admin, reactions, pins, posting with files: 409.
    b.edit_resp(&ch.id, bobs.ts, &json!({"text": "edited"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.delete_message(&ch.id, bobs.ts)
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.react(&ch.id, mine.ts, "\u{2764}\u{FE0F}")
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.unreact(&ch.id, mine.ts, "\u{1F44D}")
        .await
        .expect_error(409, ErrorCode::Conflict);
    a.pin(&ch.id, mine.ts)
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.post_with_files(&ch.id, "with file", &[&f.id])
        .await
        .expect_error(409, ErrorCode::Conflict);
    b.post_resp(&ch.id, &json!({"text": "x"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // Reads and search keep working.
    assert!(
        b.history(&ch.id, "")
            .await
            .messages
            .iter()
            .any(|m| m.ts == bobs.ts)
    );
    assert_eq!(
        b.hit_texts("q=budget").await.len(),
        2,
        "{:?}",
        b.hit_texts("q=budget").await
    );
    b.get(&b.wpath(&format!("/conversations/{}/messages/{}", ch.id, bobs.ts)))
        .await
        .expect(200);
    // An admin may still delete (moderation).
    a.delete_message(&ch.id, bobs.ts).await.expect(204);
}

#[tokio::test]
async fn guests_see_only_people_who_share_a_conversation() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let st = srv.storage();
    st.add_workspace_member(&c.ws, &c.user_id, "guest").unwrap();
    let ids = |v: serde_json::Value| -> Vec<String> {
        v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    };
    // Carol leaves the channel everyone shares, so she shares nothing yet.
    {
        let w = rusqlite::Connection::open(srv.dir.path().join("org.db")).unwrap();
        w.execute(
            "DELETE FROM conversation_members WHERE user = ?1",
            [&c.user_id],
        )
        .unwrap();
    }
    // Carol shares nothing yet.
    let own = ids(c.get(&c.wpath("/members")).await.expect(200).json());
    assert_eq!(own, std::slice::from_ref(&c.user_id));
    let q = format!("/members?ids={},{},{}", a.user_id, b.user_id, c.user_id);
    assert_eq!(
        ids(c.get(&c.wpath(&q)).await.expect(200).json()),
        std::slice::from_ref(&c.user_id)
    );
    c.get(&c.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert_eq!(
        c.bootstrap()
            .await
            .members
            .iter()
            .map(|m| m.id.clone())
            .collect::<Vec<_>>(),
        std::slice::from_ref(&c.user_id)
    );
    // Alice adds her to a private channel with Bob: now she sees Alice and Bob, not nobody else.
    let ch = a
        .create_channel("shared", "private", &[&b.user_id, &c.user_id])
        .await;
    let mut seen = ids(c.get(&c.wpath("/members")).await.expect(200).json());
    seen.sort();
    let mut want = vec![a.user_id.clone(), b.user_id.clone(), c.user_id.clone()];
    want.sort();
    assert_eq!(seen, want);
    assert_eq!(c.bootstrap().await.members.len(), 3);
    c.get(&c.wpath(&format!("/members/{}/profile", b.user_id)))
        .await
        .expect(200);
    // Search by name does not reveal people either.
    let by_name = ids(c.get(&c.wpath("/members?query=a")).await.expect(200).json());
    assert!(by_name.iter().all(|i| want.contains(i)));
    // Members see everyone, as before.
    assert_eq!(
        ids(b.get(&b.wpath("/members")).await.expect(200).json()).len(),
        3
    );
    let _ = ch;
}

#[tokio::test]
async fn deleting_a_conversation_clears_the_search_index_and_its_files() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let ch = a.create_channel("doomed", "channel", &[]).await;
    let keep = a.create_channel("kept", "channel", &[]).await;
    let f = a.upload("d.png", "image/png", png(12, 12)).await;
    let shared = a.upload("s.png", "image/png", png(13, 13)).await;
    a.post_with_files(&ch.id, "findme in doomed", &[&f.id, &shared.id])
        .await
        .expect(201);
    a.post_with_files(&keep.id, "findme in kept", &[&shared.id])
        .await
        .expect(201);
    let before = db(&srv)
        .query_row(
            "SELECT COUNT(*) FROM search_docs WHERE conversation = ?1",
            [&ch.id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap();
    // The message; a file's document has no conversation of its own (it is
    // one per file, found through the messages that carry it).
    assert!(before >= 1);
    a.delete(&a.wpath(&format!("/conversations/{}", ch.id)))
        .await
        .expect(204);
    let conn = db(&srv);
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM search_docs WHERE conversation = ?1",
            [&ch.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0, "index rows of the deleted conversation");
    let fts: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM search_fts WHERE rowid NOT IN (SELECT id FROM search_docs)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(fts, 0, "no orphan full-text rows");
    // Its own file is deleted and the blob swept; a file shared elsewhere survives.
    a.content_resp(&f.id, "", &[])
        .await
        .expect_error(410, ErrorCode::Gone);
    a.content_resp(&shared.id, "", &[]).await.expect(200);
    assert_eq!(a.hit_texts("q=findme").await, ["findme in kept"]);
    let mut blobs = 0;
    fn walk(d: &std::path::Path, n: &mut usize) {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    walk(&e.path(), n)
                } else {
                    *n += 1
                }
            }
        }
    }
    walk(&srv.dir.path().join("files"), &mut blobs);
    assert_eq!(blobs, 1, "only the shared blob remains");
}

#[tokio::test]
async fn avatar_urls_point_at_the_file_and_everyone_may_fetch_it() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let f = a.upload("me.png", "image/png", png(200, 200)).await;
    assert!(
        a.get(&a.wpath(&format!("/members?ids={}", a.user_id)))
            .await
            .json()["items"][0]["avatar_url"]
            .is_null()
    );
    a.patch_json("/v1/me/profile", &json!({"avatar_file": f.id}))
        .await
        .expect(200);
    let want = format!(
        "{}/v1/workspaces/{}/files/{}/content?w=64",
        srv.base, a.ws, f.id
    );
    let m = b
        .get(&b.wpath(&format!("/members?ids={}", a.user_id)))
        .await
        .expect(200)
        .json();
    assert_eq!(m["items"][0]["avatar_url"], want);
    assert!(
        b.bootstrap()
            .await
            .members
            .iter()
            .any(|x| x.avatar_url.as_deref() == Some(&want))
    );
    // Bob never saw a message with that file, yet can fetch it, at the thumbnail width too.
    let got = b.content_resp(&f.id, "?w=64", &[]).await;
    got.expect(200);
    b.content_resp(&f.id, "", &[]).await.expect(200);
    // The avatar is not an orphan to be cleaned up.
    let clk_less = db(&srv)
        .query_row("SELECT state FROM files WHERE id = ?1", [&f.id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    assert_eq!(clk_less, "attached");
    a.patch_json("/v1/me/profile", &json!({"avatar_file": null}))
        .await
        .expect(200);
}

#[tokio::test]
async fn an_expired_status_is_not_returned_even_before_the_timer_fires() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    a.put_json(
        "/v1/me/status",
        &json!({"emoji": ":palm_tree:", "text": "away", "expires": T0 + 60 * SEC}),
    )
    .await
    .expect(204);
    let get = |c: common::http::Client, id: String| async move {
        c.get(&c.wpath(&format!("/members?ids={id}")))
            .await
            .expect(200)
            .json()["items"][0]
            .clone()
    };
    assert_eq!(
        get(b.clone(), a.user_id.clone()).await["status"]["text"],
        "away"
    );
    // The socket is open before the clock moves. The status write wakes the
    // timer, and on a loaded machine the timer can run after the advance but
    // before a socket opened later: the expiry is then announced to nobody
    // and the later wake has nothing left to say.
    let mut wb = b.live().await;
    // The clock passes the expiry but nothing wakes the timer.
    clk.advance(61 * SEC);
    let m = get(b.clone(), a.user_id.clone()).await;
    assert!(m["status"].is_null(), "{m}");
    assert!(
        b.bootstrap()
            .await
            .members
            .iter()
            .find(|x| x.id == a.user_id)
            .unwrap()
            .status
            .is_none()
    );
    // The timer then announces it as before, whenever it runs.
    srv.state.wake_timers();
    let evs = collect_events(&mut wb, |evs| has(evs, "member_updated")).await;
    assert!(has(&evs, "member_updated"), "{evs:?}");
}

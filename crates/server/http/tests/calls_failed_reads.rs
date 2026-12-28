//! A database read that fails after a commit (PAR-433): the call, its guests
//! and its key group keep what they had, the sync is tried again, and nobody
//! gains a right from the failure.
//!
//! Each test commits a change and takes a table away in the same step, so the
//! commit succeeds and the reads that follow it fail, on SQLite and
//! PostgreSQL alike.

use test_support as common;

use std::time::Duration;

use common::http::{Client, TestServer};
use futures_util::{SinkExt, StreamExt};
use protocol::{CLOSE_MEDIA_ENDED, ErrorCode};
use serde_json::{Value, json};
use server_http::store::{Committed, Result, Storage, sql};
use tokio_tungstenite::tungstenite::Message as Ws;

use crate::calls_webinars::{
    SUITE, WsStream, audio, b64, code_of, connect, get_call, guest, guest_close, guest_frame,
    id_of, identity, join, joined_e2ee, mls_commit, opts_with, server, set_role, trio, unb64,
    until, webinar,
};
use crate::socket_recheck::rename;

/// Longer than the first tries of a sync that failed.
const A_WHILE: Duration = Duration::from_millis(700);

/// Commits `change` and takes `table` away before the reads that follow it.
async fn commit_and_break<T: Send + 'static>(
    srv: &TestServer,
    table: &'static str,
    change: impl FnOnce(&dyn Storage) -> Result<Committed<T>> + Send + 'static,
) {
    let org = srv.state.resolver.resolve(None, "/").expect("org");
    srv.state
        .commit(&org, move |s| {
            let done = change(s)?;
            sql(s).write(|t| {
                t.conn
                    .execute(&format!("ALTER TABLE {table} RENAME TO {table}_away"), [])?;
                Ok(())
            })?;
            Ok(done)
        })
        .await
        .expect("committed");
}

async fn mend(srv: &TestServer, table: &str) {
    rename(srv, &format!("{table}_away"), table).await;
}

fn org_id(srv: &TestServer) -> String {
    srv.state.resolver.resolve(None, "/").expect("org").org_id
}

/// Whether `to` still hears `from`.
async fn heard(from: &mut WsStream, to: &mut WsStream, word: &'static [u8]) {
    from.send(Ws::Binary(audio(word).into()))
        .await
        .expect("the sender is still in");
    until(to, word).await;
}

/// The code the media socket closes with, within ten seconds.
async fn closes(ws: &mut WsStream) -> Option<u16> {
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(end, ws.next()).await {
            Ok(Some(Ok(Ws::Close(c)))) => return c.map(|c| c.code.into()),
            Ok(Some(Ok(_))) => {}
            Ok(_) | Err(_) => return None,
        }
    }
}

async fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never: {what}");
}

/// Alice and Bob in a meeting, with their media.
async fn meeting(a: &Client, b: &Client) -> (String, WsStream, WsStream) {
    let g = a.conversation("general").await;
    let r = a.call_start(&g.id, &json!({})).await;
    r.expect(201);
    let call = id_of(&r.json());
    let wa = connect(&r.json()).await;
    let wb = connect(&join(b, &call).await).await;
    (call, wa, wb)
}

#[tokio::test]
async fn a_failed_read_of_the_people_ends_no_call() {
    let srv = server().await;
    let (a, b, _) = trio(&srv).await;
    let (call, mut wa, mut wb) = meeting(&a, &b).await;
    let id = call.clone();
    commit_and_break(&srv, "call_participants", move |s| sql(s).touch_call(&id)).await;
    heard(&mut wa, &mut wb, b"during").await;
    tokio::time::sleep(A_WHILE).await;
    heard(&mut wb, &mut wa, b"later").await;
    mend(&srv, "call_participants").await;
    tokio::time::sleep(A_WHILE).await;
    heard(&mut wa, &mut wb, b"after").await;
    assert_eq!(get_call(&a, &call).await["ended"], Value::Null);
    eventually("the last read", || srv.state.calls_read_again() == 0).await;
}

/// The bound: a store that never answers does not leave the media to someone
/// who may have been removed. The others come back.
#[tokio::test]
async fn a_call_nobody_can_speak_for_loses_its_media_at_the_deadline() {
    let srv = server().await;
    srv.state.read_calls_again_for(Duration::from_secs(1));
    let (a, b, _) = trio(&srv).await;
    let (call, mut wa, mut wb) = meeting(&a, &b).await;
    let (id, bob) = (call.clone(), b.user_id.clone());
    commit_and_break(&srv, "call_participants", move |s| {
        sql(s).leave_call_of(&bob, &id)
    })
    .await;
    assert_eq!(closes(&mut wb).await, Some(CLOSE_MEDIA_ENDED));
    assert_eq!(closes(&mut wa).await, Some(CLOSE_MEDIA_ENDED));
    eventually("the end of the tries", || srv.state.calls_read_again() == 0).await;
    mend(&srv, "call_participants").await;
    assert_eq!(get_call(&a, &call).await["ended"], Value::Null);
    let mut wa = connect(&join(&a, &call).await).await;
    let mut wb = connect(&join(&b, &call).await).await;
    heard(&mut wa, &mut wb, b"back").await;
}

#[tokio::test]
async fn a_guest_of_a_call_nobody_can_speak_for_is_let_go_at_the_deadline() {
    let srv = server().await;
    srv.state.read_calls_again_for(Duration::from_secs(1));
    let (a, _, _) = trio(&srv).await;
    let (call, _wa, _, mut gs, _wd) = with_a_guest(&srv, &a).await;
    commit_and_break(&srv, "calls", move |s| {
        let mut c = sql(s).touch_call(&call)?;
        for e in &mut c.events {
            e.kind = "conversation_deleted".into();
        }
        Ok(c)
    })
    .await;
    let closed = tokio::time::timeout(Duration::from_secs(10), guest_close(&mut gs)).await;
    assert!(closed.is_ok(), "the socket stayed open");
}

#[tokio::test]
async fn a_person_removed_during_a_failed_read_loses_the_media_once_it_works() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let (call, mut wa, mut wb) = meeting(&a, &b).await;
    let mut wc = connect(&join(&c, &call).await).await;
    let (id, bob) = (call.clone(), b.user_id.clone());
    commit_and_break(&srv, "call_participants", move |s| {
        sql(s).leave_call_of(&bob, &id)
    })
    .await;
    heard(&mut wa, &mut wc, b"during").await;
    mend(&srv, "call_participants").await;
    assert_eq!(closes(&mut wb).await, Some(CLOSE_MEDIA_ENDED));
    heard(&mut wa, &mut wc, b"after").await;
}

/// Alice's webinar with Dana, a guest, on its stage: `(call, Alice's media,
/// Dana's id, socket and media)`.
async fn with_a_guest(
    srv: &TestServer,
    a: &Client,
) -> (String, WsStream, String, WsStream, WsStream) {
    let host = webinar(a, json!({})).await;
    let call = id_of(&host);
    let wa = connect(&host).await;
    let link = a
        .wpost(&format!("/calls/{call}/guest-links"), &json!({}))
        .await
        .json();
    let (gid, mut gs) = guest(srv, &code_of(&link), "Dana").await;
    let admitted = guest_frame(&mut gs, "admitted").await;
    set_role(a, &call, &format!("guest:{gid}"), "panelist").await;
    let wd = connect(&json!({ "join": admitted })).await;
    (call, wa, gid, gs, wd)
}

#[tokio::test]
async fn a_failed_read_of_the_guests_removes_no_guest() {
    let srv = server().await;
    let (a, _, _) = trio(&srv).await;
    let (call, mut wa, _, mut gs, mut wd) = with_a_guest(&srv, &a).await;
    let id = call.clone();
    commit_and_break(&srv, "call_guests", move |s| sql(s).touch_call(&id)).await;
    heard(&mut wa, &mut wd, b"during").await;
    tokio::time::sleep(A_WHILE).await;
    mend(&srv, "call_guests").await;
    tokio::time::sleep(A_WHILE).await;
    heard(&mut wd, &mut wa, b"after").await;
    // The guest is never shown an empty call.
    while let Ok(Some(Ok(m))) = tokio::time::timeout(Duration::from_millis(300), gs.next()).await {
        let Ws::Text(t) = m else { continue };
        let f: Value = serde_json::from_str(t.as_str()).unwrap();
        if f["type"] == "participants" {
            assert_ne!(f["participants"], json!([]), "{f}");
        }
    }
}

#[tokio::test]
async fn a_guest_removed_during_a_failed_read_loses_the_media_once_it_works() {
    let srv = server().await;
    let (a, _, _) = trio(&srv).await;
    let (call, _wa, gid, _gs, mut wd) = with_a_guest(&srv, &a).await;
    let (ws, actor) = (a.ws.clone(), a.user_id.clone());
    commit_and_break(&srv, "call_guests", move |s| {
        let gone = sql(s).remove_call_guest(&ws, &actor, &call, &gid)?;
        let mut touched = sql(s).touch_call(&call)?;
        touched.events.extend(gone.events);
        Ok(touched)
    })
    .await;
    mend(&srv, "call_guests").await;
    assert_eq!(closes(&mut wd).await, Some(CLOSE_MEDIA_ENDED));
}

/// A deleted conversation asks which calls still live: no answer is not no.
#[tokio::test]
async fn a_failed_read_of_the_live_calls_closes_no_guest_socket() {
    let srv = server().await;
    let (a, _, _) = trio(&srv).await;
    let (call, mut wa, _, mut gs, mut wd) = with_a_guest(&srv, &a).await;
    let id = call.clone();
    commit_and_break(&srv, "calls", move |s| {
        let mut c = sql(s).touch_call(&id)?;
        for e in &mut c.events {
            e.kind = "conversation_deleted".into();
        }
        Ok(c)
    })
    .await;
    tokio::time::sleep(A_WHILE).await;
    mend(&srv, "calls").await;
    heard(&mut wa, &mut wd, b"after").await;
    let ended = tokio::time::timeout(Duration::from_millis(700), guest_close(&mut gs)).await;
    assert!(ended.is_err(), "closed with {ended:?}");
}

/// An encrypted webinar of Alice and Bob on stage with Carol in the audience:
/// `(call, group id)`.
async fn encrypted(a: &Client, b: &Client, c: &Client) -> (String, Vec<u8>) {
    identity(a, 1).await;
    identity(b, 2).await;
    identity(c, 3).await;
    let g = a.conversation("general").await;
    let r = a
        .call_start(
            &g.id,
            &json!({
                "webinar": { "panelists": [b.user_id] },
                "e2ee": { "suite": SUITE, "create": true },
            }),
        )
        .await;
    r.expect(201);
    let call = id_of(&r.json());
    let group = unb64(r.json()["join"]["e2ee"]["group_id"].as_str().unwrap());
    joined_e2ee(b, &call).await;
    joined_e2ee(c, &call).await;
    (call, group)
}

async fn post_commit(who: &Client, call: &str, group: &[u8], epoch: u64) -> common::http::Resp {
    who.wpost(
        &format!("/calls/{call}/e2ee/commits"),
        &json!({ "epoch": epoch, "commit": b64(&mls_commit(group, epoch)) }),
    )
    .await
}

#[tokio::test]
async fn a_failed_read_of_the_stage_lets_no_attendee_commit() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let (call, group) = encrypted(&a, &b, &c).await;
    let id = call.clone();
    commit_and_break(&srv, "call_roles", move |s| sql(s).touch_call(&id)).await;
    assert!(
        srv.state.e2ee.is_attendee(&org_id(&srv), &call, &c.user_id),
        "a presenter by a failed read"
    );
    let r = post_commit(&c, &call, &group, 0).await;
    assert_ne!(r.status, 204, "an attendee's commit was taken");
    mend(&srv, "call_roles").await;
    // The stage goes on with the first request, and Carol stays out.
    post_commit(&a, &call, &group, 0).await.expect(204);
    post_commit(&c, &call, &group, 1)
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

/// Demoted while the stage could not be read: the old stage gives no right.
#[tokio::test]
async fn a_presenter_demoted_during_a_failed_read_does_not_commit() {
    let srv = server().await;
    let (a, b, c) = trio(&srv).await;
    let (call, group) = encrypted(&a, &b, &c).await;
    let lim = server_http::http::webinars::limits(&srv.state);
    let (ws, actor, id, bob) = (
        a.ws.clone(),
        a.user_id.clone(),
        call.clone(),
        b.user_id.clone(),
    );
    commit_and_break(&srv, "call_roles", move |s| {
        sql(s).set_call_role(&ws, &actor, &id, &bob, "attendee", lim)
    })
    .await;
    let r = post_commit(&b, &call, &group, 0).await;
    assert_ne!(r.status, 204, "a demoted presenter's commit was taken");
    mend(&srv, "call_roles").await;
    post_commit(&b, &call, &group, 0)
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn one_short_error_when_the_rights_are_read_cuts_nobody() {
    let srv = server().await;
    let (a, b, _) = trio(&srv).await;
    let (call, mut wa, mut wb) = meeting(&a, &b).await;
    rename(&srv, "call_participants", "call_participants_away").await;
    let (relay, org) = (srv.state.features.relay().unwrap(), org_id(&srv));
    let (room, bob) = (call.clone(), b.user_id.clone());
    let asked = tokio::spawn(async move { relay.settle_rights(&org, &room, &bob).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    mend(&srv, "call_participants").await;
    asked.await.unwrap();
    heard(&mut wa, &mut wb, b"to bob").await;
    heard(&mut wb, &mut wa, b"from bob").await;
}

/// The reads keep failing: the person is cut, and leaves the call after the
/// usual twenty seconds when they do not come back.
#[tokio::test]
async fn a_person_cut_by_a_failed_read_does_not_stay_listed() {
    let clk = common::convs_people::clock();
    let srv = TestServer::start_with_clock(
        clk.clone(),
        opts_with(server_http::media::RelayConfig::default()),
    )
    .await;
    let (a, b, _) = trio(&srv).await;
    let (call, _wa, mut wb) = meeting(&a, &b).await;
    rename(&srv, "call_participants", "call_participants_away").await;
    let (relay, org) = (srv.state.features.relay().unwrap(), org_id(&srv));
    relay.settle_rights(&org, &call, &b.user_id).await;
    assert_eq!(closes(&mut wb).await, Some(CLOSE_MEDIA_ENDED));
    assert_eq!(relay.pending_departures(), 1, "no departure was started");
    mend(&srv, "call_participants").await;
    let v = get_call(&a, &call).await;
    assert_eq!(v["participants"], json!([a.user_id, b.user_id]));
    srv.advance(&clk, 21);
    eventually("the departure", || relay.pending_departures() == 0).await;
    for _ in 0..100 {
        if get_call(&a, &call).await["participants"] == json!([a.user_id]) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("Bob is still listed");
}

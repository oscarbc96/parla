//! Event socket black-box tests (protocol section 10): echo suppression,
//! guests' sockets, per-viewer events, catching up and the marks of a write.

use crate::common;

use common::adm::{pat_client, uid};
use common::auth::*;
use common::convs_people::{SEC, T0, of, types};
use common::db::sql_exec;
use common::http::{Client, Got, Opts, TestServer};
use futures_util::StreamExt;
use parla_protocol::{Ephemeral, Event, ServerFrame};
use parla_server::store::{TrimPolicy, sql};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

const QUIET: Duration = Duration::from_millis(400);

fn posted_ts(e: &parla_protocol::DurableEvent) -> Option<u64> {
    match &e.event {
        Event::MessagePosted { message } => Some(message.ts),
        _ => None,
    }
}

#[tokio::test]
async fn hello_then_live_events_with_seq_and_own_echo() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let head = a.bootstrap().await.seq;
    let mut wa = a.events(Some(head), None).await;
    let mut wb = b.events(Some(head), None).await;
    let (sa, epoch) = wa.hello().await;
    assert_eq!(sa, head);
    assert!(epoch.starts_with("e_"));
    wb.hello().await;
    let m = a
        .post_resp(&g.id, &json!({"text": "live", "client_msg_id": "cm-1"}))
        .await
        .expect(201)
        .typed::<parla_protocol::Message>();
    for w in [&mut wb, &mut wa] {
        let e = w.event().await;
        assert!(e.seq > head);
        match e.event {
            Event::MessagePosted { message } => {
                assert_eq!(message.ts, m.ts);
                assert_eq!(message.client_msg_id.as_deref(), Some("cm-1"));
                assert_eq!(message.text, "live");
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn edit_and_delete_events() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "v1").await;
    let mut wb = b.events(Some(b.bootstrap().await.seq), None).await;
    wb.hello().await;
    let path = a.wpath(&format!("/conversations/{}/messages/{}", g.id, m.ts));
    a.patch_json(&path, &json!({"text": "v2"}))
        .await
        .expect(200);
    match wb.event().await.event {
        Event::MessageUpdated { message } => {
            assert_eq!(message.text, "v2");
            assert!(message.edited.is_some());
        }
        other => panic!("{other:?}"),
    }
    a.delete(&path).await.expect(204);
    match wb.event().await.event {
        Event::MessageDeleted { conversation, ts } => {
            assert_eq!((conversation.as_str(), ts), (g.id.as_str(), m.ts));
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn resume_after_disconnect_gets_exactly_the_missed_events_once() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let mut wb = b.events(Some(b.bootstrap().await.seq), None).await;
    wb.hello().await;
    let first = a.post(&g.id, "one").await;
    let e1 = wb.event().await;
    assert_eq!(posted_ts(&e1), Some(first.ts));
    drop(wb);
    let missed: Vec<u64> = {
        let mut v = vec![];
        for i in 0..3 {
            v.push(a.post(&g.id, &format!("missed {i}")).await.ts);
        }
        v
    };
    let mut wb = b.events(Some(e1.seq), None).await;
    let (head, _) = wb.hello().await;
    let got = wb.drain_events(QUIET).await;
    assert_eq!(got.iter().filter_map(posted_ts).collect::<Vec<_>>(), missed);
    assert!(got.windows(2).all(|w| w[0].seq < w[1].seq));
    assert_eq!(got.last().unwrap().seq, head);
    // and then live again, once
    let live = a.post(&g.id, "live").await;
    assert_eq!(posted_ts(&wb.event().await), Some(live.ts));
    assert!(wb.drain_events(QUIET).await.is_empty());
}

#[tokio::test]
async fn replay_pages_large_gaps() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.replay_page = 7),
        ..Opts::default()
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let after = b.bootstrap().await.seq;
    let mut sent = vec![];
    for i in 0..30 {
        sent.push(a.post(&g.id, &format!("m{i}")).await.ts);
    }
    let mut wb = b.events(Some(after), None).await;
    wb.hello().await;
    let got = wb.drain_events(QUIET).await;
    assert_eq!(got.iter().filter_map(posted_ts).collect::<Vec<_>>(), sent);
}

#[tokio::test]
async fn reset_on_epoch_mismatch_and_trimmed_log() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let boot = b.bootstrap().await;

    let mut w = b.events(Some(boot.seq), Some("e_not_this_one")).await;
    w.hello().await;
    match w.frame().await {
        ServerFrame::Reset { reason } => assert_eq!(reason, "epoch_changed"),
        f => panic!("{f:?}"),
    }
    assert_eq!(w.close_code().await, Some(1000));

    for i in 0..5 {
        a.post(&g.id, &format!("m{i}")).await;
    }
    let st = srv.storage();
    let ws = a.ws.clone();
    tokio::task::spawn_blocking(move || {
        st.trim_events(
            &ws,
            &TrimPolicy {
                max_events: Some(2),
                max_age_us: None,
            },
        )
        .unwrap()
    })
    .await
    .unwrap();
    let mut w = b.events(Some(0), Some(&boot.epoch)).await;
    w.hello().await;
    match w.frame().await {
        ServerFrame::Reset { reason } => assert_eq!(reason, "log_trimmed"),
        f => panic!("{f:?}"),
    }
    // a cursor inside the retained log still resumes
    let head = b.bootstrap().await.seq;
    let mut w = b.events(Some(head), Some(&boot.epoch)).await;
    w.hello().await;
    assert!(w.drain_events(QUIET).await.is_empty());
}

#[tokio::test]
async fn non_member_never_receives_private_events() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let leads = a.conversation("leads").await;
    let head = a.bootstrap().await.seq;
    let mut wc = c.events(Some(head), None).await;
    let mut wb = b.events(Some(head), None).await;
    wc.hello().await;
    wb.hello().await;
    let m = a.post(&leads.id, "secret").await;
    assert_eq!(posted_ts(&wb.event().await), Some(m.ts));
    assert!(wc.drain_events(QUIET).await.is_empty());
    // replay does not leak it either
    let mut wc2 = c.events(Some(head), None).await;
    wc2.hello().await;
    assert!(wc2.drain_events(QUIET).await.is_empty());
}

#[tokio::test]
async fn removed_member_receives_their_own_removal_then_nothing() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let leads = a.conversation("leads").await;
    let head = b.bootstrap().await.seq;
    let mut wb = b.events(Some(head), None).await;
    wb.hello().await;
    a.delete(&a.wpath(&format!(
        "/conversations/{}/members/{}",
        leads.id, b.user_id
    )))
    .await
    .expect(204);
    match wb.event().await.event {
        Event::ConversationRemoved { conversation } => assert_eq!(conversation, leads.id),
        other => panic!("{other:?}"),
    }
    a.post(&leads.id, "bob is gone").await;
    assert!(wb.drain_events(QUIET).await.is_empty());
    // the removal is also replayed to a socket that connects later
    let mut wb2 = b.events(Some(head), None).await;
    wb2.hello().await;
    let got = wb2.drain_events(QUIET).await;
    assert!(
        got.iter()
            .any(|e| matches!(&e.event, Event::ConversationRemoved { .. }))
    );
    assert!(!got.iter().any(|e| posted_ts(e).is_some()));
}

#[tokio::test]
async fn joining_a_channel_delivers_its_later_events() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("later", "channel", &[]).await;
    let head = b.bootstrap().await.seq;
    let mut wb = b.events(Some(head), None).await;
    wb.hello().await;
    a.post(&ch.id, "before join").await;
    assert!(wb.drain_events(QUIET).await.is_empty());
    b.post_json(
        &b.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    let e = wb.event().await;
    assert!(matches!(e.event, Event::ConversationUpdated { .. }));
    // The join leaves a system message in the channel.
    let e = wb.event().await;
    assert!(
        matches!(&e.event, Event::MessagePosted { message } if message.kind.as_str() == "system")
    );
    // The joiner is caught up, so their own marker moves with it.
    let e = wb.event().await;
    assert!(matches!(e.event, Event::ReadMarker { .. }));
    let m = a.post(&ch.id, "after join").await;
    assert_eq!(posted_ts(&wb.event().await), Some(m.ts));
}

/// A socket opened from `after` while posts are being made, past its hello.
async fn connect_racing(b: &Client, after: u64, delay_ms: u64) -> common::http::Events {
    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    let mut w = b.events(Some(after), None).await;
    w.hello().await;
    w
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_event_lost_or_duplicated_when_posts_race_a_connecting_socket() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    for round in 0..20u64 {
        let after = b.bootstrap().await.seq;
        let writer = {
            let a = a.clone();
            let g = g.id.clone();
            tokio::spawn(async move {
                let mut v = vec![];
                let mut tasks = vec![];
                for i in 0..24 {
                    let (a, g) = (a.clone(), g.clone());
                    tasks.push(tokio::spawn(async move {
                        a.post(&g, &format!("r{round}-{i}")).await.ts
                    }));
                }
                for t in tasks {
                    v.push(t.await.unwrap());
                }
                v
            })
        };
        let mut w = connect_racing(&b, after, round % 7).await;
        let sent: BTreeSet<u64> = writer.await.unwrap().into_iter().collect();
        // Read until every post arrived (a short quiet window can end
        // before them on a loaded machine), then a while longer for any
        // duplicate or extra event.
        let mut got = common::convs_people::collect_events(&mut w, |evs| {
            let seen: BTreeSet<u64> = evs.iter().filter_map(posted_ts).collect();
            sent.is_subset(&seen)
        })
        .await;
        got.extend(w.drain_events(Duration::from_millis(500)).await);
        let got_ts: Vec<u64> = got.iter().filter_map(posted_ts).collect();
        let got_set: BTreeSet<u64> = got_ts.iter().copied().collect();
        assert_eq!(
            got_ts.len(),
            got_set.len(),
            "round {round}: duplicate delivery"
        );
        assert_eq!(got_set, sent, "round {round}: lost or extra events");
        assert!(
            got.windows(2).all(|w| w[0].seq < w[1].seq),
            "round {round}: order"
        );
    }
}

#[tokio::test]
async fn slow_consumer_is_closed_with_4008_and_can_resume() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| {
            c.socket_queue = 4;
            c.limits.message_bytes = 2_000_000;
        }),
        ..Opts::default()
    })
    .await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let head = b.bootstrap().await.seq;
    let mut wb = b.events(Some(head), None).await;
    wb.hello().await;
    let text = "y".repeat(1_500_000);
    for _ in 0..24 {
        a.post(&g.id, &text).await;
    }
    // now read: buffered frames, then the close with 4008
    assert_eq!(wb.close_code().await, Some(4008));
    // a fresh socket is fine and gets a replay from its cursor
    let mut w2 = b.events(Some(b.bootstrap().await.seq), None).await;
    w2.hello().await;
    let m = a.post(&g.id, "after").await;
    assert_eq!(posted_ts(&w2.event().await), Some(m.ts));
}

#[tokio::test]
async fn ping_pong_and_unknown_frames_are_ignored() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let mut w = a.events(None, None).await;
    w.hello().await;
    w.send_text(r#"{"type":"ping"}"#).await;
    assert!(matches!(w.frame().await, ServerFrame::Pong));
    w.send_text(r#"{"type":"mystery","x":1}"#).await;
    w.send_text("not json at all").await;
    w.send_text(r#"{"type":"presence_subscribe","users":["u"]}"#)
        .await;
    w.send_text(r#"{"type":"ping"}"#).await;
    assert!(matches!(w.frame().await, ServerFrame::Pong));
}

#[tokio::test]
async fn keepalive_pings_only_after_the_silent_period() {
    let srv = TestServer::start_with(Opts {
        tweak: Box::new(|c| c.limits.keepalive_s = 1),
        ..Opts::default()
    })
    .await;
    let a = srv.client("alice").await;
    let mut w = a.events(None, None).await;
    w.hello().await;
    let t = std::time::Instant::now();
    match w.next(Duration::from_secs(4)).await {
        Got::Ping => assert!(
            t.elapsed() >= Duration::from_millis(900),
            "{:?}",
            t.elapsed()
        ),
        other => panic!("expected a ping, got {other:?}"),
    }
}

#[tokio::test]
async fn typing_reaches_others_not_the_sender() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let g = a.conversation("general").await;
    let mut wa = a.events(None, None).await;
    let mut wb = b.events(None, None).await;
    wa.hello().await;
    wb.hello().await;
    a.post_json(
        &a.wpath(&format!("/conversations/{}/typing", g.id)),
        &json!({}),
    )
    .await
    .expect(204);
    match wb.frame().await {
        ServerFrame::Ephemeral(Ephemeral::Typing {
            conversation,
            user,
            thread_root,
        }) => {
            assert_eq!(
                (conversation, user, thread_root),
                (g.id.clone(), a.user_id.clone(), None)
            );
        }
        f => panic!("{f:?}"),
    }
    assert!(matches!(wa.next(QUIET).await, Got::Timeout));
    // not replayed to a later socket
    let mut w2 = b.events(Some(0), None).await;
    w2.hello().await;
    assert!(
        w2.drain_events(QUIET)
            .await
            .iter()
            .all(|e| !matches!(e.event, Event::Unknown(_)))
    );
    // a non-member cannot type into a private conversation
    let leads = a.conversation("leads").await;
    let c = srv.client("carol").await;
    c.post_json(
        &c.wpath(&format!("/conversations/{}/typing", leads.id)),
        &json!({}),
    )
    .await
    .expect(404);
}

#[tokio::test]
async fn socket_auth_on_upgrade() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    // Without a header the socket opens and waits for the first frame
    // (tests/web_client.rs covers that path).
    assert!(srv.stranger().try_events(None, None).await.is_err());
    let mut other = a.clone();
    other.ws = "w_nope".into();
    assert!(other.try_events(None, None).await.is_err());
}

#[tokio::test]
async fn graceful_shutdown_closes_sockets_with_4010() {
    let mut srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let mut w = a.events(None, None).await;
    w.hello().await;
    srv.stop().await;
    assert_eq!(w.close_code().await, Some(4010));
}

/// A socket opened with a connection id; frames as JSON.
struct Raw(
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
);

async fn raw_socket(srv: &TestServer, c: &Client, conn: Option<&str>) -> Raw {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let q = conn.map(|c| format!("?connection={c}")).unwrap_or_default();
    let url = format!(
        "{}/v1/workspaces/{}/events{q}",
        srv.base.replacen("http", "ws", 1),
        c.ws
    );
    let mut req = url.into_client_request().unwrap();
    req.headers_mut()
        .insert("authorization", "Bearer tok-alice".parse().unwrap());
    let (s, _) = tokio_tungstenite::connect_async(req).await.unwrap();
    let mut r = Raw(s);
    let hello = r.types(Duration::from_millis(400)).await;
    assert_eq!(hello, vec!["hello".to_owned()]);
    r
}

impl Raw {
    async fn types(&mut self, quiet: Duration) -> Vec<String> {
        let mut out = vec![];
        while let Ok(Some(Ok(m))) = tokio::time::timeout(quiet, self.0.next()).await {
            if let tokio_tungstenite::tungstenite::Message::Text(t) = m {
                let v: Value = serde_json::from_str(&t).unwrap();
                out.push(v["type"].as_str().unwrap_or_default().to_owned());
            }
        }
        out
    }
}

#[tokio::test]
async fn draft_changed_skips_the_connection_that_made_the_change() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let mut mine = raw_socket(&srv, &a, Some("tab-1")).await;
    let mut other = raw_socket(&srv, &a, Some("tab-2")).await;
    let mut plain = raw_socket(&srv, &a, None).await;
    let path = a.url(&a.wpath(&format!("/conversations/{}/draft", g.id)));
    let http = reqwest::Client::new();
    // With the header: tab-1 is not told, the others are.
    let r = http
        .put(&path)
        .bearer_auth("tok-alice")
        .header("x-parla-connection", "tab-1")
        .json(&json!({"text": "first"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let q = Duration::from_millis(400);
    assert!(!mine.types(q).await.contains(&"draft_changed".to_owned()));
    assert!(other.types(q).await.contains(&"draft_changed".to_owned()));
    assert!(plain.types(q).await.contains(&"draft_changed".to_owned()));
    // Without it every socket hears about it (the revision tells it apart).
    let r = http
        .put(&path)
        .bearer_auth("tok-alice")
        .json(&json!({"text": "second", "revision": 1}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200, "{:?}", r.text().await);
    assert!(mine.types(q).await.contains(&"draft_changed".to_owned()));
    let _ = (other.types(q).await, plain.types(q).await);
    // Deleting with the header is suppressed too; a junk id is ignored.
    http.delete(path.to_string())
        .bearer_auth("tok-alice")
        .header("x-parla-connection", "tab-2")
        .send()
        .await
        .unwrap();
    assert!(!other.types(q).await.contains(&"draft_changed".to_owned()));
    assert!(mine.types(q).await.contains(&"draft_changed".to_owned()));
    let _ = (a.bootstrap().await, &srv);
}

mod catch_up {
    use std::sync::Arc;

    use crate::common;
    use parla_protocol::CLOSE_SLOW_CONSUMER;
    use parla_server::realtime::{BusMessage, Fanout, WsKey};
    use parla_server::store::Storage;
    use parla_server_ext::BusSink;

    fn head(f: &common::Fx) -> u64 {
        f.s.events_raw(&f.ws, 0, 100_000)
            .unwrap()
            .last()
            .map_or(0, |r| r.seq)
    }

    fn setup(page: usize, cap: usize) -> (common::Fx, Arc<Fanout>, WsKey) {
        let f = common::fx();
        let fan = Fanout::new(10_000);
        fan.set_gap_limits(page, cap);
        let key = WsKey {
            org: "o".into(),
            ws: f.ws.clone(),
        };
        (f, fan, key)
    }

    #[test]
    fn a_gap_is_read_in_pages_and_delivered_in_order() {
        let (f, fan, key) = setup(4, 1_000);
        let ch = f.channel("c", &[&f.bob]);
        let from = head(&f);
        let mut reg = fan.register(key.clone(), f.s.clone(), f.alice.clone(), from);
        for i in 0..25 {
            f.post(&f.bob, &ch.id, &format!("m{i}"));
        }
        fan.deliver(&BusMessage::Wake {
            key: key.clone(),
            seq: head(&f),
        });
        let mut seqs = vec![];
        while let Ok(o) = reg.rx.try_recv() {
            seqs.extend(o.seq);
        }
        assert!(seqs.len() >= 25, "{} frames", seqs.len());
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "in order, once each");
        assert!(reg.close.borrow().is_none());
        // A wake-up for rows nobody can see yet cuts nobody off.
        fan.deliver(&BusMessage::Wake {
            key,
            seq: head(&f) + 1_000,
        });
        assert!(
            reg.close.borrow().is_none(),
            "an empty page closed the socket"
        );
        assert_eq!(fan.socket_count(), 1);
    }

    #[test]
    fn a_gap_past_the_cap_closes_the_sockets_to_resume_from_the_log() {
        let (f, fan, key) = setup(4, 20);
        let ch = f.channel("c", &[&f.bob]);
        let from = head(&f);
        let reg = fan.register(key.clone(), f.s.clone(), f.alice.clone(), from);
        for i in 0..60 {
            f.post(&f.bob, &ch.id, &format!("m{i}"));
        }
        fan.deliver(&BusMessage::Wake { key, seq: head(&f) });
        assert_eq!(*reg.close.borrow(), Some(CLOSE_SLOW_CONSUMER));
        assert_eq!(fan.socket_count(), 0);
    }
}

async fn expiring_guest(srv: &TestServer, a: &Client) -> String {
    let carol = uid(srv, "carol");
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(&carol, &json!({ "guest_expires": T0 + 100 * SEC }))
        .await
        .expect(200);
    carol
}

#[tokio::test]
async fn a_guest_socket_closes_when_the_membership_expires() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    expiring_guest(&srv, &a).await;
    let g = srv.client("carol").await;
    let mut ev = g.live().await;
    srv.advance(&c, 101);
    assert_eq!(ev.close_code().await, Some(4003));
}

#[tokio::test]
async fn an_expired_guest_hears_no_more_events() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    expiring_guest(&srv, &a).await;
    let g = srv.client("carol").await;
    let mut ev = g.live().await;
    // The date passes without the socket being woken.
    c.advance(101 * SEC);
    let general = a.conversation("general").await;
    a.post(&general.id, "secret after expiry").await;
    let seen = ev.settle().await;
    assert!(
        !types(&seen).contains(&"message_posted".to_owned()),
        "{:?}",
        types(&seen)
    );
}

#[tokio::test]
async fn a_guest_hears_member_changes_only_for_people_in_their_scope() {
    if common::pg::sqlite_only("it reads or locks the SQLite file") {
        return;
    }
    let srv = start().await;
    let a = srv.client("alice").await;
    let carol = uid(&srv, "carol");
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    let general = a.conversation("general").await;
    sql_exec(
        &srv,
        &format!(
            "DELETE FROM conversation_members WHERE conversation = '{}' AND user = '{carol}'",
            general.id
        ),
    );
    let (b, g) = (srv.client("bob").await, srv.client("carol").await);
    let mut eg = g.live().await;
    let mut ea = a.live().await;
    b.patch_json("/v1/me/profile", &json!({ "title": "Chef" }))
        .await
        .expect(200);
    assert!(!of(&ea.settle().await, "member_updated").is_empty());
    let seen = eg.settle().await;
    assert!(
        of(&seen, "member_updated").is_empty(),
        "guest saw {:?}",
        types(&seen)
    );
}

#[tokio::test]
async fn an_edit_carries_each_viewers_own_saved_flag() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let general = a.conversation("general").await;
    let m = a.post(&general.id, "first").await;
    b.save(&general.id, m.ts, &json!({})).await.expect(200);
    // Alice's socket registers first, so her frame would be the shared one.
    let mut ea = a.live().await;
    let mut eb = b.live().await;
    a.patch_json(
        &a.wpath(&format!("/conversations/{}/messages/{}", general.id, m.ts)),
        &json!({ "text": "second" }),
    )
    .await
    .expect(200);
    let flag = |evs: Vec<parla_protocol::DurableEvent>| {
        let evs = of(&evs, "message_updated");
        let Some(parla_protocol::Event::MessageUpdated { message }) = evs.first() else {
            panic!("no message_updated");
        };
        message.saved
    };
    assert!(!flag(ea.settle().await));
    assert!(flag(eb.settle().await));
}

#[tokio::test]
async fn the_marks_of_a_write_are_carried_by_its_commit() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let bob = uid(&srv, "bob");
    let st = srv.storage();
    // A queued job is announced by the commit that queued it, and by no other.
    let c = sql(&*st).queue_probe_job("probe:1").unwrap();
    assert!(c.job_armed);
    let (pat, _) = pat_client(
        &srv,
        &b,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let _ = pat;
    // Leaving the last workspace names the person and what was revoked.
    let c = sql(&*st).leave_workspace(&a.ws, &bob).unwrap();
    assert!(!c.job_armed);
    assert_eq!(c.ended_access.len(), 1);
    assert_eq!(c.ended_access[0].0, bob);
    assert!(!c.ended_access[0].1.is_empty());
}

#[tokio::test]
async fn a_forced_close_delivers_the_frames_queued_before_it() {
    // One runtime thread and no await between the two calls: the socket task
    // sees the frame in its queue and the close request together.
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let mut w = a.live().await;
    w.send_text(&json!({"type": "presence_subscribe", "users": [b.user_id]}).to_string())
        .await;
    assert!(matches!(
        w.next(Duration::from_secs(5)).await,
        Got::Frame(ServerFrame::Ephemeral(Ephemeral::Presence { .. }))
    ));
    let org = srv.state.orgs().remove(0).org_id;
    srv.state.fanout.deliver_presence(&org, &b.user_id, false);
    srv.state
        .fanout
        .close_user(&org, &a.user_id, parla_protocol::CLOSE_TOKEN_REVOKED);
    let mut seen = vec![];
    loop {
        match w.next(Duration::from_secs(5)).await {
            Got::Frame(f) => seen.push(f),
            Got::Close(c) => {
                assert_eq!(c, Some(parla_protocol::CLOSE_TOKEN_REVOKED));
                break;
            }
            Got::Ping => {}
            other => panic!("expected a close, got {other:?}"),
        }
    }
    assert!(
        seen.iter().any(|f| matches!(
            f,
            ServerFrame::Ephemeral(Ephemeral::Presence { active: false, .. })
        )),
        "the frame queued before the close was lost: {seen:?}"
    );
}

#[tokio::test]
async fn a_socket_with_a_closed_queue_is_pruned_without_a_cut() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let org = srv.state.orgs().remove(0).org_id;
    let key = parla_server::realtime::WsKey {
        org: org.clone(),
        ws: a.ws.clone(),
    };
    let mut reg = srv
        .state
        .fanout
        .register(key.clone(), srv.storage(), a.user_id.clone(), 0);
    let ev = |active| Ephemeral::Presence {
        user: a.user_id.clone(),
        active,
    };
    srv.state.fanout.send_to(&key, reg.id(), &ev(true));
    // A closed queue (the socket task ended its intake) is a gone socket.
    reg.stop_intake();
    srv.state.fanout.send_to(&key, reg.id(), &ev(false));
    let mut got = vec![];
    while let Ok(o) = reg.rx.try_recv() {
        got.push(o.frame);
    }
    assert_eq!(got.len(), 1, "queued before the close, and only that");
    assert!(got[0].contains("true"), "{got:?}");
    // The hub pruned it as gone: no slow-consumer cut came of it.
    assert_eq!(srv.state.fanout.socket_count(), 0);
    assert_eq!(*reg.close.borrow(), None);
}

#[tokio::test]
async fn a_close_requested_through_the_hub_stops_queueing_at_once() {
    let srv = TestServer::start().await;
    let a = srv.client("alice").await;
    let org = srv.state.orgs().remove(0).org_id;
    let key = parla_server::realtime::WsKey {
        org: org.clone(),
        ws: a.ws.clone(),
    };
    let mut reg = srv
        .state
        .fanout
        .register(key.clone(), srv.storage(), a.user_id.clone(), 0);
    let ev = |active| Ephemeral::Presence {
        user: a.user_id.clone(),
        active,
    };
    srv.state.fanout.send_to(&key, reg.id(), &ev(true));
    srv.state
        .fanout
        .close_user(&org, &a.user_id, parla_protocol::CLOSE_TOKEN_REVOKED);
    // The socket task is parked: nothing calls stop_intake. Later frames,
    // by id and by user, must not be queued.
    srv.state.fanout.send_to(&key, reg.id(), &ev(false));
    srv.state.fanout.deliver_presence(&org, &a.user_id, false);
    let mut got = vec![];
    while let Ok(o) = reg.rx.try_recv() {
        got.push(o.frame);
    }
    assert_eq!(
        got.len(),
        1,
        "only what was queued before the request: {got:?}"
    );
    assert!(got[0].contains("true"), "{got:?}");
}

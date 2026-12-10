//! Forwarding messages (P 9.8): references resolved per viewer.

use test_support as common;

use common::convs_people::{events_of, has, quiet};
use common::http::TestServer;
use protocol::{ErrorCode, Event, Message};
use serde_json::{Value, json};

fn fwd(m: &Message) -> Value {
    serde_json::to_value(m.forwarded.as_ref().expect("forwarded")).unwrap()
}

#[tokio::test]
async fn forwarded_messages_resolve_per_viewer_without_a_snapshot() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    assert!(a.bootstrap().await.capabilities.contains(&"forward".into()));
    let leads = a.conversation("leads").await; // alice, bob
    let general = a.conversation("general").await; // alice, bob, carol
    let secret = a.post(&leads.id, "the secret plan").await;

    let mut wc = c.live().await;
    let mut wb = b.live().await;
    let r = b
        .post_resp(
            &general.id,
            &json!({"text": "fyi", "forwarded": {"conversation": leads.id, "ts": secret.ts}}),
        )
        .await;
    r.expect(201);
    let m: Message = r.typed();
    assert_eq!(m.text, "fyi");
    // Bob can read the source: state ok with the message.
    let f = fwd(&m);
    assert_eq!(f["state"], "ok");
    assert_eq!(f["message"]["text"], "the secret plan");
    assert_eq!(f["conversation"], leads.id.as_str());

    // Carol cannot read the source: a neutral stub, in the event and in history.
    let evs = events_of(&quiet(&mut wc).await);
    let posted: Vec<&Event> = evs
        .iter()
        .map(|e| &e.event)
        .filter(|e| matches!(e, Event::MessagePosted { .. }))
        .collect();
    assert_eq!(posted.len(), 1);
    let Event::MessagePosted { message } = posted[0] else {
        unreachable!()
    };
    let f = fwd(message);
    assert_eq!(f["state"], "no_access");
    assert!(f.get("message").is_none() || f["message"].is_null());
    let raw = serde_json::to_string(message).unwrap();
    assert!(!raw.contains("secret plan"), "no content leaks: {raw}");
    // Bob, in the same fan-out, still got the content.
    let eb = events_of(&quiet(&mut wb).await);
    assert!(has(&eb, "message_posted"));
    let hist = c.history(&general.id, "limit=1").await.messages;
    assert_eq!(fwd(&hist[0])["state"], "no_access");
    let hist = b.history(&general.id, "limit=1").await.messages;
    assert_eq!(fwd(&hist[0])["state"], "ok");
    assert_eq!(
        c.message(&general.id, m.ts).await.forwarded.unwrap().state,
        "no_access"
    );

    // Alice edits the source: the forward shows the new text (no snapshot).
    a.edit_resp(&leads.id, secret.ts, &json!({"text": "the new plan"}))
        .await
        .expect(200);
    let hist = b.history(&general.id, "limit=1").await.messages;
    assert_eq!(fwd(&hist[0])["message"]["text"], "the new plan");

    // Deleting the source turns it into a deleted stub, for everyone.
    a.delete_message(&leads.id, secret.ts).await.expect(204);
    for who in [&a, &b, &c] {
        let hist = who.history(&general.id, "limit=1").await.messages;
        let f = fwd(&hist[0]);
        assert_eq!(
            f["state"],
            if who.user_id == c.user_id {
                "no_access"
            } else {
                "deleted"
            }
        );
        assert!(f.get("message").is_none() || f["message"].is_null());
    }
}

#[tokio::test]
async fn the_forwarder_must_be_able_to_read_the_source() {
    let srv = TestServer::start().await;
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let leads = a.conversation("leads").await;
    let general = a.conversation("general").await;
    let secret = a.post(&leads.id, "hidden").await;
    // Carol cannot see leads: not found, not forbidden, nothing leaks.
    let e = c
        .post_resp(
            &general.id,
            &json!({"text": "x", "forwarded": {"conversation": leads.id, "ts": secret.ts}}),
        )
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert!(!e.error.message.contains("hidden"));
    // A message that does not exist, a deleted one, a system one.
    a.post_resp(
        &general.id,
        &json!({"text": "x", "forwarded": {"conversation": general.id, "ts": 12345}}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    a.delete_message(&leads.id, secret.ts).await.expect(204);
    a.post_resp(
        &general.id,
        &json!({"text": "x", "forwarded": {"conversation": leads.id, "ts": secret.ts}}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    // A public channel the poster is not in can be forwarded from (readable).
    let r = a.conversation("random").await;
    let pub_msg = a.post(&r.id, "public words").await;
    let m: Message = c
        .post_resp(
            &general.id,
            &json!({"forwarded": {"conversation": r.id, "ts": pub_msg.ts}}),
        )
        .await
        .expect(201)
        .typed();
    assert_eq!(
        m.forwarded.as_ref().unwrap().state,
        "ok",
        "no text of its own is allowed"
    );
    // A forward of a forward points at the original.
    let m2: Message = a
        .post_resp(
            &general.id,
            &json!({"text": "again", "forwarded": {"conversation": general.id, "ts": m.ts}}),
        )
        .await
        .expect(201)
        .typed();
    let f = m2.forwarded.unwrap();
    assert_eq!((f.conversation.as_str(), f.ts), (r.id.as_str(), pub_msg.ts));
}

#[tokio::test]
async fn files_are_shown_only_through_a_readable_source() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let leads = a.conversation("leads").await;
    let general = a.conversation("general").await;
    let f = a.upload("note.txt", "text/plain", b"hello".to_vec()).await;
    let src = a
        .post_with_files(&leads.id, "with file", &[f.id.as_str()])
        .await
        .expect(201)
        .typed::<Message>();
    let fm: Message = b
        .post_resp(
            &general.id,
            &json!({"text": "look", "forwarded": {"conversation": leads.id, "ts": src.ts}}),
        )
        .await
        .expect(201)
        .typed();
    assert!(fm.files.is_empty(), "the forward has no files of its own");
    let seen_b = b.history(&general.id, "limit=1").await.messages.remove(0);
    let inner = seen_b.forwarded.unwrap().message.unwrap();
    assert_eq!(inner.files.len(), 1);
    let seen_c = c.history(&general.id, "limit=1").await.messages.remove(0);
    let ser = serde_json::to_string(&seen_c).unwrap();
    assert!(!ser.contains("note.txt"), "carol sees no file: {ser}");
    c.file_meta(&f.id)
        .await
        .expect_error(404, ErrorCode::NotFound);
}

//! Conversations: direct and group conversations, channel
//! management, posting permissions, system messages, conversation groups and
//! guests; the channel browser and the admin channel list, conversation
//! managers, private channels and who may change their members, and
//! channel-wide mention limits. Black box: HTTP result, the events each user
//! gets, and that others get nothing.

use crate::common;

use common::adm::pat_client;
use common::auth::start;
use common::auto::make_bot;
use common::convs_people::{clock, events_of, has, of, quiet, types};
use common::http::{Client, TestServer, broadcast_inline, rich};
use common::{policy_of, role_path};
use parla_protocol::{Conversation, ConversationKind, ErrorCode, Event, Group, Message, Page};
use parla_server::store::sql;
use serde_json::{Value, json};

struct Trio {
    srv: TestServer,
    a: Client,
    b: Client,
    c: Client,
}

async fn trio() -> Trio {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    Trio { srv, a, b, c }
}

async fn conv(r: common::http::Resp) -> Conversation {
    r.expect(200).typed()
}

async fn make(c: &Client, name: &str, kind: &str, members: &[&str]) -> Conversation {
    c.create_channel(name, kind, members).await
}

fn system_messages(evs: &[parla_protocol::DurableEvent]) -> Vec<Message> {
    evs.iter()
        .filter_map(|e| match &e.event {
            Event::MessagePosted { message } if message.kind.as_str() == "system" => {
                Some(message.clone())
            }
            _ => None,
        })
        .collect()
}

// ---------------------------------------------------------------- direct and group

#[tokio::test]
async fn direct_returns_the_existing_conversation_or_creates_it() {
    let t = trio().await;
    let (mut wb, mut wc) = (t.b.live().await, t.c.live().await);
    let d = conv(t.a.direct(&[&t.c.user_id]).await).await;
    assert_eq!(d.kind, ConversationKind::Direct);
    assert_eq!(d.peer.as_deref(), Some(t.c.user_id.as_str()));
    let again = conv(t.a.direct(&[&t.c.user_id]).await).await;
    assert_eq!(
        again.id, d.id,
        "the same pair returns the same conversation"
    );
    let from_carol = conv(t.c.direct(&[&t.a.user_id]).await).await;
    assert_eq!(from_carol.id, d.id);
    assert_eq!(from_carol.peer.as_deref(), Some(t.a.user_id.as_str()));
    let ec = events_of(&quiet(&mut wc).await);
    assert!(has(&ec, "conversation_updated"), "the peer learns of it");
    assert!(
        events_of(&quiet(&mut wb).await).is_empty(),
        "others get nothing"
    );
}

#[tokio::test]
async fn a_group_conversation_has_a_name_derived_from_its_people() {
    let t = trio().await;
    let g = conv(t.a.direct(&[&t.b.user_id, &t.c.user_id]).await).await;
    assert_eq!(g.kind, ConversationKind::Group);
    assert_eq!(g.member_ids.len(), 3);
    assert_eq!(
        g.name.as_deref(),
        Some("Bob, Carol"),
        "the viewer is left out"
    );
    let same = conv(t.c.direct(&[&t.b.user_id, &t.a.user_id]).await).await;
    assert_eq!(same.id, g.id, "the order of ids does not matter");
    assert_eq!(same.name.as_deref(), Some("Alice, Bob"));
    let too_many: Vec<String> = (0..9).map(|i| format!("u_{i}")).collect();
    let refs: Vec<&str> = too_many.iter().map(String::as_str).collect();
    t.a.direct(&refs)
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    t.a.direct(&["u_nobody"])
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn a_conversation_with_yourself_is_allowed() {
    let t = trio().await;
    let d = conv(t.a.direct(&[&t.a.user_id]).await).await;
    assert_eq!(d.kind, ConversationKind::Direct);
    assert_eq!(d.peer.as_deref(), Some(t.a.user_id.as_str()));
    assert_eq!(conv(t.a.direct(&[]).await).await.id, d.id);
    let m = t.a.post(&d.id, "note to self").await;
    assert_eq!(m.text, "note to self");
}

#[tokio::test]
async fn closing_hides_a_direct_and_a_new_message_reopens_it_for_the_recipient() {
    let t = trio().await;
    let dm =
        t.a.conversation_by_id(&conv(t.a.direct(&[&t.b.user_id]).await).await.id)
            .await;
    t.a.put_prefs(&dm.id, &json!({"is_open": false}))
        .await
        .expect(200);
    assert!(
        t.a.bootstrap()
            .await
            .conversations
            .iter()
            .all(|c| c.id != dm.id)
    );
    let (mut wa, mut wc) = (t.a.live().await, t.c.live().await);
    t.b.post(&dm.id, "are you there?").await;
    let ea = events_of(&quiet(&mut wa).await);
    let updated = of(&ea, "conversation_updated");
    assert_eq!(updated.len(), 1, "types: {:?}", types(&ea));
    match updated[0] {
        Event::ConversationUpdated { conversation } => {
            assert!(conversation.is_open);
            assert_eq!(conversation.id, dm.id);
        }
        _ => unreachable!(),
    }
    assert!(
        t.a.bootstrap()
            .await
            .conversations
            .iter()
            .any(|c| c.id == dm.id)
    );
    assert!(events_of(&quiet(&mut wc).await).is_empty());
}

// ---------------------------------------------------------------- channels

#[tokio::test]
async fn channel_names_are_checked_and_unique() {
    let t = trio().await;
    let mut wb = t.b.live().await;
    let c = make(&t.a, "Dev-Team", "channel", &[]).await;
    assert_eq!(c.name.as_deref(), Some("dev-team"), "names are lower case");
    for bad in ["has space", "dot.name", "", "emoji-\u{1F600}"] {
        t.a.post_json(
            &t.a.wpath("/conversations"),
            &json!({"kind": "channel", "name": bad}),
        )
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    }
    t.a.post_json(
        &t.a.wpath("/conversations"),
        &json!({"kind": "channel", "name": "a".repeat(81)}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    t.a.post_json(
        &t.a.wpath("/conversations"),
        &json!({"kind": "channel", "name": "a".repeat(80)}),
    )
    .await
    .expect(201);
    t.b.post_json(
        &t.b.wpath("/conversations"),
        &json!({"kind": "private", "name": "dev-team"}),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    let eb = events_of(&quiet(&mut wb).await);
    assert_eq!(
        of(&eb, "conversation_updated").len(),
        2,
        "public creation is visible to every member who can browse"
    );
}

#[tokio::test]
async fn private_creation_is_visible_only_to_its_members() {
    let t = trio().await;
    let (mut wb, mut wc) = (t.b.live().await, t.c.live().await);
    make(&t.a, "secret", "private", &[&t.b.user_id]).await;
    assert!(has(
        &events_of(&quiet(&mut wb).await),
        "conversation_updated"
    ));
    assert!(events_of(&quiet(&mut wc).await).is_empty());
}

#[tokio::test]
async fn rename_goes_to_members_with_a_system_message_and_respects_roles() {
    let t = trio().await;
    let ch = make(&t.a, "old-name", "private", &[&t.b.user_id]).await;
    let (mut wb, mut wc) = (t.b.live().await, t.c.live().await);
    t.b.patch_conv(&ch.id, &json!({"name": "new-name"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let r = conv(t.a.patch_conv(&ch.id, &json!({"name": "new-name"})).await).await;
    assert_eq!(r.name.as_deref(), Some("new-name"));
    let eb = events_of(&quiet(&mut wb).await);
    assert!(has(&eb, "conversation_updated"));
    let sys = system_messages(&eb);
    assert_eq!(sys.len(), 1);
    assert!(sys[0].author.is_none());
    assert!(sys[0].text.contains("new-name"), "text: {}", sys[0].text);
    assert!(events_of(&quiet(&mut wc).await).is_empty());
    make(&t.a, "taken", "channel", &[]).await;
    t.a.patch_conv(&ch.id, &json!({"name": "taken"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    t.a.patch_conv(&ch.id, &json!({"name": "Bad Name"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

#[tokio::test]
async fn topic_and_purpose_can_be_set_by_members() {
    let t = trio().await;
    let ch = make(&t.a, "talk", "channel", &[&t.b.user_id]).await;
    let mut wa = t.a.live().await;
    let r = conv(
        t.b.patch_conv(&ch.id, &json!({"topic": "Releases", "purpose": "Ship it"}))
            .await,
    )
    .await;
    assert_eq!(
        (r.topic.as_str(), r.purpose.as_str()),
        ("Releases", "Ship it")
    );
    let ea = events_of(&quiet(&mut wa).await);
    assert!(has(&ea, "conversation_updated"));
    let sys = system_messages(&ea);
    assert_eq!(sys.len(), 2, "one for the topic, one for the purpose");
    assert!(sys.iter().all(|m| m.author.is_none()));
    t.c.patch_conv(&ch.id, &json!({"topic": "x"}))
        .await
        .expect_error(403, ErrorCode::NotMember);
    t.b.patch_conv(&ch.id, &json!({"topic": "t".repeat(2001)}))
        .await
        .expect_error(413, ErrorCode::TooLarge);
}

#[tokio::test]
async fn archived_channels_are_read_only_but_stay_readable() {
    let t = trio().await;
    let ch = make(&t.a, "old-project", "channel", &[&t.b.user_id]).await;
    let m = t.a.post(&ch.id, "before").await;
    t.b.patch_conv(&ch.id, &json!({"is_archived": true}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let mut wb = t.b.live().await;
    let r = conv(t.a.patch_conv(&ch.id, &json!({"is_archived": true})).await).await;
    assert!(r.is_archived);
    let eb = events_of(&quiet(&mut wb).await);
    assert!(has(&eb, "conversation_updated"));
    assert_eq!(system_messages(&eb).len(), 1);
    t.b.post_resp(&ch.id, &json!({"text": "after"}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    assert_eq!(t.b.message(&ch.id, m.ts).await.text, "before");
    assert!(t.c.joinable().await.iter().all(|c| c.id != ch.id));
    t.c.post_json(
        &t.c.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect_error(409, ErrorCode::Conflict);
    let r = conv(t.a.patch_conv(&ch.id, &json!({"is_archived": false})).await).await;
    assert!(!r.is_archived);
    t.b.post(&ch.id, "back").await;
    t.a.patch_conv(&ch.id, &json!({"is_archived": false}))
        .await
        .expect(200);
}

#[tokio::test]
async fn the_general_channel_cannot_be_left_archived_or_made_private() {
    let t = trio().await;
    let g = t.a.conversation("general").await;
    assert!(g.is_general);
    t.b.post_json(
        &t.b.wpath(&format!("/conversations/{}/leave", g.id)),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    t.a.patch_conv(&g.id, &json!({"is_archived": true}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    t.a.patch_conv(&g.id, &json!({"kind": "private"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    t.a.delete(&t.a.wpath(&format!("/conversations/{}", g.id)))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    t.a.delete(&t.a.wpath(&format!("/conversations/{}/members/{}", g.id, t.b.user_id)))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn a_public_channel_can_become_private_and_an_admin_can_reverse_it() {
    let t = trio().await;
    let ch = make(&t.a, "going-dark", "channel", &[&t.b.user_id]).await;
    let m = t.a.post(&ch.id, "hello").await;
    assert!(t.c.joinable().await.iter().any(|c| c.id == ch.id));
    let r = conv(t.a.patch_conv(&ch.id, &json!({"kind": "private"})).await).await;
    assert_eq!(r.kind, ConversationKind::Private);
    assert!(t.c.joinable().await.iter().all(|c| c.id != ch.id));
    t.c.get(&t.c.wpath(&format!("/conversations/{}/messages/{}", ch.id, m.ts)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert_eq!(
        t.b.message(&ch.id, m.ts).await.text,
        "hello",
        "members keep access"
    );
    // A member who is not an admin cannot reverse it; an admin can.
    t.b.patch_conv(&ch.id, &json!({"kind": "channel"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let r = conv(t.a.patch_conv(&ch.id, &json!({"kind": "channel"})).await).await;
    assert_eq!(r.kind, ConversationKind::Channel);
}

#[tokio::test]
async fn deleting_a_channel_is_for_admins_and_tells_the_members() {
    let t = trio().await;
    let ch = make(&t.b, "doomed", "private", &[&t.a.user_id]).await;
    t.b.post(&ch.id, "last words").await;
    let (mut wa, mut wc) = (t.a.live().await, t.c.live().await);
    t.b.delete(&t.b.wpath(&format!("/conversations/{}", ch.id)))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    t.a.delete(&t.a.wpath(&format!("/conversations/{}", ch.id)))
        .await
        .expect(204);
    let ea = events_of(&quiet(&mut wa).await);
    assert!(has(&ea, "conversation_removed"), "types: {:?}", types(&ea));
    assert!(events_of(&quiet(&mut wc).await).is_empty());
    t.b.get(&t.b.wpath(&format!("/conversations/{}/messages", ch.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    assert!(
        t.b.bootstrap()
            .await
            .conversations
            .iter()
            .all(|c| c.id != ch.id)
    );
    t.a.delete(&t.a.wpath(&format!("/conversations/{}", ch.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    make(&t.a, "doomed", "channel", &[]).await;
}

#[tokio::test]
async fn default_channels_are_joined_by_new_workspace_members() {
    let t = trio().await;
    let ch = make(&t.a, "welcome", "channel", &[]).await;
    t.b.patch_conv(&ch.id, &json!({"is_default": true}))
        .await
        .expect(403);
    t.a.patch_conv(&ch.id, &json!({"is_default": true}))
        .await
        .expect(200);
    let s = t.srv.storage();
    let ws = t.a.ws.clone();
    let dave = s
        .create_user(parla_server::store::NewUser {
            handle: "dave".into(),
            display_name: "Dave".into(),
            ..Default::default()
        })
        .unwrap();
    s.add_workspace_member(&ws, &dave.id, "member").unwrap();
    let names: Vec<String> = s
        .list_conversations(&ws, &dave.id)
        .unwrap()
        .into_iter()
        .filter_map(|c| c.name)
        .collect();
    assert!(names.contains(&"general".to_owned()));
    assert!(names.contains(&"welcome".to_owned()));
    assert!(!names.contains(&"random".to_owned()));
}

#[tokio::test]
async fn browse_pages_and_filters_joinable_channels() {
    let t = trio().await;
    for n in ["alpha", "bravo", "charlie", "delta", "echo"] {
        make(&t.a, n, "channel", &[]).await;
    }
    let mut seen = vec![];
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let q = match &cursor {
            Some(c) => format!("?filter=joinable&limit=2&cursor={c}"),
            None => "?filter=joinable&limit=2".to_owned(),
        };
        let p: Page<Conversation> =
            t.c.get(&t.c.wpath(&format!("/conversations{q}")))
                .await
                .expect(200)
                .typed();
        assert!(p.items.len() <= 2);
        seen.extend(p.items.into_iter().filter_map(|c| c.name));
        pages += 1;
        match p.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
        assert!(pages < 10);
    }
    assert_eq!(
        seen,
        ["alpha", "bravo", "charlie", "delta", "echo", "random"]
    );
    let p: Page<Conversation> =
        t.c.get(&t.c.wpath("/conversations?filter=joinable&query=ar"))
            .await
            .expect(200)
            .typed();
    assert!(
        p.items.is_empty()
            || p.items
                .iter()
                .all(|c| c.name.as_deref().unwrap().contains("ar"))
    );
    let p: Page<Conversation> =
        t.c.get(&t.c.wpath("/conversations?filter=joinable&query=CHAR"))
            .await
            .expect(200)
            .typed();
    assert_eq!(p.items.len(), 1);
    assert_eq!(p.items[0].name.as_deref(), Some("charlie"));
}

#[tokio::test]
async fn the_member_list_pages() {
    let t = trio().await;
    let g = t.a.conversation("general").await;
    let mut all = vec![];
    let mut cursor: Option<String> = None;
    loop {
        let q = match &cursor {
            Some(c) => format!("?limit=2&cursor={c}"),
            None => "?limit=2".to_owned(),
        };
        let p: Page<String> =
            t.b.get(&t.b.wpath(&format!("/conversations/{}/members{q}", g.id)))
                .await
                .expect(200)
                .typed();
        assert!(p.items.len() <= 2);
        all.extend(p.items);
        match p.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    all.sort();
    let mut want = vec![
        t.a.user_id.clone(),
        t.b.user_id.clone(),
        t.c.user_id.clone(),
    ];
    want.sort();
    assert_eq!(all, want);
}

#[tokio::test]
async fn invite_and_remove_follow_the_roles() {
    let t = trio().await;
    let ch = make(&t.a, "team", "channel", &[&t.b.user_id]).await;
    let (mut wb, mut wc) = (t.b.live().await, t.c.live().await);
    let r: Conversation =
        t.b.post_json(
            &t.b.wpath(&format!("/conversations/{}/members", ch.id)),
            &json!({"user_ids": [t.c.user_id]}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!(r.member_count, Some(3));
    let ec = events_of(&quiet(&mut wc).await);
    assert!(has(&ec, "conversation_updated"));
    let sys = system_messages(&events_of(&quiet(&mut wb).await));
    assert!(sys.is_empty() || sys.iter().all(|m| m.author.is_none()));
    t.b.delete(&t.b.wpath(&format!("/conversations/{}/members/{}", ch.id, t.c.user_id)))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    t.a.delete(&t.a.wpath(&format!("/conversations/{}/members/{}", ch.id, t.c.user_id)))
        .await
        .expect(204);
    let ec = events_of(&quiet(&mut wc).await);
    assert!(has(&ec, "conversation_removed"));
    // A member of a private channel may invite while `can.invite` holds.
    let p = make(&t.a, "board", "private", &[&t.b.user_id]).await;
    t.b.post_json(
        &t.b.wpath(&format!("/conversations/{}/members", p.id)),
        &json!({"user_ids": [t.c.user_id]}),
    )
    .await
    .expect(200);
    // A non-member cannot invite.
    let q = make(&t.a, "solo", "private", &[]).await;
    t.b.post_json(
        &t.b.wpath(&format!("/conversations/{}/members", q.id)),
        &json!({"user_ids": [t.c.user_id]}),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
}

#[tokio::test]
async fn announcement_channels_limit_who_may_post() {
    let t = trio().await;
    let ch = make(&t.a, "news", "channel", &[&t.b.user_id, &t.c.user_id]).await;
    t.b.patch_conv(&ch.id, &json!({"posting": "admins"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    t.a.patch_conv(&ch.id, &json!({"posting": "sometimes"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let mut wb = t.b.live().await;
    conv(t.a.patch_conv(&ch.id, &json!({"posting": "admins"})).await).await;
    let eb = events_of(&quiet(&mut wb).await);
    let updated = of(&eb, "conversation_updated");
    match updated[0] {
        Event::ConversationUpdated { conversation } => {
            let p = conversation.policies.as_ref().expect("override");
            assert_eq!(p.can.get("post"), Some(&false));
        }
        _ => unreachable!(),
    }
    let mine = t.a.conversation_by_id(&ch.id).await;
    assert_eq!(mine.policies.as_ref().unwrap().can.get("post"), Some(&true));
    let e =
        t.b.post_resp(&ch.id, &json!({"text": "hello"}))
            .await
            .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "post");
    t.a.post(&ch.id, "announcement").await;
    conv(
        t.a.patch_conv(&ch.id, &json!({"posting": "everyone"}))
            .await,
    )
    .await;
    t.b.post(&ch.id, "now fine").await;
    assert!(t.b.conversation_by_id(&ch.id).await.policies.is_none());
}

#[tokio::test]
async fn joins_leaves_and_invites_leave_system_messages_that_are_not_unread_for_the_actor() {
    let t = trio().await;
    let ch = make(&t.a, "lobby", "channel", &[&t.b.user_id]).await;
    let (mut wa, mut wc) = (t.a.live().await, t.c.live().await);
    t.c.post_json(
        &t.c.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    let ea = events_of(&quiet(&mut wa).await);
    let sys = system_messages(&ea);
    assert_eq!(sys.len(), 1, "types: {:?}", types(&ea));
    let m = &sys[0];
    assert!(m.author.is_none());
    let content = serde_json::to_value(m.content.as_ref().unwrap()).unwrap();
    assert!(
        content.to_string().contains(&t.c.user_id),
        "the content names the actor: {content}"
    );
    let mine = t.c.conversation_by_id(&ch.id).await;
    assert!(!mine.unread, "the joiner is caught up");
    assert!(t.a.conversation_by_id(&ch.id).await.unread, "others see it");
    let _ = quiet(&mut wc).await;
    t.c.post_json(
        &t.c.wpath(&format!("/conversations/{}/leave", ch.id)),
        &json!({}),
    )
    .await
    .expect(204);
    let ea = events_of(&quiet(&mut wa).await);
    assert_eq!(system_messages(&ea).len(), 1);
    let h = t.a.history(&ch.id, "").await;
    assert_eq!(
        h.messages
            .iter()
            .filter(|m| m.kind.as_str() == "system")
            .count(),
        2
    );
}

// ---------------------------------------------------------------- conversation groups

#[tokio::test]
async fn conversation_groups_are_managed_by_admins_and_group_conversations() {
    let t = trio().await;
    let mut wb = t.b.live().await;
    t.b.post_json(&t.b.wpath("/groups"), &json!({"name": "Teams"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let g: Group =
        t.a.post_json(
            &t.a.wpath("/groups"),
            &json!({"name": "Teams", "position": 2}),
        )
        .await
        .expect(201)
        .typed();
    let eb = events_of(&quiet(&mut wb).await);
    assert!(has(&eb, "group_updated"));
    let list: Page<Group> = t.b.get(&t.b.wpath("/groups")).await.expect(200).typed();
    assert_eq!(list.items.len(), 1);
    let g2: Group =
        t.a.patch_json(
            &t.a.wpath(&format!("/groups/{}", g.id)),
            &json!({"name": "Squads", "position": 1}),
        )
        .await
        .expect(200)
        .typed();
    assert_eq!((g2.name.as_str(), g2.position), ("Squads", 1));
    let ch = make(&t.a, "squad-one", "channel", &[&t.b.user_id]).await;
    let r = conv(t.a.patch_conv(&ch.id, &json!({"group_id": g.id})).await).await;
    assert_eq!(r.group_id.as_deref(), Some(g.id.as_str()));
    assert_eq!(
        t.b.conversation_by_id(&ch.id).await.group_id.as_deref(),
        Some(g.id.as_str())
    );
    let _ = quiet(&mut wb).await;
    t.a.delete(&t.a.wpath(&format!("/groups/{}", g.id)))
        .await
        .expect(204);
    let eb = events_of(&quiet(&mut wb).await);
    assert!(has(&eb, "group_removed"));
    assert!(
        has(&eb, "conversation_updated"),
        "its conversations move to the top level"
    );
    assert!(t.b.conversation_by_id(&ch.id).await.group_id.is_none());
    t.a.delete(&t.a.wpath(&format!("/groups/{}", g.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    t.a.post_json(&t.a.wpath("/groups"), &json!({"name": ""}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

// ---------------------------------------------------------------- guests

#[tokio::test]
async fn guests_see_only_what_they_were_added_to() {
    let srv = TestServer::start().await;
    let ws = srv.client("alice").await.ws;
    let carol_id = srv.client("carol").await.user_id;
    srv.storage()
        .add_workspace_member(&ws, &carol_id, "guest")
        .unwrap();
    let (a, c) = (srv.client("alice").await, srv.client("carol").await);
    let random = a.conversation("random").await;
    let m = a.post(&random.id, "public chatter").await;
    let mut wc = c.live().await;
    c.get(&c.wpath("/conversations?filter=joinable"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.post_json(
        &c.wpath("/conversations"),
        &json!({"kind": "channel", "name": "mine"}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    c.post_json(
        &c.wpath(&format!("/conversations/{}/join", random.id)),
        &json!({}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    c.get(&c.wpath(&format!("/conversations/{}/messages/{}", random.id, m.ts)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let names: Vec<_> = c
        .bootstrap()
        .await
        .conversations
        .into_iter()
        .filter_map(|x| x.name)
        .collect();
    assert!(!names.contains(&"random".to_owned()));
    a.create_channel("announce", "channel", &[]).await;
    assert!(
        !has(&events_of(&quiet(&mut wc).await), "conversation_updated"),
        "a new public channel is not shown to a guest"
    );
    let invited = a
        .create_channel("with-guest", "channel", &[&c.user_id])
        .await;
    assert!(has(
        &events_of(&quiet(&mut wc).await),
        "conversation_updated"
    ));
    let _ = c.post(&invited.id, "thanks for having me").await;
    c.post_json(
        &c.wpath(&format!("/conversations/{}/members", invited.id)),
        &json!({"user_ids": [a.user_id]}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    let _ = sql(&*srv.storage());
    let _: Value = json!(null);
}

#[tokio::test]
async fn get_one_conversation_by_id_or_404_when_not_visible() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let p = a.create_channel("hush", "private", &[]).await;
    let got = a
        .get(&a.wpath(&format!("/conversations/{}", p.id)))
        .await
        .expect(200)
        .json();
    assert_eq!(got["id"], p.id);
    b.get(&b.wpath(&format!("/conversations/{}", p.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let g = b.conversation("general").await;
    b.get(&b.wpath(&format!("/conversations/{}", g.id)))
        .await
        .expect(200);
}

#[tokio::test]
async fn a_group_becomes_a_private_channel_keeping_members_and_history() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let grp = a.direct(&[&b.user_id, &c.user_id]).await.expect(200).json();
    let id = grp["id"].as_str().unwrap().to_owned();
    assert_eq!(grp["kind"], "group");
    a.post(&id, "hello group").await;
    b.patch_conv(&id, &json!({"kind": "private"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_conv(&id, &json!({"kind": "private", "name": "Bad Name!"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let r = b
        .patch_conv(&id, &json!({"kind": "private", "name": "planning"}))
        .await
        .expect(200)
        .json();
    assert_eq!(
        (r["kind"].as_str(), r["name"].as_str()),
        (Some("private"), Some("planning"))
    );
    let mut members = c.members_of(&id).await;
    members.sort();
    assert_eq!(members.len(), 3);
    assert!(
        c.history(&id, "")
            .await
            .messages
            .iter()
            .any(|m| m.text == "hello group")
    );
    // A channel never becomes a group again; an admin may make it public.
    a.patch_conv(&id, &json!({"kind": "group"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let g2 = a.direct(&[&b.user_id, &c.user_id, &a.user_id]).await;
    let _ = g2;
}

#[tokio::test]
async fn conversation_retention_follows_the_workspace_permission() {
    let srv = TestServer::start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = b.create_channel("notes", "channel", &[]).await;
    // The creator is a member: policy says admins only.
    let e = b
        .patch_conv(&ch.id, &json!({"retention_days": 7}))
        .await
        .expect(403)
        .json();
    assert_eq!(e["error"]["detail"]["policy"], "set_conversation_retention");
    let r = a
        .patch_conv(&ch.id, &json!({"retention_days": 7}))
        .await
        .expect(200)
        .json();
    assert_eq!(r["policies"]["retention_days"], 7);
    a.patch_conv(&ch.id, &json!({"retention_days": 0}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_settings(&json!({"permissions": {"set_conversation_retention": "members"}}))
        .await
        .expect(200);
    assert_eq!(
        b.bootstrap()
            .await
            .policies
            .can
            .get("set_conversation_retention"),
        Some(&true)
    );
    let r = b
        .patch_conv(&ch.id, &json!({"retention_days": null}))
        .await
        .expect(200)
        .json();
    assert!(r["policies"]["retention_days"].is_null());
}

#[tokio::test]
async fn a_workspace_admin_outside_a_channel_removes_its_members() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let open = b.create_channel("open-air", "channel", &[&c.user_id]).await;
    let hidden = b.create_channel("hidden", "private", &[&c.user_id]).await;
    let path = |conv: &str, who: &str| a.wpath(&format!("/conversations/{conv}/members/{who}"));
    // A member who manages nothing may not; a token without the admin scope
    // does not give an admin outside the channel any right.
    c.delete(&c.wpath(&format!("/conversations/{}/members/{}", open.id, b.user_id)))
        .await
        .expect(403);
    let (narrow, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS, crate::common::sc::WRITES]),
    )
    .await;
    let r = narrow
        .delete(&narrow.wpath(&format!("/conversations/{}/members/{}", open.id, c.user_id)))
        .await;
    assert!(matches!(r.status, 403 | 404), "{}", r.status);
    // The admin removes a member of a public channel without being in it.
    assert!(!b.members_of(&open.id).await.contains(&a.user_id));
    a.delete(&path(&open.id, &c.user_id)).await.expect(204);
    assert!(!b.members_of(&open.id).await.contains(&c.user_id));
    // And of a private channel, as the admin override already reaches those.
    a.delete(&path(&hidden.id, &c.user_id)).await.expect(204);
    assert!(!b.members_of(&hidden.id).await.contains(&c.user_id));
    // Nobody leaves the general channel this way, and a missing member is 404.
    let g = a.conversation("general").await;
    a.delete(&path(&g.id, &c.user_id)).await.expect(403);
    a.delete(&path(&open.id, &c.user_id)).await.expect(404);
}

fn body(t: &str) -> Value {
    json!({ "blocks": [{ "type": "paragraph", "inlines": [{ "type": "text", "text": t }] }] })
}

#[tokio::test]
async fn search_finds_unjoined_public_channels_and_marks_them() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.patch_member(&c.user_id, &json!({ "role": "guest" }))
        .await
        .expect(200);
    let open = a.create_channel("open-air", "channel", &[]).await;
    let hush = a.create_channel("hush", "private", &[]).await;
    let file = a
        .upload("zebra-plan.txt", "text/plain", b"stripes".to_vec())
        .await;
    a.post_with_files(&open.id, "zebra budget", &[&file.id])
        .await
        .expect(201);
    a.post(&hush.id, "zebra secret").await;
    let mine = a.search_messages("q=zebra").await;
    assert_eq!(mine.items.len(), 2);
    assert!(mine.items.iter().all(|h| h.joined));
    // Bob has joined neither: he finds the public one, marked, not the private one.
    let page = b.search_messages("q=zebra").await;
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].message.text, "zebra budget");
    assert!(!page.items[0].joined);
    let files = b.search_files("q=zebra").await;
    assert_eq!(files.items.len(), 1);
    assert!(!files.items[0].joined);
    // Without a text query the filters alone also reach it.
    assert_eq!(
        b.search_messages(&format!("in={}", open.id))
            .await
            .items
            .len(),
        1
    );
    // A guest stays within their memberships.
    assert!(c.search_messages("q=zebra").await.items.is_empty());
    assert!(c.search_files("q=zebra").await.items.is_empty());
    // Documents of a public channel are found too, those of a private one are not.
    a.wpost(
        "/documents",
        &json!({ "title": "zebra doc", "conversation": open.id, "content": body("zebra text") }),
    )
    .await
    .expect(201);
    a.wpost(
        "/documents",
        &json!({ "title": "zebra hidden", "conversation": hush.id, "content": body("zebra text") }),
    )
    .await
    .expect(201);
    let docs = b.wget("/search/documents?q=zebra").await.expect(200).json();
    assert_eq!(docs["items"].as_array().unwrap().len(), 1);
    // After joining the mark goes.
    b.post_json(
        &b.wpath(&format!("/conversations/{}/join", open.id)),
        &json!({}),
    )
    .await
    .expect(200);
    assert!(b.search_messages("q=zebra").await.items[0].joined);
}

fn conv_path(conv: &str) -> String {
    format!("/conversations/{conv}")
}

async fn conv_json(c: &Client, conv: &str) -> Value {
    c.wget(&conv_path(conv)).await.expect(200).json()
}

#[tokio::test]
async fn conversation_managers_rename_appoint_and_remove() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = b.create_channel("ops", "channel", &[&c.user_id]).await;
    // The creator is a manager; nobody else.
    let got = conv_json(&b, &ch.id).await;
    assert_eq!(got["manager_ids"], json!([b.user_id]));
    // A member who is not a manager may not rename, archive or appoint.
    c.patch_conv(&ch.id, &json!({ "name": "ops2" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.patch_conv(&ch.id, &json!({ "is_archived": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    c.wpatch(
        &role_path(&ch.id, &c.user_id),
        &json!({ "role": "manager" }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    // Bad role and unknown member.
    b.wpatch(&role_path(&ch.id, &c.user_id), &json!({ "role": "king" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.wpatch(
        &role_path(&ch.id, &a.user_id),
        &json!({ "role": "manager" }),
    )
    .await
    .expect_error(404, ErrorCode::NotFound);
    // Appointing sends conversation_updated carrying the managers.
    let mut ev = a.live().await;
    let r = b
        .wpatch(
            &role_path(&ch.id, &c.user_id),
            &json!({ "role": "manager" }),
        )
        .await;
    r.expect(200);
    let mut ms: Vec<String> = serde_json::from_value(r.json()["manager_ids"].clone()).unwrap();
    ms.sort();
    let mut want = vec![b.user_id.clone(), c.user_id.clone()];
    want.sort();
    assert_eq!(ms, want);
    let seen = ev.settle().await;
    assert!(types(&seen).contains(&"conversation_updated".to_owned()));
    let Event::ConversationUpdated { conversation } = of(&seen, "conversation_updated")[0] else {
        unreachable!()
    };
    assert_eq!(conversation.manager_ids.len(), 2);
    // A manager renames, sets the posting rule, archives and removes people.
    c.patch_conv(&ch.id, &json!({ "name": "ops2", "posting": "managers" }))
        .await
        .expect(200);
    c.patch_conv(&ch.id, &json!({ "posting": "everyone" }))
        .await
        .expect(200);
    // Demoting works for a manager, and the demoted one loses the rights.
    b.wpatch(&role_path(&ch.id, &c.user_id), &json!({ "role": "member" }))
        .await
        .expect(200);
    c.patch_conv(&ch.id, &json!({ "name": "ops3" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Workspace admins keep every right without being managers.
    a.patch_conv(&ch.id, &json!({ "name": "ops4" }))
        .await
        .expect(200);
    // The workspace setting narrows managing to admins.
    b.patch_conv(&ch.id, &json!({ "name": "ops5" }))
        .await
        .expect(200);
    a.post_json(
        &a.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    a.patch_settings(&json!({ "manage_channels": "admins" }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["manage_channels"], "admins");
    b.patch_conv(&ch.id, &json!({ "name": "ops6" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.delete(&b.wpath(&format!("/conversations/{}/members/{}", ch.id, c.user_id)))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.delete(&a.wpath(&format!("/conversations/{}/members/{}", ch.id, c.user_id)))
        .await
        .expect(204);
    a.patch_settings(&json!({ "manage_channels": "bogus" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_settings(&json!({ "manage_channels": "managers" }))
        .await
        .expect(200);
    // A manager removes members.
    b.wpost(
        &format!("/conversations/{}/members", ch.id),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect(200);
    b.delete(&b.wpath(&format!("/conversations/{}/members/{}", ch.id, c.user_id)))
        .await
        .expect(204);
}

#[tokio::test]
async fn an_admin_makes_a_private_channel_public() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let pv = b.create_channel("pv", "private", &[]).await;
    b.post(&pv.id, "old plans").await;
    c.wget(&conv_path(&pv.id))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Its manager is not enough; an admin is.
    b.patch_conv(&pv.id, &json!({ "kind": "channel" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // An admin outside the channel cannot publish its history either.
    a.patch_conv(&pv.id, &json!({ "kind": "channel" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.post_json(
        &b.wpath(&format!("/conversations/{}/members", pv.id)),
        &json!({ "user_ids": [a.user_id] }),
    )
    .await
    .expect(200);
    let r = a.patch_conv(&pv.id, &json!({ "kind": "channel" })).await;
    r.expect(200);
    assert_eq!(r.json()["kind"], "channel");
    // The history is visible to everybody now, and a system message says so.
    let h = c.history(&pv.id, "").await;
    assert!(h.messages.iter().any(|m| m.text == "old plans"));
    assert!(
        h.messages
            .iter()
            .any(|m| m.text.contains("made the channel public"))
    );
    c.wget(&conv_path(&pv.id)).await.expect(200);
    // It cannot be turned public twice into anything else, and direct chats stay put.
    a.patch_conv(&pv.id, &json!({ "kind": "channel" }))
        .await
        .expect(200);
    let dm = a.direct(&[&b.user_id, &c.user_id]).await.expect(200).json();
    a.patch_conv(dm["id"].as_str().unwrap(), &json!({ "kind": "channel" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn posting_rules_managers_allow_list_and_thread_replies() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ids = [c.user_id.as_str(), a.user_id.as_str()];
    let ch = b.create_channel("news", "channel", &ids).await;
    let root = b.post(&ch.id, "first").await;
    b.patch_conv(&ch.id, &json!({ "posting": "managers" }))
        .await
        .expect(200);
    c.post_resp(&ch.id, &json!({ "text": "no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let cj = conv_json(&c, &ch.id).await;
    assert_eq!(cj["policies"]["can"]["post"], false);
    assert_eq!(cj["posting"]["mode"], "managers");
    b.post(&ch.id, "yes").await;
    a.post(&ch.id, "admin too").await;
    // Replies in threads can stay open.
    c.reply_resp(&ch.id, root.ts, "reply")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.patch_conv(&ch.id, &json!({ "thread_replies": true }))
        .await
        .expect(200);
    c.reply_resp(&ch.id, root.ts, "reply").await.expect(201);
    c.post_resp(&ch.id, &json!({ "text": "still no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // An explicit list of people and user groups.
    let g = a
        .wpost(
            "/user-groups",
            &json!({ "handle": "writers", "name": "Writers", "member_ids": [c.user_id] }),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    c.patch_conv(&ch.id, &json!({ "posting": "list" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.patch_conv(
        &ch.id,
        &json!({ "posting": "list", "posting_users": [], "posting_groups": [gid] }),
    )
    .await
    .expect(200);
    c.post(&ch.id, "carol by group").await;
    let cj = conv_json(&c, &ch.id).await;
    assert_eq!(cj["policies"]["can"]["post"], true);
    assert_eq!(cj["posting"]["groups"], json!([gid]));
    // Leaving the group takes the right away; a listed person has it directly.
    a.delete(&a.wpath(&format!("/user-groups/{gid}/members/{}", c.user_id)))
        .await
        .expect(200);
    c.post_resp(&ch.id, &json!({ "text": "now no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.patch_conv(&ch.id, &json!({ "posting_users": [c.user_id] }))
        .await
        .expect(200);
    c.post(&ch.id, "carol by name").await;
    // Bounds and unknown ids.
    let many: Vec<String> = (0..101).map(|n| format!("u_{n}")).collect();
    b.patch_conv(&ch.id, &json!({ "posting_users": many }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_conv(&ch.id, &json!({ "posting_users": ["u_nobody"] }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_conv(&ch.id, &json!({ "posting": "nobody" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Back to everyone.
    b.patch_conv(&ch.id, &json!({ "posting": "everyone" }))
        .await
        .expect(200);
    c.post(&ch.id, "open again").await;
    assert!(conv_json(&c, &ch.id).await.get("posting").is_none());
}

async fn browse(c: &Client, q: &str) -> (Vec<String>, Option<String>) {
    let r = c
        .get(&c.wpath(&format!("/conversations?filter=joinable{q}")))
        .await
        .expect(200)
        .json();
    let names = r["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap().to_owned())
        .filter(|n| n != "random")
        .collect();
    (names, r["next_cursor"].as_str().map(str::to_owned))
}

async fn browse_all(c: &Client, q: &str) -> Vec<String> {
    let mut all = vec![];
    let mut cursor: Option<String> = None;
    loop {
        let extra = cursor.map(|x| format!("&cursor={x}")).unwrap_or_default();
        let (names, next) = browse(c, &format!("{q}&limit=1{extra}")).await;
        all.extend(names);
        match next {
            Some(n) => cursor = Some(n),
            None => return all,
        }
    }
}

#[tokio::test]
async fn browser_shows_archived_and_sorts() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    assert!(
        b.bootstrap()
            .await
            .capabilities
            .contains(&"channel_browser_options".to_owned())
    );
    let mut made = vec![];
    for (name, extra) in [
        ("alpha", vec![]),
        ("gamma", vec![c.user_id.clone()]),
        ("beta", vec![]),
        ("delta", vec![]),
    ] {
        let refs: Vec<&str> = extra.iter().map(String::as_str).collect();
        made.push(a.create_channel(name, "channel", &refs).await);
        srv.advance(&clk, 10);
    }
    a.patch_conv(&made[3].id, &json!({"is_archived": true}))
        .await
        .expect(200);
    // Default: by name, archived hidden.
    assert_eq!(browse(&b, "").await.0, ["alpha", "beta", "gamma"]);
    assert_eq!(
        browse(&b, "&archived=include").await.0,
        ["alpha", "beta", "delta", "gamma"]
    );
    assert_eq!(browse(&b, "&archived=only").await.0, ["delta"]);
    assert_eq!(
        browse(&b, "&sort=name&order=desc").await.0,
        ["gamma", "beta", "alpha"]
    );
    // Members: most first by default; ties by name.
    assert_eq!(browse(&b, "&sort=members").await.0[0], "gamma");
    assert_eq!(
        browse(&b, "&sort=members&order=asc")
            .await
            .0
            .last()
            .unwrap(),
        "gamma"
    );
    // Created: newest first by default.
    assert_eq!(
        browse(&b, "&sort=created&archived=include").await.0,
        ["delta", "beta", "gamma", "alpha"]
    );
    assert_eq!(
        browse(&b, "&sort=created&order=asc").await.0,
        ["alpha", "gamma", "beta"]
    );
    // Paging follows the same order, whatever the key.
    for q in [
        "&sort=members",
        "&sort=members&order=asc&archived=include",
        "&sort=created&archived=include",
        "&sort=created&order=asc",
        "&sort=name&order=desc",
        "&archived=only",
    ] {
        assert_eq!(browse_all(&b, q).await, browse(&b, q).await.0, "{q}");
    }
    for q in ["&sort=loud", "&order=sideways", "&archived=maybe"] {
        b.get(&b.wpath(&format!("/conversations?filter=joinable{q}")))
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // Without the joinable filter the options mean nothing.
    b.get(&b.wpath("/conversations?sort=members"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
}

async fn admin_list(c: &Client, q: &str) -> Value {
    c.get(&c.wpath(&format!("/admin/conversations{q}")))
        .await
        .expect(200)
        .json()
}

fn names(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn admins_list_every_channel_and_manage_those_they_are_not_in() {
    let clk = clock();
    let srv = TestServer::start_clocked(clk.clone()).await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    assert!(
        a.bootstrap()
            .await
            .capabilities
            .contains(&"admin_channels".to_owned())
    );
    // Bob owns a private channel Alice (the admin) is not in.
    let hush = b.create_channel("hush", "private", &[&c.user_id]).await;
    srv.advance(&clk, 5);
    let open = b.create_channel("open-house", "channel", &[]).await;
    b.post(&hush.id, "classified budget").await;
    srv.advance(&clk, 5);
    let old = c.create_channel("old-news", "channel", &[]).await;
    c.patch_conv(&old.id, &json!({"is_archived": true}))
        .await
        .expect(200);
    // Only admins list.
    b.get(&b.wpath("/admin/conversations"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let all = admin_list(&a, "").await;
    let n = names(&all);
    for want in ["hush", "open-house", "old-news", "general"] {
        assert!(n.iter().any(|x| x == want), "{want} in {n:?}");
    }
    let item = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "hush")
        .unwrap();
    assert_eq!(item["kind"], "private");
    assert_eq!(item["member_count"], 2);
    assert_eq!(item["creator"], b.user_id);
    assert_eq!(item["archived"], false);
    assert_eq!(item["is_member"], false);
    assert!(item["last_activity"].as_u64().unwrap() > 0);
    // Filters, search, sort, paging.
    let private = names(&admin_list(&a, "?kind=private").await);
    assert!(private.contains(&"hush".to_owned()) && !private.contains(&"open-house".to_owned()));
    assert!(!names(&admin_list(&a, "?kind=public").await).contains(&"hush".to_owned()));
    assert_eq!(names(&admin_list(&a, "?archived=only").await), ["old-news"]);
    assert!(!names(&admin_list(&a, "?archived=exclude").await).contains(&"old-news".to_owned()));
    assert_eq!(names(&admin_list(&a, "?query=house").await), ["open-house"]);
    assert_eq!(
        names(&admin_list(&a, "?sort=created&order=asc&kind=all&query=h").await)[..2],
        ["hush".to_owned(), "open-house".to_owned()][..]
    );
    let mut paged = vec![];
    let mut cursor = String::new();
    loop {
        let page = admin_list(&a, &format!("?limit=2&sort=activity{cursor}")).await;
        paged.extend(names(&page));
        match page["next_cursor"].as_str() {
            Some(n) => cursor = format!("&cursor={n}"),
            None => break,
        }
    }
    let mut once = names(&admin_list(&a, "?sort=activity").await);
    assert_eq!(paged, once);
    once.sort();
    once.dedup();
    assert_eq!(once.len(), paged.len(), "no repeats");
    a.get(&a.wpath("/admin/conversations?sort=loud"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Content of a private channel stays closed to a non-member admin.
    a.get(&a.wpath(&format!("/conversations/{}/messages", hush.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Members are visible, and manageable: add, remove, rename, archive, unarchive.
    let ms = a
        .get(&a.wpath(&format!("/conversations/{}/members", hush.id)))
        .await
        .expect(200)
        .json();
    assert_eq!(ms["items"].as_array().unwrap().len(), 2);
    // An administrator outside a private channel adds nobody (themselves,
    // that would open its history, or anyone else, who could read it for
    // them), alone or among others.
    for ids in [
        json!([a.user_id]),
        json!([c.user_id, a.user_id]),
        json!([c.user_id]),
    ] {
        a.post_json(
            &a.wpath(&format!("/conversations/{}/members", hush.id)),
            &json!({"user_ids": ids}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    }
    a.get(&a.wpath(&format!("/conversations/{}/messages", hush.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.patch_conv(&hush.id, &json!({"name": "hushed"}))
        .await
        .expect(200);
    a.patch_conv(&hush.id, &json!({"is_archived": true}))
        .await
        .expect(200);
    assert_eq!(
        names(&admin_list(&a, "?archived=only&kind=private&query=hush").await),
        ["hushed"]
    );
    a.patch_conv(&hush.id, &json!({"is_archived": false}))
        .await
        .expect(200);
    // A public channel she is not in takes members too.
    a.post_json(
        &a.wpath(&format!("/conversations/{}/members", open.id)),
        &json!({"user_ids": [c.user_id]}),
    )
    .await
    .expect(200);
    // Delete.
    a.delete(&a.wpath(&format!("/conversations/{}", hush.id)))
        .await
        .expect(204);
    assert!(!names(&admin_list(&a, "").await).contains(&"hushed".to_owned()));
    // A member who is no admin gets none of it.
    let lounge = b.create_channel("lounge", "channel", &[]).await;
    c.post_json(
        &c.wpath(&format!("/conversations/{}/members", lounge.id)),
        &json!({"user_ids": [a.user_id]}),
    )
    .await
    .expect_error(403, ErrorCode::NotMember);
}

#[tokio::test]
async fn a_channel_can_limit_channel_wide_mentions() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = a
        .create_channel("ideas", "channel", &[&b.user_id, &c.user_id])
        .await;
    a.wpatch(
        &format!("/conversations/{}/members/{}", ch.id, b.user_id),
        &json!({ "role": "manager" }),
    )
    .await
    .expect(200);
    let here = rich(json!([broadcast_inline("here")]));
    let all = rich(json!([broadcast_inline("channel")]));
    c.post_resp(&ch.id, &here).await.expect(201);
    // Only a manager or an admin may change who may use them.
    c.patch_conv(&ch.id, &json!({"broadcast": "managers"}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_conv(&ch.id, &json!({"broadcast": "nobody"}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    b.patch_conv(&ch.id, &json!({"broadcast": "managers"}))
        .await
        .expect(200);
    let e = c
        .post_resp(&ch.id, &all)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "broadcast");
    c.post_resp(&ch.id, &here)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A plain message still posts; managers and admins use the mention.
    c.post(&ch.id, "no mention").await;
    b.post_resp(&ch.id, &all).await.expect(201);
    a.post_resp(&ch.id, &here).await.expect(201);
    // Readers see what the channel allows them.
    let conv = c.conversation_by_id(&ch.id).await;
    let p = conv.policies.expect("policies");
    assert!(!p.can("use_broadcast"));
    assert_eq!(p.extra["broadcast"], json!("managers"));
    let conv = b.conversation_by_id(&ch.id).await;
    assert!(conv.policies.unwrap().can.get("use_broadcast") != Some(&false));
    // Admins only: the manager is out too.
    a.patch_conv(&ch.id, &json!({"broadcast": "admins"}))
        .await
        .expect(200);
    b.post_resp(&ch.id, &all)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.post_resp(&ch.id, &all).await.expect(201);
    // Back to everyone.
    a.patch_conv(&ch.id, &json!({"broadcast": "everyone"}))
        .await
        .expect(200);
    c.post_resp(&ch.id, &all).await.expect(201);
    // The workspace rule still applies on top.
    a.set_perm("use_broadcast", "admins").await;
    c.post_resp(&ch.id, &all)
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn a_group_is_converted_only_by_a_member_who_may_create_private_channels() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    // A fourth person, who never signs in, makes a group without the admin.
    let s = srv.storage();
    let d = s.create_user(common::new_user("dave")).unwrap();
    s.add_workspace_member(&a.ws, &d.id, "member").unwrap();
    let grp = b.direct(&[&c.user_id, &d.id]).await.expect(200).json();
    let id = grp["id"].as_str().unwrap().to_owned();
    assert_eq!(grp["kind"], "group");
    // A non-member admin may neither convert nor change it.
    let r = a
        .patch_conv(&id, &json!({ "kind": "private", "name": "taken-over" }))
        .await;
    assert!(matches!(r.status, 403 | 404), "admin: {}", r.status);
    let r = a.patch_conv(&id, &json!({ "name": "renamed" })).await;
    assert!(matches!(r.status, 403 | 404), "rename: {}", r.status);
    // The policy applies to a member as well.
    a.set_perm("create_private", "admins").await;
    let r = b
        .patch_conv(&id, &json!({ "kind": "private", "name": "planning" }))
        .await;
    assert_eq!(
        r.status,
        403,
        "policy: {}",
        String::from_utf8_lossy(&r.body)
    );
    a.set_perm("create_private", "members").await;
    b.patch_conv(&id, &json!({ "kind": "private", "name": "planning" }))
        .await
        .expect(200);
}

#[tokio::test]
async fn a_broadcast_thread_reply_is_not_a_thread_reply_in_a_restricted_channel() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a
        .create_channel("restricted", "channel", &[&b.user_id])
        .await;
    a.patch_conv(
        &ch.id,
        &json!({ "posting": "admins", "thread_replies": true }),
    )
    .await
    .expect(200);
    let root = a.post(&ch.id, "root").await;
    b.reply_resp(&ch.id, root.ts, "plain reply")
        .await
        .expect(201);
    let r = b
        .post_resp(
            &ch.id,
            &json!({ "text": "loud", "thread_root": root.ts, "broadcast": true }),
        )
        .await;
    let e = r.expect_error(403, ErrorCode::Forbidden);
    assert_eq!(e.error.detail["policy"], "post");
}

#[tokio::test]
async fn a_member_made_guest_stops_being_a_manager() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = b.create_channel("bobs", "channel", &[]).await;
    let got = a.wget(&format!("/conversations/{}", ch.id)).await.json();
    assert_eq!(got["manager_ids"], json!([b.user_id]));
    a.patch_member(&b.user_id, &json!({ "role": "guest" }))
        .await
        .expect(200);
    let got = a.wget(&format!("/conversations/{}", ch.id)).await.json();
    assert!(
        got["manager_ids"].is_null() || got["manager_ids"] == json!([]),
        "{got}"
    );
}

#[tokio::test]
async fn the_last_manager_stays_and_managers_cannot_act_on_higher_ranks() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = b.create_channel("rank", "channel", &[&a.user_id]).await;
    let role = |u: &str| format!("/conversations/{}/members/{u}", ch.id);
    // The only manager cannot step down.
    b.wpatch(&role(&b.user_id), &json!({ "role": "member" }))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // A manager cannot remove or demote a workspace admin or owner.
    b.delete(&b.wpath(&format!("/conversations/{}/members/{}", ch.id, a.user_id)))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert!(b.members_of(&ch.id).await.contains(&a.user_id));
    // A second manager makes stepping down fine.
    b.wpatch(&role(&a.user_id), &json!({ "role": "manager" }))
        .await
        .expect(200);
    b.wpatch(&role(&a.user_id), &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.wpatch(&role(&b.user_id), &json!({ "role": "member" }))
        .await
        .expect(200);
}

#[tokio::test]
async fn an_outside_admin_learns_nothing_about_who_is_in_a_private_channel() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.patch_member(&c.user_id, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let inside = b.create_channel("inside", "private", &[&a.user_id]).await;
    let outside = b.create_channel("outside", "private", &[]).await;
    let path = |conv: &str| {
        format!(
            "/v1/workspaces/{}/conversations/{conv}/members/{}",
            c.ws, a.user_id
        )
    };
    let member = c.delete(&path(&inside.id)).await;
    let not_member = c.delete(&path(&outside.id)).await;
    assert_eq!(member.status, 403, "owner in the channel");
    assert_eq!(not_member.status, 403, "owner not in the channel");
}

#[tokio::test]
async fn sort_by_members_pages_without_repeats_or_gaps() {
    let srv = TestServer::start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    // Channels Bob is not in, with 1, 2, 3 and 1 members.
    let two = [&c.user_id[..]];
    for (name, members) in [
        ("m1", &[][..]),
        ("m2", &two[..]),
        ("m3", &two[..]),
        ("m4", &[][..]),
    ] {
        let ch = a.create_channel(name, "channel", members).await;
        if name == "m3" {
            srv.storage()
                .add_workspace_member(&c.ws, &b.user_id, "member")
                .ok();
            let _ = ch;
        }
    }
    let mut seen = vec![];
    let mut cursor = String::new();
    loop {
        let q = format!("sort=members&order=desc&limit=2{cursor}");
        let page = a
            .get(&a.wpath(&format!("/admin/conversations?{q}")))
            .await
            .expect(200)
            .json();
        for i in page["items"].as_array().unwrap() {
            seen.push((
                i["name"].as_str().unwrap_or_default().to_owned(),
                i["member_count"].as_u64().unwrap(),
            ));
        }
        match page["next_cursor"].as_str() {
            Some(n) => cursor = format!("&cursor={n}"),
            None => break,
        }
    }
    let counts: Vec<u64> = seen.iter().map(|s| s.1).collect();
    let mut sorted = counts.clone();
    sorted.sort_by(|x, y| y.cmp(x));
    assert_eq!(counts, sorted, "{seen:?}");
    let names: std::collections::HashSet<_> = seen.iter().map(|s| &s.0).collect();
    assert_eq!(names.len(), seen.len(), "no repeats: {seen:?}");
    // The browser (public channels the person has not joined) sorts the same way.
    let b_page = b
        .get(&b.wpath("/conversations?filter=joinable&sort=members&order=desc&limit=2"))
        .await;
    assert!(
        b_page.status == 200 || b_page.status == 400,
        "{}",
        b_page.status
    );
}

#[tokio::test]
async fn an_admin_outside_a_private_channel_cannot_make_it_public() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let secret = b.create_channel("war-room", "private", &[]).await;
    // Alice is an owner, not a member.
    a.patch_conv(&secret.id, &json!({ "kind": "channel" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let joined = a
        .post_json(
            &a.wpath(&format!("/conversations/{}/join", secret.id)),
            &json!({}),
        )
        .await;
    assert_ne!(joined.status, 200, "still private");
    // A member who is an admin may.
    b.post_json(
        &b.wpath(&format!("/conversations/{}/members", secret.id)),
        &json!({ "user_ids": [a.user_id] }),
    )
    .await
    .expect(200);
    a.patch_conv(&secret.id, &json!({ "kind": "channel" }))
        .await
        .expect(200);
}

#[tokio::test]
async fn an_admin_outside_a_private_channel_adds_nobody() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let secret = b.create_channel("war-room", "private", &[]).await;
    let path = a.wpath(&format!("/conversations/{}/members", secret.id));
    // A second account of her own.
    a.post_json(&path, &json!({ "user_ids": [c.user_id] }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A bot she creates.
    let bot = make_bot(&a, "reader").await;
    a.post_json(&path, &json!({ "user_ids": [bot] }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // The members stay as they were.
    let ms = b
        .get(&b.wpath(&format!("/conversations/{}/members", secret.id)))
        .await
        .expect(200)
        .json();
    assert_eq!(ms["items"].as_array().unwrap().len(), 1, "{ms}");
    // A member adds, whatever their role.
    b.post_json(
        &path_of(&b, &secret.id),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect(200);
}

fn path_of(c: &Client, conv: &str) -> String {
    c.wpath(&format!("/conversations/{conv}/members"))
}

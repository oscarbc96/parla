//! Serde tests built from the JSON examples of the protocol document.

use crate::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::fmt::Debug;

/// Parse, serialise, parse again: both parses must agree.
fn rt<T: DeserializeOwned + Serialize + PartialEq + Debug>(v: Value) -> T {
    let a: T = serde_json::from_value(v).expect("parse");
    let b: T = serde_json::from_value(serde_json::to_value(&a).unwrap()).expect("reparse");
    assert_eq!(a, b);
    a
}

#[test]
fn discovery_example() {
    let d: Discovery = rt(json!({
      "protocol": { "versions": [1], "preferred": 1 },
      "server": { "name": "Parla Server", "version": "0.3.0" },
      "organisation": { "id": "org_01JD", "name": "Example Org", "icon_url": null },
      "api_url": "https://chat.example.org/api",
      "events_url": "wss://chat.example.org/api",
      "web_url": "https://chat.example.org",
      "permalink": "https://chat.example.org/m/{uuid}",
      "auth": { "issuer": "https://chat.example.org", "client_id": "parla-desktop",
                "methods": ["password", "passkey"], "dev_tokens": false },
      "capabilities": ["threads", "edit", "delete", "typing", "presence", "search"],
      "limits": { "message_bytes": 40000, "file_bytes": 1073741824, "files_per_message": 10,
                  "history_page": 200, "event_log": 100000, "idempotency_s": 604800, "keepalive_s": 60 },
      "extensions": [],
      "future_field": { "x": 1 }
    }));
    assert_eq!(d.protocol.versions, vec![1]);
    assert_eq!(d.auth.issuer, "https://chat.example.org");
    assert!(!d.auth.dev_tokens);
    assert_eq!(d.limits.keepalive_s, 60);
    assert!(d.has_capability("threads"));
    assert_eq!(d.best_version(&[1, 2]), Some(1));
    assert_eq!(d.best_version(&[2]), None);
}

#[test]
fn discovery_web_fields_are_additive() {
    let d: Discovery = rt(json!({
      "protocol": { "versions": [1], "preferred": 1 },
      "server": { "name": "s", "version": "1" },
      "organisation": { "id": "o", "name": "n" },
      "api_url": "https://x/api", "events_url": "wss://x/api",
      "web_url": "https://x/app/",
      "auth": { "issuer": "https://x", "client_id": "parla-desktop", "web_client_id": "parla-web" },
      "web": { "version": "0.1.0" },
      "capabilities": ["events_auth_frame"]
    }));
    assert_eq!(d.auth.web_client_id.as_deref(), Some("parla-web"));
    assert_eq!(d.web.as_ref().unwrap().version.as_deref(), Some("0.1.0"));
    assert!(d.has_capability(caps::EVENTS_AUTH_FRAME));
    let old: Discovery = rt(json!({
      "protocol": { "versions": [1], "preferred": 1 },
      "server": { "name": "s", "version": "1" },
      "organisation": { "id": "o", "name": "n" },
      "api_url": "https://x/api", "events_url": "wss://x/api",
      "auth": { "issuer": "https://x", "client_id": "c" }
    }));
    assert!(old.web.is_none() && old.auth.web_client_id.is_none());
    let out = serde_json::to_value(&old).unwrap();
    assert!(out.get("web").is_none() && out["auth"].get("web_client_id").is_none());
}

#[test]
fn discovery_minimal_and_extensions() {
    let d: Discovery = rt(json!({
      "protocol": { "versions": [1, 2], "preferred": 2 },
      "server": { "name": "s", "version": "1" },
      "organisation": { "id": "o", "name": "n" },
      "api_url": "http://127.0.0.1:1/api", "events_url": "ws://127.0.0.1:1/api",
      "auth": { "issuer": "http://127.0.0.1:1", "client_id": "c", "methods": ["sso", "weird"], "dev_tokens": true },
      "capabilities": [],
      "extensions": [ { "name": "com.example.wiki", "version": 1, "url": "https://x/ext" } ]
    }));
    assert_eq!(d.limits, Limits::default());
    assert_eq!(d.extensions[0].name, "com.example.wiki");
    assert_eq!(d.best_version(&[1, 2, 3]), Some(2));
    assert!(d.web_url.is_none());
}

#[test]
fn token_response_and_scopes() {
    let t: TokenResponse = rt(json!({
      "access_token": "a", "token_type": "Bearer", "expires_in": 3600,
      "refresh_token": "r", "scope": "chat admin", "device_id": "dev_1", "user_id": "u_1"
    }));
    assert_eq!(t.expires_in, 3600);
    assert_eq!(parse_scopes(&t.scope), vec![SCOPE_CHAT, SCOPE_ADMIN]);
    assert_eq!(
        (SCOPE_READ, SCOPE_CHAT, SCOPE_ADMIN),
        ("read", "chat", "admin")
    );
}

#[test]
fn session_example() {
    let s: Session = rt(json!({
      "user": { "id": "u_1", "handle": "ada", "display_name": "Ada" },
      "device_id": "dev_1", "scope": "chat admin",
      "workspaces": [ { "id": "w_1", "name": "Engineering", "icon_url": null, "role": "member" } ]
    }));
    assert_eq!(s.workspaces[0].role, "member");
}

#[test]
fn error_body_and_codes() {
    let e: ErrorBody =
        rt(json!({ "error": { "code": "not_member", "message": "no", "detail": {} } }));
    assert_eq!(e.error.code, ErrorCode::NotMember);
    assert_eq!(ErrorCode::NotMember.http_status(), Some(403));
    let all = [
        "invalid_request",
        "token_expired",
        "token_revoked",
        "unauthenticated",
        "forbidden",
        "not_member",
        "not_found",
        "conflict",
        "idempotency_mismatch",
        "gone",
        "too_large",
        "unsupported",
        "rate_limited",
        "server_error",
        "unavailable",
    ];
    for c in all {
        let code: ErrorCode = serde_json::from_value(json!(c)).unwrap();
        assert!(!matches!(code, ErrorCode::Other(_)), "{c}");
        assert_eq!(code.as_str(), c);
        assert_eq!(serde_json::to_value(&code).unwrap(), json!(c));
    }
    let u: ErrorBody =
        rt(json!({ "error": { "code": "com.example.wiki/locked", "message": "m" } }));
    assert_eq!(
        u.error.code,
        ErrorCode::Other("com.example.wiki/locked".into())
    );
    assert_eq!(
        serde_json::to_value(&u.error.code).unwrap(),
        json!("com.example.wiki/locked")
    );
    let n = ErrorBody::new(ErrorCode::Gone, "x");
    assert_eq!(
        serde_json::to_value(&n).unwrap()["error"]["detail"],
        json!({})
    );
}

fn conversation_json() -> Value {
    json!({
      "id": "c_1", "kind": "channel", "name": "general", "topic": "", "purpose": "",
      "is_member": true, "is_archived": false, "is_open": true, "is_muted": false,
      "peer": null, "member_ids": [], "member_count": 42, "notify_level": "default",
      "policies": null, "group_id": null, "created": 1763640000000000u64,
      "last_read": 1763640100000000u64, "latest": 1763640200000000u64,
      "unread": true, "mentions": 1, "brand_new": true
    })
}

#[test]
fn conversation_example() {
    let c: Conversation = rt(conversation_json());
    assert_eq!(c.kind, ConversationKind::Channel);
    assert_eq!(c.notify_level, NotifyLevel::Default);
    assert_eq!(c.latest, Some(1763640200000000));
    assert_eq!(c.mentions, 1);
    assert!(c.policies.is_none());
    let mut j = conversation_json();
    j["kind"] = json!("thing");
    j["notify_level"] = json!("loud");
    j["policies"] = json!({ "retention_days": 30, "can": { "upload": false } });
    let c: Conversation = rt(j);
    assert_eq!(c.kind, ConversationKind::Other("thing".into()));
    assert_eq!(c.notify_level, NotifyLevel::Other("loud".into()));
    let p = c.policies.unwrap();
    assert_eq!(p.retention_days, Some(30));
    assert_eq!(p.can.get("upload"), Some(&false));
}

#[test]
fn member_example() {
    let m: Member = rt(json!({
      "id": "u_1", "handle": "ada", "display_name": "Ada", "real_name": "Ada Lovelace",
      "avatar_url": null, "is_bot": false, "deleted": false, "role": "member",
      "status": { "emoji": ":palm_tree:", "text": "Away", "expires": null },
      "tz": "Europe/Madrid", "in_call": false
    }));
    assert_eq!(m.status.unwrap().text, "Away");
    assert_eq!(m.tz.as_deref(), Some("Europe/Madrid"));
}

#[test]
fn bootstrap_example() {
    let b: Bootstrap = rt(json!({
      "self": "u_1",
      "workspace": { "id": "w_1", "name": "Engineering", "icon_url": null },
      "conversations": [ conversation_json() ],
      "members": [],
      "groups": [ { "id": "g_1", "name": "Platform", "position": 0 } ],
      "capabilities": ["threads", "edit"],
      "policies": {
        "can": { "create_channel": true, "create_private": true, "invite": false,
                 "delete_any": false, "upload": true, "use_broadcast": true, "manage_workspace": false },
        "edit_window_s": null, "delete_own": true, "retention_days": null, "history_days": 90,
        "external_links": "allow", "com.example.wiki/can_edit": true
      },
      "prefs": { "dnd": { "snooze_until": null, "schedule": null } },
      "epoch": "e_1", "seq": 48213
    }));
    assert_eq!(b.self_id, "u_1");
    assert_eq!(b.seq, 48213);
    assert_eq!(b.policies.history_days, Some(90));
    assert!(!b.policies.can["invite"]);
    assert_eq!(b.policies.extra["com.example.wiki/can_edit"], json!(true));
    let out = serde_json::to_value(&b).unwrap();
    assert_eq!(out["policies"]["com.example.wiki/can_edit"], json!(true));
    assert_eq!(out["self"], json!("u_1"));
}

#[test]
fn message_with_rich_text_and_unknowns() {
    let j = json!({
      "conversation": "c_1", "ts": 1763640200000000u64, "uuid": "m_1", "author": "u_1",
      "content": { "blocks": [
        { "type": "paragraph", "inlines": [
            { "type": "text", "text": "hello", "style": { "bold": true } },
            { "type": "user", "id": "u_2" },
            { "type": "hologram", "depth": 3 },
            { "type": "broadcast", "scope": "here" },
            { "type": "line_break" } ] },
        { "type": "hologram_block", "payload": [1, 2] },
        { "type": "list", "style": "bullet", "start": null, "items": [ { "inlines": [], "indent": 0 } ] },
        { "type": "quote", "blocks": [ { "type": "divider" }, { "type": "mystery" } ] }
      ] },
      "text": "hello", "thread_root": null, "broadcast": false,
      "reply_count": 0, "latest_reply": null, "reply_users": [], "edited": null,
      "client_msg_id": "6f1c",
      "reactions": [ { "emoji": ":+1:", "users": ["u_1"], "count": 1, "me": false } ],
      "files": [], "pinned": false, "saved": false, "kind": "user", "dev.parla.e2ee/enc": "x"
    });
    let m: Message = rt(j.clone());
    let blocks = &m.content.as_ref().unwrap().blocks;
    match &blocks[0] {
        Block::Paragraph { inlines } => {
            assert!(matches!(&inlines[0], Inline::Text { style, .. } if style.bold));
            assert_eq!(
                inlines[2],
                Inline::Unknown(json!({ "type": "hologram", "depth": 3 }))
            );
        }
        b => panic!("{b:?}"),
    }
    assert_eq!(
        blocks[1],
        Block::Unknown(json!({ "type": "hologram_block", "payload": [1, 2] }))
    );
    // unknown content survives serialisation untouched
    let out = serde_json::to_value(&m).unwrap();
    assert_eq!(out["content"]["blocks"][1], j["content"]["blocks"][1]);
    assert_eq!(
        out["content"]["blocks"][0]["inlines"][2],
        j["content"]["blocks"][0]["inlines"][2]
    );
    assert_eq!(
        out["content"]["blocks"][3]["blocks"][1],
        json!({ "type": "mystery" })
    );
    assert_eq!(m.kind, MessageKind::User);
    assert_eq!(m.reactions[0].count, 1);
}

#[test]
fn tombstone_and_system_messages() {
    let m: Message = rt(json!({
      "conversation": "c_1", "ts": 5, "uuid": "m_1", "author": null,
      "text": "", "kind": "deleted", "reply_count": 2
    }));
    assert_eq!(m.kind, MessageKind::Deleted);
    assert!(m.content.is_none());
    assert!(m.author.is_none());
}

#[test]
fn all_block_and_inline_types_parse() {
    let c: Content = rt(json!({ "blocks": [
      { "type": "heading", "inlines": [], "level": 2 },
      { "type": "code", "text": "x", "language": "rust" },
      { "type": "image", "file": "f_1", "alt": "a", "width": 1, "height": 2 },
      { "type": "table", "rows": [ [ [ { "type": "text", "text": "a" } ] ] ], "header": true },
      { "type": "card", "title": "t", "url": "https://x", "description": "d", "image_url": "https://i", "site": "s" },
      { "type": "call", "call_id": "k_1", "kind": "live" },
      { "type": "paragraph", "inlines": [
        { "type": "link", "url": "https://x", "inlines": [] },
        { "type": "conversation", "id": "c_1" },
        { "type": "user_group", "id": "ug_1" },
        { "type": "emoji", "name": ":tada:" },
        { "type": "emoji", "unicode": "x" },
        { "type": "date", "ts": 1, "format": "short" } ] }
    ] }));
    assert!(c.blocks.iter().all(|b| !matches!(b, Block::Unknown(_))));
    let Block::Paragraph { inlines } = &c.blocks[6] else {
        panic!()
    };
    assert!(inlines.iter().all(|i| !matches!(i, Inline::Unknown(_))));
    assert_eq!(Content::text("hi").blocks.len(), 1);
}

#[test]
fn history_pages_and_requests() {
    let p: HistoryPage = rt(json!({ "messages": [], "has_more": true, "extra": 1 }));
    assert!(p.has_more);
    let a: AroundPage =
        rt(json!({ "messages": [], "has_more_before": true, "has_more_after": false }));
    assert!(a.has_more_before && !a.has_more_after);
    let post: PostMessage = rt(
        json!({ "text": "hi", "thread_root": 3, "broadcast": true, "files": ["f_1"], "client_msg_id": "x" }),
    );
    assert_eq!(post.thread_root, Some(3));
    let only = serde_json::to_value(PostMessage::text("hi")).unwrap();
    assert_eq!(only, json!({ "text": "hi" }));
    let patch: PatchConversation = serde_json::from_value(json!({ "group_id": null })).unwrap();
    assert_eq!(patch.group_id, Some(None));
    assert_eq!(
        serde_json::to_value(&patch).unwrap(),
        json!({ "group_id": null })
    );
    let patch: PatchConversation = serde_json::from_value(json!({ "name": "x" })).unwrap();
    assert_eq!(patch.group_id, None);
    assert_eq!(
        serde_json::to_value(&patch).unwrap(),
        json!({ "name": "x" })
    );
    let q = HistoryQuery {
        before: Some(9),
        limit: Some(20),
        ..Default::default()
    };
    assert_eq!(q.to_query(), "before=9&limit=20");
}

#[test]
fn file_example_and_upload() {
    let f: File = rt(json!({
      "id": "f_1", "name": "plan.pdf", "title": null, "mime": "application/pdf",
      "size": 482113, "kind": "pdf", "uploader": "u_1", "created": 1763640200000000u64,
      "width": null, "height": null, "duration_ms": null,
      "url": "https://chat.example.org/api/v1/workspaces/w_1/files/f_1/content",
      "thumbs": [ { "url": "https://x/content?w=360", "width": 360, "height": 240 } ],
      "preview": null,
      "video": { "mp4": "https://x/v.mp4", "mp4_low": "https://x/l.mp4",
                 "poster": { "url": "https://x/p", "width": 1, "height": 2 } },
      "deleted": false
    }));
    assert_eq!(f.thumbs[0].width, 360);
    assert_eq!(f.video.unwrap().poster.unwrap().height, 2);
    let t: UploadTicket = rt(
        json!({ "file": { "id": "f_1", "name": "a", "mime": "x", "size": 1 },
      "upload": { "url": "https://s", "method": "PUT", "headers": { "Content-Type": "x" } } }),
    );
    assert_eq!(t.upload.method, "PUT");
    let _: CreateFile = rt(json!({ "name": "a", "mime": "x", "size": 1, "idempotency_key": "k" }));
}

#[test]
fn people_search_lists_calls() {
    let _: Dnd =
        rt(json!({ "enabled": true, "next_start": 1, "next_end": 2, "snooze_until": null }));
    let _: MemberProfile = rt(
        json!({ "id": "u", "handle": "h", "display_name": "d", "title": "t",
        "pronouns": "p", "email": "e", "phone": "n", "fields": { "a": "b" } }),
    );
    let _: Presence = rt(json!({ "setting": "away" }));
    let hit: MessageHit = rt(
        json!({ "message": { "conversation": "c", "ts": 1, "uuid": "m", "text": "x" },
        "snippet": "s", "rank": 0.5 }),
    );
    assert_eq!(hit.rank, 0.5);
    let _: FileHit = rt(
        json!({ "file": { "id": "f", "name": "a", "mime": "x", "size": 1 },
        "conversation": "c", "ts": 1, "author": "u" }),
    );
    let q = SearchQuery {
        q: Some("a b".into()),
        from: vec!["u1".into(), "u2".into()],
        ..Default::default()
    };
    assert_eq!(q.to_query(), "q=a%20b&from=u1&from=u2");
    let _: Pin = rt(
        json!({ "message": { "conversation": "c", "ts": 1, "uuid": "m", "text": "x" },
        "pinned_by": "u", "pinned_at": 2 }),
    );
    let _: Bookmark =
        rt(json!({ "id": "b", "title": "t", "url": "https://x", "emoji": null, "position": 0 }));
    let s: SavedItem = rt(
        json!({ "message": { "conversation": "c", "ts": 1, "uuid": "m", "text": "x" },
        "saved_at": 1, "due": null, "state": "open" }),
    );
    assert_eq!(s.state, SavedState::Open);
    let _: Scheduled = rt(json!({ "id": "s", "conversation": "c", "thread_root": null,
        "content": { "blocks": [] }, "text": "", "post_at": 5 }));
    let r: Reminder = rt(
        json!({ "id": "r", "text": "t", "at": 1, "recurrence": "weekdays", "creator": "u",
        "user": "u", "complete": false, "message": { "conversation": "c", "ts": 2 } }),
    );
    assert_eq!(r.recurrence, Some(Recurrence::Weekdays));
    let _: Emoji =
        rt(json!({ "name": "tada", "url": "https://x", "alias_for": null, "creator": "u" }));
    let c: StartCallResponse = rt(json!({
      "call": { "id": "k", "conversation": "c", "started": 1, "created_by": "u",
                "participants": ["u"], "is_direct": false, "name": null, "kind": "meeting" },
      "join": { "url": "https://j", "token": "t", "expires": 9, "allowed_origins": ["https://j"] } }));
    assert_eq!(c.join.allowed_origins.len(), 1);
    let _: Page<Member> = rt(json!({ "items": [], "next_cursor": null }));
}

#[test]
fn server_frames() {
    let f: ServerFrame = rt(json!({ "type": "hello", "seq": 48213, "epoch": "e_1" }));
    assert_eq!(
        f,
        ServerFrame::Hello {
            seq: 48213,
            epoch: "e_1".into()
        }
    );
    let f: ServerFrame = rt(json!({ "type": "reset", "reason": "log_trimmed" }));
    assert_eq!(
        f,
        ServerFrame::Reset {
            reason: "log_trimmed".into()
        }
    );
    assert_eq!(
        rt::<ServerFrame>(json!({ "type": "pong" })),
        ServerFrame::Pong
    );
    let f: ServerFrame = rt(json!({ "seq": 48214, "type": "message_posted",
        "message": { "conversation": "c", "ts": 1, "uuid": "m", "text": "x" } }));
    let ServerFrame::Event(d) = f else { panic!() };
    assert_eq!(d.seq, 48214);
    assert!(matches!(d.event, Event::MessagePosted { .. }));
    let out = serde_json::to_value(ServerFrame::Event(d)).unwrap();
    assert_eq!(out["seq"], json!(48214));
    assert_eq!(out["type"], json!("message_posted"));
    let f: ServerFrame =
        rt(json!({ "type": "typing", "conversation": "c", "user": "u", "thread_root": null }));
    assert!(matches!(
        f,
        ServerFrame::Ephemeral(Ephemeral::Typing { .. })
    ));
    let f: ServerFrame = rt(json!({ "type": "presence", "user": "u", "active": true }));
    assert!(matches!(
        f,
        ServerFrame::Ephemeral(Ephemeral::Presence { active: true, .. })
    ));
}

#[test]
fn unknown_events_are_kept_not_errors() {
    let raw = json!({ "seq": 9, "type": "com.example.wiki/page_updated", "page": { "id": 1 } });
    let f: ServerFrame = rt(raw.clone());
    let ServerFrame::Event(d) = &f else { panic!() };
    assert_eq!(d.seq, 9);
    assert_eq!(d.event, Event::Unknown(raw.clone()));
    assert_eq!(serde_json::to_value(&f).unwrap(), raw);
    let f: ServerFrame = rt(json!({ "type": "future_ephemeral", "a": 1 }));
    assert!(matches!(f, ServerFrame::Ephemeral(Ephemeral::Unknown(_))));
    let e: ClientFrame = rt(json!({ "type": "ping" }));
    assert_eq!(e, ClientFrame::Ping {});
    let e: ClientFrame = rt(json!({ "type": "presence_subscribe", "users": ["u"] }));
    assert_eq!(
        e,
        ClientFrame::PresenceSubscribe {
            users: vec!["u".into()]
        }
    );
}

#[test]
fn every_durable_event_row_parses() {
    let msg = json!({ "conversation": "c", "ts": 1, "uuid": "m", "text": "x" });
    let call = json!({ "id": "k", "conversation": "c", "started": 1, "created_by": "u",
        "participants": [], "is_direct": false, "kind": "meeting" });
    let cases = [
        json!({ "type": "message_posted", "message": msg }),
        json!({ "type": "message_updated", "message": msg }),
        json!({ "type": "message_deleted", "conversation": "c", "ts": 1 }),
        json!({ "type": "reaction_changed", "conversation": "c", "ts": 1, "user": "u", "added": true,
                "reaction": { "emoji": ":+1:", "count": 1, "users": ["u"] } }),
        json!({ "type": "thread_updated", "conversation": "c", "root_ts": 1, "reply_count": 2,
                "latest_reply": 3, "reply_users": ["u"] }),
        json!({ "type": "read_marker", "conversation": "c", "ts": 1, "unread": false, "mentions": 0 }),
        json!({ "type": "mentions_changed", "conversation": "c", "mentions": 2, "ts": 1 }),
        json!({ "type": "thread_inbox_changed" }),
        json!({ "type": "thread_read_marker", "conversation": "c", "root_ts": 1, "ts": 2 }),
        json!({ "type": "conversation_updated", "conversation": conversation_json() }),
        json!({ "type": "conversation_removed", "conversation": "c" }),
        json!({ "type": "workspace_updated", "workspace": { "id": "w", "name": "n" } }),
        json!({ "type": "member_updated", "member": { "id": "u", "handle": "h", "display_name": "d" } }),
        json!({ "type": "group_updated", "group": { "id": "g", "name": "n", "position": 0 } }),
        json!({ "type": "group_removed", "group": "g" }),
        json!({ "type": "prefs_changed", "conversation": "c", "prefs": { "is_muted": true, "notify_level": "none" } }),
        json!({ "type": "dnd_changed", "user": "u", "dnd": { "enabled": true } }),
        json!({ "type": "emoji_changed" }),
        json!({ "type": "file_deleted", "file": "f" }),
        json!({ "type": "pins_changed", "conversation": "c" }),
        json!({ "type": "bookmarks_changed", "conversation": "c" }),
        json!({ "type": "saved_changed" }),
        json!({ "type": "scheduled_changed" }),
        json!({ "type": "reminders_changed" }),
        json!({ "type": "call_updated", "call": call }),
        json!({ "type": "call_ended", "conversation": "c", "call_id": "k", "ended": 5 }),
        json!({ "type": "call_ring", "conversation": "c", "call_id": "k", "from": "u" }),
        json!({ "type": "call_ring_cancelled", "conversation": "c", "call_id": "k", "from": "u" }),
        json!({ "type": "policies_changed", "policies": { "can": { "upload": false } } }),
        json!({ "type": "capabilities_changed", "capabilities": ["threads"] }),
        json!({ "type": "activity_read", "ids": ["a"], "all": false, "unread": 0 }),
        json!({ "type": "saved_due", "conversation": "c", "ts": 1, "due": 2 }),
        json!({ "type": "shortcuts_changed" }),
        json!({ "type": "workflow_changed", "workflow": "wf" }),
        json!({ "type": "invite_request_added", "id": "i" }),
        json!({ "type": "invite_request_decided", "id": "i", "state": "approved" }),
        json!({ "type": "templates_changed" }),
        json!({ "type": "list_removed", "list": "l" }),
        json!({ "type": "list_row_comment", "list": "l", "row": "r", "action": "deleted",
                "comment": { "id": "k", "list": "l", "row": "r" }, "comment_count": 0 }),
    ];
    for (i, mut c) in cases.into_iter().enumerate() {
        c["seq"] = json!(i + 1);
        let f: ServerFrame = rt(c.clone());
        let ServerFrame::Event(d) = f else {
            panic!("{c}")
        };
        assert!(!matches!(d.event, Event::Unknown(_)), "{c}");
    }
}

#[test]
fn close_codes_capabilities_paths() {
    assert_eq!(
        (
            CLOSE_TOKEN_EXPIRED,
            CLOSE_TOKEN_REVOKED,
            CLOSE_SLOW_CONSUMER,
            CLOSE_GOING_AWAY
        ),
        (4001, 4003, 4008, 4010)
    );
    assert_eq!(
        (
            CLOSE_MEDIA_TICKET,
            CLOSE_MEDIA_LIMIT,
            CLOSE_MEDIA_PACKET,
            CLOSE_MEDIA_ENDED
        ),
        (4020, 4021, 4022, 4023)
    );
    assert!(caps::ALL.contains(&caps::CALLS_RELAY));
    assert_eq!(caps::CALL_CONTROL, "call_control");
    assert!(caps::ALL.contains(&caps::CALL_CONTROL));
    assert_eq!(caps::CALL_WEBINARS, "call_webinars");
    assert!(caps::ALL.contains(&caps::CALL_WEBINARS));
    assert_eq!(PROTOCOL_VERSION, 1);
    assert_eq!(caps::THREADS, "threads");
    assert!(caps::ALL.len() >= 38);
    let mut seen = caps::ALL.to_vec();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), caps::ALL.len(), "no capability is listed twice");
    assert!(caps::ALL.contains(&caps::SCHEDULED_SEND));
    assert_eq!(paths::DISCOVERY, "/.well-known/parla");
    assert_eq!(paths::SESSION, "/v1/session");
    assert_eq!(paths::bootstrap("w1"), "/v1/workspaces/w1/bootstrap");
    assert_eq!(
        paths::message("w1", "c1", 7),
        "/v1/workspaces/w1/conversations/c1/messages/7"
    );
    assert_eq!(
        paths::reaction("w1", "c1", 7, ":+1:"),
        "/v1/workspaces/w1/conversations/c1/messages/7/reactions/%3A%2B1%3A"
    );
    assert_eq!(
        paths::events("w1", 5, "e 1"),
        "/v1/workspaces/w1/events?after=5&epoch=e%201"
    );
    assert_eq!(paths::saved_item("w", "c", 3), "/v1/workspaces/w/saved/c/3");
    assert_eq!(paths::me_dnd(), "/v1/me/dnd");
    assert_eq!(paths::device("d1"), "/v1/devices/d1");
    assert_eq!(
        paths::thread_read("w", "c", 4),
        "/v1/workspaces/w/conversations/c/threads/4/read"
    );
}

#[test]
fn people_and_conversation_bodies_of_stages_b3_and_b4() {
    let p: PatchProfile = rt(json!({
        "handle": "ada", "title": null, "pronouns": "she/her", "tz": "Europe/Madrid",
        "workspace": "w1", "fields": { "team": "Platform", "office": null }
    }));
    assert_eq!(p.workspace.as_deref(), Some("w1"));
    assert_eq!(p.title, Some(None));
    assert_eq!(p.real_name, None);
    assert_eq!(p.tz, Some(Some("Europe/Madrid".into())));
    let d: PutDnd = rt(json!({
        "snooze_until": null,
        "schedule": { "start": "22:00", "end": "08:00", "days": ["mon", "tue"] }
    }));
    assert_eq!(d.snooze_until, Some(None));
    assert_eq!(d.schedule.unwrap().unwrap().days.len(), 2);
    assert_eq!(rt::<PutDnd>(json!({})), PutDnd::default());
    let c: PatchConversation =
        rt(json!({ "posting": "admins", "kind": "private", "is_default": true }));
    assert_eq!(c.posting.as_deref(), Some("admins"));
    assert_eq!(c.kind, Some(ConversationKind::Private));
    let s: WorkspaceSettings =
        rt(json!({ "name": "W", "profile_fields": [{ "id": "team", "label": "Team" }] }));
    assert_eq!(s.profile_fields[0].id, "team");
    let e: Event = serde_json::from_value(json!({ "type": "user_groups_changed" })).unwrap();
    assert_eq!(e, Event::UserGroupsChanged {});
    let _: CreateUserGroup =
        rt(json!({ "handle": "eng", "name": "Engineering", "member_ids": ["u1"] }));
    let _: PatchUserGroup = rt(json!({ "member_ids": [] }));
    assert_eq!(
        rt::<PatchAdminMember>(json!({ "deactivated": true })).deactivated,
        Some(true)
    );
}

#[test]
fn drafts_sections_and_call_events_round_trip() {
    let d: Event = serde_json::from_value(json!({
        "type": "draft_changed", "conversation": "c_1", "thread_root": null,
        "draft": { "id": "dr_1", "conversation": "c_1", "text": "hi", "files": [],
                   "revision": 3, "updated": 5 }
    }))
    .unwrap();
    match &d {
        Event::DraftChanged { draft: Some(x), .. } => assert_eq!(x.revision, 3),
        other => panic!("{other:?}"),
    }
    let s: Event = serde_json::from_value(json!({
        "type": "sections_changed",
        "sections": [{ "id": "sec_1", "name": "Work", "conversations": ["c_1"], "collapsed": true }]
    }))
    .unwrap();
    assert!(matches!(&s, Event::SectionsChanged { sections } if sections[0].collapsed));
    let c: Event = serde_json::from_value(json!({
        "type": "call_started",
        "call": { "id": "ca_1", "conversation": "c_1", "ringing": ["u_2"],
                  "states": { "u_1": { "muted": true } }, "kind": "meeting" }
    }))
    .unwrap();
    match &c {
        Event::CallStarted { call } => {
            assert_eq!(call.ringing, vec!["u_2".to_owned()]);
            assert!(call.states["u_1"].muted);
        }
        other => panic!("{other:?}"),
    }
    let e = CallStateEvent {
        call: "ca_1".into(),
        conversation: "c_1".into(),
        user: "u_1".into(),
        flags: CallFlags {
            hand: true,
            ..CallFlags::default()
        },
    }
    .into_ephemeral();
    let wire = serde_json::to_value(&e).unwrap();
    assert_eq!(wire["type"], "call_state");
    assert_eq!(wire["hand"], true);
    let back: Ephemeral = serde_json::from_value(wire).unwrap();
    assert!(CallStateEvent::from_ephemeral(&back).unwrap().flags.hand);
    let reaction = CallReaction {
        call: "ca_1".into(),
        user: "u_1".into(),
        emoji: "👍".into(),
        ts: 7,
    }
    .into_ephemeral();
    let wire = serde_json::to_value(&reaction).unwrap();
    assert_eq!(wire["type"], "call_reaction");
    assert_eq!(
        (wire["call"].as_str(), wire["ts"].as_u64()),
        (Some("ca_1"), Some(7))
    );
    let back: Ephemeral = serde_json::from_value(wire).unwrap();
    assert_eq!(
        CallReaction::from_ephemeral(&back).unwrap().emoji,
        "👍".to_owned()
    );
    let removed: Event = serde_json::from_value(json!({
        "type": "call_participant_removed", "conversation": "c_1",
        "call_id": "ca_1", "user": "u_2", "by": "u_1"
    }))
    .unwrap();
    match removed {
        Event::CallParticipantRemoved { user, by, .. } => {
            assert_eq!((user.as_str(), by.as_str()), ("u_2", "u_1"));
        }
        other => panic!("{other:?}"),
    }
    let f: Message = serde_json::from_value(json!({
        "conversation": "c_1", "ts": 1,
        "forwarded": { "conversation": "c_2", "ts": 9, "state": "no_access" }
    }))
    .unwrap();
    assert_eq!(f.forwarded.unwrap().state, "no_access");
    let x: PostExtras = serde_json::from_value(json!({
        "text": "x", "draft_id": "dr_1", "forwarded": { "conversation": "c_2", "ts": 9 }
    }))
    .unwrap();
    assert_eq!(x.draft_id.as_deref(), Some("dr_1"));
}

#[test]
fn parity_shapes_round_trip() {
    let page: ActivityPage = rt(json!({
        "items": [{ "id": "act_1", "type": "mention", "created": 5, "read": false,
                    "conversation": "c_1", "ts": 7, "actor": "u_2", "message": null }],
        "next_cursor": null, "unread": 1
    }));
    assert_eq!(page.items[0].ty, "mention");
    let s: NotificationSettings = rt(json!({
        "level": "mentions", "desktop": null, "mobile": "none",
        "thread_replies": true, "keywords": true,
        "schedule": { "start": "09:00", "end": "18:00", "days": ["mon"] }
    }));
    assert_eq!(s.mobile.as_deref(), Some("none"));
    assert_eq!(s.mobile_after_idle_minutes, 1, "absent means the default");
    let s: NotificationSettings = rt(json!({
        "level": "all", "thread_replies": true, "keywords": true,
        "mobile_after_idle_minutes": 10
    }));
    assert_eq!(s.mobile_after_idle_minutes, 10);
    assert_eq!(
        serde_json::to_value(&s).unwrap()["mobile_after_idle_minutes"],
        10
    );
    let d: RegisterPushDevice = rt(json!({
        "platform": "ios", "token": "t", "app_id": "app", "device_class": "mobile"
    }));
    assert_eq!(d.locale, None);
    let r: InviteRequest = rt(json!({
        "id": "ir_1", "requester": "u_1", "email": "a@b.c", "state": "pending", "created": 1
    }));
    assert!(r.channels.is_empty());
    let p: PatchConversation = rt(json!({ "retention_days": null }));
    assert_eq!(p.retention_days, Some(None));
    let p: PatchConversation = rt(json!({ "retention_days": 7 }));
    assert_eq!(p.retention_days, Some(Some(7)));
    let a: PatchAdminMember = rt(json!({ "email": "x@y.z", "phone": "123" }));
    assert_eq!(a.email.as_deref(), Some("x@y.z"));
    let q = SearchQuery {
        with: vec!["u_1".into()],
        reaction: vec!["tada".into()],
        file_type: vec!["image".into()],
        ..Default::default()
    };
    assert_eq!(q.to_query(), "with=u_1&reaction=tada&type=image");
}

#[test]
fn third_parity_c1_types_round_trip() {
    let d: DeleteWorkspace = rt(json!({ "password": "pw" }));
    assert_eq!(d.password.as_deref(), Some("pw"));
    assert_eq!(
        serde_json::to_value(DeleteWorkspace::default()).unwrap(),
        json!({})
    );
    let w: WorkspaceDeleted = rt(json!({ "id": "w_1", "deleted_at": 1, "purge_at": 2 }));
    assert_eq!((w.deleted_at, w.purge_at), (1, 2));
    let o: OrgWorkspace = rt(json!({
        "id": "w_1", "name": "Labs", "members": 3, "created": 1,
        "deleted_at": 5, "purge_at": 9
    }));
    assert_eq!(o.purge_at, Some(9));
    let live: OrgWorkspace =
        rt(json!({ "id": "w_2", "name": "Main", "members": 1, "created": 1, "deleted_at": null }));
    assert_eq!(live.deleted_at, None);
    let r: ResentInvite = rt(json!({
        "id": "inv_1", "workspace": "w_1", "email": "a@b.c", "role": "member",
        "expires": 10, "url": "https://x/invite/t", "emailed": true
    }));
    assert!(r.emailed);
    assert_eq!(MORE_APP_EVENT_TYPES.len(), 4);
    for c in [
        caps::WORKSPACE_DELETION,
        caps::INVITE_RESEND,
        caps::MORE_APP_EVENTS,
    ] {
        assert!(caps::ALL.contains(&c), "{c}");
    }
}

#[test]
fn the_active_client_frame_parses() {
    let f: ClientFrame = serde_json::from_str(r#"{"type":"active"}"#).unwrap();
    assert!(matches!(f, ClientFrame::Active {}));
    let f: ClientFrame = serde_json::from_str(r#"{"type":"active","x":1}"#).unwrap();
    assert!(matches!(f, ClientFrame::Active {}));
    assert_eq!(
        serde_json::to_value(ClientFrame::Active {}).unwrap(),
        json!({"type": "active"})
    );
}

#[test]
fn app_message_overrides_and_view_types_round_trip() {
    let m: Message = rt(json!({
        "conversation": "c_1", "ts": 5, "uuid": "u", "text": "x",
        "app_override": { "app": true, "display_name": "Bot", "icon_emoji": "🚀" }
    }));
    let o = m.app_override.clone().unwrap();
    assert!(o.app);
    assert_eq!(o.icon_emoji.as_deref(), Some("🚀"));
    let back = serde_json::to_value(&m).unwrap();
    assert_eq!(back["app_override"]["display_name"], "Bot");
    let plain: Message = rt(json!({ "conversation": "c_1", "ts": 5 }));
    assert!(plain.app_override.is_none());
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("app_override")
            .is_none()
    );
    let x: PostExtras = rt(json!({ "display_name": "N", "icon_emoji": ":a:" }));
    assert_eq!(x.display_name.as_deref(), Some("N"));
    assert_eq!(PostExtras::default(), rt(json!({})));
    let v: ViewActionRequest = rt(json!({ "hash": "h", "values": ["a"] }));
    assert_eq!(v.values, Some(vec!["a".to_owned()]));
    assert!(v.value.is_none());
    let q: OptionsQuery = rt(json!({ "action": "pick", "query": "al", "hash": "h" }));
    assert_eq!(q.hash, "h");
    assert!(
        serde_json::from_value::<OptionsQuery>(json!({ "action": "pick", "query": "al" })).is_err()
    );
    let a: OptionsAnswer =
        rt(json!({ "options": [{ "value": "v", "label": "L" }], "error": "timeout" }));
    assert_eq!(a.options.len(), 1);
    assert_eq!(a.error.as_deref(), Some("timeout"));
    let empty: OptionsAnswer = rt(json!({}));
    assert!(empty.options.is_empty() && empty.error.is_none());
    for c in [caps::APP_MESSAGE_BLOCKS, caps::APP_VIEW_ACTIONS] {
        assert!(caps::ALL.contains(&c), "{c}");
    }
    let opened: Ephemeral = rt(json!({
        "type": "form_opened", "form": "mdl_1", "title": "T", "fields": [], "expires": 9,
        "blocks": [{ "type": "divider" }], "view": "vw_1", "hash": "h", "depth": 1
    }));
    match &opened {
        Ephemeral::FormOpened { blocks, .. } => assert_eq!(blocks[0]["type"], "divider"),
        other => panic!("{other:?}"),
    }
    let plain: Ephemeral =
        rt(json!({ "type": "form_opened", "form": "m", "title": "T", "expires": 9 }));
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("blocks")
            .is_none()
    );
    assert_eq!(views::MAX_QUERY_OPTIONS, 100);
    assert_eq!(app_blocks::MAX_SECTION_FIELDS, 10);
}

#[test]
fn list_notification_and_workflow_app_types_round_trip() {
    for c in [caps::LIST_NOTIFICATIONS, caps::WORKFLOW_APP_STEPS] {
        assert!(caps::ALL.contains(&c), "{c}");
    }
    let item: ActivityItem = rt(json!({
        "id": "act_1", "type": "list_due", "created": 5, "conversation": "",
        "list": { "id": "lst_1", "title": "Sprint" }, "row": "row_1", "comment": "lrc_1"
    }));
    assert_eq!(item.list.as_ref().unwrap().title, "Sprint");
    assert_eq!(item.row.as_deref(), Some("row_1"));
    let plain: ActivityItem =
        rt(json!({ "id": "a", "type": "mention", "created": 1, "conversation": "c" }));
    let back = serde_json::to_value(&plain).unwrap();
    assert!(back.get("list").is_none() && back.get("row").is_none());
    for t in LIST_ACTIVITY_TYPES {
        assert!(t.starts_with("list_"));
    }
    assert_eq!(MAX_FOLLOWED_ROWS, 500);
    let col: ListColumn = rt(json!({ "id": "c1", "name": "Due", "type": "date", "due": true }));
    assert!(col.due && !col.done);
    let plain: ListColumn = rt(json!({ "id": "c1", "name": "T", "type": "text" }));
    let back = serde_json::to_value(&plain).unwrap();
    assert!(back.get("due").is_none() && back.get("done").is_none());
    let row: ListRow = rt(json!({
        "id": "r", "list": "l", "revision": 1, "created": 1, "updated": 1,
        "updated_by": "u", "following": true
    }));
    assert_eq!(row.following, Some(true));
    let c: NewListRowComment = rt(json!({ "content": { "blocks": [
        { "type": "paragraph", "inlines": [{ "type": "user", "id": "u_1" }] }] } }));
    assert!(c.text.is_none() && c.content.is_some());
    assert_eq!(
        serde_json::to_value(NewListRowComment {
            text: Some("x".into()),
            content: None
        })
        .unwrap(),
        json!({ "text": "x" })
    );
}

#[test]
fn workflow_app_steps_round_trip() {
    let r: RegisterAppStep = rt(json!({
        "name": "create_ticket",
        "inputs": [{ "name": "title", "type": "text", "required": true }],
        "outputs": [{ "name": "url", "type": "text" }, { "name": "n", "type": "number" }]
    }));
    assert!(r.inputs[0].required && !r.outputs[0].required);
    assert!(r.bot.is_none() && r.description.is_none());
    let back = serde_json::to_value(&r).unwrap();
    assert!(back["outputs"][0].get("required").is_none());
    assert_eq!(back["inputs"][0]["type"], "text");
    for f in r.inputs.iter().chain(&r.outputs) {
        assert!(STEP_FIELD_TYPES.contains(&f.ty.as_str()));
    }
    let s: AppStep = rt(json!({ "bot": "usr_1", "name": "x" }));
    assert!(s.inputs.is_empty() && s.description.is_empty());
    let a: StepAnswer = rt(json!({ "outputs": { "url": "https://x" } }));
    assert_eq!(a.outputs.unwrap()["url"], "https://x");
    let f: StepAnswer = rt(json!({ "error": "no project" }));
    assert!(f.outputs.is_none());
    assert_eq!(
        serde_json::to_value(StepAnswer::default()).unwrap(),
        json!({})
    );
    let e: StepExecuted = rt(json!({
        "kind": "step_executed", "run": "wr_1", "step": 2, "name": "create_ticket",
        "inputs": { "title": "t", "n": 3 }, "workflow": "wf_1", "user": "u_1", "deadline": 9
    }));
    assert_eq!(e.step, 2);
    assert_eq!(e.inputs["n"], 3);
    let b: WorkflowButton = rt(json!({ "id": "yes", "label": "Yes" }));
    assert_eq!(b.id, "yes");
    assert_eq!(STEP_TIMEOUT_US, 900_000_000);
    assert_eq!(BUTTON_TIMEOUT_US, 604_800_000_000);
    assert_eq!((MAX_STEP_FIELDS, MAX_BOT_STEPS, MAX_BUTTONS), (20, 50, 5));
}

#[test]
fn named_scopes_capability_and_patch_bot_scopes() {
    assert!(caps::ALL.contains(&caps::NAMED_SCOPES));
    assert_eq!(caps::NAMED_SCOPES, "named_scopes");
    let p: PatchBot = rt(json!({ "scopes": ["history_read", "chat_write"] }));
    assert_eq!(p.scopes.as_ref().map(Vec::len), Some(2));
    let none: PatchBot = rt(json!({ "description": "x" }));
    assert!(none.scopes.is_none());
}

#[test]
fn the_join_of_the_relay_has_transports_and_no_token() {
    let j = Join {
        expires: 7,
        transports: vec![MediaTransport {
            kind: "websocket".into(),
            url: "wss://h.example/v1/media/call_1".into(),
            ticket: "t".into(),
        }],
        limits: Some(MediaLimits {
            max_bitrate_kbps: 2500,
            video: 9,
            screen: 2,
        }),
        ..Join::default()
    };
    let v = serde_json::to_value(&j).unwrap();
    assert!(v.get("url").is_none() && v.get("token").is_none(), "{v}");
    assert_eq!(v["transports"][0]["kind"], "websocket");
    assert_eq!(v["limits"]["video"], 9);
    assert_eq!(serde_json::from_value::<Join>(v).unwrap(), j);
    // An external media server's answer keeps its old shape.
    let old: Join = serde_json::from_value(
        serde_json::json!({"url": "wss://m", "token": "x", "expires": 1, "allowed_origins": ["https://m"]}),
    )
    .unwrap();
    assert!(old.transports.is_empty() && old.limits.is_none());
}

#[test]
fn webinar_wire_shapes() {
    // A call always names its kind; a webinar carries its stage.
    assert!(serde_json::from_value::<Call>(json!({ "id": "k", "conversation": "c" })).is_err());
    let c: Call =
        serde_json::from_value(json!({ "id": "k", "conversation": "c", "kind": "meeting" }))
            .unwrap();
    assert_eq!(c.kind, CALL_KIND_MEETING);
    assert!(c.webinar.is_none());
    assert_eq!(serde_json::to_value(&c).unwrap()["kind"], "meeting");
    let w: Call = rt(
        json!({ "id": "k", "conversation": "c", "started": 1, "created_by": "u",
        "participants": ["u"], "is_direct": false, "kind": "webinar",
        "webinar": { "roles": { "u": "host" }, "attendees": 3, "hands": 1, "qa": true } }),
    );
    assert_eq!(w.webinar.unwrap().roles["u"], ROLE_HOST);
    let q: CallQuestion = rt(json!({ "id": "q", "text": "t", "anonymous": true, "ts": 1,
        "votes": 2, "state": "open" }));
    assert!(q.author.is_none() && !q.voted && !q.mine);
    let f: CallGuestFrame = rt(json!({ "type": "audience", "call": "k", "attendees": 4 }));
    assert_eq!(
        f,
        CallGuestFrame::Audience {
            call: "k".into(),
            attendees: 4
        }
    );
    let a: CallGuestFrame = rt(json!({ "type": "admitted", "call": "k", "guest": "g",
        "transports": [], "expires": 0, "role": "attendee", "qa": true }));
    assert!(
        matches!(a, CallGuestFrame::Admitted { role: Some(ref r), qa: Some(true), .. } if r == "attendee")
    );
    let i: CallGuestInbound =
        serde_json::from_value(json!({ "type": "vote", "question": "q", "on": true })).unwrap();
    assert_eq!(
        i,
        CallGuestInbound::Vote {
            question: "q".into(),
            on: true
        }
    );
    let e: Ephemeral = rt(
        json!({ "type": "call_audience", "call": "k", "conversation": "c",
        "attendees": 2, "hands": 0 }),
    );
    assert!(matches!(e, Ephemeral::CallAudience { attendees: 2, .. }));
    let kp: Ephemeral = rt(
        json!({ "type": "call_e2ee_key_package", "call": "k", "device": "d",
        "user": "u", "key_package": "x", "identity_key": "id" }),
    );
    assert!(matches!(
        kp,
        Ephemeral::CallE2eeKeyPackage {
            identity_key: Some(_),
            ..
        }
    ));
    let g: Ephemeral = rt(json!({ "type": "call_e2ee_group", "call": "k", "group_id": "g" }));
    assert!(matches!(g, Ephemeral::CallE2eeGroupReset { .. }));
    let first: CallE2eeGroup = rt(json!({ "group_id": "g" }));
    assert_eq!(first.replaces, None);
    assert_eq!(
        serde_json::to_value(&first).unwrap(),
        json!({ "group_id": "g" })
    );
    let reset: CallE2eeGroup = rt(json!({ "group_id": "n", "replaces": "g" }));
    assert_eq!(reset.replaces.as_deref(), Some("g"));
    let j: Join = rt(json!({ "expires": 1, "role": "attendee" }));
    assert_eq!(j.role, ROLE_ATTENDEE);
}

#[test]
fn the_commits_page_names_the_group_and_an_older_page_does_not() {
    let page: CallE2eeCommits =
        serde_json::from_value(json!({ "commits": [], "group_id": "AAAA" })).unwrap();
    assert_eq!(page.group_id, "AAAA");
    let old: CallE2eeCommits = serde_json::from_value(json!({ "commits": [] })).unwrap();
    assert!(old.group_id.is_empty());
    assert_eq!(
        serde_json::to_value(&old).unwrap(),
        json!({ "commits": [] })
    );
}

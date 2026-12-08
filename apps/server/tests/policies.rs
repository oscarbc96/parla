//! The policy object resolved per user from the role and the
//! workspace settings, enforced on every route with `detail.policy`.

use crate::common;

use common::adm::*;
use common::auth::{clock, start, start_clocked};
use common::convs_people::{SEC, collect_events, has, of, types};
use common::http::{broadcast_inline, rich};
use parla_protocol::{DurableEvent, ErrorCode, Event};
use serde_json::json;

fn policy_of(e: &parla_protocol::ErrorBody) -> &str {
    e.error.detail["policy"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn defaults_follow_the_role() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let pa = a.bootstrap().await.policies;
    let pb = b.bootstrap().await.policies;
    for k in [
        "create_channel",
        "create_private",
        "invite",
        "archive",
        "add_emoji",
        "use_broadcast",
        "pin",
        "post",
        "upload",
        "edit_own",
    ] {
        assert!(pa.can(k) && pb.can(k), "{k}");
    }
    for k in [
        "manage_user_groups",
        "create_webhooks",
        "invite_workspace",
        "delete_any",
        "manage_workspace",
    ] {
        assert!(pa.can(k), "admin {k}");
        assert!(!pb.can(k), "member {k}");
    }
    assert_eq!(pb.edit_window_s, None);
    assert_eq!(pb.delete_own, Some(true));
}

#[tokio::test]
async fn only_admins_change_the_settings_and_every_member_sees_them() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    b.patch_settings(&json!({ "permissions": { "pin": "admins" } }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    for bad in [
        json!({ "permissions": { "pin": "everyone" } }),
        json!({ "permissions": { "fly": "members" } }),
        json!({ "permissions": "all" }),
        json!({ "edit_window_minutes": 0 }),
        json!({ "edit_window_minutes": "soon" }),
        json!({ "edit_own": "yes" }),
        json!({ "retention_days": 0 }),
    ] {
        a.patch_settings(&bad)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    let s = a
        .patch_settings(&json!({ "permissions": { "pin": "admins", "add_emoji": "owners" } }))
        .await;
    s.expect(200);
    assert_eq!(s.json()["permissions"]["pin"], "admins");
    assert_eq!(b.settings().await["permissions"]["add_emoji"], "owners");
    assert_eq!(b.settings().await["permissions"]["archive"], "members");
}

#[tokio::test]
async fn a_change_reaches_every_socket_with_that_users_policies() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let mut ea = a.live().await;
    let mut eb = b.live().await;
    a.set_perm("create_channel", "admins").await;
    // Each socket is read until the event arrives, not for a quiet window.
    let changed = |e: &[DurableEvent]| has(e, "policies_changed");
    let seen = collect_events(&mut eb, changed).await;
    let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
        unreachable!()
    };
    assert!(!policies.can("create_channel"), "bob lost it");
    let seen = collect_events(&mut ea, changed).await;
    let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
        unreachable!()
    };
    assert!(policies.can("create_channel"), "alice keeps it");
    assert!(!b.bootstrap().await.policies.can("create_channel"));
    // A change that moves no policy sends none: a later post is read up to,
    // and a socket delivers in order, so nothing of the change is missed.
    a.patch_settings(&json!({ "description": "hi" }))
        .await
        .expect(200);
    let g = a.conversation("general").await;
    let mark = a.post(&g.id, "after the change").await.ts;
    let seen = collect_events(&mut eb, |e| {
        e.iter()
            .any(|e| matches!(&e.event, Event::MessagePosted { message } if message.ts == mark))
    })
    .await;
    assert!(
        seen.iter()
            .any(|e| matches!(&e.event, Event::MessagePosted { message } if message.ts == mark)),
        "the post after the change never arrived: {:?}",
        types(&seen)
    );
    assert!(!types(&seen).contains(&"policies_changed".to_owned()));
    // Replay after a reconnect carries the same event.
    let mut again = b.events(Some(0), None).await;
    again.hello().await;
    assert!(
        types(&collect_events(&mut again, changed).await).contains(&"policies_changed".to_owned())
    );
}

#[tokio::test]
async fn creating_channels_and_private_channels() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    a.set_perm("create_channel", "admins").await;
    let e = b
        .post_json(
            &b.wpath("/conversations"),
            &json!({"kind": "channel", "name": "one"}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "create_channel");
    // Private channels are their own policy.
    b.create_channel("two", "private", &[]).await;
    a.set_perm("create_private", "admins").await;
    let e = b
        .post_json(
            &b.wpath("/conversations"),
            &json!({"kind": "private", "name": "three"}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "create_private");
    a.create_channel("one", "channel", &[]).await;
    a.set_perm("create_channel", "members").await;
    b.create_channel("four", "channel", &[]).await;
}

#[tokio::test]
async fn inviting_to_a_private_channel() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let carol = uid(&srv, "carol");
    let p = b.create_channel("secret", "private", &[]).await;
    a.set_perm("invite", "admins").await;
    let e = b
        .post_json(
            &b.wpath(&format!("/conversations/{}/members", p.id)),
            &json!({ "user_ids": [carol] }),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "invite");
    a.set_perm("invite", "members").await;
    b.post_json(
        &b.wpath(&format!("/conversations/{}/members", p.id)),
        &json!({ "user_ids": [carol] }),
    )
    .await
    .expect(200);
}

#[tokio::test]
async fn archiving() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c1 = b.create_channel("mine", "channel", &[]).await;
    a.set_perm("archive", "admins").await;
    let e = b
        .patch_conv(&c1.id, &json!({ "is_archived": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "archive");
    a.patch_conv(&c1.id, &json!({ "is_archived": true }))
        .await
        .expect(200);
    a.set_perm("archive", "members").await;
    b.patch_conv(&c1.id, &json!({ "is_archived": false }))
        .await
        .expect(200);
}

#[tokio::test]
async fn user_groups_emoji_pins_and_broadcast() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let m = a.post(&g.id, "pin me").await;

    // User groups: admins by default.
    let group = json!({ "handle": "eng", "name": "Eng", "member_ids": [] });
    let e = b
        .post_json(&b.wpath("/user-groups"), &group)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "manage_user_groups");
    a.set_perm("manage_user_groups", "members").await;
    b.post_json(&b.wpath("/user-groups"), &group)
        .await
        .expect(201);

    // Custom emoji.
    a.set_perm("add_emoji", "admins").await;
    let e = b
        .post_json(
            &b.wpath("/emoji"),
            &json!({ "name": "wow", "alias_for": "tada" }),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "add_emoji");

    // Pins.
    a.set_perm("pin", "admins").await;
    let e = b
        .put_json(
            &b.wpath(&format!("/conversations/{}/pins/{}", g.id, m.ts)),
            &json!({}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "pin");
    a.put_json(
        &a.wpath(&format!("/conversations/{}/pins/{}", g.id, m.ts)),
        &json!({}),
    )
    .await
    .expect(204);

    // @channel and friends.
    a.set_perm("use_broadcast", "admins").await;
    let body = rich(json!([broadcast_inline("channel")]));
    let e = b
        .post_resp(&g.id, &body)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "use_broadcast");
    a.post_resp(&g.id, &body).await.expect(201);
}

#[tokio::test]
async fn inviting_to_the_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let body = json!({ "role": "member" });
    let e = b
        .post_json(&b.wpath("/admin/invites"), &body)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "invite_workspace");
    a.set_perm("invite_workspace", "members").await;
    b.post_json(&b.wpath("/admin/invites"), &body)
        .await
        .expect(201);
    // Plain members only; listing and revoking stay with admins.
    b.post_json(&b.wpath("/admin/invites"), &json!({ "role": "admin" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.get(&b.wpath("/admin/invites"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn editing_and_deleting_own_messages() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    let m = b.post(&g.id, "first").await;
    a.patch_settings(&json!({ "edit_own": false }))
        .await
        .expect(200);
    assert!(!b.bootstrap().await.policies.can("edit_own"));
    let e = b
        .edit_resp(&g.id, m.ts, &json!({ "text": "second" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "edit_own");
    a.patch_settings(&json!({ "edit_own": true, "delete_own": false }))
        .await
        .expect(200);
    b.edit_resp(&g.id, m.ts, &json!({ "text": "second" }))
        .await
        .expect(200);
    assert_eq!(b.bootstrap().await.policies.delete_own, Some(false));
    let e = b
        .delete_message(&g.id, m.ts)
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "delete_own");
    // Admins still delete anything.
    a.delete_message(&g.id, m.ts).await.expect(204);
}

#[tokio::test]
async fn the_edit_window_is_in_minutes() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let g = a.conversation("general").await;
    a.patch_settings(&json!({ "edit_window_minutes": 5 }))
        .await
        .expect(200);
    assert_eq!(b.bootstrap().await.policies.edit_window_s, Some(300));
    let m = b.post(&g.id, "typo").await;
    srv.advance(&c, 299);
    b.edit_resp(&g.id, m.ts, &json!({ "text": "fixed" }))
        .await
        .expect(200);
    srv.advance(&c, 2);
    b.edit_resp(&g.id, m.ts, &json!({ "text": "late" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Clearing the window lifts the limit.
    a.patch_settings(&json!({ "edit_window_minutes": null }))
        .await
        .expect(200);
    b.edit_resp(&g.id, m.ts, &json!({ "text": "late" }))
        .await
        .expect(200);
    let _ = SEC;
}

#[tokio::test]
async fn retention_is_a_policy_value() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    a.patch_settings(&json!({ "retention_days": 30 }))
        .await
        .expect(200);
    assert_eq!(b.bootstrap().await.policies.retention_days, Some(30));
    assert_eq!(b.settings().await["retention_days"], 30);
    a.patch_settings(&json!({ "retention_days": null }))
        .await
        .expect(200);
    assert_eq!(b.bootstrap().await.policies.retention_days, None);
}

#[tokio::test]
async fn owner_only_levels_exclude_admins() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let bob = uid(&srv, "bob");
    a.patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(200);
    a.set_perm("create_channel", "owners").await;
    assert!(!b.bootstrap().await.policies.can("create_channel"));
    assert!(a.bootstrap().await.policies.can("create_channel"));
    b.post_json(
        &b.wpath("/conversations"),
        &json!({"kind": "channel", "name": "nope"}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
}

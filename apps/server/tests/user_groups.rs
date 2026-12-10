//! User groups: details, default channels, disabling a group, posting
//! rights through groups, and who may manage them.

use test_support as common;

use common::accounts::PW;
use common::auth::*;
use common::convs_people::types;
use common::http::rich;
use protocol::ErrorCode;
use serde_json::{Value, json};

#[tokio::test]
async fn user_groups_have_details_default_channels_and_can_be_disabled() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let team = a.create_channel("team", "channel", &[]).await;
    let secret = a.create_channel("inner", "private", &[]).await;
    let r = a
        .wpost(
            "/user-groups",
            &json!({
                "handle": "dev", "name": "Developers", "description": "The builders",
                "default_conversation_ids": [team.id, secret.id]
            }),
        )
        .await;
    r.expect(201);
    let g = r.json();
    let gid = g["id"].as_str().unwrap().to_owned();
    assert_eq!(g["description"], "The builders");
    assert_eq!(g["default_conversation_ids"], json!([team.id, secret.id]));
    assert!(g.get("disabled").is_none());
    // Joining the group joins its default channels; the people involved are told.
    let mut ev = b.live().await;
    a.wpost(
        &format!("/user-groups/{gid}/members"),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect(200);
    assert!(a.members_of(&team.id).await.contains(&b.user_id));
    assert!(a.members_of(&secret.id).await.contains(&b.user_id));
    let seen = ev.settle().await;
    assert!(types(&seen).contains(&"conversation_updated".to_owned()));
    // Replacing the membership does too; leaving the group keeps the channels.
    a.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "member_ids": [c.user_id] }),
    )
    .await
    .expect(200);
    assert!(a.members_of(&team.id).await.contains(&c.user_id));
    assert!(a.members_of(&team.id).await.contains(&b.user_id));
    // Details change; bounds hold.
    let r = a
        .wpatch(
            &format!("/user-groups/{gid}"),
            &json!({ "description": "New", "default_conversation_ids": [team.id] }),
        )
        .await
        .expect(200)
        .json();
    assert_eq!(r["description"], "New");
    assert_eq!(r["default_conversation_ids"], json!([team.id]));
    a.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "description": "x".repeat(501) }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    a.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "default_conversation_ids": ["c_nope"] }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let dm = a.dm_with(&b).await;
    a.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "default_conversation_ids": [dm] }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    let many: Vec<String> = (0..21).map(|n| format!("c_{n}")).collect();
    a.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "default_conversation_ids": many }),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    // A disabled group cannot be mentioned; enabling restores it.
    let mention = || rich(json!([{ "type": "user_group", "id": gid }]));
    a.post_resp(&team.id, &mention()).await.expect(201);
    let r = a
        .wpatch(&format!("/user-groups/{gid}"), &json!({ "disabled": true }))
        .await
        .expect(200)
        .json();
    assert_eq!(r["disabled"], true);
    let list = a.wget("/user-groups").await.expect(200).json();
    assert_eq!(list["items"][0]["disabled"], true);
    a.post_resp(&team.id, &mention())
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "disabled": false }),
    )
    .await
    .expect(200);
    a.post_resp(&team.id, &mention()).await.expect(201);
    // Deleting a default channel drops it from the group.
    a.delete(&a.wpath(&format!("/conversations/{}", team.id)))
        .await
        .expect(204);
    let list = a.wget("/user-groups").await.expect(200).json();
    assert!(list["items"][0].get("default_conversation_ids").is_none());
}

#[tokio::test]
async fn user_group_default_channels_do_not_open_private_channels() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.set_perm("manage_user_groups", "members").await;
    let hidden = a.create_channel("hidden", "private", &[]).await;
    let refused = |s: u16| matches!(s, 403 | 404);
    // A private channel the member is not in cannot be a default.
    let r = b
        .wpost(
            "/user-groups",
            &json!({ "handle": "sneak", "name": "Sneak", "member_ids": [b.user_id],
                     "default_conversation_ids": [hidden.id] }),
        )
        .await;
    assert!(refused(r.status), "create: {}", r.status);
    assert!(!a.members_of(&hidden.id).await.contains(&b.user_id));
    let g = b
        .wpost(
            "/user-groups",
            &json!({ "handle": "plain", "name": "Plain", "member_ids": [b.user_id] }),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    let r = b
        .wpatch(
            &format!("/user-groups/{gid}"),
            &json!({ "default_conversation_ids": [hidden.id] }),
        )
        .await;
    assert!(refused(r.status), "patch: {}", r.status);
    // A private channel the member is in, while the invite policy is for
    // admins: adding people to it is not theirs to give away.
    let mine = a.create_channel("mine", "private", &[&b.user_id]).await;
    a.set_perm("invite", "admins").await;
    let r = b
        .wpatch(
            &format!("/user-groups/{gid}"),
            &json!({ "default_conversation_ids": [mine.id] }),
        )
        .await;
    assert!(refused(r.status), "no invite policy: {}", r.status);
    a.set_perm("invite", "members").await;
    b.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "default_conversation_ids": [mine.id] }),
    )
    .await
    .expect(200);
    // Adding people to a group that has private defaults needs the same right.
    let r = c
        .wpost(
            &format!("/user-groups/{gid}/members"),
            &json!({ "user_ids": [c.user_id] }),
        )
        .await;
    assert!(
        refused(r.status),
        "not in the private default: {}",
        r.status
    );
    assert!(!a.members_of(&mine.id).await.contains(&c.user_id));
    a.set_perm("invite", "admins").await;
    let r = b
        .wpost(
            &format!("/user-groups/{gid}/members"),
            &json!({ "user_ids": [c.user_id] }),
        )
        .await;
    assert!(refused(r.status), "add to private defaults: {}", r.status);
    assert!(!a.members_of(&mine.id).await.contains(&c.user_id));
    a.set_perm("invite", "members").await;
    // A group with a private default made by an admin: a member who is not in
    // that channel cannot add people to it.
    let g2 = a
        .wpost(
            "/user-groups",
            &json!({ "handle": "inner", "name": "Inner", "default_conversation_ids": [hidden.id] }),
        )
        .await
        .expect(201)
        .json();
    let g2id = g2["id"].as_str().unwrap().to_owned();
    let r = b
        .wpost(
            &format!("/user-groups/{g2id}/members"),
            &json!({ "user_ids": [c.user_id] }),
        )
        .await;
    assert!(refused(r.status), "foreign private default: {}", r.status);
    assert!(!a.members_of(&hidden.id).await.contains(&c.user_id));
    // Joining a group named in a posting list grants posting: whoever may
    // not manage that channel cannot hand it out.
    let ann = a
        .create_channel("ann", "channel", &[&b.user_id, &c.user_id])
        .await;
    a.patch_conv(
        &ann.id,
        &json!({ "posting": "list", "posting_users": [], "posting_groups": [gid] }),
    )
    .await
    .expect(200);
    a.patch_settings(&json!({ "permissions": { "invite": "members" } }))
        .await
        .expect(200);
    b.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "default_conversation_ids": [] }),
    )
    .await
    .expect(200);
    let r = b
        .wpost(
            &format!("/user-groups/{gid}/members"),
            &json!({ "user_ids": [c.user_id] }),
        )
        .await;
    assert_eq!(r.status, 403, "posting group: {}", r.status);
    c.post_resp(&ann.id, &json!({ "text": "hi" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn a_disabled_user_group_grants_no_posting_right() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    let ch = a
        .create_channel("listed", "channel", &[&b.user_id, &c.user_id])
        .await;
    let g = a
        .wpost(
            "/user-groups",
            &json!({ "handle": "writers", "name": "Writers", "member_ids": [c.user_id] }),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    a.patch_conv(
        &ch.id,
        &json!({ "posting": "list", "posting_users": [], "posting_groups": [gid] }),
    )
    .await
    .expect(200);
    c.post(&ch.id, "by group").await;
    a.wpatch(&format!("/user-groups/{gid}"), &json!({ "disabled": true }))
        .await
        .expect(200);
    c.post_resp(&ch.id, &json!({ "text": "now no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn a_user_group_shows_only_default_channels_the_viewer_can_see() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let team = a.create_channel("team", "channel", &[]).await;
    let secret = a.create_channel("inner", "private", &[]).await;
    a.wpost(
        "/user-groups",
        &json!({ "handle": "dev", "name": "Dev",
                 "default_conversation_ids": [team.id, secret.id] }),
    )
    .await
    .expect(201);
    let seen = |v: Value| {
        v["items"][0]["default_conversation_ids"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(seen(a.wget("/user-groups").await.json()).len(), 2);
    let theirs = seen(b.wget("/user-groups").await.expect(200).json());
    assert_eq!(theirs, vec![json!(team.id)], "{theirs:?}");
}

#[tokio::test]
async fn a_disabled_group_does_not_join_new_members_to_its_channels() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    let ch = a.create_channel("defaults", "channel", &[]).await;
    let g = a
        .wpost(
            "/user-groups",
            &json!({ "handle": "team", "name": "Team", "disabled": true,
                     "default_conversation_ids": [ch.id] }),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    a.wpost(
        &format!("/user-groups/{gid}/members"),
        &json!({ "user_ids": [b.user_id] }),
    )
    .await
    .expect(200);
    assert!(!a.members_of(&ch.id).await.contains(&b.user_id));
}

#[tokio::test]
async fn re_enabling_a_group_needs_the_right_to_hand_out_its_posting_rights() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.set_perm("manage_user_groups", "members").await;
    let ann = a
        .create_channel("ann", "channel", &[&b.user_id, &c.user_id])
        .await;
    let g = a
        .wpost(
            "/user-groups",
            &json!({ "handle": "writers", "name": "Writers", "member_ids": [c.user_id],
                     "disabled": true }),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    a.patch_conv(
        &ann.id,
        &json!({ "posting": "list", "posting_users": [], "posting_groups": [gid] }),
    )
    .await
    .expect(200);
    // Bob does not manage `ann`: he cannot hand its posting right back.
    let r = b
        .wpatch(
            &format!("/user-groups/{gid}"),
            &json!({ "disabled": false }),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.status);
    c.post_resp(&ann.id, &json!({ "text": "no" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // The channel's manager may.
    a.wpatch(
        &format!("/user-groups/{gid}"),
        &json!({ "disabled": false }),
    )
    .await
    .expect(200);
    c.post(&ann.id, "yes").await;
}

#[tokio::test]
async fn an_admin_token_without_the_admin_scope_does_not_get_admin_rights_over_groups() {
    let srv = start().await;
    let (a, b, c) = (
        srv.client("alice").await,
        srv.client("bob").await,
        srv.client("carol").await,
    );
    a.set_perm("manage_user_groups", "members").await;
    // Bob manages `ann`; alice (an admin) does not.
    let ann = b
        .create_channel("ann", "channel", &[&a.user_id, &c.user_id])
        .await;
    let g = b
        .wpost(
            "/user-groups",
            &json!({ "handle": "writers", "name": "Writers" }),
        )
        .await
        .expect(201)
        .json();
    let gid = g["id"].as_str().unwrap().to_owned();
    b.patch_conv(
        &ann.id,
        &json!({ "posting": "list", "posting_users": [], "posting_groups": [gid] }),
    )
    .await
    .expect(200);
    give_password(&srv, "alice", PW);
    let mut req = auth_req();
    req.scope = "chat".into();
    let q = browser_to_redirect(&srv, "alice", PW, None, &req).await;
    let signed = Signed::from(&exchange(&srv, &q["code"], &req.pkce.verifier, &req.redirect).await);
    assert!(!signed.scope.contains("admin"), "{}", signed.scope);
    let chat_only = signed.client(&srv).await;
    let r = chat_only
        .wpost(
            &format!("/user-groups/{gid}/members"),
            &json!({ "user_ids": [c.user_id] }),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.status);
    // The same person with the admin scope may.
    a.wpost(
        &format!("/user-groups/{gid}/members"),
        &json!({ "user_ids": [c.user_id] }),
    )
    .await
    .expect(200);
}

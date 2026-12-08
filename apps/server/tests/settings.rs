//! Workspace and organisation settings (protocol 11).

use crate::common;

use common::adm::pat_client;
use common::auth::{GOOD_PASSWORD, give_password, sign_in, start};
use common::convs_people::{of, types};
use common::policy_of;
use parla_protocol::{ErrorCode, Event, MessageKind};
use parla_server::store::{NewUser, sql};
use serde_json::json;

#[tokio::test]
async fn get_returns_every_setting_with_its_default() {
    let srv = start().await;
    let b = srv.client("bob").await;
    let s = b.settings().await;
    assert_eq!(s["name"], "Demo");
    assert_eq!(s["description"], "");
    assert_eq!(s["join_leave_messages"], true);
    assert_eq!(s["display_name_guidelines"], false);
    assert_eq!(s["edit_own"], true);
    assert_eq!(s["delete_own"], true);
    assert!(s["edit_window_minutes"].is_null());
    assert!(s["retention_days"].is_null());
    assert!(s["default_tz"].is_null());
    assert!(s["icon_url"].is_null());
    assert_eq!(s["open_signup"], false);
    assert_eq!(s["allowed_email_domains"], json!([]));
    assert_eq!(s["default_channels"], json!([]));
    assert_eq!(s["permissions"]["create_webhooks"], "admins");
    assert_eq!(s["permissions"]["create_channel"], "members");
    assert_eq!(s["profile_fields"], json!([]));
}

#[tokio::test]
async fn every_field_round_trips() {
    let srv = start().await;
    // Sign-up limited to domains needs email to check the address.
    srv.state.auth.set_mailer(std::sync::Arc::new(
        parla_server::auth::CapturingMailer::default(),
    ));
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let r = a
        .patch_settings(&json!({
            "name": "Acme HQ",
            "description": "Where we talk.",
            "display_name_guidelines": true,
            "default_tz": "Europe/Madrid",
            "join_leave_messages": false,
            "allowed_email_domains": ["Example.org", "mail.example.com"],
            "open_signup": true,
            "edit_window_minutes": 15,
            "retention_days": 90,
            "profile_fields": [{ "id": "team", "label": "Team" }],
        }))
        .await;
    r.expect(200);
    let s = b.settings().await;
    assert_eq!(s["name"], "Acme HQ");
    assert_eq!(s["description"], "Where we talk.");
    assert_eq!(s["display_name_guidelines"], true);
    assert_eq!(s["default_tz"], "Europe/Madrid");
    assert_eq!(s["join_leave_messages"], false);
    assert_eq!(
        s["allowed_email_domains"],
        json!(["example.org", "mail.example.com"])
    );
    assert_eq!(s["open_signup"], true);
    assert_eq!(s["edit_window_minutes"], 15);
    assert_eq!(s["retention_days"], 90);
    assert_eq!(s["profile_fields"][0]["id"], "team");
    // Sign-up reads the same values.
    let st = srv.storage();
    assert_eq!(
        sql(&*st).auth_setting("signup_domains").unwrap().as_deref(),
        Some("example.org,mail.example.com")
    );
    assert_eq!(
        sql(&*st).auth_setting("signup").unwrap().as_deref(),
        Some("open")
    );
    assert_eq!(b.bootstrap().await.workspace.name, "Acme HQ");
    // Absent fields stay; null clears the clearable ones.
    a.patch_settings(&json!({ "edit_window_minutes": null, "default_tz": null }))
        .await
        .expect(200);
    let s = a.settings().await;
    assert!(s["edit_window_minutes"].is_null() && s["default_tz"].is_null());
    assert_eq!(s["name"], "Acme HQ");
}

#[tokio::test]
async fn bad_values_are_refused_and_change_nothing() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let g = a.conversation("general").await;
    let private = a.conversation("leads").await;
    for bad in [
        json!({ "name": "   " }),
        json!({ "description": "x".repeat(1001) }),
        json!({ "default_tz": "Mars/Base" }),
        json!({ "allowed_email_domains": ["not a domain"] }),
        json!({ "allowed_email_domains": "example.org" }),
        json!({ "default_channels": ["c_nope"] }),
        json!({ "default_channels": [private.id] }),
        json!({ "join_leave_messages": "no" }),
        json!({ "icon_file": 7 }),
        json!({ "icon_file": "f_missing" }),
        json!([1, 2]),
    ] {
        a.patch_settings(&bad)
            .await
            .expect_error(400, ErrorCode::InvalidRequest);
    }
    // A failing patch is atomic: the valid name did not stick.
    a.patch_settings(&json!({ "name": "Nope", "default_tz": "Mars/Base" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    assert_eq!(a.settings().await["name"], "Demo");
    let _ = g;
}

#[tokio::test]
async fn a_new_name_description_or_icon_sends_workspace_updated() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let mut eb = b.live().await;
    a.patch_settings(&json!({ "name": "Renamed" }))
        .await
        .expect(200);
    let seen = eb.settle().await;
    let Event::WorkspaceUpdated { workspace } = of(&seen, "workspace_updated")[0] else {
        unreachable!()
    };
    assert_eq!(workspace.name, "Renamed");
    assert_eq!(of(&seen, "workspace_updated").len(), 1);

    a.patch_settings(&json!({ "description": "About us" }))
        .await
        .expect(200);
    assert_eq!(of(&eb.settle().await, "workspace_updated").len(), 1);
    // The same value again sends nothing.
    a.patch_settings(&json!({ "description": "About us", "name": "Renamed" }))
        .await
        .expect(200);
    assert!(!types(&eb.settle().await).contains(&"workspace_updated".to_owned()));

    // The icon is one of the admin's own uploaded files.
    let png = common::files_search::png(16, 16);
    let t: parla_protocol::UploadTicket = a
        .create_file_resp("icon.png", "image/png", png.len(), None)
        .await
        .expect(201)
        .typed();
    a.put_bytes(&t, png).await.expect(204);
    a.complete_resp(&t.file.id).await.expect(200);
    b.patch_settings(&json!({ "icon_file": t.file.id }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let r = a.patch_settings(&json!({ "icon_file": t.file.id })).await;
    r.expect(200);
    let url = r.json()["icon_url"].as_str().unwrap().to_owned();
    assert!(url.contains(&t.file.id));
    let seen = eb.settle().await;
    let Event::WorkspaceUpdated { workspace } = of(&seen, "workspace_updated")[0] else {
        unreachable!()
    };
    assert_eq!(workspace.icon_url.as_deref(), Some(url.as_str()));
    assert_eq!(
        b.bootstrap().await.workspace.icon_url.as_deref(),
        Some(url.as_str())
    );
    let s: parla_protocol::Session = b.get("/v1/session").await.expect(200).typed();
    assert_eq!(s.workspaces[0].icon_url.as_deref(), Some(url.as_str()));
    // Clearing it.
    a.patch_settings(&json!({ "icon_file": null }))
        .await
        .expect(200);
    assert!(b.bootstrap().await.workspace.icon_url.is_none());
}

#[tokio::test]
async fn default_channels_are_joined_by_new_members() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let ch = a.create_channel("welcome", "channel", &[]).await;
    a.patch_settings(&json!({ "default_channels": [ch.id] }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["default_channels"], json!([ch.id]));
    let st = srv.storage();
    let join = |handle: &str| {
        let u = st
            .create_user(NewUser {
                handle: handle.into(),
                email: Some(format!("{handle}@example.org")),
                display_name: handle.into(),
                ..NewUser::default()
            })
            .unwrap();
        st.add_workspace_member(&a.ws, &u.id, "member").unwrap();
        st.list_conversations(&a.ws, &u.id)
            .unwrap()
            .into_iter()
            .map(|c| c.id)
            .collect::<Vec<_>>()
    };
    assert!(
        join("dave").contains(&ch.id),
        "a new member joins the default channel"
    );
    // Replacing the list drops the old default.
    let other = a.create_channel("other", "channel", &[]).await;
    a.patch_settings(&json!({ "default_channels": [other.id] }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["default_channels"], json!([other.id]));
    a.patch_settings(&json!({ "default_channels": [] }))
        .await
        .expect(200);
    assert_eq!(a.settings().await["default_channels"], json!([]));
    let erin = join("erin");
    assert!(!erin.contains(&ch.id) && !erin.contains(&other.id));
}

#[tokio::test]
async fn join_and_leave_messages_follow_the_toggle() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let ch = a.create_channel("lobby", "channel", &[]).await;
    let count_system = |c: &common::http::Client, id: String| {
        let c = c.clone();
        async move {
            c.history(&id, "")
                .await
                .messages
                .iter()
                .filter(|m| m.kind == MessageKind::System)
                .count()
        }
    };
    let before = count_system(&a, ch.id.clone()).await;
    b.post_json(
        &b.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    assert_eq!(count_system(&a, ch.id.clone()).await, before + 1);

    a.patch_settings(&json!({ "join_leave_messages": false }))
        .await
        .expect(200);
    b.post_json(
        &b.wpath(&format!("/conversations/{}/leave", ch.id)),
        &json!({}),
    )
    .await
    .expect(204);
    b.post_json(
        &b.wpath(&format!("/conversations/{}/join", ch.id)),
        &json!({}),
    )
    .await
    .expect(200);
    assert_eq!(
        count_system(&a, ch.id.clone()).await,
        before + 1,
        "no new ones"
    );
}

#[tokio::test]
async fn members_may_read_but_not_change() {
    let srv = start().await;
    let b = srv.client("bob").await;
    b.get(&b.wpath("/settings")).await.expect(200);
    b.patch_settings(&json!({ "name": "Mine" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(b.settings().await["name"], "Demo");
    // A read-only token cannot read admin settings changes either.
    let a = srv.client("alice").await;
    let (r, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    r.get(&r.wpath("/settings")).await.expect(200);
    r.patch_settings(&json!({ "name": "x" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn display_real_names_is_a_workspace_setting_clients_read() {
    let srv = start().await;
    let (a, b) = (srv.client("alice").await, srv.client("bob").await);
    assert_eq!(b.settings().await["display_real_names"], false);
    b.patch_settings(&json!({"display_real_names": true}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_settings(&json!({"display_real_names": 1}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_settings(&json!({"display_real_names": true}))
        .await
        .expect(200);
    assert_eq!(b.settings().await["display_real_names"], true);
    // The server does not rewrite names.
    let m = b.bootstrap().await;
    let me = m.members.iter().find(|x| x.id == a.user_id).unwrap();
    assert!(!me.display_name.is_empty());
}

#[tokio::test]
async fn the_workspace_can_lock_name_and_email_changes_for_members() {
    let srv = start().await;
    give_password(&srv, "bob", GOOD_PASSWORD);
    give_password(&srv, "alice", GOOD_PASSWORD);
    let _mail = srv.mailer();
    let a = srv.client("alice").await;
    let bob = sign_in(&srv, "bob", GOOD_PASSWORD).await;
    let b = bob.client(&srv).await;
    let s = a.settings().await;
    assert_eq!(s["members_edit_names"], true);
    assert_eq!(s["members_edit_email"], true);
    b.patch_settings(&json!({"members_edit_names": false}))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_settings(&json!({"members_edit_names": false, "members_edit_email": false}))
        .await
        .expect(200);
    for body in [
        json!({"display_name": "Bobby"}),
        json!({"real_name": "Robert"}),
    ] {
        let e = b
            .patch_json("/v1/me/profile", &body)
            .await
            .expect_error(403, ErrorCode::Forbidden);
        assert_eq!(policy_of(&e), "members_edit_names");
    }
    // Other fields stay open.
    b.patch_json("/v1/me/profile", &json!({"title": "Builder"}))
        .await
        .expect(200);
    let e = b
        .post_json(
            "/v1/me/email",
            &json!({"email": "bob-x@example.org", "password": GOOD_PASSWORD}),
        )
        .await
        .expect_error(403, ErrorCode::Forbidden);
    assert_eq!(policy_of(&e), "members_edit_email");
    // Administrators are exempt, and may still edit a member.
    let asi = sign_in(&srv, "alice", GOOD_PASSWORD).await;
    let ac = asi.client(&srv).await;
    ac.patch_json("/v1/me/profile", &json!({"display_name": "Alice A"}))
        .await
        .expect(200);
    a.patch_member(&bob.user_id, &json!({"display_name": "Bobby"}))
        .await
        .expect(200);
    // Unlocking restores the rights.
    a.patch_settings(&json!({"members_edit_names": true, "members_edit_email": true}))
        .await
        .expect(200);
    b.patch_json("/v1/me/profile", &json!({"display_name": "Rob"}))
        .await
        .expect(200);
}

#[tokio::test]
async fn only_organisation_owners_read_the_organisation_settings() {
    let srv = start().await;
    let b = srv.client("bob").await;
    b.get("/v1/admin/org")
        .await
        .expect_error(403, ErrorCode::Forbidden);
    srv.client("alice")
        .await
        .get("/v1/admin/org")
        .await
        .expect(200);
}

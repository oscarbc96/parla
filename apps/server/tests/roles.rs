//! Roles, the primary owner, ownership transfer, leaving.

use test_support as common;

use common::adm::*;
use common::auth::start;
use common::convs_people::{of, types};
use protocol::{ErrorCode, Event};
use serde_json::json;

#[tokio::test]
async fn an_owner_promotes_and_demotes_admins_and_the_events_say_so() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let bob = uid(&srv, "bob");
    assert!(!b.bootstrap().await.policies.can("manage_workspace"));
    let mut bob_ev = b.live().await;
    let mut carol_ev = c.live().await;

    let r = a.patch_member(&bob, &json!({ "role": "admin" })).await;
    r.expect(200);
    assert_eq!(r.json()["role"], "admin");

    // Everybody learns the new role; bob also gets his refreshed policies.
    let seen = carol_ev.settle().await;
    let members = of(&seen, "member_updated");
    assert_eq!(members.len(), 1);
    let Event::MemberUpdated { member } = members[0] else {
        unreachable!()
    };
    assert_eq!(
        (member.id.as_str(), member.role.as_str()),
        (bob.as_str(), "admin")
    );
    assert!(!types(&seen).contains(&"policies_changed".to_owned()));
    let seen = bob_ev.settle().await;
    let pol = of(&seen, "policies_changed");
    assert_eq!(pol.len(), 1);
    let Event::PoliciesChanged { policies } = pol[0] else {
        unreachable!()
    };
    assert!(policies.can("manage_workspace"));
    assert!(policies.can("delete_any"));
    assert!(b.bootstrap().await.policies.can("manage_workspace"));
    b.get(&b.wpath("/admin/members")).await.expect(200);

    // Demoting takes it away again.
    a.patch_member(&bob, &json!({ "role": "member" }))
        .await
        .expect(200);
    let seen = bob_ev.settle().await;
    let Event::PoliciesChanged { policies } = of(&seen, "policies_changed")[0] else {
        unreachable!()
    };
    assert!(!policies.can("manage_workspace"));
    b.get(&b.wpath("/admin/members"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn admins_manage_members_and_guests_only() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (bob, carol, alice) = (uid(&srv, "bob"), uid(&srv, "carol"), uid(&srv, "alice"));
    a.patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(200);
    // Admins make members and guests, in both directions.
    b.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    b.patch_member(&carol, &json!({ "role": "member" }))
        .await
        .expect(200);
    // They cannot make admins or touch owners.
    b.patch_member(&carol, &json!({ "role": "admin" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.patch_member(&alice, &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&carol, &json!({ "role": "admin" }))
        .await
        .expect(200);
    let c = srv.client("carol").await;
    // One admin cannot demote another.
    b.patch_member(&carol, &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // A member cannot do any of it.
    c.patch_member(&bob, &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&carol, &json!({ "role": "member" }))
        .await
        .expect(200);
    c.patch_member(&bob, &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn validation_and_unknown_members() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let bob = uid(&srv, "bob");
    a.patch_member(&bob, &json!({ "role": "emperor" }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_member(&bob, &json!({}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_member("u_nobody", &json!({ "role": "member" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // A change to the role someone already has is a no-op.
    a.patch_member(&bob, &json!({ "role": "member" }))
        .await
        .expect(200);
}

#[tokio::test]
async fn nobody_demotes_or_deactivates_the_primary_owner() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (alice, bob) = (uid(&srv, "alice"), uid(&srv, "bob"));
    // The primary owner may make another owner.
    a.patch_member(&bob, &json!({ "role": "owner" }))
        .await
        .expect(200);
    let list = a.get(&a.wpath("/admin/members")).await.json();
    let me = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(alice))
        .unwrap();
    assert_eq!(me["primary_owner"], true);
    // The second owner cannot touch the first.
    b.patch_member(&alice, &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.patch_member(&alice, &json!({ "role": "admin" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.patch_member(&alice, &json!({ "deactivated": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.delete(&b.wpath(&format!("/admin/members/{alice}")))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Nor can the primary owner demote themselves.
    a.patch_member(&alice, &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // Only the primary owner changes owners.
    let carol = uid(&srv, "carol");
    b.patch_member(&carol, &json!({ "role": "owner" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.patch_member(&bob, &json!({ "role": "member" }))
        .await
        .expect(200);
}

#[tokio::test]
async fn ownership_transfers_to_an_active_member() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let (alice, bob, carol) = (uid(&srv, "alice"), uid(&srv, "bob"), uid(&srv, "carol"));
    let path = a.wpath("/admin/transfer-ownership");
    // Only the primary owner transfers; not to themselves, not to a guest.
    c.post_json(
        &c.wpath("/admin/transfer-ownership"),
        &json!({ "user_id": carol }),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
    a.post_json(&path, &json!({ "user_id": alice }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.post_json(&path, &json!({ "user_id": carol }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.post_json(&path, &json!({ "user_id": "u_nobody" }))
        .await
        .expect_error(404, ErrorCode::NotFound);

    let mut bob_ev = b.live().await;
    a.post_json(&path, &json!({ "user_id": bob }))
        .await
        .expect(204);
    let seen = bob_ev.settle().await;
    assert!(types(&seen).contains(&"policies_changed".to_owned()));
    // Bob is the primary owner now; Alice stays an owner.
    let list = b.get(&b.wpath("/admin/members")).await.json();
    let flag = |id: &str| {
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["id"] == json!(id))
            .map(|m| (m["role"].clone(), m["primary_owner"].clone()))
            .unwrap()
    };
    assert_eq!(flag(&bob), (json!("owner"), json!(true)));
    assert_eq!(flag(&alice), (json!("owner"), json!(false)));
    // Alice is an ordinary owner now: she cannot make owners.
    a.patch_member(&carol, &json!({ "role": "member" }))
        .await
        .expect(200);
    a.patch_member(&carol, &json!({ "role": "owner" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    // An organisation owner is out of reach of a workspace owner who is not
    // one, the primary owner included.
    b.patch_member(&alice, &json!({ "role": "member" }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn the_last_owner_cannot_leave_and_the_primary_owner_must_transfer_first() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let bob = uid(&srv, "bob");
    a.post_json(&a.wpath("/leave"), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    a.patch_member(&bob, &json!({ "role": "owner" }))
        .await
        .expect(200);
    // Two owners, but Alice is the primary one.
    a.post_json(&a.wpath("/leave"), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    a.post_json(
        &a.wpath("/admin/transfer-ownership"),
        &json!({ "user_id": bob }),
    )
    .await
    .expect(204);
    let mut ev = a.live().await;
    a.post_json(&a.wpath("/leave"), &json!({}))
        .await
        .expect(204);
    assert_eq!(ev.close_code().await, Some(4003));
    a.get(&a.wpath("/bootstrap"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // Bob is now the only owner.
    b.post_json(&b.wpath("/leave"), &json!({}))
        .await
        .expect_error(409, ErrorCode::Conflict);
    // A member may leave; the others see the member go.
    let c = srv.client("carol").await;
    let mut bob_ev = b.live().await;
    c.post_json(&c.wpath("/leave"), &json!({}))
        .await
        .expect(204);
    let seen = bob_ev.settle().await;
    let Event::MemberUpdated { member } = of(&seen, "member_updated")[0] else {
        unreachable!()
    };
    assert!(member.deleted);
    assert!(
        !b.members_of(&b.conversation("general").await.id)
            .await
            .contains(&uid(&srv, "carol"))
    );
}

#[tokio::test]
async fn guests_get_no_privileged_policies() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let c = srv.client("carol").await;
    let carol = uid(&srv, "carol");
    a.set_perm("create_channel", "members").await;
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    let p = c.bootstrap().await.policies;
    for k in [
        "create_channel",
        "create_private",
        "invite",
        "pin",
        "use_broadcast",
        "add_emoji",
    ] {
        assert!(!p.can(k), "a guest may not {k}");
    }
    c.post_json(
        &c.wpath("/conversations"),
        &json!({"kind": "channel", "name": "g"}),
    )
    .await
    .expect_error(403, ErrorCode::Forbidden);
}

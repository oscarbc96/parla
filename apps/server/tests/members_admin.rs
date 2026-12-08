//! Member management, guest expiry, removal, the overview, the pending
//! invites and the member list as CSV.

use crate::common;

use common::adm::*;
use common::auth::*;
use common::convs_people::{SEC, T0, of, types};
use common::waits::until_some_within_a_minute;
use parla_protocol::{ErrorCode, Event};
use parla_server::store::sql;
use serde_json::{Value, json};

fn ids(v: &Value) -> Vec<String> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn the_list_filters_by_role_status_and_query_and_pages() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (bob, carol, alice) = (uid(&srv, "bob"), uid(&srv, "carol"), uid(&srv, "alice"));
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(&bob, &json!({ "deactivated": true }))
        .await
        .expect(200);

    let all = a.get(&a.wpath("/admin/members")).await.json();
    assert_eq!(ids(&all).len(), 3);
    assert!(all["next_cursor"].is_null());
    let row = all["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == json!(bob))
        .unwrap();
    assert_eq!(row["status"], "deactivated");
    assert_eq!(row["email"], "bob@example.org");
    assert!(row["joined"].as_u64().is_some());

    let get = |q: &str| {
        let a = a.clone();
        let q = q.to_owned();
        async move { a.get(&a.wpath(&format!("/admin/members?{q}"))).await.json() }
    };
    assert_eq!(ids(&get("role=guest").await), vec![carol.clone()]);
    assert_eq!(ids(&get("role=owner").await), vec![alice.clone()]);
    assert_eq!(ids(&get("status=deactivated").await), vec![bob.clone()]);
    let active = ids(&get("status=active").await);
    assert!(active.contains(&alice) && active.contains(&carol) && !active.contains(&bob));
    assert_eq!(ids(&get("query=CAR").await), vec![carol.clone()]);
    assert_eq!(ids(&get("query=bob%40example").await), vec![bob.clone()]);
    assert_eq!(ids(&get("query=zzz").await), Vec::<String>::new());

    // Paging by cursor visits everyone once, in join order.
    let p1 = get("limit=2").await;
    assert_eq!(ids(&p1).len(), 2);
    let cur = p1["next_cursor"].as_str().unwrap().to_owned();
    let p2 = get(&format!("limit=2&cursor={cur}")).await;
    assert_eq!(ids(&p2).len(), 1);
    assert!(p2["next_cursor"].is_null());
    let mut seen = ids(&p1);
    seen.extend(ids(&p2));
    seen.sort();
    let mut want = vec![alice, bob, carol];
    want.sort();
    assert_eq!(seen, want);

    a.get(&a.wpath("/admin/members?role=emperor"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.get(&a.wpath("/admin/members?status=maybe"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.get(&a.wpath("/admin/members?cursor=junk"))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    // Members cannot list.
    let b = srv.client("carol").await;
    b.get(&b.wpath("/admin/members"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn deactivating_and_reactivating_send_events_and_revoke_access() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let bob = uid(&srv, "bob");
    let mut ec = c.live().await;
    let mut eb = b.live().await;
    let r = a.patch_member(&bob, &json!({ "deactivated": true })).await;
    r.expect(200);
    assert_eq!(r.json()["deleted"], true);
    let seen = ec.settle().await;
    let Event::MemberUpdated { member } = of(&seen, "member_updated")[0] else {
        unreachable!()
    };
    assert!(member.deleted);
    b.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    let _ = eb.close_code().await;
    a.patch_member(&bob, &json!({ "deactivated": false }))
        .await
        .expect(200);
    let seen = ec.settle().await;
    let Event::MemberUpdated { member } = of(&seen, "member_updated")[0] else {
        unreachable!()
    };
    assert!(!member.deleted);
    b.get("/v1/session").await.expect(200);
    // Not yourself.
    a.patch_member(&uid(&srv, "alice"), &json!({ "deactivated": true }))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn a_guest_expiry_ends_the_membership_at_the_next_request() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let g = srv.client("carol").await;
    let b = srv.client("bob").await;
    let carol = uid(&srv, "carol");
    // Only guests expire; the date must lie ahead.
    a.patch_member(&carol, &json!({ "guest_expires": T0 + 3600 * SEC }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(&carol, &json!({ "guest_expires": T0 - SEC }))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let r = a
        .patch_member(&carol, &json!({ "guest_expires": T0 + 3600 * SEC }))
        .await;
    r.expect(200);
    let list = a.get(&a.wpath("/admin/members?role=guest")).await.json();
    assert_eq!(list["items"][0]["guest_expires"], json!(T0 + 3600 * SEC));

    srv.advance(&c, 3599);
    g.get(&g.wpath("/bootstrap")).await.expect(200);
    let mut eb = b.live().await;
    srv.advance(&c, 2);
    // The guest is out at once, whoever looks: their own next request ends
    // the membership (their only one, so the request is refused as revoked).
    g.get(&g.wpath("/bootstrap"))
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    g.post_resp("c_any", &json!({ "text": "x" }))
        .await
        .expect_error(404, ErrorCode::NotFound);
    // The others hear of it, and the member list no longer shows the guest.
    let list = a.get(&a.wpath("/admin/members")).await.json();
    assert!(!ids(&list).contains(&carol));
    let seen = eb.settle().await;
    let Event::MemberUpdated { member } = of(&seen, "member_updated")[0] else {
        unreachable!()
    };
    assert!(member.deleted);
    let general = a.conversation("general").await;
    assert!(!a.members_of(&general.id).await.contains(&carol));

    // Clearing the date keeps a guest for good.
    a.patch_member(&uid(&srv, "bob"), &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(
        &uid(&srv, "bob"),
        &json!({ "guest_expires": T0 + 10_000 * SEC }),
    )
    .await
    .expect(200);
    a.patch_member(&uid(&srv, "bob"), &json!({ "guest_expires": null }))
        .await
        .expect(200);
    srv.advance(&c, 20_000);
    b.get(&b.wpath("/bootstrap")).await.expect(200);
    // Becoming a member clears the date too.
    a.patch_member(
        &uid(&srv, "bob"),
        &json!({ "guest_expires": c.now_us() + 100 * SEC }),
    )
    .await
    .expect(200);
    a.patch_member(&uid(&srv, "bob"), &json!({ "role": "member" }))
        .await
        .expect(200);
    srv.advance(&c, 200);
    b.get(&b.wpath("/bootstrap")).await.expect(200);
}

#[tokio::test]
async fn removing_a_member_closes_their_socket_and_hides_the_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let c = srv.client("carol").await;
    let (bob, alice) = (uid(&srv, "bob"), uid(&srv, "alice"));
    let general = a.conversation("general").await;
    assert!(a.members_of(&general.id).await.contains(&bob));
    let mut eb = b.live().await;
    let mut ec = c.live().await;
    a.delete(&a.wpath(&format!("/admin/members/{bob}")))
        .await
        .expect(204);
    assert_eq!(eb.close_code().await, Some(4003));
    let seen = ec.settle().await;
    let Event::MemberUpdated { member } = of(&seen, "member_updated")[0] else {
        unreachable!()
    };
    assert!(member.deleted && member.id == bob);
    assert!(types(&seen).contains(&"conversation_updated".to_owned()));
    // The workspace does not exist for Bob any more; his token still works.
    b.get(&b.wpath("/bootstrap"))
        .await
        .expect_error(404, ErrorCode::NotFound);
    b.get(&b.wpath(&format!("/conversations/{}/messages", general.id)))
        .await
        .expect_error(404, ErrorCode::NotFound);
    let s: parla_protocol::Session = b.get("/v1/session").await.expect(200).typed();
    assert!(s.workspaces.is_empty());
    assert!(!a.members_of(&general.id).await.contains(&bob));
    let list = a.get(&a.wpath("/admin/members")).await.json();
    assert!(!ids(&list).contains(&bob));
    // Not twice, not yourself, not an owner, not as a member.
    a.delete(&a.wpath(&format!("/admin/members/{bob}")))
        .await
        .expect_error(404, ErrorCode::NotFound);
    a.delete(&a.wpath(&format!("/admin/members/{alice}")))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    c.delete(&c.wpath(&format!("/admin/members/{alice}")))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn admins_cannot_remove_admins_or_owners() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (bob, carol, alice) = (uid(&srv, "bob"), uid(&srv, "carol"), uid(&srv, "alice"));
    a.patch_member(&bob, &json!({ "role": "admin" }))
        .await
        .expect(200);
    a.patch_member(&carol, &json!({ "role": "admin" }))
        .await
        .expect(200);
    b.delete(&b.wpath(&format!("/admin/members/{carol}")))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    b.delete(&b.wpath(&format!("/admin/members/{alice}")))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    a.delete(&a.wpath(&format!("/admin/members/{carol}")))
        .await
        .expect(204);
}

#[tokio::test]
async fn the_overview_counts_and_lists_pending_invites() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let b = srv.client("bob").await;
    let (bob, carol) = (uid(&srv, "bob"), uid(&srv, "carol"));
    let g = a.conversation("general").await;
    a.post(&g.id, "one").await;
    a.post(&g.id, "two").await;
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(&bob, &json!({ "deactivated": true }))
        .await
        .expect(200);
    a.create_channel("extra", "channel", &[]).await;

    let o0 = a.get(&a.wpath("/admin/overview")).await.json();
    assert_eq!(o0["members"], 2);
    assert_eq!(o0["deactivated"], 1);
    assert_eq!(o0["guests"], 1);
    assert_eq!(o0["conversations"], 4);
    assert_eq!(o0["archived_conversations"], 0);
    assert!(o0["messages"].as_u64().unwrap() >= 2);
    assert_eq!(o0["pending_invites"], 0);
    assert!(o0["storage"]["bytes_used"].is_number());

    let inv = a
        .post_json(
            &a.wpath("/admin/invites"),
            &json!({ "email": "new@example.org" }),
        )
        .await;
    inv.expect(201);
    let id = inv.json()["id"].as_str().unwrap().to_owned();
    assert_eq!(
        a.get(&a.wpath("/admin/overview")).await.json()["pending_invites"],
        1
    );
    let list = a.get(&a.wpath("/admin/invites")).await.json();
    assert_eq!(list["items"][0]["email"], "new@example.org");
    a.delete(&a.wpath(&format!("/admin/invites/{id}")))
        .await
        .expect(204);
    assert_eq!(
        a.get(&a.wpath("/admin/overview")).await.json()["pending_invites"],
        0
    );

    let c2 = srv.client("carol").await;
    c2.get(&c2.wpath("/admin/overview"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let _ = b;
}

fn csv_rows(body: &str) -> Vec<Vec<String>> {
    // The test data has no quotes or newlines inside cells except the ones
    // asserted on separately, so a plain split is enough here.
    body.lines()
        .map(|l| l.split(',').map(str::to_owned).collect())
        .collect()
}

#[tokio::test]
async fn an_admin_exports_the_member_list_as_csv_safe_from_formulas() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let (bob, carol) = (user_id(&srv, "bob"), user_id(&srv, "carol"));
    a.patch_member(&bob, &json!({ "display_name": "=1+1" }))
        .await
        .expect(200);
    parla_server::store::sql(&*srv.storage())
        .create_account(&a.ws, common::new_user("emma"), "x")
        .unwrap();
    a.patch_member(&carol, &json!({ "display_name": "+SUM(A1)" }))
        .await
        .expect(200);
    a.patch_member(&user_id(&srv, "alice"), &json!({ "display_name": "@home" }))
        .await
        .expect(200);
    let r = a.get(&a.wpath("/admin/members.csv")).await;
    r.expect(200);
    let h = |n: &str| {
        r.headers
            .get(n)
            .map(|v| v.to_str().unwrap().to_owned())
            .unwrap_or_default()
    };
    assert!(h("content-type").starts_with("text/csv"));
    assert!(h("content-disposition").contains("members.csv"));
    let body = String::from_utf8(r.body.clone()).unwrap();
    let rows = csv_rows(&body);
    assert_eq!(
        rows[0],
        [
            "id",
            "handle",
            "display_name",
            "email",
            "role",
            "status",
            "joined",
            "guest_expires",
            "guest_kind"
        ]
    );
    assert_eq!(rows.len(), 5, "{body}");
    let by = |h: &str| rows.iter().find(|r| r[1] == h).unwrap().clone();
    assert_eq!(by("bob")[2], "'=1+1", "a formula is defused");
    assert_eq!(
        by("emma")[3],
        "emma@example.org",
        "admins see the email column"
    );
    assert_eq!(by("carol")[2], "'+SUM(A1)");
    assert_eq!(by("alice")[2], "'@home");
    assert_eq!(by("alice")[4], "owner");
    // Filters apply.
    let only = a.get(&a.wpath("/admin/members.csv?role=owner")).await;
    only.expect(200);
    assert_eq!(
        csv_rows(&String::from_utf8(only.body.clone()).unwrap()).len(),
        2
    );
    // Members and narrow tokens may not.
    srv.client("bob")
        .await
        .get(&a.wpath("/admin/members.csv"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
    let (narrow, _) = pat_client(
        &srv,
        &a,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    narrow
        .get(&a.wpath("/admin/members.csv"))
        .await
        .expect_error(403, ErrorCode::Forbidden);
}

#[tokio::test]
async fn the_member_csv_streams_every_page_of_a_large_workspace() {
    let srv = start().await;
    let a = srv.client("alice").await;
    let st = srv.storage();
    for n in 0..450 {
        parla_server::store::sql(&*st)
            .create_account(&a.ws, common::new_user(&format!("bulk{n}")), "x")
            .unwrap();
    }
    let r = a.get(&a.wpath("/admin/members.csv")).await;
    r.expect(200);
    let body = String::from_utf8(r.body.clone()).unwrap();
    let rows = csv_rows(&body);
    assert_eq!(rows.len(), 1 + 453);
    let mut ids: Vec<&String> = rows[1..].iter().map(|r| &r[0]).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 453, "no row twice, none missing");
}

fn join_form<'a>(csrf: &'a str, handle: &'a str, email: &'a str) -> Vec<(&'static str, &'a str)> {
    vec![
        ("csrf", csrf),
        ("handle", handle),
        ("display_name", "New Person"),
        ("email", email),
        ("password", "newcomer passphrase"),
    ]
}

#[tokio::test]
async fn a_guest_invite_sets_when_the_account_ends_and_a_job_ends_it() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let wp = a.wpath("/admin/invites");
    // Only a guest invite has an expiry, and it lies ahead.
    a.post_json(
        &wp,
        &json!({"role": "member", "guest_expires": T0 + 3600 * SEC}),
    )
    .await
    .expect_error(400, ErrorCode::InvalidRequest);
    a.post_json(&wp, &json!({"role": "guest", "guest_expires": T0 - SEC}))
        .await
        .expect_error(400, ErrorCode::InvalidRequest);
    let exp = T0 + 3600 * SEC;
    let r = a
        .post_json(&wp, &json!({"role": "guest", "guest_expires": exp}))
        .await
        .expect(201)
        .json();
    assert_eq!(r["guest_expires"], json!(exp));
    let path = r["url"].as_str().unwrap().replacen(&srv.base, "", 1);
    let mut b = Browser::new(&srv);
    let p = b.get(&path).await;
    let p = b
        .post(
            &path,
            &join_form(&p.csrf(), "visitor", "visitor@example.org"),
        )
        .await;
    assert_eq!(p.status, 200, "{}", p.body);
    let store = srv.storage();
    let st = sql(&*store);
    let uid = st.find_user_by_login("visitor").unwrap().unwrap().id;
    assert_eq!(st.member_expiry(&a.ws, &uid).unwrap(), Some(exp));
    // A job is armed for the moment; nothing polls.
    assert_eq!(st.jobs_of_kind("guest_expire").unwrap(), 1);
    srv.advance(&clk, 3599);
    assert_eq!(st.member_expiry(&a.ws, &uid).unwrap(), Some(exp));
    srv.advance(&clk, 2);
    // The job removes the guest and then finishes its own row (a second
    // write); wait for both, since the handler's row delete lands after the
    // membership delete.
    until_some_within_a_minute(|| async {
        (st.member_expiry(&a.ws, &uid).unwrap().is_none()
            && st.jobs_of_kind("guest_expire").unwrap() == 0)
            .then_some(())
    })
    .await;
    assert_eq!(st.jobs_of_kind("guest_expire").unwrap(), 0);
}

#[tokio::test]
async fn an_admin_edit_of_a_guest_expiry_arms_the_job_too() {
    let clk = clock();
    let srv = start_clocked(clk.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let target = common::adm::uid(&srv, "carol");
    a.patch_member(&target, &json!({"role": "guest"}))
        .await
        .expect(200);
    a.patch_member(&target, &json!({"guest_expires": T0 + 600 * SEC}))
        .await
        .expect(200);
    let store = srv.storage();
    let st = sql(&*store);
    assert_eq!(st.jobs_of_kind("guest_expire").unwrap(), 1);
    // Clearing the date takes the job away.
    a.patch_member(&target, &json!({"guest_expires": null}))
        .await
        .expect(200);
    assert_eq!(st.jobs_of_kind("guest_expire").unwrap(), 0);
}

#[tokio::test]
async fn an_expired_guest_is_refused_at_once_without_an_admin_call() {
    let c = clock();
    let srv = start_clocked(c.clone(), |_| {}).await;
    let a = srv.client("alice").await;
    let g = srv.client("carol").await;
    let carol = uid(&srv, "carol");
    a.patch_member(&carol, &json!({ "role": "guest" }))
        .await
        .expect(200);
    a.patch_member(
        &carol,
        &json!({ "guest_expires": c.now_us() + 3600 * 1_000_000 }),
    )
    .await
    .expect(200);
    let (pat, _) = pat_client(
        &srv,
        &g,
        &crate::common::sc::of(&[crate::common::sc::READS]),
    )
    .await;
    let mut sock = pat.live().await;
    pat.get("/v1/session").await.expect(200);
    srv.advance(&c, 7200);
    // No administration call: the next request of the guest ends their access.
    pat.get("/v1/session")
        .await
        .expect_error(401, ErrorCode::TokenRevoked);
    assert_eq!(sock.close_code().await, Some(4003));
    assert!(
        !sql(&*srv.storage())
            .is_workspace_member(&a.ws, &carol)
            .unwrap()
    );
    let _ = SEC;
}

//! User groups: loaded once per bootstrap, kept bounded, persisted, and a
//! mention of a group the user belongs to counts as a mention of them.

use std::sync::Arc;

use domain::notify::{NotifyContext, decide};
use domain::test_support::{FakeProvider, cid, conv, msg, uid};
use domain::{
    Bootstrap, ChatProvider as _, Effect, Input, MAX_GROUP_MEMBERS, MAX_USER_GROUPS, Mention,
    Message, PersistOp, ProviderEvent, UserGroup, WorkspaceState, reduce,
};
use futures::executor::block_on;
use settings::{DesktopNotifications, NotificationSettings, WorkspaceKey};

fn group(id: &str, handle: &str, members: u32, mine: bool) -> UserGroup {
    UserGroup {
        id: id.into(),
        handle: handle.into(),
        name: format!("{handle} team").into(),
        member_count: members,
        is_member: mine,
        description: "".into(),
    }
}

fn boot() -> Bootstrap {
    Bootstrap {
        self_user: uid("me"),
        workspace_name: Arc::from("W"),
        conversations: vec![conv("c1", "general")],
        members: vec![],
    }
}

fn state(groups: bool) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    s.caps.user_groups = groups;
    s
}

fn mentioning(mut m: Message, x: Mention) -> Message {
    m.mentions = Arc::from([x]);
    m
}

#[test]
fn bootstrap_fetches_user_groups_only_when_supported() {
    let mut s = state(false);
    let fx = reduce(&mut s, Input::Bootstrapped(boot()));
    assert!(!fx.iter().any(|e| matches!(e, Effect::FetchUserGroups)));
    let mut s = state(true);
    let fx = reduce(&mut s, Input::Bootstrapped(boot()));
    assert!(fx.iter().any(|e| matches!(e, Effect::FetchUserGroups)));
}

#[test]
fn loaded_groups_replace_the_set_are_bounded_and_persisted() {
    let mut s = state(true);
    reduce(
        &mut s,
        Input::UserGroupsLoaded(vec![group("S0", "old", 1, false)]),
    );
    let many: Vec<_> = (0..MAX_USER_GROUPS + 5)
        .map(|i| group(&format!("S{i:05}"), &format!("g{i:05}"), 2, false))
        .collect();
    let fx = reduce(&mut s, Input::UserGroupsLoaded(many));
    assert_eq!(s.user_groups.len(), MAX_USER_GROUPS);
    assert!(!s.user_groups.contains_key("S0"), "the set is replaced");
    let persisted = fx.iter().find_map(|e| match e {
        Effect::Persist(PersistOp::UserGroups(g)) => Some(g.len()),
        _ => None,
    });
    assert_eq!(persisted, Some(MAX_USER_GROUPS));
}

#[test]
fn cached_groups_paint_without_persisting_or_overriding() {
    let mut s = state(true);
    let fx = reduce(
        &mut s,
        Input::UserGroupsCached(vec![group("S1", "eng", 3, true)]),
    );
    assert!(s.user_groups.contains_key("S1"));
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::Persist(PersistOp::UserGroups(_))))
    );
    reduce(
        &mut s,
        Input::UserGroupsLoaded(vec![group("S2", "design", 4, false)]),
    );
    reduce(
        &mut s,
        Input::UserGroupsCached(vec![group("S1", "eng", 3, true)]),
    );
    assert!(
        !s.user_groups.contains_key("S1"),
        "a late cache read never replaces the provider's answer"
    );
}

#[test]
fn a_mention_of_my_group_counts_as_a_mention() {
    let mut s = state(true);
    reduce(&mut s, Input::Bootstrapped(boot()));
    reduce(
        &mut s,
        Input::UserGroupsLoaded(vec![
            group("S1", "eng", 3, true),
            group("S2", "design", 4, false),
        ]),
    );
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(mentioning(
            msg("c1", "5.000000", "a"),
            Mention::Group("S2".into()),
        ))),
    );
    assert_eq!(s.conversations[&cid("c1")].mentions, 0);
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(mentioning(
            msg("c1", "6.000000", "b"),
            Mention::Group("S1".into()),
        ))),
    );
    assert_eq!(s.conversations[&cid("c1")].mentions, 1);
}

#[test]
fn a_mention_of_my_group_notifies_on_mentions_only() {
    let s = NotificationSettings {
        desktop: DesktopNotifications::Mentions,
        ..Default::default()
    };
    let me = uid("u1");
    let groups: domain::UserGroups = [
        ("S1".into(), group("S1", "eng", 3, true)),
        ("S2".into(), group("S2", "design", 4, false)),
    ]
    .into_iter()
    .collect();
    let ctx = NotifyContext {
        settings: &s,
        self_user: &me,
        now: jiff::civil::time(12, 0, 0, 0),
        now_unix: 0,
        weekday: jiff::civil::Weekday::Monday,
        dnd: None,
        prefs: None,
        extras: None,
        thread_followed: false,
        thread_started_by_me: false,
        focused: None,
        window_active: false,
        user_groups: Some(&groups),
        provider_keywords: &[],
        readable: None,
    };
    let ws = WorkspaceKey::new("fake", "w1");
    let c = conv("c1", "general");
    let mine = mentioning(msg("c1", "1.1", "hi"), Mention::Group("S1".into()));
    let other = mentioning(msg("c1", "1.2", "hi"), Mention::Group("S2".into()));
    assert!(decide(&ctx, &ws, &c, &mine, "Ann").is_some());
    assert!(decide(&ctx, &ws, &c, &other, "Ann").is_none());
}

#[test]
fn the_fake_provider_lists_its_groups() {
    let p = FakeProvider::new("w1", uid("me"));
    assert!(block_on(p.user_groups()).unwrap().is_empty());
    p.add_user_group(group("S1", "eng", 3, true));
    let all = block_on(p.user_groups()).unwrap();
    assert_eq!(all, vec![group("S1", "eng", 3, true)]);
}

fn groups(list: &[UserGroup]) -> domain::UserGroups {
    list.iter().map(|g| (g.id.clone(), g.clone())).collect()
}

#[test]
fn group_ids_in_plain_text_read_as_handles() {
    let gs = groups(&[group("S1", "eng", 3, true), group("S10", "ops", 2, false)]);
    let mentions = [
        Mention::Group("S1".into()),
        Mention::Group("S10".into()),
        Mention::Group("S2".into()),
    ];
    assert_eq!(
        domain::resolve_group_text("hi @S1, @S10 and @S2 (@S1x)", &mentions, &gs),
        "hi @eng, @ops and @S2 (@S1x)"
    );
    assert_eq!(
        domain::resolve_group_text("no groups @S1", &[], &gs),
        "no groups @S1",
        "only ids the message mentions are replaced"
    );
}

#[test]
fn notification_text_and_keywords_use_the_group_handle() {
    let s = NotificationSettings {
        desktop: DesktopNotifications::Mentions,
        keywords: vec!["design".into()],
        ..Default::default()
    };
    let me = uid("u1");
    let gs = groups(&[group("S2", "design", 4, false)]);
    let ctx = NotifyContext {
        settings: &s,
        self_user: &me,
        now: jiff::civil::time(12, 0, 0, 0),
        now_unix: 0,
        weekday: jiff::civil::Weekday::Monday,
        dnd: None,
        prefs: None,
        extras: None,
        thread_followed: false,
        thread_started_by_me: false,
        focused: None,
        window_active: false,
        user_groups: Some(&gs),
        provider_keywords: &[],
        readable: None,
    };
    let mut m = mentioning(msg("c1", "1.1", "x"), Mention::Group("S2".into()));
    m.plain = "ship it @S2".into();
    let n = decide(
        &ctx,
        &WorkspaceKey::new("fake", "w1"),
        &conv("c1", "general"),
        &m,
        "Ann",
    )
    .expect("the keyword matches the handle");
    assert_eq!(&*n.text, "ship it @design");
}

#[test]
fn groups_arriving_recount_mentions_of_held_messages() {
    let mut s = state(true);
    let mut c = conv("c1", "general");
    c.last_read = Some(domain::test_support::ts("1.000000"));
    reduce(
        &mut s,
        Input::Bootstrapped(Bootstrap {
            conversations: vec![c],
            ..boot()
        }),
    );
    reduce(
        &mut s,
        Input::HistoryLoaded {
            conversation: cid("c1"),
            page: domain::HistoryPage {
                messages: vec![msg("c1", "1.000000", "old")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::MessagePosted(mentioning(
            msg("c1", "5.000000", "a"),
            Mention::Group("S1".into()),
        ))),
    );
    let c = &s.conversations[&cid("c1")];
    assert!(c.unread);
    assert_eq!(c.mentions, 0, "the group is not known yet");
    reduce(
        &mut s,
        Input::UserGroupsLoaded(vec![group("S1", "eng", 3, true)]),
    );
    assert_eq!(s.conversations[&cid("c1")].mentions, 1);
}

fn with_groups(self_user: &str) -> WorkspaceState {
    let mut s = state(true);
    s.self_user = Some(uid(self_user));
    reduce(
        &mut s,
        Input::UserGroupsLoaded(vec![
            group("S1", "eng", 2, false),
            group("S2", "ops", 1, true),
        ]),
    );
    s
}

fn persisted(fx: &[Effect]) -> Vec<&PersistOp> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Persist(p) => Some(p),
            _ => None,
        })
        .collect()
}

#[test]
fn show_sets_the_one_slot_and_fetches_only_when_supported() {
    let mut s = with_groups("me");
    let fx = reduce(&mut s, Input::ShowUserGroup("S1".into()));
    assert!(
        fx.iter()
            .any(|e| matches!(e, Effect::FetchUserGroupMembers(id) if &**id == "S1"))
    );
    let slot = s.user_group_members.clone().unwrap();
    assert_eq!(
        (&*slot.id, slot.members.is_none(), slot.failed),
        ("S1", true, false)
    );
    reduce(&mut s, Input::ShowUserGroup("S2".into()));
    assert_eq!(
        &*s.user_group_members.as_ref().unwrap().id,
        "S2",
        "one slot"
    );
    let mut off = state(false);
    let fx = reduce(&mut off, Input::ShowUserGroup("S1".into()));
    assert!(
        !fx.iter()
            .any(|e| matches!(e, Effect::FetchUserGroupMembers(_)))
    );
}

#[test]
fn members_loaded_fills_the_slot_and_updates_count_and_membership() {
    let mut s = with_groups("me");
    reduce(&mut s, Input::ShowUserGroup("S1".into()));
    let fx = reduce(
        &mut s,
        Input::UserGroupMembersLoaded {
            id: "S1".into(),
            members: vec![uid("me"), uid("a"), uid("b")],
        },
    );
    assert_eq!(
        s.user_group_members
            .as_ref()
            .unwrap()
            .members
            .as_ref()
            .unwrap()
            .len(),
        3
    );
    let g = &s.user_groups["S1"];
    assert_eq!((g.member_count, g.is_member), (3, true));
    assert!(persisted(&fx).iter().any(
        |p| matches!(p, PersistOp::UserGroupUpsert(g) if &*g.id == "S1" && g.member_count == 3)
    ));
}

#[test]
fn members_loaded_for_another_group_is_dropped_and_the_list_is_capped() {
    let mut s = with_groups("me");
    reduce(&mut s, Input::ShowUserGroup("S1".into()));
    let fx = reduce(
        &mut s,
        Input::UserGroupMembersLoaded {
            id: "S2".into(),
            members: vec![uid("a")],
        },
    );
    assert!(fx.is_empty());
    assert!(s.user_group_members.as_ref().unwrap().members.is_none());
    assert_eq!(s.user_groups["S2"].member_count, 1);
    let many: Vec<_> = (0..MAX_GROUP_MEMBERS + 3)
        .map(|i| uid(&format!("u{i}")))
        .collect();
    reduce(
        &mut s,
        Input::UserGroupMembersLoaded {
            id: "S1".into(),
            members: many,
        },
    );
    let slot = s.user_group_members.as_ref().unwrap();
    assert_eq!(slot.members.as_ref().unwrap().len(), MAX_GROUP_MEMBERS);
    assert_eq!(s.user_groups["S1"].member_count as usize, MAX_GROUP_MEMBERS);
}

#[test]
fn members_failed_flags_the_slot_and_hide_clears_it() {
    let mut s = with_groups("me");
    reduce(&mut s, Input::ShowUserGroup("S1".into()));
    reduce(&mut s, Input::UserGroupMembersFailed("S1".into()));
    let slot = s.user_group_members.clone().unwrap();
    assert!(slot.failed && slot.members.is_none());
    reduce(&mut s, Input::HideUserGroup);
    assert!(s.user_group_members.is_none());
}

#[test]
fn group_changed_upserts_keeps_incoming_membership_and_respects_the_bound() {
    let mut s = with_groups("me");
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupChanged(group("S3", "qa", 4, true))),
    );
    assert!(s.user_groups["S3"].is_member);
    assert!(
        persisted(&fx)
            .iter()
            .any(|p| matches!(p, PersistOp::UserGroupUpsert(g) if &*g.id == "S3"))
    );
    let mut renamed = group("S1", "engineering", 5, false);
    renamed.description = "builds".into();
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupChanged(renamed)),
    );
    assert_eq!(&*s.user_groups["S1"].handle, "engineering");
    assert_eq!(&*s.user_groups["S1"].description, "builds");

    let mut full = state(true);
    let many: Vec<_> = (0..MAX_USER_GROUPS)
        .map(|i| group(&format!("S{i:05}"), &format!("g{i:05}"), 1, false))
        .collect();
    reduce(&mut full, Input::UserGroupsLoaded(many));
    let fx = reduce(
        &mut full,
        Input::Provider(ProviderEvent::UserGroupChanged(group(
            "NEW", "zzz", 1, false,
        ))),
    );
    assert_eq!(full.user_groups.len(), MAX_USER_GROUPS);
    assert!(persisted(&fx).is_empty());
}

#[test]
fn group_details_changed_keeps_my_membership() {
    let mut s = with_groups("me");
    let was = s.user_groups["S1"].is_member;
    let mut renamed = group("S1", "engineering", 7, !was);
    renamed.description = "builds".into();
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupDetailsChanged(renamed)),
    );
    assert_eq!(&*s.user_groups["S1"].handle, "engineering");
    assert_eq!(&*s.user_groups["S1"].description, "builds");
    assert_eq!(s.user_groups["S1"].member_count, 7);
    assert_eq!(s.user_groups["S1"].is_member, was);
    assert!(persisted(&fx).iter().any(
        |p| matches!(p, PersistOp::UserGroupUpsert(g) if &*g.id == "S1" && g.is_member == was)
    ));
    // A group not held yet is added as one the user is not in.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupDetailsChanged(group(
            "S8", "new", 1, true,
        ))),
    );
    assert!(!s.user_groups["S8"].is_member);
}

#[test]
fn group_removed_deletes_persists_and_clears_the_slot() {
    let mut s = with_groups("me");
    reduce(&mut s, Input::ShowUserGroup("S1".into()));
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupRemoved("S1".into())),
    );
    assert!(!s.user_groups.contains_key("S1"));
    assert!(s.user_group_members.is_none());
    assert!(
        persisted(&fx)
            .iter()
            .any(|p| matches!(p, PersistOp::UserGroupRemove(id) if &**id == "S1"))
    );
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupRemoved("S1".into())),
    );
    assert!(fx.is_empty(), "unknown group");
}

#[test]
fn members_changed_adjusts_count_membership_and_slot() {
    let mut s = with_groups("me");
    reduce(&mut s, Input::ShowUserGroup("S1".into()));
    reduce(
        &mut s,
        Input::UserGroupMembersLoaded {
            id: "S1".into(),
            members: vec![uid("a"), uid("b")],
        },
    );
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupMembersChanged {
            id: "S1".into(),
            added: vec![uid("me"), uid("c")],
            removed: vec![uid("a")],
        }),
    );
    let g = &s.user_groups["S1"];
    assert_eq!((g.member_count, g.is_member), (3, true));
    let list = s
        .user_group_members
        .as_ref()
        .unwrap()
        .members
        .clone()
        .unwrap();
    assert_eq!(list, vec![uid("b"), uid("me"), uid("c")]);
    // A replayed event leaves the held list, and so the count, as it was.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupMembersChanged {
            id: "S1".into(),
            added: vec![uid("me"), uid("c")],
            removed: vec![uid("a")],
        }),
    );
    assert_eq!(s.user_groups["S1"].member_count, 3);
    assert!(
        persisted(&fx)
            .iter()
            .any(|p| matches!(p, PersistOp::UserGroupUpsert(_)))
    );
    // Leaving clears membership; the count never goes below zero.
    reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupMembersChanged {
            id: "S2".into(),
            added: vec![],
            removed: vec![uid("me"), uid("x"), uid("y")],
        }),
    );
    let g = &s.user_groups["S2"];
    assert_eq!((g.member_count, g.is_member), (0, false));
    let fx = reduce(
        &mut s,
        Input::Provider(ProviderEvent::UserGroupMembersChanged {
            id: "NOPE".into(),
            added: vec![uid("a")],
            removed: vec![],
        }),
    );
    assert!(fx.is_empty());
}

#[test]
fn fake_provider_answers_members_added_for_a_group() {
    let p = FakeProvider::new("w1", uid("me"));
    p.add_user_group_members("S1", vec![uid("a"), uid("b")]);
    assert_eq!(
        block_on(p.user_group_members("S1")).unwrap(),
        vec![uid("a"), uid("b")]
    );
    assert!(block_on(p.user_group_members("S9")).is_err());
}

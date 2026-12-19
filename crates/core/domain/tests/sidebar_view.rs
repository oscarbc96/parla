//! What the sidebar lists: sections, order, labels, mute and presence, as
//! plain data (no GPUI). A client draws the result.

use std::collections::BTreeSet;
use std::sync::Arc;

use domain::sidebar::{
    MemberIndex, Presence, RowLabel, SectionKey, SectionTitle, SidebarQuery, SidebarSection,
    conversation_label, is_muted, peer_presence, sections,
};
use domain::test_support::{cid, conv, member, uid};
use domain::{
    Conversation, ConversationKind, DIRECT_MESSAGES_SHOWN, Member, MessageTs, NotifyExtras,
    WorkspaceState,
};
use settings::{CustomSection, SidebarSettings, SidebarSort, WorkspaceKey};

fn state(cs: Vec<Conversation>) -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
    for c in cs {
        s.conversations.insert(c.id.clone(), c);
    }
    s
}

fn with_latest(mut c: Conversation, latest: &str) -> Conversation {
    c.latest = Some(MessageTs(Arc::from(latest)));
    c
}

fn unread(mut c: Conversation, mentions: u32, latest: &str) -> Conversation {
    c.unread = true;
    c.mentions = mentions;
    with_latest(c, latest)
}

fn dm(id: &str, peer: &str, open: bool) -> Conversation {
    Conversation {
        kind: ConversationKind::Direct,
        peer: Some(uid(peer)),
        is_open: open,
        name: Arc::from(""),
        ..conv(id, "")
    }
}

fn group(id: &str, handles: &[&str]) -> Conversation {
    Conversation {
        kind: ConversationKind::Group,
        name: Arc::from("group-raw-name-1"),
        participants: handles.iter().map(|h| Arc::<str>::from(*h)).collect(),
        ..conv(id, "group-raw-name-1")
    }
}

fn person(id: &str, handle: &str, display: &str, real: &str) -> Member {
    Member {
        display_name: Arc::from(display),
        real_name: Arc::from(real),
        handle: Arc::from(handle),
        ..member(id, display)
    }
}

fn add(s: &mut WorkspaceState, m: Member) {
    s.members.insert(m.id.clone(), m);
}

fn custom(id: u32, name: &str, convs: &[&str]) -> CustomSection {
    CustomSection {
        id,
        name: name.into(),
        conversations: convs.iter().map(|c| c.to_string()).collect(),
        remote: None,
        dirty: false,
        edit_gen: 0,
    }
}

fn settings(secs: Vec<CustomSection>) -> SidebarSettings {
    SidebarSettings {
        sections: secs,
        ..SidebarSettings::default()
    }
}

fn run(
    s: &WorkspaceState,
    settings: &SidebarSettings,
    selected: Option<&str>,
    pinned: Option<&str>,
    dms_expanded: bool,
    collapsed: &BTreeSet<SectionKey>,
) -> Vec<SidebarSection> {
    run_named(
        s,
        settings,
        selected,
        pinned,
        dms_expanded,
        collapsed,
        "Unknown",
    )
}

fn run_named(
    s: &WorkspaceState,
    settings: &SidebarSettings,
    selected: Option<&str>,
    pinned: Option<&str>,
    dms_expanded: bool,
    collapsed: &BTreeSet<SectionKey>,
    unknown_name: &str,
) -> Vec<SidebarSection> {
    let selected = selected.map(cid);
    let pinned = pinned.map(cid);
    sections(
        s,
        &MemberIndex::build(s),
        &SidebarQuery {
            selected: selected.as_ref(),
            pinned: pinned.as_ref(),
            dms_expanded,
            collapsed,
            settings,
            unknown_name,
        },
    )
}

fn list(s: &WorkspaceState) -> Vec<SidebarSection> {
    run(
        s,
        &SidebarSettings::default(),
        None,
        None,
        false,
        &BTreeSet::new(),
    )
}

fn ids(sec: &SidebarSection) -> Vec<&str> {
    sec.rows.iter().map(|r| &*r.id.0).collect()
}

fn find(secs: &[SidebarSection], key: SectionKey) -> Option<&SidebarSection> {
    secs.iter().find(|s| s.key == key)
}

fn keys(secs: &[SidebarSection]) -> Vec<SectionKey> {
    secs.iter().map(|s| s.key).collect()
}

fn label_of(s: &WorkspaceState, id: &str) -> RowLabel {
    conversation_label(s, &MemberIndex::build(s), &s.conversations[&cid(id)])
}

fn name(n: &str) -> RowLabel {
    RowLabel::Name(Arc::from(n))
}

// ---- keys ----

#[test]
fn section_keys_keep_their_stored_names_and_selectors() {
    let all = [
        (SectionKey::Starred, "starred", "sidebar-section-starred"),
        (SectionKey::Unreads, "unreads", "sidebar-section-unreads"),
        (
            SectionKey::Custom(7),
            "section:7",
            "sidebar-section-custom-7",
        ),
        (SectionKey::Channels, "channels", "sidebar-section-channels"),
        (
            SectionKey::DirectMessages,
            "direct_messages",
            "sidebar-section-direct_messages",
        ),
    ];
    for (k, key, selector) in all {
        assert_eq!(k.key(), key);
        assert_eq!(k.selector(), selector);
        assert_eq!(SectionKey::from_key(key), Some(k));
    }
    assert_eq!(SectionKey::from_key("section:x"), None);
    assert_eq!(SectionKey::from_key("nope"), None);
    assert!(!SectionKey::Unreads.collapsible());
    assert!(SectionKey::Channels.collapsible());
}

// ---- labels ----

#[test]
fn group_shows_member_display_names_without_self() {
    let mut s = state(vec![group("G1", &["amy", "bob", "me"])]);
    for (id, n, handle) in [
        ("U1", "Amy A", "amy"),
        ("U2", "Bob B", "bob"),
        ("U3", "Me", "me"),
    ] {
        add(&mut s, person(id, handle, n, n));
    }
    s.self_user = Some(uid("U3"));
    assert_eq!(label_of(&s, "G1"), name("Amy A, Bob B"));
}

#[test]
fn group_falls_back_to_handles_until_members_arrive() {
    let mut s = state(vec![group("G1", &["amy", "bob"])]);
    assert_eq!(label_of(&s, "G1"), name("amy, bob"));
    add(&mut s, person("U1", "amy", "Amy A", "Amy A"));
    assert_eq!(label_of(&s, "G1"), name("Amy A, bob"));
}

#[test]
fn group_without_participants_keeps_its_name() {
    let s = state(vec![Conversation {
        kind: ConversationKind::Group,
        ..conv("G1", "team chat")
    }]);
    assert_eq!(label_of(&s, "G1"), name("team chat"));
}

#[test]
fn group_labels_use_the_member_index() {
    let mut s = state(vec![group("G1", &["member.5"])]);
    add(
        &mut s,
        person("U5", "member.5", "Member Five", "Member Five"),
    );
    assert_eq!(label_of(&s, "G1"), name("Member Five"));
}

#[test]
fn member_index_patches_one_member_without_a_rebuild() {
    let mut s = state(vec![group("G1", &["member.5"])]);
    let old = person("U5", "member.5", "Member Five", "Member Five");
    add(&mut s, old.clone());
    let mut index = MemberIndex::build(&s);
    // Same name and handle (a presence or profile update): nothing to redo.
    assert!(!index.update(Some(&old), &old.clone(), false));
    let mut renamed = old.clone();
    renamed.display_name = Arc::from("Renamed");
    assert!(index.update(Some(&old), &renamed, false));
    // The group has no member ids, so its label comes from the index alone.
    assert_eq!(
        conversation_label(&s, &index, &s.conversations[&cid("G1")]),
        name("Renamed")
    );
}

#[test]
fn unresolved_direct_message_peer_reads_unknown_never_the_raw_id() {
    // The conversation name carries the raw id (an older cache did).
    let mut c = dm("D1", "user-raw-id-1", true);
    c.name = Arc::from("user-raw-id-1");
    let s = state(vec![c]);
    assert_eq!(label_of(&s, "D1"), RowLabel::Unknown);
    let dms = list(&s);
    let rows = &find(&dms, SectionKey::DirectMessages).unwrap().rows;
    assert_eq!(rows[0].label, RowLabel::Unknown);
}

#[test]
fn a_nameless_conversation_without_a_peer_reads_unknown() {
    let s = state(vec![Conversation {
        kind: ConversationKind::Direct,
        ..conv("D1", "")
    }]);
    assert_eq!(label_of(&s, "D1"), RowLabel::Unknown);
}

#[test]
fn people_are_named_display_then_real_then_handle_in_dms_and_groups() {
    let mut s = state(vec![
        group("G1", &["a.display", "b.real", "c.only", "me.self"]),
        dm("D1", "U2", true),
    ]);
    for m in [
        person("U1", "a.display", "Ann Display", "Ann Real"),
        person("U2", "b.real", "", "Bea Real"),
        person("U3", "c.only", "", ""),
        person("U9", "me.self", "Me", "Me"),
    ] {
        add(&mut s, m);
    }
    s.self_user = Some(uid("U9"));
    assert_eq!(label_of(&s, "D1"), name("Bea Real"));
    assert_eq!(label_of(&s, "G1"), name("Ann Display, Bea Real, c.only"));
}

#[test]
fn group_members_are_named_by_id_even_without_a_handle() {
    let mut g = group("G1", &["amy", "bob", "me"]);
    g.member_ids = ["U1", "U2", "U3"].iter().map(|u| uid(u)).collect();
    let mut s = state(vec![g]);
    // Bob's handle is empty and Amy's differs from the one in the group name.
    for (id, n, handle) in [
        ("U1", "Amy A", "amy.a"),
        ("U2", "Bob B", ""),
        ("U3", "Me", ""),
    ] {
        add(&mut s, person(id, handle, n, n));
    }
    s.self_user = Some(uid("U3"));
    assert_eq!(label_of(&s, "G1"), name("Amy A, Bob B"));
}

// ---- presence ----

#[test]
fn a_direct_message_carries_its_peers_presence() {
    let mut s = state(vec![
        dm("D1", "U1", true),
        dm("D2", "U2", true),
        dm("D3", "U3", true),
        conv("C1", "general"),
    ]);
    s.presence.insert(uid("U1"), true);
    s.presence.insert(uid("U2"), false);
    let get = |id: &str| peer_presence(&s, &s.conversations[&cid(id)]);
    assert_eq!(get("D1"), Some(Presence::Active));
    assert_eq!(get("D2"), Some(Presence::Away));
    assert_eq!(get("D3"), None);
    // Not a direct message: no presence, even for a known person.
    assert_eq!(get("C1"), None);
    let secs = list(&s);
    let dms = find(&secs, SectionKey::DirectMessages).unwrap();
    let presence = |id: &str| dms.rows.iter().find(|r| &*r.id.0 == id).unwrap().presence;
    assert_eq!(presence("D1"), Some(Presence::Active));
    assert_eq!(presence("D2"), Some(Presence::Away));
    assert_eq!(presence("D3"), None);
}

#[test]
fn only_a_direct_message_names_its_peer() {
    let s = state(vec![dm("D1", "U1", true), group("G1", &["a"])]);
    let secs = list(&s);
    let dms = find(&secs, SectionKey::DirectMessages).unwrap();
    let peer = |id: &str| {
        dms.rows
            .iter()
            .find(|r| &*r.id.0 == id)
            .unwrap()
            .peer
            .clone()
    };
    assert_eq!(peer("D1"), Some(uid("U1")));
    assert_eq!(peer("G1"), None);
}

// ---- sections ----

#[test]
fn built_in_titles_are_catalog_ids_in_order() {
    let mut s = state(vec![
        unread(conv("C1", "a"), 0, "1.000001"),
        conv("C2", "b"),
        dm("D1", "U1", true),
    ]);
    s.starred.insert(cid("C2"));
    let secs = list(&s);
    assert_eq!(
        keys(&secs),
        [
            SectionKey::Starred,
            SectionKey::Unreads,
            SectionKey::Channels,
            SectionKey::DirectMessages
        ]
    );
    let titles: Vec<_> = secs.iter().map(|s| s.title.clone()).collect();
    assert_eq!(
        titles,
        [
            SectionTitle::Id("sidebar-starred"),
            SectionTitle::Id("sidebar-unreads"),
            SectionTitle::Id("sidebar-channels"),
            SectionTitle::Id("sidebar-direct-messages"),
        ]
    );
}

#[test]
fn archived_and_non_member_conversations_are_hidden_but_dms_are_not_joined() {
    let mut gone = conv("C2", "gone");
    gone.is_archived = true;
    let mut away = conv("C3", "away");
    away.is_member = false;
    let mut d = dm("D1", "U1", true);
    d.is_member = false;
    let s = state(vec![conv("C1", "here"), gone, away, d]);
    let secs = list(&s);
    assert_eq!(ids(find(&secs, SectionKey::Channels).unwrap()), ["C1"]);
    assert_eq!(
        ids(find(&secs, SectionKey::DirectMessages).unwrap()),
        ["D1"]
    );
}

#[test]
fn channels_sort_alphabetically_or_by_latest() {
    let s = state(vec![
        with_latest(conv("C1", "alpha"), "1.000001"),
        with_latest(conv("C2", "Bravo"), "3.000001"),
        with_latest(conv("C3", "charlie"), "2.000001"),
    ]);
    let secs = list(&s);
    assert_eq!(
        ids(find(&secs, SectionKey::Channels).unwrap()),
        ["C1", "C2", "C3"]
    );
    let recent = SidebarSettings {
        sort: SidebarSort::Recent,
        ..SidebarSettings::default()
    };
    let secs = run(&s, &recent, None, None, false, &BTreeSet::new());
    assert_eq!(
        ids(find(&secs, SectionKey::Channels).unwrap()),
        ["C2", "C3", "C1"]
    );
}

#[test]
fn starred_comes_first_by_name_leaves_its_section_and_hides_when_empty() {
    let mut s = state(vec![
        conv("C1", "zeta"),
        conv("C2", "Alpha"),
        conv("C3", "mid"),
    ]);
    assert!(find(&list(&s), SectionKey::Starred).is_none());
    s.starred.insert(cid("C1"));
    s.starred.insert(cid("C2"));
    let secs = list(&s);
    assert_eq!(secs[0].key, SectionKey::Starred);
    assert_eq!(ids(&secs[0]), ["C2", "C1"]);
    assert_eq!(ids(find(&secs, SectionKey::Channels).unwrap()), ["C3"]);
    // An archived starred conversation is not listed.
    s.conversations.get_mut(&cid("C1")).unwrap().is_archived = true;
    assert_eq!(ids(&list(&s)[0]), ["C2"]);
}

#[test]
fn starred_hides_closed_direct_messages_unless_on_screen() {
    let mut s = state(vec![dm("D1", "U1", false)]);
    s.starred.insert(cid("D1"));
    assert!(find(&list(&s), SectionKey::Starred).is_none());
    let secs = run(
        &s,
        &SidebarSettings::default(),
        Some("D1"),
        None,
        false,
        &BTreeSet::new(),
    );
    assert_eq!(ids(find(&secs, SectionKey::Starred).unwrap()), ["D1"]);
}

#[test]
fn custom_sections_sit_above_channels_and_take_their_conversations() {
    let s = state(vec![
        conv("C1", "alpha"),
        conv("C2", "bravo"),
        conv("C3", "charlie"),
    ]);
    let st = settings(vec![custom(4, "Work", &["C2", "C3"])]);
    let secs = run(&s, &st, None, None, false, &BTreeSet::new());
    assert_eq!(keys(&secs), [SectionKey::Custom(4), SectionKey::Channels]);
    assert_eq!(secs[0].title, SectionTitle::Custom(Arc::from("Work")));
    assert_eq!(ids(&secs[0]), ["C2", "C3"]);
    assert_eq!(ids(&secs[1]), ["C1"]);
}

#[test]
fn an_empty_custom_section_still_shows() {
    let s = state(vec![conv("C1", "alpha")]);
    let st = settings(vec![custom(1, "Empty", &[]), custom(2, "Gone", &["nope"])]);
    let secs = run(&s, &st, None, None, false, &BTreeSet::new());
    assert_eq!(
        keys(&secs),
        [
            SectionKey::Custom(1),
            SectionKey::Custom(2),
            SectionKey::Channels
        ]
    );
    assert!(secs[0].rows.is_empty() && secs[1].rows.is_empty());
}

#[test]
fn starred_beats_a_custom_section_and_the_first_custom_section_wins() {
    let mut s = state(vec![
        conv("C1", "alpha"),
        conv("C2", "bravo"),
        conv("C3", "charlie"),
    ]);
    s.starred.insert(cid("C1"));
    let st = settings(vec![
        custom(1, "First", &["C1", "C2"]),
        custom(2, "Second", &["C2", "C3"]),
    ]);
    let secs = run(&s, &st, None, None, false, &BTreeSet::new());
    assert_eq!(ids(find(&secs, SectionKey::Starred).unwrap()), ["C1"]);
    assert_eq!(ids(find(&secs, SectionKey::Custom(1)).unwrap()), ["C2"]);
    assert_eq!(ids(find(&secs, SectionKey::Custom(2)).unwrap()), ["C3"]);
    assert!(find(&secs, SectionKey::Channels).is_none());
}

#[test]
fn custom_sections_follow_the_sort_setting() {
    let s = state(vec![
        with_latest(conv("C1", "alpha"), "1.000001"),
        with_latest(conv("C2", "bravo"), "2.000001"),
    ]);
    let mut st = settings(vec![custom(1, "Work", &["C1", "C2"])]);
    let secs = run(&s, &st, None, None, false, &BTreeSet::new());
    assert_eq!(ids(&secs[0]), ["C1", "C2"]);
    st.sort = SidebarSort::Recent;
    let secs = run(&s, &st, None, None, false, &BTreeSet::new());
    assert_eq!(ids(&secs[0]), ["C2", "C1"]);
}

#[test]
fn alphabetical_sorts_place_an_unknown_person_by_the_unknown_name() {
    let mut s = state(vec![conv("C1", "xxx"), dm("D1", "U1", true)]);
    s.starred.insert(cid("C1"));
    s.starred.insert(cid("D1"));
    let order = |s: &WorkspaceState, st: &SidebarSettings, key: SectionKey, unknown: &str| {
        let secs = run_named(s, st, None, None, false, &BTreeSet::new(), unknown);
        ids(find(&secs, key).unwrap())
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let plain = SidebarSettings::default();
    assert_eq!(
        order(&s, &plain, SectionKey::Starred, "Unknown"),
        ["D1", "C1"]
    );
    assert_eq!(order(&s, &plain, SectionKey::Starred, "zzz"), ["C1", "D1"]);
    // The same in a custom section (the conversations are not starred there).
    s.starred.clear();
    let st = settings(vec![custom(1, "Work", &["C1", "D1"])]);
    assert_eq!(
        order(&s, &st, SectionKey::Custom(1), "Unknown"),
        ["D1", "C1"]
    );
    assert_eq!(order(&s, &st, SectionKey::Custom(1), "zzz"), ["C1", "D1"]);
}

#[test]
fn a_closed_direct_message_stays_out_of_a_custom_section_unless_on_screen() {
    let s = state(vec![dm("D1", "U1", false)]);
    let st = settings(vec![custom(1, "Work", &["D1"])]);
    let secs = run(&s, &st, None, None, false, &BTreeSet::new());
    assert!(find(&secs, SectionKey::Custom(1)).unwrap().rows.is_empty());
    let secs = run(&s, &st, Some("D1"), None, false, &BTreeSet::new());
    assert_eq!(ids(find(&secs, SectionKey::Custom(1)).unwrap()), ["D1"]);
}

#[test]
fn recent_channels_with_equal_activity_tie_break_by_name_then_id() {
    let s = state(vec![
        conv("C3", "same"),
        conv("C1", "Same"),
        conv("C2", "alpha"),
        conv("C4", "same"),
    ]);
    let recent = SidebarSettings {
        sort: SidebarSort::Recent,
        ..SidebarSettings::default()
    };
    let secs = run(&s, &recent, None, None, false, &BTreeSet::new());
    assert_eq!(
        ids(find(&secs, SectionKey::Channels).unwrap()),
        ["C2", "C1", "C3", "C4"]
    );
}

#[test]
fn thread_mentions_do_not_rank_an_unread_conversation_among_the_mentions() {
    let mut threaded = unread(conv("C1", "threaded"), 0, "9.000001");
    threaded.thread_mentions = 5;
    let s = state(vec![
        threaded,
        unread(conv("C2", "mentioned"), 1, "1.000001"),
    ]);
    let secs = list(&s);
    assert_eq!(ids(find(&secs, SectionKey::Unreads).unwrap()), ["C2", "C1"]);
}

// ---- unreads ----

#[test]
fn unreads_list_mentions_first_then_latest_and_exclude_muted() {
    let mut muted = unread(conv("C4", "muted"), 0, "9.000001");
    muted.is_muted = true;
    let s = state(vec![
        unread(conv("C1", "a"), 0, "5.000001"),
        unread(conv("C2", "b"), 2, "1.000001"),
        unread(conv("C3", "c"), 0, "7.000001"),
        muted,
        conv("C5", "read"),
    ]);
    let secs = list(&s);
    assert_eq!(
        ids(find(&secs, SectionKey::Unreads).unwrap()),
        ["C2", "C3", "C1"]
    );
    // Rows in Unreads also appear in their own section, muted flagged.
    let channels = find(&secs, SectionKey::Channels).unwrap();
    assert_eq!(channels.rows.len(), 5);
    assert!(channels.rows.iter().any(|r| &*r.id.0 == "C4" && r.muted));
}

#[test]
fn a_timed_mute_also_keeps_a_conversation_out_of_unreads() {
    let mut s = state(vec![unread(conv("C1", "a"), 0, "1.000001")]);
    assert_eq!(ids(find(&list(&s), SectionKey::Unreads).unwrap()), ["C1"]);
    s.local_notify_extras.insert(
        cid("C1"),
        NotifyExtras {
            mute_until: Some(4_000_000_000),
            ..Default::default()
        },
    );
    let c = &s.conversations[&cid("C1")];
    assert!(is_muted(&s, c));
    let secs = list(&s);
    assert!(find(&secs, SectionKey::Unreads).is_none());
    let row = &find(&secs, SectionKey::Channels).unwrap().rows[0];
    assert!(row.muted);
}

#[test]
fn the_unreads_section_follows_its_setting() {
    let s = state(vec![unread(conv("C1", "a"), 0, "1.000001")]);
    let st = SidebarSettings {
        show_unreads_section: false,
        ..SidebarSettings::default()
    };
    let secs = run(&s, &st, None, None, false, &BTreeSet::new());
    assert!(find(&secs, SectionKey::Unreads).is_none());
}

#[test]
fn the_pinned_conversation_stays_in_unreads_while_selected() {
    let mut a = unread(conv("C1", "a"), 0, "1.000001");
    let b = unread(conv("C2", "b"), 0, "2.000001");
    // C1 was opened (read now) but stays listed while it is on screen.
    a.unread = false;
    let s = state(vec![a, b]);
    let unreads = |sel: Option<&str>, pin: Option<&str>| {
        let secs = run(
            &s,
            &SidebarSettings::default(),
            sel,
            pin,
            false,
            &BTreeSet::new(),
        );
        find(&secs, SectionKey::Unreads).map(|u| {
            ids(u)
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<String>>()
        })
    };
    assert_eq!(
        unreads(Some("C1"), Some("C1")),
        Some(vec!["C2".into(), "C1".into()])
    );
    // Not on screen any more: the pin lapses.
    assert_eq!(unreads(Some("C2"), Some("C1")), Some(vec!["C2".into()]));
    assert_eq!(unreads(None, Some("C1")), Some(vec!["C2".into()]));
}

#[test]
fn thread_mentions_badge_a_row_without_making_it_unread() {
    let mut c = conv("C1", "a");
    c.thread_mentions = 3;
    let s = state(vec![c]);
    let secs = list(&s);
    assert!(find(&secs, SectionKey::Unreads).is_none());
    let row = &find(&secs, SectionKey::Channels).unwrap().rows[0];
    assert_eq!((row.unread, row.mentions), (false, 3));
}

// ---- folding ----

#[test]
fn a_folded_section_keeps_unread_badged_and_selected_rows() {
    let mut badged = conv("C3", "badged");
    badged.thread_mentions = 1;
    let mut muted_unread = unread(conv("C5", "muted"), 0, "1.000001");
    muted_unread.is_muted = true;
    let s = state(vec![
        conv("C1", "plain"),
        unread(conv("C2", "unread"), 0, "2.000001"),
        badged,
        conv("C4", "open"),
        muted_unread,
    ]);
    let collapsed = BTreeSet::from([SectionKey::Channels, SectionKey::Unreads]);
    let secs = run(
        &s,
        &SidebarSettings::default(),
        Some("C4"),
        None,
        false,
        &collapsed,
    );
    let channels = find(&secs, SectionKey::Channels).unwrap();
    assert!(channels.collapsed);
    // By name: badged, open, unread.
    assert_eq!(ids(channels), ["C3", "C4", "C2"]);
    // Unreads cannot be folded.
    let unreads = find(&secs, SectionKey::Unreads).unwrap();
    assert!(!unreads.collapsed);
    assert_eq!(ids(unreads), ["C2"]);
}

#[test]
fn a_folded_custom_section_keeps_unread_rows_and_an_empty_one_keeps_its_header() {
    let s = state(vec![
        conv("C1", "plain"),
        unread(conv("C2", "unread"), 0, "2.000001"),
    ]);
    let st = settings(vec![
        custom(1, "Work", &["C1", "C2"]),
        custom(2, "Empty", &[]),
    ]);
    let collapsed = BTreeSet::from([SectionKey::Custom(1), SectionKey::Custom(2)]);
    let secs = run(&s, &st, None, None, false, &collapsed);
    let work = find(&secs, SectionKey::Custom(1)).unwrap();
    assert!(work.collapsed);
    assert_eq!(ids(work), ["C2"]);
    let empty = find(&secs, SectionKey::Custom(2)).unwrap();
    assert!(empty.collapsed && empty.rows.is_empty());
}

// ---- direct messages cap ----

fn many_dms(n: usize) -> Vec<Conversation> {
    (0..n)
        .map(|i| {
            with_latest(
                dm(&format!("dm{i:02}"), &format!("U{i:02}"), true),
                &format!("{:03}.000001", i + 1),
            )
        })
        .collect()
}

#[test]
fn direct_messages_are_newest_first_and_capped_with_show_more() {
    let n = DIRECT_MESSAGES_SHOWN + 5;
    let s = state(many_dms(n));
    let secs = list(&s);
    let dms = find(&secs, SectionKey::DirectMessages).unwrap();
    assert_eq!(dms.rows.len(), DIRECT_MESSAGES_SHOWN);
    assert_eq!(&*dms.rows[0].id.0, format!("dm{:02}", n - 1));
    let more = dms.more.expect("show more");
    assert_eq!((more.hidden, more.expanded), (5, false));
}

#[test]
fn unread_and_selected_direct_messages_stay_visible_when_capped() {
    let n = DIRECT_MESSAGES_SHOWN + 5;
    let mut cs = many_dms(n);
    // The two oldest: one unread, one badged by a thread mention; a third is on screen.
    cs[0].unread = true;
    cs[1].thread_mentions = 1;
    let s = state(cs);
    let secs = run(
        &s,
        &SidebarSettings::default(),
        Some("dm02"),
        None,
        false,
        &BTreeSet::new(),
    );
    let dms = find(&secs, SectionKey::DirectMessages).unwrap();
    let got = ids(dms);
    for kept in ["dm00", "dm01", "dm02"] {
        assert!(got.contains(&kept), "{kept} in {got:?}");
    }
    assert_eq!(dms.more.unwrap().hidden, n - dms.rows.len());
}

#[test]
fn expanding_lists_every_direct_message_with_show_fewer() {
    let n = DIRECT_MESSAGES_SHOWN + 5;
    let s = state(many_dms(n));
    let secs = run(
        &s,
        &SidebarSettings::default(),
        None,
        None,
        true,
        &BTreeSet::new(),
    );
    let dms = find(&secs, SectionKey::DirectMessages).unwrap();
    assert_eq!(dms.rows.len(), n);
    let more = dms.more.expect("show fewer");
    assert_eq!((more.hidden, more.expanded), (0, true));
}

#[test]
fn a_short_direct_message_list_has_no_show_more() {
    let s = state(many_dms(3));
    let secs = run(
        &s,
        &SidebarSettings::default(),
        None,
        None,
        true,
        &BTreeSet::new(),
    );
    assert!(
        find(&secs, SectionKey::DirectMessages)
            .unwrap()
            .more
            .is_none()
    );
    assert!(
        find(&list(&s), SectionKey::DirectMessages)
            .unwrap()
            .more
            .is_none()
    );
}

#[test]
fn a_folded_direct_message_section_has_no_show_more() {
    let s = state(many_dms(DIRECT_MESSAGES_SHOWN + 5));
    let collapsed = BTreeSet::from([SectionKey::DirectMessages]);
    let secs = run(
        &s,
        &SidebarSettings::default(),
        None,
        None,
        false,
        &collapsed,
    );
    let dms = find(&secs, SectionKey::DirectMessages).unwrap();
    assert!(dms.collapsed && dms.more.is_none() && dms.rows.is_empty());
}

#[test]
fn closed_direct_messages_are_hidden_unless_on_screen() {
    let s = state(vec![dm("D1", "U1", true), dm("D2", "U2", false)]);
    assert_eq!(
        ids(find(&list(&s), SectionKey::DirectMessages).unwrap()),
        ["D1"]
    );
    let secs = run(
        &s,
        &SidebarSettings::default(),
        Some("D2"),
        None,
        false,
        &BTreeSet::new(),
    );
    let got = ids(find(&secs, SectionKey::DirectMessages).unwrap());
    assert!(got.contains(&"D2"), "{got:?}");
}

#[test]
fn rows_carry_members_notification_level_and_shared_mark() {
    let mut g = group("G1", &["a", "b"]);
    g.member_ids = ["U1", "U2", "U3"].iter().map(|u| uid(u)).collect();
    let mut shared = conv("C1", "partners");
    shared.external = true;
    let mut s = state(vec![g, shared]);
    s.local_notify_prefs.insert(
        cid("C1"),
        domain::ConversationPrefs {
            level: domain::NotifyLevel::Mentions,
            muted: false,
        },
    );
    let secs = list(&s);
    let group_row = &find(&secs, SectionKey::DirectMessages).unwrap().rows[0];
    // The participants count when the provider gave them, else the ids.
    assert_eq!(group_row.members, 2);
    let chan = &find(&secs, SectionKey::Channels).unwrap().rows[0];
    assert!(chan.external);
    assert_eq!(chan.level, domain::NotifyLevel::Mentions);
    assert_eq!(chan.members, 0);
    assert_eq!(chan.live_call, None);
}

// ---------- status marks ----------

mod status_marks {
    use std::sync::Arc;

    use domain::sidebar::{StatusMark, earliest_expiry};
    use domain::{EmojiRef, Status};

    /// 2026-11-15 10:00:00 UTC.
    const NOW: i64 = 1_794_736_800;

    fn status(glyph: Option<&str>, text: &str, expires: Option<i64>) -> Status {
        Status {
            emoji: Some(EmojiRef {
                shortcode: "x".into(),
                unicode: glyph.map(Into::into),
                skin_tone: None,
            }),
            text: Arc::from(text),
            expires,
        }
    }

    #[test]
    fn a_mark_needs_a_unicode_glyph_and_keeps_the_text_for_the_tooltip() {
        let m = StatusMark::new(Some(&status(Some("🎧"), " Focus ", None))).expect("a mark");
        assert_eq!(&*m.glyph, "🎧");
        assert_eq!(m.text.as_deref(), Some("Focus"), "the text is the tooltip");
        assert_eq!(&*m.label(), "Focus", "the accessible label is the text");
        let blank = StatusMark::new(Some(&status(Some("🎧"), "  ", None))).unwrap();
        assert!(blank.text.is_none(), "no tooltip for a blank text");
        assert_eq!(
            &*blank.label(),
            "🎧",
            "the glyph labels a mark without text"
        );
        assert!(StatusMark::new(Some(&status(None, "Focus", None))).is_none());
        let text_only = Status {
            emoji: None,
            text: Arc::from("Out"),
            expires: None,
        };
        assert!(StatusMark::new(Some(&text_only)).is_none());
        assert!(StatusMark::new(None).is_none());
    }

    #[test]
    fn a_mark_expires_and_the_earliest_expiry_ignores_gone_ones() {
        let soon = StatusMark::new(Some(&status(Some("a"), "", Some(NOW + 10)))).unwrap();
        let late = StatusMark::new(Some(&status(Some("b"), "", Some(NOW + 100)))).unwrap();
        let gone = StatusMark::new(Some(&status(Some("c"), "", Some(NOW - 1)))).unwrap();
        let never = StatusMark::new(Some(&status(Some("d"), "", None))).unwrap();
        assert!(soon.visible(NOW) && never.visible(NOW) && !gone.visible(NOW));
        assert!(!soon.visible(NOW + 10), "ends at its expiry");
        let all = [late.clone(), gone, never, soon];
        assert_eq!(earliest_expiry(all.iter(), NOW), Some(NOW + 10));
        assert_eq!(earliest_expiry([late].iter(), NOW + 100), None);
    }
}

#[test]
fn the_unknown_name_is_one_core_text_in_every_language() {
    for (locale, want) in [
        ("en", "Unknown"),
        ("es", "Desconocido"),
        ("ca", "Desconegut"),
    ] {
        let l = i18n::Localizer::new(vec![locale.parse().unwrap(), "en".parse().unwrap()], &[])
            .unwrap();
        assert_eq!(l.format("i18n", "name-unknown", None), want);
        assert_eq!(domain::sidebar::unknown_name(&l), want);
    }
}

// ---------- selecting a row ----------

mod selecting {
    use domain::sidebar::{Selection, select};
    use domain::test_support::{cid, conv};
    use domain::{Conversation, WorkspaceState};
    use settings::WorkspaceKey;

    fn state(cs: Vec<Conversation>) -> WorkspaceState {
        let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 200);
        for c in cs {
            s.conversations.insert(c.id.clone(), c);
        }
        s
    }

    #[test]
    fn an_unread_row_is_pinned_a_muted_one_is_not() {
        let mut muted = conv("C2", "quiet");
        muted.unread = true;
        muted.is_muted = true;
        let mut unread = conv("C1", "loud");
        unread.unread = true;
        let s = state(vec![unread, muted, conv("C3", "read")]);
        let none = Selection::default();
        let a = select(&none, &cid("C1"), &s);
        assert_eq!((a.selected, a.pinned), (Some(cid("C1")), Some(cid("C1"))));
        let b = select(&none, &cid("C2"), &s);
        assert_eq!((b.selected, b.pinned), (Some(cid("C2")), None));
        let c = select(
            &Selection {
                selected: Some(cid("C1")),
                pinned: Some(cid("C1")),
            },
            &cid("C3"),
            &s,
        );
        assert_eq!((c.selected, c.pinned), (Some(cid("C3")), None));
    }

    #[test]
    fn reselecting_the_same_conversation_keeps_the_pin() {
        let mut s = state(vec![conv("C1", "a")]);
        let prev = Selection {
            selected: Some(cid("C1")),
            pinned: Some(cid("C1")),
        };
        s.conversations.get_mut(&cid("C1")).unwrap().unread = false;
        assert_eq!(select(&prev, &cid("C1"), &s), prev);
    }
}

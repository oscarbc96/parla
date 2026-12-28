//! The sidebar bridge: rows and sections equal the core's `sections`, the
//! request passes through, the text is localised, and the new change kinds fire.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use domain::sidebar::{self as core, MemberIndex, SidebarQuery};
use domain::test_support::{FakeFactory, FakeProvider, conv, member, uid};
use domain::{
    AccountInfo, Conversation, ConversationId, ConversationKind, ConversationPrefs, LiveCall,
    LiveCallId, NotifyLevel, ProviderEvent, WorkspaceState,
};
use parla_ffi::{
    ChangeKind, FirstSyncView, SessionFailure, SessionListener, SessionProviders, SidebarKind,
    SidebarLevel, SidebarPresence, SidebarRequest, SidebarRowView, SidebarSectionKey,
    SidebarSectionView, SidebarShowMore, Workspaces, sidebar_affected, sidebar_select_for,
    sidebar_view_for,
};
use settings::{SidebarSettings, WorkspaceKey};

fn state() -> WorkspaceState {
    let mut s = WorkspaceState::new(WorkspaceKey::new("fake", "acme"), 50);
    s.self_user = Some(uid("U1"));
    s.members.insert(uid("U1"), member("U1", "Ann"));
    s.members.insert(uid("U2"), member("U2", "Bo"));
    put(&mut s, conv("C1", "general"));
    put(
        &mut s,
        Conversation {
            unread: true,
            mentions: 2,
            ..conv("C2", "alpha")
        },
    );
    put(
        &mut s,
        Conversation {
            external: true,
            ..conv("C3", "shared")
        },
    );
    put(
        &mut s,
        Conversation {
            kind: ConversationKind::Direct,
            peer: Some(uid("U2")),
            ..conv("D1", "")
        },
    );
    put(
        &mut s,
        Conversation {
            kind: ConversationKind::Direct,
            peer: Some(uid("U9")),
            ..conv("D2", "")
        },
    );
    put(
        &mut s,
        Conversation {
            kind: ConversationKind::PrivateChannel,
            ..conv("P1", "secret")
        },
    );
    put(
        &mut s,
        Conversation {
            kind: ConversationKind::Group,
            participants: Arc::from([Arc::from("Bo"), Arc::from("Cy"), Arc::from("Di")]),
            ..conv("G1", "mpdm")
        },
    );
    s.live_calls.insert(
        ConversationId(Arc::from("C1")),
        LiveCall {
            id: LiveCallId(Arc::from("L1")),
            conversation: ConversationId(Arc::from("C1")),
            participants: Arc::from([uid("U1"), uid("U2")]),
            started: 0,
            created_by: None,
            is_dm: false,
            webinar: None,
            thread: None,
            invited: Arc::from([]),
            declined: Arc::from([]),
        },
    );
    s.presence.insert(uid("U2"), true);
    s.local_notify_prefs.insert(
        ConversationId(Arc::from("P1")),
        ConversationPrefs {
            level: NotifyLevel::All,
            muted: false,
        },
    );
    s
}

fn put(s: &mut WorkspaceState, c: Conversation) {
    s.conversations.insert(c.id.clone(), c);
}

fn req() -> SidebarRequest {
    SidebarRequest::default()
}

/// What the bridge must say for a core row, written out field by field.
fn expected_row(r: &core::SidebarRow, section: &str, unknown: &str) -> SidebarRowView {
    SidebarRowView {
        key: format!("{section}/{}", r.id.0),
        id: r.id.0.to_string(),
        label: match &r.label {
            core::RowLabel::Name(n) => n.to_string(),
            core::RowLabel::Unknown => unknown.to_string(),
        },
        kind: match r.kind {
            ConversationKind::Channel => SidebarKind::Channel,
            ConversationKind::PrivateChannel => SidebarKind::PrivateChannel,
            ConversationKind::Direct => SidebarKind::Direct,
            ConversationKind::Group => SidebarKind::Group,
        },
        unread: r.unread,
        mentions: r.mentions as i32,
        muted: r.muted,
        level: match r.level {
            NotifyLevel::Default => SidebarLevel::Default,
            NotifyLevel::All => SidebarLevel::All,
            NotifyLevel::Mentions => SidebarLevel::Mentions,
            NotifyLevel::Nothing => SidebarLevel::Nothing,
        },
        presence: r.presence.map(|p| match p {
            core::Presence::Active => SidebarPresence::Active,
            core::Presence::Away => SidebarPresence::Away,
        }),
        members: r.members as i32,
        live_call: r.live_call.map(|n| n as i32),
        external: r.external,
        peer: r.peer.as_ref().map(|p| p.0.to_string()),
        status: None,
        initials: match (&r.label, r.kind) {
            (core::RowLabel::Name(n), ConversationKind::Direct) => domain::initials(n),
            _ => String::new(),
        },
        accessibility_label: core::accessibility_label(
            r,
            &match &r.label {
                core::RowLabel::Name(n) => n.to_string(),
                core::RowLabel::Unknown => unknown.to_string(),
            },
            None,
            &i18n::Localizer::new(vec!["en".parse().unwrap()], &[]).unwrap(),
        ),
    }
}

fn expected_sections(
    s: &WorkspaceState,
    req: &SidebarRequest,
    titles: &[&str],
    unknown: &str,
) -> Vec<SidebarSectionView> {
    let collapsed: BTreeSet<core::SectionKey> = req.collapsed.iter().map(|k| (*k).into()).collect();
    let settings = SidebarSettings::default();
    let sel = req
        .selected
        .as_deref()
        .map(|i| ConversationId(Arc::from(i)));
    let pin = req.pinned.as_deref().map(|i| ConversationId(Arc::from(i)));
    let want = core::sections(
        s,
        &MemberIndex::build(s),
        &SidebarQuery {
            selected: sel.as_ref(),
            pinned: pin.as_ref(),
            dms_expanded: req.dms_expanded,
            collapsed: &collapsed,
            settings: &settings,
            unknown_name: unknown,
        },
    );
    assert_eq!(want.len(), titles.len(), "one title per core section");
    want.iter()
        .zip(titles)
        .map(|(w, t)| SidebarSectionView {
            key: w.key.into(),
            title: t.to_string(),
            collapsed: w.collapsed,
            collapsible: w.key.collapsible(),
            rows: w
                .rows
                .iter()
                .map(|r| expected_row(r, &w.key.key(), unknown))
                .collect(),
            more: w.more.map(|m| SidebarShowMore {
                hidden: m.hidden as i32,
                expanded: m.expanded,
                label: if m.expanded {
                    "Show fewer".into()
                } else {
                    format!("Show more ({})", m.hidden)
                },
            }),
        })
        .collect()
}

#[test]
fn sections_and_rows_equal_the_core_field_by_field() {
    let s = state();
    let view = sidebar_view_for(&s, &req(), "en");
    let want = expected_sections(
        &s,
        &req(),
        &["Unreads", "Channels", "Direct messages"],
        "Unknown",
    );
    assert_eq!(view.sections, want);
    let rows: Vec<&SidebarRowView> = view.sections.iter().flat_map(|s| &s.rows).collect();
    let row = |id: &str| rows.iter().find(|r| r.id == id).copied().unwrap();
    // The fixture must exercise what the equality is meant to cover.
    assert_eq!(row("P1").kind, SidebarKind::PrivateChannel);
    assert_eq!(row("P1").level, SidebarLevel::All);
    assert_eq!(row("G1").kind, SidebarKind::Group);
    assert_eq!(row("G1").members, 3);
    assert_eq!(row("D1").kind, SidebarKind::Direct);
    assert_eq!(row("C1").live_call, Some(2));
    assert_eq!(row("D1").presence, Some(SidebarPresence::Active));
    assert!(row("C3").external);
    assert_eq!((row("C2").unread, row("C2").mentions), (true, 2));
    assert!(!view.sections[0].collapsible);
}

#[test]
fn labels_are_localised_and_a_missing_peer_reads_unknown() {
    let s = state();
    for (locale, unknown, title) in [
        ("en", "Unknown", "Direct messages"),
        ("es", "Desconocido", "Mensajes directos"),
        ("ca", "Desconegut", "Missatges directes"),
    ] {
        let view = sidebar_view_for(&s, &req(), locale);
        let dms = view.sections.last().unwrap();
        assert_eq!(dms.title, title);
        let label = |id: &str| dms.rows.iter().find(|r| r.id == id).unwrap().label.clone();
        assert_eq!(label("D1"), "Bo");
        assert_eq!(label("D2"), unknown);
        assert_eq!(label("G1"), "Bo, Cy, Di");
    }
}

#[test]
fn collapsed_and_dms_expanded_pass_through() {
    let mut s = state();
    for i in 0..(domain::DIRECT_MESSAGES_SHOWN + 3) {
        put(
            &mut s,
            Conversation {
                kind: ConversationKind::Group,
                name: format!("g{i}").into(),
                ..conv(&format!("G{i}"), "g")
            },
        );
    }
    let folded = sidebar_view_for(&s, &req(), "en");
    let dms = folded.sections.last().unwrap();
    let more = dms.more.as_ref().expect("a capped section");
    assert!(!more.expanded && more.hidden > 0);
    assert_eq!(more.label, format!("Show more ({})", more.hidden));

    let open = sidebar_view_for(
        &s,
        &SidebarRequest {
            dms_expanded: true,
            collapsed: vec![SidebarSectionKey::Channels],
            ..req()
        },
        "en",
    );
    let more = open.sections.last().unwrap().more.as_ref().unwrap();
    assert!(more.expanded);
    assert_eq!((more.hidden, more.label.as_str()), (0, "Show fewer"));
    let channels = open
        .sections
        .iter()
        .find(|s| s.key == SidebarSectionKey::Channels)
        .unwrap();
    assert!(channels.collapsed);
    assert!(
        !channels.rows.iter().any(|r| r.id == "C1"),
        "folded rows are dropped"
    );
}

fn in_unreads(view: &parla_ffi::SidebarView, id: &str) -> bool {
    view.sections
        .iter()
        .find(|s| s.key == SidebarSectionKey::Unreads)
        .is_some_and(|s| s.rows.iter().any(|r| r.id == id))
}

#[test]
fn pinned_keeps_the_open_read_row_in_unreads_and_selected_survives_a_fold() {
    let s = state();
    let ask = |selected: Option<&str>, pinned: Option<&str>| SidebarRequest {
        selected: selected.map(Into::into),
        pinned: pinned.map(Into::into),
        ..req()
    };
    // Negative control: open but not pinned, a read row is not in Unreads.
    assert!(!in_unreads(
        &sidebar_view_for(&s, &ask(Some("C1"), None), "en"),
        "C1"
    ));
    // Pinned and open: it stays.
    assert!(in_unreads(
        &sidebar_view_for(&s, &ask(Some("C1"), Some("C1")), "en"),
        "C1"
    ));
    // Pinned one thing, open another: neither joins Unreads.
    let other = sidebar_view_for(&s, &ask(Some("C1"), Some("C3")), "en");
    assert!(!in_unreads(&other, "C1") && !in_unreads(&other, "C3"));
    // `selected` is what a folded section keeps; `pinned` alone is not.
    let fold = |selected, pinned| SidebarRequest {
        collapsed: vec![SidebarSectionKey::Channels],
        ..ask(selected, pinned)
    };
    let in_channels = |v: &parla_ffi::SidebarView, id: &str| {
        v.sections
            .iter()
            .find(|s| s.key == SidebarSectionKey::Channels)
            .is_some_and(|s| s.rows.iter().any(|r| r.id == id))
    };
    assert!(in_channels(
        &sidebar_view_for(&s, &fold(Some("C3"), None), "en"),
        "C3"
    ));
    assert!(!in_channels(
        &sidebar_view_for(&s, &fold(None, Some("C3")), "en"),
        "C3"
    ));
}

#[test]
fn presence_peer_level_and_mute_are_mirrored() {
    let mut s = state();
    s.presence.insert(uid("U2"), true);
    s.local_notify_prefs.insert(
        ConversationId(Arc::from("C1")),
        ConversationPrefs {
            level: NotifyLevel::Mentions,
            muted: true,
        },
    );
    let view = sidebar_view_for(&s, &req(), "en");
    let rows: Vec<_> = view.sections.iter().flat_map(|s| &s.rows).collect();
    let d1 = rows.iter().find(|r| r.id == "D1").unwrap();
    assert_eq!(d1.presence, Some(SidebarPresence::Active));
    assert_eq!(d1.peer.as_deref(), Some("U2"));
    // A direct row carries the initials of its peer's name, for the avatar.
    assert!(!d1.initials.is_empty());
    assert_eq!(d1.initials, domain::initials(&d1.label));
    let c1 = rows.iter().find(|r| r.id == "C1").unwrap();
    assert!(c1.muted);
    assert!(c1.initials.is_empty(), "a channel has no initials");
    assert_eq!(c1.level, SidebarLevel::Mentions);
    assert_eq!((c1.live_call, c1.peer.as_deref()), (Some(2), None));
    s.presence.insert(uid("U2"), false);
    let view = sidebar_view_for(&s, &req(), "en");
    let d1 = view
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .find(|r| r.id == "D1")
        .unwrap();
    assert_eq!(d1.presence, Some(SidebarPresence::Away));
}

struct Rec(Mutex<Vec<Vec<ChangeKind>>>);
impl SessionListener for Rec {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {}
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, kinds: Vec<ChangeKind>) {
        self.0.lock().unwrap().push(kinds);
    }
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let end = std::time::Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(std::time::Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_session_serves_the_sidebar_and_reports_notify_changes() {
    let p = Arc::new(FakeProvider::new("acme", uid("U1")).with_capabilities(
        domain::Capabilities {
            notify_prefs: true,
            ..Default::default()
        },
    ));
    p.add_conversation(conv("C1", "general"));
    p.add_member(member("U1", "Ann"));
    let factory = FakeFactory::default().with_provider(p.clone());
    factory.set_accounts(vec![AccountInfo {
        key: WorkspaceKey::new("fake", "acme"),
        name: Arc::from("Acme"),
        org: None,
        icon: None,
    }]);
    let providers =
        SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>]);
    let ws = Workspaces::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_| providers),
    )
    .unwrap();
    let rec = Arc::new(Rec(Mutex::new(Vec::new())));
    let s = ws.open("fake/acme".into(), rec.clone()).unwrap();
    wait_until("the sidebar fills", || {
        s.sidebar(req())
            .sections
            .iter()
            .any(|x| x.rows.iter().any(|r| r.id == "C1"))
    });
    let mut prefs = HashMap::new();
    prefs.insert(
        ConversationId(Arc::from("C1")),
        ConversationPrefs {
            level: NotifyLevel::Nothing,
            muted: true,
        },
    );
    p.push_event(ProviderEvent::NotifyPrefsChanged(prefs));
    wait_until("a sidebar change", || {
        rec.0
            .lock()
            .unwrap()
            .iter()
            .any(|k| k.contains(&ChangeKind::Sidebar))
    });
    let view = s.sidebar(req());
    let row = view
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .find(|r| r.id == "C1")
        .unwrap();
    assert!(row.muted);
    assert_eq!(row.level, SidebarLevel::Nothing);
}

#[test]
fn row_keys_are_unique_though_a_conversation_sits_in_two_sections() {
    let s = state();
    let view = sidebar_view_for(&s, &req(), "en");
    let rows: Vec<&SidebarRowView> = view.sections.iter().flat_map(|s| &s.rows).collect();
    // C2 is unread: it is listed in Unreads and in Channels.
    let c2: Vec<&str> = rows
        .iter()
        .filter(|r| r.id == "C2")
        .map(|r| r.key.as_str())
        .collect();
    assert_eq!(c2, ["unreads/C2", "channels/C2"]);
    let keys: BTreeSet<&str> = rows.iter().map(|r| r.key.as_str()).collect();
    assert_eq!(keys.len(), rows.len(), "every key is unique");
}

#[test]
fn request_defaults_and_counts_are_signed() {
    let r = SidebarRequest::default();
    assert_eq!((r.selected, r.pinned, r.dms_expanded), (None, None, false));
    assert!(r.collapsed.is_empty());
    let view = sidebar_view_for(&state(), &req(), "en");
    let g1 = view
        .sections
        .iter()
        .flat_map(|s| &s.rows)
        .find(|r| r.id == "G1")
        .unwrap();
    let _: i32 = g1.members;
    assert_eq!(g1.members, 3);
}

#[test]
fn a_direct_message_carries_its_peers_status_resolved_against_now() {
    use domain::{EmojiRef, Status};
    use parla_ffi::SidebarStatus;
    const NOW: i64 = 1_794_736_800;
    let mut s = state();
    let status = |glyph: Option<&str>, text: &str, expires: Option<i64>| Status {
        emoji: Some(EmojiRef {
            shortcode: "x".into(),
            unicode: glyph.map(Into::into),
            skin_tone: None,
        }),
        text: Arc::from(text),
        expires,
    };
    s.members.get_mut(&uid("U2")).unwrap().status =
        Some(status(Some("🎧"), " Focus ", Some(NOW + 60)));
    let at = |now: i64| SidebarRequest {
        now: Some(now),
        ..req()
    };
    let dm = |v: &parla_ffi::SidebarView| {
        v.sections
            .last()
            .unwrap()
            .rows
            .iter()
            .find(|r| r.id == "D1")
            .unwrap()
            .status
            .clone()
    };
    assert_eq!(
        dm(&sidebar_view_for(&s, &at(NOW), "en")),
        Some(SidebarStatus {
            glyph: "🎧".into(),
            text: Some("Focus".into()),
            label: "Focus".into(),
        })
    );
    assert_eq!(
        dm(&sidebar_view_for(&s, &at(NOW + 60), "en")),
        None,
        "expired"
    );
    s.members.get_mut(&uid("U2")).unwrap().status = Some(status(None, "No glyph", None));
    assert_eq!(
        dm(&sidebar_view_for(&s, &at(NOW), "en")),
        None,
        "no unicode glyph"
    );
    // Channels never carry one.
    let v = sidebar_view_for(&s, &at(NOW), "en");
    assert!(
        v.sections
            .iter()
            .flat_map(|x| &x.rows)
            .filter(|r| r.peer.is_none())
            .all(|r| r.status.is_none())
    );
}

#[test]
fn next_expiry_is_the_earliest_status_end_still_in_the_future() {
    use domain::{EmojiRef, Status};
    const NOW: i64 = 1_794_736_800;
    let mut s = state();
    let status = |expires: Option<i64>| Status {
        emoji: Some(EmojiRef {
            shortcode: "x".into(),
            unicode: Some("🎧".into()),
            skin_tone: None,
        }),
        text: Arc::from("Focus"),
        expires,
    };
    let at = |now: i64| SidebarRequest {
        now: Some(now),
        ..req()
    };
    // No status: nothing to re-pull for.
    assert_eq!(sidebar_view_for(&s, &at(NOW), "en").next_expiry, None);
    // A status that does not end: still nothing.
    s.members.get_mut(&uid("U2")).unwrap().status = Some(status(None));
    assert_eq!(sidebar_view_for(&s, &at(NOW), "en").next_expiry, None);
    // The earliest end of the statuses on show.
    s.members.get_mut(&uid("U2")).unwrap().status = Some(status(Some(NOW + 60)));
    assert_eq!(
        sidebar_view_for(&s, &at(NOW), "en").next_expiry,
        Some(NOW + 60)
    );
    // Once it ended there is nothing left to wait for.
    assert_eq!(sidebar_view_for(&s, &at(NOW + 60), "en").next_expiry, None);
}

#[test]
fn selecting_pins_an_unread_row_and_keeps_the_pin_on_a_reselect() {
    let mut s = state();
    put(
        &mut s,
        Conversation {
            unread: true,
            is_muted: true,
            ..conv("C8", "quiet")
        },
    );
    let a = sidebar_select_for(&s, &req(), "C2");
    assert_eq!(
        (a.selected.as_deref(), a.pinned.as_deref()),
        (Some("C2"), Some("C2"))
    );
    // Re-selecting the same conversation keeps the pin, even once it is read.
    s.conversations
        .get_mut(&ConversationId(Arc::from("C2")))
        .unwrap()
        .unread = false;
    assert_eq!(sidebar_select_for(&s, &a, "C2"), a);
    // Another read row moves the selection and drops the pin; other fields stay.
    let keep = SidebarRequest {
        dms_expanded: true,
        collapsed: vec![SidebarSectionKey::Channels],
        ..a.clone()
    };
    let b = sidebar_select_for(&s, &keep, "C1");
    assert_eq!(
        (b.selected.as_deref(), b.pinned.as_deref()),
        (Some("C1"), None)
    );
    assert!(b.dms_expanded && b.collapsed == [SidebarSectionKey::Channels]);
    // A muted unread row is not pinned.
    let m = sidebar_select_for(&s, &req(), "C8");
    assert_eq!(
        (m.selected.as_deref(), m.pinned.as_deref()),
        (Some("C8"), None)
    );
}

#[test]
fn only_sidebar_kinds_affect_the_sidebar() {
    for k in [
        ChangeKind::Conversations,
        ChangeKind::Members,
        ChangeKind::Sidebar,
        ChangeKind::Presence,
    ] {
        assert!(sidebar_affected(vec![k.clone()]), "{k:?}");
    }
    assert!(!sidebar_affected(vec![
        ChangeKind::Connection,
        ChangeKind::Session
    ]));
    assert!(!sidebar_affected(vec![]));
    assert!(sidebar_affected(vec![
        ChangeKind::Connection,
        ChangeKind::Presence
    ]));
}

#[test]
fn rows_carry_a_localised_accessibility_label() {
    let mut s = state();
    s.members.get_mut(&uid("U2")).unwrap().status = Some(domain::Status {
        emoji: Some(domain::EmojiRef {
            shortcode: "x".into(),
            unicode: Some("🎧".into()),
            skin_tone: None,
        }),
        text: Arc::from("Focus"),
        expires: None,
    });
    let label = |locale: &str, id: &str| {
        sidebar_view_for(&s, &req(), locale)
            .sections
            .iter()
            .flat_map(|x| x.rows.clone())
            .find(|r| r.id == id)
            .unwrap()
            .accessibility_label
    };
    assert_eq!(label("en", "C2"), "alpha, channel, unread, 2 mentions");
    assert_eq!(label("es", "C2"), "alpha, canal, sin leer, 2 menciones");
    assert_eq!(label("ca", "C2"), "alpha, canal, sense llegir, 2 mencions");
    assert_eq!(
        label("en", "C3"),
        "shared, channel, shared with other organisations"
    );
    assert_eq!(
        label("en", "D1"),
        "Bo, direct message, active, status: Focus"
    );
    assert_eq!(label("en", "D2"), "Unknown, direct message");
    assert_eq!(label("en", "G1"), "Bo, Cy, Di, group, 3 members");
}

#[test]
fn a_session_navigates_unread_and_neighbouring_conversations() {
    let p = Arc::new(FakeProvider::new("acme", uid("U1")));
    for (id, name, unread) in [
        ("C1", "general", false),
        ("C2", "alpha", true),
        ("C3", "zulu", true),
    ] {
        p.add_conversation(Conversation {
            unread,
            ..conv(id, name)
        });
    }
    p.add_member(member("U1", "Ann"));
    let factory = FakeFactory::default().with_provider(p.clone());
    factory.set_accounts(vec![AccountInfo {
        key: WorkspaceKey::new("fake", "acme"),
        name: Arc::from("Acme"),
        org: None,
        icon: None,
    }]);
    let providers =
        SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>]);
    let ws = Workspaces::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_| providers),
    )
    .unwrap();
    let rec = Arc::new(Rec(Mutex::new(Vec::new())));
    let s = ws.open("fake/acme".into(), rec).unwrap();
    wait_until("the sidebar fills", || {
        s.sidebar(req())
            .sections
            .iter()
            .flat_map(|x| &x.rows)
            .filter(|r| r.id == "C3")
            .count()
            == 2
    });
    let at = |id: &str| SidebarRequest {
        selected: Some(id.into()),
        ..req()
    };
    // Unreads lists C2, C3; Channels then lists C2 (alpha), C1, C3.
    assert_eq!(s.next_unread(req()).as_deref(), Some("C2"));
    assert_eq!(s.next_unread(at("C2")).as_deref(), Some("C3"));
    assert_eq!(s.next_unread(at("C3")).as_deref(), Some("C2"));
    assert_eq!(s.prev_unread(req()).as_deref(), Some("C3"));
    assert_eq!(s.prev_unread(at("C2")).as_deref(), Some("C3"));
    assert_eq!(
        s.adjacent_conversation(at("C3"), true).as_deref(),
        Some("C1")
    );
    assert_eq!(
        s.adjacent_conversation(at("C2"), false).as_deref(),
        Some("C1")
    );
}

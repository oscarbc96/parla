//! The sidebar bridge: rows and sections equal the core's `sections`, the
//! request passes through, the text is localised, and the new change kinds fire.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use domain::sidebar::{self as core, MemberIndex, SidebarQuery};
use domain::test_support::{FakeFactory, FakeProvider, conv, member, uid};
use domain::{
    AccountInfo, Changed, Conversation, ConversationId, ConversationKind, ConversationPrefs,
    NotifyLevel, ProviderEvent, WorkspaceState,
};
use parla_ffi::{
    ChangeKind, FirstSyncView, SessionFailure, SessionListener, SessionProviders, SidebarKind,
    SidebarLevel, SidebarPresence, SidebarRequest, SidebarSectionKey, Workspaces, change_kind,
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
    s
}

fn put(s: &mut WorkspaceState, c: Conversation) {
    s.conversations.insert(c.id.clone(), c);
}

fn req() -> SidebarRequest {
    SidebarRequest::default()
}

#[test]
fn sections_and_rows_match_the_core() {
    let s = state();
    let view = sidebar_view_for(&s, &req(), "en");
    let none = BTreeSet::new();
    let settings = SidebarSettings::default();
    let want = core::sections(
        &s,
        &MemberIndex::build(&s),
        &SidebarQuery {
            selected: None,
            pinned: None,
            dms_expanded: false,
            collapsed: &none,
            settings: &settings,
            unknown_name: "Unknown",
        },
    );
    assert_eq!(view.sections.len(), want.len());
    for (got, want) in view.sections.iter().zip(&want) {
        assert_eq!(SectionKeyOf(got.key), want.key, "{}", got.title);
        assert_eq!(got.collapsed, want.collapsed);
        let ids: Vec<&str> = got.rows.iter().map(|r| r.id.as_str()).collect();
        let want_ids: Vec<&str> = want.rows.iter().map(|r| &*r.id.0).collect();
        assert_eq!(ids, want_ids);
    }
    let titles: Vec<&str> = view.sections.iter().map(|s| s.title.as_str()).collect();
    assert_eq!(titles, ["Unreads", "Channels", "Direct messages"]);
    let unreads = &view.sections[0];
    assert!(!unreads.collapsible);
    assert!(view.sections[1].collapsible);
    let alpha = &unreads.rows[0];
    assert_eq!(
        (alpha.unread, alpha.mentions, alpha.kind),
        (true, 2, SidebarKind::Channel)
    );
    assert!(
        view.sections[1]
            .rows
            .iter()
            .any(|r| r.id == "C3" && r.external)
    );
}

/// The core key a bridge key stands for.
#[allow(non_snake_case)]
fn SectionKeyOf(k: SidebarSectionKey) -> core::SectionKey {
    match k {
        SidebarSectionKey::Starred => core::SectionKey::Starred,
        SidebarSectionKey::Unreads => core::SectionKey::Unreads,
        SidebarSectionKey::Custom { id } => core::SectionKey::Custom(id),
        SidebarSectionKey::Channels => core::SectionKey::Channels,
        SidebarSectionKey::DirectMessages => core::SectionKey::DirectMessages,
    }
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

#[test]
fn selected_and_pinned_keep_a_read_row_in_unreads() {
    let s = state();
    let view = sidebar_view_for(
        &s,
        &SidebarRequest {
            selected: Some("C1".into()),
            pinned: Some("C1".into()),
            ..req()
        },
        "en",
    );
    assert!(view.sections[0].rows.iter().any(|r| r.id == "C1"));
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
    let c1 = rows.iter().find(|r| r.id == "C1").unwrap();
    assert!(c1.muted);
    assert_eq!(c1.level, SidebarLevel::Mentions);
    assert_eq!((c1.live_call, c1.peer.as_deref()), (None, None));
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

#[test]
fn presence_notify_and_live_call_changes_have_their_own_kinds() {
    assert_eq!(change_kind(&Changed::Presence), Some(ChangeKind::Presence));
    assert_eq!(
        change_kind(&Changed::NotifyPrefs),
        Some(ChangeKind::Sidebar)
    );
    assert_eq!(change_kind(&Changed::LiveCalls), Some(ChangeKind::Sidebar));
    assert_eq!(change_kind(&Changed::Dnd), None);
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
    std::thread::sleep(Duration::from_millis(150));
    let at = rec.0.lock().unwrap().len();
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
            .skip(at)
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

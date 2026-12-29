//! The demo workspace the debug apps open for screenshots: it runs through the
//! real session (open, first sync, sidebar, select), nothing is faked in the
//! apps.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use parla_ffi::{
    ChangeKind, FirstSyncView, ParlaCore, SessionFailure, SessionListener, SidebarKind,
    SidebarRequest, SidebarSectionKey, SidebarView, ThreadRequest, TimelineItemKind,
    TimelineRequest, TimelineView, TopEdgeView,
};

#[derive(Default)]
struct Ready(Mutex<bool>, Condvar);

struct Listener(Arc<Ready>);

impl SessionListener for Listener {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, _: Vec<ChangeKind>) {}
}

/// The session and what must outlive it (its data directory and the service
/// that runs its thread).
fn open() -> (
    Arc<parla_ffi::Session>,
    (tempfile::TempDir, Arc<parla_ffi::Workspaces>),
) {
    let dir = tempfile::tempdir().unwrap();
    let core = ParlaCore::new(dir.path().display().to_string()).unwrap();
    let workspaces = core.fixture_workspaces().unwrap();
    let key = workspaces.list().remove(0).key;
    let ready = Arc::new(Ready::default());
    let session = workspaces
        .open(key, Arc::new(Listener(ready.clone())))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut g = ready.0.lock().unwrap();
    while !*g {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "the fixture session never got ready");
        g = ready.1.wait_timeout(g, left).unwrap().0;
    }
    drop(g);
    (session, (dir, workspaces))
}

/// The realtime events the demo queues (stars, presence, a live call) land
/// right after ready: wait for them by looking at the view itself.
fn settled(session: &parla_ffi::Session, request: &SidebarRequest) -> SidebarView {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let view = session.sidebar(request.clone());
        let starred = view
            .sections
            .iter()
            .any(|s| s.key == SidebarSectionKey::Starred);
        let live = view
            .sections
            .iter()
            .flat_map(|s| &s.rows)
            .any(|r| r.live_call.is_some());
        if starred && live {
            return view;
        }
        assert!(Instant::now() < deadline, "the demo never settled");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_fixture_session_serves_a_sidebar_through_the_real_view() {
    let (session, _dir) = open();
    let view = settled(&session, &SidebarRequest::default());
    let keys: Vec<_> = view.sections.iter().map(|s| s.key).collect();
    for k in [
        SidebarSectionKey::Unreads,
        SidebarSectionKey::Starred,
        SidebarSectionKey::Channels,
        SidebarSectionKey::DirectMessages,
    ] {
        assert!(keys.contains(&k), "{k:?} missing in {keys:?}");
    }
    let rows: Vec<_> = view.sections.iter().flat_map(|s| &s.rows).collect();
    assert!(rows.iter().any(|r| r.kind == SidebarKind::PrivateChannel));
    assert!(rows.iter().any(|r| r.kind == SidebarKind::Group));
    assert!(rows.iter().any(|r| r.external));
    assert!(rows.iter().any(|r| r.muted));
    let status = rows.iter().find_map(|r| r.status.as_ref());
    assert!(status.is_some(), "a person carries a status");
    // The status ends later: the view tells when to pull again.
    assert!(view.next_expiry.is_some());
    // The direct messages are capped; "show more" is the core's row.
    let dms = view
        .sections
        .iter()
        .find(|s| s.key == SidebarSectionKey::DirectMessages)
        .unwrap();
    let more = dms.more.as_ref().expect("capped direct messages");
    assert!(more.hidden > 0 && !more.expanded);
    let all = session.sidebar(SidebarRequest {
        dms_expanded: true,
        ..Default::default()
    });
    let expanded = all
        .sections
        .iter()
        .find(|s| s.key == SidebarSectionKey::DirectMessages)
        .unwrap();
    assert_eq!(
        expanded.rows.len(),
        dms.rows.len() + usize::try_from(more.hidden).unwrap()
    );
}

#[test]
fn selecting_in_the_fixture_session_pins_an_unread_row() {
    let (session, _dir) = open();
    let view = settled(&session, &SidebarRequest::default());
    let unread = view
        .sections
        .iter()
        .find(|s| s.key == SidebarSectionKey::Unreads)
        .and_then(|s| s.rows.first())
        .expect("an unread row");
    let next = session.select(SidebarRequest::default(), unread.id.clone());
    assert_eq!(next.selected.as_deref(), Some(unread.id.as_str()));
    assert_eq!(next.pinned.as_deref(), Some(unread.id.as_str()));
    // Opening it again changes nothing.
    assert_eq!(session.select(next.clone(), unread.id.clone()), next);
}

/// Opens `c` and waits for the timeline the first page gives (not the
/// loading edge).
fn opened(session: &parla_ffi::Session, c: &str) -> TimelineView {
    session.open(c.into());
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let view = session.timeline(TimelineRequest {
            conversation: c.into(),
            now: 1_741_700_000,
            tz: "UTC".into(),
        });
        if !matches!(view.top, TopEdgeView::Loading { .. }) {
            return view;
        }
        assert!(
            Instant::now() < deadline,
            "{c} never loaded: {:?}",
            view.top
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn count(v: &TimelineView, f: impl Fn(&TimelineItemKind) -> bool) -> usize {
    v.items.iter().filter(|i| f(&i.kind)).count()
}

#[test]
fn the_fixture_general_channel_has_history_for_every_timeline_state() {
    let (session, _dir) = open();
    let v = opened(&session, "C1");
    assert_eq!(v.top, TopEdgeView::LoadOlder);
    assert!(count(&v, |k| matches!(k, TimelineItemKind::Day { .. })) >= 1);
    assert_eq!(count(&v, |k| matches!(k, TimelineItemKind::New { .. })), 1);
    let rows: Vec<_> = v
        .items
        .iter()
        .filter_map(|i| match &i.kind {
            TimelineItemKind::Message { row } => Some(row),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 50, "the first page");
    assert!(rows.iter().any(|r| r.mentions_me));
    assert!(rows.iter().any(|r| r.edited));
    assert!(rows.iter().any(|r| r.reactions.iter().any(|x| x.mine)));
    assert!(rows.iter().any(|r| r.reactions.iter().any(|x| !x.mine)));
    assert!(
        rows.iter()
            .any(|r| r.thread.as_ref().is_some_and(|t| t.reply_count > 0))
    );
    assert!(rows.iter().any(|r| r.files.iter().any(|f| f.removed)));
    assert!(rows.iter().any(|r| r.files.len() >= 2));
    assert!(rows.iter().any(|r| r.notice));
    let blocks: Vec<_> = rows.iter().flat_map(|r| &r.blocks).collect();
    assert!(
        blocks
            .iter()
            .any(|b| matches!(b.kind, parla_ffi::RunBlockKind::Code { .. }))
    );
    assert!(blocks.iter().any(|b| b.quote > 0));
    assert!(
        blocks
            .iter()
            .any(|b| matches!(&b.kind, parla_ffi::RunBlockKind::Text { runs }
        if runs.iter().any(|r| matches!(r.target, Some(parla_ffi::RunTarget::Link { .. })))))
    );
    // The older page adds the first day's start.
    session.load_older("C1".into());
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let v = session.timeline(TimelineRequest {
            conversation: "C1".into(),
            now: 1_741_700_000,
            tz: "UTC".into(),
        });
        if matches!(v.top, TopEdgeView::Intro { .. }) {
            assert_eq!(count(&v, |k| matches!(k, TimelineItemKind::Day { .. })), 2);
            break;
        }
        assert!(Instant::now() < deadline, "the older page never arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn the_fixture_roadmap_and_the_direct_message_start_with_their_intros() {
    let (session, _dir) = open();
    let v = opened(&session, "C6");
    assert!(matches!(v.top, TopEdgeView::Intro { .. }));
    assert!(v.items.is_empty());
    let v = opened(&session, "D0");
    let TopEdgeView::Intro { title, line } = &v.top else {
        panic!("the start of history: {:?}", v.top);
    };
    assert_eq!(title, "Ada Lovelace");
    assert!(line.contains("Ada Lovelace"), "{line}");
    assert_eq!(
        count(&v, |k| matches!(k, TimelineItemKind::Message { .. })),
        3
    );
}

/// The demo person `-ParlaStartRoute profile` opens (P0, Ada): a loaded
/// profile with a title, a custom field, a status and a message button.
#[test]
fn the_fixture_has_a_profile_to_show() {
    let (session, _dir) = open();
    session.open_profile("P0".into());
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let v = session.profile(parla_ffi::ProfileRequest {
            user: "P0".into(),
            now: 1_741_700_000,
            tz: "UTC".into(),
        });
        if matches!(v.top, parla_ffi::ProfileTop::Loaded) {
            assert_eq!(v.name, "Ada Lovelace");
            assert!(v.title.is_some());
            assert!(!v.fields.is_empty());
            assert!(v.can_message);
            // Their own status stays on show (opening the profile copies
            // the profile's onto the member).
            assert_eq!(
                v.status.as_ref().map(|s| s.text.as_str()),
                Some("Heads down")
            );
            break;
        }
        assert!(Instant::now() < deadline, "the profile never loaded");
        std::thread::sleep(Duration::from_millis(20));
    }
    session.close_profile("P0".into());
}

#[test]
fn the_fixture_thread_has_the_replies_its_root_counts() {
    let (session, _dir) = open();
    opened(&session, "C1");
    let root = "1741687500.000100";
    session.open_thread("C1".into(), root.into(), None);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let v = session.thread(ThreadRequest {
            conversation: "C1".into(),
            root: root.into(),
            now: 1_741_700_000,
            tz: "UTC".into(),
        });
        let replies = v
            .items
            .iter()
            .filter(|i| matches!(i.kind, TimelineItemKind::Message { .. }))
            .count();
        if replies == 4 {
            break;
        }
        assert!(Instant::now() < deadline, "{replies} replies arrived");
        std::thread::sleep(Duration::from_millis(20));
    }
    // A reply that was not sent to the channel stays out of its timeline.
    let channel = session.timeline(TimelineRequest {
        conversation: "C1".into(),
        now: 1_741_700_000,
        tz: "UTC".into(),
    });
    let replies = [
        "1741687560.000100",
        "1741687890.000100",
        "1741688190.000100",
        "1741688490.000100",
    ];
    let leaked = channel.items.iter().any(
        |i| matches!(&i.kind, TimelineItemKind::Message { row } if replies.contains(&row.ts.as_str())),
    );
    assert!(!leaked, "thread replies in the channel timeline");
}

//! The demo workspace the debug apps open for screenshots: it runs through the
//! real session (open, first sync, sidebar, select), nothing is faked in the
//! apps.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use parla_ffi::{
    ChangeKind, FirstSyncView, ParlaCore, SessionFailure, SessionListener, SidebarKind,
    SidebarRequest, SidebarSectionKey, SidebarView,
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

fn open() -> (Arc<parla_ffi::Session>, tempfile::TempDir) {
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
    (session, dir)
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

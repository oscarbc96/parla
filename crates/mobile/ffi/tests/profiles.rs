//! A person's profile: `open_profile`, `profile`, `close_profile`,
//! `retry_profile`, `profile_affected` and `message_person`, over a fake
//! provider.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, Op, conv, member, uid};
use domain::{
    AccountInfo, Block, Capabilities, ContentParser, Conversation, ConversationKind, DndStatus,
    Inline, Message, Profile, ProfileField, ProviderError, ProviderEvent, RichText, Status, Style,
};
use parla_ffi::{
    ChangeKind, FirstSyncView, MessageOutcome, PresenceKind, ProfileRequest, ProfileTop,
    ProfileView, RunTarget, Session, SessionFailure, SessionListener, SessionProviders, Workspaces,
    profile_affected,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(200);
const NOW: i64 = 1_700_000_000;

#[derive(Default)]
struct Rec {
    ready: Mutex<bool>,
    kinds: Mutex<Vec<ChangeKind>>,
    cv: Condvar,
}

impl Rec {
    fn wait(&self, what: &str, pred: impl Fn(&[ChangeKind]) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut g = self.kinds.lock().unwrap();
        while !(*self.ready.lock().unwrap() && pred(&g)) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }

    fn has(&self, k: &ChangeKind) -> bool {
        self.kinds.lock().unwrap().contains(k)
    }
}

struct L(Arc<Rec>);

impl SessionListener for L {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {
        *self.0.ready.lock().unwrap() = true;
        let _g = self.0.kinds.lock().unwrap();
        self.0.cv.notify_all();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, kinds: Vec<ChangeKind>) {
        self.0.kinds.lock().unwrap().extend(kinds);
        self.0.cv.notify_all();
    }
}

/// Parses a field value: "link" is a tappable link, anything else plain.
struct Script;

impl ContentParser for Script {
    fn parse(&self, m: &Message) -> RichText {
        RichText::plain(&m.text)
    }

    fn parse_text(&self, text: &str) -> RichText {
        if text != "link" {
            return RichText::plain(text);
        }
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(vec![Inline::Link {
                url: Arc::from("https://example.com/page"),
                label: None,
                style: Style::default(),
            }])]),
        }
    }
}

struct Up {
    p: Arc<FakeProvider>,
    s: Arc<Session>,
    rec: Arc<Rec>,
    _ws: Arc<Workspaces>,
}

fn dm(id: &str, peer: &str) -> Conversation {
    Conversation {
        kind: ConversationKind::Direct,
        peer: Some(uid(peer)),
        ..conv(id, "")
    }
}

fn profile(user: &str, name: &str) -> Profile {
    Profile {
        user: uid(user),
        display_name: name.into(),
        own_display_name: name.into(),
        real_name: name.into(),
        title: None,
        pronouns: None,
        tz: None,
        status: None,
        email: None,
        phone: None,
        fields: Vec::new(),
        image: None,
        is_bot: false,
        deleted: false,
    }
}

fn caps() -> Capabilities {
    Capabilities {
        status: true,
        dnd: true,
        presence_watch: true,
        open_direct: true,
        ..Capabilities::default()
    }
}

fn start() -> Up {
    start_with(|_| {}, true)
}

fn start_with(setup: impl FnOnce(&FakeProvider), wait_ready: bool) -> Up {
    start_caps(caps(), setup, wait_ready)
}

fn start_caps(c: Capabilities, setup: impl FnOnce(&FakeProvider), wait_ready: bool) -> Up {
    let p = FakeProvider::new("acme", uid("U1")).with_capabilities(c);
    p.add_conversation(conv("C1", "general"));
    p.add_conversation(dm("D2", "U2"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    p.add_member(member("U3", "Cy"));
    p.set_profile(profile("U1", "Ann"));
    p.set_profile(profile("U2", "Bo"));
    p.set_profile(profile("U3", "Cy"));
    setup(&p);
    let p = Arc::new(p);
    let factory = FakeFactory::default()
        .with_provider(p.clone())
        .with_parser(Arc::new(Script));
    factory.set_accounts(vec![AccountInfo {
        key: WorkspaceKey::new("fake", "acme"),
        name: Arc::from("Acme"),
        org: None,
        icon: None,
    }]);
    let providers =
        SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>])
            .with_presence_debounce(Duration::from_millis(20));
    let ws = Workspaces::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_| providers),
    )
    .unwrap();
    let rec = Arc::new(Rec::default());
    let s = ws
        .open("fake/acme".into(), Arc::new(L(rec.clone())))
        .unwrap();
    if wait_ready {
        rec.wait("ready", |_| true);
    }
    Up { p, s, rec, _ws: ws }
}

fn req(user: &str, now: i64, tz: &str) -> ProfileRequest {
    ProfileRequest {
        user: user.into(),
        now,
        tz: tz.into(),
    }
}

/// Pulls the profile until `pred` holds.
fn wait_view(
    s: &Session,
    request: ProfileRequest,
    what: &str,
    pred: impl Fn(&ProfileView) -> bool,
) -> ProfileView {
    let deadline = Instant::now() + WAIT;
    loop {
        let v = s.profile(request.clone());
        if pred(&v) {
            return v;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {v:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn loaded(s: &Session, user: &str) -> ProfileView {
    wait_view(s, req(user, NOW, "UTC"), "loaded", |v| {
        v.top == ProfileTop::Loaded
    })
}

fn watches(p: &FakeProvider) -> Vec<Vec<domain::UserId>> {
    p.calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::WatchPresence(u) => Some(u),
            _ => None,
        })
        .collect()
}

fn wait_last_watch(p: &FakeProvider, want: Vec<domain::UserId>) {
    let deadline = Instant::now() + WAIT;
    while watches(p).last() != Some(&want) {
        assert!(
            Instant::now() < deadline,
            "watches: {:?}, wanted {want:?}",
            watches(p)
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_profile_is_loading_then_loaded() {
    let Up { p, s, rec, _ws } = start();
    p.set_profile(Profile {
        title: Some("Engineer".into()),
        pronouns: Some("they/them".into()),
        real_name: "Bo Real".into(),
        ..profile("U2", "Bo")
    });
    assert_eq!(s.profile(req("U2", NOW, "UTC")).top, ProfileTop::Loading);
    s.open_profile("U2".into());
    rec.wait("profile change", |k| {
        k.contains(&ChangeKind::Profile { user: "U2".into() })
    });
    let v = loaded(&s, "U2");
    assert_eq!(v.name, "Bo");
    assert_eq!(v.secondary_name.as_deref(), Some("Bo Real"));
    assert_eq!(v.title.as_deref(), Some("Engineer"));
    assert_eq!(v.pronouns.as_deref(), Some("they/them"));
    assert_eq!(v.avatar, "BO");
    assert!(!v.is_own);
    assert!(v.can_message);
    assert_eq!(v.dm_conversation.as_deref(), Some("D2"));
    assert_eq!(v.presence.kind, PresenceKind::Unknown);
    assert_eq!(v.accessibility_label, "Bo, Bo Real, Engineer, they/them");
}

#[test]
fn a_failed_profile_is_retried() {
    let Up { p, s, rec, _ws } = start_with(
        |p| {
            // Nothing for U4: the fake answers "not found".
            p.add_member(member("U4", "Di"));
        },
        true,
    );
    s.open_profile("U4".into());
    let v = wait_view(&s, req("U4", NOW, "UTC"), "failed", |v| {
        matches!(v.top, ProfileTop::Failed { .. })
    });
    assert_eq!(v.name, "Di");
    assert_eq!(v.message_label, "Message");
    assert_eq!(v.message_busy_label, "Opening the conversation");
    let ProfileTop::Failed { line, retry_label } = v.top else {
        unreachable!()
    };
    assert_eq!(line, "Could not load this profile.");
    assert_eq!(retry_label, "Try again");
    p.set_profile(profile("U4", "Di"));
    // Not failed: ignored.
    s.retry_profile("U2".into());
    s.retry_profile("U4".into());
    loaded(&s, "U4");
    assert!(rec.has(&ChangeKind::Profile { user: "U4".into() }));
}

#[test]
fn viewers_pair_with_closes_and_the_latest_still_viewed_is_open() {
    let Up { p, s, _ws, .. } = start();
    s.open_profile("U2".into());
    wait_last_watch(&p, vec![uid("U2")]);
    s.open_profile("U2".into());
    s.open_profile("U3".into());
    wait_last_watch(&p, vec![uid("U3")]);
    // U3 closes: the one below shows again.
    s.close_profile("U3".into());
    wait_last_watch(&p, vec![uid("U2")]);
    // A repeat open needs two closes.
    s.close_profile("U2".into());
    std::thread::sleep(QUIET);
    assert_eq!(watches(&p).last(), Some(&vec![uid("U2")]));
    s.close_profile("U2".into());
    wait_last_watch(&p, vec![]);
    // A stray close is ignored.
    let n = watches(&p).len();
    s.close_profile("U2".into());
    s.close_profile("nobody".into());
    std::thread::sleep(QUIET);
    assert_eq!(watches(&p).len(), n);
}

#[test]
fn end_releases_every_viewer_and_later_calls_do_nothing() {
    let Up { p, s, _ws, .. } = start();
    s.open_profile("U2".into());
    s.open_profile("U2".into());
    wait_last_watch(&p, vec![uid("U2")]);
    s.end();
    s.open_profile("U3".into());
    s.close_profile("U2".into());
    std::thread::sleep(QUIET);
    assert!(!watches(&p).contains(&vec![uid("U3")]));
}

#[test]
fn profile_affected_follows_the_rule() {
    let u = || "U2".to_string();
    let mine = ChangeKind::Profile { user: u() };
    let other = ChangeKind::Profile { user: "U3".into() };
    assert!(profile_affected(vec![mine.clone()], u()));
    assert!(!profile_affected(vec![other], u()));
    assert!(profile_affected(vec![ChangeKind::Members], u()));
    assert!(profile_affected(vec![ChangeKind::Presence], u()));
    assert!(profile_affected(vec![ChangeKind::Conversations], u()));
    assert!(!profile_affected(vec![ChangeKind::Sidebar], u()));
    assert!(!profile_affected(vec![], u()));
}

#[test]
fn presence_follows_the_provider_and_do_not_disturb_wins() {
    let Up { p, s, rec, _ws } = start_with(
        |p| {
            p.set_dnd_user(
                uid("U3"),
                DndStatus {
                    enabled: true,
                    next_start: Some(NOW - 10),
                    next_end: Some(NOW + 100),
                    snooze_until: None,
                },
            );
        },
        true,
    );
    s.open_profile("U2".into());
    wait_last_watch(&p, vec![uid("U2")]);
    p.push_event(ProviderEvent::Presence {
        user: uid("U2"),
        active: true,
    });
    let v = wait_view(&s, req("U2", NOW, "UTC"), "active", |v| {
        v.presence.kind == PresenceKind::Active
    });
    assert_eq!(v.presence.label, "Active");
    assert_eq!(v.accessibility_label, "Bo, Active");
    p.push_event(ProviderEvent::Presence {
        user: uid("U2"),
        active: false,
    });
    let v = wait_view(&s, req("U2", NOW, "UTC"), "away", |v| {
        v.presence.kind == PresenceKind::Away
    });
    assert_eq!(v.presence.label, "Away");
    rec.wait("presence kind", |k| k.contains(&ChangeKind::Presence));
    s.open_profile("U3".into());
    let v = wait_view(&s, req("U3", NOW, "UTC"), "dnd", |v| {
        v.presence.kind == PresenceKind::Dnd
    });
    assert_eq!(v.presence.label, "Do not disturb");
    assert_eq!(v.refresh_at, Some(NOW + 100));
    // Over: back to unknown.
    let v = s.profile(req("U3", NOW + 101, "UTC"));
    assert_eq!(v.presence.kind, PresenceKind::Unknown);
}

#[test]
fn a_deactivated_person_is_offline() {
    let Up { s, _ws, .. } = start_with(
        |p| {
            p.set_profile(Profile {
                deleted: true,
                ..profile("U2", "Bo")
            });
        },
        true,
    );
    s.open_profile("U2".into());
    let v = loaded(&s, "U2");
    assert_eq!(v.presence.kind, PresenceKind::Offline);
    assert_eq!(v.presence.label, "Offline");
}

#[test]
fn a_status_shows_only_while_it_lasts() {
    let end = NOW + 600;
    let Up { s, _ws, .. } = start_with(
        |p| {
            p.set_profile(Profile {
                status: Some(Status {
                    emoji: None,
                    text: "Lunch".into(),
                    expires: Some(end),
                }),
                ..profile("U2", "Bo")
            });
        },
        true,
    );
    s.open_profile("U2".into());
    let v = loaded(&s, "U2");
    let st = v.status.expect("status");
    assert_eq!(st.text, "Lunch");
    assert!(
        st.until_label
            .as_deref()
            .is_some_and(|l| l.starts_with("Until "))
    );
    assert_eq!(v.refresh_at, Some(end));
    assert!(
        v.accessibility_label.ends_with("Lunch"),
        "{}",
        v.accessibility_label
    );
    let later = s.profile(req("U2", end, "UTC"));
    assert!(later.status.is_none());
    assert_eq!(later.refresh_at, None);
}

#[test]
fn the_local_time_shows_only_in_another_zone() {
    let Up { s, _ws, .. } = start_with(
        |p| {
            p.set_profile(Profile {
                tz: Some("Asia/Tokyo".into()),
                ..profile("U2", "Bo")
            });
        },
        true,
    );
    s.open_profile("U2".into());
    loaded(&s, "U2");
    let v = s.profile(req("U2", NOW, "UTC"));
    let label = v.local_time_label.expect("another zone");
    assert!(label.contains("Tokyo"), "{label}");
    assert!(label.contains("9 hours ahead"), "{label}");
    assert_eq!(v.refresh_at, Some((NOW / 60 + 1) * 60));
    let same = s.profile(req("U2", NOW, "Asia/Tokyo"));
    assert_eq!(same.local_time_label, None);
    assert_eq!(same.refresh_at, None);
}

#[test]
fn fields_carry_tappable_runs() {
    let Up { s, _ws, .. } = start_with(
        |p| {
            p.set_profile(Profile {
                fields: vec![
                    ProfileField {
                        id: "f1".into(),
                        label: "Site".into(),
                        value: "link".into(),
                    },
                    ProfileField {
                        id: "f2".into(),
                        label: "Desk".into(),
                        value: "B4".into(),
                    },
                    ProfileField {
                        id: "f3".into(),
                        label: "Empty".into(),
                        value: "".into(),
                    },
                ],
                ..profile("U2", "Bo")
            });
        },
        true,
    );
    s.open_profile("U2".into());
    let v = loaded(&s, "U2");
    let labels: Vec<_> = v.fields.iter().map(|f| f.label.as_str()).collect();
    assert_eq!(labels, ["Site", "Desk"]);
    assert!(matches!(
        &v.fields[0].value[0].target,
        Some(RunTarget::Link { url }) if url == "https://example.com/page"
    ));
    assert_eq!(v.fields[1].value[0].text, "B4");
    assert_eq!(v.fields[1].value[0].target, None);
}

#[test]
fn the_own_profile_is_own_and_cannot_be_messaged() {
    let Up { s, _ws, .. } = start();
    s.open_profile("U1".into());
    let v = loaded(&s, "U1");
    assert!(v.is_own);
    assert!(!v.can_message);
    assert!(matches!(
        s.message_person("U1".into()),
        MessageOutcome::Rejected { .. }
    ));
}

#[test]
fn message_person_opens_waits_or_rejects() {
    let Up { p, s, rec, _ws } = start();
    assert_eq!(
        s.message_person("U2".into()),
        MessageOutcome::Open {
            conversation: "D2".into()
        }
    );
    s.open_profile("U3".into());
    let v = loaded(&s, "U3");
    assert!(v.can_message);
    assert_eq!(v.dm_conversation, None);
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    let v = wait_view(&s, req("U3", NOW, "UTC"), "dm", |v| {
        v.dm_conversation.is_some()
    });
    assert_eq!(v.dm_conversation.as_deref(), Some("dm-U3"));
    assert!(rec.has(&ChangeKind::Conversations));
    assert!(p.calls().contains(&Call::OpenDirect(uid("U3"))));
    assert_eq!(
        s.message_person("U3".into()),
        MessageOutcome::Open {
            conversation: "dm-U3".into()
        }
    );
}

#[test]
fn message_person_is_rejected_when_the_provider_cannot_open_one() {
    let Up { s, _ws, .. } = start_caps(
        Capabilities {
            open_direct: false,
            ..caps()
        },
        |_| {},
        true,
    );
    s.open_profile("U3".into());
    assert!(!loaded(&s, "U3").can_message);
    assert_eq!(
        s.message_person("U3".into()),
        MessageOutcome::Rejected {
            text: "You can't message this person here.".into()
        }
    );
    assert!(matches!(
        s.message_person("U2".into()),
        MessageOutcome::Open { .. }
    ));
}

#[test]
fn a_failed_message_open_is_reported_on_the_profile_until_the_next_try() {
    let Up { p, s, rec, _ws } = start();
    s.open_profile("U3".into());
    loaded(&s, "U3");
    p.fail_next(Op::OpenDirect, ProviderError::Network("down".into()));
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    let v = wait_view(&s, req("U3", NOW, "UTC"), "message error", |v| {
        v.message_error.is_some()
    });
    assert_eq!(
        v.message_error.as_deref(),
        Some("Could not open the conversation. Try again.")
    );
    assert_eq!(v.dm_conversation, None);
    assert!(rec.has(&ChangeKind::Profile { user: "U3".into() }));
    // The next try clears it and succeeds.
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    let v = wait_view(&s, req("U3", NOW, "UTC"), "dm", |v| {
        v.dm_conversation.is_some()
    });
    assert_eq!(v.message_error, None);
}

#[test]
fn a_closed_direct_message_is_reopened_and_returned() {
    let Up { p, s, _ws, .. } = start_with(
        |p| {
            p.add_member(member("U4", "Di"));
            p.set_profile(profile("U4", "Di"));
            p.add_conversation(Conversation {
                is_open: false,
                ..dm("D4", "U4")
            });
        },
        true,
    );
    assert_eq!(
        s.message_person("U4".into()),
        MessageOutcome::Open {
            conversation: "D4".into()
        }
    );
    let deadline = Instant::now() + WAIT;
    while !p.calls().contains(&Call::OpenDirect(uid("U4"))) {
        assert!(Instant::now() < deadline, "no OpenDirect for a closed DM");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_deactivated_person_cannot_be_messaged() {
    let Up { s, _ws, .. } = start_with(
        |p| {
            p.set_profile(Profile {
                deleted: true,
                ..profile("U3", "Cy")
            });
        },
        true,
    );
    s.open_profile("U3".into());
    let v = wait_view(&s, req("U3", NOW, "UTC"), "deactivated", |v| {
        v.deactivated_label.is_some()
    });
    assert_eq!(v.deactivated_label.as_deref(), Some("Deactivated"));
    assert!(!v.can_message);
    assert_eq!(
        s.message_person("U3".into()),
        MessageOutcome::Rejected {
            text: "Deactivated".into()
        }
    );
}

#[test]
fn a_status_ending_another_day_refreshes_at_the_next_local_midnight() {
    let end = NOW + 2 * 86_400;
    let Up { s, _ws, .. } = start_with(
        |p| {
            p.set_profile(Profile {
                status: Some(Status {
                    emoji: None,
                    text: "Away".into(),
                    expires: Some(end),
                }),
                ..profile("U2", "Bo")
            });
        },
        true,
    );
    s.open_profile("U2".into());
    let v = loaded(&s, "U2");
    // 2023-11-15 00:00 UTC.
    assert_eq!(v.refresh_at, Some(1_700_006_400));
}

#[test]
fn the_secondary_name_compares_with_the_shown_name() {
    let Up { s, _ws, .. } = start_with(
        |p| {
            // No display name: the real name is shown, so it is not repeated.
            p.set_profile(Profile {
                display_name: "".into(),
                real_name: "Bo Real".into(),
                ..profile("U2", "Bo")
            });
        },
        true,
    );
    s.open_profile("U2".into());
    let v = loaded(&s, "U2");
    assert_eq!(v.name, "Bo Real");
    assert_eq!(v.secondary_name, None);
}

#[test]
fn nothing_works_before_ready() {
    let Up { p, s, _ws, .. } = start_with(
        |p| p.fail_next(Op::Bootstrap, ProviderError::Network("down".into())),
        false,
    );
    std::thread::sleep(QUIET);
    let MessageOutcome::Rejected { text } = s.message_person("U2".into()) else {
        panic!("rejected before ready");
    };
    assert_eq!(text, "Not connected yet. Try again in a moment.");
    s.open_profile("U2".into());
    std::thread::sleep(QUIET);
    assert!(watches(&p).is_empty());
}

#[test]
fn a_deactivated_person_with_a_direct_message_opens_it() {
    let Up { s, _ws, .. } = start_with(
        |p| {
            p.set_profile(Profile {
                deleted: true,
                ..profile("U4", "Di")
            });
            p.add_member(member("U4", "Di"));
            p.add_conversation(dm("D4", "U4"));
        },
        true,
    );
    s.open_profile("U4".into());
    let v = wait_view(&s, req("U4", NOW, "UTC"), "dm", |v| {
        v.deactivated_label.is_some() && v.dm_conversation.is_some()
    });
    assert!(v.can_message);
    assert!(matches!(
        s.message_person("U4".into()),
        MessageOutcome::Open { .. }
    ));
}

#[test]
fn a_rejected_message_clears_an_old_message_error() {
    let Up { p, s, _ws, .. } = start();
    s.open_profile("U3".into());
    loaded(&s, "U3");
    p.fail_next(Op::OpenDirect, ProviderError::Network("down".into()));
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    wait_view(&s, req("U3", NOW, "UTC"), "message error", |v| {
        v.message_error.is_some()
    });
    // Any later call clears it, a rejected one too (`U1` is the signed-in user).
    assert!(matches!(
        s.message_person("U1".into()),
        MessageOutcome::Rejected { .. }
    ));
    wait_view(&s, req("U3", NOW, "UTC"), "cleared", |v| {
        v.message_error.is_none()
    });
}

fn profile_events(rec: &Rec, user: &str) -> usize {
    rec.kinds
        .lock()
        .unwrap()
        .iter()
        .filter(|k| **k == ChangeKind::Profile { user: user.into() })
        .count()
}

fn wait_profile_event(rec: &Rec, user: &str, after: usize) {
    let deadline = Instant::now() + WAIT;
    while profile_events(rec, user) <= after {
        assert!(Instant::now() < deadline, "no Profile event for {user}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn message_pending_is_set_when_message_person_returns_and_cleared_by_the_dm() {
    let Up { p, s, rec, _ws } = start();
    s.open_profile("U3".into());
    assert!(!loaded(&s, "U3").message_pending);
    p.hold(Op::OpenDirect);
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    // Synchronously, before the core has seen the command.
    assert!(s.profile(req("U3", NOW, "UTC")).message_pending);
    // The flip is told.
    let n = profile_events(&rec, "U3");
    s.profile(req("U3", NOW, "UTC"));
    p.release();
    let v = wait_view(&s, req("U3", NOW, "UTC"), "dm", |v| {
        v.dm_conversation.is_some()
    });
    assert!(!v.message_pending);
    wait_profile_event(&rec, "U3", n);
}

#[test]
fn a_failed_open_replaces_message_pending_with_the_error() {
    let Up { p, s, rec, _ws } = start();
    s.open_profile("U3".into());
    loaded(&s, "U3");
    p.hold(Op::OpenDirect);
    p.fail_next(Op::OpenDirect, ProviderError::Network("down".into()));
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    assert!(s.profile(req("U3", NOW, "UTC")).message_pending);
    let n = profile_events(&rec, "U3");
    p.release();
    let v = wait_view(&s, req("U3", NOW, "UTC"), "error", |v| {
        v.message_error.is_some()
    });
    assert!(!v.message_pending);
    wait_profile_event(&rec, "U3", n);
}

#[test]
fn a_later_message_person_clears_an_old_error_at_once() {
    let Up { p, s, _ws, .. } = start();
    s.open_profile("U3".into());
    loaded(&s, "U3");
    p.fail_next(Op::OpenDirect, ProviderError::Network("down".into()));
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    wait_view(&s, req("U3", NOW, "UTC"), "error", |v| {
        v.message_error.is_some()
    });
    p.hold(Op::OpenDirect);
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    let v = s.profile(req("U3", NOW, "UTC"));
    assert!(v.message_pending);
    assert_eq!(v.message_error, None);
    // Still so once the core has seen the command.
    std::thread::sleep(QUIET);
    let v = s.profile(req("U3", NOW, "UTC"));
    assert!(v.message_pending);
    assert_eq!(v.message_error, None);
    p.release();
}

#[test]
fn closing_the_profile_clears_message_pending() {
    let Up { p, s, rec, _ws } = start();
    s.open_profile("U3".into());
    loaded(&s, "U3");
    p.hold(Op::OpenDirect);
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    std::thread::sleep(QUIET);
    assert!(s.profile(req("U3", NOW, "UTC")).message_pending);
    let n = profile_events(&rec, "U3");
    s.close_profile("U3".into());
    wait_view(&s, req("U3", NOW, "UTC"), "cleared", |v| !v.message_pending);
    wait_profile_event(&rec, "U3", n);
    p.release();
}

#[test]
fn another_profile_opening_clears_message_pending() {
    let Up { p, s, rec, _ws } = start();
    s.open_profile("U3".into());
    loaded(&s, "U3");
    p.hold(Op::OpenDirect);
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    std::thread::sleep(QUIET);
    let n = profile_events(&rec, "U3");
    s.open_profile("U2".into());
    wait_view(&s, req("U3", NOW, "UTC"), "cleared", |v| !v.message_pending);
    wait_profile_event(&rec, "U3", n);
    p.release();
}

fn direct_calls(p: &FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, Call::OpenDirect(_)))
        .count()
}

#[test]
fn an_ask_while_an_older_one_is_in_flight_arms_onto_it() {
    let Up { p, s, _ws, .. } = start();
    s.open_profile("U3".into());
    loaded(&s, "U3");
    p.hold(Op::OpenDirect);
    p.fail_next(Op::OpenDirect, ProviderError::Network("down".into()));
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    std::thread::sleep(QUIET);
    // The person leaves the screen and comes back, and asks again.
    s.close_profile("U3".into());
    s.open_profile("U3".into());
    loaded(&s, "U3");
    assert_eq!(s.message_person("U3".into()), MessageOutcome::Pending);
    std::thread::sleep(QUIET);
    p.release();
    let v = wait_view(&s, req("U3", NOW, "UTC"), "settled", |v| !v.message_pending);
    assert!(v.message_error.is_some(), "{v:?}");
    std::thread::sleep(QUIET);
    assert_eq!(direct_calls(&p), 0);
}

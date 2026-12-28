//! `Session.open`, `focus`, `load_older` and `retry_history`: the core runs the
//! conversation's history and read marker through `effects::Runner`.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use domain::test_support::{Call, FakeFactory, FakeProvider, Op, conv, member, msg, ts, uid};
use domain::{
    AccountInfo, Capabilities, Conversation, EmojiRef, FileKind, FileRef, Message, ProviderError,
    ProviderEvent, Reaction,
};
use parla_ffi::{
    BroadcastContext, ChangeKind, FirstSyncView, RunBlockKind, RunTarget, Session, SessionFailure,
    SessionListener, SessionProviders, SidebarKind, TimelineItemKind, TimelineRequest,
    TimelineView, TopEdgeView, Workspaces, timeline_affected,
};
use settings::WorkspaceKey;

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(300);

#[derive(Default)]
struct Rec {
    ready: Mutex<bool>,
    batches: Mutex<Vec<Vec<ChangeKind>>>,
    cv: Condvar,
}

impl Rec {
    fn wait(&self, what: &str, pred: impl Fn(&[Vec<ChangeKind>], bool) -> bool) {
        let deadline = Instant::now() + WAIT;
        let mut g = self.batches.lock().unwrap();
        while !pred(&g, *self.ready.lock().unwrap()) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "timed out waiting for {what}");
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }

    /// The batches that touched the timeline of `c`.
    fn timeline_batches(&self, c: &str) -> usize {
        self.batches
            .lock()
            .unwrap()
            .iter()
            .filter(|k| own(k, c))
            .count()
    }

    fn wait_timeline(&self, c: &str, n: usize) {
        self.wait(&format!("{n} timeline batches of {c}"), |b, _| {
            b.iter().filter(|k| own(k, c)).count() >= n
        });
    }
}

/// The batch carries the `Timeline` kind of `c` itself (not the wider
/// `timeline_affected` rule).
fn own(kinds: &[ChangeKind], c: &str) -> bool {
    kinds
        .iter()
        .any(|k| matches!(k, ChangeKind::Timeline { conversation } if conversation == c))
}

struct L(Arc<Rec>);

impl SessionListener for L {
    fn on_first_sync(&self, _: FirstSyncView) {}
    fn on_ready(&self) {
        *self.0.ready.lock().unwrap() = true;
        let _g = self.0.batches.lock().unwrap();
        self.0.cv.notify_all();
    }
    fn on_failed(&self, _: SessionFailure) {}
    fn on_changed(&self, kinds: Vec<ChangeKind>) {
        self.0.batches.lock().unwrap().push(kinds);
        self.0.cv.notify_all();
    }
}

struct Up {
    p: Arc<FakeProvider>,
    s: Arc<Session>,
    rec: Arc<Rec>,
    /// Kept so the session thread outlives the test body.
    _ws: Arc<Workspaces>,
}

/// `count` messages in C1, ascending; C2 has one.
fn start(count: usize) -> Up {
    start_with(count, false)
}

/// As `start`; with `latest` the bootstrap says C1's newest message and that
/// it is unread, as a real provider's does.
fn start_with(count: usize, latest: bool) -> Up {
    let p = FakeProvider::new("acme", uid("U1"));
    p.add_conversation(if latest {
        Conversation {
            latest: Some(ts(&format!("{count:010}.000000"))),
            unread: true,
            ..conv("C1", "general")
        }
    } else {
        conv("C1", "general")
    });
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    for i in 1..=count {
        p.add_message(msg("C1", &format!("{i:010}.000000"), &format!("m{i}")));
    }
    p.add_message(msg("C2", "0000000001.000000", "hi"));
    up(p)
}

/// A session over `p`, which has the members U1 and U2.
fn up(p: FakeProvider) -> Up {
    let p = Arc::new(p);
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
    let rec = Arc::new(Rec::default());
    let s = ws
        .open("fake/acme".into(), Arc::new(L(rec.clone())))
        .unwrap();
    rec.wait("ready", |_, ready| ready);
    Up { p, s, rec, _ws: ws }
}

fn marks(p: &FakeProvider) -> usize {
    p.calls()
        .iter()
        .filter(|c| matches!(c, Call::MarkRead { .. }))
        .count()
}

fn wait_marks(p: &FakeProvider, n: usize) {
    let deadline = Instant::now() + WAIT;
    while marks(p) < n {
        assert!(Instant::now() < deadline, "no mark read: {:?}", p.calls());
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn open_emits_timeline_for_that_conversation_only() {
    let Up { s, rec, _ws, .. } = start(3);
    s.open("C1".into());
    // The open itself, then the first page.
    rec.wait_timeline("C1", 2);
    assert_eq!(rec.timeline_batches("C2"), 0);
    let all: Vec<ChangeKind> = rec.batches.lock().unwrap().concat();
    assert!(timeline_affected(all.clone(), "C1".into()));
    assert!(!own(&all, "C2"));
}

#[test]
fn timeline_affected_filters_by_conversation() {
    let kinds = vec![
        ChangeKind::Presence,
        ChangeKind::Timeline {
            conversation: "C1".into(),
        },
    ];
    assert!(timeline_affected(kinds.clone(), "C1".into()));
    assert!(!timeline_affected(kinds, "C2".into()));
    // Conversations comes with every message anywhere: not a timeline change.
    assert!(!timeline_affected(
        vec![ChangeKind::Conversations],
        "C2".into()
    ));
}

#[test]
fn focus_at_bottom_while_resumed_marks_read_once() {
    let Up { p, s, rec, _ws, .. } = start(3);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    s.focus("C1".into(), true);
    wait_marks(&p, 1);
    s.focus("C1".into(), true);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 1);
}

#[test]
fn focus_while_paused_does_not_mark_read_until_resume() {
    let Up { p, s, rec, _ws, .. } = start(3);
    s.pause();
    s.open("C1".into());
    s.focus("C1".into(), true);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 0);
    s.resume();
    wait_marks(&p, 1);
    rec.wait_timeline("C1", 1);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 1);
}

#[test]
fn load_older_fetches_a_page_and_emits_timeline() {
    // The first page holds 50 messages; 10 more are older.
    let Up { s, rec, _ws, .. } = start(60);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    std::thread::sleep(QUIET);
    let before = rec.timeline_batches("C1");
    s.load_older("C1".into());
    rec.wait_timeline("C1", before + 1);
}

#[test]
fn a_failed_first_page_waits_for_retry_history() {
    let Up { p, s, rec, _ws, .. } = start(3);
    p.fail_next(Op::History, ProviderError::Other("offline".into()));
    s.open("C1".into());
    // The open, then the failure.
    rec.wait_timeline("C1", 2);
    s.focus("C1".into(), true);
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 0, "nothing was loaded to read");
    s.retry_history("C1".into());
    // The retry loaded the page under the focus, which read it.
    wait_marks(&p, 1);
}

#[test]
fn retry_history_without_a_failure_does_nothing() {
    let Up { p, s, rec, _ws, .. } = start(3);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    std::thread::sleep(QUIET);
    s.focus("C1".into(), true);
    wait_marks(&p, 1);
    s.retry_history("C1".into());
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 1);
}

#[test]
fn open_reads_up_to_the_latest_message_whatever_the_focus() {
    let Up { p, s, _ws, .. } = start_with(3, true);
    s.open("C1".into());
    wait_marks(&p, 1);
    let Some(Call::MarkRead { ts: t, .. }) = p
        .calls()
        .into_iter()
        .find(|c| matches!(c, Call::MarkRead { .. }))
    else {
        unreachable!()
    };
    assert_eq!(t, ts("0000000003.000000"));
}

#[test]
fn open_while_paused_sends_its_read_marker_on_resume() {
    let Up { p, s, _ws, .. } = start_with(3, true);
    s.pause();
    s.open("C1".into());
    std::thread::sleep(QUIET);
    assert_eq!(marks(&p), 0);
    s.resume();
    wait_marks(&p, 1);
}

#[test]
fn load_older_reports_when_it_starts_and_when_the_page_arrives() {
    let Up { s, rec, _ws, .. } = start(60);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    let before = rec.timeline_batches("C1");
    s.load_older("C1".into());
    // The loading state, then the page.
    rec.wait_timeline("C1", before + 2);
}

#[test]
fn paging_past_the_window_returns_it_live_so_the_bottom_reads() {
    // Five pages of 50: the fourth older page pushes the newest rows out of
    // the 200-row window, which the core brings back with a newer fetch once
    // the focus is at the bottom.
    let Up { p, s, rec, _ws, .. } = start(260);
    s.open("C1".into());
    rec.wait_timeline("C1", 2);
    for _ in 0..4 {
        let n = rec.timeline_batches("C1");
        s.load_older("C1".into());
        rec.wait_timeline("C1", n + 2);
    }
    s.focus("C1".into(), true);
    wait_marks(&p, 1);
}

// ---------- Session.timeline ----------

const T0: i64 = 1_700_000_000;
const NOW: i64 = T0 + 200;

fn req(c: &str, tz: &str) -> TimelineRequest {
    TimelineRequest {
        conversation: c.into(),
        now: NOW,
        tz: tz.into(),
    }
}

/// A message from Bo (U2) at unix second `at`.
fn bo(c: &str, at: i64, text: &str) -> Message {
    Message {
        author: Some(uid("U2")),
        ..msg(c, &format!("{at}.000000"), text)
    }
}

fn keys(v: &TimelineView) -> Vec<String> {
    v.items.iter().map(|i| i.key.clone()).collect()
}

fn rows(v: &TimelineView) -> Vec<&parla_ffi::MessageRow> {
    v.items
        .iter()
        .filter_map(|i| match &i.kind {
            TimelineItemKind::Message { row } => Some(row),
            _ => None,
        })
        .collect()
}

/// C1 holds `msgs`; the conversation is unread from `read` on.
fn start_msgs(msgs: Vec<Message>, read: Option<i64>, caps: Capabilities) -> Up {
    let p = FakeProvider::new("acme", uid("U1")).with_capabilities(caps);
    p.add_conversation(Conversation {
        unread: read.is_some(),
        last_read: read.map(|r| ts(&format!("{r}.000000"))),
        latest: msgs.last().map(|m| m.id.ts.clone()),
        ..conv("C1", "general")
    });
    p.add_conversation(conv("C3", "quiet"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    for m in msgs {
        p.add_message(m);
    }
    up(p)
}

fn opened(up: &Up, c: &str) {
    up.s.open(c.into());
    up.rec.wait_timeline(c, 2);
}

#[test]
fn timeline_has_day_new_and_message_keys_stable_across_a_new_message() {
    let u = start_msgs(
        vec![bo("C1", T0, "one"), bo("C1", T0 + 100, "two")],
        Some(T0),
        Capabilities::default(),
    );
    opened(&u, "C1");
    let first = u.s.timeline(req("C1", "UTC"));
    assert_eq!(
        keys(&first),
        [
            "d/2023-11-14",
            "m/1700000000.000000",
            "new",
            "m/1700000100.000000"
        ]
    );
    assert_eq!(first.conversation, "C1");
    assert!(first.live);
    let TimelineItemKind::Day { label } = &first.items[0].kind else {
        panic!("a day divider first");
    };
    assert_eq!(label, "Today");
    let TimelineItemKind::New { text } = &first.items[2].kind else {
        panic!("the New divider");
    };
    assert_eq!(text, "New");

    let before = u.rec.timeline_batches("C1");
    u.p.push_event(ProviderEvent::MessagePosted(bo("C1", T0 + 150, "three")));
    u.rec.wait_timeline("C1", before + 1);
    let second = u.s.timeline(req("C1", "UTC"));
    let mut want = keys(&first);
    want.push("m/1700000150.000000".into());
    assert_eq!(keys(&second), want);
}

#[test]
fn rows_group_under_the_same_author_and_carry_their_text() {
    let u = start_msgs(
        vec![bo("C1", T0, "one"), bo("C1", T0 + 100, "two")],
        None,
        Capabilities::default(),
    );
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v);
    assert_eq!(r.len(), 2);
    assert!(!r[0].grouped);
    assert!(r[1].grouped);
    assert_eq!(r[0].author, "Bo");
    assert_eq!(r[0].initials, "BO");
    assert_eq!(r[0].time_text, "22:13");
    assert_eq!(r[0].ts, "1700000000.000000");
    assert!(r[0].a11y_name.contains("Bo") && r[0].a11y_name.contains("one"));
    let RunBlockKind::Text { runs } = &r[0].blocks[0].kind else {
        panic!("a text block");
    };
    assert_eq!(runs[0].text, "one");
}

#[test]
fn an_edited_message_ends_in_a_subtle_edited_run() {
    let mut m = bo("C1", T0, "fixed");
    m.edited = Some(ts("1700000050.000000"));
    let u = start_msgs(vec![m], None, Capabilities::default());
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v)[0];
    assert!(r.edited);
    let RunBlockKind::Text { runs } = &r.blocks[0].kind else {
        panic!("a text block");
    };
    let last = runs.last().unwrap();
    assert!(last.subtle && last.text.contains("edited"), "{last:?}");
}

#[test]
fn the_top_edge_follows_the_history() {
    let u = start_msgs(vec![bo("C1", T0, "one")], None, Capabilities::default());
    // Not opened: nothing asked for yet.
    assert!(matches!(
        u.s.timeline(req("C1", "UTC")).top,
        TopEdgeView::Loading { .. }
    ));
    opened(&u, "C1");
    assert_eq!(
        u.s.timeline(req("C1", "UTC")).top,
        TopEdgeView::Intro {
            title: "This is the start of #general".into(),
            line: "Messages in this channel show up here.".into(),
        }
    );
    // A channel with no messages starts the same way (I-13).
    opened(&u, "C3");
    assert_eq!(
        u.s.timeline(req("C3", "UTC")).top,
        TopEdgeView::Intro {
            title: "This is the start of #quiet".into(),
            line: "Messages in this channel show up here.".into(),
        }
    );
}

/// I-07: the navigation bar's kind and subtitle come from the core.
#[test]
fn the_timeline_header_names_the_kind_and_the_members() {
    let p = FakeProvider::new("acme", uid("U1"));
    p.add_conversation(Conversation {
        member_count: Some(42),
        ..conv("C1", "general")
    });
    p.add_conversation(conv("C2", "random"));
    p.add_member(member("U1", "Ann"));
    let u = up(p);
    opened(&u, "C1");
    let header = u.s.timeline(req("C1", "UTC")).header.expect("a header");
    assert_eq!(header.kind, SidebarKind::Channel);
    assert_eq!(header.subtitle, "42 members");
    opened(&u, "C2");
    let header = u.s.timeline(req("C2", "UTC")).header.expect("a header");
    assert_eq!(header.subtitle, "");
}

#[test]
fn a_failed_first_page_offers_a_retry_and_a_long_history_a_load_older() {
    let u = start(60);
    u.p.fail_next(Op::History, ProviderError::Other("offline".into()));
    u.s.open("C2".into());
    u.rec.wait_timeline("C2", 2);
    let TopEdgeView::Failed { title, hint, retry } = u.s.timeline(req("C2", "UTC")).top else {
        panic!("the first page failed");
    };
    assert_eq!(title, "Couldn't load messages");
    assert!(!hint.is_empty());
    assert_eq!(retry, "Retry");
    opened(&u, "C1");
    assert_eq!(u.s.timeline(req("C1", "UTC")).top, TopEdgeView::LoadOlder);
}

#[test]
fn reactions_threads_and_files_are_ready_to_draw() {
    let mut m = bo("C1", T0, "ship it");
    m.reactions = Arc::from([Reaction {
        emoji: EmojiRef {
            shortcode: Arc::from("tada"),
            unicode: Some(Arc::from("\u{1f389}")),
            skin_tone: None,
        },
        count: 2,
        users: Arc::from([uid("U1"), uid("U2")]),
        me: true,
    }]);
    m.reply_count = 3;
    m.reply_users = Arc::from([uid("U2"), uid("U1")]);
    m.latest_reply = Some(ts(&format!("{}.000000", NOW - 120)));
    let u = start_msgs(
        vec![m],
        None,
        Capabilities {
            threads: true,
            ..Capabilities::default()
        },
    );
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v)[0];
    assert_eq!(r.reactions.len(), 1);
    assert_eq!(r.reactions[0].emoji, "\u{1f389}");
    assert_eq!(r.reactions[0].count, 2);
    assert!(r.reactions[0].mine);
    assert_eq!(r.reactions[0].a11y_label, "\u{1f389} 2");
    let t = r.thread.as_ref().expect("a thread summary");
    assert_eq!(t.root_ts, "1700000000.000000");
    assert_eq!(t.reply_count, 3);
    assert_eq!(t.text, "3 replies");
    assert_eq!(t.latest, "2 minutes ago");
    assert_eq!(t.authors, vec!["Bo".to_string(), "Ann".to_string()]);
    // The summary's relative time moves on at the next minute step.
    assert_eq!(v.refresh_at, Some(NOW - 120 + 180));
}

#[test]
fn refresh_at_is_the_next_midnight_without_relative_times_and_none_when_empty() {
    let u = start_msgs(vec![bo("C1", T0, "one")], None, Capabilities::default());
    assert_eq!(u.s.timeline(req("C1", "UTC")).refresh_at, None);
    opened(&u, "C1");
    // 2023-11-15 00:00 UTC.
    assert_eq!(
        u.s.timeline(req("C1", "UTC")).refresh_at,
        Some(1_700_006_400)
    );
}

#[test]
fn the_zone_sets_days_and_times_and_an_unknown_one_reads_as_utc() {
    let u = start_msgs(vec![bo("C1", T0, "one")], None, Capabilities::default());
    opened(&u, "C1");
    let tokyo = u.s.timeline(req("C1", "Asia/Tokyo"));
    assert_eq!(keys(&tokyo)[0], "d/2023-11-15");
    assert_eq!(rows(&tokyo)[0].time_text, "07:13");
    // Asking again with the same zone, then another, then back.
    let utc = u.s.timeline(req("C1", "UTC"));
    let unknown = u.s.timeline(req("C1", "Mars/Olympus"));
    assert_eq!(keys(&unknown)[0], "d/2023-11-14");
    assert_eq!(unknown, utc);
    assert_eq!(u.s.timeline(req("C1", "Asia/Tokyo")), tokyo);
}

#[test]
fn a_member_change_touches_the_timeline() {
    assert!(timeline_affected(vec![ChangeKind::Members], "C1".into()));
    assert!(timeline_affected(vec![ChangeKind::Members], "C9".into()));
    assert!(!timeline_affected(vec![ChangeKind::Sidebar], "C1".into()));
}

#[test]
fn files_are_placeholders_with_a_name_and_a_kind() {
    let file = |id: &str, name: &str, kind, tombstone| FileRef {
        id: domain::FileId(Arc::from(id)),
        name: Arc::from(name),
        title: None,
        mime: Arc::from("application/octet-stream"),
        size: 10,
        kind,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: None,
        preview: None,
        lines: None,
        video: None,
        tombstone,
        ext: Default::default(),
    };
    let mut m = bo("C1", T0, "see attached");
    m.files = Arc::from([
        file("F1", "plan.pdf", FileKind::Pdf, false),
        file("F2", "old.png", FileKind::Image, true),
    ]);
    let u = start_msgs(vec![m], None, Capabilities::default());
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v)[0];
    assert_eq!(r.files[0].name, "plan.pdf");
    assert_eq!(r.files[0].kind_label, "PDF");
    assert!(!r.files[0].removed);
    assert_eq!(r.files[1].kind_label, "Removed file");
    assert!(r.files[1].removed);
    assert_eq!(r.files[0].a11y_label, "PDF: plan.pdf");
    assert_eq!(r.files[1].a11y_label, "Removed file: old.png");
    assert!(r.a11y_name.contains("PDF: plan.pdf"), "{}", r.a11y_name);
}

/// Parses the text "mix", "call" and "img" into the blocks the tests draw;
/// anything else is plain.
struct Script;

impl domain::ContentParser for Script {
    fn parse(&self, m: &Message) -> domain::RichText {
        use domain::{
            Block, CallCard, CallKind, ConversationId, ImageRef, Inline, RichText, Style,
        };
        let t = |s: &str| Inline::Text {
            text: Arc::from(s),
            style: Style::default(),
        };
        let blocks = match &*m.text {
            "mix" => vec![Block::Paragraph(vec![
                Inline::User {
                    id: uid("U1"),
                    label: None,
                },
                t(" "),
                Inline::User {
                    id: uid("U2"),
                    label: None,
                },
                t(" "),
                Inline::Broadcast(domain::Broadcast::Here),
                t(" "),
                Inline::Group {
                    id: Arc::from("S1"),
                    label: Some(Arc::from("devs")),
                },
                t(" "),
                Inline::Conversation {
                    id: ConversationId(Arc::from("C3")),
                    label: None,
                },
                t(" "),
                Inline::Link {
                    url: Arc::from("https://example.com/"),
                    label: None,
                    style: Style::default(),
                },
            ])],
            "call" => vec![Block::Call(CallCard {
                kind: CallKind::Live,
                title: Some(Arc::from("Standup")),
                join_url: None,
                started: None,
                ended: None,
                participants: Arc::from([]),
                created_by: None,
            })],
            "img" => vec![Block::Image {
                source: ImageRef::Web(Arc::from("https://example.com/a.png")),
                alt: Arc::from("a chart"),
                title: None,
            }],
            _ => return RichText::plain(&m.text),
        };
        RichText {
            blocks: Arc::from(blocks),
        }
    }
}

fn start_script(msgs: Vec<Message>) -> Up {
    start_script_caps(msgs, Capabilities::default())
}

fn start_script_caps(msgs: Vec<Message>, caps: Capabilities) -> Up {
    let p = FakeProvider::new("acme", uid("U1")).with_capabilities(caps);
    p.add_conversation(Conversation {
        latest: msgs.last().map(|m| m.id.ts.clone()),
        ..conv("C1", "general")
    });
    p.add_conversation(conv("C3", "quiet"));
    p.add_member(member("U1", "Ann"));
    p.add_member(member("U2", "Bo"));
    for m in msgs {
        p.add_message(m);
    }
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
        SessionProviders::new(vec![Arc::new(factory) as Arc<dyn domain::ProviderFactory>]);
    let ws = Workspaces::with_providers(
        Arc::new(Mutex::new("en".to_string())),
        Box::new(move |_| providers),
    )
    .unwrap();
    let rec = Arc::new(Rec::default());
    let s = ws
        .open("fake/acme".into(), Arc::new(L(rec.clone())))
        .unwrap();
    rec.wait("ready", |_, ready| ready);
    Up { p, s, rec, _ws: ws }
}

fn first_runs(r: &parla_ffi::MessageRow) -> Vec<&parla_ffi::TextRun> {
    match &r.blocks[0].kind {
        RunBlockKind::Text { runs } => runs.iter().collect(),
        other => panic!("a text block, got {other:?}"),
    }
}

#[test]
fn runs_name_what_a_tap_opens() {
    let u = start_script(vec![bo("C1", T0, "mix")]);
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let targets: Vec<_> = first_runs(rows(&v)[0])
        .into_iter()
        .filter_map(|r| r.target.clone())
        .collect();
    assert_eq!(
        targets,
        vec![
            RunTarget::User {
                id: "U1".into(),
                me: true
            },
            RunTarget::User {
                id: "U2".into(),
                me: false
            },
            RunTarget::Broadcast,
            RunTarget::Group {
                id: "S1".into(),
                me: false
            },
            RunTarget::Conversation { id: "C3".into() },
            RunTarget::Link {
                url: "https://example.com/".into()
            },
        ]
    );
}

#[test]
fn call_and_image_blocks_read_as_placeholders() {
    let u = start_script(vec![bo("C1", T0, "call"), bo("C1", T0 + 10, "img")]);
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v);
    assert_eq!(
        r[0].blocks[0].kind,
        RunBlockKind::Call {
            label: "Call: Standup".into()
        }
    );
    assert_eq!(
        r[1].blocks[0].kind,
        RunBlockKind::Image {
            alt: "a chart".into(),
            label: "Image".into()
        }
    );
}

#[test]
fn a_notice_reads_as_its_text_and_has_no_header() {
    let mut m = bo("C1", T0, "Bo started a call");
    m.notice = true;
    let u = start_script(vec![m]);
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v)[0];
    assert!(r.notice && r.grouped);
    assert_eq!(r.a11y_name, "Bo started a call");
}

#[test]
fn a_mention_of_me_is_flagged() {
    let mut m = bo("C1", T0, "hi");
    m.mentions = Arc::from([domain::Mention::User(uid("U1"))]);
    let u = start_script(vec![m, bo("C1", T0 + 5, "plain")]);
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v);
    assert!(r[0].mentions_me);
    assert!(!r[1].mentions_me);
}

#[test]
fn an_ephemeral_reply_carries_its_note() {
    let mut m = bo("C1", T0, "only you");
    m.ephemeral = true;
    let u = start_script(vec![m, bo("C1", T0 + 5, "all")]);
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v);
    assert_eq!(r[0].ephemeral_text.as_deref(), Some("Only visible to you"));
    assert!(r[0].a11y_name.contains("Only visible to you"));
    assert_eq!(r[1].ephemeral_text, None);
}

#[test]
fn a_broadcast_reply_names_its_thread_by_the_roots_start() {
    let root = bo("C1", T0, "the root text");
    let mut reply = bo("C1", T0 + 5, "also here");
    reply.thread_root = Some(root.id.ts.clone());
    reply.broadcast = true;
    let mut orphan = bo("C1", T0 + 9, "lost");
    orphan.thread_root = Some(ts("1600000000.000000"));
    orphan.broadcast = true;
    // The context line needs threads, as on the desktop.
    let u = start_script_caps(
        vec![root, reply, orphan],
        Capabilities {
            threads: true,
            ..Capabilities::default()
        },
    );
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let r = rows(&v);
    assert_eq!(r[0].broadcast_context, None);
    let b = r[1].broadcast_context.clone().expect("a context line");
    assert_eq!(b.root_ts, "1700000000.000000");
    assert!(b.text.contains("the root text"), "{}", b.text);
    assert!(
        r[1].a11y_name.contains("the root text"),
        "{}",
        r[1].a11y_name
    );
    // The root is not loaded: the bare line.
    let o: BroadcastContext = r[2].broadcast_context.clone().unwrap();
    assert!(!o.text.contains("lost") && !o.text.is_empty());
}

#[test]
fn a_file_title_names_it_unless_empty() {
    let file = |title: Option<&str>| FileRef {
        id: domain::FileId(Arc::from("F")),
        name: Arc::from("raw.bin"),
        title: title.map(Arc::from),
        mime: Arc::from("application/octet-stream"),
        size: 1,
        kind: FileKind::Other,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: None,
        preview: None,
        lines: None,
        video: None,
        tombstone: false,
        ext: Default::default(),
    };
    let mut a = bo("C1", T0, "a");
    a.files = Arc::from([file(Some("Nice title")), file(Some("")), file(None)]);
    let u = start_script(vec![a]);
    opened(&u, "C1");
    let v = u.s.timeline(req("C1", "UTC"));
    let names: Vec<_> = rows(&v)[0].files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Nice title", "raw.bin", "raw.bin"]);
}

#[test]
fn a_renamed_member_shows_in_the_next_timeline() {
    let u = start_script(vec![bo("C1", T0, "hello")]);
    opened(&u, "C1");
    assert_eq!(rows(&u.s.timeline(req("C1", "UTC")))[0].author, "Bo");
    u.p.push_event(ProviderEvent::MemberUpdated(member("U2", "Robert")));
    u.rec.wait("the member change", |b, _| {
        b.iter().flatten().any(|k| matches!(k, ChangeKind::Members))
    });
    assert_eq!(rows(&u.s.timeline(req("C1", "UTC")))[0].author, "Robert");
}

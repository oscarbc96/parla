//! Notifications and the tab title: the shared decision, wired to the page
//! seam (a fake here; the browser's `Notification` and `document.title` in the app).

use std::rc::Rc;
use std::sync::Arc;

use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ChatProvider, ConversationId, DndStatus, Mention, Message, ProviderEvent,
};
use gpui::{AppContext as _, Entity, TestAppContext};
use parla_web::WebSession;
use parla_web::notify::{ClickSink, LiveSet, MemoryNotifier, Permission, install, tab_title};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

fn provider() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1"));
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Ben"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    Arc::new(p)
}

fn start(
    cx: &mut TestAppContext,
    fake: &Arc<FakeProvider>,
    page: &Rc<MemoryNotifier>,
) -> Entity<WebSession> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        install(cx, page.clone());
    });
    let p: Arc<dyn ChatProvider> = fake.clone();
    let s = cx.new(|cx| WebSession::start(p, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    s
}

fn mention(c: &str, t: &str, text: &str) -> Message {
    let mut m = msg(c, t, text);
    m.mentions = Arc::from([Mention::User(uid("u1"))]);
    m
}

fn post(cx: &mut TestAppContext, p: &Arc<FakeProvider>, m: Message) {
    p.push_event(ProviderEvent::MessagePosted(m));
    cx.run_until_parked();
}

#[test]
fn the_tab_title_counts_mentions_like_the_dock_badge() {
    assert_eq!(tab_title(0, false), "Parla");
    assert_eq!(tab_title(3, false), "(3) Parla");
    // Paused: like the paused badge, no count.
    assert_eq!(tab_title(3, true), "Parla");
}

#[gpui::test]
fn a_mention_in_another_conversation_notifies_and_counts(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let _s = start(cx, &p, &page);
    post(cx, &p, mention("c2", "5.000001", "ping @Ana"));
    let shown = page.shown();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Ben in #random");
    assert_eq!(shown[0].body, "ping @Ana");
    assert_eq!(shown[0].conversation, cid("c2"));
    assert_eq!(page.title().as_deref(), Some("(1) Parla"));
}

#[gpui::test]
fn a_plain_message_counts_nothing_and_stays_quiet(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let _s = start(cx, &p, &page);
    post(cx, &p, msg("c2", "5.000001", "hello"));
    assert!(page.shown().is_empty(), "mentions only by default");
    assert_eq!(page.title().as_deref(), Some("Parla"));
}

#[gpui::test]
fn nothing_shows_while_the_tab_looks_at_that_conversation(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let s = start(cx, &p, &page);
    s.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    post(cx, &p, mention("c2", "5.000001", "one"));
    assert!(page.shown().is_empty());
    // The tab is in the background: the same message notifies.
    page.set_active(false);
    post(cx, &p, mention("c2", "6.000001", "two"));
    assert_eq!(page.shown().len(), 1);
    assert_eq!(page.shown()[0].body, "two");
}

#[gpui::test]
fn without_the_permission_nothing_shows_but_the_title_still_counts(cx: &mut TestAppContext) {
    for permission in [
        Permission::Default,
        Permission::Denied,
        Permission::Unsupported,
    ] {
        let (p, page) = (provider(), MemoryNotifier::new(permission));
        let _s = start(cx, &p, &page);
        post(cx, &p, mention("c2", "5.000001", "ping"));
        assert!(page.shown().is_empty(), "{permission:?}");
        assert_eq!(page.title().as_deref(), Some("(1) Parla"), "{permission:?}");
        assert_eq!(page.requests(), 0, "never asked without a click");
    }
}

#[gpui::test]
fn a_message_of_my_own_never_notifies(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let _s = start(cx, &p, &page);
    let mut m = mention("c2", "5.000001", "me");
    m.author = Some(uid("u1"));
    post(cx, &p, m);
    assert!(page.shown().is_empty());
}

#[gpui::test]
fn a_click_on_a_notification_opens_the_conversation(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let s = start(cx, &p, &page);
    post(cx, &p, mention("c2", "5.000001", "ping"));
    page.click(cid("c2"));
    cx.run_until_parked();
    s.read_with(cx, |s, _| assert_eq!(s.selected(), Some(&cid("c2"))));
}

#[gpui::test]
fn reading_the_conversation_clears_the_count(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let s = start(cx, &p, &page);
    post(cx, &p, mention("c2", "5.000001", "ping"));
    assert_eq!(page.title().as_deref(), Some("(1) Parla"));
    s.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    assert_eq!(page.title().as_deref(), Some("Parla"));
}

#[gpui::test]
fn a_page_without_a_notifier_runs_as_before(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = provider();
    let dynp: Arc<dyn ChatProvider> = p.clone();
    let _s = cx.new(|cx| WebSession::start(dynp, cx));
    cx.run_until_parked();
    p.push_event(ProviderEvent::Connected { reconnect: false });
    post(cx, &p, mention("c2", "5.000001", "ping"));
}

/// Reads `<@u2>` as a mention of that user, like a provider's markup parser.
struct MarkupParser;

impl domain::ContentParser for MarkupParser {
    fn parse(&self, m: &Message) -> domain::RichText {
        let mut inlines = Vec::new();
        for (i, part) in m.text.split("<@u2>").enumerate() {
            if i > 0 {
                inlines.push(domain::Inline::User {
                    id: uid("u2"),
                    label: None,
                });
            }
            inlines.push(domain::Inline::Text {
                text: part.into(),
                style: domain::Style::default(),
            });
        }
        domain::RichText {
            blocks: Arc::from(vec![domain::Block::Paragraph(inlines)]),
        }
    }
}

#[gpui::test]
fn the_body_reads_mentions_by_name_not_as_markup(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let s = start(cx, &p, &page);
    s.update(cx, |s, _| s.set_parser(Arc::new(MarkupParser)));
    post(cx, &p, mention("c2", "5.000001", "hi <@u2> bye"));
    let shown = page.shown();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].body, "hi @Ben bye");
}

fn paused_provider() -> Arc<FakeProvider> {
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        dnd: true,
        ..Capabilities::default()
    });
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Ben"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    Arc::new(p)
}

/// A clock the test moves.
struct TestClock(AtomicI64);

impl domain::Now for TestClock {
    fn now(&self) -> jiff::Timestamp {
        jiff::Timestamp::from_second(self.0.load(Ordering::SeqCst)).unwrap()
    }
}

fn snooze(until: i64) -> ProviderEvent {
    ProviderEvent::DndChanged {
        user: uid("u1"),
        status: DndStatus {
            enabled: false,
            next_start: None,
            next_end: None,
            snooze_until: Some(until),
        },
    }
}

#[gpui::test]
fn preview_off_shows_the_sender_without_the_text(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let _s = start(cx, &p, &page);
    cx.update(|cx| {
        parla_web::settings_state::SettingsState::update(cx, |s| {
            s.notifications.show_preview = false;
        });
    });
    post(cx, &p, mention("c2", "5.000001", "a secret"));
    let shown = page.shown();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].title.starts_with("Ben"));
    assert_eq!(shown[0].body, "");
}

#[gpui::test]
fn a_pause_silences_the_notification_and_the_title_count(cx: &mut TestAppContext) {
    let (p, page) = (paused_provider(), MemoryNotifier::new(Permission::Granted));
    let _s = start(cx, &p, &page);
    cx.update(|cx| {
        components::set_now(cx, Arc::new(TestClock(AtomicI64::new(1_000))));
    });
    p.push_event(snooze(2_000));
    cx.run_until_parked();
    post(cx, &p, mention("c2", "5.000001", "ping"));
    assert!(page.shown().is_empty());
    assert_eq!(page.title().as_deref(), Some("Parla"));
}

#[gpui::test]
fn the_title_gets_its_count_back_when_the_pause_ends(cx: &mut TestAppContext) {
    let (p, page) = (paused_provider(), MemoryNotifier::new(Permission::Granted));
    let _s = start(cx, &p, &page);
    let clock = Arc::new(TestClock(AtomicI64::new(1_000)));
    cx.update(|cx| components::set_now(cx, clock.clone()));
    p.push_event(snooze(1_060));
    cx.run_until_parked();
    // A mention that arrives while paused counts for later.
    post(cx, &p, mention("c2", "5.000001", "ping"));
    assert_eq!(page.title().as_deref(), Some("Parla"));
    clock.0.store(1_061, Ordering::SeqCst);
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();
    assert_eq!(page.title().as_deref(), Some("(1) Parla"));
}

#[gpui::test]
fn a_session_that_ends_resets_the_title_and_closes_its_notifications(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let s = start(cx, &p, &page);
    post(cx, &p, mention("c2", "5.000001", "ping"));
    assert_eq!(page.title().as_deref(), Some("(1) Parla"));
    assert_eq!(page.shown().len(), 1);
    drop(s);
    cx.update(|_| {});
    cx.run_until_parked();
    assert_eq!(page.title().as_deref(), Some("Parla"));
    assert!(page.shown().is_empty(), "the old account's notifications");
}

#[gpui::test]
fn reading_a_conversation_closes_its_notification(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let s = start(cx, &p, &page);
    post(cx, &p, mention("c2", "5.000001", "ping"));
    post(cx, &p, mention("c1", "6.000001", "pong"));
    assert_eq!(page.shown().len(), 2);
    s.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    let left: Vec<_> = page.shown().into_iter().map(|n| n.conversation).collect();
    assert_eq!(left, vec![cid("c1")]);
}

fn keys(live: &LiveSet<&'static str>) -> Vec<ConversationId> {
    live.keys().into_iter().cloned().collect()
}

#[test]
fn the_live_set_evicts_only_the_oldest_and_never_the_new_one() {
    let mut live = LiveSet::new(3);
    for k in ["a", "b", "c"] {
        assert!(live.insert(cid(k), k).1.is_empty());
    }
    let (_, out) = live.insert(cid("d"), "d");
    assert_eq!(out, vec!["a"]);
    assert_eq!(keys(&live), vec![cid("b"), cid("c"), cid("d")]);
    // The same key again replaces its entry: the old one is handed back.
    let (_, out) = live.insert(cid("c"), "c2");
    assert_eq!(out, vec!["c"]);
    assert_eq!(keys(&live), vec![cid("b"), cid("d"), cid("c")]);
}

#[test]
fn the_live_set_forgets_a_closed_notification_but_not_its_successor() {
    let mut live = LiveSet::new(3);
    let (first, _) = live.insert(cid("a"), 1);
    let (second, _) = live.insert(cid("a"), 2);
    // The old one's late close must not drop the newer one.
    assert!(live.remove(&cid("a"), first).is_none());
    assert_eq!(live.remove(&cid("a"), second), Some(2));
    assert!(live.keys().is_empty());
}

#[test]
fn the_live_set_drains_what_a_filter_picks() {
    let mut live = LiveSet::new(5);
    for k in ["a", "b", "c"] {
        live.insert(cid(k), k);
    }
    assert_eq!(live.take_where(|k| *k != cid("b")), vec!["a", "c"]);
    assert_eq!(keys(&live), vec![cid("b")]);
    assert_eq!(live.take_all(), vec!["b"]);
}

#[test]
fn a_click_reaches_the_session_that_listens_now() {
    let sink = ClickSink::default();
    let early = sink.clone();
    let mut old = sink.listen();
    let mut new = sink.listen();
    early.send(cid("c1"));
    assert!(old.try_recv().is_err(), "the replaced listener is closed");
    assert_eq!(new.try_recv().ok(), Some(cid("c1")));
}

/// A thread reply with the option off still notifies when I started it.
#[gpui::test]
fn a_reply_in_a_thread_i_started_notifies_with_thread_replies_off(cx: &mut TestAppContext) {
    let (p, page) = (provider(), MemoryNotifier::new(Permission::Granted));
    let mut root = msg("c2", "4.000001", "my root");
    root.author = Some(uid("u1"));
    p.add_message(root);
    let s = start(cx, &p, &page);
    s.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    s.update(cx, |s, cx| {
        s.dispatch(
            domain::Input::SetNotifyExtras {
                conversation: cid("c2"),
                extras: domain::NotifyExtras {
                    threads_off: true,
                    ..Default::default()
                },
            },
            cx,
        )
    });
    page.set_active(false);
    let mut reply = msg("c2", "5.000001", "a reply");
    reply.thread_root = Some(domain::MessageTs("4.000001".into()));
    post(cx, &p, reply);
    assert_eq!(page.shown().len(), 1);
    let mut other = msg("c2", "6.000001", "elsewhere");
    other.thread_root = Some(domain::MessageTs("1.000001".into()));
    post(cx, &p, other);
    assert_eq!(
        page.shown().len(),
        1,
        "a thread I did not start stays quiet"
    );
}

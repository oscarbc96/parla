//! Threads in the browser app: the reply count opens the shared thread panel
//! in the shell's side slot, which lists the root and replies, sends replies,
//! offers Retry when the load failed and follows or unfollows the thread.
//! Everything is gated on the provider's `threads` and `thread_follow`
//! capabilities, and the shell keeps the keyboard where the design puts it.

use std::sync::Arc;

use components::ThreadPanel;
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, mid, uid};
use domain::{Capabilities, ChatProvider, Message, ProviderError, ProviderEvent};
use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext};
use parla_web::{Route, Shell, WebSession};

pub(crate) struct Rig {
    pub(crate) shell: Entity<Shell>,
    pub(crate) session: Entity<WebSession>,
    pub(crate) fake: Arc<FakeProvider>,
}

pub(crate) fn caps(threads: bool, follow: bool) -> Capabilities {
    Capabilities {
        threads,
        thread_follow: follow,
        ..Capabilities::default()
    }
}

fn root_with_replies() -> Vec<Message> {
    let mut root = Message::new(
        mid("c1", "1.000001"),
        Some(uid("u2")),
        Arc::from("the root"),
    );
    root.reply_count = 2;
    root.latest_reply = Some(domain::MessageTs(Arc::from("1.000003")));
    root.reply_users = Arc::from(vec![uid("u2")]);
    let mut a = Message::new(
        mid("c1", "1.000002"),
        Some(uid("u2")),
        Arc::from("first reply"),
    );
    a.thread_root = Some(domain::MessageTs(Arc::from("1.000001")));
    let mut b = Message::new(
        mid("c1", "1.000003"),
        Some(uid("u2")),
        Arc::from("second reply"),
    );
    b.thread_root = Some(domain::MessageTs(Arc::from("1.000001")));
    b.reactions = Arc::from(vec![domain::Reaction {
        emoji: tada(),
        count: 1,
        users: Arc::from(vec![uid("u2")]),
        me: false,
    }]);
    // A second thread, and a message nobody replied to.
    let mut other = Message::new(
        mid("c1", "1.000010"),
        Some(uid("u2")),
        Arc::from("other root"),
    );
    other.reply_count = 1;
    other.latest_reply = Some(domain::MessageTs(Arc::from("1.000011")));
    other.reply_users = Arc::from(vec![uid("u2")]);
    let mut other_reply = Message::new(
        mid("c1", "1.000011"),
        Some(uid("u2")),
        Arc::from("other reply"),
    );
    other_reply.thread_root = Some(domain::MessageTs(Arc::from("1.000010")));
    let plain = Message::new(mid("c1", "1.000020"), Some(uid("u1")), Arc::from("plain"));
    vec![root, a, b, other, other_reply, plain]
}

fn tada() -> domain::EmojiRef {
    domain::EmojiRef {
        shortcode: Arc::from("tada"),
        unicode: Some(Arc::from("\u{1F389}")),
        skin_tone: None,
    }
}

fn rig(cx: &mut TestAppContext, c: Capabilities) -> (Rig, &mut VisualTestContext) {
    rig_with(cx, c, None)
}

/// `fail`: an error the first reply load answers with.
fn rig_with(
    cx: &mut TestAppContext,
    c: Capabilities,
    fail: Option<ProviderError>,
) -> (Rig, &mut VisualTestContext) {
    rig_full(cx, c, fail, None)
}

/// A call port that does nothing: the session's call state is what shows.
#[derive(Default)]
pub(crate) struct QuietPort {
    pub(crate) reporter: std::cell::RefCell<Option<parla_web::CallReporter>>,
    pub(crate) call: std::cell::Cell<Option<parla_web::CallId>>,
}

impl parla_web::CallPort for QuietPort {
    fn bind(&self, reporter: parla_web::CallReporter) {
        *self.reporter.borrow_mut() = Some(reporter);
    }
    fn join(&self, _: &domain::ConversationId, _: domain::RelayCallJoin, call: parla_web::CallId) {
        self.call.set(Some(call));
    }
    fn leave(&self, _: &domain::ConversationId) {}
    fn set_mic(&self, _: bool) {}
    fn set_camera(&self, _: bool) {}
}

pub(crate) fn rig_full(
    cx: &mut TestAppContext,
    c: Capabilities,
    fail: Option<ProviderError>,
    port: Option<std::rc::Rc<QuietPort>>,
) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(c);
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Bruno"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    p.add_messages(&cid("c1"), root_with_replies());
    if let Some(e) = fail {
        p.fail_next(Op::Replies, e);
    }
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let p: Option<std::rc::Rc<dyn parla_web::CallPort>> =
        port.map(|p| p as std::rc::Rc<dyn parla_web::CallPort>);
    let session = cx.new(|cx| WebSession::start_with_port(provider, p, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let s = session.clone();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s, "w1".into(), window, cx));
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(1400.), gpui::px(800.)),
        |_, _| gpui::div(),
    );
    (
        Rig {
            shell,
            session,
            fake,
        },
        cx,
    )
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

pub(crate) fn open_thread(r: &Rig, cx: &mut VisualTestContext) {
    click(cx, "thread-open-1.000001");
    assert!(panel(r, cx).is_some(), "the thread panel opened");
}

fn panel(r: &Rig, cx: &mut VisualTestContext) -> Option<Entity<ThreadPanel<WebSession>>> {
    r.shell.read_with(cx, |s, _| s.thread_panel().cloned())
}

fn texts(r: &Rig, cx: &mut VisualTestContext) -> Vec<String> {
    let p = panel(r, cx).expect("a panel");
    p.read_with(cx, |p, cx| p.texts(cx))
}

fn thread_composer_focused(r: &Rig, cx: &mut VisualTestContext) -> bool {
    let p = panel(r, cx).expect("a panel");
    let c = p.read_with(cx, |p, _| p.composer().clone());
    cx.update(|w, cx| gpui::Focusable::focus_handle(c.read(cx), cx).is_focused(w))
}

fn main_composer_focused(r: &Rig, cx: &mut VisualTestContext) -> bool {
    let c = r.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    cx.update(|w, cx| gpui::Focusable::focus_handle(c.read(cx), cx).is_focused(w))
}

fn replies_sent(f: &FakeProvider) -> Vec<(String, String)> {
    f.calls()
        .iter()
        .filter_map(|c| match c {
            Call::Reply { root, text, .. } => Some((root.0.to_string(), text.clone())),
            _ => None,
        })
        .collect()
}

fn follows(f: &FakeProvider) -> Vec<bool> {
    f.calls()
        .iter()
        .filter_map(|c| match c {
            Call::SetThreadFollowed { follow, .. } => Some(*follow),
            _ => None,
        })
        .collect()
}

#[gpui::test]
fn the_reply_count_opens_the_thread_beside_the_conversation(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    assert!(panel(&r, cx).is_none());
    open_thread(&r, cx);
    assert!(cx.debug_bounds("main-timeline").is_some());
    assert!(cx.debug_bounds("thread-title").is_some());
    assert!(thread_composer_focused(&r, cx));
}

#[gpui::test]
fn the_root_and_the_replies_are_listed(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    let t = texts(&r, cx);
    assert_eq!(t, ["the root", "first reply", "second reply"]);
}

#[gpui::test]
fn a_reply_is_sent_under_the_root(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_input("thanks");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        replies_sent(&r.fake),
        [("1.000001".to_string(), "thanks".to_string())]
    );
}

#[gpui::test]
fn a_failed_load_offers_retry_and_retry_loads(cx: &mut TestAppContext) {
    let (r, cx) = rig_with(
        cx,
        caps(true, false),
        Some(ProviderError::Network("down".into())),
    );
    open_thread(&r, cx);
    assert!(cx.debug_bounds("thread-load-error").is_some());
    assert!(r.session.read_with(cx, |s, _| {
        components::ThreadSource::replies_failed(s, &mid("c1", "1.000001"))
    }));
    click(cx, "thread-retry");
    assert!(cx.debug_bounds("thread-load-error").is_none());
    assert_eq!(texts(&r, cx), ["the root", "first reply", "second reply"]);
}

#[gpui::test]
fn following_and_unfollowing_ask_the_provider(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, true));
    open_thread(&r, cx);
    let p = panel(&r, cx).unwrap();
    assert_eq!(p.read_with(cx, |p, cx| p.followed(cx)), Some(false));
    click(cx, "thread-follow");
    assert_eq!(follows(&r.fake), [true]);
    assert_eq!(p.read_with(cx, |p, cx| p.followed(cx)), Some(true));
    click(cx, "thread-follow");
    assert_eq!(follows(&r.fake), [true, false]);
    assert_eq!(p.read_with(cx, |p, cx| p.followed(cx)), Some(false));
}

#[gpui::test]
fn without_thread_follow_there_is_no_bell(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    let p = panel(&r, cx).unwrap();
    assert_eq!(p.read_with(cx, |p, cx| p.followed(cx)), None);
    assert!(cx.debug_bounds("thread-follow").is_none());
}

#[gpui::test]
fn without_the_threads_capability_nothing_shows(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(false, true));
    assert!(cx.debug_bounds("thread-open-1.000001").is_none());
    assert!(panel(&r, cx).is_none());
    assert!(r.session.read_with(cx, |s, _| {
        let c = components::TimelineSource::capabilities(s);
        !c.threads && !c.thread_follow
    }));
}

#[gpui::test]
fn the_pop_out_button_is_not_offered(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    assert!(cx.debug_bounds("thread-pop-out").is_none());
}

#[gpui::test]
fn escape_closes_it_and_the_conversation_composer_gets_the_keyboard(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    assert!(main_composer_focused(&r, cx));
    assert!(r.session.read_with(cx, |s, _| s.state().threads.is_empty()));
}

#[gpui::test]
fn the_close_button_closes_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    click(cx, "thread-close");
    assert!(panel(&r, cx).is_none());
    assert!(main_composer_focused(&r, cx));
    assert!(r.session.read_with(cx, |s, _| s.state().threads.is_empty()));
}

#[gpui::test]
fn changing_conversation_closes_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    r.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    assert!(r.session.read_with(cx, |s, _| s.state().threads.is_empty()));
    assert!(main_composer_focused(&r, cx));
}

#[gpui::test]
fn the_switcher_works_with_a_thread_open(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_some()));
    assert!(panel(&r, cx).is_some());
    // Escape closes the switcher only; the thread stays with the keyboard.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    assert!(panel(&r, cx).is_some());
    assert!(thread_composer_focused(&r, cx));
    // Choosing another conversation closes the thread.
    cx.simulate_keystrokes("secondary-k");
    cx.simulate_input("rand");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        r.shell.read_with(cx, |s, _| s.conversation().cloned()),
        Some(cid("c2"))
    );
    assert!(panel(&r, cx).is_none());
    assert!(main_composer_focused(&r, cx));
}

#[gpui::test]
fn opening_another_thread_replaces_the_open_one(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    let before = r.fake.request_count();
    click(cx, "thread-open-1.000010");
    let p = panel(&r, cx).expect("a panel");
    assert_eq!(
        p.read_with(cx, |p, _| p.root().clone()),
        mid("c1", "1.000010")
    );
    assert_eq!(texts(&r, cx), ["other root", "other reply"]);
    let held: Vec<_> = r
        .session
        .read_with(cx, |s, _| s.state().threads.keys().cloned().collect());
    assert_eq!(held, [mid("c1", "1.000010")]);
    // The second thread was asked for: another replies call went out.
    assert!(r.fake.request_count() > before);
}

/// A selector built at run time (the test process is short-lived).
fn sel(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn typed_in_thread(r: &Rig, cx: &mut VisualTestContext) -> String {
    let p = panel(r, cx).expect("a panel");
    let c = p.read_with(cx, |p, _| p.composer().clone());
    c.read_with(cx, |c, cx| c.text(cx).to_string())
}

fn thread_state(r: &Rig, cx: &mut VisualTestContext) -> Vec<(String, domain::DeliveryState)> {
    r.session.read_with(cx, |s, _| {
        s.state()
            .threads
            .get(&mid("c1", "1.000001"))
            .map(|t| {
                t.replies
                    .messages()
                    .iter()
                    .map(|m| (m.text.to_string(), m.state.clone()))
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn failed_key(r: &Rig, cx: &mut VisualTestContext) -> String {
    r.session.read_with(cx, |s, _| {
        s.state().threads[&mid("c1", "1.000001")]
            .replies
            .messages()
            .iter()
            .find(|m| matches!(m.state, domain::DeliveryState::Failed(_)))
            .expect("a failed reply")
            .id
            .ts
            .0
            .to_string()
    })
}

fn reply_message(ts: &str, text: &str, root: &str) -> Message {
    let mut m = Message::new(mid("c1", ts), Some(uid("u2")), Arc::from(text));
    m.thread_root = Some(domain::MessageTs(Arc::from(root)));
    m
}

// ---- D1: a narrow window ---------------------------------------------

pub(crate) fn redraw(cx: &mut VisualTestContext, w: f32) {
    cx.simulate_resize(gpui::size(gpui::px(w), gpui::px(800.)));
    cx.run_until_parked();
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(w), gpui::px(800.)),
        |_, _| gpui::div(),
    );
}

#[gpui::test]
fn in_a_narrow_window_the_thread_replaces_the_conversation(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    // The layout switches where the sidebar, the conversation's minimum and
    // the detail panel no longer fit side by side.
    let switch = f32::from(
        themes::metrics::layout_sidebar()
            + themes::metrics::LAYOUT_TIMELINE_MIN
            + themes::metrics::layout_detail_panel(),
    );
    for w in [360.0_f32, 620.0, switch - 1.0] {
        redraw(cx, w);
        let limit = gpui::px(w);
        assert!(
            cx.debug_bounds("main-timeline").is_none(),
            "{w}: main pane hidden"
        );
        let title = cx.debug_bounds("thread-title").expect("title drawn");
        assert!(title.right() <= limit, "{w}: {title:?}");
        let input = cx
            .debug_bounds("composer-input")
            .expect("thread composer drawn");
        assert!(input.right() <= limit, "{w}: {input:?}");
        assert!(input.left() >= gpui::px(0.), "{w}: {input:?}");
    }
    // At the boundary itself both panes fit.
    redraw(cx, switch);
    assert!(cx.debug_bounds("main-timeline").is_some(), "at {switch}");
    assert!(cx.debug_bounds("thread-title").is_some(), "at {switch}");
    // Wide again: both panes show.
    redraw(cx, 1400.);
    assert!(cx.debug_bounds("main-timeline").is_some());
    assert!(cx.debug_bounds("thread-title").is_some());
}

#[gpui::test]
fn in_a_wide_window_both_panes_show(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    redraw(cx, 1000.);
    assert!(cx.debug_bounds("main-timeline").is_some());
    assert!(cx.debug_bounds("thread-title").is_some());
}

// ---- C2: the unsent reply is kept --------------------------------------

#[gpui::test]
fn an_unsent_reply_survives_escape_and_reopening(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_input("half a thought");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    open_thread(&r, cx);
    assert_eq!(typed_in_thread(&r, cx), "half a thought");
}

#[gpui::test]
fn an_unsent_reply_survives_the_close_button(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_input("later");
    click(cx, "thread-close");
    assert!(panel(&r, cx).is_none());
    open_thread(&r, cx);
    assert_eq!(typed_in_thread(&r, cx), "later");
}

#[gpui::test]
fn an_unsent_reply_survives_changing_conversation(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_input("kept");
    r.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    r.session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(1400.), gpui::px(800.)),
        |_, _| gpui::div(),
    );
    open_thread(&r, cx);
    assert_eq!(typed_in_thread(&r, cx), "kept");
}

#[gpui::test]
fn each_thread_keeps_its_own_unsent_reply(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_input("for A");
    click(cx, "thread-open-1.000010");
    assert_eq!(typed_in_thread(&r, cx), "");
    cx.simulate_input("for B");
    click(cx, "thread-open-1.000001");
    assert_eq!(typed_in_thread(&r, cx), "for A");
    click(cx, "thread-open-1.000010");
    assert_eq!(typed_in_thread(&r, cx), "for B");
}

#[gpui::test]
fn a_sent_reply_leaves_no_draft(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_input("sent");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    open_thread(&r, cx);
    assert_eq!(typed_in_thread(&r, cx), "");
}

#[gpui::test]
fn the_drafts_are_bounded_and_sign_out_clears_them(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    let n = parla_web::THREAD_DRAFTS_MAX + 5;
    r.session.update(cx, |s, cx| {
        for i in 0..n {
            s.set_thread_draft(
                mid("c1", &format!("9.{i:06}")),
                domain::ComposedText::plain("x"),
                cx,
            );
        }
    });
    r.session.read_with(cx, |s, _| {
        assert_eq!(s.thread_draft_count(), parla_web::THREAD_DRAFTS_MAX);
        assert!(
            s.thread_draft(&mid("c1", "9.000000")).is_none(),
            "oldest dropped"
        );
        assert!(
            s.thread_draft(&mid("c1", &format!("9.{:06}", n - 1)))
                .is_some()
        );
    });
    drop(r.session.update(cx, |s, cx| s.teardown(cx)));
    assert_eq!(r.session.read_with(cx, |s, _| s.thread_draft_count()), 0);
}

// ---- C3: replies -------------------------------------------------------

#[gpui::test]
fn a_reply_shows_once_after_the_provider_echo(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_input("thanks");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        texts(&r, cx),
        ["the root", "first reply", "second reply", "thanks"]
    );
    // The realtime echo of the same message lands.
    let ts = r.session.read_with(cx, |s, _| {
        s.state().threads[&mid("c1", "1.000001")]
            .replies
            .messages()
            .last()
            .unwrap()
            .id
            .ts
            .clone()
    });
    let mut echo = Message::new(
        domain::MessageId {
            conversation: cid("c1"),
            ts,
        },
        Some(uid("u1")),
        Arc::from("thanks"),
    );
    echo.thread_root = Some(domain::MessageTs(Arc::from("1.000001")));
    r.fake.push_event(ProviderEvent::MessagePosted(echo));
    cx.run_until_parked();
    assert_eq!(
        texts(&r, cx),
        ["the root", "first reply", "second reply", "thanks"]
    );
}

#[gpui::test]
fn a_failed_reply_offers_retry_and_discard(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    r.fake
        .fail_next(Op::Reply, ProviderError::NotAllowed("no".into()));
    cx.simulate_input("oops");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(replies_sent(&r.fake).is_empty());
    let key = failed_key(&r, cx);
    assert!(
        cx.debug_bounds(sel(format!("message-failed-delete-{key}")))
            .is_some()
    );
    // Retry resends it.
    click(cx, sel(format!("message-failed-retry-{key}")));
    assert_eq!(
        replies_sent(&r.fake),
        [("1.000001".to_string(), "oops".to_string())]
    );
    assert_eq!(texts(&r, cx).iter().filter(|t| *t == "oops").count(), 1);
    // A second failure, discarded (the click moved the keyboard to Retry).
    let c = panel(&r, cx)
        .unwrap()
        .read_with(cx, |p, _| p.composer().clone());
    cx.update(|w, cx| w.focus(&gpui::Focusable::focus_handle(c.read(cx), cx), cx));
    r.fake
        .fail_next(Op::Reply, ProviderError::NotAllowed("no".into()));
    cx.simulate_input("again");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let key = failed_key(&r, cx);
    click(cx, sel(format!("message-failed-delete-{key}")));
    assert!(!texts(&r, cx).contains(&"again".to_string()));
    assert!(
        !thread_state(&r, cx)
            .iter()
            .any(|(_, st)| matches!(st, domain::DeliveryState::Failed(_)))
    );
}

#[gpui::test]
fn a_realtime_reply_arrives_while_the_panel_is_open(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    r.fake
        .push_event(ProviderEvent::MessagePosted(reply_message(
            "1.000004",
            "live reply",
            "1.000001",
        )));
    cx.run_until_parked();
    assert_eq!(
        texts(&r, cx),
        ["the root", "first reply", "second reply", "live reply"]
    );
}

#[gpui::test]
fn a_reaction_toggles_on_a_reply(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    let p = panel(&r, cx).unwrap();
    let id = mid("c1", "1.000003");
    let me = |cx: &mut VisualTestContext| {
        p.read_with(cx, |p, cx| p.reaction_pills(&id, cx))
            .iter()
            .map(|x| (x.count, x.me))
            .collect::<Vec<_>>()
    };
    assert_eq!(me(cx), [(1, false)]);
    click(cx, "reaction-tada");
    assert_eq!(me(cx), [(2, true)]);
    assert!(
        r.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::React { add: true, .. }))
    );
    click(cx, "reaction-tada");
    assert_eq!(me(cx), [(1, false)]);
    assert!(
        r.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::React { add: false, .. }))
    );
}

#[gpui::test]
fn replies_landing_after_another_thread_opened_are_ignored(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    r.fake.hold(Op::Replies);
    click(cx, "thread-open-1.000001");
    click(cx, "thread-open-1.000010");
    // B's answer lands first, then A's.
    r.fake.release_newest();
    cx.run_until_parked();
    r.fake.release();
    cx.run_until_parked();
    assert_eq!(texts(&r, cx), ["other root", "other reply"]);
    let held: Vec<_> = r
        .session
        .read_with(cx, |s, _| s.state().threads.keys().cloned().collect());
    assert_eq!(held, [mid("c1", "1.000010")]);
}

#[gpui::test]
fn a_failure_landing_after_close_leaves_no_failure_behind(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    r.fake.hold(Op::Replies);
    r.fake
        .fail_next(Op::Replies, ProviderError::Network("down".into()));
    click(cx, "thread-open-1.000001");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    r.fake.release();
    cx.run_until_parked();
    assert!(
        !r.session
            .read_with(cx, |s, _| s.replies_failed(&mid("c1", "1.000001")))
    );
    // Opening it again starts clean.
    open_thread(&r, cx);
    assert!(cx.debug_bounds("thread-load-error").is_none());
}

#[gpui::test]
fn a_reconnect_refetches_the_open_thread(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    // A reply that came in while the socket was down.
    r.fake
        .add_message(reply_message("1.000004", "missed", "1.000001"));
    r.fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    r.fake
        .push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
    assert_eq!(
        texts(&r, cx),
        ["the root", "first reply", "second reply", "missed"]
    );
}

#[gpui::test]
fn reply_in_thread_on_a_message_without_replies_opens_the_panel(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    let t = r.shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
    cx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(
                components::MessageAction::ReplyInThread,
                mid("c1", "1.000020"),
                w,
                cx,
            )
        })
    });
    cx.run_until_parked();
    let p = panel(&r, cx).expect("the panel opened");
    assert_eq!(
        p.read_with(cx, |p, _| p.root().clone()),
        mid("c1", "1.000020")
    );
    assert!(thread_composer_focused(&r, cx));
}

#[gpui::test]
fn reading_a_thread_marks_it_read_at_the_provider(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    // The first load of the replies already marks the thread read, up to
    // its newest reply.
    open_thread(&r, cx);
    let marks: Vec<(String, String, String)> = r
        .fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::MarkThreadRead {
                conversation,
                root,
                ts,
            } => Some((
                conversation.0.to_string(),
                root.0.to_string(),
                ts.0.to_string(),
            )),
            _ => None,
        })
        .collect();
    assert_eq!(
        marks,
        vec![(
            "c1".to_string(),
            "1.000001".to_string(),
            "1.000003".to_string()
        )]
    );
}

// ---- C4: a press on the panel's blank space keeps the composer --------

#[gpui::test]
fn a_press_on_the_panel_header_keeps_the_composer_focused(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    assert!(thread_composer_focused(&r, cx));
    let b = cx.debug_bounds("thread-heading").expect("heading");
    cx.simulate_click(
        gpui::point(b.right() - gpui::px(4.), b.center().y),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(thread_composer_focused(&r, cx));
    let d = cx.debug_bounds("thread-replies-divider").expect("divider");
    cx.simulate_click(d.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(thread_composer_focused(&r, cx));
}

// ---- Escape order ------------------------------------------------------

#[gpui::test]
fn escape_closes_the_delete_confirm_before_the_thread(cx: &mut TestAppContext) {
    let c = Capabilities {
        delete: true,
        ..caps(true, false)
    };
    let (r, cx) = rig(cx, c);
    open_thread(&r, cx);
    let t = r.shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
    let h = t.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|w, cx| w.focus(&h, cx));
    t.update(cx, |t, cx| t.select(Some(mid("c1", "1.000020")), cx));
    cx.dispatch_action(components::DeleteMessage);
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.delete_dialog().is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.delete_dialog().is_none()));
    assert!(panel(&r, cx).is_some(), "the thread stays");
}

#[gpui::test]
fn escape_ends_a_composer_edit_before_the_thread(cx: &mut TestAppContext) {
    let c = Capabilities {
        edit: true,
        ..caps(true, false)
    };
    let (r, cx) = rig(cx, c);
    open_thread(&r, cx);
    let t = r.shell.read_with(cx, |s, _| s.timeline().cloned().unwrap());
    t.update(cx, |_, cx| {
        cx.emit(components::TimelineEvent::EditRequested {
            id: mid("c1", "1.000020"),
            text: "plain".into(),
        })
    });
    cx.run_until_parked();
    let c = r.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    assert!(c.read_with(cx, |c, _| c.editing().is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(c.read_with(cx, |c, _| c.editing().is_none()));
    assert!(panel(&r, cx).is_some(), "the thread stays");
}

#[gpui::test]
fn escape_closes_settings_before_the_thread(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    click(cx, "open-settings");
    assert!(r.shell.read_with(cx, |s, _| s.settings_panel().is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.settings_panel().is_none()));
    assert!(panel(&r, cx).is_some(), "the thread stays");
}

// ---- Focus returns to the composer that had it ---------------------------

#[gpui::test]
fn closing_a_dialog_returns_the_keyboard_to_the_main_composer_that_had_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    assert!(thread_composer_focused(&r, cx));
    let c = r.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    let h = c.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|w, cx| w.focus(&h, cx));
    assert!(main_composer_focused(&r, cx));
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    assert!(
        main_composer_focused(&r, cx),
        "main composer keeps the keyboard"
    );
    assert!(!thread_composer_focused(&r, cx));
}

#[gpui::test]
fn closing_a_dialog_returns_the_keyboard_to_the_thread_composer_that_had_it(
    cx: &mut TestAppContext,
) {
    let (r, cx) = rig(cx, caps(true, false));
    open_thread(&r, cx);
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.switcher().is_none()));
    assert!(thread_composer_focused(&r, cx));
}

/// Resizes the window until the strip's column is `column` wide, then checks
/// that the tiles sit in one row and each is brought inside by an arrow.
fn assert_tiles_inside_column(cx: &mut VisualTestContext, ids: &[&str], column: f32) {
    let draw = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        cx.update(|w, cx| w.draw(cx).clear(cx));
    };
    let strip = |cx: &mut VisualTestContext| cx.debug_bounds("attachment-strip").expect("strip");
    let mut width = 600.0;
    for _ in 0..3 {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.)));
        draw(cx);
        width += column - strip(cx).size.width.as_f32();
    }
    let strip = strip(cx);
    assert_eq!(strip.size.width, gpui::px(column), "the column");
    let window = cx.update(|w, _| w.viewport_size().width);
    assert!(strip.right() <= window, "{strip:?} outside the window");
    let tile = themes::metrics::LAYOUT_ATTACHMENT_TILE_HEIGHT;
    let pad = themes::metrics::SPACE_2;
    assert_eq!(strip.size.height, tile + pad + pad, "one tile tall");
    let mut top = None;
    for (n, id) in ids.iter().enumerate() {
        if n > 0 {
            let next = cx.debug_bounds("attachments-next").expect("next arrow");
            cx.simulate_click(next.center(), gpui::Modifiers::none());
            draw(cx);
        }
        for part in ["file-card", "file-download"] {
            let selector: &'static str = format!("{part}-{id}").leak();
            let b = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} drawn"));
            assert!(
                b.left() >= strip.left() && b.right() <= strip.right(),
                "{selector} {b:?} outside the column {strip:?}"
            );
            if part == "file-card" {
                assert_eq!(b.top(), *top.get_or_insert(b.top()), "one row");
            }
        }
    }
}

/// The browser app's thread panel, whose reply has the files `ids`.
fn assert_web_tiles(cx: &mut TestAppContext, ids: &[&str], column: f32) {
    let (r, cx) = rig(cx, caps(true, false));
    let mut reply = Message::new(mid("c1", "1.000004"), Some(uid("u2")), Arc::from(""));
    reply.thread_root = Some(domain::MessageTs(Arc::from("1.000001")));
    reply.files = ids
        .iter()
        .map(|id| domain::FileRef {
            id: domain::FileId(Arc::from(*id)),
            name: Arc::from("quarterly-planning-export-final.bin"),
            title: None,
            mime: Arc::from("application/octet-stream"),
            size: 2048,
            kind: domain::FileKind::Other,
            thumbs: Arc::from([]),
            animated: Arc::from([]),
            download: Some(domain::RemoteUrl(Arc::from("https://files.example.com/dl"))),
            preview: None,
            lines: None,
            video: None,
            tombstone: false,
            ext: domain::ProviderExt::none(),
        })
        .collect();
    r.fake.add_messages(&cid("c1"), vec![reply]);
    open_thread(&r, cx);
    assert_tiles_inside_column(cx, ids, column);
}

#[gpui::test]
fn the_browser_app_scrolls_two_tiles_in_a_150_px_column(cx: &mut TestAppContext) {
    assert_web_tiles(cx, &["A", "B"], 150.0);
}

#[gpui::test]
fn the_browser_app_scrolls_two_tiles_in_a_250_px_column(cx: &mut TestAppContext) {
    assert_web_tiles(cx, &["A", "B"], 250.0);
}

#[gpui::test]
fn the_browser_app_scrolls_three_tiles_in_a_150_px_column(cx: &mut TestAppContext) {
    assert_web_tiles(cx, &["A", "B", "C"], 150.0);
}

#[gpui::test]
fn the_browser_app_scrolls_three_tiles_in_a_250_px_column(cx: &mut TestAppContext) {
    assert_web_tiles(cx, &["A", "B", "C"], 250.0);
}

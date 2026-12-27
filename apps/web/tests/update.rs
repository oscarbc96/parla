//! A new build on the server: looked for when the socket comes back, offered as a
//! toast with Reload, which loses nothing without saying so.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use domain::test_support::{FakeProvider, cid, conv, member, msg, uid};
use domain::test_support::{Op, mid};
use domain::{Capabilities, ChatProvider, LiveCall, LiveCallId, ProviderEvent};
use futures::channel::oneshot;
use gpui::{App, Entity, Focusable as _, Modifiers, Task, TestAppContext, VisualTestContext};
use native_web::MemoryKeyValue;
use parla_web::attach::PickedFile;
use parla_web::update::{self, AppPage};
use parla_web::{BootConfig, Resume, Route, Shell, Started, Starter, WebRoot, WebSession};
use settings::WorkspaceKey;
use store::Store as _;

use crate::gate_store::GateStore;
use crate::support::{flow, no_eraser};
use crate::threads::{QuietPort, caps, open_thread, rig_full};

const INDEX: &str = include_str!("../web/index.html");

/// The page the server sends for a build whose module is `wasm`.
fn index(wasm: &str) -> String {
    INDEX.replace("@PATH@", "/app/").replace("@WASM@", wasm)
}

struct Page {
    served: Option<String>,
    /// Answers the test sends by hand, one per fetch, in fetch order.
    slow: RefCell<VecDeque<oneshot::Receiver<Option<String>>>>,
    fetches: Cell<u32>,
    reloads: Cell<u32>,
}

impl Page {
    fn new(served: Option<String>) -> Rc<Page> {
        Rc::new(Page {
            served,
            slow: RefCell::default(),
            fetches: Cell::new(0),
            reloads: Cell::new(0),
        })
    }

    fn newer() -> Rc<Page> {
        Page::new(Some(index("parla-bbbb.wasm")))
    }
}

impl AppPage for Page {
    fn running(&self) -> Option<String> {
        Some("/app/assets/parla-aaaa.wasm".into())
    }
    fn served(&self, cx: &mut App) -> Task<Option<String>> {
        self.fetches.set(self.fetches.get() + 1);
        match self.slow.borrow_mut().pop_front() {
            Some(answer) => cx.spawn(async move |_| answer.await.ok().flatten()),
            None => Task::ready(self.served.clone()),
        }
    }
    fn reload(&self) {
        self.reloads.set(self.reloads.get() + 1);
    }
}

struct Setup<'a> {
    page: Rc<Page>,
    provider: Arc<FakeProvider>,
    store: Arc<GateStore>,
    shell: Entity<Shell>,
    session: Entity<WebSession>,
    cx: &'a mut VisualTestContext,
}

/// A signed-in shell on `c1`, with calls and files.
fn setup(cx: &mut TestAppContext, page: Rc<Page>, durable: bool) -> Setup<'_> {
    let installed = page.clone();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
        i18n::gpui::add_catalog(cx, native::catalog());
        update::install(cx, installed);
    });
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        live_calls: true,
        relay_calls: true,
        call_e2ee: true,
        files: true,
        edit: true,
        ..Capabilities::default()
    });
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_messages(&cid("c1"), vec![msg("c1", "1.000001", "hello")]);
    p.add_conversation(conv("c2", "random"));
    p.push_event(ProviderEvent::Connected { reconnect: false });
    let provider = Arc::new(p);
    let store = GateStore::new();
    let (started, kept) = (provider.clone(), store.clone());
    let starter: Starter = Rc::new(move |_, _| {
        Task::ready(Ok(Started {
            port: Some(Rc::new(QuietPort::default())),
            store: kept.clone(),
            durable,
            ..Started::plain(started.clone() as Arc<dyn ChatProvider>)
        }))
    });
    let kv = Arc::new(MemoryKeyValue::default());
    let config = BootConfig::from_page(
        Some("embedded"),
        "https://chat.example.com/app/",
        "https://chat.example.com",
    )
    .unwrap();
    let (root, cx) = cx.add_window_view(|window, cx| {
        WebRoot::new(config, flow(kv), starter, no_eraser(), window, cx)
    });
    root.update(cx, |r, cx| {
        r.resume(Resume::Kept(WorkspaceKey::new("fake", "w1")), cx)
    });
    cx.run_until_parked();
    let shell = root.read_with(cx, |r, _| r.shell().cloned().expect("signed in"));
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
    let session = shell.read_with(cx, |s, _| s.session().clone());
    Setup {
        page,
        provider,
        store,
        shell,
        session,
        cx,
    }
}

fn reconnect(provider: &FakeProvider, cx: &mut VisualTestContext) {
    provider.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    provider.push_event(ProviderEvent::Connected { reconnect: true });
    cx.run_until_parked();
}

/// The offer toasts on screen: how many, and the first one's second line.
fn offers(cx: &mut VisualTestContext) -> Vec<Option<String>> {
    cx.update(|_, cx| {
        components::Toasts::stacks(cx)
            .iter()
            .flat_map(|s| {
                s.read(cx)
                    .visible()
                    .iter()
                    .filter(|t| t.key.as_deref() == Some("new-version"))
                    .map(|t| t.detail.as_ref().map(|d| d.to_string()))
                    .collect::<Vec<_>>()
            })
            .collect()
    })
}

fn detail(cx: &mut VisualTestContext) -> String {
    offers(cx).into_iter().next().flatten().unwrap_or_default()
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
}

fn type_draft(shell: &Entity<Shell>, cx: &mut VisualTestContext, text: &str) {
    let composer = shell.read_with(cx, |s, _| s.composer().cloned().expect("a composer"));
    let handle = composer.read_with(cx, |c, cx| c.focus_handle(cx));
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.run_until_parked();
    cx.simulate_input(text);
    cx.run_until_parked();
}

fn open(shell: &Entity<Shell>, cx: &mut VisualTestContext, conv: &str) {
    let route = Route::Conversation {
        ws: "w1".into(),
        conv: conv.into(),
    };
    shell.update(cx, |s, cx| s.set_route(&route, cx));
    cx.run_until_parked();
}

fn stored_drafts(store: &GateStore) -> Vec<String> {
    futures::executor::block_on(store.drafts(&WorkspaceKey::new("fake", "w1")))
        .unwrap()
        .into_iter()
        .map(|(_, body, _)| body.text.to_string())
        .collect()
}

fn join_call(s: &mut Setup<'_>) {
    let call = LiveCall {
        id: LiveCallId("h1".into()),
        conversation: cid("c1"),
        participants: vec![uid("u2")].into(),
        started: 0,
        created_by: Some(uid("u2")),
        is_dm: false,
        webinar: None,
        thread: None,
        invited: Default::default(),
        declined: Default::default(),
    };
    // Listed too: a reconnect ends a call the server no longer lists.
    s.provider.set_live_calls(vec![call.clone()]);
    s.provider.push_event(ProviderEvent::LiveCallUpdated(call));
    s.cx.run_until_parked();
    s.session.update(s.cx, |s, cx| s.join(cid("c1"), cx));
    s.cx.run_until_parked();
    let joining = s
        .session
        .read_with(s.cx, |s, _| s.call_state().active().is_some());
    assert!(joining, "the call is being joined");
}

fn leave_call(s: &mut Setup<'_>) {
    s.session.update(s.cx, |s, cx| s.leave_call(cx));
    s.cx.run_until_parked();
}

#[gpui::test]
fn a_new_build_after_a_reconnect_is_offered_once_and_reload_loads_it(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    assert_eq!(s.page.fetches.get(), 0, "nothing looks before a reconnect");
    reconnect(&s.provider, s.cx);
    reconnect(&s.provider, s.cx);
    assert_eq!(offers(s.cx).len(), 1);
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn the_same_build_offers_nothing(cx: &mut TestAppContext) {
    let s = setup(cx, Page::new(Some(index("parla-aaaa.wasm"))), true);
    reconnect(&s.provider, s.cx);
    assert_eq!(s.page.fetches.get(), 1);
    assert!(offers(s.cx).is_empty());
}

#[gpui::test]
fn an_unreadable_answer_offers_nothing(cx: &mut TestAppContext) {
    let s = setup(cx, Page::new(None), true);
    reconnect(&s.provider, s.cx);
    assert!(offers(s.cx).is_empty());
}

#[gpui::test]
fn a_proxy_error_page_offers_nothing(cx: &mut TestAppContext) {
    let page = Page::new(Some("<html>a proxy error page</html>".into()));
    let s = setup(cx, page, true);
    reconnect(&s.provider, s.cx);
    assert!(offers(s.cx).is_empty());
}

#[gpui::test]
fn reload_waits_until_the_open_draft_is_written(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    type_draft(&s.shell, s.cx, "half a thought");
    reconnect(&s.provider, s.cx);
    let release = s.store.hold_draft_put();
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0, "the draft is not written yet");
    release.send(()).unwrap();
    s.cx.run_until_parked();
    assert_eq!(stored_drafts(&s.store), ["half a thought"]);
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn a_draft_that_cannot_be_written_stops_the_reload(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    type_draft(&s.shell, s.cx, "half a thought");
    reconnect(&s.provider, s.cx);
    s.store.fail_draft_puts();
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("could not be saved"));
}

#[gpui::test]
fn a_call_holds_the_offer_back_until_it_ends(cx: &mut TestAppContext) {
    let mut s = setup(cx, Page::newer(), true);
    join_call(&mut s);
    reconnect(&s.provider, s.cx);
    assert!(offers(s.cx).is_empty(), "no offer during a call");
    leave_call(&mut s);
    assert_eq!(offers(s.cx).len(), 1, "offered when the call ends");
    join_call(&mut s);
    assert!(offers(s.cx).is_empty(), "a new call withdraws it");
    leave_call(&mut s);
    assert_eq!(offers(s.cx).len(), 1);
    assert_eq!(s.page.reloads.get(), 0);
}

#[gpui::test]
fn a_thread_reply_asks_before_reloading(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    s.session.update(s.cx, |s, cx| {
        s.set_thread_draft(
            mid("c1", "1.000001"),
            domain::ComposedText::plain("my reply"),
            cx,
        )
    });
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("thread reply"));
    click(s.cx, "new-version-keep");
    assert!(offers(s.cx).is_empty(), "keep working closes it");
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    click(s.cx, "new-version-anyway");
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn text_in_the_open_thread_composer_asks_before_reloading(cx: &mut TestAppContext) {
    let page = Page::newer();
    let installed = page.clone();
    cx.update(|cx| update::install(cx, installed));
    let (r, cx) = rig_full(cx, caps(true, false), None, None);
    open_thread(&r, cx);
    cx.simulate_input("typed in the thread");
    cx.run_until_parked();
    reconnect(&r.fake, cx);
    click(cx, "new-version-reload");
    assert_eq!(page.reloads.get(), 0);
    assert!(detail(cx).contains("thread reply"));
}

#[gpui::test]
fn a_staged_file_asks_before_reloading(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    s.session.update(s.cx, |s, cx| {
        let file = PickedFile::from_bytes("a.txt", "text/plain", b"a".to_vec());
        s.stage_files(cid("c1"), None, vec![file], cx)
    });
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("files"));
    click(s.cx, "new-version-anyway");
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn a_draft_kept_only_in_memory_asks_before_reloading(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), false);
    type_draft(&s.shell, s.cx, "gone with the tab");
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("unsent text"));
}

#[gpui::test]
fn a_slow_answer_after_a_second_reconnect_offers_once(cx: &mut TestAppContext) {
    let page = Page::newer();
    let (first, answer_first) = oneshot::channel();
    let (second, answer_second) = oneshot::channel();
    page.slow.borrow_mut().extend([answer_first, answer_second]);
    let mut s = setup(cx, page, true);
    reconnect(&s.provider, s.cx);
    reconnect(&s.provider, s.cx);
    second.send(Some(index("parla-bbbb.wasm"))).unwrap();
    s.cx.run_until_parked();
    // A call begins before the first answer lands: it offers nothing.
    join_call(&mut s);
    first.send(Some(index("parla-bbbb.wasm"))).unwrap();
    s.cx.run_until_parked();
    assert!(offers(s.cx).is_empty(), "no offer during a call");
    leave_call(&mut s);
    assert_eq!(offers(s.cx).len(), 1);
}

#[gpui::test]
fn a_draft_left_behind_that_was_not_written_asks_before_reloading(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    s.store.fail_draft_puts();
    type_draft(&s.shell, s.cx, "half a thought");
    open(&s.shell, s.cx, "c2");
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("unsent text"));
    click(s.cx, "new-version-anyway");
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn a_failed_draft_is_written_again_on_reload(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    s.store.fail_draft_puts();
    type_draft(&s.shell, s.cx, "half a thought");
    open(&s.shell, s.cx, "c2");
    reconnect(&s.provider, s.cx);
    s.store.restore_draft_puts();
    click(s.cx, "new-version-reload");
    assert_eq!(stored_drafts(&s.store), ["half a thought"]);
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn an_unsent_message_that_was_not_written_asks_before_reloading(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    s.store.fail_outbox_puts();
    s.provider.hold(Op::Send);
    s.session
        .update(s.cx, |s, cx| s.send(cid("c1"), "on its way".into(), cx));
    s.cx.run_until_parked();
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("unsent text"));
}

#[gpui::test]
fn a_save_that_fails_during_a_call_offers_no_reload(cx: &mut TestAppContext) {
    let mut s = setup(cx, Page::newer(), true);
    type_draft(&s.shell, s.cx, "half a thought");
    reconnect(&s.provider, s.cx);
    let release = s.store.hold_draft_put();
    click(s.cx, "new-version-reload");
    join_call(&mut s);
    s.store.fail_draft_puts();
    release.send(()).unwrap();
    s.cx.run_until_parked();
    assert!(offers(s.cx).is_empty(), "no offer during a call");
    assert_eq!(s.page.reloads.get(), 0);
}

#[gpui::test]
fn an_edit_in_progress_asks_before_reloading(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    let t = s
        .shell
        .read_with(s.cx, |s, _| s.timeline().cloned().expect("a timeline"));
    t.update(s.cx, |_, cx| {
        cx.emit(components::TimelineEvent::EditRequested {
            id: mid("c1", "1.000001"),
            text: "hello".into(),
        })
    });
    s.cx.run_until_parked();
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("unsent text"));
}

/// Types a draft in `c1` whose write is held, then leaves for `c2`.
fn leave_a_draft_in_flight(s: &mut Setup<'_>) -> oneshot::Sender<()> {
    let release = s.store.hold_draft_put();
    type_draft(&s.shell, s.cx, "half a thought");
    open(&s.shell, s.cx, "c2");
    release
}

fn send_held(s: &mut Setup<'_>) {
    s.provider.hold(Op::Send);
    s.session
        .update(s.cx, |s, cx| s.send(cid("c2"), "on its way".into(), cx));
    s.cx.run_until_parked();
}

#[gpui::test]
fn a_write_that_never_settles_warns_and_reload_anyway_goes_at_once(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    let _never = s.store.hold_draft_put();
    type_draft(&s.shell, s.cx, "half a thought");
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    s.cx.executor().advance_clock(Duration::from_secs(6));
    s.cx.run_until_parked();
    assert_eq!(s.page.reloads.get(), 0);
    assert!(detail(s.cx).contains("unsent text"));
    click(s.cx, "new-version-anyway");
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn a_message_sent_while_reload_waits_is_waited_for_too(cx: &mut TestAppContext) {
    let mut s = setup(cx, Page::newer(), true);
    let draft = leave_a_draft_in_flight(&mut s);
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    let message = s.store.hold_outbox_put();
    send_held(&mut s);
    draft.send(()).unwrap();
    s.cx.run_until_parked();
    assert_eq!(s.page.reloads.get(), 0, "the message is not written yet");
    message.send(()).unwrap();
    s.cx.run_until_parked();
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn a_waiting_reload_does_not_stop_later_writes(cx: &mut TestAppContext) {
    let mut s = setup(cx, Page::newer(), true);
    let _draft = leave_a_draft_in_flight(&mut s);
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    send_held(&mut s);
    let ws = WorkspaceKey::new("fake", "w1");
    let kept = futures::executor::block_on(s.store.outbox(&ws)).unwrap();
    assert_eq!(kept.len(), 1);
}

/// Another tab of the same workspace saves a newer draft of `c1`.
fn another_tab_saves(store: &GateStore, text: &str) {
    let ws = WorkspaceKey::new("fake", "w1");
    let key = domain::DraftKey {
        conversation: cid("c1"),
        thread: None,
    };
    let body = Some(domain::ComposedText::plain(text));
    futures::executor::block_on(store.draft_put(&ws, key, body, i64::MAX)).unwrap();
}

#[gpui::test]
fn reload_keeps_a_newer_draft_another_tab_saved(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    type_draft(&s.shell, s.cx, "older");
    open(&s.shell, s.cx, "c2");
    open(&s.shell, s.cx, "c1");
    another_tab_saves(&s.store, "newer");
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(stored_drafts(&s.store), ["newer"]);
    assert_eq!(s.page.reloads.get(), 1);
}

#[gpui::test]
fn an_unchanged_draft_whose_write_failed_is_written_on_reload(cx: &mut TestAppContext) {
    let s = setup(cx, Page::newer(), true);
    s.store.fail_draft_puts();
    type_draft(&s.shell, s.cx, "half a thought");
    open(&s.shell, s.cx, "c2");
    open(&s.shell, s.cx, "c1");
    s.store.restore_draft_puts();
    reconnect(&s.provider, s.cx);
    click(s.cx, "new-version-reload");
    assert_eq!(stored_drafts(&s.store), ["half a thought"]);
    assert_eq!(s.page.reloads.get(), 1);
}

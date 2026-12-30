//! Search: the shared panel over the provider's server search. A query
//! reaches the provider after the panel's pause, hits show, a blank query
//! never leaves the app, a stale answer is dropped and a hit opens its
//! message.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use components::search_panel::DEBOUNCE;
use components::{SearchPanel, SearchScope, SearchSource as _};
use domain::test_support::{FakeProvider, Op, cid, conv, member, mid, msg, uid};
use domain::{
    Capabilities, ChatProvider, HitSource, MessageHit, ProviderError, ProviderEvent, SearchSort,
};
use gpui::{
    AppContext as _, ClipboardItem, Entity, EntityInputHandler as _, TestAppContext,
    VisualTestContext,
};
use parla_web::{Route, Shell, ShellEvent, WebSession};

struct Rig {
    shell: Entity<Shell>,
    session: Entity<WebSession>,
    fake: Arc<FakeProvider>,
    seen: Arc<Mutex<Vec<ShellEvent>>>,
}

fn hit(c: &str, ts: &str, text: &str) -> MessageHit {
    MessageHit {
        message: msg(c, ts, text),
        snippet: text.into(),
        source: HitSource::Remote,
    }
}

fn hits(n: usize) -> Vec<MessageHit> {
    (1..=n)
        .map(|i| hit("c2", &format!("{i}.000001"), &format!("needle {i}")))
        .collect()
}

fn rig(cx: &mut TestAppContext, search: bool) -> (Rig, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(Capabilities {
        search,
        threads: true,
        ..Capabilities::default()
    });
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    let mut root = msg("c1", "1.000001", "hello");
    root.reply_count = 2;
    p.add_messages(&cid("c1"), vec![root]);
    p.add_messages(
        &cid("c2"),
        (1..=30)
            .map(|i| msg("c2", &format!("{i}.000001"), &format!("needle {i}")))
            .collect(),
    );
    p.set_search_hits(hits(45));
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let (shell, cx) = cx.add_window_view({
        let session = session.clone();
        |w, cx| Shell::new(session, "w1".into(), w, cx)
    });
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&shell, move |_, ev: &ShellEvent, _| {
            log.lock().unwrap().push(ev.clone())
        })
        .detach();
    });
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
        gpui::size(gpui::px(1200.), gpui::px(800.)),
        |_, _| gpui::div(),
    );
    seen.lock().unwrap().clear();
    (
        Rig {
            shell,
            session,
            fake,
            seen,
        },
        cx,
    )
}

fn panel(r: &Rig, cx: &VisualTestContext) -> Option<Entity<SearchPanel<WebSession>>> {
    r.shell.read_with(cx, |s, _| s.search_panel().cloned())
}

fn open(r: &Rig, cx: &mut VisualTestContext) -> Entity<SearchPanel<WebSession>> {
    cx.simulate_keystrokes("secondary-shift-f");
    cx.run_until_parked();
    panel(r, cx).expect("the shortcut opens the search")
}

/// Types `q` and waits out the panel's pause.
fn type_query(q: &str, cx: &mut VisualTestContext) {
    cx.simulate_input(q);
    cx.executor()
        .advance_clock(DEBOUNCE + Duration::from_millis(1));
    cx.run_until_parked();
}

fn asked(r: &Rig) -> u64 {
    r.fake.request_count()
}

fn texts(p: &Entity<SearchPanel<WebSession>>, cx: &VisualTestContext) -> Vec<String> {
    p.read_with(cx, |p, cx| {
        p.hits(cx).iter().map(|h| h.snippet.to_string()).collect()
    })
}

/// Runs a search on the session as the panel does.
fn ask(r: &Rig, q: &str, cx: &mut VisualTestContext) {
    r.session.update(cx, |s, cx| {
        s.search(SearchScope::Messages, q.into(), SearchSort::Relevant, cx)
    });
    cx.run_until_parked();
}

fn results(r: &Rig, cx: &VisualTestContext) -> components::SearchResults {
    r.session.read_with(cx, |s, _| s.search_results().clone())
}

#[gpui::test]
fn a_query_reaches_the_provider_and_the_hits_show(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let p = open(&r, cx);
    type_query("needle", cx);
    let shown = texts(&p, cx);
    assert_eq!(shown.len(), 20, "the first page");
    assert_eq!(shown[0], "needle 1");
    assert_eq!(&*results(&r, cx).query, "needle");
}

#[gpui::test]
fn a_blank_query_never_reaches_the_provider(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let _ = open(&r, cx);
    let before = asked(&r);
    type_query("   ", cx);
    ask(&r, "", cx);
    ask(&r, "  \t ", cx);
    assert_eq!(asked(&r), before);
    assert!(results(&r, cx).remote.is_empty());
}

#[gpui::test]
fn the_next_page_adds_hits_until_the_server_has_no_more(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    ask(&r, "needle", cx);
    assert_eq!(results(&r, cx).remote.len(), 20);
    assert!(results(&r, cx).more);
    r.session.update(cx, |s, cx| s.more(cx));
    cx.run_until_parked();
    assert_eq!(results(&r, cx).remote.len(), 40);
    r.session.update(cx, |s, cx| s.more(cx));
    cx.run_until_parked();
    let done = results(&r, cx);
    assert_eq!(done.remote.len(), 45);
    assert!(!done.more);
    assert!(!done.pending);
}

#[gpui::test]
fn an_answer_for_an_older_query_is_dropped(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::SearchMessages);
    ask(&r, "needle", cx);
    assert!(results(&r, cx).pending);
    // The user cleared the field meanwhile.
    ask(&r, "", cx);
    r.fake.release();
    cx.run_until_parked();
    let now = results(&r, cx);
    assert!(now.remote.is_empty() && now.rows.is_empty());
    assert!(!now.pending);
}

#[gpui::test]
fn an_answer_after_sign_out_is_dropped_and_the_results_go(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    ask(&r, "needle", cx);
    assert!(!results(&r, cx).remote.is_empty());
    r.session.update(cx, |s, cx| drop(s.teardown(cx)));
    assert!(results(&r, cx).remote.is_empty(), "cleared at sign-out");
    // A search in flight when the user signs out does not bring them back.
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::SearchMessages);
    ask(&r, "needle", cx);
    assert!(results(&r, cx).pending);
    r.session.update(cx, |s, cx| drop(s.teardown(cx)));
    r.fake.release();
    cx.run_until_parked();
    let now = results(&r, cx);
    assert!(now.remote.is_empty() && !now.pending);
}

#[gpui::test]
fn an_answer_after_the_session_ended_is_dropped(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.hold(Op::SearchMessages);
    ask(&r, "needle", cx);
    assert!(results(&r, cx).pending);
    r.session.update(cx, |s, cx| drop(s.session_gone(cx)));
    r.fake.release();
    cx.run_until_parked();
    let now = results(&r, cx);
    assert!(now.remote.is_empty() && !now.pending);
}

#[gpui::test]
fn a_failed_search_shows_the_panels_error_note(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let p = open(&r, cx);
    r.fake
        .fail_next(Op::SearchMessages, ProviderError::Other("boom".into()));
    type_query("needle", cx);
    assert!(results(&r, cx).remote_error);
    assert_eq!(p.read_with(cx, |p, cx| p.notes(cx)).len(), 1);
    assert!(texts(&p, cx).is_empty());
}

#[gpui::test]
fn opening_a_hit_jumps_to_the_message_and_closes_the_panel(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let p = open(&r, cx);
    type_query("needle", cx);
    cx.simulate_keystrokes("down down enter");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none(), "the panel closed");
    drop(p);
    assert_eq!(
        r.shell.read_with(cx, |s, _| s.conversation().cloned()),
        Some(cid("c2"))
    );
    r.session.read_with(cx, |s, _| {
        assert_eq!(s.state().jump.as_ref(), Some(&mid("c2", "3.000001")));
    });
    assert_eq!(
        *r.seen.lock().unwrap(),
        [ShellEvent::Navigated(Route::Message {
            ws: "w1".into(),
            conv: "c2".into(),
            ts: "3.000001".into(),
        })]
    );
}

#[gpui::test]
fn escape_and_the_shortcut_close_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let _ = open(&r, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    let _ = open(&r, cx);
    cx.simulate_keystrokes("secondary-shift-f");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
}

#[gpui::test]
fn a_provider_without_server_search_has_no_entry(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, false);
    assert!(!r.session.read_with(cx, |s, _| s.remote_search()));
    cx.simulate_keystrokes("secondary-shift-f");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    assert!(cx.debug_bounds("open-search").is_none());
}

#[gpui::test]
fn the_button_opens_it_where_the_provider_searches(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let b = cx.debug_bounds("open-search").expect("the entry is drawn");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(panel(&r, cx).is_some());
}

#[gpui::test]
fn the_kept_hits_are_bounded(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.set_search_hits(hits(400));
    ask(&r, "needle", cx);
    for _ in 0..30 {
        r.session.update(cx, |s, cx| s.more(cx));
        cx.run_until_parked();
    }
    let done = results(&r, cx);
    assert_eq!(done.remote.len(), parla_web::SEARCH_KEPT);
    assert!(!done.more, "no further page is offered past the bound");
}

/// The People tab is one list: a stronger match only the server knows comes
/// first, and nobody shows twice.
#[gpui::test]
fn found_people_are_ranked_with_the_listed_ones(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    // Added after the session read the directory: only a search finds them.
    r.fake.add_member(member("u8", "Big Quokka"));
    r.session.update(cx, |s, cx| {
        s.search(SearchScope::People, "ana".into(), SearchSort::Relevant, cx)
    });
    cx.run_until_parked();
    assert_eq!(results(&r, cx).rows.len(), 1, "listed and found once");

    r.fake.add_member(member("u9", "Quokka"));
    r.session.update(cx, |s, cx| {
        s.search(
            SearchScope::People,
            "quokka".into(),
            SearchSort::Relevant,
            cx,
        )
    });
    cx.run_until_parked();
    let done = results(&r, cx);
    assert!(done.remote.is_empty());
    let targets: Vec<_> = done.rows.iter().map(|x| x.target.clone()).collect();
    assert_eq!(
        targets,
        [
            components::SearchTarget::Person(uid("u9")),
            components::SearchTarget::Person(uid("u8"))
        ]
    );
}

/// Opens the thread of the first message by its reply count.
fn open_thread(r: &Rig, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let b = cx
        .debug_bounds("thread-open-1.000001")
        .expect("the reply count is drawn");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert!(r.shell.read_with(cx, |s, _| s.thread_panel().is_some()));
}

#[gpui::test]
fn a_thread_opened_over_the_search_replaces_it(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let _ = open(&r, cx);
    open_thread(&r, cx);
    assert!(panel(&r, cx).is_none(), "the search made room");
    // Closing the (gone) search through its shortcut opens it again and
    // leaves no thread behind in the slot.
    cx.simulate_keystrokes("secondary-shift-f");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_some());
    assert!(r.shell.read_with(cx, |s, _| s.thread_panel().is_none()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(panel(&r, cx).is_none());
    assert!(r.shell.read_with(cx, |s, _| s.thread_panel().is_none()));
}

#[gpui::test]
fn a_reopened_search_starts_clean(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let _ = open(&r, cx);
    type_query("needle", cx);
    assert!(!results(&r, cx).remote.is_empty());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        results(&r, cx).remote.is_empty(),
        "closing forgets the hits"
    );
    r.fake
        .fail_next(Op::SearchMessages, ProviderError::Other("boom".into()));
    let _ = open(&r, cx);
    type_query("needle", cx);
    assert!(results(&r, cx).remote_error);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    let _ = open(&r, cx);
    let now = results(&r, cx);
    assert!(!now.remote_error && now.remote.is_empty() && now.query.is_empty());
}

#[gpui::test]
fn a_hit_in_an_unlisted_conversation_is_not_offered_or_opened(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    r.fake.set_search_hits(vec![
        hit("c9", "1.000001", "needle away"),
        hit("c2", "2.000001", "needle here"),
    ]);
    let p = open(&r, cx);
    type_query("needle", cx);
    assert_eq!(texts(&p, cx), ["needle here"], "only the listed one shows");
    // A hit that stopped being listed meanwhile opens nothing.
    p.update(cx, |_, cx| {
        cx.emit(components::SearchPanelEvent::Open(mid("c9", "1.000001")))
    });
    cx.run_until_parked();
    assert!(panel(&r, cx).is_some(), "the panel stays");
    assert_eq!(
        r.shell.read_with(cx, |s, _| s.conversation().cloned()),
        Some(cid("c1"))
    );
    assert!(r.seen.lock().unwrap().is_empty());
}

#[gpui::test]
fn a_repeated_hit_is_kept_once(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let mut all = hits(20);
    all.extend(hits(5));
    all.extend((21..=25).map(|i| hit("c2", &format!("{i}.000001"), &format!("needle {i}"))));
    r.fake.set_search_hits(all);
    ask(&r, "needle", cx);
    r.session.update(cx, |s, cx| s.more(cx));
    cx.run_until_parked();
    assert_eq!(results(&r, cx).remote.len(), 25);
}

#[gpui::test]
fn the_last_page_is_cut_at_the_bound(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    // Five repeats make the first page short, so the bound falls inside a page.
    let mut all = vec![hit("c2", "1.000001", "needle 1"); 5];
    all.extend((2..=401).map(|i| hit("c2", &format!("{i}.000001"), &format!("needle {i}"))));
    r.fake.set_search_hits(all);
    ask(&r, "needle", cx);
    for _ in 0..30 {
        r.session.update(cx, |s, cx| s.more(cx));
        cx.run_until_parked();
    }
    let done = results(&r, cx);
    assert_eq!(done.remote.len(), parla_web::SEARCH_KEPT);
    assert!(!done.more);
}

#[gpui::test]
fn the_search_replaces_a_thread_and_its_draft_survives(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    open_thread(&r, cx);
    cx.simulate_input("half a reply");
    let _ = open(&r, cx);
    assert!(r.shell.read_with(cx, |s, _| s.thread_panel().is_none()));
    let kept = r
        .session
        .read_with(cx, |s, _| s.thread_draft(&mid("c1", "1.000001")).cloned());
    assert!(kept.is_some_and(|d| d.text.contains("half a reply")));
}

#[gpui::test]
fn a_provider_without_a_local_index_does_not_claim_one(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let p = open(&r, cx);
    r.fake
        .fail_next(Op::SearchMessages, ProviderError::Other("boom".into()));
    type_query("needle", cx);
    let notes = p.read_with(cx, |p, cx| p.notes(cx));
    assert_eq!(notes.len(), 1);
    assert!(!notes[0].contains("device"), "{notes:?}");
}

/// A paste as the browser app delivers it: the key finds nothing the app can
/// read, then the page's paste event hands the text to the input handler.
fn browser_paste(p: &Entity<SearchPanel<WebSession>>, text: &str, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("secondary-v");
    let input = p.read_with(cx, |p, _| p.input_for_test());
    let item = ClipboardItem::new_string(text.into());
    cx.update(|w, cx| input.update(cx, |i, cx| i.paste(item, w, cx)));
    cx.run_until_parked();
}

fn query(p: &Entity<SearchPanel<WebSession>>, cx: &VisualTestContext) -> String {
    p.read_with(cx, |p, _| p.query().to_string())
}

#[gpui::test]
fn a_filter_pasted_in_the_browser_before_a_word_stays_apart_from_it(cx: &mut TestAppContext) {
    for pasted in ["in:#x", " in:#x\r\n"] {
        let (r, cx) = rig(cx, true);
        let p = open(&r, cx);
        cx.simulate_input("important");
        cx.simulate_keystrokes("home");
        browser_paste(&p, pasted, cx);
        assert!(cx.debug_bounds("search-pill-0").is_some(), "{pasted:?}");
        assert_eq!(query(&p, cx), "in:#x important", "{pasted:?}");
    }
}

#[gpui::test]
fn one_undo_takes_back_a_paste_in_the_browser(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let p = open(&r, cx);
    cx.simulate_input("find ");
    browser_paste(&p, "me", cx);
    assert_eq!(query(&p, cx), "find me");
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    assert_eq!(query(&p, cx).trim(), "find");
}

#[gpui::test]
fn undo_brings_back_text_a_filter_was_pasted_over_in_the_browser(cx: &mut TestAppContext) {
    let (r, cx) = rig(cx, true);
    let p = open(&r, cx);
    cx.simulate_input("important");
    cx.simulate_keystrokes("secondary-a");
    browser_paste(&p, "in:#x", cx);
    assert!(cx.debug_bounds("search-pill-0").is_some());
    cx.simulate_keystrokes("secondary-z");
    cx.run_until_parked();
    assert_eq!(query(&p, cx), "in:#x important");
}

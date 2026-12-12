use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use components::{
    SearchPanel, SearchPanelEvent, SearchResults, SearchRow, SearchScope, SearchSource,
    SearchTarget,
};
use domain::test_support::{cid, mid, uid};
use gpui::{App, AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

struct Src {
    more_calls: usize,
    calls: Vec<(SearchScope, String)>,
    results: SearchResults,
    remote: bool,
}

impl SearchSource for Src {
    fn search(&mut self, scope: SearchScope, input: String, _: domain::SearchSort, _: &mut App) {
        self.calls.push((scope, input));
    }
    fn more(&mut self, _: &mut App) {
        self.more_calls += 1;
    }
    fn search_results(&self) -> &SearchResults {
        &self.results
    }
    fn remote_search(&self) -> bool {
        self.remote
    }
    fn provider_name(&self) -> &str {
        "Fakechat"
    }
}

fn row(ts: &str, text: &str) -> SearchRow {
    SearchRow::message(mid("C1", ts), "#general", "Bob", "10:13", text)
}

type Events = Rc<RefCell<Vec<SearchPanelEvent>>>;

fn setup<'a>(
    cx: &'a mut TestAppContext,
    remote: bool,
    prefill: Option<&str>,
) -> (
    Entity<Src>,
    Entity<SearchPanel<Src>>,
    &'a mut VisualTestContext,
    Events,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let src = cx.new(|_| Src {
        more_calls: 0,
        calls: vec![],
        results: SearchResults::default(),
        remote,
    });
    let s = src.clone();
    let name = prefill.map(str::to_string);
    let (view, vcx) = cx.add_window_view(move |_, cx| match &name {
        Some(n) => SearchPanel::in_conversation(s, n, cx),
        None => SearchPanel::new(s, cx),
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &SearchPanelEvent, _| {
            e.borrow_mut().push(ev.clone())
        })
        .detach();
    });
    vcx.update(|w, cx| {
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx)
    });
    (src, view, vcx, events)
}

#[gpui::test]
fn local_hits_first_then_remote(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx, true, None);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "local")],
            remote: vec![row("2.000001", "remote one"), row("3.000001", "remote two")],
            ..Default::default()
        }
    });
    view.update(vcx, |_, cx| cx.notify());
    let order: Vec<String> = view.read_with(vcx, |v, cx| {
        v.hits(cx).iter().map(|r| r.snippet.to_string()).collect()
    });
    assert_eq!(order, ["local", "remote one", "remote two"]);
    vcx.simulate_keystrokes("down down enter");
    assert_eq!(
        *events.borrow(),
        [SearchPanelEvent::Open(mid("C1", "3.000001"))]
    );
}

#[gpui::test]
fn offline_shows_local_only_with_note(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    assert!(view.read_with(vcx, |v, cx| v.notes(cx).is_empty()));
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "x".into(),
            rows: vec![row("1.000001", "local")],
            offline: true,
            ..Default::default()
        }
    });
    let notes = view.read_with(vcx, |v, cx| v.notes(cx));
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("Offline"), "{notes:?}");
}

#[gpui::test]
fn remote_failure_keeps_local_rows_and_says_so(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "x".into(),
            rows: vec![row("1.000001", "local")],
            remote_error: true,
            ..Default::default()
        }
    });
    let notes = view.read_with(vcx, |v, cx| v.notes(cx));
    assert!(notes[0].contains("server search failed"), "{notes:?}");
    assert_eq!(view.read_with(vcx, |v, cx| v.hits(cx).len()), 1);
}

#[gpui::test]
fn a_failed_show_more_says_so_next_to_the_button(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "x".into(),
            remote: vec![row("1.000001", "server")],
            more: true,
            more_error: true,
            ..Default::default()
        }
    });
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    let text = view
        .read_with(vcx, |v, cx| v.more_note(cx))
        .expect("a note");
    assert!(text.contains("Couldn't load more results"), "{text}");
    assert!(!text.contains("stored on device"), "{text}");
    // It is not a note under the field, and it is drawn above the button.
    let notes = view.read_with(vcx, |v, cx| v.notes(cx));
    assert!(!notes.contains(&text), "{notes:?}");
    let note = vcx.debug_bounds("search-more-error").expect("note drawn");
    let button = vcx.debug_bounds("search-more").expect("button drawn");
    assert!(note.bottom() <= button.top(), "{note:?} {button:?}");
}

#[gpui::test]
fn show_more_is_a_labelled_tab_stop_that_enter_activates(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "x".into(),
            remote: vec![row("1.000001", "server")],
            more: true,
            ..Default::default()
        }
    });
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-more").is_some());
    // Walk the tab order backwards from the field (`focus_prev` is what
    // Shift+Tab's action calls; the app binds it, this harness does not),
    // pressing Space on each stop until the button asks for the next page:
    // it is reachable, and nothing before it asked for it. (Enter is not
    // pressed on the way: on other stops it opens menus.)
    assert_eq!(src.read_with(vcx, |s, _| s.more_calls), 0);
    let mut reached = false;
    for _ in 0..30 {
        vcx.update(|w, cx| w.focus_prev(cx));
        vcx.simulate_keystrokes("space");
        if src.read_with(vcx, |s, _| s.more_calls) > 0 {
            reached = true;
            break;
        }
    }
    assert!(reached, "the button is not reachable with Tab");
    // The focus is on the button now: Enter activates it too.
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        src.read_with(vcx, |s, _| s.more_calls),
        2,
        "Enter does not activate the focused button"
    );
}

/// One server hit, the next page offered (`more`), loading (`pending`) or done.
fn paged(more: bool, pending: bool) -> SearchResults {
    SearchResults {
        query: "x".into(),
        remote: vec![row("1.000001", "server")],
        more,
        pending,
        ..Default::default()
    }
}

/// Puts the keyboard focus on "Show more results" (Shift+Tab from the
/// field) and activates it with Space; returns once the source was asked.
fn tab_to_show_more_and_press_space(src: &Entity<Src>, vcx: &mut VisualTestContext) {
    for _ in 0..30 {
        vcx.update(|w, cx| w.focus_prev(cx));
        vcx.simulate_keystrokes("space");
        if src.read_with(vcx, |s, _| s.more_calls) > 0 {
            return;
        }
    }
    panic!("the button is not reachable with Tab");
}

#[gpui::test]
fn show_more_keeps_the_keyboard_focus_while_the_page_loads(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    src.update(vcx, |s, _| s.results = paged(true, false));
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    tab_to_show_more_and_press_space(&src, vcx);
    // The page loads: the server offers no further page until it answers.
    src.update(vcx, |s, cx| {
        s.results = paged(false, true);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("search-more").is_some(),
        "the button left while its page loads, taking the focus with it"
    );
    // While it loads, pressing it again asks for nothing.
    vcx.simulate_keystrokes("enter");
    assert_eq!(src.read_with(vcx, |s, _| s.more_calls), 1);
    // The page arrives with another after it: the focus is still on the
    // button, so Enter asks for the next one.
    src.update(vcx, |s, cx| {
        s.results = paged(true, false);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        src.read_with(vcx, |s, _| s.more_calls),
        2,
        "the focus did not stay on the button"
    );
}

#[gpui::test]
fn the_last_page_hands_the_focus_back_to_the_field(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    src.update(vcx, |s, _| s.results = paged(true, false));
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    tab_to_show_more_and_press_space(&src, vcx);
    src.update(vcx, |s, cx| {
        s.results = paged(false, true);
        cx.notify();
    });
    vcx.run_until_parked();
    // The last page: no button is left to hold the focus.
    src.update(vcx, |s, cx| {
        s.results = paged(false, false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-more").is_none());
    let field = vcx.update(|w, cx| view.read(cx).focus_handle(cx).is_focused(w));
    assert!(field, "the focus was lost with the button");
}

#[gpui::test]
fn a_loading_page_that_was_not_asked_for_shows_no_button(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    // A first search waits for the server: nothing to show more of.
    src.update(vcx, |s, _| s.results = paged(false, true));
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-more").is_none());
}

#[gpui::test]
fn the_show_more_focus_ring_fits_its_label(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    src.update(vcx, |s, _| s.results = paged(true, false));
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    let list = vcx.debug_bounds("search-results").expect("list drawn");
    let button = vcx.debug_bounds("search-more").expect("button drawn");
    assert!(
        button.size.width < list.size.width / 2.,
        "the button spans the panel: {button:?} in {list:?}"
    );
}

#[gpui::test]
fn a_failed_page_after_a_long_list_scrolls_the_note_into_view(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    let many = |more_error: bool, more: bool| SearchResults {
        query: "x".into(),
        remote: (0..40)
            .map(|i| row(&format!("1.{i:06}"), "server hit"))
            .collect(),
        more,
        more_error,
        ..Default::default()
    };
    src.update(vcx, |s, _| s.results = many(false, true));
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    let list = vcx.debug_bounds("search-results").expect("list drawn");
    // The list is longer than its viewport: scroll to the end.
    vcx.simulate_event(gpui::ScrollEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-100_000.))),
        ..Default::default()
    });
    vcx.run_until_parked();
    let button = vcx.debug_bounds("search-more").expect("button drawn");
    assert!(button.bottom() <= list.bottom(), "{button:?} {list:?}");
    vcx.simulate_click(button.center(), gpui::Modifiers::none());
    assert_eq!(src.read_with(vcx, |s, _| s.more_calls), 1);
    // The page answers with nothing further, then a retry fails.
    src.update(vcx, |s, cx| {
        s.results = many(false, false);
        cx.notify();
    });
    vcx.run_until_parked();
    src.update(vcx, |s, cx| {
        s.results = many(true, true);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.run_until_parked();
    let note = vcx.debug_bounds("search-more-error").expect("note drawn");
    let button = vcx.debug_bounds("search-more").expect("button drawn");
    for b in [note, button] {
        assert!(
            b.top() >= list.top() && b.bottom() <= list.bottom(),
            "{b:?} outside {list:?}"
        );
    }
    // The user scrolls back up to read the hits; a later change of the
    // session (here the same failure again) must not pull the list down.
    vcx.simulate_event(gpui::ScrollEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(100_000.))),
        ..Default::default()
    });
    vcx.run_until_parked();
    let top_hit = vcx.debug_bounds("search-more").expect("button drawn");
    assert!(top_hit.top() > list.bottom(), "scrolled up: {top_hit:?}");
    src.update(vcx, |s, cx| {
        s.results = many(true, true);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.run_until_parked();
    let after = vcx.debug_bounds("search-more").expect("button drawn");
    assert!(after.top() > list.bottom(), "pulled down again: {after:?}");
}

#[gpui::test]
fn no_show_more_note_without_a_failure(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "x".into(),
            remote: vec![row("1.000001", "server")],
            more: true,
            ..Default::default()
        }
    });
    view.update(vcx, |v, cx| v.set_query("x", cx));
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |v, cx| v.more_note(cx)).is_none());
    assert!(vcx.debug_bounds("search-more-error").is_none());
}

#[gpui::test]
fn prefills_current_conversation(cx: &mut TestAppContext) {
    let (_src, view, vcx, _) = setup(cx, false, Some("#general"));
    assert_eq!(
        view.read_with(vcx, |v, _| v.query().to_string()),
        "in:#general "
    );
}

#[gpui::test]
fn warnings_shown_for_unknown_names(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, false, None);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "x".into(),
            warnings: vec!["in:#nope".into(), "from:@ghost".into()],
            ..Default::default()
        }
    });
    let notes = view.read_with(vcx, |v, cx| v.notes(cx));
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("in:#nope, from:@ghost"), "{notes:?}");
}

#[gpui::test]
fn scope_tabs_need_the_search_capability(cx: &mut TestAppContext) {
    let (_s, local, vcx, _) = setup(cx, false, None);
    assert_eq!(
        local.read_with(vcx, |v, cx| v.scopes(cx)),
        [SearchScope::Messages]
    );
    // Without server search the other tabs cannot be selected either.
    local.update(vcx, |v, cx| v.set_scope(SearchScope::People, cx));
    assert_eq!(
        local.read_with(vcx, |v, _| v.scope()),
        SearchScope::Messages
    );
}

#[gpui::test]
fn switching_scope_searches_again(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx, true, None);
    view.update(vcx, |v, cx| v.set_query("ana", cx));
    view.update(vcx, |v, cx| v.set_scope(SearchScope::People, cx));
    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    assert_eq!(
        src.read_with(vcx, |s, _| s.calls.clone()),
        [(SearchScope::People, "ana".to_string())]
    );
}

#[gpui::test]
fn each_kind_of_hit_opens_its_target(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx, true, None);
    let mut person = row("1.000001", "Ana");
    person.target = SearchTarget::Person(uid("u2"));
    let mut conv = row("1.000001", "general");
    conv.target = SearchTarget::Conversation(cid("C1"));
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "a".into(),
            rows: vec![person, conv],
            ..Default::default()
        }
    });
    view.update(vcx, |_, cx| cx.notify());
    vcx.simulate_keystrokes("enter down enter");
    assert_eq!(
        *events.borrow(),
        [
            SearchPanelEvent::OpenPerson(uid("u2")),
            SearchPanelEvent::OpenConversation(cid("C1"))
        ]
    );
}

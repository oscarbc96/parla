use crate::common;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use components::{
    FilterChoice, PreviewLine, SearchPanel, SearchPanelEvent, SearchResults, SearchRow,
    SearchScope, SearchSource, filter_values, format_date_time, highlight_spans, query_filter,
    resolve_user_ids, results_count_label, results_label, toggle_value, without_filter,
};
use domain::SearchSort;
use domain::test_support::mid;
use gpui::{
    App, AppContext as _, Entity, EntityInputHandler as _, Focusable as _, TestAppContext,
    VisualTestContext,
};
use themes::metrics::{DURATION_BASE, DURATION_FAST};

struct Src {
    queries: Vec<String>,
    results: SearchResults,
    /// Messages around `1.000001`, the only hit whose context is known.
    context: Vec<PreviewLine>,
    loads: Vec<Option<domain::MessageId>>,
    /// The provider has a web link for every message.
    link: bool,
    /// The provider searches on its server (scope tabs).
    remote: bool,
    /// The sort of each search asked for, in order.
    sorts: Vec<SearchSort>,
    /// The orders the provider's server applies itself.
    server_sorts: &'static [SearchSort],
    /// The recent searches, newest first.
    recents: Vec<std::sync::Arc<str>>,
    /// The queries a hit was opened with, in order.
    remembered: Vec<String>,
}

impl SearchSource for Src {
    fn search(&mut self, _: SearchScope, query: String, sort: SearchSort, _: &mut App) {
        self.results.query = query.clone().into();
        self.queries.push(query);
        self.sorts.push(sort);
    }
    fn filter_choices(&self, prefix: &str) -> Vec<FilterChoice> {
        let pairs: &[(&str, &str)] = match prefix {
            "in:" => &[("#general", "#general"), ("#random", "#random")],
            "from:" => &[("@ana", "Ana"), ("@bruno", "Bruno")],
            _ => &[],
        };
        pairs
            .iter()
            .map(|(v, l)| FilterChoice::new(*v, *l))
            .collect()
    }
    fn server_sorts(&self) -> &[SearchSort] {
        self.server_sorts
    }
    fn search_results(&self) -> &SearchResults {
        &self.results
    }
    fn context(&self, id: &domain::MessageId, _: &App) -> Vec<PreviewLine> {
        if self.context.iter().any(|l| l.id == *id) {
            self.context.clone()
        } else {
            Vec::new()
        }
    }
    fn load_context(&mut self, id: Option<domain::MessageId>, _: &mut App) {
        self.loads.push(id);
    }
    fn remote_search(&self) -> bool {
        self.remote
    }
    fn recent_searches(&self) -> &[std::sync::Arc<str>] {
        &self.recents
    }
    fn remember_search(&mut self, query: &str, _: &mut App) {
        self.remembered.push(query.to_string());
        self.recents.retain(|r| &**r != query);
        self.recents.insert(0, query.into());
    }
    fn clear_recent_searches(&mut self, _: &mut App) {
        self.recents.clear();
    }
    fn message_link(&self, id: &domain::MessageId) -> Option<String> {
        self.link
            .then(|| format!("https://example.invalid/{}", id.ts.0))
    }
}

fn line(ts: &str, text: &str) -> PreviewLine {
    PreviewLine {
        id: mid("C1", ts),
        author: "Ana".into(),
        avatar: None,
        time: "10:00".into(),
        text: text.to_string().into(),
        mention: false,
    }
}

fn row(ts: &str, text: &str) -> SearchRow {
    SearchRow::message(mid("C1", ts), "#general", "Bob", "10:13", text)
}

type Events = Rc<RefCell<Vec<SearchPanelEvent>>>;
type Setup<'a> = (
    Entity<Src>,
    Entity<SearchPanel<Src>>,
    &'a mut VisualTestContext,
    Events,
);

fn setup(cx: &mut TestAppContext) -> Setup<'_> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        // Panes move at once; the motion tests turn this off.
        cx.set_reduce_motion(true);
    });
    let src = cx.new(|_| Src {
        queries: vec![],
        results: SearchResults::default(),
        context: vec![
            line("0.500001", "before"),
            line("1.000001", "deploy one"),
            line("1.500001", "after"),
        ],
        loads: vec![],
        link: false,
        remote: false,
        sorts: vec![],
        server_sorts: &[],
        recents: vec![],
        remembered: vec![],
    });
    let s = src.clone();
    let (view, vcx) = cx.add_window_view(|_, cx| SearchPanel::new(s, cx));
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

#[test]
fn highlights_whole_words_and_prefixes() {
    let s = "The deploy finished, deployed twice";
    assert_eq!(highlight_spans(s, "deploy"), vec![4..10]);
    assert_eq!(highlight_spans(s, "DEPLOY*"), vec![4..10, 21..29]);
    assert_eq!(
        highlight_spans(s, "\"finished\" twice"),
        vec![11..19, 30..35]
    );
    assert!(highlight_spans(s, "").is_empty());
}

#[test]
fn highlights_use_byte_offsets_with_unicode() {
    let s = "r\u{e9}sum\u{e9} deploy";
    assert_eq!(highlight_spans(s, "deploy"), vec![9..15]);
}

#[test]
fn result_count_label_is_plural_aware() {
    assert_eq!(results_label(1, &common::en()), "1 result");
    assert_eq!(results_label(3, &common::en()), "3 results");
}

#[gpui::test]
fn typing_is_debounced_into_one_search(cx: &mut TestAppContext) {
    let (src, _view, vcx, _) = setup(cx);
    vcx.simulate_input("dep");
    vcx.executor().advance_clock(Duration::from_millis(100));
    vcx.simulate_input("loy");
    vcx.executor().advance_clock(Duration::from_millis(100));
    assert!(src.read_with(vcx, |s, _| s.queries.is_empty()));
    vcx.executor().advance_clock(Duration::from_millis(300));
    vcx.run_until_parked();
    assert_eq!(src.read_with(vcx, |s, _| s.queries.clone()), ["deploy"]);
}

#[gpui::test]
fn clearing_the_query_clears_at_once(cx: &mut TestAppContext) {
    let (src, _view, vcx, _) = setup(cx);
    vcx.simulate_input("a");
    vcx.simulate_keystrokes("backspace");
    vcx.run_until_parked();
    assert_eq!(src.read_with(vcx, |s, _| s.queries.clone()), [""]);
}

#[gpui::test]
fn enter_opens_the_selected_hit_and_arrows_move(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one"), row("2.000001", "deploy two")],
            ..Default::default()
        }
    });
    view.update(vcx, |_, cx| cx.notify());
    vcx.simulate_keystrokes("down enter");
    assert_eq!(
        *events.borrow(),
        [SearchPanelEvent::Open(mid("C1", "2.000001"))]
    );
    vcx.simulate_keystrokes("up enter");
    assert_eq!(
        events.borrow()[1],
        SearchPanelEvent::Open(mid("C1", "1.000001"))
    );
}

/// An answer may rank new hits above the one the arrows picked.
#[gpui::test]
fn a_picked_hit_stays_selected_when_an_answer_lands_above_it(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx);
    let show = |rows: Vec<SearchRow>, vcx: &mut VisualTestContext| {
        src.update(vcx, |s, cx| {
            s.results = SearchResults {
                query: "deploy".into(),
                rows,
                ..Default::default()
            };
            cx.notify();
        });
        vcx.run_until_parked();
    };
    let one = row("1.000001", "deploy one");
    let two = row("2.000001", "deploy two");
    let new = row("3.000001", "deploy");

    // Nothing picked: the first row stays selected, whoever it is.
    show(vec![one.clone(), two.clone()], vcx);
    show(vec![new.clone(), one.clone(), two.clone()], vcx);
    assert_eq!(view.read_with(vcx, |p, _| p.selected()), 0);

    show(vec![one.clone(), two.clone()], vcx);
    vcx.simulate_keystrokes("down");
    show(vec![new, one, two], vcx);
    assert_eq!(view.read_with(vcx, |p, _| p.selected()), 2);
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        *events.borrow(),
        [SearchPanelEvent::Open(mid("C1", "2.000001"))]
    );
}

#[gpui::test]
fn escape_closes(cx: &mut TestAppContext) {
    let (_src, _view, vcx, events) = setup(cx);
    vcx.simulate_keystrokes("escape");
    assert_eq!(*events.borrow(), [SearchPanelEvent::Close]);
}

#[gpui::test]
fn enter_without_hits_does_nothing(cx: &mut TestAppContext) {
    let (_src, _view, vcx, events) = setup(cx);
    vcx.simulate_keystrokes("enter");
    assert!(events.borrow().is_empty());
}

#[test]
fn date_time_for_hits_spanning_days() {
    let t = domain::test_support::ts("1700000000.000100");
    let utc = jiff::tz::TimeZone::UTC;
    assert_eq!(
        format_date_time(&t, settings::Clock::H24, &utc, &common::en()),
        "Nov 14, 2023, 22:13"
    );
}

#[test]
fn user_ids_in_snippets_become_names() {
    let name = |id: &str| match id {
        "U0000001" => Some("Ana Reyes".to_string()),
        "U0000002" => Some("Bob".to_string()),
        _ => None,
    };
    assert_eq!(
        resolve_user_ids("rolled back @U0000001", name),
        "rolled back @Ana Reyes"
    );
    assert_eq!(
        resolve_user_ids("@U0000001, @U0000002: done. cc @U0000009!", name),
        "@Ana Reyes, @Bob: done. cc @U0000009!"
    );
    // Only whole tokens after an at sign: no e-mail addresses, no partial ids.
    assert_eq!(
        resolve_user_ids("mail bob@U0000001 or @U00000011", name),
        "mail bob@U0000001 or @U00000011"
    );
    assert_eq!(resolve_user_ids("no mentions", name), "no mentions");
}

#[gpui::test]
fn the_field_has_a_caret_and_deletes_whole_graphemes(cx: &mut TestAppContext) {
    let (_src, view, vcx, _) = setup(cx);
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes("left backspace");
    assert_eq!(view.read_with(vcx, |v, _| v.query().to_string()), "ac");
    vcx.simulate_input("e\u{301}");
    vcx.simulate_keystrokes("backspace");
    assert_eq!(view.read_with(vcx, |v, _| v.query().to_string()), "ac");
}

#[gpui::test]
fn pasting_flattens_lines_and_searches(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("one\ntwo \n".into()));
    vcx.dispatch_action(components::text_input::Paste);
    vcx.executor().advance_clock(Duration::from_millis(300));
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.query().to_string()), "one two");
    assert_eq!(src.read_with(vcx, |s, _| s.queries.clone()), ["one two"]);
}

#[gpui::test]
fn the_selected_hit_shows_in_context_and_jumps(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one"), row("2.000001", "deploy two")],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    let texts = |view: &Entity<SearchPanel<Src>>, vcx: &mut VisualTestContext| {
        view.read_with(vcx, |v, _| {
            v.preview()
                .iter()
                .map(|l| l.text.to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(texts(&view, vcx), ["before", "deploy one", "after"]);
    assert!(vcx.debug_bounds("search-preview").is_some());
    assert!(vcx.debug_bounds("search-jump").is_some());
    // Down moves to a hit whose context is not held: it is asked for (the
    // session drops the read of the hit before), and the hit shows meanwhile.
    vcx.simulate_keystrokes("down");
    assert_eq!(
        src.read_with(vcx, |s, _| s.loads.last().cloned()),
        Some(Some(mid("C1", "2.000001")))
    );
    assert_eq!(texts(&view, vcx), ["deploy two"]);
    assert!(events.borrow().is_empty(), "moving does not open");
    let jump = vcx.debug_bounds("search-jump").expect("jump button");
    vcx.simulate_click(jump.center(), gpui::Modifiers::none());
    assert_eq!(
        *events.borrow(),
        [SearchPanelEvent::Open(mid("C1", "2.000001"))]
    );
}

#[gpui::test]
fn a_conversation_hit_keeps_the_context_pane_as_a_placeholder(cx: &mut TestAppContext) {
    let (src, view, vcx, _events) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("gen", cx));
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "gen".into(),
            rows: vec![
                row("1.000001", "deploy one"),
                SearchRow {
                    target: components::SearchTarget::Conversation(domain::test_support::cid("C2")),
                    conversation: "#general".into(),
                    author: "".into(),
                    time: "".into(),
                    snippet: "#general".into(),
                },
            ],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    let pane = vcx.debug_bounds("search-preview").expect("pane").size.width;
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    let placeholder = vcx
        .debug_bounds("search-preview")
        .expect("the pane stays for a conversation hit");
    assert_eq!(placeholder.size.width, pane, "the width does not jump");
    assert!(vcx.debug_bounds("search-preview-empty").is_some());
    assert!(vcx.debug_bounds("search-jump").is_none());
    assert_eq!(
        src.read_with(vcx, |s, _| s.loads.last().cloned()),
        Some(None),
        "the read of the message hit is dropped"
    );
}

#[test]
fn the_context_pane_yields_before_the_timeline() {
    use gpui::px;
    use themes::metrics::{layout_detail_panel, layout_rail, layout_sidebar};
    let right_of_sidebar = |w: f32| px(w) - layout_rail() - layout_sidebar();
    // The timeline keeps what it had beside the hits alone.
    for w in [800.0, 1134.0] {
        assert_eq!(
            components::search_context_width(right_of_sidebar(w)),
            None,
            "{w}"
        );
    }
    let wide = components::search_context_width(right_of_sidebar(1600.0));
    assert_eq!(wide, Some(layout_detail_panel()));
    let mid = components::search_context_width(right_of_sidebar(1440.0)).expect("shown");
    assert!(mid < layout_detail_panel());
    assert!(
        right_of_sidebar(1440.0) - layout_detail_panel() - mid
            >= themes::metrics::LAYOUT_TIMELINE_MIN
    );
}

#[test]
fn query_filters_are_found_and_removed() {
    assert_eq!(query_filter("deploy in:#general", "in:"), Some("#general"));
    assert_eq!(query_filter("deploy IN:#general", "in:"), Some("#general"));
    assert_eq!(query_filter("deploy in:", "in:"), Some(""));
    assert_eq!(query_filter("deploy inbox", "in:"), None);
    assert_eq!(query_filter("from:@ana x", "in:"), None);
    assert_eq!(
        without_filter("in:#general deploy  from:@ana", "in:"),
        "deploy from:@ana"
    );
}

#[test]
fn the_count_line_says_where_results_came_from() {
    let local = SearchResults {
        rows: vec![row("1.000001", "a"), row("2.000001", "b")],
        ..Default::default()
    };
    assert_eq!(results_count_label(&local, &common::en()), "2 results");
    let both = SearchResults {
        remote: vec![row("3.000001", "c")],
        ..local
    };
    assert_eq!(
        results_count_label(&both, &common::en()),
        "3 results \u{b7} 1 from the server, 2 from your local cache"
    );
}

/// Clicks what is drawn under `selector`.
fn press(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
}

fn query(view: &Entity<SearchPanel<Src>>, vcx: &mut VisualTestContext) -> String {
    view.read_with(vcx, |v, _| v.query().to_string())
}

#[test]
fn quoted_filter_values_are_listed_and_toggled() {
    let q = r#"deploy in:#general IN:"@Ana Ruiz" from:bob"#;
    assert_eq!(filter_values(q, "in:"), ["#general", "@Ana Ruiz"]);
    assert_eq!(
        toggle_value(q, "in:", "#general"),
        r#"deploy IN:"@Ana Ruiz" from:bob"#
    );
    assert_eq!(
        toggle_value("deploy", "in:", "@Ana Ruiz"),
        r#"deploy in:"@Ana Ruiz""#
    );
    // A date bound holds one value: picking another replaces it.
    assert_eq!(
        toggle_value("x after:2024-01-01", "after:", "2024-02-02"),
        "x after:2024-02-02"
    );
}

#[gpui::test]
fn a_filter_is_a_searchable_multi_select(cx: &mut TestAppContext) {
    let (_src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    vcx.run_until_parked();
    // in:, from:, before:, after:, has:
    press(vcx, "search-filter-0");
    assert!(
        vcx.debug_bounds("search-filter-0-search").is_some(),
        "a search field"
    );
    press(vcx, "search-choice-0");
    press(vcx, "search-choice-1");
    assert_eq!(query(&view, vcx), "deploy in:#general in:#random");
    assert!(
        vcx.debug_bounds("search-filter-0-list").is_some(),
        "stays open"
    );
    press(vcx, "search-choice-0");
    assert_eq!(query(&view, vcx), "deploy in:#random");
}

#[gpui::test]
fn typing_narrows_the_choices_and_enter_picks_the_first(cx: &mut TestAppContext) {
    let (_src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    vcx.run_until_parked();
    press(vcx, "search-filter-1");
    vcx.simulate_input("bru");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-choice-1").is_none(), "only Bruno");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(query(&view, vcx), "deploy from:@bruno");
}

#[gpui::test]
fn the_choices_are_walked_with_the_keyboard_and_escape_closes(cx: &mut TestAppContext) {
    let (_src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    vcx.run_until_parked();
    press(vcx, "search-filter-4");
    vcx.simulate_keystrokes("down down enter");
    vcx.run_until_parked();
    assert_eq!(query(&view, vcx), "deploy has:link");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-filter-4-list").is_none());
}

#[gpui::test]
fn a_date_filter_offers_ranges(cx: &mut TestAppContext) {
    let (_src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    vcx.run_until_parked();
    press(vcx, "search-filter-3");
    press(vcx, "search-choice-0");
    let q = query(&view, vcx);
    let day = q.strip_prefix("deploy after:").expect("an after: filter");
    assert_eq!(day.len(), 10, "{q}");
    assert_eq!(components::search_panel::FILTERS[3].0, "after:");
    assert_eq!(components::search_panel::FILTERS[2].0, "before:");
}

#[gpui::test]
fn the_clear_button_empties_the_field(cx: &mut TestAppContext) {
    let (_src, view, vcx, _) = setup(cx);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("search-clear").is_none(),
        "nothing to clear"
    );
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    vcx.run_until_parked();
    let clear = vcx.debug_bounds("search-clear").expect("clear button");
    vcx.simulate_click(clear.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.query().to_string()), "");

    view.update(vcx, |v, cx| v.set_query("in:#general deploy", cx));
    vcx.run_until_parked();
    assert_eq!(pills(vcx), 1);
    let clear = vcx.debug_bounds("search-clear").expect("clear button");
    vcx.simulate_click(clear.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(pills(vcx), 0, "the clear button removes pills");
}

#[gpui::test]
fn message_hits_show_the_author_avatar(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("gen", cx));
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "gen".into(),
            rows: vec![
                row("1.000001", "deploy one"),
                SearchRow {
                    target: components::SearchTarget::Conversation(domain::test_support::cid("C2")),
                    conversation: "".into(),
                    author: "".into(),
                    time: "".into(),
                    snippet: "#general".into(),
                },
            ],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-hit-avatar-0").is_some());
    assert!(vcx.debug_bounds("search-hit-avatar-1").is_none());
}

#[gpui::test]
fn the_active_tab_counts_its_hits(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    src.update(vcx, |s, _| s.remote = true);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("search-scope-count").is_none(),
        "no hits yet"
    );
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one")],
            remote: vec![row("2.000001", "deploy two")],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-scope-count").is_some());
}

#[gpui::test]
fn the_context_pane_closes_until_another_hit(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one"), row("2.000001", "deploy two")],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    let close = vcx
        .debug_bounds("search-context-close")
        .expect("the pane has a close button");
    vcx.simulate_click(close.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-preview").is_none(), "closed");
    // A data change for the same hit keeps it closed.
    src.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-preview").is_none());
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("search-preview").is_some(),
        "another hit opens it again"
    );
}

#[gpui::test]
fn copy_link_puts_the_hit_link_on_the_clipboard(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one")],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("search-copy-link").is_none(),
        "no link from the provider: no button"
    );
    src.update(vcx, |s, cx| {
        s.link = true;
        cx.notify();
    });
    vcx.run_until_parked();
    let copy = vcx.debug_bounds("search-copy-link").expect("Copy link");
    vcx.simulate_click(copy.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://example.invalid/1.000001")
    );
    // The button itself says so, for a while.
    assert!(vcx.debug_bounds("copy-feedback-check").is_some());
    assert!(vcx.debug_bounds("copy-feedback-live").is_some());
    vcx.executor()
        .advance_clock(themes::metrics::DURATION_FEEDBACK);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("copy-feedback-check").is_none());
}

#[test]
fn highlight_folds_accents_like_the_index() {
    let s = "un café y José";
    assert_eq!(highlight_spans(s, "cafe"), vec![3..8]);
    assert_eq!(highlight_spans(s, "jose"), vec![11..16]);
    assert_eq!(highlight_spans(s, "CAFÉ"), vec![3..8]);
}

/// Hits on the device (2, 5) and from the server (9, 1).
fn mixed(src: &Entity<Src>, more: bool, vcx: &mut VisualTestContext) {
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("2.000001", "two"), row("5.000001", "five")],
            remote: vec![row("9.000001", "nine"), row("1.000001", "one")],
            more,
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
}

fn hit_texts(view: &Entity<SearchPanel<Src>>, vcx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(vcx, |v, cx| {
        v.hits(cx).iter().map(|h| h.snippet.to_string()).collect()
    })
}

#[gpui::test]
fn a_time_sort_merges_device_and_server_hits_and_searches_again(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    vcx.executor().advance_clock(Duration::from_millis(300));
    mixed(&src, false, vcx);
    assert_eq!(view.read_with(vcx, |v, _| v.sort()), SearchSort::Relevant);
    assert_eq!(hit_texts(&view, vcx), ["two", "five", "nine", "one"]);
    view.update(vcx, |v, cx| v.set_sort(SearchSort::Newest, cx));
    vcx.run_until_parked();
    assert_eq!(hit_texts(&view, vcx), ["nine", "five", "two", "one"]);
    assert_eq!(
        src.read_with(vcx, |s, _| s.sorts.last().copied()),
        Some(SearchSort::Newest),
        "the new order is asked of the source"
    );
    view.update(vcx, |v, cx| v.set_sort(SearchSort::Oldest, cx));
    vcx.run_until_parked();
    assert_eq!(hit_texts(&view, vcx), ["one", "two", "five", "nine"]);
    // Enter opens the first hit in the order shown.
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        *events.borrow(),
        [SearchPanelEvent::Open(mid("C1", "1.000001"))]
    );
}

#[gpui::test]
fn sorting_within_loaded_results_says_so(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    src.update(vcx, |s, _| {
        s.remote = true;
        s.server_sorts = &[SearchSort::Newest];
    });
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    mixed(&src, true, vcx);
    let note = "Sorted within loaded results";
    let notes = |view: &Entity<SearchPanel<Src>>, vcx: &mut VisualTestContext| {
        view.read_with(vcx, |v, cx| v.notes(cx))
    };
    view.update(vcx, |v, cx| v.set_sort(SearchSort::Oldest, cx));
    assert!(
        notes(&view, vcx).iter().any(|n| n == note),
        "the server cannot sort oldest first"
    );
    view.update(vcx, |v, cx| v.set_sort(SearchSort::Newest, cx));
    assert!(
        !notes(&view, vcx).iter().any(|n| n == note),
        "the server sorts newest first"
    );
    view.update(vcx, |v, cx| v.set_sort(SearchSort::Oldest, cx));
    mixed(&src, false, vcx);
    assert!(
        !notes(&view, vcx).iter().any(|n| n == note),
        "every hit is loaded: the order is exact"
    );
}

#[gpui::test]
fn the_sort_menu_opens_and_picks_with_clicks(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    mixed(&src, false, vcx);
    let sort = vcx.debug_bounds("search-sort").expect("the sort button");
    assert!(vcx.debug_bounds("search-sort-list").is_none());
    vcx.simulate_click(sort.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("search-sort-list").is_some(),
        "the menu opens"
    );
    let oldest = vcx.debug_bounds("search-sort-oldest").expect("Oldest");
    vcx.simulate_click(oldest.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.sort()), SearchSort::Oldest);
    assert!(
        vcx.debug_bounds("search-sort-list").is_none(),
        "a pick closes it"
    );
    // A second press on the button closes the open menu.
    let sort = vcx.debug_bounds("search-sort").unwrap();
    vcx.simulate_click(sort.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_click(sort.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-sort-list").is_none());
}

#[gpui::test]
fn people_and_conversations_have_no_sort(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    src.update(vcx, |s, _| s.remote = true);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    mixed(&src, false, vcx);
    assert!(vcx.debug_bounds("search-sort").is_some());
    view.update(vcx, |v, cx| v.set_scope(SearchScope::People, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-sort").is_none());
}

fn with_recents(src: &Entity<Src>, vcx: &mut VisualTestContext, list: &[&str]) {
    src.update(vcx, |s, cx| {
        s.recents = list.iter().map(|q| (*q).into()).collect();
        cx.notify();
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn a_blank_field_lists_the_recent_searches(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("search-recent-header").is_none(),
        "no recents, no header"
    );
    with_recents(&src, vcx, &["deploy", "in:#general cache"]);
    assert!(vcx.debug_bounds("search-recent-header").is_some());
    assert!(vcx.debug_bounds("search-recent-0").is_some());
    assert!(vcx.debug_bounds("search-recent-1").is_some());
    assert!(vcx.debug_bounds("search-recent-2").is_none());
    assert_eq!(
        view.read_with(vcx, |v, _| v.recent()),
        [
            std::sync::Arc::<str>::from("deploy"),
            "in:#general cache".into()
        ]
    );
    // Typing replaces the list with the hits' own state.
    view.update(vcx, |v, cx| v.set_query("dep", cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("search-recent-header").is_none());
}

#[gpui::test]
fn enter_on_a_recent_search_runs_it(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx);
    with_recents(&src, vcx, &["alpha", "beta"]);
    vcx.simulate_keystrokes("down enter");
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.query().to_string()), "beta");
    // At once, not after the debounce.
    assert_eq!(
        src.read_with(vcx, |s, _| s.queries.last().cloned()),
        Some("beta".into())
    );
    assert!(events.borrow().is_empty(), "running a search opens nothing");
    assert!(src.read_with(vcx, |s, _| s.remembered.is_empty()));
}

#[gpui::test]
fn clicking_a_recent_search_runs_it(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    with_recents(&src, vcx, &["alpha", "beta"]);
    let b = vcx.debug_bounds("search-recent-0").expect("first recent");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.query().to_string()), "alpha");
    assert_eq!(
        src.read_with(vcx, |s, _| s.queries.last().cloned()),
        Some("alpha".into())
    );
}

#[gpui::test]
fn opening_a_hit_remembers_the_search(cx: &mut TestAppContext) {
    let (src, view, vcx, events) = setup(cx);
    vcx.simulate_input("  deploy ");
    vcx.executor().advance_clock(Duration::from_millis(400));
    vcx.run_until_parked();
    assert!(
        src.read_with(vcx, |s, _| s.remembered.is_empty()),
        "typing remembers nothing"
    );
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one"), row("2.000001", "deploy two")],
            ..Default::default()
        }
    });
    view.update(vcx, |_, cx| cx.notify());
    vcx.simulate_keystrokes("enter");
    assert_eq!(src.read_with(vcx, |s, _| s.remembered.clone()), ["deploy"]);
    assert_eq!(events.borrow().len(), 1);
    // A click and the jump button remember it too.
    vcx.run_until_parked();
    let hit = vcx.debug_bounds("search-hit-1").expect("second hit");
    vcx.simulate_click(hit.center(), gpui::Modifiers::none());
    assert_eq!(src.read_with(vcx, |s, _| s.remembered.len()), 2);
    // The session's notification reads the selected hit's context.
    src.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    view.update(vcx, |v, cx| v.jump(cx));
    assert_eq!(src.read_with(vcx, |s, _| s.remembered.len()), 3);
}

#[gpui::test]
fn an_empty_query_remembers_nothing(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    src.update(vcx, |s, _| {
        s.results = SearchResults {
            query: "".into(),
            rows: vec![row("1.000001", "x")],
            ..Default::default()
        }
    });
    view.update(vcx, |_, cx| cx.notify());
    vcx.simulate_keystrokes("enter");
    assert!(src.read_with(vcx, |s, _| s.remembered.is_empty()));
}

#[gpui::test]
fn clear_empties_the_recent_searches(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    with_recents(&src, vcx, &["alpha", "beta"]);
    let clear = vcx.debug_bounds("search-recent-clear").expect("Clear");
    vcx.simulate_click(clear.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(src.read_with(vcx, |s, _| s.recents.is_empty()));
    assert!(view.read_with(vcx, |v, _| v.recent().is_empty()));
    assert!(vcx.debug_bounds("search-recent-header").is_none());
}

/// The query field is a text field named by its placeholder, in the user's
/// language, so a screen reader can find it and type into it.
#[gpui::test]
fn the_query_field_is_a_named_text_field(cx: &mut TestAppContext) {
    let (_src, _view, vcx, _) = setup(cx);
    let nodes = common::a11y_nodes(vcx);
    assert!(
        common::has_node(&nodes, "TextInput", "Search messages"),
        "no query field in {nodes:?}"
    );
    vcx.update(|_, cx| {
        i18n::gpui::init(cx, &[components::catalog()], i18n::LocalePref::System);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("es".parse().unwrap()));
    });
    let nodes = common::a11y_nodes(vcx);
    assert!(
        common::has_node(&nodes, "TextInput", "Buscar mensajes"),
        "no localised query field in {nodes:?}"
    );
}

/// The context pane draws one avatar per line, and several lines are often by
/// the same person: with accessibility on, each line's avatar must still get
/// its own node id. Two avatars with one id panic a debug build ("Duplicate
/// a11y node id") and drop the node in a release build (PAR-147).
#[gpui::test]
fn context_lines_by_one_author_have_unique_accessibility_ids(cx: &mut TestAppContext) {
    let (src, view, vcx, _events) = setup(cx);
    vcx.simulate_accessibility_activation();
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one")],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    assert_eq!(view.read_with(vcx, |v, _| v.preview().len()), 3);
    let avatars = common::a11y_nodes(vcx)
        .into_iter()
        .filter(|(role, label)| role == "Image" && label == "Ana")
        .count();
    assert_eq!(avatars, 3, "one avatar node per context line");
}

#[gpui::test]
fn the_copied_mark_stays_with_the_hit_it_copied(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    src.update(vcx, |s, cx| {
        s.link = true;
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one"), row("2.000001", "deploy two")],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
    let copy = vcx.debug_bounds("search-copy-link").expect("Copy link");
    vcx.simulate_click(copy.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("copy-feedback-check").is_some());
    view.update_in(vcx, |v, w, cx| w.focus(&v.focus_handle(cx), cx));
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
    assert!(vcx.debug_bounds("search-copy-link").is_some(), "hit two");
    assert!(vcx.debug_bounds("copy-feedback-check").is_none());
    assert!(vcx.debug_bounds("copy-feedback-live").is_none());
}

fn with_hit(
    cx: &mut TestAppContext,
) -> (
    Entity<Src>,
    Entity<SearchPanel<Src>>,
    &mut VisualTestContext,
) {
    let (src, view, vcx, _) = setup(cx);
    find_hit(&src, &view, vcx);
    (src, view, vcx)
}

/// Searches and gets one hit, which opens the context pane.
fn find_hit(src: &Entity<Src>, view: &Entity<SearchPanel<Src>>, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| v.set_query("deploy", cx));
    src.update(vcx, |s, cx| {
        s.results = SearchResults {
            query: "deploy".into(),
            rows: vec![row("1.000001", "deploy one")],
            ..Default::default()
        };
        cx.notify();
    });
    vcx.run_until_parked();
}

fn preview_width(vcx: &mut VisualTestContext) -> gpui::Pixels {
    vcx.debug_bounds("search-context")
        .map_or(gpui::px(0.0), |b| b.size.width)
}

fn step(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.simulate_next_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

fn close_context(view: &Entity<SearchPanel<Src>>, vcx: &mut VisualTestContext) {
    view.update(vcx, |v, cx| v.close_context(cx));
    step(vcx, Duration::ZERO);
}

#[gpui::test]
fn the_context_pane_slides_out_and_stops(cx: &mut TestAppContext) {
    let (_src, view, vcx) = with_hit(cx);
    vcx.update(|_, cx| cx.set_reduce_motion(false));
    step(vcx, DURATION_BASE + Duration::from_millis(1));
    let full = preview_width(vcx);
    assert!(full > gpui::px(0.0));
    close_context(&view, vcx);
    step(vcx, DURATION_FAST / 2);
    let leaving = preview_width(vcx);
    assert!(
        leaving > gpui::px(0.0) && leaving < full,
        "{leaving:?} {full:?}"
    );
    step(vcx, DURATION_FAST);
    assert!(vcx.debug_bounds("search-context").is_none());
    crate::common::assert_no_frames(vcx);
}

fn context_closes_at_once(cx: &mut TestAppContext, set: impl Fn(&mut gpui::App)) {
    let (_src, view, vcx) = with_hit(cx);
    vcx.update(|_, cx| set(cx));
    step(vcx, Duration::ZERO);
    close_context(&view, vcx);
    assert!(vcx.debug_bounds("search-context").is_none());
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_context_pane_closes_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    context_closes_at_once(cx, |cx| cx.set_reduce_motion(true));
}

#[gpui::test]
fn the_context_pane_closes_at_once_when_frozen(cx: &mut TestAppContext) {
    context_closes_at_once(cx, |cx| {
        cx.set_reduce_motion(false);
        components::set_motion(cx, components::Motion::Frozen)
    });
}

#[gpui::test]
fn the_context_pane_slides_in_and_stops(cx: &mut TestAppContext) {
    let (src, view, vcx, _) = setup(cx);
    vcx.update(|_, cx| cx.set_reduce_motion(false));
    step(vcx, Duration::ZERO);
    find_hit(&src, &view, vcx);
    step(vcx, Duration::ZERO);
    let first = preview_width(vcx);
    step(vcx, DURATION_BASE / 2);
    let half = preview_width(vcx);
    step(vcx, DURATION_BASE);
    step(vcx, Duration::from_millis(1));
    let full = preview_width(vcx);
    assert!(first < half && half < full, "{first:?} {half:?} {full:?}");
    crate::common::assert_no_frames(vcx);
}

fn context_opens_at_once(cx: &mut TestAppContext, set: impl Fn(&mut gpui::App)) {
    let (src, view, vcx, _) = setup(cx);
    vcx.update(|_, cx| set(cx));
    step(vcx, Duration::ZERO);
    find_hit(&src, &view, vcx);
    step(vcx, Duration::ZERO);
    let first = preview_width(vcx);
    assert!(first > gpui::px(0.0));
    step(vcx, DURATION_BASE);
    assert_eq!(preview_width(vcx), first, "full on the first frame");
    crate::common::assert_no_frames(vcx);
}

#[gpui::test]
fn the_context_pane_opens_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    context_opens_at_once(cx, |cx| cx.set_reduce_motion(true));
}

#[gpui::test]
fn the_context_pane_opens_at_once_when_frozen(cx: &mut TestAppContext) {
    context_opens_at_once(cx, |cx| {
        cx.set_reduce_motion(false);
        components::set_motion(cx, components::Motion::Frozen)
    });
}

#[cfg(target_os = "macos")]
const MOD: &str = "cmd";
#[cfg(not(target_os = "macos"))]
const MOD: &str = "ctrl";

fn pills(vcx: &mut VisualTestContext) -> usize {
    [
        "search-pill-0",
        "search-pill-1",
        "search-pill-2",
        "search-pill-3",
        "search-pill-4",
        "search-pill-5",
        "search-pill-6",
        "search-pill-7",
    ]
    .into_iter()
    .take_while(|s| vcx.debug_bounds(s).is_some())
    .count()
}

fn typed<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
) -> (Entity<SearchPanel<Src>>, &'a mut VisualTestContext) {
    let (_src, view, vcx, _) = setup(cx);
    vcx.run_until_parked();
    vcx.simulate_input(text);
    vcx.run_until_parked();
    (view, vcx)
}

fn set<'a>(
    cx: &'a mut TestAppContext,
    query: &str,
) -> (Entity<SearchPanel<Src>>, &'a mut VisualTestContext) {
    let (_src, view, vcx, _) = setup(cx);
    view.update(vcx, |v, cx| v.set_query(query, cx));
    vcx.run_until_parked();
    (view, vcx)
}

fn keys(vcx: &mut VisualTestContext, keys: &str) {
    vcx.simulate_keystrokes(keys);
    vcx.run_until_parked();
}

#[gpui::test]
fn a_filter_followed_by_a_space_becomes_a_pill(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "deploy in:#general from:@ana from:@bruno ");
    assert_eq!(pills(vcx), 3);
    assert_eq!(
        query(&view, vcx).trim(),
        "in:#general from:@ana from:@bruno deploy"
    );
}

#[gpui::test]
fn every_operator_becomes_a_pill(cx: &mut TestAppContext) {
    let (_view, vcx) = set(
        cx,
        "to:@a with:@b on:2026-01-02 during:2026-01 is:thread has:pin before:2026-03-01 after:2026-02-01",
    );
    assert_eq!(pills(vcx), 8);
}

#[gpui::test]
fn incomplete_malformed_quoted_and_excluded_words_stay_text(cx: &mut TestAppContext) {
    let text = "in: before:2026-13-01 has:nope \"from:@ana\" -in:#x in:#open";
    let (view, vcx) = typed(cx, text);
    assert_eq!(pills(vcx), 0);
    assert_eq!(query(&view, vcx), text);
}

#[gpui::test]
fn pasting_a_query_makes_pills(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "");
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "wwe in:#testestest from:@ana".into(),
    ));
    keys(vcx, &format!("{MOD}-v"));
    assert_eq!(pills(vcx), 2);
    assert_eq!(query(&view, vcx), "in:#testestest from:@ana wwe");
}

#[gpui::test]
fn a_set_query_keeps_its_text_and_shows_pills(cx: &mut TestAppContext) {
    let (view, vcx) = set(cx, "deploy in:#general");
    assert_eq!(pills(vcx), 1);
    assert_eq!(query(&view, vcx), "deploy in:#general");
}

#[gpui::test]
fn a_second_date_bound_replaces_the_first(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "before:2026-01-01 before:2026-02-01 ");
    assert_eq!(pills(vcx), 1);
    assert_eq!(query(&view, vcx).trim(), "before:2026-02-01");
}

#[gpui::test]
fn the_remove_button_takes_one_pill_away(cx: &mut TestAppContext) {
    let (view, vcx) = set(cx, "in:#general from:@ana deploy");
    press(vcx, "search-pill-remove-0");
    assert_eq!(pills(vcx), 1);
    assert_eq!(query(&view, vcx), "from:@ana deploy");
}

#[gpui::test]
fn backspace_selects_the_last_pill_then_removes_it(cx: &mut TestAppContext) {
    let (view, vcx) = set(cx, "in:#general from:@ana");
    keys(vcx, "backspace");
    assert_eq!(query(&view, vcx), "in:#general from:@ana");
    keys(vcx, "backspace");
    assert_eq!(query(&view, vcx), "in:#general");
}

#[gpui::test]
fn arrows_move_between_pills_and_delete_removes(cx: &mut TestAppContext) {
    let (view, vcx) = set(cx, "in:#general from:@ana deploy");
    keys(vcx, "home left left delete");
    assert_eq!(query(&view, vcx), "from:@ana deploy");
    // Right past the last pill returns to the text, where Delete edits it.
    keys(vcx, "left right delete");
    assert_eq!(query(&view, vcx), "from:@ana eploy");
}

#[gpui::test]
fn typing_leaves_the_selected_pill_alone(cx: &mut TestAppContext) {
    let (view, vcx) = set(cx, "in:#general");
    keys(vcx, "backspace");
    vcx.simulate_input("x");
    keys(vcx, "backspace");
    assert_eq!(query(&view, vcx).trim(), "in:#general");
}

#[gpui::test]
fn undo_works_on_the_text_and_never_brings_a_pill_back_as_text(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "wwe in:#general abc");
    keys(vcx, &format!("{MOD}-z"));
    assert_eq!(pills(vcx), 1);
    assert_eq!(query(&view, vcx).trim(), "in:#general wwe");
    keys(vcx, &format!("{MOD}-z {MOD}-z {MOD}-z"));
    assert_eq!(query(&view, vcx).trim(), "in:#general");
}

#[gpui::test]
fn copying_everything_gives_the_query_as_text(cx: &mut TestAppContext) {
    let (_view, vcx) = set(cx, "in:#general deploy");
    keys(vcx, &format!("{MOD}-a {MOD}-c"));
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()),
        Some("in:#general deploy".into())
    );
}

#[gpui::test]
fn the_filter_buttons_and_pills_agree(cx: &mut TestAppContext) {
    let (view, vcx) = set(cx, "in:#general");
    press(vcx, "search-filter-0");
    press(vcx, "search-choice-0");
    assert_eq!(pills(vcx), 0);
    assert_eq!(query(&view, vcx), "");
}

#[gpui::test]
fn pills_and_their_remove_buttons_have_names(cx: &mut TestAppContext) {
    let (_view, vcx) = set(cx, "in:#general");
    vcx.simulate_accessibility_activation();
    vcx.update(|w, _| w.refresh());
    let nodes = common::a11y_nodes(vcx);
    assert!(common::has_node(&nodes, "Group", "Filter in: #general"));
    assert!(common::has_node(
        &nodes,
        "Button",
        "Remove filter in: #general"
    ));
}

#[gpui::test]
fn many_pills_keep_the_caret_and_clear_button_inside_the_field(cx: &mut TestAppContext) {
    let query: Vec<String> = (0..30).map(|i| format!("from:@person{i}")).collect();
    let (_view, vcx) = set(cx, &query.join(" "));
    // Then as narrow as the panel gets: a window of just its own width.
    for width in [None, Some(themes::metrics::layout_detail_panel())] {
        if let Some(width) = width {
            vcx.simulate_resize(gpui::size(width, gpui::px(600.)));
            vcx.run_until_parked();
        }
        let field = vcx.debug_bounds("search-field").expect("field");
        for inside in ["text-input", "search-clear"] {
            let b = vcx.debug_bounds(inside).expect(inside);
            assert!(
                b.top() >= field.top()
                    && b.bottom() <= field.bottom()
                    && b.left() >= field.left()
                    && b.right() <= field.right(),
                "{inside} {b:?} outside {field:?} at {width:?}"
            );
        }
        assert!(field.size.height < gpui::px(200.), "{field:?}");
        if let Some(width) = width {
            assert!(field.right() <= width, "{field:?}");
        }
    }
}

/// Composes `text` as an input method does: marked, not yet committed.
fn compose(view: &Entity<SearchPanel<Src>>, vcx: &mut VisualTestContext, text: &str) {
    let input = view.read_with(vcx, |v, _| v.input_for_test());
    vcx.update(|w, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, text, None, w, cx)
        })
    });
    vcx.run_until_parked();
}

#[gpui::test]
fn a_composition_becomes_a_pill_only_when_committed(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "");
    compose(&view, vcx, "from:@a ");
    assert_eq!(pills(vcx), 0, "no pill while composing");
    let input = view.read_with(vcx, |v, _| v.input_for_test());
    vcx.update(|w, cx| input.update(cx, |i, cx| i.replace_text_in_range(None, "from:@a ", w, cx)));
    vcx.run_until_parked();
    assert_eq!(pills(vcx), 1);
}

#[gpui::test]
fn an_unmarked_composition_becomes_a_pill(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "");
    compose(&view, vcx, "from:@a ");
    assert_eq!(pills(vcx), 0, "no pill while composing");
    let input = view.read_with(vcx, |v, _| v.input_for_test());
    vcx.update(|w, cx| input.update(cx, |i, cx| i.unmark_text(w, cx)));
    vcx.run_until_parked();
    assert_eq!(pills(vcx), 1);
}

fn dated<'a>(
    cx: &'a mut TestAppContext,
    query: &str,
    filter: &'static str,
) -> (Entity<SearchPanel<Src>>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        // 2026-12-24 12:00 UTC.
        let now = jiff::Timestamp::from_second(1_798_113_600).unwrap();
        components::set_now(cx, std::sync::Arc::new(domain::FixedNow(now)));
        components::set_time_zone(cx, jiff::tz::TimeZone::UTC);
    });
    let (view, vcx) = set(cx, query);
    press(vcx, filter);
    (view, vcx)
}

#[gpui::test]
fn a_calendar_day_sets_the_date_and_closes_the_menu(cx: &mut TestAppContext) {
    let (view, vcx) = dated(cx, "deploy", "search-filter-2");
    assert!(vcx.debug_bounds("search-date-day-2026-12-24").is_some());
    press(vcx, "search-date-day-2026-12-10");
    assert_eq!(query(&view, vcx), "deploy before:2026-12-10");
    assert_eq!(pills(vcx), 1);
    assert!(vcx.debug_bounds("search-filter-2-list").is_none());
}

#[gpui::test]
fn the_calendar_changes_month(cx: &mut TestAppContext) {
    let (view, vcx) = dated(cx, "", "search-filter-3");
    press(vcx, "search-date-prev");
    press(vcx, "search-date-day-2026-11-05");
    assert_eq!(query(&view, vcx), "after:2026-11-05");
    press(vcx, "search-filter-3");
    // It opens on the picked month.
    press(vcx, "search-date-next");
    press(vcx, "search-date-day-2026-12-02");
    assert_eq!(query(&view, vcx), "after:2026-12-02");
}

#[gpui::test]
fn the_calendar_works_from_the_keyboard(cx: &mut TestAppContext) {
    let (view, vcx) = dated(cx, "", "search-filter-2");
    // Past the four presets: previous month, next month, then the first cell.
    keys(vcx, "tab tab tab tab tab tab tab enter");
    assert_eq!(query(&view, vcx), "before:2026-11-30");
    assert!(vcx.debug_bounds("search-filter-2-list").is_none());
}

/// Types `filter` with the caret `at` characters into `text`, then undoes once:
/// that press takes the typing of `text` back (a visible change), and redo
/// gives the free text back whole.
fn undo_after_filter(cx: &mut TestAppContext, text: &str, at: usize, filter: &str) {
    let (view, vcx) = typed(cx, text);
    keys(vcx, "home");
    for _ in 0..at {
        keys(vcx, "right");
    }
    vcx.simulate_input(filter);
    vcx.run_until_parked();
    assert_eq!(pills(vcx), 1);
    keys(vcx, &format!("{MOD}-z"));
    assert_eq!(query(&view, vcx), filter.trim(), "after undo");
    keys(vcx, &format!("{MOD}-shift-z"));
    assert_eq!(
        query(&view, vcx),
        format!("{} {text}", filter.trim()),
        "after redo"
    );
}

/// Pastes `filter` with the caret `at` characters into `text`.
fn paste_at<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    at: usize,
    filter: &str,
) -> (Entity<SearchPanel<Src>>, &'a mut VisualTestContext) {
    let (view, vcx) = typed(cx, text);
    keys(vcx, "home");
    for _ in 0..at {
        keys(vcx, "right");
    }
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string(filter.into()));
    keys(vcx, &format!("{MOD}-v"));
    (view, vcx)
}

#[gpui::test]
fn a_filter_pasted_before_a_word_stays_apart_from_it(cx: &mut TestAppContext) {
    let (view, vcx) = paste_at(cx, "important", 0, "in:#x");
    assert_eq!(pills(vcx), 1);
    assert_eq!(query(&view, vcx), "in:#x important");
}

#[gpui::test]
fn a_filter_pasted_before_a_multi_byte_word_stays_apart(cx: &mut TestAppContext) {
    let (view, vcx) = paste_at(cx, "héllo 日本", 6, "in:#café");
    assert_eq!(pills(vcx), 1);
    assert_eq!(query(&view, vcx), "in:#café héllo 日本");
}

#[gpui::test]
fn one_undo_after_a_filter_pasted_into_text_changes_it(cx: &mut TestAppContext) {
    let (view, vcx) = paste_at(cx, "find me", 0, "in:#x");
    keys(vcx, &format!("{MOD}-z"));
    assert_eq!(query(&view, vcx), "in:#x");
    keys(vcx, &format!("{MOD}-shift-z"));
    assert_eq!(query(&view, vcx), "in:#x find me");
}

#[gpui::test]
fn multi_byte_text_around_a_typed_filter_survives_undo_and_redo(cx: &mut TestAppContext) {
    undo_after_filter(cx, "héllo 日本 🎉", 6, "from:@zoë ");
}

#[gpui::test]
fn redo_after_undo_gives_back_the_text_typed_over_by_a_filter(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "naïve 🎉");
    keys(vcx, &format!("{MOD}-a"));
    vcx.simulate_input("in:#x ");
    vcx.run_until_parked();
    keys(vcx, &format!("{MOD}-z"));
    assert_eq!(query(&view, vcx), "in:#x naïve 🎉");
    keys(vcx, &format!("{MOD}-shift-z"));
    assert_eq!(query(&view, vcx), "in:#x");
    assert_eq!(pills(vcx), 1);
}

#[gpui::test]
fn undo_keeps_text_that_starts_like_the_typed_filter(cx: &mut TestAppContext) {
    undo_after_filter(cx, "find me", 0, "from:@ana ");
}

#[gpui::test]
fn undo_brings_back_text_a_filter_was_pasted_over(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "important");
    keys(vcx, &format!("{MOD}-a"));
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("in:#x".into()));
    keys(vcx, &format!("{MOD}-v"));
    assert_eq!(pills(vcx), 1);
    keys(vcx, &format!("{MOD}-z"));
    assert_eq!(query(&view, vcx), "in:#x important");
}

#[gpui::test]
fn a_filter_typed_before_a_word_waits_for_its_space(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "find me");
    keys(vcx, "home");
    vcx.simulate_input("from:");
    vcx.run_until_parked();
    assert_eq!(pills(vcx), 0, "still being typed");
    vcx.simulate_input("@ana ");
    vcx.run_until_parked();
    assert_eq!(query(&view, vcx), "from:@ana find me");
}

#[gpui::test]
fn undo_keeps_text_after_a_filter_typed_in_the_middle(cx: &mut TestAppContext) {
    undo_after_filter(cx, "deploy failed", 7, "from:@ana ");
}

#[gpui::test]
fn undo_brings_back_text_a_filter_was_typed_over(cx: &mut TestAppContext) {
    let (view, vcx) = typed(cx, "important");
    keys(vcx, &format!("{MOD}-a"));
    vcx.simulate_input("in:#x ");
    vcx.run_until_parked();
    keys(vcx, &format!("{MOD}-z"));
    assert_eq!(query(&view, vcx), "in:#x important");
}

/// Selects the pill, moves the caret or selection with `then`, and presses
/// Backspace: the text is edited, the pill stays.
fn backspace_after(cx: &mut TestAppContext, then: &str, left: &str) {
    let (view, vcx) = set(cx, "in:#general deploy");
    keys(vcx, "home left");
    keys(vcx, then);
    keys(vcx, "backspace");
    assert_eq!(pills(vcx), 1, "the pill stays");
    assert_eq!(query(&view, vcx).trim(), left);
}

#[gpui::test]
fn end_drops_the_pill_selection(cx: &mut TestAppContext) {
    backspace_after(cx, "end", "in:#general deplo");
}

#[gpui::test]
fn select_all_drops_the_pill_selection(cx: &mut TestAppContext) {
    backspace_after(cx, &format!("{MOD}-a"), "in:#general");
}

#[gpui::test]
fn shift_arrows_drop_the_pill_selection(cx: &mut TestAppContext) {
    backspace_after(cx, "shift-right", "in:#general eploy");
}

#[gpui::test]
fn a_loaded_query_keeps_the_last_date_bound(cx: &mut TestAppContext) {
    let (view, vcx) = set(cx, "before:2026-01-01 x before:2026-02-01");
    assert_eq!(pills(vcx), 1);
    assert_eq!(query(&view, vcx), "before:2026-02-01 x");
}

/// Names found by their plain spelling are bolded too.
#[test]
fn highlight_spans_reads_letters_without_an_accent_to_drop() {
    assert_eq!(highlight_spans("\u{141}ukasz Nowak", "lukasz"), vec![0..7]);
    assert_eq!(
        highlight_spans("S\u{f8}ren Stra\u{df}e", "soren strasse"),
        vec![0..6, 7..14]
    );
}

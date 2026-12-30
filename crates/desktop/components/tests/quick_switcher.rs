use std::cell::RefCell;
use std::rc::Rc;

use components::{
    PickerDelegate as _, PickerEvent, QuickSwitcher, SwitchDelegate, SwitchGroup, SwitchItem,
    SwitchKind, SwitchTarget, rank,
};
use domain::test_support::{cid, uid};
use gpui::{Entity, Focusable as _, TestAppContext, VisualTestContext, px};
use settings::WorkspaceKey;

fn ws(id: &str) -> WorkspaceKey {
    WorkspaceKey::new("fake", id)
}

/// A recent conversation of workspace `w`.
fn rc(w: &str, c: &str) -> (WorkspaceKey, SwitchTarget) {
    (ws(w), SwitchTarget::Conversation(cid(c)))
}

fn item(w: &str, c: &str, label: &str, unread: bool) -> SwitchItem {
    SwitchItem {
        workspace: ws(w),
        target: SwitchTarget::Conversation(cid(c)),
        label: label.to_string().into(),
        workspace_name: w.to_string().into(),
        unread,
        mentions: 0,
        joined: true,
        kind: SwitchKind::Channel,
        initials: Default::default(),
        avatar: None,
        presence: None,
        context: None,
        group: SwitchGroup::default(),
        meta: Default::default(),
        highlights: Vec::new(),
        keywords: Default::default(),
    }
}

fn person(w: &str, u: &str, label: &str) -> SwitchItem {
    SwitchItem {
        target: SwitchTarget::Person(uid(u)),
        kind: SwitchKind::Person,
        initials: "AL".into(),
        presence: Some(true),
        ..item(w, "unused", label, false)
    }
}

fn labels(items: &[SwitchItem], order: &[usize]) -> Vec<String> {
    order.iter().map(|i| items[*i].label.to_string()).collect()
}

#[test]
fn rank_prefers_recent_then_unread() {
    // Same fuzzy score for "ge": the recent one leads, then the unread one.
    let items = vec![
        item("w1", "C1", "gen-a", false),
        item("w1", "C2", "gen-b", true),
        item("w1", "C3", "gen-c", false),
    ];
    let recent = vec![rc("w1", "C3")];
    let order = rank(&items, "gen", &recent);
    assert_eq!(labels(&items, &order), ["gen-c", "gen-b", "gen-a"]);
    // A better fuzzy match still beats recency.
    let items = vec![
        item("w1", "C1", "general", false),
        item("w1", "C2", "big-news-gen", false),
    ];
    let order = rank(&items, "gen", &[rc("w1", "C2")]);
    assert_eq!(labels(&items, &order), ["general", "big-news-gen"]);
}

#[test]
fn empty_query_lists_recent() {
    let items = vec![
        item("w1", "C1", "alpha", false),
        item("w1", "C2", "beta", true),
        item("w2", "C9", "gamma", false),
        item("w1", "C4", "delta", false),
    ];
    // Newest first: gamma (other workspace), then delta; then unread; then the rest in order.
    let recent = vec![rc("w2", "C9"), rc("w1", "C4")];
    let order = rank(&items, "", &recent);
    assert_eq!(labels(&items, &order), ["gamma", "delta", "beta", "alpha"]);
}

#[test]
fn recent_is_per_workspace() {
    // The same conversation id in two workspaces: only the recent workspace's one is recent.
    let items = vec![item("w1", "D1", "dm", false), item("w2", "D1", "dm", false)];
    let order = rank(&items, "dm", &[rc("w2", "D1")]);
    assert_eq!(order, [1, 0]);
}

#[test]
fn active_workspace_wins_ties() {
    // Callers list the active workspace first; equal scores keep that order.
    let items = vec![
        item("w2", "C1", "ops", false),
        item("w1", "C1", "ops", false),
    ];
    assert_eq!(rank(&items, "ops", &[]), [0, 1]);
}

#[test]
fn non_matches_are_left_out() {
    let items = vec![
        item("w1", "C1", "general", false),
        item("w1", "C2", "random", false),
    ];
    assert_eq!(rank(&items, "zzz", &[]), Vec::<usize>::new());
}

type Events = Rc<RefCell<Vec<PickerEvent>>>;

fn setup(cx: &mut TestAppContext) -> (Entity<QuickSwitcher>, &mut VisualTestContext, Events) {
    let items = vec![
        item("w1", "C1", "general", false),
        item("w1", "C2", "random", true),
        item("w2", "C1", "general", false),
        item("w2", "D1", "Ana Lopez", false),
    ];
    setup_with(items, vec![], cx)
}

fn setup_with(
    items: Vec<SwitchItem>,
    recent: Vec<(WorkspaceKey, SwitchTarget)>,
    cx: &mut TestAppContext,
) -> (Entity<QuickSwitcher>, &mut VisualTestContext, Events) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let (view, vcx) =
        cx.add_window_view(|_, cx| QuickSwitcher::new(SwitchDelegate::new(items, recent), cx));
    let events: Events = Rc::new(RefCell::new(Vec::new()));
    let e = events.clone();
    vcx.update(|w, cx| {
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
        cx.subscribe(&view, move |_, ev: &PickerEvent, _| {
            e.borrow_mut().push(ev.clone())
        })
        .detach();
    });
    vcx.run_until_parked();
    (view, vcx, events)
}

fn shown(view: &Entity<QuickSwitcher>, cx: &mut VisualTestContext) -> Vec<String> {
    view.read_with(cx, |v, _| {
        v.delegate()
            .matches()
            .iter()
            .map(|i| i.label.to_string())
            .collect()
    })
}

#[gpui::test]
fn typing_filters_across_workspaces(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup(cx);
    assert_eq!(shown(&view, vcx).len(), 4);
    vcx.simulate_input("gen");
    assert_eq!(shown(&view, vcx), ["general", "general"]);
    vcx.simulate_keystrokes("backspace backspace backspace");
    assert_eq!(shown(&view, vcx).len(), 4);
}

fn switcher_query(view: &Entity<QuickSwitcher>, vcx: &mut VisualTestContext) -> String {
    view.read_with(vcx, |v, _| v.query().to_string())
}

#[gpui::test]
fn editing_keys_clear_and_delete_a_word_in_the_switcher(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup(cx);
    let (word, clear) = if cfg!(target_os = "macos") {
        ("alt-backspace", "cmd-backspace")
    } else {
        ("ctrl-backspace", "ctrl-shift-backspace")
    };
    vcx.simulate_input("two words");
    assert_eq!(switcher_query(&view, vcx), "two words");
    vcx.simulate_keystrokes(word);
    assert_eq!(switcher_query(&view, vcx), "two ");
    vcx.simulate_input("four");
    vcx.simulate_keystrokes(clear);
    assert_eq!(switcher_query(&view, vcx), "");
}

#[gpui::test]
fn backspace_in_the_switcher_removes_a_whole_visible_character(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup(cx);
    vcx.simulate_input("cafe\u{301}");
    assert_eq!(switcher_query(&view, vcx), "cafe\u{301}");
    vcx.simulate_keystrokes("backspace");
    assert_eq!(switcher_query(&view, vcx), "caf");
    vcx.simulate_keystrokes("backspace backspace backspace");
    vcx.simulate_input("a👍🏽");
    assert_eq!(switcher_query(&view, vcx), "a👍🏽");
    vcx.simulate_keystrokes("backspace");
    assert_eq!(switcher_query(&view, vcx), "a");
}

#[gpui::test]
fn enter_confirms_the_selected_item(cx: &mut TestAppContext) {
    let (view, vcx, events) = setup(cx);
    vcx.simulate_input("ana");
    vcx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), [PickerEvent::Confirmed(0)]);
    view.read_with(vcx, |v, _| {
        let c = v.delegate().chosen().expect("chosen");
        assert_eq!(c.workspace, ws("w2"));
        assert_eq!(c.target, SwitchTarget::Conversation(cid("D1")));
    });
}

#[gpui::test]
fn arrows_move_the_selection(cx: &mut TestAppContext) {
    let (view, vcx, events) = setup(cx);
    vcx.simulate_keystrokes("down down up");
    assert_eq!(view.read_with(vcx, |v, _| v.selected()), 1);
    vcx.simulate_keystrokes("up up");
    assert_eq!(view.read_with(vcx, |v, _| v.selected()), 0);
    vcx.simulate_keystrokes("enter");
    assert_eq!(*events.borrow(), [PickerEvent::Confirmed(0)]);
}

#[gpui::test]
fn escape_closes(cx: &mut TestAppContext) {
    let (_view, vcx, events) = setup(cx);
    vcx.simulate_keystrokes("escape");
    assert_eq!(*events.borrow(), [PickerEvent::Dismissed]);
}

#[gpui::test]
fn the_input_row_shows_an_escape_cap(cx: &mut TestAppContext) {
    let (_view, vcx, _events) = setup(cx);
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("picker-esc").is_some());
}

#[gpui::test]
fn enter_with_no_match_does_nothing(cx: &mut TestAppContext) {
    let (_view, vcx, events) = setup(cx);
    vcx.simulate_input("qqqq");
    vcx.simulate_keystrokes("enter");
    assert!(events.borrow().is_empty());
}

#[gpui::test]
fn a_scoped_switcher_names_what_it_lists(cx: &mut TestAppContext) {
    use components::SwitchScope;
    cx.update(|cx| {
        i18n::gpui::init(cx, &[components::catalog()], i18n::LocalePref::System);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
    });
    let texts = |scope: SwitchScope, cx: &mut TestAppContext| {
        let d = SwitchDelegate::new(vec![], vec![]).with_scope(scope);
        assert_eq!(d.scope(), scope);
        cx.update(|cx| (d.placeholder(cx), d.empty_text(cx)))
    };
    assert_eq!(texts(SwitchScope::All, cx).0, "Jump to a conversation");
    assert_eq!(
        texts(SwitchScope::Compose, cx).0,
        "Write to a channel or person"
    );
    assert_eq!(
        texts(SwitchScope::Channels, cx),
        ("Find a channel".into(), "No matching channels.".into())
    );
    assert_eq!(
        texts(SwitchScope::People, cx),
        ("Find a person".into(), "No matching people.".into())
    );
}

#[gpui::test]
fn sections_group_channels_people_and_recents(cx: &mut TestAppContext) {
    let items = vec![
        item("w1", "C1", "general", false),
        person("w1", "U1", "Ana Lopez"),
        item("w1", "C9", "opened-lately", false),
    ];
    let (view, vcx, _) = setup_with(items, vec![rc("w1", "C9")], cx);
    let groups = view.read_with(vcx, |v, _| {
        v.delegate()
            .matches()
            .iter()
            .map(|i| i.group)
            .collect::<Vec<_>>()
    });
    assert_eq!(
        groups,
        [
            SwitchGroup::Channels,
            SwitchGroup::People,
            SwitchGroup::Recent
        ]
    );
    for selector in ["switcher-group-0", "switcher-group-1", "switcher-group-2"] {
        assert!(
            vcx.debug_bounds(selector).is_some(),
            "{selector} has a caption"
        );
    }
    assert!(
        vcx.debug_bounds("switcher-avatar-1").is_some(),
        "the person row draws an avatar"
    );
}

#[gpui::test]
fn the_input_has_a_search_icon_and_a_caret(cx: &mut TestAppContext) {
    let (_view, vcx, _) = setup(cx);
    vcx.simulate_input("g");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("picker-search").is_some());
    assert!(vcx.debug_bounds("picker-caret").is_some());
}

#[gpui::test]
fn the_caret_sits_next_to_the_query_and_stays_in_the_field(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup(cx);

    let text = vcx.debug_bounds("picker-text").expect("placeholder");
    let caret = vcx.debug_bounds("picker-caret").expect("empty caret");
    let gap = text.origin.x - caret.right();
    assert!(
        gap >= px(-1.) && gap <= px(1.),
        "the empty caret touches the placeholder, gap: {gap:?}"
    );
    assert_eq!(caret.size.width, themes::metrics::LAYOUT_CARET);

    view.update(vcx, |v, cx| v.set_query("gen", cx));
    vcx.run_until_parked();
    let text = vcx.debug_bounds("picker-text").expect("query");
    let caret = vcx.debug_bounds("picker-caret").expect("query caret");
    assert_eq!(caret.size.width, themes::metrics::LAYOUT_CARET);
    let gap = caret.origin.x - text.right();
    assert!(
        gap >= px(-1.) && gap <= px(1.),
        "the caret touches the last glyph, gap: {gap:?}"
    );

    let before_space = caret.origin.x;
    view.update(vcx, |v, cx| v.set_query("gen ", cx));
    vcx.run_until_parked();
    let text = vcx.debug_bounds("picker-text").expect("trailing space");
    let caret = vcx.debug_bounds("picker-caret").expect("space caret");
    assert!(
        caret.origin.x > before_space,
        "the caret advances past the trailing space"
    );
    let gap = caret.origin.x - text.right();
    assert!(
        gap >= px(-1.) && gap <= px(1.),
        "the caret stays after the space, gap: {gap:?}"
    );

    view.update(vcx, |v, cx| v.set_query("x".repeat(160), cx));
    vcx.run_until_parked();
    let field = vcx.debug_bounds("picker-field").expect("search field");
    let caret = vcx.debug_bounds("picker-caret").expect("long-query caret");
    assert!(
        caret.origin.x >= field.origin.x && caret.right() <= field.right(),
        "a long query keeps the caret inside the field: {caret:?} vs {field:?}"
    );
}

#[gpui::test]
fn the_end_of_a_long_query_stays_in_view(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup(cx);

    let search = vcx.debug_bounds("picker-search").expect("search icon");
    view.update(vcx, |v, cx| v.set_query("gen", cx));
    vcx.run_until_parked();
    let text = vcx.debug_bounds("picker-text").expect("short query text");
    let gap = text.origin.x - search.right();
    assert!(
        gap >= themes::metrics::SPACE_4 - px(1.) && gap <= themes::metrics::SPACE_4 + px(1.),
        "the text starts 8 px after the search icon, gap: {gap:?}"
    );

    // The test window is wide, so these are longer than the whole field.
    for query in ["x".repeat(400), "日本語".repeat(200), "שלום".repeat(400)] {
        view.update(vcx, |v, cx| v.set_query(query, cx));
        vcx.run_until_parked();
        let field = vcx.debug_bounds("picker-field").expect("search field");
        let text = vcx.debug_bounds("picker-text").expect("long query text");
        let caret = vcx.debug_bounds("picker-caret").expect("long-query caret");
        let gap = caret.origin.x - text.right();
        assert!(
            gap >= px(-1.) && gap <= px(1.),
            "the caret touches the end of the text, gap: {gap:?}"
        );
        assert!(
            text.right() <= field.right(),
            "the end of the text stays inside the field: {text:?} vs {field:?}"
        );
        assert!(
            text.origin.x < field.origin.x,
            "the text overflows to the left so its end stays in view: {text:?} vs {field:?}"
        );
    }

    // Deleting back to a short query starts the text at the left edge again.
    view.update(vcx, |v, cx| v.set_query("gen", cx));
    vcx.run_until_parked();
    let field = vcx.debug_bounds("picker-field").expect("search field");
    let text = vcx
        .debug_bounds("picker-text")
        .expect("short query text again");
    let caret = vcx.debug_bounds("picker-caret").expect("short-query caret");
    let gap = text.origin.x - search.right();
    assert!(
        gap >= themes::metrics::SPACE_4 - px(1.) && gap <= themes::metrics::SPACE_4 + px(1.),
        "the text starts 8 px after the search icon again, gap: {gap:?}"
    );
    assert!(
        caret.right() <= field.right(),
        "a short query keeps the caret inside the field: {caret:?} vs {field:?}"
    );
    let gap = caret.origin.x - text.right();
    assert!(
        gap >= px(-1.) && gap <= px(1.),
        "the caret touches the short query, gap: {gap:?}"
    );
}

#[gpui::test]
fn the_matching_letters_are_highlighted(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup(cx);
    vcx.simulate_input("gen");
    view.read_with(vcx, |v, _| {
        let it = &v.delegate().matches()[0];
        let label = it.label.as_ref();
        let marked: String = it.highlights.iter().map(|r| &label[r.clone()]).collect();
        assert_eq!(marked, "gen");
    });
}

/// The marked letters of the top match for `query` over a single `label`.
fn marked_for(label: &str, query: &str, cx: &mut TestAppContext) -> String {
    let (view, vcx, _) = setup_with(vec![item("w1", "C1", label, false)], vec![], cx);
    vcx.simulate_input(query);
    view.read_with(vcx, |v, _| {
        let it = &v.delegate().matches()[0];
        let label = it.label.as_ref();
        it.highlights.iter().map(|r| &label[r.clone()]).collect()
    })
}

#[gpui::test]
fn a_letter_with_a_longer_lowercase_is_highlighted(cx: &mut TestAppContext) {
    // "İ" lowercases to "i" plus a combining dot: listed, so it is marked too.
    assert_eq!(marked_for("İstanbul", "İst", cx), "İst");
}

#[gpui::test]
fn a_trailing_space_still_highlights_the_match(cx: &mut TestAppContext) {
    // The ranking trims the query; the highlight follows it.
    assert_eq!(marked_for("general", "gen ", cx), "gen");
}

#[gpui::test]
fn meta_carries_the_unread_count_and_person_context(cx: &mut TestAppContext) {
    let mut unread = item("w1", "C1", "design-crit", true);
    unread.mentions = 3;
    let mut ana = person("w1", "U1", "Ana Lopez");
    ana.context = Some("Design lead \u{b7} 14:10".into());
    let (view, vcx, _) = setup_with(vec![unread, ana], vec![], cx);
    view.read_with(vcx, |v, _| {
        let metas: Vec<String> = v
            .delegate()
            .matches()
            .iter()
            .map(|i| i.meta.to_string())
            .collect();
        assert!(metas.iter().any(|m| m.contains("3 unread")), "{metas:?}");
        assert!(metas.iter().any(|m| m.contains("Design lead")), "{metas:?}");
    });
}

#[gpui::test]
fn found_channels_join_the_matches_once_and_are_marked(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup(cx);
    vcx.simulate_input("gen");
    let mut found = item("w1", "C7", "general-chat", false);
    found.joined = false;
    // Already listed: not twice.
    let dup = item("w1", "C1", "general", false);
    view.update(vcx, |v, cx| {
        v.update_delegate(cx, |d| d.set_found(vec![found.clone(), dup]))
    });
    assert_eq!(shown(&view, vcx), ["general", "general", "general-chat"]);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("switcher-not-joined-2").is_some());
    assert!(vcx.debug_bounds("switcher-not-joined-0").is_none());
    // A new search replaces what the last one found.
    view.update(vcx, |v, cx| {
        v.update_delegate(cx, |d| d.set_found(Vec::new()))
    });
    assert_eq!(shown(&view, vcx), ["general", "general"]);
}

/// "@" first narrows the switcher to people, and the footer says so.
#[gpui::test]
fn at_narrows_to_people(cx: &mut TestAppContext) {
    let items = vec![
        item("w1", "C1", "general", false),
        item("w1", "C2", "ana-team", false),
        person("w1", "U1", "Ana Lopez"),
    ];
    let (view, vcx, _) = setup_with(items, vec![], cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("picker-hint-extra").is_some(),
        "the @ hint"
    );
    assert!(
        vcx.debug_bounds("picker-hint-extra-1").is_some(),
        "the > hint"
    );
    vcx.simulate_input("ana");
    assert_eq!(shown(&view, vcx), ["ana-team", "Ana Lopez"]);
    vcx.simulate_keystrokes("backspace backspace backspace");
    vcx.simulate_input("@ana");
    assert_eq!(shown(&view, vcx), ["Ana Lopez"]);
}

// ---- recent threads and files ----

fn pdf(id: &str, name: &str) -> domain::FileRef {
    domain::FileRef {
        id: domain::FileId(std::sync::Arc::from(id)),
        name: std::sync::Arc::from(name),
        title: None,
        mime: std::sync::Arc::from("application/pdf"),
        size: 10,
        kind: domain::FileKind::Pdf,
        thumbs: std::sync::Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: domain::ProviderExt::none(),
    }
}

fn en(cx: &mut TestAppContext) -> std::sync::Arc<i18n::Localizer> {
    cx.update(|cx| {
        i18n::gpui::init(cx, &[components::catalog()], i18n::LocalePref::System);
        i18n::gpui::set_pref(cx, i18n::LocalePref::Code("en".parse().unwrap()));
        i18n::gpui::localizer(cx)
    })
}

#[gpui::test]
fn thread_and_file_rows_name_their_place_and_kind(cx: &mut TestAppContext) {
    use components::quick_switcher::{file_item, thread_item};
    let l = en(cx);
    let root = domain::test_support::mid("C1", "1.000000");
    let t = thread_item(
        ws("w1"),
        "Example".into(),
        root.clone(),
        "#design",
        Some("accent presets for the new theme editor and more words"),
        &l,
    );
    assert_eq!(t.target, SwitchTarget::Thread(root.clone()));
    assert_eq!(t.kind, SwitchKind::Thread);
    // The first words of the root only.
    assert_eq!(
        t.label.as_ref(),
        "Thread in #design: accent presets for the new theme\u{2026}"
    );
    let bare = thread_item(ws("w1"), "".into(), root, "#design", None, &l);
    assert_eq!(bare.label.as_ref(), "Thread in #design");
    let f = file_item(ws("w1"), "Example".into(), &pdf("F1", "tokens.pdf"), &l);
    assert_eq!(f.target, SwitchTarget::File(domain::FileId("F1".into())));
    assert_eq!(f.kind, SwitchKind::File);
    assert_eq!(f.label.as_ref(), "tokens.pdf");
    assert_eq!(f.context.as_deref(), Some("PDF"));
}

#[gpui::test]
fn recent_threads_and_files_mix_with_conversations_by_recency(cx: &mut TestAppContext) {
    use components::quick_switcher::{file_item, thread_item};
    let l = en(cx);
    let root = domain::test_support::mid("C1", "1.000000");
    let file = pdf("F1", "tokens.pdf");
    let items = vec![
        item("w1", "C1", "general", false),
        item("w1", "C2", "design", false),
        thread_item(
            ws("w1"),
            "".into(),
            root.clone(),
            "#general",
            Some("plan"),
            &l,
        ),
        file_item(ws("w2"), "".into(), &file, &l),
    ];
    // Newest first: the file, then #design, then the thread.
    let recent = vec![
        (ws("w2"), SwitchTarget::File(file.id.clone())),
        rc("w1", "C2"),
        (ws("w1"), SwitchTarget::Thread(root)),
    ];
    let (view, vcx, _) = setup_with(items, recent, cx);
    let rows = |view: &Entity<QuickSwitcher>, vcx: &mut VisualTestContext| {
        view.read_with(vcx, |v, _| {
            v.delegate()
                .matches()
                .iter()
                .map(|i| (i.label.to_string(), i.group))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(
        rows(&view, vcx),
        [
            ("general".to_string(), SwitchGroup::Channels),
            ("tokens.pdf".to_string(), SwitchGroup::Recent),
            ("design".to_string(), SwitchGroup::Recent),
            ("Thread in #general: plan".to_string(), SwitchGroup::Recent),
        ]
    );
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("switcher-thread-3").is_some(),
        "thread icon"
    );
    assert!(vcx.debug_bounds("switcher-file-1").is_some(), "file icon");
    // A query matches them by their label too, still under Recent.
    vcx.simulate_input("tokens");
    assert_eq!(
        rows(&view, vcx),
        [("tokens.pdf".to_string(), SwitchGroup::Recent)]
    );
    vcx.simulate_keystrokes("enter");
    view.read_with(vcx, |v, _| {
        let c = v.delegate().chosen().expect("chosen");
        assert_eq!(c.workspace, ws("w2"));
        assert_eq!(c.target, SwitchTarget::File(file.id.clone()));
    });
}

#[gpui::test]
fn at_leaves_threads_and_files_out(cx: &mut TestAppContext) {
    use components::quick_switcher::thread_item;
    let l = en(cx);
    let root = domain::test_support::mid("C1", "1.000000");
    let items = vec![
        person("w1", "U1", "Ana Lopez"),
        thread_item(ws("w1"), "".into(), root, "Ana Lopez", Some("hi"), &l),
    ];
    let (view, vcx, _) = setup_with(items, vec![], cx);
    vcx.simulate_input("@ana");
    assert_eq!(shown(&view, vcx), ["Ana Lopez"]);
}

#[gpui::test]
fn a_very_long_label_ends_inside_its_row(cx: &mut TestAppContext) {
    let long = "A person with a name that keeps going ".repeat(12);
    let (_view, vcx, _) = setup_with(vec![item("w1", "C1", &long, false)], vec![], cx);
    let row = vcx
        .debug_bounds("switcher-row-0")
        .expect("the row is drawn");
    let label = vcx
        .debug_bounds("switcher-label-0")
        .expect("the label is drawn");
    assert!(
        label.right() <= row.right(),
        "the label ends at {:?}, past its row at {:?}",
        label.right(),
        row.right()
    );
    // One line: wrapped text would grow taller than the row.
    assert!(
        label.size.height <= row.size.height,
        "the label wraps to {:?} in a row {:?} tall",
        label.size.height,
        row.size.height
    );
}

/// A label with query matches is one text run with styled ranges (not one
/// element per run), so a long label can end in an ellipsis.
#[gpui::test]
fn highlighted_matches_are_styled_ranges_of_one_text(cx: &mut TestAppContext) {
    use themes::ActiveTheme as _;
    cx.update(|cx| {
        themes::init_default(cx);
        let tokens = themes::parla_tokens(cx.theme());
        let styled = components::label_highlights(&[0..2, 5..7], &tokens);
        let ranges: Vec<_> = styled.iter().map(|(r, _)| r.clone()).collect();
        assert_eq!(ranges, vec![0..2, 5..7]);
        for (_, style) in &styled {
            assert_eq!(style.font_weight, Some(themes::metrics::font_weight_bold()));
            assert_eq!(style.color, Some(tokens.signal_text));
            assert_eq!(style.background_color, Some(tokens.signal_soft));
        }
    });
}

#[gpui::test]
fn the_new_group_action_leads(cx: &mut TestAppContext) {
    let items = vec![
        item("w1", "C1", "general", true),
        person("w1", "u2", "Ada"),
        components::quick_switcher::new_group_item(ws("w1"), "Message several people…".into()),
    ];
    let (picker, cx, _) = setup_with(items, vec![], cx);
    cx.update(|_, cx| {
        let d = picker.read(cx).delegate();
        assert_eq!(d.matches()[0].target, SwitchTarget::NewGroup);
        assert_eq!(d.matches()[0].group, SwitchGroup::Actions);
    });
}

#[gpui::test]
fn an_empty_query_selects_the_first_row_after_the_new_group_action(cx: &mut TestAppContext) {
    let items = vec![
        item("w1", "C1", "general", true),
        person("w1", "u2", "Ada"),
        components::quick_switcher::new_group_item(ws("w1"), "Message several people…".into()),
    ];
    let (picker, cx, _) = setup_with(items, vec![], cx);
    cx.update(|_, cx| {
        let p = picker.read(cx);
        assert_eq!(p.delegate().matches()[0].target, SwitchTarget::NewGroup);
        assert_eq!(p.selected(), 1);
    });
    // A typed query selects the top match as before.
    picker.update(cx, |p, cx| p.set_query("ada", cx));
    cx.update(|_, cx| assert_eq!(picker.read(cx).selected(), 0));
    // Emptying it selects past the action again.
    picker.update(cx, |p, cx| p.set_query("", cx));
    cx.update(|_, cx| assert_eq!(picker.read(cx).selected(), 1));
}

#[test]
fn every_sidebar_view_is_in_all() {
    use components::SidebarView as V;
    // A new variant does not compile here until it is placed in `ALL`.
    fn at(v: V) -> usize {
        match v {
            V::Scheduled => 0,
            V::Reminders => 1,
            V::Threads => 2,
            V::Later => 3,
            V::Drafts => 4,
            V::People => 5,
            V::Files => 6,
        }
    }
    assert_eq!(V::ALL.map(at), [0, 1, 2, 3, 4, 5, 6]);
}

/// The list rises 4 px as it opens and the highlight slides between rows
/// (PAR-188).
#[gpui::test]
fn the_switcher_rises_and_its_highlight_slides(cx: &mut TestAppContext) {
    let (_v, vcx, _e) = setup(cx);

    vcx.run_until_parked();
    let first = crate::common::top_of(vcx, "switcher-row-0");
    crate::common::assert_does_not_grow(vcx, "switcher-row-0");
    assert_eq!(
        first - crate::common::top_of(vcx, "switcher-row-0"),
        themes::metrics::SPACE_2
    );
    assert!(vcx.debug_bounds("picker-highlight").is_none());
    crate::common::assert_no_frames(vcx);
    let from = crate::common::top_of(vcx, "switcher-row-0");
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    let to = crate::common::top_of(vcx, "switcher-row-1");
    crate::common::advance(vcx, themes::metrics::DURATION_FAST / 2);
    let at = crate::common::top_of(vcx, "picker-highlight");
    assert!(at > from && at < to, "{from:?} {at:?} {to:?}");
    crate::common::settle(vcx);
    assert!(vcx.debug_bounds("picker-highlight").is_none());
    crate::common::assert_no_frames(vcx);
}

fn the_switcher_is_at_once(cx: &mut TestAppContext) {
    let (_v, vcx, _e) = setup(cx);

    vcx.run_until_parked();
    let first = crate::common::top_of(vcx, "switcher-row-0");
    vcx.simulate_keystrokes("down");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("picker-highlight").is_none());
    crate::common::assert_no_frames(vcx);
    assert_eq!(crate::common::top_of(vcx, "switcher-row-0"), first);
}

#[gpui::test]
fn the_switcher_is_at_once_under_reduce_motion(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    the_switcher_is_at_once(cx);
}

#[gpui::test]
fn the_switcher_is_at_once_when_frozen(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    the_switcher_is_at_once(cx);
}

#[gpui::test]
fn the_bold_part_is_right_when_folding_changes_the_letters(cx: &mut TestAppContext) {
    let (view, vcx, _) = setup_with(
        ["\u{141}ukasz Nowak", "Stra\u{df}e", "Jose\u{301}"]
            .iter()
            .enumerate()
            .map(|(i, label)| SwitchItem {
                kind: SwitchKind::Direct,
                ..item("w1", &format!("D{i}"), label, false)
            })
            .collect(),
        vec![],
        cx,
    );
    for (query, label, end) in [
        ("lukasz", "\u{141}ukasz Nowak", 7),
        ("strasse", "Stra\u{df}e", 7),
        ("jose", "Jose\u{301}", 6),
    ] {
        view.update(vcx, |v, cx| v.set_query(query, cx));
        vcx.run_until_parked();
        view.read_with(vcx, |v, _| {
            let top = &v.delegate().matches()[0];
            assert_eq!(top.label.as_ref(), label);
            assert_eq!(top.highlights, vec![0..end], "{query}");
        });
    }
}

/// A keystroke tries each person once, plus the few rows it draws.
#[gpui::test]
fn typing_with_thousands_of_people_is_one_pass_per_keystroke(cx: &mut TestAppContext) {
    const PEOPLE: u64 = 3_000;
    let items = (0..PEOPLE)
        .map(|i| SwitchItem {
            kind: SwitchKind::Person,
            keywords: format!("Person {i}\nPerson {i} Example\npex{i}\nu{i}\n").into(),
            ..item("w1", &format!("D{i}"), &format!("Person {i}"), false)
        })
        .collect();
    let (view, vcx, _) = setup_with(items, vec![], cx);
    for typed in ["p", "e", "x", "1"] {
        let before = domain::people_tried();
        vcx.simulate_input(typed);
        vcx.run_until_parked();
        let tried = domain::people_tried() - before;
        assert!(
            (PEOPLE..PEOPLE + PEOPLE / 10).contains(&tried),
            "{tried} tries for one keystroke over {PEOPLE} people"
        );
    }
    assert!(!shown(&view, vcx).is_empty());
}

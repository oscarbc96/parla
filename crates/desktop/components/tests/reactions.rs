use crate::common::{self, picker_nodes, settle};

use std::sync::Arc;

use components::{
    AddReaction, EmojiPicked, EmojiPicker, PickerDismissed, PickerTab, Timeline, TimelineSource,
    pill_label, tooltip_text,
};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Capabilities, ConversationId, CustomEmoji, EmojiRef, HistoryPage, ImageRef, Input, Member,
    Message, MessageId, MessageWindow, Reaction, UserId, WorkspaceState, reduce,
};
use gpui::{App, AppContext as _, Entity, TestAppContext, VisualContext as _, px};
use settings::{Clock, WorkspaceKey};

fn thumbs() -> EmojiRef {
    EmojiRef {
        shortcode: "thumbsup".into(),
        unicode: Some("\u{1F44D}".into()),
        skin_tone: None,
    }
}

struct Src {
    state: WorkspaceState,
    caps: Capabilities,
    custom: Vec<CustomEmoji>,
    reacts: Vec<(MessageId, EmojiRef, bool)>,
    /// Lookups of user `u1`, who reacts but wrote nothing.
    reactor_lookups: std::cell::Cell<usize>,
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        if u == &uid("u1") {
            self.reactor_lookups.set(self.reactor_lookups.get() + 1);
        }
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        None
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, _: &mut App) {
        self.reacts.push((id, emoji, add));
    }
    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        self.custom.clone()
    }
}

fn setup(
    cx: &mut TestAppContext,
    caps: Capabilities,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    state.members.insert(uid("u1"), member("u1", "Alice"));
    let mut m = msg("C1", "1000.000001", "hi");
    m.reactions = Arc::from(vec![Reaction {
        emoji: thumbs(),
        count: 2,
        users: Arc::from(vec![uid("u1"), uid("u2")]),
        me: true,
    }]);
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![m],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| Src {
        state,
        caps,
        custom: vec![CustomEmoji {
            shortcode: "partyparrot".into(),
            image: ImageRef::Web("https://example.invalid/p.png".into()),
        }],
        reacts: vec![],
        reactor_lookups: Default::default(),
    });
    let s2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(s2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

fn id() -> MessageId {
    domain::test_support::mid("C1", "1000.000001")
}

#[gpui::test]
fn pills_show_counts_and_me(cx: &mut TestAppContext) {
    let (_s, view, vcx) = setup(cx, Capabilities::default());
    let pills = view.read_with(vcx, |v, cx| v.reaction_pills(&id(), cx));
    assert_eq!(pills.len(), 1);
    assert_eq!(pills[0].label, "\u{1F44D} 2");
    assert!(pills[0].me);
    assert_eq!(
        pill_label(&Reaction {
            emoji: EmojiRef {
                shortcode: "partyparrot".into(),
                unicode: None,
                skin_tone: None
            },
            count: 3,
            users: Arc::from(vec![]),
            me: false,
        }),
        ":partyparrot: 3"
    );
}

#[gpui::test]
fn drawing_a_reaction_row_does_not_resolve_reactor_names(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, Capabilities::default());
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("reaction-thumbsup").is_some(),
        "the reaction row is drawn"
    );
    let lookups = src.read_with(vcx, |s, _| s.reactor_lookups.get());
    assert_eq!(lookups, 0, "a draw must not look up the reacting users");
    let text = view.read_with(vcx, |v, cx| v.reaction_tooltip(&id(), "thumbsup", cx));
    assert_eq!(text, "Alice, Bob");
    assert_eq!(src.read_with(vcx, |s, _| s.reactor_lookups.get()), 1);
}

#[gpui::test]
fn click_toggles_reaction(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, Capabilities::default());
    view.update(vcx, |v, cx| v.toggle_reaction(id(), thumbs(), cx));
    assert_eq!(
        src.read_with(vcx, |s, _| s.reacts.clone()),
        vec![(id(), thumbs(), false)]
    );
}

#[gpui::test]
fn picker_fuzzy_finds_shortcodes(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, Capabilities::default());
    let p = vcx.new(|cx| EmojiPicker::new(vec![], false, cx));
    p.update(vcx, |p, cx| p.set_query("thup".into(), cx));
    let first = p.read_with(vcx, |p, _| p.results().into_iter().next());
    assert_eq!(
        first.map(|e| e.shortcode.to_string()),
        Some("thumbsup".into())
    );
}

#[gpui::test]
fn picker_recent_row_reads_the_workspace_list(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, Capabilities::default());
    let e = |c: &str, g: &str| domain::EmojiRef {
        shortcode: c.into(),
        unicode: Some(g.into()),
        skin_tone: None,
    };
    let p = vcx.new(|cx| EmojiPicker::new(vec![], false, cx));
    assert!(p.read_with(vcx, |p, _| p.recent()).is_empty());
    p.update(vcx, |p, cx| {
        p.set_recent(vec![e("taco", "\u{1f32e}"), e("tada", "\u{1f389}")], cx)
    });
    let got = p.read_with(vcx, |p, _| p.recent());
    assert_eq!(
        got.iter().map(|e| &*e.shortcode).collect::<Vec<_>>(),
        ["taco", "tada"]
    );
    // Picking moves it to the front.
    p.update(vcx, |p, cx| {
        p.set_query("tada".into(), cx);
        p.confirm(cx)
    });
    let got = p.read_with(vcx, |p, _| p.recent());
    assert_eq!(
        got.iter().map(|e| &*e.shortcode).collect::<Vec<_>>(),
        ["tada", "taco"]
    );
}

#[gpui::test]
fn the_picker_has_caps_section_headers(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let e = |c: &str, g: &str| EmojiRef {
        shortcode: c.into(),
        unicode: Some(g.into()),
        skin_tone: None,
    };
    let (p, vcx) = cx.add_window_view(|_, cx| {
        let mut p = EmojiPicker::new(vec![], false, cx);
        p.set_recent(vec![e("taco", "\u{1f32e}")], cx);
        p
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("picker-results").is_some());
    assert!(vcx.debug_bounds("picker-frequent").is_some());
    drop(p);
}

#[gpui::test]
fn picker_recent_row_emoji_can_be_clicked(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let e = |c: &str, g: &str| EmojiRef {
        shortcode: c.into(),
        unicode: Some(g.into()),
        skin_tone: None,
    };
    let (p, vcx) = cx.add_window_view(|_, cx| {
        let mut p = EmojiPicker::new(vec![], false, cx);
        p.set_recent(vec![e("taco", "\u{1f32e}"), e("tada", "\u{1f389}")], cx);
        p
    });
    let picked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let got = picked.clone();
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&p, move |_, ev: &EmojiPicked, _| {
            got.lock().unwrap().push(ev.0.shortcode.to_string())
        })
    });
    std::mem::forget(sub);
    let b = vcx
        .debug_bounds("picker-recent-1")
        .expect("recent cell drawn");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(*picked.lock().unwrap(), ["tada"]);
}

#[gpui::test]
fn picker_emits_the_first_shortcode_of_a_standard_emoji(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    // A Recent entry kept under an alias (`thumbsup`) reacts as `+1`, the name a
    // reaction chip for the same emoji carries, so the chip toggles off.
    let alias = EmojiRef {
        shortcode: "thumbsup".into(),
        unicode: Some("\u{1f44d}".into()),
        skin_tone: None,
    };
    let (p, vcx) = cx.add_window_view(|_, cx| {
        let mut p = EmojiPicker::new(vec![], false, cx);
        p.set_recent(vec![alias], cx);
        p
    });
    let picked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let got = picked.clone();
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&p, move |_, ev: &EmojiPicked, _| {
            got.lock().unwrap().push(ev.0.shortcode.to_string())
        })
    });
    std::mem::forget(sub);
    let b = vcx
        .debug_bounds("picker-recent-0")
        .expect("recent cell drawn");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(*picked.lock().unwrap(), ["+1"]);
}

#[gpui::test]
fn recent_row_shows_one_emoji_once_whatever_its_names(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, Capabilities::default());
    let e = |c: &str| domain::EmojiRef {
        shortcode: c.into(),
        unicode: Some("\u{1f44d}".into()),
        skin_tone: None,
    };
    let p = vcx.new(|cx| EmojiPicker::new(vec![], false, cx));
    p.update(vcx, |p, cx| p.set_recent(vec![e("thumbsup"), e("+1")], cx));
    let got = p.read_with(vcx, |p, _| p.recent());
    assert_eq!(
        got.iter().map(|e| &*e.shortcode).collect::<Vec<_>>(),
        ["+1"]
    );
}

#[gpui::test]
fn picker_keyboard_reaches_the_recent_row(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let e = |c: &str, g: &str| EmojiRef {
        shortcode: c.into(),
        unicode: Some(g.into()),
        skin_tone: None,
    };
    let (p, vcx) = cx.add_window_view(|_, cx| {
        let mut p = EmojiPicker::new(vec![], false, cx);
        p.set_recent(vec![e("taco", "\u{1f32e}"), e("tada", "\u{1f389}")], cx);
        p
    });
    vcx.update(|w, cx| {
        let f = gpui::Focusable::focus_handle(p.read(cx), cx);
        w.focus(&f, cx);
    });
    let picked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let got = picked.clone();
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&p, move |_, ev: &EmojiPicked, _| {
            got.lock().unwrap().push(ev.0.shortcode.to_string())
        })
    });
    std::mem::forget(sub);
    assert_eq!(p.read_with(vcx, |p, _| p.recent_selected()), None);
    // Up from the grid's first row enters Recent; right walks it.
    vcx.simulate_keystrokes("up");
    assert_eq!(p.read_with(vcx, |p, _| p.recent_selected()), Some(0));
    vcx.simulate_keystrokes("right");
    assert_eq!(p.read_with(vcx, |p, _| p.recent_selected()), Some(1));
    vcx.simulate_keystrokes("enter");
    assert_eq!(*picked.lock().unwrap(), ["tada"]);
    // Down returns to the grid.
    vcx.simulate_keystrokes("down");
    assert_eq!(p.read_with(vcx, |p, _| p.recent_selected()), None);
}

#[gpui::test]
fn custom_tab_needs_capability(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, Capabilities::default());
    let custom = vec![CustomEmoji {
        shortcode: "partyparrot".into(),
        image: ImageRef::Web("https://example.invalid/p.png".into()),
    }];
    let off = vcx.new(|cx| EmojiPicker::new(custom.clone(), false, cx));
    assert_eq!(
        off.read_with(vcx, |p, _| p.tabs()),
        vec![PickerTab::Standard]
    );
    let on = vcx.new(|cx| EmojiPicker::new(custom, true, cx));
    assert_eq!(
        on.read_with(vcx, |p, _| p.tabs()),
        vec![PickerTab::Standard, PickerTab::Custom]
    );
    on.update(vcx, |p, cx| p.select_tab(PickerTab::Custom, cx));
    let r = on.read_with(vcx, |p, _| p.results());
    assert_eq!(r.len(), 1);
    assert_eq!(&*r[0].shortcode, "partyparrot");
    assert!(r[0].unicode.is_none());
}

#[gpui::test]
fn custom_tab_is_sorted_by_shortcode(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, Capabilities::default());
    let custom = |codes: &[&str]| -> Vec<CustomEmoji> {
        codes
            .iter()
            .map(|c| CustomEmoji {
                shortcode: (*c).into(),
                image: ImageRef::Web(format!("https://example.invalid/{c}.png").into()),
            })
            .collect()
    };
    let p = vcx.new(|cx| EmojiPicker::new(custom(&["zeta", "alpha", "mike"]), true, cx));
    p.update(vcx, |p, cx| p.select_tab(PickerTab::Custom, cx));
    let got = p.read_with(vcx, |p, _| p.results());
    assert_eq!(
        got.iter().map(|e| &*e.shortcode).collect::<Vec<_>>(),
        ["alpha", "mike", "zeta"]
    );
}

#[gpui::test]
fn emoji_tab_search_finds_custom_emoji_when_enabled(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, Capabilities::default());
    let custom = vec![CustomEmoji {
        shortcode: "partyparrot".into(),
        image: ImageRef::Web("https://example.invalid/p.png".into()),
    }];
    let on = vcx.new(|cx| EmojiPicker::new(custom.clone(), true, cx));
    on.update(vcx, |p, cx| p.set_query("party".into(), cx));
    let got = on.read_with(vcx, |p, _| p.results());
    assert!(
        got.iter()
            .any(|e| e.unicode.is_none() && &*e.shortcode == "partyparrot"),
        "the Emoji tab merges custom emoji: {got:?}"
    );
    let off = vcx.new(|cx| EmojiPicker::new(custom, false, cx));
    off.update(vcx, |p, cx| p.set_query("party".into(), cx));
    let got = off.read_with(vcx, |p, _| p.results());
    assert!(
        got.iter().all(|e| &*e.shortcode != "partyparrot"),
        "without the capability custom emoji stay out: {got:?}"
    );
}

#[gpui::test]
fn custom_tab_lists_more_than_the_standard_cap(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = setup(cx, Capabilities::default());
    let custom: Vec<CustomEmoji> = (0..500)
        .map(|i| CustomEmoji {
            shortcode: format!("custom{i:03}").into(),
            image: ImageRef::Web(format!("https://example.invalid/{i}.png").into()),
        })
        .collect();
    let p = vcx.new(|cx| EmojiPicker::new(custom, true, cx));
    p.update(vcx, |p, cx| p.select_tab(PickerTab::Custom, cx));
    let got = p.read_with(vcx, |p, _| p.results());
    assert_eq!(got.len(), 500);
    assert_eq!(&*got[0].shortcode, "custom000");
    assert_eq!(&*got[499].shortcode, "custom499");
}

#[gpui::test]
fn keyboard_selection_advances_by_a_row_in_a_long_custom_tab(cx: &mut TestAppContext) {
    let (_s, _v, _vcx) = setup(cx, Capabilities::default());
    let custom: Vec<CustomEmoji> = (0..500)
        .map(|i| CustomEmoji {
            shortcode: format!("custom{i:03}").into(),
            image: ImageRef::Web(format!("https://example.invalid/{i}.png").into()),
        })
        .collect();
    let (p, vcx) = cx.add_window_view(|_, cx| {
        let mut p = EmojiPicker::new(custom, true, cx);
        p.select_tab(PickerTab::Custom, cx);
        p
    });
    vcx.update(|w, cx| {
        let f = gpui::Focusable::focus_handle(p.read(cx), cx);
        w.focus(&f, cx);
    });
    let picked: Arc<std::sync::Mutex<Vec<String>>> = Arc::default();
    let got = picked.clone();
    let sub = vcx.update(|_, cx| {
        cx.subscribe(&p, move |_, ev: &EmojiPicked, _| {
            got.lock().unwrap().push(ev.0.shortcode.to_string())
        })
    });
    std::mem::forget(sub);
    // Down moves a whole row; ten rows land on `custom080`.
    for _ in 0..10 {
        vcx.simulate_keystrokes("down");
    }
    vcx.simulate_keystrokes("enter");
    assert_eq!(*picked.lock().unwrap(), ["custom080"]);
}

#[gpui::test]
fn add_reaction_action_opens_picker_and_reacts(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx, Capabilities::default());
    view.update(vcx, |v, cx| v.select(Some(id()), cx));
    vcx.run_until_parked();
    vcx.focus(&view);
    vcx.dispatch_action(AddReaction);
    let picker = view
        .read_with(vcx, |v, _| v.picker().cloned())
        .expect("picker opened");
    picker.update(vcx, |p, cx| p.set_query("thup".into(), cx));
    let got = std::rc::Rc::new(std::cell::RefCell::new(vec![]));
    let g2 = got.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&picker, move |_, ev: &EmojiPicked, _| {
            g2.borrow_mut().push(ev.0.clone())
        })
        .detach()
    });
    picker.update(vcx, |p, cx| p.confirm(cx));
    vcx.run_until_parked();
    assert_eq!(got.borrow().len(), 1);
    let reacts = src.read_with(vcx, |s, _| s.reacts.clone());
    assert_eq!(reacts.len(), 1);
    assert_eq!(reacts[0].0, id());
    assert_eq!(&*reacts[0].1.shortcode, "+1");
    assert!(reacts[0].2);
    assert!(
        view.read_with(vcx, |v, _| v.picker().is_none()),
        "closed after pick"
    );
}

#[gpui::test]
fn tooltip_caps_names(cx: &mut TestAppContext) {
    let _ = cx;
    let names: Vec<String> = (0..15).map(|i| format!("user{i}")).collect();
    let t = tooltip_text(&names, &common::en());
    assert!(t.contains("user9"));
    assert!(!t.contains("user10"));
    assert!(t.ends_with("and 5 others"), "{t}");
    assert_eq!(tooltip_text(&names[..2], &common::en()), "user0, user1");
    let _: Message = msg("C1", "1.000000", "x");
}

#[gpui::test]
fn switching_conversation_closes_the_picker(cx: &mut TestAppContext) {
    let (_s, view, vcx) = setup(cx, Capabilities::default());
    vcx.update(|w, cx| view.update(cx, |t, cx| t.open_picker(id(), w, cx)));
    view.read_with(vcx, |t, _| assert!(t.picker().is_some()));
    view.update(vcx, |t, cx| {
        t.set_conversation(domain::test_support::cid("C2"), cx)
    });
    view.read_with(vcx, |t, _| assert!(t.picker().is_none()));
}

fn picker_window(
    cx: &mut TestAppContext,
    custom_enabled: bool,
) -> (Entity<EmojiPicker>, &mut gpui::VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let custom = vec![CustomEmoji {
        shortcode: "partyparrot".into(),
        image: ImageRef::Web("https://example.invalid/p.png".into()),
    }];
    cx.add_window_view(move |_, cx| EmojiPicker::new(custom.clone(), custom_enabled, cx))
}

#[gpui::test]
fn picker_category_tabs_list_one_category(cx: &mut TestAppContext) {
    use components::PickerCategory;
    let (p, vcx) = picker_window(cx, true);
    assert_eq!(
        p.read_with(vcx, |p, _| p.category()),
        PickerCategory::Recent
    );
    // Flags is the sixth icon tab; a click lists only flags.
    let b = vcx.debug_bounds("picker-category-5").expect("flags tab");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(p.read_with(vcx, |p, _| p.category()), PickerCategory::Flags);
    let all_flags = p.read_with(vcx, |p, _| {
        p.results().iter().all(|e| {
            e.unicode
                .as_deref()
                .and_then(emojis::get)
                .is_some_and(|e| e.group() == emojis::Group::Flags)
        })
    });
    assert!(all_flags, "only flags are listed");
    // Typing searches every category again.
    p.update(vcx, |p, cx| p.set_query("thumbsup".into(), cx));
    let first = p.read_with(vcx, |p, _| p.results().into_iter().next());
    assert_eq!(
        first.map(|e| e.shortcode.to_string()),
        Some("thumbsup".into())
    );
    // The Custom tab is the image icon at the end.
    let b = vcx.debug_bounds("picker-tab-custom").expect("custom tab");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    p.update(vcx, |p, cx| p.set_query(String::new(), cx));
    let got = p.read_with(vcx, |p, _| p.results());
    assert_eq!(
        got.iter().map(|e| &*e.shortcode).collect::<Vec<_>>(),
        ["partyparrot"]
    );
}

#[gpui::test]
fn picker_caret_sits_next_to_the_query_and_stays_in_the_field(cx: &mut TestAppContext) {
    let (p, vcx) = picker_window(cx, false);
    vcx.run_until_parked();

    let text = vcx.debug_bounds("picker-text").expect("placeholder");
    let caret = vcx.debug_bounds("picker-caret").expect("empty caret");
    let gap = text.origin.x - caret.right();
    assert!(
        gap >= px(-1.) && gap <= px(1.),
        "the empty caret touches the placeholder, gap: {gap:?}"
    );

    p.update(vcx, |p, cx| p.set_query("thumbs".into(), cx));
    vcx.run_until_parked();
    let text = vcx.debug_bounds("picker-text").expect("query");
    let caret = vcx.debug_bounds("picker-caret").expect("query caret");
    let gap = caret.origin.x - text.right();
    assert!(
        gap >= px(-1.) && gap <= px(1.),
        "the caret touches the last glyph, gap: {gap:?}"
    );

    let before_space = caret.origin.x;
    p.update(vcx, |p, cx| p.set_query("thumbs ".into(), cx));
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

    p.update(vcx, |p, cx| p.set_query("x".repeat(160), cx));
    vcx.run_until_parked();
    let search = vcx.debug_bounds("picker-search").expect("search field");
    let caret = vcx.debug_bounds("picker-caret").expect("long-query caret");
    assert!(
        caret.origin.x >= search.origin.x && caret.right() <= search.right(),
        "a long query keeps the caret inside the field: {caret:?} vs {search:?}"
    );
}

#[gpui::test]
fn picker_long_query_keeps_its_end_and_the_caret_in_view(cx: &mut TestAppContext) {
    let (p, vcx) = picker_window(cx, false);
    vcx.run_until_parked();

    let search = vcx.debug_bounds("picker-search").expect("search field");
    // The field's 2 px border and left padding, the search icon, then the 8 px gap.
    let after_icon = search.origin.x
        + px(2.)
        + themes::metrics::SPACE_4
        + themes::metrics::ICON_SIZE_BASE
        + themes::metrics::SPACE_4;

    p.update(vcx, |p, cx| p.set_query("thumbs".into(), cx));
    vcx.run_until_parked();
    let text = vcx.debug_bounds("picker-text").expect("short query text");
    assert!(
        text.origin.x >= after_icon - px(1.) && text.origin.x <= after_icon + px(1.),
        "a short query starts 8 px after the search icon: text {text:?}, icon {search:?}"
    );

    for query in ["x".repeat(160), "日本語".repeat(30), "שלום".repeat(40)] {
        p.update(vcx, |p, cx| p.set_query(query, cx));
        vcx.run_until_parked();
        let text = vcx.debug_bounds("picker-text").expect("long query text");
        let caret = vcx.debug_bounds("picker-caret").expect("long-query caret");
        assert!(
            caret.origin.x >= search.origin.x && caret.right() <= search.right(),
            "a long query keeps the caret inside the field: {caret:?} vs {search:?}"
        );
        let gap = caret.origin.x - text.right();
        assert!(
            gap >= px(-1.) && gap <= px(1.),
            "the caret touches the end of the text, gap: {gap:?}"
        );
        assert!(
            text.right() <= search.right(),
            "the end of the text stays inside the field: {text:?} vs {search:?}"
        );
        assert!(
            text.origin.x < search.origin.x,
            "the text overflows to the left so its end stays in view: {text:?} vs {search:?}"
        );
    }

    // Deleting back to a short query starts the text at the left edge again.
    p.update(vcx, |p, cx| p.set_query("thumbs".into(), cx));
    vcx.run_until_parked();
    let text = vcx
        .debug_bounds("picker-text")
        .expect("short query text again");
    let caret = vcx.debug_bounds("picker-caret").expect("short-query caret");
    assert!(
        text.origin.x >= after_icon - px(1.) && text.origin.x <= after_icon + px(1.),
        "the text starts 8 px after the search icon again: text {text:?}, icon {search:?}"
    );
    let gap = caret.origin.x - text.right();
    assert!(
        gap >= px(-1.) && gap <= px(1.),
        "the caret touches the short query, gap: {gap:?}"
    );
}

#[gpui::test]
fn picker_matches_the_board_and_previews_the_selection(cx: &mut TestAppContext) {
    let (p, vcx) = picker_window(cx, false);
    vcx.run_until_parked();
    let picker = vcx.debug_bounds("picker").expect("picker drawn");
    assert_eq!(picker.size.width, themes::metrics::LAYOUT_EMOJI_PICKER);
    let cell = vcx.debug_bounds("picker-cell-0").expect("cell drawn");
    assert_eq!(cell.size.height, themes::metrics::LAYOUT_EMOJI_CELL);
    assert!(vcx.debug_bounds("picker-caret").is_some());
    assert!(vcx.debug_bounds("picker-preview").is_some());
    let shown = p.read_with(vcx, |p, _| p.highlighted().cloned());
    assert_eq!(
        shown.map(|e| e.shortcode.to_string()),
        p.read_with(vcx, |p, _| p
            .results()
            .first()
            .map(|e| e.shortcode.to_string()))
    );
    // The single swatch steps through the tones and back to the default.
    let b = vcx.debug_bounds("picker-tone").expect("swatch drawn");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(p.read_with(vcx, |p, _| p.skin_tone()), Some(1));
    p.update(vcx, |p, cx| p.set_skin_tone(Some(5), cx));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(p.read_with(vcx, |p, _| p.skin_tone()), None);
}

#[gpui::test]
fn a_closing_reaction_picker_exposes_no_tabs_or_buttons(cx: &mut TestAppContext) {
    let (_s, view, vcx) = setup(cx, Capabilities::default());
    vcx.run_until_parked();
    let before = picker_nodes(vcx);
    vcx.update(|w, cx| view.update(cx, |t, cx| t.open_picker(id(), w, cx)));
    vcx.run_until_parked();
    settle(vcx);
    assert!(picker_nodes(vcx)[0] > before[0], "open");
    let picker = view
        .read_with(vcx, |v, _| v.picker().cloned())
        .expect("picker opened");
    picker.update(vcx, |_, cx| cx.emit(PickerDismissed));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("picker").is_some(), "still fading");
    assert_eq!(picker_nodes(vcx), before, "leaving");
}

/// The picker is drawn inside the timeline, whose Enter opens the selected
/// message's actions: a focused tab or tone button takes Enter itself.
#[gpui::test]
fn enter_on_a_picker_tab_or_tone_button_activates_it(cx: &mut TestAppContext) {
    use common::{bind_shipped_enter, focus_named, press_enter};
    let (src, view, vcx) = setup(cx, Capabilities::default());
    bind_shipped_enter(vcx);
    view.update(vcx, |v, cx| v.select(Some(id()), cx));
    vcx.update(|w, cx| view.update(cx, |t, cx| t.open_picker(id(), w, cx)));
    vcx.run_until_parked();
    let picker = view
        .read_with(vcx, |v, _| v.picker().cloned())
        .expect("the picker is open");

    focus_named(vcx, |name| name == "Flags");
    press_enter(vcx);
    assert_eq!(
        picker.read_with(vcx, |p, _| p.category()),
        components::PickerCategory::Flags
    );

    focus_named(vcx, |name| name == "Next skin tone");
    press_enter(vcx);
    assert_eq!(picker.read_with(vcx, |p, _| p.skin_tone()), Some(1));

    assert!(src.read_with(vcx, |s, _| s.reacts.is_empty()), "no pick");
    assert!(view.read_with(vcx, |v, _| v.picker().is_some()));
    assert_eq!(view.read_with(vcx, |v, _| v.menu_open_for().cloned()), None);
}

#[gpui::test]
fn enter_after_a_click_on_a_category_and_an_arrow_picks_the_emoji(cx: &mut TestAppContext) {
    use common::{bind_shipped_enter, press_enter};
    let (src, view, vcx) = setup(cx, Capabilities::default());
    bind_shipped_enter(vcx);
    view.update(vcx, |v, cx| v.select(Some(id()), cx));
    vcx.update(|w, cx| view.update(cx, |t, cx| t.open_picker(id(), w, cx)));
    vcx.run_until_parked();
    let tab = vcx
        .debug_bounds("picker-category-1")
        .expect("the category tab");
    vcx.simulate_click(tab.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.simulate_keystrokes("right");
    press_enter(vcx);
    assert_eq!(src.read_with(vcx, |s, _| s.reacts.len()), 1, "picked");
    assert!(view.read_with(vcx, |v, _| v.picker().is_none()));
}

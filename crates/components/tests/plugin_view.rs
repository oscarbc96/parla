//! Plugin view trees drawn by the app: the renderer's events, link preview
//! cards in the timeline and the plugin panel.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::plugin_view::{ViewUi, is_drawable, render_tree};
use components::timeline::{LinkPreview, LinkPreviewState};
use components::{PluginPanel, PluginPanelEvent, Timeline, TimelineSource};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Capabilities, ConversationId, HistoryPage, Input, Member, Message, MessageId, MessageWindow,
    UserId, WorkspaceState, reduce,
};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    Modifiers, ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext, Window,
    div,
};
use plugin_view::{
    ButtonBlock, ButtonLook, FieldValue, Node, NodeKind, Span, TextInput, ToggleInput, ViewEvent,
    ViewTree,
};
use settings::{Clock, WorkspaceKey};

fn node(id: Option<&str>, parent: Option<u32>, kind: NodeKind) -> Node {
    Node {
        id: id.map(str::to_string),
        parent,
        kind,
    }
}

fn tree(nodes: Vec<Node>) -> Arc<ViewTree> {
    Arc::new(ViewTree { nodes })
}

fn button(label: &str, disabled: bool) -> NodeKind {
    NodeKind::Button(ButtonBlock {
        label: label.into(),
        look: ButtonLook::Default,
        disabled,
    })
}

fn plain(text: &str) -> NodeKind {
    NodeKind::Text(vec![Span {
        text: text.into(),
        bold: false,
        italic: false,
        code: false,
        link: None,
    }])
}

type Events = Rc<RefCell<Vec<ViewEvent>>>;

/// A view that draws one tree and records what the user does in it.
struct Host {
    tree: Arc<ViewTree>,
    ui: ViewUi,
    events: Events,
    focus: FocusHandle,
}

impl Focusable for Host {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let events = self.events.clone();
        div()
            .size_full()
            .track_focus(&self.focus)
            .child(render_tree(
                &self.tree,
                &self.ui,
                Rc::new(move |event, _, _| events.borrow_mut().push(event)),
                window,
                cx,
            ))
    }
}

fn host(
    cx: &mut TestAppContext,
    tree: Arc<ViewTree>,
) -> (Entity<Host>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let events = Events::default();
    let seen = events.clone();
    let (view, vcx) = cx.add_window_view(move |_, cx| {
        let ui = ViewUi::new();
        let this = cx.entity().downgrade();
        ui.set_on_change(move |_, cx| {
            this.update(cx, |_, cx| cx.notify()).ok();
        });
        Host {
            tree,
            ui,
            events: seen,
            focus: cx.focus_handle(),
        }
    });
    vcx.run_until_parked();
    // The root takes focus so Tab walks the view's controls.
    view.update_in(vcx, |h, window, cx| window.focus(&h.focus.clone(), cx));
    vcx.run_until_parked();
    (view, events, vcx)
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let bounds = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(bounds.center(), Modifiers::none());
    vcx.run_until_parked();
}

#[gpui::test]
fn a_button_click_sends_click_with_its_id(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("open"), Some(0), button("Open panel", false)),
        ]),
    );
    click(vcx, "pv-open");
    assert_eq!(*events.borrow(), [ViewEvent::Click("open".into())]);
}

#[gpui::test]
fn a_button_is_reached_and_pressed_with_the_keyboard(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Row),
            node(Some("a"), Some(0), button("First", false)),
            node(Some("b"), Some(0), button("Second", false)),
        ]),
    );
    // `focus_next` is what Tab's action calls; call it directly because this
    // bare test window has no keymap for the Tab keystroke.
    vcx.update(|w, cx| {
        w.focus_next(cx);
        w.focus_next(cx);
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(*events.borrow(), [ViewEvent::Click("b".into())]);
}

#[gpui::test]
fn a_disabled_button_sends_nothing(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("off"), Some(0), button("Retry", true)),
        ]),
    );
    click(vcx, "pv-off");
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(events.borrow().is_empty());
}

#[gpui::test]
fn a_tab_switch_sends_tab_and_shows_the_other_body(cx: &mut TestAppContext) {
    let (view, events, vcx) = host(
        cx,
        tree(vec![
            node(
                Some("tabs"),
                None,
                NodeKind::Tabs(vec!["Overview".into(), "Files 14".into()]),
            ),
            node(Some("overview"), Some(0), plain("The overview")),
            node(Some("files"), Some(0), plain("The files")),
        ]),
    );
    assert!(vcx.debug_bounds("pv-overview").is_some());
    assert!(vcx.debug_bounds("pv-files").is_none());
    click(vcx, "pv-tabs-tab-1");
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Tab {
            node: "tabs".into(),
            index: 1
        }]
    );
    assert!(vcx.debug_bounds("pv-overview").is_none());
    assert!(vcx.debug_bounds("pv-files").is_some());
    assert_eq!(view.read_with(vcx, |h, _| h.ui.selected_tab("tabs")), 1);
}

#[gpui::test]
fn a_switch_sends_change_with_the_new_value(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            node(
                Some("expand"),
                Some(0),
                NodeKind::Switch(ToggleInput {
                    label: "Auto-expand previews".into(),
                    checked: true,
                }),
            ),
        ]),
    );
    click(vcx, "pv-expand-control");
    // The host shows the new value at once, so a second press turns it back.
    click(vcx, "pv-expand-control");
    assert_eq!(
        *events.borrow(),
        [
            ViewEvent::Change {
                node: "expand".into(),
                value: FieldValue::Toggle(false)
            },
            ViewEvent::Change {
                node: "expand".into(),
                value: FieldValue::Toggle(true)
            }
        ]
    );
}

#[gpui::test]
fn a_text_link_opens_through_the_link_hook(cx: &mut TestAppContext) {
    let link = |text: &str, url: &str| Span {
        text: text.into(),
        bold: false,
        italic: false,
        code: false,
        link: Some(url.into()),
    };
    let (view, _events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            node(
                Some("ok"),
                Some(0),
                NodeKind::Text(vec![link(
                    "Open the pull request",
                    "https://example.com/pr/1",
                )]),
            ),
            node(
                Some("bad"),
                Some(0),
                NodeKind::Text(vec![link("Run this", "file:///etc/passwd")]),
            ),
        ]),
    );
    let opened = Rc::new(RefCell::new(Vec::new()));
    let seen = opened.clone();
    view.update(vcx, |h, cx| {
        h.ui.set_open_url(Some(Rc::new(move |url, _, _| seen.borrow_mut().push(url))));
        cx.notify();
    });
    vcx.run_until_parked();
    // Click the first glyph, not the middle of the full-width text frame.
    let b = vcx.debug_bounds("pv-ok").expect("link text");
    vcx.simulate_click(
        gpui::Point::new(b.left() + gpui::px(4.0), b.center().y),
        Modifiers::none(),
    );
    vcx.run_until_parked();
    // A scheme outside the allowlist never reaches the hook.
    click(vcx, "pv-bad");
    assert_eq!(*opened.borrow(), ["https://example.com/pr/1".to_string()]);
}

#[gpui::test]
fn typing_in_an_input_sends_change_and_a_form_button_submits(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        tree(vec![
            node(Some("form"), None, NodeKind::Form),
            node(
                Some("lines"),
                Some(0),
                NodeKind::Input(TextInput {
                    label: "Max lines".into(),
                    value: "4".into(),
                    placeholder: None,
                }),
            ),
            node(
                Some("code"),
                Some(0),
                NodeKind::Checkbox(ToggleInput {
                    label: "Show code".into(),
                    checked: true,
                }),
            ),
            node(Some("save"), Some(0), button("Save", false)),
        ]),
    );
    // The field is the first tab stop; the input takes the keys.
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.simulate_input("0");
    vcx.run_until_parked();
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Change {
            node: "lines".into(),
            value: FieldValue::Text("40".into())
        }]
    );
    events.borrow_mut().clear();
    click(vcx, "pv-save");
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Submit {
            form: "form".into(),
            values: vec![
                ("lines".into(), FieldValue::Text("40".into())),
                ("code".into(), FieldValue::Toggle(true)),
            ]
        }]
    );
}

#[gpui::test]
fn a_malformed_tree_draws_nothing_and_does_not_panic(cx: &mut TestAppContext) {
    let bad = [
        // Empty.
        tree(vec![]),
        // The root names a parent.
        tree(vec![node(Some("a"), Some(0), button("A", false))]),
        // A parent after its child, and one out of range.
        tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("a"), Some(2), button("A", false)),
            node(None, Some(0), NodeKind::Row),
        ]),
        tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("a"), Some(9), button("A", false)),
        ]),
        // Two roots.
        tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("a"), None, button("A", false)),
        ]),
    ];
    let (view, events, vcx) = host(cx, bad[0].clone());
    for t in bad {
        assert!(!is_drawable(&t));
        view.update(vcx, |h, cx| {
            h.tree = t;
            cx.notify();
        });
        vcx.run_until_parked();
        assert!(vcx.debug_bounds("plugin-view").is_none());
        assert!(vcx.debug_bounds("pv-a").is_none());
    }
    // Shapes the rules forbid but that have consistent parents still draw
    // without a panic: tabs with a missing body, a leaf with children, an
    // interactive node without an id.
    view.update(vcx, |h, cx| {
        h.tree = tree(vec![
            node(None, None, NodeKind::Column),
            node(
                Some("tabs"),
                Some(0),
                NodeKind::Tabs(vec!["One".into(), "Two".into()]),
            ),
            node(Some("one"), Some(1), plain("One")),
            node(None, Some(0), NodeKind::Tabs(vec!["No id".into()])),
            node(Some("leaf"), Some(0), NodeKind::Divider),
            node(Some("under-leaf"), Some(4), plain("Hidden")),
            node(None, Some(0), button("No id", false)),
            node(None, Some(0), NodeKind::Split),
        ]);
        h.ui.select_tab("tabs", 7);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("plugin-view").is_some());
    assert!(vcx.debug_bounds("pv-under-leaf").is_none());
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Tab {
            node: "tabs".into(),
            index: 0
        }],
        "only the tabs with an id report"
    );
}

#[gpui::test]
fn state_of_nodes_that_left_the_tree_is_dropped(cx: &mut TestAppContext) {
    let (view, _events, vcx) = host(
        cx,
        tree(vec![
            node(
                Some("tabs"),
                None,
                NodeKind::Tabs(vec!["A".into(), "B".into()]),
            ),
            node(None, Some(0), plain("a")),
            node(None, Some(0), plain("b")),
        ]),
    );
    click(vcx, "pv-tabs-tab-1");
    assert_eq!(view.read_with(vcx, |h, _| h.ui.len()), 1);
    view.update(vcx, |h, cx| {
        h.tree = tree(vec![node(None, None, plain("gone"))]);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |h, _| h.ui.is_empty()));
}

/// A timeline source whose messages carry scripted link previews.
struct Src {
    state: WorkspaceState,
    me: UserId,
    caps: Capabilities,
    /// What `link_previews` answers, by message ts.
    previews: Vec<(String, LinkPreview)>,
    asked: Vec<String>,
    events: Vec<(String, ViewEvent)>,
}

impl TimelineSource for Src {
    fn link_previews(&mut self, m: &Message, _: &mut App) -> Vec<LinkPreview> {
        self.asked.push(m.id.ts.0.to_string());
        self.previews
            .iter()
            .filter(|(ts, _)| *ts == *m.id.ts.0)
            .map(|(_, p)| p.clone())
            .collect()
    }
    fn link_preview_event(&mut self, view: &plugin_view::ViewId, event: ViewEvent, _: &mut App) {
        self.events.push((view.clone(), event));
    }
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
}

fn preview(view: &str, state: LinkPreviewState) -> LinkPreview {
    LinkPreview {
        view: view.into(),
        url: "https://example.com/acme/app/pull/385".into(),
        plugin: "Link previewer".into(),
        state,
    }
}

fn card_tree() -> Arc<ViewTree> {
    tree(vec![
        node(None, None, NodeKind::Column),
        node(
            Some("title"),
            Some(0),
            NodeKind::Heading("A pull request".into()),
        ),
        node(Some("open"), Some(0), button("Open panel", false)),
    ])
}

fn timeline<'a>(
    cx: &'a mut TestAppContext,
    previews: Vec<(&str, LinkPreview)>,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let author = |ts: &str, text: &str| {
        let mut m = msg("C1", ts, text);
        m.author = Some(uid("u2"));
        m
    };
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![
                    author("1000.000001", "no link here"),
                    author("2000.000001", "see https://example.com/acme/app/pull/385"),
                ],
                has_more: false,
            },
        },
    );
    let src = cx.new(|_| Src {
        state,
        me: uid("u1"),
        caps: Capabilities::default(),
        previews: previews
            .into_iter()
            .map(|(ts, p)| (ts.to_string(), p))
            .collect(),
        asked: Vec::new(),
        events: Vec::new(),
    });
    let source = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_, cx| Timeline::new(source, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

#[gpui::test]
fn the_timeline_asks_for_previews_of_visible_messages_and_forwards_a_click(
    cx: &mut TestAppContext,
) {
    let (src, view, vcx) = timeline(
        cx,
        vec![(
            "2000.000001",
            preview("view-7", LinkPreviewState::Ready(card_tree())),
        )],
    );
    src.read_with(vcx, |s, _| {
        assert!(s.asked.iter().any(|ts| ts == "1000.000001"));
        assert!(s.asked.iter().any(|ts| ts == "2000.000001"));
    });
    // The card sits under its message, inside the row, with the link and the
    // plugin's tag in its frame.
    let row = vcx.debug_bounds("timeline-row-2000.000001").expect("row");
    let card = vcx.debug_bounds("link-preview-view-7").expect("card");
    assert!(row.contains(&card.origin) && row.contains(&card.bottom_right()));
    assert!(vcx.debug_bounds("link-preview-url").is_some());
    assert!(vcx.debug_bounds("plugin-tag").is_some());
    assert!(vcx.debug_bounds("pv-title").is_some());
    click(vcx, "pv-open");
    src.read_with(vcx, |s, _| {
        assert_eq!(
            s.events,
            [("view-7".to_string(), ViewEvent::Click("open".into()))]
        );
    });
    // A click in the card is the card's: the message is not selected by it.
    assert_eq!(view.read_with(vcx, |t, _| t.selected().cloned()), None);
    assert_eq!(view.read_with(vcx, |t, _| t.preview_views()), 1);
}

#[gpui::test]
fn a_loading_preview_becomes_the_tree_when_the_source_notifies(cx: &mut TestAppContext) {
    let (src, view, vcx) = timeline(
        cx,
        vec![("2000.000001", preview("view-1", LinkPreviewState::Loading))],
    );
    assert!(vcx.debug_bounds("link-preview-loading").is_some());
    assert!(vcx.debug_bounds("pv-title").is_none());
    let loading = vcx.debug_bounds("link-preview-view-1").expect("card");
    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Ready(card_tree());
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("link-preview-loading").is_none());
    assert!(vcx.debug_bounds("pv-title").is_some());
    // The row was laid out again for the taller card: it still ends inside
    // the window, above nothing it would cover.
    let row = vcx.debug_bounds("timeline-row-2000.000001").expect("row");
    let ready = vcx.debug_bounds("link-preview-view-1").expect("card");
    assert!(ready.size.height != loading.size.height);
    assert!(row.contains(&ready.origin) && row.contains(&ready.bottom_right()));

    // A failed one is a single muted line; a preview that is gone leaves no
    // card and no state behind.
    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Failed("The helper is not signed in".into());
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("link-preview-failed").is_some());
    src.update(vcx, |s, cx| {
        s.previews.clear();
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("link-preview-view-1").is_none());
    assert_eq!(view.read_with(vcx, |t, _| t.preview_views()), 0);
}

fn panel(
    cx: &mut TestAppContext,
) -> (
    Entity<PluginPanel>,
    Rc<RefCell<Vec<PluginPanelEvent>>>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (view, vcx) = cx.add_window_view(|_, cx| {
        PluginPanel::new(
            "panel-1".into(),
            "Link previewer".into(),
            "#385 A pull request".into(),
            cx,
        )
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let seen = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &PluginPanelEvent, _| {
            seen.borrow_mut().push(ev.clone())
        })
        .detach();
    });
    vcx.run_until_parked();
    (view, events, vcx)
}

#[gpui::test]
fn the_panel_sends_refresh_close_and_the_view_events(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    assert_eq!(view.read_with(vcx, |p, _| p.view_id().clone()), "panel-1");
    // Until the first tree arrives the body is a skeleton.
    assert!(vcx.debug_bounds("plugin-panel-loading").is_some());
    assert!(vcx.debug_bounds("plugin-panel-title").is_some());
    assert!(vcx.debug_bounds("plugin-panel-footer").is_some());
    view.update(vcx, |p, cx| p.set_tree(card_tree(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("plugin-panel-loading").is_none());
    click(vcx, "pv-open");
    click(vcx, "plugin-panel-refresh");
    click(vcx, "plugin-panel-close");
    assert_eq!(
        *events.borrow(),
        [
            PluginPanelEvent::View(ViewEvent::Click("open".into())),
            PluginPanelEvent::View(ViewEvent::Refresh),
            PluginPanelEvent::Close,
        ]
    );
}

#[gpui::test]
fn the_panel_closes_on_the_close_panel_action(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    vcx.update(|window, cx| {
        let focus = gpui::Focusable::focus_handle(view.read(cx), cx);
        window.focus(&focus, cx);
        window.dispatch_action(Box::new(components::ClosePanel), cx);
    });
    vcx.run_until_parked();
    assert_eq!(*events.borrow(), [PluginPanelEvent::Close]);
}

#[gpui::test]
fn the_panel_keeps_the_selected_tab_across_a_tree_update(cx: &mut TestAppContext) {
    let tabs = |files: &str| {
        tree(vec![
            node(
                Some("tabs"),
                None,
                NodeKind::Tabs(vec!["Overview".into(), "Files".into()]),
            ),
            node(Some("overview"), Some(0), plain("Overview")),
            node(Some("files"), Some(0), plain(files)),
        ])
    };
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(tabs("14 files"), cx));
    vcx.run_until_parked();
    click(vcx, "pv-tabs-tab-1");
    assert_eq!(
        *events.borrow(),
        [PluginPanelEvent::View(ViewEvent::Tab {
            node: "tabs".into(),
            index: 1
        })]
    );
    view.update(vcx, |p, cx| p.set_tree(tabs("15 files"), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("pv-files").is_some());
    assert!(vcx.debug_bounds("pv-overview").is_none());
}

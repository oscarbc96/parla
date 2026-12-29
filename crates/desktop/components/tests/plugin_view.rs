//! Plugin view trees drawn by the app: the renderer's events, link preview
//! cards in the timeline and the plugin panel.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use client_plugin_view::{
    ButtonBlock, ButtonLook, DiffBlock, DiffHunk, DiffLine, DiffLineKind, FieldValue, HeaderAction,
    HeaderSpec, MenuItem, Node, NodeKind, Span, SplitBlock, TextInput, ToggleInput, TreeBlock,
    TreeEntry, ViewEvent, ViewTree,
};
use components::message_actions::{MessageAction, PluginMenuAction};
use components::plugin_view::{LinkGate, ViewUi, is_drawable, render_tree};
use components::timeline::{LinkPreview, LinkPreviewState};
use components::{PluginPanel, PluginPanelEvent, Timeline, TimelineSource};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Capabilities, ConversationId, HistoryPage, Input, Member, Message, MessageId, MessageWindow,
    UserId, WorkspaceState, reduce,
};
use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement,
    Modifiers, ParentElement as _, Render, SharedString, Styled as _, TestAppContext,
    VisualTestContext, Window, div, prelude::FluentBuilder as _,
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
    Arc::new(ViewTree {
        nodes,
        header: None,
    })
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
    /// A container narrower than the window, when set.
    width: Option<gpui::Pixels>,
}

impl Focusable for Host {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Host {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let events = self.events.clone();
        div().size_full().track_focus(&self.focus).child(
            div()
                .when_some(self.width, |d, w| d.w(w))
                .child(render_tree(
                    &self.tree,
                    &self.ui,
                    Rc::new(move |event, _, _| events.borrow_mut().push(event)),
                    window,
                    cx,
                )),
        )
    }
}

fn host(
    cx: &mut TestAppContext,
    tree: Arc<ViewTree>,
) -> (Entity<Host>, Events, &mut VisualTestContext) {
    host_sized(cx, tree, None)
}

fn host_sized(
    cx: &mut TestAppContext,
    tree: Arc<ViewTree>,
    width: Option<gpui::Pixels>,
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
            width,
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
        // The host allows this view every link; the scheme rule still holds.
        h.ui.set_link_gate(LinkGate::new(|_| true));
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

/// A link span is opened only when the host's gate for that view allows its
/// URL; a view the host gave no gate opens nothing.
#[gpui::test]
fn a_text_link_opens_only_when_the_views_gate_allows_it(cx: &mut TestAppContext) {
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
                    "On the granted host",
                    "https://example.com/pr/1",
                )]),
            ),
            node(
                Some("other"),
                Some(0),
                NodeKind::Text(vec![link("Somewhere else", "https://example.org/pr/1")]),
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
    let first_glyph = |vcx: &mut VisualTestContext, id: &'static str| {
        let b = vcx.debug_bounds(id).expect("link text");
        vcx.simulate_click(
            gpui::Point::new(b.left() + gpui::px(4.0), b.center().y),
            Modifiers::none(),
        );
        vcx.run_until_parked();
    };
    // No gate: nothing opens.
    first_glyph(vcx, "pv-ok");
    first_glyph(vcx, "pv-other");
    assert!(opened.borrow().is_empty(), "{:?}", opened.borrow());

    view.update(vcx, |h, cx| {
        h.ui.set_link_gate(LinkGate::new(|url| url.starts_with("https://example.com/")));
        cx.notify();
    });
    vcx.run_until_parked();
    first_glyph(vcx, "pv-other");
    first_glyph(vcx, "pv-ok");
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
                // The pressed button comes last, after the fields.
                ("save".into(), FieldValue::Toggle(true)),
            ]
        }]
    );
}

/// A form with several buttons: each submit names its button last.
#[gpui::test]
fn a_submit_names_the_pressed_button_after_the_fields(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        tree(vec![
            node(Some("form"), None, NodeKind::Form),
            node(
                Some("note"),
                Some(0),
                NodeKind::Input(TextInput {
                    label: "Note".into(),
                    value: "hello".into(),
                    placeholder: None,
                }),
            ),
            node(None, Some(0), NodeKind::Row),
            node(Some("first"), Some(2), button("First", false)),
            node(Some("second"), Some(2), button("Second", false)),
            node(Some("off"), Some(2), button("Off", true)),
        ]),
    );
    click(vcx, "pv-second");
    click(vcx, "pv-first");
    click(vcx, "pv-off");
    let submit = |button: &str| ViewEvent::Submit {
        form: "form".into(),
        values: vec![
            ("note".into(), FieldValue::Text("hello".into())),
            (button.into(), FieldValue::Toggle(true)),
        ],
    };
    assert_eq!(*events.borrow(), [submit("second"), submit("first")]);
}

/// A long line of code scrolls sideways inside its frame; the frame keeps
/// to the view's width.
#[gpui::test]
fn a_long_code_line_stays_inside_the_view(cx: &mut TestAppContext) {
    let long = format!("let value = [{}];", "\"item\", ".repeat(80));
    let (_view, _events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            node(
                Some("code"),
                Some(0),
                NodeKind::Code(client_plugin_view::CodeBlock {
                    text: format!("{long}\nshort();"),
                    language: Some("rust".into()),
                    line_numbers: false,
                    highlight: None,
                }),
            ),
        ]),
    );
    let window = vcx.update(|w, _| w.viewport_size());
    let frame = vcx.debug_bounds("pv-code").expect("the code frame");
    assert!(frame.right() <= window.width, "{frame:?} in {window:?}");
    let scroll = vcx.debug_bounds("pv-code-scroll").expect("the scroll area");
    assert!(scroll.right() <= frame.right());
    // Two lines high, not wrapped into more.
    assert!(
        frame.size.height < themes::metrics::SPACE_10 * 2.0,
        "{frame:?}"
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
            node(None, Some(0), NodeKind::Split(Default::default())),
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
    asked: std::cell::RefCell<Vec<String>>,
    /// Work `link_previews` queued, as the app's service does: what
    /// `link_preview_starter` hands out, until it runs.
    queued: Rc<std::cell::Cell<bool>>,
    /// How often the queued work ran.
    started: Rc<std::cell::Cell<usize>>,
    /// The timeline the queued work reads when it runs: reading an entity
    /// that is being drawn panics, so it ran after the draw or the test fails.
    timeline: Rc<RefCell<Option<Entity<Timeline<Src>>>>>,
    events: Vec<(String, ViewEvent)>,
    /// What to run when a clicked card's plugin has answered.
    done: Vec<components::timeline::AfterFrame>,
    /// The workspace's own link card on the message with a link, by the URL
    /// its title links to.
    link_card: Option<&'static str>,
    /// What `open_code` was handed: file name, text and first line number.
    opened: Vec<(String, String, usize)>,
    /// The plugin `preview_offer` names for the message with a link.
    offer: Option<SharedString>,
    /// Messages `preview_links` was asked for.
    requested: Vec<String>,
    /// The plugin `issue_offer` names, for every message.
    issue: Option<SharedString>,
    /// Messages `create_issue` was asked for.
    issues: Vec<String>,
    /// What `plugin_actions` offers on every message.
    plugin_actions: Vec<PluginMenuAction>,
    /// The plugin actions run: message and index.
    ran: Vec<(String, usize)>,
    /// The conversation is under `/collapse`.
    collapsed: bool,
}

/// Plain text, plus the provider's own card for the link when one is set.
struct CardParser(Option<&'static str>);

impl domain::ContentParser for CardParser {
    fn parse(&self, m: &Message) -> domain::RichText {
        use domain::{Block, Inline, Style};
        let mut blocks = domain::RichText::plain(&m.text).blocks.to_vec();
        if let Some(url) = self.0.filter(|_| m.text.contains("https://")) {
            blocks.push(Block::Card(domain::Card {
                color: None,
                author: None,
                title: Some(Inline::Link {
                    url: url.into(),
                    label: Some("A pull request, as the workspace shows it".into()),
                    style: Style::default(),
                }),
                body: vec![],
                fields: vec![],
                image: None,
                thumb: None,
                footer: None,
            }));
        }
        domain::RichText {
            blocks: Arc::from(blocks),
        }
    }
}

impl TimelineSource for Src {
    fn previews_collapsed(&self, _: &domain::ConversationId, _: &App) -> bool {
        self.collapsed
    }
    fn content(&self) -> Arc<dyn domain::ContentParser> {
        Arc::new(CardParser(self.link_card))
    }
    fn link_previews(&self, m: &Message, _: &App) -> Vec<LinkPreview> {
        self.asked.borrow_mut().push(m.id.ts.0.to_string());
        if m.text.contains("https://") {
            self.queued.set(true);
        }
        self.previews
            .iter()
            .filter(|(ts, _)| *ts == *m.id.ts.0)
            .map(|(_, p)| p.clone())
            .collect()
    }
    fn link_preview_starter(&self, _: &App) -> Option<components::timeline::AfterFrame> {
        if !self.queued.get() {
            return None;
        }
        let (queued, started) = (self.queued.clone(), self.started.clone());
        let timeline = self.timeline.clone();
        Some(Box::new(move |cx| {
            queued.set(false);
            if let Some(t) = timeline.borrow().as_ref() {
                let _ = t.read(cx);
            }
            started.set(started.get() + 1);
        }))
    }
    fn link_preview_event(
        &mut self,
        view: &client_plugin_view::ViewId,
        event: ViewEvent,
        done: components::timeline::AfterFrame,
        _: &mut App,
    ) {
        self.done.push(done);
        self.events.push((view.clone(), event));
    }
    fn open_code(&mut self, gallery: components::media_viewer::Gallery, _: &mut App) {
        let item = gallery.current().expect("one file");
        self.opened.push((
            item.file.name.to_string(),
            item.file.preview.as_deref().unwrap_or_default().to_string(),
            gallery.line_number(0),
        ));
    }
    fn preview_offer(&self, m: &Message, _: &App) -> Option<SharedString> {
        self.offer.clone().filter(|_| m.text.contains("https://"))
    }
    fn preview_links(&mut self, m: &Message, _: &mut App) {
        self.requested.push(m.id.ts.0.to_string());
    }
    fn issue_offer(&self, _: &Message, _: &App) -> Option<SharedString> {
        self.issue.clone()
    }
    fn create_issue(&mut self, m: &Message, _: &mut App) {
        self.issues.push(m.id.ts.0.to_string());
    }
    fn plugin_actions(&self, _: &Message, _: &App) -> Vec<PluginMenuAction> {
        self.plugin_actions.clone()
    }
    fn run_plugin_action(&mut self, m: &Message, ix: usize, _: &mut App) {
        self.ran.push((m.id.ts.0.to_string(), ix));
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
        links: LinkGate::default(),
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
    timeline_with_card(cx, previews, None)
}

/// [`timeline`] whose message with a link also carries the workspace's own
/// card for `link_card`.
fn timeline_with_card<'a>(
    cx: &'a mut TestAppContext,
    previews: Vec<(&str, LinkPreview)>,
    link_card: Option<&'static str>,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &'a mut VisualTestContext,
) {
    timeline_with_messages(
        cx,
        previews,
        link_card,
        vec![
            author("1000.000001", "no link here"),
            author("2000.000001", "see https://example.com/acme/app/pull/385"),
        ],
    )
}

fn author(ts: &str, text: &str) -> Message {
    let mut m = msg("C1", ts, text);
    m.author = Some(uid("u2"));
    m
}

fn timeline_with_messages<'a>(
    cx: &'a mut TestAppContext,
    previews: Vec<(&str, LinkPreview)>,
    link_card: Option<&'static str>,
    messages: Vec<Message>,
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
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: None,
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
        asked: Default::default(),
        queued: Default::default(),
        started: Default::default(),
        timeline: Default::default(),
        events: Vec::new(),
        done: Vec::new(),
        link_card,
        opened: Vec::new(),
        offer: None,
        collapsed: false,
        requested: Vec::new(),
        issue: None,
        issues: Vec::new(),
        plugin_actions: Vec::new(),
        ran: Vec::new(),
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
        assert!(s.asked.borrow().iter().any(|ts| ts == "1000.000001"));
        assert!(s.asked.borrow().iter().any(|ts| ts == "2000.000001"));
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
fn a_right_click_on_a_link_of_a_preview_card_copies_it(cx: &mut TestAppContext) {
    let link = Span {
        text: "Open the pull request".into(),
        bold: false,
        italic: false,
        code: false,
        link: Some("https://example.com/pr/1".into()),
    };
    let mut card = preview(
        "view-7",
        LinkPreviewState::Ready(tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("ok"), Some(0), NodeKind::Text(vec![link])),
        ])),
    );
    card.links = LinkGate::new(|_| true);
    let (_, _, vcx) = timeline(cx, vec![("2000.000001", card)]);
    let b = vcx.debug_bounds("pv-ok").expect("link text");
    let at = gpui::Point::new(b.left() + gpui::px(4.0), b.center().y);
    vcx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
    vcx.run_until_parked();
    click(vcx, "message-link-copy");
    let copied = vcx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("https://example.com/pr/1"));
}

/// A card whose body is one selectable row, with a button outside it, as the
/// GitHub pull request card is drawn.
fn clickable_card_tree() -> Arc<ViewTree> {
    let list = NodeKind::List(client_plugin_view::ListBlock {
        selectable: true,
        load_more: false,
    });
    tree(vec![
        node(None, None, NodeKind::Column),
        node(Some("card"), Some(0), list),
        node(None, Some(1), NodeKind::Heading("A pull request".into())),
        node(None, Some(0), NodeKind::Row),
        node(Some("open"), Some(3), button("Open in browser", false)),
    ])
}

#[gpui::test]
fn the_whole_preview_card_selects_its_row_and_its_buttons_do_not(cx: &mut TestAppContext) {
    let (src, view, vcx) = timeline(
        cx,
        vec![(
            "2000.000001",
            preview("view-7", LinkPreviewState::Ready(clickable_card_tree())),
        )],
    );
    let select = || {
        (
            "view-7".to_string(),
            ViewEvent::Select {
                node: "card".into(),
                index: 0,
            },
        )
    };
    let card = vcx.debug_bounds("link-preview-view-7").expect("card");
    let button = vcx.debug_bounds("pv-open").expect("button");
    let header = vcx.debug_bounds("link-preview-url").expect("url").center();
    // The space right of the buttons, and the frame's own padding.
    let beside = gpui::point(card.right() - gpui::px(8.0), button.center().y);
    let padding = gpui::point(card.left() + gpui::px(4.0), card.bottom() - gpui::px(4.0));
    let body = gpui::point(header.x, (header.y + button.center().y) / 2.0);
    for at in [header, beside, padding, body] {
        vcx.simulate_click(at, Modifiers::none());
        vcx.run_until_parked();
    }
    src.read_with(vcx, |s, _| {
        assert_eq!(s.events, [select(), select(), select(), select()]);
    });
    // The clicked card has focus, so Enter opens it too, once.
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    src.read_with(vcx, |s, _| assert_eq!(s.events.len(), 5));
    // A button keeps its own action.
    src.update(vcx, |s, _| s.events.clear());
    click(vcx, "pv-open");
    src.read_with(vcx, |s, _| {
        assert_eq!(
            s.events,
            [("view-7".to_string(), ViewEvent::Click("open".into()))]
        );
    });
    assert_eq!(view.read_with(vcx, |t, _| t.selected().cloned()), None);
    let nodes = crate::common::a11y_nodes(vcx);
    assert!(
        crate::common::has_node(&nodes, "Button", "A pull request"),
        "no card button in {nodes:?}"
    );
}

/// A repository-like card: its README grows before the one action it shows.
fn expanding_card_tree(lines: usize, action: Option<&str>) -> Arc<ViewTree> {
    let list = NodeKind::List(client_plugin_view::ListBlock {
        selectable: true,
        load_more: false,
    });
    let mut nodes = vec![
        node(None, None, NodeKind::Column),
        node(Some("card"), Some(0), list),
        node(None, Some(1), NodeKind::Heading("A repository".into())),
    ];
    nodes.extend((0..lines).map(|line| node(None, Some(0), plain(&format!("README line {line}")))));
    if let Some(action) = action {
        let row = nodes.len() as u32;
        nodes.push(node(None, Some(0), NodeKind::Row));
        nodes.push(node(Some(action), Some(row), button("Show", false)));
    }
    tree(nodes)
}

#[gpui::test]
fn a_preview_button_replaced_as_its_tree_grows_keeps_keyboard_focus(cx: &mut TestAppContext) {
    let (src, _view, vcx) = timeline(
        cx,
        vec![(
            "2000.000001",
            preview(
                "view-focus",
                LinkPreviewState::Ready(expanding_card_tree(1, Some("show-more"))),
            ),
        )],
    );
    click(vcx, "pv-show-more");
    src.update(vcx, |s, _| s.events.clear());
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    src.update(vcx, |s, cx| {
        assert_eq!(s.events.len(), 1, "Enter pressed Show more");
        s.events.clear();
        s.previews[0].1.state = LinkPreviewState::Ready(expanding_card_tree(8, Some("show-less")));
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    src.read_with(vcx, |s, _| {
        assert_eq!(
            s.events,
            [(
                "view-focus".to_string(),
                ViewEvent::Click("show-less".into())
            )],
            "focus followed the control that replaced Show more"
        );
    });
}

#[gpui::test]
fn a_preview_takes_focus_when_the_pressed_button_has_no_replacement(cx: &mut TestAppContext) {
    let (src, _view, vcx) = timeline(
        cx,
        vec![(
            "2000.000001",
            preview(
                "view-fallback",
                LinkPreviewState::Ready(expanding_card_tree(1, Some("show-more"))),
            ),
        )],
    );
    click(vcx, "pv-show-more");
    src.update(vcx, |s, cx| {
        s.events.clear();
        s.previews[0].1.state = LinkPreviewState::Ready(expanding_card_tree(8, None));
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    src.read_with(vcx, |s, _| {
        assert_eq!(
            s.events,
            [(
                "view-fallback".to_string(),
                ViewEvent::Select {
                    node: "card".into(),
                    index: 0,
                }
            )],
            "Enter reached the preview after its button disappeared"
        );
    });
}

/// Expands the preview of message `at` of `count` and checks that its row
/// does not move. `top` places the list first; without it the list follows the
/// newest message.
fn expand_keeps_the_row_in_place(
    cx: &mut TestAppContext,
    count: usize,
    at: usize,
    top: Option<gpui::Pixels>,
) {
    let messages = (0..count)
        .map(|i| {
            let ts = format!("{}.000001", 2000 + i);
            if i == at {
                author(&ts, "see https://example.com/acme/app/pull/385")
            } else {
                author(&ts, "another message")
            }
        })
        .collect();
    let ts = format!("{}.000001", 2000 + at);
    let (src, view, vcx) = timeline_with_messages(
        cx,
        vec![(
            &ts,
            preview(
                "view-scroll",
                LinkPreviewState::Ready(expanding_card_tree(1, Some("show-more"))),
            ),
        )],
        None,
        messages,
    );
    if let Some(offset_in_item) = top {
        view.update(vcx, |t, cx| {
            t.scroll_to(gpui::ListOffset {
                item_ix: at,
                offset_in_item,
            });
            cx.notify();
        });
        vcx.run_until_parked();
        // The preview's row is measured again on the next frame.
        vcx.update(|window, _| window.refresh());
        vcx.run_until_parked();
    }
    click(vcx, "pv-show-more");
    let row: &'static str = Box::leak(format!("timeline-row-{ts}").into_boxed_str());
    let before = vcx.debug_bounds(row).expect("the clicked message").origin;
    // The answer comes a frame or more after the click.
    vcx.update(|window, _| window.refresh());
    vcx.run_until_parked();
    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Ready(expanding_card_tree(8, Some("show-less")));
        cx.notify();
    });
    vcx.run_until_parked();
    let after = vcx.debug_bounds(row).expect("the same message").origin;
    assert_eq!(after, before, "expanding did not move the clicked message");
}

#[gpui::test]
fn a_preview_that_grows_at_the_newest_message_stays_in_place(cx: &mut TestAppContext) {
    // The card is the second to last message: the list follows the tail.
    expand_keeps_the_row_in_place(cx, 100, 98, None);
}

#[gpui::test]
fn a_preview_that_grows_at_the_top_of_the_view_stays_in_place(cx: &mut TestAppContext) {
    expand_keeps_the_row_in_place(cx, 100, 50, Some(gpui::px(40.0)));
}

#[gpui::test]
fn a_preview_that_grows_keeps_its_message_at_the_same_screen_position(cx: &mut TestAppContext) {
    // A conversation shorter than the window.
    expand_keeps_the_row_in_place(cx, 12, 5, None);
}

#[gpui::test]
fn a_click_that_leaves_the_card_unchanged_does_not_hold_a_later_refresh(cx: &mut TestAppContext) {
    let messages = (0..100)
        .map(|i| {
            let ts = format!("{}.000001", 2000 + i);
            if i == 98 {
                author(&ts, "see https://example.com/acme/app/pull/385")
            } else {
                author(&ts, "another message")
            }
        })
        .collect();
    let (src, _view, vcx) = timeline_with_messages(
        cx,
        vec![(
            "2098.000001",
            preview(
                "view-scroll",
                LinkPreviewState::Ready(expanding_card_tree(1, Some("show-more"))),
            ),
        )],
        None,
        messages,
    );
    click(vcx, "pv-show-more");
    let done = src.update(vcx, |s, _| s.done.pop()).expect("the click");
    vcx.update(|_, cx| done(cx));
    vcx.run_until_parked();
    let row = "timeline-row-2098.000001";
    let before = vcx.debug_bounds(row).expect("the clicked message").origin;
    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Ready(expanding_card_tree(8, Some("show-less")));
        cx.notify();
    });
    vcx.run_until_parked();
    let after = vcx.debug_bounds(row).expect("the same message").origin;
    assert!(
        after.y < before.y,
        "the list still follows the newest message"
    );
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

const PREVIEWED: &str = "https://example.com/acme/app/pull/385";

#[gpui::test]
fn a_ready_preview_replaces_the_workspace_card_of_the_same_link(cx: &mut TestAppContext) {
    let (src, _view, vcx) = timeline_with_card(
        cx,
        vec![("2000.000001", preview("view-1", LinkPreviewState::Loading))],
        Some(PREVIEWED),
    );
    // While the plugin is still rendering, the workspace's card is all the
    // reader has: it stays.
    assert!(vcx.debug_bounds("link-preview-loading").is_some());
    assert!(vcx.debug_bounds("rich-card").is_some());

    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Ready(card_tree());
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("pv-title").is_some(), "the plugin's card");
    assert!(
        vcx.debug_bounds("rich-card").is_none(),
        "the same link is not previewed twice"
    );
    // The row was laid out again without the card it lost.
    let row = vcx.debug_bounds("timeline-row-2000.000001").expect("row");
    let card = vcx.debug_bounds("link-preview-view-1").expect("card");
    assert!(row.contains(&card.origin) && row.contains(&card.bottom_right()));

    // A preview that failed shows one muted line: the workspace's card is
    // back, and it stays when the plugin has no preview at all.
    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Failed("The helper is not signed in".into());
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("link-preview-failed").is_some());
    assert!(vcx.debug_bounds("rich-card").is_some());
    src.update(vcx, |s, cx| {
        s.previews.clear();
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("rich-card").is_some());
}

#[gpui::test]
fn a_ready_preview_leaves_the_card_of_another_link(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = timeline_with_card(
        cx,
        vec![(
            "2000.000001",
            preview("view-1", LinkPreviewState::Ready(card_tree())),
        )],
        Some("https://example.com/acme/app/pull/386"),
    );
    assert!(vcx.debug_bounds("pv-title").is_some());
    assert!(vcx.debug_bounds("rich-card").is_some());
}

#[gpui::test]
fn a_trailing_slash_does_not_keep_the_workspace_card(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = timeline_with_card(
        cx,
        vec![(
            "2000.000001",
            preview("view-1", LinkPreviewState::Ready(card_tree())),
        )],
        Some("https://example.com/acme/app/pull/385/"),
    );
    assert_eq!(preview("x", LinkPreviewState::Loading).url, PREVIEWED);
    assert!(vcx.debug_bounds("pv-title").is_some());
    assert!(vcx.debug_bounds("rich-card").is_none());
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

/// The header's "Pop out into a window" button sits left of Close, says
/// what it does to a screen reader, and only asks: the host moves the view.
/// In a window of its own the header has neither button and names the
/// workspace.
#[gpui::test]
fn the_panel_asks_to_be_popped_out_and_changes_its_header_in_a_window(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(card_tree(), cx));
    vcx.run_until_parked();
    let pop_out = vcx.debug_bounds("plugin-panel-pop-out").expect("drawn");
    let close = vcx.debug_bounds("plugin-panel-close").expect("drawn");
    let refresh = vcx.debug_bounds("plugin-panel-refresh").expect("drawn");
    assert!(refresh.right() <= pop_out.left() && pop_out.right() <= close.left());
    assert_eq!(
        crate::common::en().format("components", "plugin-panel-pop-out", None),
        "Pop out into a window"
    );
    assert!(vcx.debug_bounds("plugin-panel-workspace").is_none());
    click(vcx, "plugin-panel-pop-out");
    assert_eq!(*events.borrow(), [PluginPanelEvent::PopOut]);
    assert!(!view.read_with(vcx, |p, _| p.is_windowed()));

    view.update(vcx, |p, cx| {
        p.set_window_chrome(
            Some(components::plugin_panel::WindowChrome {
                workspace: "Northwind".into(),
                lights: true,
            }),
            cx,
        )
    });
    vcx.run_until_parked();
    assert!(view.read_with(vcx, |p, _| p.is_windowed()));
    assert!(vcx.debug_bounds("plugin-panel-pop-out").is_none());
    assert!(vcx.debug_bounds("plugin-panel-close").is_none());
    assert!(vcx.debug_bounds("plugin-panel-workspace").is_some());
    // The title keeps clear of the window's own buttons.
    let title = vcx.debug_bounds("plugin-panel-title").expect("drawn");
    assert!(title.left() >= themes::metrics::LAYOUT_TITLEBAR_LIGHTS);
    // Refresh still works there, and the body and footer are the same.
    click(vcx, "plugin-panel-refresh");
    assert_eq!(
        events.borrow().last(),
        Some(&PluginPanelEvent::View(ViewEvent::Refresh))
    );
    assert!(vcx.debug_bounds("plugin-panel-footer").is_some());
    assert!(vcx.debug_bounds("plugin-view").is_some());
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

/// The header's Permissions button (board PluginWindow) asks the host to show
/// what the plugin may do; it sits before Refresh, in the panel and in a
/// window of its own.
#[gpui::test]
fn the_header_asks_to_show_the_plugins_permissions(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(card_tree(), cx));
    vcx.run_until_parked();
    let perms = vcx
        .debug_bounds("plugin-panel-permissions")
        .expect("drawn in the panel");
    let refresh = vcx.debug_bounds("plugin-panel-refresh").expect("drawn");
    assert!(perms.right() <= refresh.left());
    click(vcx, "plugin-panel-permissions");
    assert_eq!(*events.borrow(), [PluginPanelEvent::Permissions]);
}

/// A file link's card: the lines it shows, numbered from the link's first
/// line inside the text, as a plugin draws a selection past line 1.
fn file_card() -> Arc<ViewTree> {
    tree(vec![
        node(None, None, NodeKind::Column),
        node(
            None,
            Some(0),
            NodeKind::Code(client_plugin_view::CodeBlock {
                text: " 9  fn resolve() {\n10      tokens()\n11  }".into(),
                language: Some("rust".into()),
                line_numbers: false,
                highlight: Some((1, 3)),
            }),
        ),
    ])
}

#[gpui::test]
fn a_file_preview_opens_its_lines_in_the_code_viewer(cx: &mut TestAppContext) {
    let mut file = preview("view-3", LinkPreviewState::Ready(file_card()));
    file.url = "https://example.com/acme/app/blob/main/src/theme.rs#L9-L11".into();
    let (src, _view, vcx) = timeline(cx, vec![("2000.000001", file)]);
    click(vcx, "link-preview-open-code");
    src.read_with(vcx, |s, _| {
        assert_eq!(
            s.opened,
            [(
                "theme.rs".to_string(),
                "fn resolve() {\n    tokens()\n}".to_string(),
                9
            )]
        );
        // The viewer opens from the host: the plugin hears nothing.
        assert!(s.events.is_empty());
    });
}

#[gpui::test]
fn a_card_that_is_not_a_file_offers_no_code_viewer(cx: &mut TestAppContext) {
    // A pull request's card may hold code (its description), but its link
    // names no file.
    let mut pull = preview("view-4", LinkPreviewState::Ready(file_card()));
    pull.url = "https://example.com/acme/app/pull/385".into();
    let (_src, _view, vcx) = timeline(cx, vec![("2000.000001", pull)]);
    assert!(vcx.debug_bounds("link-preview-view-4").is_some());
    assert!(vcx.debug_bounds("link-preview-open-code").is_none());
}

#[gpui::test]
fn a_link_without_a_card_is_offered_to_its_previewer_in_the_menu(cx: &mut TestAppContext) {
    let (src, view, vcx) = timeline(cx, vec![]);
    src.update(vcx, |s, cx| {
        s.offer = Some("Link previewer".into());
        cx.notify();
    });
    vcx.run_until_parked();
    let link = MessageId {
        conversation: cid("C1"),
        ts: domain::MessageTs("2000.000001".into()),
    };
    view.update(vcx, |t, cx| t.open_menu(link, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-actions-plugin").is_some());
    click(vcx, "message-action-PreviewLinks");
    src.read_with(vcx, |s, _| assert_eq!(s.requested, ["2000.000001"]));

    // A message without such a link has no plugin section.
    let plain = MessageId {
        conversation: cid("C1"),
        ts: domain::MessageTs("1000.000001".into()),
    };
    view.update(vcx, |t, cx| t.open_menu(plain, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-actions").is_some());
    assert!(vcx.debug_bounds("message-action-PreviewLinks").is_none());
    assert!(vcx.debug_bounds("message-actions-plugin").is_none());
}

#[gpui::test]
fn create_issue_sits_in_the_plugin_group_and_only_hands_the_message_over(cx: &mut TestAppContext) {
    let (src, view, vcx) = timeline(cx, vec![]);
    let link = MessageId {
        conversation: cid("C1"),
        ts: domain::MessageTs("2000.000001".into()),
    };
    // Without the plugin (or without gh) there is no entry.
    view.update(vcx, |t, cx| t.open_menu(link.clone(), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-action-CreateIssue").is_none());
    view.update(vcx, |t, cx| {
        assert!(!t.actions(&link, cx).contains(&MessageAction::CreateIssue))
    });

    src.update(vcx, |s, cx| {
        s.offer = Some("GitHub".into());
        s.issue = Some("GitHub".into());
        cx.notify();
    });
    vcx.run_until_parked();
    // One group headed by the plugin's name: Show link previews, then
    // Create issue from message, before Edit and Delete.
    view.update(vcx, |t, cx| {
        let actions = t.actions(&link, cx);
        let at = actions
            .iter()
            .position(|a| *a == MessageAction::PreviewLinks)
            .unwrap();
        assert_eq!(actions[at + 1], MessageAction::CreateIssue);
        assert!(actions[at + 2..].iter().all(|a| a.group() == 2));
    });
    view.update(vcx, |t, cx| t.open_menu(link, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-actions-plugin").is_some());
    click(vcx, "message-action-CreateIssue");
    src.read_with(vcx, |s, _| {
        assert_eq!(s.issues, ["2000.000001"]);
        assert!(s.requested.is_empty());
        // Nothing reaches the plugin from the timeline itself.
        assert!(s.events.is_empty());
    });

    // A message without links still offers it, under the plugin's name.
    let plain = MessageId {
        conversation: cid("C1"),
        ts: domain::MessageTs("1000.000001".into()),
    };
    view.update(vcx, |t, cx| t.open_menu(plain, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-action-PreviewLinks").is_none());
    assert!(vcx.debug_bounds("message-action-CreateIssue").is_some());
    assert!(vcx.debug_bounds("message-actions-plugin").is_some());
}

#[gpui::test]
fn plugin_message_actions_join_the_plugin_group_and_run_by_index(cx: &mut TestAppContext) {
    let (src, view, vcx) = timeline(cx, vec![]);
    let link = MessageId {
        conversation: cid("C1"),
        ts: domain::MessageTs("2000.000001".into()),
    };
    let action = |plugin: &str, label: &str| PluginMenuAction {
        plugin: plugin.to_owned().into(),
        label: label.to_owned().into(),
    };
    src.update(vcx, |s, cx| {
        s.issue = Some("GitHub".into());
        s.plugin_actions = vec![
            action("Lingo", "Translate with Lingo"),
            action("Standup helper", "Add to standup"),
        ];
        cx.notify();
    });
    vcx.run_until_parked();
    // After the previewer's entry, before Edit and Delete.
    view.update(vcx, |t, cx| {
        let actions = t.actions(&link, cx);
        let at = actions
            .iter()
            .position(|a| *a == MessageAction::CreateIssue)
            .unwrap();
        assert_eq!(
            actions[at + 1..at + 3],
            [MessageAction::Plugin(0), MessageAction::Plugin(1)]
        );
        assert!(actions[at + 3..].iter().all(|a| a.group() == 2));
    });
    view.update(vcx, |t, cx| t.open_menu(link, cx));
    vcx.run_until_parked();
    // One "Plugins" heading; each entry names its plugin.
    assert!(vcx.debug_bounds("message-actions-plugin").is_some());
    assert!(vcx.debug_bounds("message-action-tag-Plugin(1)").is_some());
    click(vcx, "message-action-Plugin(1)");
    src.read_with(vcx, |s, _| {
        assert_eq!(s.ran, [("2000.000001".to_string(), 1)]);
        assert!(s.issues.is_empty());
    });
}

/// A view that reads the session while it renders, as the composer and the
/// thread panel do, and counts its renders.
struct Reader {
    src: Entity<Src>,
    renders: usize,
}

impl Render for Reader {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        let _ = self.src.read(cx).me.clone();
        div().h_4().w_4()
    }
}

/// A timeline and a reader of its session side by side.
struct Side {
    reader: Entity<Reader>,
    timeline: Entity<Timeline<Src>>,
}

impl Render for Side {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.reader.clone())
            .child(div().flex_1().child(self.timeline.clone()))
    }
}

#[gpui::test]
fn drawing_the_timeline_does_not_write_the_session(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let mut m = msg(
        "C1",
        "2000.000001",
        "see https://example.com/acme/app/pull/385",
    );
    m.author = Some(uid("u2"));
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
        me: uid("u1"),
        caps: Capabilities::default(),
        previews: vec![(
            "2000.000001".to_string(),
            preview("view-1", LinkPreviewState::Ready(card_tree())),
        )],
        asked: Default::default(),
        queued: Default::default(),
        started: Default::default(),
        timeline: Default::default(),
        events: Vec::new(),
        done: Vec::new(),
        link_card: None,
        opened: Vec::new(),
        offer: None,
        collapsed: false,
        requested: Vec::new(),
        issue: None,
        issues: Vec::new(),
        plugin_actions: Vec::new(),
        ran: Vec::new(),
    });
    let source = src.clone();
    let (side, vcx) = cx.add_window_view(move |_, cx| {
        let reader = cx.new(|_| Reader {
            src: source.clone(),
            renders: 0,
        });
        let timeline = cx.new(|cx| Timeline::new(source, cid("C1"), Clock::H24, cx));
        Side { reader, timeline }
    });
    vcx.run_until_parked();
    let (reader, timeline) = side.read_with(vcx, |s, _| (s.reader.clone(), s.timeline.clone()));
    let before = reader.read_with(vcx, |r, _| r.renders);
    for _ in 0..5 {
        timeline.update(vcx, |_, cx| cx.notify());
        vcx.run_until_parked();
    }
    assert!(vcx.debug_bounds("link-preview-view-1").is_some());
    assert_eq!(
        reader.read_with(vcx, |r, _| r.renders),
        before,
        "repainting the timeline wrote the session and rebuilt a view that reads it"
    );
}

#[gpui::test]
fn work_queued_by_a_draw_is_started_once_after_the_frame(cx: &mut TestAppContext) {
    let (src, view, vcx) = timeline(
        cx,
        vec![("2000.000001", preview("view-1", LinkPreviewState::Loading))],
    );
    // The probe reads the timeline when the work runs: inline in the draw
    // that would panic.
    src.update(vcx, |s, _| *s.timeline.borrow_mut() = Some(view.clone()));
    let (started, asked) = src.read_with(vcx, |s, _| (s.started.get(), s.asked.borrow().len()));
    assert!(started >= 1, "the first draw's queued fetch was started");
    view.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    // Another draw asked for the rows again, and the queued fetch was
    // started after it, at most once for each draw (each draw asks twice).
    let (now, asked_now) = src.read_with(vcx, |s, _| (s.started.get(), s.asked.borrow().len()));
    assert!(now > started, "the queued fetch was started");
    assert!(now - started <= (asked_now - asked) / 2);
    assert!(!src.read_with(vcx, |s, _| s.queued.get()));
}

fn header_tree(pop_out: Option<&str>) -> Arc<ViewTree> {
    let item = |id: &str, danger: bool, disabled: bool, note: Option<&str>| MenuItem {
        id: id.into(),
        label: id.into(),
        icon: None,
        danger,
        disabled,
        note: note.map(str::to_string),
        separator_before: danger,
    };
    Arc::new(ViewTree {
        nodes: vec![node(None, None, NodeKind::Column)],
        header: Some(HeaderSpec {
            badge: None,
            subtitle: Vec::new(),
            actions: vec![HeaderAction {
                id: "approve".into(),
                label: "Approve".into(),
                icon: None,
                look: ButtonLook::Primary,
                disabled: false,
                icon_only: false,
            }],
            menu: vec![
                item("merge", false, true, Some("Checks are failing")),
                item("close", true, false, None),
            ],
            pop_out: pop_out.map(str::to_string),
        }),
    })
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn open_menu(vcx: &mut VisualTestContext) {
    click(vcx, "ph-more");
    draw(vcx);
    draw(vcx);
}

#[gpui::test]
fn header_action_click_sends_click(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(header_tree(None), cx));
    vcx.run_until_parked();
    click(vcx, "ph-action-approve");
    assert_eq!(
        *events.borrow(),
        [PluginPanelEvent::View(ViewEvent::Click("approve".into()))]
    );
}

#[gpui::test]
fn disabled_menu_item_sends_nothing(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(header_tree(None), cx));
    vcx.run_until_parked();
    open_menu(vcx);
    assert!(vcx.debug_bounds("ph-menu-merge").is_some());
    click(vcx, "ph-menu-merge");
    draw(vcx);
    assert!(events.borrow().is_empty());
    // The menu stays open: nothing was chosen.
    assert!(vcx.debug_bounds("ph-menu-merge").is_some());
}

#[gpui::test]
fn pop_out_override_sends_click_not_window(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(header_tree(Some("open-web")), cx));
    vcx.run_until_parked();
    click(vcx, "plugin-panel-pop-out");
    assert_eq!(
        *events.borrow(),
        [PluginPanelEvent::View(ViewEvent::Click("open-web".into()))]
    );
}

#[gpui::test]
fn menu_closes_on_select(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(header_tree(None), cx));
    vcx.run_until_parked();
    open_menu(vcx);
    click(vcx, "ph-menu-close");
    draw(vcx);
    assert_eq!(
        *events.borrow(),
        [PluginPanelEvent::View(ViewEvent::Click("close".into()))]
    );
    assert!(vcx.debug_bounds("ph-menu-close").is_none());
}

fn entry(label: &str, depth: u16, expandable: bool, checked: Option<bool>) -> TreeEntry {
    TreeEntry {
        label: label.into(),
        depth,
        expandable,
        expanded: expandable,
        selected: false,
        checked,
        note: None,
    }
}

fn file_tree(entries: Vec<TreeEntry>) -> Arc<ViewTree> {
    tree(vec![node(
        Some("t"),
        None,
        NodeKind::Tree(TreeBlock {
            entries,
            filter: None,
        }),
    )])
}

#[gpui::test]
fn tree_check_sends_check(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        file_tree(vec![
            entry("src/", 0, true, None),
            entry("a.rs", 1, false, Some(false)),
        ]),
    );
    click(vcx, "pv-t-check-1");
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Check {
            node: "t".into(),
            index: 1,
            checked: true
        }]
    );
    events.borrow_mut().clear();
    click(vcx, "pv-t-entry-1");
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Select {
            node: "t".into(),
            index: 1
        }],
        "a file row selects, the box checks"
    );
}

#[gpui::test]
fn tree_folder_click_collapses_locally(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        file_tree(vec![
            entry("src/", 0, true, None),
            entry("a.rs", 1, false, None),
        ]),
    );
    assert!(vcx.debug_bounds("pv-t-entry-1").is_some());
    click(vcx, "pv-t-entry-0");
    assert!(events.borrow().is_empty(), "collapsing tells nobody");
    assert!(vcx.debug_bounds("pv-t-entry-1").is_none());
    click(vcx, "pv-t-entry-0");
    assert!(vcx.debug_bounds("pv-t-entry-1").is_some());
}

#[gpui::test]
fn resize_handle_keyboard_steps(cx: &mut TestAppContext) {
    let (_view, _events, vcx) = host(
        cx,
        tree(vec![
            node(
                Some("s"),
                None,
                NodeKind::Split(SplitBlock {
                    side_start: false,
                    resizable: true,
                }),
            ),
            node(None, Some(0), plain("Main")),
            node(None, Some(0), plain("Side")),
        ]),
    );
    let x = |vcx: &mut VisualTestContext| {
        vcx.debug_bounds("pv-s-resize")
            .expect("the handle is drawn")
            .origin
            .x
    };
    let before = x(vcx);
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("right");
    vcx.run_until_parked();
    // The side pane sits at the end, so a step right narrows it by SPACE_6.
    assert_eq!(x(vcx), before + themes::metrics::SPACE_6);
    vcx.simulate_keystrokes("left left");
    vcx.run_until_parked();
    assert_eq!(x(vcx), before - themes::metrics::SPACE_6);
}

fn diff_node(id: &str, split: bool, title: Option<&str>, viewed: Option<bool>) -> Node {
    let line = |kind, text: &str| DiffLine {
        kind,
        text: text.into(),
    };
    node(
        Some(id),
        None,
        NodeKind::Diff(DiffBlock {
            split,
            title: title.map(str::to_string),
            viewed,
            hunks: vec![DiffHunk {
                header: "@@ -1,2 +1,2 @@".into(),
                lines: vec![
                    line(DiffLineKind::Context, "keep"),
                    line(DiffLineKind::Removed, "old"),
                    line(DiffLineKind::Added, "new"),
                ],
                notes: Vec::new(),
                hidden_before: 0,
            }],
        }),
    )
}

#[gpui::test]
fn split_flag_draws_two_columns(cx: &mut TestAppContext) {
    let (_view, _events, vcx) = host(cx, tree(vec![diff_node("d", true, None, None)]));
    let split = vcx.debug_bounds("pv-d-split").expect("the split frame");
    let old = vcx.debug_bounds("pv-d-split-old").expect("old column");
    let new = vcx.debug_bounds("pv-d-split-new").expect("new column");
    assert!((old.size.width - new.size.width).abs() < gpui::px(2.0));
    assert!(new.left() >= old.right());
    assert!(old.size.width < split.size.width);
    let (_view, _events, vcx) = host(cx, tree(vec![diff_node("d", false, None, None)]));
    assert!(vcx.debug_bounds("pv-d-split").is_none());
}

#[gpui::test]
fn viewed_box_sends_change(cx: &mut TestAppContext) {
    let (_view, events, vcx) = host(
        cx,
        tree(vec![diff_node("d", false, Some("src/a.rs"), Some(false))]),
    );
    assert!(vcx.debug_bounds("pv-d-hunks").is_some());
    click(vcx, "pv-d-viewed");
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Change {
            node: "d".into(),
            value: FieldValue::Toggle(true)
        }]
    );
    // Checked collapses the hunks, and the head stays.
    assert!(vcx.debug_bounds("pv-d-hunks").is_none());
    assert!(vcx.debug_bounds("pv-d-head").is_some());
}

#[gpui::test]
fn trailing_tab_child_is_in_tab_row(cx: &mut TestAppContext) {
    let (_view, _events, vcx) = host(
        cx,
        tree(vec![
            node(
                Some("tabs"),
                None,
                NodeKind::Tabs(vec!["One".into(), "Two".into()]),
            ),
            node(Some("one"), Some(0), plain("First body")),
            node(Some("two"), Some(0), plain("Second body")),
            node(Some("ctl"), Some(0), button("Unified", false)),
        ]),
    );
    let tab0 = vcx.debug_bounds("pv-tabs-tab-0").expect("first tab");
    let tab1 = vcx.debug_bounds("pv-tabs-tab-1").expect("second tab");
    let ctl = vcx.debug_bounds("pv-ctl").expect("the trailing control");
    let body = vcx.debug_bounds("pv-one").expect("the selected body");
    assert!(ctl.left() >= tab1.right());
    assert!(ctl.center().y >= tab0.top() && ctl.center().y <= tab0.bottom());
    assert!(body.top() >= tab0.bottom());
    click(vcx, "pv-tabs-tab-1");
    assert!(vcx.debug_bounds("pv-ctl").is_some());
    assert!(vcx.debug_bounds("pv-two").is_some());
}

fn split_tree() -> Arc<ViewTree> {
    tree(vec![
        node(
            Some("s"),
            None,
            NodeKind::Split(SplitBlock {
                side_start: false,
                resizable: true,
            }),
        ),
        node(None, Some(0), plain("Main")),
        node(None, Some(0), plain("Side")),
    ])
}

#[gpui::test]
fn a_split_in_a_narrow_container_stacks_in_a_wide_window(cx: &mut TestAppContext) {
    // The window is wider than the stack width; the panel is not.
    let (_view, _events, vcx) = host_sized(cx, split_tree(), Some(gpui::px(500.0)));
    assert!(
        vcx.debug_bounds("pv-s-resize").is_none(),
        "a split in a narrow container is stacked, with no handle"
    );
    let (_view, _events, vcx) = host_sized(cx, split_tree(), None);
    assert!(vcx.debug_bounds("pv-s-resize").is_some());
}

#[gpui::test]
fn a_stacked_split_puts_a_start_side_pane_on_top(cx: &mut TestAppContext) {
    let split = |side_start: bool| {
        tree(vec![
            node(
                Some("s"),
                None,
                NodeKind::Split(SplitBlock {
                    side_start,
                    resizable: true,
                }),
            ),
            node(Some("main"), Some(0), plain("Main")),
            node(Some("side"), Some(0), plain("Side")),
        ])
    };
    for side_start in [true, false] {
        let (_view, _events, vcx) = host_sized(cx, split(side_start), Some(gpui::px(500.0)));
        let main = vcx.debug_bounds("pv-main").expect("main pane");
        let side = vcx.debug_bounds("pv-side").expect("side pane");
        assert_eq!(
            side.top() < main.top(),
            side_start,
            "side_start {side_start}"
        );
    }
}

#[gpui::test]
fn a_collapsed_folder_stays_collapsed_when_the_plugin_adds_entries_above(cx: &mut TestAppContext) {
    let (view, _events, vcx) = host(
        cx,
        file_tree(vec![
            entry("src/", 0, true, None),
            entry("a.rs", 1, false, None),
        ]),
    );
    click(vcx, "pv-t-entry-0");
    assert!(vcx.debug_bounds("pv-t-entry-1").is_none());
    view.update(vcx, |h, cx| {
        h.tree = file_tree(vec![
            entry("README.md", 0, false, None),
            entry("src/", 0, true, None),
            entry("a.rs", 1, false, None),
        ]);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("pv-t-entry-1").is_some(), "src/ is drawn");
    assert!(
        vcx.debug_bounds("pv-t-entry-2").is_none(),
        "the folder is still collapsed"
    );
}

#[gpui::test]
fn dragging_one_handle_leaves_other_splits_alone(cx: &mut TestAppContext) {
    let split = |id: &str| {
        node(
            Some(id),
            Some(0),
            NodeKind::Split(SplitBlock {
                side_start: false,
                resizable: true,
            }),
        )
    };
    let (_view, _events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            split("a"),
            node(None, Some(1), plain("Main")),
            node(None, Some(1), plain("Side")),
            split("b"),
            node(None, Some(4), plain("Main")),
            node(None, Some(4), plain("Side")),
        ]),
    );
    let x = |vcx: &mut VisualTestContext, sel: &'static str| {
        vcx.debug_bounds(sel).expect("the handle is drawn").origin.x
    };
    let (a0, b0) = (x(vcx, "pv-a-resize"), x(vcx, "pv-b-resize"));
    let from = vcx.debug_bounds("pv-a-resize").unwrap().center();
    let to = gpui::point(from.x - gpui::px(40.0), from.y);
    vcx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    for step in 1..=4 {
        let at = gpui::point(from.x - gpui::px(10.0 * step as f32), from.y);
        vcx.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::none());
    }
    vcx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
    vcx.run_until_parked();
    // The side pane is at the end: dragging left widens it by 40px.
    let moved = a0 - x(vcx, "pv-a-resize");
    assert!(
        moved >= gpui::px(30.0) && moved <= gpui::px(40.0),
        "{moved:?}"
    );
    assert_eq!(x(vcx, "pv-b-resize"), b0, "the other split did not move");
}

fn crowded_header(icon_only_without_icon: bool) -> Arc<ViewTree> {
    let action = |id: &str, label: &str| HeaderAction {
        id: id.into(),
        label: label.into(),
        icon: None,
        look: ButtonLook::Default,
        disabled: false,
        icon_only: icon_only_without_icon,
    };
    Arc::new(ViewTree {
        nodes: vec![node(None, None, NodeKind::Column)],
        header: Some(HeaderSpec {
            badge: None,
            subtitle: Vec::new(),
            actions: vec![
                action("a", "Request changes on this pull request"),
                action("b", "Approve and merge when the checks pass"),
                action("c", "Close without merging this one"),
            ],
            menu: Vec::new(),
            pop_out: None,
        }),
    })
}

#[gpui::test]
fn many_labelled_header_actions_do_not_starve_the_title(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    vcx.simulate_resize(gpui::size(gpui::px(520.0), gpui::px(600.0)));
    view.update(vcx, |p, cx| p.set_tree(crowded_header(false), cx));
    vcx.run_until_parked();
    let header = vcx.debug_bounds("plugin-panel-header").expect("drawn");
    let title = vcx.debug_bounds("plugin-panel-title").expect("drawn");
    assert!(
        title.size.width >= header.size.width * 0.2,
        "the title keeps room: {:?} of {:?}",
        title.size.width,
        header.size.width
    );
}

fn two_actions_header() -> Arc<ViewTree> {
    let action = |id: &str, label: &str| HeaderAction {
        id: id.into(),
        label: label.into(),
        icon: None,
        look: ButtonLook::Default,
        disabled: false,
        icon_only: false,
    };
    let icon = |id: &str, name: &str| HeaderAction {
        id: id.into(),
        label: id.into(),
        icon: Some(name.into()),
        look: ButtonLook::Ghost,
        disabled: false,
        icon_only: true,
    };
    Arc::new(ViewTree {
        nodes: vec![node(None, None, NodeKind::Column)],
        header: Some(HeaderSpec {
            badge: None,
            subtitle: Vec::new(),
            actions: vec![
                icon("copy", "link"),
                icon("open", "external"),
                icon("back", "panel-right"),
                action("a", "Request changes"),
                action("b", "Approve"),
            ],
            menu: vec![MenuItem {
                id: "merge".into(),
                label: "Merge".into(),
                icon: None,
                danger: false,
                disabled: false,
                note: None,
                separator_before: false,
            }],
            pop_out: None,
        }),
    })
}

#[gpui::test]
fn labelled_header_actions_keep_their_whole_label_when_there_is_room(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    let mut widths = Vec::new();
    for w in [2400.0, 1200.0] {
        vcx.simulate_resize(gpui::size(gpui::px(w), gpui::px(600.0)));
        view.update(vcx, |p, cx| p.set_tree(two_actions_header(), cx));
        vcx.run_until_parked();
        widths.push((
            vcx.debug_bounds("ph-action-a").expect("drawn").size.width,
            vcx.debug_bounds("ph-action-b").expect("drawn").size.width,
        ));
    }
    assert_eq!(widths[0], widths[1], "no truncation at 1200 px: {widths:?}");
}

#[gpui::test]
fn labelled_header_actions_stack_whole_in_a_narrow_window(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| {
        p.set_window_chrome(
            Some(components::plugin_panel::WindowChrome {
                workspace: "Example Workspace".into(),
                lights: true,
            }),
            cx,
        );
        p.set_tree(two_actions_header(), cx);
    });
    let mut wide = None;
    for width in [1200.0, 900.0, 800.0, 720.0, 680.0, 480.0] {
        vcx.simulate_resize(gpui::size(gpui::px(width), gpui::px(600.0)));
        vcx.run_until_parked();
        let request = vcx.debug_bounds("ph-action-a").expect("Request changes");
        let approve = vcx.debug_bounds("ph-action-b").expect("Approve");
        let widths = (request.size.width, approve.size.width);
        if let Some(wide) = wide {
            assert_eq!(wide, widths, "whole labels at {width}px");
            // Between these the panel may keep them beside the title.
            if width > 680.0 {
                continue;
            }
            let refresh = vcx.debug_bounds("plugin-panel-refresh").expect("Refresh");
            assert!(
                request.top() >= refresh.bottom(),
                "actions take their own row at {width}px"
            );
        } else {
            wide = Some(widths);
        }
    }
}

/// A panel docked at a width of its own, in a window wider than it.
struct Docked {
    panel: Entity<PluginPanel>,
    width: f32,
}

impl Render for Docked {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(gpui::px(self.width))
            .h_full()
            .child(self.panel.clone())
    }
}

#[gpui::test]
fn labelled_header_actions_stay_whole_in_a_narrow_docked_panel(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (host, vcx) = cx.add_window_view(|_, cx| Docked {
        panel: cx.new(|cx| {
            let mut panel = PluginPanel::new(
                "panel-1".into(),
                "Link previewer".into(),
                "#385 A pull request".into(),
                cx,
            );
            panel.set_tree(two_actions_header(), cx);
            panel
        }),
        width: 1200.0,
    });
    vcx.simulate_resize(gpui::size(gpui::px(1200.0), gpui::px(600.0)));
    vcx.run_until_parked();
    let widths = |vcx: &mut VisualTestContext| {
        (
            vcx.debug_bounds("ph-action-a")
                .expect("Request changes")
                .size
                .width,
            vcx.debug_bounds("ph-action-b").expect("Approve").size.width,
        )
    };
    let wide = widths(vcx);
    for width in [480.0, 360.0] {
        host.update(vcx, |host, cx| {
            host.width = width;
            cx.notify();
        });
        vcx.run_until_parked();
        assert_eq!(wide, widths(vcx), "whole labels in a {width}px panel");
        let header = vcx.debug_bounds("plugin-panel-header").expect("Header");
        for button in ["ph-action-a", "ph-action-b", "plugin-panel-close"] {
            let bounds = vcx.debug_bounds(button).expect(button);
            assert!(
                bounds.right() <= header.right(),
                "{button} is inside a {width}px panel"
            );
        }
    }
}

#[gpui::test]
fn header_actions_keep_names_and_keyboard_access_in_both_layouts(cx: &mut TestAppContext) {
    let (view, events, vcx) = panel(cx);
    view.update(vcx, |p, cx| {
        p.set_window_chrome(
            Some(components::plugin_panel::WindowChrome {
                workspace: "Example Workspace".into(),
                lights: true,
            }),
            cx,
        );
        p.set_tree(two_actions_header(), cx);
    });
    for width in [1200.0, 480.0] {
        vcx.simulate_resize(gpui::size(gpui::px(width), gpui::px(600.0)));
        vcx.run_until_parked();
        let nodes = crate::common::a11y_nodes(vcx);
        for label in ["Request changes", "Approve"] {
            assert!(
                crate::common::has_node(&nodes, "Button", label),
                "no button {label:?} at {width}px in {nodes:?}"
            );
        }
        events.borrow_mut().clear();
        vcx.update(|window, cx| {
            let focus = gpui::Focusable::focus_handle(view.read(cx), cx);
            window.focus(&focus, cx);
            // Permissions, Refresh, the three icon actions, then Request changes.
            for _ in 0..6 {
                window.focus_next(cx);
            }
        });
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        vcx.update(|window, cx| window.focus_next(cx));
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        assert_eq!(
            *events.borrow(),
            [
                PluginPanelEvent::View(ViewEvent::Click("a".into())),
                PluginPanelEvent::View(ViewEvent::Click("b".into())),
            ],
            "Tab reaches both actions at {width}px"
        );
    }
}

#[gpui::test]
fn an_icon_only_action_without_an_icon_shows_its_label(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    view.update(vcx, |p, cx| p.set_tree(crowded_header(true), cx));
    vcx.run_until_parked();
    let wide = vcx.debug_bounds("ph-action-a").expect("drawn");
    assert!(
        wide.size.width > themes::metrics::LAYOUT_TITLEBAR_BUTTON * 2.0,
        "a text button, not a 28px icon button: {:?}",
        wide.size.width
    );
}

fn past_spinner_delay(vcx: &mut VisualTestContext) {
    vcx.executor().advance_clock(
        themes::metrics::DURATION_SPINNER_DELAY + std::time::Duration::from_millis(1),
    );
    vcx.run_until_parked();
}

#[gpui::test]
fn a_panel_whose_first_view_is_fast_never_draws_the_spinner(cx: &mut TestAppContext) {
    let (view, _events, vcx) = panel(cx);
    vcx.executor()
        .advance_clock(std::time::Duration::from_millis(40));
    view.update(vcx, |p, cx| p.set_tree(card_tree(), cx));
    vcx.run_until_parked();
    past_spinner_delay(vcx);
    assert!(vcx.debug_bounds("spinner-glyph").is_none());
}

#[gpui::test]
fn a_loading_preview_has_a_spinner_beside_the_skeleton_until_it_is_ready(cx: &mut TestAppContext) {
    let (src, _view, vcx) = timeline(
        cx,
        vec![("2000.000001", preview("view-1", LinkPreviewState::Loading))],
    );
    assert!(vcx.debug_bounds("link-preview-loading").is_some());
    assert!(vcx.debug_bounds("pv-skeleton").is_some(), "the bars stay");
    assert!(vcx.debug_bounds("spinner-glyph").is_none(), "not yet");
    past_spinner_delay(vcx);
    let glyph = vcx.debug_bounds("spinner-glyph").expect("spinner");
    assert_eq!(glyph.size.width, themes::metrics::ICON_SIZE_SM);
    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Ready(card_tree());
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("spinner-glyph").is_none());
}

#[gpui::test]
fn a_preview_that_fails_fast_never_draws_the_spinner(cx: &mut TestAppContext) {
    let (src, _view, vcx) = timeline(
        cx,
        vec![("2000.000001", preview("view-1", LinkPreviewState::Loading))],
    );
    src.update(vcx, |s, cx| {
        s.previews[0].1.state = LinkPreviewState::Failed("nope".into());
        cx.notify();
    });
    vcx.run_until_parked();
    past_spinner_delay(vcx);
    assert!(vcx.debug_bounds("spinner-glyph").is_none());
    assert!(vcx.debug_bounds("link-preview-failed").is_some());
}

#[gpui::test]
fn a_spinner_node_is_the_animated_spinner(cx: &mut TestAppContext) {
    let (_h, _events, vcx) = host(cx, tree(vec![node(Some("busy"), None, NodeKind::Spinner)]));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("spinner").is_some());
    past_spinner_delay(vcx);
    assert!(vcx.debug_bounds("spinner-glyph").is_some());
}

#[test]
fn a_diff_is_coloured_by_the_language_of_its_title_path() {
    use components::snippet::DiffHighlighter;
    use components::snippet_highlight::Class;
    let line = "let x = 1;";
    let rust = DiffHighlighter::new(Some("crates/core/domain/src/a.rs"));
    assert!(rust.row().spans(line).contains(&(0..3, Class::Keyword)));
    for plain in [None, Some("notes"), Some("a.unknown")] {
        assert!(DiffHighlighter::new(plain).row().spans(line).is_empty());
    }
}

#[test]
fn a_diff_colours_at_most_the_capped_number_of_rows() {
    use components::snippet::{DiffHighlighter, MAX_LINES};
    let rust = DiffHighlighter::new(Some("a.rs"));
    for _ in 0..MAX_LINES {
        // A split row colours both of its sides and counts once.
        let row = rust.row();
        assert!(!row.spans("let x = 1;").is_empty());
        assert!(!row.spans("let y = 2;").is_empty());
    }
    assert!(rust.row().spans("let x = 1;").is_empty());
}

#[gpui::test]
fn a_selectable_row_is_a_button_named_by_its_text(cx: &mut TestAppContext) {
    let list = NodeKind::List(client_plugin_view::ListBlock {
        selectable: true,
        load_more: false,
    });
    let (_view, _events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("card"), Some(0), list),
            node(None, Some(1), NodeKind::Column),
            node(
                None,
                Some(2),
                NodeKind::Caption("northwind/parla · #385".into()),
            ),
            node(None, Some(2), NodeKind::Heading("Brand themes".into())),
            node(None, Some(2), plain("jweber wants to merge")),
        ]),
    );
    let nodes = crate::common::a11y_nodes(vcx);
    let name = "northwind/parla · #385, Brand themes, jweber wants to merge";
    assert!(
        crate::common::has_node(&nodes, "Button", name),
        "no button named {name:?} in {nodes:?}"
    );
}

#[gpui::test]
fn a_selectable_row_is_reached_and_opened_with_the_keyboard(cx: &mut TestAppContext) {
    let list = NodeKind::List(client_plugin_view::ListBlock {
        selectable: true,
        load_more: false,
    });
    let (_view, events, vcx) = host(
        cx,
        tree(vec![
            node(None, None, NodeKind::Column),
            node(Some("card"), Some(0), list),
            node(None, Some(1), plain("Brand themes")),
        ]),
    );
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        *events.borrow(),
        [ViewEvent::Select {
            node: "card".into(),
            index: 0
        }]
    );
}

#[gpui::test]
fn a_tree_row_holds_the_line_box_of_its_text(cx: &mut TestAppContext) {
    let (_view, _events, vcx) = host(cx, file_tree(vec![entry("src/", 0, true, None)]));
    vcx.update(|_, cx| crate::common::apply_theme(cx, r#""font.size.xs": 18"#));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let row = vcx.debug_bounds("pv-tree-row-0").expect("row");
    assert_eq!(row.size.height, gpui::px(29.0));
}

/// A plugin with nothing to show for a link answers an empty tree: no card is
/// drawn and the workspace's own preview of the link stays.
#[gpui::test]
fn an_empty_preview_draws_no_card(cx: &mut TestAppContext) {
    let (_src, view, vcx) = timeline_with_card(
        cx,
        vec![(
            "2000.000001",
            preview(
                "view-1",
                LinkPreviewState::Ready(tree(vec![node(None, None, NodeKind::Column)])),
            ),
        )],
        Some(PREVIEWED),
    );
    assert!(vcx.debug_bounds("link-preview-view-1").is_none());
    assert!(vcx.debug_bounds("link-preview-url").is_none());
    assert!(vcx.debug_bounds("rich-card").is_some());
    assert_eq!(view.read_with(vcx, |t, _| t.preview_views()), 0);
}

/// `/collapse` holds back a plugin card until "Show previews"; a plugin preview
/// that draws nothing offers no such row.
#[gpui::test]
fn collapse_holds_back_a_plugin_card_and_ignores_an_empty_one(cx: &mut TestAppContext) {
    let empty = LinkPreviewState::Ready(tree(vec![node(None, None, NodeKind::Column)]));
    let (src, _view, vcx) = timeline(cx, vec![("2000.000001", preview("view-1", empty))]);
    src.update(vcx, |s, cx| {
        s.collapsed = true;
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("timeline-show-previews").is_none());

    src.update(vcx, |s, cx| {
        let card = preview("view-1", LinkPreviewState::Ready(card_tree()));
        s.previews = vec![("2000.000001".to_string(), card)];
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("link-preview-view-1").is_none());
    let show = vcx.debug_bounds("timeline-show-previews").expect("the row");
    vcx.simulate_click(show.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("link-preview-view-1").is_some());
}

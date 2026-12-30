//! Selecting the text of a message with the mouse and copying it.

use crate::common;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use client_plugin_view::{Node, NodeKind, ViewTree};
use components::plugin_view::LinkGate;
use components::text_input::Copy;
use components::timeline::{LinkPreview, LinkPreviewState};
use components::{MessageAction, OpenActions, Timeline, TimelineEvent, TimelineSource};
use domain::test_support::{cid, member, msg, ts, uid};
use domain::{
    Block, CallCard, CallKind, Capabilities, Card, ContentParser, ContextItem, Control,
    ControlKind, ControlRef, ConversationId, CustomEmoji, EmojiRef, HistoryPage, ImageRef, Inline,
    Input, ListStyle, Member, Message, MessageId, MessageWindow, ProviderEvent, RichText, Style,
    UserId, WorkspaceState, reduce,
};
use gpui::{
    App, AppContext as _, Bounds, Entity, InputEvent as _, KeyBinding, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollDelta, ScrollEvent,
    TestAppContext, VisualTestContext, point, px,
};
use settings::{Clock, WorkspaceKey};

const TS: &str = "1000.000001";
const BODY: &str = "timeline-row-1000.000001";
const OTHER: &str = "timeline-row-2000.000001";
const LAST: &str = "timeline-row-3000.000001";
const LINK: &str = "https://docs.example/a";

struct Src {
    state: WorkspaceState,
    caps: Capabilities,
    me: UserId,
    collapsed: bool,
    previews: Vec<LinkPreview>,
    /// What the live controls sent.
    pressed: Vec<Input>,
}

fn text(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style::default(),
    }
}

fn paragraph(s: &str) -> Block {
    Block::Paragraph(vec![text(s)])
}

fn items(texts: &[&str]) -> Vec<Vec<Inline>> {
    let item = |t: &&str| match *t {
        "" => Vec::new(),
        t => vec![text(t)],
    };
    texts.iter().map(item).collect()
}

fn list(style: ListStyle, texts: &[&str]) -> Block {
    Block::List {
        style,
        indent: 0,
        items: items(texts),
    }
}

fn table(rows: &[&[&str]]) -> Block {
    Block::Table {
        controls: Vec::new(),
        header: false,
        rows: rows.iter().map(|r| items(r)).collect(),
    }
}

fn card(title: Option<Inline>, body: Vec<Block>, fields: &[(&str, &str)]) -> Block {
    Block::Card(Card {
        color: None,
        author: None,
        title,
        body,
        fields: fields
            .iter()
            .map(|(k, v)| (Arc::from(*k), items(&[*v]).remove(0)))
            .collect(),
        image: None,
        thumb: None,
        footer: None,
    })
}

fn icon() -> ContextItem {
    ContextItem::Image {
        source: ImageRef::Web("https://img.example/i.png".into()),
        alt: "icon".into(),
    }
}

fn button(action: bool) -> Block {
    let action = action.then(|| {
        Arc::new(ControlRef {
            action_id: "approve".into(),
            block_id: "b".into(),
            payload: "{}".into(),
            container: "{}".into(),
        })
    });
    Block::Actions(vec![Control {
        action,
        ..Control::inert("Approve", ControlKind::Button)
    }])
}

/// Messages with an empty part or an image among their texts, and what a copy
/// of all of each reads as.
const GAPS: &[(&str, &str)] = &[
    ("table: last cell of a row", "a\t\nc\td"),
    ("table: first cell", "\tb\nc\td"),
    ("table: last cell", "a\tb\nc\t"),
    ("footer: image first", "intro\nbuild bot"),
    ("footer: image last", "build bot\nafter"),
    ("footer: empty text first", "intro\nbuild bot"),
    ("fields: empty value", "Owner: \nState: open"),
    (
        "list: empty item",
        "\u{2022} one\n\u{2022} \n\u{2022} two\n\u{2022} ",
    ),
    ("check: empty item", "[x] one\n[x] \n[x] two\n[x] "),
    ("section: empty field", "one\ntwo"),
    ("empty paragraph", "one\ntwo"),
    ("code: blank last line", "a\n\nafter"),
];

fn gaps(name: &str) -> Option<Vec<Block>> {
    let bot = || ContextItem::Text(vec![text("build bot")]);
    Some(match name {
        "table: last cell of a row" => vec![table(&[&["a", ""], &["c", "d"]])],
        "table: first cell" => vec![table(&[&["", "b"], &["c", "d"]])],
        "table: last cell" => vec![table(&[&["a", "b"], &["c", ""]])],
        "table: cell button" => {
            let Block::Table { header, rows, .. } = table(&[&["a", "Go"], &["c", "d"]]) else {
                unreachable!()
            };
            let control = domain::CellControl {
                row: 0,
                cell: 1,
                control: domain::Control::inert("Go", ControlKind::Button),
            };
            vec![Block::Table {
                header,
                rows,
                controls: vec![control],
            }]
        }
        "footer: image first" => {
            vec![paragraph("intro"), Block::Context(vec![icon(), bot()])]
        }
        "footer: image last" => {
            vec![Block::Context(vec![bot(), icon()]), paragraph("after")]
        }
        "footer: empty text first" => vec![
            paragraph("intro"),
            Block::Context(vec![ContextItem::Text(Vec::new()), bot()]),
        ],
        "fields: empty value" => {
            vec![card(None, Vec::new(), &[("Owner", ""), ("State", "open")])]
        }
        "list: empty item" => vec![list(ListStyle::Bullet, &["one", "", "two", ""])],
        "check: empty item" => vec![list(
            ListStyle::Check { checked: true },
            &["one", "", "two", ""],
        )],
        "section: empty field" => vec![Block::Section {
            text: Vec::new(),
            fields: items(&["one", "", "two"]),
            accessory: None,
        }],
        "empty paragraph" => vec![
            paragraph("one"),
            Block::Paragraph(Vec::new()),
            paragraph("two"),
        ],
        "code: blank last line" => vec![
            Block::Code {
                lang: None,
                text: "a\n\n".into(),
                links: Default::default(),
            },
            paragraph("after"),
        ],
        _ => return None,
    })
}

/// Turns the name of a message into its blocks.
struct Parser;

impl ContentParser for Parser {
    fn parse(&self, m: &Message) -> RichText {
        let blocks = match &*m.text {
            "styled" => vec![Block::Paragraph(vec![
                text("run "),
                Inline::Code("cargo build".into()),
                text(" in "),
                Inline::Text {
                    text: "bold".into(),
                    style: Style {
                        bold: true,
                        ..Default::default()
                    },
                },
                text(" for "),
                Inline::User {
                    id: uid("u2"),
                    label: None,
                },
            ])],
            "blocks" => vec![
                paragraph("intro"),
                Block::Code {
                    lang: None,
                    text: "let a = 1;\n\nlet b = 2;".into(),
                    links: Default::default(),
                },
                Block::Quote(vec![paragraph("quoted")]),
                Block::List {
                    style: ListStyle::Bullet,
                    indent: 0,
                    items: vec![vec![text("one")], vec![text("two")]],
                },
            ],
            "link" => vec![Block::Paragraph(vec![Inline::Link {
                url: LINK.into(),
                label: Some("the documentation".into()),
                style: Style::default(),
            }])],
            "two links" => vec![Block::Paragraph(vec![
                Inline::Link {
                    url: LINK.into(),
                    label: Some("first documentation".into()),
                    style: Style::default(),
                },
                text(" and "),
                Inline::Link {
                    url: "https://other.example/b".into(),
                    label: Some("second documentation".into()),
                    style: Style::default(),
                },
            ])],
            "email" => vec![Block::Paragraph(vec![Inline::Link {
                url: "mailto:release%40example.test?subject=Notes".into(),
                label: Some("the release contact".into()),
                style: Style::default(),
            }])],
            "quoted link" => vec![Block::Quote(vec![Block::Paragraph(vec![Inline::Link {
                url: LINK.into(),
                label: Some("quoted documentation".into()),
                style: Style::default(),
            }])])],
            "list link" => vec![Block::List {
                style: ListStyle::Bullet,
                indent: 0,
                items: vec![vec![Inline::Link {
                    url: LINK.into(),
                    label: Some("listed documentation".into()),
                    style: Style::default(),
                }]],
            }],
            "table link" => vec![Block::Table {
                controls: Vec::new(),
                header: false,
                rows: vec![vec![vec![Inline::Link {
                    url: LINK.into(),
                    label: Some("tabled documentation".into()),
                    style: Style::default(),
                }]]],
            }],
            "app link" => vec![Block::Section {
                text: vec![Block::Paragraph(vec![Inline::Link {
                    url: LINK.into(),
                    label: Some("app documentation".into()),
                    style: Style::default(),
                }])],
                fields: Vec::new(),
                accessory: None,
            }],
            // A card whose link is not in the text.
            "card" => vec![
                paragraph("look"),
                card(
                    Some(Inline::Link {
                        url: LINK.into(),
                        label: Some("Documentation".into()),
                        style: Style::default(),
                    }),
                    vec![paragraph("card body")],
                    &[],
                ),
            ],
            "live control" => vec![paragraph("intro"), button(true)],
            "inert control" => vec![paragraph("intro"), button(false)],
            "call" => vec![
                paragraph("intro"),
                Block::Call(CallCard {
                    kind: CallKind::External {
                        provider: "Meet".into(),
                    },
                    title: None,
                    join_url: Some(LINK.into()),
                    started: Some(1),
                    ended: None,
                    participants: Arc::from([]),
                    created_by: None,
                }),
            ],
            other => match gaps(other) {
                Some(blocks) => blocks,
                None => return RichText::plain(other),
            },
        };
        RichText {
            blocks: Arc::from(blocks),
        }
    }
    fn parse_text(&self, text: &str) -> RichText {
        RichText::plain(text)
    }
}

impl TimelineSource for Src {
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
    fn content(&self) -> Arc<dyn ContentParser> {
        Arc::new(Parser)
    }
    fn previews_collapsed(&self, _: &ConversationId, _: &App) -> bool {
        self.collapsed
    }
    fn link_previews(&self, _: &Message, _: &App) -> Vec<LinkPreview> {
        self.previews.clone()
    }
    fn web_url(&self, _: &MessageId) -> Option<String> {
        Some(LINK.into())
    }
    fn interact(&mut self, input: Input, _: &mut App) {
        self.pressed.push(input);
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        Vec::new()
    }
}

/// A timeline with a message per text, a thousand seconds apart, and the
/// default copy key.
fn timeline<'a>(
    cx: &'a mut TestAppContext,
    texts: &[&str],
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.bind_keys([KeyBinding::new(
            "ctrl-c",
            Copy,
            Some("Timeline && !TextInput"),
        )]);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let messages = texts.iter().enumerate().map(|(i, t)| {
        let mut m = msg("C1", &format!("{}000.000001", i + 1), t);
        m.author = Some(uid("u2"));
        m
    });
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: messages.collect(),
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| Src {
        state,
        caps: Capabilities {
            interactive_controls: true,
            ..Capabilities::default()
        },
        me: uid("u1"),
        collapsed: false,
        previews: Vec::new(),
        pressed: Vec::new(),
    });
    let s2 = src.clone();
    let (t, vcx) = cx.add_window_view(move |_w, cx| Timeline::new(s2, cid("C1"), Clock::H24, cx));
    draw(vcx);
    (src, t, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

/// Where the text of the row `selector` is: beside the avatar, under the line
/// with the author.
fn body(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    let row = vcx.debug_bounds(selector).expect(selector);
    let pad = components::density::message_pad(settings::Density::Compact);
    let header = themes::metrics::font_size_md() * themes::metrics::line_height_message();
    Bounds::from_corners(
        row.origin + point(components::message_row::body_indent(), pad + header),
        row.bottom_right() - point(themes::metrics::SPACE_7, pad),
    )
}

fn start(b: Bounds<Pixels>) -> Point<Pixels> {
    b.origin + point(px(0.0), px(4.0))
}

fn end(b: Bounds<Pixels>) -> Point<Pixels> {
    b.bottom_right() - point(px(1.0), px(4.0))
}

fn drag(vcx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    vcx.simulate_mouse_move(from, None, Modifiers::none());
    vcx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    vcx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    draw(vcx);
    vcx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    draw(vcx);
}

/// Presses `count` times in a row at `at`, as the platform reports it.
fn clicks(vcx: &mut VisualTestContext, at: Point<Pixels>, count: usize) {
    vcx.simulate_mouse_move(at, None, Modifiers::none());
    for click_count in 1..=count {
        vcx.simulate_event(MouseDownEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
            first_mouse: false,
        });
        vcx.simulate_event(MouseUpEvent {
            position: at,
            modifiers: Modifiers::none(),
            button: MouseButton::Left,
            click_count,
        });
    }
    draw(vcx);
}

/// Presses the copy key and returns what it put on the clipboard.
fn copied(vcx: &mut VisualTestContext) -> Option<String> {
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    vcx.simulate_keystrokes("ctrl-c");
    vcx.read_from_clipboard()
        .and_then(|c| c.text())
        .filter(|t| t != "before")
}

/// What "Copy text" in the menu of message `ts` puts on the clipboard.
fn copy_text(vcx: &mut VisualTestContext, t: &Entity<Timeline<Src>>, ts: &str) -> Option<String> {
    let id = msg("C1", ts, "").id;
    vcx.update(|w, cx| t.update(cx, |t, cx| t.run_action(MessageAction::CopyText, id, w, cx)));
    vcx.read_from_clipboard().and_then(|c| c.text())
}

/// The provider changed something: applies `input` and notifies the views.
fn apply(vcx: &mut VisualTestContext, src: &Entity<Src>, input: ProviderEvent) {
    vcx.update(|_, cx| {
        src.update(cx, |s, cx| {
            reduce(&mut s.state, Input::Provider(input));
            cx.notify();
        })
    });
    draw(vcx);
}

/// Scrolls the timeline to its first message.
fn scroll_to_top(vcx: &mut VisualTestContext) {
    let list = vcx.debug_bounds("timeline-list").expect("the list");
    vcx.simulate_event(ScrollEvent {
        position: list.center(),
        delta: ScrollDelta::Pixels(point(px(0.0), px(100_000.0))),
        ..Default::default()
    });
    draw(vcx);
}

/// Text taller than the window.
fn tall() -> String {
    ["line"; 400].join("\n")
}

/// The links the timeline asked to open.
fn opened(vcx: &mut VisualTestContext, t: &Entity<Timeline<Src>>) -> Rc<RefCell<Vec<String>>> {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let l = log.clone();
    vcx.update(|_, cx| {
        t.update(cx, |t, cx| {
            t.set_open_url(Rc::new(move |url, _, _| l.borrow_mut().push(url)));
            cx.notify();
        })
    });
    draw(vcx);
    log
}

fn right_click(vcx: &mut VisualTestContext, at: Point<Pixels>) {
    vcx.simulate_mouse_move(at, None, Modifiers::none());
    vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    draw(vcx);
}

fn right_click_link(vcx: &mut VisualTestContext) {
    let at = start(body(vcx, BODY)) + point(px(20.0), px(0.0));
    right_click(vcx, at);
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx.debug_bounds(selector).expect(selector);
    vcx.simulate_click(b.center(), Modifiers::none());
    draw(vcx);
}

fn copied_toast(vcx: &mut VisualTestContext) -> Vec<String> {
    vcx.update(|w, cx| {
        components::Toasts::host(w, cx)
            .read(cx)
            .visible()
            .iter()
            .map(|t| t.title.to_string())
            .collect()
    })
}

/// Drags from the left to the right of the middle of `b`, all inside it.
fn drag_inside(vcx: &mut VisualTestContext, b: Bounds<Pixels>) {
    let half = point(px(6.0), px(0.0));
    drag(vcx, b.center() - half, b.center() + half);
}

#[gpui::test]
fn dragging_selects_text_and_the_copy_key_copies_it(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["styled"]);
    assert_eq!(copied(vcx), None, "nothing is selected yet");
    let b = body(vcx, BODY);
    drag(vcx, start(b), end(b));
    // Inline code has no backticks and no marks; mentions read as names.
    assert_eq!(
        copied(vcx).as_deref(),
        Some("run cargo build in bold for @Bob")
    );
    // Up and to the left selects the same.
    drag(vcx, end(b), start(b));
    assert_eq!(
        copied(vcx).as_deref(),
        Some("run cargo build in bold for @Bob")
    );
}

#[gpui::test]
fn a_drag_spans_code_quotes_and_lists(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["blocks"]);
    let b = body(vcx, BODY);
    drag(vcx, start(b), end(b));
    assert_eq!(
        copied(vcx).as_deref(),
        Some("intro\nlet a = 1;\n\nlet b = 2;\nquoted\n\u{2022} one\n\u{2022} two")
    );
}

#[gpui::test]
fn a_double_click_selects_a_word_and_a_triple_click_the_paragraph(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["first words\nsecond line"]);
    let at = start(body(vcx, BODY)) + point(px(4.0), px(4.0));
    clicks(vcx, at, 2);
    assert_eq!(copied(vcx).as_deref(), Some("first"));
    clicks(vcx, at, 3);
    assert_eq!(copied(vcx).as_deref(), Some("first words"));
}

/// The edge between two lines belongs to the one above it, and below the last
/// line is the end of the text.
#[gpui::test]
fn a_drag_ends_right_on_and_below_the_edge_of_a_line(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["one\ntwo"]);
    let b = body(vcx, BODY);
    drag(vcx, start(b), point(b.right(), b.center().y));
    assert_eq!(copied(vcx).as_deref(), Some("one"));
    drag(vcx, start(b), b.bottom_left());
    assert_eq!(copied(vcx).as_deref(), Some("one\ntwo"));
}

#[gpui::test]
fn a_selection_stays_in_its_message(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["one", "two"]);
    let (one, two) = (body(vcx, BODY), body(vcx, OTHER));
    drag(vcx, start(one), end(two));
    assert_eq!(copied(vcx).as_deref(), Some("one"));
    // A new one replaces it.
    drag(vcx, start(two), end(two));
    assert_eq!(copied(vcx).as_deref(), Some("two"));
}

#[gpui::test]
fn a_press_or_another_conversation_drops_the_selection(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["one", "two"]);
    let (one, two) = (body(vcx, BODY), body(vcx, OTHER));
    drag(vcx, start(one), end(one));
    assert!(copied(vcx).is_some());
    clicks(vcx, start(two), 1);
    assert_eq!(copied(vcx), None);

    drag(vcx, start(one), end(one));
    assert!(copied(vcx).is_some());
    vcx.update(|_, cx| t.update(cx, |t, cx| t.set_conversation(cid("C2"), cx)));
    draw(vcx);
    assert_eq!(copied(vcx), None);
}

#[gpui::test]
fn a_click_opens_a_link_and_a_drag_over_it_only_selects(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["link"]);
    let b = body(vcx, BODY);
    drag(vcx, start(b), start(b) + point(px(60.0), px(0.0)));
    assert_eq!(vcx.opened_url(), None);
    let part = copied(vcx).expect("part of the link is selected");
    assert!("the documentation".starts_with(&part), "{part:?}");

    clicks(vcx, start(b) + point(px(20.0), px(0.0)), 1);
    assert_eq!(vcx.opened_url().as_deref(), Some(LINK));
}

#[gpui::test]
fn a_link_has_a_context_menu_that_copies_its_address_and_opens_it(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["link"]);
    let log = opened(vcx, &t);
    right_click_link(vcx);
    assert!(vcx.debug_bounds("message-link-menu").is_some());
    assert!(vcx.debug_bounds("message-actions").is_none());
    assert_eq!(common::menu_item_names(vcx), ["Copy link", "Open link"]);

    click(vcx, "message-link-copy");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(LINK)
    );
    assert_eq!(copied_toast(vcx), ["Link copied"]);
    common::settle(vcx);
    assert!(vcx.debug_bounds("message-link-menu").is_none());

    right_click_link(vcx);
    click(vcx, "message-link-open");
    assert_eq!(log.take(), [LINK]);
    common::settle(vcx);
    assert!(vcx.debug_bounds("message-link-menu").is_none());
}

#[gpui::test]
fn an_email_context_menu_copies_only_the_decoded_address(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["email"]);
    right_click_link(vcx);
    assert_eq!(
        common::menu_item_names(vcx),
        ["Copy email address", "Open link"]
    );
    click(vcx, "message-link-copy");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("release@example.test")
    );
    assert_eq!(copied_toast(vcx), ["Email address copied"]);
}

/// Walks the tab stops until Shift+F10 opens a link's menu. These windows have
/// no `Root`, which is what binds Tab in the app.
fn keyboard_link_menu(vcx: &mut VisualTestContext) {
    // A menu just closed is still drawn while it fades.
    common::settle(vcx);
    for _ in 0..20 {
        vcx.update(|w, cx| {
            w.focus_next(cx);
            w.refresh();
        });
        draw(vcx);
        vcx.simulate_keystrokes("shift-f10");
        draw(vcx);
        if vcx.debug_bounds("message-link-menu").is_some() {
            return;
        }
    }
    panic!("no link reached with the keyboard");
}

/// A first key press: the window is used with the keyboard from here on.
fn use_keyboard(vcx: &mut VisualTestContext) {
    vcx.simulate_keystrokes("tab");
    vcx.update(|w, _| w.refresh());
    draw(vcx);
}

#[gpui::test]
fn a_link_context_menu_works_from_the_keyboard_and_a_screen_reader(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["link"]);
    let log = opened(vcx, &t);
    let nodes = common::a11y_nodes(vcx);
    assert!(
        common::has_node(&nodes, "Link", "the documentation"),
        "the link is named: {nodes:?}"
    );
    use_keyboard(vcx);
    keyboard_link_menu(vcx);
    assert_eq!(common::menu_item_names(vcx), ["Copy link", "Open link"]);
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(LINK)
    );
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(log.take(), [LINK], "focus returns to the link");
}

/// What every default keymap binds: Enter is the selected message's actions.
/// The link menu sits inside that context.
fn bind_enter_to_message_actions(vcx: &mut VisualTestContext) {
    vcx.update(|_, cx| {
        cx.bind_keys([KeyBinding::new(
            "enter",
            OpenActions,
            Some("Timeline && !TextInput"),
        )]);
    });
}

#[gpui::test]
fn enter_opens_a_focused_link_under_the_default_keymap(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["link"]);
    let log = opened(vcx, &t);
    bind_enter_to_message_actions(vcx);
    use_keyboard(vcx);
    keyboard_link_menu(vcx);
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(log.take(), [LINK]);
    assert!(vcx.debug_bounds("message-actions").is_none());
}

#[gpui::test]
fn enter_runs_the_copy_row_under_the_default_keymap(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["link"]);
    bind_enter_to_message_actions(vcx);
    use_keyboard(vcx);
    keyboard_link_menu(vcx);
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some(LINK)
    );
    assert!(vcx.debug_bounds("message-actions").is_none());
    common::settle(vcx);
    assert!(vcx.debug_bounds("message-link-menu").is_none());
}

#[gpui::test]
fn enter_runs_the_open_row_under_the_default_keymap(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["link"]);
    let log = opened(vcx, &t);
    bind_enter_to_message_actions(vcx);
    use_keyboard(vcx);
    keyboard_link_menu(vcx);
    vcx.update(|w, cx| w.focus_next(cx));
    draw(vcx);
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(log.take(), [LINK]);
    assert!(vcx.debug_bounds("message-actions").is_none());
    common::settle(vcx);
    assert!(vcx.debug_bounds("message-link-menu").is_none());
}

#[gpui::test]
fn the_keyboard_reaches_each_link_in_a_shared_text_run(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["two links"]);
    let nodes = common::a11y_nodes(vcx);
    for label in ["first documentation", "second documentation"] {
        assert!(common::has_node(&nodes, "Link", label), "{nodes:?}");
    }
    use_keyboard(vcx);
    keyboard_link_menu(vcx);
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    keyboard_link_menu(vcx);
    vcx.simulate_keystrokes("enter");
    draw(vcx);
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://other.example/b")
    );
}

#[gpui::test]
fn tab_enables_keyboard_links_and_shift_f10_opens_their_menu(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["link"]);
    assert!(vcx.debug_bounds("message-link").is_none());
    use_keyboard(vcx);
    assert!(vcx.debug_bounds("message-link").is_some());
    keyboard_link_menu(vcx);
}

#[gpui::test]
fn links_in_rich_message_blocks_have_the_same_context_menu(cx: &mut TestAppContext) {
    for (message, label) in [
        ("quoted link", "quoted documentation"),
        ("list link", "listed documentation"),
        ("app link", "app documentation"),
        ("table link", "tabled documentation"),
        ("card", "Documentation"),
    ] {
        let (_, _, vcx) = timeline(cx, &[message]);
        let nodes = common::a11y_nodes(vcx);
        assert!(
            common::has_node(&nodes, "Link", label),
            "{message}: {nodes:?}"
        );
        let link = vcx.debug_bounds("message-link").expect(message);
        right_click(vcx, link.center());
        assert!(vcx.debug_bounds("message-link-menu").is_some(), "{message}");
        assert_eq!(common::menu_item_names(vcx), ["Copy link", "Open link"]);
        vcx.simulate_keystrokes("escape");
        draw(vcx);
    }
}

#[gpui::test]
fn a_closing_link_menu_fades_and_is_no_menu(cx: &mut TestAppContext) {
    let (_, _t, vcx) = timeline(cx, &["link"]);
    right_click_link(vcx);
    common::settle(vcx);
    vcx.simulate_keystrokes("escape");
    draw(vcx);
    assert!(
        vcx.debug_bounds("message-link-menu").is_some(),
        "still fading"
    );
    assert!(common::menu_item_names(vcx).is_empty(), "leaving");
    common::settle(vcx);
    assert!(vcx.debug_bounds("message-link-menu").is_none());
}

#[gpui::test]
fn a_drag_is_not_a_click_on_the_row(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["some words here"]);
    let log = Rc::new(RefCell::new(0));
    let l = log.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&t, move |_, _: &TimelineEvent, _| *l.borrow_mut() += 1)
            .detach()
    });
    let b = body(vcx, BODY);
    drag(vcx, start(b), start(b) + point(px(40.0), px(0.0)));
    assert!(t.read_with(vcx, |t, _| t.selected().is_none()));
    assert_eq!(*log.borrow(), 0);
    clicks(vcx, start(b), 1);
    assert!(t.read_with(vcx, |t, _| t.selected().is_some()));
}

#[gpui::test]
fn the_menu_copies_the_whole_message(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["styled", "blocks"]);
    let mut copy = |ts: &str| {
        let id = msg("C1", ts, "").id;
        assert!(
            t.read_with(vcx, |t, cx| t.actions(&id, cx))
                .contains(&MessageAction::CopyText)
        );
        copy_text(vcx, &t, ts)
    };
    assert_eq!(
        copy(TS).as_deref(),
        Some("run cargo build in bold for @Bob")
    );
    assert_eq!(
        copy("2000.000001").as_deref(),
        Some("intro\nlet a = 1;\n\nlet b = 2;\nquoted\n\u{2022} one\n\u{2022} two")
    );
}

/// A slow frame does not lose the drag: the press, the move and the release
/// may all come before the next paint.
#[gpui::test]
fn a_drag_within_one_frame_selects(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["one"]);
    let b = body(vcx, BODY);
    let (from, to) = (start(b), end(b));
    vcx.simulate_mouse_move(from, None, Modifiers::none());
    vcx.update(|w, cx| {
        w.dispatch_event(
            MouseDownEvent {
                position: from,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 1,
                first_mouse: false,
            }
            .to_platform_input(),
            cx,
        );
        w.dispatch_event(
            MouseMoveEvent {
                position: to,
                pressed_button: Some(MouseButton::Left),
                modifiers: Modifiers::none(),
            }
            .to_platform_input(),
            cx,
        );
        w.dispatch_event(
            MouseUpEvent {
                position: to,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: 1,
            }
            .to_platform_input(),
            cx,
        );
    });
    draw(vcx);
    assert_eq!(copied(vcx).as_deref(), Some("one"));
}

/// An empty cell, item or value and an image in a footer keep the separators
/// of the texts around them, and "Copy text" reads the same.
fn copies_as(cx: &mut TestAppContext, kind: &str) {
    let mut wrong = Vec::new();
    let cases: Vec<_> = GAPS.iter().filter(|(n, _)| n.starts_with(kind)).collect();
    assert!(!cases.is_empty());
    for (name, expected) in cases {
        let (_, t, vcx) = timeline(cx, &[*name]);
        let b = body(vcx, BODY);
        drag(vcx, start(b), end(b));
        for (how, got) in [
            ("selection", copied(vcx)),
            ("Copy text", copy_text(vcx, &t, TS)),
        ] {
            if got.as_deref() != Some(*expected) {
                wrong.push(format!("{name}, {how}: {got:?}, not {expected:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[gpui::test]
fn a_table_keeps_its_empty_cells(cx: &mut TestAppContext) {
    copies_as(cx, "table");
}

#[gpui::test]
fn a_footer_with_an_image_is_on_its_own_line(cx: &mut TestAppContext) {
    copies_as(cx, "footer");
}

#[gpui::test]
fn a_field_without_a_value_keeps_its_line(cx: &mut TestAppContext) {
    copies_as(cx, "fields");
}

#[gpui::test]
fn an_empty_list_item_keeps_its_marker(cx: &mut TestAppContext) {
    copies_as(cx, "list");
}

#[gpui::test]
fn an_empty_check_item_keeps_its_box(cx: &mut TestAppContext) {
    copies_as(cx, "check");
}

#[gpui::test]
fn an_empty_section_field_adds_no_line(cx: &mut TestAppContext) {
    copies_as(cx, "section");
}

#[gpui::test]
fn an_empty_paragraph_adds_no_line(cx: &mut TestAppContext) {
    copies_as(cx, "empty");
}

#[gpui::test]
fn a_code_block_keeps_its_blank_last_line(cx: &mut TestAppContext) {
    copies_as(cx, "code");
}

#[gpui::test]
fn copy_text_leaves_out_collapsed_previews_until_they_are_shown(cx: &mut TestAppContext) {
    let (src, t, vcx) = timeline(cx, &["card"]);
    let shown = "look\nDocumentation\ncard body";
    assert_eq!(copy_text(vcx, &t, TS).as_deref(), Some(shown));
    vcx.update(|_, cx| {
        src.update(cx, |s, cx| {
            s.collapsed = true;
            cx.notify();
        })
    });
    draw(vcx);
    assert_eq!(copy_text(vcx, &t, TS).as_deref(), Some("look"));
    let show = vcx
        .debug_bounds("timeline-show-previews")
        .expect("the row offers its previews");
    vcx.simulate_click(show.center(), Modifiers::none());
    draw(vcx);
    assert_eq!(copy_text(vcx, &t, TS).as_deref(), Some(shown));
}

#[gpui::test]
fn copy_text_leaves_out_a_card_a_plugin_replaced(cx: &mut TestAppContext) {
    let (src, t, vcx) = timeline(cx, &["card"]);
    let mut set = |state: LinkPreviewState| {
        vcx.update(|_, cx| {
            src.update(cx, |s, cx| {
                s.previews = vec![LinkPreview {
                    view: "p1".into(),
                    url: LINK.into(),
                    plugin: "Previewer".into(),
                    links: LinkGate::default(),
                    state,
                }];
                cx.notify();
            })
        });
        draw(vcx);
        copy_text(vcx, &t, TS)
    };
    // The provider's card stays until the plugin's is ready.
    assert_eq!(
        set(LinkPreviewState::Loading).as_deref(),
        Some("look\nDocumentation\ncard body")
    );
    let ready = LinkPreviewState::Ready(Arc::new(ViewTree {
        nodes: vec![Node {
            id: Some("title".into()),
            parent: None,
            kind: NodeKind::Heading("Documentation by a plugin".into()),
        }],
        header: None,
    }));
    assert_eq!(set(ready).as_deref(), Some("look"));
}

/// A deleted message takes its selection along: the copy key goes on.
#[gpui::test]
fn deleting_the_selected_message_drops_the_selection(cx: &mut TestAppContext) {
    let (src, t, vcx) = timeline(cx, &["one", "two"]);
    let b = body(vcx, OTHER);
    drag(vcx, start(b), end(b));
    assert_eq!(copied(vcx).as_deref(), Some("two"));
    let id = msg("C1", "2000.000001", "").id;
    apply(vcx, &src, ProviderEvent::MessageDeleted(id));
    assert_eq!(copied(vcx), None);
    let b = body(vcx, BODY);
    clicks(vcx, start(b), 1);
    assert!(t.read_with(vcx, |t, _| t.selected().is_some()));
}

/// The rows that would notice are not drawn when the message is scrolled out.
#[gpui::test]
fn a_change_to_a_scrolled_out_message_drops_its_selection(cx: &mut TestAppContext) {
    let id = || msg("C1", "3000.000001", "").id;
    let edited = ProviderEvent::MessageEdited {
        id: id(),
        text: "changed".into(),
        plain: "changed".into(),
        edited: ts("4000.000001"),
    };
    for event in [ProviderEvent::MessageDeleted(id()), edited] {
        let (src, _, vcx) = timeline(cx, &["one", &tall(), "three"]);
        let b = body(vcx, LAST);
        drag(vcx, start(b), end(b));
        scroll_to_top(vcx);
        assert!(vcx.debug_bounds(LAST).is_none(), "still drawn");
        assert_eq!(copied(vcx).as_deref(), Some("three"), "scrolling keeps it");
        let name = format!("{event:?}");
        apply(vcx, &src, event);
        assert_eq!(copied(vcx), None, "{name}");
    }
}

/// A reaction, or a change to another message, leaves the text as it was.
#[gpui::test]
fn a_change_around_the_selected_text_keeps_it(cx: &mut TestAppContext) {
    let (src, _, vcx) = timeline(cx, &["one", "two"]);
    let b = body(vcx, BODY);
    drag(vcx, start(b), end(b));
    let reaction = ProviderEvent::ReactionChanged {
        id: msg("C1", TS, "").id,
        emoji: EmojiRef {
            shortcode: "wave".into(),
            unicode: Some("\u{1f44b}".into()),
            skin_tone: None,
        },
        user: uid("u2"),
        added: true,
    };
    apply(vcx, &src, reaction);
    assert_eq!(copied(vcx).as_deref(), Some("one"));
    let other = msg("C1", "2000.000001", "").id;
    apply(vcx, &src, ProviderEvent::MessageDeleted(other));
    assert_eq!(copied(vcx).as_deref(), Some("one"));
}

/// A hand moves a little during a click.
#[gpui::test]
fn a_click_that_moves_a_little_opens_the_link(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["link"]);
    let log = opened(vcx, &t);
    let from = start(body(vcx, BODY));
    for x in 10..30 {
        let at = from + point(px(x as f32), px(0.0));
        drag(vcx, at, at + point(px(2.0), px(1.0)));
        assert_eq!(copied(vcx), None, "selected from {x}");
        assert_eq!(log.take(), [LINK], "not opened from {x}");
    }
}

#[gpui::test]
fn a_drag_on_a_control_does_not_press_it(cx: &mut TestAppContext) {
    let (src, _, vcx) = timeline(cx, &["live control"]);
    let presses = |vcx: &mut VisualTestContext| src.read_with(vcx, |s, _| s.pressed.len());
    let b = vcx.debug_bounds("app-control-0").expect("the button");
    drag_inside(vcx, b);
    assert_eq!(presses(vcx), 0);
    vcx.simulate_click(b.center(), Modifiers::none());
    assert_eq!(presses(vcx), 1);
}

#[gpui::test]
fn a_drag_on_open_in_browser_does_not_open_it(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["inert control"]);
    let log = opened(vcx, &t);
    let b = vcx.debug_bounds("app-control-0").expect("the button");
    // The link comes right after the disabled control.
    let at = point(b.right() + px(20.0), b.center().y);
    let half = point(px(6.0), px(0.0));
    drag(vcx, at - half, at + half);
    assert_eq!(log.take(), Vec::<String>::new());
    vcx.simulate_click(at, Modifiers::none());
    assert_eq!(log.take(), [LINK]);
}

#[gpui::test]
fn a_drag_on_join_does_not_open_the_call(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["call"]);
    let log = opened(vcx, &t);
    let b = vcx.debug_bounds("call-card-join").expect("the button");
    drag_inside(vcx, b);
    assert_eq!(log.take(), Vec::<String>::new());
    vcx.simulate_click(b.center(), Modifiers::none());
    assert_eq!(log.take(), [LINK]);
}

#[gpui::test]
fn a_drag_on_the_copy_button_of_code_does_not_copy_it(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["blocks"]);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    let clipboard =
        |vcx: &mut VisualTestContext| vcx.read_from_clipboard().and_then(|c| c.text()).unwrap();
    let b = vcx.debug_bounds("code-copy").expect("the button");
    drag_inside(vcx, b);
    assert_eq!(clipboard(vcx), "before");
    vcx.simulate_click(b.center(), Modifiers::none());
    assert_eq!(clipboard(vcx), "let a = 1;\n\nlet b = 2;");
}

#[gpui::test]
fn held_enter_on_a_link_opens_it_once(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["link"]);
    let log = opened(vcx, &t);
    common::bind_shipped_enter(vcx);
    use_keyboard(vcx);
    common::focus_named(vcx, |name| name == "the documentation");
    common::hold_key(vcx, "enter", 2);
    assert_eq!(*log.borrow(), [LINK]);
    common::hold_key(vcx, "enter", 0);
    assert_eq!(*log.borrow(), [LINK, LINK], "the next press counts");
}

#[gpui::test]
fn held_enter_on_a_link_menu_row_only_runs_that_row(cx: &mut TestAppContext) {
    let (_, t, vcx) = timeline(cx, &["link"]);
    let log = opened(vcx, &t);
    common::bind_shipped_enter(vcx);
    use_keyboard(vcx);
    keyboard_link_menu(vcx);
    // Copy closes the menu and gives the focus back to the link, which the
    // held key must not then open.
    common::hold_key(vcx, "enter", 2);
    assert_eq!(copied_toast(vcx), ["Link copied"]);
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    common::hold_key(vcx, "enter", 0);
    assert_eq!(*log.borrow(), [LINK], "the next press counts");
}

/// A button in a cell stands for the cell's text in a copy.
#[gpui::test]
fn a_selected_table_copies_the_label_of_a_cell_button(cx: &mut TestAppContext) {
    let (_, _, vcx) = timeline(cx, &["table: cell button"]);
    let b = body(vcx, BODY);
    drag(vcx, start(b), end(b));
    assert_eq!(copied(vcx).as_deref(), Some("a\tGo\nc\td"));
}

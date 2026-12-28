//! Selecting the text of a message with the mouse and copying it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::text_input::Copy;
use components::{MessageAction, Timeline, TimelineEvent, TimelineSource};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Block, Capabilities, ContentParser, ConversationId, CustomEmoji, HistoryPage, Inline, Input,
    ListStyle, Member, Message, MessageId, MessageWindow, RichText, Style, UserId, WorkspaceState,
    reduce,
};
use gpui::{
    App, AppContext as _, Bounds, Entity, InputEvent as _, KeyBinding, Modifiers, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, TestAppContext, VisualTestContext,
    point, px,
};
use settings::{Clock, WorkspaceKey};

const TS: &str = "1000.000001";
const BODY: &str = "timeline-row-1000.000001";
const OTHER: &str = "timeline-row-2000.000001";
const LINK: &str = "https://docs.example/a";

struct Src {
    state: WorkspaceState,
    caps: Capabilities,
    me: UserId,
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
            other => return RichText::plain(other),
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
        caps: Capabilities::default(),
        me: uid("u1"),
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
        vcx.update(|w, cx| t.update(cx, |t, cx| t.run_action(MessageAction::CopyText, id, w, cx)));
        vcx.read_from_clipboard().and_then(|c| c.text())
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

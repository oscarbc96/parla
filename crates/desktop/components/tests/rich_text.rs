use crate::common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use components::{
    LinkAction, Node, RenderCache, RichColors, RichTextCx, Role, Span, Timeline, TimelineSource,
    build_nodes, open_link, render_rich_text, role_highlight,
};
use domain::test_support::{cid, member, mid, msg, uid};
use domain::{
    Block, Capabilities, ContentParser, Control, ControlKind, Conversation, ConversationId,
    CustomEmoji, EmojiRef, HistoryPage, Inline, Input, Member, Message, MessageId, MessageWindow,
    PlainParser, RichText, Style, UserId, WorkspaceState, reduce,
};
use gpui::{App, AppContext as _, Entity, IntoElement as _, TestAppContext};
use jiff::tz::TimeZone;
use settings::{Clock, WorkspaceKey};

struct Counting {
    calls: Arc<AtomicUsize>,
}

impl ContentParser for Counting {
    fn parse(&self, m: &Message) -> RichText {
        self.calls.fetch_add(1, Ordering::SeqCst);
        RichText::plain(&m.text)
    }
}

struct Src {
    state: WorkspaceState,
    calls: Arc<AtomicUsize>,
    custom: Vec<CustomEmoji>,
    /// Full copies of the emoji table handed out by `custom_emoji()`.
    copies: Arc<AtomicUsize>,
    parser: Option<Arc<dyn ContentParser>>,
    /// The host has no user group screen.
    no_groups: bool,
    no_profiles: bool,
}

impl TimelineSource for Src {
    fn opens_profiles(&self) -> bool {
        !self.no_profiles
    }
    fn opens_user_groups(&self) -> bool {
        !self.no_groups
    }
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.state.self_user.as_ref()
    }
    fn capabilities(&self) -> &Capabilities {
        static CAPS: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        CAPS.get_or_init(Capabilities::default)
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        self.copies.fetch_add(1, Ordering::SeqCst);
        self.custom.clone()
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        self.custom
            .iter()
            .find(|c| &*c.shortcode == shortcode)
            .map(|c| c.image.clone())
    }
    fn content(&self) -> Arc<dyn ContentParser> {
        if let Some(p) = &self.parser {
            return p.clone();
        }
        Arc::new(Counting {
            calls: self.calls.clone(),
        })
    }
    fn conversation(&self, id: &ConversationId) -> Option<&Conversation> {
        self.state.conversations.get(id)
    }
    fn provider_name(&self) -> &str {
        "Fake"
    }
    fn web_url(&self, id: &MessageId) -> Option<String> {
        Some(format!("https://fake.example.test/{}", id.ts.0))
    }
    fn open_conversation(&mut self, _: ConversationId, _: &mut App) {}
    fn user_group(&self, id: &str) -> Option<&domain::UserGroup> {
        self.state.user_groups.get(id)
    }
}

fn src() -> Src {
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u1"), member("u1", "Alice"));
    state.members.insert(uid("u2"), member("u2", "Bob"));
    Src {
        state,
        calls: Arc::new(AtomicUsize::new(0)),
        custom: Vec::new(),
        copies: Arc::new(AtomicUsize::new(0)),
        parser: None,
        no_groups: false,
        no_profiles: false,
    }
}

fn rcx(s: &Src) -> RichTextCx<'_> {
    let mut cx = RichTextCx::new(
        s,
        RichColors::default(),
        Arc::new(common::en()),
        jiff::tz::TimeZone::UTC,
    );
    cx.tz = TimeZone::UTC;
    cx.clock = Clock::H24;
    cx.message = Some(mid("C1", "1000.000001"));
    cx
}

fn text(s: &str) -> Inline {
    Inline::Text {
        text: s.into(),
        style: Style::default(),
    }
}

fn para(items: Vec<Inline>) -> RichText {
    RichText {
        blocks: Arc::from(vec![Block::Paragraph(items)]),
    }
}

fn only_text(nodes: &[Node]) -> &components::TextNode {
    match &nodes[0] {
        Node::Text(t) => t,
        n => panic!("not text: {n:?}"),
    }
}

#[test]
fn links_only_safe_schemes() {
    for ok in ["https://a.test/x", "http://a.test", "mailto:a@b.test"] {
        assert_eq!(
            open_link(ok),
            LinkAction::OpenExternal(ok.to_string()),
            "{ok}"
        );
    }
    for bad in [
        "javascript:alert(1)",
        "JavaScript:alert(1)",
        "file:///etc/passwd",
        "parla://x",
        "data:text/html,hi",
        "//evil.test",
        "",
    ] {
        assert_eq!(open_link(bad), LinkAction::Refuse, "{bad}");
    }
}

#[test]
fn cache_reuses_and_invalidates_on_edit() {
    let calls = Arc::new(AtomicUsize::new(0));
    let p = Counting {
        calls: calls.clone(),
    };
    let mut cache = RenderCache::new();
    let mut m = msg("C1", "1000.000001", "hi");
    let a = cache.get_or_parse(&m, &p);
    let b = cache.get_or_parse(&m, &p);
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    m.edited = Some(domain::test_support::ts("1000.000900"));
    cache.get_or_parse(&m, &p);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

/// A provider may replace a message without an edit stamp (a link card
/// arrives, an app rewrites its message): the parse follows the content.
#[test]
fn cache_parses_again_when_text_or_ext_is_replaced_without_an_edit() {
    let calls = Arc::new(AtomicUsize::new(0));
    let p = Counting {
        calls: calls.clone(),
    };
    let mut cache = RenderCache::new();
    let mut m = msg("C1", "1000.000001", "hi");
    cache.get_or_parse(&m, &p);
    // A clone shares the text and the extension: still one parse.
    cache.get_or_parse(&m.clone(), &p);
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    // New text, same id, no edit stamp.
    m.text = "hi, with a card".into();
    let a = cache.get_or_parse(&m, &p);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(Arc::ptr_eq(&a, &cache.get_or_parse(&m, &p)));
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    // New extension, same text, no edit stamp.
    m.ext = domain::ProviderExt::new(7_u32);
    cache.get_or_parse(&m, &p);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    cache.get_or_parse(&m, &p);
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    // One entry per message, whatever was replaced.
    assert_eq!(cache.len(), 1);
}

#[test]
fn cache_is_bounded() {
    let mut cache = RenderCache::new();
    for i in 0..600 {
        cache.get_or_parse(&msg("C1", &format!("{i}.000001"), "x"), &PlainParser);
    }
    assert_eq!(cache.len(), 512);
}

#[test]
fn underlined_text_draws_one_underline_and_a_link_keeps_its_own() {
    let s = src();
    let cx = rcx(&s);
    let plain = Span {
        range: 0..1,
        style: Style {
            underline: true,
            ..Default::default()
        },
        role: None,
    };
    let h = components::rich_text::highlight(&plain, &cx);
    let u = h.underline.expect("underline");
    assert_eq!(u.thickness, gpui::px(1.0));
    assert!(!u.wavy);
    let link = Span {
        role: Some(Role::Link("https://a.test".into())),
        ..plain.clone()
    };
    let h = components::rich_text::highlight(&link, &cx);
    assert_eq!(
        h.underline,
        role_highlight(link.role.as_ref(), &cx.colors).underline
    );
    let off = Span {
        style: Style::default(),
        ..plain
    };
    assert!(
        components::rich_text::highlight(&off, &cx)
            .underline
            .is_none()
    );
}

#[gpui::test]
fn mentions_carry_the_mention_chip_in_both_themes(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        let reg = themes::ThemeRegistry::global(cx);
        for name in [themes::DEFAULT_LIGHT, themes::DEFAULT_DARK] {
            let theme = reg.get(name).unwrap();
            let colors = RichColors::from_theme(&theme);
            for me in [true, false] {
                let style = role_highlight(Some(&Role::Mention { me, user: None }), &colors);
                assert_eq!(
                    style.color,
                    Some(colors.mention_text),
                    "{name}: a mention reads in mention.text"
                );
                assert_eq!(
                    style.background_color,
                    Some(colors.mention_bg),
                    "{name}: every mention, mine or not, sits on the mention chip"
                );
                assert_eq!(
                    style.font_weight,
                    Some(gpui::FontWeight::SEMIBOLD),
                    "{name}: a mention is semibold"
                );
            }
            // A link keeps its own colour and never takes the chip ground.
            let link = role_highlight(Some(&Role::Link(Arc::from("https://example.com"))), &colors);
            assert_eq!(link.color, Some(colors.link), "{name}: link colour");
            assert_eq!(link.background_color, None, "{name}: a link has no chip");
        }
    });
}

#[test]
fn actions_render_disabled_with_open_link() {
    let s = src();
    let rt = RichText {
        blocks: Arc::from(vec![Block::Actions(vec![Control::inert(
            "Approve",
            ControlKind::Button,
        )])]),
    };
    let nodes = build_nodes(&rt, &rcx(&s));
    match &nodes[0] {
        Node::Actions(controls) => {
            assert_eq!(controls.len(), 1);
            assert_eq!(&*controls[0].label, "Approve");
            assert_eq!(controls[0].kind, ControlKind::Button);
            let ctx = components::actions_context(&rcx(&s));
            assert!(!ctx.interactive);
            assert_eq!(ctx.open_label, "Open in Fake");
            assert_eq!(
                ctx.open_url.as_deref(),
                Some("https://fake.example.test/1000.000001")
            );
        }
        n => panic!("{n:?}"),
    }
}

#[test]
fn render_tree_snapshot() {
    let s = src();
    let rt = RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![
                Inline::Text {
                    text: "bold".into(),
                    style: Style {
                        bold: true,
                        ..Default::default()
                    },
                },
                text(" "),
                Inline::Code("x".into()),
                text(" "),
                Inline::Link {
                    url: "https://a.test".into(),
                    label: Some("site".into()),
                    style: Style::default(),
                },
                text(" "),
                Inline::Date {
                    unix: 1_700_000_000,
                    fallback: "fb".into(),
                },
            ]),
            Block::Quote(vec![Block::Paragraph(vec![text("q")])]),
            Block::Code {
                lang: None,
                text: "let a = 1;".into(),
                links: Default::default(),
            },
            Block::List {
                style: domain::ListStyle::Ordered { start: 3 },
                indent: 0,
                items: vec![vec![text("a")], vec![text("b")]],
            },
            Block::Divider,
            Block::Unsupported {
                fallback: "nope".into(),
            },
        ]),
    };
    insta::assert_debug_snapshot!(build_nodes(&rt, &rcx(&s)));
}

fn setup(
    cx: &mut TestAppContext,
    n: usize,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut s = src();
    let ms: Vec<Message> = (0..n)
        .map(|i| {
            msg(
                "C1",
                &format!("{}.000001", 1_000_000 + i * 600),
                &format!("m{i}"),
            )
        })
        .collect();
    reduce(
        &mut s.state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: ms,
                has_more: false,
                thread_read: None,
            },
        },
    );
    let e = cx.new(|_| s);
    let e2 = e.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(e2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (e, view, vcx)
}

#[gpui::test]
fn only_visible_rows_parse(cx: &mut TestAppContext) {
    let (e, _view, vcx) = setup(cx, 200);
    let n = e.read_with(vcx, |s, _| s.calls.load(Ordering::SeqCst));
    assert!(n > 0 && n < 60, "parsed {n}");
}

#[gpui::test]
fn render_rich_text_builds_an_element(cx: &mut TestAppContext) {
    cx.update(themes::init_default);
    let s = src();
    let rt = para(vec![
        text("a "),
        Inline::Link {
            url: "https://a.test".into(),
            label: None,
            style: Style::default(),
        },
    ]);
    let nodes = build_nodes(&rt, &rcx(&s));
    let t = only_text(&nodes);
    assert!(t.text.starts_with("a "), "{:?}", t.text);
    assert!(
        t.spans
            .iter()
            .any(|sp| matches!(&sp.role, Some(Role::Link(_)))),
        "the link reaches the rendered nodes"
    );
    cx.update(|_| {
        let _ = render_rich_text(&rt, &rcx(&s));
    });
}

fn image_block(url: &str) -> RichText {
    RichText {
        blocks: Arc::from(vec![Block::Image {
            source: domain::ImageRef::Web(url.into()),
            alt: "pic".into(),
            title: None,
        }]),
    }
}

#[gpui::test]
fn image_hook_renders_image_blocks(cx: &mut TestAppContext) {
    let s = src();
    let seen = std::cell::RefCell::new(Vec::new());
    let hook = |r: &domain::ImageRef, alt: &str| {
        seen.borrow_mut().push((r.clone(), alt.to_string()));
        gpui::div().into_any_element()
    };
    let mut rcx = RichTextCx::new(
        &s,
        RichColors::default(),
        Arc::new(common::en()),
        jiff::tz::TimeZone::UTC,
    );
    rcx.image = Some(&hook);
    cx.update(|_| {
        let _ = render_rich_text(&image_block("https://example.invalid/a.png"), &rcx);
    });
    assert_eq!(
        seen.borrow().as_slice(),
        &[(
            domain::ImageRef::Web("https://example.invalid/a.png".into()),
            "pic".to_string()
        )]
    );
}

#[gpui::test]
fn custom_emoji_render_as_images(cx: &mut TestAppContext) {
    let mut s = src();
    let url = domain::ImageRef::Web("https://example.invalid/party.png".into());
    s.custom.push(CustomEmoji {
        shortcode: "party".into(),
        image: url.clone(),
    });
    let rt = RichText {
        blocks: Arc::from(vec![Block::Paragraph(vec![
            Inline::Text {
                text: "hi ".into(),
                style: Style::default(),
            },
            Inline::Emoji(EmojiRef {
                shortcode: "party".into(),
                unicode: None,
                skin_tone: None,
            }),
            Inline::Emoji(EmojiRef {
                shortcode: "unknown".into(),
                unicode: None,
                skin_tone: None,
            }),
        ])]),
    };
    let seen = std::cell::RefCell::new(Vec::new());
    let hook = |r: &domain::ImageRef, alt: &str| {
        seen.borrow_mut().push((r.clone(), alt.to_string()));
        gpui::div().into_any_element()
    };
    let colors = RichColors::default();
    let mut rcx = RichTextCx::new(&s, colors, Arc::new(common::en()), jiff::tz::TimeZone::UTC);
    rcx.emoji = Some(&hook);
    let nodes = build_nodes(&rt, &rcx);
    let Node::Text(t) = &nodes[0] else { panic!() };
    assert_eq!(t.text, "hi :party::unknown:");
    assert!(
        t.spans
            .iter()
            .any(|sp| sp.role == Some(Role::CustomEmoji(url.clone())))
    );
    cx.update(|_| {
        let _ = render_rich_text(&rt, &rcx);
    });
    // Only the emoji with a known image becomes an image; the other stays text.
    assert_eq!(seen.borrow().as_slice(), &[(url, "party".to_string())]);
}

#[test]
fn long_tokens_get_break_opportunities_and_spans_follow() {
    use components::{Span, TextNode, break_long_tokens};
    let long = "a".repeat(50);
    let t = TextNode {
        text: format!("see {long} end"),
        spans: vec![Span {
            range: 4..54,
            style: Style::default(),
            role: Some(Role::Code),
        }],
    };
    let out = break_long_tokens(&t);
    assert!(out.text.contains('\u{200b}'), "break opportunities added");
    // Every unbroken run is short enough to fit a narrow column.
    for word in out
        .text
        .split(|c: char| c.is_whitespace() || c == '\u{200b}')
    {
        assert!(word.chars().count() <= 12, "run {word:?}");
    }
    // The span still covers exactly the long token (plus its inserted breaks).
    let s = &out.spans[0];
    let covered = &out.text[s.range.clone()];
    assert_eq!(covered.replace('\u{200b}', ""), long);
    // Short text is returned untouched.
    let short = TextNode {
        text: "short words only".into(),
        spans: vec![],
    };
    assert_eq!(&*break_long_tokens(&short), &short);
}

/// Parses topics as one linked word, to prove the header goes through the
/// provider parser.
struct TopicParser;

impl ContentParser for TopicParser {
    fn parse(&self, m: &Message) -> RichText {
        RichText::plain(&m.text)
    }
    fn parse_text(&self, text: &str) -> RichText {
        para(vec![Inline::Link {
            url: "https://a.test/x".into(),
            label: Some(text.into()),
            style: Style::default(),
        }])
    }
}

#[test]
fn header_topic_is_parsed_by_the_provider_parser() {
    let rt = TopicParser.parse_text("docs");
    let s = src();
    let nodes = build_nodes(&rt, &rcx(&s));
    let t = only_text(&nodes);
    assert_eq!(t.text, "docs");
    assert!(matches!(&t.spans[0].role, Some(Role::Link(u)) if u.as_ref() == "https://a.test/x"));
}

#[gpui::test]
fn conversation_header_builds_with_a_markup_topic(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut s = src();
    s.state
        .conversations
        .insert(cid("C1"), domain::test_support::conv("C1", "general"));
    let mut c = domain::test_support::conv("C1", "general");
    c.topic = Arc::from("see <https://a.test/x|docs>");
    let (_view, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation: c,
        actions: components::HeaderActions::default(),
        offset: 0.0,
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("conversation-header").is_some(),
        "the header is drawn"
    );
    assert!(
        cx.debug_bounds("conversation-topic").is_some(),
        "the markup topic is drawn"
    );
}

/// Topic that is a channel link, a space and a mention of Bob.
struct LinkTopic;

impl ContentParser for LinkTopic {
    fn parse(&self, m: &Message) -> RichText {
        RichText::plain(&m.text)
    }
    fn parse_text(&self, _: &str) -> RichText {
        para(vec![
            Inline::Conversation {
                id: cid("C2"),
                label: Some("random".into()),
            },
            text(" "),
            Inline::User {
                id: uid("u2"),
                label: None,
            },
        ])
    }
}

struct GroupTopic;

impl ContentParser for GroupTopic {
    fn parse(&self, m: &Message) -> RichText {
        RichText::plain(&m.text)
    }
    fn parse_text(&self, _: &str) -> RichText {
        para(vec![Inline::Group {
            id: "S1".into(),
            label: None,
        }])
    }
}

struct UserTopic;

impl ContentParser for UserTopic {
    fn parse(&self, m: &Message) -> RichText {
        RichText::plain(&m.text)
    }
    fn parse_text(&self, _: &str) -> RichText {
        para(vec![Inline::User {
            id: domain::UserId("u1".into()),
            label: None,
        }])
    }
}

struct HeaderHost {
    src: Src,
    conversation: Conversation,
    actions: components::HeaderActions,
    /// Left offset of the header, like a sidebar or a rail beside it.
    offset: f32,
}

impl gpui::Render for HeaderHost {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use themes::ActiveTheme as _;
        let theme = cx.theme().clone();
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .pl(gpui::px(self.offset))
            .child(components::conversation_header(
                &self.src,
                &self.src.state,
                &self.conversation,
                &theme,
                &self.actions,
                cx,
            ))
    }
}

#[gpui::test]
fn header_topic_channel_and_mention_are_clickable(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut s = src();
    s.parser = Some(Arc::new(LinkTopic));
    s.state
        .conversations
        .insert(cid("C2"), domain::test_support::conv("C2", "random"));
    let mut conversation = domain::test_support::conv("C1", "general");
    conversation.topic = Arc::from("anything");
    let actions = components::HeaderActions {
        conversation: Some(Rc::new({
            let o = opened.clone();
            move |c, _, _| o.borrow_mut().push(format!("c:{}", c.0))
        })),
        user: Some(Rc::new({
            let o = opened.clone();
            move |u, _, _| o.borrow_mut().push(format!("u:{}", u.0))
        })),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation,
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let topic = cx.debug_bounds("conversation-topic").expect("topic");
    let y = topic.origin.y + topic.size.height / 2.0;
    // "#random" starts the topic; the mention ends it ("#random @Bob").
    cx.simulate_click(
        gpui::point(topic.origin.x + gpui::px(4.0), y),
        gpui::Modifiers::none(),
    );
    cx.simulate_click(
        gpui::point(topic.origin.x + gpui::px(70.0), y),
        gpui::Modifiers::none(),
    );
    assert_eq!(*opened.borrow(), ["c:C2", "u:u2"]);
}

/// A group mention in the topic opens the group, not a profile.
#[gpui::test]
fn header_group_mention_reaches_on_open_group(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut s = src();
    s.parser = Some(Arc::new(GroupTopic));
    s.state.user_groups.insert(
        "S1".into(),
        domain::UserGroup {
            id: "S1".into(),
            handle: "eng".into(),
            name: "Engineering".into(),
            member_count: 3,
            is_member: false,
            description: "".into(),
        },
    );
    let mut conversation = domain::test_support::conv("C1", "general");
    conversation.topic = Arc::from("anything");
    let actions = components::HeaderActions {
        user: Some(Rc::new({
            let o = opened.clone();
            move |u, _, _| o.borrow_mut().push(format!("u:{}", u.0))
        })),
        group: Some(Rc::new({
            let o = opened.clone();
            move |g, _, _| o.borrow_mut().push(format!("g:{g}"))
        })),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation,
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let topic = cx.debug_bounds("conversation-topic").expect("topic");
    let y = topic.origin.y + topic.size.height / 2.0;
    cx.simulate_click(
        gpui::point(topic.origin.x + gpui::px(4.0), y),
        gpui::Modifiers::none(),
    );
    assert_eq!(*opened.borrow(), ["g:S1"]);
}

/// Without a group screen the mention is no link.
#[gpui::test]
fn header_group_mention_is_not_a_link_without_a_group_screen(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut s = src();
    s.parser = Some(Arc::new(GroupTopic));
    s.no_groups = true;
    s.state.user_groups.insert(
        "S1".into(),
        domain::UserGroup {
            id: "S1".into(),
            handle: "eng".into(),
            name: "Engineering".into(),
            member_count: 3,
            is_member: false,
            description: "".into(),
        },
    );
    let mut conversation = domain::test_support::conv("C1", "general");
    conversation.topic = Arc::from("anything");
    let actions = components::HeaderActions {
        user: Some(Rc::new({
            let o = opened.clone();
            move |u, _, _| o.borrow_mut().push(format!("u:{}", u.0))
        })),
        group: Some(Rc::new({
            let o = opened.clone();
            move |g, _, _| o.borrow_mut().push(format!("g:{g}"))
        })),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation,
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let topic = cx.debug_bounds("conversation-topic").expect("topic");
    let y = topic.origin.y + topic.size.height / 2.0;
    cx.simulate_click(
        gpui::point(topic.origin.x + gpui::px(4.0), y),
        gpui::Modifiers::none(),
    );
    assert!(opened.borrow().is_empty(), "{:?}", opened.borrow());
}

/// The header's buttons call their actions: the member count and the details
/// button open the details panel, the star toggles, the live call button joins.
#[gpui::test]
fn header_buttons_run_their_actions(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = src();
    let mut conversation = domain::test_support::conv("C1", "general");
    conversation.member_count = Some(3);
    let mk = |tag: &'static str| -> components::ToggleFn {
        let l = log.clone();
        Rc::new(move |c, _, _| l.borrow_mut().push(format!("{tag}:{}", c.0)))
    };
    let actions = components::HeaderActions {
        star: Some(mk("star")),
        members: Some(mk("members")),
        details: Some(mk("details")),
        live_call: Some(mk("live-call")),
        pins: Some(mk("pins")),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation,
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    for sel in [
        "header-star",
        "header-members",
        "header-details",
        "header-live-call",
        "header-pins",
    ] {
        let b = cx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel}"));
        cx.simulate_click(b.center(), gpui::Modifiers::none());
    }
    assert_eq!(
        *log.borrow(),
        [
            "star:C1",
            "members:C1",
            "details:C1",
            "live-call:C1",
            "pins:C1"
        ]
    );
    // Without an action a button is not drawn.
    assert!(cx.debug_bounds("header-more").is_none());
}

/// A header that is a window's titlebar clears the traffic lights, drags the
/// window from its ground and leaves its controls their presses.
#[gpui::test]
fn titlebar_header_drags_from_its_ground_and_keeps_its_controls(cx: &mut TestAppContext) {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let drags: Rc<Cell<u32>> = Rc::default();
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let inset = themes::metrics::LAYOUT_TITLEBAR_LIGHTS;
    let star: components::ToggleFn = {
        let l = log.clone();
        Rc::new(move |_, _, _| l.borrow_mut().push("star"))
    };
    let actions = components::HeaderActions {
        star: Some(star),
        titlebar: Some(components::HeaderTitlebar {
            inset,
            drag: {
                let d = drags.clone();
                Rc::new(move |_, _, _| d.set(d.get() + 1))
            },
        }),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: src(),
        conversation: domain::test_support::conv("C1", "general"),
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let header = cx.debug_bounds("conversation-header").expect("header");
    let title = cx.debug_bounds("conversation-title").expect("title");
    assert!(title.left() >= header.left() + inset, "clears the lights");
    // Past the controls, on the empty ground.
    let ground = gpui::point(header.left() + gpui::px(4.0), header.center().y);
    cx.simulate_mouse_down(ground, gpui::MouseButton::Left, gpui::Modifiers::none());
    assert_eq!(drags.get(), 1, "the ground drags");
    let b = cx.debug_bounds("header-star").expect("star");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(*log.borrow(), ["star"]);
    assert_eq!(drags.get(), 1, "a control press does not drag");
}

/// Without a live call, Call is an icon button like its neighbours, in a
/// channel and in a direct message: no label, no border.
#[gpui::test]
fn header_call_is_an_icon_button_like_its_neighbours(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut direct = domain::test_support::conv("C1", "general");
    direct.kind = domain::ConversationKind::Direct;
    direct.peer = Some(uid("u2"));
    for conversation in [domain::test_support::conv("C1", "general"), direct] {
        let actions = components::HeaderActions {
            live_call: Some(std::rc::Rc::new(|_, _, _| {})),
            details: Some(std::rc::Rc::new(|_, _, _| {})),
            ..Default::default()
        };
        let (_v, vcx) = cx.add_window_view(|_, _| HeaderHost {
            src: src(),
            conversation,
            actions,
            offset: 0.0,
        });
        vcx.run_until_parked();
        vcx.update(|window, cx| window.draw(cx).clear(cx));
        let call = vcx.debug_bounds("header-live-call").expect("call");
        let details = vcx.debug_bounds("header-details").expect("details");
        assert_eq!(call.size, details.size, "same icon button as details");
    }
}

/// A live call in the conversation shows the "LIVE CALL" pill, and its
/// Join is the success filled "Join call"; without a live call neither shows.
#[gpui::test]
fn header_shows_the_live_call_pill_and_join_live_call(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut s = src();
    s.state.live_calls.insert(
        cid("C1"),
        domain::LiveCall {
            id: domain::LiveCallId(Arc::from("H1")),
            conversation: cid("C1"),
            participants: vec![uid("u2")].into(),
            started: 0,
            created_by: None,
            is_dm: false,
            webinar: None,
            thread: None,
            invited: Vec::new().into(),
            declined: Vec::new().into(),
        },
    );
    let actions = components::HeaderActions {
        live_call: Some(Rc::new({
            let l = log.clone();
            move |c: &ConversationId, _: &mut gpui::Window, _: &mut App| {
                l.borrow_mut().push(c.0.to_string())
            }
        })),
        ..Default::default()
    };
    let (_v, vcx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation: domain::test_support::conv("C1", "general"),
        actions,
        offset: 0.0,
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let pill = vcx
        .debug_bounds("header-live-call-live")
        .expect("live pill");
    let join = vcx
        .debug_bounds("header-live-call")
        .expect("join live call");
    assert!(
        pill.origin.x < join.origin.x,
        "the pill sits before Join live call"
    );
    vcx.simulate_click(join.center(), gpui::Modifiers::none());
    assert_eq!(*log.borrow(), ["C1"]);

    // No live call: no pill.
    let (_v, vcx) = cx.add_window_view(|_, _| HeaderHost {
        src: src(),
        conversation: domain::test_support::conv("C1", "general"),
        actions: components::HeaderActions::default(),
        offset: 0.0,
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("header-live-call-live").is_none());
}

/// The Messages and Files tabs switch the conversation's view: each click
/// asks for its tab, Enter on a focused tab does too, and without a switch
/// action only Messages is drawn.
#[gpui::test]
fn header_tabs_switch_between_messages_and_files(cx: &mut TestAppContext) {
    use components::header::ConversationTab;
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let log: Rc<RefCell<Vec<ConversationTab>>> = Rc::default();
    let actions = components::HeaderActions {
        tab: ConversationTab::Files,
        switch_tab: Some(Rc::new({
            let l = log.clone();
            move |t, _, _| l.borrow_mut().push(t)
        })),
        ..Default::default()
    };
    let (view, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: src(),
        conversation: domain::test_support::conv("C1", "general"),
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let files = cx.debug_bounds("header-tab-files").expect("files tab");
    cx.simulate_click(files.center(), gpui::Modifiers::none());
    let messages = cx
        .debug_bounds("header-tab-messages")
        .expect("messages tab");
    cx.simulate_click(messages.center(), gpui::Modifiers::none());
    assert_eq!(
        *log.borrow(),
        [ConversationTab::Files, ConversationTab::Messages]
    );
    cx.simulate_keystrokes("tab enter");
    assert_eq!(log.borrow().len(), 3, "a focused tab opens on Enter");
    view.update(cx, |h, cx| {
        h.actions = components::HeaderActions::default();
        cx.notify();
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("header-tab-messages").is_some());
    assert!(cx.debug_bounds("header-tab-files").is_none());
}

/// The bell and More open their menu under the button that was clicked, wherever
/// the header sits (a sidebar, a rail or a right panel moves it).
#[gpui::test]
fn header_menus_anchor_to_their_own_button(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    for offset in [0.0, 137.0] {
        type Log = Rc<RefCell<Vec<(&'static str, gpui::Point<gpui::Pixels>)>>>;
        let log: Log = Rc::default();
        let mk = |tag: &'static str| -> components::NotifyMenuFn {
            let l = log.clone();
            Rc::new(move |_, at, _, _| l.borrow_mut().push((tag, at)))
        };
        let actions = components::HeaderActions {
            notify_menu: Some(mk("bell")),
            more_menu: Some(mk("more")),
            ..Default::default()
        };
        let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
            src: src(),
            conversation: domain::test_support::conv("C1", "general"),
            actions,
            offset,
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let mut want = Vec::new();
        for (tag, sel) in [("bell", "header-notify"), ("more", "header-more")] {
            let b = cx.debug_bounds(sel).unwrap_or_else(|| panic!("{sel}"));
            assert!(b.left() >= gpui::px(offset), "{sel} sits after the offset");
            want.push((tag, components::header::menu_anchor(b)));
            cx.simulate_click(b.center(), gpui::Modifiers::none());
        }
        assert_eq!(*log.borrow(), want);
        assert_ne!(want[0].1, want[1].1, "two buttons, two anchors");
    }
}

/// The conversation's name with a chevron is the title menu's button: a
/// click, Enter or Space opens the menu under it for that conversation;
/// without the action there is no chevron and the name is plain text.
#[gpui::test]
fn header_title_opens_the_title_menu_under_itself(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    for kind in [
        domain::ConversationKind::Channel,
        domain::ConversationKind::Direct,
    ] {
        type Log = Rc<RefCell<Vec<(String, gpui::Point<gpui::Pixels>)>>>;
        let log: Log = Rc::default();
        let l = log.clone();
        let actions = components::HeaderActions {
            title_menu: Some(Rc::new(move |id, at, _, _| {
                l.borrow_mut().push((id.0.to_string(), at))
            })),
            ..Default::default()
        };
        let mut conversation = domain::test_support::conv("C1", "general");
        conversation.kind = kind;
        let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
            src: src(),
            conversation,
            actions,
            offset: 40.0,
        });
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let b = cx
            .debug_bounds("header-title-menu")
            .expect("the title is a button");
        let chev = cx
            .debug_bounds("header-title-chevron")
            .expect("a chevron after the name");
        assert!(b.contains(&chev.center()), "the chevron is in the button");
        cx.simulate_click(b.center(), gpui::Modifiers::none());
        let want = ("C1".to_string(), components::header::menu_anchor(b));
        assert_eq!(*log.borrow(), std::slice::from_ref(&want));
        // The keyboard: the title is the header's first tab stop.
        cx.simulate_keystrokes("tab enter space");
        assert_eq!(*log.borrow(), [want.clone(), want.clone(), want]);
    }
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: src(),
        conversation: domain::test_support::conv("C1", "general"),
        actions: Default::default(),
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("header-title-menu").is_none());
    assert!(cx.debug_bounds("header-title-chevron").is_none());
}

/// Rendering a row must not copy the workspace's whole emoji table: a
/// workspace has thousands of them and every visible row renders every frame.
#[gpui::test]
fn rendering_custom_emoji_never_copies_the_emoji_table(_cx: &mut TestAppContext) {
    let mut s = src();
    for i in 0..3000 {
        s.custom.push(CustomEmoji {
            shortcode: format!("e{i}").into(),
            image: domain::ImageRef::Web(format!("https://example.invalid/e{i}.png").into()),
        });
    }
    let mut items = Vec::new();
    for i in 0..40 {
        items.push(text("alert "));
        items.push(Inline::Emoji(EmojiRef {
            shortcode: format!("e{}", i * 70).into(),
            unicode: None,
            skin_tone: None,
        }));
    }
    let rt = para(items);
    let hook = |_: &domain::ImageRef, _: &str| gpui::div().into_any_element();
    let mut rcx = RichTextCx::new(
        &s,
        RichColors::default(),
        Arc::new(common::en()),
        jiff::tz::TimeZone::UTC,
    );
    rcx.emoji = Some(&hook);
    for _ in 0..100 {
        let nodes = build_nodes(&rt, &rcx);
        let Node::Text(t) = &nodes[0] else { panic!() };
        assert!(
            t.spans
                .iter()
                .filter(|sp| matches!(sp.role, Some(Role::CustomEmoji(_))))
                .count()
                == 40
        );
    }
    assert_eq!(
        s.copies.load(Ordering::SeqCst),
        0,
        "the emoji table was copied while rendering"
    );
}

/// A direct message's header: the peer's avatar with presence, a line with
/// presence, local time and status, and a profile button for the peer.
#[gpui::test]
fn direct_message_header_shows_the_peer(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut s = src();
    s.state.presence.insert(uid("u2"), false);
    let mut conversation = domain::test_support::conv("D1", "Bob");
    conversation.kind = domain::ConversationKind::Direct;
    conversation.peer = Some(uid("u2"));
    let actions = components::HeaderActions {
        user: Some(Rc::new({
            let o = opened.clone();
            move |u, _, _| o.borrow_mut().push(format!("u:{}", u.0))
        })),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation,
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("header-dm-avatar").is_some());
    assert!(cx.debug_bounds("header-presence-away").is_some());
    assert!(cx.debug_bounds("header-dm-subtitle").is_some());
    let b = cx.debug_bounds("header-profile").expect("profile button");
    cx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(*opened.borrow(), ["u:u2"]);
}

fn header_of(
    cx: &mut TestAppContext,
    s: Src,
    conversation: Conversation,
) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation,
        actions: components::HeaderActions::default(),
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx
}

/// A channel shared with other organisations shows a globe after its name;
/// an ordinary channel shows none.
#[gpui::test]
fn a_shared_channel_header_shows_the_shared_mark(cx: &mut TestAppContext) {
    let shared = header_of(
        cx,
        src(),
        domain::test_support::external_conv("C1", "partners"),
    );
    assert!(shared.debug_bounds("header-external").is_some());
}

#[gpui::test]
fn an_ordinary_channel_header_has_no_shared_mark(cx: &mut TestAppContext) {
    let plain = header_of(cx, src(), domain::test_support::conv("C1", "general"));
    assert!(plain.debug_bounds("conversation-header").is_some());
    assert!(plain.debug_bounds("header-external").is_none());
}

/// A direct message with someone from another organisation names it after the
/// peer; with someone from the own organisation it does not.
#[gpui::test]
fn a_direct_message_header_shows_the_peers_organisation(cx: &mut TestAppContext) {
    let mut s = src();
    s.state.members.insert(
        uid("u2"),
        domain::test_support::external_member("u2", "Bob", Some("Acme Ltd")),
    );
    let mut conversation = domain::test_support::conv("D1", "Bob");
    conversation.kind = domain::ConversationKind::Direct;
    conversation.peer = Some(uid("u2"));
    let cx = header_of(cx, s, conversation);
    assert!(cx.debug_bounds("header-dm-org").is_some());
}

#[gpui::test]
fn a_direct_message_header_of_a_colleague_has_no_organisation(cx: &mut TestAppContext) {
    let mut s = src();
    s.state
        .members
        .insert(uid("u2"), domain::test_support::member("u2", "Bob"));
    let mut conversation = domain::test_support::conv("D1", "Bob");
    conversation.kind = domain::ConversationKind::Direct;
    conversation.peer = Some(uid("u2"));
    let cx = header_of(cx, s, conversation);
    assert!(cx.debug_bounds("conversation-header").is_some());
    assert!(cx.debug_bounds("header-dm-org").is_none());
}

#[gpui::test]
fn inline_code_chip_is_visible_in_both_appearances(cx: &mut TestAppContext) {
    fn lin(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    fn lum(h: gpui::Hsla) -> f32 {
        let c = themes::color::hsla_to_rgba(h);
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }
    fn ratio(a: gpui::Hsla, b: gpui::Hsla) -> f32 {
        let (x, y) = (lum(a), lum(b));
        let (hi, lo) = if x >= y { (x, y) } else { (y, x) };
        (hi + 0.05) / (lo + 0.05)
    }
    cx.update(|cx| {
        themes::init_default(cx);
        let reg = themes::ThemeRegistry::global(cx);
        for name in [themes::DEFAULT_LIGHT, themes::DEFAULT_DARK] {
            let theme = reg.get(name).unwrap();
            let c = theme.colors();
            let chip = RichColors::from_theme(&theme).code_bg;
            // The timeline paints messages on the editor ground.
            for ground in [c.editor_background, c.surface_background] {
                let r = ratio(chip, ground);
                assert!(
                    r >= 1.08,
                    "{name}: code chip invisible on message ground ({r:.2}:1)"
                );
            }
        }
    });
}

#[gpui::test]
fn a_faded_palette_dims_every_colour_the_rich_text_draws_with(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        let reg = themes::ThemeRegistry::global(cx);
        for name in [themes::DEFAULT_LIGHT, themes::DEFAULT_DARK] {
            let theme = reg.get(name).unwrap();
            let base = RichColors::from_theme(&theme);
            // The timeline paints messages on the editor ground.
            let ground = theme.colors().editor_background;
            let faded = base.faded(0.5, ground);
            for (label, before, after) in [
                ("text", base.text, faded.text),
                ("hover", base.hover, faded.hover),
                ("muted", base.muted, faded.muted),
                ("link", base.link, faded.link),
                ("code_bg", base.code_bg, faded.code_bg),
                ("border", base.border, faded.border),
                ("mention_bg", base.mention_bg, faded.mention_bg),
                ("mention_text", base.mention_text, faded.mention_text),
                ("raised", base.raised, faded.raised),
                ("success", base.success, faded.success),
                ("on_success", base.on_success, faded.on_success),
                ("subtle", base.subtle, faded.subtle),
                ("code_keyword", base.code_keyword, faded.code_keyword),
                ("code_string", base.code_string, faded.code_string),
                ("code_function", base.code_function, faded.code_function),
                ("code_comment", base.code_comment, faded.code_comment),
                ("code_number", base.code_number, faded.code_number),
                ("code_type", base.code_type, faded.code_type),
                ("chart_1", base.chart[0], faded.chart[0]),
                ("chart_8", base.chart[7], faded.chart[7]),
                ("accent", base.accent, faded.accent),
            ] {
                if before != ground {
                    assert_ne!(before, after, "{name}: {label} kept its full strength");
                }
                assert_eq!(
                    after,
                    themes::color::faded(before, ground, 0.5),
                    "{name}: {label} is not faded over the row ground"
                );
                let rgba = themes::color::hsla_to_rgba(after);
                assert!(
                    (rgba.a - 1.0).abs() < 0.001,
                    "{name}: {label} is not opaque after fading: {rgba:?}"
                );
            }
        }
    });
}

/// Parses every message as one code block without a language.
struct Fenced;

impl ContentParser for Fenced {
    fn parse(&self, m: &Message) -> RichText {
        RichText {
            blocks: Arc::from(vec![Block::Code {
                lang: None,
                text: m.text.clone(),
                links: Default::default(),
            }]),
        }
    }
}

#[gpui::test]
fn repaints_reuse_the_highlighted_code_block(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut s = src();
    s.parser = Some(Arc::new(Fenced));
    reduce(
        &mut s.state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![msg("C1", "1000.000001", "fn main() {\n    let x = 1;\n}")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let e = cx.new(|_| s);
    let (view, vcx) = cx.add_window_view(move |_w, cx| Timeline::new(e, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let built = components::code_block_builds();
    assert!(built >= 1, "the code block was highlighted");
    for _ in 0..2 {
        view.update(vcx, |_, cx| cx.notify());
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    assert_eq!(
        components::code_block_builds(),
        built,
        "an unchanged window is not highlighted again"
    );
}

#[test]
fn a_fenced_code_block_carries_its_syntax_spans() {
    let s = src();
    let rt = RichText {
        blocks: Arc::from(vec![Block::Code {
            lang: Some(Arc::from("rust")),
            text: Arc::from("let theme = cx.global::<Theme>();"),
            links: Default::default(),
        }]),
    };
    let nodes = build_nodes(&rt, &rcx(&s));
    match &nodes[0] {
        Node::Code { lang, text, .. } => {
            let block = components::code_block(lang.as_deref(), text);
            assert_eq!(block.lines.len(), 1);
            assert_eq!(
                block.lines[0].0.as_ref(),
                "let theme = cx.global::<Theme>();"
            );
            assert!(
                !block.lines[0].1.is_empty(),
                "the keywords and the type are coloured"
            );
        }
        n => panic!("not code: {n:?}"),
    }
}

/// A link card as a provider's unfurl gives it: a title that links to `url`.
fn link_card(url: Option<&str>, body: Vec<Block>) -> Block {
    Block::Card(domain::Card {
        color: None,
        author: None,
        title: Some(match url {
            Some(url) => Inline::Link {
                url: url.into(),
                label: Some("A pull request".into()),
                style: Style::default(),
            },
            None => text("A pull request"),
        }),
        body,
        fields: vec![],
        image: None,
        thumb: None,
        footer: None,
    })
}

fn cards_drawn(blocks: Vec<Block>, replaced: &[&str]) -> usize {
    let s = src();
    let replaced: Vec<gpui::SharedString> =
        replaced.iter().map(|u| (*u).to_owned().into()).collect();
    let mut cx = rcx(&s);
    cx.replaced_cards = &replaced;
    let rt = RichText {
        blocks: Arc::from(blocks),
    };
    build_nodes(&rt, &cx)
        .iter()
        .filter(|n| matches!(n, Node::Card { .. }))
        .count()
}

#[test]
fn a_card_whose_title_links_to_a_replaced_url_is_not_drawn() {
    const U: &str = "https://example.test/acme/app/pull/385";
    let card = || vec![link_card(Some(U), vec![])];
    assert_eq!(cards_drawn(card(), &[]), 1, "nothing replaces it");
    assert_eq!(cards_drawn(card(), &[U]), 0);
    // Only a trailing `/` may differ, on either side.
    assert_eq!(
        cards_drawn(card(), &["https://example.test/acme/app/pull/385/"]),
        0
    );
    assert_eq!(
        cards_drawn(
            vec![link_card(
                Some("https://example.test/acme/app/pull/385/"),
                vec![]
            )],
            &[U]
        ),
        0
    );
}

#[test]
fn only_the_card_of_the_replaced_url_goes() {
    const U: &str = "https://example.test/acme/app/pull/385";
    let other = "https://example.test/acme/app/pull/386";
    let s = src();
    let replaced = [gpui::SharedString::from(U)];
    let mut cx = rcx(&s);
    cx.replaced_cards = &replaced;
    let rt = RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![text("see the two links")]),
            link_card(Some(U), vec![]),
            link_card(Some(other), vec![]),
        ]),
    };
    let nodes = build_nodes(&rt, &cx);
    // The text stays, and the one card left is the other link's.
    assert_eq!(nodes.len(), 2, "{nodes:?}");
    assert!(matches!(nodes[0], Node::Text(_)));
    let Node::Card { children, .. } = &nodes[1] else {
        panic!("not a card: {:?}", nodes[1]);
    };
    let Node::CardTitle(title) = &children[0] else {
        panic!("not a title: {:?}", children[0]);
    };
    assert!(
        title
            .spans
            .iter()
            .any(|s| matches!(&s.role, Some(Role::Link(url)) if url.as_ref() == other)),
        "{title:?}"
    );
}

/// What the match does not look through today: a different path, query or
/// fragment, a title that is no link, and a link that is only in the body.
#[test]
fn a_card_that_does_not_name_the_url_in_its_title_link_stays() {
    const U: &str = "https://example.test/acme/app/pull/385";
    for title in [
        "https://example.test/acme/app/pull/385/files",
        "https://example.test/acme/app/pull/385?diff=split",
        "https://example.test/acme/app/pull/385#discussion-1",
        "https://example.test/acme/app/pull/38",
    ] {
        assert_eq!(
            cards_drawn(vec![link_card(Some(title), vec![])], &[U]),
            1,
            "{title}"
        );
    }
    assert_eq!(cards_drawn(vec![link_card(None, vec![])], &[U]), 1);
    let body = vec![Block::Paragraph(vec![Inline::Link {
        url: U.into(),
        label: None,
        style: Style::default(),
    }])];
    assert_eq!(cards_drawn(vec![link_card(None, body)], &[U]), 1);
}

/// The webinar slot is one more header action beside the live call one, and
/// draws nothing where the host passes none (the desktop app passes none).
#[gpui::test]
fn the_header_webinar_action_sits_beside_the_live_call_action(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let l = log.clone();
    let actions = components::HeaderActions {
        live_call: Some(Rc::new(|_, _, _| {})),
        webinar: Some(components::HeaderAction {
            label: "Start a webinar".into(),
            run: Rc::new(move |c, _, _| l.borrow_mut().push(format!("webinar:{}", c.0))),
        }),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: src(),
        conversation: domain::test_support::conv("C1", "general"),
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let live_call = cx.debug_bounds("header-live-call").expect("live call");
    let webinar = cx.debug_bounds("header-webinar").expect("webinar");
    assert!(
        (webinar.center().y - live_call.center().y).abs() < gpui::px(2.0),
        "one row"
    );
    assert!(webinar.origin.x != live_call.origin.x);
    cx.simulate_click(webinar.center(), gpui::Modifiers::none());
    assert_eq!(*log.borrow(), ["webinar:C1"]);
}

#[gpui::test]
fn a_header_without_a_webinar_action_draws_none(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let actions = components::HeaderActions {
        live_call: Some(std::rc::Rc::new(|_, _, _| {})),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: src(),
        conversation: domain::test_support::conv("C1", "general"),
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("header-live-call").is_some());
    assert!(cx.debug_bounds("header-webinar").is_none());
}

#[test]
fn a_check_item_keeps_its_state_as_a_check_node() {
    let item = |label: &str, checked: bool| Block::List {
        style: domain::ListStyle::Check { checked },
        indent: 1,
        items: vec![vec![text(label)]],
    };
    let rt = RichText {
        blocks: Arc::from(vec![item("Ship it", false), item("Write it", true)]),
    };
    let s = src();
    let nodes = build_nodes(&rt, &rcx(&s));
    assert_eq!(nodes.len(), 2);
    match (&nodes[0], &nodes[1]) {
        (
            Node::Check {
                indent: 1,
                checked: false,
                items: a,
            },
            Node::Check {
                indent: 1,
                checked: true,
                items: b,
            },
        ) => {
            assert_eq!(a[0].text, "Ship it");
            assert_eq!(b[0].text, "Write it");
        }
        n => panic!("not check nodes: {n:?}"),
    }
}

#[test]
fn hide_cards_drops_cards_and_images_but_keeps_text() {
    let s = src();
    let rt = RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![text("hi")]),
            link_card(Some("https://example.com/a"), vec![]),
            Block::Image {
                source: domain::ImageRef::Web("https://example.com/i.png".into()),
                alt: "pic".into(),
                title: None,
            },
        ]),
    };
    assert!(components::rich_text::has_previews(&rt));
    assert_eq!(build_nodes(&rt, &rcx(&s)).len(), 3);
    let mut hidden = rcx(&s);
    hidden.hide_cards = true;
    assert_eq!(build_nodes(&rt, &hidden).len(), 1, "only the text stays");
    assert!(!components::rich_text::has_previews(&para(vec![text(
        "hi"
    )])));
}

#[gpui::test]
fn a_code_block_has_a_language_label_and_a_copy_button(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut s = src();
    s.parser = Some(Arc::new(Fenced));
    reduce(
        &mut s.state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![msg("C1", "1000.000001", "fn main() {\n    let x = 1;\n}")],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let e = cx.new(|_| s);
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(e, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("code-language-rust").is_some(), "label");
    let copy = vcx.debug_bounds("code-copy").expect("copy button");
    vcx.simulate_click(copy.center(), gpui::Modifiers::none());
    assert_eq!(
        vcx.read_from_clipboard().and_then(|i| i.text()).as_deref(),
        Some("fn main() {\n    let x = 1;\n}")
    );
}

#[test]
fn fence_aliases_and_the_extra_languages_are_coloured() {
    for (tag, line) in [
        ("kt", "fun main() {}"),
        ("swift", "func f() {}"),
        ("php", "function f() {}"),
        ("js", "const a = 1;"),
    ] {
        let block = components::code_block(Some(tag), line);
        assert!(!block.lines[0].1.is_empty(), "{tag}");
    }
    let unknown = components::code_block(Some("zzz"), "let a = 1;");
    assert!(unknown.lines[0].1.is_empty());
}

#[test]
fn only_the_first_lines_of_a_long_block_are_coloured() {
    let text = "let a = 1;\n".repeat(components::snippet::MAX_LINES + 1);
    let block = components::code_block(Some("rust"), &text);
    assert!(!block.lines[0].1.is_empty());
    assert!(block.lines[components::snippet::MAX_LINES].1.is_empty());
}

/// Both header shapes stack the name (`font.size.xl`) over a second line
/// (`font.size.xs`): the header holds both line boxes and the 1 px rule, and
/// what hangs under it (the pins popover) starts below that.
#[gpui::test]
fn the_conversation_header_holds_both_of_its_lines(cx: &mut TestAppContext) {
    let mut s = src();
    let mut channel = domain::test_support::conv("C1", "general");
    channel.topic = Arc::from("see <https://a.test/x|docs>");
    s.state.conversations.insert(cid("C1"), channel.clone());
    let mut dm = channel.clone();
    dm.id = cid("D1");
    dm.kind = domain::ConversationKind::Direct;
    dm.peer = Some(uid("u2"));
    let big = r#""font.size.xl": 26, "font.size.xs": 18"#;

    let cx = header_of(cx, s, channel.clone());
    cx.update(|_, cx| common::apply_theme(cx, big));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let header = cx.debug_bounds("conversation-header").expect("header");
    assert_eq!(header.size.height, gpui::px(72.0), "channel");
    let topic = cx.debug_bounds("conversation-topic").expect("topic");
    assert_eq!(topic.size.height, gpui::px(29.0), "topic");
    assert_eq!(
        components::header::total_height(&channel),
        header.size.height + themes::metrics::LAYOUT_TAB_HEIGHT,
        "anchor under the tabs"
    );
    assert_eq!(
        components::header::total_height(&dm),
        gpui::px(72.0),
        "anchor under a direct message's header"
    );
}

/// Without a profile to show, a user mention is no link.
#[gpui::test]
fn header_user_mention_is_not_a_link_without_a_profile_screen(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let mut s = src();
    s.parser = Some(Arc::new(UserTopic));
    s.no_profiles = true;
    let mut conversation = domain::test_support::conv("C1", "general");
    conversation.topic = Arc::from("anything");
    let actions = components::HeaderActions {
        user: Some(Rc::new({
            let o = opened.clone();
            move |u, _, _| o.borrow_mut().push(format!("u:{}", u.0))
        })),
        group: Some(Rc::new({
            let o = opened.clone();
            move |g, _, _| o.borrow_mut().push(format!("g:{g}"))
        })),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation,
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let topic = cx.debug_bounds("conversation-topic").expect("topic");
    let y = topic.origin.y + topic.size.height / 2.0;
    cx.simulate_click(
        gpui::point(topic.origin.x + gpui::px(4.0), y),
        gpui::Modifiers::none(),
    );
    assert!(opened.borrow().is_empty(), "{:?}", opened.borrow());
}

/// A tight row of a call whose pill is elsewhere (the title bar) still says the
/// workspace is read only.
#[gpui::test]
fn a_tight_header_without_the_pill_keeps_read_only(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut s = src();
    s.state.session = domain::Session::Expired;
    let actions = components::HeaderActions {
        in_call: true,
        width: Some(gpui::px(500.0)),
        ..Default::default()
    };
    let (_v, cx) = cx.add_window_view(|_, _| HeaderHost {
        src: s,
        conversation: domain::test_support::conv("C1", "general"),
        actions,
        offset: 0.0,
    });
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(cx.debug_bounds("header-read-only").is_some());
}

/// `rt` alone in a window, as wide as `width`.
struct Page {
    src: Src,
    rt: RichText,
    width: gpui::Pixels,
}

impl gpui::Render for Page {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .w(self.width)
            .child(render_rich_text(&self.rt, &rcx(&self.src)))
    }
}

fn page(cx: &mut TestAppContext, width: f32, blocks: Vec<Block>) -> &mut gpui::VisualTestContext {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_v, vcx) = cx.add_window_view(move |_, _| Page {
        src: src(),
        rt: RichText {
            blocks: Arc::from(blocks),
        },
        width: gpui::px(width),
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx
}

fn chart(kind: domain::ChartKind) -> Block {
    let series = |name: &str, values: [Option<f64>; 3]| domain::ChartSeries {
        name: name.into(),
        values: values.to_vec(),
    };
    Block::Chart(Arc::new(domain::Chart {
        title: "Tickets".into(),
        kind,
        categories: ["Week 1", "Week 2", "Week 3"].map(Into::into).to_vec(),
        series: vec![
            series("Open", [Some(4.0), None, Some(1200.5)]),
            series("Closed", [Some(-2.0), Some(3.0), Some(7.0)]),
        ],
        x_label: Some("Week".into()),
        y_label: Some("Count".into()),
    }))
}

#[gpui::test]
fn every_kind_of_chart_is_drawn_and_read_out(cx: &mut TestAppContext) {
    use domain::ChartKind::*;
    let vcx = page(
        cx,
        600.0,
        vec![Line, Area, Bar, Pie].into_iter().map(chart).collect(),
    );
    let labels: Vec<String> = common::a11y_nodes(vcx)
        .into_iter()
        .filter(|(role, _)| role == "Image")
        .map(|(_, label)| label)
        .collect();
    let said = "Tickets; Count; Week; Week 1: Open 4, Closed -2; Week 2: Closed 3; Week 3: Open 1,200.5, Closed 7";
    assert_eq!(labels, [said; 4]);
}

#[gpui::test]
fn a_chart_names_its_series_and_tells_values_on_hover(cx: &mut TestAppContext) {
    let vcx = page(cx, 600.0, vec![chart(domain::ChartKind::Bar)]);
    let whole = vcx.debug_bounds("rich-chart").expect("the chart is drawn");
    for name in ["rich-chart-series-0", "rich-chart-series-1"] {
        let b = vcx.debug_bounds(name).expect(name);
        assert!(whole.contains(&b.center()), "{name} is inside the chart");
    }
    let band = vcx
        .debug_bounds("rich-chart-band-2")
        .expect("a band per category");
    vcx.simulate_mouse_move(band.center(), None, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.executor()
        .advance_clock(std::time::Duration::from_secs(1));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("tooltip-Week 3\nOpen 1,200.5\nClosed 7")
            .is_some(),
        "the tooltip holds the values of the hovered week"
    );
}

fn two_columns(lines: domain::GridLines) -> Block {
    let column = |share, block| domain::Column {
        share,
        align: domain::ColumnAlign::Start,
        blocks: vec![block],
    };
    Block::Columns(domain::Columns {
        label: None,
        lines,
        rows: vec![vec![
            column(3, Block::Paragraph(vec![text("wide")])),
            column(1, Block::Paragraph(vec![text("narrow")])),
        ]],
    })
}

#[gpui::test]
fn columns_share_the_width_and_wrap_when_narrow(cx: &mut TestAppContext) {
    let vcx = page(cx, 800.0, vec![two_columns(domain::GridLines::None)]);
    let (a, b) = (
        vcx.debug_bounds("rich-column-0-0").unwrap(),
        vcx.debug_bounds("rich-column-0-1").unwrap(),
    );
    assert_eq!(a.top(), b.top(), "side by side");
    let ratio = a.size.width / b.size.width;
    assert!((2.9..3.1).contains(&ratio), "3 to 1, got {ratio}");
}

#[gpui::test]
fn columns_stack_in_a_narrow_panel(cx: &mut TestAppContext) {
    let vcx = page(cx, 320.0, vec![two_columns(domain::GridLines::Outer)]);
    let (a, b) = (
        vcx.debug_bounds("rich-column-0-0").unwrap(),
        vcx.debug_bounds("rich-column-0-1").unwrap(),
    );
    assert!(b.top() >= a.bottom(), "below each other");
    assert!(a.right() <= gpui::px(320.0), "inside the panel");
}

#[gpui::test]
fn tiles_wrap_instead_of_hiding(cx: &mut TestAppContext) {
    let tile = |t: &str| domain::Tile {
        picture: None,
        title: vec![text(t)],
        subtitle: Vec::new(),
        body: Vec::new(),
    };
    let tiles = ["one", "two", "three"].map(tile).to_vec();
    let vcx = page(cx, 500.0, vec![Block::Tiles(tiles)]);
    let b = ["rich-tile-0", "rich-tile-1", "rich-tile-2"].map(|s| vcx.debug_bounds(s).unwrap());
    assert_eq!(b[0].top(), b[1].top());
    assert!(b[2].top() >= b[0].bottom());
    assert!(b.iter().all(|b| b.right() <= gpui::px(500.0)));
}

#[gpui::test]
fn an_unknown_block_without_text_is_still_visible(cx: &mut TestAppContext) {
    let vcx = page(
        cx,
        500.0,
        vec![Block::Unsupported {
            fallback: "".into(),
        }],
    );
    let b = vcx.debug_bounds("rich-unsupported").expect("it is drawn");
    assert!(b.size.height > gpui::px(12.0), "{b:?}");
}

/// A code block with a link over `the menu` and one that must not open.
fn linked_code() -> Block {
    let text = "the menu\nftp host // note";
    let link = |shown: &str, url: &str| {
        let at = text.find(shown).expect("in the text");
        domain::CodeLink {
            range: at..at + shown.len(),
            url: Arc::from(url),
        }
    };
    Block::Code {
        lang: Some(Arc::from("rust")),
        text: Arc::from(text),
        links: Arc::from(vec![
            link("the menu", "https://example.test/menu"),
            link("ftp", "ftp://example.test/menu"),
        ]),
    }
}

struct Linked {
    src: Src,
    rt: RichText,
    opened: std::rc::Rc<std::cell::RefCell<Vec<String>>>,
}

impl gpui::Render for Linked {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        let opened = self.opened.clone();
        let mut cx = rcx(&self.src);
        cx.on_open_url = Some(std::rc::Rc::new(move |url, _, _| {
            opened.borrow_mut().push(url);
        }));
        gpui::div()
            .w(gpui::px(600.0))
            .child(render_rich_text(&self.rt, &cx))
    }
}

#[gpui::test]
fn a_link_in_a_code_block_opens_and_copy_takes_its_label(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let opened: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
    let seen = opened.clone();
    let (_v, cx) = cx.add_window_view(move |_, _| Linked {
        src: src(),
        rt: RichText {
            blocks: Arc::from(vec![linked_code()]),
        },
        opened: seen,
    });
    cx.run_until_parked();
    cx.update(|w, cx| w.draw(cx).clear(cx));
    let first = cx
        .debug_bounds("code-link-line-0")
        .expect("the link's line");
    let second = cx
        .debug_bounds("code-link-line-1")
        .expect("the second line");
    for line in [first, second] {
        // The second line starts with an `ftp` link, which is never opened.
        cx.simulate_click(
            gpui::point(line.origin.x + gpui::px(4.0), line.center().y),
            gpui::Modifiers::none(),
        );
    }
    assert_eq!(*opened.borrow(), ["https://example.test/menu"]);
    let copy = cx.debug_bounds("code-copy").expect("copy button");
    cx.simulate_click(copy.center(), gpui::Modifiers::none());
    let copied = cx.read_from_clipboard().and_then(|c| c.text());
    assert_eq!(copied.as_deref(), Some("the menu\nftp host // note"));
}

#[gpui::test]
fn a_link_does_not_change_the_height_of_a_code_block(cx: &mut TestAppContext) {
    let Block::Code { lang, text, .. } = linked_code() else {
        unreachable!()
    };
    let plain = Block::Code {
        lang,
        text,
        links: Default::default(),
    };
    let linked = {
        let vcx = page(cx, 600.0, vec![linked_code(), paragraph_end()]);
        vcx.debug_bounds("code-copy").expect("copy");
        vcx.debug_bounds("code-body").expect("body").size
    };
    let vcx = page(cx, 600.0, vec![plain, paragraph_end()]);
    assert_eq!(vcx.debug_bounds("code-body").expect("body").size, linked);
}

#[gpui::test]
fn a_link_keeps_the_syntax_colours_under_and_around_it(cx: &mut TestAppContext) {
    use components::rich_text::code_line_highlights;
    use components::snippet_highlight::Class;
    cx.update(|cx| {
        themes::init_default(cx);
        let reg = themes::ThemeRegistry::global(cx);
        for name in [themes::DEFAULT_LIGHT, themes::DEFAULT_DARK] {
            let colors = RichColors::from_theme(&reg.get(name).unwrap());
            // `let u = "menu" x`: a link inside the string and one on plain text.
            let spans = [(0..3, Class::Keyword), (8..14, Class::String)];
            let url: Arc<str> = Arc::from("https://example.test/menu");
            let links = [(9..13, url.clone()), (15..16, url)];
            let plain = code_line_highlights(&spans, &[], &colors);
            let linked = code_line_highlights(&spans, &links, &colors);
            let at = |styles: &[(std::ops::Range<usize>, gpui::HighlightStyle)], i: usize| {
                styles
                    .iter()
                    .find(|(r, _)| r.contains(&i))
                    .map(|(_, style)| *style)
                    .unwrap_or_default()
            };
            for i in [0, 4, 8, 9, 12, 13] {
                assert_eq!(at(&linked, i).color, at(&plain, i).color, "{name} {i}");
                assert_eq!(
                    at(&linked, i).underline.is_some(),
                    (9..13).contains(&i),
                    "{name} {i}"
                );
            }
            assert_eq!(at(&linked, 15).color, Some(colors.link), "{name}");
            assert!(at(&linked, 15).underline.is_some(), "{name}");
        }
    });
}

fn paragraph_end() -> Block {
    Block::Paragraph(vec![Inline::Text {
        text: "end".into(),
        style: Style::default(),
    }])
}

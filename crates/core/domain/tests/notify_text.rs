//! The notification body reads like the timeline: mentions by name, links by
//! label, markers gone, blocks flattened to lines, cut with an ellipsis.

use std::collections::HashMap;
use std::sync::Arc;

use domain::notify::{BODY_MAX_CHARS, NotifyContext, NotifyNames, cut_body, decide, readable_text};
use domain::test_support::{cid, conv, msg, uid};
use domain::{
    Block, Broadcast, ConversationId, EmojiRef, FileId, Inline, ListStyle, RichText, Style, UserId,
};
use settings::{DesktopNotifications, NotificationSettings, WorkspaceKey};

#[derive(Default)]
struct Names {
    users: HashMap<&'static str, &'static str>,
    convs: HashMap<&'static str, &'static str>,
    groups: HashMap<&'static str, &'static str>,
}

impl NotifyNames for Names {
    fn user(&self, id: &UserId) -> Option<Arc<str>> {
        self.users.get(&*id.0).map(|n| Arc::from(*n))
    }
    fn conversation(&self, id: &ConversationId) -> Option<Arc<str>> {
        self.convs.get(&*id.0).map(|n| Arc::from(*n))
    }
    fn group(&self, id: &str) -> Option<Arc<str>> {
        self.groups.get(id).map(|n| Arc::from(*n))
    }
}

fn names() -> Names {
    Names {
        users: HashMap::from([("U9", "Bea Diaz")]),
        convs: HashMap::from([("C7", "general")]),
        groups: HashMap::from([("S1", "devs")]),
    }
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

fn read(r: &RichText) -> String {
    readable_text(r, &names(), "Unknown")
}

#[test]
fn a_user_mention_reads_as_the_members_name() {
    let r = para(vec![
        text("hi "),
        Inline::User {
            id: uid("U9"),
            label: None,
        },
    ]);
    assert_eq!(read(&r), "hi @Bea Diaz");
}

#[test]
fn an_unknown_user_reads_as_its_label_or_the_fallback_never_the_id() {
    let unlabelled = para(vec![Inline::User {
        id: uid("U404"),
        label: None,
    }]);
    assert_eq!(read(&unlabelled), "@Unknown");
    let labelled = para(vec![Inline::User {
        id: uid("U404"),
        label: Some("ann".into()),
    }]);
    assert_eq!(read(&labelled), "@ann");
}

#[test]
fn channel_group_and_broadcast_mentions_read_as_names() {
    let r = para(vec![
        Inline::Conversation {
            id: cid("C7"),
            label: None,
        },
        text(" "),
        Inline::Conversation {
            id: cid("C8"),
            label: Some("random".into()),
        },
        text(" "),
        Inline::Group {
            id: "S1".into(),
            label: None,
        },
        text(" "),
        Inline::Group {
            id: "S2".into(),
            label: Some("@ops".into()),
        },
        text(" "),
        Inline::Broadcast(Broadcast::Here),
        text(" "),
        Inline::Broadcast(Broadcast::Channel),
        text(" "),
        Inline::Broadcast(Broadcast::Everyone),
    ]);
    assert_eq!(
        read(&r),
        "#general #random @devs @ops @here @channel @everyone"
    );
}

#[test]
fn links_read_as_their_label_or_url() {
    let r = para(vec![
        Inline::Link {
            url: "https://example.test/a".into(),
            label: Some("the docs".into()),
            style: Style::default(),
        },
        text(" and "),
        Inline::Link {
            url: "https://example.test/b".into(),
            label: None,
            style: Style::default(),
        },
        text(" or https://example.test/c"),
    ]);
    assert_eq!(
        read(&r),
        "the docs and https://example.test/b or https://example.test/c"
    );
}

#[test]
fn styles_and_code_keep_their_text_only() {
    let bold = Style {
        bold: true,
        italic: true,
        strike: true,
        underline: false,
    };
    let r = RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![
                Inline::Text {
                    text: "loud".into(),
                    style: bold,
                },
                text(" "),
                Inline::Code("x = 1".into()),
            ]),
            Block::Code {
                lang: None,
                text: "fn main() {}".into(),
                links: Default::default(),
            },
        ]),
    };
    assert_eq!(read(&r), "loud x = 1\nfn main() {}");
}

#[test]
fn emoji_read_as_the_character_or_the_custom_shortcode() {
    let r = para(vec![
        Inline::Emoji(EmojiRef {
            shortcode: "tada".into(),
            unicode: Some("\u{1f389}".into()),
            skin_tone: None,
        }),
        text(" "),
        Inline::Emoji(EmojiRef {
            shortcode: "partyparrot".into(),
            unicode: None,
            skin_tone: None,
        }),
    ]);
    assert_eq!(read(&r), "\u{1f389} :partyparrot:");
}

#[test]
fn quotes_and_lists_flatten_to_lines_with_whitespace_collapsed() {
    let r = RichText {
        blocks: Arc::from(vec![
            Block::Paragraph(vec![text("  a \t  b  "), Inline::LineBreak, text("c")]),
            Block::Quote(vec![Block::Paragraph(vec![text("quoted   line")])]),
            Block::Divider,
            Block::List {
                style: ListStyle::Bullet,
                indent: 0,
                items: vec![vec![text("one")], vec![text(" two ")]],
            },
            Block::Paragraph(vec![text("   ")]),
        ]),
    };
    assert_eq!(read(&r), "a b\nc\nquoted line\none\ntwo");
}

#[test]
fn a_long_body_is_cut_with_an_ellipsis() {
    let long = "word ".repeat(100);
    let cut = cut_body(long.trim());
    assert_eq!(cut.chars().count(), BODY_MAX_CHARS);
    assert!(cut.ends_with('\u{2026}'), "{cut}");
    assert_eq!(cut_body("short"), "short");
    let exact = "x".repeat(BODY_MAX_CHARS);
    assert_eq!(cut_body(&exact), exact);
}

fn ctx_decide(
    s: &NotificationSettings,
    m: &domain::Message,
    readable: Option<&str>,
) -> Option<domain::notify::Notification> {
    let me = uid("u1");
    let owned = readable.map(str::to_string);
    let build = move || owned.clone().unwrap_or_default();
    let build: &dyn Fn() -> String = &build;
    let ctx = NotifyContext {
        settings: s,
        self_user: &me,
        now: jiff::civil::time(12, 0, 0, 0),
        now_unix: 0,
        weekday: jiff::civil::Weekday::Monday,
        dnd: None,
        prefs: None,
        extras: None,
        thread_followed: false,
        thread_started_by_me: false,
        focused: None,
        window_active: false,
        user_groups: None,
        provider_keywords: &[],
        readable: readable.is_some().then_some(build),
    };
    decide(
        &ctx,
        &WorkspaceKey::new("fake", "w1"),
        &conv("c1", "gen"),
        m,
        "Ann",
    )
}

#[test]
fn the_body_is_the_readable_text_when_given() {
    let s = NotificationSettings {
        desktop: DesktopNotifications::All,
        ..Default::default()
    };
    let m = msg("c1", "1.1", "hi <@U9>");
    let n = ctx_decide(&s, &m, Some("hi @Bea Diaz")).unwrap();
    assert_eq!(&*n.text, "hi @Bea Diaz");
    // Long readable text is cut with an ellipsis.
    let long = "y".repeat(500);
    let n = ctx_decide(&s, &m, Some(&long)).unwrap();
    assert_eq!(n.text.chars().count(), BODY_MAX_CHARS);
    assert!(n.text.ends_with('\u{2026}'));
}

#[test]
fn a_hidden_preview_never_shows_the_readable_text_or_file_name() {
    let s = NotificationSettings {
        desktop: DesktopNotifications::All,
        show_preview: false,
        ..Default::default()
    };
    let mut m = msg("c1", "1.1", "secret");
    m.files = Arc::from(vec![file("plan.pdf", None)]);
    let n = ctx_decide(&s, &m, Some("secret")).unwrap();
    assert_eq!(&*n.text, "");
    assert_eq!(n.file_count, 0);
    assert_eq!(n.file_name, None);
}

#[test]
fn a_files_only_message_names_its_first_file() {
    let s = NotificationSettings {
        desktop: DesktopNotifications::All,
        ..Default::default()
    };
    let mut m = msg("c1", "1.1", "");
    m.files = Arc::from(vec![file("q3.pdf", Some("Q3 plan")), file("b.png", None)]);
    let n = ctx_decide(&s, &m, Some("")).unwrap();
    assert_eq!(&*n.text, "");
    assert_eq!(n.file_count, 2);
    assert_eq!(n.file_name.as_deref(), Some("Q3 plan"));
    m.files = Arc::from(vec![file("q3.pdf", None)]);
    let n = ctx_decide(&s, &m, Some("")).unwrap();
    assert_eq!(n.file_name.as_deref(), Some("q3.pdf"));
}

fn file(name: &str, title: Option<&str>) -> domain::FileRef {
    domain::FileRef {
        id: FileId(Arc::from(name)),
        name: Arc::from(name),
        title: title.map(Arc::from),
        mime: Arc::from("application/pdf"),
        size: 1,
        kind: domain::FileKind::Other,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: None,
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: Default::default(),
    }
}

/// The body is built (the message parsed) only for a notification that shows it.
#[test]
fn the_readable_text_is_built_only_when_shown() {
    let calls = std::cell::Cell::new(0);
    let build = || {
        calls.set(calls.get() + 1);
        String::from("x")
    };
    let me = uid("u1");
    let decide_with = |s: &NotificationSettings, c: &domain::Conversation| {
        let ctx = NotifyContext {
            settings: s,
            self_user: &me,
            now: jiff::civil::time(12, 0, 0, 0),
            now_unix: 0,
            weekday: jiff::civil::Weekday::Monday,
            dnd: None,
            prefs: None,
            extras: None,
            thread_followed: false,
            thread_started_by_me: false,
            focused: None,
            window_active: false,
            user_groups: None,
            provider_keywords: &[],
            readable: Some(&build),
        };
        decide(
            &ctx,
            &WorkspaceKey::new("fake", "w1"),
            c,
            &msg("c1", "1.1", "x"),
            "Ann",
        )
    };
    let hidden = NotificationSettings {
        desktop: DesktopNotifications::All,
        show_preview: false,
        ..Default::default()
    };
    assert!(decide_with(&hidden, &conv("c1", "gen")).is_some());
    let off = NotificationSettings {
        desktop: DesktopNotifications::None,
        ..Default::default()
    };
    assert!(decide_with(&off, &conv("c1", "gen")).is_none());
    assert_eq!(calls.get(), 0);
    let all = NotificationSettings {
        desktop: DesktopNotifications::All,
        ..Default::default()
    };
    assert!(decide_with(&all, &conv("c1", "gen")).is_some());
    assert_eq!(calls.get(), 1);
}

#[test]
fn a_picture_only_card_and_a_column_label_are_read_out() {
    let tile = domain::Tile {
        picture: Some(domain::Picture {
            source: domain::ImageRef::Web("https://example.com/a.png".into()),
            alt: "Outage map".into(),
        }),
        title: Vec::new(),
        subtitle: Vec::new(),
        body: Vec::new(),
    };
    let columns = domain::Columns {
        label: Some("Trend".into()),
        lines: domain::GridLines::None,
        rows: Vec::new(),
    };
    let r = RichText {
        blocks: vec![Block::Columns(columns), Block::Tiles(vec![tile])].into(),
    };
    assert_eq!(read(&r), "Trend\nOutage map");
}

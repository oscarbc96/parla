use crate::common::{Mode, assert_hello};
use std::sync::Arc;

use crate::common;

use components::{
    BookmarksBar, CollectionEvent, CollectionsSource, DueChoice, MessageAction, PinsPopover,
    SavedView, SendLaterConfig, ThreadsView, Timeline, TimelineSource, actions_for,
};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Bookmark, BookmarkId, Capabilities, ContentParser, ConversationId, DeliveryState, HistoryPage,
    InboxThread, Input, Member, Message, MessageId, MessageWindow, Page, Pin, SavedChange,
    SavedFilter, SavedItem, UserId, WorkspaceState, reduce,
};
use gpui::{App, AppContext as _, Entity, EventEmitter, TestAppContext, VisualTestContext};
use jiff::tz::TimeZone;
use settings::{Clock, WorkspaceKey};

fn m(ts: &str, author: &str, text: &str) -> Message {
    let mut x = msg("C1", ts, text);
    x.author = Some(uid(author));
    x
}

fn mid(ts: &str) -> MessageId {
    m(ts, "u2", "").id
}

/// A session stub: lists as the test sets them, inputs recorded.
struct Src {
    pins: Option<Vec<Pin>>,
    bookmarks: Option<Vec<Bookmark>>,
    saved: Option<Page<SavedItem>>,
    inbox: Option<Page<InboxThread>>,
    held: Vec<Message>,
    state: WorkspaceState,
    me: UserId,
    caps: Capabilities,
    url: Option<String>,
    inputs: Vec<Input>,
    opened: Vec<String>,
    pinned: Vec<(MessageId, bool)>,
    saved_calls: Vec<(MessageId, bool)>,
    remind: bool,
    reminded: Vec<(MessageId, i64)>,
    remind_zone: Option<jiff::tz::TimeZone>,
    parses: Arc<std::sync::atomic::AtomicUsize>,
    manage: bool,
    archive: bool,
    filter: SavedFilter,
}

/// Counts how often a preview parses message text.
struct CountingParser(Arc<std::sync::atomic::AtomicUsize>);

impl ContentParser for CountingParser {
    fn parse(&self, m: &Message) -> domain::RichText {
        domain::RichText::plain(&m.text)
    }
    fn parse_text(&self, text: &str) -> domain::RichText {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        domain::RichText::plain(text)
    }
}

impl Src {
    fn new() -> Src {
        let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
        state.members.insert(uid("u2"), member("u2", "Bob"));
        Src {
            pins: None,
            bookmarks: None,
            saved: None,
            inbox: None,
            held: vec![],
            state,
            me: uid("u1"),
            caps: Capabilities::default(),
            url: None,
            inputs: vec![],
            opened: vec![],
            pinned: vec![],
            saved_calls: vec![],
            remind: false,
            reminded: vec![],
            remind_zone: None,
            parses: Arc::default(),
            manage: false,
            archive: false,
            filter: SavedFilter::default(),
        }
    }
}

impl CollectionsSource for Src {
    fn pins(&self, _: &ConversationId) -> Option<&[Pin]> {
        self.pins.as_deref()
    }
    fn bookmarks(&self, _: &ConversationId) -> Option<&[Bookmark]> {
        self.bookmarks.as_deref()
    }
    fn saved(&self) -> Option<&Page<SavedItem>> {
        self.saved.as_ref()
    }
    fn thread_inbox(&self) -> Option<&Page<InboxThread>> {
        self.inbox.as_ref()
    }
    fn saved_manage(&self) -> bool {
        self.manage
    }
    fn saved_archive(&self) -> bool {
        self.archive
    }
    fn saved_filter(&self) -> SavedFilter {
        self.filter
    }
    fn referenced(&self, id: &MessageId) -> Option<&Message> {
        self.held.iter().find(|m| &m.id == id)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn conversation_label(&self, _: &ConversationId, _: &App) -> String {
        "#design-system".into()
    }
    fn content(&self) -> Arc<dyn ContentParser> {
        Arc::new(CountingParser(self.parses.clone()))
    }
    fn time_config(&self, _: &App) -> SendLaterConfig {
        SendLaterConfig {
            presets: vec!["in 2h".into(), "tomorrow 09:00".into()],
            zone: TimeZone::UTC,
            clock: Clock::H24,
            server: false,
        }
    }
    fn dispatch(&mut self, input: Input, _: &mut App) {
        if let Input::SavedFilter(f) = &input {
            self.filter = *f;
        }
        self.inputs.push(input);
    }
    fn open_external(&mut self, url: &str, _: &mut App) {
        self.opened.push(url.to_string());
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
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn web_url(&self, _: &MessageId) -> Option<String> {
        self.url.clone()
    }
    fn set_pinned(&mut self, id: MessageId, pinned: bool, _: &mut App) {
        self.pinned.push((id, pinned));
    }
    fn set_saved(&mut self, id: MessageId, saved: bool, _: &mut App) {
        self.saved_calls.push((id, saved));
    }
    fn can_remind(&self) -> bool {
        self.remind
    }
    fn remind_about(&mut self, id: MessageId, at: i64, _: &mut App) {
        self.reminded.push((id, at));
    }
    fn reminder_zone(&self, _: &App) -> Option<jiff::tz::TimeZone> {
        self.remind_zone.clone()
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn src(cx: &mut TestAppContext, f: impl FnOnce(&mut Src)) -> Entity<Src> {
    let mut s = Src::new();
    f(&mut s);
    cx.new(|_| s)
}

fn pin(ts: &str, at: i64) -> Pin {
    Pin {
        message: mid(ts),
        by: None,
        at,
    }
}

/// Collects the events a view emits.
fn events<V: EventEmitter<CollectionEvent> + 'static>(
    view: &Entity<V>,
    vcx: &mut VisualTestContext,
) -> Arc<std::sync::Mutex<Vec<CollectionEvent>>> {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let l = log.clone();
    vcx.update(|_, cx| {
        cx.subscribe(view, move |_, ev: &CollectionEvent, _| {
            l.lock().unwrap().push(ev.clone())
        })
        .detach();
    });
    log
}

#[gpui::test]
fn previews_parse_each_message_once(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.pins = Some(vec![pin("1000.000001", 10), pin("2000.000001", 20)]);
        s.held = vec![
            m("1000.000001", "u2", "old pin"),
            m("2000.000001", "u2", "new pin"),
        ];
    });
    let parses = s.read_with(cx, |s, _| s.parses.clone());
    let s2 = s.clone();
    let (v, vcx) = cx.add_window_view(move |_w, cx| PinsPopover::new(s2, cid("C1"), cx));
    for _ in 0..3 {
        vcx.update(|_, cx| v.read(cx).rows(cx)).expect("loaded");
    }
    assert_eq!(parses.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[gpui::test]
fn pins_header_has_the_channel_and_a_close_button(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.pins = Some(vec![]);
    });
    let (v, vcx) = cx.add_window_view(move |_w, cx| PinsPopover::new(s, cid("C1"), cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let log = events(&v, vcx);
    let b = vcx.debug_bounds("pins-close").expect("close button");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(*log.lock().unwrap(), [CollectionEvent::Close]);
}

#[gpui::test]
fn pins_popover_lists_and_jumps(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.pins = Some(vec![pin("1000.000001", 10), pin("2000.000001", 20)]);
        s.held = vec![
            m("1000.000001", "u2", "old pin"),
            m("2000.000001", "u2", "new pin"),
        ];
    });
    let s2 = s.clone();
    let (v, vcx) = cx.add_window_view(move |_w, cx| PinsPopover::new(s2, cid("C1"), cx));
    // Opening asks the session for the list.
    s.read_with(vcx, |s, _| {
        assert!(matches!(&s.inputs[..], [Input::OpenPins(c)] if *c == cid("C1")))
    });
    let rows = vcx.update(|_, cx| v.read(cx).rows(cx)).expect("loaded");
    // Newest pin first, with the author and text.
    let texts: Vec<_> = rows.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(texts, ["new pin", "old pin"]);
    assert_eq!(rows[0].author.as_ref(), "Bob");

    let log = events(&v, vcx);
    v.update(vcx, |v, cx| v.unpin(mid("2000.000001"), cx));
    s.read_with(vcx, |s, _| {
        assert!(matches!(
            s.inputs.last(),
            Some(Input::SetPinned { id, pinned: false }) if *id == mid("2000.000001")
        ))
    });
    v.update(vcx, |v, cx| v.jump(mid("1000.000001"), cx));
    assert_eq!(
        *log.lock().unwrap(),
        [
            CollectionEvent::OpenMessage(mid("1000.000001")),
            CollectionEvent::Close
        ]
    );

    // A pin whose message is not held yet reads as loading, not blank.
    s.update(vcx, |s, cx| {
        s.held.clear();
        cx.notify();
    });
    let rows = vcx.update(|_, cx| v.read(cx).rows(cx)).unwrap();
    assert!(rows.iter().all(|r| r.loading));
}

fn bookmark(id: &str, title: &str, link: &str) -> Bookmark {
    Bookmark {
        id: BookmarkId(Arc::from(id)),
        conversation: cid("C1"),
        title: Arc::from(title),
        link: Arc::from(link),
        emoji: None,
    }
}

#[gpui::test]
fn bookmarks_bar_opens_safe_links_only(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.bookmarks = Some(vec![
            bookmark("B1", "Docs", "https://example.com/docs"),
            bookmark("B2", "Mail", "mailto:team@example.com"),
            bookmark("B3", "Evil", "javascript:alert(1)"),
            bookmark("B4", "File", "file:///etc/passwd"),
        ]);
    });
    let s2 = s.clone();
    let (bar, vcx) = cx.add_window_view(move |_w, cx| BookmarksBar::new(s2, cid("C1"), cx));
    s.read_with(vcx, |s, _| {
        assert!(matches!(&s.inputs[..], [Input::OpenBookmarks(c)] if *c == cid("C1")))
    });
    let chips = vcx.update(|_, cx| bar.read(cx).chips(cx)).expect("loaded");
    assert_eq!(
        chips.iter().map(|c| c.safe).collect::<Vec<_>>(),
        [true, true, false, false]
    );
    for (id, expect) in [
        ("B1", true),
        ("B2", true),
        ("B3", false),
        ("B4", false),
        ("nope", false),
    ] {
        let got = bar.update(vcx, |b, cx| b.open(&BookmarkId(Arc::from(id)), cx));
        assert_eq!(got, expect, "{id}");
    }
    s.read_with(vcx, |s, _| {
        assert_eq!(
            s.opened,
            ["https://example.com/docs", "mailto:team@example.com"]
        )
    });

    // Adding needs a title and a safe link; removing dispatches.
    assert!(!bar.update(vcx, |b, cx| b.add("", "https://example.com", cx)));
    assert!(!bar.update(vcx, |b, cx| b.add("x", "javascript:1", cx)));
    assert!(bar.read_with(vcx, |b, _| b.add_invalid()));
    assert!(bar.update(vcx, |b, cx| b.add(
        " Roadmap ",
        " https://example.com/r ",
        cx
    )));
    bar.update(vcx, |b, cx| b.remove(BookmarkId(Arc::from("B1")), cx));
    s.read_with(vcx, |s, _| {
        let adds: Vec<_> = s
            .inputs
            .iter()
            .filter_map(|i| match i {
                Input::AddBookmark { title, link, .. } => {
                    Some((title.to_string(), link.to_string()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            adds,
            [("Roadmap".to_string(), "https://example.com/r".to_string())]
        );
        assert!(matches!(
            s.inputs.last(),
            Some(Input::RemoveBookmark { id, .. }) if id.0.as_ref() == "B1"
        ));
    });
}

#[gpui::test]
fn bookmarks_bar_edit_prefills_and_dispatches(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.bookmarks = Some(vec![bookmark("B1", "Docs", "https://example.com/docs")]);
    });
    let s2 = s.clone();
    let (bar, vcx) = cx.add_window_view(move |_w, cx| BookmarksBar::new(s2, cid("C1"), cx));
    let id = BookmarkId(Arc::from("B1"));

    assert!(!bar.update(vcx, |b, cx| b.start_edit(BookmarkId(Arc::from("nope")), cx)));
    assert!(bar.update(vcx, |b, cx| b.start_edit(id.clone(), cx)));
    assert_eq!(
        bar.read_with(vcx, |b, _| b.editing().cloned()),
        Some(id.clone())
    );
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("bookmarks-save").is_some());

    // Invalid input is refused and keeps the form open.
    assert!(!bar.update(vcx, |b, cx| b.edit(
        id.clone(),
        "",
        "https://example.com",
        cx
    )));
    assert!(!bar.update(vcx, |b, cx| b.edit(id.clone(), "x", "javascript:1", cx)));
    assert!(bar.read_with(vcx, |b, _| b.add_invalid() && b.editing().is_some()));
    s.read_with(vcx, |s, _| {
        assert!(
            !s.inputs
                .iter()
                .any(|i| matches!(i, Input::EditBookmark { .. }))
        )
    });

    assert!(bar.update(vcx, |b, cx| b.edit(
        id.clone(),
        " Handbook ",
        " https://example.com/h ",
        cx
    )));
    assert!(bar.read_with(vcx, |b, _| b.editing().is_none() && !b.add_invalid()));
    s.read_with(vcx, |s, _| {
        assert!(matches!(
            s.inputs.last(),
            Some(Input::EditBookmark { id, title, link, .. })
                if id.0.as_ref() == "B1"
                    && title.as_ref() == "Handbook"
                    && link.as_ref() == "https://example.com/h"
        ));
    });

    // Opening the add form closes the edit form.
    assert!(bar.update(vcx, |b, cx| b.start_edit(id.clone(), cx)));
    bar.update(vcx, |b, cx| b.toggle_add(cx));
    assert!(bar.read_with(vcx, |b, _| b.editing().is_none()));

    // A cancelled edit leaves the add form empty, not prefilled.
    assert!(bar.update(vcx, |b, cx| b.start_edit(id.clone(), cx)));
    bar.update(vcx, |b, cx| b.cancel(cx));
    bar.update(vcx, |b, cx| b.toggle_add(cx));
    assert!(bar.read_with(vcx, |b, cx| b.input_texts(cx)
        == (String::new(), String::new())));
    // And so does switching conversation mid-edit.
    assert!(bar.update(vcx, |b, cx| b.start_edit(id.clone(), cx)));
    bar.update(vcx, |b, cx| b.set_conversation(cid("C2"), cx));
    bar.update(vcx, |b, cx| b.toggle_add(cx));
    assert!(bar.read_with(vcx, |b, cx| b.input_texts(cx)
        == (String::new(), String::new())));
}

#[gpui::test]
fn bookmarks_bar_add_button_stays_inside_the_bar_with_three_chips(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.bookmarks = Some(vec![
            bookmark("B1", "Docs", "https://example.com/1"),
            bookmark("B2", "Roadmap", "https://example.com/2"),
            bookmark("B3", "Dashboard", "https://example.com/3"),
        ]);
    });
    let (_bar, vcx) = cx.add_window_view(move |_w, cx| BookmarksBar::new(s, cid("C1"), cx));
    vcx.run_until_parked();
    let bar = vcx.debug_bounds("bookmarks-bar").unwrap();
    let add = vcx.debug_bounds("bookmarks-add").unwrap();
    assert!(add.right() <= bar.right(), "{add:?} within {bar:?}");
    // The per-chip buttons stay in the tree.
    assert!(vcx.debug_bounds("bookmark-edit-2").is_some());
    assert!(vcx.debug_bounds("bookmark-remove-2").is_some());
}

#[gpui::test]
fn bookmarks_bar_open_form_hides_chips_so_the_fields_fit(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.bookmarks = Some(vec![
            bookmark("B1", "Docs", "https://example.com/1"),
            bookmark("B2", "Roadmap", "https://example.com/2"),
        ]);
    });
    let (bar, vcx) = cx.add_window_view(move |_w, cx| BookmarksBar::new(s, cid("C1"), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("bookmark-0").is_some());
    let id = BookmarkId(Arc::from("B2"));
    assert!(bar.update(vcx, |b, cx| b.start_edit(id, cx)));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("bookmark-0").is_none(),
        "chips hide while editing"
    );
    assert!(vcx.debug_bounds("bookmarks-save").is_some());
    bar.update(vcx, |b, cx| b.cancel(cx));
    bar.update(vcx, |b, cx| b.toggle_add(cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("bookmark-0").is_none(),
        "chips hide while adding"
    );
}

fn saved(ts: &str, at: i64, done: bool) -> SavedItem {
    SavedItem {
        message: mid(ts),
        saved_at: at,
        due: None,
        done,
        archived: false,
    }
}

#[gpui::test]
fn later_view_pages_and_removes(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.saved = Some(Page {
            items: vec![
                saved("1000.000001", 10, true),
                saved("2000.000001", 30, false),
                saved("3000.000001", 20, false),
            ],
            next: Some(Arc::from("c2")),
        });
        s.held = vec![m("2000.000001", "u2", "newer save")];
    });
    let s2 = s.clone();
    let (v, vcx) = cx.add_window_view(move |_w, cx| SavedView::new(s2, cx));
    s.read_with(vcx, |s, _| {
        assert!(matches!(&s.inputs[..], [Input::OpenSaved]))
    });
    let rows = vcx.update(|_, cx| v.read(cx).rows(cx)).expect("loaded");
    // Open items by newest save first, done ones last.
    assert_eq!(
        rows.iter()
            .map(|r| r.preview.message.ts.0.as_ref())
            .collect::<Vec<_>>(),
        ["2000.000001", "3000.000001", "1000.000001"]
    );
    assert_eq!(rows[0].preview.text, "newer save");
    assert!(rows[1].preview.loading && rows[2].done);

    // A next page is asked for once, and only while there is one.
    assert!(vcx.update(|_, cx| v.read(cx).has_more(cx)));
    v.update(vcx, |v, cx| v.more(cx));
    s.update(vcx, |s, cx| {
        s.saved.as_mut().unwrap().next = None;
        cx.notify();
    });
    v.update(vcx, |v, cx| v.more(cx));
    s.read_with(vcx, |s, _| {
        assert_eq!(
            s.inputs
                .iter()
                .filter(|i| matches!(i, Input::MoreSaved))
                .count(),
            1
        )
    });

    v.update(vcx, |v, cx| v.remove(mid("2000.000001"), cx));
    s.read_with(vcx, |s, _| {
        assert!(matches!(
            s.inputs.last(),
            Some(Input::SetSaved { id, saved: false }) if *id == mid("2000.000001")
        ))
    });
    let log = events(&v, vcx);
    v.update(vcx, |v, cx| v.open(mid("3000.000001"), cx));
    assert_eq!(
        *log.lock().unwrap(),
        [CollectionEvent::OpenMessage(mid("3000.000001"))]
    );
}

#[gpui::test]
fn threads_view_opens_thread_panel(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.inbox = Some(Page {
            items: vec![
                InboxThread {
                    root: mid("1000.000001"),
                    unread_replies: 0,
                    mentions: 0,
                    latest: domain::test_support::ts("5000.000001"),
                },
                InboxThread {
                    root: mid("2000.000001"),
                    unread_replies: 3,
                    mentions: 1,
                    latest: domain::test_support::ts("4000.000001"),
                },
            ],
            next: None,
        });
        s.held = vec![m("2000.000001", "u2", "root with replies")];
    });
    let s2 = s.clone();
    let (v, vcx) = cx.add_window_view(move |_w, cx| ThreadsView::new(s2, cx));
    s.read_with(vcx, |s, _| {
        assert!(matches!(&s.inputs[..], [Input::OpenThreadInbox]))
    });
    let rows = vcx.update(|_, cx| v.read(cx).rows(cx)).expect("loaded");
    // Unread threads come first even when another has newer activity.
    assert_eq!(rows[0].root.message, mid("2000.000001"));
    assert_eq!(rows[0].unread_replies, 3);
    let log = events(&v, vcx);
    v.update(vcx, |v, cx| v.open(rows[0].root.message.clone(), cx));
    assert_eq!(
        *log.lock().unwrap(),
        [CollectionEvent::OpenThread(mid("2000.000001"))]
    );
}

#[gpui::test]
fn threads_view_pages_on_more(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.inbox = Some(Page {
            items: vec![InboxThread {
                root: mid("1000.000001"),
                unread_replies: 0,
                mentions: 0,
                latest: domain::test_support::ts("5000.000001"),
            }],
            next: Some("c1".into()),
        });
        s.held = vec![m("1000.000001", "u2", "root")];
    });
    let s2 = s.clone();
    let (v, vcx) = cx.add_window_view(move |_w, cx| ThreadsView::new(s2, cx));
    assert!(vcx.update(|_, cx| v.read(cx).has_more(cx)));
    let b = vcx.debug_bounds("threads-more").expect("more button");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    s.read_with(vcx, |s, _| {
        assert!(matches!(
            &s.inputs[..],
            [Input::OpenThreadInbox, Input::MoreThreadInbox]
        ))
    });
    // On the last page there is nothing more to ask for.
    s.update(vcx, |s, _| s.inbox.as_mut().unwrap().next = None);
    v.update(vcx, |v, cx| v.more(cx));
    s.read_with(vcx, |s, _| assert_eq!(s.inputs.len(), 2));
}

fn timeline<'a>(
    cx: &'a mut TestAppContext,
    caps: Capabilities,
    url: Option<&str>,
    messages: Vec<Message>,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &'a mut VisualTestContext,
) {
    init(cx);
    let mut s = Src::new();
    s.caps = caps;
    s.url = url.map(str::to_string);
    reduce(
        &mut s.state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages,
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| s);
    let s2 = src.clone();
    let (t, vcx) = cx.add_window_view(move |_w, cx| Timeline::new(s2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (src, t, vcx)
}

#[gpui::test]
fn copy_link_writes_web_url(cx: &mut TestAppContext) {
    let (_s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        Some("https://example.com/archives/C1/p1000000001"),
        vec![m("1000.000001", "u2", "hello")],
    );
    assert!(t.update(vcx, |t, cx| t.copy_link(&mid("1000.000001"), cx)));
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://example.com/archives/C1/p1000000001")
    );
    // The copy says so in a toast (one, however often it is copied).
    let shown = |vcx: &mut gpui::VisualTestContext| {
        vcx.update(|_, cx| {
            components::Toasts::target(cx)
                .unwrap()
                .read(cx)
                .visible()
                .iter()
                .map(|s| s.title.to_string())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(shown(vcx), ["Link copied"]);
    // The menu action does the same, once the message offers it.
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("stale".into()));
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(MessageAction::CopyLink, mid("1000.000001"), w, cx)
        })
    });
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://example.com/archives/C1/p1000000001")
    );
    assert_eq!(shown(vcx), ["Link copied"]);
}

#[gpui::test]
fn no_provider_link_copies_nothing(cx: &mut TestAppContext) {
    let (_s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("keep".into()));
    assert!(!t.update(vcx, |t, cx| t.copy_link(&mid("1000.000001"), cx)));
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("keep")
    );
    vcx.update(|_, cx| {
        assert!(
            components::Toasts::target(cx).is_none_or(|t| t.read(cx).visible().is_empty()),
            "nothing was copied, nothing is said"
        );
    });
    let acts = t.read_with(vcx, |t, cx| t.actions(&mid("1000.000001"), cx));
    assert!(!acts.contains(&MessageAction::CopyLink));
}

#[test]
fn actions_respect_capabilities() {
    let theirs = m("1000.000001", "u2", "x");
    let mine = m("2000.000001", "u1", "y");
    let none = Capabilities::default();
    let all = Capabilities {
        threads: true,
        edit: true,
        delete: true,
        pins: true,
        saved: true,
        ..Default::default()
    };
    use MessageAction::*;
    // Without capabilities only the universal actions remain.
    assert_eq!(
        actions_for(&theirs, &none, false, false),
        [AddReaction, CopyText, MarkUnread, OpenInNewWindow]
    );
    assert_eq!(
        actions_for(&mine, &none, true, true),
        [AddReaction, CopyText, CopyLink, MarkUnread, OpenInNewWindow]
    );
    // With them, others' messages never offer edit or delete.
    assert_eq!(
        actions_for(&theirs, &all, false, true),
        [
            ReplyInThread,
            OpenThreadInSplit,
            AddReaction,
            Save,
            CopyText,
            CopyLink,
            MarkUnread,
            Pin,
            OpenInNewWindow
        ]
    );
    assert_eq!(
        actions_for(&mine, &all, true, true),
        [
            ReplyInThread,
            OpenThreadInSplit,
            AddReaction,
            Save,
            CopyText,
            CopyLink,
            MarkUnread,
            Pin,
            OpenInNewWindow,
            Edit,
            Delete
        ]
    );
    // The flags flip the labels.
    let mut flagged = theirs;
    flagged.pinned = true;
    flagged.saved = true;
    let acts = actions_for(&flagged, &all, false, false);
    assert!(acts.contains(&Unpin) && acts.contains(&RemoveSaved));
    assert!(!acts.contains(&Pin) && !acts.contains(&Save));
    // A message that is still sending or failed offers nothing.
    let mut pending = mine;
    pending.state = DeliveryState::Pending;
    assert!(actions_for(&pending, &all, true, true).is_empty());
}

#[gpui::test]
fn menu_runs_pin_and_save_only_with_capability(cx: &mut TestAppContext) {
    let caps = Capabilities {
        pins: true,
        saved: true,
        ..Default::default()
    };
    let (s, t, vcx) = timeline(cx, caps, None, vec![m("1000.000001", "u2", "hello")]);
    let id = mid("1000.000001");
    for a in [MessageAction::Pin, MessageAction::Save] {
        vcx.update(|w, cx| t.update(cx, |t, cx| t.run_action(a, id.clone(), w, cx)));
    }
    // Edit is not offered to a message of someone else: nothing happens.
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(MessageAction::Delete, id.clone(), w, cx)
        })
    });
    s.read_with(vcx, |s, _| {
        assert_eq!(s.pinned, [(id.clone(), true)]);
        assert_eq!(s.saved_calls, [(id.clone(), true)]);
    });
    assert!(t.read_with(vcx, |t, _| t.pending_delete().is_none()));

    // Without the capabilities the same calls do nothing.
    let (s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    for a in [MessageAction::Pin, MessageAction::Save] {
        vcx.update(|w, cx| t.update(cx, |t, cx| t.run_action(a, id.clone(), w, cx)));
    }
    s.read_with(vcx, |s, _| {
        assert!(s.pinned.is_empty() && s.saved_calls.is_empty())
    });
}

#[gpui::test]
fn remind_me_offers_presets_and_adds_a_reminder(cx: &mut TestAppContext) {
    const NOW: i64 = 1_794_736_800;
    let (s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    vcx.update(|_, cx| {
        components::set_now(
            cx,
            Arc::new(domain::FixedNow(jiff::Timestamp::from_second(NOW).unwrap())),
        )
    });
    let id = mid("1000.000001");
    let acts = t.read_with(vcx, |t, cx| t.actions(&id, cx));
    assert!(!acts.contains(&MessageAction::RemindMe));
    s.update(vcx, |s, _| s.remind = true);
    let acts = t.read_with(vcx, |t, cx| t.actions(&id, cx));
    // After Save for later's place (here: after Add reaction).
    assert_eq!(acts[1], MessageAction::RemindMe);
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(MessageAction::RemindMe, id.clone(), w, cx)
        })
    });
    assert_eq!(
        t.read_with(vcx, |t, _| t.remind_menu().cloned()),
        Some(id.clone())
    );
    t.update(vcx, |t, cx| {
        t.remind(id.clone(), domain::RemindPreset::In1Hour, cx)
    });
    assert_eq!(
        s.read_with(vcx, |s, _| s.reminded.clone()),
        [(id, NOW + 3_600)]
    );
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_none()));
}

/// The reminder presets of a selected message, opened as the actions menu
/// opens them, with the Enter binding the app ships.
fn remind_presets(
    cx: &mut TestAppContext,
) -> (Entity<Src>, Entity<Timeline<Src>>, &mut VisualTestContext) {
    let (s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    s.update(vcx, |s, _| s.remind = true);
    crate::common::bind_shipped_enter(vcx);
    let id = mid("1000.000001");
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.select(Some(id.clone()), cx);
            t.run_action(MessageAction::RemindMe, id.clone(), w, cx)
        })
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-remind-presets").is_some());
    (s, t, vcx)
}

#[gpui::test]
fn enter_on_a_reminder_preset_sets_it_once(cx: &mut TestAppContext) {
    let (s, t, vcx) = remind_presets(cx);
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(s.read_with(vcx, |s, _| s.reminded.len()), 1);
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_none()));
    assert!(t.read_with(vcx, |t, _| t.menu_open_for().is_none()));
}

#[gpui::test]
fn enter_on_the_reminder_close_button_closes_the_presets(cx: &mut TestAppContext) {
    let (s, t, vcx) = remind_presets(cx);
    crate::common::focus_named(vcx, |name| name == "Close the reminder times");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_none()));
    assert!(t.read_with(vcx, |t, _| t.menu_open_for().is_none()));
    assert!(s.read_with(vcx, |s, _| s.reminded.is_empty()));
}

#[gpui::test]
fn remind_me_reads_presets_in_the_reminders_zone(cx: &mut TestAppContext) {
    const NOW: i64 = 1_794_736_800;
    let (s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    let tokyo = jiff::tz::TimeZone::get("Asia/Tokyo").unwrap();
    vcx.update(|_, cx| {
        components::set_now(
            cx,
            Arc::new(domain::FixedNow(jiff::Timestamp::from_second(NOW).unwrap())),
        )
    });
    s.update(vcx, |s, _| {
        s.remind = true;
        s.remind_zone = Some(tokyo.clone());
    });
    let id = mid("1000.000001");
    t.update(vcx, |t, cx| {
        t.remind(id.clone(), domain::RemindPreset::Tomorrow, cx)
    });
    let want = domain::RemindPreset::Tomorrow
        .at(&jiff::Timestamp::from_second(NOW)
            .unwrap()
            .to_zoned_datetime(tokyo))
        .unwrap();
    assert_eq!(s.read_with(vcx, |s, _| s.reminded.clone()), [(id, want)]);
}

#[gpui::test]
fn the_remind_strip_takes_the_focus_toggles_and_closes_on_escape(cx: &mut TestAppContext) {
    let (s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    s.update(vcx, |s, _| s.remind = true);
    let id = mid("1000.000001");
    let open = |vcx: &mut gpui::VisualTestContext| {
        vcx.update(|w, cx| {
            t.update(cx, |t, cx| {
                t.run_action(MessageAction::RemindMe, id.clone(), w, cx)
            })
        });
        vcx.run_until_parked();
    };
    open(vcx);
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_some()));
    assert!(
        vcx.update(|w, cx| t.read(cx).remind_focus().is_focused(w)),
        "the first preset has the focus"
    );
    // The action again closes it.
    open(vcx);
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_none()));
    open(vcx);
    vcx.simulate_keystrokes("escape");
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_none()));
    assert!(s.read_with(vcx, |s, _| s.reminded.is_empty()));
}

/// Many bookmarks stay on one line (the header's tab row clips them); they
/// never wrap under the tabs.
#[gpui::test]
fn bookmarks_bar_never_wraps(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.bookmarks = Some(
            (0..30)
                .map(|i| {
                    bookmark(
                        &format!("B{i}"),
                        "A long bookmark title",
                        "https://example.com",
                    )
                })
                .collect(),
        );
    });
    let (_bar, vcx) = cx.add_window_view(move |_w, cx| BookmarksBar::new(s, cid("C1"), cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let first = vcx.debug_bounds("bookmark-0").expect("first");
    let last = vcx.debug_bounds("bookmark-29").expect("last");
    let add = vcx.debug_bounds("bookmarks-add").expect("add");
    assert_eq!(first.origin.y, last.origin.y);
    assert_eq!(first.center().y, add.center().y);
}

/// A saved item past its due time (and not done) is overdue; one due later,
/// or already done, is not.
#[gpui::test]
fn later_rows_mark_overdue_items(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        let mut past = saved("1000.000001", 10, false);
        past.due = Some(1_000);
        let mut future = saved("2000.000001", 20, false);
        future.due = Some(i64::from(u32::MAX));
        let mut done = saved("3000.000001", 30, true);
        done.due = Some(1_000);
        s.saved = Some(Page {
            items: vec![past, future, done],
            next: None,
        });
    });
    let (v, vcx) = cx.add_window_view(move |_w, cx| SavedView::new(s, cx));
    let rows = vcx.update(|_, cx| v.read(cx).rows(cx)).expect("loaded");
    let by = |ts: &str| {
        rows.iter()
            .find(|r| r.preview.message.ts.0.as_ref() == ts)
            .unwrap()
    };
    assert!(by("1000.000001").overdue);
    assert!(
        by("1000.000001")
            .due
            .as_deref()
            .unwrap()
            .starts_with("Overdue")
    );
    assert!(!by("2000.000001").overdue);
    assert!(!by("3000.000001").overdue, "done is never overdue");
}

const LATER_NOW: i64 = 1_794_736_800;

/// A Later view on a managing provider, with one open and one done item.
fn later(
    cx: &mut TestAppContext,
    archive: bool,
    manage: bool,
) -> (Entity<Src>, Entity<SavedView<Src>>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        components::set_now(
            cx,
            Arc::new(domain::FixedNow(
                jiff::Timestamp::from_second(LATER_NOW).unwrap(),
            )),
        );
    });
    let s = src(cx, |s| {
        s.manage = manage;
        s.archive = archive;
        let mut due = saved("2000.000001", 30, false);
        due.due = Some(LATER_NOW + 3_600);
        s.saved = Some(Page {
            items: vec![due, saved("3000.000001", 20, true)],
            next: None,
        });
        s.held = vec![
            m("2000.000001", "u2", "first"),
            m("3000.000001", "u2", "second"),
        ];
    });
    let s2 = s.clone();
    let (v, vcx) = cx.add_window_view(move |_w, cx| SavedView::new(s2, cx));
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    (s, v, vcx)
}

fn last_input(s: &Entity<Src>, vcx: &mut VisualTestContext) -> Option<Input> {
    s.read_with(vcx, |s, _| s.inputs.last().cloned())
}

/// The last input the session got, compared as text (`Input` has no `PartialEq`).
fn assert_last(s: &Entity<Src>, vcx: &mut VisualTestContext, expected: Input) {
    assert_eq!(
        format!("{:?}", last_input(s, vcx)),
        format!("{:?}", Some(expected))
    );
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
}

#[gpui::test]
fn later_tabs_dispatch_the_filter_and_hide_archived_without_the_cap(cx: &mut TestAppContext) {
    let (s, v, vcx) = later(cx, true, true);
    assert_eq!(
        vcx.update(|_, cx| v.read(cx).tabs(cx)),
        [
            SavedFilter::InProgress,
            SavedFilter::Completed,
            SavedFilter::Archived
        ]
    );
    click(vcx, "saved-tab-completed");
    assert_last(&s, vcx, Input::SavedFilter(SavedFilter::Completed));
    // The tab already shown dispatches nothing more.
    s.update(vcx, |s, _| s.filter = SavedFilter::Completed);
    let n = s.read_with(vcx, |s, _| s.inputs.len());
    v.update(vcx, |v, cx| v.select_filter(SavedFilter::Completed, cx));
    assert_eq!(s.read_with(vcx, |s, _| s.inputs.len()), n);
}

#[gpui::test]
fn later_tabs_without_archive_cap_or_without_manage(cx: &mut TestAppContext) {
    let (_s, v, vcx) = later(cx, false, true);
    assert_eq!(
        vcx.update(|_, cx| v.read(cx).tabs(cx)),
        [SavedFilter::InProgress, SavedFilter::Completed]
    );
    assert!(vcx.debug_bounds("saved-tab-archived").is_none());
    assert!(vcx.debug_bounds("saved-archive-0").is_none());
}

#[gpui::test]
fn later_without_manage_shows_no_tabs_or_row_actions(cx: &mut TestAppContext) {
    let (_s, v, vcx) = later(cx, false, false);
    assert!(vcx.update(|_, cx| v.read(cx).tabs(cx)).is_empty());
    assert!(vcx.debug_bounds("saved-tab-completed").is_none());
    assert!(vcx.debug_bounds("saved-done-0").is_none());
    assert!(vcx.debug_bounds("saved-due-menu-0").is_none());
    assert!(vcx.debug_bounds("saved-remove-0").is_some());
}

#[gpui::test]
fn later_done_toggle_and_archive_dispatch_updates(cx: &mut TestAppContext) {
    let (s, _v, vcx) = later(cx, true, true);
    // Row 0 is the open item, row 1 the done one.
    click(vcx, "saved-done-0");
    assert_last(
        &s,
        vcx,
        Input::UpdateSaved {
            id: mid("2000.000001"),
            change: SavedChange {
                done: Some(true),
                ..Default::default()
            },
        },
    );
    click(vcx, "saved-done-1");
    assert_last(
        &s,
        vcx,
        Input::UpdateSaved {
            id: mid("3000.000001"),
            change: SavedChange {
                done: Some(false),
                ..Default::default()
            },
        },
    );
    click(vcx, "saved-archive-0");
    assert_last(
        &s,
        vcx,
        Input::UpdateSaved {
            id: mid("2000.000001"),
            change: SavedChange {
                archived: Some(true),
                ..Default::default()
            },
        },
    );
    // A click on an action does not open the message.
    assert!(
        s.read_with(vcx, |s, _| s.opened.is_empty()),
        "no link opened"
    );
}

#[gpui::test]
fn later_due_menu_sets_a_preset_a_custom_time_and_clears(cx: &mut TestAppContext) {
    let (s, v, vcx) = later(cx, true, true);
    click(vcx, "saved-due-menu-0");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let rows = vcx
        .update(|_, cx| v.read(cx).due_rows(cx))
        .expect("menu open");
    // Two presets, Custom, then Clear (the item has a due date).
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].choice, DueChoice::At(LATER_NOW + 2 * 3_600));
    assert_eq!(rows[2].choice, DueChoice::Custom);
    assert_eq!(rows[3].choice, DueChoice::Clear);
    click(vcx, "saved-due-row-0");
    assert_last(
        &s,
        vcx,
        Input::UpdateSaved {
            id: mid("2000.000001"),
            change: SavedChange {
                due: Some(Some(LATER_NOW + 2 * 3_600)),
                ..Default::default()
            },
        },
    );
    assert!(
        vcx.update(|_, cx| v.read(cx).due_rows(cx)).is_none(),
        "closes"
    );

    // Custom: past times are refused, a valid one is set.
    v.update(vcx, |v, cx| v.open_due_menu(mid("2000.000001"), cx));
    v.update_in(vcx, |v, w, cx| v.choose_due(2, w, cx));
    v.update(vcx, |v, cx| v.set_due_custom("2026-11-15", "09:00", cx));
    assert_eq!(
        vcx.update(|_, cx| v.read(cx).due_custom_check(cx)),
        Some(components::CustomCheck::Past)
    );
    let n = s.read_with(vcx, |s, _| s.inputs.len());
    v.update(vcx, |v, cx| v.submit_due_custom(cx));
    assert_eq!(s.read_with(vcx, |s, _| s.inputs.len()), n);
    v.update(vcx, |v, cx| v.set_due_custom("2026-12-01", "09:30", cx));
    v.update(vcx, |v, cx| v.submit_due_custom(cx));
    let Some(Input::UpdateSaved { id, change }) = last_input(&s, vcx) else {
        panic!("custom sets the due date");
    };
    assert_eq!(id, mid("2000.000001"));
    assert!(matches!(change.due, Some(Some(_))) && change.done.is_none());

    // Clear sends Some(None).
    v.update(vcx, |v, cx| v.open_due_menu(mid("2000.000001"), cx));
    v.update_in(vcx, |v, w, cx| v.choose_due(3, w, cx));
    assert_last(
        &s,
        vcx,
        Input::UpdateSaved {
            id: mid("2000.000001"),
            change: SavedChange {
                due: Some(None),
                ..Default::default()
            },
        },
    );
}

#[gpui::test]
fn later_due_menu_has_no_clear_without_a_due_date(cx: &mut TestAppContext) {
    let (_s, v, vcx) = later(cx, true, true);
    v.update(vcx, |v, cx| v.open_due_menu(mid("3000.000001"), cx));
    let rows = vcx.update(|_, cx| v.read(cx).due_rows(cx)).unwrap();
    assert!(rows.iter().all(|r| r.choice != DueChoice::Clear));
}

#[gpui::test]
fn later_empty_text_follows_the_tab(cx: &mut TestAppContext) {
    let (s, v, vcx) = later(cx, true, true);
    s.update(vcx, |s, cx| {
        s.saved = Some(Page {
            items: vec![],
            next: None,
        });
        s.filter = SavedFilter::Archived;
        cx.notify();
    });
    assert_eq!(
        vcx.update(|_, cx| v.read(cx).empty_text(cx)),
        "Nothing archived."
    );
    s.update(vcx, |s, cx| {
        s.filter = SavedFilter::Completed;
        cx.notify();
    });
    assert_eq!(
        vcx.update(|_, cx| v.read(cx).empty_text(cx)),
        "Nothing completed yet."
    );
}

#[gpui::test]
fn later_with_tabs_shows_in_progress_while_open_and_active_after(cx: &mut TestAppContext) {
    let (s, v, vcx) = later(cx, true, true);
    s.read_with(vcx, |s, _| {
        assert!(matches!(
            &s.inputs[..],
            [
                Input::SavedFilter(SavedFilter::InProgress),
                Input::OpenSaved
            ]
        ))
    });
    drop(v);
    vcx.update(|window, _| window.remove_window());
    vcx.run_until_parked();
    assert_last(&s, vcx, Input::SavedFilter(SavedFilter::Active));
}

#[gpui::test]
fn the_due_clock_twice_leaves_the_menu_closed(cx: &mut TestAppContext) {
    let (_s, _v, vcx) = later(cx, true, true);
    click(vcx, "saved-due-menu-0");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("saved-due-menu").is_some());
    click(vcx, "saved-due-menu-0");
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("saved-due-menu").is_none());
}

#[gpui::test]
fn later_offers_more_under_an_empty_filtered_page(cx: &mut TestAppContext) {
    let (s, v, vcx) = later(cx, true, true);
    s.update(vcx, |s, cx| {
        s.saved = Some(Page {
            items: vec![],
            next: Some(Arc::from("c2")),
        });
        cx.notify();
    });
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("saved-empty").is_some());
    assert!(vcx.debug_bounds("saved-more").is_some());
    click(vcx, "saved-more");
    assert_last(&s, vcx, Input::MoreSaved);
    drop(v);
}

#[test]
fn forward_is_offered_only_with_the_capability_and_for_delivered_messages() {
    let theirs = m("1000.000001", "u2", "x");
    let on = Capabilities {
        forward: true,
        ..Default::default()
    };
    assert!(actions_for(&theirs, &on, false, false).contains(&MessageAction::Forward));
    assert!(
        !actions_for(&theirs, &Capabilities::default(), false, true)
            .contains(&MessageAction::Forward)
    );
    let mut sending = theirs.clone();
    sending.state = DeliveryState::Pending;
    assert!(actions_for(&sending, &on, false, true).is_empty());
    let mut failed = theirs;
    failed.state = DeliveryState::Failed("x".into());
    assert!(actions_for(&failed, &on, false, true).is_empty());
    // Group 1, with the link actions.
    assert_eq!(MessageAction::Forward.group(), 1);
}

#[gpui::test]
fn forward_action_asks_the_host_to_open_the_dialog(cx: &mut TestAppContext) {
    let (_s, t, vcx) = timeline(
        cx,
        Capabilities {
            forward: true,
            ..Default::default()
        },
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&t, move |_, e: &components::TimelineEvent, _| {
            ev.borrow_mut().push(e.clone())
        })
        .detach()
    });
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(MessageAction::Forward, mid("1000.000001"), w, cx)
        })
    });
    assert_eq!(
        events.borrow().clone(),
        vec![components::TimelineEvent::ForwardRequested {
            id: mid("1000.000001")
        }]
    );
}

#[gpui::test]
fn forward_action_is_ignored_without_the_capability(cx: &mut TestAppContext) {
    let (_s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let ev = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&t, move |_, e: &components::TimelineEvent, _| {
            ev.borrow_mut().push(e.clone())
        })
        .detach()
    });
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(MessageAction::Forward, mid("1000.000001"), w, cx)
        })
    });
    assert!(events.borrow().is_empty());
}

/// The thread cards and the close button are named, pressable buttons for
/// assistive technology (PAR-149).
#[gpui::test]
fn threads_view_cards_and_close_are_named_buttons(cx: &mut TestAppContext) {
    init(cx);
    let s = src(cx, |s| {
        s.inbox = Some(Page {
            items: vec![InboxThread {
                root: mid("2000.000001"),
                unread_replies: 3,
                mentions: 0,
                latest: domain::test_support::ts("4000.000001"),
            }],
            next: None,
        });
        s.held = vec![m("2000.000001", "u2", "root with replies")];
    });
    let (v, vcx) = cx.add_window_view(move |_w, cx| ThreadsView::new(s, cx));
    let row = vcx.update(|_, cx| v.read(cx).rows(cx)).expect("loaded")[0].clone();
    let card = format!(
        "{}, {} \u{b7} 3 unread replies",
        row.root.author, row.conversation
    );
    let buttons = common::a11y_buttons(vcx);
    for name in ["Close", card.as_str()] {
        assert!(
            buttons.contains(&(name.to_string(), true)),
            "no pressable button {name:?} in {buttons:?}"
        );
    }
}

fn threads_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    init(cx);
    let s = src(cx, |s| {
        s.inbox = Some(Page {
            items: vec![],
            next: None,
        });
    });
    let (_v, vcx) = cx.add_window_view(move |_w, cx| ThreadsView::new(s, cx));
    assert_hello(vcx, "threads-empty", mode);
}

fn saved_hello(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    init(cx);
    let s = src(cx, |s| {
        s.saved = Some(Page {
            items: vec![],
            next: None,
        });
    });
    let (_v, vcx) = cx.add_window_view(move |_w, cx| SavedView::new(s, cx));
    assert_hello(vcx, "saved-empty", mode);
}

#[gpui::test]
fn the_empty_thread_list_says_hello(cx: &mut TestAppContext) {
    threads_hello(cx, Mode::Live);
}

#[gpui::test]
fn the_empty_thread_list_says_hello_reduced(cx: &mut TestAppContext) {
    threads_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn the_empty_thread_list_says_hello_frozen(cx: &mut TestAppContext) {
    threads_hello(cx, Mode::Frozen);
}

#[gpui::test]
fn the_empty_saved_list_says_hello(cx: &mut TestAppContext) {
    saved_hello(cx, Mode::Live);
}

#[gpui::test]
fn the_empty_saved_list_says_hello_reduced(cx: &mut TestAppContext) {
    saved_hello(cx, Mode::Reduced);
}

#[gpui::test]
fn the_empty_saved_list_says_hello_frozen(cx: &mut TestAppContext) {
    saved_hello(cx, Mode::Frozen);
}

fn hover_row(vcx: &mut gpui::VisualTestContext, ts: &'static str) {
    let row = vcx.debug_bounds(ts).expect("the row").center();
    vcx.simulate_mouse_move(row, None, gpui::Modifiers::none());
    vcx.run_until_parked();
}

fn mark_ends(vcx: &mut gpui::VisualTestContext) {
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

#[gpui::test]
fn saving_a_message_shows_a_check_on_the_save_button(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let caps = Capabilities {
        saved: true,
        ..Default::default()
    };
    let (_s, t, vcx) = timeline(cx, caps, None, vec![m("1000.000001", "u2", "hello")]);
    hover_row(vcx, "timeline-row-1000.000001");
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(MessageAction::Save, mid("1000.000001"), w, cx)
        })
    });
    vcx.run_until_parked();
    mark_ends(vcx);
}

#[gpui::test]
fn adding_a_reminder_shows_a_check_on_the_more_button(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (s, t, vcx) = timeline(
        cx,
        Capabilities::default(),
        None,
        vec![m("1000.000001", "u2", "hello")],
    );
    s.update(vcx, |s, _| s.remind = true);
    hover_row(vcx, "timeline-row-1000.000001");
    t.update(vcx, |t, cx| {
        t.remind(mid("1000.000001"), domain::RemindPreset::In1Hour, cx)
    });
    vcx.run_until_parked();
    mark_ends(vcx);
}

/// The due time field sets no size, so it holds the root text and its border.
#[gpui::test]
fn the_due_time_field_holds_the_largest_root_text(cx: &mut TestAppContext) {
    let (_s, v, vcx) = later(cx, true, true);
    vcx.update(|_, cx| crate::common::apply_theme(cx, r#""font.size.md": 24"#));
    v.update(vcx, |v, cx| v.open_due_menu(mid("2000.000001"), cx));
    v.update_in(vcx, |v, w, cx| v.choose_due(2, w, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let field = vcx.debug_bounds("saved-due-time").expect("field");
    assert_eq!(field.size.height, gpui::px(41.0));
}

#[gpui::test]
fn held_enter_on_the_reminder_close_button_only_closes(cx: &mut TestAppContext) {
    let (_s, t, vcx) = remind_presets(cx);
    let close = |name: &str| name == "Close the reminder times";
    crate::common::focus_named(vcx, close);
    crate::common::hold_key(vcx, "enter", 2);
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_none()));
    assert!(t.read_with(vcx, |t, _| t.menu_open_for().is_none()));
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| {
            t.run_action(MessageAction::RemindMe, mid("1000.000001"), w, cx)
        })
    });
    vcx.run_until_parked();
    crate::common::focus_named(vcx, close);
    crate::common::hold_key(vcx, "enter", 0);
    assert!(
        t.read_with(vcx, |t, _| t.remind_menu().is_none()),
        "the next press counts"
    );
}

#[gpui::test]
fn held_enter_on_a_reminder_preset_only_sets_it(cx: &mut TestAppContext) {
    let (s, t, vcx) = remind_presets(cx);
    crate::common::hold_key(vcx, "enter", 2);
    assert_eq!(s.read_with(vcx, |s, _| s.reminded.len()), 1);
    assert!(t.read_with(vcx, |t, _| t.menu_open_for().is_none()));
}

#[gpui::test]
fn held_enter_on_a_selected_message_only_opens_its_menu(cx: &mut TestAppContext) {
    let (s, t, vcx) = remind_presets(cx);
    vcx.update(|w, cx| {
        t.update(cx, |t, cx| t.close_remind(w, cx));
    });
    vcx.run_until_parked();
    crate::common::hold_key(vcx, "enter", 2);
    assert_eq!(
        t.read_with(vcx, |t, _| t.menu_open_for().cloned()),
        Some(mid("1000.000001"))
    );
    assert!(t.read_with(vcx, |t, _| t.remind_menu().is_none()));
    assert!(s.read_with(vcx, |s, _| s.reminded.is_empty()));
}

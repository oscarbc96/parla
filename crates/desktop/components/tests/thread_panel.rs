use crate::common;
use crate::common::{Mode, advance, assert_no_frames, frames_requested, past_base};

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::{
    ClosePanel, ComposerSource, OpenThread, ThreadPanel, ThreadPanelEvent, ThreadSource, Timeline,
    TimelineEvent, TimelineSource, ToggleBroadcast, relative_time,
};
use domain::test_support::{cid, member, mid, msg, uid};
use domain::{
    Block, Capabilities, ContentParser, ConversationId, CustomEmoji, EmojiRef, HistoryPage, Inline,
    Input, Member, MessageId, MessageWindow, RichText, ThreadWindow, UserId, WorkspaceState,
    reduce,
};
use gpui::{
    App, AppContext as _, Entity, Focusable as _, TestAppContext, VisualContext as _,
    VisualTestContext,
};
use settings::{Clock, WorkspaceKey};

struct Src {
    state: WorkspaceState,
    caps: Capabilities,
    conversation: Option<domain::Conversation>,
    opened: Vec<MessageId>,
    closed: Vec<MessageId>,
    replies: Vec<(MessageId, String, bool)>,
    retries: Vec<domain::ClientMsgId>,
    discards: Vec<domain::ClientMsgId>,
    failed: bool,
    reply_retries: Vec<MessageId>,
    follow: Option<bool>,
    follows: Vec<(MessageId, bool)>,
    me: Option<UserId>,
    edits: Vec<(MessageId, String)>,
    /// Messages carry a link each, see [`LinkParser`].
    links: bool,
    /// Those links are web addresses rather than mentions.
    external_links: bool,
    no_groups: bool,
    group_links: bool,
    /// What the clicked links asked to open.
    linked: Vec<String>,
    downloads: Vec<domain::FileId>,
    clip_fetches: usize,
    collapsed: bool,
    /// The files of each gallery the viewer was opened on.
    viewed: Vec<Vec<domain::FileId>>,
}

/// The root and the first reply link a channel, the second reply mentions a
/// person, or a group when the text says so.
struct LinkParser {
    group: bool,
    external: bool,
}

impl ContentParser for LinkParser {
    fn parse(&self, m: &domain::Message) -> RichText {
        if self.external {
            return RichText {
                blocks: Arc::from(vec![Block::Paragraph(vec![Inline::Link {
                    url: "https://docs.example/thread".into(),
                    label: Some(m.text.clone()),
                    style: Default::default(),
                }])]),
            };
        }
        let inline = match &*m.text {
            "the root" => Inline::Conversation {
                id: cid("C2"),
                label: None,
            },
            "first reply" => Inline::Conversation {
                id: cid("C3"),
                label: None,
            },
            _ if self.group => Inline::Group {
                id: "S1".into(),
                label: None,
            },
            _ => Inline::User {
                id: uid("u3"),
                label: None,
            },
        };
        RichText {
            blocks: Arc::from(vec![Block::Paragraph(vec![inline])]),
        }
    }
    fn parse_text(&self, text: &str) -> RichText {
        RichText::plain(text)
    }
}

impl TimelineSource for Src {
    fn previews_collapsed(&self, _c: &ConversationId, _cx: &App) -> bool {
        self.collapsed
    }
    fn web_url(&self, _id: &MessageId) -> Option<String> {
        Some("https://chat.example/m".into())
    }
    fn download_clip(
        &mut self,
        _url: domain::RemoteUrl,
        _dest: std::path::PathBuf,
        done: components::timeline::ClipDone,
        cx: &mut App,
    ) {
        self.clip_fetches += 1;
        // Later, as a real fetch answers.
        cx.defer(move |cx| done(Err("refused".into()), cx));
    }
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn thread_open(&self, root: &MessageId) -> bool {
        self.state.threads.contains_key(root)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        None
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, id: MessageId, text: String, _: &mut App) {
        self.edits.push((id, text));
    }
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, _: MessageId, _: EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        Vec::new()
    }
    fn retry_send(&mut self, id: domain::ClientMsgId, _: &mut App) {
        self.retries.push(id);
    }
    fn discard_send(&mut self, id: domain::ClientMsgId, _: &mut App) {
        self.discards.push(id);
    }
    fn conversation(&self, _: &ConversationId) -> Option<&domain::Conversation> {
        self.conversation.as_ref()
    }
    fn content(&self) -> Arc<dyn ContentParser> {
        if self.links {
            Arc::new(LinkParser {
                group: self.no_groups || self.group_links,
                external: self.external_links,
            })
        } else {
            Arc::new(domain::PlainParser)
        }
    }
    fn open_conversation(&mut self, id: ConversationId, _: &mut App) {
        self.linked.push(format!("c:{}", id.0));
    }
    fn open_profile(&mut self, user: UserId, _: &mut App) {
        self.linked.push(format!("u:{}", user.0));
    }
    fn open_user_group(&mut self, id: Arc<str>, _: &mut App) {
        self.linked.push(format!("g:{id}"));
    }
    fn opens_user_groups(&self) -> bool {
        !self.no_groups
    }
    fn download(&mut self, f: &domain::FileRef, _: &mut App) {
        self.downloads.push(f.id.clone());
    }
    fn open_media(&mut self, g: components::media_viewer::Gallery, _: &mut App) {
        self.viewed
            .push(g.items().iter().map(|i| i.file.id.clone()).collect());
    }
}

impl ComposerSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        self.me.as_ref()
    }
    fn last_own_reply(&self, root: &MessageId) -> Option<(MessageId, String)> {
        components::composer::last_own_reply(self.state.threads.get(root)?, self.me.as_ref())
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
}

impl ThreadSource for Src {
    fn thread(&self, root: &MessageId) -> Option<&ThreadWindow> {
        self.state.threads.get(root)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn open_thread(&mut self, root: MessageId, _: &mut App) {
        self.opened.push(root);
    }
    fn close_thread(&mut self, root: MessageId, _: &mut App) {
        self.closed.push(root);
    }
    fn replies_failed(&self, _: &MessageId) -> bool {
        self.failed
    }
    fn retry_replies(&mut self, root: MessageId, _: &mut App) {
        self.reply_retries.push(root);
    }
    fn reply(&mut self, root: MessageId, text: String, broadcast: bool, _: &mut App) {
        self.replies.push((root, text, broadcast));
    }
    fn thread_follow(&self, _: &MessageId) -> Option<bool> {
        self.follow
    }
    fn set_thread_followed(&mut self, root: MessageId, follow: bool, _: &mut App) {
        self.follows.push((root, follow));
        self.follow = Some(follow);
    }
    fn react(&mut self, _: MessageId, _: EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        (shortcode == "party")
            .then(|| domain::ImageRef::Web("https://example.test/party.png".into()))
    }
}

fn root_id() -> MessageId {
    mid("C1", "1000.000001")
}

fn new_src(caps: Capabilities) -> Src {
    new_src_with(caps, false)
}

fn new_src_with(caps: Capabilities, failed_reply: bool) -> Src {
    new_src_full(caps, failed_reply, false)
}

fn new_src_full(caps: Capabilities, failed_reply: bool, notice_reply: bool) -> Src {
    new_src_bc(caps, failed_reply, notice_reply, None)
}

/// `broadcast`: the first reply is also sent to the channel; `Some(true)` keeps
/// the root in the channel window, `Some(false)` leaves it out (not loaded).
fn new_src_bc(
    caps: Capabilities,
    failed_reply: bool,
    notice_reply: bool,
    broadcast: Option<bool>,
) -> Src {
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    state.members.insert(uid("u3"), member("u3", "Cy"));
    let mut root = msg("C1", "1000.000001", "the root");
    root.reply_count = 2;
    root.reply_users = Arc::from(vec![uid("u2"), uid("u3")]);
    root.latest_reply = Some(domain::test_support::ts("1200.000001"));
    let channel_msgs = match broadcast {
        None => vec![root.clone()],
        Some(root_loaded) => {
            let mut b = msg("C1", "1100.000001", "first reply");
            b.thread_root = Some(root.id.ts.clone());
            b.broadcast = true;
            if root_loaded {
                vec![root.clone(), b]
            } else {
                vec![b]
            }
        }
    };
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: channel_msgs,
                has_more: false,
                thread_read: None,
            },
        },
    );
    reduce(&mut state, Input::OpenThread(root_id()));
    let mut r1 = msg("C1", "1100.000001", "first reply");
    r1.thread_root = Some(root.id.ts.clone());
    r1.broadcast = broadcast.is_some();
    if notice_reply {
        r1.author = None;
        r1.notice = true;
    }
    let mut r2 = msg("C1", "1200.000001", "second reply");
    r2.thread_root = Some(root.id.ts.clone());
    r2.author = Some(uid("u3"));
    if failed_reply {
        r2.state = domain::DeliveryState::Failed("network".into());
        r2.client_msg_id = Some(domain::test_support::cmid("r2"));
    }
    reduce(
        &mut state,
        Input::RepliesLoaded {
            root: root_id(),
            page: HistoryPage {
                messages: vec![root, r1, r2],
                has_more: false,
                thread_read: None,
            },
        },
    );
    Src {
        state,
        caps,
        conversation: Some(domain::test_support::conv("C1", "design-system")),
        opened: vec![],
        closed: vec![],
        replies: vec![],
        retries: vec![],
        discards: vec![],
        failed: false,
        reply_retries: vec![],
        follow: None,
        follows: vec![],
        me: None,
        edits: vec![],
        links: false,
        external_links: false,
        no_groups: false,
        group_links: false,
        linked: vec![],
        downloads: vec![],
        clip_fetches: 0,
        collapsed: false,
        viewed: vec![],
    }
}

fn file(id: &str, name: &str, kind: domain::FileKind) -> domain::FileRef {
    let url = |u: &str| domain::RemoteUrl(Arc::from(u));
    let image = kind == domain::FileKind::Image;
    domain::FileRef {
        id: domain::FileId(Arc::from(id)),
        name: Arc::from(name),
        title: None,
        mime: Arc::from(if image {
            "image/png"
        } else {
            "application/zip"
        }),
        size: 2048,
        kind,
        thumbs: if image {
            Arc::from([domain::Rendition {
                url: url("https://files.example/t360"),
                width: 360,
                height: 200,
            }])
        } else {
            Arc::from([])
        },
        animated: Arc::from([]),
        download: Some(url("https://files.example/dl")),
        lines: None,
        preview: None,
        video: None,
        tombstone: false,
        ext: domain::ProviderExt::none(),
    }
}

/// A thread whose root has the picture `P` and whose only reply is the file `Z`
/// with no text, then the picture `Q`.
fn files_panel(
    cx: &mut TestAppContext,
) -> (
    Entity<Src>,
    Entity<ThreadPanel<Src>>,
    &mut VisualTestContext,
) {
    use domain::FileKind::{Image, Other};
    init(cx);
    let mut src = new_src(threads_caps());
    let mut root = msg("C1", "1000.000001", "the root");
    root.reply_count = 2;
    root.files = Arc::from([file("P", "cat.png", Image)]);
    let mut r1 = msg("C1", "1100.000001", "");
    r1.thread_root = Some(root.id.ts.clone());
    r1.files = Arc::from([file("Z", "backup.zip", Other)]);
    let mut r2 = msg("C1", "1200.000001", "and this");
    r2.thread_root = Some(root.id.ts.clone());
    r2.files = Arc::from([file("Q", "dog.png", Image)]);
    reduce(
        &mut src.state,
        Input::RepliesLoaded {
            root: root_id(),
            page: HistoryPage {
                messages: vec![root, r1, r2],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| src);
    let s2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(s2, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    (src, view, vcx)
}

fn click_file(vcx: &mut VisualTestContext, sel: &'static str) {
    let at = vcx.debug_bounds(sel).expect(sel).center();
    vcx.simulate_click(at, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

#[gpui::test]
fn root_and_file_only_reply_draw_their_file_cards(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = files_panel(cx);
    for sel in ["file-card-P", "file-card-Z", "file-card-Q"] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
}

#[gpui::test]
fn thread_file_download_button_downloads_its_file(cx: &mut TestAppContext) {
    let (src, _view, vcx) = files_panel(cx);
    click_file(vcx, "file-download-Z");
    let got = vcx.read(|cx| src.read(cx).downloads.clone());
    assert_eq!(got, [domain::FileId(Arc::from("Z"))]);
}

#[gpui::test]
fn thread_picture_reveals_then_opens_the_thread_gallery(cx: &mut TestAppContext) {
    let (src, _view, vcx) = files_panel(cx);
    // Without settings pictures wait for a click, as in the timeline.
    click_file(vcx, "file-card-P");
    assert!(vcx.read(|cx| src.read(cx).viewed.is_empty()));
    click_file(vcx, "file-card-P");
    let got = vcx.read(|cx| src.read(cx).viewed.clone());
    assert_eq!(
        got,
        [vec![
            domain::FileId(Arc::from("P")),
            domain::FileId(Arc::from("Q"))
        ]]
    );
}

fn threads_caps() -> Capabilities {
    Capabilities {
        threads: true,
        ..Default::default()
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn timeline(
    cx: &mut TestAppContext,
    caps: Capabilities,
) -> (Entity<Timeline<Src>>, &mut VisualTestContext) {
    init(cx);
    let src = cx.new(|_| new_src(caps));
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (view, vcx)
}

fn panel(
    cx: &mut TestAppContext,
) -> (
    Entity<Src>,
    Entity<ThreadPanel<Src>>,
    &mut VisualTestContext,
) {
    init(cx);
    let src = cx.new(|_| new_src(threads_caps()));
    let s2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(s2, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

#[gpui::test]
fn summary_names_unresolved_repliers_with_a_placeholder(cx: &mut TestAppContext) {
    init(cx);
    let src = cx.new(|_| {
        let mut s = new_src(threads_caps());
        s.state.members.remove(&uid("u3"));
        s
    });
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    let s = view
        .read_with(vcx, |v, cx| v.thread_summary(&root_id(), cx))
        .expect("summary");
    let names: Vec<_> = s.authors.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Bob", "Unknown"]);
}

#[gpui::test]
fn closed_thread_summary_shows_the_last_reply_not_the_open_state(cx: &mut TestAppContext) {
    init(cx);
    let mut s = new_src(threads_caps());
    s.state.threads.clear();
    let src = cx.new(|_| s);
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("thread-summary-open").is_none(),
        "a closed thread keeps the last-reply line"
    );
    assert!(vcx.debug_bounds("thread-summary-avatars").is_some());
    let summary = view
        .read_with(vcx, |v, cx| v.thread_summary(&root_id(), cx))
        .expect("summary");
    assert_eq!(summary.label, "2 replies");
}

#[gpui::test]
fn bot_authors_carry_the_app_tag(cx: &mut TestAppContext) {
    init(cx);
    let mut s = new_src(threads_caps());
    s.state.members.get_mut(&uid("u2")).expect("author").is_bot = true;
    let src = cx.new(|_| s);
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-app-tag").is_some());
}

#[gpui::test]
fn people_authors_carry_no_app_tag(cx: &mut TestAppContext) {
    let (_view, vcx) = timeline(cx, threads_caps());
    assert!(vcx.debug_bounds("message-app-tag").is_none());
}

#[gpui::test]
fn summary_row_shows_count_and_opens(cx: &mut TestAppContext) {
    let (view, vcx) = timeline(cx, threads_caps());
    let s = view
        .read_with(vcx, |v, cx| v.thread_summary(&root_id(), cx))
        .expect("summary");
    assert_eq!(s.label, "2 replies");
    let names: Vec<_> = s.authors.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Bob", "Cy"]);
    assert!(!s.latest.is_empty());
    // The thread is open: the summary pill shows its open state (Thread board).
    assert!(vcx.debug_bounds("thread-summary-open").is_some());
    assert!(vcx.debug_bounds("thread-summary-avatars").is_some());

    let events = Rc::new(RefCell::new(vec![]));
    let e2 = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &TimelineEvent, _| {
            e2.borrow_mut().push(ev.clone())
        })
        .detach()
    });
    view.update(vcx, |v, cx| v.open_thread(root_id(), cx));
    view.update(vcx, |v, cx| v.select(Some(root_id()), cx));
    vcx.focus(&view);
    vcx.dispatch_action(OpenThread);
    assert_eq!(
        *events.borrow(),
        vec![
            TimelineEvent::OpenThread(root_id()),
            TimelineEvent::OpenThread(root_id())
        ]
    );
    assert_eq!(relative_time(1000, 1030, &common::en()), "just now");
    assert_eq!(
        relative_time(1000, 1000 + 5 * 60, &common::en()),
        "5 minutes ago"
    );
    assert_eq!(
        relative_time(1000, 1000 + 3 * 3600, &common::en()),
        "3 hours ago"
    );
    assert_eq!(
        relative_time(1000, 1000 + 2 * 86400, &common::en()),
        "2 days ago"
    );
}

#[gpui::test]
fn panel_lists_root_and_replies(cx: &mut TestAppContext) {
    let (src, view, vcx) = panel(cx);
    let rows = view.read_with(vcx, |p, cx| p.texts(cx));
    assert_eq!(rows, ["the root", "first reply", "second reply"]);
    assert_eq!(src.read_with(vcx, |s, _| s.opened.clone()), vec![root_id()]);
}

/// A provider notice in a thread has no header and reads muted, as in the
/// timeline; an ordinary reply carries neither.
#[gpui::test]
fn a_notice_reply_is_headerless_and_muted(cx: &mut TestAppContext) {
    init(cx);
    let s = new_src_full(threads_caps(), false, true);
    let src = cx.new(|_| s);
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(src, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-notice").is_some());
}

#[gpui::test]
fn ordinary_replies_are_not_muted(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = panel(cx);
    assert!(vcx.debug_bounds("message-notice").is_none());
}

#[gpui::test]
fn reply_submits_with_broadcast_flag(cx: &mut TestAppContext) {
    let (src, view, vcx) = panel(cx);
    let composer = view.read_with(vcx, |p, _| p.composer().clone());
    composer.update(vcx, |c, cx| c.set_text("hello".into(), cx));
    vcx.focus(&composer);
    vcx.dispatch_action(ToggleBroadcast);
    assert!(composer.read_with(vcx, |c, _| c.broadcast()));
    vcx.dispatch_action(components::Send);
    vcx.run_until_parked();
    assert_eq!(
        src.read_with(vcx, |s, _| s.replies.clone()),
        vec![(root_id(), "hello".to_string(), true)]
    );
}

#[gpui::test]
fn close_panel_action(cx: &mut TestAppContext) {
    let (src, view, vcx) = panel(cx);
    let events = Rc::new(RefCell::new(vec![]));
    let e2 = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &ThreadPanelEvent, _| {
            e2.borrow_mut().push(ev.clone())
        })
        .detach()
    });
    let composer = view.read_with(vcx, |p, _| p.composer().clone());
    vcx.focus(&composer);
    vcx.dispatch_action(ClosePanel);
    assert_eq!(*events.borrow(), vec![ThreadPanelEvent::Close(root_id())]);
    assert!(
        src.read_with(vcx, |s, _| s.closed.is_empty()),
        "panel emits close; the owner releases the thread"
    );
}

#[gpui::test]
fn header_can_be_hidden_for_a_host_with_its_own(cx: &mut TestAppContext) {
    let (_src, view, vcx) = panel(cx);
    assert!(vcx.debug_bounds("thread-pop-out").is_some());
    assert!(vcx.debug_bounds("thread-close").is_some());
    view.update(vcx, |p, cx| {
        p.set_show_header(false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("thread-pop-out").is_none());
    assert!(vcx.debug_bounds("thread-close").is_none());
}

#[gpui::test]
fn the_pop_out_button_shows_by_default_and_a_host_without_windows_hides_it(
    cx: &mut TestAppContext,
) {
    let (_src, view, vcx) = panel(cx);
    assert!(vcx.debug_bounds("thread-pop-out").is_some());
    view.update(vcx, |p, cx| {
        p.set_can_pop_out(false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("thread-pop-out").is_none());
    // The rest of the header stays.
    assert!(vcx.debug_bounds("thread-close").is_some());
}

#[gpui::test]
fn threads_hidden_without_capability(cx: &mut TestAppContext) {
    let (view, vcx) = timeline(cx, Capabilities::default());
    assert!(
        view.read_with(vcx, |v, cx| v.thread_summary(&root_id(), cx))
            .is_none()
    );
    let events = Rc::new(RefCell::new(vec![]));
    let e2 = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, ev: &TimelineEvent, _| {
            e2.borrow_mut().push(ev.clone())
        })
        .detach()
    });
    view.update(vcx, |v, cx| v.select(Some(root_id()), cx));
    vcx.focus(&view);
    vcx.dispatch_action(OpenThread);
    view.update(vcx, |v, cx| v.open_thread(root_id(), cx));
    assert!(events.borrow().is_empty());
}

#[gpui::test]
fn custom_emoji_reactions_carry_their_image(cx: &mut TestAppContext) {
    init(cx);
    let mut s = new_src(threads_caps());
    let party = EmojiRef {
        shortcode: "party".into(),
        unicode: None,
        skin_tone: None,
    };
    let root = s
        .state
        .threads
        .get_mut(&root_id())
        .unwrap()
        .root
        .as_mut()
        .unwrap();
    root.reactions = Arc::from(vec![domain::Reaction {
        emoji: party,
        count: 1,
        users: Arc::from(vec![uid("u2")]),
        me: false,
    }]);
    let src = cx.new(|_| s);
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(src, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    let pills = view.read_with(vcx, |p, cx| p.reaction_pills(&root_id(), cx));
    assert_eq!(pills.len(), 1);
    assert_eq!(
        pills[0].image,
        Some(domain::ImageRef::Web(
            "https://example.test/party.png".into()
        ))
    );
}

#[gpui::test]
fn reveal_scrolls_to_a_reply(cx: &mut TestAppContext) {
    let (_src, view, vcx) = panel(cx);
    let reply = mid("C1", "1200.000001");
    view.update(vcx, |p, cx| p.reveal(reply.clone(), cx));
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |p, _| p.last_revealed().cloned()),
        Some(reply)
    );
}

#[gpui::test]
fn failed_reply_offers_actions_and_retry_reaches_it(cx: &mut TestAppContext) {
    init(cx);
    let src = cx.new(|_| new_src_with(threads_caps(), true));
    let s2 = src.clone();
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(s2, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    // Only the failed reply (ts 1200.000001) shows the actions.
    assert!(
        vcx.debug_bounds("message-failed-retry-1100.000001")
            .is_none()
    );
    for sel in [
        "message-failed-delete-1200.000001",
        "message-failed-copy-1200.000001",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is shown");
    }
    let b = vcx
        .debug_bounds("message-failed-retry-1200.000001")
        .expect("retry is shown");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    let b = vcx
        .debug_bounds("message-failed-delete-1200.000001")
        .expect("delete is shown");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    src.read_with(vcx, |s, _| {
        assert_eq!(s.retries, [domain::test_support::cmid("r2")]);
        assert_eq!(s.discards, [domain::test_support::cmid("r2")]);
    });
}

/// A panel whose replies have not arrived (only the root is held).
fn unloaded_panel(
    cx: &mut TestAppContext,
    failed: bool,
) -> (
    Entity<Src>,
    Entity<ThreadPanel<Src>>,
    &mut VisualTestContext,
) {
    init(cx);
    let src = cx.new(|_| {
        let mut s = new_src(threads_caps());
        let t = s.state.threads.get_mut(&root_id()).unwrap();
        t.replies = MessageWindow::new(1000);
        s.failed = failed;
        s
    });
    let s2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(s2, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

#[gpui::test]
fn replies_in_flight_show_a_skeleton(cx: &mut TestAppContext) {
    let (_s, _view, vcx) = unloaded_panel(cx, false);
    assert!(vcx.debug_bounds("thread-loading").is_some());
    assert!(vcx.debug_bounds("thread-load-error").is_none());
}

#[gpui::test]
fn loaded_replies_show_neither_skeleton_nor_error(cx: &mut TestAppContext) {
    let (_s, _view, vcx) = panel(cx);
    assert!(vcx.debug_bounds("thread-loading").is_none());
    assert!(vcx.debug_bounds("thread-load-error").is_none());
}

#[gpui::test]
fn failed_replies_show_an_error_and_retry_asks_again(cx: &mut TestAppContext) {
    let (src, _view, vcx) = unloaded_panel(cx, true);
    assert!(vcx.debug_bounds("thread-load-error").is_some());
    assert!(vcx.debug_bounds("thread-loading").is_none());
    let b = vcx.debug_bounds("thread-retry").expect("retry button");
    vcx.simulate_click(b.center(), gpui::Modifiers::none());
    assert_eq!(
        src.read_with(vcx, |s, _| s.reply_retries.clone()),
        vec![root_id()]
    );
}

#[gpui::test]
fn the_bell_shows_only_when_the_thread_can_be_followed(cx: &mut TestAppContext) {
    let (src, _view, vcx) = panel(cx);
    assert!(vcx.debug_bounds("thread-follow").is_none());
    src.update(vcx, |s, cx| {
        s.follow = Some(false);
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("thread-follow").is_some());
}

#[gpui::test]
fn the_bell_follows_and_unfollows(cx: &mut TestAppContext) {
    let (src, view, vcx) = panel(cx);
    src.update(vcx, |s, cx| {
        s.follow = Some(false);
        cx.notify();
    });
    vcx.run_until_parked();
    let at = vcx.debug_bounds("thread-follow").expect("bell").center();
    vcx.simulate_click(at, gpui::Modifiers::none());
    assert_eq!(
        src.read_with(vcx, |s, _| s.follows.clone()),
        [(root_id(), true)]
    );
    assert_eq!(view.read_with(vcx, |p, cx| p.followed(cx)), Some(true));
    // Keyboard: the bell is a tab stop that Enter activates.
    view.update_in(vcx, |p, w, cx| p.focus_follow(w, cx));
    vcx.simulate_keystrokes("enter");
    assert_eq!(
        src.read_with(vcx, |s, _| s.follows.clone()),
        [(root_id(), true), (root_id(), false)]
    );
}

#[gpui::test]
fn the_header_title_bell_and_pop_out_line_up(cx: &mut TestAppContext) {
    let (src, _view, vcx) = panel(cx);
    src.update(vcx, |s, cx| {
        s.follow = Some(true);
        cx.notify();
    });
    vcx.run_until_parked();
    let bell = vcx.debug_bounds("thread-follow").expect("bell");
    let pop = vcx.debug_bounds("thread-pop-out").expect("pop-out");
    let close = vcx.debug_bounds("thread-close").expect("close");
    // The title and the conversation under it, as one block.
    let title = vcx.debug_bounds("thread-heading").expect("title");
    // The pop-out is an icon button the size of the bell and the close.
    assert_eq!(pop.size, bell.size);
    assert_eq!(pop.size, close.size);
    for b in [pop, close, title] {
        let off = (b.center().y - bell.center().y).abs();
        assert!(off < gpui::px(0.5), "{b:?} off the bell's line");
    }
}

#[gpui::test]
fn the_header_names_the_conversation_and_the_replies_rule_separates_the_root(
    cx: &mut TestAppContext,
) {
    let (_src, _view, vcx) = panel(cx);
    let title = vcx.debug_bounds("thread-title").expect("the title");
    let subtitle = vcx
        .debug_bounds("thread-subtitle")
        .expect("the conversation subtitle");
    assert!(subtitle.size.width > gpui::px(0.0));
    assert!(
        subtitle.top() >= title.bottom(),
        "the conversation sits under the title"
    );
    // Every row's avatar shares the selector and the lookup returns the last
    // one drawn: a reply's, which sits under the rule; the rule itself sits
    // under the heading, with the root between them.
    let reply = vcx
        .debug_bounds("message-avatar")
        .expect("a reply's avatar");
    let rule = vcx
        .debug_bounds("thread-replies-divider")
        .expect("the replies divider");
    assert!(
        rule.top() > subtitle.bottom() + gpui::px(40.0),
        "the root sits between the heading and the rule"
    );
    assert!(
        rule.bottom() <= reply.top(),
        "the replies sit under the rule"
    );
}

#[gpui::test]
fn thread_rows_follow_a_settings_reload(cx: &mut TestAppContext) {
    use gpui::BorrowAppContext as _;
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, "{}").unwrap();
    let file = paths.settings.clone();
    cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
    let (_src, view, vcx) = panel(cx);
    assert!(view.read_with(vcx, |p, _| p.shows_avatars()));
    assert!(vcx.debug_bounds("message-avatar").is_some());
    std::fs::write(
        &file,
        r#"{"buffer_font_family": "Menlo", "messages": {"show_avatars": false, "clock": "12h"}}"#,
    )
    .unwrap();
    vcx.update(|_, cx| {
        cx.update_global::<settings::SettingsStore, _>(|s, _| {
            s.reload();
        })
    });
    vcx.run_until_parked();
    assert!(!view.read_with(vcx, |p, _| p.shows_avatars()));
    assert!(vcx.debug_bounds("message-avatar").is_none());
    assert_eq!(
        view.read_with(vcx, |p, _| p.code_font().to_string()),
        "Menlo"
    );
    assert_eq!(view.read_with(vcx, |p, _| p.clock()), Clock::H12);
}

#[gpui::test]
fn up_in_the_thread_composer_edits_the_last_own_reply(cx: &mut TestAppContext) {
    let (src, view, vcx) = panel(cx);
    src.update(vcx, |s, _| {
        s.me = Some(uid("u3"));
        s.caps.edit = true;
    });
    let composer = view.read_with(vcx, |p, _| p.composer().clone());
    vcx.focus(&composer);
    vcx.dispatch_action(components::EditLast);
    vcx.run_until_parked();
    assert_eq!(
        composer.read_with(vcx, |c, _| c.editing().cloned()),
        Some(mid("C1", "1200.000001"))
    );
    assert_eq!(
        composer.read_with(vcx, |c, cx| c.composed(cx).text.to_string()),
        "second reply"
    );
    // The reply row is marked while it is edited.
    assert!(vcx.debug_bounds("message-editing-chip").is_some());
    composer.update(vcx, |c, cx| c.set_text("second reply!".into(), cx));
    vcx.dispatch_action(components::Send);
    vcx.run_until_parked();
    assert_eq!(
        src.read_with(vcx, |s, _| s.edits.clone()),
        vec![(mid("C1", "1200.000001"), "second reply!".to_string())]
    );
    assert!(src.read_with(vcx, |s, _| s.replies.is_empty()));
    assert!(vcx.debug_bounds("message-editing-chip").is_none());
}

fn broadcast_timeline(
    cx: &mut TestAppContext,
    root_loaded: bool,
) -> (Entity<Src>, Entity<Timeline<Src>>, &mut VisualTestContext) {
    init(cx);
    let src = cx.new(|_| new_src_bc(threads_caps(), false, false, Some(root_loaded)));
    let s2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(s2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    (src, view, vcx)
}

#[gpui::test]
fn broadcast_reply_in_channel_names_the_root(cx: &mut TestAppContext) {
    let (_src, view, vcx) = broadcast_timeline(cx, true);
    assert!(vcx.debug_bounds("thread-broadcast-context").is_some());
    let label = view.read_with(vcx, |v, cx| {
        v.broadcast_context(&mid("C1", "1100.000001"), cx)
    });
    assert_eq!(label.as_deref(), Some("Replied to a thread: the root"));
    // The root itself is no broadcast reply.
    assert_eq!(
        view.read_with(vcx, |v, cx| v.broadcast_context(&root_id(), cx)),
        None
    );
}

#[gpui::test]
fn broadcast_reply_without_loaded_root_has_no_snippet(cx: &mut TestAppContext) {
    let (_src, view, vcx) = broadcast_timeline(cx, false);
    assert!(vcx.debug_bounds("thread-broadcast-context").is_some());
    let label = view.read_with(vcx, |v, cx| {
        v.broadcast_context(&mid("C1", "1100.000001"), cx)
    });
    assert_eq!(label.as_deref(), Some("Replied to a thread"));
}

fn watch_events(
    view: &Entity<Timeline<Src>>,
    vcx: &mut VisualTestContext,
) -> Rc<RefCell<Vec<TimelineEvent>>> {
    let events = Rc::new(RefCell::new(vec![]));
    let e2 = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(view, move |_, ev: &TimelineEvent, _| {
            e2.borrow_mut().push(ev.clone())
        })
        .detach()
    });
    events
}

#[gpui::test]
fn clicking_the_context_line_opens_the_thread_on_its_root(cx: &mut TestAppContext) {
    let (_src, view, vcx) = broadcast_timeline(cx, false);
    let events = watch_events(&view, vcx);
    let line = vcx
        .debug_bounds("thread-broadcast-context")
        .expect("context line");
    vcx.simulate_click(line.center(), gpui::Modifiers::none());
    assert_eq!(*events.borrow(), vec![TimelineEvent::OpenThread(root_id())]);
}

#[gpui::test]
fn enter_on_the_focused_context_line_opens_the_thread(cx: &mut TestAppContext) {
    // Root not loaded: no summary pill on the root, so the only control in
    // the timeline that opens a thread is the context line.
    let (_src, view, vcx) = broadcast_timeline(cx, false);
    let events = watch_events(&view, vcx);
    // The line is a tab stop: the focus walk (what Tab does in the app; the
    // test window binds no Tab) reaches it, and Enter opens the thread. Walk
    // the tab order until Enter does something; that must be opening it.
    vcx.update(|w, cx| {
        let f = view.read(cx).focus_handle(cx);
        w.focus(&f, cx);
    });
    // Past the day pill: Enter there opens the date menu instead.
    vcx.update(|w, cx| w.focus_next(cx));
    for _ in 0..8 {
        vcx.update(|w, cx| w.focus_next(cx));
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        if !events.borrow().is_empty() {
            break;
        }
    }
    assert_eq!(*events.borrow(), vec![TimelineEvent::OpenThread(root_id())]);
}

#[gpui::test]
fn plain_message_has_no_broadcast_context(cx: &mut TestAppContext) {
    let (_view, vcx) = timeline(cx, threads_caps());
    assert!(vcx.debug_bounds("thread-broadcast-context").is_none());
}

#[gpui::test]
fn broadcast_reply_in_thread_says_also_sent_to_channel(cx: &mut TestAppContext) {
    init(cx);
    let src = cx.new(|_| new_src_bc(threads_caps(), false, false, Some(true)));
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(src, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("thread-broadcast-label").is_some());
    assert_eq!(
        view.read_with(vcx, |p, cx| p
            .broadcast_label(&mid("C1", "1100.000001"), cx)),
        Some("Also sent to #design-system".to_string())
    );
    assert_eq!(
        view.read_with(vcx, |p, cx| p
            .broadcast_label(&mid("C1", "1200.000001"), cx)),
        None
    );
}

#[gpui::test]
fn ordinary_replies_carry_no_broadcast_label(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = panel(cx);
    assert!(vcx.debug_bounds("thread-broadcast-label").is_none());
}

#[gpui::test]
fn hovering_a_grouped_reply_shows_its_time_in_the_gutter(cx: &mut TestAppContext) {
    init(cx);
    let mut s = new_src(threads_caps());
    let mut r3 = msg("C1", "1210.000001", "third reply");
    r3.thread_root = Some(root_id().ts);
    r3.author = Some(uid("u3"));
    reduce(
        &mut s.state,
        Input::RepliesLoaded {
            root: root_id(),
            page: HistoryPage {
                messages: vec![r3],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| s);
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(src, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    let row = vcx
        .debug_bounds("thread-row-1210.000001")
        .expect("the grouped reply");
    assert!(vcx.debug_bounds("message-gutter-time").is_none());
    vcx.simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-gutter-time").is_some());
    assert_eq!(vcx.debug_bounds("thread-row-1210.000001").unwrap(), row);
    vcx.simulate_mouse_move(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        None,
        Default::default(),
    );
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("message-gutter-time").is_none());
}

/// The thread summary under a root is a named, pressable button for assistive
/// technology (PAR-149).
#[gpui::test]
fn the_thread_summary_is_a_named_button(cx: &mut TestAppContext) {
    init(cx);
    let src = cx.new(|_| new_src(threads_caps()));
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    let buttons = common::a11y_buttons(vcx);
    assert!(
        buttons.contains(&("2 replies".to_string(), true)),
        "{buttons:?}"
    );
}

/// A shell that shows the thread panel in place of the conversation (the web
/// app when narrow) docks the toasts above the thread's composer.
#[gpui::test]
fn a_docked_thread_panel_shows_toasts_above_its_composer(cx: &mut TestAppContext) {
    let (_src, view, vcx) = panel(cx);
    vcx.update(|_, cx| {
        components::Toasts::push(
            cx,
            components::Toast::new(components::ToastKind::Info, "Link copied"),
        );
    });
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("toast-0").is_none(),
        "not docked by default"
    );
    view.update(vcx, |p, cx| {
        p.set_dock_toasts(true);
        cx.notify();
    });
    vcx.update(|_, cx| {
        components::Toasts::push(
            cx,
            components::Toast::new(components::ToastKind::Info, "Saved"),
        );
    });
    vcx.run_until_parked();
    let toast = vcx.debug_bounds("toast-0").expect("toast painted");
    let composer = vcx.debug_bounds("composer-frame").expect("composer");
    assert!(
        toast.bottom() <= composer.top(),
        "never covers the composer"
    );
}

/// The replies loaded again, the second one now carrying `count` thumbs-up
/// (none at 0): what a refetch brings.
fn refetched(count: u32) -> Input {
    let mut root = msg("C1", "1000.000001", "the root");
    root.reply_count = 2;
    let mut r2 = msg("C1", "1200.000001", "second reply");
    r2.thread_root = Some(root.id.ts.clone());
    r2.author = Some(uid("u3"));
    if count > 0 {
        r2.reactions = Arc::from(vec![domain::Reaction {
            emoji: thumbs(),
            count,
            users: Arc::from(vec![uid("u2")]),
            me: false,
        }]);
    }
    Input::RepliesLoaded {
        root: root_id(),
        page: HistoryPage {
            messages: vec![root, r2],
            has_more: false,
            thread_read: None,
        },
    }
}

fn thumbs() -> EmojiRef {
    EmojiRef {
        shortcode: "thumbsup".into(),
        unicode: Some("\u{1F44D}".into()),
        skin_tone: None,
    }
}

fn apply(src: &Entity<Src>, vcx: &mut VisualTestContext, input: Input) {
    src.update(vcx, |s, cx| {
        reduce(&mut s.state, input);
        cx.notify();
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        w.refresh();
        w.draw(cx).clear(cx);
    });
}

#[gpui::test]
fn refetched_thread_reactions_animate_nothing(cx: &mut TestAppContext) {
    let (src, _view, vcx) = panel(cx);
    for count in [1, 3, 0] {
        apply(&src, vcx, refetched(count));
        assert!(vcx.debug_bounds("reaction-count-old-thumbsup").is_none());
        assert!(vcx.debug_bounds("reaction-out-thumbsup").is_none());
        common::assert_no_frames(vcx);
    }
    apply(&src, vcx, refetched(1));
    apply(
        &src,
        vcx,
        Input::Provider(domain::ProviderEvent::ReactionChanged {
            id: mid("C1", "1200.000001"),
            emoji: thumbs(),
            user: uid("u3"),
            added: true,
        }),
    );
    assert!(
        vcx.debug_bounds("reaction-count-old-thumbsup").is_some(),
        "a live change still moves"
    );
}

/// Replies arriving after the skeleton fade in; nothing else asks for frames.
fn replies_handoff(cx: &mut TestAppContext, mode: Mode) {
    mode.apply(cx);
    let (src, _view, vcx) = unloaded_panel(cx, false);
    let replies = new_src(threads_caps()).state.threads[&root_id()]
        .replies
        .clone();
    src.update(vcx, |s, cx| {
        s.state.threads.get_mut(&root_id()).unwrap().replies = replies;
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("thread-loading").is_none());
    let fading = frames_requested(vcx) > 0;
    assert_eq!(fading, mode == Mode::Live);
    advance(vcx, past_base());
    assert_no_frames(vcx);
}

#[gpui::test]
fn replies_fade_in_after_the_skeleton(cx: &mut TestAppContext) {
    replies_handoff(cx, Mode::Live);
}

#[gpui::test]
fn replies_fade_in_after_the_skeleton_reduced(cx: &mut TestAppContext) {
    replies_handoff(cx, Mode::Reduced);
}

#[gpui::test]
fn replies_fade_in_after_the_skeleton_frozen(cx: &mut TestAppContext) {
    replies_handoff(cx, Mode::Frozen);
}

/// The header stacks the title (`font.size.lg`) over the conversation
/// (`font.size.xs`): it holds both line boxes, and is 56 px when they fit.
#[gpui::test]
fn the_header_holds_both_lines_of_its_heading(cx: &mut TestAppContext) {
    let (_src, _view, vcx) = panel(cx);
    for (style, height) in [
        (r#""font.size.lg": 11, "font.size.xs": 9"#, 56.0),
        // 37 px of title over 29 px of conversation, and the 1 px rule.
        (r#""font.size.lg": 23, "font.size.xs": 18"#, 67.0),
    ] {
        vcx.update(|_, cx| common::apply_theme(cx, style));
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let header = vcx.debug_bounds("thread-header").expect("header");
        let heading = vcx.debug_bounds("thread-heading").expect("heading");
        assert!(
            header.size.height >= heading.size.height,
            "{style}: {header:?} {heading:?}"
        );
        assert_eq!(header.size.height, gpui::px(height), "{style}");
    }
}

/// The APP tag is a box smaller than its line box on purpose: it grows with
/// `font.size.3xs`, in the same proportion.
#[gpui::test]
fn the_app_tag_scales_with_its_text(cx: &mut TestAppContext) {
    init(cx);
    let mut s = new_src(threads_caps());
    s.state.members.get_mut(&uid("u2")).expect("author").is_bot = true;
    let src = cx.new(|_| s);
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|_, cx| common::apply_theme(cx, r#""font.size.3xs": 15"#));
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let tag = vcx.debug_bounds("message-app-tag").expect("tag");
    assert_eq!(tag.size.height, gpui::px(24.0));
}

/// Clicks across the row of the message at `ts` until a link answers, as a
/// pointer looking for it would.
fn click_link_in_row(
    cx: &mut TestAppContext,
    set: impl FnOnce(&mut Src),
    row: &'static str,
) -> Vec<String> {
    init(cx);
    let mut s = new_src(threads_caps());
    s.links = true;
    set(&mut s);
    let src = cx.new(|_| s);
    let s2 = src.clone();
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(s2, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let b = vcx
        .debug_bounds(row)
        .unwrap_or_else(|| panic!("{row} not drawn"));
    let mut y = b.top() + gpui::px(2.);
    while y < b.bottom() {
        let mut x = b.left() + gpui::px(2.);
        while x < b.right() {
            vcx.simulate_click(gpui::point(x, y), gpui::Modifiers::none());
            let linked = src.read_with(vcx, |s, _| s.linked.clone());
            if !linked.is_empty() {
                return linked;
            }
            x += gpui::px(6.);
        }
        y += gpui::px(4.);
    }
    Vec::new()
}

#[gpui::test]
fn a_channel_link_in_the_thread_root_opens_the_channel(cx: &mut TestAppContext) {
    let linked = click_link_in_row(cx, |_| {}, "thread-row-1000.000001");
    assert_eq!(linked, ["c:C2"]);
}

#[gpui::test]
fn a_channel_link_in_a_reply_opens_the_channel(cx: &mut TestAppContext) {
    let linked = click_link_in_row(cx, |_| {}, "thread-row-1100.000001");
    assert_eq!(linked, ["c:C3"]);
}

#[gpui::test]
fn a_web_link_in_a_thread_has_the_copy_context_menu(cx: &mut TestAppContext) {
    init(cx);
    // Set before the panel draws: parsed messages are kept.
    let mut s = new_src(threads_caps());
    s.links = true;
    s.external_links = true;
    let src = cx.new(|_| s);
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(src, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    // The link's own element is drawn for assistive technology: where it is.
    common::a11y_nodes(vcx);
    let at = vcx.debug_bounds("message-link").expect("the link").center();
    vcx.simulate_mouse_move(at, None, gpui::Modifiers::none());
    vcx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    vcx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("message-link-menu").is_some());
    assert_eq!(common::menu_item_names(vcx), ["Copy link", "Open link"]);
    let copy = vcx.debug_bounds("message-link-copy").expect("Copy link");
    vcx.simulate_click(copy.center(), gpui::Modifiers::none());
    vcx.run_until_parked();
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("https://docs.example/thread")
    );
}

#[gpui::test]
fn a_mention_in_a_reply_opens_the_profile(cx: &mut TestAppContext) {
    let linked = click_link_in_row(cx, |_| {}, "thread-row-1200.000001");
    assert_eq!(linked, ["u:u3"]);
}

#[gpui::test]
fn a_group_mention_in_a_reply_opens_the_group(cx: &mut TestAppContext) {
    let linked = click_link_in_row(cx, |s| s.group_links = true, "thread-row-1200.000001");
    assert_eq!(linked, ["g:S1"]);
}

#[gpui::test]
fn a_group_mention_in_a_reply_is_no_link_without_a_group_screen(cx: &mut TestAppContext) {
    let linked = click_link_in_row(cx, |s| s.no_groups = true, "thread-row-1200.000001");
    assert_eq!(linked, [""; 0]);
}

/// A thread whose root carries `f` alone.
fn one_file_panel(
    cx: &mut TestAppContext,
    f: domain::FileRef,
    collapsed: bool,
) -> (Entity<Src>, &mut VisualTestContext) {
    init(cx);
    let mut src = new_src(threads_caps());
    src.collapsed = collapsed;
    let mut root = msg("C1", "1000.000001", "the root");
    root.files = Arc::from([f]);
    reduce(
        &mut src.state,
        Input::RepliesLoaded {
            root: root_id(),
            page: HistoryPage {
                messages: vec![root],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| src);
    let s2 = src.clone();
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(s2, root_id(), Clock::H24, cx));
    view.update(vcx, |p, cx| {
        p.set_inline_images(settings::InlineImages::Always, cx)
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    (src, vcx)
}

#[gpui::test]
fn thread_deleted_file_offers_nothing(cx: &mut TestAppContext) {
    let mut f = file("T", "gone.zip", domain::FileKind::Other);
    f.tombstone = true;
    let (src, vcx) = one_file_panel(cx, f, false);
    assert!(vcx.debug_bounds("file-download-T").is_none());
    click_file(vcx, "file-card-T");
    click_file(vcx, "file-card-T");
    let got = vcx.read(|cx| src.read(cx).downloads.len() + src.read(cx).viewed.len());
    assert_eq!(got, 0);
}

#[gpui::test]
fn thread_picture_waits_for_a_click_when_previews_are_collapsed(cx: &mut TestAppContext) {
    let f = file("P", "cat.png", domain::FileKind::Image);
    let (src, vcx) = one_file_panel(cx, f, true);
    click_file(vcx, "file-card-P");
    assert!(vcx.read(|cx| src.read(cx).viewed.is_empty()), "revealed");
    click_file(vcx, "file-card-P");
    assert_eq!(vcx.read(|cx| src.read(cx).viewed.len()), 1, "opened");
}

#[gpui::test]
fn thread_clip_that_cannot_be_fetched_opens_in_the_browser(cx: &mut TestAppContext) {
    let mut f = file("V", "demo.mp4", domain::FileKind::Video);
    f.mime = Arc::from("video/mp4");
    let (src, vcx) = one_file_panel(cx, f, false);
    click_file(vcx, "file-card-V");
    assert_eq!(vcx.read(|cx| src.read(cx).clip_fetches), 1);
    assert_eq!(vcx.opened_url(), None);
    click_file(vcx, "file-card-V");
    assert_eq!(vcx.opened_url().as_deref(), Some("https://chat.example/m"));
}

/// Every card stays inside the panel at its narrowest and default widths.
#[gpui::test]
fn thread_file_cards_fit_the_panel_width(cx: &mut TestAppContext) {
    let (_src, view, vcx) = files_panel(cx);
    view.update(vcx, |p, cx| {
        p.set_inline_images(settings::InlineImages::Always, cx)
    });
    for width in [
        themes::metrics::LAYOUT_DETAIL_PANEL_MIN,
        themes::metrics::layout_detail_panel(),
    ] {
        vcx.simulate_resize(gpui::size(width, gpui::px(900.0)));
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        for sel in ["file-card-P", "file-card-Z", "file-card-Q"] {
            let b = vcx.debug_bounds(sel).expect(sel);
            assert!(
                b.left() >= gpui::px(0.0) && b.right() <= width,
                "{sel} {b:?} leaves a panel {width:?} wide"
            );
        }
    }
}

#[gpui::test]
fn thread_pdf_draws_a_card_and_downloads(cx: &mut TestAppContext) {
    let mut f = file("D", "plan.pdf", domain::FileKind::Pdf);
    f.mime = Arc::from("application/pdf");
    let (src, vcx) = one_file_panel(cx, f, false);
    assert!(vcx.debug_bounds("file-card-D").is_some());
    click_file(vcx, "file-download-D");
    let got = vcx.read(|cx| src.read(cx).downloads.clone());
    assert_eq!(got, [domain::FileId(Arc::from("D"))]);
}

#[gpui::test]
fn thread_gif_opens_in_the_viewer(cx: &mut TestAppContext) {
    let mut f = file("G", "wave.gif", domain::FileKind::Image);
    f.mime = Arc::from("image/gif");
    f.animated = f.thumbs.clone();
    let (src, vcx) = one_file_panel(cx, f, false);
    click_file(vcx, "file-card-G");
    let got = vcx.read(|cx| src.read(cx).viewed.clone());
    assert_eq!(got, [vec![domain::FileId(Arc::from("G"))]]);
}

/// The replies' text is selected and copied like the timeline's, under the
/// panel's own key context.
#[gpui::test]
fn reply_text_is_selected_and_copied(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        cx.bind_keys([gpui::KeyBinding::new(
            "ctrl-c",
            components::text_input::Copy,
            Some("ThreadPanel && !TextInput"),
        )])
    });
    let src = cx.new(|_| new_src(threads_caps()));
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| ThreadPanel::new(src, root_id(), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let b = vcx
        .debug_bounds("thread-row-1100.000001")
        .expect("the reply is drawn");
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    // On its only line, at the bottom of the row.
    let from =
        b.bottom_left() + gpui::point(components::message_row::body_indent(), gpui::px(-16.0));
    vcx.simulate_mouse_move(from, None, none);
    vcx.simulate_mouse_down(from, left, none);
    vcx.simulate_mouse_move(b.bottom_right(), left, none);
    vcx.simulate_mouse_up(b.bottom_right(), left, none);
    vcx.simulate_keystrokes("ctrl-c");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("first reply")
    );
}

/// A reply that is deleted or edited drops its selection, also when its row
/// is scrolled out.
#[gpui::test]
fn a_changed_reply_drops_its_selection(cx: &mut TestAppContext) {
    init(cx);
    cx.update(|cx| {
        cx.bind_keys([gpui::KeyBinding::new(
            "ctrl-c",
            components::text_input::Copy,
            Some("ThreadPanel && !TextInput"),
        )])
    });
    let id = || mid("C1", "1100.000001");
    let edited = domain::ProviderEvent::MessageEdited {
        id: id(),
        text: "changed".into(),
        plain: "changed".into(),
        edited: domain::test_support::ts("1300.000001"),
    };
    let row = "thread-row-1100.000001";
    for event in [domain::ProviderEvent::MessageDeleted(id()), edited] {
        let src = cx.new(|_| {
            let mut s = new_src(threads_caps());
            let tall: Arc<str> = ["line"; 400].join("\n").into();
            reduce(
                &mut s.state,
                Input::Provider(domain::ProviderEvent::MessageEdited {
                    id: mid("C1", "1200.000001"),
                    text: tall.clone(),
                    plain: tall,
                    edited: domain::test_support::ts("1201.000001"),
                }),
            );
            s
        });
        let shown = src.clone();
        let (_view, vcx) =
            cx.add_window_view(move |_w, cx| ThreadPanel::new(shown, root_id(), Clock::H24, cx));
        let draw = |vcx: &mut VisualTestContext| {
            vcx.run_until_parked();
            vcx.update(|w, cx| w.draw(cx).clear(cx));
        };
        draw(vcx);
        let b = vcx.debug_bounds(row).expect("the reply is drawn");
        let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        let from =
            b.bottom_left() + gpui::point(components::message_row::body_indent(), gpui::px(-16.0));
        vcx.simulate_mouse_move(from, None, none);
        vcx.simulate_mouse_down(from, left, none);
        vcx.simulate_mouse_move(b.bottom_right(), left, none);
        vcx.simulate_mouse_up(b.bottom_right(), left, none);
        vcx.simulate_event(gpui::ScrollEvent {
            position: b.center(),
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-3000.0))),
            ..Default::default()
        });
        draw(vcx);
        assert!(vcx.debug_bounds(row).is_none(), "still drawn");
        let copied = |vcx: &mut VisualTestContext| {
            vcx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
            vcx.simulate_keystrokes("ctrl-c");
            vcx.read_from_clipboard().and_then(|c| c.text())
        };
        assert_eq!(copied(vcx).as_deref(), Some("first reply"));
        let name = format!("{event:?}");
        vcx.update(|_, cx| {
            src.update(cx, |s, cx| {
                reduce(&mut s.state, Input::Provider(event));
                cx.notify();
            })
        });
        draw(vcx);
        assert_eq!(copied(vcx).as_deref(), Some("before"), "{name}");
    }
}

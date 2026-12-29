//! A conversation whose previews are collapsed: images and clips wait for a
//! click, and link cards wait behind a "Show previews" row.

use crate::common;

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use components::timeline::ClipDone;
use components::{Timeline, TimelineSource};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Block, Capabilities, ConversationId, FileId, FileKind, FileRef, HistoryPage, Input, Member,
    Message, MessageId, MessageWindow, ProviderExt, RemoteUrl, Rendition, RichText, UserId,
    VideoInfo, WorkspaceState, reduce,
};
use gpui::{
    App, AppContext as _, Modifiers, Render, TestAppContext, VisualTestContext, Window, prelude::*,
};
use settings::{Clock, InlineImages, WorkspaceKey};

fn url(s: &str) -> RemoteUrl {
    RemoteUrl(Arc::from(s))
}

fn file(id: &str, kind: FileKind) -> FileRef {
    let video = (kind == FileKind::Video).then(|| VideoInfo {
        mp4_low: Some(url("https://files.example/low.mp4")),
        duration_ms: Some(60_000),
        ..Default::default()
    });
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from(if video.is_some() {
            "clip.mp4"
        } else {
            "cat.png"
        }),
        title: None,
        mime: Arc::from(if video.is_some() {
            "video/mp4"
        } else {
            "image/png"
        }),
        size: 2048,
        kind,
        thumbs: Arc::from([Rendition {
            url: url("https://files.example/t360"),
            width: 360,
            height: 200,
        }]),
        animated: [].into(),
        download: Some(url("https://files.example/dl")),
        preview: None,
        video,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

/// A parser that gives every message one link card.
struct CardParser;

impl domain::ContentParser for CardParser {
    fn parse(&self, _: &Message) -> RichText {
        RichText {
            blocks: Arc::from(vec![Block::Card(domain::Card {
                color: None,
                author: None,
                title: None,
                body: vec![],
                fields: vec![],
                image: None,
                thumb: None,
                footer: None,
            })]),
        }
    }
}

#[derive(Default)]
struct Counts {
    media: Cell<usize>,
    clips: Cell<usize>,
}

struct Src {
    state: WorkspaceState,
    collapsed: Rc<Cell<bool>>,
    cards: bool,
    counts: Rc<Counts>,
}

impl TimelineSource for Src {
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
    fn react(&mut self, _: MessageId, _: domain::EmojiRef, _: bool, _: &mut App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn previews_collapsed(&self, _: &ConversationId, _: &App) -> bool {
        self.collapsed.get()
    }
    fn content(&self) -> Arc<dyn domain::ContentParser> {
        if self.cards {
            Arc::new(CardParser)
        } else {
            Arc::new(domain::PlainParser)
        }
    }
    fn open_media(&mut self, _: components::media_viewer::Gallery, _: &mut App) {
        self.counts.media.set(self.counts.media.get() + 1);
    }
    fn download_clip(&mut self, _: RemoteUrl, _: PathBuf, _: ClipDone, _: &mut App) {
        // The real download answers later; calling `done` here would update
        // the timeline while it is still being updated.
        self.counts.clips.set(self.counts.clips.get() + 1);
    }
}

struct Root(gpui::Entity<Timeline<Src>>);

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        gpui::div().size_full().child(self.0.clone())
    }
}

struct Setup<'a> {
    vcx: &'a mut VisualTestContext,
    counts: Rc<Counts>,
    timeline: gpui::Entity<Timeline<Src>>,
}

fn setup(
    cx: &mut TestAppContext,
    collapsed: bool,
    cards: bool,
    files: Vec<FileRef>,
    inline: InlineImages,
) -> Setup<'_> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let mut m = msg("C1", "1000.000001", "look");
    m.author = Some(uid("u2"));
    m.files = Arc::from(files);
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
    let counts: Rc<Counts> = Rc::default();
    let c = counts.clone();
    let (root, vcx) = cx.add_window_view(move |_, cx| {
        let src = cx.new(move |_| Src {
            state,
            collapsed: Rc::new(Cell::new(collapsed)),
            cards,
            counts: c,
        });
        let timeline = cx.new(|cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
        timeline.update(cx, |t, cx| t.set_inline_images(inline, cx));
        Root(timeline)
    });
    let timeline = root.read_with(vcx, |r, _| r.0.clone());
    redraw(vcx);
    Setup {
        vcx,
        counts,
        timeline,
    }
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(vcx: &mut VisualTestContext, sel: &'static str) {
    let at = vcx
        .debug_bounds(sel)
        .unwrap_or_else(|| panic!("{sel}"))
        .center();
    vcx.simulate_click(at, Modifiers::none());
    redraw(vcx);
}

#[gpui::test]
fn a_collapsed_image_opens_only_after_a_click_shows_it(cx: &mut TestAppContext) {
    let s = setup(
        cx,
        true,
        false,
        vec![file("F1", FileKind::Image)],
        InlineImages::Always,
    );
    assert!(s.timeline.read_with(s.vcx, |t, _| t.previews_collapsed()));
    click(s.vcx, "file-card-F1");
    assert_eq!(s.counts.media.get(), 0, "the first click only shows it");
    click(s.vcx, "file-card-F1");
    assert_eq!(s.counts.media.get(), 1, "the second click opens the viewer");
}

#[gpui::test]
fn an_expanded_image_opens_at_once(cx: &mut TestAppContext) {
    let s = setup(
        cx,
        false,
        false,
        vec![file("F1", FileKind::Image)],
        InlineImages::Always,
    );
    click(s.vcx, "file-card-F1");
    assert_eq!(s.counts.media.get(), 1);
}

#[gpui::test]
fn a_collapsed_clip_is_shown_by_a_click_before_it_plays(cx: &mut TestAppContext) {
    let s = setup(
        cx,
        true,
        false,
        vec![file("V1", FileKind::Video)],
        InlineImages::OnClick,
    );
    click(s.vcx, "file-card-V1");
    assert_eq!(s.counts.clips.get(), 0, "the first click does not start it");
    click(s.vcx, "file-card-V1");
    assert_eq!(s.counts.clips.get(), 1, "the second click starts it");
}

#[gpui::test]
fn a_collapsed_conversation_offers_show_previews_for_cards(cx: &mut TestAppContext) {
    let s = setup(cx, true, true, vec![], InlineImages::OnClick);
    assert!(s.vcx.debug_bounds("timeline-show-previews").is_some());
    click(s.vcx, "timeline-show-previews");
    assert!(
        s.vcx.debug_bounds("timeline-show-previews").is_none(),
        "the row goes once the previews are shown"
    );
}

#[gpui::test]
fn an_expanded_conversation_has_no_show_previews_row(cx: &mut TestAppContext) {
    let s = setup(cx, false, true, vec![], InlineImages::OnClick);
    assert!(s.vcx.debug_bounds("timeline-show-previews").is_none());
}

#[gpui::test]
fn a_collapsed_message_without_previews_has_no_row(cx: &mut TestAppContext) {
    let s = setup(cx, true, false, vec![], InlineImages::OnClick);
    assert!(s.vcx.debug_bounds("timeline-show-previews").is_none());
}

#[gpui::test]
fn enter_on_show_previews_shows_them_and_opens_no_menu(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let s = setup(cx, true, true, vec![], InlineImages::OnClick);
    common::bind_shipped_enter(s.vcx);
    let id = msg("C1", "1000.000001", "").id;
    s.vcx
        .update(|w, cx| w.focus(&s.timeline.read(cx).focus_handle(cx), cx));
    s.timeline.update(s.vcx, |t, cx| t.select(Some(id), cx));
    redraw(s.vcx);
    common::focus_named(s.vcx, |name| name == "Show previews");
    common::press_enter(s.vcx);
    redraw(s.vcx);
    assert!(s.vcx.debug_bounds("timeline-show-previews").is_none());
    assert_eq!(
        s.timeline
            .read_with(s.vcx, |t, _| t.menu_open_for().cloned()),
        None
    );
}

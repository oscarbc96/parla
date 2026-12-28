//! Two or more files of a message: one row of same-height tiles under a header
//! with a count, a collapse toggle and Download all.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use components::attachment_strip::{page, visible};
use components::media_viewer::Gallery;
use components::{Timeline, TimelineSource};
use domain::test_support::{cid, member, msg, uid};
use domain::{
    Capabilities, ConversationId, FileId, FileKind, FileRef, HistoryPage, Input, Member, MessageId,
    MessageWindow, ProviderExt, RemoteUrl, Rendition, UserId, WorkspaceState, reduce,
};
use gpui::{
    App, AppContext as _, Modifiers, ScrollDelta, ScrollEvent, TestAppContext, VisualTestContext,
    point, px,
};
use settings::{Clock, WorkspaceKey};

fn url(s: &str) -> RemoteUrl {
    RemoteUrl(Arc::from(s))
}

fn image(id: &str) -> FileRef {
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from(format!("{id}.png").as_str()),
        title: None,
        mime: Arc::from("image/png"),
        size: 2048,
        kind: FileKind::Image,
        thumbs: Arc::from([Rendition {
            url: url(&format!("https://files.example/{id}/t360")),
            width: 360,
            height: 200,
        }]),
        animated: [].into(),
        download: Some(url(&format!("https://files.example/{id}/dl"))),
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

type Log = Rc<RefCell<Vec<FileId>>>;

struct Src {
    state: WorkspaceState,
    opened: Rc<RefCell<Vec<Gallery>>>,
    downloads: Log,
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
    fn download(&mut self, f: &FileRef, _: &mut App) {
        self.downloads.borrow_mut().push(f.id.clone());
    }
    fn open_media(&mut self, g: Gallery, _: &mut App) {
        self.opened.borrow_mut().push(g);
    }
}

struct Stage<'a> {
    vcx: &'a mut VisualTestContext,
    opened: Rc<RefCell<Vec<Gallery>>>,
    downloads: Log,
}

fn stage<'a>(cx: &'a mut TestAppContext, ids: &[&str]) -> Stage<'a> {
    let files = ids.iter().map(|i| image(i)).collect();
    let (src, opened, downloads) = source(cx, files);
    let (_view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    draw(vcx);
    Stage {
        vcx,
        opened,
        downloads,
    }
}

fn source(
    cx: &mut TestAppContext,
    files: Arc<[FileRef]>,
) -> (gpui::Entity<Src>, Rc<RefCell<Vec<Gallery>>>, Log) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.self_user = Some(uid("u1"));
    state.members.insert(uid("u2"), member("u2", "Bob"));
    let mut m = msg("C1", "1000.000001", "files");
    m.author = Some(uid("u2"));
    m.files = files;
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
    let opened: Rc<RefCell<Vec<Gallery>>> = Rc::default();
    let downloads: Log = Rc::default();
    let (o, d) = (opened.clone(), downloads.clone());
    let src = cx.new(move |_| Src {
        state,
        opened: o,
        downloads: d,
    });
    (src, opened, downloads)
}

fn draw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    let at = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} drawn"))
        .center();
    vcx.simulate_click(at, Modifiers::none());
    draw(vcx);
}

const MANY: [&str; 12] = ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L"];

#[gpui::test]
fn several_files_are_same_height_tiles_in_one_row(cx: &mut TestAppContext) {
    let s = stage(cx, &["A", "B"]);
    let a = s.vcx.debug_bounds("file-card-A").expect("tile A");
    let b = s.vcx.debug_bounds("file-card-B").expect("tile B");
    assert_eq!(a.top(), b.top(), "one row");
    assert_eq!(a.size, b.size, "equal tiles");
    assert_eq!(
        a.size.height,
        themes::metrics::LAYOUT_ATTACHMENT_TILE_HEIGHT
    );
    assert!(a.right() < b.left(), "side by side");
    assert!(s.vcx.debug_bounds("attachments-header").is_some());
    assert!(s.vcx.debug_bounds("attachments-toggle").is_some());
    assert!(
        s.vcx.debug_bounds("attachments-next").is_none(),
        "no overflow"
    );
}

#[gpui::test]
fn a_single_file_keeps_its_card(cx: &mut TestAppContext) {
    let s = stage(cx, &["A"]);
    let a = s.vcx.debug_bounds("file-card-A").expect("card A");
    assert_ne!(
        a.size.height,
        themes::metrics::LAYOUT_ATTACHMENT_TILE_HEIGHT
    );
    assert!(s.vcx.debug_bounds("attachments-header").is_none());
}

#[gpui::test]
fn the_toggle_folds_the_strip_and_brings_it_back(cx: &mut TestAppContext) {
    let s = stage(cx, &["A", "B"]);
    click(s.vcx, "attachments-toggle");
    assert!(s.vcx.debug_bounds("file-card-A").is_none(), "folded");
    assert!(s.vcx.debug_bounds("attachments-header").is_some());
    click(s.vcx, "attachments-toggle");
    assert!(s.vcx.debug_bounds("file-card-A").is_some(), "back");
}

#[gpui::test]
fn download_all_saves_every_file(cx: &mut TestAppContext) {
    let s = stage(cx, &["A", "B", "C"]);
    click(s.vcx, "attachments-download-all");
    let got: Vec<String> = s
        .downloads
        .borrow()
        .iter()
        .map(|f| f.0.to_string())
        .collect();
    assert_eq!(got, ["A", "B", "C"]);
}

#[gpui::test]
fn a_tile_downloads_its_own_file_without_opening_it(cx: &mut TestAppContext) {
    let s = stage(cx, &["A", "B"]);
    click(s.vcx, "file-download-B");
    let got: Vec<String> = s
        .downloads
        .borrow()
        .iter()
        .map(|f| f.0.to_string())
        .collect();
    assert_eq!(got, ["B"]);
    assert!(s.opened.borrow().is_empty());
}

#[gpui::test]
fn a_tile_opens_the_viewer_on_its_file(cx: &mut TestAppContext) {
    let s = stage(cx, &["A", "B", "C"]);
    // Images are held back by default: the first click shows it.
    click(s.vcx, "file-card-B");
    click(s.vcx, "file-card-B");
    let got = s.opened.borrow();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].index(), 1);
    assert_eq!(got[0].len(), 3, "prev and next step through the message");
}

#[gpui::test]
fn more_opens_the_message_menu(cx: &mut TestAppContext) {
    let s = stage(cx, &["A", "B"]);
    click(s.vcx, "file-more-A");
    assert!(s.vcx.debug_bounds("message-actions").is_some());
}

#[gpui::test]
fn an_overflowing_strip_scrolls_by_arrow_and_horizontal_wheel(cx: &mut TestAppContext) {
    let s = stage(cx, &MANY);
    let x = |vcx: &mut VisualTestContext| vcx.debug_bounds("file-card-B").map(|b| b.left());
    let start = x(s.vcx).expect("tile B");
    assert!(s.vcx.debug_bounds("attachments-prev").is_none());
    click(s.vcx, "attachments-next");
    let paged = x(s.vcx).expect("tile B still laid out");
    assert!(paged < start, "the arrow pages forward");
    assert!(s.vcx.debug_bounds("attachments-prev").is_some());
    click(s.vcx, "attachments-prev");
    assert_eq!(x(s.vcx), Some(start));

    let wheel = |vcx: &mut VisualTestContext, dx: f32, dy: f32| {
        let at = vcx.debug_bounds("file-card-C").expect("tile C").center();
        vcx.simulate_event(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
            ..Default::default()
        });
        draw(vcx);
    };
    wheel(s.vcx, 0.0, -100.0);
    assert_eq!(x(s.vcx), Some(start), "a vertical wheel is the timeline's");
    wheel(s.vcx, -100.0, 0.0);
    assert!(x(s.vcx).unwrap() < start, "trackpad or shift+wheel scrolls");
}

#[test]
fn only_the_tiles_near_the_viewport_load_their_picture() {
    let w = themes::metrics::LAYOUT_ATTACHMENT_TILE_WIDTH.as_f32();
    let step = w + themes::metrics::SPACE_4.as_f32();
    assert_eq!(visible(0.0, 2.0 * step, 50), 0..3);
    assert_eq!(visible(-10.0 * step, 2.0 * step, 50), 9..13);
    assert_eq!(visible(-100.0 * step, 2.0 * step, 5), 5..5);
}

#[test]
fn paging_stays_inside_the_strip() {
    assert_eq!(page(0.0, 500.0, 2000.0, false), 0.0);
    assert!(page(0.0, 500.0, 2000.0, true) < 0.0);
    assert_eq!(page(-1490.0, 500.0, 2000.0, true), -1500.0);
}

#[gpui::test]
fn keyboard_focus_reveals_a_clipped_tile_with_a_ring_over_it(cx: &mut TestAppContext) {
    let s = stage(
        cx,
        &[
            "A", "B", "C", "D", "E", "F", "G", "I", "J", "K", "L", "M", "N", "H",
        ],
    );
    let width = s.vcx.update(|w, _| w.viewport_size().width);
    let right = |vcx: &mut VisualTestContext| vcx.debug_bounds("file-card-H").map(|b| b.right());
    assert!(right(s.vcx).expect("laid out") > width, "H starts clipped");
    assert!(s.vcx.debug_bounds("attachment-focus-ring").is_none());

    for _ in 0..90 {
        s.vcx.update(|w, cx| w.focus_next(cx));
        // Any key press marks the focus as the keyboard's.
        s.vcx.simulate_keystrokes("f19");
        draw(s.vcx);
        draw(s.vcx);
        if right(s.vcx).is_some_and(|r| r <= width) {
            break;
        }
    }
    assert!(
        right(s.vcx).unwrap() <= width,
        "tabbing scrolls H into view"
    );
    assert!(s.vcx.debug_bounds("attachment-focus-ring").is_some());
}

/// The timeline in a box `width` wide, as beside an open thread.
struct Narrow {
    timeline: gpui::Entity<Timeline<Src>>,
    width: f32,
}

impl gpui::Render for Narrow {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .w(px(self.width))
            .h_full()
            .child(self.timeline.clone())
    }
}

/// Draws `ids` (long-named files) with a message column exactly `column` wide
/// and checks that every tile and button is inside it.
fn assert_tiles_inside_column(cx: &mut TestAppContext, ids: &[&'static str], column: f32) {
    let files = ids
        .iter()
        .map(|i| {
            let mut f = image(i);
            f.name = Arc::from(format!("quarterly-planning-export-final-{i}.bin").as_str());
            f.mime = Arc::from("application/octet-stream");
            f.kind = FileKind::Other;
            f.thumbs = [].into();
            f
        })
        .collect();
    let (src, ..) = source(cx, files);
    let (view, vcx) = cx.add_window_view(move |_w, cx| Narrow {
        timeline: cx.new(|cx| Timeline::new(src, cid("C1"), Clock::H24, cx)),
        width: 600.0,
    });
    draw(vcx);
    let gutter = 600.0 - strip_bounds(vcx).size.width.as_f32();
    view.update(vcx, |v, cx| {
        v.width = column + gutter;
        cx.notify();
    });
    draw(vcx);
    draw(vcx);
    let strip = strip_bounds(vcx);
    assert_eq!(strip.size.width, px(column), "the column");
    for id in ids {
        for part in ["file-card", "file-download", "file-more"] {
            let selector: &'static str = format!("{part}-{id}").leak();
            let b = vcx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} drawn"));
            assert!(
                b.left() >= strip.left() && b.right() <= strip.right(),
                "{selector} {b:?} outside the column {strip:?}"
            );
            assert!(
                b.top() >= strip.top() && b.bottom() <= strip.bottom(),
                "{selector} {b:?} outside the strip's height {strip:?}"
            );
        }
    }
    assert!(vcx.debug_bounds("attachments-next").is_none(), "no arrows");
}

fn strip_bounds(vcx: &mut VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    vcx.debug_bounds("attachment-strip").expect("strip")
}

#[gpui::test]
fn two_tiles_stay_inside_a_150_px_column(cx: &mut TestAppContext) {
    assert_tiles_inside_column(cx, &["A", "B"], 150.0);
}

#[gpui::test]
fn two_tiles_stay_inside_a_250_px_column(cx: &mut TestAppContext) {
    assert_tiles_inside_column(cx, &["A", "B"], 250.0);
}

#[gpui::test]
fn three_tiles_stay_inside_a_150_px_column(cx: &mut TestAppContext) {
    assert_tiles_inside_column(cx, &["A", "B", "C"], 150.0);
}

#[gpui::test]
fn three_tiles_stay_inside_a_250_px_column(cx: &mut TestAppContext) {
    assert_tiles_inside_column(cx, &["A", "B", "C"], 250.0);
}

/// Records every picture asked for and answers with a small PNG.
#[derive(Default)]
struct Fetched(Arc<std::sync::Mutex<Vec<String>>>);

impl media::MediaFetcher for Fetched {
    fn fetch(
        &self,
        src: &domain::ImageRef,
        _: u64,
    ) -> futures::future::BoxFuture<'static, Result<Vec<u8>, media::MediaError>> {
        // `Debug` of a provider URL shows only its host.
        if let domain::ImageRef::Provider(u) = src {
            self.0.lock().unwrap().push(u.0.to_string());
        }
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(36, 20)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        Box::pin(async move { Ok(png) })
    }
}

/// The pictures already loaded in the wide column come from the cache, so no
/// finished load redraws the strip once it narrows.
#[gpui::test]
fn a_column_that_turns_narrow_loads_every_stacked_picture(cx: &mut TestAppContext) {
    const IDS: [&str; 8] = ["A", "B", "C", "D", "E", "F", "G", "H"];
    let dir = tempfile::tempdir().unwrap();
    let fetcher = Fetched::default();
    let asked = fetcher.0.clone();
    let path = dir.path().to_path_buf();
    cx.update(|cx| cx.set_global(media::ImageCache::new(Arc::new(fetcher), path, 64 << 20)));
    let (src, ..) = source(cx, IDS.iter().map(|i| image(i)).collect());
    let (view, vcx) = cx.add_window_view(move |_w, cx| Narrow {
        timeline: cx.new(|cx| Timeline::new(src, cid("C1"), Clock::H24, cx)),
        width: 600.0,
    });
    vcx.simulate_resize(gpui::size(px(800.0), px(2400.0)));
    view.update(vcx, |v, cx| {
        v.timeline.update(cx, |t, cx| {
            t.set_inline_images(settings::InlineImages::Always, cx)
        });
        cx.notify();
    });
    draw(vcx);
    draw(vcx);
    let count = |id: &str| {
        let url = format!("https://files.example/{id}/t360");
        asked.lock().unwrap().iter().filter(|a| **a == url).count()
    };
    assert_eq!(count("A"), 1, "the wide column loads its first tiles");
    assert_eq!(count("H"), 0, "and not the ones far to the right");

    // Only what the app itself redraws: a forced draw would hide the gap.
    view.update(vcx, |v, cx| {
        v.width = 220.0;
        cx.notify();
    });
    vcx.run_until_parked();
    assert!(strip_bounds(vcx).size.width < px(250.0), "narrow");
    for id in IDS {
        assert_eq!(count(id), 1, "{id} is stacked in view and has no picture");
    }
}

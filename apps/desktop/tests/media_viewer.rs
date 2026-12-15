//! The media viewer window: keys step through the gallery and zoom, the
//! buttons reach the workspace, and Esc closes the window.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ::media::{MediaError, MediaFetcher, ViewerCache, ViewerImage};
use components::media_viewer::{Gallery, ViewerItem, Zoom, source};
use domain::test_support::msg;
use domain::{FileId, FileKind, FileRef, ImageRef, ProviderExt, RemoteUrl, Rendition};
use futures::future::{BoxFuture, ready};
use gpui::{App, TestAppContext, WindowHandle};
use parla::media_viewer::{MediaViewer, ViewerHost};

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

/// Never answers: the tests put the decoded images in place themselves.
struct Pending;

impl MediaFetcher for Pending {
    fn fetch(&self, _: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        Box::pin(ready(Err(MediaError::Refused)))
    }
}

#[derive(Clone, Default)]
struct Host {
    calls: Rc<RefCell<Vec<String>>>,
}

impl ViewerHost for Host {
    fn download(&self, f: &FileRef, _: &mut App) {
        self.calls.borrow_mut().push(format!("download {}", f.id.0));
    }
    fn open_external(&self, f: &FileRef, _: &mut App) {
        self.calls.borrow_mut().push(format!("open {}", f.id.0));
    }
}

fn open(cx: &mut TestAppContext, host: Host) -> WindowHandle<MediaViewer> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let items: Vec<ViewerItem> = ["A", "B", "C"]
        .iter()
        .enumerate()
        .map(|(i, id)| ViewerItem {
            file: image(id),
            message: msg("C1", &format!("1000.00000{}", i + 1), "").id,
            sender: "Bob".into(),
            created: None,
        })
        .collect();
    let gallery = Gallery::new(items, 0);
    let dir = std::env::temp_dir().join(format!("parla-viewer-test-{}", std::process::id()));
    let w = cx.add_window(move |_, cx| {
        let host: Rc<dyn ViewerHost> = Rc::new(host);
        MediaViewer::new(gallery, ViewerCache::new(Arc::new(Pending), dir), host, cx)
    });
    cx.run_until_parked();
    w.update(cx, |v, window, cx| {
        for id in ["A", "B", "C"] {
            let src = source(&image(id)).unwrap();
            v.images_mut()
                .insert_ready(&src, ViewerImage::solid(4000, 2000, [40, 90, 160, 255]));
        }
        v.focus(window, cx);
    })
    .unwrap();
    w
}

fn current(cx: &mut TestAppContext, w: WindowHandle<MediaViewer>) -> String {
    w.read_with(cx, |v, _| {
        v.gallery().current().unwrap().file.id.0.to_string()
    })
    .unwrap()
}

#[gpui::test]
fn arrow_keys_step_through_the_gallery_in_order(cx: &mut TestAppContext) {
    let w = open(cx, Host::default());
    cx.simulate_keystrokes(w.into(), "right");
    assert_eq!(current(cx, w), "B");
    cx.simulate_keystrokes(w.into(), "right right");
    assert_eq!(current(cx, w), "C", "stops at the last image");
    cx.simulate_keystrokes(w.into(), "left");
    assert_eq!(current(cx, w), "B");
}

#[gpui::test]
fn zoom_keys_change_the_zoom_and_stepping_resets_it(cx: &mut TestAppContext) {
    let w = open(cx, Host::default());
    let zoom = |cx: &mut TestAppContext| w.read_with(cx, |v, _| v.view_state().zoom).unwrap();
    assert_eq!(zoom(cx), Zoom::Fit);
    cx.simulate_keystrokes(w.into(), "0");
    assert_eq!(zoom(cx), Zoom::Scale(1.0), "0 is actual size");
    cx.simulate_keystrokes(w.into(), "=");
    assert_eq!(zoom(cx), Zoom::Scale(1.5));
    cx.simulate_keystrokes(w.into(), "- -");
    assert_eq!(zoom(cx), Zoom::Scale(0.75));
    cx.simulate_keystrokes(w.into(), "f");
    assert_eq!(zoom(cx), Zoom::Fit);
    cx.simulate_keystrokes(w.into(), "0 right");
    assert_eq!(zoom(cx), Zoom::Fit, "the next image opens fitted");
}

#[gpui::test]
fn download_and_open_buttons_reach_the_workspace(cx: &mut TestAppContext) {
    let host = Host::default();
    let w = open(cx, host.clone());
    let mut vcx = gpui::VisualTestContext::from_window(w.into(), cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    for sel in ["media-viewer-download", "media-viewer-open-external"] {
        let at = vcx.debug_bounds(sel).expect(sel).center();
        vcx.simulate_click(at, gpui::Modifiers::none());
    }
    assert_eq!(*host.calls.borrow(), ["download A", "open A"]);
}

#[gpui::test]
fn escape_closes_the_viewer(cx: &mut TestAppContext) {
    let w = open(cx, Host::default());
    cx.simulate_keystrokes(w.into(), "escape");
    cx.run_until_parked();
    assert!(
        w.update(cx, |_, _, _| ()).is_err(),
        "the window is gone after Esc"
    );
}

/// Files the test pretends were deleted from the workspace.
struct Deleted(Vec<String>);

#[derive(Clone)]
struct Watching {
    host: Host,
    deleted: gpui::Entity<Deleted>,
}

impl ViewerHost for Watching {
    fn download(&self, f: &FileRef, cx: &mut App) {
        self.host.download(f, cx)
    }
    fn open_external(&self, f: &FileRef, cx: &mut App) {
        self.host.open_external(f, cx)
    }
    fn watch(
        &self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<MediaViewer>,
    ) -> Option<gpui::Subscription> {
        Some(cx.observe_in(&self.deleted, window, |v, d, window, cx| {
            let gone = d.read(cx).0.clone();
            v.prune(|it| !gone.contains(&it.file.id.0.to_string()), window, cx);
        }))
    }
}

#[gpui::test]
fn a_deleted_message_leaves_the_viewer_and_the_last_one_closes_it(cx: &mut TestAppContext) {
    use gpui::AppContext as _;
    let w = open(cx, Host::default());
    let deleted = cx.new(|_| Deleted(Vec::new()));
    let host = Watching {
        host: Host::default(),
        deleted: deleted.clone(),
    };
    w.update(cx, |v, window, cx| {
        let g = v.gallery().clone();
        let images = ViewerCache::new(Arc::new(Pending), std::env::temp_dir());
        v.set_gallery(g, images, Rc::new(host), window, cx);
    })
    .unwrap();
    deleted.update(cx, |d, cx| {
        d.0.push("A".into());
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(current(cx, w), "B", "the deleted image is gone");
    deleted.update(cx, |d, cx| {
        d.0.extend(["B".into(), "C".into()]);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(w.update(cx, |_, _, _| ()).is_err(), "nothing left: closed");
}

#[gpui::test]
fn two_opens_in_one_turn_make_one_viewer_and_close_cancels_a_pending_open(cx: &mut TestAppContext) {
    use ::media::ImageCache;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let dir = tempfile::tempdir().unwrap();
    let gallery = || {
        Gallery::new(
            vec![ViewerItem {
                file: image("A"),
                message: msg("C1", "1000.000001", "").id,
                sender: "Bob".into(),
                created: None,
            }],
            0,
        )
    };
    let fetcher: Arc<dyn MediaFetcher> = Arc::new(Pending);
    let d = dir.path().to_path_buf();
    cx.update(|cx| cx.set_global(ImageCache::new(fetcher, d, 1 << 20)));
    cx.update(|cx| {
        for _ in 0..2 {
            parla::media_viewer::open(gallery(), Rc::new(Host::default()), cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "one viewer for two same-turn opens");
    cx.update(parla::media_viewer::close);
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
    cx.update(|cx| {
        parla::media_viewer::open(gallery(), Rc::new(Host::default()), cx);
        parla::media_viewer::close(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        0,
        "closed while opening leaves no viewer"
    );
}

#[gpui::test]
fn reopening_from_another_workspace_swaps_its_images_and_host_and_close_shuts_it(
    cx: &mut TestAppContext,
) {
    use ::media::ImageCache;
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let dir = tempfile::tempdir().unwrap();
    let gallery = || {
        Gallery::new(
            vec![ViewerItem {
                file: image("A"),
                message: msg("C1", "1000.000001", "").id,
                sender: "Bob".into(),
                created: None,
            }],
            0,
        )
    };
    let (first, second): (Arc<dyn MediaFetcher>, Arc<dyn MediaFetcher>) =
        (Arc::new(Pending), Arc::new(Pending));
    let (host_a, host_b) = (Host::default(), Host::default());
    for (fetcher, host) in [(&first, &host_a), (&second, &host_b)] {
        let (f, h, d) = (fetcher.clone(), host.clone(), dir.path().to_path_buf());
        cx.update(|cx| {
            cx.set_global(ImageCache::new(f, d, 1 << 20));
            parla::media_viewer::open(gallery(), Rc::new(h), cx);
        });
        cx.run_until_parked();
    }
    let w = cx
        .update(|cx| parla::media_viewer::open_window(cx))
        .expect("one viewer");
    assert_eq!(cx.windows().len(), 1, "the viewer is reused");
    w.read_with(cx, |v, _| {
        assert!(
            Arc::ptr_eq(v.images().fetcher(), &second),
            "second workspace's fetcher"
        );
    })
    .unwrap();
    let mut vcx = gpui::VisualTestContext::from_window(w.into(), cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let at = vcx.debug_bounds("media-viewer-download").unwrap().center();
    vcx.simulate_click(at, gpui::Modifiers::none());
    assert!(host_a.calls.borrow().is_empty());
    assert_eq!(*host_b.calls.borrow(), ["download A"]);
    cx.update(parla::media_viewer::close);
    cx.run_until_parked();
    assert!(
        w.update(cx, |_, _, _| ()).is_err(),
        "closed on switch or sign-out"
    );
}

#[gpui::test]
fn the_fitted_image_keeps_clear_of_the_step_buttons(cx: &mut TestAppContext) {
    let w = open(cx, Host::default());
    // From B both step buttons show.
    cx.simulate_keystrokes(w.into(), "right");
    let mut vcx = gpui::VisualTestContext::from_window(w.into(), cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let image = vcx.debug_bounds("media-viewer-image").expect("image");
    let stage = vcx.debug_bounds("media-viewer-stage").expect("stage");
    let prev = vcx.debug_bounds("media-viewer-prev").expect("prev");
    let next = vcx.debug_bounds("media-viewer-next").expect("next");
    assert!(image.left() >= prev.right(), "{image:?} clear of {prev:?}");
    assert!(image.right() <= next.left(), "{image:?} clear of {next:?}");
    assert!(image.top() > stage.top() && image.bottom() < stage.bottom());
}

#[gpui::test]
fn a_pdf_with_a_first_page_picture_shows_the_page(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut pdf = image("P");
    pdf.name = Arc::from("brand-guide.pdf");
    pdf.mime = Arc::from("application/pdf");
    pdf.kind = FileKind::Pdf;
    let page = ImageRef::Provider(pdf.thumbs[0].url.clone());
    let gallery = Gallery::new(
        vec![ViewerItem {
            file: pdf,
            message: msg("C1", "1000.000001", "").id,
            sender: "Bob".into(),
            created: None,
        }],
        0,
    );
    let dir = std::env::temp_dir().join(format!("parla-viewer-pdf-{}", std::process::id()));
    let w = cx.add_window(move |_, cx| {
        let host: Rc<dyn ViewerHost> = Rc::new(Host::default());
        MediaViewer::new(gallery, ViewerCache::new(Arc::new(Pending), dir), host, cx)
    });
    cx.run_until_parked();
    let mut vcx = gpui::VisualTestContext::from_window(w.into(), cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("media-viewer-pdf-page").is_none(),
        "no page until its picture arrives"
    );
    w.update(&mut vcx, |v, _, cx| {
        v.images_mut()
            .insert_thumb_ready(&page, ViewerImage::solid(84, 108, [240, 240, 240, 255]));
        cx.notify();
    })
    .unwrap();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let p = vcx
        .debug_bounds("media-viewer-pdf-page")
        .expect("page drawn");
    assert_eq!(p.size.width, themes::metrics::LAYOUT_PDF_PAGE_WIDTH);
    assert!(vcx.debug_bounds("media-viewer-card-open").is_some());
}

/// A player that only remembers where it was sent.
struct StillPlayer(Rc<std::cell::Cell<u64>>);

impl components::platform::VideoPlayer for StillPlayer {
    fn open(&mut self, _: &std::path::Path) -> Result<(), components::platform::ClipError> {
        Ok(())
    }
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, ms: u64) {
        self.0.set(ms);
    }
    fn frame(&mut self) -> Option<components::platform::Frame> {
        None
    }
    fn position_ms(&self) -> u64 {
        self.0.get()
    }
}

fn still() -> components::clip::PlayerFactory {
    let at = Rc::new(std::cell::Cell::new(0));
    Box::new(move || Box::new(StillPlayer(at.clone())))
}

fn video() -> FileRef {
    let mut f = image("V");
    f.name = Arc::from("walkthrough.mp4");
    f.mime = Arc::from("video/mp4");
    f.kind = FileKind::Video;
    f.thumbs = Arc::from([]);
    f.video = Some(domain::VideoInfo {
        mp4_low: Some(url("https://files.example/V/low.mp4")),
        duration_ms: Some(60_000),
        ..Default::default()
    });
    f
}

/// What the timeline hands over: the video clip playing at 12 s.
fn handoff(dir: &std::path::Path) -> components::clip::ClipHandoff {
    let mut inline = components::clip::ClipController::new(&video(), dir, still());
    inline.click();
    inline.downloaded();
    inline.seek_to(12_000);
    inline.handoff().expect("an open clip")
}

fn clip_gallery() -> Gallery {
    Gallery::new(
        vec![ViewerItem {
            file: video(),
            message: msg("C1", "1000.000001", "").id,
            sender: "Bob".into(),
            created: None,
        }],
        0,
    )
}

/// The viewer on a video clip handed over from the timeline, playing at 12 s.
fn open_clip(cx: &mut TestAppContext) -> WindowHandle<MediaViewer> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let dir = tempfile::tempdir().unwrap();
    let handoff = handoff(dir.path());
    let gallery = clip_gallery();
    let cache = dir.path().join("viewer");
    let w = cx.add_window(move |_, cx| {
        let host: Rc<dyn ViewerHost> = Rc::new(Host::default());
        let mut v = MediaViewer::new(
            gallery,
            ViewerCache::new(Arc::new(Pending), cache),
            host,
            cx,
        );
        v.set_clip(handoff, still(), cx);
        v
    });
    cx.run_until_parked();
    w.update(cx, |v, window, cx| v.focus(window, cx)).unwrap();
    w
}

#[gpui::test]
fn a_clip_plays_in_the_viewer_from_where_it_was(cx: &mut TestAppContext) {
    let w = open_clip(cx);
    let (state, at) = w
        .read_with(cx, |v, _| {
            let c = v.clip().expect("the clip");
            (c.state().clone(), c.position_ms())
        })
        .unwrap();
    assert_eq!(state, components::clip::ClipState::Playing);
    assert_eq!(at, 12_000, "the position carried over");
    let mut vcx = gpui::VisualTestContext::from_window(w.into(), cx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    for sel in ["clip-play-pause", "clip-seek", "clip-fullscreen"] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
    assert!(
        vcx.debug_bounds("clip-open-viewer").is_none(),
        "already in it"
    );
    assert!(
        vcx.debug_bounds("media-viewer-zoom-in").is_none(),
        "no zoom on a clip"
    );
    let player = vcx.debug_bounds("media-viewer-clip").expect("player");
    assert!(
        player.size.width > themes::metrics::LAYOUT_CLIP_WIDTH,
        "larger than in the timeline"
    );
    // Space pauses, as on the card.
    vcx.simulate_keystrokes("space");
    let state = w
        .read_with(&vcx, |v, _| v.clip().unwrap().state().clone())
        .unwrap();
    assert_eq!(state, components::clip::ClipState::Paused);
}

#[gpui::test]
fn full_screen_toggles_and_escape_leaves_it_before_closing(cx: &mut TestAppContext) {
    let w = open_clip(cx);
    let full =
        |cx: &mut TestAppContext| w.update(cx, |_, window, _| window.is_fullscreen()).unwrap();
    assert!(!full(cx));
    {
        let mut vcx = gpui::VisualTestContext::from_window(w.into(), cx);
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let at = vcx
            .debug_bounds("clip-fullscreen")
            .expect("button")
            .center();
        vcx.simulate_click(at, gpui::Modifiers::none());
    }
    assert!(full(cx), "the button enters full screen");
    cx.simulate_keystrokes(w.into(), "escape");
    cx.run_until_parked();
    assert!(!full(cx), "Esc leaves full screen and keeps the viewer");
    w.update(cx, |v, window, cx| {
        v.toggle_full_screen(window, cx);
        assert!(window.is_fullscreen());
        v.toggle_full_screen(window, cx);
        assert!(!window.is_fullscreen(), "the toggle works both ways");
    })
    .unwrap();
    cx.simulate_keystrokes(w.into(), "escape");
    cx.run_until_parked();
    assert!(w.update(cx, |_, _, _| ()).is_err(), "then Esc closes it");
}

#[gpui::test]
fn open_clip_reports_the_viewer_it_opened(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let dir = tempfile::tempdir().unwrap();
    let h = handoff(dir.path());
    let d = dir.path().to_path_buf();
    let opened = cx.update(|cx| {
        cx.set_global(::media::ImageCache::new(Arc::new(Pending), d, 1 << 20));
        parla::media_viewer::open_clip(
            clip_gallery(),
            h,
            true,
            Rc::new(Host::default()),
            still(),
            cx,
        )
    });
    assert!(opened.is_ok(), "the viewer opened");
    cx.run_until_parked();
    let w = cx
        .update(|cx| parla::media_viewer::open_window(cx))
        .expect("the viewer window");
    let at = w
        .read_with(cx, |v, _| v.clip().expect("the clip").position_ms())
        .unwrap();
    assert_eq!(at, 12_000, "playing on from where it was");
    let full = w.update(cx, |_, window, _| window.is_fullscreen()).unwrap();
    assert!(full, "full screen, as asked");
}

#[gpui::test]
fn open_clip_without_a_viewer_hands_the_clip_back(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let dir = tempfile::tempdir().unwrap();
    let h = handoff(dir.path());
    // No image cache for the workspace: the viewer cannot open.
    let opened = cx.update(|cx| {
        parla::media_viewer::open_clip(
            clip_gallery(),
            h,
            false,
            Rc::new(Host::default()),
            still(),
            cx,
        )
    });
    let back = opened.expect_err("the clip comes back");
    assert_eq!(back.position_ms, 12_000);
    assert!(back.playing);
    assert!(
        cx.update(|cx| parla::media_viewer::open_window(cx))
            .is_none()
    );
    assert!(cx.windows().is_empty(), "no window opened");
}

fn open_items(cx: &mut TestAppContext, items: Vec<ViewerItem>) -> WindowHandle<MediaViewer> {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let gallery = Gallery::new(items, 0);
    let dir = std::env::temp_dir().join(format!("parla-viewer-files-{}", std::process::id()));
    let w = cx.add_window(move |_, cx| {
        let host: Rc<dyn ViewerHost> = Rc::new(Host::default());
        MediaViewer::new(gallery, ViewerCache::new(Arc::new(Pending), dir), host, cx)
    });
    cx.run_until_parked();
    w
}

/// A file of the workspace Files page has no message: nothing to open in a
/// channel, and the header shows when it was uploaded.
#[gpui::test]
fn a_file_without_a_message_hides_open_in_channel_and_shows_its_upload_time(
    cx: &mut TestAppContext,
) {
    let item = |ts: &str, created| ViewerItem {
        file: image("A"),
        message: domain::MessageId {
            conversation: domain::ConversationId(Arc::from(if ts.is_empty() { "" } else { "C1" })),
            ts: domain::MessageTs(Arc::from(ts)),
        },
        sender: "Bob".into(),
        created,
    };
    let upload = Some(jiff::Timestamp::from_second(1_794_650_400).unwrap());
    let w = open_items(cx, vec![item("", upload)]);
    let vcx = gpui::VisualTestContext::from_window(w.into(), cx).into_mut();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("media-viewer-open-in-channel").is_none());
    let time = w
        .read_with(vcx, |v, cx| v.shown_time(cx))
        .unwrap()
        .unwrap();
    assert!(!time.is_empty(), "the upload time shows");

    let w = open_items(cx, vec![item("1000.000001", None)]);
    let vcx = gpui::VisualTestContext::from_window(w.into(), cx).into_mut();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("media-viewer-open-in-channel").is_some());
}

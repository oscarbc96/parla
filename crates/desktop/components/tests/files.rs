use crate::common;

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use components::files::{Card, card};
use components::upload::{MAX_UPLOAD_BYTES, cleanup_temp, plan, sweep_orphans, write_pasted_image};
use components::{Composer, ComposerSource, Timeline, TimelineSource};
use domain::test_support::{cid, msg, uid};
use domain::{
    Capabilities, ConversationId, FileId, FileKind, FileRef, ImageRef, MessageWindow, ProviderExt,
    RemoteUrl, Rendition, UserId, WorkspaceState,
};
use gpui::{AppContext as _, Entity, TestAppContext};
use settings::{Clock, InlineImages, WorkspaceKey};

fn url(s: &str) -> RemoteUrl {
    RemoteUrl(Arc::from(s))
}

fn file(kind: FileKind) -> FileRef {
    FileRef {
        id: FileId(Arc::from("F1")),
        name: Arc::from("cat.png"),
        title: None,
        mime: Arc::from("image/png"),
        size: 2048,
        kind,
        thumbs: Arc::from([
            Rendition {
                url: url("https://files.example/t360"),
                width: 360,
                height: 200,
            },
            Rendition {
                url: url("https://files.example/t720"),
                width: 720,
                height: 400,
            },
        ]),
        animated: [].into(),
        download: Some(url("https://files.example/dl")),
        preview: None,
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

#[test]
fn inline_images_setting_controls_preview() {
    let f = file(FileKind::Image);
    assert!(matches!(
        card(&f, InlineImages::Always, false),
        Card::Image { .. }
    ));
    assert!(matches!(
        card(&f, InlineImages::OnClick, false),
        Card::ImagePlaceholder { .. }
    ));
    assert!(matches!(
        card(&f, InlineImages::OnClick, true),
        Card::Image { .. }
    ));
    match card(&f, InlineImages::Never, true) {
        Card::Plain { name, .. } => assert_eq!(&*name, "cat.png"),
        other => panic!("{other:?}"),
    }
    match card(&f, InlineImages::Always, false) {
        Card::Image { src, .. } => {
            assert_eq!(src, ImageRef::Provider(url("https://files.example/t360")))
        }
        other => panic!("{other:?}"),
    }
}

/// `cat.gif` with the stills of [`file`].
fn gif_file() -> FileRef {
    let mut f = file(FileKind::Image);
    f.name = Arc::from("cat.gif");
    f.mime = Arc::from("image/gif");
    f
}

fn shown(f: &FileRef) -> ImageRef {
    match card(f, InlineImages::Always, false) {
        Card::Image { src, .. } => src,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_gif_card_shows_the_animated_rendition_so_it_plays() {
    let mut f = gif_file();
    f.animated = Arc::from([
        Rendition {
            url: url("https://files.example/a360.gif"),
            width: 360,
            height: 200,
        },
        Rendition {
            url: url("https://files.example/a720.gif"),
            width: 720,
            height: 400,
        },
    ]);
    assert_eq!(
        shown(&f),
        ImageRef::Provider(url("https://files.example/a360.gif")),
        "the animated rendition of the preview's size, not the still"
    );
    assert_eq!(components::files::inline_source(&f), Some(shown(&f)));
}

#[test]
fn a_still_image_card_keeps_the_still_thumbnail() {
    let f = file(FileKind::Image);
    assert_eq!(
        shown(&f),
        ImageRef::Provider(url("https://files.example/t360"))
    );
}

#[test]
fn a_gif_without_an_animated_rendition_plays_from_the_original() {
    // A small GIF gets no animated rendition: the file itself is the animation.
    let f = gif_file();
    assert_eq!(
        shown(&f),
        ImageRef::Provider(url("https://files.example/dl"))
    );

    let mut no_thumbs = gif_file();
    no_thumbs.thumbs = Arc::from([]);
    assert_eq!(
        shown(&no_thumbs),
        ImageRef::Provider(url("https://files.example/dl"))
    );

    // Too large to fetch inline, or nothing to fetch: the still.
    let mut big = gif_file();
    big.size = ::media::MAX_IMAGE_BYTES + 1;
    assert_eq!(
        shown(&big),
        ImageRef::Provider(url("https://files.example/t360"))
    );
    let mut no_download = gif_file();
    no_download.download = None;
    assert_eq!(
        shown(&no_download),
        ImageRef::Provider(url("https://files.example/t360"))
    );
}

#[test]
fn pdf_uses_provider_thumbnail() {
    let mut f = file(FileKind::Pdf);
    f.name = Arc::from("a.pdf");
    match card(&f, InlineImages::Never, false) {
        Card::Pdf { thumb, .. } => assert!(thumb.is_some()),
        other => panic!("{other:?}"),
    }
    f.thumbs = Arc::from([]);
    assert!(matches!(
        card(&f, InlineImages::Always, false),
        Card::Pdf { thumb: None, .. }
    ));
}

#[test]
fn snippet_shows_its_first_lines() {
    let mut f = file(FileKind::Snippet);
    f.name = Arc::from("a.txt");
    f.preview = Some(Arc::from("1\n2\n3\n4\n5\n6\n7\n8\n9\n10"));
    match card(&f, InlineImages::Always, false) {
        Card::Snippet(s) => {
            assert_eq!(s.shown(), ["1", "2", "3", "4", "5", "6", "7", "8"]);
            assert_eq!(s.hidden(), 2);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn tombstone_card() {
    let mut f = file(FileKind::Image);
    f.tombstone = true;
    assert!(matches!(
        card(&f, InlineImages::Always, true),
        Card::Tombstone
    ));
}

#[test]
fn oversize_upload_refused() {
    let dir = tempfile::tempdir().unwrap();
    let ok = dir.path().join("ok.txt");
    std::fs::write(&ok, b"hi").unwrap();
    let big = dir.path().join("big.bin");
    let f = std::fs::File::create(&big).unwrap();
    f.set_len(MAX_UPLOAD_BYTES + 1).unwrap();
    let missing = dir.path().join("nope");
    let p = plan(&[ok.clone(), big, missing]);
    assert_eq!(p.accepted.len(), 1);
    assert_eq!(p.accepted[0].path(), Some(ok.as_path()));
    assert_eq!(&*p.accepted[0].name, "ok.txt");
    assert_eq!(p.accepted[0].size, 2);
    assert_eq!(p.refused.len(), 2);
    let text = p.refused[0].text(&common::en());
    assert!(text.contains("big.bin") && text.contains("1 GB"), "{text}");
}

#[test]
fn paste_image_writes_temp_and_cleans_up() {
    let dir = tempfile::tempdir().unwrap();
    let uploads = dir.path().join("uploads");
    let img = gpui::Image::from_bytes(gpui::ImageFormat::Png, tiny_png());
    let p = write_pasted_image(&uploads, &img).unwrap();
    assert!(p.starts_with(&uploads) && p.extension().unwrap() == "png");
    assert!(p.exists());
    let other = dir.path().join("keep.png");
    std::fs::write(&other, b"x").unwrap();
    cleanup_temp(&[p.clone(), other.clone()], &uploads);
    assert!(!p.exists());
    assert!(
        other.exists(),
        "files outside the uploads dir are never removed"
    );
}

fn tiny_png() -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::new_rgba8(2, 2)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

type Calls = Rc<RefCell<Vec<(ConversationId, Option<String>, Vec<PathBuf>)>>>;

struct Src {
    state: WorkspaceState,
    me: UserId,
    caps: Capabilities,
    uploads: Calls,
}

impl Src {
    fn new(uploads: Calls) -> Self {
        Self {
            state: WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 100),
            me: uid("u1"),
            caps: Capabilities::default(),
            uploads,
        }
    }
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&domain::Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut gpui::App) {}
    fn edit(&mut self, _: domain::MessageId, _: String, _: &mut gpui::App) {}
    fn delete(&mut self, _: domain::MessageId, _: &mut gpui::App) {}
    fn react(&mut self, _: domain::MessageId, _: domain::EmojiRef, _: bool, _: &mut gpui::App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn stage(
        &mut self,
        c: ConversationId,
        _thread: Option<domain::MessageTs>,
        paths: Vec<PathBuf>,
        _cx: &mut gpui::App,
    ) {
        self.uploads.borrow_mut().push((c, None, paths));
    }
}

impl ComposerSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn stage(
        &mut self,
        c: ConversationId,
        _thread: Option<domain::MessageTs>,
        paths: Vec<PathBuf>,
        _cx: &mut gpui::App,
    ) {
        self.uploads.borrow_mut().push((c, None, paths));
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

#[gpui::test]
fn drop_files_are_staged_not_uploaded(cx: &mut TestAppContext) {
    init(cx);
    let calls: Calls = Rc::default();
    let src: Entity<Src> = cx.new(|_| Src::new(calls.clone()));
    let s2 = src;
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(s2, cid("C1"), Clock::H24, cx));
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.txt");
    std::fs::write(&a, b"hi").unwrap();
    let big = dir.path().join("big.bin");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(MAX_UPLOAD_BYTES + 1)
        .unwrap();
    view.update(vcx, |t, cx| t.drop_paths(vec![a.clone(), big], cx));
    let got = calls.borrow().clone();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, cid("C1"));
    assert_eq!(got[0].2, vec![a]);
    let said = vcx.read(|cx| {
        components::Toasts::stacks(cx)
            .iter()
            .flat_map(|s| s.read(cx).visible())
            .find(|t| t.key.as_ref().is_some_and(|k| k == "upload-refused"))
            .map(|t| t.title.to_string())
    });
    assert!(said.is_some_and(|t| t.contains("big.bin")));
    let _ = msg("C1", "1.0", "x");
}

#[gpui::test]
fn pasted_image_is_written_and_staged(cx: &mut TestAppContext) {
    init(cx);
    let calls: Calls = Rc::default();
    let src: Entity<Src> = cx.new(|_| Src::new(calls.clone()));
    let s2 = src;
    let dir = tempfile::tempdir().unwrap();
    let uploads = dir.path().join("uploads");
    let up = uploads.clone();
    let (comp, vcx) = cx.add_window_view(move |_w, cx| {
        let mut c = Composer::new(s2, cid("C1"), cx);
        c.set_upload_dir(up);
        c
    });
    let img = gpui::Image::from_bytes(gpui::ImageFormat::Png, tiny_png());
    comp.update(vcx, |c, cx| c.paste_image(&img, cx));
    let got = calls.borrow().clone();
    assert_eq!(got.len(), 1);
    assert!(got[0].2[0].starts_with(&uploads) && got[0].2[0].exists());
}

#[gpui::test]
fn edit_menu_paste_attaches_a_clipboard_image(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    init(cx);
    let calls: Calls = Rc::default();
    let src: Entity<Src> = cx.new(|_| Src::new(calls.clone()));
    let dir = tempfile::tempdir().unwrap();
    let uploads = dir.path().join("uploads");
    let up = uploads.clone();
    let (comp, vcx) = cx.add_window_view(move |_w, cx| {
        let mut c = Composer::new(src, cid("C1"), cx);
        c.set_upload_dir(up);
        c
    });
    let focus = comp.read_with(vcx, |c, cx| c.input().read(cx).focus_handle(cx));
    vcx.update(|w, cx| w.focus(&focus, cx));
    let img = gpui::Image::from_bytes(gpui::ImageFormat::Png, tiny_png());
    vcx.update(|_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_image(&img)));
    // The Edit menu's Paste is the text input's action, not the composer's.
    vcx.dispatch_action(components::text_input::Paste);
    assert_eq!(calls.borrow().len(), 1, "the image is staged, not dropped");
}

fn named(id: &str, name: &str, kind: FileKind) -> FileRef {
    let mut f = file(kind);
    f.id = FileId(Arc::from(id));
    f.name = Arc::from(name);
    f.thumbs = Arc::from([]);
    f
}

#[test]
fn type_badge_is_the_caps_extension_or_absent() {
    use components::files::type_badge_text;
    assert_eq!(type_badge_text("report.pdf").as_deref(), Some("PDF"));
    assert_eq!(type_badge_text("backup.zip").as_deref(), Some("ZIP"));
    assert_eq!(type_badge_text("README"), None);
    assert_eq!(type_badge_text("notes.markdown"), None);
    assert_eq!(type_badge_text("trailing."), None);
}

#[test]
fn download_button_label_is_localised() {
    for (code, want) in [("en", "Download"), ("es", "Descargar"), ("ca", "Baixa")] {
        assert_eq!(
            common::localizer(code).format("components", "file-download", None),
            want
        );
    }
}

type Downloads = Rc<RefCell<Vec<FileId>>>;

struct DlSrc {
    state: WorkspaceState,
    downloads: Downloads,
}

impl TimelineSource for DlSrc {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&domain::Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        None
    }
    fn capabilities(&self) -> &Capabilities {
        static CAPS: std::sync::OnceLock<Capabilities> = std::sync::OnceLock::new();
        CAPS.get_or_init(Capabilities::default)
    }
    fn load_older(&mut self, _: ConversationId, _: &mut gpui::App) {}
    fn edit(&mut self, _: domain::MessageId, _: String, _: &mut gpui::App) {}
    fn delete(&mut self, _: domain::MessageId, _: &mut gpui::App) {}
    fn react(&mut self, _: domain::MessageId, _: domain::EmojiRef, _: bool, _: &mut gpui::App) {}
    fn custom_emoji(&self) -> Vec<domain::CustomEmoji> {
        Vec::new()
    }
    fn download(&mut self, f: &FileRef, _: &mut gpui::App) {
        self.downloads.borrow_mut().push(f.id.clone());
    }
    /// A clip fetch that never finishes (a real one answers later, never
    /// while the timeline is updating).
    fn download_clip(
        &mut self,
        _: RemoteUrl,
        _: PathBuf,
        _: components::timeline::ClipDone,
        _: &mut gpui::App,
    ) {
    }
}

fn timeline_with(
    cx: &mut TestAppContext,
    files: Vec<FileRef>,
) -> (Downloads, gpui::VisualTestContext) {
    let (_view, downloads, vcx) = timeline_view(cx, files);
    (downloads, vcx)
}

fn timeline_view(
    cx: &mut TestAppContext,
    files: Vec<FileRef>,
) -> (Entity<Timeline<DlSrc>>, Downloads, gpui::VisualTestContext) {
    init(cx);
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    let mut m = msg("C1", "1000.000001", "files");
    m.author = Some(uid("u2"));
    m.files = Arc::from(files);
    domain::reduce(
        &mut state,
        domain::Input::HistoryLoaded {
            conversation: cid("C1"),
            page: domain::HistoryPage {
                messages: vec![m],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let downloads: Downloads = Rc::default();
    let d = downloads.clone();
    let src = cx.new(move |_| DlSrc {
        state,
        downloads: d,
    });
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| Timeline::new(src, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    (view, downloads, vcx.clone())
}

fn click(vcx: &mut gpui::VisualTestContext, sel: &'static str) {
    let at = vcx.debug_bounds(sel).expect(sel).center();
    vcx.simulate_click(at, gpui::Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn ids(d: &Downloads) -> Vec<String> {
    d.borrow().iter().map(|f| f.0.to_string()).collect()
}

#[gpui::test]
fn file_card_download_buttons_download_their_file(cx: &mut TestAppContext) {
    // Two files with the same name still get distinct buttons (selected by id).
    let (downloads, mut vcx) = timeline_with(
        cx,
        vec![
            named("Z", "backup.zip", FileKind::Other),
            named("P", "report.pdf", FileKind::Pdf),
            named("Q", "report.pdf", FileKind::Pdf),
        ],
    );
    for sel in ["file-download-Z", "file-download-P", "file-download-Q"] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} is drawn");
    }
    click(&mut vcx, "file-download-Z");
    assert_eq!(ids(&downloads), ["Z"]);
    click(&mut vcx, "file-download-P");
    assert_eq!(ids(&downloads), ["Z", "P"]);
}

#[gpui::test]
fn image_placeholder_download_does_not_reveal_the_image(cx: &mut TestAppContext) {
    let mut img = file(FileKind::Image);
    img.id = FileId(Arc::from("I"));
    let (downloads, mut vcx) = timeline_with(cx, vec![img]);
    click(&mut vcx, "file-download-I");
    assert_eq!(ids(&downloads), ["I"]);
    assert!(
        vcx.debug_bounds("file-download-I").is_some(),
        "still the placeholder card"
    );
}

#[gpui::test]
fn download_button_is_reachable_and_activated_from_the_keyboard(cx: &mut TestAppContext) {
    let (downloads, mut vcx) = timeline_with(cx, vec![named("Z", "backup.zip", FileKind::Other)]);
    // The day pill first, then the download button.
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.update(|w, cx| w.focus_next(cx));
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(ids(&downloads), ["Z"], "exactly one download");
}

fn video(uploaded: bool) -> FileRef {
    let mut f = file(FileKind::Video);
    f.name = Arc::from("usability-session-3.mp4");
    f.mime = Arc::from("video/mp4");
    f.size = 48 * 1024 * 1024;
    f.video = Some(domain::VideoInfo {
        mp4: Some(url("https://files.example/full.mp4")),
        duration_ms: Some(125_000),
        uploaded,
        height: Some(1080),
        ..Default::default()
    });
    f
}

/// An uploaded video is a compact row: its poster with the length, and
/// "48 MB · MP4 · 1080p" under the name (board VideoClip).
#[test]
fn an_uploaded_video_is_a_compact_row() {
    let l = common::en();
    let row = components::files::video_row(&video(true)).expect("a row");
    assert_eq!(row.name, "usability-session-3.mp4");
    assert_eq!(row.duration_ms, Some(125_000));
    assert_eq!(
        components::files::video_row_meta(&row, &l),
        "48.0 MB \u{b7} MP4 \u{b7} 1080p"
    );
}

/// A recorded clip keeps the player; so does a video that cannot play.
#[test]
fn a_recorded_clip_is_not_a_compact_row() {
    assert!(components::files::video_row(&video(false)).is_none());
    let mut no_source = video(true);
    no_source.video.as_mut().unwrap().mp4 = None;
    no_source.download = None;
    assert!(components::files::video_row(&no_source).is_none());
}

/// The row's Download fetches the file; Play inline swaps the row for the
/// clip player.
#[gpui::test]
fn play_inline_swaps_the_row_for_the_player(cx: &mut TestAppContext) {
    let (downloads, mut vcx) = timeline_with(cx, vec![video(true)]);
    assert!(vcx.debug_bounds("file-play-inline-F1").is_some(), "the row");
    assert!(
        vcx.debug_bounds("clip-poster-play").is_none(),
        "no player yet"
    );
    click(&mut vcx, "file-download-F1");
    assert_eq!(ids(&downloads), ["F1"]);
    click(&mut vcx, "file-play-inline-F1");
    assert!(
        vcx.debug_bounds("file-play-inline-F1").is_none(),
        "row gone"
    );
    assert_eq!(ids(&downloads), ["F1"], "playing is not a download");
}

/// A recorded clip keeps the player.
#[gpui::test]
fn a_recorded_clip_shows_the_player(cx: &mut TestAppContext) {
    let (_d, mut vcx) = timeline_with(cx, vec![video(false)]);
    assert!(vcx.debug_bounds("file-play-inline-F1").is_none());
    assert!(vcx.debug_bounds("clip-poster-play").is_some());
}

#[test]
fn startup_sweep_removes_orphaned_uploads_only() {
    let root = tempfile::tempdir().unwrap();
    let uploads = root.path().join("uploads");
    let sibling = root.path().join("media");
    std::fs::create_dir_all(&uploads).unwrap();
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(uploads.join("a.png"), b"a").unwrap();
    std::fs::write(uploads.join("b.webm"), b"b").unwrap();
    std::fs::write(sibling.join("keep.bin"), b"k").unwrap();
    // A subfolder and its contents are not ours to touch.
    std::fs::create_dir_all(uploads.join("sub")).unwrap();
    std::fs::write(uploads.join("sub").join("deep.txt"), b"d").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(sibling.join("keep.bin"), uploads.join("link")).unwrap();
    sweep_orphans(&uploads);
    assert!(!uploads.join("a.png").exists());
    assert!(!uploads.join("b.webm").exists());
    assert!(sibling.join("keep.bin").exists());
    assert!(uploads.join("sub").join("deep.txt").exists());
    // A missing folder is fine.
    sweep_orphans(&root.path().join("nope"));
}

/// Serves one PNG of the given pixel size for every image.
struct Png(u32, u32);

impl ::media::MediaFetcher for Png {
    fn fetch(
        &self,
        _: &ImageRef,
        _: u64,
    ) -> futures::future::BoxFuture<'static, Result<Vec<u8>, ::media::MediaError>> {
        let mut out = Vec::new();
        image::DynamicImage::new_rgba8(self.0, self.1)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        Box::pin(async move { Ok(out) })
    }
}

/// Draws the card of `f` with a picture of `w` x `h` pixels and returns the
/// bounds of the card and of its filled preview.
fn preview_bounds(
    cx: &mut TestAppContext,
    f: FileRef,
    w: u32,
    h: u32,
) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
    let (card, preview) = drawn_preview(cx, f, w, h, 2.0);
    (card, preview.expect("preview fills"))
}

/// The same on a display of `scale`; no preview bounds when it does not fill.
fn drawn_preview(
    cx: &mut TestAppContext,
    f: FileRef,
    w: u32,
    h: u32,
    scale: f32,
) -> (
    gpui::Bounds<gpui::Pixels>,
    Option<gpui::Bounds<gpui::Pixels>>,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    cx.update(|cx| {
        cx.set_global(::media::ImageCache::new(
            Arc::new(Png(w, h)),
            path,
            64 << 20,
        ))
    });
    let (view, _d, mut vcx) = timeline_view(cx, vec![f]);
    vcx.simulate_scale_factor_change(scale);
    view.update(&mut vcx, |t, cx| {
        t.set_inline_images(InlineImages::Always, cx)
    });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    // The first draw asks for the picture; the next one has it.
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    (
        vcx.debug_bounds("file-card-F1").expect("card"),
        vcx.debug_bounds("media-fill"),
    )
}

/// The card's width less its padding (`SPACE_5` a side) and hairline border.
fn content_width(card: gpui::Bounds<gpui::Pixels>) -> gpui::Pixels {
    card.size.width - themes::metrics::SPACE_5 * 2.0 - gpui::px(2.0)
}

#[gpui::test]
fn a_pdf_page_preview_fills_the_card_width_with_a_capped_height(cx: &mut TestAppContext) {
    let (card, preview) = preview_bounds(cx, file(FileKind::Pdf), 720, 1018);
    assert_eq!(preview.size.width, content_width(card));
    assert_eq!(preview.size.height, themes::metrics::LAYOUT_MEDIA_HEIGHT);
}

#[gpui::test]
fn a_wide_image_preview_fills_the_card_width_and_keeps_its_aspect(cx: &mut TestAppContext) {
    let (card, preview) = preview_bounds(cx, file(FileKind::Image), 720, 200);
    assert_eq!(preview.size.width, content_width(card));
    // The height follows the drawn width, not the 360 px box.
    assert_near(
        preview.size.height,
        content_width(card).as_f32() * 200.0 / 720.0,
    );
}

/// A picture much taller than the card is wide enough to fill it, however
/// far the decode shrinks it.
fn assert_fills(cx: &mut TestAppContext, w: u32, h: u32, scale: f32) {
    let (card, preview) = drawn_preview(cx, file(FileKind::Image), w, h, scale);
    let preview = preview.expect("preview fills");
    assert_eq!(preview.size.width, content_width(card));
    assert_eq!(preview.size.height, themes::metrics::LAYOUT_MEDIA_HEIGHT);
}

#[gpui::test]
fn a_phone_screenshot_preview_fills_the_card_at_scale_1(cx: &mut TestAppContext) {
    assert_fills(cx, 1080, 2340, 1.0);
}

#[gpui::test]
fn a_small_phone_thumbnail_preview_fills_the_card_at_scale_1(cx: &mut TestAppContext) {
    assert_fills(cx, 443, 960, 1.0);
}

#[gpui::test]
fn a_very_tall_picture_preview_fills_the_card_at_scale_2(cx: &mut TestAppContext) {
    assert_fills(cx, 1000, 5000, 2.0);
}

#[gpui::test]
fn a_small_picture_preview_keeps_its_size(cx: &mut TestAppContext) {
    let (_, preview) = drawn_preview(cx, file(FileKind::Image), 300, 200, 1.0);
    assert_eq!(preview, None);
}

/// A card's picture in a column `width` wide, on a display of `scale`.
struct Column(f32);

impl gpui::Render for Column {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div().flex().flex_col().w(gpui::px(self.0)).child(
            ::media::MediaImage::new(ImageRef::Web("https://files.example/p".into()), "p")
                .fill_width(themes::metrics::LAYOUT_MEDIA_HEIGHT.as_f32()),
        )
    }
}

/// Bounds of the filled preview of a `w` x `h` picture in a narrow column.
fn narrow_preview(
    cx: &mut TestAppContext,
    column: f32,
    w: u32,
    h: u32,
    scale: f32,
) -> gpui::Bounds<gpui::Pixels> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    init(cx);
    cx.update(|cx| {
        cx.set_global(::media::ImageCache::new(
            Arc::new(Png(w, h)),
            path,
            64 << 20,
        ))
    });
    let (_view, vcx) = cx.add_window_view(move |_, _| Column(column));
    vcx.simulate_scale_factor_change(scale);
    for _ in 0..2 {
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    vcx.debug_bounds("media-fill").expect("preview fills")
}

/// Layout rounds to device pixels.
fn assert_near(actual: gpui::Pixels, expected: f32) {
    assert!(
        (actual.as_f32() - expected).abs() <= 1.0,
        "{actual:?} is not {expected}"
    );
}

/// Under scale 1 the hairline border is a whole device pixel (1.25 px at
/// 0.8), so the card's content is a little under `content_width`.
fn assert_fills_content(card: gpui::Bounds<gpui::Pixels>, preview: gpui::Bounds<gpui::Pixels>) {
    let gap = (content_width(card) - preview.size.width).as_f32();
    assert!((0.0..=2.0).contains(&gap), "{gap} px short of the card");
}

#[gpui::test]
fn a_wide_picture_in_a_narrow_column_leaves_no_gap(cx: &mut TestAppContext) {
    let preview = narrow_preview(cx, 250.0, 720, 200, 2.0);
    assert_near(preview.size.width, 250.0);
    assert_near(preview.size.height, 250.0 * 200.0 / 720.0);
}

#[gpui::test]
fn a_tall_picture_in_a_very_narrow_column_leaves_no_gap(cx: &mut TestAppContext) {
    // Its decoded top is 3:4, so 150 px of width is 200 px of height.
    let preview = narrow_preview(cx, 150.0, 1000, 5000, 2.0);
    assert_near(preview.size.width, 150.0);
    assert_near(preview.size.height, 200.0);
}

#[gpui::test]
fn a_wide_picture_preview_fills_the_card_at_scale_0_8(cx: &mut TestAppContext) {
    let (card, preview) = drawn_preview(cx, file(FileKind::Image), 720, 200, 0.8);
    let preview = preview.expect("preview fills");
    assert_fills_content(card, preview);
    assert_near(
        preview.size.height,
        preview.size.width.as_f32() * 200.0 / 720.0,
    );
}

#[gpui::test]
fn a_tall_picture_preview_fills_the_card_at_scale_0_8(cx: &mut TestAppContext) {
    let (card, preview) = drawn_preview(cx, file(FileKind::Image), 1080, 2340, 0.8);
    let preview = preview.expect("preview fills");
    assert_fills_content(card, preview);
    assert_near(
        preview.size.height,
        themes::metrics::LAYOUT_MEDIA_HEIGHT.as_f32(),
    );
}

#[gpui::test]
fn a_small_picture_preview_keeps_its_size_at_scale_0_8(cx: &mut TestAppContext) {
    let (_, preview) = drawn_preview(cx, file(FileKind::Image), 200, 150, 0.8);
    assert_eq!(preview, None);
}

/// A card without a picture in a column `width` wide, laid out as the
/// timeline's card column lays it out.
struct CardColumn {
    card: Card,
    width: f32,
}

impl gpui::Render for CardColumn {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
        use themes::ActiveTheme as _;
        let card = components::files::render_card(
            &self.card,
            cx.theme(),
            &common::en(),
            "card",
            &"F1".into(),
            |_, _| {},
        );
        gpui::div()
            .flex()
            .flex_col()
            .w(gpui::px(self.width))
            .child(card.debug_selector(|| "name-card".into()))
    }
}

/// Draws `card` in a column `width` wide and returns the bounds of the card
/// and of `part`.
fn card_part(
    cx: &mut TestAppContext,
    card: Card,
    width: f32,
    part: &'static str,
) -> (gpui::Bounds<gpui::Pixels>, gpui::Bounds<gpui::Pixels>) {
    init(cx);
    let (_view, vcx) = cx.add_window_view(move |_, _| CardColumn { card, width });
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    (
        vcx.debug_bounds("name-card").expect("card"),
        vcx.debug_bounds(part).expect(part),
    )
}

const LONG_NAME: &str = "quarterly-planning-notes-with-a-very-long-file-name-final-v2.pdf";

/// A plain, a PDF and a click-to-show card: the three with a download button.
fn download_cards() -> [Card; 3] {
    let (name, size) = (LONG_NAME.to_string(), 2048);
    [
        Card::Plain {
            name: name.clone(),
            size,
        },
        Card::Pdf {
            thumb: None,
            name: name.clone(),
            size,
        },
        Card::ImagePlaceholder { name, size },
    ]
}

/// A list and a canvas card, each with the selector of its name row.
fn document_cards() -> [(Card, &'static str); 2] {
    let name = LONG_NAME.to_string();
    [
        (Card::List { name: name.clone() }, "file-list"),
        (Card::Canvas { name }, "file-canvas"),
    ]
}

/// The row ends at the card's right padding (give or take the two hairlines),
/// so it is inside the card and its long name shortens at the card's width.
fn assert_ends_in_card(card: gpui::Bounds<gpui::Pixels>, part: gpui::Bounds<gpui::Pixels>) {
    let room = (card.right() - part.right()).as_f32();
    let pad = themes::metrics::SPACE_5.as_f32();
    assert!(
        (pad - 1.0..=pad + 1.0).contains(&room),
        "{part:?} in {card:?}: {room} px from the card's right edge"
    );
}

fn assert_cards_fit(cx: &mut TestAppContext, width: f32) {
    for c in download_cards() {
        let (card, button) = card_part(cx, c, width, "file-download-F1");
        assert_eq!(card.size.width, gpui::px(width));
        assert_ends_in_card(card, button);
    }
    for (c, row) in document_cards() {
        let (card, row) = card_part(cx, c, width, row);
        assert_ends_in_card(card, row);
    }
}

#[gpui::test]
fn file_name_rows_stay_inside_a_250_px_card(cx: &mut TestAppContext) {
    assert_cards_fit(cx, 250.0);
}

#[gpui::test]
fn file_name_rows_stay_inside_a_150_px_card(cx: &mut TestAppContext) {
    assert_cards_fit(cx, 150.0);
}

/// In a wide column the row keeps the media width.
#[gpui::test]
fn file_name_rows_keep_the_media_width_in_a_wide_column(cx: &mut TestAppContext) {
    // The card's border and padding, then the row.
    let right =
        1.0 + themes::metrics::SPACE_5.as_f32() + themes::metrics::LAYOUT_MEDIA_WIDTH.as_f32();
    for c in download_cards() {
        let (card, button) = card_part(cx, c, 600.0, "file-download-F1");
        assert_eq!(button.right() - card.left(), gpui::px(right));
    }
    for (c, row) in document_cards() {
        let (_, row) = card_part(cx, c, 600.0, row);
        assert_eq!(row.size.width, themes::metrics::LAYOUT_MEDIA_WIDTH);
    }
}

#[gpui::test]
fn enter_on_play_inline_plays_and_opens_no_menu(cx: &mut TestAppContext) {
    use gpui::Focusable as _;
    let (view, downloads, mut vcx) = timeline_view(cx, vec![video(true)]);
    common::bind_shipped_enter(&mut vcx);
    let id = msg("C1", "1000.000001", "").id;
    vcx.update(|w, cx| w.focus(&view.read(cx).focus_handle(cx), cx));
    view.update(&mut vcx, |t, cx| t.select(Some(id), cx));
    vcx.run_until_parked();
    common::focus_named(&mut vcx, |name| name == "Play inline");
    common::press_enter(&mut vcx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("file-play-inline-F1").is_none(),
        "row gone"
    );
    assert!(ids(&downloads).is_empty(), "playing is not a download");
    assert_eq!(
        view.read_with(&vcx, |v, _| v.menu_open_for().cloned()),
        None
    );
}

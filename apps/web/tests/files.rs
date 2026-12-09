//! Files in the browser app: image thumbnails, the viewer over the window and
//! downloads handed to the browser, all through the provider's `fetch`.

use std::rc::Rc;
use std::sync::Arc;

use base64::Engine as _;
use components::FileNotice;
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{
    Capabilities, ChatProvider, FileId, FileKind, FileRef, ProviderError, ProviderEvent, RemoteUrl,
    Rendition,
};
use gpui::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext};
use i18n::LocalizedText;
use parla_web::download::{DOWNLOAD_MIME, MemoryDownloader, safe_attach_name, safe_file_name};
use parla_web::{FileViewer, Route, Shell, WebSession};

/// A 1x1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

fn png() -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(PNG)
        .unwrap()
}

fn url(s: &str) -> RemoteUrl {
    RemoteUrl(Arc::from(format!("https://files.example.com/{s}")))
}

fn image(id: &str) -> FileRef {
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from(format!("{id}.png")),
        title: None,
        mime: Arc::from("image/png"),
        size: png().len() as u64,
        kind: FileKind::Image,
        thumbs: Arc::from([Rendition {
            url: url(&format!("{id}-thumb")),
            width: 360,
            height: 240,
        }]),
        animated: Arc::from([]),
        download: Some(url(&format!("{id}-full"))),
        preview: None,
        lines: None,
        video: None,
        tombstone: false,
        ext: domain::ProviderExt::none(),
    }
}

fn document(id: &str, size: u64) -> FileRef {
    FileRef {
        id: FileId(Arc::from(id)),
        name: Arc::from("notes.txt"),
        title: None,
        mime: Arc::from("application/octet-stream"),
        size,
        kind: FileKind::Other,
        thumbs: Arc::from([]),
        animated: Arc::from([]),
        download: Some(url(id)),
        preview: None,
        lines: None,
        video: None,
        tombstone: false,
        ext: domain::ProviderExt::none(),
    }
}

struct World {
    shell: Entity<Shell>,
    session: Entity<WebSession>,
    fake: Arc<FakeProvider>,
    saved: Rc<MemoryDownloader>,
}

fn world(
    cx: &mut TestAppContext,
    files: bool,
    attached: Vec<FileRef>,
) -> (World, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let caps = Capabilities {
        files,
        ..Capabilities::default()
    };
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(caps);
    p.add_member(member("u1", "Ana"));
    p.add_member(member("u2", "Ben"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    let mut m = msg("c1", "1.000001", "look");
    m.files = Arc::from(attached.clone());
    p.add_messages(&cid("c1"), vec![m]);
    for f in &attached {
        if let Some(d) = &f.download {
            p.add_file(d.clone(), png());
        }
        for t in f.thumbs.iter() {
            p.add_file(t.url.clone(), png());
        }
    }
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let saved = Rc::new(MemoryDownloader::default());
    let downloader = saved.clone();
    let session = cx.new(|cx| {
        let mut s = WebSession::start(provider, cx);
        s.set_downloader(downloader);
        s
    });
    cx.run_until_parked();
    fake.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    let s2 = session.clone();
    let (shell, cx) = cx.add_window_view(|window, cx| Shell::new(s2, "w1".into(), window, cx));
    shell.update(cx, |s, cx| {
        s.set_route(
            &Route::Conversation {
                ws: "w1".into(),
                conv: "c1".into(),
            },
            cx,
        )
    });
    cx.run_until_parked();
    // A second pass: the images the first draw asked for have landed.
    cx.run_until_parked();
    (
        World {
            shell,
            session,
            fake,
            saved,
        },
        cx,
    )
}

/// A grey PNG of the given size (flat, so it encodes fast).
fn big_png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let img = image::GrayImage::new(w, h);
    image::DynamicImage::ImageLuma8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn notice(w: &World, cx: &VisualTestContext) -> Option<FileNotice> {
    w.session
        .read_with(cx, |s, _| components::TimelineSource::file_notice(s))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
}

fn click_id(cx: &mut VisualTestContext, selector: String) {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    let b = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
}

fn fetches(w: &World) -> Vec<RemoteUrl> {
    w.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::Fetch(u) => Some(u),
            _ => None,
        })
        .collect()
}

fn viewer(w: &World, cx: &VisualTestContext) -> Option<Entity<FileViewer>> {
    w.shell.read_with(cx, |s, _| s.viewer().cloned())
}

fn open_first_image(w: &World, cx: &mut VisualTestContext) -> Entity<FileViewer> {
    click_id(cx, "file-card-a".to_string());
    viewer(w, cx).expect("the viewer opened")
}

#[gpui::test]
fn an_image_shows_its_thumbnail(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    assert!(fetches(&w).contains(&url("a-thumb")));
    let held = cx.update(|_, cx| {
        components::media::image_cache(None, cx)
            .map(|c| c.used_bytes())
            .unwrap_or(0)
    });
    assert!(held > 0, "the decoded thumbnail is held by the cache");
}

#[gpui::test]
fn clicking_an_image_opens_the_viewer_and_it_steps_through_the_images(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a"), image("b")]);
    let v = open_first_image(&w, cx);
    assert!(cx.debug_bounds("file-viewer").is_some());
    v.read_with(cx, |v, _| {
        assert_eq!((v.index(), v.len()), (0, 2));
        assert_eq!(v.current_name().as_deref(), Some("a.png"));
    });
    // The original is fetched for the viewer, through the provider.
    assert!(fetches(&w).contains(&url("a-full")));
    click(cx, "file-viewer-next");
    v.read_with(cx, |v, _| assert_eq!(v.index(), 1));
    cx.simulate_keystrokes("left");
    v.read_with(cx, |v, _| assert_eq!(v.index(), 0));
    cx.simulate_keystrokes("right");
    v.read_with(cx, |v, _| assert_eq!(v.index(), 1));
    click(cx, "file-viewer-prev");
    v.read_with(cx, |v, _| assert_eq!(v.index(), 0));
    // The page keeps the browser's own arrow keys at the ends.
    cx.simulate_keystrokes("left");
    v.read_with(cx, |v, _| assert_eq!(v.index(), 0));
}

#[gpui::test]
fn escape_closes_the_viewer_and_the_keyboard_returns_to_where_it_was(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    open_first_image(&w, cx);
    let target = w
        .shell
        .read_with(cx, |s, _| s.restore_target())
        .expect("the opener is remembered");
    cx.simulate_keystrokes("escape");
    assert!(viewer(&w, cx).is_none());
    assert!(cx.debug_bounds("file-viewer").is_none());
    assert!(cx.update(|window, _| target.is_focused(window)));
}

#[gpui::test]
fn the_close_button_closes_the_viewer(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    open_first_image(&w, cx);
    let target = w.shell.read_with(cx, |s, _| s.restore_target()).unwrap();
    click(cx, "file-viewer-close");
    assert!(viewer(&w, cx).is_none());
    assert!(cx.update(|window, _| target.is_focused(window)));
}

#[gpui::test]
fn settings_and_the_viewer_do_not_open_together(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    open_first_image(&w, cx);
    w.shell
        .update_in(cx, |s, window, cx| s.open_settings(window, cx));
    cx.run_until_parked();
    assert!(viewer(&w, cx).is_none());
    assert!(w.shell.read_with(cx, |s, _| s.settings_panel().is_some()));
}

#[gpui::test]
fn the_viewer_downloads_the_current_image(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a"), image("b")]);
    open_first_image(&w, cx);
    click(cx, "file-viewer-next");
    click(cx, "file-viewer-download");
    let saved = w.saved.taken();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "b.png");
    assert_eq!(DOWNLOAD_MIME, "application/octet-stream");
    assert_eq!(saved[0].bytes, png());
}

#[gpui::test]
fn a_file_row_downloads_the_bytes_under_the_files_name(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![document("d", 1234)]);
    click_id(cx, "file-download-d".to_string());
    let saved = w.saved.taken();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "notes.txt");
    assert_eq!(saved[0].bytes, png());
    assert!(fetches(&w).contains(&url("d")));
    assert!(
        w.session
            .read_with(cx, |s, _| components::TimelineSource::file_notice(s))
            .is_none()
    );
}

#[gpui::test]
fn two_requests_for_one_file_fetch_it_once(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![document("d", 10)]);
    let f = document("d", 10);
    w.session.update(cx, |s, cx| {
        s.save_file(&f, cx);
        s.save_file(&f, cx);
    });
    cx.run_until_parked();
    assert_eq!(fetches(&w).iter().filter(|u| **u == url("d")).count(), 1);
    assert_eq!(w.saved.taken().len(), 1);
}

#[gpui::test]
fn a_file_over_the_cap_is_refused_without_a_fetch(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![document("big", 10_000)]);
    w.session.update(cx, |s, _| s.set_file_limit(1_000));
    click_id(cx, "file-download-big".to_string());
    assert!(!fetches(&w).contains(&url("big")));
    assert!(w.saved.taken().is_empty());
    assert_eq!(
        notice(&w, cx),
        Some(FileNotice::Error(LocalizedText::new(
            "web",
            "file-too-large"
        )))
    );
}

#[gpui::test]
fn a_body_over_the_cap_is_refused_when_the_size_was_not_declared(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![document("big", 0)]);
    w.session.update(cx, |s, _| s.set_file_limit(10));
    click_id(cx, "file-download-big".to_string());
    // The size was not declared, so the body is requested; the provider's own
    // cap refuses it (the fake records only fetches it answers) and nothing is
    // handed on.
    assert!(!fetches(&w).contains(&url("big")));
    assert!(w.saved.taken().is_empty());
    assert_eq!(
        notice(&w, cx),
        Some(FileNotice::Error(LocalizedText::new(
            "web",
            "file-too-large"
        )))
    );
}

#[gpui::test]
fn a_file_without_a_download_url_says_so_and_fetches_nothing(cx: &mut TestAppContext) {
    let mut f = document("d", 10);
    f.download = None;
    let (w, cx) = world(cx, true, vec![f.clone()]);
    w.session.update(cx, |s, cx| s.save_file(&f, cx));
    cx.run_until_parked();
    assert!(!fetches(&w).contains(&url("d")));
    assert!(w.saved.taken().is_empty());
    assert_eq!(
        notice(&w, cx),
        Some(FileNotice::Error(LocalizedText::new(
            "web",
            "file-no-download"
        )))
    );
}

#[gpui::test]
fn a_failed_download_shows_the_notice_and_saves_nothing(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![document("d", 10)]);
    w.fake
        .fail_next(Op::Fetch, ProviderError::Network("down".into()));
    click_id(cx, "file-download-d".to_string());
    assert!(w.saved.taken().is_empty());
    assert_eq!(
        notice(&w, cx),
        Some(FileNotice::Error(LocalizedText::new("web", "file-failed")))
    );
    // The notice can be dismissed, and the next try goes through.
    w.session.update(cx, |s, cx| {
        components::TimelineSource::dismiss_file_notice(s, cx)
    });
    assert!(
        w.session
            .read_with(cx, |s, _| components::TimelineSource::file_notice(s))
            .is_none()
    );
    click_id(cx, "file-download-d".to_string());
    assert_eq!(w.saved.taken().len(), 1);
}

#[gpui::test]
fn without_the_files_capability_nothing_is_offered(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, false, vec![image("a"), document("d", 10)]);
    // No thumbnail is fetched and no cache is installed.
    assert!(fetches(&w).is_empty());
    assert!(!cx.update(|_, cx| components::media::has_image_cache(cx)));
    // Clicking a card does nothing: no viewer, no fetch, no download.
    click_id(cx, "file-card-a".to_string());
    // The cards are not interactive: no viewer, no download, even when asked.
    let f = document("d", 10);
    w.session.update(cx, |s, cx| s.save_file(&f, cx));
    cx.run_until_parked();
    assert!(viewer(&w, cx).is_none());
    assert!(fetches(&w).is_empty());
    assert!(w.saved.taken().is_empty());
    assert!(notice(&w, cx).is_none());
}

#[gpui::test]
fn escape_without_a_viewer_is_not_the_viewers(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    let composer = w.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    let handle = composer.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&handle, cx));
    cx.simulate_keystrokes("escape");
    // Nothing was open: the composer keeps the keyboard.
    assert!(cx.update(|window, _| handle.is_focused(window)));
}

// ---- file names and the saved type ----

#[test]
fn a_file_name_loses_separators_controls_bidi_marks_and_leading_dots() {
    assert_eq!(safe_file_name("a/b\\c.txt", "f"), "abc.txt");
    assert_eq!(safe_file_name("a\u{0}b\u{7}.txt", "f"), "ab.txt");
    assert_eq!(safe_file_name("x\u{202e}gnp.exe", "f"), "xgnp.exe");
    assert_eq!(safe_file_name("\u{2066}a\u{2069}.txt", "f"), "a.txt");
    assert_eq!(safe_file_name("  ..hidden.txt", "f"), "hidden.txt");
    assert_eq!(safe_file_name("../../etc/passwd", "f"), "etcpasswd");
}

#[test]
fn a_file_name_loses_line_separators_and_invisible_characters() {
    assert_eq!(safe_file_name("a\u{2028}b\u{2029}c.txt", "f"), "abc.txt");
    assert_eq!(
        safe_file_name("a\u{200b}b\u{200c}c\u{200d}.txt", "f"),
        "abc.txt"
    );
    assert_eq!(safe_file_name("\u{feff}a.txt", "f"), "a.txt");
    assert_eq!(safe_file_name("\u{200b}\u{feff}", "f"), "f");
}

#[test]
fn a_cut_file_name_does_not_end_in_dots_or_spaces() {
    // The cut lands on a run of dots and spaces: they go too.
    let name = format!("{}. . . .{}", "a".repeat(121), "z".repeat(40));
    let got = safe_file_name(&name, "f");
    assert!(!got.ends_with('.') && !got.ends_with(' '), "{got:?}");
    assert!(got.chars().count() <= 128);
}

#[test]
fn a_long_file_name_is_capped_and_keeps_its_extension() {
    let long = format!("{}.pdf", "a".repeat(400));
    let got = safe_file_name(&long, "f");
    assert!(got.chars().count() <= 128, "{}", got.len());
    assert!(got.ends_with(".pdf"));
    // No extension: the stem is cut.
    assert!(safe_file_name(&"b".repeat(400), "f").chars().count() <= 128);
}

#[test]
fn an_empty_file_name_becomes_the_given_fallback() {
    assert_eq!(safe_file_name("", "archivo"), "archivo");
    assert_eq!(safe_file_name("../", "archivo"), "archivo");
    assert_eq!(safe_file_name(" . ", "archivo"), "archivo");
    assert_eq!(safe_file_name("\u{202e}\u{0}", "fitxer"), "fitxer");
}

#[gpui::test]
fn a_hostile_file_name_is_cleaned_before_the_browser_sees_it(cx: &mut TestAppContext) {
    let mut f = document("d", 10);
    f.name = Arc::from("../../.\u{202e}evil/\u{0}.txt");
    let (w, cx) = world(cx, true, vec![f.clone()]);
    w.session.update(cx, |s, cx| s.save_file(&f, cx));
    cx.run_until_parked();
    let saved = w.saved.taken();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "evil.txt");
}

#[gpui::test]
fn a_file_with_no_name_is_saved_under_the_localised_fallback(cx: &mut TestAppContext) {
    let mut f = document("d", 10);
    f.name = Arc::from("");
    let (w, cx) = world(cx, true, vec![f.clone()]);
    w.session.update(cx, |s, cx| s.save_file(&f, cx));
    cx.run_until_parked();
    let want = cx.update(|_, cx| {
        i18n::gpui::localizer(cx)
            .text(&LocalizedText::new("web", "file-fallback-name"))
            .into_owned()
    });
    assert!(!want.is_empty());
    assert_eq!(w.saved.taken()[0].name, want);
}

#[gpui::test]
fn a_download_is_always_handed_over_as_an_opaque_type(cx: &mut TestAppContext) {
    // A file that claims to be a page is still saved as plain bytes (the blob
    // type is the constant, see `BrowserDownloader`).
    let mut f = document("d", 10);
    f.mime = Arc::from("text/html");
    let (w, cx) = world(cx, true, vec![f.clone()]);
    w.session.update(cx, |s, cx| s.save_file(&f, cx));
    cx.run_until_parked();
    assert_eq!(w.saved.taken().len(), 1);
    assert_eq!(DOWNLOAD_MIME, "application/octet-stream");
}

// ---- one download at a time ----

#[gpui::test]
fn a_second_download_waits_and_says_so(cx: &mut TestAppContext) {
    let docs = vec![document("d1", 10), document("d2", 10)];
    let (w, cx) = world(cx, true, docs.clone());
    w.session.update(cx, |s, cx| {
        for d in &docs {
            s.save_file(d, cx);
        }
    });
    cx.run_until_parked();
    assert_eq!(w.saved.taken().len(), 1);
    assert!(!fetches(&w).contains(&url("d2")));
    assert_eq!(
        notice(&w, cx),
        Some(FileNotice::Error(LocalizedText::new("web", "file-busy")))
    );
    // Once the first is done the same file goes through.
    w.session.update(cx, |s, cx| s.save_file(&docs[1], cx));
    cx.run_until_parked();
    assert_eq!(w.saved.taken().len(), 1);
}

// ---- the viewer ----

#[gpui::test]
fn the_viewer_takes_the_keyboard_and_tab_stays_inside_it(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a"), image("b")]);
    let v = open_first_image(&w, cx);
    let at =
        |cx: &mut VisualTestContext| cx.update(|window, cx| v.read(cx).focused_control(window));
    let mut seen = Vec::new();
    for _ in 0..4 {
        cx.simulate_keystrokes("tab");
        seen.push(at(cx));
    }
    assert_eq!(
        seen,
        [
            Some("download"),
            Some("close"),
            Some("next"),
            Some("download")
        ]
    );
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(at(cx), Some("next"));
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(at(cx), Some("close"));
}

#[gpui::test]
fn stepping_keeps_the_focus_on_the_button_unless_it_goes_away(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a"), image("b"), image("c")]);
    let v = open_first_image(&w, cx);
    let at =
        |cx: &mut VisualTestContext| cx.update(|window, cx| v.read(cx).focused_control(window));
    for _ in 0..6 {
        if at(cx) == Some("next") {
            break;
        }
        cx.simulate_keystrokes("tab");
    }
    assert_eq!(at(cx), Some("next"));
    cx.simulate_keystrokes("enter");
    v.read_with(cx, |v, _| assert_eq!(v.index(), 1));
    assert_eq!(at(cx), Some("next"), "the pressed button keeps the focus");
    cx.simulate_keystrokes("enter");
    v.read_with(cx, |v, _| assert_eq!(v.index(), 2));
    // The last image has no next button: the keys stay in the viewer.
    assert_eq!(at(cx), None);
    assert!(cx.update(|window, cx| v.read(cx).is_focused_inside(window, cx)));
}

#[gpui::test]
fn the_viewer_is_named_after_its_file(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    let v = open_first_image(&w, cx);
    let label = v.read_with(cx, |v, cx| v.dialog_label(cx));
    assert!(label.contains("a.png"), "{label}");
}

#[gpui::test]
fn a_nameless_file_still_names_the_viewer(cx: &mut TestAppContext) {
    let mut f = image("n");
    f.name = Arc::from("");
    let (w, cx) = world(cx, true, vec![f]);
    click_id(cx, "file-card-n".to_string());
    let v = viewer(&w, cx).expect("the viewer opened");
    let label = v.read_with(cx, |v, cx| v.dialog_label(cx));
    assert!(!label.trim().is_empty());
    let fallback = cx.update(|_, cx| {
        i18n::gpui::localizer(cx)
            .text(&LocalizedText::new("web", "file-fallback-name"))
            .into_owned()
    });
    assert!(label.contains(&fallback), "{label}");
}

#[gpui::test]
fn switching_conversation_closes_the_viewer_and_focuses_the_composer(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    let settings = w.shell.read_with(cx, |s, _| s.settings_button().clone());
    cx.update(|window, cx| window.focus(&settings, cx));
    open_first_image(&w, cx);
    w.session
        .update(cx, |s, cx| s.open(domain::test_support::cid("c2"), cx));
    cx.run_until_parked();
    assert!(viewer(&w, cx).is_none());
    assert!(cx.debug_bounds("file-viewer").is_none());
    // Not the old composer, not a handle that went away: the new one.
    let composer = w.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    let handle = composer.read_with(cx, gpui::Focusable::focus_handle);
    assert!(cx.update(|window, _| handle.is_focused(window)));
}

#[gpui::test]
fn an_image_that_will_not_load_shows_a_failed_state_with_a_download(cx: &mut TestAppContext) {
    // The thumbnail is cached, the original does not come.
    let (w, cx) = world(cx, true, vec![image("a")]);
    w.fake
        .fail_next(Op::Fetch, ProviderError::Network("down".into()));
    open_first_image(&w, cx);
    cx.run_until_parked();
    let status = cx
        .debug_bounds("file-viewer-status")
        .expect("a status is drawn");
    assert!(
        status.size.width <= themes::metrics::LAYOUT_MEDIA_WIDTH,
        "the text wraps at the media width: {:?}",
        status.size
    );
    assert!(cx.debug_bounds("file-viewer-status-download").is_some());
    let v = viewer(&w, cx).unwrap();
    assert_eq!(v.read_with(cx, |v, _| v.status_id()), Some("viewer-failed"));
}

#[gpui::test]
fn an_image_over_the_web_decode_bounds_shows_the_failed_state(cx: &mut TestAppContext) {
    // 4100 x 4100 = 16.8 million pixels, over the browser's 16 million.
    let big = big_png(4100, 4100);
    let f = image("a");
    let (w, cx) = world(cx, true, vec![f.clone()]);
    w.fake.add_file(f.download.clone().unwrap(), big);
    open_first_image(&w, cx);
    cx.run_until_parked();
    let v = viewer(&w, cx).unwrap();
    assert_eq!(v.read_with(cx, |v, _| v.status_id()), Some("viewer-failed"));
}

#[gpui::test]
fn an_image_within_the_bounds_shows_no_status(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    let v = open_first_image(&w, cx);
    cx.run_until_parked();
    assert_eq!(v.read_with(cx, |v, _| v.status_id()), None);
    assert!(cx.debug_bounds("file-viewer-status").is_none());
}

#[gpui::test]
fn a_download_that_fails_in_the_viewer_says_so_inside_the_viewer(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    w.session.update(cx, |s, _| s.set_file_limit(1));
    open_first_image(&w, cx);
    click(cx, "file-viewer-download");
    assert_eq!(
        w.session.read_with(cx, |s, _| s.viewer_notice()),
        Some(FileNotice::Error(LocalizedText::new(
            "web",
            "file-too-large"
        )))
    );
    assert!(cx.debug_bounds("file-viewer-notice").is_some());
    // Not under the timeline, which the viewer covers.
    assert!(notice(&w, cx).is_none());
    // It can be dismissed.
    click(cx, "file-viewer-notice-dismiss");
    assert!(w.session.read_with(cx, |s, _| s.viewer_notice()).is_none());
    assert!(cx.debug_bounds("file-viewer-notice").is_none());
}

// ---- sign-out, and files in the composer ----

#[gpui::test]
fn the_image_cache_goes_with_the_session(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let caps = Capabilities {
        files: true,
        ..Capabilities::default()
    };
    let p = Arc::new(FakeProvider::new("w1", uid("u1")).with_capabilities(caps));
    let provider: Arc<dyn ChatProvider> = p.clone();
    let session = cx.new(|cx| WebSession::start(provider, cx));
    cx.run_until_parked();
    p.push_event(ProviderEvent::Connected { reconnect: false });
    cx.run_until_parked();
    assert!(cx.update(|cx| components::media::has_image_cache(cx)));
    // Signing out drops the session, and the images of the account with it.
    let weak = session.downgrade();
    drop(session);
    cx.run_until_parked();
    assert!(weak.upgrade().is_none(), "session still alive");
    // The release listeners run when the app flushes its effects.
    cx.update(|_| {});
    assert!(!cx.update(|cx| components::media::has_image_cache(cx)));
}

#[gpui::test]
fn the_web_composer_ignores_file_paths_it_has_no_filesystem_for(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    // The attach button picks files as bytes (see attach.rs); a path means
    // nothing in the browser app.
    assert!(cx.debug_bounds("composer-attach").is_some());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.txt");
    std::fs::write(&path, b"hello").unwrap();
    let composer = w.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    composer.update(cx, |c, cx| c.attach_paths(vec![path.clone()], cx));
    cx.run_until_parked();
    assert!(
        composer
            .read_with(cx, |c, cx| c.staged_files(cx))
            .is_empty()
    );
    assert!(
        !w.fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Upload { .. })),
        "nothing was sent"
    );
}

#[gpui::test]
fn attaching_a_file_leaves_a_download_failure_notice_alone(cx: &mut TestAppContext) {
    let f = image("a");
    let (w, cx) = world(cx, true, vec![f.clone()]);
    w.session.update(cx, |s, _| s.set_file_limit(1));
    w.session.update(cx, |s, cx| s.save_file(&f, cx));
    cx.run_until_parked();
    let shown = notice(&w, cx);
    assert!(shown.is_some(), "the download failed and said so");
    // A file that stages fine does not clear it.
    w.session.update(cx, |s, cx| {
        s.stage_files(
            domain::test_support::cid("c1"),
            None,
            vec![parla_web::attach::PickedFile::from_bytes(
                "a.txt",
                "",
                vec![1],
            )],
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(notice(&w, cx), shown);
}

#[gpui::test]
fn an_attach_refusal_while_the_viewer_is_open_shows_inside_it(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    w.session.update(cx, |s, _| s.set_file_limit(10));
    open_first_image(&w, cx);
    let big = parla_web::attach::PickedFile::new("big.bin", "", 11, || {
        Box::pin(async { Ok(vec![0u8; 11]) })
    });
    w.session.update(cx, |s, cx| {
        s.stage_files(domain::test_support::cid("c1"), None, vec![big], cx)
    });
    cx.run_until_parked();
    assert!(
        w.session.read_with(cx, |s, _| s.viewer_notice()).is_some(),
        "the viewer covers the timeline: the notice shows in the viewer"
    );
    assert!(notice(&w, cx).is_none());
}

#[test]
fn an_attach_name_is_the_last_part_of_a_path() {
    assert_eq!(safe_attach_name("C:\\Users\\x\\.env", "f"), ".env");
    assert_eq!(safe_attach_name("a/b/c.txt", "f"), "c.txt");
    assert_eq!(safe_attach_name("../../etc/passwd", "f"), "passwd");
    assert_eq!(
        safe_attach_name("dir\\", "f"),
        "f",
        "nothing after the last separator"
    );
}

#[test]
fn an_attach_name_loses_colons_and_trailing_dots_and_spaces() {
    assert_eq!(safe_attach_name("a:b.txt", "f"), "ab.txt");
    assert_eq!(safe_attach_name("report.pdf. . ", "f"), "report.pdf");
    assert_eq!(safe_attach_name("name ", "f"), "name");
    assert_eq!(safe_attach_name(" lead.txt", "f"), "lead.txt");
}

#[test]
fn an_attach_name_loses_invisible_reordering_characters() {
    assert_eq!(
        safe_attach_name("a\u{ad}b\u{2060}c\u{2064}d\u{206a}e\u{206f}.txt", "f"),
        "abcde.txt"
    );
    assert_eq!(safe_attach_name("x\u{202e}txt.exe", "f"), "xtxt.exe");
    assert_eq!(safe_file_name("a\u{ad}b\u{2062}.txt", "f"), "ab.txt");
}

#[test]
fn an_attach_name_with_nothing_left_uses_the_fallback() {
    for n in ["", ".", "..", "...", " . ", "\u{200b}", "a/..", ":", "\\"] {
        assert_eq!(safe_attach_name(n, "fallback"), "fallback", "{n:?}");
    }
}

#[gpui::test]
fn an_attach_notice_raised_in_the_viewer_survives_it_closing(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true, vec![image("a")]);
    w.session.update(cx, |s, _| s.set_file_limit(10));
    open_first_image(&w, cx);
    let big = parla_web::attach::PickedFile::new("big.bin", "", 11, || {
        Box::pin(async { Ok(vec![0u8; 11]) })
    });
    w.shell.update(cx, |s, cx| s.attach_files(vec![big], cx));
    cx.run_until_parked();
    assert!(
        w.session.read_with(cx, |s, _| s.viewer_notice()).is_some(),
        "the viewer is open and a drop reaches the draft behind it"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(viewer(&w, cx).is_none());
    assert!(
        notice(&w, cx).is_some(),
        "the refusal is still there to read"
    );
}

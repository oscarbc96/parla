//! The code viewer window: numbered lines, the whole file fetched when the
//! preview is only part of it, only the lines on screen drawn, Copy, Wrap,
//! find with next and previous, and Esc closing it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ::media::{MediaError, MediaFetcher};
use components::code_viewer::MAX_CODE_BYTES;
use components::media_viewer::{Gallery, ViewerItem};
use domain::test_support::msg;
use domain::{FileId, FileKind, FileRef, ImageRef, MessageId, ProviderExt, RemoteUrl};
use futures::future::{BoxFuture, ready};
use gpui::{App, Modifiers, TestAppContext, VisualTestContext, WindowHandle};
use parla::code_viewer::{CodeHost, CodeViewer, View};
use parla::html_preview::{Failed, Previews, RemoteContent};
use themes::metrics as m;

fn code_file(preview: Option<&str>, size: u64) -> FileRef {
    code_file_named("theme_loader.rs", preview, size)
}

fn code_file_named(name: &str, preview: Option<&str>, size: u64) -> FileRef {
    FileRef {
        id: FileId(Arc::from("F1")),
        name: Arc::from(name),
        title: None,
        mime: Arc::from("text/plain"),
        size,
        kind: FileKind::Snippet,
        thumbs: Arc::from([]),
        animated: [].into(),
        download: Some(RemoteUrl(Arc::from("https://files.example/F1/dl"))),
        preview: preview.map(Arc::from),
        video: None,
        tombstone: false,
        lines: None,
        ext: ProviderExt::none(),
    }
}

fn gallery(f: FileRef) -> Gallery {
    Gallery::new(
        vec![ViewerItem {
            file: f,
            message: msg("C1", "1000.000001", "").id,
            sender: "Bob".into(),
            created: None,
        }],
        0,
    )
}

/// Answers every fetch with `body`, counting the calls.
struct Body {
    body: Result<Vec<u8>, MediaError>,
    calls: Arc<std::sync::atomic::AtomicUsize>,
}

impl MediaFetcher for Body {
    fn fetch(&self, src: &ImageRef, max: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        assert!(matches!(src, ImageRef::Provider(u) if u.0.ends_with("/dl")));
        assert_eq!(max, MAX_CODE_BYTES);
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(ready(self.body.clone()))
    }
}

#[derive(Clone, Default)]
struct Host {
    calls: Rc<RefCell<Vec<String>>>,
}

impl CodeHost for Host {
    fn download(&self, f: &FileRef, _: &mut App) {
        self.calls.borrow_mut().push(format!("download {}", f.id.0));
    }
    fn open_in_channel(&self, m: &MessageId, _: &mut App) {
        self.calls.borrow_mut().push(format!("jump {}", m.ts.0));
    }
}

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn open_with(
    cx: &mut TestAppContext,
    f: FileRef,
    body: Result<Vec<u8>, MediaError>,
    host: Host,
) -> (
    WindowHandle<CodeViewer>,
    Arc<std::sync::atomic::AtomicUsize>,
) {
    init(cx);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fetcher: Arc<dyn MediaFetcher> = Arc::new(Body {
        body,
        calls: calls.clone(),
    });
    let w = cx.add_window(move |window, cx| {
        let host: Rc<dyn CodeHost> = Rc::new(host);
        let v = CodeViewer::new(gallery(f), Some(fetcher), host, window, cx);
        v.focus(window, cx);
        v
    });
    cx.run_until_parked();
    (w, calls)
}

fn draw(cx: &mut TestAppContext, w: WindowHandle<CodeViewer>) -> &mut VisualTestContext {
    let vcx = VisualTestContext::from_window(w.into(), cx).into_mut();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx
}

fn click(vcx: &mut VisualTestContext, sel: &'static str) {
    let at = vcx.debug_bounds(sel).expect(sel).center();
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

#[gpui::test]
fn a_whole_preview_opens_at_once_with_numbered_lines_and_no_fetch(cx: &mut TestAppContext) {
    let text = "use a;\n\nfn b() {}\n";
    let (w, calls) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(w.read_with(cx, |v, _| v.line_count()).unwrap(), 3);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-line-1").is_some());
    assert!(vcx.debug_bounds("code-line-3").is_some());
    assert!(
        vcx.debug_bounds("code-viewer-language").is_some(),
        "Rust label"
    );
}

#[gpui::test]
fn a_partial_preview_fetches_the_whole_file_and_draws_only_what_shows(cx: &mut TestAppContext) {
    let full: String = (1..=50_000).map(|i| format!("let x{i} = {i};\n")).collect();
    let (w, calls) = open_with(
        cx,
        code_file(Some("let x1 = 1;\n"), full.len() as u64),
        Ok(full.clone().into_bytes()),
        Host::default(),
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(w.read_with(cx, |v, _| v.line_count()).unwrap(), 50_000);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-line-1").is_some());
    assert!(
        vcx.debug_bounds("code-line-49999").is_none(),
        "lines off screen are not drawn"
    );
}

#[gpui::test]
fn a_failed_fetch_keeps_the_preview_and_says_so(cx: &mut TestAppContext) {
    let (w, _) = open_with(
        cx,
        code_file(Some("partial\n"), 10_000),
        Err(MediaError::Network("down".into())),
        Host::default(),
    );
    assert_eq!(w.read_with(cx, |v, _| v.line_count()).unwrap(), 1);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-failed").is_some());
    assert!(
        vcx.debug_bounds("code-line-1").is_some(),
        "the preview stays"
    );
}

#[gpui::test]
fn copy_puts_the_whole_file_on_the_clipboard(cx: &mut TestAppContext) {
    let text = "a\nb\nc\n";
    let (w, _) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string("stale".into()));
    click(vcx, "code-viewer-copy");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()),
        Some(text.to_string())
    );
}

#[gpui::test]
fn wrap_and_line_numbers_toggle(cx: &mut TestAppContext) {
    let text = "a\nb\n";
    let (w, _) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    assert!(!w.read_with(vcx, |v, _| v.wrap()).unwrap());
    click(vcx, "code-viewer-wrap");
    assert!(w.read_with(vcx, |v, _| v.wrap()).unwrap(), "wraps");
    assert!(
        vcx.debug_bounds("code-line-2").is_some(),
        "still drawn wrapped"
    );
    click(vcx, "code-viewer-wrap");
    assert!(!w.read_with(vcx, |v, _| v.wrap()).unwrap());
    assert!(vcx.debug_bounds("code-number-1").is_some());
    click(vcx, "code-viewer-numbers");
    assert!(
        vcx.debug_bounds("code-number-1").is_none(),
        "numbers hidden"
    );
}

#[gpui::test]
fn download_and_jump_reach_the_workspace(cx: &mut TestAppContext) {
    let host = Host::default();
    let (w, _) = open_with(cx, code_file(Some("a\n"), 2), Ok(Vec::new()), host.clone());
    let vcx = draw(cx, w);
    click(vcx, "code-viewer-download");
    click(vcx, "code-viewer-jump");
    assert_eq!(*host.calls.borrow(), ["download F1", "jump 1000.000001"]);
}

/// An excerpt opened from a link preview card has no file behind it: no
/// Download, while what works on the text (Copy, Jump to message) stays.
#[gpui::test]
fn an_excerpt_without_a_file_offers_no_download(cx: &mut TestAppContext) {
    let host = Host::default();
    let mut f = code_file(Some("fn a() {}\n"), 10);
    f.download = None;
    f.lines = Some(1);
    let (w, _) = open_with(cx, f, Ok(Vec::new()), host.clone());
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-download").is_none());
    assert!(vcx.debug_bounds("code-viewer-copy").is_some());
    click(vcx, "code-viewer-jump");
    assert_eq!(*host.calls.borrow(), ["jump 1000.000001"]);
}

#[gpui::test]
fn cmd_f_finds_and_enter_steps_through_the_matches(cx: &mut TestAppContext) {
    let text = "theme\nother\nTheme theme\n";
    let (w, _) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    vcx.simulate_keystrokes("cmd-f");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("code-viewer-find").is_some(), "find bar");
    vcx.simulate_input("theme");
    vcx.run_until_parked();
    let at = |vcx: &mut VisualTestContext| {
        w.read_with(vcx, |v, _| {
            (v.find().len(), v.find().current().map(|m| m.line))
        })
        .unwrap()
    };
    assert_eq!(at(vcx), (3, Some(0)));
    vcx.simulate_keystrokes("enter");
    assert_eq!(at(vcx), (3, Some(2)));
    vcx.simulate_keystrokes("shift-enter");
    assert_eq!(at(vcx), (3, Some(0)));
    vcx.simulate_keystrokes("shift-enter");
    assert_eq!(at(vcx), (3, Some(2)), "wraps to the last");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    click(vcx, "code-viewer-find-next");
    assert_eq!(at(vcx), (3, Some(0)), "the button steps too");
    vcx.simulate_keystrokes("escape");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(
        vcx.debug_bounds("code-viewer-find").is_none(),
        "find closed"
    );
    assert!(w.update(vcx, |_, _, _| ()).is_ok(), "the window stays");
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        w.update(cx, |_, _, _| ()).is_err(),
        "a second Esc closes it"
    );
}

#[gpui::test]
fn open_reuses_one_window_and_close_shuts_it(cx: &mut TestAppContext) {
    use ::media::ImageCache;
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let fetcher: Arc<dyn MediaFetcher> = Arc::new(Body {
        body: Ok(b"x\n".to_vec()),
        calls: Arc::default(),
    });
    let d = dir.path().to_path_buf();
    cx.update(|cx| cx.set_global(ImageCache::new(fetcher, d, 1 << 20)));
    for _ in 0..2 {
        cx.update(|cx| {
            parla::code_viewer::open(
                gallery(code_file(Some("a\n"), 2)),
                Rc::new(Host::default()),
                cx,
            )
        });
        cx.run_until_parked();
    }
    assert_eq!(cx.windows().len(), 1, "reused");
    let w = cx
        .update(|cx| parla::code_viewer::open_window(cx))
        .expect("open");
    cx.update(parla::code_viewer::close);
    cx.run_until_parked();
    assert!(w.update(cx, |_, _, _| ()).is_err(), "closed");
    assert!(
        cx.update(|cx| parla::code_viewer::open_window(cx))
            .is_none()
    );
}

#[gpui::test]
fn two_opens_in_one_turn_make_one_window_and_close_cancels_a_pending_open(cx: &mut TestAppContext) {
    use ::media::ImageCache;
    init(cx);
    let dir = tempfile::tempdir().unwrap();
    let fetcher: Arc<dyn MediaFetcher> = Arc::new(Body {
        body: Ok(b"x\n".to_vec()),
        calls: Arc::default(),
    });
    let d = dir.path().to_path_buf();
    cx.update(|cx| cx.set_global(ImageCache::new(fetcher, d, 1 << 20)));
    cx.update(|cx| {
        for _ in 0..2 {
            parla::code_viewer::open(
                gallery(code_file(Some("a\n"), 2)),
                Rc::new(Host::default()),
                cx,
            );
        }
    });
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 1, "one window for two same-turn opens");
    cx.update(parla::code_viewer::close);
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0);
    cx.update(|cx| {
        parla::code_viewer::open(
            gallery(code_file(Some("a\n"), 2)),
            Rc::new(Host::default()),
            cx,
        );
        parla::code_viewer::close(cx);
    });
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        0,
        "closed while opening leaves no window"
    );
}

#[gpui::test]
fn enter_on_a_focused_button_presses_it_and_only_the_find_field_steps(cx: &mut TestAppContext) {
    let text = "theme\ntheme\n";
    let (w, _) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    vcx.simulate_keystrokes("cmd-f");
    vcx.simulate_input("theme");
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let current = |vcx: &mut VisualTestContext| {
        w.read_with(vcx, |v, _| v.find().current().map(|m| m.line))
            .unwrap()
    };
    assert_eq!(current(vcx), Some(0));
    // Tab from the find field to the next control: find's Previous button.
    w.update(vcx, |v, window, cx| {
        v.focus_control_for_tests("code-viewer-wrap", window, cx)
    })
    .unwrap();
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert!(
        w.read_with(vcx, |v, _| v.wrap()).unwrap(),
        "Enter pressed Wrap"
    );
    assert_eq!(current(vcx), Some(0), "and did not step find");
}

/// Counts the fetches in flight: each holds a guard until it is dropped.
struct Hanging {
    in_flight: Arc<std::sync::atomic::AtomicUsize>,
    started: Arc<std::sync::atomic::AtomicUsize>,
}

struct Guard(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Guard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl MediaFetcher for Hanging {
    fn fetch(&self, _: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        self.in_flight
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.started
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let g = Guard(self.in_flight.clone());
        Box::pin(async move {
            let _g = g;
            futures::future::pending::<()>().await;
            Ok(Vec::new())
        })
    }
}

#[gpui::test]
fn another_file_or_closing_drops_the_fetch_in_flight(cx: &mut TestAppContext) {
    use std::sync::atomic::Ordering::SeqCst;
    init(cx);
    let (in_flight, started) = (Arc::new(Default::default()), Arc::new(Default::default()));
    let fetcher: Arc<dyn MediaFetcher> = Arc::new(Hanging {
        in_flight: Arc::clone(&in_flight),
        started: Arc::clone(&started),
    });
    let partial = || code_file(Some("a\n"), 10_000);
    let f2 = fetcher.clone();
    let w = cx.add_window(move |window, cx| {
        CodeViewer::new(
            gallery(partial()),
            Some(f2),
            Rc::new(Host::default()),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    let in_flight_now = |_: &mut TestAppContext| in_flight.load(SeqCst);
    assert_eq!(in_flight_now(cx), 1);
    w.update(cx, |v, window, cx| {
        v.set_gallery(
            gallery(partial()),
            Some(fetcher.clone()),
            Rc::new(Host::default()),
            window,
            cx,
        )
    })
    .unwrap();
    cx.run_until_parked();
    assert_eq!(started.load(SeqCst), 2);
    assert_eq!(in_flight_now(cx), 1, "the first fetch was dropped");
    w.update(cx, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    assert_eq!(in_flight_now(cx), 0, "closing drops it");
}

#[gpui::test]
fn the_whole_file_loads_through_the_owning_workspace(cx: &mut TestAppContext) {
    use ::media::ImageCache;
    use std::sync::atomic::Ordering::SeqCst;
    init(cx);
    let (global_calls, own_calls) = (Arc::new(Default::default()), Arc::new(Default::default()));
    let global: Arc<dyn MediaFetcher> = Arc::new(Body {
        body: Ok(b"x\n".to_vec()),
        calls: Arc::clone(&global_calls),
    });
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_path_buf();
    cx.update(|cx| cx.set_global(ImageCache::new(global, d, 1 << 20)));
    #[derive(Clone)]
    struct Owner(Arc<dyn MediaFetcher>);
    impl CodeHost for Owner {
        fn download(&self, _: &FileRef, _: &mut App) {}
        fn fetcher(&self, _: &App) -> Option<Arc<dyn MediaFetcher>> {
            Some(self.0.clone())
        }
    }
    let own: Arc<dyn MediaFetcher> = Arc::new(Body {
        body: Ok(b"whole\nfile\n".to_vec()),
        calls: Arc::clone(&own_calls),
    });
    cx.update(|cx| {
        parla::code_viewer::open(
            gallery(code_file(Some("whole\n"), 11)),
            Rc::new(Owner(own)),
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(own_calls.load(SeqCst), 1);
    assert_eq!(global_calls.load(SeqCst), 0, "not the active workspace's");
    let w = cx.update(|cx| parla::code_viewer::open_window(cx)).unwrap();
    assert_eq!(w.read_with(cx, |v, _| v.line_count()).unwrap(), 2);
}

#[gpui::test]
fn a_redraw_or_scroll_builds_only_new_lines_and_the_cache_is_bounded(cx: &mut TestAppContext) {
    let full: String = (1..=5_000).map(|i| format!("let x{i} = {i};\n")).collect();
    let (w, _) = open_with(
        cx,
        code_file(Some(&full), full.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    let builds = |vcx: &mut VisualTestContext| w.read_with(vcx, |v, _| v.line_builds()).unwrap();
    let first = builds(vcx);
    assert!(first > 0);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.update(|w, _| w.refresh());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(builds(vcx), first, "a redraw builds no line");
    for top in (100..4_000).step_by(300) {
        w.update(vcx, |v, _, cx| v.scroll_to_line_for_tests(top, cx))
            .unwrap();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let cached = w.read_with(vcx, |v, _| v.cached_lines()).unwrap();
    assert!(
        cached <= parla::code_viewer::LINE_CACHE_MAX,
        "{cached} lines cached"
    );
    assert!(builds(vcx) > first, "new lines were built");
}

#[gpui::test]
fn typing_fast_keeps_only_the_last_query(cx: &mut TestAppContext) {
    let text = "alpha\nbeta\nalphabet\n";
    let (w, _) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    vcx.simulate_keystrokes("cmd-f");
    vcx.simulate_input("b");
    vcx.simulate_input("et");
    vcx.run_until_parked();
    let r = w
        .read_with(vcx, |v, _| (v.find().query().to_string(), v.find().len()))
        .unwrap();
    assert_eq!(r, ("bet".to_string(), 2));
}

#[gpui::test]
fn the_status_bar_names_encoding_line_ends_and_indentation(cx: &mut TestAppContext) {
    let text = "fn a() {\r\n    if b {\r\n        c();\r\n    }\r\n}\r\n";
    let (w, _) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    for sel in [
        "code-viewer-encoding",
        "code-viewer-eol",
        "code-viewer-indent",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel} drawn");
    }
}

/// What a fake editor host saw: spawned argv and files, default-app opens.
#[derive(Default)]
struct EditorSeen {
    spawns: Vec<(Vec<String>, std::path::PathBuf)>,
    opened: Vec<std::path::PathBuf>,
}

fn editor_host(
    cx: &mut TestAppContext,
    root: &std::path::Path,
) -> Arc<std::sync::Mutex<EditorSeen>> {
    use components::external_editor::{EditorHost, Waiter};
    let seen: Arc<std::sync::Mutex<EditorSeen>> = Arc::default();
    let (s1, s2) = (seen.clone(), seen.clone());
    let host = EditorHost {
        spawn: Arc::new(move |argv: &[String], file: &std::path::Path| {
            s1.lock()
                .unwrap()
                .spawns
                .push((argv.to_vec(), file.to_path_buf()));
            let w: Waiter = Box::new(|| {});
            Ok(w)
        }),
        open: Some(Arc::new(move |file: &std::path::Path| {
            s2.lock().unwrap().opened.push(file.to_path_buf());
        })),
        var: Arc::new(|_| Some("code".into())),
        dir: root.to_path_buf(),
    };
    cx.update(|cx| cx.set_global(host));
    seen
}

/// Installs a settings store whose file holds `json`.
fn settings_with(cx: &mut TestAppContext, json: &str) {
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, json).unwrap();
    std::mem::forget(dir);
    cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
}

/// Open in editor with no editor command: a private copy, named as the file
/// plus `.txt` unless it is already a text type (a sender picks the name),
/// goes to the system's default app (never `$VISUAL`); closing the viewer
/// deletes it.
#[gpui::test]
fn open_in_editor_hands_a_named_copy_to_the_default_app(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let seen = editor_host(cx, root.path());
    let text = "fn load() {}\n";
    let (w, _) = open_with(
        cx,
        code_file(Some(text), text.len() as u64),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    click(vcx, "code-viewer-open-in-editor");
    let file = {
        let seen = seen.lock().unwrap();
        assert!(seen.spawns.is_empty(), "no editor command is set");
        seen.opened[0].clone()
    };
    assert!(file.starts_with(root.path()));
    assert_eq!(
        file.file_name().and_then(|n| n.to_str()),
        Some("theme_loader.rs.txt"),
        "an inert type, so the system never runs it"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    // Marked as from the internet, like a download (macOS and Windows).
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    assert!(parla::quarantine::is_marked(&file));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    w.update(cx, |_, window, _| window.remove_window()).unwrap();
    cx.run_until_parked();
    assert!(!file.exists(), "closing the viewer deletes the copy");
}

#[gpui::test]
fn open_in_editor_runs_the_editor_command(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, r#"{"composer":{"external_editor":"zed --wait"}}"#);
    let seen = editor_host(cx, root.path());
    let (w, _) = open_with(
        cx,
        code_file(Some("a\n"), 2),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    click(vcx, "code-viewer-open-in-editor");
    let seen = seen.lock().unwrap();
    assert!(seen.opened.is_empty());
    let (argv, file) = &seen.spawns[0];
    assert_eq!(argv, &["zed", "--wait"], "split without a shell");
    assert_eq!(std::fs::read_to_string(file).unwrap(), "a\n");
}

/// A sender picks the file name: the system opener must never get a type it
/// would run.
#[gpui::test]
fn open_in_editor_gives_the_default_app_an_inert_name(cx: &mut TestAppContext) {
    for (name, want) in [
        ("run.command", "run.command.txt"),
        ("a.bat.", "a.bat.txt"),
        ("notes.TXT", "notes.TXT"),
        ("Makefile", "Makefile.txt"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let seen = editor_host(cx, root.path());
        let (w, _) = open_with(
            cx,
            code_file_named(name, Some("echo hi\n"), 8),
            Ok(Vec::new()),
            Host::default(),
        );
        let vcx = draw(cx, w);
        click(vcx, "code-viewer-open-in-editor");
        let seen = seen.lock().unwrap();
        let file = &seen.opened[0];
        assert_eq!(file.file_name().and_then(|n| n.to_str()), Some(want));
    }
}

/// A configured editor keeps the file's own name (syntax highlighting); a
/// "command" that is the system opener is treated like no command, unless it
/// names a specific app (`open -a`).
#[gpui::test]
fn open_in_editor_keeps_the_name_for_an_editor_and_not_for_the_system_opener(
    cx: &mut TestAppContext,
) {
    for (setting, want) in [
        ("zed --wait", "run.command"),
        ("open", "run.command.txt"),
        ("env xdg-open", "run.command.txt"),
        ("open -a TextEdit", "run.command"),
    ] {
        let root = tempfile::tempdir().unwrap();
        settings_with(
            cx,
            &format!(r#"{{"composer":{{"external_editor":"{setting}"}}}}"#),
        );
        let seen = editor_host(cx, root.path());
        let (w, _) = open_with(
            cx,
            code_file_named("run.command", Some("a\n"), 2),
            Ok(Vec::new()),
            Host::default(),
        );
        let vcx = draw(cx, w);
        click(vcx, "code-viewer-open-in-editor");
        let seen = seen.lock().unwrap();
        let (_, file) = &seen.spawns[0];
        assert_eq!(
            file.file_name().and_then(|n| n.to_str()),
            Some(want),
            "{setting}"
        );
    }
}

/// A preview that is only part of the file is never exported as the file.
#[gpui::test]
fn open_in_editor_is_not_offered_for_a_truncated_preview(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    let seen = editor_host(cx, root.path());
    // The preview is 4 bytes of a 10 000 byte file and the download fails.
    let (w, _) = open_with(
        cx,
        code_file(Some("part"), 10_000),
        Err(MediaError::Network("offline".into())),
        Host::default(),
    );
    let vcx = draw(cx, w);
    assert!(
        vcx.debug_bounds("code-viewer-open-in-editor").is_none(),
        "no button while the whole file is not shown"
    );
    w.update(cx, |v, _, cx| v.open_in_editor(cx)).unwrap();
    let seen = seen.lock().unwrap();
    assert!(seen.opened.is_empty() && seen.spawns.is_empty());
    assert!(std::fs::read_dir(root.path()).unwrap().next().is_none());
}

/// A launch failure shows in the viewer's status bar and goes on the next
/// attempt.
#[gpui::test]
fn open_in_editor_shows_a_launch_failure_until_the_next_attempt(cx: &mut TestAppContext) {
    use components::external_editor::EditorHost;
    use std::sync::atomic::{AtomicBool, Ordering};
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, r#"{"composer":{"external_editor":"nope --wait"}}"#);
    let _seen = editor_host(cx, root.path());
    cx.update(|cx| {
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            i18n::LocalePref::Code("en".parse().unwrap()),
        );
    });
    let fail = Arc::new(AtomicBool::new(true));
    let f2 = fail.clone();
    cx.update(|cx| {
        let mut host = cx.global::<EditorHost>().clone();
        host.spawn = Arc::new(move |_, _| {
            if f2.load(Ordering::SeqCst) {
                Err(std::io::Error::other("no such program"))
            } else {
                Ok(Box::new(|| {}))
            }
        });
        cx.set_global(host);
    });
    let (w, _) = open_with(
        cx,
        code_file(Some("a\n"), 2),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-editor-failed").is_none());
    click(vcx, "code-viewer-open-in-editor");
    assert!(
        vcx.debug_bounds("code-viewer-editor-failed").is_some(),
        "the status bar says the editor did not run"
    );
    let text = w
        .read_with(vcx, |v, _| v.editor_notice().map(str::to_string))
        .unwrap()
        .expect("text");
    assert!(
        text.contains("Could not run composer.external_editor"),
        "{text}"
    );
    fail.store(false, Ordering::SeqCst);
    click(vcx, "code-viewer-open-in-editor");
    assert!(
        vcx.debug_bounds("code-viewer-editor-failed").is_none(),
        "a success clears it"
    );
}

/// A launch failure is about the file it happened on: showing another file in
/// the reused window drops the notice.
#[gpui::test]
fn a_launch_failure_notice_does_not_follow_to_the_next_file(cx: &mut TestAppContext) {
    use components::external_editor::EditorHost;
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, r#"{"composer":{"external_editor":"nope --wait"}}"#);
    let _seen = editor_host(cx, root.path());
    cx.update(|cx| {
        i18n::gpui::init(
            cx,
            &[components::catalog(), parla::catalog()],
            i18n::LocalePref::Code("en".parse().unwrap()),
        );
        let mut host = cx.global::<EditorHost>().clone();
        host.spawn = Arc::new(|_, _| Err(std::io::Error::other("no such program")));
        cx.set_global(host);
    });
    let (w, _) = open_with(
        cx,
        code_file(Some("a\n"), 2),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    click(vcx, "code-viewer-open-in-editor");
    assert!(vcx.debug_bounds("code-viewer-editor-failed").is_some());
    let b = code_file_named("other.rs", Some("b\n"), 2);
    let fetcher: Arc<dyn MediaFetcher> = Arc::new(Body {
        body: Ok(Vec::new()),
        calls: Arc::default(),
    });
    w.update(vcx, |v, window, cx| {
        v.set_gallery(
            gallery(b),
            Some(fetcher),
            Rc::new(Host::default()),
            window,
            cx,
        )
    })
    .unwrap();
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("code-viewer-editor-failed").is_none());
    let notice = w
        .read_with(vcx, |v, _| v.editor_notice().map(str::to_string))
        .unwrap();
    assert!(notice.is_none(), "{notice:?}");
}

/// A copy that cannot be written says so without blaming the editor command.
#[gpui::test]
fn open_in_editor_names_a_failed_copy_without_blaming_the_command(cx: &mut TestAppContext) {
    use components::external_editor::EditorHost;
    let root = tempfile::tempdir().unwrap();
    let _seen = editor_host(cx, root.path());
    let blocker = root.path().join("not-a-folder");
    std::fs::write(&blocker, "x").unwrap();
    cx.update(|cx| {
        let mut host = cx.global::<EditorHost>().clone();
        host.dir = blocker.clone();
        cx.set_global(host);
    });
    let (w, _) = open_with(
        cx,
        code_file(Some("a\n"), 2),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    click(vcx, "code-viewer-open-in-editor");
    let text = w
        .read_with(vcx, |v, _| v.editor_notice().map(str::to_string))
        .unwrap()
        .expect("text");
    assert!(!text.contains("command"), "{text}");
}

/// The Open in editor button goes away while the viewer loads another file;
/// focus must not be left on a control that is no longer drawn.
#[gpui::test]
fn focus_falls_back_to_the_viewer_when_open_in_editor_goes_away(cx: &mut TestAppContext) {
    let (w, _) = open_with(
        cx,
        code_file(Some("a\n"), 2),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-open-in-editor").is_some());
    w.update(vcx, |v, window, cx| {
        v.focus_control_for_tests("code-viewer-open-in-editor", window, cx)
    })
    .unwrap();
    let state = |vcx: &mut VisualTestContext| {
        w.update(vcx, |v, window, _| v.focus_state_for_tests(window))
            .unwrap()
    };
    assert_eq!(state(vcx), "editor");
    let fetcher: Arc<dyn MediaFetcher> = Arc::new(Hanging {
        in_flight: Arc::default(),
        started: Arc::default(),
    });
    w.update(vcx, |v, window, cx| {
        v.set_gallery(
            gallery(code_file_named("b.rs", None, 10_000)),
            Some(fetcher),
            Rc::new(Host::default()),
            window,
            cx,
        )
    })
    .unwrap();
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("code-viewer-open-in-editor").is_none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_ne!(state(vcx), "editor", "focus left on an unmounted button");
}

/// What a fake preview was asked to do.
#[derive(Clone, Default)]
struct Pages {
    made: Rc<RefCell<Vec<String>>>,
    remote: Rc<RefCell<Vec<RemoteContent>>>,
    live: Rc<std::cell::Cell<usize>>,
    bounds: Rc<RefCell<Option<gpui::Bounds<gpui::Pixels>>>>,
    failed: Rc<RefCell<Option<Failed>>>,
    focused: Rc<std::cell::Cell<usize>>,
}

struct FakePage(Pages);

impl components::plugin_web::WebSurface for FakePage {
    fn set_bounds(&self, b: gpui::Bounds<gpui::Pixels>) {
        *self.0.bounds.borrow_mut() = Some(b);
    }
    fn set_visible(&self, _: bool) {}
    fn load_url(&self, _: &str) {
        panic!("the preview shows one document");
    }
    fn focus(&self) {
        self.0.focused.set(self.0.focused.get() + 1);
    }
}

impl Drop for FakePage {
    fn drop(&mut self) {
        self.0.live.set(self.0.live.get() - 1);
    }
}

/// Previews drawn by a fake.
fn fake_previews(cx: &mut TestAppContext) -> Pages {
    let pages = Pages::default();
    let p = pages.clone();
    cx.update(|cx| {
        cx.set_global(Previews(Some(Rc::new(
            move |html, remote, failed, _, _| {
                p.made.borrow_mut().push(html.to_string());
                p.remote.borrow_mut().push(remote);
                p.live.set(p.live.get() + 1);
                *p.failed.borrow_mut() = Some(failed);
                Some(Box::new(FakePage(p.clone())))
            },
        ))));
    });
    pages
}

const HTML: &str = "<h1>Deck</h1>\n<p>One</p>\n";

fn html_file() -> FileRef {
    code_file_named("deck.html", Some(HTML), HTML.len() as u64)
}

fn view(cx: &mut TestAppContext, w: WindowHandle<CodeViewer>) -> View {
    w.read_with(cx, |v, cx| v.view(cx)).unwrap()
}

#[gpui::test]
fn an_html_file_opens_rendered_and_toggles_to_its_code(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    assert_eq!(view(cx, w), View::Preview, "the default");
    let vcx = draw(cx, w);
    assert_eq!(*pages.made.borrow(), [HTML]);
    let body = vcx.debug_bounds("code-viewer-code").unwrap();
    let edge = m::SPACE_1;
    assert_eq!(
        *pages.bounds.borrow(),
        Some(gpui::Bounds::from_corners(
            body.origin + gpui::point(edge, edge),
            body.bottom_right() - gpui::point(edge, edge),
        )),
        "fills the body inside the focus ring"
    );
    assert!(vcx.debug_bounds("code-viewer-preview-limits").is_some());
    for gone in ["code-line-1", "code-viewer-wrap", "code-viewer-numbers"] {
        assert!(vcx.debug_bounds(gone).is_none(), "{gone}");
    }

    click(vcx, "code-viewer-view-code");
    assert_eq!(pages.live.get(), 0, "the web view goes");
    for shown in ["code-line-1", "code-viewer-wrap", "code-viewer-numbers"] {
        assert!(vcx.debug_bounds(shown).is_some(), "{shown}");
    }
    assert!(vcx.debug_bounds("code-viewer-preview-limits").is_none());
    assert!(
        vcx.debug_bounds("code-viewer-preview-unavailable")
            .is_none()
    );

    click(vcx, "code-viewer-view-preview");
    assert_eq!(pages.live.get(), 1);
    assert!(vcx.debug_bounds("code-line-1").is_none());

    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(w.update(cx, |_, _, _| ()).is_err(), "Esc closes the window");
    assert_eq!(pages.live.get(), 0, "and the page with it");
}

#[gpui::test]
fn the_page_focus_edge_follows_the_themes_ring_width(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    vcx.update(|_, cx| crate::support::apply_theme(cx, r#""ring.width": 4"#));
    w.update(vcx, |v, window, cx| {
        v.focus_control_for_tests("code-viewer-page", window, cx)
    })
    .unwrap();
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let body = vcx.debug_bounds("code-viewer-code").unwrap();
    let edge = m::SPACE_2;
    assert_eq!(
        *pages.bounds.borrow(),
        Some(gpui::Bounds::from_corners(
            body.origin + gpui::point(edge, edge),
            body.bottom_right() - gpui::point(edge, edge),
        )),
        "the page sits inside the theme's focus edge"
    );
}

/// Tab reaches the page, which then has the keyboard, and focus never stays on
/// a control that went away.
#[gpui::test]
fn the_page_takes_the_keyboard_and_focus_leaves_what_is_gone(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    // Focus events need a window that has the keyboard.
    vcx.update(|w, _| w.activate_window());
    vcx.run_until_parked();
    for _ in 0..20 {
        if pages.focused.get() > 0 {
            break;
        }
        vcx.update(|w, cx| w.focus_next(cx));
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    assert_eq!(pages.focused.get(), 1);
    for control in [
        "code-viewer-page",
        "code-viewer-view-preview",
        "code-viewer-view-code",
    ] {
        let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
        let vcx = draw(cx, w);
        w.update(vcx, |v, window, cx| {
            v.focus_control_for_tests(control, window, cx)
        })
        .unwrap();
        vcx.run_until_parked();
        pages.failed.borrow_mut().take().unwrap().report();
        vcx.run_until_parked();
        let on = w
            .update(vcx, |v, window, _| v.focus_state_for_tests(window))
            .unwrap();
        assert_eq!(on, "viewer", "{control}");
    }
}

/// Every tool stays in the narrowest window. (The visual scenario
/// `code_viewer_html_code_en_xa` shows it with long strings in the real font.)
#[gpui::test]
fn the_html_toolbar_fits_a_narrow_window(cx: &mut TestAppContext) {
    let _pages = fake_previews(cx);
    cx.update(|cx| {
        let en = i18n::LocalePref::Code("en".parse().unwrap());
        i18n::gpui::init(cx, &[parla::catalog()], en);
    });
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    let tools = [
        "code-viewer-copy",
        "code-viewer-download",
        "code-viewer-open-in-editor",
    ];
    let narrow = m::LAYOUT_WINDOW_MEDIA_MIN_WIDTH;
    for width in [narrow, m::LAYOUT_CODE_VIEWER_NARROW] {
        vcx.simulate_resize(gpui::size(width, m::LAYOUT_WINDOW_MEDIA_MIN_HEIGHT));
        for tab in ["code-viewer-view-preview", "code-viewer-view-code"] {
            click(vcx, tab);
            for tool in tools {
                let b = vcx.debug_bounds(tool).unwrap();
                assert!(b.right() <= width, "{tab} at {width}: {tool} {b:?}");
            }
        }
    }
}

#[gpui::test]
fn other_files_have_no_preview(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    for name in ["theme_loader.rs", "page.html.txt", "html", "icon.svg"] {
        let f = code_file_named(name, Some("<b>\n"), 4);
        let (w, _) = open_with(cx, f, Ok(Vec::new()), Host::default());
        assert_eq!(view(cx, w), View::Code, "{name}");
        let vcx = draw(cx, w);
        assert!(vcx.debug_bounds("code-viewer-view-preview").is_none());
        assert!(
            vcx.debug_bounds("code-viewer-preview-unavailable")
                .is_none()
        );
    }
    assert!(pages.made.borrow().is_empty());
}

#[gpui::test]
fn only_a_whole_html_file_is_rendered(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let part = || code_file_named("deck.HTM", Some("<h1>"), HTML.len() as u64);
    let (w, _) = open_with(cx, part(), Ok(HTML.into()), Host::default());
    draw(cx, w);
    assert_eq!(*pages.made.borrow(), [HTML], "never the part");

    let down = Err(MediaError::Network("down".into()));
    let (w, _) = open_with(cx, part(), down, Host::default());
    assert_eq!(view(cx, w), View::Code);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-failed").is_some());
    assert!(vcx.debug_bounds("code-line-1").is_some());
    assert_eq!(pages.made.borrow().len(), 1);
}

#[gpui::test]
fn a_loading_html_file_shows_no_code_yet(cx: &mut TestAppContext) {
    struct Never;
    impl MediaFetcher for Never {
        fn fetch(&self, _: &ImageRef, _: u64) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
            Box::pin(futures::future::pending())
        }
    }
    let pages = fake_previews(cx);
    init(cx);
    let w = cx.add_window(|window, cx| {
        let f = code_file_named("deck.html", Some("<h1>"), 9_000);
        CodeViewer::new(
            gallery(f),
            Some(Arc::new(Never)),
            Rc::new(Host::default()),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(view(cx, w), View::PreviewLoading);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-empty").is_some());
    assert!(vcx.debug_bounds("code-line-1").is_none());
    assert!(pages.made.borrow().is_empty());
}

#[gpui::test]
fn without_a_web_view_html_shows_as_code_with_a_note(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_global(Previews(None)));
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    assert_eq!(view(cx, w), View::Code);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-line-1").is_some());
    assert!(
        vcx.debug_bounds("code-viewer-preview-unavailable")
            .is_some()
    );
    assert!(vcx.debug_bounds("code-viewer-view-preview").is_none());
}

#[gpui::test]
fn a_failed_preview_falls_back_to_the_code(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    draw(cx, w);
    pages.failed.borrow().as_ref().unwrap().report();
    cx.run_until_parked();
    assert_eq!(view(cx, w), View::Code);
    assert_eq!(pages.live.get(), 0);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-line-1").is_some());
    assert!(vcx.debug_bounds("code-viewer-preview-failed").is_some());
    assert!(vcx.debug_bounds("code-viewer-view-preview").is_none());
}

#[gpui::test]
fn find_in_a_rendered_file_searches_its_code(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    vcx.simulate_keystrokes("cmd-f");
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("code-viewer-find").is_some());
    assert!(vcx.debug_bounds("code-line-1").is_some());
    assert_eq!(pages.live.get(), 0, "nothing covers the find bar");
    click(vcx, "code-viewer-view-preview");
    assert!(vcx.debug_bounds("code-viewer-find").is_none());
    assert_eq!(pages.live.get(), 1);
}

#[gpui::test]
fn the_next_html_file_replaces_the_page_and_opens_rendered(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    click(vcx, "code-viewer-view-code");
    let next = "<p>two</p>\n";
    let f = code_file_named("two.html", Some(next), next.len() as u64);
    w.update(vcx, |v, window, cx| {
        v.set_gallery(gallery(f), None, Rc::new(Host::default()), window, cx)
    })
    .unwrap();
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(*pages.made.borrow(), [HTML, next]);
    assert_eq!(pages.live.get(), 1);
}

#[gpui::test]
fn an_excerpt_of_an_html_file_stays_code(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    init(cx);
    let w = cx.add_window(|window, cx| {
        let mut g = gallery(html_file());
        g.excerpt = true;
        CodeViewer::new(g, None, Rc::new(Host::default()), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(view(cx, w), View::Code);
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-view-preview").is_none());
    assert!(pages.made.borrow().is_empty());
}

/// Remote content is off until the reader asks, is told what the sender
/// learns, and says yes; then this file alone shows again with it on.
#[gpui::test]
fn remote_content_loads_for_one_file_after_a_warning(cx: &mut TestAppContext) {
    use RemoteContent::{Allowed, Blocked};
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    assert!(vcx.debug_bounds("code-viewer-remote-warning").is_none());

    click(vcx, "code-viewer-remote");
    assert!(vcx.debug_bounds("code-viewer-remote-warning").is_some());
    assert!(vcx.debug_bounds("code-viewer-remote").is_none());
    click(vcx, "code-viewer-remote-cancel");
    assert!(vcx.debug_bounds("code-viewer-remote-warning").is_none());
    assert!(vcx.debug_bounds("code-viewer-preview-limits").is_some());
    assert_eq!(*pages.remote.borrow(), [Blocked], "asking loads nothing");

    click(vcx, "code-viewer-remote");
    click(vcx, "code-viewer-remote-load");
    assert_eq!(*pages.remote.borrow(), [Blocked, Allowed]);
    assert_eq!(*pages.made.borrow(), [HTML, HTML]);
    assert_eq!(pages.live.get(), 1, "the locked page is gone");
    assert!(vcx.debug_bounds("code-viewer-remote-on").is_some());
    for gone in [
        "code-viewer-remote",
        "code-viewer-remote-load",
        "code-viewer-remote-warning",
        "code-viewer-preview-limits",
    ] {
        assert!(vcx.debug_bounds(gone).is_none(), "{gone}");
    }

    // Its code and back: still the same file.
    click(vcx, "code-viewer-view-code");
    assert!(vcx.debug_bounds("code-viewer-remote-on").is_none());
    click(vcx, "code-viewer-view-preview");
    assert_eq!(pages.remote.borrow().last(), Some(&Allowed));

    // Opened again, even the same file starts blocked.
    w.update(vcx, |v, window, cx| {
        v.set_gallery(
            gallery(html_file()),
            None,
            Rc::new(Host::default()),
            window,
            cx,
        )
    })
    .unwrap();
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert_eq!(pages.remote.borrow().last(), Some(&Blocked));
    assert!(vcx.debug_bounds("code-viewer-remote").is_some());

    // The code has no offer, and a question left open does not wait there.
    click(vcx, "code-viewer-remote");
    click(vcx, "code-viewer-view-code");
    for gone in ["code-viewer-remote", "code-viewer-remote-warning"] {
        assert!(vcx.debug_bounds(gone).is_none(), "{gone}");
    }
    click(vcx, "code-viewer-view-preview");
    assert!(vcx.debug_bounds("code-viewer-remote").is_some());
    assert_eq!(pages.remote.borrow().last(), Some(&Blocked));
}

/// The keyboard asks, takes it back with Escape, and answers with Return.
#[gpui::test]
fn the_keyboard_loads_remote_content(cx: &mut TestAppContext) {
    let pages = fake_previews(cx);
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    w.update(vcx, |v, window, cx| {
        v.focus_control_for_tests("code-viewer-remote", window, cx)
    })
    .unwrap();
    let press = |vcx: &mut VisualTestContext, key: &str| {
        vcx.simulate_keystrokes(key);
        vcx.run_until_parked();
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    press(vcx, "enter");
    assert!(vcx.debug_bounds("code-viewer-remote-warning").is_some());
    press(vcx, "escape");
    assert!(
        vcx.debug_bounds("code-viewer-remote").is_some(),
        "still open"
    );
    assert_eq!(pages.made.borrow().len(), 1);
    // Return twice only takes the question back: Load is a step away.
    press(vcx, "enter");
    press(vcx, "enter");
    assert_eq!(*pages.remote.borrow(), [RemoteContent::Blocked]);
    assert!(vcx.debug_bounds("code-viewer-remote").is_some());
    press(vcx, "enter");
    vcx.update(|w, cx| w.focus_prev(cx));
    press(vcx, "enter");
    assert_eq!(pages.remote.borrow().last(), Some(&RemoteContent::Allowed));
    assert!(vcx.debug_bounds("code-viewer-remote-on").is_some());
    let on = w
        .update(vcx, |v, window, _| v.focus_state_for_tests(window))
        .unwrap();
    assert_eq!(on, "viewer", "focus left what is gone");
}

/// The warning is never cut short, not even in the narrowest window and in
/// the longest of our languages.
#[gpui::test]
fn the_remote_content_warning_fits_a_narrow_window(cx: &mut TestAppContext) {
    let _pages = fake_previews(cx);
    cx.update(|cx| {
        let ca = i18n::LocalePref::Code("ca".parse().unwrap());
        i18n::gpui::init(cx, &[parla::catalog()], ca);
    });
    let (w, _) = open_with(cx, html_file(), Ok(Vec::new()), Host::default());
    let vcx = draw(cx, w);
    let width = m::LAYOUT_WINDOW_MEDIA_MIN_WIDTH;
    vcx.simulate_resize(gpui::size(width, m::LAYOUT_WINDOW_MEDIA_MIN_HEIGHT));
    // The offer and the facts about the file share the bar.
    let offer = vcx.debug_bounds("code-viewer-remote").unwrap();
    let facts = vcx.debug_bounds("code-viewer-encoding").unwrap();
    let lines = vcx.debug_bounds("code-viewer-lines").unwrap();
    assert!(offer.right() <= facts.left(), "{offer:?} {facts:?}");
    assert!(lines.right() < width, "{lines:?}");
    click(vcx, "code-viewer-remote");
    let cancel = vcx.debug_bounds("code-viewer-remote-cancel").unwrap();
    // Room is left over, so nothing before it was squeezed.
    assert!(cancel.right() < width - m::SPACE_6, "{cancel:?}");
    // Without the room it wraps, whole, and the bar grows with it.
    let one_line = vcx.debug_bounds("code-viewer-remote-warning").unwrap();
    let (width, height) = (width / 2., m::LAYOUT_WINDOW_MEDIA_MIN_HEIGHT);
    vcx.simulate_resize(gpui::size(width, height));
    let warning = vcx.debug_bounds("code-viewer-remote-warning").unwrap();
    let cancel = vcx.debug_bounds("code-viewer-remote-cancel").unwrap();
    assert!(
        warning.size.height >= one_line.size.height * 2.,
        "{warning:?}"
    );
    assert!(warning.bottom() <= height, "{warning:?}");
    assert!(cancel.right() <= width, "{cancel:?}");
}

#[gpui::test]
fn the_copied_mark_stays_with_the_file_it_copied(cx: &mut TestAppContext) {
    let (w, _) = open_with(
        cx,
        code_file(Some("a\n"), 2),
        Ok(Vec::new()),
        Host::default(),
    );
    let vcx = draw(cx, w);
    click(vcx, "code-viewer-copy");
    assert!(vcx.debug_bounds("copy-feedback-check").is_some());
    w.update(vcx, |v, window, cx| {
        v.set_gallery(
            gallery(code_file(Some("b\n"), 2)),
            None,
            Rc::new(Host::default()),
            window,
            cx,
        )
    })
    .unwrap();
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("code-viewer-copy").is_some());
    assert!(vcx.debug_bounds("copy-feedback-check").is_none());
}

/// The viewer on a two-line file, started from `dir` with the default dark
/// theme and a theme whose `style` holds `style` waiting to be chosen.
fn open_themed(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    style: &str,
) -> (settings::ConfigPaths, WindowHandle<CodeViewer>) {
    open_themed_text(cx, dir, style, "let a = 1;\nlet b = 2;\n".into())
}

fn open_themed_text(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    style: &str,
    text: String,
) -> (settings::ConfigPaths, WindowHandle<CodeViewer>) {
    let f = code_file(Some(&text), text.len() as u64);
    open_themed_file(cx, dir, style, f)
}

fn open_themed_file(
    cx: &mut TestAppContext,
    dir: &std::path::Path,
    style: &str,
    f: FileRef,
) -> (settings::ConfigPaths, WindowHandle<CodeViewer>) {
    let paths = settings::ConfigPaths::at(dir);
    std::fs::create_dir_all(&paths.themes_dir).unwrap();
    let theme = format!(
        r#"{{ "name": "Sized", "themes": [ {{ "name": "Sized", "appearance": "dark",
             "style": {{ {style} }} }} ] }}"#
    );
    std::fs::write(paths.themes_dir.join("sized.json"), theme).unwrap();
    std::fs::write(&paths.settings, r#"{ "theme": { "mode": "dark" } }"#).unwrap();
    cx.update(|cx| parla::init_without_watcher(cx, paths.clone()));
    let w = cx.add_window(move |window, cx| {
        let host: Rc<dyn CodeHost> = Rc::new(Host::default());
        CodeViewer::new(gallery(f), None, host, window, cx)
    });
    cx.run_until_parked();
    (paths, w)
}

fn choose_sized(cx: &mut TestAppContext, paths: &settings::ConfigPaths) {
    std::fs::write(
        &paths.settings,
        r#"{ "theme": { "mode": "dark", "dark": "Sized" } }"#,
    )
    .unwrap();
    cx.update(|cx| parla::handle_change(cx, settings::ChangedFile::Settings));
    cx.run_until_parked();
}

#[gpui::test]
fn a_theme_that_changes_only_a_text_size_remeasures_the_rows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, w) = open_themed(cx, dir.path(), r#""font.size.sm": 18"#);
    click(draw(cx, w), "code-viewer-wrap");
    let before = w.read_with(cx, |v, _| v.remeasured()).unwrap();
    choose_sized(cx, &paths);
    assert_eq!(w.read_with(cx, |v, _| v.remeasured()).unwrap(), before + 1);
}

#[gpui::test]
fn code_rows_keep_their_height_at_the_smallest_text_size(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, w) = open_themed(cx, dir.path(), r#""font.size.sm": 10"#);
    choose_sized(cx, &paths);
    let row = draw(cx, w).debug_bounds("code-line-1").expect("row");
    assert_eq!(row.size.height, gpui::px(21.0));
}

#[gpui::test]
fn code_rows_grow_with_the_largest_text_size(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (paths, w) = open_themed(cx, dir.path(), r#""font.size.sm": 20"#);
    choose_sized(cx, &paths);
    let row = draw(cx, w).debug_bounds("code-line-1").expect("row");
    // 20 px times the code line height of 1.6.
    assert_eq!(row.size.height, gpui::px(32.0));
}

/// Without wrapping, a theme that changes the row height keeps the same line
/// at the top.
#[gpui::test]
fn a_size_change_keeps_the_top_line_without_wrapping(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let text: String = (1..=500).map(|i| format!("let x{i} = {i};\n")).collect();
    let (paths, w) = open_themed_text(cx, dir.path(), r#""font.size.sm": 20"#, text);
    draw(cx, w);
    w.update(cx, |v, _, cx| v.scroll_to_line_for_tests(100, cx))
        .unwrap();
    draw(cx, w);
    assert_eq!(w.read_with(cx, |v, _| v.top_line_for_tests()).unwrap(), 100);
    choose_sized(cx, &paths);
    draw(cx, w);
    assert_eq!(w.read_with(cx, |v, _| v.top_line_for_tests()).unwrap(), 100);
}

/// The status bar holds the remote content button and its own top border.
#[gpui::test]
fn the_status_bar_holds_the_remote_button_at_the_largest_small_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let _pages = fake_previews(cx);
    let (paths, w) = open_themed_file(cx, dir.path(), r#""font.size.2xs": 17"#, html_file());
    choose_sized(cx, &paths);
    let vcx = draw(cx, w);
    let bar = vcx.debug_bounds("code-viewer-status").expect("bar");
    let button = vcx.debug_bounds("code-viewer-remote").expect("button");
    assert_eq!(button.size.height, gpui::px(30.0));
    assert_eq!(bar.size.height, gpui::px(31.0));
    assert!(
        button.top() >= bar.top() + gpui::px(1.0),
        "{button:?} {bar:?}"
    );
}

//! Composer "Open in editor": the draft goes to the user's editor in a
//! private temp file and comes back when the editor finishes (or on Done);
//! Cancel keeps the original. While it is out, the composer shows a banner
//! and is read-only.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use components::external_editor::{EditorHost, Waiter};
use components::{Composer, ComposerEvent, ComposerSource, OpenInEditor, Send};
use domain::test_support::{cid, uid};
use domain::{Capabilities, ConversationId, MessageWindow, UserId};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

struct Src {
    me: UserId,
    caps: Capabilities,
}

impl ComposerSource for Src {
    fn window(&self, _: &ConversationId) -> Option<&MessageWindow> {
        None
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
}

/// What the fake host saw: each spawn's argv and file, each default-app open.
#[derive(Default)]
struct Seen {
    spawns: Vec<(Vec<String>, PathBuf)>,
    opened: Vec<PathBuf>,
}

type Shared = Arc<Mutex<Seen>>;

/// A host whose editor writes `edit` into the file and exits at once, or
/// (with `release`) waits until the test sends on the channel.
fn host(
    root: &Path,
    vars: &[(&str, &str)],
    edit: Option<&'static str>,
    release: Option<std::sync::mpsc::Receiver<()>>,
) -> (EditorHost, Shared) {
    let seen = Shared::default();
    let s = seen.clone();
    let release = Arc::new(Mutex::new(release));
    let s2 = seen.clone();
    let vars: Vec<(String, String)> = vars
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
    let h = EditorHost {
        spawn: Arc::new(move |argv: &[String], file: &Path| {
            s.lock()
                .unwrap()
                .spawns
                .push((argv.to_vec(), file.to_path_buf()));
            if let Some(text) = edit {
                std::fs::write(file, text)?;
            }
            let rx = release.lock().unwrap().take();
            let w: Waiter = Box::new(move || {
                if let Some(rx) = rx {
                    let _ = rx.recv();
                }
            });
            Ok(w)
        }),
        open: Some(Arc::new(move |file: &Path| {
            s2.lock().unwrap().opened.push(file.to_path_buf());
        })),
        var: Arc::new(move |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())),
        dir: root.to_path_buf(),
    };
    (h, seen)
}

type Events = std::rc::Rc<std::cell::RefCell<Vec<ComposerEvent>>>;

fn setup(
    cx: &mut TestAppContext,
    host: EditorHost,
) -> (Entity<Composer<Src>>, Events, &mut VisualTestContext) {
    // The editor's waiter and the file watch run on threads of their own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(host);
    });
    let src = cx.new(|_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
    });
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    let events: Events = Default::default();
    let sink = events.clone();
    vcx.update(|w, cx| {
        cx.subscribe(&view, move |_, e: &ComposerEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    (view, events, vcx)
}

fn text(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.text(cx).to_string())
}

fn editing(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> bool {
    v.read_with(vcx, |c, _| c.external_editing())
}

/// Lets the editor's waiter thread finish and its result land.
fn settle(vcx: &mut VisualTestContext, until: impl Fn(&mut VisualTestContext) -> bool) {
    for _ in 0..500 {
        vcx.run_until_parked();
        if until(vcx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the editor session did not settle");
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    vcx.run_until_parked();
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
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

#[gpui::test]
fn the_toolbar_button_round_trips_the_draft_through_the_editor(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(
        cx,
        r#"{"composer":{"external_editor":"my-editor --flag 'a b'"}}"#,
    );
    let (h, seen) = host(root.path(), &[], Some("edited *text*"), None);
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("first draft");
    click(vcx, "composer-open-in-editor");
    settle(vcx, |vcx| !editing(&v, vcx));
    assert_eq!(text(&v, vcx), "edited *text*");
    let seen = seen.lock().unwrap();
    let (argv, file) = &seen.spawns[0];
    assert_eq!(
        argv,
        &["my-editor", "--flag", "a b"],
        "split without a shell"
    );
    assert!(
        file.starts_with(root.path()),
        "the file is in the app's dir"
    );
    assert!(!file.exists(), "the temp file is deleted afterwards");
    assert!(seen.opened.is_empty());
}

#[gpui::test]
fn the_action_starts_it_too_and_the_banner_shows_while_editing(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, r#"{"composer":{"external_editor":"zed --wait"}}"#);
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host(root.path(), &[], None, Some(rx));
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("hello");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    assert!(editing(&v, vcx));
    assert!(vcx.debug_bounds("composer-external-banner").is_some());
    assert_eq!(
        v.read_with(vcx, |c, _| c.external_editor_name()),
        Some("zed".into())
    );
    // Read-only: typing does not reach the draft.
    vcx.simulate_input("XYZ");
    assert_eq!(text(&v, vcx), "hello");
    let file = seen.lock().unwrap().spawns[0].1.clone();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello");
    std::fs::write(&file, "hello from zed").unwrap();
    tx.send(()).unwrap();
    settle(vcx, |vcx| !editing(&v, vcx));
    assert_eq!(text(&v, vcx), "hello from zed");
    assert!(vcx.debug_bounds("composer-external-banner").is_none());
    assert!(!file.exists());
}

#[gpui::test]
fn cancel_keeps_the_original(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, r#"{"composer":{"external_editor":"zed --wait"}}"#);
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host(root.path(), &[], Some("changed"), Some(rx));
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("keep me");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    click(vcx, "composer-external-cancel");
    assert!(!editing(&v, vcx));
    assert_eq!(text(&v, vcx), "keep me");
    let file = seen.lock().unwrap().spawns[0].1.clone();
    assert!(!file.exists(), "cancel deletes the file");
    // The editor quitting later changes nothing.
    tx.send(()).unwrap();
    std::thread::sleep(Duration::from_millis(50));
    vcx.run_until_parked();
    assert_eq!(text(&v, vcx), "keep me");
}

#[gpui::test]
fn done_takes_the_file_before_the_editor_quits(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, r#"{"composer":{"external_editor":"zed --wait"}}"#);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, _seen) = host(root.path(), &[], Some("from the editor"), Some(rx));
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("draft");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    click(vcx, "composer-external-done");
    assert!(!editing(&v, vcx));
    assert_eq!(text(&v, vcx), "from the editor");
}

#[gpui::test]
fn without_a_gui_editor_the_default_app_is_watched(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    // A terminal editor in the environment cannot run without a terminal.
    let (h, seen) = host(root.path(), &[("VISUAL", "vim")], None, None);
    let (v, events, vcx) = setup(cx, h);
    vcx.simulate_input("watch me");
    click(vcx, "composer-open-in-editor");
    assert!(editing(&v, vcx));
    let file = {
        let seen = seen.lock().unwrap();
        assert!(seen.spawns.is_empty(), "no process is started");
        seen.opened[0].clone()
    };
    assert_eq!(v.read_with(vcx, |c, _| c.external_editor_name()), None);
    std::fs::write(&file, "saved once").unwrap();
    settle(vcx, |vcx| text(&v, vcx) == "saved once");
    assert!(editing(&v, vcx), "a save does not end the session");
    std::fs::write(&file, "saved twice").unwrap();
    settle(vcx, |vcx| text(&v, vcx) == "saved twice");
    // Send ends the watch and sends the latest text.
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert!(!editing(&v, vcx));
    assert!(!file.exists());
    assert!(events.borrow().iter().any(|e| matches!(
        e,
        ComposerEvent::Submit { body } if &*body.text == "saved twice"
    )));
}

#[cfg(unix)]
#[gpui::test]
fn a_real_editor_process_edits_the_file(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    // The file is the script's `$0`: passed as an argument, never interpolated.
    settings_with(
        cx,
        r#"{"composer":{"external_editor":"sh -c 'printf \"%s\" \"edited by sh\" > \"$0\"'"}}"#,
    );
    let mut h = EditorHost::system();
    h.dir = root.path().to_path_buf();
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("before");
    vcx.dispatch_action(OpenInEditor);
    settle(vcx, |vcx| !editing(&v, vcx));
    assert_eq!(text(&v, vcx), "edited by sh");
    assert_eq!(
        std::fs::read_dir(root.path()).unwrap().count(),
        0,
        "nothing is left in the temp dir"
    );
}

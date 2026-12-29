//! Composer "Open in editor": the draft goes to the user's editor in a
//! private temp file and comes back when the editor finishes (or on Done);
//! Cancel keeps the original. While it is out, the composer shows a banner
//! and is read-only.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use components::external_editor::{EditorHost, Waiter};
use components::{Composer, ComposerEvent, ComposerSource, OpenInEditor, Send};
use domain::test_support::{cid, uid};
use domain::{
    Capabilities, ComposedText, ConversationId, MessageId, MessageTs, MessageWindow, UserId,
};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

/// What the source was told about editors that outlived their composer:
/// (`"draft"` or `"store"`, conversation, text).
type Late = Rc<RefCell<Vec<(&'static str, ConversationId, String)>>>;

struct Src {
    me: UserId,
    caps: Capabilities,
    late: Late,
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
    fn late_editor_draft(
        &mut self,
        c: ConversationId,
        _: Option<MessageTs>,
        _: u64,
        _: ComposedText,
        text: ComposedText,
        _: &mut gpui::App,
    ) {
        self.late
            .borrow_mut()
            .push(("draft", c, text.text.to_string()));
    }
    fn late_editor_store(
        &mut self,
        c: ConversationId,
        _: Option<MessageTs>,
        _: u64,
        _: ComposedText,
        text: ComposedText,
        _: &mut gpui::Context<Self>,
    ) -> gpui::Task<()> {
        self.late
            .borrow_mut()
            .push(("store", c, text.text.to_string()));
        gpui::Task::ready(())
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
    let (v, _late, events, vcx) = setup_late(cx, host);
    (v, events, vcx)
}

fn setup_late(
    cx: &mut TestAppContext,
    host: EditorHost,
) -> (Entity<Composer<Src>>, Late, Events, &mut VisualTestContext) {
    // The editor's waiter and the file watch run on threads of their own.
    cx.executor().allow_parking();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        cx.set_global(host);
    });
    let late = Late::default();
    let l = late.clone();
    let src = cx.new(move |_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
        late: l,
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
    (view, late, events, vcx)
}

/// A host whose editors stay open until the test sends on the matching
/// channel (the first spawn takes the first receiver, and so on). They write
/// nothing: the file keeps the draft.
fn host_seq(root: &Path, releases: Vec<std::sync::mpsc::Receiver<()>>) -> (EditorHost, Shared) {
    let seen = Shared::default();
    let s = seen.clone();
    let releases = Arc::new(Mutex::new(releases));
    let h = EditorHost {
        spawn: Arc::new(move |argv: &[String], file: &Path| {
            s.lock()
                .unwrap()
                .spawns
                .push((argv.to_vec(), file.to_path_buf()));
            let mut all = releases.lock().unwrap();
            let rx = (!all.is_empty()).then(|| all.remove(0));
            let w: Waiter = Box::new(move || {
                if let Some(rx) = rx {
                    let _ = rx.recv();
                }
            });
            Ok(w)
        }),
        open: None,
        var: Arc::new(|_| None),
        dir: root.to_path_buf(),
    };
    (h, seen)
}

fn to_conversation(v: &Entity<Composer<Src>>, c: &str, vcx: &mut VisualTestContext) {
    v.update(vcx, |v, cx| v.set_conversation(cid(c), cx));
    vcx.run_until_parked();
}

/// Lets a waiter thread notice its release and the result land.
fn wait_a_little(vcx: &mut VisualTestContext) {
    std::thread::sleep(Duration::from_millis(150));
    vcx.run_until_parked();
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
    // The markers come back as a style: shown plain, sent as typed.
    assert_eq!(text(&v, vcx), "edited text");
    assert_eq!(
        &*v.read_with(vcx, |c, cx| c.composed(cx)).text,
        "edited *text*"
    );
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
    let mut h = EditorHost::system().expect("the native build has a cache or temp folder");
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

const ZED: &str = r#"{"composer":{"external_editor":"zed --wait"}}"#;

/// An editor of a draft that was left must never end the session of a newer
/// editor on the same composer.
#[gpui::test]
fn an_old_editors_exit_does_not_end_a_newer_session(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (tx1, rx1) = std::sync::mpsc::channel();
    let (tx2, rx2) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx1, rx2]);
    let (v, _late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("one");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    assert!(editing(&v, vcx));
    to_conversation(&v, "C2", vcx);
    assert!(!editing(&v, vcx), "the first editor is detached");
    v.update(vcx, |c, cx| c.set_text("two".into(), cx));
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    assert!(editing(&v, vcx));
    let second = seen.lock().unwrap().spawns[1].1.clone();
    // The first editor exits.
    tx1.send(()).unwrap();
    wait_a_little(vcx);
    assert!(editing(&v, vcx), "the newer session is intact");
    assert!(second.exists());
    assert_eq!(text(&v, vcx), "two");
    tx2.send(()).unwrap();
    settle(vcx, |vcx| !editing(&v, vcx));
}

#[gpui::test]
fn draft_text_is_the_file_when_the_editor_changed_it_and_reads_only(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host(root.path(), &[], Some("from the editor"), Some(rx));
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("draft");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let t = v.read_with(vcx, |c, cx| c.draft_text(cx));
    assert_eq!(&*t.text, "from the editor");
    assert!(editing(&v, vcx), "reading does not end the session");
    assert!(seen.lock().unwrap().spawns[0].1.exists());
}

/// The file still holds what was written to it: the composer's text is the
/// draft, even when it was emptied meanwhile (a draft deleted elsewhere).
#[gpui::test]
fn draft_text_is_the_composer_when_the_file_is_unchanged(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, _seen) = host(root.path(), &[], None, Some(rx));
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("keep");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let t = v.read_with(vcx, |c, cx| c.draft_text(cx));
    assert_eq!(&*t.text, "keep");
    v.update(vcx, |c, cx| c.set_composed(&ComposedText::plain(""), cx));
    let t = v.read_with(vcx, |c, cx| c.draft_text(cx));
    assert_eq!(&*t.text, "", "the deleted draft stays deleted");
}

/// A deleted draft is not brought back by an editor that never changed it.
#[gpui::test]
fn an_unchanged_file_does_not_revive_a_deleted_draft(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, _seen) = host(root.path(), &[], None, Some(rx));
    let (v, late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("keep");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    v.update(vcx, |c, cx| c.set_composed(&ComposedText::plain(""), cx));
    to_conversation(&v, "C2", vcx);
    tx.send(()).unwrap();
    wait_a_little(vcx);
    assert!(late.borrow().is_empty());
}

#[gpui::test]
fn the_editors_late_text_goes_to_the_source_for_its_own_draft(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    let (v, late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("one");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    to_conversation(&v, "C2", vcx);
    let file = seen.lock().unwrap().spawns[0].1.clone();
    std::fs::write(&file, "final").unwrap();
    tx.send(()).unwrap();
    settle(vcx, |_| !late.borrow().is_empty());
    assert_eq!(
        late.borrow().as_slice(),
        [("draft", cid("C1"), "final".to_string())]
    );
    assert!(!file.exists(), "the file goes with the session");
}

/// Quit with the editor still open: the file is read once and stored.
#[gpui::test]
fn quitting_stores_what_a_detached_editor_saved(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    let (v, late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("one");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    to_conversation(&v, "C2", vcx);
    let file = seen.lock().unwrap().spawns[0].1.clone();
    std::fs::write(&file, "saved before quit").unwrap();
    cx.quit();
    assert_eq!(
        late.borrow().as_slice(),
        [("store", cid("C1"), "saved before quit".to_string())]
    );
}

/// The session ending (sign-out, account removal) drops the detached editor's
/// result and removes the file without waiting for the editor.
#[gpui::test]
fn an_ended_session_drops_the_detached_result_and_the_file(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    cx.executor().allow_parking();
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    cx.update(|cx| cx.set_global(h));
    let late = Late::default();
    let l = late.clone();
    let src = cx.new(move |_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
        late: l,
    });
    let composer = cx.new({
        let src = src.clone();
        move |cx| Composer::new(src, cid("C1"), cx)
    });
    composer.update(cx, |c, cx| {
        c.set_text("one".into(), cx);
        c.open_in_editor(cx);
    });
    cx.run_until_parked();
    composer.update(cx, |c, cx| c.set_conversation(cid("C2"), cx));
    cx.run_until_parked();
    let file = seen.lock().unwrap().spawns[0].1.clone();
    assert!(file.exists(), "kept while the session lives");
    std::fs::write(&file, "late").unwrap();
    drop(composer);
    drop(src);
    // Dropped entities are released on the next app update.
    cx.update(|_| {});
    cx.run_until_parked();
    assert!(!file.exists(), "the ended session removed the file");
    tx.send(()).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    cx.run_until_parked();
    assert!(late.borrow().is_empty());
}

/// Editing a message has no draft to return to: leaving drops the editor.
#[gpui::test]
fn leaving_while_editing_a_message_drops_the_editor_session(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    let (v, late, _ev, vcx) = setup_late(cx, h);
    v.update(vcx, |c, cx| {
        c.begin_edit(
            MessageId {
                conversation: cid("C1"),
                ts: MessageTs("1.000000".into()),
            },
            "original".into(),
            cx,
        )
    });
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    assert!(editing(&v, vcx));
    let file = seen.lock().unwrap().spawns[0].1.clone();
    std::fs::write(&file, "edited").unwrap();
    to_conversation(&v, "C2", vcx);
    assert!(!editing(&v, vcx));
    assert!(!file.exists(), "dropped, not kept for a late result");
    tx.send(()).unwrap();
    wait_a_little(vcx);
    assert!(late.borrow().is_empty());
}

#[gpui::test]
fn a_late_edit_is_taken_only_by_a_composer_still_showing_the_baseline(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (h, _seen) = host(root.path(), &[], None, None);
    let (v, _ev, vcx) = setup(cx, h);
    vcx.simulate_input("base");
    let base = ComposedText::plain("base");
    let late = ComposedText::plain("late");
    let taken = v.update(vcx, |c, cx| c.take_late_edit(&base, &late, cx));
    assert!(taken);
    assert_eq!(text(&v, vcx), "late");
    // Newer text wins.
    v.update(vcx, |c, cx| c.set_text("typed".into(), cx));
    let taken = v.update(vcx, |c, cx| c.take_late_edit(&base, &late, cx));
    assert!(!taken);
    assert_eq!(text(&v, vcx), "typed");
}

/// The editor reverts the file to the original after the composer let go of a
/// session whose file had already changed: the revert is the editor's result.
#[gpui::test]
fn an_editor_reverting_to_the_original_is_still_its_result(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    let (v, late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("one");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let file = seen.lock().unwrap().spawns[0].1.clone();
    std::fs::write(&file, "changed").unwrap();
    to_conversation(&v, "C2", vcx);
    std::fs::write(&file, "one").unwrap();
    tx.send(()).unwrap();
    settle(vcx, |_| !late.borrow().is_empty());
    assert_eq!(
        late.borrow().as_slice(),
        [("draft", cid("C1"), "one".to_string())]
    );
}

/// The same revert at quit.
#[gpui::test]
fn quitting_after_the_editor_reverted_to_the_original_stores_it(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    let (v, late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("one");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let file = seen.lock().unwrap().spawns[0].1.clone();
    std::fs::write(&file, "changed").unwrap();
    to_conversation(&v, "C2", vcx);
    std::fs::write(&file, "one").unwrap();
    cx.quit();
    assert_eq!(
        late.borrow().as_slice(),
        [("store", cid("C1"), "one".to_string())]
    );
}

/// A late result that arrives while another editor holds the composer waits
/// for it: cancelling leaves the baseline, so the result is taken.
#[gpui::test]
fn a_late_result_waits_for_another_editor_and_is_taken_on_cancel(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, _seen) = host_seq(root.path(), vec![rx]);
    let (v, _late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("base");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let base = ComposedText::plain("base");
    let result = ComposedText::plain("late");
    assert!(!v.update(vcx, |c, cx| c.take_late_edit(&base, &result, cx)));
    assert!(editing(&v, vcx));
    v.update(vcx, |c, cx| c.finish_external(false, cx));
    assert_eq!(text(&v, vcx), "late");
}

/// Another device changing the draft does not drop a pending late result.
#[gpui::test]
fn a_remote_draft_change_leaves_a_pending_late_result_alone(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, _seen) = host_seq(root.path(), vec![rx]);
    let (v, _late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("base");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let base = ComposedText::plain("base");
    let result = ComposedText::plain("late");
    assert!(!v.update(vcx, |c, cx| c.take_late_edit(&base, &result, cx)));
    let remote = ComposedText::plain("from phone");
    assert!(!v.update(vcx, |c, cx| c.take_remote_edit(&base, &remote, cx)));
    v.update(vcx, |c, cx| c.finish_external(false, cx));
    assert_eq!(text(&v, vcx), "late");
}

/// ... and dropped when the other editor's text is newer.
#[gpui::test]
fn a_pending_late_result_loses_to_the_other_editors_text(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (_tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    let (v, _late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("base");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let base = ComposedText::plain("base");
    let result = ComposedText::plain("late");
    v.update(vcx, |c, cx| c.take_late_edit(&base, &result, cx));
    let file = seen.lock().unwrap().spawns[0].1.clone();
    std::fs::write(&file, "newer").unwrap();
    v.update(vcx, |c, cx| c.finish_external(true, cx));
    assert_eq!(text(&v, vcx), "newer");
}

/// A blank baseline (whitespace only) matches a blank composer.
#[gpui::test]
fn a_whitespace_baseline_matches_a_blank_composer(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (h, _seen) = host(root.path(), &[], None, None);
    let (v, _ev, vcx) = setup(cx, h);
    let base = ComposedText::plain("  ");
    let late = ComposedText::plain("late");
    assert!(v.update(vcx, |c, cx| c.take_late_edit(&base, &late, cx)));
    assert_eq!(text(&v, vcx), "late");
}

/// Deleting the draft ends the editor session: nothing stores it again.
#[gpui::test]
fn discarding_the_draft_ends_the_editor_session(cx: &mut TestAppContext) {
    let root = tempfile::tempdir().unwrap();
    settings_with(cx, ZED);
    let (tx, rx) = std::sync::mpsc::channel();
    let (h, seen) = host_seq(root.path(), vec![rx]);
    let (v, late, _ev, vcx) = setup_late(cx, h);
    vcx.simulate_input("one");
    vcx.dispatch_action(OpenInEditor);
    vcx.run_until_parked();
    let file = seen.lock().unwrap().spawns[0].1.clone();
    std::fs::write(&file, "edited").unwrap();
    v.update(vcx, |c, cx| c.discard_draft(cx));
    assert!(!editing(&v, vcx));
    assert_eq!(text(&v, vcx), "");
    assert!(!file.exists());
    tx.send(()).unwrap();
    wait_a_little(vcx);
    assert_eq!(text(&v, vcx), "");
    assert!(late.borrow().is_empty());
}

#[gpui::test]
fn without_an_editor_host_there_is_no_button_and_no_editor_starts(cx: &mut TestAppContext) {
    // The browser app: no filesystem to write the draft to.
    let root = tempfile::tempdir().unwrap();
    let (h, seen) = host(root.path(), &[], Some("edited"), None);
    let (v, _ev, vcx) = setup(cx, h);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-open-in-editor").is_some());
    vcx.update(|_, cx| {
        use components::external_editor::{EditorHost, NoEditorHost, available, host};
        assert!(available(cx) && host(cx).is_some());
        cx.remove_global::<EditorHost>();
        assert_eq!(available(cx), host(cx).is_some(), "the system's host");
        cx.set_global(NoEditorHost);
        assert!(!available(cx) && host(cx).is_none());
    });
    vcx.simulate_input("draft");
    vcx.run_until_parked();
    assert!(
        vcx.debug_bounds("composer-open-in-editor").is_none(),
        "a dead button is not drawn"
    );
    v.update(vcx, |c, cx| c.open_in_editor(cx));
    vcx.run_until_parked();
    assert!(!editing(&v, vcx));
    assert!(seen.lock().unwrap().spawns.is_empty());
    assert_eq!(text(&v, vcx), "draft");
}

#[test]
fn the_editor_folder_never_asks_for_a_temp_dir_it_does_not_have() {
    use components::external_editor::editor_dir_in;
    use std::path::PathBuf;
    assert_eq!(editor_dir_in(None, None), None);
    let boom: &dyn Fn() -> PathBuf = &|| panic!("temp_dir is only the fallback");
    assert_eq!(
        editor_dir_in(Some(PathBuf::from("/c")), Some(boom)),
        Some(PathBuf::from("/c/parla/editor"))
    );
    let temp: &dyn Fn() -> PathBuf = &|| PathBuf::from("/t");
    assert_eq!(
        editor_dir_in(None, Some(temp)),
        Some(PathBuf::from("/t/parla/editor"))
    );
}

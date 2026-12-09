//! Attaching files in the browser app: files picked, dropped or pasted are
//! staged in memory as chips on the composer and sent with the message through
//! the provider's upload. The browser glue (file input, drag and drop,
//! clipboard) sits behind `FileChooser` and `PickedFile`, so the logic runs on
//! the host.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use components::{ComposerSource, FileNotice, StagedState, TimelineSource};
use domain::test_support::{Call, FakeProvider, Op, cid, conv, member, msg, uid};
use domain::{Capabilities, ChatProvider, ProviderError, ProviderEvent, UploadSource};
use futures::channel::oneshot;
use futures::future::LocalBoxFuture;
use gpui::{AppContext as _, Entity, Focusable as _, Modifiers, TestAppContext, VisualTestContext};
use i18n::LocalizedText;
use parla_web::attach::{FileChooser, MAX_STAGED, MAX_STAGED_BYTES, PickedFile};
use parla_web::{Route, Shell, WebSession};

/// Hands out what the test queued, as the browser's chooser would after the
/// user picked.
#[derive(Default)]
struct ScriptedChooser {
    next: RefCell<Vec<PickedFile>>,
    opened: Cell<usize>,
    /// When set, the next pick waits for the user (the test) to answer.
    later: RefCell<Option<oneshot::Receiver<Vec<PickedFile>>>>,
    released: Cell<usize>,
}

impl FileChooser for ScriptedChooser {
    fn choose(&self) -> LocalBoxFuture<'static, Vec<PickedFile>> {
        self.opened.set(self.opened.get() + 1);
        if let Some(rx) = self.later.borrow_mut().take() {
            return Box::pin(async move { rx.await.unwrap_or_default() });
        }
        let files = std::mem::take(&mut *self.next.borrow_mut());
        Box::pin(async move { files })
    }

    fn release(&self) {
        self.released.set(self.released.get() + 1);
    }
}

struct World {
    shell: Entity<Shell>,
    session: Entity<WebSession>,
    fake: Arc<FakeProvider>,
    chooser: Rc<ScriptedChooser>,
}

fn world(cx: &mut TestAppContext, files: bool) -> (World, &mut VisualTestContext) {
    let caps = Capabilities {
        files,
        ..Capabilities::default()
    };
    world_caps(cx, caps, false)
}

/// `threads`: the first message has a reply, so a thread can be opened.
fn world_caps(
    cx: &mut TestAppContext,
    caps: Capabilities,
    threads: bool,
) -> (World, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
        i18n::gpui::add_catalog(cx, parla_web::catalog());
    });
    let p = FakeProvider::new("w1", uid("u1")).with_capabilities(caps);
    p.add_member(member("u1", "Ana"));
    p.add_conversation(conv("c1", "general"));
    p.add_conversation(conv("c2", "random"));
    let mut root = msg("c1", "1.000001", "hello");
    if threads {
        root.reply_count = 1;
        root.latest_reply = Some(ts("1.000002"));
        root.reply_users = Arc::from(vec![uid("u1")]);
    }
    let mut msgs = vec![root];
    if threads {
        let mut reply = msg("c1", "1.000002", "a reply");
        reply.thread_root = Some(ts("1.000001"));
        msgs.push(reply);
    }
    p.add_messages(&cid("c1"), msgs);
    let fake = Arc::new(p);
    let provider: Arc<dyn ChatProvider> = fake.clone();
    let chooser = Rc::new(ScriptedChooser::default());
    let ch = chooser.clone();
    let session = cx.new(|cx| {
        let mut s = WebSession::start(provider, cx);
        s.set_file_chooser(ch);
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
    cx.draw(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        gpui::size(gpui::px(1400.), gpui::px(800.)),
        |_, _| gpui::div(),
    );
    (
        World {
            shell,
            session,
            fake,
            chooser,
        },
        cx,
    )
}

fn ts(t: &str) -> domain::MessageTs {
    domain::MessageTs(Arc::from(t))
}

fn file(name: &str, bytes: &[u8]) -> PickedFile {
    PickedFile::from_bytes(name, "text/plain", bytes.to_vec())
}

fn stage(w: &World, cx: &mut VisualTestContext, files: Vec<PickedFile>) {
    w.session
        .update(cx, |s, cx| s.stage_files(cid("c1"), None, files, cx));
    cx.run_until_parked();
}

fn staged(w: &World, cx: &VisualTestContext) -> Vec<components::StagedFile> {
    w.session
        .read_with(cx, |s, _| ComposerSource::staged(s, &cid("c1"), None))
}

fn notice(w: &World, cx: &VisualTestContext) -> Option<FileNotice> {
    w.session
        .read_with(cx, |s, _| TimelineSource::file_notice(s))
}

fn notice_id(w: &World, cx: &VisualTestContext) -> Option<String> {
    match notice(w, cx) {
        Some(FileNotice::Error(LocalizedText { id, .. })) => Some(id.to_string()),
        _ => None,
    }
}

fn uploads(w: &World) -> Vec<Call> {
    w.fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, Call::Upload { .. }))
        .collect()
}

#[gpui::test]
fn staging_bytes_shows_a_ready_chip(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("notes.txt", b"hello")]);
    let chips = staged(&w, cx);
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].name.as_ref(), "notes.txt");
    assert_eq!(chips[0].size, 5);
    assert_eq!(chips[0].state, StagedState::Ready);
    assert!(chips[0].thumb.is_none());
    // Nothing leaves the browser before Send.
    assert!(uploads(&w).is_empty());
}

#[gpui::test]
fn a_file_over_the_limit_is_refused_before_any_byte_is_read(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.session.update(cx, |s, _| s.set_file_limit(10));
    let read = Rc::new(Cell::new(false));
    let r = read.clone();
    let big = PickedFile::new("big.bin", "", 11, move || {
        r.set(true);
        Box::pin(async { Ok(vec![0u8; 11]) })
    });
    stage(&w, cx, vec![big]);
    assert!(!read.get(), "the size is checked before the bytes are read");
    assert!(staged(&w, cx).is_empty());
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-too-large"));
}

#[gpui::test]
fn bytes_that_turn_out_over_the_limit_are_dropped(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.session.update(cx, |s, _| s.set_file_limit(10));
    // The file claims to be small and is not.
    let liar = PickedFile::new("liar.bin", "", 5, || Box::pin(async { Ok(vec![0u8; 50]) }));
    stage(&w, cx, vec![liar]);
    assert!(staged(&w, cx).is_empty());
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-too-large"));
}

#[gpui::test]
fn a_failed_read_leaves_no_chip_and_says_so(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let bad = PickedFile::new("gone.txt", "", 4, || {
        Box::pin(async { Err("not readable".to_string()) })
    });
    stage(&w, cx, vec![bad]);
    assert!(staged(&w, cx).is_empty());
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-read-failed"));
}

#[gpui::test]
fn the_number_of_staged_files_is_capped(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let many: Vec<PickedFile> = (0..MAX_STAGED + 2)
        .map(|i| file(&format!("f{i}.txt"), b"x"))
        .collect();
    stage(&w, cx, many);
    assert_eq!(staged(&w, cx).len(), MAX_STAGED);
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-too-many"));
}

#[gpui::test]
fn the_bytes_held_are_capped(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let part = MAX_STAGED_BYTES / 2 + 1;
    let a = PickedFile::new("a.bin", "", part, move || {
        Box::pin(async move { Ok(vec![0u8; part as usize]) })
    });
    let b = PickedFile::new("b.bin", "", part, move || {
        Box::pin(async move { Ok(vec![0u8; part as usize]) })
    });
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    stage(&w, cx, vec![a, b]);
    let names: Vec<_> = staged(&w, cx).iter().map(|f| f.name.to_string()).collect();
    assert_eq!(names, vec!["a.bin"]);
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-too-much"));
}

#[gpui::test]
fn removing_a_chip_drops_the_file(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a"), file("b.txt", b"b")]);
    let id = staged(&w, cx)[0].id;
    w.session.update(cx, |s, cx| {
        ComposerSource::unstage(s, cid("c1"), None, id, cx)
    });
    let left: Vec<_> = staged(&w, cx).iter().map(|f| f.name.to_string()).collect();
    assert_eq!(left, vec!["b.txt"]);
}

#[gpui::test]
fn a_file_is_cleaned_to_a_safe_name_and_type(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(
        &w,
        cx,
        vec![PickedFile::from_bytes(
            "../../etc/pass\u{202e}wd",
            "",
            vec![1],
        )],
    );
    w.session.update(cx, |s, cx| {
        ComposerSource::send_staged(s, cid("c1"), None, None, cx)
    });
    cx.run_until_parked();
    let Some(Call::Upload { files, .. }) = uploads(&w).pop() else {
        panic!("no upload")
    };
    assert_eq!(files[0].name.as_ref(), "passwd");
    assert_eq!(files[0].mime.as_ref(), "application/octet-stream");
}

#[gpui::test]
fn send_uploads_the_bytes_with_the_text_and_clears_the_chips(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("notes.txt", b"hello")]);
    w.session.update(cx, |s, cx| {
        ComposerSource::send_staged(s, cid("c1"), None, Some("see this".into()), cx)
    });
    cx.run_until_parked();
    let calls = uploads(&w);
    assert_eq!(calls.len(), 1);
    let Call::Upload {
        conversation,
        thread,
        files,
        text,
        ..
    } = &calls[0]
    else {
        unreachable!()
    };
    assert_eq!(conversation, &cid("c1"));
    assert!(thread.is_none());
    assert_eq!(text.as_deref(), Some("see this"));
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name.as_ref(), "notes.txt");
    assert_eq!(files[0].mime.as_ref(), "text/plain");
    assert_eq!(files[0].size, 5);
    assert!(matches!(&files[0].source, UploadSource::Bytes(b) if &b[..] == b"hello"));
    assert!(staged(&w, cx).is_empty(), "the bytes are dropped once sent");
}

#[gpui::test]
fn a_failed_upload_keeps_the_file_and_retry_sends_it_again(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    w.fake
        .fail_next(Op::Upload, ProviderError::Network("down".into()));
    w.session.update(cx, |s, cx| {
        ComposerSource::send_staged(s, cid("c1"), None, Some("hi".into()), cx)
    });
    cx.run_until_parked();
    let chips = staged(&w, cx);
    assert_eq!(chips.len(), 1);
    assert!(matches!(chips[0].state, StagedState::Failed(_)));
    let id = chips[0].id;
    w.session.update(cx, |s, cx| {
        ComposerSource::retry_staged(s, cid("c1"), None, id, cx)
    });
    cx.run_until_parked();
    assert_eq!(uploads(&w).len(), 1);
    assert!(staged(&w, cx).is_empty());
}

#[gpui::test]
fn leaving_the_conversation_drops_its_files(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    w.session.update(cx, |s, cx| s.open(cid("c1"), cx));
    assert_eq!(
        staged(&w, cx).len(),
        1,
        "opening the same conversation keeps them"
    );
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    assert!(staged(&w, cx).is_empty());
}

#[gpui::test]
fn signing_out_drops_the_files(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    drop(w.session.update(cx, |s, cx| s.teardown(cx)));
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty());
    // Nothing can be staged afterwards.
    stage(&w, cx, vec![file("b.txt", b"b")]);
    assert!(staged(&w, cx).is_empty());
}

#[gpui::test]
fn without_the_files_capability_nothing_is_offered(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, false);
    assert!(
        !w.session
            .read_with(cx, |s, _| ComposerSource::picks_files(s))
    );
    stage(&w, cx, vec![file("a.txt", b"a")]);
    assert!(staged(&w, cx).is_empty());
    assert!(
        cx.debug_bounds("composer-attach").is_none(),
        "no attach button"
    );
    // A drop on the window is ignored too.
    w.shell
        .update(cx, |s, cx| s.attach_files(vec![file("b.txt", b"b")], cx));
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty());
}

#[gpui::test]
fn the_attach_button_opens_the_chooser_and_stages_what_is_picked(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let b = cx
        .debug_bounds("composer-attach")
        .expect("the attach button is drawn");
    *w.chooser.next.borrow_mut() = vec![file("pick.txt", b"p")];
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(w.chooser.opened.get(), 1);
    let names: Vec<_> = staged(&w, cx).iter().map(|f| f.name.to_string()).collect();
    assert_eq!(names, vec!["pick.txt"]);
}

#[gpui::test]
fn dropped_or_pasted_files_go_to_the_open_conversation(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.shell
        .update(cx, |s, cx| s.attach_files(vec![file("drop.txt", b"d")], cx));
    cx.run_until_parked();
    assert_eq!(staged(&w, cx).len(), 1);
}

#[gpui::test]
fn enter_sends_the_staged_files_with_the_typed_text(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.session.update(cx, |s, cx| s.open(cid("c1"), cx));
    stage(&w, cx, vec![file("a.txt", b"a")]);
    cx.simulate_input("look");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let calls = uploads(&w);
    assert_eq!(calls.len(), 1);
    let Call::Upload { text, .. } = &calls[0] else {
        unreachable!()
    };
    assert_eq!(text.as_deref(), Some("look"));
    let _ = &w.shell;
}

// ---- review round ----

fn texts_of(w: &World, cx: &VisualTestContext, c: &str) -> Vec<String> {
    w.session.read_with(cx, |s, _| {
        s.state()
            .windows
            .get(&cid(c))
            .map(|w| w.messages().iter().map(|m| m.text.to_string()).collect())
            .unwrap_or_default()
    })
}

/// A file whose bytes arrive when the test says so.
fn gated(name: &str, bytes: &[u8]) -> (PickedFile, oneshot::Sender<()>) {
    let (tx, rx) = oneshot::channel();
    let bytes = bytes.to_vec();
    let size = bytes.len() as u64;
    let f = PickedFile::new(name, "text/plain", size, move || {
        Box::pin(async move {
            rx.await.ok();
            Ok(bytes)
        })
    });
    (f, tx)
}

fn send(w: &World, cx: &mut VisualTestContext, text: Option<&str>) {
    let text = text.map(str::to_owned);
    w.session.update(cx, |s, cx| {
        ComposerSource::send_staged(s, cid("c1"), None, text, cx)
    });
    cx.run_until_parked();
}

fn staged_on(
    w: &World,
    cx: &VisualTestContext,
    thread: Option<&str>,
) -> Vec<components::StagedFile> {
    let t = thread.map(ts);
    w.session
        .read_with(cx, |s, _| ComposerSource::staged(s, &cid("c1"), t.as_ref()))
}

fn composer_text(w: &World, cx: &VisualTestContext) -> String {
    let c = w.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    c.read_with(cx, |c, cx| c.text(cx).to_string())
}

fn open_thread(w: &World, cx: &mut VisualTestContext) {
    let b = cx
        .debug_bounds("thread-open-1.000001")
        .expect("the reply count is drawn");
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(w.shell.read_with(cx, |s, _| s.thread_panel().is_some()));
}

fn files_threads() -> Capabilities {
    Capabilities {
        files: true,
        threads: true,
        ..Capabilities::default()
    }
}

#[gpui::test]
fn an_upload_in_flight_survives_leaving_the_conversation(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.fake.hold(Op::Upload);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    send(&w, cx, Some("the comment"));
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    w.fake.release();
    cx.run_until_parked();
    assert!(
        texts_of(&w, cx, "c1").contains(&"the comment".to_string()),
        "the message the upload made reached its conversation"
    );
    assert!(staged_on(&w, cx, None).is_empty());
}

#[gpui::test]
fn an_upload_that_fails_after_leaving_says_so(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.fake.hold(Op::Upload);
    w.fake
        .fail_next(Op::Upload, ProviderError::Network("down".into()));
    stage(&w, cx, vec![file("a.txt", b"a")]);
    send(&w, cx, Some("the comment"));
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    w.fake.release();
    cx.run_until_parked();
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-lost"));
    assert!(staged_on(&w, cx, None).is_empty());
}

#[gpui::test]
fn files_still_reading_are_dropped_when_leaving(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let (f, go) = gated("slow.txt", b"slow");
    stage(&w, cx, vec![f]);
    assert_eq!(staged(&w, cx).len(), 1);
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    go.send(()).ok();
    cx.run_until_parked();
    w.session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty(), "a late read adds nothing back");
}

#[gpui::test]
fn a_chip_removed_while_its_file_is_read_stays_removed(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let (f, go) = gated("slow.txt", b"slow");
    stage(&w, cx, vec![f]);
    let id = staged(&w, cx)[0].id;
    w.session.update(cx, |s, cx| {
        ComposerSource::unstage(s, cid("c1"), None, id, cx)
    });
    go.send(()).ok();
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty());
    assert!(notice(&w, cx).is_none());
    // Its room is free again.
    stage(&w, cx, vec![file("b.txt", b"b")]);
    assert_eq!(staged(&w, cx).len(), 1);
}

#[gpui::test]
fn send_waits_for_a_file_still_being_read(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let (f, go) = gated("slow.txt", b"slow");
    stage(&w, cx, vec![f]);
    cx.simulate_input("look");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        uploads(&w).is_empty(),
        "nothing goes out before the read ends"
    );
    assert_eq!(composer_text(&w, cx), "look", "the text stays");
    go.send(()).ok();
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(uploads(&w).len(), 1);
}

#[gpui::test]
fn signing_out_during_an_upload_drops_the_files_and_the_send(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.fake.hold(Op::Upload);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    send(&w, cx, Some("the comment"));
    assert_eq!(staged(&w, cx).len(), 1, "going out");
    drop(w.session.update(cx, |s, cx| s.teardown(cx)));
    w.fake.release();
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty());
    assert!(!texts_of(&w, cx, "c1").contains(&"the comment".to_string()));
    assert!(w.chooser.released.get() >= 1, "the page's file input goes");
}

#[gpui::test]
fn cancelling_an_upload_keeps_the_file_and_retry_reuses_the_send_id(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.fake.hold(Op::Upload);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    send(&w, cx, Some("the comment"));
    let id = staged(&w, cx)[0].id;
    w.session.update(cx, |s, cx| {
        ComposerSource::cancel_staged(s, cid("c1"), None, id, cx)
    });
    cx.run_until_parked();
    assert_eq!(staged(&w, cx)[0].state, StagedState::Cancelled);
    w.fake.release();
    cx.run_until_parked();
    assert!(
        !texts_of(&w, cx, "c1").contains(&"the comment".to_string()),
        "a cancelled send is not shown as sent"
    );
    w.session.update(cx, |s, cx| {
        ComposerSource::retry_staged(s, cid("c1"), None, id, cx)
    });
    cx.run_until_parked();
    let ids: Vec<_> = uploads(&w)
        .into_iter()
        .map(|c| match c {
            Call::Upload { id, text, .. } => (id, text),
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0].0, ids[1].0, "a retry is the same send");
    assert_eq!(ids[1].1.as_deref(), Some("the comment"));
}

#[gpui::test]
fn an_offline_send_keeps_the_text_and_the_chips(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    w.fake.push_event(ProviderEvent::Disconnected);
    cx.run_until_parked();
    cx.simulate_input("look");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(uploads(&w).is_empty());
    assert_eq!(composer_text(&w, cx), "look");
    let chips = staged(&w, cx);
    assert_eq!(chips.len(), 1);
    assert_eq!(chips[0].state, StagedState::Ready);
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-offline"));
}

#[gpui::test]
fn a_failed_upload_resends_the_comment_on_retry(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    w.fake
        .fail_next(Op::Upload, ProviderError::Network("down".into()));
    send(&w, cx, Some("the comment"));
    let id = staged(&w, cx)[0].id;
    w.session.update(cx, |s, cx| {
        ComposerSource::retry_staged(s, cid("c1"), None, id, cx)
    });
    cx.run_until_parked();
    let Some(Call::Upload { text, .. }) = uploads(&w).pop() else {
        panic!("no upload")
    };
    assert_eq!(text.as_deref(), Some("the comment"));
}

#[gpui::test]
fn the_bytes_are_freed_when_a_send_ends_or_a_chip_goes(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    // Held: the provider has seen the bytes and the session still has them.
    w.fake.hold(Op::Upload);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    send(&w, cx, None);
    let weak = |w: &World| match uploads(w).pop() {
        Some(Call::Upload { files, .. }) => match &files[0].source {
            UploadSource::Bytes(b) => Arc::downgrade(b),
            _ => panic!("not bytes"),
        },
        _ => panic!("no upload"),
    };
    let held = weak(&w);
    let id = staged(&w, cx)[0].id;
    w.session.update(cx, |s, cx| {
        ComposerSource::unstage(s, cid("c1"), None, id, cx)
    });
    cx.run_until_parked();
    // Only the fake's own record is left.
    assert_eq!(held.strong_count(), 1, "removing the chip freed its bytes");
    // And after a send that succeeds.
    w.fake.release();
    stage(&w, cx, vec![file("b.txt", b"b")]);
    send(&w, cx, None);
    let done = weak(&w);
    assert!(staged(&w, cx).is_empty());
    assert_eq!(done.strong_count(), 1, "a sent file is not kept");
}

#[gpui::test]
fn the_cap_on_bytes_is_shared_by_all_drafts(cx: &mut TestAppContext) {
    let (w, cx) = world_caps(cx, files_threads(), true);
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    open_thread(&w, cx);
    let part = MAX_STAGED_BYTES / 2 + 1;
    // Read never ends: only the declared size counts, nothing is allocated.
    let held = |n: &str| PickedFile::new(n, "", part, || Box::pin(std::future::pending()));
    w.session.update(cx, |s, cx| {
        s.stage_files(cid("c1"), None, vec![held("a.bin")], cx);
        s.stage_files(cid("c1"), Some(ts("1.000001")), vec![held("b.bin")], cx);
    });
    cx.run_until_parked();
    assert_eq!(staged_on(&w, cx, None).len(), 1);
    assert!(staged_on(&w, cx, Some("1.000001")).is_empty());
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-too-much"));
}

#[gpui::test]
fn a_drop_goes_to_the_composer_that_has_the_keyboard(cx: &mut TestAppContext) {
    let (w, cx) = world_caps(cx, files_threads(), true);
    open_thread(&w, cx);
    w.shell
        .update(cx, |s, cx| s.attach_files(vec![file("t.txt", b"t")], cx));
    cx.run_until_parked();
    assert_eq!(staged_on(&w, cx, Some("1.000001")).len(), 1);
    assert!(staged_on(&w, cx, None).is_empty());
    // The conversation's composer takes the keyboard back.
    let c = w.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    let h = c.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|win, cx| win.focus(&h, cx));
    cx.run_until_parked();
    w.shell
        .update(cx, |s, cx| s.attach_files(vec![file("m.txt", b"m")], cx));
    cx.run_until_parked();
    assert_eq!(staged_on(&w, cx, None).len(), 1);
    assert_eq!(staged_on(&w, cx, Some("1.000001")).len(), 1);
}

#[gpui::test]
fn files_staged_on_a_thread_are_dropped_when_it_closes(cx: &mut TestAppContext) {
    let (w, cx) = world_caps(cx, files_threads(), true);
    open_thread(&w, cx);
    w.shell
        .update(cx, |s, cx| s.attach_files(vec![file("t.txt", b"t")], cx));
    cx.run_until_parked();
    assert_eq!(staged_on(&w, cx, Some("1.000001")).len(), 1);
    let b = cx.debug_bounds("thread-close").expect("close button");
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(staged_on(&w, cx, Some("1.000001")).is_empty());
}

#[gpui::test]
fn a_pick_that_answers_after_leaving_is_dropped(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let (tx, rx) = oneshot::channel();
    *w.chooser.later.borrow_mut() = Some(rx);
    let b = cx.debug_bounds("composer-attach").expect("attach button");
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    tx.send(vec![file("late.txt", b"x")]).ok();
    cx.run_until_parked();
    assert!(staged_on(&w, cx, None).is_empty());
    w.session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert!(staged_on(&w, cx, None).is_empty());
}

#[gpui::test]
fn send_later_is_refused_while_files_are_staged_and_keeps_the_text(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    cx.simulate_input("later please");
    cx.run_until_parked();
    let b = cx
        .debug_bounds("composer-send-later")
        .expect("the Send later control is drawn");
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    let c = w.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    assert!(!c.read_with(cx, |c, _| c.send_later_open()));
    assert_eq!(composer_text(&w, cx), "later please");
    let said = cx.update(|_, cx| c.read(cx).notice(&i18n::gpui::localizer(cx)));
    assert!(said.is_some(), "the refusal is visible");
    assert_eq!(staged(&w, cx).len(), 1);
}

#[gpui::test]
fn the_attach_button_is_a_tab_stop_that_keys_activate(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    // Press Tab through the composer's stops until Space opens the chooser.
    let editor = focused(cx);
    for _ in 0..12 {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        if focused(cx) == editor {
            break;
        }
        cx.simulate_keystrokes("space");
        cx.run_until_parked();
        if w.chooser.opened.get() > 0 {
            break;
        }
    }
    assert_eq!(
        w.chooser.opened.get(),
        1,
        "Tab reaches it and Space opens it"
    );
}

#[gpui::test]
fn a_dot_file_keeps_its_name(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(
        &w,
        cx,
        vec![file(".env", b"k=v"), file("../.gitignore", b"x")],
    );
    let names: Vec<_> = staged(&w, cx).iter().map(|f| f.name.to_string()).collect();
    assert_eq!(names, vec![".env", ".gitignore"]);
    stage(&w, cx, vec![file("..", b"x")]);
    assert_eq!(
        staged(&w, cx).len(),
        3,
        "a bare dot name gets the fallback name"
    );
    assert_ne!(staged(&w, cx)[2].name.as_ref(), "..");
}

// ---- review round 2 ----

use parla_web::attach::claims_paste;

#[test]
fn a_paste_is_claimed_only_for_a_file_only_clipboard_that_can_be_taken() {
    assert!(claims_paste(false, 1, true), "a screenshot");
    assert!(
        !claims_paste(true, 1, true),
        "text with a file: the text is pasted"
    );
    assert!(!claims_paste(false, 0, true), "no file: the editor's own");
    assert!(!claims_paste(false, 1, false), "nothing can take it");
    assert!(!claims_paste(true, 0, false));
}

#[gpui::test]
fn the_shell_says_when_a_file_can_be_taken(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    assert!(w.shell.read_with(cx, |s, cx| s.accepts_files(cx)));
    assert!(
        parla_web::attach::accepting(),
        "the page's paste listener knows"
    );
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(w.shell.read_with(cx, |s, _| s.switcher().is_some()));
    assert!(!w.shell.read_with(cx, |s, cx| s.accepts_files(cx)));
    cx.run_until_parked();
    assert!(!parla_web::attach::accepting(), "an overlay is open");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(w.shell.read_with(cx, |s, cx| s.accepts_files(cx)));
    assert!(parla_web::attach::accepting(), "the overlay closed");
    drop(w.session.update(cx, |s, cx| s.teardown(cx)));
    cx.run_until_parked();
    assert!(
        !w.shell.read_with(cx, |s, cx| s.accepts_files(cx)),
        "session ended"
    );
    assert!(!parla_web::attach::accepting(), "session ended");
}

#[gpui::test]
fn without_the_capability_nothing_claims_a_paste(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, false);
    assert!(!w.shell.read_with(cx, |s, cx| s.accepts_files(cx)));
}

#[gpui::test]
fn a_drop_while_an_overlay_is_open_is_ignored(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    cx.simulate_keystrokes("secondary-k");
    cx.run_until_parked();
    assert!(w.shell.read_with(cx, |s, _| s.switcher().is_some()));
    w.shell.update(cx, |s, cx| {
        s.attach_files(vec![file("hidden.txt", b"h")], cx)
    });
    cx.run_until_parked();
    assert!(
        staged(&w, cx).is_empty(),
        "nothing stages behind the switcher"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    w.shell.update(cx, |s, cx| {
        s.attach_files(vec![file("shown.txt", b"s")], cx)
    });
    cx.run_until_parked();
    assert_eq!(staged(&w, cx).len(), 1);
}

#[gpui::test]
fn files_refused_for_a_send_still_going_out_say_so(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    let big = |n: &str| {
        let part = (MAX_STAGED_BYTES / 2 + 1) as usize;
        PickedFile::from_bytes(n, "", vec![0u8; part])
    };
    w.fake.hold(Op::Upload);
    stage(&w, cx, vec![big("a.bin")]);
    send(&w, cx, None);
    // The send is under way; leaving does not cut it short, and its bytes count.
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    w.session.update(cx, |s, cx| {
        s.stage_files(cid("c2"), None, vec![big("b.bin")], cx)
    });
    cx.run_until_parked();
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-sending"));
    // Once it is out, the room is back.
    w.fake.release();
    cx.run_until_parked();
    w.session.update(cx, |s, cx| {
        s.stage_files(cid("c2"), None, vec![big("b.bin")], cx)
    });
    cx.run_until_parked();
    let names: Vec<_> = w
        .session
        .read_with(cx, |s, _| ComposerSource::staged(s, &cid("c2"), None))
        .iter()
        .map(|f| f.name.to_string())
        .collect();
    assert_eq!(names, vec!["b.bin"]);
}

#[gpui::test]
fn a_surviving_send_counts_against_the_cap_and_a_small_file_still_fits(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    let part = (MAX_STAGED_BYTES / 2 + 1) as usize;
    w.fake.hold(Op::Upload);
    stage(
        &w,
        cx,
        vec![PickedFile::from_bytes("a.bin", "", vec![0u8; part])],
    );
    send(&w, cx, None);
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    w.session.update(cx, |s, cx| {
        s.stage_files(
            cid("c2"),
            None,
            vec![
                PickedFile::from_bytes("big.bin", "", vec![0u8; part]),
                PickedFile::from_bytes("small.txt", "", vec![1]),
            ],
            cx,
        )
    });
    cx.run_until_parked();
    // The batch stops at the first refusal: the cap, not the count, ended it.
    let names: Vec<_> = w
        .session
        .read_with(cx, |s, _| ComposerSource::staged(s, &cid("c2"), None))
        .iter()
        .map(|f| f.name.to_string())
        .collect();
    assert!(names.is_empty(), "{names:?}");
    w.session.update(cx, |s, cx| {
        s.stage_files(
            cid("c2"),
            None,
            vec![PickedFile::from_bytes("small.txt", "", vec![1])],
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(
        w.session
            .read_with(cx, |s, _| ComposerSource::staged(s, &cid("c2"), None))
            .len(),
        1,
        "what fits is taken"
    );
}

fn part() -> usize {
    (MAX_STAGED_BYTES / 2 + 1) as usize
}

fn staged_names(w: &World, cx: &VisualTestContext, thread: Option<&str>) -> Vec<String> {
    staged_on(w, cx, thread)
        .iter()
        .map(|f| f.name.to_string())
        .collect()
}

#[gpui::test]
fn a_late_failure_in_a_thread_says_so_and_frees_the_bytes(cx: &mut TestAppContext) {
    let (w, cx) = world_caps(cx, files_threads(), true);
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    open_thread(&w, cx);
    w.shell.update(cx, |s, cx| {
        s.attach_files(
            vec![PickedFile::from_bytes("t.bin", "", vec![0u8; part()])],
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(staged_on(&w, cx, Some("1.000001")).len(), 1);
    w.fake.hold(Op::Upload);
    w.fake
        .fail_next(Op::Upload, ProviderError::Network("down".into()));
    w.session.update(cx, |s, cx| {
        ComposerSource::send_staged(s, cid("c1"), Some(ts("1.000001")), None, cx)
    });
    cx.run_until_parked();
    let b = cx.debug_bounds("thread-close").expect("close button");
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    w.fake.release();
    cx.run_until_parked();
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-lost"));
    assert!(staged_on(&w, cx, Some("1.000001")).is_empty());
    // Two of these would not fit: the room is back only if the lost bytes went.
    w.session.update(cx, |s, cx| {
        s.stage_files(
            cid("c1"),
            None,
            vec![PickedFile::from_bytes("again.bin", "", vec![0u8; part()])],
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(staged_names(&w, cx, None), vec!["again.bin"]);
}

#[gpui::test]
fn the_bytes_are_freed_when_a_send_is_lost(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    w.fake.hold(Op::Upload);
    w.fake
        .fail_next(Op::Upload, ProviderError::Network("down".into()));
    stage(
        &w,
        cx,
        vec![PickedFile::from_bytes("a.bin", "", vec![0u8; part()])],
    );
    send(&w, cx, None);
    w.session.update(cx, |s, cx| s.open(cid("c2"), cx));
    cx.run_until_parked();
    w.fake.release();
    cx.run_until_parked();
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-lost"));
    w.session.update(cx, |s, cx| {
        s.stage_files(
            cid("c2"),
            None,
            vec![PickedFile::from_bytes("b.bin", "", vec![0u8; part()])],
            cx,
        )
    });
    cx.run_until_parked();
    let names: Vec<_> = w
        .session
        .read_with(cx, |s, _| ComposerSource::staged(s, &cid("c2"), None))
        .iter()
        .map(|f| f.name.to_string())
        .collect();
    assert_eq!(names, vec!["b.bin"], "the lost send's bytes are gone");
}

// ---- review round 3 ----

#[gpui::test]
fn shift_tab_brings_the_focus_back_to_the_message_box(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    cx.simulate_input("a");
    let editor = focused(cx);
    assert!(editor.is_some());
    cx.simulate_keystrokes("tab");
    assert_ne!(focused(cx), editor, "Tab moved on to another control");
    cx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(cx), editor, "Shift+Tab came back");
    cx.simulate_input("b");
    assert_eq!(composer_text(&w, cx), "ab", "typing reaches the editor");
}

#[gpui::test]
fn a_drop_while_the_settings_panel_is_open_is_ignored(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    cx.update(|window, cx| w.shell.update(cx, |s, cx| s.open_settings(window, cx)));
    cx.run_until_parked();
    assert!(w.shell.read_with(cx, |s, _| s.settings_panel().is_some()));
    assert!(!w.shell.read_with(cx, |s, cx| s.accepts_files(cx)));
    w.shell.update(cx, |s, cx| {
        s.attach_files(vec![file("hidden.txt", b"h")], cx)
    });
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty());
}

/// Puts the keyboard back in the message box, as it is before any Tab.
fn focus_editor(w: &World, cx: &mut VisualTestContext) {
    let c = w.shell.read_with(cx, |s, _| s.composer().cloned().unwrap());
    cx.update(|window, cx| {
        let h = c.read(cx).focus_handle(cx);
        window.focus(&h, cx);
    });
}

/// Goes back `n` stops from the message box (the chips sit before it) and presses Enter there.
fn enter_on_stop(w: &World, cx: &mut VisualTestContext, n: usize) {
    focus_editor(w, cx);
    for _ in 0..n {
        cx.simulate_keystrokes("shift-tab");
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui::test]
fn enter_on_a_chip_button_acts_on_it_and_does_not_send(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    // A ready file and a draft: Enter in the message box would send both.
    stage(&w, cx, vec![file("a.txt", b"a")]);
    cx.simulate_input("look");
    for n in 1..16 {
        enter_on_stop(&w, cx, n);
        if staged(&w, cx).is_empty() {
            break;
        }
    }
    assert!(staged(&w, cx).is_empty(), "Remove took the file away");
    assert!(uploads(&w).is_empty(), "Enter did not send the draft");
    assert_eq!(composer_text(&w, cx), "look");
}

#[gpui::test]
fn enter_on_cancel_cancels_the_upload(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let (f, _go) = gated("slow.txt", b"slow");
    stage(&w, cx, vec![f]);
    cx.simulate_input("look");
    for n in 1..16 {
        enter_on_stop(&w, cx, n);
        if staged(&w, cx).is_empty() {
            break;
        }
    }
    assert!(staged(&w, cx).is_empty(), "Cancel took the file away");
    assert_eq!(composer_text(&w, cx), "look");
}

#[gpui::test]
fn the_keyboard_is_in_the_message_box_after_a_chip_button_acts(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    cx.simulate_input("ab");
    // No `focus_editor`: Shift+Tab from the message box to the chip's button.
    let editor = focused(cx);
    cx.simulate_keystrokes("shift-tab");
    assert_ne!(focused(cx), editor, "on the chip's button");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty(), "Remove acted");
    cx.simulate_input("c");
    assert_eq!(
        composer_text(&w, cx),
        "abc",
        "typing goes to the message box"
    );
}

fn focused(cx: &mut VisualTestContext) -> Option<gpui::FocusHandle> {
    cx.update(|w, cx| w.focused(cx))
}

fn mid_of(c: &str, t: &str) -> domain::MessageId {
    domain::MessageId {
        conversation: cid(c),
        ts: ts(t),
    }
}

#[gpui::test]
fn jumping_to_a_message_elsewhere_drops_the_files_and_frees_the_cap(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    let part = MAX_STAGED_BYTES / 2 + 1;
    let held = |n: &str| PickedFile::new(n, "", part, || Box::pin(std::future::pending()));
    w.session.update(cx, |s, cx| {
        s.stage_files(cid("c1"), None, vec![held("a.bin")], cx)
    });
    cx.run_until_parked();
    assert_eq!(staged(&w, cx).len(), 1);
    w.session
        .update(cx, |s, cx| s.open_at(mid_of("c2", "1.000001"), cx));
    cx.run_until_parked();
    // The bytes are gone with the conversation, not held out of sight.
    w.session.update(cx, |s, cx| {
        s.stage_files(cid("c2"), None, vec![held("b.bin")], cx)
    });
    cx.run_until_parked();
    let on_c2 = w
        .session
        .read_with(cx, |s, _| ComposerSource::staged(s, &cid("c2"), None));
    assert_eq!(on_c2.len(), 1, "the cap is free again");
    w.session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert!(staged(&w, cx).is_empty(), "nothing comes back");
}

/// A characterization test, not a test of `open_at` dropping staged bytes:
/// a late pick is refused by `stage_files` itself (its conversation is no
/// longer shown), so this passes with or without the `open_at` drop. The
/// bytes-freed test above is the one that needs it.
#[gpui::test]
fn a_pick_that_answers_after_jumping_away_is_dropped(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    let (tx, rx) = oneshot::channel();
    *w.chooser.later.borrow_mut() = Some(rx);
    let b = cx.debug_bounds("composer-attach").expect("attach button");
    cx.simulate_click(b.center(), Modifiers::none());
    cx.run_until_parked();
    w.session
        .update(cx, |s, cx| s.open_at(mid_of("c2", "1.000001"), cx));
    cx.run_until_parked();
    tx.send(vec![file("late.txt", b"x")]).ok();
    cx.run_until_parked();
    assert!(staged_on(&w, cx, None).is_empty());
    w.session.update(cx, |s, cx| s.open(cid("c1"), cx));
    cx.run_until_parked();
    assert!(staged_on(&w, cx, None).is_empty());
}

/// The paste key reaches the page's own paste event: here, with no clipboard
/// the app can read (as in the browser), the key is not consumed, so the
/// browser does not cancel it.
fn press_paste(cx: &mut VisualTestContext) -> gpui::DispatchEventResult {
    let os = cx.update(|_, cx| cx.platform_info().os);
    let key = if cfg!(target_os = "macos") {
        "cmd-v"
    } else {
        "ctrl-v"
    };
    let keystroke = gpui::Keystroke::parse_with_os(key, os).unwrap();
    cx.update(|w, cx| {
        w.dispatch_event(
            gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                keystroke,
                is_held: false,
                prefer_character_input: false,
            }),
            cx,
        )
    })
}

#[gpui::test]
fn the_paste_key_is_left_to_the_browser_when_there_is_no_clipboard_to_read(
    cx: &mut TestAppContext,
) {
    let (_w, cx) = world(cx, true);
    let r = press_paste(cx);
    assert!(
        r.propagate,
        "the keydown is not consumed, the browser pastes"
    );
}

#[gpui::test]
fn the_paste_key_with_a_readable_clipboard_is_still_handled(cx: &mut TestAppContext) {
    let (w, cx) = world(cx, true);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("pasted".into()));
    let r = press_paste(cx);
    assert!(!r.propagate, "the app pasted it");
    assert_eq!(composer_text(&w, cx), "pasted");
}

#[gpui::test]
fn enter_on_retry_retries_and_does_not_send_the_draft(cx: &mut TestAppContext) {
    let failed = |w: &World, cx: &VisualTestContext| {
        staged(w, cx)
            .iter()
            .any(|f| matches!(f.state, StagedState::Failed(_)))
    };
    let (w, cx) = world(cx, true);
    stage(&w, cx, vec![file("a.txt", b"a")]);
    w.fake
        .fail_next(Op::Upload, ProviderError::Network("down".into()));
    w.session.update(cx, |s, cx| {
        ComposerSource::send_staged(s, cid("c1"), None, None, cx)
    });
    cx.run_until_parked();
    assert!(failed(&w, cx));
    let (g, _go) = gated("slow.txt", b"slow");
    stage(&w, cx, vec![g]);
    cx.simulate_input("look");
    for n in 1..16 {
        enter_on_stop(&w, cx, n);
        if !failed(&w, cx) {
            break;
        }
    }
    assert!(!failed(&w, cx), "Retry ran");
    assert_eq!(composer_text(&w, cx), "look", "the draft stays");
    for c in uploads(&w) {
        let Call::Upload { text, .. } = c else {
            continue;
        };
        assert!(text.is_none(), "the draft was not sent");
    }
}

#[gpui::test]
fn the_real_size_counts_against_the_held_cap_after_the_read(cx: &mut TestAppContext) {
    use futures::FutureExt as _;
    let (w, cx) = world(cx, true);
    w.session
        .update(cx, |s, _| s.set_file_limit(MAX_STAGED_BYTES));
    // Each says 1 byte and then reads more than half of the cap.
    let liar = |n: &str| {
        let real = (MAX_STAGED_BYTES / 2 + 1) as usize;
        PickedFile::new(n, "", 1, move || {
            async move { Ok(vec![0u8; real]) }.boxed_local()
        })
    };
    stage(&w, cx, vec![liar("a.bin"), liar("b.bin")]);
    let names = staged_names(&w, cx, None);
    assert_eq!(names, vec!["a.bin"], "the second does not fit once read");
    assert_eq!(notice_id(&w, cx).as_deref(), Some("attach-too-much"));
}

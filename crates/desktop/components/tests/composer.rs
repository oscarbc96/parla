use std::cell::{Cell, RefCell};
use std::rc::Rc;

use components::{
    Cancel, Composer, ComposerEvent, ComposerSource, EditLast, Newline, Send, TimelineEvent,
    composer::Paste, text_input::Undo,
};
use domain::test_support::{cid, mid, msg, uid};
use domain::{
    Capabilities, ComposedText, ConversationId, DeliveryState, HistoryPage, Input, MessageWindow,
    UserId, WorkspaceState, reduce,
};
use gpui::{
    AppContext as _, ClipboardItem, Entity, Focusable as _, TestAppContext, VisualTestContext,
};
use settings::WorkspaceKey;

struct Src {
    state: WorkspaceState,
    me: UserId,
    caps: Capabilities,
    read_only: bool,
    uploads: Vec<Vec<std::path::PathBuf>>,
    must_join: bool,
    joins: Vec<ConversationId>,
}

impl ComposerSource for Src {
    fn stage(
        &mut self,
        _c: ConversationId,
        _thread: Option<domain::MessageTs>,
        paths: Vec<std::path::PathBuf>,
        _cx: &mut gpui::App,
    ) {
        self.uploads.push(paths);
    }
    fn read_only(&self) -> bool {
        self.read_only
    }
    fn must_join(&self, _c: &ConversationId) -> bool {
        self.must_join
    }
    fn join_conversation(&mut self, c: ConversationId, _cx: &mut gpui::App) {
        self.joins.push(c);
    }
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn custom_emoji_image(&self, shortcode: &str) -> Option<domain::ImageRef> {
        (shortcode == "partyparrot")
            .then(|| domain::ImageRef::Web("https://example.invalid/partyparrot.png".into()))
    }
}

type Events = Rc<RefCell<Vec<ComposerEvent>>>;

fn composer_source(cx: &mut TestAppContext, caps: Capabilities) -> Entity<Src> {
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    let mut own_old = msg("C1", "1000.000001", "old own");
    own_old.author = Some(uid("u1"));
    let mut other = msg("C1", "1100.000001", "theirs");
    other.author = Some(uid("u2"));
    let mut own_new = msg("C1", "1200.000001", "newest own");
    own_new.author = Some(uid("u1"));
    let mut pending = msg("C1", "1300.000001", "pending own");
    pending.author = Some(uid("u1"));
    pending.state = DeliveryState::Pending;
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![own_old, other, own_new, pending],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| Src {
        state,
        me: uid("u1"),
        caps,
        read_only: false,
        uploads: Vec::new(),
        must_join: false,
        joins: Vec::new(),
    });
    SRC.with(|s| *s.borrow_mut() = Some(src.clone()));
    src
}

fn composer(cx: &mut TestAppContext, caps: Capabilities) -> Entity<Composer<Src>> {
    let src = composer_source(cx, caps);
    cx.new(|cx| Composer::new(src, cid("C1"), cx))
}

fn setup(
    cx: &mut TestAppContext,
    caps: Capabilities,
) -> (Entity<Composer<Src>>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let src = composer_source(cx, caps);
    let (view, vcx) = cx.add_window_view({
        let src = src.clone();
        move |_w, cx| Composer::new(src, cid("C1"), cx)
    });
    let events: Events = Rc::default();
    let sink = events.clone();
    vcx.update(|w, cx| {
        cx.subscribe(&view, move |_, e: &ComposerEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
        let handle = view.read(cx).focus_handle(cx);
        w.focus(&handle, cx);
    });
    (view, events, vcx)
}

thread_local! {
    static SRC: RefCell<Option<Entity<Src>>> = const { RefCell::new(None) };
}

fn edit_caps() -> Capabilities {
    Capabilities {
        edit: true,
        ..Default::default()
    }
}

fn text(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.text(cx).to_string())
}

#[gpui::test]
fn enter_submits_and_clears(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("  hello ");
    vcx.dispatch_action(Send);
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::Submit {
            body: ComposedText::plain("hello")
        }]
    );
    assert_eq!(text(&v, vcx), "");
}

#[gpui::test]
fn enter_key_is_bound_to_send(cx: &mut TestAppContext) {
    let (_v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_keystrokes("h i enter");
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::Submit {
            body: ComposedText::plain("hi")
        }]
    );
}

#[gpui::test]
fn delete_to_line_start_in_the_composer_never_deletes_the_message(cx: &mut TestAppContext) {
    // The platform's "delete to line start" key; the timeline binds the
    // same key to its message delete here, as the macOS keymap does.
    let key = if cfg!(target_os = "macos") {
        "cmd-backspace"
    } else {
        "ctrl-shift-backspace"
    };
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let comp = composer(cx, edit_caps());
    let deletes = Rc::new(Cell::new(0));
    struct InTimeline {
        composer: Entity<Composer<Src>>,
        deletes: Rc<Cell<usize>>,
    }
    impl gpui::Render for InTimeline {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement as _, ParentElement as _, Styled as _, div};
            let deletes = self.deletes.clone();
            div()
                .key_context("Timeline")
                .size_full()
                .on_action(move |_: &components::timeline::DeleteMessage, _, _| {
                    deletes.set(deletes.get() + 1);
                })
                .child(self.composer.clone())
        }
    }
    let host = InTimeline {
        composer: comp.clone(),
        deletes: deletes.clone(),
    };
    let (_host, vcx) = cx.add_window_view(move |_w, _| host);
    vcx.update(|w, cx| {
        let handle = comp.read(cx).focus_handle(cx);
        w.focus(&handle, cx);
        cx.bind_keys([gpui::KeyBinding::new(
            key,
            components::timeline::DeleteMessage,
            Some("Timeline"),
        )]);
    });
    comp.update(vcx, |c, cx| c.set_text("one\ntwo\nthree".into(), cx));
    vcx.run_until_parked();
    vcx.simulate_keystrokes(key);
    assert_eq!(deletes.get(), 0, "the message delete action must not fire");
    assert_eq!(text(&comp, vcx), "one\ntwo\n");
}

#[gpui::test]
fn shift_enter_inserts_newline(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("a");
    vcx.dispatch_action(Newline);
    vcx.simulate_input("b");
    assert_eq!(text(&v, vcx), "a\nb");
    assert!(ev.borrow().is_empty());
}

#[gpui::test]
fn blank_never_submits(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.dispatch_action(Send);
    vcx.simulate_input("  ");
    vcx.dispatch_action(Newline);
    vcx.dispatch_action(Send);
    assert!(ev.borrow().is_empty());
    assert_eq!(text(&v, vcx), "  \n");
}

#[gpui::test]
fn up_in_empty_edits_last_own(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.dispatch_action(EditLast);
    assert_eq!(text(&v, vcx), "newest own");
    assert_eq!(
        v.read_with(vcx, |c, _| c.editing().cloned()),
        Some(mid("C1", "1200.000001"))
    );
    vcx.simulate_input("!");
    vcx.dispatch_action(Send);
    assert_eq!(
        *ev.borrow(),
        [
            ComposerEvent::EditingChanged(Some(mid("C1", "1200.000001"))),
            ComposerEvent::EditingChanged(None),
            ComposerEvent::SubmitEdit {
                id: mid("C1", "1200.000001"),
                body: ComposedText::plain("newest own!")
            }
        ]
    );
    assert_eq!(text(&v, vcx), "");
    assert!(v.read_with(vcx, |c, _| c.editing().is_none()));
}

#[gpui::test]
fn up_does_nothing_when_not_empty_or_unsupported(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("x");
    vcx.dispatch_action(EditLast);
    assert_eq!(text(&v, vcx), "x");
    assert!(v.read_with(vcx, |c, _| c.editing().is_none()));

    let (v, _ev, vcx) = setup(cx, Capabilities::default());
    vcx.dispatch_action(EditLast);
    assert_eq!(text(&v, vcx), "");
}

#[gpui::test]
fn escape_cancels_edit(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.dispatch_action(EditLast);
    vcx.dispatch_action(Cancel);
    assert_eq!(
        *ev.borrow(),
        [
            ComposerEvent::EditingChanged(Some(mid("C1", "1200.000001"))),
            ComposerEvent::EditingChanged(None),
            ComposerEvent::Cancel
        ]
    );
    assert_eq!(text(&v, vcx), "");
    assert!(v.read_with(vcx, |c, _| c.editing().is_none()));
}

#[gpui::test]
fn timeline_edit_request_enters_edit_mode(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    let id = mid("C1", "1000.000001");
    vcx.update(|_, cx| {
        v.update(cx, |c, cx| {
            c.handle_timeline_event(
                &TimelineEvent::EditRequested {
                    id: id.clone(),
                    text: "old own".into(),
                },
                cx,
            )
        })
    });
    assert_eq!(text(&v, vcx), "old own");
    vcx.simulate_input("!");
    vcx.dispatch_action(Send);
    assert_eq!(
        *ev.borrow(),
        [
            ComposerEvent::EditingChanged(Some(id.clone())),
            ComposerEvent::EditingChanged(None),
            ComposerEvent::SubmitEdit {
                id,
                body: ComposedText::plain("old own!")
            }
        ]
    );
}

#[gpui::test]
fn editing_keys_work(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("abc");
    vcx.simulate_keystrokes("backspace left x");
    assert_eq!(text(&v, vcx), "axb");
}

#[gpui::test]
fn enter_during_composition_does_not_send(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler as _;
    let (v, ev, vcx) = setup(cx, edit_caps());
    let input = v.read_with(vcx, |c, _| c.input().clone());
    vcx.update(|w, cx| {
        input.update(cx, |t, cx| {
            t.replace_and_mark_text_in_range(None, "にほ", None, w, cx)
        })
    });
    vcx.dispatch_action(Send);
    assert!(ev.borrow().is_empty());
    assert_eq!(text(&v, vcx), "にほ");
    assert!(!input.read_with(vcx, |t, _| t.is_composing()));
    // The next Enter sends the committed text.
    vcx.dispatch_action(Send);
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::Submit {
            body: ComposedText::plain("にほ")
        }]
    );
}

#[gpui::test]
fn selection_and_clipboard_work_in_the_composer(cx: &mut TestAppContext) {
    use components::text_input::{Copy, Cut, SelectAll};
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("hello");
    vcx.dispatch_action(SelectAll);
    vcx.dispatch_action(Cut);
    assert_eq!(text(&v, vcx), "");
    vcx.dispatch_action(Paste);
    assert_eq!(text(&v, vcx), "hello");
    vcx.dispatch_action(SelectAll);
    vcx.dispatch_action(Copy);
    assert_eq!(text(&v, vcx), "hello");
}

#[gpui::test]
fn up_moves_the_caret_when_the_composer_has_text(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("ab");
    vcx.dispatch_action(Newline);
    vcx.simulate_input("cd");
    vcx.run_until_parked();
    vcx.dispatch_action(EditLast);
    let head = v.read_with(vcx, |c, cx| c.input().read(cx).selection().head);
    assert_eq!(head, 2);
    assert_eq!(text(&v, vcx), "ab\ncd");
}

#[gpui::test]
fn changing_conversation_closes_menus_and_notices(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("hello");
    v.update_in(vcx, |c, window, cx| {
        c.begin_link(window, cx);
        c.open_send_later(cx);
    });
    assert!(v.read_with(vcx, |c, _| c.link_prompt_open() || c.send_later_open()));
    v.update(vcx, |c, cx| c.set_conversation(cid("C2"), cx));
    v.read_with(vcx, |c, _| {
        assert!(!c.link_prompt_open());
        assert!(!c.send_later_open());
    });
    assert_eq!(text(&v, vcx), "");
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    vcx.run_until_parked();
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

#[gpui::test]
fn send_button_submits_clears_and_keeps_the_input_focused(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("  hello ");
    click(vcx, "composer-send");
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::Submit {
            body: ComposedText::plain("hello")
        }]
    );
    assert_eq!(text(&v, vcx), "");
    vcx.run_until_parked();
    let focused = vcx.update(|w, cx| v.read(cx).focus_handle(cx).is_focused(w));
    assert!(focused, "typing after Send goes to the input");
}

#[gpui::test]
fn send_button_does_nothing_when_empty(cx: &mut TestAppContext) {
    let (_v, ev, vcx) = setup(cx, edit_caps());
    click(vcx, "composer-send");
    assert!(ev.borrow().is_empty());
    vcx.simulate_input("   ");
    click(vcx, "composer-send");
    assert!(ev.borrow().is_empty());
}

#[gpui::test]
fn expired_session_swaps_the_input_for_a_read_only_strip(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-input").is_some());
    assert!(vcx.debug_bounds("composer-read-only").is_none());
    let src = SRC.with(|s| s.borrow().clone().unwrap());
    src.update(vcx, |s, cx| {
        s.read_only = true;
        cx.notify();
    });
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-read-only").is_some());
    assert!(vcx.debug_bounds("composer-input").is_none());
}

#[gpui::test]
fn a_stale_send_while_read_only_keeps_the_draft_and_sends_nothing(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("unsent draft");
    let src = SRC.with(|s| s.borrow().clone().unwrap());
    src.update(vcx, |s, _| s.read_only = true);
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    vcx.dispatch_action(Send);
    assert!(ev.borrow().is_empty());
    assert_eq!(text(&v, vcx), "unsent draft");
}

#[gpui::test]
fn attach_and_paste_while_read_only_stage_nothing_and_keep_the_draft(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("unsent draft");
    let src = SRC.with(|s| s.borrow().clone().unwrap());
    src.update(vcx, |s, _| s.read_only = true);
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("a.txt");
    std::fs::write(&f, b"hi").unwrap();
    v.update(vcx, |c, cx| {
        c.attach_paths(vec![f.clone()], cx);
        let img = gpui::Image::from_bytes(gpui::ImageFormat::Png, vec![0u8; 8]);
        c.paste_image(&img, cx);
    });
    vcx.run_until_parked();
    assert!(src.read_with(vcx, |s, _| s.uploads.is_empty()));
    assert_eq!(text(&v, vcx), "unsent draft");
    // Signed in again, the same call stages.
    src.update(vcx, |s, _| s.read_only = false);
    v.update(vcx, |c, cx| c.attach_paths(vec![f.clone()], cx));
    assert_eq!(src.read_with(vcx, |s, _| s.uploads.len()), 1);
}

#[gpui::test]
fn code_font_follows_a_settings_reload(cx: &mut TestAppContext) {
    use gpui::BorrowAppContext as _;
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, "{}").unwrap();
    let file = paths.settings.clone();
    cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
    let (view, _events, vcx) = setup(cx, Capabilities::default());
    assert_eq!(
        view.read_with(vcx, |c, _| c.code_font().to_string()),
        "JetBrains Mono"
    );
    std::fs::write(&file, r#"{"buffer_font_family": "Menlo"}"#).unwrap();
    vcx.update(|_, cx| {
        cx.update_global::<settings::SettingsStore, _>(|s, _| {
            s.reload();
        })
    });
    vcx.run_until_parked();
    assert_eq!(
        view.read_with(vcx, |c, _| c.code_font().to_string()),
        "Menlo"
    );
}

/// Installs a settings store whose file holds `json`; returns the file.
fn settings_with(cx: &mut TestAppContext, json: &str) -> std::path::PathBuf {
    let dir = tempfile::tempdir().unwrap();
    let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
    std::fs::create_dir_all(&paths.root).unwrap();
    std::fs::write(&paths.settings, json).unwrap();
    let file = paths.settings.clone();
    std::mem::forget(dir);
    cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
    file
}

#[gpui::test]
fn cmd_enter_mode_sends_on_cmd_enter_and_newlines_on_enter(cx: &mut TestAppContext) {
    settings_with(cx, r#"{"send_key": "cmd_enter"}"#);
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("a");
    vcx.simulate_keystrokes("enter");
    vcx.simulate_input("b");
    assert_eq!(text(&v, vcx), "a\nb");
    assert!(ev.borrow().is_empty());
    let send = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    vcx.simulate_keystrokes(send);
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::Submit {
            body: ComposedText::plain("a\nb")
        }]
    );
}

#[gpui::test]
fn default_mode_enter_sends_and_cmd_enter_does_not(cx: &mut TestAppContext) {
    settings_with(cx, "{}");
    let (_v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("a");
    let cmd = if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    };
    vcx.simulate_keystrokes(cmd);
    assert!(ev.borrow().is_empty());
    vcx.simulate_keystrokes("enter");
    assert_eq!(ev.borrow().len(), 1);
}

#[gpui::test]
fn send_key_follows_a_settings_reload(cx: &mut TestAppContext) {
    use gpui::BorrowAppContext as _;
    let file = settings_with(cx, "{}");
    let (v, ev, vcx) = setup(cx, edit_caps());
    std::fs::write(&file, r#"{"send_key": "cmd_enter"}"#).unwrap();
    vcx.update(|_, cx| cx.update_global::<settings::SettingsStore, _>(|s, _| s.reload()));
    vcx.run_until_parked();
    vcx.simulate_input("a");
    vcx.simulate_keystrokes("enter");
    assert_eq!(text(&v, vcx), "a\n");
    assert!(ev.borrow().is_empty());
}

#[gpui::test]
fn footer_hint_follows_editing_and_send_key(cx: &mut TestAppContext) {
    settings_with(cx, "{}");
    let (v, _ev, vcx) = setup(cx, edit_caps());
    let hint = |v: &gpui::Entity<_>, vcx: &mut gpui::VisualTestContext| {
        v.read_with(vcx, |c: &components::composer::Composer<_>, _| {
            c.footer_hint().to_string()
        })
    };
    assert_eq!(hint(&v, vcx), "\u{23ce} send · \u{21e7}\u{23ce} new line");
    vcx.dispatch_action(EditLast);
    assert_eq!(hint(&v, vcx), "esc to cancel · enter to save");
    vcx.dispatch_action(Cancel);
    assert_eq!(hint(&v, vcx), "\u{23ce} send · \u{21e7}\u{23ce} new line");
}

#[gpui::test]
fn a_channel_the_user_is_not_in_offers_join_and_sends_nothing(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("first words");
    let src = SRC.with(|s| s.borrow().clone().unwrap());
    src.update(vcx, |s, _| s.must_join = true);
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-join").is_some());
    assert!(vcx.debug_bounds("composer-input").is_none());
    // Sending first needs the join; the draft stays.
    vcx.dispatch_action(Send);
    assert!(ev.borrow().is_empty());
    assert_eq!(text(&v, vcx), "first words");
    click(vcx, "composer-join-button");
    src.read_with(vcx, |s, _| assert_eq!(s.joins, [cid("C1")]));
    // Joined: the input is back with the draft.
    src.update(vcx, |s, _| s.must_join = false);
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-input").is_some());
    assert_eq!(text(&v, vcx), "first words");
}

fn custom_caps() -> Capabilities {
    Capabilities {
        custom_emoji: true,
        ..Default::default()
    }
}

#[gpui::test]
fn typing_a_custom_emoji_code_inserts_the_span(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, custom_caps());
    vcx.simulate_input(":partyparrot:");
    let c = v.read_with(vcx, |c, cx| c.composed(cx));
    assert_eq!(c.text.as_ref(), ":partyparrot:");
    assert_eq!(c.spans.len(), 1);
    assert_eq!(c.spans[0].range, 0..13);
    assert!(matches!(
        &c.spans[0].inline,
        domain::Inline::Emoji(e) if e.shortcode.as_ref() == "partyparrot" && e.unicode.is_none()
    ));
    // One undo brings the typed text back, as text.
    vcx.dispatch_action(Undo);
    let c = v.read_with(vcx, |c, cx| c.composed(cx));
    assert_eq!(c.text.as_ref(), ":partyparrot:");
    assert!(c.spans.is_empty());
}

#[gpui::test]
fn typing_a_standard_emoji_code_inserts_its_glyph(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, custom_caps());
    vcx.simulate_input(":tada:");
    let glyph = emojis::get_by_shortcode("tada").expect("tada").as_str();
    assert_eq!(text(&v, vcx), glyph);
    assert!(v.read_with(vcx, |c, cx| c.composed(cx)).spans.is_empty());
}

#[gpui::test]
fn typed_code_lookalikes_stay_text(cx: &mut TestAppContext) {
    for input in ["10:30:", ":nope:"] {
        let (v, _ev, vcx) = setup(cx, custom_caps());
        vcx.simulate_input(input);
        assert_eq!(text(&v, vcx), input);
        assert!(v.read_with(vcx, |c, cx| c.composed(cx)).spans.is_empty());
    }
}

#[gpui::test]
fn a_pasted_custom_emoji_code_stays_text(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, custom_caps());
    vcx.write_to_clipboard(ClipboardItem::new_string(":partyparrot:".into()));
    vcx.dispatch_action(Paste);
    assert_eq!(text(&v, vcx), ":partyparrot:");
    assert!(v.read_with(vcx, |c, cx| c.composed(cx)).spans.is_empty());
}

fn draft(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> ComposedText {
    v.read_with(vcx, |c, cx| c.draft_text(cx))
}

fn menu_edit(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext, ts: &str, body: &str) {
    let (id, body) = (mid("C1", ts), body.to_string());
    vcx.update(|_, cx| {
        v.update(cx, |c, cx| {
            c.handle_timeline_event(&TimelineEvent::EditRequested { id, text: body }, cx)
        })
    });
}

#[gpui::test]
fn up_marks_the_edit_and_draws_the_strip(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-edit-strip").is_none());
    vcx.dispatch_action(EditLast);
    vcx.run_until_parked();
    assert_eq!(
        *ev.borrow(),
        [ComposerEvent::EditingChanged(Some(mid(
            "C1",
            "1200.000001"
        )))]
    );
    assert!(vcx.debug_bounds("composer-edit-strip").is_some());
    assert!(vcx.debug_bounds("composer-edit-cancel").is_some());
    vcx.dispatch_action(Cancel);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-edit-strip").is_none());
    assert_eq!(v.read_with(vcx, |c, _| c.editing().cloned()), None);
}

#[gpui::test]
fn escape_brings_the_draft_back(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("half a thought");
    menu_edit(&v, vcx, "1000.000001", "old own");
    assert_eq!(text(&v, vcx), "old own");
    vcx.dispatch_action(Cancel);
    assert_eq!(text(&v, vcx), "half a thought");
    assert_eq!(draft(&v, vcx), ComposedText::plain("half a thought"));
    assert_eq!(
        *ev.borrow(),
        [
            ComposerEvent::EditingChanged(Some(mid("C1", "1000.000001"))),
            ComposerEvent::EditingChanged(None),
            ComposerEvent::Cancel
        ]
    );
}

#[gpui::test]
fn saving_an_edit_brings_the_draft_back(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("half a thought");
    menu_edit(&v, vcx, "1000.000001", "old own");
    vcx.simulate_input("!");
    vcx.dispatch_action(Send);
    assert_eq!(text(&v, vcx), "half a thought");
    let got = ev.borrow().clone();
    assert!(matches!(
        got.last(),
        Some(ComposerEvent::SubmitEdit { body, .. }) if body.text.as_ref() == "old own!"
    ));
    // An unchanged save leaves the message alone and also gives the draft back.
    menu_edit(&v, vcx, "1000.000001", "old own");
    vcx.dispatch_action(Send);
    assert_eq!(text(&v, vcx), "half a thought");
    assert_eq!(ev.borrow().last(), Some(&ComposerEvent::Cancel));
}

#[gpui::test]
fn a_blank_save_is_refused_and_the_edit_goes_on(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.dispatch_action(EditLast);
    vcx.simulate_keystrokes("cmd-a backspace");
    assert_eq!(text(&v, vcx), "");
    ev.borrow_mut().clear();
    vcx.dispatch_action(Send);
    assert!(ev.borrow().is_empty());
    assert!(v.read_with(vcx, |c, _| c.editing().is_some()));
}

#[gpui::test]
fn the_stored_draft_is_the_stash_while_editing(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("keep me");
    menu_edit(&v, vcx, "1000.000001", "old own");
    assert_eq!(draft(&v, vcx), ComposedText::plain("keep me"));
    // No draft: nothing is stored for the edit text either.
    vcx.dispatch_action(Cancel);
    v.update(vcx, |c, cx| c.set_text(String::new(), cx));
    vcx.dispatch_action(EditLast);
    assert_eq!(text(&v, vcx), "newest own");
    assert_eq!(draft(&v, vcx), ComposedText::plain(""));
}

#[gpui::test]
fn leaving_the_conversation_ends_the_edit_without_leaking_the_draft(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("keep me");
    menu_edit(&v, vcx, "1000.000001", "old own");
    ev.borrow_mut().clear();
    v.update(vcx, |c, cx| c.set_conversation(cid("C2"), cx));
    assert_eq!(*ev.borrow(), [ComposerEvent::EditingChanged(None)]);
    assert_eq!(text(&v, vcx), "");
    assert!(v.read_with(vcx, |c, _| c.editing().is_none()));
}

#[gpui::test]
fn the_cancel_button_and_the_send_button_while_editing(cx: &mut TestAppContext) {
    let (v, ev, vcx) = setup(cx, edit_caps());
    vcx.simulate_input("draft");
    menu_edit(&v, vcx, "1000.000001", "old own");
    click(vcx, "composer-edit-cancel");
    assert!(v.read_with(vcx, |c, _| c.editing().is_none()));
    assert_eq!(text(&v, vcx), "draft");
    assert_eq!(ev.borrow().last(), Some(&ComposerEvent::Cancel));
}

fn load_markup(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext, markup: &str) {
    v.update(vcx, |c, cx| {
        c.input()
            .clone()
            .update(cx, |i, cx| i.set_composed_markup(markup, &[], cx))
    });
    redraw(vcx);
}

fn redraw(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn press(vcx: &mut VisualTestContext, selector: &'static str) {
    click(vcx, selector);
    redraw(vcx);
}

fn markup(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.input().read(cx).composed_markup().0)
}

const TWO_BLOCKS: &str = "```json\n{}\n```\nplain\n```rust\nfn a() {}\n```";

#[gpui::test]
fn each_code_block_in_the_draft_has_its_own_label(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    load_markup(&v, vcx, TWO_BLOCKS);
    let input = vcx.debug_bounds("composer-input").unwrap();
    let json = vcx.debug_bounds("code-language-json").unwrap();
    let rust = vcx.debug_bounds("code-language-rust").unwrap();
    assert!(json.left() > input.center().x, "top right: {json:?}");
    assert!(rust.left() > input.center().x, "top right: {rust:?}");
    assert!(json.bottom() <= rust.top(), "{json:?} {rust:?}");
    assert!(vcx.debug_bounds("code-copy").is_none());
}

#[gpui::test]
fn changing_one_code_block_language_leaves_the_other(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-rust");
    press(vcx, "code-language-option-python");
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    assert!(vcx.debug_bounds("code-language-json").is_some());
    assert!(vcx.debug_bounds("code-language-python").is_some());
    assert!(vcx.debug_bounds("code-language-rust").is_none());
    assert_eq!(
        markup(&v, vcx),
        "```json\n{}\n```\nplain\n```python\nfn a() {}\n```"
    );
}

#[gpui::test]
fn the_code_language_menu_closes_on_its_label_and_on_escape(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    assert!(vcx.debug_bounds("code-language-menu").is_some());
    press(vcx, "code-language-json");
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    press(vcx, "code-language-json");
    vcx.simulate_keystrokes("escape");
    redraw(vcx);
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    assert_eq!(markup(&v, vcx), TWO_BLOCKS);
}

#[gpui::test]
fn picking_a_code_language_keeps_typing_in_the_draft(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    load_markup(&v, vcx, "```rust\nfn a() {}\n```");
    v.update_in(vcx, |c, w, cx| {
        let h = c.input().read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    redraw(vcx);
    press(vcx, "code-language-rust");
    press(vcx, "code-language-option-python");
    let before = text(&v, vcx);
    vcx.simulate_input("x");
    assert_eq!(text(&v, vcx).len(), before.len() + 1);
}

/// The composer at the foot of the window, as in the app.
struct AtTheFoot(Entity<Composer<Src>>);

impl gpui::Render for AtTheFoot {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        use gpui::{ParentElement as _, Styled as _};
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(self.0.clone())
    }
}

fn setup_at_the_foot(cx: &mut TestAppContext) -> (Entity<Composer<Src>>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let src = composer_source(cx, edit_caps());
    let (view, vcx) =
        cx.add_window_view(move |_w, cx| AtTheFoot(cx.new(|cx| Composer::new(src, cid("C1"), cx))));
    let v = view.read_with(vcx, |f, _| f.0.clone());
    vcx.update(|w, cx| {
        let handle = v.read(cx).focus_handle(cx);
        w.focus(&handle, cx);
    });
    (v, vcx)
}

#[gpui::test]
fn the_code_language_list_leaves_its_label_in_view(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    let label = vcx.debug_bounds("code-language-json").unwrap();
    let menu = vcx.debug_bounds("code-language-menu").unwrap();
    assert!(menu.bottom() <= label.top(), "{menu:?} {label:?}");
}

fn line_bounds(
    v: &Entity<Composer<Src>>,
    vcx: &mut VisualTestContext,
    range: std::ops::Range<usize>,
) -> gpui::Bounds<gpui::Pixels> {
    let input = v.read_with(vcx, |c, _| c.input().clone());
    input.update_in(vcx, |i, w, cx| {
        gpui::EntityInputHandler::bounds_for_range(i, range, Default::default(), w, cx).unwrap()
    })
}

#[gpui::test]
fn the_code_label_floats_over_the_first_line_of_its_block(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    load_markup(&v, vcx, "```rust\nfn a() {}\n```");
    let label = vcx.debug_bounds("code-language-rust").unwrap();
    let first = line_bounds(&v, vcx, 0..1);
    assert!(
        label.top() < first.bottom() && label.bottom() > first.top(),
        "{label:?} {first:?}"
    );
    let text = vcx.debug_bounds("text-input").unwrap();
    assert_eq!(text.size.height, first.size.height, "the block is its code");
}

#[gpui::test]
fn the_code_language_list_is_an_accessible_menu(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    let names = crate::common::menu_item_names(vcx);
    assert!(names.iter().any(|n| n == "Python"), "{names:?}");
    assert!(
        crate::common::a11y_nodes(vcx)
            .iter()
            .any(|(role, label)| role == "Menu" && !label.is_empty())
    );
}

fn draft_has_focus(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> bool {
    vcx.update(|w, cx| v.read(cx).focus_handle(cx).is_focused(w))
}

fn keys(vcx: &mut VisualTestContext, keys: &str) {
    vcx.simulate_keystrokes(keys);
    redraw(vcx);
}

#[track_caller]
fn assert_in_list(vcx: &mut VisualTestContext, option: &'static str) {
    let menu = vcx.debug_bounds("code-language-menu").expect("the list");
    let row = vcx.debug_bounds(option).expect(option);
    assert!(
        row.top() >= menu.top() && row.bottom() <= menu.bottom(),
        "{option} {row:?} is out of view in {menu:?}"
    );
}

#[gpui::test]
fn arrows_walk_the_code_languages_from_the_current_one(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    assert!(!draft_has_focus(&v, vcx), "the list takes the focus");
    assert_in_list(vcx, "code-language-option-json");
    keys(vcx, "down enter");
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    assert!(draft_has_focus(&v, vcx));
    assert_eq!(markup(&v, vcx), TWO_BLOCKS.replace("```json", "```yaml"));
    press(vcx, "code-language-yaml");
    keys(vcx, "up up space");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS.replace("```json", "```sql"));
}

#[gpui::test]
fn tab_stays_in_the_code_language_list_and_in_view(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    keys(vcx, "tab tab tab tab tab");
    assert_in_list(vcx, "code-language-option-markdown");
    keys(vcx, "shift-tab");
    assert_in_list(vcx, "code-language-option-css");
    // Past both ends the focus wraps inside the list.
    let after_text = "down ".repeat(components::snippet::fence_languages().count() - 17);
    keys(vcx, after_text.trim());
    assert_in_list(vcx, "code-language-option-text");
    keys(vcx, "up down");
    assert_in_list(vcx, "code-language-option-text");
    keys(vcx, "enter");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS.replace("```json", "```text"));
}

#[gpui::test]
fn closing_the_code_language_list_gives_the_draft_the_focus(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    keys(vcx, "down escape");
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    assert!(draft_has_focus(&v, vcx), "Escape");
    press(vcx, "code-language-json");
    press(vcx, "code-language-json");
    assert!(draft_has_focus(&v, vcx), "its label");
    press(vcx, "code-language-json");
    vcx.simulate_click(
        gpui::point(gpui::px(10.), gpui::px(10.)),
        gpui::Modifiers::none(),
    );
    redraw(vcx);
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    assert!(draft_has_focus(&v, vcx), "a press outside");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS);
}

#[gpui::test]
fn editing_keys_on_the_code_language_list_leave_the_draft_alone(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    keys(
        vcx,
        "shift-backspace shift-enter shift-left backspace home escape",
    );
    assert_eq!(markup(&v, vcx), TWO_BLOCKS);
    vcx.simulate_input("z");
    assert_eq!(
        markup(&v, vcx),
        TWO_BLOCKS.replace("fn a() {}", "fn a() {}z")
    );
}

#[gpui::test]
fn clearing_the_code_language_search_keeps_the_draft(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    vcx.simulate_input("python");
    redraw(vcx);
    assert!(vcx.debug_bounds("code-language-option-json").is_none());
    let (word, clear) = if cfg!(target_os = "macos") {
        ("alt-backspace", "cmd-backspace")
    } else {
        ("ctrl-backspace", "ctrl-shift-backspace")
    };
    keys(vcx, clear);
    assert!(
        vcx.debug_bounds("code-language-option-json").is_some(),
        "the language search cleared"
    );
    assert_eq!(markup(&v, vcx), TWO_BLOCKS, "the draft is untouched");
    vcx.simulate_input("python");
    redraw(vcx);
    keys(vcx, word);
    assert!(
        vcx.debug_bounds("code-language-option-json").is_some(),
        "the language search deleted a word"
    );
    assert_eq!(markup(&v, vcx), TWO_BLOCKS, "the draft is untouched");
}

#[gpui::test]
fn replacing_the_draft_closes_the_code_language_list(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    load_markup(&v, vcx, TWO_BLOCKS);
    redraw(vcx);
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    assert!(draft_has_focus(&v, vcx));
}

/// Where the platform shows popups beyond the window, a list taller than the
/// room above its label runs past the window's edge instead of covering it.
#[gpui::test]
fn in_a_small_window_the_code_language_list_opens_past_its_edge(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    let window = gpui::size(gpui::px(600.), gpui::px(200.));
    let screen = gpui::Bounds::new(
        gpui::point(gpui::px(-300.), gpui::px(-400.)),
        gpui::size(gpui::px(1600.), gpui::px(1000.)),
    );
    vcx.simulate_resize(window);
    vcx.update(|w, _| w.simulate_popup_room(Some(screen)));
    redraw(vcx);
    press(vcx, "code-language-json");
    let menu = vcx.debug_bounds("code-language-menu").unwrap();
    let label = vcx.debug_bounds("code-language-json").unwrap();
    assert!(
        menu.top() < gpui::px(0.),
        "menu {menu:?} stays in the window"
    );
    assert!(menu.bottom() <= label.top(), "{menu:?} {label:?}");
    keys(vcx, "down enter");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS.replace("```json", "```yaml"));
    assert!(draft_has_focus(&v, vcx));
}

#[gpui::test]
fn a_code_label_press_leaves_the_selection_alone(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    let input = v.read_with(vcx, |c, _| c.input().clone());
    input.update(vcx, |i, cx| i.select(0..1, cx));
    redraw(vcx);
    press(vcx, "code-language-rust");
    assert_eq!(input.read_with(vcx, |i, _| i.selection().range()), 0..1);
    press(vcx, "code-language-option-python");
    assert_eq!(input.read_with(vcx, |i, _| i.selection().range()), 0..1);
}

#[gpui::test]
fn an_empty_code_block_has_its_label_beside_the_caret(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    let input = v.read_with(vcx, |c, _| c.input().clone());
    input.update(vcx, |i, cx| {
        i.toggle_style(components::live_format::StyleKind::CodeBlock, cx)
    });
    redraw(vcx);
    let label = vcx.debug_bounds("code-language-text").expect("a label");
    let caret = input.update_in(vcx, |i, w, cx| {
        gpui::EntityInputHandler::bounds_for_range(i, 0..0, Default::default(), w, cx).unwrap()
    });
    assert!(
        label.top() < caret.bottom() && label.bottom() > caret.top(),
        "{label:?} {caret:?}"
    );
    assert!(label.left() > caret.right(), "{label:?} {caret:?}");
}

#[gpui::test]
fn typing_filters_the_code_languages_and_enter_picks(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    assert!(vcx.debug_bounds("code-language-search").is_some());
    vcx.simulate_input("PyTh");
    redraw(vcx);
    assert!(vcx.debug_bounds("code-language-option-json").is_none());
    assert_in_list(vcx, "code-language-option-python");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS, "typing is not for the draft");
    keys(vcx, "enter");
    assert!(vcx.debug_bounds("code-language-menu").is_none());
    assert!(draft_has_focus(&v, vcx));
    assert_eq!(markup(&v, vcx), TWO_BLOCKS.replace("```json", "```python"));
}

#[gpui::test]
fn an_exact_language_name_is_picked_over_a_longer_one(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    vcx.simulate_input("java");
    redraw(vcx);
    assert!(
        vcx.debug_bounds("code-language-option-javascript")
            .is_some()
    );
    keys(vcx, "enter");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS.replace("```json", "```java"));
}

#[gpui::test]
fn backspace_widens_the_code_language_search(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    vcx.simulate_input("pyq");
    redraw(vcx);
    assert!(vcx.debug_bounds("code-language-option-python").is_none());
    assert!(vcx.debug_bounds("code-language-none").is_some());
    keys(vcx, "enter down backspace");
    assert!(vcx.debug_bounds("code-language-none").is_none());
    assert_in_list(vcx, "code-language-option-python");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS);
    keys(vcx, "escape");
    assert!(draft_has_focus(&v, vcx));
    press(vcx, "code-language-json");
    assert_in_list(vcx, "code-language-option-json");
}

#[gpui::test]
fn the_code_language_search_is_accessible(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    assert!(
        crate::common::a11y_nodes(vcx)
            .iter()
            .any(|(role, label)| role == "SearchInput" && !label.is_empty())
    );
}

#[gpui::test]
fn a_character_typed_with_alt_filters_the_code_languages(cx: &mut TestAppContext) {
    let (v, vcx) = setup_at_the_foot(cx);
    load_markup(&v, vcx, TWO_BLOCKS);
    press(vcx, "code-language-json");
    keys(vcx, "c alt-3->#");
    keys(vcx, "enter");
    assert_eq!(markup(&v, vcx), TWO_BLOCKS.replace("```json", "```csharp"));
}

fn unsaved(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> Option<(String, String)> {
    v.read_with(vcx, |c, cx| c.unsaved_draft(cx))
        .map(|u| (u.text.text.to_string(), u.replaces.text.to_string()))
}

/// Only what the user changed since the composer was filled is to be stored.
#[gpui::test]
fn an_untouched_draft_has_nothing_to_store(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    assert_eq!(unsaved(&v, vcx), None);
    v.update(vcx, |c, cx| {
        c.fill_draft(&ComposedText::plain("stored"), cx)
    });
    assert_eq!(unsaved(&v, vcx), None);
    v.update(vcx, |c, cx| c.set_text("".into(), cx));
    assert_eq!(unsaved(&v, vcx), Some(("".into(), "stored".into())));
    // Another conversation starts with no draft.
    v.update(vcx, |c, cx| c.set_conversation(cid("C2"), cx));
    assert_eq!(unsaved(&v, vcx), None);
}

/// A newer stored draft goes behind the message being edited, never over it.
#[gpui::test]
fn a_newer_draft_waits_behind_an_edit(cx: &mut TestAppContext) {
    let (v, _ev, vcx) = setup(cx, edit_caps());
    let (blank, newer) = (ComposedText::plain(""), ComposedText::plain("newer"));
    menu_edit(&v, vcx, "1000.000001", "old own");
    assert!(v.update(vcx, |c, cx| c.take_remote_edit(&blank, &newer, cx)));
    assert_eq!(text(&v, vcx), "old own");
    assert_eq!(unsaved(&v, vcx), None);
    vcx.dispatch_action(Cancel);
    assert_eq!(text(&v, vcx), "newer");
    assert_eq!(unsaved(&v, vcx), None);
}

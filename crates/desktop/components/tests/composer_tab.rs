//! Tab and Shift+Tab inside the composer: they move among the composer's own
//! tab stops (the message box and its buttons) and wrap, never leaving it; a
//! key that acts on a popup does not also move the focus; the keyboard comes
//! back to the message box after a chip button acts; Shift+Enter and
//! Cmd/Ctrl+Enter on a button neither send nor type.

use std::cell::RefCell;
use std::rc::Rc;

use components::{
    Completion, CompletionKind, Composer, ComposerEvent, ComposerSource, StagedFile, StagedState,
};
use domain::test_support::{cid, uid};
use domain::{Capabilities, ConversationId, Inline, MessageTs, MessageWindow, UserId};
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, TestAppContext, VisualTestContext,
    Window, div,
};

const MOD: &str = if cfg!(target_os = "macos") {
    "cmd"
} else {
    "ctrl"
};

struct Src {
    me: UserId,
    caps: Capabilities,
    staged: Vec<StagedFile>,
    /// The comments of the staged sends that went out.
    sent: Vec<Option<String>>,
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
    fn completions(&self, kind: CompletionKind, query: &str) -> Vec<Completion> {
        if !matches!(kind, CompletionKind::Person) || !"ana lopez".contains(&query.to_lowercase()) {
            return Vec::new();
        }
        vec![Completion {
            label: "@Ana Lopez".into(),
            detail: None,
            members: None,
            members_label: None,
            image: None,
            inline: Inline::User {
                id: uid("U1"),
                label: None,
            },
        }]
    }
    fn staged(&self, _: &ConversationId, _: Option<&MessageTs>) -> Vec<StagedFile> {
        self.staged.clone()
    }
    fn unstage(&mut self, _: ConversationId, _: Option<MessageTs>, id: u64, _: &mut gpui::App) {
        self.staged.retain(|f| f.id != id);
    }
    fn supports_snippets(&self) -> bool {
        true
    }
    fn send_staged(
        &mut self,
        _: ConversationId,
        _: Option<MessageTs>,
        text: Option<String>,
        _: &mut gpui::App,
    ) {
        self.sent.push(text);
    }
}

fn chip(id: u64) -> StagedFile {
    StagedFile {
        id,
        name: format!("f{id}.txt").into(),
        size: 2,
        thumb: None,
        snippet: None,
        state: StagedState::Ready,
    }
}

/// The composer between two tab stops of its own: whatever is outside it.
struct Host {
    before: FocusHandle,
    after: FocusHandle,
    composer: Entity<Composer<Src>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("before")
                    .size(gpui::px(20.))
                    .track_focus(&self.before),
            )
            .child(self.composer.clone())
            .child(
                div()
                    .id("after")
                    .size(gpui::px(20.))
                    .track_focus(&self.after),
            )
    }
}

struct World {
    host: Entity<Host>,
    composer: Entity<Composer<Src>>,
    src: Entity<Src>,
    events: Rc<RefCell<Vec<ComposerEvent>>>,
}

fn setup(cx: &mut TestAppContext, chips: u64) -> (World, &mut VisualTestContext) {
    setup_with(cx, chips, None)
}

/// `setup` with a settings file (e.g. the Cmd-Enter send key) loaded first.
fn setup_with<'a>(
    cx: &'a mut TestAppContext,
    chips: u64,
    settings_json: Option<&str>,
) -> (World, &'a mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    if let Some(json) = settings_json {
        let dir = tempfile::tempdir().unwrap();
        let paths = settings::ConfigPaths::at(dir.path().join("cfg"));
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(&paths.settings, json).unwrap();
        std::mem::forget(dir);
        cx.update(|cx| cx.set_global(settings::SettingsStore::load(paths)));
    }
    let src = cx.new(|_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
        staged: (1..=chips).map(chip).collect(),
        sent: Vec::new(),
    });
    let s = src.clone();
    let (host, vcx) = cx.add_window_view(move |_w, cx| {
        let composer = cx.new(|cx| Composer::new(s, cid("C1"), cx));
        Host {
            before: cx.focus_handle().tab_stop(true),
            after: cx.focus_handle().tab_stop(true),
            composer,
        }
    });
    let composer = host.read_with(vcx, |h, _| h.composer.clone());
    let events: Rc<RefCell<Vec<ComposerEvent>>> = Rc::default();
    let sink = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&composer, move |_, e: &ComposerEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
    });
    let w = World {
        host,
        composer,
        src,
        events,
    };
    focus_editor(&w, vcx);
    settle(&w, vcx);
    (w, vcx)
}

fn settle(w: &World, vcx: &mut VisualTestContext) {
    w.src.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    vcx.update(|win, cx| win.draw(cx).clear(cx));
}

fn editor(w: &World, vcx: &VisualTestContext) -> FocusHandle {
    w.composer.read_with(vcx, |c, cx| c.focus_handle(cx))
}

fn focus_editor(w: &World, vcx: &mut VisualTestContext) {
    let h = editor(w, vcx);
    vcx.update(|win, cx| win.focus(&h, cx));
}

fn focused(vcx: &mut VisualTestContext) -> Option<FocusHandle> {
    vcx.update(|win, cx| win.focused(cx))
}

fn outside(w: &World, vcx: &mut VisualTestContext) -> bool {
    let (b, a) = w
        .host
        .read_with(vcx, |h, _| (h.before.clone(), h.after.clone()));
    let f = focused(vcx);
    f.is_none() || f == Some(b) || f == Some(a)
}

fn text(w: &World, vcx: &VisualTestContext) -> String {
    w.composer.read_with(vcx, |c, cx| c.text(cx).to_string())
}

/// Presses `key` until the focus is back where it started; the stops visited.
fn lap(w: &World, vcx: &mut VisualTestContext, key: &str) -> Vec<FocusHandle> {
    let start = focused(vcx).expect("focused");
    let mut seen = vec![start.clone()];
    for _ in 0..30 {
        vcx.simulate_keystrokes(key);
        assert!(!outside(w, vcx), "{key} left the composer");
        let now = focused(vcx).expect("focused");
        if now == start {
            return seen;
        }
        seen.push(now);
    }
    panic!("{key} never came back to the message box");
}

#[gpui::test]
fn tab_walks_the_composer_and_wraps(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 2);
    let seen = lap(&w, vcx, "tab");
    assert!(seen.len() >= 3, "the message box and both chips' buttons");
}

#[gpui::test]
fn shift_tab_walks_back_and_wraps(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 2);
    let seen = lap(&w, vcx, "shift-tab");
    assert!(seen.len() >= 3);
}

#[gpui::test]
fn shift_tab_in_the_editor_goes_to_the_last_stop(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    let forward = lap(&w, vcx, "tab");
    assert!(forward.len() >= 2, "the editor has a button after it");
    let last = forward.last().cloned().unwrap();
    focus_editor(&w, vcx);
    vcx.simulate_keystrokes("shift-tab");
    assert!(!outside(&w, vcx), "stayed in the composer");
    assert_eq!(focused(vcx), Some(last), "wrapped to the last stop");
}

#[gpui::test]
fn the_ends_of_the_composer_are_joined(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 2);
    // The chips sit before the message box: two steps back is the first stop.
    vcx.simulate_keystrokes("shift-tab shift-tab");
    let first = focused(vcx).expect("focused");
    assert_ne!(Some(&first), Some(&editor(&w, vcx)));
    // Back from the first stop is the last one, inside the composer.
    vcx.simulate_keystrokes("shift-tab");
    assert!(!outside(&w, vcx), "Shift+Tab stayed in the composer");
    let last = focused(vcx).expect("focused");
    assert_ne!(last, first);
    assert_ne!(last, editor(&w, vcx));
    // And forward from the last stop is the first again.
    vcx.simulate_keystrokes("tab");
    assert!(!outside(&w, vcx), "Tab stayed in the composer");
    assert_eq!(focused(vcx), Some(first));
}

#[gpui::test]
fn tab_accepts_a_completion_and_does_not_move_on(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    vcx.simulate_input("@An");
    assert!(
        w.composer
            .read_with(vcx, |c, _| c.completion_items().is_some())
    );
    vcx.simulate_keystrokes("tab");
    assert_eq!(focused(vcx), Some(editor(&w, vcx)));
    assert!(text(&w, vcx).starts_with("@Ana Lopez"));
}

/// No picker opens for a word nothing matches, so Tab has none to act on: it
/// moves on inside the composer.
#[gpui::test]
fn tab_after_a_word_with_no_match_moves_on_inside_the_composer(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    vcx.simulate_input("@zzz");
    assert!(
        w.composer
            .read_with(vcx, |c, _| c.completion_items().is_none())
    );
    vcx.simulate_keystrokes("tab");
    assert!(!outside(&w, vcx));
    assert_ne!(focused(vcx), Some(editor(&w, vcx)));
}

#[gpui::test]
fn tab_with_the_link_field_open_does_not_move_the_focus(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    vcx.simulate_input("some words");
    vcx.simulate_keystrokes(&format!("{MOD}-a {MOD}-shift-u"));
    assert!(w.composer.read_with(vcx, |c, _| c.link_prompt_open()));
    let at = focused(vcx);
    vcx.simulate_keystrokes("tab");
    assert_eq!(focused(vcx), at);
    vcx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(vcx), at);
    assert!(w.composer.read_with(vcx, |c, _| c.link_prompt_open()));
}

/// Opens the "Create a code snippet" offer; the focus lands on its title.
fn open_the_snippet_offer(w: &World, vcx: &mut VisualTestContext) -> FocusHandle {
    let long: String = (0..30).map(|i| format!("let v{i} = {i};\n")).collect();
    vcx.write_to_clipboard(gpui::ClipboardItem::new_string(long));
    vcx.simulate_keystrokes(&format!("{MOD}-v"));
    settle(w, vcx);
    assert!(
        w.composer
            .read_with(vcx, |c, _| c.snippet_offer_lines().is_some())
    );
    let title = focused(vcx).expect("the title has the focus");
    assert_ne!(Some(&title), Some(&editor(w, vcx)));
    title
}

/// The language button's focus handle: a press on it focuses it (the list
/// opens on the click, not on the press).
fn language_button(vcx: &mut VisualTestContext) -> FocusHandle {
    let at = vcx
        .debug_bounds("composer-snippet-language")
        .expect("the language button")
        .center();
    vcx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
    focused(vcx).expect("the button has the focus")
}

#[gpui::test]
fn tab_from_the_snippet_title_reaches_the_language_button(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    let title = open_the_snippet_offer(&w, vcx);
    let lang = language_button(vcx);
    assert_ne!(lang, title);
    vcx.update(|win, cx| win.focus(&title, cx));
    vcx.simulate_keystrokes("tab");
    assert!(!outside(&w, vcx));
    assert_eq!(focused(vcx), Some(lang), "the language button is next");
}

#[gpui::test]
fn shift_tab_in_the_snippet_offer_goes_back_and_tab_returns(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    open_the_snippet_offer(&w, vcx);
    let lang = language_button(vcx);
    vcx.simulate_keystrokes("shift-tab");
    assert!(!outside(&w, vcx), "stayed in the composer");
    assert_ne!(focused(vcx), Some(lang.clone()), "moved off the button");
    vcx.simulate_keystrokes("tab");
    assert_eq!(focused(vcx), Some(lang), "and Tab comes back to it");
    assert!(
        w.composer
            .read_with(vcx, |c, _| c.snippet_offer_lines().is_some()),
        "the offer stays open"
    );
}

#[gpui::test]
fn tab_with_the_send_later_list_open_does_not_move_the_focus(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    vcx.simulate_input("later");
    w.composer.update(vcx, |c, cx| c.open_send_later(cx));
    settle(&w, vcx);
    assert!(w.composer.read_with(vcx, |c, _| c.send_later_open()));
    let at = focused(vcx);
    vcx.simulate_keystrokes("tab");
    assert_eq!(focused(vcx), at);
    vcx.simulate_keystrokes("shift-tab");
    assert_eq!(focused(vcx), at);
    assert!(w.composer.read_with(vcx, |c, _| c.send_later_open()));
}

/// Goes back from the message box to the first chip's remove button.
fn to_a_chip_button(w: &World, vcx: &mut VisualTestContext) {
    focus_editor(w, vcx);
    vcx.simulate_keystrokes("shift-tab");
    assert_ne!(focused(vcx), Some(editor(w, vcx)), "moved to a button");
}

#[gpui::test]
fn the_message_box_has_the_keyboard_after_a_chip_is_removed(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 1);
    vcx.simulate_input("ab");
    to_a_chip_button(&w, vcx);
    vcx.simulate_keystrokes("enter");
    settle(&w, vcx);
    assert!(w.src.read_with(vcx, |s, _| s.staged.is_empty()), "removed");
    vcx.simulate_input("c");
    assert_eq!(text(&w, vcx), "abc", "typing reaches the message box");
}

#[gpui::test]
fn shift_enter_and_mod_enter_on_a_button_neither_send_nor_type(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 1);
    vcx.simulate_input("ab");
    to_a_chip_button(&w, vcx);
    vcx.simulate_keystrokes("shift-enter");
    settle(&w, vcx);
    assert_eq!(text(&w, vcx), "ab", "no newline in the draft");
    vcx.simulate_keystrokes(&format!("{MOD}-enter"));
    settle(&w, vcx);
    assert_eq!(text(&w, vcx), "ab", "nothing was sent");
    assert!(
        !w.events
            .borrow()
            .iter()
            .any(|e| matches!(e, ComposerEvent::Submit { .. })),
        "no submit"
    );
    assert_eq!(w.src.read_with(vcx, |s, _| s.staged.len()), 1);
    assert!(
        w.src.read_with(vcx, |s, _| s.sent.is_empty()),
        "no staged send"
    );
}

#[gpui::test]
fn mod_enter_on_a_button_still_sends_in_cmd_enter_mode(cx: &mut TestAppContext) {
    let (w, vcx) = setup_with(cx, 1, Some(r#"{"send_key": "cmd_enter"}"#));
    vcx.simulate_input("ab");
    to_a_chip_button(&w, vcx);
    vcx.simulate_keystrokes("shift-enter");
    settle(&w, vcx);
    assert_eq!(text(&w, vcx), "ab", "shift-enter types nothing");
    assert!(
        w.src.read_with(vcx, |s, _| s.sent.is_empty()),
        "shift-enter sends nothing"
    );
    vcx.simulate_keystrokes(&format!("{MOD}-enter"));
    settle(&w, vcx);
    assert_eq!(
        w.src.read_with(vcx, |s, _| s.sent.clone()),
        vec![Some("ab".to_string())],
        "the send key sends from a button too"
    );
}

#[gpui::test]
fn a_newline_action_on_a_button_does_not_type_into_the_message_box(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 1);
    vcx.simulate_input("ab");
    to_a_chip_button(&w, vcx);
    vcx.dispatch_action(components::Newline);
    settle(&w, vcx);
    assert_eq!(text(&w, vcx), "ab");
}

struct Pair {
    first: Entity<Composer<Src>>,
    second: Entity<Composer<Src>>,
}

impl Render for Pair {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .child(self.first.clone())
            .child(self.second.clone())
    }
}

#[gpui::test]
fn tab_wraps_inside_its_own_composer_when_two_are_on_screen(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let src = cx.new(|_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
        staged: vec![chip(1)],
        sent: Vec::new(),
    });
    let s = src.clone();
    let (pair, vcx) = cx.add_window_view(move |_w, cx| Pair {
        first: cx.new(|cx| Composer::new(s.clone(), cid("C1"), cx)),
        second: cx.new(|cx| Composer::new(s.clone(), cid("C2"), cx)),
    });
    let (first, second) = pair.read_with(vcx, |p, _| (p.first.clone(), p.second.clone()));
    let fh = first.read_with(vcx, |c, cx| c.focus_handle(cx));
    let sh = second.read_with(vcx, |c, cx| c.focus_handle(cx));
    vcx.update(|w, cx| w.focus(&fh, cx));
    src.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    vcx.update(|win, cx| win.draw(cx).clear(cx));
    // The second composer's own stops, walked from its message box.
    vcx.update(|w, cx| w.focus(&sh, cx));
    let mut theirs = vec![sh.clone()];
    for _ in 0..30 {
        vcx.simulate_keystrokes("tab");
        let now = vcx.update(|w, cx| w.focused(cx)).expect("focused");
        if now == sh {
            break;
        }
        theirs.push(now);
    }
    assert!(theirs.len() >= 2, "the second composer has stops");
    // From the first composer's last stop, Tab wraps to its own first stop.
    vcx.update(|w, cx| w.focus(&fh, cx));
    let mut seen = vec![fh.clone()];
    for _ in 0..30 {
        vcx.simulate_keystrokes("tab");
        let now = vcx.update(|w, cx| w.focused(cx)).expect("focused");
        assert!(!theirs.contains(&now), "never lands in the other composer");
        if now == fh {
            assert!(seen.len() >= 2, "it walked the first composer's stops");
            return;
        }
        seen.push(now);
    }
    panic!("never wrapped to the first composer's message box");
}

/// A Tab key-down through the window, as the browser backend delivers it:
/// `propagate` is what decides whether the page's default is cancelled.
fn press_tab(vcx: &mut VisualTestContext, key: &str) -> gpui::DispatchEventResult {
    let os = vcx.update(|_, cx| cx.platform_info().os);
    let keystroke = gpui::Keystroke::parse_with_os(key, os).unwrap();
    vcx.update(|w, cx| {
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
fn tab_with_an_overlay_open_is_consumed(cx: &mut TestAppContext) {
    // Consumed: the browser's own focus navigation must not move the page's
    // focus off the input while a field or a list is open.
    let (w, vcx) = setup(cx, 0);
    vcx.simulate_input("some words");
    vcx.simulate_keystrokes(&format!("{MOD}-a {MOD}-shift-u"));
    assert!(w.composer.read_with(vcx, |c, _| c.link_prompt_open()));
    assert!(!press_tab(vcx, "tab").propagate, "link: tab is consumed");
    assert!(
        !press_tab(vcx, "shift-tab").propagate,
        "link: shift-tab is consumed"
    );
}

#[gpui::test]
fn tab_with_the_send_later_list_open_is_consumed(cx: &mut TestAppContext) {
    let (w, vcx) = setup(cx, 0);
    vcx.simulate_input("later");
    w.composer.update(vcx, |c, cx| c.open_send_later(cx));
    settle(&w, vcx);
    assert!(w.composer.read_with(vcx, |c, _| c.send_later_open()));
    assert!(!press_tab(vcx, "tab").propagate, "list: tab is consumed");
    assert!(
        !press_tab(vcx, "shift-tab").propagate,
        "list: shift-tab is consumed"
    );
}

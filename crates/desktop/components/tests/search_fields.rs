//! The hand-made search fields (the reaction picker, the quick switcher, the
//! code language list) take typed text and the platform's editing keys, and a
//! timeline shortcut never fires while one has the keyboard.

use std::cell::RefCell;
use std::rc::Rc;

use components::{EmojiPicker, Timeline, TimelineEvent, TimelineSource};
use domain::test_support::{cid, member, mid, msg, uid};
use domain::{
    Capabilities, ConversationId, CustomEmoji, EmojiRef, HistoryPage, Input, Member, Message,
    MessageId, MessageWindow, UserId, WorkspaceState, reduce,
};
use gpui::{App, AppContext as _, Entity, Focusable as _, TestAppContext, VisualContext as _};
use settings::{Clock, WorkspaceKey};

const DEFAULT_MACOS: &str = include_str!("../../../../assets/keymaps/default-macos.json");
const DEFAULT_LINUX: &str = include_str!("../../../../assets/keymaps/default-linux.json");
const DEFAULT_WINDOWS: &str = include_str!("../../../../assets/keymaps/default-windows.json");

const MESSAGE_TS: &str = "1000.000001";

struct Src {
    state: WorkspaceState,
    me: UserId,
    caps: Capabilities,
    reacts: Vec<(MessageId, EmojiRef, bool)>,
}

impl TimelineSource for Src {
    fn window(&self, c: &ConversationId) -> Option<&MessageWindow> {
        self.state.windows.get(c)
    }
    fn member(&self, u: &UserId) -> Option<&Member> {
        self.state.members.get(u)
    }
    fn self_user(&self) -> Option<&UserId> {
        Some(&self.me)
    }
    fn capabilities(&self) -> &Capabilities {
        &self.caps
    }
    fn load_older(&mut self, _: ConversationId, _: &mut App) {}
    fn edit(&mut self, _: MessageId, _: String, _: &mut App) {}
    fn delete(&mut self, _: MessageId, _: &mut App) {}
    fn react(&mut self, id: MessageId, emoji: EmojiRef, add: bool, _: &mut App) {
        self.reacts.push((id, emoji, add));
    }
    fn custom_emoji(&self) -> Vec<CustomEmoji> {
        Vec::new()
    }
}

fn id() -> MessageId {
    mid("C1", MESSAGE_TS)
}

fn setup(
    cx: &mut TestAppContext,
) -> (
    Entity<Src>,
    Entity<Timeline<Src>>,
    &mut gpui::VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut state = WorkspaceState::new(WorkspaceKey::new("fake", "w1"), 1000);
    state.members.insert(uid("u2"), member("u2", "Bob"));
    state.members.insert(uid("u1"), member("u1", "Alice"));
    let mut own = msg("C1", MESSAGE_TS, "hi");
    own.author = Some(uid("u1"));
    reduce(
        &mut state,
        Input::HistoryLoaded {
            conversation: cid("C1"),
            page: HistoryPage {
                messages: vec![own],
                has_more: false,
                thread_read: None,
            },
        },
    );
    let src = cx.new(|_| Src {
        state,
        me: uid("u1"),
        caps: Capabilities {
            edit: true,
            delete: true,
            ..Default::default()
        },
        reacts: vec![],
    });
    let s2 = src.clone();
    let (view, vcx) = cx.add_window_view(move |_, cx| Timeline::new(s2, cid("C1"), Clock::H24, cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    (src, view, vcx)
}

fn redraw(vcx: &mut gpui::VisualTestContext) {
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx.run_until_parked();
}

fn running_keymap() -> &'static str {
    if cfg!(target_os = "macos") {
        DEFAULT_MACOS
    } else if cfg!(target_os = "windows") {
        DEFAULT_WINDOWS
    } else {
        DEFAULT_LINUX
    }
}

fn every_keymap() -> [(&'static str, &'static str); 3] {
    [
        ("macOS", DEFAULT_MACOS),
        ("Linux", DEFAULT_LINUX),
        ("Windows", DEFAULT_WINDOWS),
    ]
}

/// The word-delete and clear keys a text field uses on this platform.
fn editing_keys() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") {
        ("alt-backspace", "cmd-backspace")
    } else {
        ("ctrl-backspace", "ctrl-shift-backspace")
    }
}

/// Binds `default` plus the user keymap `user`, as the app does at start.
fn bind_keymap(vcx: &mut gpui::VisualTestContext, default: &str, user: &str) {
    let default = settings::parse_keymap(std::path::Path::new("default keymap"), default)
        .expect("the default keymap parses");
    let user = if user.is_empty() {
        Vec::new()
    } else {
        settings::parse_keymap(std::path::Path::new("keymap.json"), user)
            .expect("the user keymap parses")
    };
    let (bindings, warnings) = settings::resolve_bindings(&default, &user, &|_| true);
    assert!(warnings.is_empty(), "{warnings:?}");
    vcx.update(|_, cx| {
        cx.clear_key_bindings();
        let mut keys = Vec::new();
        for b in bindings {
            let Ok(action) = cx.build_action(&b.action, None) else {
                continue;
            };
            let pred = b
                .context
                .as_deref()
                .and_then(|c| gpui::KeyBindingContextPredicate::parse(c).ok())
                .map(std::rc::Rc::new);
            if let Ok(k) = gpui::KeyBinding::load(&b.keystrokes, action, pred, false, None, cx) {
                keys.push(k);
            }
        }
        cx.bind_keys(keys);
    });
}

fn events(
    view: &Entity<Timeline<Src>>,
    vcx: &mut gpui::VisualTestContext,
) -> Rc<RefCell<Vec<TimelineEvent>>> {
    let events = Rc::new(RefCell::new(Vec::new()));
    let got = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(view, move |_, e: &TimelineEvent, _| {
            got.borrow_mut().push(e.clone())
        })
        .detach();
    });
    events
}

fn open_picker(view: &Entity<Timeline<Src>>, vcx: &mut gpui::VisualTestContext) {
    let id = id();
    vcx.update(|w, cx| view.update(cx, |t, cx| t.open_picker(id, w, cx)));
    vcx.run_until_parked();
    redraw(vcx);
}

fn picker(view: &Entity<Timeline<Src>>, vcx: &mut gpui::VisualTestContext) -> Entity<EmojiPicker> {
    view.read_with(vcx, |v, _| v.picker().cloned())
        .expect("the picker is open")
}

fn query(picker: &Entity<EmojiPicker>, vcx: &mut gpui::VisualTestContext) -> String {
    picker.read_with(vcx, |p, _| p.query().to_string())
}

#[gpui::test]
fn typing_eyes_in_the_reaction_picker_searches_and_never_edits_the_message(
    cx: &mut TestAppContext,
) {
    let (_src, view, vcx) = setup(cx);
    let seen = events(&view, vcx);
    bind_keymap(vcx, running_keymap(), "");
    view.update(vcx, |v, cx| v.select(Some(id()), cx));
    open_picker(&view, vcx);
    let picker = picker(&view, vcx);
    vcx.simulate_input("eyes");
    vcx.run_until_parked();
    assert_eq!(query(&picker, vcx), "eyes");
    assert!(
        seen.borrow()
            .iter()
            .all(|e| !matches!(e, TimelineEvent::EditRequested { .. })),
        "a letter typed into the picker must not edit the message: {:?}",
        seen.borrow()
    );
}

#[gpui::test]
fn no_single_letter_timeline_shortcut_fires_while_the_picker_searches(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx);
    let seen = events(&view, vcx);
    view.update(vcx, |v, cx| v.select(Some(id()), cx));
    let user = r#"[{ "context": "Timeline && !TextInput", "bindings": { "q": "timeline::EditMessage" } }]"#;
    for (os, keymap) in every_keymap() {
        bind_keymap(vcx, keymap, user);
        open_picker(&view, vcx);
        let picker = picker(&view, vcx);
        vcx.simulate_input("e");
        assert_eq!(query(&picker, vcx), "e", "{os}: e is search text");
        vcx.simulate_input("q");
        assert_eq!(
            query(&picker, vcx),
            "eq",
            "{os}: a user single-letter timeline shortcut is search text"
        );
        assert!(
            seen.borrow().is_empty(),
            "{os}: a timeline shortcut fired: {:?}",
            seen.borrow()
        );
    }
}

#[gpui::test]
fn editing_keys_change_the_reaction_search_and_never_reach_the_timeline(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx);
    let seen = events(&view, vcx);
    let (word, clear) = editing_keys();
    let user = format!(
        r#"[{{ "context": "Timeline && !TextInput", "bindings": {{ "{clear}": "timeline::DeleteMessage" }} }}]"#
    );
    bind_keymap(vcx, running_keymap(), &user);
    view.update(vcx, |v, cx| v.select(Some(id()), cx));
    open_picker(&view, vcx);
    let picker = picker(&view, vcx);
    vcx.simulate_input("two words");
    assert_eq!(query(&picker, vcx), "two words");
    vcx.simulate_keystrokes(word);
    assert_eq!(query(&picker, vcx), "two ");
    vcx.simulate_input("four");
    vcx.simulate_keystrokes(clear);
    assert_eq!(query(&picker, vcx), "");
    assert!(
        seen.borrow().is_empty(),
        "an editing key reached the timeline: {:?}",
        seen.borrow()
    );
}

#[gpui::test]
fn backspace_in_the_reaction_picker_removes_a_whole_visible_character(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx);
    bind_keymap(vcx, running_keymap(), "");
    open_picker(&view, vcx);
    let picker = picker(&view, vcx);
    vcx.simulate_input("cafe\u{301}");
    assert_eq!(query(&picker, vcx), "cafe\u{301}");
    vcx.simulate_keystrokes("backspace");
    assert_eq!(query(&picker, vcx), "caf");
    vcx.simulate_keystrokes("backspace backspace backspace");
    vcx.simulate_input("a👍🏽");
    assert_eq!(query(&picker, vcx), "a👍🏽");
    vcx.simulate_keystrokes("backspace");
    assert_eq!(query(&picker, vcx), "a");
}

#[gpui::test]
fn enter_arrows_and_escape_still_work_in_the_reaction_picker(cx: &mut TestAppContext) {
    let (src, view, vcx) = setup(cx);
    bind_keymap(vcx, running_keymap(), "");
    open_picker(&view, vcx);
    let picker = picker(&view, vcx);
    let first = picker.read_with(vcx, |p, _| p.highlighted().map(|e| e.shortcode.to_string()));
    assert!(first.is_some());
    vcx.simulate_keystrokes("down");
    let second = picker.read_with(vcx, |p, _| p.highlighted().map(|e| e.shortcode.to_string()));
    assert_ne!(first, second, "down moves the selection");
    vcx.simulate_keystrokes("right");
    let third = picker.read_with(vcx, |p, _| p.highlighted().map(|e| e.shortcode.to_string()));
    assert_ne!(second, third, "right moves the selection");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    assert_eq!(
        src.read_with(vcx, |s, _| s.reacts.len()),
        1,
        "enter picks an emoji"
    );
    assert!(
        view.read_with(vcx, |v, _| v.picker().is_none()),
        "the picker closes after a pick"
    );
    open_picker(&view, vcx);
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert!(
        view.read_with(vcx, |v, _| v.picker().is_none()),
        "escape closes the picker"
    );
}

#[gpui::test]
fn e_still_edits_the_selected_message_without_a_picker(cx: &mut TestAppContext) {
    let (_src, view, vcx) = setup(cx);
    let seen = events(&view, vcx);
    bind_keymap(vcx, running_keymap(), "");
    let id = id();
    view.update(vcx, |v, cx| v.select(Some(id.clone()), cx));
    vcx.focus(&view);
    vcx.simulate_keystrokes("e");
    vcx.run_until_parked();
    assert!(
        seen.borrow()
            .iter()
            .any(|e| matches!(e, TimelineEvent::EditRequested { id: i, .. } if *i == id)),
        "e edits the selected message: {:?}",
        seen.borrow()
    );
}

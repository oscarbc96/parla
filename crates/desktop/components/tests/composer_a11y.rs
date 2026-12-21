//! The composer's action row names every button for assistive technology, and
//! the emoji and GIF buttons answer Enter and Space. `TestAppContext` disables
//! the accessibility adapter, so the names come from `Composer::tool_buttons`,
//! the list `render` draws from.

use std::cell::RefCell;
use std::rc::Rc;

use components::{Composer, ComposerEvent, ComposerSource};
use domain::test_support::{cid, uid};
use domain::{Capabilities, ComposedText, ConversationId, EmojiRef, MessageWindow, UserId};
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
    fn emoji_used(&mut self, _: EmojiRef, _: &mut gpui::App) {}
    fn decode(&self, markup: &str) -> ComposedText {
        ComposedText::plain(markup)
    }
}

fn setup(cx: &mut TestAppContext) -> (Entity<Composer<Src>>, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let src = cx.new(|_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
    });
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    let events: Rc<RefCell<Vec<ComposerEvent>>> = Rc::default();
    let sink = events.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, e: &ComposerEvent, _| {
            sink.borrow_mut().push(e.clone())
        })
        .detach();
    });
    vcx.run_until_parked();
    (view, vcx)
}

fn buttons(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> Vec<(&'static str, String)> {
    v.read_with(vcx, |c, cx| {
        c.tool_buttons(cx)
            .into_iter()
            .map(|(id, name)| (id, name.to_string()))
            .collect()
    })
}

#[gpui::test]
fn every_action_button_has_an_english_name_and_is_drawn(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    let list = buttons(&v, vcx);
    for (id, name) in [
        ("composer-emoji", "Add emoji"),
        ("composer-mention", "Mention someone"),
        ("composer-commands", "Slash commands"),
    ] {
        assert!(
            list.contains(&(id, name.to_string())),
            "{id} named {name} in {list:?}"
        );
    }
    for (id, name) in &list {
        assert!(!name.is_empty(), "{id} has a name");
        assert!(vcx.debug_bounds(id).is_some(), "{id} is drawn");
    }
}

#[gpui::test]
fn the_names_follow_the_language(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    vcx.update(|_, cx| i18n::gpui::set_pref(cx, i18n::LocalePref::Code("ca".parse().unwrap())));
    vcx.run_until_parked();
    let list = buttons(&v, vcx);
    assert!(
        list.contains(&("composer-emoji", "Afegeix un emoji".to_string())),
        "{list:?}"
    );
    assert!(
        list.contains(&("composer-mention", "Menciona algú".to_string())),
        "{list:?}"
    );
    assert!(
        list.contains(&("composer-commands", "Ordres de barra".to_string())),
        "{list:?}"
    );
}

#[gpui::test]
fn enter_on_the_focused_emoji_button_opens_the_picker(cx: &mut TestAppContext) {
    let (v, vcx) = setup(cx);
    // Walk the Tab stops after the message box: Enter on one of them, the
    // emoji button, opens the picker.
    for stops in 1..12 {
        vcx.update(|w, cx| {
            let h = v.read(cx).focus_handle(cx);
            w.focus(&h, cx);
        });
        for _ in 0..stops {
            vcx.simulate_keystrokes("tab");
        }
        assert!(v.read_with(vcx, |c, _| c.emoji_picker().is_none()));
        vcx.simulate_keystrokes("enter");
        vcx.run_until_parked();
        if v.read_with(vcx, |c, _| c.emoji_picker().is_some()) {
            return;
        }
    }
    panic!("no Tab stop opens the emoji picker with Enter");
}

/// Every button in the composer's accessibility tree offers the press action:
/// VoiceOver's "press" (AXPress) does nothing on a button without it. The
/// emoji and GIF buttons open their pickers on mouse down, which gives them
/// no click listener and so no press action (PAR-145).
#[gpui::test]
fn every_composer_button_can_be_pressed_by_assistive_technology(cx: &mut TestAppContext) {
    let (_v, vcx) = setup(cx);
    vcx.simulate_accessibility_activation();
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
    let json = vcx
        .update(|w, _| w.debug_a11y_tree_json())
        .expect("accessibility is active");
    let tree: serde_json::Value = serde_json::from_str(&json).expect("tree dump is json");
    let mut buttons = 0;
    let mut not_pressable = Vec::new();
    for n in tree["nodes"].as_object().expect("nodes").values() {
        let aria = &n["aria"];
        if aria["role"].as_str() != Some("Button") {
            continue;
        }
        buttons += 1;
        let pressable = aria["on_action"]
            .as_array()
            .is_some_and(|a| a.iter().any(|x| x.as_str() == Some("Click")));
        if !pressable {
            not_pressable.push(aria["label"].as_str().unwrap_or_default().to_string());
        }
    }
    assert!(buttons > 0, "the composer draws buttons");
    assert!(
        not_pressable.is_empty(),
        "buttons without the press action: {not_pressable:?}"
    );
}

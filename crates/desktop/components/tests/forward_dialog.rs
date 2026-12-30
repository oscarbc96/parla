//! The Forward dialog: search ranks conversations, Forward waits for a choice,
//! Enter in the note sends, Escape cancels.

use std::cell::RefCell;
use std::rc::Rc;

use components::{
    ForwardDialog, ForwardEvent, ForwardQuote, SwitchGroup, SwitchItem, SwitchKind, SwitchTarget,
};
use domain::test_support::cid;
use gpui::{Entity, Focusable, KeyDownEvent, Keystroke, TestAppContext, VisualTestContext};
use settings::WorkspaceKey;

fn init(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

fn item(id: &str, label: &str, kind: SwitchKind) -> SwitchItem {
    SwitchItem {
        workspace: WorkspaceKey::new("fake", "w1"),
        target: SwitchTarget::Conversation(cid(id)),
        label: label.to_string().into(),
        workspace_name: "".into(),
        unread: false,
        mentions: 0,
        joined: true,
        kind,
        initials: "".into(),
        avatar: None,
        presence: None,
        context: None,
        group: SwitchGroup::default(),
        meta: "".into(),
        highlights: Vec::new(),
        keywords: Default::default(),
    }
}

fn quote() -> ForwardQuote {
    ForwardQuote {
        author: "Ada".into(),
        time: "10:00".into(),
        text: "ship it".into(),
        is_file: false,
    }
}

fn events(
    d: &Entity<ForwardDialog>,
    vcx: &mut VisualTestContext,
) -> Rc<RefCell<Vec<ForwardEvent>>> {
    let log = Rc::new(RefCell::new(Vec::new()));
    let l = log.clone();
    vcx.update(|_, cx| {
        cx.subscribe(d, move |_, e: &ForwardEvent, _| {
            l.borrow_mut().push(e.clone())
        })
        .detach()
    });
    log
}

fn key(vcx: &mut VisualTestContext, k: &'static str) {
    vcx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse(k).unwrap(),
        is_held: false,
        prefer_character_input: false,
    });
}

fn dialog(cx: &mut TestAppContext) -> (Entity<ForwardDialog>, &mut VisualTestContext) {
    init(cx);
    let items = vec![
        item("C1", "general", SwitchKind::Channel),
        item("C2", "design", SwitchKind::Channel),
        item("D1", "Grace", SwitchKind::Direct),
    ];
    let (d, vcx) = cx.add_window_view(move |_, cx| ForwardDialog::new(items, Some(quote()), cx));
    vcx.run_until_parked();
    vcx.update(|w, cx| {
        let h = d.read(cx).focus_handle(cx);
        w.focus(&h, cx)
    });
    (d, vcx)
}

#[gpui::test]
fn forward_waits_for_a_conversation_then_sends_with_the_note(cx: &mut TestAppContext) {
    let (d, vcx) = dialog(cx);
    let log = events(&d, vcx);
    // Nothing is chosen: submit does nothing.
    d.update(vcx, |d, cx| d.submit(cx));
    assert!(log.borrow().is_empty());
    // Typing ranks by the same fuzzy match as the quick switcher.
    d.update(vcx, |d, cx| d.set_query("des", cx));
    let labels: Vec<String> = d.read_with(vcx, |d, _| {
        d.shown().iter().map(|i| i.label.to_string()).collect()
    });
    assert_eq!(labels, ["design"]);
    d.update(vcx, |d, cx| d.choose(0, cx));
    assert_eq!(
        d.read_with(vcx, |d, _| d.chosen().cloned()),
        Some(cid("C2"))
    );
    d.update(vcx, |d, cx| d.set_note("fyi", cx));
    d.update(vcx, |d, cx| d.submit(cx));
    assert_eq!(
        *log.borrow(),
        [ForwardEvent::Confirm {
            to: cid("C2"),
            note: "fyi".into()
        }]
    );
}

#[gpui::test]
fn a_choice_the_search_hides_is_dropped(cx: &mut TestAppContext) {
    let (d, vcx) = dialog(cx);
    d.update(vcx, |d, cx| d.set_query("des", cx));
    d.update(vcx, |d, cx| d.choose(0, cx));
    assert_eq!(
        d.read_with(vcx, |d, _| d.chosen().cloned()),
        Some(cid("C2"))
    );
    d.update(vcx, |d, cx| d.set_query("gra", cx));
    assert_eq!(d.read_with(vcx, |d, _| d.chosen().cloned()), None);
}

#[gpui::test]
fn enter_in_the_search_picks_the_best_match_and_enter_in_the_note_sends(cx: &mut TestAppContext) {
    let (d, vcx) = dialog(cx);
    let log = events(&d, vcx);
    d.update(vcx, |d, cx| d.set_query("gra", cx));
    key(vcx, "enter");
    assert!(log.borrow().is_empty(), "Enter in the search does not send");
    assert_eq!(
        d.read_with(vcx, |d, _| d.chosen().cloned()),
        Some(cid("D1"))
    );
    key(vcx, "enter");
    assert_eq!(
        *log.borrow(),
        [ForwardEvent::Confirm {
            to: cid("D1"),
            note: String::new()
        }]
    );
}

#[gpui::test]
fn escape_cancels(cx: &mut TestAppContext) {
    let (d, vcx) = dialog(cx);
    let log = events(&d, vcx);
    key(vcx, "escape");
    assert_eq!(*log.borrow(), [ForwardEvent::Cancel]);
}

#[gpui::test]
fn rows_and_buttons_are_drawn(cx: &mut TestAppContext) {
    let (_d, vcx) = dialog(cx);
    for sel in [
        "forward-dialog",
        "forward-quote",
        "forward-row-0",
        "forward-submit",
        "forward-cancel",
    ] {
        assert!(vcx.debug_bounds(sel).is_some(), "{sel}");
    }
}

/// A person listed for something the shown name does not say gets it shown,
/// as in the quick switcher.
#[gpui::test]
fn the_people_list_says_which_field_matched(cx: &mut TestAppContext) {
    init(cx);
    let grace = SwitchItem {
        keywords: "Grace\nGrace Example\ngex\nLighthouse design\nu7\n".into(),
        ..item("D1", "Grace", SwitchKind::Direct)
    };
    let items = vec![item("C1", "general", SwitchKind::Channel), grace];
    let (d, vcx) = cx.add_window_view(move |_, cx| ForwardDialog::new(items, Some(quote()), cx));
    vcx.run_until_parked();

    d.update(vcx, |d, cx| d.set_query("lighthouse", cx));
    vcx.run_until_parked();
    d.read_with(vcx, |d, _| {
        let shown = d.shown();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].context.as_deref(), Some("Lighthouse design"));
    });
    assert!(vcx.debug_bounds("forward-field-0").is_some());

    // The name alone explains itself.
    d.update(vcx, |d, cx| d.set_query("grace", cx));
    vcx.run_until_parked();
    d.read_with(vcx, |d, _| assert_eq!(d.shown()[0].context, None));
    assert!(vcx.debug_bounds("forward-field-0").is_none());
}

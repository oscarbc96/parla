//! The composer with live formatting: formatting commands style the text instead of
//! writing markers, and everything outside the input still sees the marker text.

use std::cell::RefCell;
use std::rc::Rc;

use components::composer::{Bold, BulletList, Italic, Underline};
use components::live_format::StyleKind;
use components::text_input::SelectAll;
use components::{Composer, ComposerEvent, ComposerSource};
use domain::test_support::{cid, mid, uid};
use domain::{
    Capabilities, ComposedSpan, ComposedText, ConversationId, Inline, MessageWindow, UserId,
};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

struct Src {
    me: UserId,
    caps: Capabilities,
}

fn mention() -> Inline {
    Inline::User {
        id: uid("U1"),
        label: None,
    }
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
    fn decode(&self, markup: &str) -> ComposedText {
        // `_a_ and <U1>` as the provider would decode it: text with a mention span.
        match markup.strip_suffix("<U1>") {
            Some(head) => ComposedText::new(
                &format!("{head}@Ana"),
                vec![ComposedSpan {
                    range: head.len()..head.len() + 4,
                    inline: mention(),
                }],
            ),
            None => ComposedText::plain(markup),
        }
    }
}

type Events = Rc<RefCell<Vec<ComposerEvent>>>;

fn setup(cx: &mut TestAppContext) -> (Entity<Composer<Src>>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let src = cx.new(|_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
    });
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    let events: Events = Rc::default();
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

fn visible(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.text(cx).to_string())
}

fn marked(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> ComposedText {
    v.read_with(vcx, |c, cx| c.composed(cx))
}

fn select(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext, r: std::ops::Range<usize>) {
    let input = v.read_with(vcx, |c, _| c.input().clone());
    vcx.update(|_, cx| input.update(cx, |i, cx| i.select(r, cx)));
}

fn ranges(
    v: &Entity<Composer<Src>>,
    vcx: &mut VisualTestContext,
    k: StyleKind,
) -> Vec<std::ops::Range<usize>> {
    v.read_with(vcx, |c, cx| c.input().read(cx).styles().ranges(k).to_vec())
}

#[gpui::test]
fn bold_styles_the_selection_and_the_composed_text_has_markers(cx: &mut TestAppContext) {
    let (v, _e, vcx) = setup(cx);
    vcx.simulate_input("hello world");
    select(&v, vcx, 6..11);
    vcx.dispatch_action(Bold);
    assert_eq!(visible(&v, vcx), "hello world");
    assert_eq!(&*marked(&v, vcx).text, "hello *world*");
    assert_eq!(ranges(&v, vcx, StyleKind::Bold), vec![6..11]);
    vcx.dispatch_action(Bold);
    assert_eq!(&*marked(&v, vcx).text, "hello world");
}

#[gpui::test]
fn typed_markers_send_as_the_same_markers(cx: &mut TestAppContext) {
    let (_v, events, vcx) = setup(cx);
    vcx.simulate_input("*hi*");
    vcx.dispatch_action(components::Send);
    let ev = events.borrow();
    let [ComposerEvent::Submit { body }] = ev.as_slice() else {
        panic!("one submit, got {}", ev.len());
    };
    assert_eq!(&*body.text, "*hi*");
}

#[gpui::test]
fn editing_a_message_shows_styles_and_sends_the_same_text_and_spans(cx: &mut TestAppContext) {
    let (v, events, vcx) = setup(cx);
    v.update(vcx, |c, cx| {
        c.begin_edit(mid("C1", "1.000000"), "_a_ and <U1>".into(), cx)
    });
    assert_eq!(visible(&v, vcx), "a and @Ana");
    assert_eq!(ranges(&v, vcx, StyleKind::Italic), vec![0..1]);
    let before = marked(&v, vcx);
    assert_eq!(&*before.text, "_a_ and @Ana");
    assert_eq!(before.spans.len(), 1);
    assert_eq!(before.spans[0].range, 8..12);
    // An unchanged edit cancels; change it so it sends.
    vcx.simulate_input("!");
    vcx.dispatch_action(components::Send);
    let ev = events.borrow();
    let [ComposerEvent::SubmitEdit { body, .. }] = ev.as_slice() else {
        panic!("one edit, got {:?}", ev);
    };
    assert_eq!(&*body.text, "_a_ and @Ana!");
    assert_eq!(body.spans.len(), 1);
    assert_eq!(body.spans[0].range, 8..12);
    assert_eq!(body.spans[0].inline, mention());
}

#[gpui::test]
fn a_draft_round_trips_through_the_input(cx: &mut TestAppContext) {
    let (v, _e, vcx) = setup(cx);
    let draft = ComposedText::new(
        "*hi* @Ana\n> q",
        vec![ComposedSpan {
            range: 5..9,
            inline: mention(),
        }],
    );
    v.update(vcx, |c, cx| c.set_composed(&draft, cx));
    assert_eq!(visible(&v, vcx), "hi @Ana\nq");
    assert_eq!(marked(&v, vcx), draft);
    assert_eq!(
        domain::spans_to_json(&marked(&v, vcx).spans),
        domain::spans_to_json(&draft.spans)
    );
}

#[gpui::test]
fn underline_styles_but_sends_no_markers(cx: &mut TestAppContext) {
    let (v, events, vcx) = setup(cx);
    vcx.simulate_input("plain");
    vcx.dispatch_action(SelectAll);
    vcx.dispatch_action(Underline);
    assert_eq!(ranges(&v, vcx, StyleKind::Underline), vec![0..5]);
    assert_eq!(&*marked(&v, vcx).text, "plain");
    vcx.dispatch_action(components::Send);
    let ev = events.borrow();
    let [ComposerEvent::Submit { body }] = ev.as_slice() else {
        panic!("one submit");
    };
    assert_eq!(&*body.text, "plain");
}

#[gpui::test]
fn underline_has_a_shortcut(cx: &mut TestAppContext) {
    let (v, _e, vcx) = setup(cx);
    vcx.simulate_input("u");
    vcx.dispatch_action(SelectAll);
    let m = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    vcx.simulate_keystrokes(&format!("{m}-u"));
    assert_eq!(ranges(&v, vcx, StyleKind::Underline), vec![0..1]);
}

#[gpui::test]
fn a_caret_toggle_off_inside_bold_types_plain(cx: &mut TestAppContext) {
    let (v, _e, vcx) = setup(cx);
    vcx.simulate_input("*ab*");
    select(&v, vcx, 1..1);
    vcx.dispatch_action(Bold);
    vcx.simulate_input("x");
    assert_eq!(visible(&v, vcx), "axb");
    assert_eq!(ranges(&v, vcx, StyleKind::Bold), vec![0..1, 2..3]);
    assert_eq!(&*marked(&v, vcx).text, "*a*x*b*");
}

#[gpui::test]
fn bullets_still_insert_prefixes(cx: &mut TestAppContext) {
    let (v, _e, vcx) = setup(cx);
    vcx.simulate_input("a");
    vcx.dispatch_action(BulletList);
    assert_eq!(visible(&v, vcx), "\u{2022} a");
    assert_eq!(&*marked(&v, vcx).text, "\u{2022} a");
}

#[gpui::test]
fn an_empty_styled_line_is_not_a_message(cx: &mut TestAppContext) {
    let (v, events, vcx) = setup(cx);
    vcx.dispatch_action(components::composer::Quote);
    vcx.dispatch_action(components::Send);
    assert!(events.borrow().is_empty());
    assert_eq!(visible(&v, vcx), "");
}

#[gpui::test]
fn italic_pending_then_typed_sends_markers(cx: &mut TestAppContext) {
    let (v, _e, vcx) = setup(cx);
    vcx.dispatch_action(Italic);
    vcx.simulate_input("x");
    assert_eq!(&*marked(&v, vcx).text, "_x_");
}

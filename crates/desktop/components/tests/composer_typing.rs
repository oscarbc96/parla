//! The "is typing" line above the composer and the typing signal it sends.

use std::cell::RefCell;
use std::rc::Rc;

use components::{Composer, ComposerSource};
use domain::test_support::{cid, member, mid, uid};
use domain::{Capabilities, ConversationId, Member, MessageTs, MessageWindow, UserId};
use gpui::{AppContext as _, Entity, Focusable as _, TestAppContext, VisualTestContext};

use crate::common::assert_no_frames;

type Sent = Rc<RefCell<Vec<(ConversationId, Option<MessageTs>)>>>;

struct Src {
    me: UserId,
    caps: Capabilities,
    members: Vec<Member>,
    /// Who types in the conversation, and in the thread `5.000000`.
    main: Vec<UserId>,
    thread: Vec<UserId>,
    sent: Sent,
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
    fn typed(&mut self, c: ConversationId, thread: Option<MessageTs>, _: &mut gpui::App) {
        self.sent.borrow_mut().push((c, thread));
    }
    fn typing(&self, c: &ConversationId, thread: Option<&MessageTs>) -> Vec<Option<&Member>> {
        if *c != cid("C1") {
            return Vec::new();
        }
        let who = if thread.is_some() {
            &self.thread
        } else {
            &self.main
        };
        who.iter()
            .map(|u| self.members.iter().find(|m| &m.id == u))
            .collect()
    }
}

fn setup<'a>(
    cx: &'a mut TestAppContext,
    main: &[&str],
    thread: &[&str],
) -> (Entity<Composer<Src>>, Sent, &'a mut VisualTestContext) {
    let (v, _, sent, vcx) = setup_src(cx, main, thread);
    (v, sent, vcx)
}

/// Changes who types in the conversation and tells the composer.
fn set_typers(
    v: &Entity<Composer<Src>>,
    src: &Entity<Src>,
    who: &[&str],
    vcx: &mut VisualTestContext,
) {
    src.update(vcx, |s, _| s.main = who.iter().map(|u| uid(u)).collect());
    // The host repaints the composer when the session changes.
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
}

fn setup_src<'a>(
    cx: &'a mut TestAppContext,
    main: &[&str],
    thread: &[&str],
) -> (
    Entity<Composer<Src>>,
    Entity<Src>,
    Sent,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let sent: Sent = Rc::default();
    let src = cx.new(|_| Src {
        me: uid("u1"),
        caps: Capabilities {
            typing: true,
            ..Default::default()
        },
        members: vec![
            member("u2", "Aiko"),
            member("u3", "Ben"),
            member("u4", "Chen"),
        ],
        main: main.iter().map(|u| uid(u)).collect(),
        thread: thread.iter().map(|u| uid(u)).collect(),
        sent: sent.clone(),
    });
    let session = src.clone();
    let (view, vcx) = cx.add_window_view(move |_w, cx| Composer::new(src, cid("C1"), cx));
    vcx.update(|w, cx| {
        let h = view.read(cx).focus_handle(cx);
        w.focus(&h, cx);
    });
    vcx.run_until_parked();
    (view, session, sent, vcx)
}

fn line(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> Option<String> {
    v.read_with(vcx, |c, cx| c.typing_text(cx))
}

#[gpui::test]
fn nobody_typing_draws_no_line(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, &[], &[]);
    assert_eq!(line(&v, vcx), None);
    assert!(vcx.debug_bounds("composer-typing").is_none());
}

#[gpui::test]
fn one_typer_is_named(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, &["u2"], &[]);
    assert_eq!(line(&v, vcx).as_deref(), Some("Aiko is typing"));
    assert!(vcx.debug_bounds("composer-typing").is_some());
}

#[gpui::test]
fn two_typers_are_both_named(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, &["u2", "u3"], &[]);
    assert_eq!(line(&v, vcx).as_deref(), Some("Aiko and Ben are typing"));
}

#[gpui::test]
fn three_or_more_typers_are_several_people(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, &["u2", "u3", "u4"], &[]);
    assert_eq!(line(&v, vcx).as_deref(), Some("Several people are typing"));
    assert!(vcx.debug_bounds("composer-typing").is_some());
}

#[gpui::test]
fn a_reply_composer_shows_its_threads_typers(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, &["u2"], &["u3"]);
    v.update(vcx, |c, cx| {
        c.set_reply_root(Some(mid("C1", "5.000000")), cx)
    });
    vcx.run_until_parked();
    assert_eq!(line(&v, vcx).as_deref(), Some("Ben is typing"));
}

#[gpui::test]
fn typing_signals_the_conversation_and_thread(cx: &mut TestAppContext) {
    let (v, sent, vcx) = setup(cx, &[], &[]);
    vcx.simulate_input("hi");
    assert_eq!(
        sent.borrow().len(),
        2,
        "every edit is offered; the session throttles"
    );
    assert_eq!(sent.borrow()[0], (cid("C1"), None));
    v.update(vcx, |c, cx| {
        c.set_reply_root(Some(mid("C1", "5.000000")), cx)
    });
    sent.borrow_mut().clear();
    vcx.simulate_input("!");
    assert_eq!(
        sent.borrow().as_slice(),
        [(cid("C1"), Some(MessageTs("5.000000".into())))]
    );
}

#[gpui::test]
fn a_restored_draft_an_edit_or_a_cleared_draft_is_not_typing(cx: &mut TestAppContext) {
    let (v, sent, vcx) = setup(cx, &[], &[]);
    v.update(vcx, |c, cx| c.set_text("restored draft".into(), cx));
    vcx.run_until_parked();
    assert!(sent.borrow().is_empty(), "a restored draft sends nothing");
    v.update(vcx, |c, cx| {
        c.begin_edit(mid("C1", "1.000000"), "sent text".into(), cx)
    });
    vcx.simulate_input("x");
    assert!(
        sent.borrow().is_empty(),
        "editing a sent message sends nothing"
    );
    v.update(vcx, |c, cx| c.set_text(String::new(), cx));
    vcx.simulate_keystrokes("escape");
    // Leaving the edit brings the draft back; clear it for the blank case.
    v.update(vcx, |c, cx| c.set_text(String::new(), cx));
    vcx.simulate_input(" ");
    assert!(sent.borrow().is_empty(), "blank text is not typing");
}

fn height(vcx: &mut VisualTestContext, id: &'static str) -> Option<gpui::Pixels> {
    vcx.debug_bounds(id).map(|b| b.size.height)
}

fn advance(vcx: &mut VisualTestContext, d: std::time::Duration) {
    vcx.executor().advance_clock(d);
    vcx.run_until_parked();
    // The test platform has no display link: draw the frame a real one would.
    vcx.update(|w, _| w.refresh());
    vcx.run_until_parked();
}

#[gpui::test]
fn the_line_grows_in_to_its_settled_height(cx: &mut TestAppContext) {
    let (v, src, _, vcx) = setup_src(cx, &[], &[]);
    set_typers(&v, &src, &["u2"], vcx);
    let start = height(vcx, "composer-typing").expect("drawn at once");
    advance(
        vcx,
        themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1),
    );
    let settled = height(vcx, "composer-typing").expect("drawn");
    assert!(start < settled, "{start:?} grows to {settled:?}");
    // The dots keep pulsing on their own timer, but the grow is over.
    assert_no_frames(vcx);
    // The cap does not clip: the frozen line has the same height.
    vcx.update(|_, cx| components::set_motion(cx, components::Motion::Frozen));
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert_eq!(height(vcx, "composer-typing"), Some(settled));
}

/// The height of the line on the first frame it is drawn, and once settled.
fn entry_heights(
    v: &Entity<Composer<Src>>,
    src: &Entity<Src>,
    vcx: &mut VisualTestContext,
) -> (gpui::Pixels, gpui::Pixels) {
    set_typers(v, src, &["u2"], vcx);
    let first = height(vcx, "composer-typing").expect("drawn at once");
    assert_no_frames(vcx);
    advance(
        vcx,
        themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1),
    );
    (first, height(vcx, "composer-typing").expect("drawn"))
}

#[gpui::test]
fn reduced_motion_draws_the_line_settled_on_the_first_frame(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (v, src, _, vcx) = setup_src(cx, &[], &[]);
    let (first, settled) = entry_heights(&v, &src, vcx);
    assert_eq!(first, settled);
}

#[gpui::test]
fn frozen_motion_draws_the_line_settled_on_the_first_frame(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    let (v, src, _, vcx) = setup_src(cx, &[], &[]);
    let (first, settled) = entry_heights(&v, &src, vcx);
    assert_eq!(first, settled);
}

#[gpui::test]
fn the_line_fades_out_when_typing_stops(cx: &mut TestAppContext) {
    let (v, src, _, vcx) = setup_src(cx, &["u2"], &[]);
    advance(
        vcx,
        themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1),
    );
    assert!(vcx.debug_bounds("typing-dots").is_some());
    set_typers(&v, &src, &[], vcx);
    assert!(
        vcx.debug_bounds("composer-typing").is_none(),
        "no status node"
    );
    assert!(vcx.debug_bounds("composer-typing-leaving").is_some());
    advance(
        vcx,
        themes::metrics::DURATION_FAST + std::time::Duration::from_millis(1),
    );
    assert!(vcx.debug_bounds("composer-typing-leaving").is_none());
    assert!(vcx.debug_bounds("composer-typing").is_none());
    assert!(vcx.debug_bounds("typing-dots").is_none());
    assert_no_frames(vcx);
}

fn typing_opacity(vcx: &mut VisualTestContext) -> f32 {
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let dots = vcx.debug_bounds("typing-dots").expect("dots painted");
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    // Painted bounds are snapped to device pixels.
    let max = themes::metrics::SPACE_2.as_f32() + 0.5;
    quads
        .iter()
        .filter(|q| {
            let x = q.bounds.origin.x.0 / scale;
            let y = q.bounds.origin.y.0 / scale;
            let w = q.bounds.size.width.0 / scale;
            let h = q.bounds.size.height.0 / scale;
            w <= max
                && h <= max
                && x >= dots.left().as_f32() - 1.0
                && y >= dots.top().as_f32() - 1.0
                && x + w <= dots.right().as_f32() + 1.0
                && y + h <= dots.bottom().as_f32() + 1.0
        })
        .filter_map(|q| q.background.as_solid())
        .map(|c| c.a)
        .fold(0.0, f32::max)
}

#[gpui::test]
fn a_shorter_theme_duration_does_not_flash_the_exiting_line(cx: &mut TestAppContext) {
    let (v, src, _, vcx) = setup_src(cx, &["u2"], &[]);
    advance(
        vcx,
        themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1),
    );
    set_typers(&v, &src, &[], vcx);
    advance(vcx, std::time::Duration::from_millis(40));
    let fading = typing_opacity(vcx);
    assert!(fading > 0.0 && fading < 1.0, "mid-fade: {fading}");
    // A linear curve ends at exactly 1; the default one stops a hair short.
    vcx.update(|_, cx| {
        crate::common::apply_theme(
            cx,
            r#""motion.duration.fast": 16, "motion.easing.exit": [0, 0, 1, 1]"#,
        )
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-typing-leaving").is_some());
    assert_eq!(
        typing_opacity(vcx),
        0.0,
        "the finished exit stays invisible until its timer removes it"
    );
}

#[gpui::test]
fn typing_again_cancels_the_exit(cx: &mut TestAppContext) {
    let (v, src, _, vcx) = setup_src(cx, &["u2"], &[]);
    set_typers(&v, &src, &[], vcx);
    advance(vcx, std::time::Duration::from_millis(40));
    set_typers(&v, &src, &["u3"], vcx);
    assert!(vcx.debug_bounds("composer-typing").is_some());
    assert!(vcx.debug_bounds("composer-typing-leaving").is_none());
    advance(vcx, themes::metrics::DURATION_FAST * 2);
    assert!(
        vcx.debug_bounds("composer-typing").is_some(),
        "the old timer is gone"
    );
}

#[gpui::test]
fn reduced_motion_removes_the_line_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let (v, src, _, vcx) = setup_src(cx, &["u2"], &[]);
    assert!(vcx.debug_bounds("composer-typing").is_some());
    set_typers(&v, &src, &[], vcx);
    assert!(vcx.debug_bounds("composer-typing").is_none());
    assert!(vcx.debug_bounds("composer-typing-leaving").is_none());
    assert!(vcx.debug_bounds("typing-dots").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn frozen_motion_removes_the_line_at_once(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    let (v, src, _, vcx) = setup_src(cx, &["u2"], &[]);
    assert!(vcx.debug_bounds("composer-typing").is_some());
    set_typers(&v, &src, &[], vcx);
    assert!(vcx.debug_bounds("composer-typing").is_none());
    assert!(vcx.debug_bounds("composer-typing-leaving").is_none());
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_repaint_of_the_composer_does_not_replay_the_fade(cx: &mut TestAppContext) {
    let (v, src, _, vcx) = setup_src(cx, &[], &[]);
    set_typers(&v, &src, &["u2"], vcx);
    advance(
        vcx,
        themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1),
    );
    let settled = height(vcx, "composer-typing").expect("drawn");
    // Another typer joins, and the draft changes: both repaint the composer.
    set_typers(&v, &src, &["u2", "u3"], vcx);
    assert_eq!(height(vcx, "composer-typing"), Some(settled));
    vcx.simulate_input("hi");
    vcx.run_until_parked();
    assert_eq!(height(vcx, "composer-typing"), Some(settled));
}

fn long_names(src: &Entity<Src>, vcx: &mut VisualTestContext) {
    src.update(vcx, |s, _| {
        s.members = vec![
            member("u2", &"Alexandria Montgomery Featherstonehaugh ".repeat(4)),
            member(
                "u3",
                &"Bartholomew Wolfeschlegelsteinhausenberger ".repeat(4),
            ),
        ];
    });
}

#[gpui::test]
fn a_wrapped_line_keeps_its_height_and_leaves_without_a_jump(cx: &mut TestAppContext) {
    let (v, src, _, vcx) = setup_src(cx, &[], &[]);
    long_names(&src, vcx);
    let settle = themes::metrics::DURATION_BASE + std::time::Duration::from_millis(1);
    vcx.simulate_resize(gpui::size(gpui::px(1000.0), gpui::px(600.0)));
    set_typers(&v, &src, &["u2"], vcx);
    advance(vcx, settle);
    let one_line = height(vcx, "composer-typing").expect("drawn");
    vcx.simulate_resize(gpui::size(gpui::px(260.0), gpui::px(600.0)));
    set_typers(&v, &src, &["u2", "u3"], vcx);
    advance(vcx, settle);
    advance(vcx, settle);
    let settled = height(vcx, "composer-typing").expect("drawn");
    assert!(settled > one_line, "{settled:?} wraps past {one_line:?}");
    vcx.update(|_, cx| components::set_motion(cx, components::Motion::Frozen));
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    assert_eq!(height(vcx, "composer-typing"), Some(settled));
    vcx.update(|_, cx| components::set_motion(cx, components::Motion::Live));
    v.update(vcx, |_, cx| cx.notify());
    vcx.run_until_parked();
    advance(vcx, settle);
    // The fade-out starts at the height the line settled at.
    set_typers(&v, &src, &[], vcx);
    assert_eq!(height(vcx, "composer-typing-leaving"), Some(settled));
}

#[gpui::test]
fn switching_conversation_drops_the_line_without_a_fade(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, &["u2"], &[]);
    assert!(vcx.debug_bounds("composer-typing").is_some());
    v.update(vcx, |c, cx| c.set_conversation(cid("C2"), cx));
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-typing-leaving").is_none());
    assert!(vcx.debug_bounds("composer-typing").is_none());
    assert!(vcx.debug_bounds("typing-dots").is_none());
}

#[gpui::test]
fn opening_a_thread_drops_the_line_without_a_fade(cx: &mut TestAppContext) {
    let (v, _, vcx) = setup(cx, &["u2"], &[]);
    v.update(vcx, |c, cx| {
        c.set_reply_root(Some(mid("C1", "5.000000")), cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-typing-leaving").is_none());
    assert!(vcx.debug_bounds("typing-dots").is_none());
}

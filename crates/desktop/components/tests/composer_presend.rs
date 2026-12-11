//! Pre-send checks (board PluginPanel): Send asks the session's checks
//! first; findings show in a strip above the composer with Fix, Send
//! anyway and Edit; a clean draft goes out as before.

use std::cell::RefCell;
use std::rc::Rc;

use components::presend::PresendFinding;
use components::{Composer, ComposerEvent, ComposerSource, Send};
use domain::test_support::{cid, uid};
use domain::{Capabilities, ConversationId, MessageWindow, UserId};
use gpui::{AppContext as _, Entity, Focusable as _, Task, TestAppContext, VisualTestContext};

type Events = Rc<RefCell<Vec<ComposerEvent>>>;
type Checked = Rc<RefCell<Vec<String>>>;

struct Src {
    me: UserId,
    caps: Capabilities,
    /// `None`: no plugin checks drafts.
    findings: Option<Vec<PresendFinding>>,
    checked: Checked,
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
    fn presend_check(
        &mut self,
        draft: &str,
        _: &mut gpui::App,
    ) -> Option<Task<Vec<PresendFinding>>> {
        let findings = self.findings.clone()?;
        self.checked.borrow_mut().push(draft.to_owned());
        Some(Task::ready(findings))
    }
}

fn finding(range: std::ops::Range<usize>, fix: Option<&str>) -> PresendFinding {
    PresendFinding {
        plugin: "Spellguard".into(),
        range,
        message: "\"tomorow\" looks misspelled".into(),
        fix: fix.map(Into::into),
    }
}

fn setup(
    cx: &mut TestAppContext,
    findings: Option<Vec<PresendFinding>>,
) -> (
    Entity<Composer<Src>>,
    Events,
    Checked,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let checked = Checked::default();
    let c = checked.clone();
    let src = cx.new(move |_| Src {
        me: uid("u0"),
        caps: Capabilities::default(),
        findings,
        checked: c,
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
    (view, events, checked, vcx)
}

fn text(v: &Entity<Composer<Src>>, vcx: &mut VisualTestContext) -> String {
    v.read_with(vcx, |c, cx| c.text(cx).to_string())
}

fn sent(events: &Events) -> Vec<String> {
    events
        .borrow()
        .iter()
        .filter_map(|e| match e {
            ComposerEvent::Submit { body } => Some(body.text.to_string()),
            _ => None,
        })
        .collect()
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
    vcx.run_until_parked();
    let b = vcx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    vcx.simulate_click(b.center(), gpui::Modifiers::default());
    vcx.run_until_parked();
}

const DRAFT: &str = "Tagging tomorow morning";

#[gpui::test]
fn without_checks_send_goes_out_at_once(cx: &mut TestAppContext) {
    let (_v, events, checked, vcx) = setup(cx, None);
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert_eq!(sent(&events), [DRAFT]);
    assert!(checked.borrow().is_empty());
    assert!(vcx.debug_bounds("composer-presend").is_none());
}

#[gpui::test]
fn a_clean_draft_is_checked_then_sent(cx: &mut TestAppContext) {
    let (v, events, checked, vcx) = setup(cx, Some(Vec::new()));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert_eq!(checked.borrow().as_slice(), [DRAFT]);
    assert_eq!(sent(&events), [DRAFT]);
    assert_eq!(text(&v, vcx), "");
    assert!(vcx.debug_bounds("composer-presend").is_none());
}

#[gpui::test]
fn a_finding_holds_the_message_and_shows_the_strip(cx: &mut TestAppContext) {
    let (v, events, _, vcx) = setup(cx, Some(vec![finding(8..15, Some("tomorrow"))]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert!(sent(&events).is_empty(), "nothing is sent yet");
    assert_eq!(text(&v, vcx), DRAFT, "the draft stays");
    assert!(vcx.debug_bounds("composer-presend").is_some());
    let shown = v.read_with(vcx, |c, cx| c.presend_text(cx));
    assert_eq!(
        shown.as_deref(),
        Some("\"tomorow\" looks misspelled · from Spellguard plugin")
    );
}

#[gpui::test]
fn fix_applies_the_replacement_and_closes_the_strip(cx: &mut TestAppContext) {
    let (v, events, _, vcx) = setup(cx, Some(vec![finding(8..15, Some("tomorrow"))]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    click(vcx, "composer-presend-fix");
    assert_eq!(text(&v, vcx), "Tagging tomorrow morning");
    assert!(vcx.debug_bounds("composer-presend").is_none());
    assert!(sent(&events).is_empty(), "Fix does not send");
}

#[gpui::test]
fn fix_moves_the_next_finding_with_the_text(cx: &mut TestAppContext) {
    let (v, _, _, vcx) = setup(
        cx,
        Some(vec![
            finding(8..15, Some("tomorrow")),
            finding(16..23, Some("evening")),
        ]),
    );
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    click(vcx, "composer-presend-fix");
    assert_eq!(text(&v, vcx), "Tagging tomorrow morning");
    // The second finding now starts one byte later.
    click(vcx, "composer-presend-fix");
    assert_eq!(text(&v, vcx), "Tagging tomorrow evening");
}

#[gpui::test]
fn a_finding_without_a_fix_has_no_fix_button(cx: &mut TestAppContext) {
    let (_v, _, _, vcx) = setup(cx, Some(vec![finding(8..15, None)]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-presend").is_some());
    assert!(vcx.debug_bounds("composer-presend-fix").is_none());
}

#[gpui::test]
fn send_anyway_sends_the_draft_as_typed(cx: &mut TestAppContext) {
    let (v, events, checked, vcx) = setup(cx, Some(vec![finding(8..15, Some("tomorrow"))]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    click(vcx, "composer-presend-send-anyway");
    assert_eq!(sent(&events), [DRAFT]);
    assert_eq!(checked.borrow().len(), 1, "not checked again");
    assert_eq!(text(&v, vcx), "");
    assert!(vcx.debug_bounds("composer-presend").is_none());
}

#[gpui::test]
fn edit_dismisses_the_strip_and_keeps_the_draft(cx: &mut TestAppContext) {
    let (v, events, _, vcx) = setup(cx, Some(vec![finding(8..15, Some("tomorrow"))]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    click(vcx, "composer-presend-edit");
    assert!(vcx.debug_bounds("composer-presend").is_none());
    assert_eq!(text(&v, vcx), DRAFT);
    assert!(sent(&events).is_empty());
}

#[gpui::test]
fn typing_dismisses_the_strip(cx: &mut TestAppContext) {
    let (_v, events, _, vcx) = setup(cx, Some(vec![finding(8..15, Some("tomorrow"))]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-presend").is_some());
    vcx.simulate_input("!");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-presend").is_none());
    assert!(sent(&events).is_empty());
}

/// A late editor result is not taken while the findings strip holds the draft.
#[gpui::test]
fn a_late_editor_result_waits_out_the_findings_strip(cx: &mut TestAppContext) {
    let (v, _events, _checked, vcx) = setup(cx, Some(vec![finding(8..15, None)]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-presend").is_some());
    let base = domain::ComposedText::plain(DRAFT);
    let taken = v.update(vcx, |c, cx| {
        c.take_late_edit(&base, &domain::ComposedText::plain("late"), cx)
    });
    assert!(!taken);
    assert_eq!(text(&v, vcx), DRAFT);
}

/// Typing closes the strip from the input's own observer, which settles a
/// pending late result there: it is older than the typing, so it is dropped
/// (no re-entrant draft write, no panic), and nothing returns later.
#[gpui::test]
fn typing_over_the_strip_drops_a_pending_late_result(cx: &mut TestAppContext) {
    let (v, _events, _checked, vcx) = setup(cx, Some(vec![finding(8..15, None)]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    let base = domain::ComposedText::plain(DRAFT);
    let late = domain::ComposedText::plain("late");
    assert!(!v.update(vcx, |c, cx| c.take_late_edit(&base, &late, cx)));
    vcx.simulate_input("!");
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-presend").is_none());
    assert_eq!(text(&v, vcx), format!("{DRAFT}!"));
    vcx.simulate_input("?");
    vcx.run_until_parked();
    assert_eq!(text(&v, vcx), format!("{DRAFT}!?"));
}

/// A late result pending behind the strip is dropped by typing over it, even
/// when the typing returns to the baseline: a later strip ending (Edit) must
/// not take it.
#[gpui::test]
fn typing_over_the_strip_drops_the_pending_result_for_good(cx: &mut TestAppContext) {
    let (v, _events, _checked, vcx) = setup(cx, Some(vec![finding(8..15, None)]));
    vcx.simulate_input(DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    let base = domain::ComposedText::plain(DRAFT);
    let late = domain::ComposedText::plain("late");
    assert!(!v.update(vcx, |c, cx| c.take_late_edit(&base, &late, cx)));
    vcx.simulate_input("!");
    vcx.simulate_keystrokes("backspace");
    vcx.run_until_parked();
    assert_eq!(text(&v, vcx), DRAFT);
    vcx.dispatch_action(Send);
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("composer-presend").is_some());
    click(vcx, "composer-presend-edit");
    assert!(vcx.debug_bounds("composer-presend").is_none());
    assert_eq!(text(&v, vcx), DRAFT);
}

#[gpui::test]
fn fix_gives_the_replacement_the_styles_of_the_replaced_text(cx: &mut TestAppContext) {
    let (v, _events, _, vcx) = setup(cx, Some(vec![finding(3..9, Some("[x]"))]));
    vcx.simulate_input("*my secret* ok");
    // The caret sits after plain text, so its pending set is empty.
    vcx.dispatch_action(Send);
    click(vcx, "composer-presend-fix");
    assert_eq!(text(&v, vcx), "my [x] ok");
    assert_eq!(
        &*v.read_with(vcx, |c, cx| c.composed(cx)).text,
        "*my [x]* ok"
    );
}

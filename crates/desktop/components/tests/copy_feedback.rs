//! Copy feedback: a press copies, the button shows a check and "Copied",
//! and it goes back after `DURATION_FEEDBACK` on one one-shot timer.

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use components::controls::IconButtonSize;
use components::copy_feedback;
use gpui::{
    AssetSource, ClipboardItem, Context, IntoElement, Modifiers, NoopTextSystem, Render,
    SharedString, TestApp, TestAppContext, VisualTestContext, Window, div, prelude::*,
};
use themes::metrics::{DURATION_BASE, DURATION_FEEDBACK};

use crate::common::{assert_no_frames, frames_requested};

struct Host;

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use themes::ActiveTheme as _;
        div()
            .size_full()
            .child(
                copy_feedback::copy_icon_button(
                    "copy-a",
                    "key-a".into(),
                    "Copy it",
                    IconButtonSize::Large,
                    cx.theme(),
                    cx,
                    |_| Some(ClipboardItem::new_string("hello".into())),
                )
                .debug_selector(|| "copy-a".into()),
            )
            .child(
                copy_feedback::copy_icon_button(
                    "copy-b",
                    "key-b".into(),
                    "Copy other",
                    IconButtonSize::Large,
                    cx.theme(),
                    cx,
                    |_| Some(ClipboardItem::new_string("other".into())),
                )
                .debug_selector(|| "copy-b".into()),
            )
    }
}

/// Every icon is a square, so that it is painted.
struct Squares;

impl AssetSource for Squares {
    fn load(&self, _: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        const SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24" fill="#000"/></svg>"##;
        Ok(Some(Cow::Borrowed(SVG)))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// The check is painted at its full size from the first frame and grows by
/// scale. It has its own app, as it needs assets.
#[test]
fn the_check_pops_by_scale() {
    let mut app = TestApp::with_text_system_and_assets(Arc::new(NoopTextSystem), Arc::new(Squares));
    app.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let mut window = app.open_window(|_, _| Host);
    app.update(|cx| copy_feedback::succeed("key-a", cx));
    // The scale each painted icon is under.
    let mut scales = || {
        window.update(|_, w, _| w.refresh());
        window.draw();
        window.update(|_, w, _| {
            w.painted_scene()
                .monochrome_sprites
                .iter()
                .map(|s| s.transformation.rotation_scale[0][0])
                .collect::<Vec<_>>()
        })
    };
    let first = scales();
    assert_eq!(first.len(), 2, "{first:?}");
    let popping: Vec<f32> = first.into_iter().filter(|s| *s != 1.0).collect();
    assert!(
        matches!(popping[..], [s] if (s - 0.6).abs() < 0.01),
        "{popping:?}"
    );
    // The pop curve goes above 1 before it settles.
    app.advance_clock(Duration::from_millis(105));
    app.run_until_parked();
    let near_the_end = scales();
    assert!(near_the_end.iter().any(|s| *s > 1.01), "{near_the_end:?}");
    app.advance_clock(DURATION_BASE);
    app.run_until_parked();
    assert_eq!(scales(), [1.0, 1.0]);
}

fn open(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| Host);
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    vcx
}

fn press(vcx: &mut VisualTestContext, selector: &'static str) {
    let at = vcx.debug_bounds(selector).expect(selector).center();
    vcx.simulate_click(at, Modifiers::none());
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn advance(vcx: &mut VisualTestContext, by: Duration) {
    vcx.executor().advance_clock(by);
    vcx.run_until_parked();
    vcx.update(|w, cx| w.draw(cx).clear(cx));
}

fn shows_check(vcx: &mut VisualTestContext) -> bool {
    vcx.debug_bounds("copy-feedback-copied").is_some()
}

fn copied(vcx: &mut VisualTestContext, key: &'static str) -> bool {
    vcx.update(|_, cx| copy_feedback::is_copied(key, cx))
}

#[gpui::test]
fn a_press_copies_and_shows_copied_then_reverts(cx: &mut TestAppContext) {
    let vcx = open(cx);
    assert!(!shows_check(vcx));
    press(vcx, "copy-a");
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()),
        Some("hello".to_string())
    );
    assert!(copied(vcx, "key-a"));
    assert!(!copied(vcx, "key-b"));
    assert!(shows_check(vcx), "the drawn state shows the check");
    advance(vcx, DURATION_FEEDBACK - Duration::from_millis(10));
    assert!(shows_check(vcx), "still copied just before the delay");
    advance(vcx, Duration::from_millis(20));
    assert!(!shows_check(vcx), "the drawn state went back");
    assert!(!copied(vcx, "key-a"));
    assert_no_frames(vcx);
}

#[gpui::test]
fn the_fade_ends_and_asks_for_no_more_frames(cx: &mut TestAppContext) {
    let vcx = open(cx);
    press(vcx, "copy-a");
    assert!(frames_requested(vcx) > 0, "fading");
    advance(vcx, DURATION_BASE + Duration::from_millis(1));
    assert!(shows_check(vcx), "the end state is the check");
    assert_no_frames(vcx);
}

#[gpui::test]
fn reduce_motion_swaps_without_a_frame(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    let vcx = open(cx);
    press(vcx, "copy-a");
    assert!(shows_check(vcx));
    assert_no_frames(vcx);
}

#[gpui::test]
fn a_second_press_restarts_the_delay(cx: &mut TestAppContext) {
    let vcx = open(cx);
    press(vcx, "copy-a");
    advance(vcx, DURATION_FEEDBACK / 2);
    press(vcx, "copy-a");
    advance(vcx, DURATION_FEEDBACK / 2 + Duration::from_millis(10));
    assert!(shows_check(vcx), "the first timer must not end the second");
    advance(vcx, DURATION_FEEDBACK / 2);
    assert!(!shows_check(vcx));
}

#[gpui::test]
fn pressing_another_button_moves_the_confirmation(cx: &mut TestAppContext) {
    let vcx = open(cx);
    press(vcx, "copy-a");
    press(vcx, "copy-b");
    assert!(!copied(vcx, "key-a"));
    assert!(copied(vcx, "key-b"));
    assert_eq!(
        vcx.read_from_clipboard().and_then(|c| c.text()),
        Some("other".to_string())
    );
}

#[gpui::test]
fn nothing_is_pending_after_the_revert(cx: &mut TestAppContext) {
    let vcx = open(cx);
    assert!(!vcx.update(|_, cx| copy_feedback::pending(cx)), "idle");
    press(vcx, "copy-a");
    assert!(vcx.update(|_, cx| copy_feedback::pending(cx)));
    advance(vcx, DURATION_FEEDBACK + Duration::from_millis(1));
    assert!(!vcx.update(|_, cx| copy_feedback::pending(cx)));
}

#[gpui::test]
fn reduced_motion_still_swaps(cx: &mut TestAppContext) {
    cx.update(|cx| components::set_motion(cx, components::Motion::Frozen));
    let vcx = open(cx);
    press(vcx, "copy-a");
    assert!(shows_check(vcx));
    assert_no_frames(vcx);
    advance(vcx, DURATION_BASE);
    assert!(shows_check(vcx));
}

#[gpui::test]
fn the_label_and_live_region_say_copied(cx: &mut TestAppContext) {
    let vcx = open(cx);
    assert!(vcx.debug_bounds("copy-feedback-live").is_none());
    press(vcx, "copy-a");
    assert!(vcx.debug_bounds("copy-feedback-live").is_some());
    let l = vcx.update(|_, cx| copy_feedback::copied_text(cx));
    assert_eq!(l.as_ref(), "Copied");
    advance(vcx, DURATION_FEEDBACK + Duration::from_millis(1));
    assert!(vcx.debug_bounds("copy-feedback-live").is_none());
}

/// Source files that may write the clipboard themselves (see the module doc
/// of `components::copy_feedback`): everything else goes through the helper.
const CLIPBOARD_EXCEPTIONS: &[&str] = &[
    "crates/desktop/components/src/copy_feedback.rs",
    // Menu items that copy and close the menu: the "Link copied" toast.
    "crates/desktop/components/src/toast_stack.rs",
    // Cut and copy while editing text.
    "crates/desktop/components/src/text_input/",
    // The copy of selected message text: a key, no button.
    "crates/desktop/components/src/text_selection.rs",
    // The plugin API's copy request: no button.
    "crates/desktop/plugin_runtime/src/ui.rs",
];

fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_copy_button_writes_the_clipboard_outside_the_helper() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut roots = vec![root.join("apps/desktop/src")];
    for e in std::fs::read_dir(root.join("crates/desktop"))
        .unwrap()
        .flatten()
    {
        roots.push(e.path().join("src"));
    }
    let mut files = Vec::new();
    for r in &roots {
        rust_files(r, &mut files);
    }
    assert!(files.len() > 100, "the scan found the sources");
    let mut offenders = Vec::new();
    for f in files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/")
            .replace("../", "");
        let rel = rel.trim_start_matches("./").to_string();
        if CLIPBOARD_EXCEPTIONS.iter().any(|x| rel.starts_with(x)) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap();
        if text.contains("write_to_clipboard") {
            offenders.push(rel);
        }
    }
    assert!(
        offenders.is_empty(),
        "copy through components::copy_feedback::copy (or add a documented exception): {offenders:?}"
    );
}

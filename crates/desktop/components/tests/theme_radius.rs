//! A view draws the corner radius the theme file sets.

use components::controls::check_box;
use components::live_format::StyleKind;
use components::text_input::TextInput;
use components::{RegionOverlay, ShareRect};
use gpui::{
    Context, EntityInputHandler as _, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, TestAppContext, VisualTestContext, Window, div,
};
use themes::ActiveTheme as _;

use crate::common;

struct Ticked;

impl Render for Ticked {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        div()
            .flex()
            .flex_col()
            .items_start()
            .size_full()
            .child(
                check_box("box", true, &colors, colors.border)
                    .debug_selector(|| "box".to_string()),
            )
    }
}

/// The top left corner radius, in logical px, of the box drawn at `box`.
fn corner(cx: &mut VisualTestContext) -> f32 {
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let b = cx.debug_bounds("box").expect("check box drawn");
    let (scale, quads) = cx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    // A box is painted as several quads over its bounds (a square one as plain
    // strips without border widths): the radius is the largest among them.
    let near = |a: f32, b: gpui::Pixels| (a - b.as_f32() * scale).abs() < 1.0;
    let radius = quads
        .iter()
        .filter(|q| {
            near(q.bounds.origin.x.0, b.origin.x)
                && near(q.bounds.origin.y.0, b.origin.y)
                && near(q.bounds.size.width.0, b.size.width)
        })
        .map(|q| q.corner_radii.top_left.0 / scale)
        .reduce(f32::max);
    radius.expect("the box's quad")
}

#[gpui::test]
fn a_check_box_has_the_radius_of_the_theme(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
    let (_view, vcx) = cx.add_window_view(|_, _| Ticked);
    assert_eq!(corner(vcx), 6.0);
    for (style, radius) in [(r#""radius.sm": 0"#, 0.0), (r#""radius.sm": 9"#, 9.0)] {
        vcx.update(|_, cx| common::apply_theme(cx, style));
        assert_eq!(corner(vcx), radius, "{style}");
    }
}

fn setup(cx: &mut TestAppContext) {
    cx.update(|cx| {
        themes::init_default(cx);
        components::init(cx);
    });
}

#[gpui::test]
fn a_one_line_code_block_rounds_no_further_than_half_its_height(cx: &mut TestAppContext) {
    setup(cx);
    let (input, vcx) = cx.add_window_view(|_, cx| {
        let mut input = TextInput::new(cx);
        input.set_live_format(true);
        input
    });
    for c in "```\ncode".chars() {
        let c = c.to_string();
        vcx.update(|w, cx| input.update(cx, |t, cx| t.replace_text_in_range(None, &c, w, cx)));
    }
    assert_eq!(
        input.read_with(vcx, |t, _| t.styles().ranges(StyleKind::CodeBlock).len()),
        1
    );
    vcx.update(|_, cx| common::apply_theme(cx, r#""radius.md": 32"#));
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    // The block's ground is the only bordered quad of a bare input.
    let block = quads
        .iter()
        .find(|q| q.border_widths.top.0 > 0.0)
        .expect("the code block's ground");
    let half = block.bounds.size.height.0 / 2.0 / scale;
    assert!(half < 32.0, "a one-line block, got half height {half}");
    let radius = block.corner_radii.top_left.0 / scale;
    assert!((radius - half).abs() < 0.5, "radius {radius}, half {half}");
}

#[gpui::test]
fn a_small_region_has_one_radius_for_frame_masks_and_dots(cx: &mut TestAppContext) {
    setup(cx);
    cx.update(|cx| common::apply_theme(cx, r#""radius.lg": 32"#));
    let region = ShareRect {
        x: 100,
        y: 100,
        width: 40,
        height: 40,
    };
    let (_view, vcx) = cx.add_window_view(|window, cx| {
        let size = window.viewport_size();
        RegionOverlay::new(
            (f32::from(size.width) as u32, f32::from(size.height) as u32),
            Some(region),
            cx,
        )
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let (scale, quads) = vcx.update(|w, _| (w.scale_factor(), w.painted_quads()));
    // The four corner masks (each painted as more than one quad) are the only thick borders of the overlay.
    let masks: Vec<f32> = quads
        .iter()
        .map(|q| q.border_widths.top.0 / scale)
        .filter(|w| *w > 8.0)
        .collect();
    assert!(masks.len() >= 4, "{masks:?}");
    assert!(masks.iter().all(|w| *w == 20.0), "{masks:?}");
    let dot = vcx
        .debug_bounds("region-dot-NorthWest")
        .expect("corner dot");
    let inward = dot.center().x.as_f32() - 100.0;
    let arc = 20.0 * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
    assert!((inward - arc).abs() < 1.0, "inward {inward}, arc {arc}");
}

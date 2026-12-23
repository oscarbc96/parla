use components::chip::{pill, quad, row_rects};
use gpui::{Bounds, point, px, size};
use themes::metrics::SPACE_1;

#[test]
fn a_pill_pads_the_glyphs_and_stays_inside_its_line() {
    let row = Bounds::new(point(px(20.0), px(40.0)), size(px(50.0), px(20.0)));
    let p = pill(row);
    assert_eq!(p.origin, point(px(20.0) - SPACE_1, px(41.0)));
    assert_eq!(p.size, size(px(50.0) + SPACE_1 * 2.0, px(18.0)));
}

#[test]
fn a_range_has_one_rect_per_row_it_wraps_over() {
    // Four 10px glyphs per 20px row; the position at a wrap is the row's end.
    let pos = |i: usize| {
        let row = i.saturating_sub(1) / 4;
        Some(point(
            px(((i - row * 4) * 10) as f32),
            px(row as f32 * 20.0),
        ))
    };
    let rects = row_rects("abcdefgh", 2..6, pos, px(0.0), px(20.0));
    let r = |x, y, w| Bounds::new(point(px(x), px(y)), size(px(w), px(20.0)));
    assert_eq!(rects, vec![r(20.0, 0.0, 20.0), r(0.0, 20.0, 20.0)]);
    assert!(row_rects("abcdefgh", 3..3, pos, px(0.0), px(20.0)).is_empty());
}

#[test]
fn a_pill_is_rounded_no_further_than_half_its_side() {
    // `paint_quad` does not clamp: an oversized radius paints nothing.
    for width in [px(50.0), px(2.0)] {
        let row = Bounds::new(point(px(0.0), px(0.0)), size(width, px(20.0)));
        let q = quad(row, gpui::red());
        let max = q.bounds.size.width.min(q.bounds.size.height) / 2.0;
        assert_eq!(q.corner_radii.top_left, max);
        assert_eq!(q.corner_radii.bottom_right, max);
    }
}

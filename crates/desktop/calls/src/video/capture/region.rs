//! Region geometry: a rectangle of one display, in points, and its pixels.

/// The smallest side a region may have, in points.
pub const MIN_REGION_POINTS: u32 = 32;

/// A rectangle in points, display-local: (0, 0) is the display's top left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// One axis: the span `[pos, pos + len)` raised to the minimum length, cut to
/// `max` and moved inside `0..max`.
fn fit_axis(pos: u32, len: u32, max: u32) -> (u32, u32) {
    let len = len.max(MIN_REGION_POINTS).min(max);
    (pos.min(max - len), len)
}

impl RegionRect {
    /// Clamped into a display of `width` x `height` points (moved in first,
    /// then cut); `None` when the display is smaller than
    /// [`MIN_REGION_POINTS`] on a side.
    pub fn clamp_to(self, width: u32, height: u32) -> Option<RegionRect> {
        if width < MIN_REGION_POINTS || height < MIN_REGION_POINTS {
            return None;
        }
        let (x, w) = fit_axis(self.x, self.width, width);
        let (y, h) = fit_axis(self.y, self.height, height);
        Some(RegionRect {
            x,
            y,
            width: w,
            height: h,
        })
    }

    /// The bounds of the share border's window: this rect inflated by
    /// `border` points on every side and cut to a display of `display`
    /// points, so the frame lies just outside the captured rect.
    ///
    /// Both the rect and the result are display-local points: (0, 0) is the
    /// display's top left, not the global desktop origin. GPUI places a
    /// window relative to the display named by its `display_id`, so the
    /// result is used as the window's bounds as it is, whatever the
    /// display's own global origin (it may be negative). Where the rect
    /// touches the display's edge the frame is cut there.
    pub fn border_frame(self, border: u32, display: (u32, u32)) -> RegionRect {
        let axis = |pos: u32, len: u32, max: u32| {
            let near = pos.saturating_sub(border).min(max);
            let far = pos.saturating_add(len).saturating_add(border).min(max);
            (near, far.saturating_sub(near))
        };
        let (x, width) = axis(self.x, self.width, display.0);
        let (y, height) = axis(self.y, self.height, display.1);
        RegionRect {
            x,
            y,
            width,
            height,
        }
    }

    /// The rect in the display's pixels at `scale` (pixels per point, 2.0 on
    /// Retina) as `(x, y, width, height)`: origin floored, far edge ceiled,
    /// width and height rounded up to even (the H.264 encoder needs even
    /// sizes) without passing the display's pixel size `display_px`.
    pub fn to_pixels(self, scale: f64, display_px: (u32, u32)) -> (u32, u32, u32, u32) {
        let axis = |pos: u32, len: u32, max: u32| {
            let near = (f64::from(pos) * scale).floor() as u32;
            let far = (f64::from(pos + len) * scale).ceil() as u32;
            let len = ((far.saturating_sub(near) + 1) & !1).min(max & !1);
            (near.min(max - len), len)
        };
        let (x, w) = axis(self.x, self.width, display_px.0);
        let (y, h) = axis(self.y, self.height, display_px.1);
        (x, y, w, h)
    }
}

/// A region as pixels of its display: where to cut and how big to deliver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegionCrop {
    /// `(x, y, width, height)` in the display's pixels (even size).
    pub crop: (u32, u32, u32, u32),
    /// The delivered frame size: the crop fitted into the request's box.
    pub output: (u32, u32),
}

/// Turns a region request into the pixel crop of a display that is
/// `display_px` pixels at `scale` pixels per point, and the output size
/// within `max` (aspect kept, never scaled up). `None` when the display is
/// too small to hold a region ([`MIN_REGION_POINTS`]).
pub fn region_crop(
    display_px: (u32, u32),
    scale: f64,
    rect: RegionRect,
    max: (u32, u32),
) -> Option<RegionCrop> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let points = |px: u32| (f64::from(px) / scale).round() as u32;
    let rect = rect.clamp_to(points(display_px.0), points(display_px.1))?;
    let crop = rect.to_pixels(scale, display_px);
    let output = super::convert::fit_within(crop.2, crop.3, max.0, max.1);
    Some(RegionCrop { crop, output })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: u32, y: u32, width: u32, height: u32) -> RegionRect {
        RegionRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn clamp_keeps_a_rect_inside() {
        assert_eq!(
            r(10, 20, 100, 80).clamp_to(800, 600),
            Some(r(10, 20, 100, 80))
        );
    }

    #[test]
    fn clamp_moves_an_overhanging_rect_in() {
        assert_eq!(
            r(750, 20, 100, 80).clamp_to(800, 600),
            Some(r(700, 20, 100, 80))
        );
        assert_eq!(
            r(10, 580, 100, 80).clamp_to(800, 600),
            Some(r(10, 520, 100, 80))
        );
    }

    #[test]
    fn clamp_cuts_a_rect_larger_than_the_display() {
        assert_eq!(
            r(50, 50, 2000, 900).clamp_to(800, 600),
            Some(r(0, 0, 800, 600))
        );
    }

    #[test]
    fn clamp_raises_to_the_minimum_side() {
        assert_eq!(r(5, 5, 10, 1).clamp_to(800, 600), Some(r(5, 5, 32, 32)));
        assert_eq!(
            r(790, 595, 32, 32).clamp_to(800, 600),
            Some(r(768, 568, 32, 32))
        );
    }

    #[test]
    fn clamp_refuses_a_display_smaller_than_the_minimum() {
        assert_eq!(r(0, 0, 32, 32).clamp_to(31, 600), None);
        assert_eq!(r(0, 0, 32, 32).clamp_to(800, 16), None);
        assert_eq!(r(0, 0, 32, 32).clamp_to(32, 32), Some(r(0, 0, 32, 32)));
    }

    #[test]
    fn the_border_frame_is_the_rect_grown_by_the_border() {
        assert_eq!(
            r(100, 50, 300, 200).border_frame(4, (1440, 900)),
            r(96, 46, 308, 208)
        );
    }

    #[test]
    fn the_border_frame_is_cut_at_the_display_edges() {
        // Touching the top left: nothing to grow into on those sides.
        assert_eq!(
            r(0, 2, 300, 200).border_frame(4, (1440, 900)),
            r(0, 0, 304, 206)
        );
        // Touching the bottom right.
        assert_eq!(
            r(1140, 700, 300, 200).border_frame(4, (1440, 900)),
            r(1136, 696, 304, 204)
        );
        // The whole display.
        assert_eq!(
            r(0, 0, 1440, 900).border_frame(4, (1440, 900)),
            r(0, 0, 1440, 900)
        );
    }

    #[test]
    fn the_border_frame_stays_display_local_on_a_display_off_the_origin() {
        // A rect of a display that sits left of and above the primary one is
        // still framed in its own (0, 0) space: no global offset enters.
        assert_eq!(
            r(100, 100, 400, 300).border_frame(4, (1920, 1080)),
            r(96, 96, 408, 308)
        );
    }

    #[test]
    fn pixels_at_scale_one() {
        assert_eq!(
            r(10, 20, 100, 80).to_pixels(1.0, (800, 600)),
            (10, 20, 100, 80)
        );
    }

    #[test]
    fn pixels_at_retina_scale() {
        assert_eq!(
            r(10, 20, 100, 80).to_pixels(2.0, (1600, 1200)),
            (20, 40, 200, 160)
        );
    }

    #[test]
    fn pixels_round_to_even_at_a_fractional_scale() {
        // x 5*1.5 = 7.5 -> 7; far (5+33)*1.5 = 57 -> 57; 50 wide.
        let (x, y, w, h) = r(5, 5, 33, 33).to_pixels(1.5, (1200, 900));
        assert_eq!((x, y), (7, 7));
        assert_eq!((w % 2, h % 2), (0, 0));
        assert!(w >= 50 && h >= 50);
        // Odd result (far edge ceiled) goes up to even.
        let (_, _, w, _) = r(0, 0, 33, 32).to_pixels(1.0, (800, 600));
        assert_eq!(w, 34);
    }

    #[test]
    fn pixels_never_pass_the_display() {
        let (x, y, w, h) = r(700, 520, 100, 80).to_pixels(1.5, (1200, 900));
        assert!(x + w <= 1200 && y + h <= 900, "{x} {y} {w} {h}");
        assert_eq!((w % 2, h % 2), (0, 0));
        // An odd display size: the region stays inside.
        let (x, _, w, _) = r(0, 0, 801, 32)
            .clamp_to(801, 600)
            .unwrap()
            .to_pixels(1.0, (801, 600));
        assert!(x + w <= 801 && w % 2 == 0);
    }
}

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

    /// A rect in global points (origin top left of the primary display; other
    /// displays may have negative origins) made display-local against
    /// `origin`, then clamped as by [`clamp_to`](Self::clamp_to). The part
    /// outside the display is cut off.
    pub fn from_global(
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        origin: (f64, f64),
        display: (u32, u32),
    ) -> Option<RegionRect> {
        if ![x, y, width, height, origin.0, origin.1]
            .iter()
            .all(|v| v.is_finite())
        {
            return None;
        }
        let axis = |pos: f64, len: f64, origin: f64, max: u32| {
            let near = (pos - origin).max(0.0);
            let far = (pos - origin + len.max(0.0)).clamp(0.0, f64::from(max));
            let (near, far) = (near.round().min(f64::from(max)), far.round());
            (near as u32, (far - near).max(0.0) as u32)
        };
        let (lx, w) = axis(x, width, origin.0, display.0);
        let (ly, h) = axis(y, height, origin.1, display.1);
        RegionRect {
            x: lx,
            y: ly,
            width: w,
            height: h,
        }
        .clamp_to(display.0, display.1)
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
    fn global_on_the_primary_display() {
        let g = RegionRect::from_global(100.0, 50.0, 300.0, 200.0, (0.0, 0.0), (1440, 900));
        assert_eq!(g, Some(r(100, 50, 300, 200)));
    }

    #[test]
    fn global_on_a_display_left_of_and_above_the_primary() {
        // Display at (-1920, -200): the rect at (-1820, -100) is (100, 100) local.
        let g = RegionRect::from_global(
            -1820.0,
            -100.0,
            400.0,
            300.0,
            (-1920.0, -200.0),
            (1920, 1080),
        );
        assert_eq!(g, Some(r(100, 100, 400, 300)));
    }

    #[test]
    fn global_cuts_the_part_outside_the_display() {
        // Starts 50 points left of the display: the left 50 are cut.
        let g = RegionRect::from_global(-1970.0, 0.0, 300.0, 200.0, (-1920.0, 0.0), (1920, 1080));
        assert_eq!(g, Some(r(0, 0, 250, 200)));
    }

    #[test]
    fn global_rejects_nan_and_tiny_displays() {
        assert_eq!(
            RegionRect::from_global(f64::NAN, 0.0, 100.0, 100.0, (0.0, 0.0), (800, 600)),
            None
        );
        assert_eq!(
            RegionRect::from_global(0.0, 0.0, 100.0, 100.0, (0.0, 0.0), (20, 600)),
            None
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

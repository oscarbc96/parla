/// A rectangle in logical (window) pixels, relative to the host window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Bounds {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Position and size as `f64`, negative sizes clamped to zero.
    pub fn to_logical(self) -> ((f64, f64), (f64, f64)) {
        (
            (f64::from(self.x), f64::from(self.y)),
            (f64::from(self.w.max(0.0)), f64::from(self.h.max(0.0))),
        )
    }
}

#[cfg(target_os = "macos")]
impl From<Bounds> for wry::Rect {
    fn from(b: Bounds) -> Self {
        use wry::dpi::{LogicalPosition, LogicalSize};
        let ((x, y), (w, h)) = b.to_logical();
        wry::Rect {
            position: LogicalPosition::new(x, y).into(),
            size: LogicalSize::new(w, h).into(),
        }
    }
}

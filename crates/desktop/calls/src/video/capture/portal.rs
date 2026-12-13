//! The pure side of the Linux portal capture: PipeWire pixel formats, buffer
//! layout, mapping a region onto the stream the portal granted, the cursor
//! mode and the restore-token slot. No D-Bus and no PipeWire here, so it is
//! compiled and tested on every system; only Linux calls it.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::convert::PixelOrder;
use super::{RegionCrop, RegionRect, ScreenRequest, ScreenTarget};
use crate::video::VideoError;

/// The 32-bit formats the stream offers, by SPA's `spa_video_format` value.
const SPA_RGBX: u32 = 7;
const SPA_BGRX: u32 = 8;
const SPA_RGBA: u32 = 11;
const SPA_BGRA: u32 = 12;

/// The byte order of an SPA video format the converter takes (`None` for
/// anything else, which the stream is never asked for).
pub fn pixel_order(spa_format: u32) -> Option<PixelOrder> {
    match spa_format {
        SPA_BGRX | SPA_BGRA => Some(PixelOrder::Bgrx),
        SPA_RGBX | SPA_RGBA => Some(PixelOrder::Rgbx),
        _ => None,
    }
}

/// Where the pixels of one buffer start and how long a row is, as
/// `(offset, stride)` in bytes, after checking the chunk the producer
/// filled against the mapped memory. A zero stride means tightly packed
/// (`width * 4`); a negative, too narrow, empty or out-of-bounds layout is
/// `None` (the frame is dropped).
pub fn frame_layout(
    chunk_offset: u32,
    chunk_size: u32,
    chunk_stride: i32,
    width: u32,
    height: u32,
    mapped_len: usize,
) -> Option<(usize, usize)> {
    if width == 0 || height == 0 || chunk_size == 0 {
        return None;
    }
    let row = u64::from(width) * 4;
    let stride = match chunk_stride {
        0 => row,
        s if s < 0 => return None,
        s => u64::from(s.unsigned_abs()),
    };
    if stride < row {
        return None;
    }
    let need = stride * u64::from(height - 1) + row;
    if u64::from(chunk_size) < need {
        return None;
    }
    if u64::from(chunk_offset) + need > mapped_len as u64 {
        return None;
    }
    Some((chunk_offset as usize, stride as usize))
}

/// Where a portal stream sits and how big it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamGeometry {
    /// The stream's top left in the compositor's logical space.
    pub position: Option<(i32, i32)>,
    /// The stream's size in the compositor's logical units (points).
    pub logical: Option<(u32, u32)>,
    /// The negotiated frame size in pixels.
    pub pixels: (u32, u32),
}

/// Why a region does not fit the stream the person picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionMismatch {
    /// The stream is not the display the region was drawn on.
    NotThisDisplay,
    /// The region reaches outside the stream.
    OutsideStream,
    /// The stream is smaller than the smallest region.
    TooSmall,
}

/// A display's size in GPUI points and its top left in GPUI's global space.
pub type DisplayArea = ((u32, u32), (i32, i32));

/// The display a region was drawn on, as the request carries it: its size in
/// GPUI points and its top left in GPUI's global space. `Ok(None)` for a
/// target that is not a region; a region without both is an error, found
/// before any dialog is shown.
pub fn region_display(request: &ScreenRequest) -> Result<Option<DisplayArea>, VideoError> {
    if !matches!(request.target, ScreenTarget::Region { .. }) {
        return Ok(None);
    }
    match (request.display_points, request.display_origin) {
        (Some((w, h)), Some(origin)) if w > 0 && h > 0 => Ok(Some(((w, h), origin))),
        _ => Err(VideoError::Source(
            "the size and position of the display the region was drawn on are unknown".into(),
        )),
    }
}

/// Maps a region (display-local GPUI points on a display of `display_points`
/// whose top left is `display_origin`) onto the picked monitor stream and
/// returns the pixel crop and output size within `max`.
///
/// A stream that reports its position must sit where the display is: at
/// `display_origin` when it is the whole display, inside it otherwise (X11
/// shows several monitors as one display). A stream that reports no position
/// (some Wayland compositors) is accepted on its size alone, so two monitors
/// of the same size cannot be told apart then: the region is cut from
/// whichever the person picked in the dialog.
pub fn portal_region_crop(
    display_points: (u32, u32),
    display_origin: (i32, i32),
    rect: RegionRect,
    stream: StreamGeometry,
    max: (u32, u32),
) -> Result<RegionCrop, RegionMismatch> {
    let (dw, dh) = display_points;
    let near = |a: u32, b: u32| a.abs_diff(b) <= 1;
    let logical = match stream.logical {
        Some(l) => l,
        // No logical size: only a stream whose pixels are the display's
        // points (scale one) can be mapped.
        None if near(stream.pixels.0, dw) && near(stream.pixels.1, dh) => stream.pixels,
        None => return Err(RegionMismatch::NotThisDisplay),
    };
    if logical.0 == 0 || logical.1 == 0 {
        return Err(RegionMismatch::NotThisDisplay);
    }
    let whole = near(logical.0, dw) && near(logical.1, dh);
    // The stream's top left relative to the display's, when it says.
    let relative = stream.position.map(|(x, y)| {
        (
            i64::from(x) - i64::from(display_origin.0),
            i64::from(y) - i64::from(display_origin.1),
        )
    });
    let offset = if whole {
        match relative {
            Some((0, 0)) | None => (0, 0),
            Some(_) => return Err(RegionMismatch::NotThisDisplay),
        }
    } else {
        // One display of several monitors (X11): the stream sits inside it.
        match relative {
            Some((x, y))
                if x >= 0
                    && y >= 0
                    && x + i64::from(logical.0) <= i64::from(dw) + 1
                    && y + i64::from(logical.1) <= i64::from(dh) + 1 =>
            {
                (x as u32, y as u32)
            }
            _ => return Err(RegionMismatch::NotThisDisplay),
        }
    };
    let inside = |pos: u32, len: u32, off: u32, span: u32| {
        pos >= off && u64::from(pos) + u64::from(len) <= u64::from(off) + u64::from(span)
    };
    if !inside(rect.x, rect.width, offset.0, logical.0)
        || !inside(rect.y, rect.height, offset.1, logical.1)
    {
        return Err(RegionMismatch::OutsideStream);
    }
    let local = RegionRect {
        x: rect.x - offset.0,
        y: rect.y - offset.1,
        ..rect
    };
    let scale = f64::from(stream.pixels.0) / f64::from(logical.0);
    super::region_crop(stream.pixels, scale, local, max).ok_or(RegionMismatch::TooSmall)
}

/// The crop a producer attaches to a frame (`SPA_META_VideoCrop`: where the
/// valid picture is inside the buffer), intersected with `crop` (what the
/// share takes out of the frame), all in pixels of a `frame`-sized buffer.
/// `None` when nothing is left. No crop meta, or an empty one, leaves `crop`
/// as it is.
pub fn intersect_video_crop(
    crop: (u32, u32, u32, u32),
    meta: Option<(i32, i32, u32, u32)>,
    frame: (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let (mut x0, mut y0) = (i64::from(crop.0), i64::from(crop.1));
    let (mut x1, mut y1) = (x0 + i64::from(crop.2), y0 + i64::from(crop.3));
    if let Some((mx, my, mw, mh)) = meta
        && mw > 0
        && mh > 0
    {
        x0 = x0.max(i64::from(mx).max(0));
        y0 = y0.max(i64::from(my).max(0));
        x1 = x1.min((i64::from(mx) + i64::from(mw)).min(i64::from(frame.0)));
        y1 = y1.min((i64::from(my) + i64::from(mh)).min(i64::from(frame.1)));
    }
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    Some((x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// Which clock stamps a share's frames. Fixed by the first frame so the
/// stamps never jump between the producer's clock and the arrival clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stamper {
    #[default]
    Unset,
    /// The producer's capture time (the buffer header's `pts`).
    Header,
    /// When the buffer reached Parla.
    Arrival,
}

impl Stamper {
    /// The stamp of a frame (microseconds): the header's when the first
    /// frame carried one, else the arrival time, for the whole share. A
    /// header-based share drops (`None`) a frame that lacks it.
    pub fn stamp(&mut self, header_us: Option<u64>, arrival_us: u64) -> Option<u64> {
        if *self == Stamper::Unset {
            *self = if header_us.is_some() {
                Stamper::Header
            } else {
                Stamper::Arrival
            };
        }
        match self {
            Stamper::Header => header_us,
            _ => Some(arrival_us),
        }
    }
}

const SOURCE_WINDOW: u32 = 2;

/// Whether the portal offers windows to pick (`available` is its
/// `AvailableSourceTypes` bit set: 1 monitor, 2 window, 4 virtual).
pub fn window_offered(available: u32) -> bool {
    available & SOURCE_WINDOW != 0
}

const SOURCE_MONITOR: u32 = 1;

/// The `SourceType` bits for a dialog that offers displays and windows
/// together (`available` is the portal's `AvailableSourceTypes`, `None` when
/// unreadable, which is left to the portal to answer): windows when offered,
/// displays when offered or when nothing else is.
pub fn any_source_types(available: Option<u32>) -> u32 {
    let Some(bits) = available else {
        return SOURCE_MONITOR | SOURCE_WINDOW;
    };
    let wanted = bits & (SOURCE_MONITOR | SOURCE_WINDOW);
    if wanted == 0 { SOURCE_MONITOR } else { wanted }
}

/// Whether a D-Bus session bus can be reached: `DBUS_SESSION_BUS_ADDRESS` is
/// set and not empty, or the per-user runtime bus socket exists. Without one
/// there is no portal to ask.
pub fn session_bus_present(address: Option<&str>, runtime_bus_exists: bool) -> bool {
    address.is_some_and(|a| !a.trim().is_empty()) || runtime_bus_exists
}

const CURSOR_HIDDEN: u32 = 1;
const CURSOR_EMBEDDED: u32 = 2;

/// The portal cursor mode (`1` hidden, `2` embedded, `4` metadata) to ask
/// for: embedded when the person wants the pointer and the portal offers it
/// (`available` is its bit set), else hidden.
pub fn cursor_mode(show: bool, available: u32) -> u32 {
    if show && available & CURSOR_EMBEDDED != 0 {
        CURSOR_EMBEDDED
    } else {
        CURSOR_HIDDEN
    }
}

/// The one portal restore token kept in memory: it lets the next share of the
/// same display skip the dialog. Never written to disk, never more than one.
#[derive(Debug, Default)]
pub struct RestoreSlot(Option<(u32, String)>);

impl RestoreSlot {
    pub const fn new() -> Self {
        Self(None)
    }

    /// Forgets the token (it led to a stream the share could not use).
    pub fn clear(&mut self) {
        self.0 = None;
    }

    /// Keeps `token` for `display`, replacing what was there.
    pub fn put(&mut self, display: u32, token: String) {
        self.0 = Some((display, token));
    }

    /// The token for `display`, if that is the one kept. The slot is empty
    /// afterwards: a token is used once and the portal hands out a new one.
    pub fn take_for(&mut self, display: u32) -> Option<String> {
        match self.0.take() {
            Some((shown, token)) if shown == display => Some(token),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> RegionRect {
        RegionRect {
            x,
            y,
            width,
            height,
        }
    }

    fn stream(
        position: Option<(i32, i32)>,
        logical: Option<(u32, u32)>,
        pixels: (u32, u32),
    ) -> StreamGeometry {
        StreamGeometry {
            position,
            logical,
            pixels,
        }
    }

    #[test]
    fn pixel_order_knows_the_four_offered_formats() {
        assert_eq!(pixel_order(8), Some(PixelOrder::Bgrx));
        assert_eq!(pixel_order(12), Some(PixelOrder::Bgrx));
        assert_eq!(pixel_order(7), Some(PixelOrder::Rgbx));
        assert_eq!(pixel_order(11), Some(PixelOrder::Rgbx));
    }

    #[test]
    fn pixel_order_refuses_other_formats() {
        // xRGB (9), I420 (2), RGB (15), unknown (0).
        for other in [0, 2, 9, 10, 13, 15, 99] {
            assert_eq!(pixel_order(other), None, "format {other}");
        }
    }

    #[test]
    fn layout_of_a_tight_buffer_uses_the_width_when_stride_is_zero() {
        assert_eq!(
            frame_layout(0, 1920 * 4 * 2, 0, 1920, 2, 1920 * 4 * 2),
            Some((0, 7680))
        );
    }

    #[test]
    fn layout_keeps_a_padded_stride_and_an_offset() {
        // 10 px wide, rows of 48 bytes, data starts at 16.
        let need = 16 + 48 * 3 + 40;
        assert_eq!(
            frame_layout(16, 48 * 3 + 40, 48, 10, 4, need),
            Some((16, 48))
        );
    }

    #[test]
    fn layout_refuses_negative_and_narrow_strides() {
        assert_eq!(frame_layout(0, 4096, -64, 10, 4, 4096), None);
        assert_eq!(frame_layout(0, 4096, 39, 10, 4, 4096), None);
    }

    #[test]
    fn layout_refuses_a_short_or_empty_chunk() {
        // 10 x 4 at stride 40 needs 160 bytes.
        assert_eq!(frame_layout(0, 159, 40, 10, 4, 4096), None);
        assert_eq!(frame_layout(0, 160, 40, 10, 4, 4096), Some((0, 40)));
        assert_eq!(frame_layout(0, 0, 40, 10, 4, 4096), None);
    }

    #[test]
    fn layout_refuses_a_chunk_past_the_mapping() {
        assert_eq!(frame_layout(4000, 160, 40, 10, 4, 4096), None);
        assert_eq!(frame_layout(u32::MAX, 160, 40, 10, 4, 4096), None);
        assert_eq!(frame_layout(0, 160, 40, 10, 4, 159), None);
        assert_eq!(frame_layout(0, 160, 40, 0, 4, 4096), None);
    }

    #[test]
    fn wayland_stream_at_scale_one_maps_the_region_as_it_is() {
        let crop = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(100, 50, 640, 360),
            stream(Some((0, 0)), Some((1920, 1080)), (1920, 1080)),
            (1280, 720),
        )
        .unwrap();
        assert_eq!(crop.crop, (100, 50, 640, 360));
        assert_eq!(crop.output, (640, 360));
    }

    #[test]
    fn a_hidpi_stream_scales_the_region_into_pixels() {
        let crop = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(100, 50, 640, 360),
            stream(None, Some((1920, 1080)), (3840, 2160)),
            (1280, 720),
        )
        .unwrap();
        assert_eq!(crop.crop, (200, 100, 1280, 720));
        assert_eq!(crop.output, (1280, 720));
    }

    #[test]
    fn a_fractional_scale_keeps_the_crop_inside_the_stream() {
        let crop = portal_region_crop(
            (1536, 864),
            (0, 0),
            rect(1000, 500, 536, 364),
            stream(None, Some((1536, 864)), (1920, 1080)),
            (1280, 720),
        )
        .unwrap();
        let (x, y, w, h) = crop.crop;
        assert!(x + w <= 1920 && y + h <= 1080, "{:?}", crop.crop);
        assert_eq!((w % 2, h % 2), (0, 0));
        // 1.25 pixels per point.
        assert_eq!(
            (x, y),
            (1250, 624),
            "the far edge is kept inside the stream"
        );
    }

    #[test]
    fn one_point_of_rounding_still_matches_the_display() {
        let crop = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(0, 0, 100, 100),
            stream(None, Some((1919, 1081)), (1919, 1081)),
            (1280, 720),
        );
        assert!(crop.is_ok());
    }

    #[test]
    fn x11_one_display_spanning_two_monitors_offsets_by_the_stream_position() {
        // GPUI's display is 3840x1080; the picked monitor is the right one.
        let crop = portal_region_crop(
            (3840, 1080),
            (0, 0),
            rect(2020, 50, 640, 360),
            stream(Some((1920, 0)), Some((1920, 1080)), (1920, 1080)),
            (1280, 720),
        )
        .unwrap();
        assert_eq!(crop.crop, (100, 50, 640, 360));
    }

    #[test]
    fn x11_region_that_is_on_the_other_monitor_is_outside_the_stream() {
        let r = portal_region_crop(
            (3840, 1080),
            (0, 0),
            rect(100, 50, 640, 360),
            stream(Some((1920, 0)), Some((1920, 1080)), (1920, 1080)),
            (1280, 720),
        );
        assert_eq!(r, Err(RegionMismatch::OutsideStream));
    }

    #[test]
    fn a_region_crossing_the_stream_edge_is_outside_it() {
        let r = portal_region_crop(
            (3840, 1080),
            (0, 0),
            rect(1700, 50, 640, 360),
            stream(Some((1920, 0)), Some((1920, 1080)), (1920, 1080)),
            (1280, 720),
        );
        assert_eq!(r, Err(RegionMismatch::OutsideStream));
    }

    #[test]
    fn a_stream_of_another_display_is_refused() {
        // Smaller than the display and without a position inside it.
        let r = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(0, 0, 100, 100),
            stream(Some((0, 0)), Some((1280, 800)), (1280, 800)),
            (1280, 720),
        );
        assert!(
            r.is_ok(),
            "a smaller stream at the origin sits inside the display"
        );
        // Larger than the display: cannot be a part of it.
        let r = portal_region_crop(
            (1280, 800),
            (0, 0),
            rect(0, 0, 100, 100),
            stream(Some((0, 0)), Some((1920, 1080)), (1920, 1080)),
            (1280, 720),
        );
        assert_eq!(r, Err(RegionMismatch::NotThisDisplay));
        // Different size and no position (Wayland, another monitor).
        let r = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(0, 0, 100, 100),
            stream(None, Some((2560, 1440)), (2560, 1440)),
            (1280, 720),
        );
        assert_eq!(r, Err(RegionMismatch::NotThisDisplay));
    }

    #[test]
    fn a_missing_logical_size_falls_back_to_the_pixels_at_scale_one() {
        let ok = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(10, 10, 200, 100),
            stream(None, None, (1920, 1080)),
            (1280, 720),
        )
        .unwrap();
        assert_eq!(ok.crop, (10, 10, 200, 100));
        let no = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(10, 10, 200, 100),
            stream(None, None, (3840, 2160)),
            (1280, 720),
        );
        assert_eq!(no, Err(RegionMismatch::NotThisDisplay));
    }

    #[test]
    fn a_stream_smaller_than_the_smallest_region_is_too_small() {
        let r = portal_region_crop(
            (16, 16),
            (0, 0),
            rect(0, 0, 16, 16),
            stream(None, Some((16, 16)), (16, 16)),
            (1280, 720),
        );
        assert_eq!(r, Err(RegionMismatch::TooSmall));
    }

    #[test]
    fn a_session_bus_is_an_address_or_the_runtime_socket() {
        assert!(session_bus_present(
            Some("unix:path=/run/user/1000/bus"),
            false
        ));
        assert!(session_bus_present(None, true));
        assert!(!session_bus_present(None, false));
        assert!(!session_bus_present(Some("  "), false));
    }

    #[test]
    fn the_cursor_is_embedded_only_when_wanted_and_offered() {
        assert_eq!(cursor_mode(true, 1 | 2 | 4), 2);
        assert_eq!(cursor_mode(true, 1 | 2), 2);
        assert_eq!(cursor_mode(true, 1 | 4), 1);
        assert_eq!(cursor_mode(true, 0), 1);
        assert_eq!(cursor_mode(false, 1 | 2 | 4), 1);
    }

    #[test]
    fn the_restore_slot_holds_one_token_for_one_display() {
        let mut slot = RestoreSlot::new();
        assert_eq!(slot.take_for(1), None);
        slot.put(1, "a".into());
        slot.put(2, "b".into());
        assert_eq!(slot.take_for(1), None, "the newer token replaced the first");
        slot.put(2, "b".into());
        assert_eq!(slot.take_for(2), Some("b".into()));
        assert_eq!(slot.take_for(2), None, "a token is used once");
    }

    #[test]
    fn a_token_for_another_display_is_dropped() {
        let mut slot = RestoreSlot::new();
        slot.put(1, "a".into());
        assert_eq!(slot.take_for(2), None);
        assert_eq!(slot.take_for(1), None);
    }

    #[test]
    fn two_monitors_of_one_size_are_told_apart_by_the_position() {
        // Two 1920x1080 outputs side by side; the region was drawn on the
        // left one (origin 0,0) but the person picked the right one.
        let right = stream(Some((1920, 0)), Some((1920, 1080)), (1920, 1080));
        let r = portal_region_crop(
            (1920, 1080),
            (0, 0),
            rect(100, 50, 640, 360),
            right,
            (1280, 720),
        );
        assert_eq!(r, Err(RegionMismatch::NotThisDisplay));
        // Drawn on the right one (origin 1920,0): the same stream fits.
        let crop = portal_region_crop(
            (1920, 1080),
            (1920, 0),
            rect(100, 50, 640, 360),
            right,
            (1280, 720),
        )
        .unwrap();
        assert_eq!(crop.crop, (100, 50, 640, 360));
    }

    #[test]
    fn a_stream_without_a_position_is_accepted_on_its_size_alone() {
        // Wayland compositors that give no position: same-size monitors
        // cannot be told apart, so the picked one is used.
        for origin in [(0, 0), (1920, 0)] {
            let r = portal_region_crop(
                (1920, 1080),
                origin,
                rect(100, 50, 640, 360),
                stream(None, Some((1920, 1080)), (1920, 1080)),
                (1280, 720),
            );
            assert!(r.is_ok(), "origin {origin:?}");
        }
    }

    #[test]
    fn x11_offset_is_relative_to_the_display_origin() {
        // The display starts at x = 100 in the global space.
        let crop = portal_region_crop(
            (3840, 1080),
            (100, 0),
            rect(2020, 50, 640, 360),
            stream(Some((2020, 0)), Some((1920, 1080)), (1920, 1080)),
            (1280, 720),
        )
        .unwrap();
        assert_eq!(crop.crop, (100, 50, 640, 360));
    }

    fn request(target: ScreenTarget) -> ScreenRequest {
        ScreenRequest::new(target)
    }

    #[test]
    fn a_region_needs_its_display_before_any_dialog() {
        let region = ScreenTarget::Region {
            display: 1,
            rect: rect(0, 0, 100, 100),
        };
        let mut r = request(region);
        assert!(matches!(region_display(&r), Err(VideoError::Source(_))));
        r.display_points = Some((1920, 1080));
        assert!(matches!(region_display(&r), Err(VideoError::Source(_))));
        r.display_origin = Some((0, 0));
        assert_eq!(region_display(&r).unwrap(), Some(((1920, 1080), (0, 0))));
        r.display_points = Some((0, 1080));
        assert!(region_display(&r).is_err(), "a zero size is no display");
        // Not a region: nothing to check.
        let r = request(ScreenTarget::System(super::super::SystemPick::Display));
        assert_eq!(region_display(&r).unwrap(), None);
    }

    #[test]
    fn the_video_crop_meta_narrows_the_crop() {
        let full = (0, 0, 1920, 1080);
        assert_eq!(intersect_video_crop(full, None, (1920, 1080)), Some(full));
        // An empty meta means no crop.
        assert_eq!(
            intersect_video_crop(full, Some((0, 0, 0, 0)), (1920, 1080)),
            Some(full)
        );
        assert_eq!(
            intersect_video_crop(full, Some((0, 20, 1920, 1040)), (1920, 1080)),
            Some((0, 20, 1920, 1040))
        );
        // A region partly outside the valid picture keeps the overlap.
        assert_eq!(
            intersect_video_crop(
                (100, 50, 640, 360),
                Some((200, 0, 1000, 1080)),
                (1920, 1080)
            ),
            Some((200, 50, 540, 360))
        );
        // A meta reaching past the buffer or before 0 is clamped.
        assert_eq!(
            intersect_video_crop(full, Some((-10, -10, 4000, 4000)), (1920, 1080)),
            Some(full)
        );
        // No overlap: nothing to deliver.
        assert_eq!(
            intersect_video_crop((0, 0, 100, 100), Some((500, 500, 100, 100)), (1920, 1080)),
            None
        );
    }

    #[test]
    fn the_first_frame_fixes_the_time_base() {
        let mut header = Stamper::default();
        assert_eq!(header.stamp(Some(5_000), 9_000), Some(5_000));
        assert_eq!(header.stamp(Some(6_000), 9_500), Some(6_000));
        assert_eq!(
            header.stamp(None, 10_000),
            None,
            "no jump to the arrival clock"
        );
        let mut arrival = Stamper::default();
        assert_eq!(arrival.stamp(None, 9_000), Some(9_000));
        assert_eq!(
            arrival.stamp(Some(5_000), 9_500),
            Some(9_500),
            "a header that shows up later is ignored"
        );
    }

    #[test]
    fn windows_are_offered_when_the_portal_lists_them() {
        assert!(window_offered(1 | 2));
        assert!(window_offered(2));
        assert!(!window_offered(1));
        assert!(!window_offered(0));
    }

    #[test]
    fn the_any_pick_asks_for_displays_and_windows_when_offered() {
        // Monitor (1) and window (2) in one dialog.
        assert_eq!(any_source_types(Some(1 | 2 | 4)), 1 | 2);
        assert_eq!(any_source_types(Some(2)), 2);
        // A portal without windows, or an unreadable property: displays.
        assert_eq!(any_source_types(Some(1)), 1);
        assert_eq!(any_source_types(None), 1 | 2);
        assert_eq!(any_source_types(Some(4)), 1);
    }

    #[test]
    fn a_cleared_slot_gives_no_token() {
        let mut slot = RestoreSlot::new();
        slot.put(1, "a".into());
        slot.clear();
        assert_eq!(slot.take_for(1), None);
    }
}

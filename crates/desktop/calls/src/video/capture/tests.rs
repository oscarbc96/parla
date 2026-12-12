//! Capture tests. The converters, format choice, output sizing and the
//! source plumbing run headless everywhere. The device tests at the end need
//! a real camera or display and the matching macOS permission, so they are
//! skipped unless `PARLA_TEST_CAPTURE=1` is set (not `#[ignore]`, which the
//! timing-test run would pick up on machines with no devices); run them on
//! a Mac from a terminal that holds Camera and Screen Recording permission:
//!
//! ```sh
//! PARLA_TEST_CAPTURE=1 cargo nextest run -p calls -E 'test(capture::tests::hardware)'
//! ```

use super::convert::*;
use super::*;
use crate::video::I420Frame;

// ------------------------------------------------------------ converters

/// One BGRA pixel, as capture hands it over.
fn bgra(r: u8, g: u8, b: u8) -> [u8; 4] {
    [b, g, r, 255]
}

/// A 2x2 BGRA block of one colour with `pad` bytes of row padding.
fn bgra_block(px: [u8; 4], pad: usize) -> (Vec<u8>, usize) {
    let stride = 2 * 4 + pad;
    let mut src = vec![0xAAu8; stride * 2];
    for row in 0..2 {
        for col in 0..2 {
            src[row * stride + col * 4..row * stride + col * 4 + 4].copy_from_slice(&px);
        }
    }
    (src, stride)
}

fn bgra_to_yuv(px: [u8; 4]) -> (u8, u8, u8) {
    let (src, stride) = bgra_block(px, 0);
    let mut out = vec![0u8; i420_len(2, 2)];
    bgra_to_i420(&src, stride, 2, 2, &mut out).unwrap();
    assert!(
        out[..4].iter().all(|&y| y == out[0]),
        "uniform luma {out:?}"
    );
    (out[0], out[4], out[5])
}

#[test]
fn bgra_to_i420_maps_known_colours() {
    // BT.601 limited range, integer coefficients.
    assert_eq!(bgra_to_yuv(bgra(255, 255, 255)), (235, 128, 128), "white");
    assert_eq!(bgra_to_yuv(bgra(0, 0, 0)), (16, 128, 128), "black");
    assert_eq!(bgra_to_yuv(bgra(255, 0, 0)), (82, 90, 240), "red");
    assert_eq!(bgra_to_yuv(bgra(0, 255, 0)), (144, 54, 34), "green");
    assert_eq!(bgra_to_yuv(bgra(0, 0, 255)), (41, 240, 110), "blue");
}

#[test]
fn bgra_to_i420_round_trips_through_the_window_conversion() {
    // I420 -> BGRA is the paint path; capture -> I420 must land close to
    // where it started.
    for (r, g, b) in [(255, 0, 0), (0, 255, 0), (0, 0, 255), (200, 120, 40)] {
        let (src, stride) = bgra_block(bgra(r, g, b), 0);
        let mut out = vec![0u8; i420_len(2, 2)];
        bgra_to_i420(&src, stride, 2, 2, &mut out).unwrap();
        let back = I420Frame::new(2, 2, 0, out).unwrap().to_bgra();
        for (got, want) in [(back.data[2], r), (back.data[1], g), (back.data[0], b)] {
            assert!(
                (i32::from(got) - i32::from(want)).abs() <= 3,
                "{r},{g},{b} came back as {:?}",
                &back.data[..4]
            );
        }
    }
}

#[test]
fn bgra_to_i420_averages_chroma_and_honours_stride() {
    // Left column white, right column black, 3 bytes of row padding: luma is
    // per pixel, chroma the mean of the block, padding never read.
    let stride = 2 * 4 + 3;
    let mut src = vec![0x55u8; stride * 2];
    for row in 0..2 {
        src[row * stride..row * stride + 4].copy_from_slice(&bgra(255, 255, 255));
        src[row * stride + 4..row * stride + 8].copy_from_slice(&bgra(0, 0, 0));
    }
    let mut out = vec![0u8; i420_len(2, 2)];
    bgra_to_i420(&src, stride, 2, 2, &mut out).unwrap();
    assert_eq!(&out[..4], &[235, 16, 235, 16]);
    assert_eq!((out[4], out[5]), (128, 128));
}

#[test]
fn bgra_to_i420_crops_an_odd_source_and_rejects_short_buffers() {
    // A 3x3 source becomes 2x2: the last column and row are dropped.
    let stride = 3 * 4;
    let mut src = vec![0u8; stride * 3];
    for px in src.chunks_mut(4) {
        px.copy_from_slice(&bgra(255, 255, 255));
    }
    let mut out = vec![0u8; i420_len(2, 2)];
    bgra_to_i420(&src, stride, 2, 2, &mut out).unwrap();
    assert_eq!(&out[..4], &[235; 4]);
    // Source too short, output the wrong size, odd output size.
    assert!(bgra_to_i420(&src[..stride], stride, 2, 2, &mut out).is_err());
    assert!(bgra_to_i420(&src, stride, 2, 2, &mut out[..5]).is_err());
    assert!(bgra_to_i420(&src, stride, 3, 3, &mut [0; 13]).is_err());
    assert!(
        bgra_to_i420(&src, 4, 2, 2, &mut out).is_err(),
        "stride < width"
    );
}

/// A 4x2 NV12 source: luma 0..8, chroma pairs (Cb, Cr) per 2x2 block, with
/// row padding in both planes.
fn nv12_source(y_pad: usize, uv_pad: usize) -> (Vec<u8>, usize, Vec<u8>, usize) {
    let y_stride = 4 + y_pad;
    let mut y = vec![0xEEu8; y_stride * 2];
    for row in 0..2 {
        for col in 0..4 {
            y[row * y_stride + col] = 20 + (row * 4 + col) as u8 * 10;
        }
    }
    let uv_stride = 4 + uv_pad;
    let mut uv = vec![0xEEu8; uv_stride];
    uv[..4].copy_from_slice(&[100, 200, 110, 210]);
    (y, y_stride, uv, uv_stride)
}

#[test]
fn nv12_to_i420_deinterleaves_chroma_and_honours_strides() {
    let (y, ys, uv, uvs) = nv12_source(3, 5);
    let mut out = vec![0u8; i420_len(4, 2)];
    nv12_to_i420(&y, ys, &uv, uvs, 4, 2, Range::Video, &mut out).unwrap();
    assert_eq!(&out[..8], &[20, 30, 40, 50, 60, 70, 80, 90], "luma");
    assert_eq!(&out[8..10], &[100, 110], "U plane");
    assert_eq!(&out[10..12], &[200, 210], "V plane");
}

#[test]
fn nv12_full_range_is_rescaled_to_video_range() {
    let y = [0u8, 255, 128, 64];
    let uv = [0u8, 255];
    let mut out = vec![0u8; i420_len(2, 2)];
    nv12_to_i420(&y, 2, &uv, 2, 2, 2, Range::Full, &mut out).unwrap();
    // 16 + y * 219 / 255 and 128 + (c - 128) * 224 / 255, rounded.
    assert_eq!(&out[..4], &[16, 235, 126, 71]);
    assert_eq!((out[4], out[5]), (16, 240));
    let neutral = [128u8, 128];
    nv12_to_i420(&y, 2, &neutral, 2, 2, 2, Range::Full, &mut out).unwrap();
    assert_eq!((out[4], out[5]), (128, 128));
}

#[test]
fn nv12_to_i420_rejects_bad_sizes() {
    let (y, ys, uv, uvs) = nv12_source(0, 0);
    let mut out = vec![0u8; i420_len(4, 2)];
    assert!(nv12_to_i420(&y[..4], ys, &uv, uvs, 4, 2, Range::Video, &mut out).is_err());
    assert!(nv12_to_i420(&y, ys, &uv[..2], uvs, 4, 2, Range::Video, &mut out).is_err());
    assert!(nv12_to_i420(&y, ys, &uv, uvs, 4, 2, Range::Video, &mut out[..11]).is_err());
    assert!(nv12_to_i420(&y, 2, &uv, uvs, 4, 2, Range::Video, &mut out).is_err());
    assert!(nv12_to_i420(&y, ys, &uv, uvs, 3, 2, Range::Video, &mut out).is_err());
}

#[test]
fn nv12_converted_frame_is_a_valid_i420_frame() {
    let (y, ys, uv, uvs) = nv12_source(0, 0);
    let mut out = vec![0u8; i420_len(4, 2)];
    nv12_to_i420(&y, ys, &uv, uvs, 4, 2, Range::Video, &mut out).unwrap();
    let frame = I420Frame::new(4, 2, 7, out).unwrap();
    assert_eq!(frame.u(), &[100, 110]);
    assert_eq!(frame.v(), &[200, 210]);
}

// ------------------------------------------------------------ sizes and formats

#[test]
fn fit_within_keeps_aspect_never_upscales_and_stays_even() {
    // A 5K Retina display scales down into 1080p by height.
    assert_eq!(fit_within(5120, 2880, 1920, 1080), (1920, 1080));
    // A 16:10 laptop panel: limited by height, width keeps the ratio.
    assert_eq!(fit_within(3024, 1964, 1920, 1080), (1662, 1080));
    // A tall window: limited by height.
    assert_eq!(fit_within(800, 2000, 1920, 1080), (432, 1080));
    // A wide window: limited by width.
    assert_eq!(fit_within(4000, 500, 1920, 1080), (1920, 240));
    // Already small: unchanged, but odd sizes become even.
    assert_eq!(fit_within(1280, 720, 1920, 1080), (1280, 720));
    assert_eq!(fit_within(641, 481, 1920, 1080), (640, 480));
    // Degenerate input never yields an empty frame.
    assert_eq!(fit_within(1, 1, 1920, 1080), (2, 2));
    assert_eq!(fit_within(0, 0, 1920, 1080), (2, 2));
}

fn fmt(width: u32, height: u32, max_fps: f64) -> FormatCandidate {
    FormatCandidate {
        width,
        height,
        min_fps: 1.0,
        max_fps,
    }
}

#[test]
fn choose_format_prefers_the_frame_rate_then_the_closest_size() {
    let formats = [
        fmt(640, 480, 30.0),
        fmt(1280, 720, 30.0),
        fmt(1920, 1080, 15.0),
        fmt(1920, 1080, 30.0),
    ];
    assert_eq!(choose_format(&formats, 1280, 720, 30), Some(1));
    assert_eq!(choose_format(&formats, 640, 360, 30), Some(0));
    // 1080p at 30 exists: the 15 fps entry of the same size loses.
    assert_eq!(choose_format(&formats, 1920, 1080, 30), Some(3));
    // Nothing reaches 60: the closest size wins anyway.
    assert_eq!(choose_format(&formats, 1280, 720, 60), Some(1));
    // A camera that runs at 29.97 counts as 30.
    assert_eq!(
        choose_format(&[fmt(1280, 720, 29.97)], 1280, 720, 30),
        Some(0)
    );
    assert_eq!(choose_format(&[], 1280, 720, 30), None);
}

#[test]
fn choose_format_breaks_a_size_tie_towards_the_larger_frame() {
    // 960x540 is as far from 720x480 as 480x420 is (in total pixels of
    // width and height); the larger frame scales down without losing detail.
    let formats = [fmt(480, 420, 30.0), fmt(960, 540, 30.0)];
    assert_eq!(choose_format(&formats, 720, 480, 30), Some(1));
}

#[test]
fn choose_format_drops_a_slow_format_for_a_fast_one() {
    // A 4K webcam that only does 5 fps at 4K, 30 fps at 1080p.
    let formats = [fmt(3840, 2160, 5.0), fmt(1920, 1080, 30.0)];
    assert_eq!(choose_format(&formats, 3840, 2160, 30), Some(1));
}

#[test]
fn rgb32_with_swapped_channels_converts_like_bgra() {
    // The same picture as BGRx and as RGBx (red and blue swapped in every
    // pixel) must give the same I420, through the scaling crop too.
    let (w, h) = (8usize, 6usize);
    let stride = w * 4 + 8;
    let mut bgrx = vec![0x55u8; stride * h];
    let mut rgbx = bgrx.clone();
    for y in 0..h {
        for x in 0..w {
            let (r, g, b) = (
                (x * 31 + y * 7) as u8,
                (x * 5 + y * 53) as u8,
                (x * 11 + y) as u8,
            );
            let o = y * stride + x * 4;
            bgrx[o..o + 4].copy_from_slice(&[b, g, r, 0]);
            rgbx[o..o + 4].copy_from_slice(&[r, g, b, 0]);
        }
    }
    for (crop, out_w, out_h) in [((0, 0, 8, 6), 8, 6), ((1, 1, 6, 4), 4, 2)] {
        let mut a = vec![0u8; i420_len(out_w, out_h)];
        let mut b = vec![0u8; i420_len(out_w, out_h)];
        crop_scale_rgb32_to_i420(&bgrx, stride, PixelOrder::Bgrx, crop, out_w, out_h, &mut a)
            .unwrap();
        crop_scale_rgb32_to_i420(&rgbx, stride, PixelOrder::Rgbx, crop, out_w, out_h, &mut b)
            .unwrap();
        assert_eq!(a, b, "crop {crop:?}");
        let mut wrapper = vec![0u8; i420_len(out_w, out_h)];
        crop_scale_bgra_to_i420(&bgrx, stride, crop, out_w, out_h, &mut wrapper).unwrap();
        assert_eq!(a, wrapper, "the BGRA wrapper is the Bgrx order");
    }
}

#[test]
fn rgb32_red_is_red_in_either_order() {
    let mut out = vec![0u8; i420_len(2, 2)];
    crop_scale_rgb32_to_i420(
        &[255, 0, 0, 0].repeat(4),
        8,
        PixelOrder::Rgbx,
        (0, 0, 2, 2),
        2,
        2,
        &mut out,
    )
    .unwrap();
    assert_eq!(bgra_to_yuv(bgra(255, 0, 0)), (out[0], out[4], out[5]));
}

#[test]
fn the_system_target_is_unsupported_where_the_system_does_not_pick() {
    #[cfg(not(target_os = "linux"))]
    {
        assert!(!system_picker());
        let events: CaptureEvents = std::sync::Arc::new(|_| {});
        let request = ScreenRequest::new(ScreenTarget::System(SystemPick::Display));
        assert!(matches!(
            ScreenSource::begin(request, events),
            Err(VideoError::Unsupported(_))
        ));
    }
    #[cfg(target_os = "linux")]
    assert!(system_picker());
}

#[test]
fn a_screen_request_carries_no_display_size_by_default() {
    assert_eq!(
        ScreenRequest::new(ScreenTarget::Display(1)).display_points,
        None
    );
}

#[test]
fn a_screen_request_carries_no_display_origin_by_default() {
    assert_eq!(
        ScreenRequest::new(ScreenTarget::Display(1)).display_origin,
        None
    );
}

// ------------------------------------------------------------ pending opens

/// Opens that block until released, with their cancel hook registered.
fn blocked_open(hook: std::sync::mpsc::Sender<()>) -> (Pending<()>, std::sync::mpsc::Sender<()>) {
    let (registered_tx, registered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let pending = spawn_open_cancellable("test-open", move |cancel| {
        cancel.on_cancel(move || {
            let _ = hook.send(());
        });
        registered_tx.send(()).unwrap();
        let _ = release_rx.recv();
        Ok(())
    })
    .unwrap();
    registered_rx.recv().unwrap();
    (pending, release_tx)
}

#[test]
fn dropping_a_pending_open_runs_its_cancel_hook() {
    let (hook_tx, hook_rx) = std::sync::mpsc::channel();
    let (pending, release) = blocked_open(hook_tx);
    drop(pending);
    hook_rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the hook ran");
    release.send(()).unwrap();
}

#[test]
fn a_resolved_open_is_not_cancelled_by_dropping_its_handle() {
    let (hook_tx, hook_rx) = std::sync::mpsc::channel();
    let (mut pending, release) = blocked_open(hook_tx);
    release.send(()).unwrap();
    futures::executor::block_on(pending.wait()).unwrap();
    drop(pending);
    assert!(
        hook_rx.try_recv().is_err(),
        "the share is owned by its result now"
    );
}

#[test]
fn a_hook_registered_after_the_cancel_runs_at_once() {
    let cancel = OpenCancel::default();
    let (tx, rx) = std::sync::mpsc::channel();
    cancel.cancel();
    cancel.on_cancel(move || tx.send(()).unwrap());
    assert!(rx.try_recv().is_ok());
}

// ------------------------------------------------------------ requests and events

#[test]
fn screen_request_defaults_to_the_screen_profile() {
    let r = ScreenRequest::new(ScreenTarget::Display(1));
    assert_eq!(r.fps, SCREEN_FPS);
    assert_eq!((r.max_width, r.max_height), (SCREEN_WIDTH, SCREEN_HEIGHT));
    assert!(
        !r.include_own_windows,
        "our own windows stay out by default"
    );
    assert!(r.show_cursor);
    let c = CameraRequest::default();
    assert_eq!(
        (c.width, c.height, c.fps),
        (CAMERA_WIDTH, CAMERA_HEIGHT, CAMERA_FPS)
    );
    assert!(c.device_id.is_none());
}

#[test]
fn timestamps_come_from_the_capture_clock() {
    // CMTime-style value/timescale to microseconds, without overflow on a
    // host clock in nanoseconds and with a coarse timescale.
    assert_eq!(clock_us(1_000_000_000, 1_000_000_000), Some(1_000_000));
    assert_eq!(
        clock_us(90_000 * 3600 * 24 * 365, 90_000),
        Some(31_536_000_000_000)
    );
    assert_eq!(
        clock_us(i64::MAX, 1_000_000_000),
        Some(9_223_372_036_854_775)
    );
    assert_eq!(clock_us(1, 0), None, "invalid timescale");
    assert_eq!(clock_us(-5, 600), None, "before the epoch");
}

// ------------------------------------------------ crop, scale and letterbox

/// A `w` x `h` BGRA image with the pixel at (x, y) given by `f`.
fn bgra_image(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> (Vec<u8>, usize) {
    let stride = w * 4 + 8;
    let mut src = vec![0x77u8; stride * h];
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = f(x, y);
            src[y * stride + x * 4..y * stride + x * 4 + 4].copy_from_slice(&[b, g, r, 255]);
        }
    }
    (src, stride)
}

fn planes(out: &[u8], w: usize, h: usize) -> (&[u8], &[u8], &[u8]) {
    let (y, rest) = out.split_at(w * h);
    let (u, v) = rest.split_at(w * h / 4);
    (y, u, v)
}

#[test]
fn crop_scale_is_bgra_to_i420_when_nothing_changes() {
    let (src, stride) = bgra_image(8, 6, |x, y| {
        [(x * 30) as u8, (y * 40) as u8, ((x + y) * 17) as u8]
    });
    let mut expected = vec![0u8; i420_len(8, 6)];
    bgra_to_i420(&src, stride, 8, 6, &mut expected).unwrap();
    let mut got = vec![9u8; i420_len(8, 6)];
    crop_scale_bgra_to_i420(&src, stride, (0, 0, 8, 6), 8, 6, &mut got).unwrap();
    assert_eq!(got, expected);
}

#[test]
fn crop_picks_the_quadrant() {
    // Four 4x4 quadrants: red, green / blue, white.
    let (src, stride) = bgra_image(8, 8, |x, y| match (x >= 4, y >= 4) {
        (false, false) => [255, 0, 0],
        (true, false) => [0, 255, 0],
        (false, true) => [0, 0, 255],
        (true, true) => [255, 255, 255],
    });
    for (crop, rgb) in [
        ((0, 0, 4, 4), [255, 0, 0]),
        ((4, 0, 4, 4), [0, 255, 0]),
        ((0, 4, 4, 4), [0, 0, 255]),
        ((4, 4, 4, 4), [255, 255, 255]),
    ] {
        let (px, ps) = bgra_block([rgb[2], rgb[1], rgb[0], 255], 0);
        let mut want = vec![0u8; i420_len(2, 2)];
        bgra_to_i420(&px, ps, 2, 2, &mut want).unwrap();
        let mut out = vec![0u8; i420_len(4, 4)];
        crop_scale_bgra_to_i420(&src, stride, crop, 4, 4, &mut out).unwrap();
        let (y, u, v) = planes(&out, 4, 4);
        assert!(y.iter().all(|&p| p == want[0]), "{crop:?} luma {y:?}");
        assert!(u.iter().all(|&p| p == want[4]), "{crop:?} u");
        assert!(v.iter().all(|&p| p == want[5]), "{crop:?} v");
    }
}

#[test]
fn downscale_averages_the_source_box() {
    // 4x2 -> 2x2 is not a fit (aspect 2:1 into 2x2 letterboxes); use 4x4 -> 2x2
    // with alternating black and white columns: every box averages to grey.
    let (src, stride) = bgra_image(4, 4, |x, _| {
        if x % 2 == 0 {
            [0, 0, 0]
        } else {
            [254, 254, 254]
        }
    });
    let mut out = vec![0u8; i420_len(2, 2)];
    crop_scale_bgra_to_i420(&src, stride, (0, 0, 4, 4), 2, 2, &mut out).unwrap();
    let (grey, gs) = bgra_block([127, 127, 127, 255], 0);
    let mut want = vec![0u8; i420_len(2, 2)];
    bgra_to_i420(&grey, gs, 2, 2, &mut want).unwrap();
    assert_eq!(out, want);
}

#[test]
fn a_2_to_1_average_is_exact() {
    let (src, stride) = bgra_image(4, 4, |x, y| [(x * 60 + y * 20) as u8, 10, 200]);
    let mut out = vec![0u8; i420_len(2, 2)];
    crop_scale_bgra_to_i420(&src, stride, (0, 0, 4, 4), 2, 2, &mut out).unwrap();
    // Average each 2x2 box by hand, then convert the 2x2 result.
    let mut small = vec![0u8; 2 * 2 * 4];
    for by in 0..2 {
        for bx in 0..2 {
            let mut sum = [0u32; 3];
            for dy in 0..2 {
                for dx in 0..2 {
                    let o = (by * 2 + dy) * stride + (bx * 2 + dx) * 4;
                    for c in 0..3 {
                        sum[c] += u32::from(src[o + c]);
                    }
                }
            }
            for c in 0..3 {
                small[(by * 2 + bx) * 4 + c] = ((sum[c] + 2) / 4) as u8;
            }
            small[(by * 2 + bx) * 4 + 3] = 255;
        }
    }
    let mut want = vec![0u8; i420_len(2, 2)];
    bgra_to_i420(&small, 8, 2, 2, &mut want).unwrap();
    assert_eq!(out, want);
}

#[test]
fn letterbox_centres_the_content_between_black_bars() {
    // A 4x4 white square into 8x4: 4x4 content, 2 black columns each side.
    let (src, stride) = bgra_image(4, 4, |_, _| [255, 255, 255]);
    let mut out = vec![1u8; i420_len(8, 4)];
    crop_scale_bgra_to_i420(&src, stride, (0, 0, 4, 4), 8, 4, &mut out).unwrap();
    let (y, u, v) = planes(&out, 8, 4);
    for row in 0..4 {
        for col in 0..8 {
            let inside = (2..6).contains(&col);
            assert_eq!(
                y[row * 8 + col],
                if inside { 235 } else { 16 },
                "y {col},{row}"
            );
        }
    }
    for row in 0..2 {
        for col in 0..4 {
            assert_eq!((u[row * 4 + col], v[row * 4 + col]), (128, 128), "chroma");
        }
    }
    // Tall content: bars above and below.
    let (tall, ts) = bgra_image(4, 8, |_, _| [255, 255, 255]);
    let mut out = vec![1u8; i420_len(4, 12)];
    crop_scale_bgra_to_i420(&tall, ts, (0, 0, 4, 8), 4, 12, &mut out).unwrap();
    let (y, _, _) = planes(&out, 4, 12);
    for row in 0..12 {
        let inside = (2..10).contains(&row);
        assert_eq!(y[row * 4], if inside { 235 } else { 16 }, "row {row}");
    }
}

#[test]
fn content_is_never_scaled_up() {
    let (src, stride) = bgra_image(4, 4, |_, _| [255, 255, 255]);
    let mut out = vec![0u8; i420_len(16, 16)];
    crop_scale_bgra_to_i420(&src, stride, (0, 0, 4, 4), 16, 16, &mut out).unwrap();
    let (y, _, _) = planes(&out, 16, 16);
    assert_eq!(y.iter().filter(|&&p| p == 235).count(), 16, "4x4 stays 4x4");
}

#[test]
fn crop_scale_rejects_bad_input() {
    let (src, stride) = bgra_image(8, 8, |_, _| [0, 0, 0]);
    let mut out = vec![0u8; i420_len(4, 4)];
    let run = |src: &[u8], stride, crop, out: &mut [u8]| {
        crop_scale_bgra_to_i420(src, stride, crop, 4, 4, out)
    };
    assert!(
        run(&src, stride, (7, 0, 4, 4), &mut out).is_err(),
        "x past the row"
    );
    assert!(
        run(&src, stride, (0, 6, 4, 4), &mut out).is_err(),
        "y past the end"
    );
    assert!(
        run(&src, stride, (0, 0, 0, 4), &mut out).is_err(),
        "empty crop"
    );
    assert!(
        run(&src[..src.len() - 40], stride, (0, 4, 4, 4), &mut out).is_err(),
        "short buffer"
    );
    assert!(
        run(&src, 8, (0, 0, 4, 4), &mut out).is_err(),
        "stride under the row"
    );
    let mut short = vec![0u8; 5];
    assert!(
        run(&src, stride, (0, 0, 4, 4), &mut short).is_err(),
        "short output"
    );
    let mut odd = vec![0u8; 100];
    assert!(
        crop_scale_bgra_to_i420(&src, stride, (0, 0, 4, 4), 5, 4, &mut odd).is_err(),
        "odd output"
    );
}

// ------------------------------------------------------- region and pacing

#[test]
fn region_crop_scales_points_to_pixels_and_fits_the_box() {
    // A 3840x2160 display at 2x is 1920x1080 points; a 960x540-point rect
    // is 1920x1080 pixels, shown in 1280x720.
    let rect = RegionRect {
        x: 100,
        y: 50,
        width: 960,
        height: 540,
    };
    let c = region_crop((3840, 2160), 2.0, rect, (1280, 720)).unwrap();
    assert_eq!(c.crop, (200, 100, 1920, 1080));
    assert_eq!(c.output, (1280, 720));
    // A rect outside the display is moved in; a tiny rect is raised to 32 points.
    let c = region_crop(
        (1920, 1080),
        1.0,
        RegionRect {
            x: 5000,
            y: 5000,
            width: 1,
            height: 1,
        },
        (1280, 720),
    )
    .unwrap();
    assert_eq!(c.crop, (1888, 1048, 32, 32));
    assert_eq!(c.output, (32, 32));
    // A display smaller than the minimum region cannot share one.
    assert!(region_crop((20, 20), 1.0, rect, (1280, 720)).is_none());
}

#[test]
fn frame_pacer_drops_frames_that_arrive_too_soon() {
    let mut pacer = FramePacer::new(30);
    assert!(pacer.admit(1_000_000), "the first frame always passes");
    assert!(!pacer.admit(1_016_000), "a 60 Hz neighbour is dropped");
    assert!(pacer.admit(1_033_000), "one 30 fps interval later passes");
    assert!(!pacer.admit(1_040_000));
    assert!(pacer.admit(1_070_000));
    assert!(
        pacer.admit(500),
        "a clock that went backwards restarts the gate"
    );
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
#[test]
fn other_systems_report_unsupported() {
    assert!(matches!(list_cameras(), Err(VideoError::Unsupported(_))));
    let events: CaptureEvents = std::sync::Arc::new(|_| {});
    assert!(matches!(
        CameraSource::begin(CameraRequest::default(), events.clone()),
        Err(VideoError::Unsupported(_))
    ));
    assert!(matches!(
        ScreenSource::begin(ScreenRequest::new(ScreenTarget::Display(1)), events),
        Err(VideoError::Unsupported(_))
    ));
    assert_eq!(camera_permission(), Permission::Unsupported);
    assert_eq!(screen_permission(), Permission::Unsupported);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_has_no_camera_and_a_screen_only_through_the_system_dialog() {
    assert!(matches!(list_cameras(), Err(VideoError::Unsupported(_))));
    assert_eq!(camera_permission(), Permission::Unsupported);
    assert_eq!(microphone_permission(), Permission::Unsupported);
    assert!(system_picker());
    assert!(matches!(
        screen_permission(),
        Permission::NotDetermined | Permission::Unsupported
    ));
}

#[cfg(windows)]
#[test]
fn windows_permission_answers_without_prompting() {
    // Windows asks for nothing: the screen is allowed when the system can
    // capture, and the camera stays unsupported until the H.264 codecs land.
    assert!(matches!(
        screen_permission(),
        Permission::Granted | Permission::Unsupported
    ));
    assert_eq!(request_screen_permission(), screen_permission());
    assert_eq!(camera_permission(), Permission::Unsupported);
    assert_eq!(microphone_permission(), Permission::Unsupported);
    assert!(matches!(list_cameras(), Err(VideoError::Unsupported(_))));
    let events: CaptureEvents = std::sync::Arc::new(|_| {});
    assert!(matches!(
        CameraSource::begin(CameraRequest::default(), events),
        Err(VideoError::Unsupported(_))
    ));
}

#[cfg(windows)]
#[test]
fn windows_main_display_is_a_listed_display() {
    let main = main_display_id().expect("a primary monitor");
    assert_ne!(main, 0);
    let content = futures::executor::block_on(shareable_content(true)).expect("content");
    assert!(content.displays.iter().any(|d| d.id == main));
}

#[cfg(target_os = "macos")]
#[test]
fn permission_queries_answer_without_prompting() {
    // Preflight only: reads the current TCC answer and never shows a dialog,
    // so it is safe headless. Whatever the machine says, it is a real answer.
    assert_ne!(camera_permission(), Permission::Unsupported);
    assert_ne!(screen_permission(), Permission::Unsupported);
}

// ------------------------------------------------------------ hardware (opt-in)

mod hardware {
    //! Need a real camera / display and the macOS permission (Windows needs
    //! only a display). See the module docs for the command.

    use super::super::*;
    use crate::video::codec::FakeCodecs;
    use crate::video::{EncodedVideo, SenderEvent, VideoInput, VideoSender, system_codecs};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const WAIT: Duration = Duration::from_secs(20);

    /// False (and says so) unless the device tests were asked for.
    fn asked() -> bool {
        let on = std::env::var_os("PARLA_TEST_CAPTURE").is_some_and(|v| v == "1");
        if !on {
            eprintln!("skipped: set PARLA_TEST_CAPTURE=1 to run the device tests");
        }
        on
    }

    /// `asked`, and this system has a camera backend (Windows has none yet).
    fn asked_camera() -> bool {
        asked() && camera_permission() != Permission::Unsupported
    }

    /// Runs a real source through the sender and returns the first encoded
    /// frames (and the size `Started` reported).
    fn run(input: VideoInput, frames_wanted: usize) -> (Option<(u32, u32)>, Vec<EncodedVideo>) {
        // VideoToolbox on macOS; Windows has no H.264 codec yet, and the
        // capture path is what these tests are about.
        let codecs = system_codecs(std::path::Path::new(""), false)
            .unwrap_or_else(|| std::sync::Arc::new(FakeCodecs));
        let (tx, rx) = mpsc::sync_channel(64);
        let sender = VideoSender::start(
            input,
            codecs,
            None,
            Box::new(move |event| {
                let _ = tx.try_send(event);
            }),
        )
        .expect("sender starts");
        let mut started = None;
        let mut frames = Vec::new();
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline && frames.len() < frames_wanted {
            match rx.recv_timeout(Duration::from_millis(200)) {
                Ok(SenderEvent::Started { width, height }) => started = Some((width, height)),
                Ok(SenderEvent::Frame(frame)) => frames.push(frame),
                Ok(SenderEvent::Failed(error)) => panic!("video failed: {error}"),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        assert!(sender.stop_within(Duration::from_secs(2)));
        (started, frames)
    }

    #[test]
    fn lists_cameras_with_stable_ids() {
        if !asked_camera() {
            return;
        }
        let a = list_cameras().expect("cameras");
        assert!(!a.is_empty(), "no camera attached");
        let b = list_cameras().expect("cameras");
        assert_eq!(a, b, "ids and names are stable between calls");
        for d in &a {
            assert!(!d.id.is_empty() && !d.name.is_empty(), "{d:?}");
        }
    }

    #[test]
    fn camera_open_capture_close() {
        if !asked_camera() {
            return;
        }
        let (started, frames) = run(VideoInput::default_camera(), 3);
        let (w, h) = started.expect("camera started");
        assert!(w >= 2 && h >= 2 && w % 2 == 0 && h % 2 == 0, "{w}x{h}");
        assert!(frames.len() >= 3, "camera produced {} frames", frames.len());
        assert!(frames[0].keyframe);
        assert!(
            frames
                .windows(2)
                .all(|w| w[1].timestamp_us > w[0].timestamp_us),
            "capture clock increases"
        );
    }

    #[test]
    fn lists_displays_and_windows_without_our_own() {
        if !asked() {
            return;
        }
        let content = futures::executor::block_on(shareable_content(false)).expect("content");
        assert!(!content.displays.is_empty());
        let own = std::process::id() as i32;
        assert!(content.windows.iter().all(|w| w.pid != own));
    }

    /// PAR-051: the picker's Window tab lists real windows, and sharing one
    /// sends its frames.
    #[test]
    fn window_listed_then_captured() {
        if !asked() {
            return;
        }
        let content = futures::executor::block_on(shareable_content(false)).expect("content");
        eprintln!(
            "{} displays, {} windows",
            content.displays.len(),
            content.windows.len()
        );
        let window = content
            .windows
            .iter()
            .max_by_key(|w| w.width * w.height)
            .expect("at least one window to share");
        assert!(window.id != 0 && !window.app_name.is_empty(), "{window:?}");
        let (started, frames) = run(
            VideoInput::screen(ScreenTarget::Window(window.id), true, false, None, None),
            2,
        );
        let (w, h) = started.expect("window share started");
        assert!(w >= 2 && h >= 2 && w % 2 == 0 && h % 2 == 0, "{w}x{h}");
        assert!(!frames.is_empty(), "window produced no encoded frames");
    }

    #[test]
    fn screen_open_capture_close() {
        if !asked() {
            return;
        }
        let (started, frames) = run(VideoInput::main_display(), 2);
        let (w, h) = started.expect("screen started");
        assert!(
            w <= SCREEN_WIDTH && h <= SCREEN_HEIGHT && w % 2 == 0 && h % 2 == 0,
            "{w}x{h}"
        );
        assert!(!frames.is_empty(), "screen produced no encoded frames");
    }
}

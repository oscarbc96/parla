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

#[test]
fn i420_to_nv12_widens_every_sample_and_keeps_the_row_padding() {
    // 512 wide: each byte value twice in luma, once in each chroma plane.
    let row: Vec<u8> = (0..512).map(|i| i as u8).collect();
    let mut data = [row.clone(), row.clone()].concat();
    data.extend((0..=255u8).chain((0..=255u8).rev()));
    let frame = I420Frame::new(512, 2, 0, data).unwrap();
    for range in [Range::Video, Range::Full] {
        let (mut y, mut uv) = (vec![0xAA; 520 * 2], vec![0xAA; 516]);
        i420_to_nv12(&frame, range, &mut y, 520, &mut uv, 516).unwrap();
        let widen = |v: u8, zero: f64, scale: f64, at: f64| match range {
            Range::Video => v,
            Range::Full => ((f64::from(v) - zero) * 255.0 / scale + at)
                .round()
                .clamp(0.0, 255.0) as u8,
        };
        for line in y.chunks(520) {
            for (i, &got) in line[..512].iter().enumerate() {
                assert_eq!(got, widen(i as u8, 16.0, 219.0, 0.0), "{range:?} luma {i}");
            }
            assert_eq!(line[512..], [0xAA; 8]);
        }
        for i in 0..256 {
            let want = [i as u8, 255 - i as u8].map(|v| widen(v, 128.0, 224.0, 128.0));
            assert_eq!(uv[2 * i..2 * i + 2], want, "{range:?} chroma {i}");
        }
        assert_eq!(uv[512..], [0xAA; 4]);
        assert!(i420_to_nv12(&frame, range, &mut y[..1031], 520, &mut uv, 516).is_err());
    }
}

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
fn linux_has_a_portal_camera_and_a_screen_only_through_the_system_dialog() {
    // A box with no PipeWire (CI) lists nothing or fails to connect; it is
    // never the "no backend" answer the unsupported backend gives.
    match list_cameras() {
        Ok(_) | Err(VideoError::Source(_)) => {}
        Err(VideoError::Unsupported(why)) => {
            assert!(!why.contains("video capture is not available"), "{why}");
        }
        Err(other) => panic!("unexpected: {other}"),
    }
    assert!(matches!(
        camera_permission(),
        Permission::NotDetermined | Permission::Unsupported
    ));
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
    // capture, and the camera follows the privacy setting (never a prompt).
    assert!(matches!(
        screen_permission(),
        Permission::Granted | Permission::Denied | Permission::Unsupported
    ));
    assert_eq!(request_screen_permission(), screen_permission());
    assert!(matches!(
        camera_permission(),
        Permission::Granted | Permission::Denied
    ));
    assert_eq!(microphone_permission(), Permission::Unsupported);
    // Listing works with or without a camera (an empty list is an answer).
    assert!(list_cameras().is_ok());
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

// ------------------------------------------------------------ Linux camera (portable parts)

use super::camera_format::*;

#[test]
fn i420_copy_drops_row_padding_and_crops_to_even() {
    // 4x2 luma with 3 bytes of padding per row, 2x1 chroma with 1 of padding.
    let y = [
        1, 2, 3, 4, 9, 9, 9, //
        5, 6, 7, 8, 9, 9, 9,
    ];
    let u = [10, 11, 0];
    let v = [20, 21, 0];
    let mut out = vec![0u8; i420_len(4, 2)];
    i420_copy(&y, 7, &u, 3, &v, 3, 4, 2, &mut out).unwrap();
    assert_eq!(out, [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 20, 21]);
    // A 5x3 source cropped to 4x2: the extra column and row are dropped.
    let y = [
        1, 2, 3, 4, 0, //
        5, 6, 7, 8, 0, //
        0, 0, 0, 0, 0,
    ];
    let u = [10, 11, 0, 0, 0, 0];
    let v = [20, 21, 0, 0, 0, 0];
    let mut out = vec![0u8; i420_len(4, 2)];
    i420_copy(&y, 5, &u, 3, &v, 3, 4, 2, &mut out).unwrap();
    assert_eq!(out, [1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 20, 21]);
}

#[test]
fn i420_copy_rejects_short_planes_and_narrow_strides() {
    let mut out = vec![0u8; i420_len(4, 2)];
    assert!(i420_copy(&[0; 7], 4, &[0; 2], 2, &[0; 2], 2, 4, 2, &mut out).is_err());
    assert!(i420_copy(&[0; 8], 3, &[0; 2], 2, &[0; 2], 2, 4, 2, &mut out).is_err());
    assert!(i420_copy(&[0; 8], 4, &[0; 1], 2, &[0; 2], 2, 4, 2, &mut out).is_err());
    let mut small = vec![0u8; 3];
    assert!(i420_copy(&[0; 8], 4, &[0; 2], 2, &[0; 2], 2, 4, 2, &mut small).is_err());
}

#[test]
fn yuy2_unpacks_luma_and_averages_chroma_of_row_pairs() {
    // 4x2, packed Y0 U Y1 V; stride 10 (two bytes of padding).
    let src = [
        // row 0: pixels (Y0 U Y1 V) x2
        10, 100, 11, 200, 12, 110, 13, 210, 0xAA, 0xAA, //
        // row 1
        20, 102, 21, 202, 22, 112, 23, 211, 0xAA, 0xAA,
    ];
    let mut out = vec![0u8; i420_len(4, 2)];
    yuy2_to_i420(&src, 10, 4, 2, &mut out).unwrap();
    assert_eq!(&out[..8], &[10, 11, 12, 13, 20, 21, 22, 23]);
    // U: mean of (100,102) and (110,112); V: mean of (200,202), (210,211)
    // (rounded half up).
    assert_eq!(&out[8..10], &[101, 111]);
    assert_eq!(&out[10..12], &[201, 211]);
}

#[test]
fn yuy2_rejects_short_input_and_odd_output() {
    let mut out = vec![0u8; i420_len(4, 2)];
    assert!(yuy2_to_i420(&[0; 15], 8, 4, 2, &mut out).is_err());
    assert!(yuy2_to_i420(&[0; 16], 7, 4, 2, &mut out).is_err());
    let mut odd = vec![0u8; 9];
    assert!(yuy2_to_i420(&[0; 32], 8, 3, 2, &mut odd).is_err());
}

#[test]
fn camera_pixels_maps_the_spa_ids_and_skips_the_rest() {
    assert_eq!(camera_pixels(2), Some(CameraPixels::I420));
    assert_eq!(camera_pixels(4), Some(CameraPixels::Yuy2));
    assert_eq!(camera_pixels(23), Some(CameraPixels::Nv12));
    // MJPG is an encoded subtype; YV12, UYVY, BGRx and unknown ids are not read.
    for other in [0, 1, 3, 5, 8, 12, 99] {
        assert_eq!(camera_pixels(other), None, "{other}");
    }
}

fn cand(pixels: CameraPixels, width: u32, height: u32, max_fps: f64) -> CameraCandidate {
    CameraCandidate {
        pixels,
        width,
        height,
        max_fps,
    }
}

#[test]
fn pick_candidate_follows_choose_format_then_prefers_i420_nv12_yuy2() {
    use CameraPixels::*;
    // Same size and rate in three formats: I420 wins whatever the order.
    let all = [
        cand(Yuy2, 1280, 720, 30.0),
        cand(Nv12, 1280, 720, 30.0),
        cand(I420, 1280, 720, 30.0),
    ];
    assert_eq!(pick_candidate(&all, 1280, 720, 30), Some(2));
    let no_i420 = [cand(Yuy2, 1280, 720, 30.0), cand(Nv12, 1280, 720, 30.0)];
    assert_eq!(pick_candidate(&no_i420, 1280, 720, 30), Some(1));
    // The frame rate and size still come first: YUY2 reaches 30 at 720p,
    // I420 only 10 there.
    let slow_i420 = [cand(I420, 1280, 720, 10.0), cand(Yuy2, 1280, 720, 30.0)];
    assert_eq!(pick_candidate(&slow_i420, 1280, 720, 30), Some(1));
    let sizes = [cand(I420, 640, 480, 30.0), cand(Yuy2, 1280, 720, 30.0)];
    assert_eq!(pick_candidate(&sizes, 1280, 720, 30), Some(1));
    assert_eq!(pick_candidate(&[], 1280, 720, 30), None);
}

// ------------------------------------------------------------ Windows camera (portable parts)

#[test]
fn mf_subtypes_are_read_from_their_fourcc() {
    let fourcc = |s: &[u8; 4]| u32::from_le_bytes(*s);
    assert_eq!(mf_pixels(fourcc(b"NV12")), Some(CameraPixels::Nv12));
    assert_eq!(mf_pixels(fourcc(b"YUY2")), Some(CameraPixels::Yuy2));
    assert_eq!(mf_pixels(fourcc(b"I420")), Some(CameraPixels::I420));
    assert_eq!(mf_pixels(fourcc(b"IYUV")), Some(CameraPixels::I420));
    // MJPG, H.264 and RGB32 (D3DFMT 22) are not read raw.
    assert_eq!(mf_pixels(fourcc(b"MJPG")), None);
    assert_eq!(mf_pixels(fourcc(b"H264")), None);
    assert_eq!(mf_pixels(22), None);
    // Raw layouts are asked for as they are, the rest as NV12.
    assert_eq!(mf_output_fourcc(fourcc(b"YUY2")), fourcc(b"YUY2"));
    assert_eq!(mf_output_fourcc(fourcc(b"MJPG")), fourcc(b"NV12"));
}

#[test]
fn mf_pairs_pack_high_then_low() {
    assert_eq!(pack_pair(1280, 720), 0x0000_0500_0000_02D0);
    assert_eq!(unpack_pair(pack_pair(1280, 720)), (1280, 720));
    assert_eq!(ratio_fps(30000, 1001).round(), 30.0);
    assert_eq!(ratio_fps(30, 0), 0.0);
}

#[test]
fn mf_errors_map_to_capture_errors() {
    let hr = |v: u32| v as i32;
    assert_eq!(classify_hresult(hr(0x8007_0005)), CameraFault::Denied);
    assert_eq!(classify_hresult(hr(0x8007_0020)), CameraFault::Busy);
    assert_eq!(classify_hresult(hr(0x8007_00AA)), CameraFault::Busy);
    assert_eq!(classify_hresult(hr(0x8007_048F)), CameraFault::Lost);
    assert_eq!(classify_hresult(hr(0x8000_4005)), CameraFault::Other);
    assert!(matches!(
        fault_error(CameraFault::Denied, "opening", "x"),
        VideoError::PermissionDenied(m) if m.contains("Privacy")
    ));
    assert!(matches!(
        fault_error(CameraFault::Busy, "opening", "x"),
        VideoError::Source(m) if m.contains("in use")
    ));
    assert!(matches!(
        fault_error(CameraFault::Lost, "reading", "x"),
        VideoError::Source(m) if m.contains("not connected")
    ));
    assert!(matches!(
        fault_error(CameraFault::Other, "reading", "boom"),
        VideoError::Source(m) if m == "reading: boom"
    ));
}

#[test]
fn camera_privacy_values_decide_the_permission() {
    assert_eq!(consent_permission(&[]), Permission::Granted);
    assert_eq!(consent_permission(&[None, None]), Permission::Granted);
    assert_eq!(
        consent_permission(&[Some("Allow"), Some("Allow")]),
        Permission::Granted
    );
    assert_eq!(
        consent_permission(&[Some("Allow"), Some("Deny")]),
        Permission::Denied
    );
    assert_eq!(
        consent_permission(&[Some("deny"), None]),
        Permission::Denied
    );
}

#[test]
fn nv12_layout_finds_the_chroma_plane() {
    // Tight 4x4: Y 16 bytes, UV 8 bytes.
    let tight = nv12_layout(4, 4, 4, 24).unwrap();
    assert_eq!((tight.stride, tight.uv_offset), (4, 16));
    // A zero stride means tight.
    assert_eq!(nv12_layout(4, 4, 0, 24), Some(tight));
    // Row padding: stride 8.
    let wide = nv12_layout(4, 4, 8, 48).unwrap();
    assert_eq!((wide.stride, wide.uv_offset), (8, 32));
    // Aligned height: 4x4 stored as 4x6 rows (luma 6, chroma 3).
    let aligned = nv12_layout(4, 4, 4, 36).unwrap();
    assert_eq!(aligned.uv_offset, 24);
    // Trailing bytes that are not a whole chroma plane leave the height.
    assert_eq!(nv12_layout(4, 4, 4, 30).unwrap().uv_offset, 16);
    // Negative, narrow and short are refused.
    assert_eq!(nv12_layout(4, 4, -4, 24), None);
    assert_eq!(nv12_layout(4, 4, 2, 24), None);
    assert_eq!(nv12_layout(4, 4, 4, 23), None);
    assert_eq!(nv12_layout(0, 4, 4, 24), None);
}

#[test]
fn nv12_layout_feeds_the_converter() {
    // 4x2 with a padded stride of 6 and 2 padding rows.
    let (w, h, stride) = (4u32, 2u32, 6usize);
    let layout = nv12_layout(w, h, stride as i32, stride * 4 * 3 / 2).unwrap();
    assert_eq!(layout.uv_offset, stride * 4);
    let mut buf = vec![0xEEu8; stride * 6];
    for row in 0..h as usize {
        buf[row * stride..row * stride + 4].fill(10 + row as u8);
    }
    buf[layout.uv_offset..layout.uv_offset + 4].copy_from_slice(&[1, 2, 3, 4]);
    let mut out = vec![0u8; i420_len(w, h)];
    nv12_to_i420(
        &buf,
        layout.stride,
        &buf[layout.uv_offset..],
        layout.stride,
        w,
        h,
        Range::Video,
        &mut out,
    )
    .unwrap();
    assert_eq!(&out[..8], &[10, 10, 10, 10, 11, 11, 11, 11]);
    assert_eq!(&out[8..10], &[1, 3]);
    assert_eq!(&out[10..12], &[2, 4]);
}

#[test]
fn camera_samples_become_i420_in_every_layout() {
    // NV12 4x2 with stride 6.
    let mut nv12 = vec![0u8; 6 * 3];
    nv12[0..4].fill(20);
    nv12[6..10].fill(30);
    nv12[12..16].copy_from_slice(&[5, 6, 7, 8]);
    let out = sample_to_i420(CameraPixels::Nv12, &nv12, 4, 2, 6).unwrap();
    assert_eq!(out.len(), i420_len(4, 2));
    assert_eq!(&out[..8], &[20, 20, 20, 20, 30, 30, 30, 30]);
    assert_eq!(&out[8..], &[5, 7, 6, 8]);
    // YUY2 2x2, tight: Y0 U Y1 V per row.
    let yuy2 = [1, 100, 2, 200, 3, 110, 4, 210];
    let out = sample_to_i420(CameraPixels::Yuy2, &yuy2, 2, 2, 0).unwrap();
    assert_eq!(&out[..4], &[1, 2, 3, 4]);
    assert_eq!((out[4], out[5]), (105, 205));
    // I420 2x2 with stride 4: Y rows, then U, then V (stride 2).
    let i420 = [1, 2, 9, 9, 3, 4, 9, 9, 50, 9, 60, 9];
    let out = sample_to_i420(CameraPixels::I420, &i420, 2, 2, 4).unwrap();
    assert_eq!(out, [1, 2, 3, 4, 50, 60]);
    // An odd camera size loses its last row and column.
    let out = sample_to_i420(CameraPixels::Yuy2, &[0u8; 3 * 2 * 3], 3, 3, 0).unwrap();
    assert_eq!(out.len(), i420_len(2, 2));
    // Short and negative-stride samples are refused, not read out of bounds.
    assert!(sample_to_i420(CameraPixels::Nv12, &nv12[..10], 4, 2, 6).is_err());
    assert!(sample_to_i420(CameraPixels::Yuy2, &yuy2, 2, 2, -4).is_err());
    assert!(sample_to_i420(CameraPixels::I420, &i420[..8], 2, 2, 4).is_err());
}

#[test]
fn chosen_fps_is_the_request_lowered_to_what_the_format_reaches() {
    assert_eq!(chosen_fps(30, 60.0), 30);
    assert_eq!(chosen_fps(30, 29.97), 30);
    assert_eq!(chosen_fps(30, 15.0), 15);
    assert_eq!(chosen_fps(0, 30.0), 1);
    assert_eq!(chosen_fps(30, 0.0), 1);
}

fn chunk(offset: u32, size: u32, stride: i32, maxsize: usize) -> DataChunk {
    DataChunk {
        offset,
        size,
        stride,
        maxsize,
    }
}

#[test]
fn separate_planes_use_each_datas_offset_and_stride() {
    let datas = [
        chunk(0, 1280 * 720, 1280, 1280 * 720),
        chunk(64, 640 * 360, 640, 64 + 640 * 360),
        chunk(0, 640 * 360, 0, 640 * 360),
    ];
    let p = camera_planes(CameraPixels::I420, 1280, 720, &datas).unwrap();
    assert_eq!(p.count, 3);
    assert_eq!(
        p.spans[0],
        PlaneSpan {
            data: 0,
            offset: 0,
            stride: 1280
        }
    );
    assert_eq!(
        p.spans[1],
        PlaneSpan {
            data: 1,
            offset: 64,
            stride: 640
        }
    );
    // A zero stride means tightly packed.
    assert_eq!(
        p.spans[2],
        PlaneSpan {
            data: 2,
            offset: 0,
            stride: 640
        }
    );
}

#[test]
fn packed_i420_stacks_y_then_u_then_v() {
    let total = 640 * 480 * 3 / 2;
    let p = camera_planes(
        CameraPixels::I420,
        640,
        480,
        &[chunk(0, total as u32, 640, total)],
    )
    .unwrap();
    assert_eq!(p.count, 3);
    assert_eq!(
        p.spans[0],
        PlaneSpan {
            data: 0,
            offset: 0,
            stride: 640
        }
    );
    assert_eq!(
        p.spans[1],
        PlaneSpan {
            data: 0,
            offset: 640 * 480,
            stride: 320
        }
    );
    assert_eq!(
        p.spans[2],
        PlaneSpan {
            data: 0,
            offset: 640 * 480 + 320 * 240,
            stride: 320
        }
    );
}

#[test]
fn packed_i420_honours_a_padded_stride_and_chunk_offset() {
    // Stride 704 for 640 wide: chroma stride 352.
    let total = 100 + 704 * 480 + 352 * 240 * 2;
    let p = camera_planes(
        CameraPixels::I420,
        640,
        480,
        &[chunk(100, (total - 100) as u32, 704, total)],
    )
    .unwrap();
    assert_eq!(p.spans[0].offset, 100);
    assert_eq!(
        p.spans[1],
        PlaneSpan {
            data: 0,
            offset: 100 + 704 * 480,
            stride: 352
        }
    );
    assert_eq!(p.spans[2].offset, 100 + 704 * 480 + 352 * 240);
}

#[test]
fn packed_nv12_is_y_then_interleaved_uv() {
    let total = 640 * 480 * 3 / 2;
    let p = camera_planes(
        CameraPixels::Nv12,
        640,
        480,
        &[chunk(0, total as u32, 0, total)],
    )
    .unwrap();
    assert_eq!(p.count, 2);
    assert_eq!(
        p.spans[0],
        PlaneSpan {
            data: 0,
            offset: 0,
            stride: 640
        }
    );
    assert_eq!(
        p.spans[1],
        PlaneSpan {
            data: 0,
            offset: 640 * 480,
            stride: 640
        }
    );
}

#[test]
fn yuy2_is_one_plane_of_two_bytes_a_pixel() {
    let total = 640 * 2 * 480;
    let p = camera_planes(
        CameraPixels::Yuy2,
        640,
        480,
        &[chunk(0, total as u32, 0, total)],
    )
    .unwrap();
    assert_eq!(p.count, 1);
    assert_eq!(
        p.spans[0],
        PlaneSpan {
            data: 0,
            offset: 0,
            stride: 1280
        }
    );
}

#[test]
fn camera_planes_reject_anything_that_does_not_fit() {
    use CameraPixels::*;
    let total = 640 * 480 * 3 / 2;
    // No data, an empty chunk, a negative or narrow stride.
    assert!(camera_planes(I420, 640, 480, &[]).is_none());
    assert!(camera_planes(Nv12, 640, 480, &[chunk(0, 0, 640, total)]).is_none());
    assert!(camera_planes(Nv12, 640, 480, &[chunk(0, total as u32, -640, total)]).is_none());
    assert!(camera_planes(Nv12, 640, 480, &[chunk(0, total as u32, 639, total)]).is_none());
    // Mapped memory one byte short for the packed frame, or the offset past it.
    assert!(camera_planes(Nv12, 640, 480, &[chunk(0, total as u32, 640, total - 1)]).is_none());
    assert!(camera_planes(Nv12, 640, 480, &[chunk(1, total as u32, 640, total)]).is_none());
    assert!(camera_planes(Yuy2, 640, 480, &[chunk(0, 10, 1280, 640 * 2 * 480 - 1)]).is_none());
    // Two datas for three planes is neither layout.
    let two = [chunk(0, 307200, 640, 307200), chunk(0, 76800, 320, 76800)];
    assert!(camera_planes(I420, 640, 480, &two).is_none());
    // A separate plane that overruns its own data.
    let three = [
        chunk(0, 307200, 640, 307200),
        chunk(0, 76800, 320, 76799),
        chunk(0, 76800, 320, 76800),
    ];
    assert!(camera_planes(I420, 640, 480, &three).is_none());
    assert!(camera_planes(I420, 0, 480, &three).is_none());
}

#[test]
fn a_camera_exposed_twice_is_listed_once() {
    let keys = [
        (Some("v4l2:/dev/video0"), Some("40")),
        (Some("libcamera:cam0"), Some("40")),
        (Some("v4l2:/dev/video2"), Some("41")),
        (Some("v4l2:/dev/video2"), None),
        (None, None),
        (None, None),
    ];
    assert_eq!(
        first_of_each_camera(&keys),
        vec![true, false, true, false, true, true]
    );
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

    /// `asked`, and this system has a camera backend.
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

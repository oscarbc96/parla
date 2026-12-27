use vaapi::engine::I420;
use vaapi::nv12::{Nv12Layout, copy_i420_to_nv12};

fn planes(w: usize, h: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let y = (0..w * h).map(|i| (i % 251) as u8).collect();
    let u = (0..w / 2 * (h / 2)).map(|i| 100 + (i % 50) as u8).collect();
    let v = (0..w / 2 * (h / 2)).map(|i| 200 + (i % 50) as u8).collect();
    (y, u, v)
}

#[test]
fn tight_frame_interleaves_chroma() {
    let (w, h) = (4, 4);
    let (y, u, v) = planes(w, h);
    let frame = I420 {
        y: &y,
        u: &u,
        v: &v,
        strides: (w, w / 2, w / 2),
        width: w,
        height: h,
    };
    let layout = Nv12Layout {
        pitch_y: w,
        pitch_uv: w,
        offset_y: 0,
        offset_uv: w * h,
    };
    let mut dst = vec![0u8; w * h * 3 / 2];
    copy_i420_to_nv12(&mut dst, &layout, &frame, w, h).unwrap();
    assert_eq!(&dst[..w * h], &y[..]);
    for i in 0..w * h / 4 {
        assert_eq!(dst[w * h + 2 * i], u[i]);
        assert_eq!(dst[w * h + 2 * i + 1], v[i]);
    }
}

#[test]
fn pitches_offsets_and_source_strides_are_honoured_and_padding_replicates_edges() {
    // 6x4 visible in a 16x16 surface, source strides wider than the width, image pitch 32,
    // chroma plane at an odd-looking offset.
    let (w, h, cw, ch) = (6usize, 4usize, 16usize, 16usize);
    let ys = 10;
    let cs = 5;
    let mut y = vec![0xEEu8; ys * h];
    let mut u = vec![0xEEu8; cs * (h / 2)];
    let mut v = vec![0xEEu8; cs * (h / 2)];
    for r in 0..h {
        for c in 0..w {
            y[r * ys + c] = (r * 16 + c) as u8;
        }
    }
    for r in 0..h / 2 {
        for c in 0..w / 2 {
            u[r * cs + c] = (50 + r * 4 + c) as u8;
            v[r * cs + c] = (150 + r * 4 + c) as u8;
        }
    }
    let frame = I420 {
        y: &y,
        u: &u,
        v: &v,
        strides: (ys, cs, cs),
        width: w,
        height: h,
    };
    let layout = Nv12Layout {
        pitch_y: 32,
        pitch_uv: 32,
        offset_y: 64,
        offset_uv: 64 + 32 * ch + 128,
    };
    let mut dst = vec![0u8; layout.offset_uv + 32 * ch / 2];
    copy_i420_to_nv12(&mut dst, &layout, &frame, cw, ch).unwrap();
    let luma = |r: usize, c: usize| dst[layout.offset_y + r * 32 + c];
    assert_eq!(luma(1, 2), (16 + 2) as u8);
    assert_eq!(luma(0, 5), 5);
    assert_eq!(luma(0, 15), 5, "columns repeat the last pixel");
    assert_eq!(luma(15, 3), (3 * 16 + 3) as u8, "rows repeat the last row");
    assert_eq!(luma(15, 15), (3 * 16 + 5) as u8);
    let chroma = |r: usize, c: usize| {
        (
            dst[layout.offset_uv + r * 32 + 2 * c],
            dst[layout.offset_uv + r * 32 + 2 * c + 1],
        )
    };
    assert_eq!(chroma(1, 2), ((50 + 4 + 2) as u8, (150 + 4 + 2) as u8));
    assert_eq!(chroma(0, 7), (52, 152), "chroma columns repeat");
    assert_eq!(chroma(7, 0), (54, 154), "chroma rows repeat");
}

#[test]
fn a_destination_that_is_too_small_is_an_error() {
    let (w, h) = (16, 16);
    let (y, u, v) = planes(w, h);
    let frame = I420 {
        y: &y,
        u: &u,
        v: &v,
        strides: (w, w / 2, w / 2),
        width: w,
        height: h,
    };
    let layout = Nv12Layout {
        pitch_y: w,
        pitch_uv: w,
        offset_y: 0,
        offset_uv: w * h,
    };
    let mut dst = vec![0u8; w * h];
    assert!(copy_i420_to_nv12(&mut dst, &layout, &frame, w, h).is_err());
}

#[test]
fn a_source_plane_that_is_too_small_is_an_error() {
    let (w, h) = (16, 16);
    let (y, u, v) = planes(w, h);
    let frame = I420 {
        y: &y[..100],
        u: &u,
        v: &v,
        strides: (w, w / 2, w / 2),
        width: w,
        height: h,
    };
    let layout = Nv12Layout {
        pitch_y: w,
        pitch_uv: w,
        offset_y: 0,
        offset_uv: w * h,
    };
    let mut dst = vec![0u8; w * h * 3 / 2];
    assert!(copy_i420_to_nv12(&mut dst, &layout, &frame, w, h).is_err());
}

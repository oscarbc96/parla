//! The pure side of the Linux camera: which PipeWire pixel formats Parla
//! reads, how the camera's format is picked, and where the planes of a
//! buffer are. No PipeWire here, so it is compiled and tested on every
//! system; only Linux calls it.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::convert::{FormatCandidate, choose_format};

/// The raw camera formats Parla converts, by `spa_video_format` value.
const SPA_I420: u32 = 2;
const SPA_YUY2: u32 = 4;
const SPA_NV12: u32 = 23;

/// A raw camera pixel layout (video range, 4:2:0 or packed 4:2:2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraPixels {
    /// Planar Y, U, V.
    I420,
    /// Planar Y, then interleaved U and V.
    Nv12,
    /// Packed Y0 U Y1 V.
    Yuy2,
}

impl CameraPixels {
    /// Lower is preferred when two formats offer the same size and rate:
    /// I420 needs no conversion, NV12 a deinterleave, YUY2 the most work.
    fn rank(self) -> u8 {
        match self {
            Self::I420 => 0,
            Self::Nv12 => 1,
            Self::Yuy2 => 2,
        }
    }

    /// How many planes the layout has.
    fn planes(self) -> usize {
        match self {
            Self::I420 => 3,
            Self::Nv12 => 2,
            Self::Yuy2 => 1,
        }
    }
}

/// The layout of an SPA video format Parla converts (`None` for anything
/// else; MJPG is a different media subtype and never reaches here).
pub fn camera_pixels(spa_format: u32) -> Option<CameraPixels> {
    match spa_format {
        SPA_I420 => Some(CameraPixels::I420),
        SPA_NV12 => Some(CameraPixels::Nv12),
        SPA_YUY2 => Some(CameraPixels::Yuy2),
        _ => None,
    }
}

/// One raw format a camera offers: a pixel layout at a size, with the best
/// frame rate it reaches there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraCandidate {
    pub pixels: CameraPixels,
    pub width: u32,
    pub height: u32,
    pub max_fps: f64,
}

/// The index of the closest candidate to the request: the frame rate and
/// size rules of [`choose_format`], and among equals the cheapest layout
/// (I420, then NV12, then YUY2).
pub fn pick_candidate(
    candidates: &[CameraCandidate],
    width: u32,
    height: u32,
    fps: u32,
) -> Option<usize> {
    // `choose_format` returns the first of equals, so list the preferred
    // layouts first and map the answer back.
    let mut order: Vec<usize> = (0..candidates.len()).collect();
    order.sort_by_key(|&i| candidates[i].pixels.rank());
    let formats: Vec<FormatCandidate> = order
        .iter()
        .map(|&i| FormatCandidate {
            width: candidates[i].width,
            height: candidates[i].height,
            min_fps: 1.0,
            max_fps: candidates[i].max_fps,
        })
        .collect();
    choose_format(&formats, width, height, fps).map(|i| order[i])
}

/// One `spa_data` of a buffer: its chunk (what the producer filled) and the
/// size of the memory mapped for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataChunk {
    pub offset: u32,
    pub size: u32,
    pub stride: i32,
    pub maxsize: usize,
}

/// Where one plane starts: in data block `data`, `offset` bytes in, with
/// `stride` bytes per row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaneSpan {
    pub data: usize,
    pub offset: usize,
    pub stride: usize,
}

/// The planes of one frame, `count` of the `spans` in use (Y, U, V; or Y,
/// UV; or the one packed plane).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraPlanes {
    pub spans: [PlaneSpan; 3],
    pub count: usize,
}

/// One plane's shape: its rows, the bytes a row needs, the tight stride.
struct Shape {
    rows: u64,
    row_bytes: u64,
}

fn shapes(pixels: CameraPixels, width: u64, height: u64) -> Vec<Shape> {
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    match pixels {
        CameraPixels::I420 => vec![
            Shape {
                rows: height,
                row_bytes: width,
            },
            Shape {
                rows: ch,
                row_bytes: cw,
            },
            Shape {
                rows: ch,
                row_bytes: cw,
            },
        ],
        CameraPixels::Nv12 => vec![
            Shape {
                rows: height,
                row_bytes: width,
            },
            Shape {
                rows: ch,
                row_bytes: 2 * cw,
            },
        ],
        CameraPixels::Yuy2 => vec![Shape {
            rows: height,
            row_bytes: 4 * cw,
        }],
    }
}

/// Where the planes of a `width` x `height` frame are, after checking every
/// plane against the memory mapped for it.
///
/// With at least as many data blocks as planes, each plane is its own block
/// at that block's chunk offset and stride. With one block the planes are
/// packed in it, one after the other (V4L2 style): Y at the chunk offset,
/// then the chroma, with the chroma stride derived from the luma one. A zero
/// stride means tightly packed. A negative or too narrow stride, an empty
/// chunk, a plane that does not fit its memory, or a block count that is
/// neither layout is `None` (the frame is dropped).
pub fn camera_planes(
    pixels: CameraPixels,
    width: u32,
    height: u32,
    datas: &[DataChunk],
) -> Option<CameraPlanes> {
    if width == 0 || height == 0 {
        return None;
    }
    let shapes = shapes(pixels, u64::from(width), u64::from(height));
    let count = pixels.planes();
    let stride_of = |chunk: &DataChunk, shape: &Shape| -> Option<u64> {
        let stride = match chunk.stride {
            0 => shape.row_bytes,
            s if s < 0 => return None,
            s => u64::from(s.unsigned_abs()),
        };
        (stride >= shape.row_bytes).then_some(stride)
    };
    let fits = |chunk: &DataChunk, offset: u64, stride: u64, shape: &Shape| -> bool {
        let need = stride * (shape.rows - 1) + shape.row_bytes;
        chunk.size != 0 && offset + need <= chunk.maxsize as u64
    };
    let mut spans = [PlaneSpan::default(); 3];
    if datas.len() >= count {
        for (i, shape) in shapes.iter().enumerate() {
            let chunk = &datas[i];
            let stride = stride_of(chunk, shape)?;
            let offset = u64::from(chunk.offset);
            if !fits(chunk, offset, stride, shape) {
                return None;
            }
            spans[i] = PlaneSpan {
                data: i,
                offset: offset as usize,
                stride: stride as usize,
            };
        }
    } else if datas.len() == 1 {
        let chunk = &datas[0];
        let luma = stride_of(chunk, &shapes[0])?;
        let mut offset = u64::from(chunk.offset);
        for (i, shape) in shapes.iter().enumerate() {
            let stride = match (pixels, i) {
                (_, 0) => luma,
                (CameraPixels::I420, _) => luma.div_ceil(2),
                _ => luma,
            };
            if stride < shape.row_bytes || !fits(chunk, offset, stride, shape) {
                return None;
            }
            spans[i] = PlaneSpan {
                data: 0,
                offset: offset as usize,
                stride: stride as usize,
            };
            offset += stride * shape.rows;
        }
    } else {
        return None;
    }
    Some(CameraPlanes { spans, count })
}

/// The frame rate to run at: the request, lowered to what the format
/// reaches (rounded, so 29.97 runs 30), and at least 1.
pub fn chosen_fps(requested: u32, max_fps: f64) -> u32 {
    let reach = max_fps.round().clamp(1.0, 1000.0) as u32;
    requested.max(1).min(reach)
}

/// Which nodes to keep when one camera is exposed twice (for example through
/// both v4l2 and libcamera): a node is dropped when an earlier one has the
/// same `object.path` or the same `device.id`. The nodes come in the order
/// they are listed (lowest id first), so the first is kept. Each key is
/// `(object.path, device.id)`.
pub fn first_of_each_camera(keys: &[(Option<&str>, Option<&str>)]) -> Vec<bool> {
    let mut paths = std::collections::HashSet::new();
    let mut devices = std::collections::HashSet::new();
    keys.iter()
        .map(|(path, device)| {
            let seen = path.is_some_and(|p| paths.contains(p))
                || device.is_some_and(|d| devices.contains(d));
            if let Some(p) = path {
                paths.insert(*p);
            }
            if let Some(d) = device {
                devices.insert(*d);
            }
            !seen
        })
        .collect()
}

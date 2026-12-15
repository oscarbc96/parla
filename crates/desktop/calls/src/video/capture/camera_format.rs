//! The pure side of the Linux and Windows cameras: which pixel formats Parla
//! reads, how the camera's format is picked, where the planes of a buffer
//! are, and (Windows) how Media Foundation's fourcc subtypes, error codes
//! and privacy setting are read. No PipeWire and no Media Foundation here,
//! so it is compiled and tested on every system.
#![cfg_attr(not(any(target_os = "linux", windows)), allow(dead_code))]

#[cfg(any(windows, test))]
use super::Permission;
#[cfg(any(windows, test))]
use super::convert::{Range, even_size, i420_copy, i420_len, nv12_to_i420, yuy2_to_i420};
#[cfg(any(windows, test))]
use crate::video::VideoError;

use super::convert::{FormatCandidate, choose_format};

/// The raw camera formats Parla converts, by `spa_video_format` value.
#[cfg(any(target_os = "linux", test))]
const SPA_I420: u32 = 2;
#[cfg(any(target_os = "linux", test))]
const SPA_YUY2: u32 = 4;
#[cfg(any(target_os = "linux", test))]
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
    #[cfg(any(target_os = "linux", test))]
    fn planes(self) -> usize {
        match self {
            Self::I420 => 3,
            Self::Nv12 => 2,
            Self::Yuy2 => 1,
        }
    }
}

#[cfg(any(target_os = "linux", test))]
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

#[cfg(any(target_os = "linux", test))]
/// One `spa_data` of a buffer: its chunk (what the producer filled) and the
/// size of the memory mapped for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataChunk {
    pub offset: u32,
    pub size: u32,
    pub stride: i32,
    pub maxsize: usize,
}

#[cfg(any(target_os = "linux", test))]
/// Where one plane starts: in data block `data`, `offset` bytes in, with
/// `stride` bytes per row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaneSpan {
    pub data: usize,
    pub offset: usize,
    pub stride: usize,
}

#[cfg(any(target_os = "linux", test))]
/// The planes of one frame, `count` of the `spans` in use (Y, U, V; or Y,
/// UV; or the one packed plane).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CameraPlanes {
    pub spans: [PlaneSpan; 3],
    pub count: usize,
}

#[cfg(any(target_os = "linux", test))]
/// One plane's shape: its rows, the bytes a row needs, the tight stride.
struct Shape {
    rows: u64,
    row_bytes: u64,
}

#[cfg(any(target_os = "linux", test))]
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

#[cfg(any(target_os = "linux", test))]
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

#[cfg(any(target_os = "linux", test))]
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

// ------------------------------------------------------------ Media Foundation

/// `MFVideoFormat_*` subtypes are `{fourcc-0000-0010-8000-00AA00389B71}`
/// GUIDs: the first field is the fourcc, read little endian.
#[cfg(any(windows, test))]
const MF_NV12: u32 = u32::from_le_bytes(*b"NV12");
#[cfg(any(windows, test))]
const MF_YUY2: u32 = u32::from_le_bytes(*b"YUY2");
#[cfg(any(windows, test))]
const MF_I420: u32 = u32::from_le_bytes(*b"I420");
/// IYUV is I420 under another name.
#[cfg(any(windows, test))]
const MF_IYUV: u32 = u32::from_le_bytes(*b"IYUV");

/// The layout of a raw Media Foundation subtype Parla converts (`None` for
/// anything else: MJPG, H.264, RGB).
#[cfg(any(windows, test))]
pub fn mf_pixels(subtype_fourcc: u32) -> Option<CameraPixels> {
    match subtype_fourcc {
        MF_I420 | MF_IYUV => Some(CameraPixels::I420),
        MF_NV12 => Some(CameraPixels::Nv12),
        MF_YUY2 => Some(CameraPixels::Yuy2),
        _ => None,
    }
}

/// The fourcc to ask the source reader for, given what the camera offers
/// natively: a raw layout Parla converts is asked for as is; anything else
/// (MJPG, the usual one) is asked for as NV12, which the reader's decoder
/// and video processor produce.
#[cfg(any(windows, test))]
pub fn mf_output_fourcc(native_fourcc: u32) -> u32 {
    if mf_pixels(native_fourcc).is_some() {
        native_fourcc
    } else {
        MF_NV12
    }
}

/// Media Foundation packs a frame size and a frame rate as two `u32` in one
/// `u64`: the first (width, numerator) high, the second low.
#[cfg(any(windows, test))]
pub fn unpack_pair(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, packed as u32)
}

#[cfg(any(windows, test))]
pub fn pack_pair(hi: u32, lo: u32) -> u64 {
    (u64::from(hi) << 32) | u64::from(lo)
}

/// A frame rate ratio as frames per second (0 for a zero denominator).
#[cfg(any(windows, test))]
pub fn ratio_fps(numerator: u32, denominator: u32) -> f64 {
    if denominator == 0 {
        0.0
    } else {
        f64::from(numerator) / f64::from(denominator)
    }
}

/// What a Media Foundation failure means for the call.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraFault {
    /// The Windows camera privacy setting (or a policy) refuses the app.
    Denied,
    /// Another app has the camera open.
    Busy,
    /// The camera is gone (unplugged, disabled).
    Lost,
    /// Anything else.
    Other,
}

// The HRESULTs below are `HRESULT_FROM_WIN32` of the Win32 errors a camera
// open or read reports.
#[cfg(any(windows, test))]
const E_ACCESSDENIED: i32 = 0x8007_0005_u32 as i32;
#[cfg(any(windows, test))]
const SHARING_VIOLATION: i32 = 0x8007_0020_u32 as i32;
#[cfg(any(windows, test))]
const BUSY: i32 = 0x8007_00AA_u32 as i32;
#[cfg(any(windows, test))]
const DEVICE_IN_USE: i32 = 0x8007_0964_u32 as i32;
#[cfg(any(windows, test))]
const GEN_FAILURE: i32 = 0x8007_001F_u32 as i32;
#[cfg(any(windows, test))]
const DEVICE_NOT_CONNECTED: i32 = 0x8007_048F_u32 as i32;
#[cfg(any(windows, test))]
const NOT_FOUND: i32 = 0x8007_0490_u32 as i32;

/// Sorts an HRESULT from Media Foundation into a [`CameraFault`].
#[cfg(any(windows, test))]
pub fn classify_hresult(hr: i32) -> CameraFault {
    match hr {
        E_ACCESSDENIED => CameraFault::Denied,
        SHARING_VIOLATION | BUSY | DEVICE_IN_USE => CameraFault::Busy,
        GEN_FAILURE | DEVICE_NOT_CONNECTED | NOT_FOUND => CameraFault::Lost,
        _ => CameraFault::Other,
    }
}

/// The capture error for a fault while doing `what`; `detail` is the
/// system's own text.
#[cfg(any(windows, test))]
pub fn fault_error(fault: CameraFault, what: &str, detail: &str) -> VideoError {
    match fault {
        CameraFault::Denied => VideoError::PermissionDenied(format!(
            "{what}: Windows blocks camera access (Settings > Privacy & security > Camera)"
        )),
        CameraFault::Busy => VideoError::Source(format!(
            "{what}: the camera is in use by another app ({detail})"
        )),
        CameraFault::Lost => {
            VideoError::Source(format!("{what}: the camera is not connected ({detail})"))
        }
        CameraFault::Other => VideoError::Source(format!("{what}: {detail}")),
    }
}

/// The permission from the camera privacy values Windows keeps under
/// `CapabilityAccessManager\ConsentStore\webcam` (the all-apps switch and
/// the desktop-apps switch): any `Deny` is [`Permission::Denied`]; `Allow`
/// or nothing set is granted (desktop apps are never prompted).
#[cfg(any(windows, test))]
pub fn consent_permission(values: &[Option<&str>]) -> Permission {
    if values
        .iter()
        .flatten()
        .any(|v| v.eq_ignore_ascii_case("Deny"))
    {
        Permission::Denied
    } else {
        Permission::Granted
    }
}

/// Where the planes of one contiguous NV12 sample are.
#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nv12Layout {
    pub stride: usize,
    /// Where the interleaved chroma plane starts.
    pub uv_offset: usize,
}

/// The planes of a contiguous NV12 buffer of `len` bytes with `stride` bytes
/// a row (0 means tight). The chroma follows the luma at `stride` times the
/// rows the buffer holds, which can exceed `height` by alignment padding
/// (at most 16 rows); that is read from the buffer's length when it fits
/// exactly. `None` for a negative or too narrow stride or a short buffer.
#[cfg(any(windows, test))]
pub fn nv12_layout(width: u32, height: u32, stride: i32, len: usize) -> Option<Nv12Layout> {
    let (w, h) = (width as usize, height as usize);
    if w == 0 || h == 0 || stride < 0 {
        return None;
    }
    let stride = if stride == 0 { w } else { stride as usize };
    if stride < w {
        return None;
    }
    let chroma_rows = h.div_ceil(2);
    let rows = if len.is_multiple_of(stride) && len >= stride * (h + chroma_rows) {
        // Exactly `rows` luma rows and half as many chroma rows.
        let total = len / stride;
        let padded = total * 2 / 3;
        if (total * 2).is_multiple_of(3) && (h..=h + 16).contains(&padded) {
            padded
        } else {
            h
        }
    } else {
        h
    };
    let uv_offset = stride * rows;
    (len >= uv_offset + stride * (chroma_rows - 1) + w.next_multiple_of(2))
        .then_some(Nv12Layout { stride, uv_offset })
}

/// Converts one contiguous Media Foundation sample of `pixels` (`width` x
/// `height` as the camera reports, `stride` bytes a row of the first plane,
/// 0 for tight) into packed I420 of the even size inside it.
#[cfg(any(windows, test))]
pub fn sample_to_i420(
    pixels: CameraPixels,
    data: &[u8],
    width: u32,
    height: u32,
    stride: i32,
) -> Result<Vec<u8>, VideoError> {
    let (w, h) = even_size(width, height);
    let bad =
        |what: &str| VideoError::Frame(format!("{what} sample does not fit {width}x{height}"));
    let mut out = vec![0u8; i420_len(w, h)];
    match pixels {
        CameraPixels::Nv12 => {
            let layout =
                nv12_layout(width, height, stride, data.len()).ok_or_else(|| bad("NV12"))?;
            nv12_to_i420(
                data,
                layout.stride,
                &data[layout.uv_offset..],
                layout.stride,
                w,
                h,
                Range::Video,
                &mut out,
            )?;
        }
        CameraPixels::Yuy2 => {
            let stride = match stride {
                0 => 2 * width as usize,
                s if s > 0 => s as usize,
                _ => return Err(bad("YUY2")),
            };
            yuy2_to_i420(data, stride, w, h, &mut out)?;
        }
        CameraPixels::I420 => {
            let y_stride = match stride {
                0 => width as usize,
                s if s > 0 => s as usize,
                _ => return Err(bad("I420")),
            };
            let c_stride = y_stride.div_ceil(2);
            let u_at = y_stride * height as usize;
            let v_at = u_at + c_stride * (height as usize).div_ceil(2);
            if data.len() < v_at {
                return Err(bad("I420"));
            }
            i420_copy(
                data,
                y_stride,
                &data[u_at..],
                c_stride,
                &data[v_at..],
                c_stride,
                w,
                h,
                &mut out,
            )?;
        }
    }
    Ok(out)
}

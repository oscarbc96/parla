//! VideoToolbox H.264 encode and decode.
//!
//! The encoder is synchronous: it hands one frame to a
//! `VTCompressionSession`, completes the session and returns the one encoded
//! picture. The decoder keeps the current SPS and PPS, builds a format
//! description (and a fresh session) when they change, and hands
//! the decoded pixel buffer to the window as a `surface`. Both are used on a single video
//! thread, which is why they are `Send` but never shared.
//!
//! Hardware acceleration is used when the machine offers it; the software
//! encoder is the fallback, so this works in a VM without a media engine.

use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::{Mutex, PoisonError};

use super::VideoError;
use super::capture::convert::{Range, even_size, i420_len, i420_to_nv12, nv12_to_i420};
use super::codec::{EncodedVideo, EncoderSettings, VideoCodecs, VideoDecoder, VideoEncoder};
use super::frame::I420Frame;
use super::h264;
use super::surface::{self, Matrix, Nv12, SurfacePool};
use crate::frames::VideoFrame;
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, Type,
    kCFAllocatorNull,
};
use objc2_core_media::{
    CMBlockBuffer, CMFormatDescription, CMSampleBuffer, CMSampleTimingInfo, CMTime,
    CMVideoFormatDescriptionCreateFromH264ParameterSets, CMVideoFormatDescriptionGetDimensions,
    CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
    kCMFormatDescriptionExtension_FullRangeVideo, kCMSampleAttachmentKey_NotSync, kCMTimeInvalid,
    kCMVideoCodecType_H264,
};
use objc2_core_video::CVImageBuffer;
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferCreate, CVPixelBufferGetBaseAddressOfPlane,
    CVPixelBufferGetBytesPerRowOfPlane, CVPixelBufferGetHeight, CVPixelBufferGetHeightOfPlane,
    CVPixelBufferGetPixelFormatType, CVPixelBufferGetPlaneCount, CVPixelBufferGetWidth,
    CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool,
    CVPixelBufferUnlockBaseAddress, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVImageBufferYCbCrMatrixKey, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange, kCVPixelFormatType_420YpCbCr8Planar,
    kCVPixelFormatType_420YpCbCr8PlanarFullRange, kCVReturnSuccess,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTDecodeFrameFlags, VTDecodeInfoFlags,
    VTDecompressionOutputCallbackRecord, VTDecompressionSession, VTEncodeInfoFlags, VTSession,
    VTSessionSetProperty, kVTCompressionPropertyKey_AllowFrameReordering,
    kVTCompressionPropertyKey_AverageBitRate, kVTCompressionPropertyKey_DataRateLimits,
    kVTCompressionPropertyKey_ExpectedFrameRate, kVTCompressionPropertyKey_MaxKeyFrameInterval,
    kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_RealTime, kVTEncodeFrameOptionKey_ForceKeyFrame,
    kVTInvalidSessionErr, kVTProfileLevel_H264_Baseline_3_1,
};

/// The system's H.264 codecs, VideoToolbox.
pub struct VtCodecs;

impl VideoCodecs for VtCodecs {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        Ok(Box::new(VtEncoder::new(settings)?))
    }

    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
        Ok(Box::new(VtDecoder::new()))
    }
}

// ---------------------------------------------------------------- helpers

type OSStatus = i32;

/// A `CFDictionary` reference regardless of its generic parameters.
///
/// SAFETY: the generic parameters are markers; the Core Foundation object
/// and its layout are the same.
pub(super) fn as_cf_dictionary(dict: &CFDictionary<CFType, CFType>) -> &CFDictionary {
    unsafe { &*(dict as *const CFDictionary<CFType, CFType> as *const CFDictionary) }
}

fn set_property(session: &impl AsSession, key: &CFString, value: Option<&CFType>) -> OSStatus {
    // SAFETY: a live session, a live key and an optional live value.
    unsafe { VTSessionSetProperty(session.as_session(), key, value) }
}

/// The two session types, for `VTSessionSetProperty` and
/// `VTSessionCopyProperty`.
trait AsSession {
    fn as_session(&self) -> &VTSession;
}

impl AsSession for VTCompressionSession {
    fn as_session(&self) -> &VTSession {
        // SAFETY: see `as_session`: the C API takes any VT session.
        unsafe { &*(self as *const VTCompressionSession as *const VTSession) }
    }
}

impl AsSession for VTDecompressionSession {
    fn as_session(&self) -> &VTSession {
        // SAFETY: see above.
        unsafe { &*(self as *const VTDecompressionSession as *const VTSession) }
    }
}

fn set_bool(session: &impl AsSession, key: &CFString, value: bool) {
    let _ = set_property(session, key, Some(CFBoolean::new(value)));
}

fn set_number(session: &impl AsSession, key: &CFString, value: i64) {
    let number = CFNumber::new_i64(value);
    let _ = set_property(session, key, Some(&number));
}

/// `AverageBitRate` and `DataRateLimits` for `kbps`.
fn set_bitrate(session: &impl AsSession, kbps: u32) -> Result<(), VideoError> {
    // SAFETY: framework property keys.
    let (average_key, limits_key) = unsafe {
        (
            kVTCompressionPropertyKey_AverageBitRate,
            kVTCompressionPropertyKey_DataRateLimits,
        )
    };
    let bits = i64::from(kbps.max(1)) * 1000;
    set_number(session, average_key, bits);
    let bytes = CFNumber::new_i64(bits * 3 / 2 / 8);
    let seconds = CFNumber::new_i32(1);
    let values: [&CFType; 2] = [&bytes, &seconds];
    let limits = CFArray::<CFType>::from_objects(&values);
    // Some encoders (the software fallback in a VM, for one) do not support
    // a hard data rate; the average target still applies.
    let _ = set_property(session, limits_key, Some(&*limits));
    Ok(())
}

/// The pixel buffers the encoder accepts best: planar I420, or NV12 video
/// range when the encoder (or its pool) only takes that.
fn iosurface_attributes() -> CFRetained<CFDictionary<CFType, CFType>> {
    let empty = CFDictionary::<CFType, CFType>::empty();
    // SAFETY: a framework constant.
    let keys: [&CFType; 1] = [unsafe { kCVPixelBufferIOSurfacePropertiesKey }];
    let values: [&CFType; 1] = [&empty];
    CFDictionary::from_slices(&keys, &values)
}

/// The matrix the picture says its samples were made with; BT.601 when it
/// says none.
fn matrix(buffer: &CVPixelBuffer) -> Matrix {
    // SAFETY: framework constants, and no attachment mode is asked for.
    let (matrix, bt709) = unsafe {
        (
            buffer.attachment(kCVImageBufferYCbCrMatrixKey, ptr::null_mut()),
            kCVImageBufferYCbCrMatrix_ITU_R_709_2,
        )
    };
    let bt709: &CFType = bt709;
    if matrix.is_some_and(|m| *m == *bt709) {
        Matrix::Bt709
    } else {
        Matrix::Bt601
    }
}

/// The range a stream's samples have. The decoder is asked for just that, so
/// it has nothing to convert.
fn stream_range(format: &CMFormatDescription) -> Range {
    // SAFETY: a live format description and a framework constant.
    let flag = unsafe { format.extension(kCMFormatDescriptionExtension_FullRangeVideo) };
    let yes: &CFType = CFBoolean::new(true);
    if flag.is_some_and(|f| *f == *yes) {
        Range::Full
    } else {
        Range::Video
    }
}

/// The range of an NV12 buffer; `None` for any other layout.
pub(super) fn nv12_range(buffer: &CVPixelBuffer) -> Option<Range> {
    match CVPixelBufferGetPixelFormatType(buffer) {
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange => Some(Range::Video),
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange => Some(Range::Full),
        _ => None,
    }
}

/// Runs `convert` over the planes of two NV12 buffers, `to` being a buffer
/// nobody else holds.
pub(super) fn with_nv12_planes(
    from: &CVPixelBuffer,
    to: &CVPixelBuffer,
    convert: impl FnOnce(Nv12<&[u8]>, Nv12<&mut [u8]>),
) -> Result<(), VideoError> {
    if [from, to].iter().any(|b| nv12_range(b).is_none()) {
        return Err(VideoError::Frame("not an NV12 buffer".into()));
    }
    let _from = lock(from, CVPixelBufferLockFlags::ReadOnly)?;
    let _to = lock(to, CVPixelBufferLockFlags(0))?;
    // SAFETY: both buffers stay locked until the end, `to` for writing with
    // no other user, and its two planes do not overlap.
    let planes = unsafe {
        (
            plane_slice(from, 0),
            plane_slice(from, 1),
            plane_slice_mut(to, 0),
            plane_slice_mut(to, 1),
        )
    };
    let (Some(y), Some(uv), Some(y_out), Some(uv_out)) = planes else {
        return Err(VideoError::Frame("NV12 buffer without planes".into()));
    };
    convert([y, uv], [y_out, uv_out]);
    Ok(())
}

fn force_keyframe_properties() -> CFRetained<CFDictionary<CFType, CFType>> {
    // SAFETY: a framework constant.
    let keys: [&CFType; 1] = [unsafe { kVTEncodeFrameOptionKey_ForceKeyFrame }];
    let values: [&CFType; 1] = [CFBoolean::new(true)];
    CFDictionary::from_slices(&keys, &values)
}

/// Unlocks a pixel buffer when dropped.
struct Locked<'a> {
    buffer: &'a CVPixelBuffer,
    flags: CVPixelBufferLockFlags,
}

impl Drop for Locked<'_> {
    fn drop(&mut self) {
        // SAFETY: paired with the successful lock that made this guard.
        unsafe { CVPixelBufferUnlockBaseAddress(self.buffer, self.flags) };
    }
}

fn lock(buffer: &CVPixelBuffer, flags: CVPixelBufferLockFlags) -> Result<Locked<'_>, VideoError> {
    // SAFETY: a live pixel buffer; the guard unlocks it.
    let status = unsafe { CVPixelBufferLockBaseAddress(buffer, flags) };
    if status != kCVReturnSuccess {
        return Err(VideoError::Frame(format!(
            "pixel buffer lock failed: {status}"
        )));
    }
    Ok(Locked { buffer, flags })
}

/// Video range to full range, for writing our video-range frames into a
/// buffer the system made full range.
fn expand_range_tables() -> ([u8; 256], [u8; 256]) {
    let mut y = [0u8; 256];
    let mut c = [0u8; 256];
    for i in 0..256 {
        let value = i as f32;
        y[i] = ((value - 16.0) * 255.0 / 219.0).round().clamp(0.0, 255.0) as u8;
        c[i] = (128.0 + (value - 128.0) * 255.0 / 224.0)
            .round()
            .clamp(0.0, 255.0) as u8;
    }
    (y, c)
}

/// Full range to video range, for reading a full-range decoded buffer into
/// our video-range frames.
fn full_range_tables() -> ([u8; 256], [u8; 256]) {
    let mut y = [0u8; 256];
    let mut c = [0u8; 256];
    for i in 0..256 {
        let value = i as f32;
        y[i] = (16.0 + value * 219.0 / 255.0).round() as u8;
        c[i] = (128.0 + (value - 128.0) * 224.0 / 255.0).round() as u8;
    }
    (y, c)
}

/// Fills a planar 4:2:0 buffer from an I420 frame.
fn fill_planar(buffer: &CVPixelBuffer, frame: &I420Frame, full: bool) -> Result<(), VideoError> {
    let planes = CVPixelBufferGetPlaneCount(buffer);
    if planes < 3 {
        return Err(VideoError::Frame(
            "planar buffer without three planes".into(),
        ));
    }
    let (w, h) = (frame.width as usize, frame.height as usize);
    // SAFETY: the buffer is locked for writing by the caller.
    unsafe {
        let strides = [
            CVPixelBufferGetBytesPerRowOfPlane(buffer, 0),
            CVPixelBufferGetBytesPerRowOfPlane(buffer, 1),
            CVPixelBufferGetBytesPerRowOfPlane(buffer, 2),
        ];
        let bases = [
            CVPixelBufferGetBaseAddressOfPlane(buffer, 0) as *mut u8,
            CVPixelBufferGetBaseAddressOfPlane(buffer, 1) as *mut u8,
            CVPixelBufferGetBaseAddressOfPlane(buffer, 2) as *mut u8,
        ];
        if bases.iter().any(|b| b.is_null()) {
            return Err(VideoError::Frame("planar buffer without planes".into()));
        }
        let (y_lut, c_lut) = if full {
            expand_range_tables()
        } else {
            ([0u8; 256], [0u8; 256])
        };
        let map = |plane: usize, src: &[u8], width: usize, height: usize, chroma: bool| {
            let base = bases[plane];
            let stride = strides[plane];
            let lut = if full {
                Some(if chroma { &c_lut } else { &y_lut })
            } else {
                None
            };
            for row in 0..height {
                let dst = base.add(row * stride);
                for col in 0..width {
                    let value = src[row * width + col];
                    *dst.add(col) = match lut {
                        Some(lut) => lut[usize::from(value)],
                        None => value,
                    };
                }
            }
        };
        map(0, frame.y(), w, h, false);
        map(1, frame.u(), w / 2, h / 2, true);
        map(2, frame.v(), w / 2, h / 2, true);
    }
    Ok(())
}

/// Fills an NV12 buffer from an I420 frame.
fn fill_nv12(buffer: &CVPixelBuffer, frame: &I420Frame, full: bool) -> Result<(), VideoError> {
    let planes = CVPixelBufferGetPlaneCount(buffer);
    if planes < 2 {
        return Err(VideoError::Frame("NV12 buffer without two planes".into()));
    }
    // SAFETY: the caller holds the write lock and is the buffer's only user;
    // the two planes do not overlap.
    let (Some((y, y_stride)), Some((uv, uv_stride))) =
        (unsafe { (plane_slice_mut(buffer, 0), plane_slice_mut(buffer, 1)) })
    else {
        return Err(VideoError::Frame("NV12 buffer without planes".into()));
    };
    let range = if full { Range::Full } else { Range::Video };
    i420_to_nv12(frame, range, y, y_stride, uv, uv_stride)
}

pub(super) fn fill_pixel_buffer(
    buffer: &CVPixelBuffer,
    frame: &I420Frame,
) -> Result<(), VideoError> {
    let format = CVPixelBufferGetPixelFormatType(buffer);
    let _locked = lock(buffer, CVPixelBufferLockFlags(0))?;
    match format {
        f if f == kCVPixelFormatType_420YpCbCr8Planar => fill_planar(buffer, frame, false),
        f if f == kCVPixelFormatType_420YpCbCr8PlanarFullRange => fill_planar(buffer, frame, true),
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange => {
            fill_nv12(buffer, frame, false)
        }
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange => fill_nv12(buffer, frame, true),
        other => Err(VideoError::Frame(format!(
            "unsupported input pixel format {other:#010x}"
        ))),
    }
}

fn input_format_supported(format: u32) -> bool {
    format == kCVPixelFormatType_420YpCbCr8Planar
        || format == kCVPixelFormatType_420YpCbCr8PlanarFullRange
        || format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        || format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange
}

/// One read-only plane of a locked pixel buffer, with its row stride.
///
/// SAFETY: the caller must hold a read lock on the buffer for the lifetime
/// of the returned slice; each plane spans bytes-per-row times its height.
unsafe fn plane_slice(image: &CVPixelBuffer, index: usize) -> Option<(&[u8], usize)> {
    // SAFETY: the caller guarantees the lock.
    unsafe {
        let base = CVPixelBufferGetBaseAddressOfPlane(image, index) as *const u8;
        if base.is_null() {
            return None;
        }
        let stride = CVPixelBufferGetBytesPerRowOfPlane(image, index);
        let rows = CVPixelBufferGetHeightOfPlane(image, index);
        Some((std::slice::from_raw_parts(base, stride * rows), stride))
    }
}

/// One plane of a pixel buffer locked for writing, with its row stride.
///
/// SAFETY: the caller must hold a write lock for the lifetime of the returned
/// slice and be the only user of that plane.
#[allow(clippy::mut_from_ref)]
unsafe fn plane_slice_mut(image: &CVPixelBuffer, index: usize) -> Option<(&mut [u8], usize)> {
    // SAFETY: the caller guarantees the lock and exclusive access.
    unsafe {
        let base = CVPixelBufferGetBaseAddressOfPlane(image, index) as *mut u8;
        if base.is_null() {
            return None;
        }
        let stride = CVPixelBufferGetBytesPerRowOfPlane(image, index);
        let rows = CVPixelBufferGetHeightOfPlane(image, index);
        Some((std::slice::from_raw_parts_mut(base, stride * rows), stride))
    }
}

/// Copies a decoded pixel buffer (NV12 or planar, video or full range) into
/// a packed I420 frame.
pub(super) fn pixel_buffer_to_i420(image: &CVPixelBuffer) -> Result<I420Frame, VideoError> {
    let (width, height) = (
        CVPixelBufferGetWidth(image) as u32,
        CVPixelBufferGetHeight(image) as u32,
    );
    let (width, height) = even_size(width, height);
    if width < 2 || height < 2 {
        return Err(VideoError::Frame("decoded frame has no size".into()));
    }
    let mut data = vec![0u8; i420_len(width, height)];
    let format = CVPixelBufferGetPixelFormatType(image);
    let _locked = lock(image, CVPixelBufferLockFlags::ReadOnly)?;
    match format {
        f if f == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            || f == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange =>
        {
            if CVPixelBufferGetPlaneCount(image) < 2 {
                return Err(VideoError::Frame("NV12 output without two planes".into()));
            }
            // SAFETY: locked for reading until `_locked` drops; each plane
            // spans bytes-per-row times its height.
            // SAFETY: the buffer is locked for reading until `_locked` drops.
            let (Some((y, y_stride)), Some((uv, uv_stride))) =
                (unsafe { (plane_slice(image, 0), plane_slice(image, 1)) })
            else {
                return Err(VideoError::Frame("NV12 output plane missing".into()));
            };
            let range = if format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange {
                Range::Full
            } else {
                Range::Video
            };
            nv12_to_i420(y, y_stride, uv, uv_stride, width, height, range, &mut data)?;
        }
        f if f == kCVPixelFormatType_420YpCbCr8Planar
            || f == kCVPixelFormatType_420YpCbCr8PlanarFullRange =>
        {
            if CVPixelBufferGetPlaneCount(image) < 3 {
                return Err(VideoError::Frame(
                    "planar output without three planes".into(),
                ));
            }
            let full = f == kCVPixelFormatType_420YpCbCr8PlanarFullRange;
            let (y_lut, c_lut) = if full {
                full_range_tables()
            } else {
                ([0u8; 256], [0u8; 256])
            };
            let (w, h) = (width as usize, height as usize);
            let (luma, chroma) = data.split_at_mut(w * h);
            let (u_out, v_out) = chroma.split_at_mut(w * h / 4);
            let planes: [(usize, &mut [u8], usize, usize); 3] = [
                (0, luma, w, h),
                (1, u_out, w / 2, h / 2),
                (2, v_out, w / 2, h / 2),
            ];
            for (index, out, plane_width, plane_height) in planes {
                // SAFETY: locked for reading; the plane spans stride times
                // its height.
                let base = CVPixelBufferGetBaseAddressOfPlane(image, index) as *const u8;
                if base.is_null() {
                    return Err(VideoError::Frame("planar output plane missing".into()));
                }
                let stride = CVPixelBufferGetBytesPerRowOfPlane(image, index);
                for row in 0..plane_height {
                    // SAFETY: the plane has `plane_height` rows of at least
                    // `plane_width` bytes each.
                    let src =
                        unsafe { std::slice::from_raw_parts(base.add(row * stride), plane_width) };
                    for (dst, &value) in out[row * plane_width..(row + 1) * plane_width]
                        .iter_mut()
                        .zip(src)
                    {
                        *dst = if !full {
                            value
                        } else if index == 0 {
                            y_lut[usize::from(value)]
                        } else {
                            c_lut[usize::from(value)]
                        };
                    }
                }
            }
        }
        other => {
            return Err(VideoError::Frame(format!(
                "unsupported decoded pixel format {other:#010x}"
            )));
        }
    }
    // The decoded timestamp is not carried through VideoToolbox; the
    // receiver only paints the newest frame.
    I420Frame::new(width, height, 0, data)
}

/// Whether a sample buffer is a sync sample (a keyframe).
fn sample_is_keyframe(sample: &CMSampleBuffer) -> bool {
    // SAFETY: a live sample buffer.
    let Some(attachments) = (unsafe { sample.sample_attachments_array(false) }) else {
        return true;
    };
    // SAFETY: every element of a sample attachments array is a dictionary.
    let dictionary: &CFArray<CFDictionary<CFString, CFType>> = unsafe {
        &*(attachments.as_ref() as *const CFArray as *const CFArray<CFDictionary<CFString, CFType>>)
    };
    let Some(dictionary) = dictionary.get(0) else {
        return true;
    };
    // SAFETY: a framework constant.
    let key = unsafe { kCMSampleAttachmentKey_NotSync };
    match dictionary.get(key) {
        Some(value) => match value.downcast::<CFBoolean>() {
            // NotSync absent or false means a keyframe.
            Ok(not_sync) => !not_sync.as_bool(),
            Err(_) => true,
        },
        None => true,
    }
}

/// The encoded picture in a `CMSampleBuffer`, as Annex B.
fn encoded_picture(sample: &CMSampleBuffer) -> Result<EncodedVideo, String> {
    // SAFETY: a live sample buffer.
    let block = unsafe { sample.data_buffer() }.ok_or_else(|| "no data buffer".to_string())?;
    // SAFETY: as above.
    let length = unsafe { block.data_length() };
    let mut avcc = vec![0u8; length];
    let Some(destination) = NonNull::new(avcc.as_mut_ptr().cast::<c_void>()) else {
        return Err("empty data buffer".into());
    };
    // SAFETY: the locked buffer is at least `length` bytes, the destination
    // is a writable slice of that size.
    let status = unsafe { block.copy_data_bytes(0, length, destination) };
    if status != 0 {
        return Err(format!("block buffer copy failed: status {status}"));
    }
    // SAFETY: a live sample buffer.
    let format = unsafe { sample.format_description() }
        .ok_or_else(|| "no format description".to_string())?;
    let mut count = 0usize;
    let mut header_length = 0i32;
    // SAFETY: the format description is live; the null pointers are allowed.
    let status = unsafe {
        CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
            &format,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut count,
            &mut header_length,
        )
    };
    if status != 0 {
        return Err(format!("H.264 parameter sets unreadable: status {status}"));
    }
    if header_length != 4 {
        return Err(format!(
            "VideoToolbox used {header_length}-byte NAL lengths, expected 4"
        ));
    }
    let keyframe = sample_is_keyframe(sample);
    let mut data = Vec::with_capacity(avcc.len() + 64);
    if keyframe {
        for index in 0..count.min(2) {
            let mut pointer: *const u8 = ptr::null();
            let mut size = 0usize;
            // SAFETY: the format description is live; both outputs are
            // valid mutable pointers.
            let status = unsafe {
                CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                    &format,
                    index,
                    &mut pointer,
                    &mut size,
                    ptr::null_mut(),
                    ptr::null_mut(),
                )
            };
            if status == 0 && !pointer.is_null() && size > 0 {
                // SAFETY: the pointer refers to `size` bytes inside the
                // retained format description.
                let nal = unsafe { std::slice::from_raw_parts(pointer, size) };
                data.extend_from_slice(&[0, 0, 0, 1]);
                data.extend_from_slice(nal);
            }
        }
    }
    h264::avcc_to_annexb(&avcc, &mut data).map_err(|e| e.to_string())?;
    Ok(EncodedVideo {
        data,
        keyframe,
        timestamp_us: 0,
    })
}

// ---------------------------------------------------------------- encoder

struct EncodeSink {
    outputs: Mutex<Vec<Result<EncodedVideo, String>>>,
}

impl EncodeSink {
    fn new() -> Self {
        Self {
            outputs: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, result: Result<EncodedVideo, String>) {
        self.outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(result);
    }

    fn clear(&self) {
        self.outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn take(&self) -> Option<Result<EncodedVideo, String>> {
        self.outputs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
    }
}

/// SAFETY (of the callback): `refcon` is the `Box<EncodeSink>` the encoder
/// owns for the whole life of the session; the callback only pushes into its
/// mutex, so it is safe on whatever thread VideoToolbox calls it from.
unsafe extern "C-unwind" fn encode_output(
    refcon: *mut c_void,
    _source: *mut c_void,
    status: OSStatus,
    _info: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    if refcon.is_null() {
        return;
    }
    // SAFETY: see the function's safety note.
    let sink = unsafe { &*(refcon as *const EncodeSink) };
    if status != 0 {
        sink.push(Err(format!("VideoToolbox encode failed: status {status}")));
        return;
    }
    if sample.is_null() {
        // The encoder dropped this frame.
        return;
    }
    // SAFETY: a sample buffer handed to this callback for this call.
    let sample = unsafe { &*sample };
    sink.push(encoded_picture(sample));
}

pub struct VtEncoder {
    session: CFRetained<VTCompressionSession>,
    sink: Box<EncodeSink>,
    settings: EncoderSettings,
    prefer_nv12: bool,
    last_timestamp: u64,
    last_format: u32,
}

// SAFETY: the encoder is created on, and used only from, the one video
// thread that owns it. Its session callbacks touch only the sink's mutex.
unsafe impl Send for VtEncoder {}

impl VtEncoder {
    fn new(settings: EncoderSettings) -> Result<Self, VideoError> {
        let (width, height) = even_size(settings.width, settings.height);
        if width < 2 || height < 2 {
            return Err(VideoError::Codec(format!(
                "encoder needs a positive even size, got {}x{}",
                settings.width, settings.height
            )));
        }
        let sink = Box::new(EncodeSink::new());
        let refcon = sink.as_ref() as *const EncodeSink as *mut c_void;
        let mut session: *mut VTCompressionSession = ptr::null_mut();
        // SAFETY: every argument is optional or a valid output pointer; the
        // callback and its refcon outlive the session.
        let status = unsafe {
            VTCompressionSession::create(
                None,
                width as i32,
                height as i32,
                kCMVideoCodecType_H264,
                None,
                None,
                None,
                Some(encode_output),
                refcon,
                NonNull::from(&mut session),
            )
        };
        if status != 0 {
            return Err(VideoError::Codec(format!(
                "VideoToolbox could not create an encoder: status {status}"
            )));
        }
        let Some(session) = NonNull::new(session) else {
            return Err(VideoError::Codec(
                "VideoToolbox returned no encoder session".into(),
            ));
        };
        // SAFETY: a fresh +1 session returned by the call above.
        let session = unsafe { CFRetained::from_raw(session) };

        // SAFETY: framework property keys and a profile level.
        let (
            realtime,
            profile_key,
            profile_level,
            allow_reordering,
            max_interval,
            max_interval_duration,
            expected_rate,
        ) = unsafe {
            (
                kVTCompressionPropertyKey_RealTime,
                kVTCompressionPropertyKey_ProfileLevel,
                kVTProfileLevel_H264_Baseline_3_1,
                kVTCompressionPropertyKey_AllowFrameReordering,
                kVTCompressionPropertyKey_MaxKeyFrameInterval,
                kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration,
                kVTCompressionPropertyKey_ExpectedFrameRate,
            )
        };
        set_bool(&*session, realtime, true);
        let _ = set_property(&*session, profile_key, Some(profile_level));
        set_bool(&*session, allow_reordering, false);
        // Keyframes come on request; these are the safety net.
        set_number(&*session, max_interval, 3600);
        set_number(&*session, max_interval_duration, 240);
        set_number(&*session, expected_rate, i64::from(settings.fps.max(1)));
        set_bitrate(&*session, settings.bitrate_kbps)?;

        let encoder = Self {
            session,
            sink,
            settings: EncoderSettings {
                width,
                height,
                fps: settings.fps.max(1),
                bitrate_kbps: settings.bitrate_kbps.max(1),
            },
            prefer_nv12: false,
            last_timestamp: 0,
            last_format: kCVPixelFormatType_420YpCbCr8Planar,
        };
        Ok(encoder)
    }

    /// A buffer from the session's pool when its format fits, else one of
    /// ours in the preferred format.
    fn input_buffer(
        &mut self,
        frame: &I420Frame,
    ) -> Result<(CFRetained<CVPixelBuffer>, bool), VideoError> {
        let (width, height) = (frame.width as usize, frame.height as usize);
        // SAFETY: a live session.
        if let Some(pool) = unsafe { self.session.pixel_buffer_pool() } {
            let mut buffer: *mut CVPixelBuffer = ptr::null_mut();
            // SAFETY: a live pool and a valid output pointer.
            let status = unsafe {
                CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut buffer))
            };
            if status == kCVReturnSuccess
                && let Some(buffer) = NonNull::new(buffer)
            {
                // SAFETY: a fresh +1 pixel buffer from the pool.
                let buffer = unsafe { CFRetained::from_raw(buffer) };
                let format = CVPixelBufferGetPixelFormatType(&buffer);
                if input_format_supported(format) {
                    fill_pixel_buffer(&buffer, frame)?;
                    self.last_format = format;
                    return Ok((buffer, false));
                }
            }
        }
        let format = if self.prefer_nv12 {
            kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
        } else {
            kCVPixelFormatType_420YpCbCr8Planar
        };
        let attributes = iosurface_attributes();
        let mut buffer: *mut CVPixelBuffer = ptr::null_mut();
        // SAFETY: a valid output pointer and a live attribute dictionary.
        let status = unsafe {
            CVPixelBufferCreate(
                None,
                width,
                height,
                format,
                Some(as_cf_dictionary(&attributes)),
                NonNull::from(&mut buffer),
            )
        };
        if status != kCVReturnSuccess {
            return Err(VideoError::Codec(format!(
                "CVPixelBufferCreate failed: {status}"
            )));
        }
        let Some(buffer) = NonNull::new(buffer) else {
            return Err(VideoError::Codec("no pixel buffer returned".into()));
        };
        // SAFETY: a fresh +1 pixel buffer.
        let buffer = unsafe { CFRetained::from_raw(buffer) };
        fill_pixel_buffer(&buffer, frame)?;
        self.last_format = format;
        Ok((buffer, true))
    }

    /// The hardware-or-software answer of this session, when the system
    /// reports one.
    #[cfg(test)]
    fn using_hardware(&self) -> Option<bool> {
        let mut value: *const c_void = ptr::null();
        // SAFETY: a live session and a valid output pointer; the returned
        // Core Foundation value is released below.
        let status = unsafe {
            objc2_video_toolbox::VTSessionCopyProperty(
                self.session.as_session(),
                objc2_video_toolbox::kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder,
                None::<&objc2_core_foundation::CFAllocator>,
                &mut value as *mut *const c_void as *mut c_void,
            )
        };
        if status != 0 || value.is_null() {
            return None;
        }
        // SAFETY: the property is a CFBoolean the caller owns (+1).
        let number = unsafe { CFRetained::from_raw(NonNull::new(value as *mut CFBoolean)?) };
        Some(number.as_bool())
    }

    /// The CVPixelBuffer format of the last input buffer.
    #[cfg(test)]
    fn last_format(&self) -> u32 {
        self.last_format
    }
}

impl VideoEncoder for VtEncoder {
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        let (buffer, ours) = self.input_buffer(frame)?;
        self.sink.clear();
        let timestamp = timestamp_us.max(1);
        let timestamp = if timestamp <= self.last_timestamp {
            self.last_timestamp + 1
        } else {
            timestamp
        };
        self.last_timestamp = timestamp;
        let properties = keyframe.then(force_keyframe_properties);
        let mut info = VTEncodeInfoFlags(0);
        // SAFETY: a live session, pixel buffer and (optional) property
        // dictionary; the info flag output is valid.
        let status = unsafe {
            self.session.encode_frame(
                &buffer,
                CMTime::new(timestamp as i64, 1_000_000),
                CMTime::new(1, self.settings.fps.max(1) as i32),
                properties.as_deref().map(as_cf_dictionary),
                ptr::null_mut(),
                &mut info,
            )
        };
        if status != 0 {
            // The encoder refused the planar buffer: switch to NV12 once.
            if ours && !self.prefer_nv12 {
                self.prefer_nv12 = true;
                let (buffer, _) = self.input_buffer(frame)?;
                self.sink.clear();
                // SAFETY: as above.
                let status = unsafe {
                    self.session.encode_frame(
                        &buffer,
                        CMTime::new(timestamp as i64, 1_000_000),
                        CMTime::new(1, self.settings.fps.max(1) as i32),
                        properties.as_deref().map(as_cf_dictionary),
                        ptr::null_mut(),
                        &mut info,
                    )
                };
                if status != 0 {
                    return Err(VideoError::Codec(format!(
                        "VideoToolbox encode failed: status {status}"
                    )));
                }
            } else {
                return Err(VideoError::Codec(format!(
                    "VideoToolbox encode failed: status {status}"
                )));
            }
        }
        // SAFETY: a live session; a non-numeric time completes every frame.
        let status = unsafe { self.session.complete_frames(CMTime::new(0, 0)) };
        if status != 0 {
            return Err(VideoError::Codec(format!(
                "VideoToolbox complete failed: status {status}"
            )));
        }
        match self.sink.take() {
            Some(Ok(mut encoded)) => {
                encoded.timestamp_us = timestamp;
                Ok(Some(encoded))
            }
            Some(Err(message)) => Err(VideoError::Codec(message)),
            None => Ok(None),
        }
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        self.settings.bitrate_kbps = kbps.max(1);
        set_bitrate(&*self.session, self.settings.bitrate_kbps)
    }
}

impl Drop for VtEncoder {
    fn drop(&mut self) {
        // SAFETY: a live session; invalidating it ends any callback before
        // the sink is freed.
        unsafe { self.session.invalidate() };
    }
}

// ---------------------------------------------------------------- decoder

/// A decoded buffer on its way from the callback to the decoder.
struct PixelBuffer(CFRetained<CVPixelBuffer>);

// SAFETY: Core Foundation reference counts are atomic and the callback gives
// its buffer away.
unsafe impl Send for PixelBuffer {}

struct DecodeSink {
    frames: Mutex<Vec<Result<Option<PixelBuffer>, OSStatus>>>,
}

impl DecodeSink {
    fn new() -> Self {
        Self {
            frames: Mutex::new(Vec::new()),
        }
    }

    fn push(&self, result: Result<Option<PixelBuffer>, OSStatus>) {
        self.frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(result);
    }

    fn clear(&self) {
        self.frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn take(&self) -> Option<Result<Option<PixelBuffer>, OSStatus>> {
        self.frames
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
    }
}

/// SAFETY (of the callback): `refcon` is the `Box<DecodeSink>` the decoder
/// owns for the whole life of the session; the callback only pushes into its
/// mutex.
unsafe extern "C-unwind" fn decode_output(
    refcon: *mut c_void,
    _source: *mut c_void,
    status: OSStatus,
    _info: VTDecodeInfoFlags,
    image: *mut CVImageBuffer,
    _presentation: CMTime,
    _duration: CMTime,
) {
    if refcon.is_null() {
        return;
    }
    // SAFETY: see the function's safety note.
    let sink = unsafe { &*(refcon as *const DecodeSink) };
    if status != 0 {
        sink.push(Err(status));
        return;
    }
    if image.is_null() {
        sink.push(Ok(None));
        return;
    }
    // SAFETY: the decoded image is a pixel buffer, valid for this callback.
    // Retained, it outlives it: the decoder recycles it when the window is done.
    let image = unsafe { &*(image as *const CVImageBuffer as *const CVPixelBuffer) };
    sink.push(Ok(Some(PixelBuffer(image.retain()))));
}

/// The decoder's own failures: a VideoToolbox status, or a Rust-side problem.
enum DecodeFailure {
    Status(OSStatus),
    Message(String),
}

impl DecodeFailure {
    fn into_error(self) -> VideoError {
        match self {
            DecodeFailure::Status(status) => {
                VideoError::Codec(format!("VideoToolbox decode failed: status {status}"))
            }
            DecodeFailure::Message(message) => VideoError::Codec(message),
        }
    }
}

pub struct VtDecoder {
    session: Option<CFRetained<VTDecompressionSession>>,
    format: Option<CFRetained<CMFormatDescription>>,
    /// The parameter sets the current session was built with.
    parameter_sets: Option<(Vec<u8>, Vec<u8>)>,
    /// The latest SPS and PPS seen, each cached independently: a keyframe
    /// may carry only one of them.
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    sink: Box<DecodeSink>,
    surfaces: SurfacePool,
    /// Stands in for a system that has no buffers to give.
    #[cfg(test)]
    no_surfaces: bool,
}

// SAFETY: the decoder is created on, and used only from, the one video
// thread that owns it. Its session callbacks touch only the sink's mutex.
unsafe impl Send for VtDecoder {}

impl VtDecoder {
    fn new() -> Self {
        Self {
            session: None,
            format: None,
            parameter_sets: None,
            sps: None,
            pps: None,
            sink: Box::new(DecodeSink::new()),
            surfaces: SurfacePool::default(),
            #[cfg(test)]
            no_surfaces: false,
        }
    }

    fn sink_pointer(&self) -> *mut c_void {
        self.sink.as_ref() as *const DecodeSink as *mut c_void
    }

    fn rebuild(&mut self, sps: Vec<u8>, pps: Vec<u8>) -> Result<(), VideoError> {
        if let Some(session) = self.session.take() {
            // SAFETY: a live session; a rebuild replaces it.
            unsafe { session.invalidate() };
        }
        let sps_pointer: *mut u8 = sps.as_ptr().cast_mut();
        let pps_pointer: *mut u8 = pps.as_ptr().cast_mut();
        let mut pointers = [
            NonNull::new(sps_pointer).ok_or_else(|| VideoError::Codec("empty SPS".into()))?,
            NonNull::new(pps_pointer).ok_or_else(|| VideoError::Codec("empty PPS".into()))?,
        ];
        let mut sizes = [sps.len(), pps.len()];
        let mut format: *const CMFormatDescription = ptr::null();
        // SAFETY: two live parameter set buffers, their lengths, and a valid
        // output pointer; the description retains what it needs.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                None,
                2,
                NonNull::from(&mut pointers[0]),
                NonNull::from(&mut sizes[0]),
                4,
                NonNull::from(&mut format),
            )
        };
        if status != 0 {
            return Err(VideoError::Codec(format!(
                "H.264 parameter sets refused: status {status}"
            )));
        }
        let Some(format_pointer) = NonNull::new(format.cast_mut()) else {
            return Err(VideoError::Codec("no format description".into()));
        };
        // SAFETY: a fresh +1 format description.
        let format = unsafe { CFRetained::from_raw(format_pointer) };
        // SAFETY: a live format description.
        let dimensions = unsafe { CMVideoFormatDescriptionGetDimensions(&format) };
        if dimensions.width <= 0
            || dimensions.height <= 0
            || dimensions.width > 4096
            || dimensions.height > 2304
        {
            return Err(VideoError::Codec(format!(
                "coded size {}x{} is outside the supported range",
                dimensions.width, dimensions.height
            )));
        }
        let attributes = surface::attributes(stream_range(&format), None);
        let record = VTDecompressionOutputCallbackRecord {
            decompressionOutputCallback: Some(decode_output),
            decompressionOutputRefCon: self.sink_pointer(),
        };
        let mut session: *mut VTDecompressionSession = ptr::null_mut();
        // SAFETY: a live format description, a valid callback record whose
        // refcon outlives the session, and a valid output pointer.
        let status = unsafe {
            VTDecompressionSession::create(
                None,
                &format,
                None,
                Some(as_cf_dictionary(&attributes)),
                &record,
                NonNull::from(&mut session),
            )
        };
        if status != 0 {
            return Err(VideoError::Codec(format!(
                "VideoToolbox could not create a decoder: status {status}"
            )));
        }
        let Some(session) = NonNull::new(session) else {
            return Err(VideoError::Codec(
                "VideoToolbox returned no decoder session".into(),
            ));
        };
        // SAFETY: a fresh +1 session returned by the call above.
        let session = unsafe { CFRetained::from_raw(session) };
        self.session = Some(session);
        self.format = Some(format);
        self.parameter_sets = Some((sps, pps));
        Ok(())
    }

    fn decode_avcc(&mut self, avcc: &[u8]) -> Result<Option<PixelBuffer>, DecodeFailure> {
        let Some(session) = self.session.as_ref() else {
            return Ok(None);
        };
        let mut block: *mut CMBlockBuffer = ptr::null_mut();
        // SAFETY: the block borrows `avcc`, which outlives it here, and the
        // output pointer is valid. The block does not own the memory.
        let status = unsafe {
            CMBlockBuffer::create_with_memory_block(
                None,
                avcc.as_ptr() as *mut c_void,
                avcc.len(),
                // The bytes belong to `avcc`, not to Core Foundation.
                kCFAllocatorNull,
                ptr::null(),
                0,
                avcc.len(),
                0,
                NonNull::from(&mut block),
            )
        };
        if status != 0 {
            return Err(DecodeFailure::Status(status));
        }
        let Some(block) = NonNull::new(block) else {
            return Err(DecodeFailure::Message("no block buffer".into()));
        };
        // SAFETY: a fresh +1 block buffer.
        let block = unsafe { CFRetained::from_raw(block) };
        let mut sample: *mut CMSampleBuffer = ptr::null_mut();
        // SAFETY: Core Media's invalid time and a pure time constructor.
        let (invalid, start) = unsafe { (kCMTimeInvalid, CMTime::new(0, 1)) };
        let timing = CMSampleTimingInfo {
            duration: invalid,
            presentationTimeStamp: start,
            decodeTimeStamp: invalid,
        };
        let sizes = [avcc.len()];
        // SAFETY: a live block buffer and format description, one sample's
        // timing and size, and a valid output pointer.
        let status = unsafe {
            CMSampleBuffer::create(
                None,
                Some(&block),
                true,
                None,
                ptr::null_mut(),
                self.format.as_deref(),
                1,
                1,
                &timing,
                1,
                sizes.as_ptr(),
                NonNull::from(&mut sample),
            )
        };
        if status != 0 {
            return Err(DecodeFailure::Status(status));
        }
        let Some(sample) = NonNull::new(sample) else {
            return Err(DecodeFailure::Message("no sample buffer".into()));
        };
        // SAFETY: a fresh +1 sample buffer.
        let sample = unsafe { CFRetained::from_raw(sample) };
        self.sink.clear();
        // SAFETY: a live session and sample buffer; flags 0 decodes
        // synchronously.
        let status = unsafe {
            session.decode_frame(
                &sample,
                VTDecodeFrameFlags(0),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if status != 0 {
            return Err(DecodeFailure::Status(status));
        }
        // SAFETY: a live session; all callbacks are done when this returns.
        unsafe { session.wait_for_asynchronous_frames() };
        match self.sink.take() {
            Some(Ok(frame)) => Ok(frame),
            Some(Err(status)) => Err(DecodeFailure::Status(status)),
            None => Ok(None),
        }
    }
}

impl VideoDecoder for VtDecoder {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        self.decode_buffer(annexb)?
            .map(|buffer| pixel_buffer_to_i420(&buffer.0))
            .transpose()
    }

    fn decode_picture(&mut self, annexb: &[u8]) -> Result<Option<VideoFrame>, VideoError> {
        let Some(buffer) = self.decode_buffer(annexb)? else {
            return Ok(None);
        };
        let matrix = matrix(&buffer.0);
        #[cfg(test)]
        let refused = self.no_surfaces;
        #[cfg(not(test))]
        let refused = false;
        if !refused && let Ok(picture) = self.surfaces.decoded(&buffer.0, matrix) {
            return Ok(Some(picture));
        }
        let frame = pixel_buffer_to_i420(&buffer.0)?;
        let bgra = match matrix {
            Matrix::Bt601 => frame.to_bgra(),
            Matrix::Bt709 => frame.bt709_to_bgra(),
        };
        Ok(Some(bgra.into()))
    }
}

impl VtDecoder {
    fn decode_buffer(&mut self, annexb: &[u8]) -> Result<Option<PixelBuffer>, VideoError> {
        // Cache each parameter set independently: an in-band keyframe may
        // carry a new SPS without a PPS, or the other way round.
        let (sps, pps) = h264::parameter_sets_each(annexb);
        if let Some(sps) = sps {
            self.sps = Some(sps);
        }
        if let Some(pps) = pps {
            self.pps = Some(pps);
        }
        let (Some(sps), Some(pps)) = (self.sps.clone(), self.pps.clone()) else {
            return Ok(None);
        };
        if self.session.is_none()
            || self.parameter_sets.as_ref() != Some(&(sps.clone(), pps.clone()))
        {
            self.rebuild(sps, pps)?;
        }
        let avcc = h264::to_avcc(annexb, true);
        if avcc.is_empty() {
            return Ok(None);
        }
        match self.decode_avcc(&avcc) {
            Err(DecodeFailure::Status(status)) if status == kVTInvalidSessionErr => {
                let Some((sps, pps)) = self.parameter_sets.clone() else {
                    return Ok(None);
                };
                self.rebuild(sps, pps)?;
                self.decode_avcc(&avcc).map_err(DecodeFailure::into_error)
            }
            result => result.map_err(DecodeFailure::into_error),
        }
    }
}

impl Drop for VtDecoder {
    fn drop(&mut self) {
        if let Some(session) = self.session.as_ref() {
            // SAFETY: a live session; invalidating it ends any callback
            // before the sink is freed.
            unsafe { session.invalidate() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::test_pattern;

    const W: u32 = 640;
    const H: u32 = 360;

    #[test]
    fn range_tables_map_the_nominal_ends_and_undo_each_other() {
        let (ey, ec) = expand_range_tables();
        let (fy, fc) = full_range_tables();
        // Video black, white and neutral chroma become full range ones.
        assert_eq!((ey[16], ey[235], ec[128]), (0, 255, 128));
        assert!(ec[16] <= 1 && ec[240] == 255);
        // And back.
        assert_eq!((fy[0], fy[255], fc[128]), (16, 235, 128));
        assert_eq!((fc[0], fc[255]), (16, 240));
        for v in 16..=235usize {
            let back = fy[usize::from(ey[v])];
            assert!(
                (i32::from(back) - v as i32).abs() <= 1,
                "luma {v} -> {back}"
            );
        }
    }

    /// One flat colour as an H.264 keyframe, tagged with `matrix` when given.
    fn keyframe(yuv: [u8; 3], matrix: Option<&CFString>) -> Vec<u8> {
        let mut encoder = VtEncoder::new(settings(W, H, 15)).expect("encoder");
        if let Some(matrix) = matrix {
            // SAFETY: a framework constant.
            let key = unsafe { objc2_video_toolbox::kVTCompressionPropertyKey_YCbCrMatrix };
            let status = set_property(&*encoder.session, key, Some(matrix));
            assert_eq!(status, 0, "tag the stream");
        }
        let encoded = encoder.encode(&flat(yuv), 1, true).unwrap();
        encoded.expect("a picture").data
    }

    /// The middle of the surface `annexb` is painted from, as video-range
    /// Y, U, V.
    fn painted_surface(annexb: &[u8]) -> [i32; 3] {
        let (w, h) = (W as usize, H as usize);
        let picture = VtDecoder::new()
            .decode_picture(annexb)
            .unwrap()
            .expect("a frame");
        assert_eq!((picture.width, picture.height), (W, H));
        let crate::frames::FramePixels::Surface(surface) = picture.pixels else {
            panic!("VideoToolbox decodes to a surface");
        };
        let out = surface.to_i420().unwrap();
        let c = w / 2 * (h / 4) + w / 4;
        [out.y()[w * h / 2 + w / 2], out.u()[c], out.v()[c]].map(i32::from)
    }

    fn assert_close(got: [i32; 3], want: [i32; 3], what: &str) {
        let off = got.iter().zip(want).map(|(g, w)| (g - w).abs()).max();
        assert!(off <= Some(3), "{what}: got {got:?}, want {want:?}");
    }

    #[test]
    fn an_untagged_stream_keeps_its_bt601_samples() {
        for yuv in [
            [81, 90, 240],
            [145, 54, 34],
            [41, 240, 110],
            [235, 128, 128],
            [16, 128, 128],
        ] {
            assert_close(
                painted_surface(&keyframe(yuv, None)),
                yuv.map(i32::from),
                "untagged",
            );
        }
    }

    fn flat(yuv: [u8; 3]) -> I420Frame {
        let (w, h) = (W as usize, H as usize);
        let mut data = vec![yuv[0]; w * h];
        data.extend(vec![yuv[1]; w * h / 4]);
        data.extend(vec![yuv[2]; w * h / 4]);
        I420Frame::new(W, H, 0, data).unwrap()
    }

    /// One flat colour as a keyframe of a stream flagged full range.
    fn full_range_keyframe(yuv: [u8; 3]) -> Vec<u8> {
        let encoder = VtEncoder::new(settings(W, H, 15)).expect("encoder");
        // The pool's buffers are full range, and so is the stream then.
        let picture = SurfacePool::default().picture(&flat(yuv)).unwrap();
        let crate::frames::FramePixels::Surface(input) = picture.pixels else {
            panic!("the pool makes surfaces");
        };
        let mut info = VTEncodeInfoFlags(0);
        // SAFETY: a live session and pixel buffer, valid times and flags.
        let status = unsafe {
            encoder.session.encode_frame(
                &input.into_buffer(),
                CMTime::new(1, 15),
                CMTime::new(1, 15),
                None,
                ptr::null_mut(),
                &mut info,
            )
        };
        assert_eq!(status, 0);
        // SAFETY: a live session; a non-numeric time completes every frame.
        let status = unsafe { encoder.session.complete_frames(CMTime::new(0, 0)) };
        assert_eq!(status, 0);
        encoder.sink.take().expect("a picture").unwrap().data
    }

    #[test]
    fn a_stream_flagged_full_range_is_painted_in_its_own_colours() {
        for yuv in [
            [81, 90, 240],
            [145, 54, 34],
            [41, 240, 110],
            [235, 128, 128],
            [16, 128, 128],
        ] {
            let data = full_range_keyframe(yuv);
            assert_close(painted_surface(&data), yuv.map(i32::from), "full range");
        }
    }

    #[test]
    fn without_a_surface_the_cpu_paints_a_stream_in_its_own_matrix() {
        // SAFETY: a framework constant.
        let bt709 = Some(unsafe { kCVImageBufferYCbCrMatrix_ITU_R_709_2 });
        for (matrix, yuv, rgb) in [
            (None, [81, 90, 240], [255, 0, 0]),
            (bt709, [63, 102, 240], [255, 0, 0]),
            (bt709, [173, 42, 26], [0, 255, 0]),
            (bt709, [32, 240, 118], [0, 0, 255]),
        ] {
            let mut decoder = VtDecoder::new();
            decoder.no_surfaces = true;
            let picture = decoder.decode_picture(&keyframe(yuv, matrix)).unwrap();
            let crate::frames::FramePixels::Bgra(bgra) = picture.expect("a frame").pixels else {
                panic!("there are no surfaces");
            };
            let middle = ((H / 2 * W + W / 2) * 4) as usize;
            let [b, g, r] = [0, 1, 2].map(|i| i32::from(bgra[middle + i]));
            let got = [r, g, b];
            let off = got.iter().zip(rgb).map(|(a, b)| (a - b).abs()).max();
            assert!(off <= Some(6), "got {got:?}, want {rgb:?}");
        }
    }

    /// A conversion inside VideoToolbox makes single decodes very slow on a
    /// busy Mac, and the receive queue then loses frames.
    #[test]
    fn the_decoder_is_asked_for_the_range_the_stream_has() {
        // SAFETY: a framework constant.
        let bt709 = Some(unsafe { kCVImageBufferYCbCrMatrix_ITU_R_709_2 });
        for (stream, want) in [
            (keyframe([81, 90, 240], None), Range::Video),
            (keyframe([81, 90, 240], bt709), Range::Video),
            (full_range_keyframe([81, 90, 240]), Range::Full),
        ] {
            let decoded = VtDecoder::new().decode_buffer(&stream).unwrap();
            assert_eq!(nv12_range(&decoded.expect("a frame").0), Some(want));
        }
    }

    #[test]
    fn a_bt709_stream_is_painted_in_the_colours_it_was_made_in() {
        // Pure red, green and blue in BT.709, and the same in BT.601, which is
        // what the window converts from.
        // SAFETY: a framework constant.
        let bt709 = unsafe { kCVImageBufferYCbCrMatrix_ITU_R_709_2 };
        for (hd, sd) in [
            ([63, 102, 240], [81, 90, 240]),
            ([173, 42, 26], [145, 54, 34]),
            ([32, 240, 118], [41, 240, 110]),
        ] {
            assert_close(painted_surface(&keyframe(hd, Some(bt709))), sd, "BT.709");
        }
    }

    fn settings(width: u32, height: u32, fps: u32) -> EncoderSettings {
        EncoderSettings {
            width,
            height,
            fps,
            bitrate_kbps: 600,
        }
    }

    fn encode_frames(
        settings: EncoderSettings,
        count: u64,
        force_keyframe_at: Option<u64>,
    ) -> Vec<EncodedVideo> {
        let mut encoder = VtCodecs.encoder(settings).expect("encoder");
        (0..count)
            .map(|index| {
                let frame = test_pattern(settings.width, settings.height, index);
                let keyframe = index == 0 || Some(index) == force_keyframe_at;
                encoder
                    .encode(&frame, frame.timestamp_us, keyframe)
                    .unwrap_or_else(|e| panic!("encode frame {index}: {e}"))
                    .unwrap_or_else(|| panic!("frame {index} was dropped"))
            })
            .collect()
    }

    #[test]
    fn a_small_frame_encodes() {
        let frames = encode_frames(settings(320, 180, 15), 3, None);
        assert!(frames[0].keyframe);
    }

    #[test]
    fn thirty_frames_encode_and_decode_with_good_quality() {
        let frames = encode_frames(settings(W, H, 15), 30, None);
        assert!(frames[0].keyframe);
        assert!(h264::parameter_sets(&frames[0].data).is_some());
        let mut decoder = VtCodecs.decoder().expect("decoder");
        let mut last = None;
        for (index, frame) in frames.iter().enumerate() {
            let decoded = decoder
                .decode(&frame.data)
                .unwrap_or_else(|e| panic!("decode frame {index}: {e}"))
                .unwrap_or_else(|| panic!("frame {index} produced no picture"));
            assert_eq!((decoded.width, decoded.height), (W, H));
            last = Some(decoded);
        }
        let source = test_pattern(W, H, 29);
        let psnr = last.unwrap().psnr(&source).expect("same size");
        eprintln!("VideoToolbox last-frame PSNR: {psnr:.2} dB");
        assert!(psnr > 25.0, "PSNR {psnr:.2} dB");
    }

    #[test]
    fn forcing_a_keyframe_at_frame_twenty_marks_that_frame() {
        let frames = encode_frames(settings(320, 180, 15), 30, Some(20));
        assert!(!frames[19].keyframe);
        assert!(frames[20].keyframe);
        assert!(h264::parameter_sets(&frames[20].data).is_some());
    }

    #[test]
    fn a_decoder_fed_deltas_first_waits_for_a_keyframe() {
        let frames = encode_frames(settings(320, 180, 15), 25, Some(12));
        let mut decoder = VtCodecs.decoder().expect("decoder");
        for frame in &frames[3..9] {
            // Deltas without parameter sets: nothing to show, no crash.
            match decoder.decode(&frame.data) {
                Ok(None) | Err(_) => {}
                Ok(Some(_)) => panic!("a delta before the first keyframe decoded"),
            }
        }
        let decoded = decoder
            .decode(&frames[0].data)
            .expect("keyframe decodes")
            .expect("a picture");
        assert_eq!((decoded.width, decoded.height), (320, 180));
        for (index, delta) in frames.iter().enumerate().take(21).skip(1) {
            assert!(!delta.keyframe || index == 12);
            assert!(
                decoder
                    .decode(&delta.data)
                    .unwrap_or_else(|e| panic!("delta {index}: {e}"))
                    .is_some()
            );
        }
    }

    #[test]
    fn seven_twenty_p_at_five_fps_works() {
        let frames = encode_frames(settings(1280, 720, 5), 6, None);
        let mut decoder = VtCodecs.decoder().expect("decoder");
        for frame in &frames {
            let decoded = decoder
                .decode(&frame.data)
                .expect("decodes")
                .expect("a picture");
            assert_eq!((decoded.width, decoded.height), (1280, 720));
        }
    }

    /// Keeps only the NAL units of the given types, as Annex B.
    fn filter_nals(frame: &[u8], keep: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for nal in h264::nal_units(frame) {
            if keep.contains(&h264::nal_type(nal)) {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(nal);
            }
        }
        out
    }

    #[test]
    fn a_parameter_set_that_arrives_alone_updates_the_decoder() {
        let small = encode_frames(settings(320, 180, 15), 2, None);
        let large = encode_frames(settings(640, 360, 15), 2, None);
        let mut decoder = VtCodecs.decoder().expect("decoder");
        let first = decoder
            .decode(&small[0].data)
            .expect("the small keyframe decodes")
            .expect("a picture");
        assert_eq!((first.width, first.height), (320, 180));

        // The new stream's SPS alone, without its PPS or a picture.
        let sps_only = filter_nals(&large[0].data, &[h264::NAL_SPS]);
        assert!(
            decoder
                .decode(&sps_only)
                .expect("an SPS alone is not an error")
                .is_none()
        );
        // Its PPS arrives with the picture and without the SPS: both are
        // known, so the format description is rebuilt for the new size.
        let pps_and_picture = filter_nals(&large[0].data, &[h264::NAL_PPS, h264::NAL_IDR]);
        let decoded = decoder
            .decode(&pps_and_picture)
            .expect("the new parameter sets rebuild the decoder")
            .expect("a picture");
        assert_eq!((decoded.width, decoded.height), (640, 360));
    }

    #[test]
    fn the_screen_profile_encodes_within_h264_level_three_one() {
        use crate::video::{SCREEN_FPS, SCREEN_HEIGHT, SCREEN_KBPS, SCREEN_WIDTH};
        // Level 3.1 admits at most 921,600 luma samples per frame.
        assert!(u64::from(SCREEN_WIDTH) * u64::from(SCREEN_HEIGHT) <= 921_600);
        let frames = encode_frames(
            EncoderSettings {
                width: SCREEN_WIDTH,
                height: SCREEN_HEIGHT,
                fps: SCREEN_FPS,
                bitrate_kbps: SCREEN_KBPS,
            },
            2,
            None,
        );
        let sps = h264::nal_units(&frames[0].data)
            .find(|nal| h264::nal_type(nal) == h264::NAL_SPS)
            .expect("the encoder writes an SPS");
        // NAL header, profile_idc, constraint flags, level_idc.
        assert_eq!(sps[3], 0x1f, "the stream declares level 3.1");
        let mut decoder = VtCodecs.decoder().expect("decoder");
        let decoded = decoder
            .decode(&frames[0].data)
            .expect("decodes")
            .expect("a picture");
        assert_eq!(
            (decoded.width, decoded.height),
            (SCREEN_WIDTH, SCREEN_HEIGHT)
        );
    }

    #[test]
    fn changing_the_bitrate_mid_stream_works() {
        let mut encoder = VtCodecs.encoder(settings(320, 180, 15)).expect("encoder");
        let mut decoder = VtCodecs.decoder().expect("decoder");
        for index in 0..5u64 {
            let frame = test_pattern(320, 180, index);
            let encoded = encoder
                .encode(&frame, frame.timestamp_us, index == 0)
                .expect("encode")
                .expect("a picture");
            decoder.decode(&encoded.data).expect("decode");
        }
        encoder.set_bitrate_kbps(150).expect("bitrate change");
        for index in 5..10u64 {
            let frame = test_pattern(320, 180, index);
            let encoded = encoder
                .encode(&frame, frame.timestamp_us, false)
                .expect("encode")
                .expect("a picture");
            decoder.decode(&encoded.data).expect("decode");
        }
    }

    #[test]
    fn the_decoder_rebuilds_when_the_resolution_changes() {
        let small = encode_frames(settings(320, 180, 15), 2, None);
        let large = encode_frames(settings(640, 360, 15), 2, None);
        let mut decoder = VtCodecs.decoder().expect("decoder");
        let first = decoder
            .decode(&small[0].data)
            .expect("decodes")
            .expect("a picture");
        assert_eq!((first.width, first.height), (320, 180));
        let second = decoder
            .decode(&large[0].data)
            .expect("rebuild and decode")
            .expect("a picture");
        assert_eq!((second.width, second.height), (640, 360));
        let delta = decoder
            .decode(&large[1].data)
            .expect("delta decodes")
            .expect("a picture");
        assert_eq!((delta.width, delta.height), (640, 360));
    }

    #[test]
    fn garbage_and_truncated_frames_never_crash_or_hang() {
        let frames = encode_frames(settings(320, 180, 15), 3, None);
        let mut decoder = VtCodecs.decoder().expect("decoder");
        decoder.decode(&frames[0].data).expect("keyframe decodes");
        for garbage in [
            vec![0u8; 64],
            vec![0xff; 512],
            vec![0, 0, 0, 1, 0x65, 0x80, 0x80],
            vec![0, 0, 1, 0x06, 1, 2, 3],
        ] {
            match decoder.decode(&garbage) {
                Ok(None) | Err(_) => {}
                Ok(Some(_)) => panic!("garbage produced a picture"),
            }
        }
        for cut in [1, 2, 5, frames[0].data.len() / 2] {
            let truncated = &frames[0].data[..cut];
            match decoder.decode(truncated) {
                Ok(None) | Err(_) => {}
                Ok(Some(_)) => panic!("a truncated keyframe produced a picture"),
            }
        }
        // A fresh decoder still recovers from a full keyframe.
        let mut decoder = VtCodecs.decoder().expect("decoder");
        assert!(decoder.decode(&frames[0].data).expect("decodes").is_some());
    }

    #[test]
    fn the_encoder_reports_its_pixel_format_and_acceleration() {
        let mut encoder = VtEncoder::new(settings(320, 180, 15)).expect("encoder");
        let frame = test_pattern(320, 180, 0);
        encoder
            .encode(&frame, frame.timestamp_us, true)
            .expect("encode");
        let format = encoder.last_format();
        let (name, planar) = if format == kCVPixelFormatType_420YpCbCr8Planar {
            ("planar I420", true)
        } else if format == kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange {
            ("NV12 video range", false)
        } else if format == kCVPixelFormatType_420YpCbCr8BiPlanarFullRange {
            ("NV12 full range", false)
        } else {
            ("other", false)
        };
        eprintln!("VideoToolbox encoder input: {name} ({format:#010x})");
        eprintln!(
            "VideoToolbox hardware encode: {:?}",
            encoder.using_hardware()
        );
        assert!(input_format_supported(format));
        assert!(name == "planar I420" || !planar);
    }
}

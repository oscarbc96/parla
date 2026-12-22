//! Media Foundation H.264 encode and decode (Windows).
//!
//! Both sides are the synchronous Microsoft software transforms
//! (`CLSID_MSH264EncoderMFT` and `CLSID_MSH264DecoderMFT`): one input sample
//! in, the output drained right away, no events and no worker threads. The
//! encoder is constrained-baseline-shaped (no B-frames, CBR, low latency) and
//! emits Annex B with the SPS and PPS in-band before every keyframe. The
//! decoder keeps the last SPS and PPS, shows nothing until a keyframe with
//! parameter sets, follows resolution changes (`MF_E_TRANSFORM_STREAM_CHANGE`)
//! and turns the NV12 output into packed I420.
//!
//! Both are used on a single video thread, which is why they are `Send` but
//! never shared. Each initialises COM (MTA) for that thread and holds the
//! guard for its lifetime; Media Foundation itself starts once per process.

use std::mem::ManuallyDrop;
use std::sync::OnceLock;

use windows::Win32::Foundation::{E_INVALIDARG, VARIANT_BOOL};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Variant::{
    VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_BOOL, VT_I4, VT_UI4,
};
use windows::core::{GUID, Interface};

use super::VideoError;
use super::capture::convert::{Range, even_size, i420_len, nv12_to_i420};
use super::codec::{EncodedVideo, EncoderSettings, VideoCodecs, VideoDecoder, VideoEncoder};
use super::frame::I420Frame;
use super::h264;

/// The system's H.264 codecs, Media Foundation.
pub struct MfCodecs;

impl VideoCodecs for MfCodecs {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        Ok(Box::new(MfEncoder::new(settings)?))
    }

    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
        Ok(Box::new(MfDecoder::new()?))
    }
}

/// Whether Media Foundation starts and both H.264 transforms can be created
/// (a Windows N edition without the Media Feature Pack cannot). Probed once.
pub(super) fn available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        let _com = ComGuard::new();
        startup()
            && create_transform(&CLSID_MSH264EncoderMFT).is_ok()
            && create_transform(&CLSID_MSH264DecoderMFT).is_ok()
    })
}

// ---------------------------------------------------------------- helpers

/// `MFStartup`, once per process (it is never shut down).
fn startup() -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    // SAFETY: plain FFI call with the version and flags the API documents.
    *STARTED.get_or_init(|| unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }.is_ok())
}

/// COM initialised for the thread that holds it (MTA). When the thread was
/// already initialised in another mode nothing is undone.
struct ComGuard(bool);

impl ComGuard {
    fn new() -> Self {
        // SAFETY: plain FFI call; balanced by `CoUninitialize` in `Drop`
        // when it succeeded (S_OK and S_FALSE both count).
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful `CoInitializeEx` in `new`.
            unsafe { CoUninitialize() };
        }
    }
}

fn codec_error(what: &str, error: windows::core::Error) -> VideoError {
    VideoError::Codec(format!("{what}: {error}"))
}

/// Runs an optional setting; a transform that refuses it still encodes, so a
/// failure is only noted.
fn best_effort(what: &str, result: windows::core::Result<()>) {
    if let Err(error) = result {
        tracing::warn!("Media Foundation {what} failed: {error}");
        #[cfg(test)]
        eprintln!("Media Foundation {what} failed: {error}");
    }
}

fn create_transform(clsid: &GUID) -> Result<IMFTransform, VideoError> {
    // SAFETY: COM is initialised by the caller; the CLSID names an in-process
    // Media Foundation transform.
    unsafe {
        CoCreateInstance(
            clsid,
            None::<&windows::core::IUnknown>,
            CLSCTX_INPROC_SERVER,
        )
    }
    .map_err(|e| VideoError::Unsupported(format!("Media Foundation H.264 transform: {e}")))
}

/// Two 32-bit halves in one attribute value (frame size, frame rate, ratio).
fn pack(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

/// A progressive video type of `subtype`; the size is left out when zero.
fn video_type(subtype: &GUID, width: u32, height: u32) -> windows::core::Result<IMFMediaType> {
    // SAFETY: a fresh media type and framework attribute keys.
    unsafe {
        let media_type = MFCreateMediaType()?;
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        if width > 0 && height > 0 {
            media_type.SetUINT64(&MF_MT_FRAME_SIZE, pack(width, height))?;
        }
        media_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(media_type)
    }
}

/// A plain value the codec properties take. None owns memory, so the VARIANT
/// built from it needs no `VariantClear`.
trait CodecValue {
    fn variant(self) -> VARIANT;
}

impl CodecValue for bool {
    fn variant(self) -> VARIANT {
        let value = VARIANT_BOOL(if self { -1 } else { 0 });
        variant(VT_BOOL, VARIANT_0_0_0 { boolVal: value })
    }
}

impl CodecValue for u32 {
    fn variant(self) -> VARIANT {
        variant(VT_UI4, VARIANT_0_0_0 { ulVal: self })
    }
}

impl CodecValue for i32 {
    fn variant(self) -> VARIANT {
        variant(VT_I4, VARIANT_0_0_0 { lVal: self })
    }
}

/// A VARIANT of type `vt` holding `value`, which must be that type's field.
fn variant(vt: VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt,
                Anonymous: value,
                ..Default::default()
            }),
        },
    }
}

fn set_codec_value(
    api: &ICodecAPI,
    key: &GUID,
    value: impl CodecValue,
) -> windows::core::Result<()> {
    let value = value.variant();
    // SAFETY: a live interface, a framework property key and a live VARIANT.
    unsafe { api.SetValue(key, &value) }
}

/// A sample holding a copy of `data`, timed in 100 ns units.
fn make_sample(
    data: &[u8],
    timestamp_us: u64,
    duration_us: u64,
) -> windows::core::Result<IMFSample> {
    let length = u32::try_from(data.len()).map_err(|_| windows::core::Error::from(E_INVALIDARG))?;
    // SAFETY: the buffer is locked for the copy and unlocked right after; the
    // copy stays within the `length` bytes the buffer was created with.
    unsafe {
        let buffer = MFCreateMemoryBuffer(length.max(1))?;
        let mut target: *mut u8 = std::ptr::null_mut();
        buffer.Lock(&mut target, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
        buffer.Unlock()?;
        buffer.SetCurrentLength(length)?;
        let sample = MFCreateSample()?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(i64::try_from(timestamp_us.saturating_mul(10)).unwrap_or(i64::MAX))?;
        sample.SetSampleDuration(i64::try_from(duration_us.saturating_mul(10)).unwrap_or(0))?;
        Ok(sample)
    }
}

/// The bytes of a sample, copied out of its (made contiguous) buffer.
fn read_sample(sample: &IMFSample) -> windows::core::Result<Vec<u8>> {
    // SAFETY: the buffer is locked while its `length` bytes are copied.
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut source: *mut u8 = std::ptr::null_mut();
        let mut length = 0u32;
        buffer.Lock(&mut source, None, Some(&mut length))?;
        let bytes = std::slice::from_raw_parts(source, length as usize).to_vec();
        buffer.Unlock()?;
        Ok(bytes)
    }
}

/// What one `ProcessOutput` produced.
enum Pulled {
    Sample(IMFSample),
    NeedMoreInput,
    StreamChange,
}

/// The output sample a transform fills, kept between calls and replaced only
/// when the transform asks for a bigger buffer.
#[derive(Default)]
struct OutputPool {
    /// What each call did, kept only in tests so a failure names its path.
    trace: Vec<String>,
    /// The traces of the calls before the current one (tests only).
    history: Vec<String>,
    sample: Option<IMFSample>,
    capacity: u32,
}

impl OutputPool {
    /// A sample with room for `need` bytes, reused when it is big enough.
    fn sample(&mut self, need: u32) -> windows::core::Result<IMFSample> {
        match &self.sample {
            Some(sample) if self.capacity >= need => return Ok(sample.clone()),
            _ => {}
        }
        // SAFETY: plain allocations; the buffer is owned by the sample.
        let sample = unsafe {
            let buffer = MFCreateMemoryBuffer(need)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample
        };
        self.capacity = need;
        self.sample = Some(sample.clone());
        Ok(sample)
    }
}

/// Pulls one output. The returned sample can be the pool's own: read it before
/// the next call.
fn process_output(
    transform: &IMFTransform,
    pool: &mut OutputPool,
) -> windows::core::Result<Pulled> {
    // SAFETY: the output buffer array lives across the call; the sample the
    // transform leaves in it is taken back out so it is released exactly once.
    unsafe {
        let info = transform.GetOutputStreamInfo(0)?;
        let provides = info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 != 0;
        let own = if provides {
            None
        } else {
            Some(pool.sample(info.cbSize.max(1))?)
        };
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(own),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0u32;
        let result = transform.ProcessOutput(0, &mut buffers, &mut status);
        let sample = ManuallyDrop::take(&mut buffers[0].pSample);
        let _events = ManuallyDrop::take(&mut buffers[0].pEvents);
        if cfg!(test) {
            pool.trace.push(format!(
                "out hr={:?} status={:#x} flags={:#x} sample={}",
                result.as_ref().map_err(|e| e.code()),
                status,
                buffers[0].dwStatus,
                sample.is_some()
            ));
        }
        // 0x100: the output type changed (the transform may say so in the
        // buffer status instead of the result code).
        let format_change = buffers[0].dwStatus & 0x100 != 0;
        match result {
            Ok(()) => Ok(match sample {
                Some(sample) => Pulled::Sample(sample),
                None if format_change => Pulled::StreamChange,
                None => Pulled::NeedMoreInput,
            }),
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(Pulled::NeedMoreInput),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => Ok(Pulled::StreamChange),
            Err(e) => Err(e),
        }
    }
}

/// Feeds one sample. When the transform is full it holds output it will not
/// release until read: that output is returned (oldest first, as raw sample
/// bytes) so the caller keeps it, then the input is retried.
fn process_input(
    transform: &IMFTransform,
    pool: &mut OutputPool,
    sample: &IMFSample,
) -> windows::core::Result<Vec<Vec<u8>>> {
    let mut held = Vec::new();
    // SAFETY: a live transform and sample.
    match unsafe { transform.ProcessInput(0, sample, 0) } {
        Err(e) if e.code() == MF_E_NOTACCEPTING => {
            for _ in 0..8 {
                match process_output(transform, pool)? {
                    Pulled::Sample(out) => held.push(read_sample(&out)?),
                    Pulled::NeedMoreInput | Pulled::StreamChange => break,
                }
            }
            // SAFETY: as above.
            unsafe { transform.ProcessInput(0, sample, 0) }?;
            Ok(held)
        }
        result => result.map(|()| held),
    }
}

fn start_streaming(transform: &IMFTransform) -> Result<(), VideoError> {
    // SAFETY: framework messages to a live transform.
    unsafe {
        transform
            .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
            .map_err(|e| codec_error("begin streaming", e))?;
        transform
            .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
            .map_err(|e| codec_error("start of stream", e))
    }
}

// ---------------------------------------------------------------- encoder

/// A Media Foundation H.264 encoder.
pub struct MfEncoder {
    transform: IMFTransform,
    codec_api: ICodecAPI,
    width: u32,
    height: u32,
    fps: u32,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    out: OutputPool,
    /// How often the fallback drain was needed (low latency should make it 0).
    drains: u32,
    // Last: COM is released after the transform.
    _com: ComGuard,
}

// SAFETY: the encoder is created and used on one video thread and never
// shared; its COM objects live in the MTA.
unsafe impl Send for MfEncoder {}

impl MfEncoder {
    fn new(settings: EncoderSettings) -> Result<Self, VideoError> {
        let com = ComGuard::new();
        if !startup() {
            return Err(VideoError::Unsupported("Media Foundation".into()));
        }
        let (width, height) = even_size(settings.width, settings.height);
        if width < 2 || height < 2 {
            return Err(VideoError::Codec(format!(
                "H.264 needs at least 2x2, got {}x{}",
                settings.width, settings.height
            )));
        }
        let fps = settings.fps.max(1);
        let kbps = settings.bitrate_kbps.max(1);
        let transform = create_transform(&CLSID_MSH264EncoderMFT)?;
        let codec_api: ICodecAPI = transform
            .cast()
            .map_err(|e| codec_error("encoder codec API", e))?;

        // Low latency, no B-frames, CBR, and a keyframe only when asked. Set
        // before the media types (the transform honours some only then). Best
        // effort: a transform that lacks one still
        // encodes correctly, only less tightly.
        best_effort(
            "low latency",
            set_codec_value(&codec_api, &CODECAPI_AVLowLatencyMode, true),
        );
        best_effort(
            "B-frame count",
            set_codec_value(&codec_api, &CODECAPI_AVEncMPVDefaultBPictureCount, 0u32),
        );
        best_effort(
            "rate control",
            set_codec_value(
                &codec_api,
                &CODECAPI_AVEncCommonRateControlMode,
                eAVEncCommonRateControlMode_CBR.0 as u32,
            ),
        );
        best_effort(
            "GOP size",
            set_codec_value(
                &codec_api,
                &CODECAPI_AVEncMPVGOPSize,
                fps.saturating_mul(3600),
            ),
        );
        best_effort(
            "mean bitrate",
            set_codec_value(
                &codec_api,
                &CODECAPI_AVEncCommonMeanBitRate,
                kbps.saturating_mul(1000),
            ),
        );

        // SAFETY: framework keys and values on live objects.
        unsafe {
            let output = video_type(&MFVideoFormat_H264, width, height)
                .map_err(|e| codec_error("output type", e))?;
            output
                .SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))
                .and_then(|()| output.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)))
                .and_then(|()| output.SetUINT32(&MF_MT_AVG_BITRATE, kbps.saturating_mul(1000)))
                .and_then(|()| {
                    output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)
                })
                .map_err(|e| codec_error("output type", e))?;
            transform
                .SetOutputType(0, &output, 0)
                .map_err(|e| codec_error("set H.264 output type", e))?;

            let input = video_type(&MFVideoFormat_IYUV, width, height)
                .map_err(|e| codec_error("input type", e))?;
            input
                .SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))
                .and_then(|()| input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1)))
                .map_err(|e| codec_error("input type", e))?;
            transform
                .SetInputType(0, &input, 0)
                .map_err(|e| codec_error("set I420 input type", e))?;
        }

        start_streaming(&transform)?;
        let mut encoder = Self {
            transform,
            codec_api,
            width,
            height,
            fps,
            sps: None,
            pps: None,
            out: OutputPool::default(),
            drains: 0,
            _com: com,
        };
        encoder.learn_header();
        Ok(encoder)
    }

    /// Remembers the SPS and PPS the output type carries, when it does.
    fn learn_header(&mut self) {
        // SAFETY: a live transform; the blob buffer is sized from the blob.
        let header = unsafe {
            (|| -> windows::core::Result<Vec<u8>> {
                let output = self.transform.GetOutputCurrentType(0)?;
                let size = output.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)?;
                let mut blob = vec![0u8; size as usize];
                output.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None)?;
                Ok(blob)
            })()
        };
        if let Ok(blob) = header {
            self.remember(&blob);
        }
    }

    /// Everything the transform has ready, as one Annex B frame.
    fn collect_output(&mut self, mut data: Vec<u8>) -> Result<Vec<u8>, VideoError> {
        for _ in 0..8 {
            match process_output(&self.transform, &mut self.out)
                .map_err(|e| codec_error("encode output", e))?
            {
                Pulled::Sample(sample) => {
                    data.extend(read_sample(&sample).map_err(|e| codec_error("encoded sample", e))?)
                }
                Pulled::NeedMoreInput => break,
                Pulled::StreamChange => {}
            }
        }
        Ok(data)
    }

    /// Keeps the parameter sets of `annexb` for frames that lack them.
    fn remember(&mut self, annexb: &[u8]) {
        let (sps, pps) = h264::parameter_sets_each(annexb);
        if sps.is_some() {
            self.sps = sps;
        }
        if pps.is_some() {
            self.pps = pps;
        }
    }
}

impl VideoEncoder for MfEncoder {
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        if (frame.width, frame.height) != (self.width, self.height) {
            return Err(VideoError::Frame(format!(
                "frame is {}x{}, the encoder {}x{}",
                frame.width, frame.height, self.width, self.height
            )));
        }
        if keyframe {
            set_codec_value(&self.codec_api, &CODECAPI_AVEncVideoForceKeyFrame, 1u32)
                .map_err(|e| codec_error("force keyframe", e))?;
        }
        let duration_us = 1_000_000 / u64::from(self.fps);
        let sample = make_sample(&frame.data, timestamp_us, duration_us)
            .map_err(|e| codec_error("input sample", e))?;
        // Output the transform made us read to take this input stays in front.
        let held = process_input(&self.transform, &mut self.out, &sample)
            .map_err(|e| codec_error("encode", e))?;
        let mut data = self.collect_output(held.concat())?;
        if data.is_empty() {
            // Low latency should give one output per input; this is the
            // fallback for a transform that holds the picture back anyway.
            self.drains += 1;
            // SAFETY: a framework message to a live transform.
            unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0) }
                .map_err(|e| codec_error("drain", e))?;
            data = self.collect_output(data)?;
        }
        if data.is_empty() {
            return Ok(None);
        }

        self.remember(&data);
        let keyframe = h264::is_keyframe(&data);
        if keyframe && h264::parameter_sets(&data).is_none() {
            if self.sps.is_none() || self.pps.is_none() {
                self.learn_header();
            }
            if let (Some(sps), Some(pps)) = (&self.sps, &self.pps) {
                data = h264::ensure_parameter_sets(&data, sps, pps);
            }
        }
        Ok(Some(EncodedVideo {
            data,
            keyframe,
            timestamp_us,
        }))
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        set_codec_value(
            &self.codec_api,
            &CODECAPI_AVEncCommonMeanBitRate,
            kbps.max(1).saturating_mul(1000),
        )
        .map_err(|e| codec_error("set bitrate", e))
    }
}

// ---------------------------------------------------------------- decoder

/// A Media Foundation H.264 decoder.
pub struct MfDecoder {
    transform: IMFTransform,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    /// Nothing is fed until a keyframe arrives (at the start and after an error).
    need_keyframe: bool,
    /// The decoded buffer's coded size (rows are padded to whole macroblocks),
    /// the picture size inside it, bytes per row and sample clock.
    width: u32,
    height: u32,
    picture_width: u32,
    picture_height: u32,
    stride: usize,
    clock: i64,
    out: OutputPool,
    // Last: COM is released after the transform.
    _com: ComGuard,
}

// SAFETY: see `MfEncoder`.
unsafe impl Send for MfDecoder {}

impl MfDecoder {
    fn new() -> Result<Self, VideoError> {
        let com = ComGuard::new();
        if !startup() {
            return Err(VideoError::Unsupported("Media Foundation".into()));
        }
        let transform = create_transform(&CLSID_MSH264DecoderMFT)?;
        // Output as soon as a picture is complete: the attribute and the
        // codec API switch, one worker thread (frame threading holds pictures
        // back and makes when they come out depend on timing), all before the
        // media type. Best effort: a transform without one still decodes.
        // SAFETY: framework keys and values on live objects.
        unsafe {
            if let Ok(attributes) = transform.GetAttributes() {
                best_effort(
                    "decoder low latency attribute",
                    attributes.SetUINT32(&MF_LOW_LATENCY, 1),
                );
            }
        }
        match transform.cast::<ICodecAPI>() {
            Ok(codec_api) => {
                best_effort(
                    "decoder low latency",
                    // The decoder wants a VT_UI4 here (the encoder takes a bool):
                    // a bool is refused with E_INVALIDARG, which left the
                    // decoder holding a picture back until the next input.
                    set_codec_value(&codec_api, &CODECAPI_AVLowLatencyMode, 1u32),
                );
                best_effort(
                    "decoder worker threads",
                    // VT_I4 by the documentation; some builds only take VT_UI4.
                    set_codec_value(&codec_api, &CODECAPI_AVDecNumWorkerThreads, 1i32).or_else(
                        |_| set_codec_value(&codec_api, &CODECAPI_AVDecNumWorkerThreads, 1u32),
                    ),
                );
            }
            Err(e) => best_effort("decoder codec API", Err(e)),
        }
        // SAFETY: framework keys and values on live objects.
        unsafe {
            let input =
                video_type(&MFVideoFormat_H264, 0, 0).map_err(|e| codec_error("input type", e))?;
            transform
                .SetInputType(0, &input, 0)
                .map_err(|e| codec_error("set H.264 input type", e))?;
        }
        start_streaming(&transform)?;
        let mut decoder = Self {
            transform,
            sps: None,
            pps: None,
            need_keyframe: true,
            width: 0,
            height: 0,
            picture_width: 0,
            picture_height: 0,
            stride: 0,
            clock: 0,
            out: OutputPool::default(),
            _com: com,
        };
        // Usually too early (the size is unknown until the first keyframe);
        // the stream change after it selects the type.
        let _ = decoder.select_output_type();
        Ok(decoder)
    }

    /// Picks NV12 as the output and learns the picture size and stride.
    fn select_output_type(&mut self) -> Result<(), VideoError> {
        // SAFETY: framework keys on live media types.
        unsafe {
            for index in 0..64 {
                let media_type = match self.transform.GetOutputAvailableType(0, index) {
                    Ok(media_type) => media_type,
                    Err(e) => return Err(codec_error("no NV12 output type", e)),
                };
                if media_type.GetGUID(&MF_MT_SUBTYPE).ok() != Some(MFVideoFormat_NV12) {
                    continue;
                }
                self.transform
                    .SetOutputType(0, &media_type, 0)
                    .map_err(|e| codec_error("set NV12 output type", e))?;
                let size = media_type
                    .GetUINT64(&MF_MT_FRAME_SIZE)
                    .map_err(|e| codec_error("output size", e))?;
                self.width = (size >> 32) as u32;
                self.height = size as u32;
                // The coded size is padded; the display aperture is the
                // picture (a 16 byte MFVideoArea: two fixed point offsets,
                // then the width and height).
                let mut area = [0u8; 16];
                let picture = media_type
                    .GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &mut area, None)
                    .ok()
                    .map(|()| {
                        let cx = i32::from_le_bytes([area[8], area[9], area[10], area[11]]);
                        let cy = i32::from_le_bytes([area[12], area[13], area[14], area[15]]);
                        (cx.max(0) as u32, cy.max(0) as u32)
                    })
                    .filter(|&(cx, cy)| cx > 0 && cy > 0 && cx <= self.width && cy <= self.height);
                (self.picture_width, self.picture_height) =
                    picture.unwrap_or((self.width, self.height));
                // Rows can be padded; the type says by how much (the sign is
                // the direction, not needed here).
                let stride = media_type
                    .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                    .map_or(0, |s| (s as i32).unsigned_abs() as usize);
                self.stride = stride.max(self.width as usize);
                return Ok(());
            }
        }
        Err(VideoError::Codec(
            "the decoder offers no NV12 output".into(),
        ))
    }

    /// Drops what the transform holds and waits for the next keyframe.
    fn reset(&mut self) {
        self.need_keyframe = true;
        // SAFETY: a framework message to a live transform.
        let _ = unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0) };
    }

    /// An NV12 sample as packed I420.
    fn to_i420(&self, sample: &IMFSample) -> Result<I420Frame, VideoError> {
        let data = read_sample(sample).map_err(|e| codec_error("decoded sample", e))?;
        self.bytes_to_i420(&data)
    }

    /// The bytes of an NV12 sample as packed I420.
    fn bytes_to_i420(&self, data: &[u8]) -> Result<I420Frame, VideoError> {
        let (width, height) = even_size(self.picture_width, self.picture_height);
        if width == 0 || height == 0 || self.stride == 0 {
            return Err(VideoError::Codec("decoded picture has no size".into()));
        }
        let stride = self.stride;
        // The luma plane can be taller than the picture (rows padded to the
        // macroblock); the buffer length says where the chroma plane starts.
        let rows = data.len() * 2 / (3 * stride);
        if rows < height as usize {
            return Err(VideoError::Codec(format!(
                "decoded buffer of {} bytes is short for {width}x{height} at stride {stride}",
                data.len()
            )));
        }
        let (luma, chroma) = data.split_at(stride * rows);
        let mut out = vec![0u8; i420_len(width, height)];
        nv12_to_i420(
            luma,
            stride,
            chroma,
            stride,
            width,
            height,
            Range::Video,
            &mut out,
        )?;
        I420Frame::new(width, height, 0, out)
    }

    /// The last picture the transform has ready, following stream changes.
    /// Keeps pulling until the transform wants input: a stream change does not
    /// end the pull, and a picture before it is not lost.
    fn collect_pictures(
        &mut self,
        mut last: Option<I420Frame>,
    ) -> Result<Option<I420Frame>, VideoError> {
        for _ in 0..16 {
            match process_output(&self.transform, &mut self.out)
                .map_err(|e| codec_error("decode output", e))?
            {
                Pulled::Sample(sample) => last = Some(self.to_i420(&sample)?),
                Pulled::NeedMoreInput => break,
                Pulled::StreamChange => {
                    if cfg!(test) {
                        self.out.trace.push("stream change".into());
                    }
                    self.select_output_type()?
                }
            }
        }
        Ok(last)
    }

    /// Feeds one Annex B frame and returns the last picture that came out.
    fn feed(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        self.clock += 333_333;
        // A trailing access unit delimiter says the picture is complete: the
        // decoder otherwise waits for the next unit's first slice before it
        // releases this one (seen on pictures sent as two slices).
        let mut annexb = annexb.to_vec();
        annexb.extend_from_slice(&[0, 0, 0, 1, 0x09, 0xf0]);
        let sample = make_sample(&annexb, (self.clock / 10) as u64, 33_333)
            .map_err(|e| codec_error("input sample", e))?;
        let held = process_input(&self.transform, &mut self.out, &sample)
            .map_err(|e| codec_error("decode", e))?;
        if cfg!(test) {
            self.out
                .trace
                .push(format!("input ok, held pictures={}", held.len()));
        }
        // Pictures the transform made us read to take this input: the newest wins.
        let mut last = None;
        for bytes in &held {
            last = Some(self.bytes_to_i420(bytes)?);
        }
        // The decoder may hold a picture back one call; it comes out with the
        // next input. Draining here would flush the reference pictures and
        // lose the next delta, so no picture now is simply None.
        let last = self.collect_pictures(last)?;
        if cfg!(test) {
            self.out
                .trace
                .push(format!("result picture={}", last.is_some()));
        }
        Ok(last)
    }
}

impl VideoDecoder for MfDecoder {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        // Cache each parameter set independently: an in-band keyframe may
        // carry a new SPS without a PPS, or the other way round.
        let (sps, pps) = h264::parameter_sets_each(annexb);
        if sps.is_some() {
            self.sps = sps;
        }
        if pps.is_some() {
            self.pps = pps;
        }
        let has_picture = h264::nal_units(annexb)
            .any(|nal| matches!(h264::nal_type(nal), h264::NAL_IDR | h264::NAL_NON_IDR));
        if cfg!(test) {
            let previous = self.out.trace.join("\n");
            self.out.history.push(previous);
            if self.out.history.len() > 4 {
                self.out.history.remove(0);
            }
            self.out.trace.clear();
            let types: Vec<u8> = h264::nal_units(annexb).map(h264::nal_type).collect();
            self.out.trace.push(format!("decode nal types {types:?}"));
        }
        if !has_picture {
            if cfg!(test) {
                self.out.trace.push("return None: no picture NAL".into());
            }
            return Ok(None);
        }
        let frame = if h264::is_keyframe(annexb) {
            let (Some(sps), Some(pps)) = (&self.sps, &self.pps) else {
                if cfg!(test) {
                    self.out
                        .trace
                        .push("return None: keyframe without sps/pps".into());
                }
                return Ok(None);
            };
            self.need_keyframe = false;
            h264::ensure_parameter_sets(annexb, sps, pps)
        } else if self.need_keyframe {
            if cfg!(test) {
                self.out
                    .trace
                    .push("return None: delta before keyframe".into());
            }
            return Ok(None);
        } else {
            annexb.to_vec()
        };
        match self.feed(&frame) {
            Ok(picture) => Ok(picture),
            Err(error) => {
                self.reset();
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::video::{system_codecs, test_pattern};

    const W: u32 = 640;
    const H: u32 = 360;

    /// The system codecs, or `None` (with a note) on a machine without
    /// Media Foundation H.264 (a Windows N edition, a stripped runner).
    fn codecs() -> Option<Arc<dyn VideoCodecs>> {
        let codecs = system_codecs(std::path::Path::new(""), false);
        if codecs.is_none() {
            eprintln!("Media Foundation H.264 is unavailable here; skipping");
        }
        codecs
    }

    fn settings(width: u32, height: u32) -> EncoderSettings {
        EncoderSettings {
            width,
            height,
            fps: 15,
            bitrate_kbps: 600,
        }
    }

    fn encode_frames(
        codecs: &dyn VideoCodecs,
        settings: EncoderSettings,
        count: u64,
        force_keyframe_at: Option<u64>,
    ) -> Vec<EncodedVideo> {
        let mut encoder = codecs.encoder(settings).expect("encoder");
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
    fn low_latency_needs_no_drain_and_keeps_one_output_per_input() {
        if codecs().is_none() {
            return;
        }
        let mut encoder = MfEncoder::new(settings(320, 180)).expect("encoder");
        for index in 0..10 {
            let frame = test_pattern(320, 180, index);
            encoder
                .encode(&frame, frame.timestamp_us, index == 0)
                .expect("encode")
                .unwrap_or_else(|| panic!("frame {index} was dropped"));
        }
        eprintln!("encoder fallback drains: {}", encoder.drains);
        assert_eq!(encoder.drains, 0, "low latency should need no drain");
    }

    #[test]
    fn input_the_transform_refuses_keeps_the_output_it_held() {
        if codecs().is_none() {
            return;
        }
        let mut encoder = MfEncoder::new(settings(320, 180)).expect("encoder");
        let mut kept = Vec::new();
        let inputs = 6u64;
        for index in 0..inputs {
            let frame = test_pattern(320, 180, index);
            let sample = make_sample(&frame.data, frame.timestamp_us, 66_666).expect("sample");
            // Output is never pulled between inputs, so the transform refuses
            // the next one while it holds the last.
            kept.extend(
                process_input(&encoder.transform, &mut encoder.out, &sample).expect("input"),
            );
        }
        let rest = encoder.collect_output(Vec::new()).expect("rest");
        eprintln!("held while feeding: {} of {inputs}", kept.len());
        let mut all: Vec<u8> = kept.concat();
        all.extend(rest);
        assert!(h264::is_keyframe(&all), "the first picture must survive");
        let pictures = h264::nal_units(&all)
            // A picture can come in several slices; the first starts at
            // macroblock 0, which is a single 1 bit (ue(0)) after the header.
            .filter(|nal| {
                matches!(h264::nal_type(nal), 1 | 5) && nal.get(1).is_some_and(|b| b & 0x80 != 0)
            })
            .count();
        assert_eq!(pictures as u64, inputs, "no picture may be lost");
    }

    #[test]
    fn the_output_sample_is_reused_until_it_must_grow() {
        if codecs().is_none() {
            return;
        }
        let _com = ComGuard::new();
        let mut pool = OutputPool::default();
        let first = pool.sample(1000).expect("sample").as_raw();
        assert_eq!(pool.sample(500).expect("sample").as_raw(), first);
        assert_eq!(pool.sample(1000).expect("sample").as_raw(), first);
        assert_ne!(pool.sample(4000).expect("sample").as_raw(), first);
    }

    #[test]
    fn a_long_stream_never_loses_more_than_a_held_picture() {
        let Some(codecs) = codecs() else { return };
        // Repeated runs: the old failures were timing dependent.
        for run in 0..10 {
            let frames = encode_frames(&*codecs, settings(320, 180), 200, Some(100));
            let mut decoder = MfDecoder::new().expect("decoder");
            let mut nones = Vec::new();
            let mut first_picture = None;
            for (index, frame) in frames.iter().enumerate() {
                let picture = decoder
                    .decode(&frame.data)
                    .unwrap_or_else(|e| panic!("run {run} frame {index}: {e}"));
                if picture.is_some() {
                    first_picture.get_or_insert(index);
                } else {
                    nones.push(index);
                }
                let trace = || {
                    format!(
                        "run {run}: none at {nones:?}, frame {index}, is_keyframe {}, len {}, \
                         earlier calls:\n{}\ntrace:\n{}",
                        h264::is_keyframe(&frame.data),
                        frame.data.len(),
                        decoder.out.history.join("\n--\n"),
                        decoder.out.trace.join("\n")
                    )
                };
                if first_picture.is_none() {
                    assert!(index < 1, "no picture for the first keyframe\n{}", trace());
                } else {
                    // A held picture is allowed, two in a row means a lost delta.
                    assert!(
                        !(nones.len() >= 2
                            && nones[nones.len() - 2] + 1 == index
                            && picture.is_none()),
                        "two frames in a row without a picture\n{}",
                        trace()
                    );
                }
                assert!(nones.len() <= 2, "more than two held pictures\n{}", trace());
            }
            eprintln!("run {run}: frames without a picture: {nones:?}");
        }
    }

    #[test]
    fn a_small_frame_encodes() {
        let Some(codecs) = codecs() else { return };
        let frames = encode_frames(&*codecs, settings(320, 180), 3, None);
        assert!(frames[0].keyframe);
        assert!(!frames[1].keyframe);
    }

    #[test]
    fn thirty_frames_encode_and_decode_with_good_quality() {
        let Some(codecs) = codecs() else { return };
        let frames = encode_frames(&*codecs, settings(W, H), 30, None);
        assert!(frames[0].keyframe);
        assert!(h264::parameter_sets(&frames[0].data).is_some());
        let mut decoder = codecs.decoder().expect("decoder");
        // The decoder may hold one picture back; the newest one seen counts.
        let mut last = None;
        let mut nones = 0;
        for (index, frame) in frames.iter().enumerate() {
            let decoded = decoder
                .decode(&frame.data)
                .unwrap_or_else(|e| panic!("decode frame {index}: {e}"));
            match decoded {
                Some(decoded) => {
                    assert_eq!((decoded.width, decoded.height), (W, H));
                    last = Some((index as u64, decoded));
                }
                None => nones += 1,
            }
        }
        assert!(nones <= 2, "{nones} frames without a picture");
        let (index, last) = last.expect("a picture");
        assert!(index >= 28, "the newest picture is frame {index}");
        let source = test_pattern(W, H, index);
        let psnr = last.psnr(&source).expect("same size");
        eprintln!("Media Foundation last-frame PSNR: {psnr:.2} dB");
        assert!(psnr > 25.0, "PSNR {psnr:.2} dB");
    }

    #[test]
    fn a_forced_keyframe_mid_stream_carries_sps_and_pps() {
        let Some(codecs) = codecs() else { return };
        let frames = encode_frames(&*codecs, settings(320, 180), 30, Some(20));
        assert!(!frames[19].keyframe);
        assert!(frames[20].keyframe);
        assert!(h264::parameter_sets(&frames[20].data).is_some());
        assert!(h264::is_keyframe(&frames[20].data));
        assert!(!h264::is_keyframe(&frames[19].data));
    }

    #[test]
    fn a_decoder_fed_deltas_first_waits_for_a_keyframe() {
        let Some(codecs) = codecs() else { return };
        let frames = encode_frames(&*codecs, settings(320, 180), 12, None);
        let mut decoder = codecs.decoder().expect("decoder");
        for frame in &frames[3..8] {
            assert!(
                decoder.decode(&frame.data).expect("no error").is_none(),
                "a delta before the first keyframe decoded"
            );
        }
        // One held picture is allowed: the next frame brings it out.
        let mut pictures = 0;
        for frame in &frames[..5] {
            if let Some(decoded) = decoder.decode(&frame.data).expect("decodes") {
                assert_eq!((decoded.width, decoded.height), (320, 180));
                pictures += 1;
            }
        }
        assert!(pictures >= 3, "only {pictures} of 5 frames gave a picture");
    }

    #[test]
    fn the_decoder_follows_a_resolution_change() {
        let Some(codecs) = codecs() else { return };
        let small = encode_frames(&*codecs, settings(W, H), 2, None);
        let large = encode_frames(&*codecs, settings(1280, 720), 2, None);
        let mut decoder = codecs.decoder().expect("decoder");
        let mut shown = 0;
        for frame in &small {
            if let Some(picture) = decoder.decode(&frame.data).expect("decodes") {
                assert_eq!((picture.width, picture.height), (W, H));
                shown += 1;
            }
        }
        assert!(shown >= 1, "no picture before the change");
        // The new keyframe or the delta after it may be held one call.
        let mut pictures = Vec::new();
        for frame in &large {
            pictures.extend(
                decoder
                    .decode(&frame.data)
                    .expect("decodes after the change"),
            );
        }
        assert!(!pictures.is_empty(), "no picture after the change");
        // A picture held across the change may still be the old size; the
        // newest one is the new size.
        let newest = pictures.last().expect("a picture");
        assert_eq!((newest.width, newest.height), (1280, 720));
    }

    #[test]
    fn changing_the_bitrate_mid_stream_works() {
        let Some(codecs) = codecs() else { return };
        let mut encoder = codecs.encoder(settings(320, 180)).expect("encoder");
        let mut decoder = codecs.decoder().expect("decoder");
        let mut nones = 0;
        for index in 0..10u64 {
            if index == 5 {
                encoder.set_bitrate_kbps(150).expect("bitrate change");
            }
            let frame = test_pattern(320, 180, index);
            let encoded = encoder
                .encode(&frame, frame.timestamp_us, index == 0)
                .expect("encode")
                .expect("a picture");
            let picture = decoder.decode(&encoded.data).expect("decode");
            nones += usize::from(picture.is_none());
        }
        assert!(nones <= 2, "{nones} frames without a picture");
    }

    #[test]
    fn garbage_never_crashes_the_decoder_and_a_keyframe_recovers() {
        let Some(codecs) = codecs() else { return };
        let frames = encode_frames(&*codecs, settings(320, 180), 3, None);
        let mut decoder = codecs.decoder().expect("decoder");
        decoder.decode(&frames[0].data).expect("keyframe decodes");
        for garbage in [vec![0u8; 64], vec![0xff; 512], vec![0, 0, 1, 0x06, 1, 2, 3]] {
            match decoder.decode(&garbage) {
                Ok(None) | Err(_) => {}
                Ok(Some(_)) => panic!("garbage produced a picture"),
            }
        }
        // The keyframe may be held one call; the delta after it is accepted.
        let mut pictures = 0;
        for frame in &frames[..2] {
            pictures += usize::from(decoder.decode(&frame.data).expect("decodes").is_some());
        }
        assert!(pictures >= 1, "no picture after the keyframe");
    }
}

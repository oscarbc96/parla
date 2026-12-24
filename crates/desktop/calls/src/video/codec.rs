//! The encoder and decoder the video threads use, and a deterministic
//! stand-in for tests.
//!
//! One encoded frame is always Annex B with the parameter sets in-band
//! before every keyframe, so a receiver that lost a keyframe can recover
//! from the next one without a side channel.

use std::path::Path;
use std::sync::Arc;

use super::VideoError;
use super::frame::I420Frame;
use crate::frames::VideoFrame;

/// One encoded frame: Annex B, parameter sets in-band before every keyframe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodedVideo {
    pub data: Vec<u8>,
    pub keyframe: bool,
    /// Capture time in microseconds (monotonic, from the source).
    pub timestamp_us: u64,
}

/// What an encoder is configured for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub bitrate_kbps: u32,
}

/// A video encoder. Created and used on one video thread.
pub trait VideoEncoder: Send {
    /// Encodes one frame; `keyframe` forces an IDR. `None`: the encoder dropped the frame.
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError>;
    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError>;
}

/// A video decoder. Created and used on one video thread.
pub trait VideoDecoder: Send {
    /// Decodes one Annex B frame. `Ok(None)`: nothing to show yet (waiting for a keyframe or parameter sets).
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError>;

    /// [`decode`](Self::decode), as the window paints it. A decoder whose
    /// output the GPU can sample hands that over; the rest convert here.
    fn decode_picture(&mut self, annexb: &[u8]) -> Result<Option<VideoFrame>, VideoError> {
        Ok(self.decode(annexb)?.map(|frame| frame.to_bgra().into()))
    }
}

/// Makes encoders and decoders; cheap to clone and share between threads.
pub trait VideoCodecs: Send + Sync {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError>;
    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError>;
}

/// The system's H.264 codecs, or `None` (video is then not offered).
///
/// - macOS: VideoToolbox; `codec_dir` and `openh264` are ignored.
/// - Windows: Media Foundation, when it starts and both H.264 transforms exist
///   (a Windows N edition without the Media Feature Pack does not); `codec_dir`
///   and `openh264` are ignored.
/// - Linux: encode and decode on the GPU through VA-API when the driver does it and the codec
///   opens, else Cisco's OpenH264. The two are chosen separately: a driver that only decodes
///   still decodes on the GPU and encodes with OpenH264 (only when OpenH264 is there; with it
///   off, video needs a driver that does both). A VA-API encode or decode that fails later
///   switches that stream to OpenH264 for good (see `composite`). VA-API is not Cisco's code,
///   so the GPU is used whatever `openh264` says. The OpenH264 file check runs here; the GPU is
///   not probed here (this runs on the UI thread at every call join): the probe (library load,
///   render node, `vaInitialize`) runs on the first encoder or decoder a video thread asks for
///   and is kept for that call only. So this is `Some` when OpenH264 is usable (the
///   `calls.openh264` setting on and the pinned library Parla downloaded into `codec_dir`
///   there, intact and loading) or when libva can be loaded (two `dlopen`s, no driver work);
///   if the probe then finds no GPU path and there is no OpenH264, the first encoder or decoder
///   request fails and later ones fail at once. A library fetched mid-session serves the next
///   call.
/// - elsewhere: `None`.
pub fn system_codecs(codec_dir: &Path, openh264: bool) -> Option<Arc<dyn VideoCodecs>> {
    #[cfg(target_os = "macos")]
    {
        let _ = (codec_dir, openh264);
        Some(Arc::new(super::vt::VtCodecs))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = (codec_dir, openh264);
        super::mf::available().then(|| Arc::new(super::mf::MfCodecs) as Arc<dyn VideoCodecs>)
    }
    #[cfg(target_os = "linux")]
    {
        let cpu = super::openh264_fetch::usable_library(openh264, codec_dir).and_then(|library| {
            match super::openh264::OpenH264Codecs::load_verified(&library) {
                Ok(codecs) => Some(Arc::new(codecs) as Arc<dyn VideoCodecs>),
                Err(e) => {
                    tracing::warn!("OpenH264 did not load: {e}");
                    None
                }
            }
        });
        // Nothing of the GPU is opened here (this runs on the UI thread at every call join):
        // the VA-API probe runs on the first encoder or decoder a video thread asks for.
        if !super::composite::offered(cpu.is_some(), vaapi::library_present()) {
            tracing::info!("no H.264 library: calls stay audio only");
            return None;
        }
        let gpu = Box::new(|| {
            let probe = vaapi::probe();
            let (label, encoder) = super::composite::primary_for(
                probe.encode,
                probe.driver.as_deref(),
                Arc::new(|s| {
                    Ok(Box::new(super::vaapi::VaapiEncoder::new(s)?) as Box<dyn VideoEncoder>)
                }),
            );
            let decoder = probe.decode.then(|| {
                Arc::new(|| {
                    Ok(Box::new(super::vaapi::VaapiDecoder::new()?) as Box<dyn VideoDecoder>)
                }) as super::composite::DecoderMaker
            });
            super::composite::GpuPath {
                label,
                encoder,
                decoder,
            }
        });
        Some(Arc::new(super::composite::CompositeCodecs::new(
            gpu,
            cpu.clone(),
            cpu,
        )))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (codec_dir, openh264);
        None
    }
}

/// Codecs that encode nothing: a camera preview runs the sender's capture
/// and self-view path with no encoder work and no system codec.
#[derive(Clone, Copy, Debug, Default)]
pub struct PreviewCodecs;

impl VideoCodecs for PreviewCodecs {
    fn encoder(&self, _: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        Ok(Box::new(NoEncoder))
    }

    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
        Err(VideoError::Unsupported("a preview decodes nothing".into()))
    }
}

/// Drops every frame.
struct NoEncoder;

impl VideoEncoder for NoEncoder {
    fn encode(
        &mut self,
        _: &I420Frame,
        _: u64,
        _: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        Ok(None)
    }

    fn set_bitrate_kbps(&mut self, _: u32) -> Result<(), VideoError> {
        Ok(())
    }
}

/// A deterministic stand-in for tests and for systems without a codec
/// backend in tests; it needs no system codec.
///
/// Its "picture" NAL carries the coded size, a frame counter and an 8x8 luma
/// thumbnail of the frame, every payload byte with its high bit set so the
/// payload can never contain a start code. The decoder rebuilds a flat I420
/// frame from the thumbnail and treats a gap in the counter as a lost frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakeCodecs;

impl VideoCodecs for FakeCodecs {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        Ok(Box::new(FakeEncoder::new(settings)))
    }

    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
        Ok(Box::new(FakeDecoder::default()))
    }
}

/// A NAL's header byte for a picture of `type` (5 IDR, 1 non-IDR).
fn picture_header(nal_type: u8) -> u8 {
    0x20 | (nal_type & 0x1f)
}

fn push_7bit(out: &mut Vec<u8>, value: u32) {
    out.push(((value >> 7) as u8 & 0x7f) | 0x80);
    out.push((value as u8 & 0x7f) | 0x80);
}

fn read_7bit(payload: &[u8], at: usize) -> Option<u32> {
    let hi = *payload.get(at)?;
    let lo = *payload.get(at + 1)?;
    Some((u32::from(hi & 0x7f) << 7) | u32::from(lo & 0x7f))
}

struct FakeEncoder {
    width: u32,
    height: u32,
    counter: u64,
    kbps: u32,
}

impl FakeEncoder {
    fn new(settings: EncoderSettings) -> Self {
        Self {
            width: settings.width.max(2),
            height: settings.height.max(2),
            counter: 0,
            kbps: settings.bitrate_kbps,
        }
    }

    /// The picture NAL: header, width, height, counter, 8x8 luma thumbnail.
    fn picture(&mut self, frame: &I420Frame) -> Vec<u8> {
        let mut out = Vec::with_capacity(81);
        out.push(picture_header(super::h264::NAL_IDR));
        push_7bit(&mut out, self.width);
        push_7bit(&mut out, self.height);
        // Eight 7-bit groups carry the low 56 bits of the counter; tests do
        // not run long enough to wrap.
        let counter = self.counter & 0x00ff_ffff_ffff_ffff;
        for shift in (0..8).rev() {
            out.push((((counter >> (shift * 7)) as u8) & 0x7f) | 0x80);
        }
        let (w, h) = (frame.width as usize, frame.height as usize);
        for ty in 0..8 {
            for tx in 0..8 {
                let x = (tx * 2 * w) / 16;
                let y = (ty * 2 * h) / 16;
                let luma = frame.y()[y.min(h - 1) * w + x.min(w - 1)];
                out.push(((luma >> 1) & 0x7f) | 0x80);
            }
        }
        self.counter = self.counter.wrapping_add(1);
        out
    }
}

impl VideoEncoder for FakeEncoder {
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        let mut data = Vec::with_capacity(96);
        if keyframe {
            for nal in [
                // profile, constraints, level: what an AVC config record copies.
                &[super::h264::NAL_SPS, 0x42, 0x00, 0x1f][..],
                &[super::h264::NAL_PPS, 0x80][..],
            ] {
                data.extend_from_slice(&[0, 0, 0, 1]);
                data.extend_from_slice(nal);
            }
        }
        data.extend_from_slice(&[0, 0, 0, 1]);
        let mut picture = self.picture(frame);
        if keyframe {
            picture[0] = picture_header(super::h264::NAL_IDR);
        } else {
            picture[0] = picture_header(super::h264::NAL_NON_IDR);
        }
        data.extend_from_slice(&picture);
        Ok(Some(EncodedVideo {
            data,
            keyframe,
            timestamp_us,
        }))
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        self.kbps = kbps;
        Ok(())
    }
}

#[derive(Default)]
struct FakeDecoder {
    seen_keyframe: bool,
    previous: Option<u64>,
    width: u32,
    height: u32,
}

/// One parsed fake picture NAL.
struct FakePicture {
    keyframe: bool,
    counter: u64,
    width: u32,
    height: u32,
    thumb: [u8; 64],
}

impl FakeDecoder {
    fn picture(annexb: &[u8]) -> Result<Option<FakePicture>, VideoError> {
        for nal in super::h264::nal_units(annexb) {
            let kind = super::h264::nal_type(nal);
            if kind != super::h264::NAL_IDR && kind != super::h264::NAL_NON_IDR {
                continue;
            }
            let payload = &nal[1..];
            let width = read_7bit(payload, 0)
                .ok_or_else(|| VideoError::Codec("short fake picture".into()))?;
            let height = read_7bit(payload, 2)
                .ok_or_else(|| VideoError::Codec("short fake picture".into()))?;
            let mut counter = 0u64;
            for i in 0..8 {
                let byte = *payload
                    .get(4 + i)
                    .ok_or_else(|| VideoError::Codec("short fake picture".into()))?;
                counter = (counter << 7) | u64::from(byte & 0x7f);
            }
            let mut thumb = [0u8; 64];
            for (i, slot) in thumb.iter_mut().enumerate() {
                *slot = *payload
                    .get(12 + i)
                    .ok_or_else(|| VideoError::Codec("short fake picture".into()))?
                    & 0x7f;
            }
            return Ok(Some(FakePicture {
                keyframe: kind == super::h264::NAL_IDR,
                counter,
                width,
                height,
                thumb,
            }));
        }
        Ok(None)
    }

    fn rebuild(&self, width: u32, height: u32, thumb: &[u8; 64]) -> Result<I420Frame, VideoError> {
        if width < 2 || height < 2 || !width.is_multiple_of(2) || !height.is_multiple_of(2) {
            return Err(VideoError::Codec(format!(
                "fake frame has odd size {width}x{height}"
            )));
        }
        let (w, h) = (width as usize, height as usize);
        let mut data = vec![128u8; w * h * 3 / 2];
        for row in 0..h {
            let ty = (row * 8 / h).min(7);
            for col in 0..w {
                let tx = (col * 8 / w).min(7);
                data[row * w + col] = thumb[ty * 8 + tx] << 1;
            }
        }
        I420Frame::new(width, height, 0, data)
    }
}

impl VideoDecoder for FakeDecoder {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        let Some(picture) = Self::picture(annexb)? else {
            return Ok(None);
        };
        if !picture.keyframe && !self.seen_keyframe {
            return Ok(None);
        }
        if picture.keyframe {
            self.seen_keyframe = true;
            self.previous = Some(picture.counter);
        } else {
            match self.previous {
                Some(previous) if picture.counter == previous + 1 => {
                    self.previous = Some(picture.counter);
                }
                _ => {
                    self.seen_keyframe = false;
                    self.previous = None;
                    return Err(VideoError::Codec(format!(
                        "fake stream lost a frame (counter {})",
                        picture.counter
                    )));
                }
            }
        }
        self.width = picture.width;
        self.height = picture.height;
        self.rebuild(picture.width, picture.height, &picture.thumb)
            .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::h264;

    fn settings(width: u32, height: u32) -> EncoderSettings {
        EncoderSettings {
            width,
            height,
            fps: 15,
            bitrate_kbps: 600,
        }
    }

    #[test]
    fn the_first_keyframe_carries_sps_pps_and_an_idr() {
        let mut encoder = FakeCodecs.encoder(settings(640, 360)).unwrap();
        let frame = crate::video::test_pattern(640, 360, 0);
        let encoded = encoder.encode(&frame, 0, true).unwrap().unwrap();
        assert!(encoded.keyframe);
        assert_eq!(encoded.timestamp_us, 0);
        let kinds: Vec<u8> = h264::nal_units(&encoded.data).map(h264::nal_type).collect();
        assert_eq!(kinds, [h264::NAL_SPS, h264::NAL_PPS, h264::NAL_IDR]);
        let (sps, pps) = h264::parameter_sets(&encoded.data).expect("parameter sets");
        assert_eq!(h264::nal_type(&sps), h264::NAL_SPS);
        assert_eq!(h264::nal_type(&pps), h264::NAL_PPS);
    }

    #[test]
    fn deltas_are_a_single_non_idr_without_start_code_lookalikes() {
        let mut encoder = FakeCodecs.encoder(settings(64, 36)).unwrap();
        let _ = encoder
            .encode(&crate::video::test_pattern(64, 36, 0), 0, true)
            .unwrap();
        for i in 1..10 {
            let encoded = encoder
                .encode(&crate::video::test_pattern(64, 36, i), i * 33_333, false)
                .unwrap()
                .unwrap();
            assert!(!encoded.keyframe);
            let nals: Vec<&[u8]> = h264::nal_units(&encoded.data).collect();
            assert_eq!(nals.len(), 1);
            assert_eq!(h264::nal_type(nals[0]), h264::NAL_NON_IDR);
            let body = &encoded.data[4..];
            assert!(
                !body.windows(3).any(|w| w == [0, 0, 0] || w == [0, 0, 1]),
                "payload contains a start-code lookalike"
            );
        }
    }

    #[test]
    fn a_keyframe_decodes_to_the_coded_size_and_deltas_follow() {
        let mut encoder = FakeCodecs.encoder(settings(640, 360)).unwrap();
        let mut decoder = FakeCodecs.decoder().unwrap();
        let key = encoder
            .encode(&crate::video::test_pattern(640, 360, 0), 0, true)
            .unwrap()
            .unwrap();
        let decoded = decoder.decode(&key.data).unwrap().expect("a picture");
        assert_eq!((decoded.width, decoded.height), (640, 360));
        assert_eq!(decoded.timestamp_us, 0);
        for i in 1..4 {
            let delta = encoder
                .encode(&crate::video::test_pattern(640, 360, i), i * 33_333, false)
                .unwrap()
                .unwrap();
            let decoded = decoder.decode(&delta.data).unwrap().expect("a picture");
            assert_eq!((decoded.width, decoded.height), (640, 360));
        }
    }

    #[test]
    fn deltas_before_a_keyframe_show_nothing() {
        let mut encoder = FakeCodecs.encoder(settings(64, 36)).unwrap();
        encoder
            .encode(&crate::video::test_pattern(64, 36, 0), 0, true)
            .unwrap();
        let delta = encoder
            .encode(&crate::video::test_pattern(64, 36, 1), 33_333, false)
            .unwrap()
            .unwrap();
        let mut decoder = FakeCodecs.decoder().unwrap();
        assert!(decoder.decode(&delta.data).unwrap().is_none());
        assert!(decoder.decode(&[]).unwrap().is_none());
    }

    #[test]
    fn a_lost_delta_errors_and_the_decoder_waits_for_a_keyframe() {
        let mut encoder = FakeCodecs.encoder(settings(64, 36)).unwrap();
        let mut decoder = FakeCodecs.decoder().unwrap();
        let key = encoder
            .encode(&crate::video::test_pattern(64, 36, 0), 0, true)
            .unwrap()
            .unwrap();
        decoder.decode(&key.data).unwrap().expect("keyframe");
        let delta = |encoder: &mut Box<dyn VideoEncoder>, i: u64| {
            encoder
                .encode(&crate::video::test_pattern(64, 36, i), i * 33_333, false)
                .unwrap()
                .unwrap()
        };
        decoder.decode(&delta(&mut encoder, 1).data).unwrap();
        // Frame 2 is lost: the next one must not decode.
        let _lost = delta(&mut encoder, 2);
        let after_gap = delta(&mut encoder, 3);
        assert!(matches!(
            decoder.decode(&after_gap.data),
            Err(VideoError::Codec(_))
        ));
        // And it waits for a keyframe from then on.
        let later = delta(&mut encoder, 4);
        assert!(decoder.decode(&later.data).unwrap().is_none());
        let key = encoder
            .encode(&crate::video::test_pattern(64, 36, 5), 5 * 33_333, true)
            .unwrap()
            .unwrap();
        assert!(decoder.decode(&key.data).unwrap().is_some());
    }

    #[test]
    fn short_or_garbage_fake_pictures_error_without_panicking() {
        let mut decoder = FakeCodecs.decoder().unwrap();
        assert!(decoder.decode(&[0, 0, 0, 1, 0x65]).is_err());
        assert!(decoder.decode(&[0xff; 500]).unwrap().is_none());
        let mut bytes = vec![0, 0, 0, 1, 0x65];
        bytes.extend_from_slice(&[0; 100]);
        assert!(decoder.decode(&bytes).is_err());
    }

    #[test]
    fn the_thumbnail_carries_the_picture_back() {
        // The white square of the test pattern sits in this frame; the
        // rebuilt luma around the thumbnail cell stays bright while a corner
        // stays dark.
        let mut encoder = FakeCodecs.encoder(settings(64, 36)).unwrap();
        let frame = crate::video::test_pattern(64, 36, 0);
        let encoded = encoder.encode(&frame, 0, true).unwrap().unwrap();
        let mut decoder = FakeCodecs.decoder().unwrap();
        let decoded = decoder.decode(&encoded.data).unwrap().unwrap();
        assert!(decoded.y().iter().any(|&v| v > 200));
        assert!(decoded.y().iter().any(|&v| v < 40));
        assert!(decoded.u().iter().all(|&v| v == 128));
    }

    #[test]
    fn setting_the_bitrate_succeeds() {
        let mut encoder = FakeCodecs.encoder(settings(64, 36)).unwrap();
        encoder.set_bitrate_kbps(1200).unwrap();
        let encoded = encoder
            .encode(&crate::video::test_pattern(64, 36, 0), 0, true)
            .unwrap();
        assert!(encoded.is_some());
    }

    /// Linux offers video through the downloaded Cisco library when the
    /// setting is on, or when libva can be loaded (the GPU is probed later,
    /// on a video thread). (macOS and Windows have system codecs.)
    #[cfg(target_os = "linux")]
    #[test]
    fn system_codecs_is_none_without_openh264_on_a_machine_without_libva() {
        // A CI or test machine without libva has no GPU path to try.
        if vaapi::library_present() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        assert!(system_codecs(dir.path(), true).is_none(), "no file yet");
        assert!(system_codecs(dir.path(), false).is_none(), "setting off");
        // A file that is not Cisco's pinned build is never loaded.
        if let Some(blob) = super::super::openh264_fetch::blob_for_host() {
            std::fs::write(
                super::super::openh264_fetch::library_path(dir.path(), blob),
                b"not a library",
            )
            .unwrap();
            assert!(system_codecs(dir.path(), true).is_none(), "bad file");
        }
    }
}

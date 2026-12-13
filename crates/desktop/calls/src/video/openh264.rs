//! H.264 through Cisco's prebuilt OpenH264 library (Linux).
//!
//! The library is not linked and not bundled: [`super::openh264_fetch`]
//! downloads Cisco's pinned build into the codec directory and this module
//! loads it at run time. The file is hashed once per process
//! ([`super::openh264_fetch::verified_library`]); every encoder and decoder
//! after that loads it without reading it again. The encoder produces
//! constrained baseline, one slice per frame, no B-frames, at the requested
//! bitrate; every keyframe is an IDR with SPS and PPS in-band. The decoder
//! shows nothing until it has seen a keyframe and starts over after an error.
//! Both are used on one video thread.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use ::openh264::OpenH264API;
use ::openh264::decoder::{Decoder, DecoderConfig};
use ::openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, Level,
    Profile, RateControlMode, UsageType,
};
use ::openh264::formats::{YUVSlices, YUVSource};
use ::openh264_sys2::{
    ENCODER_OPTION_BITRATE, ENCODER_OPTION_MAX_BITRATE, SBitrateInfo, SPATIAL_LAYER_ALL,
};

use super::VideoError;
use super::codec::{EncodedVideo, EncoderSettings, VideoCodecs, VideoDecoder, VideoEncoder};
use super::frame::I420Frame;
use super::h264;

const START_CODE: [u8; 4] = [0, 0, 0, 1];

fn codec_error(e: impl std::fmt::Display) -> VideoError {
    VideoError::Codec(e.to_string())
}

/// Cisco's OpenH264 as the call codec; holds the path of a library that
/// loaded and was verified against the pinned checksum.
///
/// The loaded API cannot be cloned, so every encoder and decoder loads its
/// own handle from the same file (the dynamic loader shares the mapping).
#[derive(Clone, Debug)]
pub struct OpenH264Codecs {
    library: PathBuf,
}

impl OpenH264Codecs {
    /// Loads the library at `library`, which the caller got from
    /// [`super::openh264_fetch::verified_library`] (or `ensure`): its
    /// SHA-256 matches the pinned build for this computer, so it is not
    /// hashed again here.
    pub fn load_verified(library: &Path) -> Result<Self, VideoError> {
        let codecs = Self {
            library: library.to_path_buf(),
        };
        codecs.api()?;
        Ok(codecs)
    }

    fn api(&self) -> Result<OpenH264API, VideoError> {
        // SAFETY: `load_verified`'s contract: the file is Cisco's pinned
        // build for this platform, checked by SHA-256 before the path got here.
        unsafe { OpenH264API::from_blob_path_unchecked(&self.library) }.map_err(codec_error)
    }
}

impl VideoCodecs for OpenH264Codecs {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        Ok(Box::new(OpenH264Encoder::new(self.clone(), settings)?))
    }

    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
        Ok(Box::new(OpenH264Decoder::new(self.clone())?))
    }
}

// --------------------------------------------------------------- encoder

/// Seconds between periodic keyframes (VideoToolbox's interval): a receiver
/// that missed one resynchronises without asking.
const KEYFRAME_SECONDS: u32 = 240;

/// The encoder's keyframe interval in frames at `fps`.
fn intra_period(fps: u32) -> u32 {
    fps.max(1).saturating_mul(KEYFRAME_SECONDS)
}

fn build_encoder(codecs: &OpenH264Codecs, kbps: u32, fps: u32) -> Result<Encoder, VideoError> {
    let config = EncoderConfig::new()
        .bitrate(BitRate::from_bps(kbps.max(1).saturating_mul(1000)))
        .max_frame_rate(FrameRate::from_hz(fps.max(1) as f32))
        .rate_control_mode(RateControlMode::Bitrate)
        .usage_type(UsageType::CameraVideoRealTime)
        // Constrained baseline at level 3.1, like the other platforms.
        .profile(Profile::Baseline)
        .level(Level::Level_3_1)
        .complexity(Complexity::Medium)
        // Every frame is sent: a skipped one would leave a hole the call
        // could not tell from a lost packet. Rate control raises QP instead.
        .skip_frames(false)
        .intra_frame_period(IntraFramePeriod::from_num_frames(intra_period(fps)))
        // One encoder thread: a call already runs several.
        .num_threads(1);
    Encoder::with_api_config(codecs.api()?, config).map_err(codec_error)
}

struct OpenH264Encoder {
    codecs: OpenH264Codecs,
    encoder: Encoder,
    fps: u32,
    kbps: u32,
    /// The size of the last frame; a different size starts a new encoder.
    size: Option<(u32, u32)>,
    /// The latest SPS and PPS, repeated before a keyframe that lacks them.
    parameter_sets: Option<Vec<u8>>,
}

impl OpenH264Encoder {
    fn new(codecs: OpenH264Codecs, settings: EncoderSettings) -> Result<Self, VideoError> {
        let encoder = build_encoder(&codecs, settings.bitrate_kbps, settings.fps)?;
        Ok(Self {
            codecs,
            encoder,
            fps: settings.fps,
            kbps: settings.bitrate_kbps,
            size: None,
            parameter_sets: None,
        })
    }

    fn remember_parameter_sets(&mut self, annexb: &[u8]) {
        if let Some((sps, pps)) = h264::parameter_sets(annexb) {
            let mut sets = Vec::with_capacity(sps.len() + pps.len() + 8);
            for nal in [&sps, &pps] {
                sets.extend_from_slice(&START_CODE);
                sets.extend_from_slice(nal);
            }
            self.parameter_sets = Some(sets);
        }
    }
}

impl VideoEncoder for OpenH264Encoder {
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        let size = (frame.width, frame.height);
        let mut force = keyframe;
        match self.size {
            None => {}
            Some(previous) if previous == size => {}
            Some(_) => {
                // A new size: a fresh encoder at the current bitrate, which
                // starts on an IDR by itself.
                self.encoder = build_encoder(&self.codecs, self.kbps, self.fps)?;
                force = false;
            }
        }
        if force && self.size.is_some() {
            self.encoder.force_intra_frame();
        }
        self.size = Some(size);

        let (w, h) = (frame.width as usize, frame.height as usize);
        let source = YUVSlices::new((frame.y(), frame.u(), frame.v()), (w, h), (w, w / 2, w / 2));
        let stream = self.encoder.encode(&source).map_err(codec_error)?;
        match stream.frame_type() {
            FrameType::Skip => return Ok(None),
            FrameType::Invalid => return Err(VideoError::Codec("the encoder is not ready".into())),
            _ => {}
        }
        let mut data = Vec::new();
        stream.write_vec(&mut data);
        if data.is_empty() {
            return Ok(None);
        }
        let is_key = h264::is_keyframe(&data);
        if is_key {
            if h264::parameter_sets(&data).is_some() {
                self.remember_parameter_sets(&data);
            } else if let Some(sets) = &self.parameter_sets {
                // Parameter sets before every keyframe, even when the
                // library left them out.
                let mut with = sets.clone();
                with.extend_from_slice(&data);
                data = with;
            }
        }
        Ok(Some(EncodedVideo {
            data,
            keyframe: is_key,
            timestamp_us,
        }))
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        let kbps = kbps.max(1);
        self.kbps = kbps;
        if self.size.is_none() {
            // Not started yet: a fresh encoder takes the new rate.
            self.encoder = build_encoder(&self.codecs, kbps, self.fps)?;
            return Ok(());
        }
        let bps = i32::try_from(u64::from(kbps) * 1000).unwrap_or(i32::MAX);
        let mut info = SBitrateInfo {
            iLayer: SPATIAL_LAYER_ALL,
            iBitrate: bps,
        };
        // SAFETY: `info` is the option structure both options take, and
        // lives across the calls; the encoder is initialised (it has encoded).
        let status = unsafe {
            let raw = self.encoder.raw_api();
            let info = (&mut info as *mut SBitrateInfo).cast::<c_void>();
            // The cap first, so a rise is not clipped by the old one.
            let _ = raw.set_option(ENCODER_OPTION_MAX_BITRATE, info);
            raw.set_option(ENCODER_OPTION_BITRATE, info)
        };
        if status == 0 {
            Ok(())
        } else {
            Err(VideoError::Codec(format!("set bitrate: status {status}")))
        }
    }
}

// --------------------------------------------------------------- decoder

struct OpenH264Decoder {
    codecs: OpenH264Codecs,
    decoder: Decoder,
    /// A keyframe has gone in since the decoder was created.
    started: bool,
}

impl OpenH264Decoder {
    fn new(codecs: OpenH264Codecs) -> Result<Self, VideoError> {
        let decoder = Self::build(&codecs)?;
        Ok(Self {
            codecs,
            decoder,
            started: false,
        })
    }

    fn build(codecs: &OpenH264Codecs) -> Result<Decoder, VideoError> {
        Decoder::with_api_config(codecs.api()?, DecoderConfig::new()).map_err(codec_error)
    }
}

/// Copies a decoded picture into one packed I420 frame.
fn packed_i420(yuv: &impl YUVSource) -> Result<I420Frame, VideoError> {
    let (w, h) = yuv.dimensions();
    let (ys, us, vs) = yuv.strides();
    let (cw, ch) = (w / 2, h / 2);
    let mut data = Vec::with_capacity(w * h + 2 * cw * ch);
    let plane = |data: &mut Vec<u8>, src: &[u8], stride: usize, width: usize, rows: usize| {
        for row in 0..rows {
            let start = row * stride;
            let line = src.get(start..start + width).ok_or_else(|| {
                VideoError::Codec("a decoded plane is shorter than its size".into())
            })?;
            data.extend_from_slice(line);
        }
        Ok::<(), VideoError>(())
    };
    plane(&mut data, yuv.y(), ys, w, h)?;
    plane(&mut data, yuv.u(), us, cw, ch)?;
    plane(&mut data, yuv.v(), vs, cw, ch)?;
    I420Frame::new(w as u32, h as u32, 0, data)
}

impl VideoDecoder for OpenH264Decoder {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        // Nothing to show until a keyframe (with its parameter sets) arrives;
        // deltas before it are dropped, not fed to the decoder.
        if !self.started && !h264::is_keyframe(annexb) {
            return Ok(None);
        }
        let result = self.decoder.decode(annexb);
        match result {
            Ok(Some(picture)) => {
                self.started = true;
                packed_i420(&picture).map(Some)
            }
            Ok(None) => {
                if h264::is_keyframe(annexb) {
                    self.started = true;
                }
                Ok(None)
            }
            Err(e) => {
                // Start over: the next keyframe recovers the stream.
                self.started = false;
                self.decoder = Self::build(&self.codecs)?;
                Err(codec_error(e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::openh264_fetch;
    use crate::video::test_pattern;
    use std::sync::OnceLock;

    const W: u32 = 640;
    const H: u32 = 360;

    /// Cisco's library, fetched once through the product code with a blocking
    /// client; `None` (the tests skip) when the network is not there.
    fn codecs() -> Option<OpenH264Codecs> {
        static LIBRARY: OnceLock<Option<PathBuf>> = OnceLock::new();
        let path = LIBRARY.get_or_init(|| {
            let blob = openh264_fetch::blob_for_host()?;
            let dir = std::env::var_os("PARLA_TEST_CODEC_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::temp_dir().join("parla-openh264-test"));
            let client = reqwest::blocking::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .ok()?;
            let get = |url: String| {
                let client = client.clone();
                async move {
                    let response = client
                        .get(url)
                        .send()
                        .and_then(|r| r.error_for_status())
                        .map_err(|e| e.to_string())?;
                    response
                        .bytes()
                        .map(|b| b.to_vec())
                        .map_err(|e| e.to_string())
                }
            };
            match futures::executor::block_on(openh264_fetch::ensure(blob, &dir, get)) {
                Ok(path) => Some(path),
                Err(e) => {
                    eprintln!("skipping the OpenH264 tests: {e}");
                    None
                }
            }
        });
        let path = path.as_ref()?;
        Some(OpenH264Codecs::load_verified(path).expect("the fetched library loads"))
    }

    macro_rules! codecs_or_skip {
        () => {
            match codecs() {
                Some(codecs) => codecs,
                None => return,
            }
        };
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
        codecs: &OpenH264Codecs,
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
    fn thirty_frames_encode_and_decode_with_good_quality() {
        let codecs = codecs_or_skip!();
        let frames = encode_frames(&codecs, settings(W, H, 15), 30, None);
        assert!(frames[0].keyframe);
        assert!(h264::parameter_sets(&frames[0].data).is_some());
        assert!(frames[1..].iter().all(|f| !f.keyframe));
        let mut decoder = codecs.decoder().expect("decoder");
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
        eprintln!("OpenH264 last-frame PSNR: {psnr:.2} dB");
        assert!(psnr > 25.0, "PSNR {psnr:.2} dB");
    }

    #[test]
    fn the_stream_is_constrained_baseline() {
        let codecs = codecs_or_skip!();
        let frames = encode_frames(&codecs, settings(320, 180, 15), 1, None);
        let (sps, _) = h264::parameter_sets(&frames[0].data).expect("parameter sets");
        // profile_idc 66 (baseline) with constraint_set1 (constrained).
        assert_eq!(sps[1], 66, "profile");
        assert_ne!(sps[2] & 0x40, 0, "constraint_set1");
    }

    #[test]
    fn forcing_a_keyframe_at_frame_twenty_marks_that_frame() {
        let codecs = codecs_or_skip!();
        let frames = encode_frames(&codecs, settings(320, 180, 15), 30, Some(20));
        assert!(!frames[19].keyframe);
        assert!(frames[20].keyframe);
        assert!(h264::parameter_sets(&frames[20].data).is_some());
    }

    #[test]
    fn a_decoder_fed_deltas_first_waits_for_a_keyframe() {
        let codecs = codecs_or_skip!();
        let frames = encode_frames(&codecs, settings(320, 180, 15), 25, Some(12));
        let mut decoder = codecs.decoder().expect("decoder");
        for frame in &frames[3..9] {
            assert!(
                decoder.decode(&frame.data).expect("no error").is_none(),
                "a delta before the first keyframe decoded"
            );
        }
        let decoded = decoder
            .decode(&frames[0].data)
            .expect("keyframe decodes")
            .expect("a picture");
        assert_eq!((decoded.width, decoded.height), (320, 180));
        for (index, delta) in frames.iter().enumerate().take(21).skip(1) {
            assert!(
                decoder
                    .decode(&delta.data)
                    .unwrap_or_else(|e| panic!("delta {index}: {e}"))
                    .is_some(),
                "frame {index}"
            );
        }
    }

    #[test]
    fn the_decoder_rebuilds_when_the_resolution_changes() {
        let codecs = codecs_or_skip!();
        let small = encode_frames(&codecs, settings(320, 180, 15), 2, None);
        let large = encode_frames(&codecs, settings(640, 360, 15), 2, None);
        let mut decoder = codecs.decoder().expect("decoder");
        let first = decoder
            .decode(&small[0].data)
            .expect("decodes")
            .expect("a picture");
        assert_eq!((first.width, first.height), (320, 180));
        let second = decoder
            .decode(&large[0].data)
            .expect("decodes")
            .expect("a picture");
        assert_eq!((second.width, second.height), (640, 360));
        let delta = decoder
            .decode(&large[1].data)
            .expect("delta decodes")
            .expect("a picture");
        assert_eq!((delta.width, delta.height), (640, 360));
    }

    #[test]
    fn the_encoder_follows_a_changed_frame_size() {
        let codecs = codecs_or_skip!();
        let mut encoder = codecs.encoder(settings(320, 180, 15)).expect("encoder");
        let mut decoder = codecs.decoder().expect("decoder");
        for (index, (w, h)) in [(320, 180), (320, 180), (640, 360), (640, 360)]
            .into_iter()
            .enumerate()
        {
            let frame = test_pattern(w, h, index as u64);
            let encoded = encoder
                .encode(&frame, frame.timestamp_us, index == 0)
                .expect("encode")
                .expect("a picture");
            assert_eq!(encoded.keyframe, index == 0 || index == 2, "frame {index}");
            let decoded = decoder
                .decode(&encoded.data)
                .expect("decode")
                .expect("a picture");
            assert_eq!((decoded.width, decoded.height), (w, h));
        }
    }

    #[test]
    fn the_keyframe_interval_is_240_seconds_of_frames() {
        assert_eq!(intra_period(15), 3600);
        assert_eq!(intra_period(30), 7200);
        assert_eq!(intra_period(0), 240);
    }

    #[test]
    fn changing_the_bitrate_mid_stream_keeps_the_stream_decodable() {
        let codecs = codecs_or_skip!();
        let mut encoder = codecs.encoder(settings(W, H, 15)).expect("encoder");
        let mut decoder = codecs.decoder().expect("decoder");
        let mut size = |encoder: &mut Box<dyn VideoEncoder>, range: std::ops::Range<u64>| {
            let mut total = 0;
            for index in range {
                let frame = test_pattern(W, H, index);
                let encoded = encoder
                    .encode(&frame, frame.timestamp_us, index == 0)
                    .expect("encode")
                    .expect("a picture");
                decoder.decode(&encoded.data).expect("decode");
                total += encoded.data.len();
            }
            total
        };
        let _ = size(&mut encoder, 0..5);
        let high = size(&mut encoder, 5..25);
        encoder.set_bitrate_kbps(100).expect("bitrate change");
        let _ = size(&mut encoder, 25..30);
        let low = size(&mut encoder, 30..50);
        eprintln!("OpenH264 20 frames at 600 kbps: {high} bytes, at 100 kbps: {low} bytes");
        // The colour bars cost almost nothing at any bitrate, so this only
        // checks the change is accepted live, the stream keeps decoding and
        // the size does not grow.
        assert!(low <= high + high / 10, "{low} > {high}");
    }

    #[test]
    fn garbage_and_truncated_frames_never_crash_and_the_next_keyframe_recovers() {
        let codecs = codecs_or_skip!();
        let frames = encode_frames(&codecs, settings(320, 180, 15), 3, Some(2));
        let mut decoder = codecs.decoder().expect("decoder");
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
        // Whatever the garbage did, the next keyframe shows a picture again.
        let recovered = decoder
            .decode(&frames[2].data)
            .expect("decodes")
            .expect("a picture");
        assert_eq!((recovered.width, recovered.height), (320, 180));
    }
}

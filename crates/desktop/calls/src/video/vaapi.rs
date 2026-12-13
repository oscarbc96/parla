//! H.264 encode and decode on the graphics card through VA-API (Linux), over the `vaapi` crate.
//!
//! Matches the OpenH264 adapter: a frame of a new size makes a new encoder (which starts on an
//! IDR), `keyframe` forces an IDR, the bitrate can change at any time and the capture timestamp
//! is passed through. The decoder returns the newest frame each call (see [`VaapiDecoder`]). Used
//! on one video thread.

use super::VideoError;
use super::codec::{EncodedVideo, EncoderSettings, VideoDecoder, VideoEncoder};
use super::frame::I420Frame;

fn codec_error(e: impl std::fmt::Display) -> VideoError {
    VideoError::Codec(e.to_string())
}

/// What the adapter needs from a GPU encoder (the real one is [`vaapi::Encoder`]; tests use a fake).
pub(crate) trait Engine: Send {
    fn encode(
        &mut self,
        frame: &I420Frame,
        force_keyframe: bool,
    ) -> Result<vaapi::Encoded, vaapi::Error>;
    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), vaapi::Error>;
    fn size(&self) -> (u32, u32);
}

impl Engine for vaapi::Encoder {
    fn encode(
        &mut self,
        frame: &I420Frame,
        force_keyframe: bool,
    ) -> Result<vaapi::Encoded, vaapi::Error> {
        let w = frame.width as usize;
        vaapi::Encoder::encode(
            self,
            frame.y(),
            frame.u(),
            frame.v(),
            (w, w / 2, w / 2),
            force_keyframe,
        )
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), vaapi::Error> {
        vaapi::Encoder::set_bitrate_kbps(self, kbps)
    }

    fn size(&self) -> (u32, u32) {
        vaapi::Encoder::size(self)
    }
}

type Make<E> = Box<dyn Fn(vaapi::EncoderConfig) -> Result<E, vaapi::Error> + Send>;

/// The VA-API encoder as a call video encoder.
pub(crate) struct VaapiEncoder<E: Engine = vaapi::Encoder> {
    engine: E,
    make: Make<E>,
    config: vaapi::EncoderConfig,
}

impl VaapiEncoder {
    /// Opens the GPU encoder at the settings' size; an error means VA-API cannot be used.
    pub(crate) fn new(settings: EncoderSettings) -> Result<Self, VideoError> {
        Self::with(settings, Box::new(vaapi::Encoder::new))
    }
}

impl<E: Engine> VaapiEncoder<E> {
    pub(crate) fn with(settings: EncoderSettings, make: Make<E>) -> Result<Self, VideoError> {
        let config = vaapi::EncoderConfig {
            width: settings.width,
            height: settings.height,
            fps: settings.fps,
            bitrate_kbps: settings.bitrate_kbps.max(1),
        };
        let engine = make(config).map_err(codec_error)?;
        Ok(Self {
            engine,
            make,
            config,
        })
    }
}

impl<E: Engine> VideoEncoder for VaapiEncoder<E> {
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        let mut force = keyframe;
        if self.engine.size() != (frame.width, frame.height) {
            // A new size: a fresh encoder at the current bitrate, which starts on an IDR itself.
            self.config.width = frame.width;
            self.config.height = frame.height;
            self.engine = (self.make)(self.config).map_err(codec_error)?;
            force = false;
        }
        let out = self.engine.encode(frame, force).map_err(codec_error)?;
        if out.annexb.is_empty() {
            return Ok(None);
        }
        Ok(Some(EncodedVideo {
            data: out.annexb,
            keyframe: out.keyframe,
            timestamp_us,
        }))
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        let kbps = kbps.max(1);
        self.config.bitrate_kbps = kbps;
        self.engine.set_bitrate_kbps(kbps).map_err(codec_error)
    }
}

// ---------------------------------------------------------------- decoder

/// What the adapter needs from a GPU decoder (the real one is [`vaapi::Decoder`]; tests use a fake).
pub(crate) trait DecEngine: Send {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<vaapi::DecodedI420>, vaapi::Error>;
    fn next_frame(&mut self) -> Option<vaapi::DecodedI420>;
}

impl DecEngine for vaapi::Decoder {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<vaapi::DecodedI420>, vaapi::Error> {
        vaapi::Decoder::decode(self, annexb)
    }

    fn next_frame(&mut self) -> Option<vaapi::DecodedI420> {
        vaapi::Decoder::next_frame(self)
    }
}

fn decode_error(e: vaapi::Error) -> VideoError {
    match e {
        vaapi::Error::Unsupported(m) => VideoError::Unsupported(m),
        // The driver or libva failed: the GPU path is unusable, not the stream.
        e @ (vaapi::Error::Va { .. } | vaapi::Error::Unavailable(_)) => {
            VideoError::Gpu(e.to_string())
        }
        // A stream problem (gap, missing parameter set): the decoder resets and waits for an IDR.
        e => VideoError::Codec(e.to_string()),
    }
}

/// Packs the decoded planes (no row padding) into one I420 frame; the timestamp is the caller's.
fn packed(pic: vaapi::DecodedI420) -> Result<I420Frame, VideoError> {
    let mut data = pic.y;
    data.extend_from_slice(&pic.u);
    data.extend_from_slice(&pic.v);
    I420Frame::new(pic.width, pic.height, 0, data)
}

/// The VA-API decoder as a call video decoder.
///
/// One call returns one frame, so when the stream reorders and the decoder has several ready, the
/// older ones are dropped and the newest is shown: live video prefers the current picture, and
/// nothing queues up.
pub(crate) struct VaapiDecoder<D: DecEngine = vaapi::Decoder> {
    engine: D,
}

impl VaapiDecoder {
    /// Opens the GPU decoder; an error means VA-API cannot be used.
    pub(crate) fn new() -> Result<Self, VideoError> {
        Ok(Self::with(vaapi::Decoder::new().map_err(decode_error)?))
    }
}

impl<D: DecEngine> VaapiDecoder<D> {
    pub(crate) fn with(engine: D) -> Self {
        Self { engine }
    }
}

impl<D: DecEngine> VideoDecoder for VaapiDecoder<D> {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        let mut newest = self.engine.decode(annexb).map_err(decode_error)?;
        while let Some(next) = self.engine.next_frame() {
            newest = Some(next);
        }
        newest.map(packed).transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Calls(Mutex<Vec<String>>);

    struct Fake {
        size: (u32, u32),
        calls: Arc<Calls>,
        frames: u32,
        fail: bool,
    }

    impl Engine for Fake {
        fn encode(&mut self, _: &I420Frame, force: bool) -> Result<vaapi::Encoded, vaapi::Error> {
            self.calls
                .0
                .lock()
                .unwrap()
                .push(format!("encode force={force}"));
            if self.fail {
                return Err(vaapi::Error::Output("bad".into()));
            }
            let key = self.frames == 0 || force;
            self.frames += 1;
            Ok(vaapi::Encoded {
                annexb: vec![0, 0, 0, 1, if key { 0x65 } else { 0x41 }],
                keyframe: key,
            })
        }
        fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), vaapi::Error> {
            self.calls.0.lock().unwrap().push(format!("kbps {kbps}"));
            Ok(())
        }
        fn size(&self) -> (u32, u32) {
            self.size
        }
    }

    fn settings() -> EncoderSettings {
        EncoderSettings {
            width: 64,
            height: 36,
            fps: 15,
            bitrate_kbps: 600,
        }
    }

    fn adapter(calls: &Arc<Calls>, fail: bool) -> VaapiEncoder<Fake> {
        let calls = calls.clone();
        VaapiEncoder::with(
            settings(),
            Box::new(move |c| {
                calls.0.lock().unwrap().push(format!(
                    "new {}x{} {}kbps",
                    c.width, c.height, c.bitrate_kbps
                ));
                Ok(Fake {
                    size: (c.width, c.height),
                    calls: calls.clone(),
                    frames: 0,
                    fail,
                })
            }),
        )
        .unwrap()
    }

    fn take(calls: &Calls) -> Vec<String> {
        std::mem::take(&mut calls.0.lock().unwrap())
    }

    #[test]
    fn frames_carry_the_timestamp_and_the_keyframe_flag() {
        let calls = Arc::new(Calls::default());
        let mut e = adapter(&calls, false);
        let f = crate::video::test_pattern(64, 36, 0);
        let a = e.encode(&f, 11, false).unwrap().unwrap();
        assert!(a.keyframe);
        assert_eq!(a.timestamp_us, 11);
        let b = e.encode(&f, 22, false).unwrap().unwrap();
        assert!(!b.keyframe);
        let c = e.encode(&f, 33, true).unwrap().unwrap();
        assert!(c.keyframe);
        assert_eq!(
            take(&calls),
            [
                "new 64x36 600kbps",
                "encode force=false",
                "encode force=false",
                "encode force=true"
            ]
        );
    }

    #[test]
    fn a_new_size_makes_a_new_encoder_at_the_current_bitrate() {
        let calls = Arc::new(Calls::default());
        let mut e = adapter(&calls, false);
        e.set_bitrate_kbps(900).unwrap();
        take(&calls);
        let f = crate::video::test_pattern(128, 72, 0);
        let out = e.encode(&f, 0, true).unwrap().unwrap();
        assert!(out.keyframe);
        assert_eq!(take(&calls), ["new 128x72 900kbps", "encode force=false"]);
    }

    #[test]
    fn the_bitrate_is_forwarded_and_never_zero() {
        let calls = Arc::new(Calls::default());
        let mut e = adapter(&calls, false);
        take(&calls);
        e.set_bitrate_kbps(0).unwrap();
        assert_eq!(take(&calls), ["kbps 1"]);
    }

    #[test]
    fn an_encode_error_is_a_codec_error() {
        let calls = Arc::new(Calls::default());
        let mut e = adapter(&calls, true);
        let f = crate::video::test_pattern(64, 36, 0);
        assert!(matches!(e.encode(&f, 0, false), Err(VideoError::Codec(_))));
    }

    #[test]
    fn an_encoder_that_does_not_open_is_an_error() {
        let r = VaapiEncoder::<Fake>::with(
            settings(),
            Box::new(|_| Err(vaapi::Error::Unavailable("none".into()))),
        );
        assert!(matches!(r, Err(VideoError::Codec(_))));
    }

    // ------------------------------------------------------------ decoder

    /// One scripted `decode` answer: the frame it returns and the extras `next_frame` then yields.
    type Step = Result<(Option<vaapi::DecodedI420>, Vec<vaapi::DecodedI420>), vaapi::Error>;

    struct FakeDec {
        script: Vec<Step>,
        queued: Vec<vaapi::DecodedI420>,
    }

    impl DecEngine for FakeDec {
        fn decode(&mut self, _: &[u8]) -> Result<Option<vaapi::DecodedI420>, vaapi::Error> {
            let (first, rest) = self.script.remove(0)?;
            self.queued = rest;
            Ok(first)
        }
        fn next_frame(&mut self) -> Option<vaapi::DecodedI420> {
            (!self.queued.is_empty()).then(|| self.queued.remove(0))
        }
    }

    fn pic(w: u32, h: u32, luma: u8) -> vaapi::DecodedI420 {
        let (cw, ch) = ((w / 2) as usize, (h / 2) as usize);
        vaapi::DecodedI420 {
            width: w,
            height: h,
            y: vec![luma; (w * h) as usize],
            u: vec![1; cw * ch],
            v: vec![2; cw * ch],
        }
    }

    #[test]
    fn a_decoded_picture_becomes_a_packed_i420_frame() {
        let mut d = VaapiDecoder::with(FakeDec {
            script: vec![Ok((Some(pic(4, 2, 9)), vec![]))],
            queued: vec![],
        });
        let f = d.decode(&[0, 0, 0, 1]).unwrap().unwrap();
        assert_eq!((f.width, f.height), (4, 2));
        assert_eq!(f.data, [9, 9, 9, 9, 9, 9, 9, 9, 1, 1, 2, 2]);
    }

    #[test]
    fn nothing_decoded_is_none() {
        let mut d = VaapiDecoder::with(FakeDec {
            script: vec![Ok((None, vec![]))],
            queued: vec![],
        });
        assert!(d.decode(&[1]).unwrap().is_none());
    }

    #[test]
    fn queued_frames_are_drained_and_the_newest_is_returned() {
        let mut d = VaapiDecoder::with(FakeDec {
            script: vec![Ok((Some(pic(2, 2, 1)), vec![pic(2, 2, 2), pic(2, 2, 3)]))],
            queued: vec![],
        });
        let f = d.decode(&[1]).unwrap().unwrap();
        assert_eq!(f.data[0], 3);
        assert!(d.engine.next_frame().is_none(), "nothing stays queued");
    }

    #[test]
    fn a_decode_error_is_a_codec_error_and_unsupported_stays_unsupported() {
        let mut d = VaapiDecoder::with(FakeDec {
            script: vec![
                Err(vaapi::Error::Output("bad".into())),
                Err(vaapi::Error::Unsupported("interlaced".into())),
            ],
            queued: vec![],
        });
        assert!(matches!(d.decode(&[1]), Err(VideoError::Codec(_))));
        assert!(matches!(d.decode(&[1]), Err(VideoError::Unsupported(_))));
    }

    #[test]
    fn va_failures_are_gpu_faults_and_stream_errors_are_not() {
        let gpu = |e| matches!(decode_error(e), VideoError::Gpu(_));
        assert!(gpu(vaapi::Error::Va {
            call: "vaEndPicture",
            status: -1,
            message: "x".into()
        }));
        assert!(gpu(vaapi::Error::Unavailable("no".into())));
        assert!(!gpu(vaapi::Error::Output("frame_num gap".into())));
        assert!(matches!(
            decode_error(vaapi::Error::Unsupported("x".into())),
            VideoError::Unsupported(_)
        ));
    }

    #[test]
    fn packing_keeps_the_luma_allocation_when_there_is_room() {
        let mut p = pic(4, 2, 9);
        p.y.reserve(4);
        let ptr = p.y.as_ptr();
        assert_eq!(packed(p).unwrap().data.as_ptr(), ptr);
    }

    #[test]
    fn a_malformed_picture_is_an_error() {
        let mut bad = pic(4, 2, 0);
        bad.u.pop();
        let mut d = VaapiDecoder::with(FakeDec {
            script: vec![Ok((Some(bad), vec![]))],
            queued: vec![],
        });
        assert!(d.decode(&[1]).is_err());
    }
}

//! H.264 encode on the graphics card through VA-API (Linux), over the `vaapi` crate.
//!
//! Matches the OpenH264 adapter: a frame of a new size makes a new encoder (which starts on an
//! IDR), `keyframe` forces an IDR, the bitrate can change at any time and the capture timestamp
//! is passed through. Used on one video thread.

use super::VideoError;
use super::codec::{EncodedVideo, EncoderSettings, VideoEncoder};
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
}

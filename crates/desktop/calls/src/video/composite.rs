//! Linux codecs made of two backends: an encoder and a decoder that prefer the GPU (VA-API) and
//! fall back to a second backend (OpenH264) when it is there.
//!
//! The choice is plain logic over constructors, so it is tested without a GPU. Everything runs on
//! the video thread that owns the encoder or decoder; nothing here polls or keeps a timer.

use std::sync::Arc;

use super::VideoError;
use super::codec::{EncodedVideo, EncoderSettings, VideoCodecs, VideoDecoder, VideoEncoder};
use super::frame::I420Frame;

/// Builds the preferred encoder for one stream.
pub(crate) type EncoderMaker =
    Arc<dyn Fn(EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> + Send + Sync>;

/// Builds the preferred decoder for one stream.
pub(crate) type DecoderMaker =
    Arc<dyn Fn() -> Result<Box<dyn VideoDecoder>, VideoError> + Send + Sync>;

/// The preferred encoder and decoder (when the machine has them) and the backend to fall back to.
pub(crate) struct CompositeCodecs {
    /// What the preferred codecs are called in the log, for example "VA-API (Intel iHD driver)".
    pub primary_label: String,
    pub primary: Option<EncoderMaker>,
    pub decoder_primary: Option<DecoderMaker>,
    /// The encoder fallback; `None` when OpenH264 is not available.
    pub fallback: Option<Arc<dyn VideoCodecs>>,
    /// The decoder fallback; `None` when OpenH264 is not available.
    pub decoder: Option<Arc<dyn VideoCodecs>>,
}

/// Which of the preferred codecs a machine uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub gpu_encode: bool,
    pub gpu_decode: bool,
}

/// What the probe and the OpenH264 library allow. Video needs an encoder and a decoder, each from
/// the GPU or from OpenH264; `None` when either is missing.
pub(crate) fn plan(gpu_encode: bool, gpu_decode: bool, openh264: bool) -> Option<Plan> {
    ((gpu_encode || openh264) && (gpu_decode || openh264)).then_some(Plan {
        gpu_encode,
        gpu_decode,
    })
}

/// The preferred encoder for what the probe found: `None` when the machine cannot encode on the
/// GPU, else `make` with a log label naming the driver.
pub(crate) fn primary_for(
    can_encode: bool,
    driver: Option<&str>,
    make: EncoderMaker,
) -> (String, Option<EncoderMaker>) {
    let label = format!("VA-API ({})", driver.unwrap_or("unknown driver"));
    (label, can_encode.then_some(make))
}

impl VideoCodecs for CompositeCodecs {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        if let Some(primary) = &self.primary {
            match primary(settings) {
                Ok(encoder) => {
                    tracing::info!("video encoder: {}", self.primary_label);
                    return Ok(Box::new(FallbackEncoder {
                        active: encoder,
                        fallback: self.fallback.clone(),
                        settings,
                        label: self.primary_label.clone(),
                    }));
                }
                Err(e) if self.fallback.is_some() => {
                    tracing::warn!("{} did not start ({e}), using OpenH264", self.primary_label);
                }
                Err(e) => return Err(e),
            }
        }
        let fallback = self
            .fallback
            .as_ref()
            .ok_or_else(|| VideoError::Unsupported("no H.264 encoder".into()))?;
        tracing::info!("video encoder: OpenH264");
        fallback.encoder(settings)
    }

    fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
        if let Some(primary) = &self.decoder_primary {
            match primary() {
                Ok(decoder) => {
                    tracing::info!("video decoder: {}", self.primary_label);
                    return Ok(Box::new(FallbackDecoder {
                        active: decoder,
                        fallback: self.decoder.clone(),
                        label: self.primary_label.clone(),
                    }));
                }
                Err(e) if self.decoder.is_some() => {
                    tracing::warn!("{} did not start ({e}), using OpenH264", self.primary_label);
                }
                Err(e) => return Err(e),
            }
        }
        let fallback = self
            .decoder
            .as_ref()
            .ok_or_else(|| VideoError::Unsupported("no H.264 decoder".into()))?;
        tracing::info!("video decoder: OpenH264");
        fallback.decoder()
    }
}

/// Encodes with the preferred encoder until one call fails, then switches for good.
struct FallbackEncoder {
    active: Box<dyn VideoEncoder>,
    /// `None` once switched, or when there is nothing to switch to.
    fallback: Option<Arc<dyn VideoCodecs>>,
    /// The settings with the latest bitrate.
    settings: EncoderSettings,
    label: String,
}

impl VideoEncoder for FallbackEncoder {
    fn encode(
        &mut self,
        frame: &I420Frame,
        timestamp_us: u64,
        keyframe: bool,
    ) -> Result<Option<EncodedVideo>, VideoError> {
        let error = match self.active.encode(frame, timestamp_us, keyframe) {
            Ok(encoded) => return Ok(encoded),
            Err(e) => e,
        };
        let Some(codecs) = self.fallback.take() else {
            return Err(error);
        };
        tracing::warn!("{} failed ({error}), switching to OpenH264", self.label);
        self.active = codecs.encoder(self.settings)?;
        // The receiver has nothing from the new encoder yet: start on an IDR.
        self.active.encode(frame, timestamp_us, true)
    }

    fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
        self.settings.bitrate_kbps = kbps;
        self.active.set_bitrate_kbps(kbps)
    }
}

/// Decodes with the preferred decoder until one call fails, then switches for good. The frame
/// that failed goes to the new decoder, which waits for the next IDR on its own.
struct FallbackDecoder {
    active: Box<dyn VideoDecoder>,
    /// `None` once switched, or when there is nothing to switch to.
    fallback: Option<Arc<dyn VideoCodecs>>,
    label: String,
}

impl VideoDecoder for FallbackDecoder {
    fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
        let error = match self.active.decode(annexb) {
            Ok(frame) => return Ok(frame),
            Err(e) => e,
        };
        let Some(codecs) = self.fallback.take() else {
            return Err(error);
        };
        tracing::warn!("{} failed ({error}), switching to OpenH264", self.label);
        self.active = codecs.decoder()?;
        self.active.decode(annexb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Log(Mutex<Vec<String>>);
    impl Log {
        fn push(&self, s: impl Into<String>) {
            self.0.lock().unwrap().push(s.into());
        }
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    /// An encoder that tags its output with `name` and fails when told to.
    struct Tagged {
        name: &'static str,
        log: Arc<Log>,
        fail: bool,
    }
    impl VideoEncoder for Tagged {
        fn encode(
            &mut self,
            _: &I420Frame,
            timestamp_us: u64,
            keyframe: bool,
        ) -> Result<Option<EncodedVideo>, VideoError> {
            self.log
                .push(format!("{} encode key={keyframe}", self.name));
            if self.fail {
                return Err(VideoError::Codec("boom".into()));
            }
            Ok(Some(EncodedVideo {
                data: self.name.as_bytes().to_vec(),
                keyframe,
                timestamp_us,
            }))
        }
        fn set_bitrate_kbps(&mut self, kbps: u32) -> Result<(), VideoError> {
            self.log.push(format!("{} kbps={kbps}", self.name));
            Ok(())
        }
    }

    struct Backend {
        name: &'static str,
        log: Arc<Log>,
        fail_encode: bool,
        fail_create: bool,
    }
    impl VideoCodecs for Backend {
        fn encoder(&self, s: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
            self.log
                .push(format!("{} create kbps={}", self.name, s.bitrate_kbps));
            if self.fail_create {
                return Err(VideoError::Codec("no".into()));
            }
            Ok(Box::new(Tagged {
                name: self.name,
                log: self.log.clone(),
                fail: self.fail_encode,
            }))
        }
        fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
            self.log.push(format!("{} decoder", self.name));
            super::super::FakeCodecs.decoder()
        }
    }

    fn backend(name: &'static str, log: &Arc<Log>, fail_encode: bool) -> Arc<Backend> {
        Arc::new(Backend {
            name,
            log: log.clone(),
            fail_encode,
            fail_create: false,
        })
    }

    fn maker(gpu: Arc<Backend>) -> EncoderMaker {
        Arc::new(move |s| gpu.encoder(s))
    }

    fn settings() -> EncoderSettings {
        EncoderSettings {
            width: 64,
            height: 36,
            fps: 15,
            bitrate_kbps: 600,
        }
    }

    fn composite(
        log: &Arc<Log>,
        primary: Option<EncoderMaker>,
        fallback: Arc<Backend>,
    ) -> CompositeCodecs {
        CompositeCodecs {
            primary_label: "VA-API (test driver)".into(),
            primary,
            fallback: Some(fallback.clone()),
            decoder_primary: None,
            decoder: Some(fallback),
        }
        .tap(|_| log.push("built"))
    }

    trait Tap: Sized {
        fn tap(self, f: impl FnOnce(&Self)) -> Self {
            f(&self);
            self
        }
    }
    impl Tap for CompositeCodecs {}

    fn frame() -> I420Frame {
        crate::video::test_pattern(64, 36, 0)
    }

    #[test]
    fn the_preferred_encoder_is_used_when_it_starts() {
        let log = Arc::new(Log::default());
        let codecs = composite(
            &log,
            Some(maker(backend("gpu", &log, false))),
            backend("cpu", &log, false),
        );
        log.take();
        let mut encoder = codecs.encoder(settings()).unwrap();
        let out = encoder.encode(&frame(), 7, true).unwrap().unwrap();
        assert_eq!(out.data, b"gpu");
        assert_eq!(out.timestamp_us, 7);
        assert_eq!(log.take(), ["gpu create kbps=600", "gpu encode key=true"]);
    }

    #[test]
    fn without_a_preferred_encoder_the_fallback_is_used() {
        let log = Arc::new(Log::default());
        let codecs = composite(&log, None, backend("cpu", &log, false));
        log.take();
        let mut encoder = codecs.encoder(settings()).unwrap();
        assert_eq!(
            encoder.encode(&frame(), 0, true).unwrap().unwrap().data,
            b"cpu"
        );
        assert_eq!(log.take(), ["cpu create kbps=600", "cpu encode key=true"]);
    }

    #[test]
    fn a_preferred_encoder_that_does_not_start_falls_back_at_once() {
        let log = Arc::new(Log::default());
        let gpu = Arc::new(Backend {
            name: "gpu",
            log: log.clone(),
            fail_encode: false,
            fail_create: true,
        });
        let codecs = composite(&log, Some(maker(gpu)), backend("cpu", &log, false));
        log.take();
        let mut encoder = codecs.encoder(settings()).unwrap();
        assert_eq!(
            encoder.encode(&frame(), 0, false).unwrap().unwrap().data,
            b"cpu"
        );
        assert_eq!(
            log.take(),
            [
                "gpu create kbps=600",
                "cpu create kbps=600",
                "cpu encode key=false"
            ]
        );
    }

    #[test]
    fn a_failed_encode_switches_to_the_fallback_with_a_keyframe_and_stays() {
        let log = Arc::new(Log::default());
        let codecs = composite(
            &log,
            Some(maker(backend("gpu", &log, true))),
            backend("cpu", &log, false),
        );
        let mut encoder = codecs.encoder(settings()).unwrap();
        encoder.set_bitrate_kbps(900).unwrap();
        log.take();
        // A delta fails on the GPU: the same frame is encoded by the fallback as a keyframe.
        let out = encoder.encode(&frame(), 5, false).unwrap().unwrap();
        assert_eq!((out.data.as_slice(), out.keyframe), (&b"cpu"[..], true));
        assert_eq!(
            log.take(),
            [
                "gpu encode key=false",
                "cpu create kbps=900",
                "cpu encode key=true"
            ]
        );
        // The GPU is not tried again.
        let out = encoder.encode(&frame(), 6, false).unwrap().unwrap();
        assert_eq!((out.data.as_slice(), out.keyframe), (&b"cpu"[..], false));
        assert_eq!(log.take(), ["cpu encode key=false"]);
    }

    #[test]
    fn a_failing_fallback_reports_its_error() {
        let log = Arc::new(Log::default());
        let codecs = composite(&log, None, backend("cpu", &log, true));
        let mut encoder = codecs.encoder(settings()).unwrap();
        assert!(encoder.encode(&frame(), 0, true).is_err());
    }

    #[test]
    fn a_missing_fallback_after_a_gpu_failure_is_an_error() {
        let log = Arc::new(Log::default());
        let fallback = Arc::new(Backend {
            name: "cpu",
            log: log.clone(),
            fail_encode: false,
            fail_create: true,
        });
        let mut encoder = FallbackEncoder {
            active: Box::new(Tagged {
                name: "gpu",
                log: log.clone(),
                fail: true,
            }),
            fallback: Some(fallback),
            settings: settings(),
            label: "gpu".into(),
        };
        assert!(encoder.encode(&frame(), 0, true).is_err());
    }

    #[test]
    fn the_probe_decides_whether_there_is_a_preferred_encoder() {
        let log = Arc::new(Log::default());
        let make = maker(backend("gpu", &log, false));
        let (label, none) = primary_for(false, Some("Intel iHD"), make.clone());
        assert!(none.is_none());
        assert_eq!(label, "VA-API (Intel iHD)");
        let (label, some) = primary_for(true, None, make);
        assert!(some.is_some());
        assert_eq!(label, "VA-API (unknown driver)");
    }

    /// A decoder that tags its output frame's timestamp with `tag` and fails when told to.
    struct TaggedDecoder {
        name: &'static str,
        tag: u64,
        log: Arc<Log>,
        fail: bool,
    }
    impl VideoDecoder for TaggedDecoder {
        fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
            self.log
                .push(format!("{} decode {}", self.name, annexb.len()));
            if self.fail {
                return Err(VideoError::Codec("boom".into()));
            }
            Ok(Some(I420Frame::new(2, 2, self.tag, vec![0; 6])?))
        }
    }

    struct DecBackend {
        log: Arc<Log>,
    }
    impl VideoCodecs for DecBackend {
        fn encoder(&self, _: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
            Err(VideoError::Unsupported("no".into()))
        }
        fn decoder(&self) -> Result<Box<dyn VideoDecoder>, VideoError> {
            self.log.push("cpu decoder");
            Ok(Box::new(TaggedDecoder {
                name: "cpu",
                tag: 2,
                log: self.log.clone(),
                fail: false,
            }))
        }
    }

    fn dec_maker(log: &Arc<Log>, fail_decode: bool, fail_open: bool) -> DecoderMaker {
        let log = log.clone();
        Arc::new(move || {
            log.push("gpu decoder");
            if fail_open {
                return Err(VideoError::Codec("no".into()));
            }
            Ok(Box::new(TaggedDecoder {
                name: "gpu",
                tag: 1,
                log: log.clone(),
                fail: fail_decode,
            }))
        })
    }

    fn dec_composite(
        log: &Arc<Log>,
        primary: Option<DecoderMaker>,
        with_fallback: bool,
    ) -> CompositeCodecs {
        CompositeCodecs {
            primary_label: "VA-API (test driver)".into(),
            primary: None,
            fallback: None,
            decoder_primary: primary,
            decoder: with_fallback
                .then(|| Arc::new(DecBackend { log: log.clone() }) as Arc<dyn VideoCodecs>),
        }
    }

    #[test]
    fn the_gpu_decoder_is_used_when_it_opens() {
        let log = Arc::new(Log::default());
        let codecs = dec_composite(&log, Some(dec_maker(&log, false, false)), true);
        let mut d = codecs.decoder().unwrap();
        assert_eq!(d.decode(&[1, 2]).unwrap().unwrap().timestamp_us, 1);
        assert_eq!(log.take(), ["gpu decoder", "gpu decode 2"]);
    }

    #[test]
    fn without_a_gpu_decoder_the_fallback_decodes() {
        let log = Arc::new(Log::default());
        let codecs = dec_composite(&log, None, true);
        let mut d = codecs.decoder().unwrap();
        assert_eq!(d.decode(&[1]).unwrap().unwrap().timestamp_us, 2);
        assert_eq!(log.take(), ["cpu decoder", "cpu decode 1"]);
    }

    #[test]
    fn a_gpu_decoder_that_does_not_open_falls_back_at_once() {
        let log = Arc::new(Log::default());
        let codecs = dec_composite(&log, Some(dec_maker(&log, false, true)), true);
        let mut d = codecs.decoder().unwrap();
        assert_eq!(d.decode(&[1]).unwrap().unwrap().timestamp_us, 2);
        assert_eq!(log.take(), ["gpu decoder", "cpu decoder", "cpu decode 1"]);
    }

    #[test]
    fn a_failed_decode_hands_the_same_frame_to_the_fallback_for_good() {
        let log = Arc::new(Log::default());
        let codecs = dec_composite(&log, Some(dec_maker(&log, true, false)), true);
        let mut d = codecs.decoder().unwrap();
        log.take();
        assert_eq!(d.decode(&[9, 9, 9]).unwrap().unwrap().timestamp_us, 2);
        assert_eq!(log.take(), ["gpu decode 3", "cpu decoder", "cpu decode 3"]);
        assert_eq!(d.decode(&[7]).unwrap().unwrap().timestamp_us, 2);
        assert_eq!(log.take(), ["cpu decode 1"]);
    }

    #[test]
    fn a_failed_decode_without_a_fallback_is_the_error() {
        let log = Arc::new(Log::default());
        let codecs = dec_composite(&log, Some(dec_maker(&log, true, false)), false);
        let mut d = codecs.decoder().unwrap();
        assert!(d.decode(&[1]).is_err());
        // Still the GPU decoder: it is tried again, no switch happened.
        assert!(d.decode(&[1]).is_err());
        assert_eq!(log.take(), ["gpu decoder", "gpu decode 1", "gpu decode 1"]);
    }

    #[test]
    fn no_decoder_at_all_is_an_error() {
        let log = Arc::new(Log::default());
        assert!(dec_composite(&log, None, false).decoder().is_err());
        assert!(
            dec_composite(&log, Some(dec_maker(&log, false, true)), false)
                .decoder()
                .is_err()
        );
    }

    #[test]
    fn the_plan_needs_an_encoder_and_a_decoder_from_the_gpu_or_openh264() {
        // (gpu encode, gpu decode, openh264) -> Some((gpu encoder, gpu decoder)) or None.
        let cases = [
            (false, false, false, None),
            (true, false, false, None),
            (false, true, false, None),
            (true, true, false, Some((true, true))),
            (false, false, true, Some((false, false))),
            (true, false, true, Some((true, false))),
            (false, true, true, Some((false, true))),
            (true, true, true, Some((true, true))),
        ];
        for (encode, decode, openh264, want) in cases {
            let got = plan(encode, decode, openh264).map(|p| (p.gpu_encode, p.gpu_decode));
            assert_eq!(
                got, want,
                "encode={encode} decode={decode} openh264={openh264}"
            );
        }
    }
}

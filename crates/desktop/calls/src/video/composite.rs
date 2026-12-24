//! Linux codecs made of two backends: an encoder and a decoder that prefer the GPU (VA-API) and
//! fall back to a second backend (OpenH264) when it is there.
//!
//! The choice is plain logic over constructors, so it is tested without a GPU. The GPU probe
//! (a library load, a render node, a driver) runs lazily on the first `encoder()` or `decoder()`,
//! which are called on the video threads, never where the codecs are built. Nothing here polls or
//! keeps a timer.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use super::VideoError;
use super::codec::{EncodedVideo, EncoderSettings, VideoCodecs, VideoDecoder, VideoEncoder};
use super::frame::I420Frame;

/// Builds the preferred encoder for one stream.
pub(crate) type EncoderMaker =
    Arc<dyn Fn(EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> + Send + Sync>;

/// Builds the preferred decoder for one stream.
pub(crate) type DecoderMaker =
    Arc<dyn Fn() -> Result<Box<dyn VideoDecoder>, VideoError> + Send + Sync>;

/// What the GPU probe found: the preferred codecs the machine has.
pub(crate) struct GpuPath {
    /// What the preferred codecs are called in the log, for example "VA-API (Intel iHD driver)".
    pub label: String,
    pub encoder: Option<EncoderMaker>,
    pub decoder: Option<DecoderMaker>,
}

/// Runs the GPU probe.
pub(crate) type Probe = Box<dyn Fn() -> GpuPath + Send + Sync>;

/// The preferred encoder and decoder (when the machine has them, found by a probe that runs on
/// first use) and the backends to fall back to.
pub(crate) struct CompositeCodecs {
    probe: Probe,
    /// The probe's answer, kept for this value's life (one call join) and no longer.
    gpu: OnceLock<GpuPath>,
    /// Set after the GPU encoder failed to open once: no later stream tries it again.
    encoder_dead: AtomicBool,
    /// Likewise for the GPU decoder.
    decoder_dead: AtomicBool,
    /// The encoder fallback; `None` when OpenH264 is not available.
    fallback: Option<Arc<dyn VideoCodecs>>,
    /// The decoder fallback; `None` when OpenH264 is not available.
    decoder: Option<Arc<dyn VideoCodecs>>,
}

/// Is there something that can encode and decode? Video needs both; each comes from the GPU or
/// from OpenH264. `libva` is whether libva can be loaded (the GPU may still turn out unable).
/// `false` when OpenH264 is missing and there is no libva to even try.
pub(crate) fn offered(openh264: bool, libva: bool) -> bool {
    openh264 || libva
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

impl CompositeCodecs {
    pub(crate) fn new(
        probe: Probe,
        fallback: Option<Arc<dyn VideoCodecs>>,
        decoder: Option<Arc<dyn VideoCodecs>>,
    ) -> Self {
        Self {
            probe,
            gpu: OnceLock::new(),
            encoder_dead: AtomicBool::new(false),
            decoder_dead: AtomicBool::new(false),
            fallback,
            decoder,
        }
    }

    /// The probe's answer; the probe runs on the first call, on the calling (video) thread.
    fn gpu(&self) -> &GpuPath {
        self.gpu.get_or_init(|| {
            let path = (self.probe)();
            if path.encoder.is_none()
                && path.decoder.is_none()
                && self.fallback.is_none()
                && self.decoder.is_none()
            {
                tracing::info!("no H.264 encoder and decoder: calls stay audio only");
            }
            path
        })
    }
}

impl VideoCodecs for CompositeCodecs {
    fn encoder(&self, settings: EncoderSettings) -> Result<Box<dyn VideoEncoder>, VideoError> {
        let gpu = self.gpu();
        if let Some(primary) = gpu
            .encoder
            .as_ref()
            .filter(|_| !self.encoder_dead.load(Ordering::Relaxed))
        {
            match primary(settings) {
                Ok(encoder) => {
                    tracing::info!("video encoder: {}", gpu.label);
                    return Ok(Box::new(FallbackEncoder {
                        active: encoder,
                        fallback: self.fallback.clone(),
                        settings,
                        label: gpu.label.clone(),
                    }));
                }
                Err(e) => {
                    // Once per call: later streams skip the GPU (and its driver load) at once.
                    if !self.encoder_dead.swap(true, Ordering::Relaxed) {
                        tracing::warn!("{} encoder did not start ({e})", gpu.label);
                    }
                    if self.fallback.is_none() {
                        return Err(e);
                    }
                }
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
        let gpu = self.gpu();
        if let Some(primary) = gpu
            .decoder
            .as_ref()
            .filter(|_| !self.decoder_dead.load(Ordering::Relaxed))
        {
            match primary() {
                Ok(decoder) => {
                    tracing::info!("video decoder: {}", gpu.label);
                    return Ok(Box::new(FallbackDecoder {
                        active: decoder,
                        fallback: self.decoder.clone(),
                        label: gpu.label.clone(),
                    }));
                }
                Err(e) => {
                    // The receiver asks for a decoder at every frame of a new stream: do not load
                    // the driver again and again.
                    if !self.decoder_dead.swap(true, Ordering::Relaxed) {
                        tracing::warn!("{} decoder did not start ({e})", gpu.label);
                    }
                    if self.decoder.is_none() {
                        return Err(e);
                    }
                }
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

/// Is this a failure of the GPU decoder itself (libva call, driver gone, a stream it cannot do)
/// rather than of the stream?
fn is_gpu_fault(error: &VideoError) -> bool {
    matches!(error, VideoError::Gpu(_) | VideoError::Unsupported(_))
}

/// Decodes with the preferred decoder until it fails in itself (see `is_gpu_fault`), then
/// switches for good. The frame that failed goes to the new decoder, which waits for the next
/// IDR on its own. A stream error is returned as it is and the GPU decoder stays.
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
        // A damaged or out of order stream (a missing parameter set, a gap, a change without an
        // IDR) is not the GPU's fault: the VA decoder resets and waits for the next IDR itself.
        if !is_gpu_fault(&error) {
            return Err(error);
        }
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
    use std::sync::atomic::Ordering;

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
        _log: &Arc<Log>,
        primary: Option<EncoderMaker>,
        fallback: Arc<Backend>,
    ) -> CompositeCodecs {
        CompositeCodecs::new(
            Box::new(move || GpuPath {
                label: "VA-API (test driver)".into(),
                encoder: primary.clone(),
                decoder: None,
            }),
            Some(fallback.clone()),
            Some(fallback),
        )
    }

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
        /// A stream error (the GPU is fine) to answer with instead of a frame.
        stream_error: Option<String>,
    }
    impl VideoDecoder for TaggedDecoder {
        fn decode(&mut self, annexb: &[u8]) -> Result<Option<I420Frame>, VideoError> {
            self.log
                .push(format!("{} decode {}", self.name, annexb.len()));
            if self.fail {
                return Err(VideoError::Gpu("boom".into()));
            }
            if let Some(stream_error) = &self.stream_error {
                return Err(VideoError::Codec(stream_error.clone()));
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
                stream_error: None,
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
                stream_error: None,
            }))
        })
    }

    fn dec_composite(
        log: &Arc<Log>,
        primary: Option<DecoderMaker>,
        with_fallback: bool,
    ) -> CompositeCodecs {
        CompositeCodecs::new(
            Box::new(move || GpuPath {
                label: "VA-API (test driver)".into(),
                encoder: None,
                decoder: primary.clone(),
            }),
            None,
            with_fallback
                .then(|| Arc::new(DecBackend { log: log.clone() }) as Arc<dyn VideoCodecs>),
        )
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
    fn video_is_offered_with_openh264_or_a_loadable_libva() {
        assert!(!offered(false, false));
        assert!(offered(true, false));
        assert!(offered(false, true));
        assert!(offered(true, true));
    }

    /// A probe that counts how often it runs and yields the given makers.
    fn counting_probe(
        runs: &Arc<std::sync::atomic::AtomicUsize>,
        encoder: Option<EncoderMaker>,
        decoder: Option<DecoderMaker>,
    ) -> Probe {
        let runs = runs.clone();
        Box::new(move || {
            runs.fetch_add(1, Ordering::SeqCst);
            GpuPath {
                label: "VA-API (counted)".into(),
                encoder: encoder.clone(),
                decoder: decoder.clone(),
            }
        })
    }

    #[test]
    fn the_probe_runs_on_first_use_only_and_once_per_codecs() {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let log = Arc::new(Log::default());
        let codecs = CompositeCodecs::new(
            counting_probe(&runs, None, Some(dec_maker(&log, false, false))),
            None,
            None,
        );
        assert_eq!(runs.load(Ordering::SeqCst), 0, "building probes nothing");
        assert!(codecs.encoder(settings()).is_err());
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        codecs.decoder().unwrap();
        codecs.decoder().unwrap();
        assert_eq!(runs.load(Ordering::SeqCst), 1);
        // A second join builds new codecs and probes again: nothing is kept across calls.
        let other = CompositeCodecs::new(counting_probe(&runs, None, None), None, None);
        assert!(other.decoder().is_err());
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn no_gpu_path_and_no_fallback_is_an_error_every_time_without_probing_again() {
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let codecs = CompositeCodecs::new(counting_probe(&runs, None, None), None, None);
        for _ in 0..3 {
            assert!(matches!(
                codecs.encoder(settings()),
                Err(VideoError::Unsupported(_))
            ));
            assert!(matches!(codecs.decoder(), Err(VideoError::Unsupported(_))));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_gpu_decoder_that_fails_to_open_is_tried_once_without_a_fallback() {
        let log = Arc::new(Log::default());
        let codecs = dec_composite(&log, Some(dec_maker(&log, false, true)), false);
        for _ in 0..5 {
            assert!(codecs.decoder().is_err());
        }
        assert_eq!(
            log.take(),
            ["gpu decoder"],
            "one driver load, not one per frame"
        );
    }

    #[test]
    fn a_gpu_encoder_that_fails_to_open_is_tried_once_without_a_fallback() {
        let log = Arc::new(Log::default());
        let gpu = Arc::new(Backend {
            name: "gpu",
            log: log.clone(),
            fail_encode: false,
            fail_create: true,
        });
        let codecs = CompositeCodecs::new(
            Box::new(move || GpuPath {
                label: "VA-API (test driver)".into(),
                encoder: Some(maker(gpu.clone())),
                decoder: None,
            }),
            None,
            None,
        );
        for _ in 0..5 {
            assert!(codecs.encoder(settings()).is_err());
        }
        assert_eq!(log.take(), ["gpu create kbps=600"]);
    }

    #[test]
    fn once_the_gpu_decoder_is_dead_later_streams_go_to_the_fallback() {
        let log = Arc::new(Log::default());
        let codecs = dec_composite(&log, Some(dec_maker(&log, false, true)), true);
        codecs.decoder().unwrap();
        codecs.decoder().unwrap();
        assert_eq!(
            log.take(),
            ["gpu decoder", "cpu decoder", "cpu decoder"],
            "the GPU is opened once"
        );
    }

    #[test]
    fn a_stream_error_does_not_switch_the_decoder() {
        let log = Arc::new(Log::default());
        let mut d = FallbackDecoder {
            active: Box::new(TaggedDecoder {
                name: "gpu",
                tag: 1,
                log: log.clone(),
                fail: false,
                stream_error: Some("frame_num gap".into()),
            }),
            fallback: Some(Arc::new(DecBackend { log: log.clone() })),
            label: "gpu".into(),
        };
        assert!(matches!(d.decode(&[1]), Err(VideoError::Codec(_))));
        assert!(matches!(d.decode(&[1]), Err(VideoError::Codec(_))));
        assert_eq!(log.take(), ["gpu decode 1", "gpu decode 1"]);
        assert!(
            d.fallback.is_some(),
            "still able to switch on a real GPU fault"
        );
    }

    #[test]
    fn an_unsupported_stream_switches_to_the_fallback() {
        assert!(is_gpu_fault(&VideoError::Unsupported("interlaced".into())));
        assert!(is_gpu_fault(&VideoError::Gpu("vaEndPicture".into())));
        assert!(!is_gpu_fault(&VideoError::Codec("frame_num gap".into())));
    }
}

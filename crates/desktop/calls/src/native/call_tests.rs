//! End-to-end tests of [`NativeCall`] without devices or the network: a fake
//! signalling server replays the real frame codec, and a second in-process
//! `str0m` peer plays the audio host (ICE-lite). Fake devices feed and
//! collect a steady tone.

use super::call::{CallEvent, CallEvents, Devices, NativeCall, RemoteVideo};
use super::pipeline::{
    AudioSink, AudioSource, CaptureTx, PipelineError, PlayoutTx, SINK_TARGET_SAMPLES, SinkFactory,
    SourceFactory,
};
use super::{FRAME_SAMPLES, FrameDecoder, FrameEncoder};
use crate::frames::{LocalVideoState, TileKey, VideoKind};
use crate::video::{FakeCodecs, VideoCodecs, VideoError, VideoInput};
use chime_signal::proto::sdk_signal_frame::Type;
use chime_signal::proto::{
    SdkAudioStatusFrame, SdkAudioStreamIdInfo, SdkAudioStreamIdInfoFrame, SdkDataMessageFrame,
    SdkDataMessagePayload, SdkErrorFrame, SdkIndexFrame, SdkJoinAckFrame, SdkSignalFrame,
    SdkStreamDescriptor, SdkStreamMediaType, SdkStreamServiceType, SdkSubscribeAckFrame,
    SdkTrackMapping,
};
use chime_signal::{decode, encode};
use domain::{MediaCapability, NativeCallJoin, SecretText};
use futures::{SinkExt, StreamExt};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use str0m::change::SdpOffer;
use str0m::media::{Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event as RtcEvent, Input as RtcInput, Output as RtcOutput, Rtc};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

/// Deadline for something that has to arrive over the fake network and the
/// media threads (10 s is plenty on an idle machine).
const WAIT: Duration = Duration::from_secs(10);

/// Deadline for a condition that needs real-time audio to flow (the fake
/// microphone and speaker each move a 20 ms frame every 20 ms). A shared CI
/// runner can be loaded for seconds at a time, so the frames arrive late; the
/// condition is still the condition, only the wait for it is longer.
const MEDIA_WAIT: Duration = Duration::from_secs(60);

/// The tone both sides send: exactly 9 cycles in a 20 ms frame. A media thread
/// that cannot keep up drops captured audio, whole frames at a time once its
/// ring is full. With 440 Hz (8.8 cycles) each lost frame was a phase jump, and
/// enough of them moved the measured frequency by more than the tolerance; with
/// whole cycles the tone goes on as if nothing was lost.
const TONE_HZ: f32 = 450.0;

/// How much of the sound one frequency measurement covers.
const TONE_WINDOW: usize = 8 * FRAME_SAMPLES;

fn sine(hz: f32, start: usize, n: usize) -> Vec<f32> {
    (start..start + n)
        .map(|i| 0.3 * (2.0 * std::f32::consts::PI * hz * i as f32 / 48_000.0).sin())
        .collect()
}

fn tone(start: usize, n: usize) -> Vec<f32> {
    sine(TONE_HZ, start, n)
}

fn dominant_hz(pcm: &[f32]) -> f32 {
    let zc = pcm.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    zc as f32 / (pcm.len() as f32 / 48_000.0)
}

fn rms(pcm: &[f32]) -> f32 {
    (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len().max(1) as f32).sqrt()
}

/// How much of the energy of `pcm` is at `hz`, from 0 to 1.
fn share_at(hz: f32, pcm: &[f32]) -> f32 {
    let (mut re, mut im, mut energy) = (0.0f64, 0.0f64, 0.0f64);
    for (i, s) in pcm.iter().enumerate() {
        let (sin, cos) = (std::f64::consts::TAU * f64::from(hz) * i as f64 / 48_000.0).sin_cos();
        let s = f64::from(*s);
        re += s * cos;
        im += s * sin;
        energy += s * s;
    }
    if energy == 0.0 {
        return 0.0;
    }
    (2.0 * (re * re + im * im) / (pcm.len() as f64 * energy)) as f32
}

/// Whether some window of `pcm` is the tone, louder than `min_rms`. Counting
/// cycles is not enough: another tone cut up by lost frames can count the same,
/// so most of the energy must be at [`TONE_HZ`] too. The error says what was
/// heard instead, window by window.
fn find_tone(pcm: &[f32], min_rms: f32) -> Result<(), String> {
    let heard: Vec<(f32, f32, f32)> = pcm
        .as_chunks::<TONE_WINDOW>()
        .0
        .iter()
        .map(|w| (dominant_hz(w), rms(w), share_at(TONE_HZ, w)))
        .collect();
    if heard
        .iter()
        .any(|(hz, rms, share)| *rms > min_rms && (hz - TONE_HZ).abs() < 20.0 && *share > 0.5)
    {
        return Ok(());
    }
    let heard: Vec<String> = heard
        .iter()
        .map(|(hz, rms, share)| {
            let percent = share * 100.0;
            format!("{hz:.0} Hz (rms {rms:.3}, {percent:.0}% at {TONE_HZ} Hz)")
        })
        .collect();
    Err(format!(
        "no {TONE_HZ} Hz tone over rms {min_rms}, heard [{}]",
        heard.join(", ")
    ))
}

/// Collects the sound `more` returns until the tone is in it.
async fn wait_for_tone(what: &str, min_rms: f32, mut more: impl FnMut() -> Vec<f32>) {
    let end = Instant::now() + MEDIA_WAIT;
    let mut pcm = Vec::new();
    loop {
        pcm.extend(more());
        let Err(heard) = find_tone(&pcm, min_rms) else {
            return;
        };
        assert!(Instant::now() < end, "{what}: {heard}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Host to client: the speaker plays the host's tone from now on.
async fn host_tone_is_played(played: &Mutex<Vec<f32>>) {
    let mut from = played.lock().unwrap().len();
    wait_for_tone("speaker", 0.1, || {
        let new = played.lock().unwrap()[from..].to_vec();
        from += new.len();
        new
    })
    .await;
}

/// Client to host: the microphone's tone reaches the host. The host goes quiet
/// first: with its tone playing out of the speaker, the echo canceller rightly
/// removes the same tone from the microphone.
async fn microphone_tone_arrives(stats: &HostStats) {
    stats.sending.store(false, Ordering::Relaxed);
    let mut from = stats.payloads.lock().unwrap().len();
    let mut decoder = FrameDecoder::new().unwrap();
    let mut out = vec![0.0; super::codec::MAX_DECODE_SAMPLES];
    wait_for_tone("microphone", 0.05, || {
        let new = stats.payloads.lock().unwrap()[from..].to_vec();
        from += new.len();
        let mut pcm = Vec::new();
        for payload in &new {
            let n = decoder.decode(payload, &mut out).unwrap();
            pcm.extend_from_slice(&out[..n]);
        }
        pcm
    })
    .await;
}

/// What the host hears of a `hz` microphone when the media thread keeps one
/// captured frame in three, as on a starved machine. No clock.
fn starved_microphone(hz: f32) -> Vec<f32> {
    let mut apm = super::apm::EchoProcessor::new();
    let mut encoder = FrameEncoder::new().unwrap();
    let mut decoder = FrameDecoder::new().unwrap();
    let mut out = vec![0.0; super::codec::MAX_DECODE_SAMPLES];
    let mut pcm = Vec::new();
    for frame in 0..130 {
        // The host's tone plays for a second, then stops.
        if frame < 50 {
            for block in tone(frame * FRAME_SAMPLES, FRAME_SAMPLES).chunks(super::APM_SAMPLES) {
                apm.render(block);
            }
        }
        let mut captured = sine(hz, 3 * frame * FRAME_SAMPLES, FRAME_SAMPLES);
        for block in captured.chunks_mut(super::APM_SAMPLES) {
            apm.capture(block);
        }
        let payload = encoder.encode(&captured).unwrap();
        let n = decoder.decode(&payload, &mut out).unwrap();
        if frame >= 50 {
            pcm.extend_from_slice(&out[..n]);
        }
    }
    pcm
}

#[test]
fn the_tone_is_found_when_a_starved_media_thread_loses_frames() {
    let pcm = starved_microphone(TONE_HZ);
    // Past the canceller's recovery every window is the tone, not just one.
    for window in pcm.as_chunks::<TONE_WINDOW>().0.iter().skip(2) {
        find_tone(window, 0.05).unwrap();
    }
}

#[test]
fn another_frequency_or_silence_is_not_the_tone() {
    for hz in [225.0, 400.0, 500.0, 900.0] {
        let heard = find_tone(&sine(hz, 0, 80 * FRAME_SAMPLES), 0.05).unwrap_err();
        assert!(heard.contains(" Hz (rms 0.212, 0% at 450 Hz)"), "{heard}");
        find_tone(&starved_microphone(hz), 0.05).unwrap_err();
    }
    find_tone(&vec![0.0; 80 * FRAME_SAMPLES], 0.05).unwrap_err();
    find_tone(&[], 0.05).unwrap_err();
}

#[test]
fn a_broken_up_sound_with_as_many_cycles_is_not_the_tone() {
    let mut pcm = sine(400.0, 0, TONE_WINDOW / 2);
    pcm.extend(sine(500.0, 0, TONE_WINDOW / 2));
    assert!((dominant_hz(&pcm) - TONE_HZ).abs() < 20.0);
    find_tone(&pcm, 0.05).unwrap_err();
}

// ---- fake devices ----

/// A microphone that delivers the tone in real time from its own thread.
struct ToneSource {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl AudioSource for ToneSource {
    fn start(&mut self, out: CaptureTx) -> Result<(), PipelineError> {
        let stop = self.stop.clone();
        self.thread = Some(std::thread::spawn(move || {
            let mut n = 0;
            while !stop.load(Ordering::Relaxed) {
                // A full ring drops the frame; the clock keeps going.
                let _ = out.send(&tone(n, FRAME_SAMPLES));
                n += FRAME_SAMPLES;
                std::thread::sleep(Duration::from_millis(20));
            }
        }));
        Ok(())
    }
}
impl Drop for ToneSource {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// A speaker that consumes 20 ms every 20 ms and records what it was given.
struct ClockSink {
    played: Arc<Mutex<Vec<f32>>>,
    level: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}
impl AudioSink for ClockSink {
    fn start(&mut self, demand: PlayoutTx) -> Result<(), PipelineError> {
        let (level, stop) = (self.level.clone(), self.stop.clone());
        self.thread = Some(std::thread::spawn(move || {
            let mut playing = false;
            // Deadlines, not plain sleeps: an oversleep must not slow the
            // speaker's clock down, or the audio piles up with no loss at all.
            let mut next = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                // As the device callback: it plays once most of the target is
                // queued, and a queue that runs dry is an underrun.
                let queued = level.load(Ordering::Relaxed);
                playing |= queued >= SINK_TARGET_SAMPLES * 3 / 4;
                if playing {
                    let got = queued.min(FRAME_SAMPLES);
                    level.fetch_sub(got, Ordering::Relaxed);
                    if got < FRAME_SAMPLES {
                        demand.underrun();
                        playing = false;
                    }
                }
                demand.request();
                next += Duration::from_millis(20);
                std::thread::sleep(next.saturating_duration_since(Instant::now()));
            }
        }));
        Ok(())
    }
    fn write(&mut self, pcm: &[f32]) {
        self.played.lock().unwrap().extend_from_slice(pcm);
        self.level.fetch_add(pcm.len(), Ordering::Relaxed);
    }
    fn queued_samples(&self) -> usize {
        self.level.load(Ordering::Relaxed)
    }
    fn delay_ms(&self) -> u32 {
        20
    }
}
impl Drop for ClockSink {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn devices() -> (Devices, Arc<Mutex<Vec<f32>>>) {
    let played = Arc::new(Mutex::new(Vec::new()));
    let sink_played = played.clone();
    let source: SourceFactory = Box::new(|| {
        Ok(Box::new(ToneSource {
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        }) as Box<dyn AudioSource>)
    });
    let sink: SinkFactory = Box::new(move || {
        Ok(Box::new(ClockSink {
            played: sink_played,
            level: Arc::new(AtomicUsize::new(0)),
            stop: Arc::new(AtomicBool::new(false)),
            thread: None,
        }) as Box<dyn AudioSink>)
    });
    (
        Devices {
            source,
            sink,
            video: None,
        },
        played,
    )
}

// ---- fake audio host (ICE-lite str0m peer) ----

#[derive(Default)]
struct HostStats {
    received: AtomicU64,
    payloads: Mutex<Vec<Vec<u8>>>,
    sending: AtomicBool,
    /// The network loses one audio packet in this many (0: none).
    lose_one_in: AtomicU64,
    /// Audio packets sent, lost ones included.
    sent: AtomicU64,
    /// Frames the client sent on its camera section, in arrival order.
    camera: Mutex<Vec<HostVideo>>,
    connected: AtomicBool,
    /// The remote picture is still: the host sends a keyframe only when the
    /// client asks for one.
    still: AtomicBool,
    /// A section given another stream carries it on a new source (SSRC), as
    /// the service does for another share.
    new_sources: AtomicBool,
}

/// The host's answer and the source of each stream it sends, as the ack
/// carries them.
type HostAnswer = (String, Vec<SdkTrackMapping>);

impl HostStats {
    /// Whether the network loses this packet. Only audio RTP counts (payload
    /// type 111, not RTCP, STUN, DTLS or video).
    fn loses(&self, packet: &[u8]) -> bool {
        if packet.len() < 12 || packet[0] >> 6 != 2 || packet[1] & 0x7f != 111 {
            return false;
        }
        let n = self.sent.fetch_add(1, Ordering::Relaxed);
        let one_in = self.lose_one_in.load(Ordering::Relaxed);
        one_in > 0 && n % one_in == one_in - 1
    }
}

/// One video frame received on the client's camera section.
struct HostVideo {
    keyframe: bool,
    data: Vec<u8>,
}

/// A host peer: answers every offer it is given, sends a tone (and video on
/// the sections the client receives on) and records what it receives.
#[derive(Clone)]
struct AudioHost {
    addr: SocketAddr,
    offers: mpsc::Sender<(String, Vec<u32>, oneshot::Sender<HostAnswer>)>,
    stats: Arc<HostStats>,
    keyframes: mpsc::UnboundedSender<()>,
}

impl AudioHost {
    /// Asks the client for a keyframe on its camera section.
    fn request_keyframe(&self) {
        let _ = self.keyframes.send(());
    }
}

/// The picture size the host sends for a receive stream id: even and
/// distinct per id, so tests can tell streams apart.
fn host_size(id: u32) -> (u32, u32) {
    (160 + 32 * id, 90 + 18 * id)
}

fn host_rtc(addr: SocketAddr) -> Rtc {
    // No header extensions: like the service, the host does not write a
    // section's mid on its packets.
    let mut config = Rtc::builder()
        .clear_codecs()
        .clear_extension_map()
        .enable_opus(true, false);
    config.codec_config().add_h264(
        Pt::new_with_value(96),
        Some(Pt::new_with_value(97)),
        true,
        0x0042_e01f,
    );
    let mut rtc = config.set_ice_lite(true).build(Instant::now());
    rtc.add_local_candidate(Candidate::host(addr, "udp").unwrap());
    rtc
}

/// The answer as the service sends it: its video sections do not name their
/// sources, only the ack's track list does.
fn without_video_sources(sdp: &str) -> String {
    let mut video = false;
    sdp.split_inclusive('\n')
        .filter(|line| {
            if line.starts_with("m=") {
                video = line.starts_with("m=video");
            }
            !(video && line.starts_with("a=ssrc"))
        })
        .collect()
}

/// Pictures between the host's keyframes (about a second at 15 fps).
const HOST_GOP: u64 = 15;

/// One section the host sends video on.
struct HostSend {
    mid: Mid,
    id: u32,
    width: u32,
    height: u32,
    frames: u64,
    time: u64,
    encoder: Box<dyn crate::video::VideoEncoder>,
}

impl HostSend {
    fn new(mid: Mid, id: u32) -> Self {
        let (width, height) = host_size(id);
        let encoder = FakeCodecs
            .encoder(crate::video::EncoderSettings {
                width,
                height,
                fps: 15,
                bitrate_kbps: 600,
            })
            .unwrap();
        Self {
            mid,
            id,
            width,
            height,
            frames: 0,
            time: 0,
            encoder,
        }
    }

    fn write(&mut self, rtc: &mut Rtc, now: Instant) -> bool {
        let Some(pt) = rtc.writer(self.mid).and_then(|w| {
            w.payload_params()
                .find(|p| p.spec().codec.is_video())
                .map(|p| p.pt())
        }) else {
            return false;
        };
        let frame = crate::video::test_pattern(self.width, self.height, self.frames);
        // Like a real encoder, a keyframe every GOP: the first one can reach
        // the client before the section is mapped to its tile (it is dropped
        // then), and nothing else would let the tile start.
        let keyframe = self.frames.is_multiple_of(HOST_GOP);
        let Ok(Some(encoded)) = self
            .encoder
            .encode(&frame, self.time * 1_000 / 90, keyframe)
        else {
            return false;
        };
        if let Some(w) = rtc.writer(self.mid) {
            let _ = w.write(
                pt,
                now,
                MediaTime::new(self.time, Frequency::NINETY_KHZ),
                encoded.data,
            );
        }
        self.frames += 1;
        self.time += 6_000;
        true
    }
}

/// Starts the host: it answers the offers it is given, then sends a
/// tone and video, and records what it receives.
async fn audio_host() -> AudioHost {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    let (offers, mut offers_rx) =
        mpsc::channel::<(String, Vec<u32>, oneshot::Sender<HostAnswer>)>(1);
    let (keyframes, mut keyframes_rx) = mpsc::unbounded_channel::<()>();
    let stats = Arc::new(HostStats::default());
    stats.sending.store(true, Ordering::Relaxed);
    let task_stats = stats.clone();
    tokio::spawn(async move {
        let mut rtc = host_rtc(addr);
        let mut encoder = FrameEncoder::new().unwrap();
        let mut audio_mid: Option<Mid> = None;
        let mut video_mids: Vec<Mid> = Vec::new();
        let mut section_ids: Vec<u32> = Vec::new();
        let mut sections: HashMap<Mid, HostSend> = HashMap::new();
        let (mut n, mut time) = (0usize, 0u64);
        let mut next_audio = tokio::time::Instant::now();
        let mut next_video = tokio::time::Instant::now();
        let mut buf = vec![0u8; 2_048];
        let mut answered: Option<(String, oneshot::Sender<HostAnswer>)> = None;
        loop {
            let deadline = loop {
                match rtc.poll_output() {
                    Ok(RtcOutput::Timeout(t)) => break t,
                    Ok(RtcOutput::Transmit(t)) => {
                        if task_stats.loses(&t.contents) {
                            continue;
                        }
                        let _ = sock.send_to(&t.contents, t.destination).await;
                    }
                    Ok(RtcOutput::Event(RtcEvent::Connected)) => {
                        task_stats.connected.store(true, Ordering::Relaxed);
                    }
                    Ok(RtcOutput::Event(RtcEvent::MediaAdded(m))) => {
                        if m.kind == MediaKind::Audio {
                            audio_mid = Some(m.mid);
                        } else {
                            video_mids.push(m.mid);
                        }
                    }
                    Ok(RtcOutput::Event(RtcEvent::KeyframeRequest(r))) => {
                        if task_stats.still.load(Ordering::Relaxed)
                            && let Some(index) = video_mids.iter().position(|m| *m == r.mid)
                            && let Some(&id) = section_ids.get(index).filter(|id| **id != 0)
                        {
                            let send = sections
                                .entry(r.mid)
                                .or_insert_with(|| HostSend::new(r.mid, id));
                            // A request is answered with a keyframe, whatever
                            // was sent before it.
                            send.frames = 0;
                            send.write(&mut rtc, Instant::now());
                        }
                    }
                    Ok(RtcOutput::Event(RtcEvent::MediaData(d))) => {
                        if Some(d.mid) == audio_mid {
                            task_stats.received.fetch_add(1, Ordering::Relaxed);
                            task_stats.payloads.lock().unwrap().push(d.data.to_vec());
                        } else if Some(d.mid) == video_mids.first().copied() {
                            task_stats.camera.lock().unwrap().push(HostVideo {
                                keyframe: crate::video::h264::is_keyframe(&d.data),
                                data: d.data.to_vec(),
                            });
                        }
                    }
                    Ok(_) => {}
                    Err(_) => return,
                }
            };
            // Only now has `MediaAdded` told of the sections the offer added.
            if let Some((sdp, reply)) = answered.take() {
                let mut tracks = Vec::new();
                for (index, mid) in video_mids.iter().enumerate().skip(1) {
                    let id = section_ids.get(index).copied().unwrap_or(0);
                    if id != 0
                        && let Some(tx) = rtc.direct_api().stream_tx_by_mid(*mid, None)
                    {
                        tracks.push(SdkTrackMapping {
                            stream_id: Some(id),
                            ssrc: Some(*tx.ssrc()),
                            track_label: Some(format!("video-{id}")),
                        });
                    }
                }
                let _ = reply.send((without_video_sources(&sdp), tracks));
            }
            let connected = task_stats.connected.load(Ordering::Relaxed);
            let still = task_stats.still.load(Ordering::Relaxed);
            let sending = connected && task_stats.sending.load(Ordering::Relaxed);
            let mut wake = tokio::time::Instant::from_std(deadline);
            if sending {
                wake = wake.min(next_audio);
            }
            if connected {
                wake = wake.min(next_video);
            }
            tokio::select! {
                r = sock.recv_from(&mut buf) => {
                    if let Ok((len, source)) = r
                        && let Ok(contents) = buf[..len].try_into()
                    {
                        let _ = rtc.handle_input(RtcInput::Receive(Instant::now(), Receive {
                            proto: Protocol::Udp,
                            source,
                            destination: addr,
                            contents,
                        }));
                    }
                }
                Some((offer, ids, reply)) = offers_rx.recv() => {
                    match rtc.sdp_api().accept_offer(SdpOffer::from_sdp_string(&offer).unwrap()) {
                        Ok(answer) => {
                            if task_stats.new_sources.load(Ordering::Relaxed) {
                                // The new source starts with a keyframe, which
                                // can arrive before the answer does.
                                for (index, mid) in video_mids.iter().enumerate().skip(1) {
                                    let id = ids.get(index).copied().unwrap_or(0);
                                    let Some(old) = sections.get(mid).filter(|s| id != 0 && s.id != id)
                                    else {
                                        continue;
                                    };
                                    let mut send = HostSend::new(*mid, id);
                                    send.time = old.time;
                                    // Not `reset_stream_tx`: str0m would go on
                                    // looking for keyframe requests under the
                                    // old source and drop them.
                                    let mut api = rtc.direct_api();
                                    let old = api.stream_tx_by_mid(*mid, None).map(|tx| tx.ssrc());
                                    api.remove_stream_tx(old.expect("a source"));
                                    api.declare_stream_tx(
                                        (1_000_000 + id).into(),
                                        Some((2_000_000 + id).into()),
                                        *mid,
                                        None,
                                    );
                                    send.write(&mut rtc, Instant::now());
                                    sections.insert(*mid, send);
                                }
                            }
                            section_ids = ids;
                            answered = Some((answer.to_sdp_string(), reply));
                        }
                        Err(e) => {
                            eprintln!("host: accept_offer failed: {e}");
                            let _ = reply.send(HostAnswer::default());
                        }
                    }
                }
                Some(()) = keyframes_rx.recv(), if connected => {
                    if let Some(&mid) = video_mids.first()
                        && let Some(mut w) = rtc.writer(mid)
                    {
                        let _ = w.request_keyframe(None, KeyframeRequestKind::Pli);
                    }
                }
                () = tokio::time::sleep_until(wake) => {
                    let now = Instant::now();
                    if sending && tokio::time::Instant::now() >= next_audio {
                        if let Some(mid) = audio_mid
                            && let Some(pt) = rtc.writer(mid).and_then(|w| {
                                w.payload_params()
                                    .find(|p| p.spec().codec.is_audio())
                                    .map(|p| p.pt())
                            })
                            && let Some(w) = rtc.writer(mid)
                        {
                            let payload = encoder.encode(&tone(n, FRAME_SAMPLES)).unwrap();
                            let _ = w.write(pt, now, MediaTime::new(time, Frequency::FORTY_EIGHT_KHZ), payload);
                        }
                        n += FRAME_SAMPLES;
                        time += FRAME_SAMPLES as u64;
                        next_audio += Duration::from_millis(20);
                    }
                    if connected && tokio::time::Instant::now() >= next_video {
                        for (index, mid) in video_mids.iter().enumerate().skip(1) {
                            let id = section_ids.get(index).copied().unwrap_or(0);
                            if id == 0 || still {
                                continue;
                            }
                            let send = sections.entry(*mid).or_insert_with(|| HostSend::new(*mid, id));
                            if send.id != id {
                                // The section now carries another stream.
                                let time = send.time;
                                *send = HostSend::new(*mid, id);
                                // Same SSRC, so the RTP clock keeps running.
                                send.time = time;
                            }
                            send.write(&mut rtc, now);
                        }
                        next_video += Duration::from_millis(66);
                    }
                    let _ = rtc.handle_input(RtcInput::Timeout(now));
                }
            }
        }
    });
    AudioHost {
        addr,
        offers,
        stats,
        keyframes,
    }
}

// ---- fake signalling server ----

#[derive(Clone, Copy, PartialEq)]
enum Behaviour {
    Normal,
    /// Closes the socket as soon as the join frame arrives.
    CloseOnJoin,
}

/// One SUBSCRIBE as the server saw it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SubscribeSeen {
    /// The connection's join token.
    token: String,
    duplex: Option<i32>,
    receive_stream_ids: Vec<u32>,
    /// The video send stream: (kbps, framerate, width, height).
    video: Option<(u32, u32, u32, u32)>,
    audio_muted: Option<bool>,
    /// The attendee id the send streams carry.
    attendee: Option<String>,
}

#[derive(Default)]
struct Seen {
    types: Mutex<Vec<Type>>,
    mutes: Mutex<Vec<bool>>,
    /// The mute value the subscribe frame carried.
    subscribe_muted: Mutex<Option<bool>>,
    /// Makes the server close the socket with a normal close code.
    close_normal: tokio::sync::Notify,
    /// Makes the server drop the connection without a close frame.
    drop_now: tokio::sync::Notify,
    /// The same, for the owner's connection only: its share stays up.
    drop_owner: tokio::sync::Notify,
    /// Makes the server close the socket with code 1001 (going away).
    close_away: tokio::sync::Notify,
    /// Makes the server send an error frame (a refusal), then drop.
    error_then_drop: tokio::sync::Notify,
    /// Makes the server send an AUDIO_STATUS frame, then drop.
    audio_status_then_drop: tokio::sync::Notify,
    /// Makes the server close the socket with the code in `close_code`.
    close_other: tokio::sync::Notify,
    close_code: Mutex<Option<CloseCode>>,
    /// Every SUBSCRIBE, in order, across connections.
    subscribes: Mutex<Vec<SubscribeSeen>>,
    /// JOIN tokens (their subprotocol), in connection order.
    joins: Mutex<Vec<String>>,
    /// The next N subscribes are left unanswered.
    ignore: AtomicUsize,
    /// The next N subscribes are answered with an SDP that does not parse.
    garbage: AtomicUsize,
    /// The next N content LEAVE frames are left unacknowledged (a slow
    /// server, so the leaving child takes its timeout).
    hold_leave: AtomicUsize,
    /// Where INDEX pushes go, one per connection.
    index: Mutex<Vec<mpsc::UnboundedSender<Vec<SdkStreamDescriptor>>>>,
    /// LEAVE frames seen.
    leaves: AtomicUsize,
    /// The data messages clients sent, as (topic, data).
    data: Mutex<Vec<(String, Vec<u8>)>>,
    /// Where data message pushes go, one per connection.
    data_out: Mutex<Vec<mpsc::UnboundedSender<Vec<SdkDataMessagePayload>>>>,
    /// JOIN and LEAVE frames in arrival order, as `join:<token>` /
    /// `leave:<token>`.
    timeline: Mutex<Vec<String>>,
}

/// The fake signalling server and its record.
struct SignalServer {
    addr: SocketAddr,
    seen: Arc<Seen>,
}

impl SignalServer {
    /// Pushes an INDEX carrying `sources` to every connected client.
    fn push_index(&self, sources: Vec<SdkStreamDescriptor>) {
        let mut senders = self.seen.index.lock().unwrap();
        senders.retain(|tx| tx.send(sources.clone()).is_ok());
    }

    /// Pushes data messages (as another attendee sent them) to every client.
    fn push_data(&self, payloads: Vec<SdkDataMessagePayload>) {
        let mut senders = self.seen.data_out.lock().unwrap();
        senders.retain(|tx| tx.send(payloads.clone()).is_ok());
    }

    fn data(&self) -> Vec<(String, Vec<u8>)> {
        self.seen.data.lock().unwrap().clone()
    }

    /// Leaves the next SUBSCRIBE unanswered (the call must survive it).
    fn ignore_next_subscribe(&self) {
        self.seen.ignore.fetch_add(1, Ordering::Relaxed);
    }

    /// Answers the next SUBSCRIBE with an SDP the client cannot accept.
    fn reject_next_subscribe(&self) {
        self.seen.garbage.fetch_add(1, Ordering::Relaxed);
    }

    /// Leaves the next content LEAVE unacknowledged.
    fn hold_next_content_leave(&self) {
        self.seen.hold_leave.fetch_add(1, Ordering::Relaxed);
    }

    fn subscribes(&self) -> Vec<SubscribeSeen> {
        self.seen.subscribes.lock().unwrap().clone()
    }

    fn leaves(&self) -> usize {
        self.seen.leaves.load(Ordering::Relaxed)
    }

    fn timeline(&self) -> Vec<String> {
        self.seen.timeline.lock().unwrap().clone()
    }

    fn joins(&self) -> Vec<String> {
        self.seen.joins.lock().unwrap().clone()
    }
}

fn frame(ty: Type) -> SdkSignalFrame {
    SdkSignalFrame {
        timestamp_ms: 1,
        r#type: ty as i32,
        ..Default::default()
    }
}

fn bin(f: &SdkSignalFrame) -> Message {
    Message::Binary(encode(f).into())
}

/// Serves one signalling connection.
async fn serve_connection(
    stream: tokio::net::TcpStream,
    host: Option<AudioHost>,
    seen: Arc<Seen>,
    behaviour: Behaviour,
) {
    let token = Arc::new(Mutex::new(String::new()));
    let header_token = token.clone();
    #[allow(clippy::result_large_err)] // the callback type is fixed by tungstenite
    let ws = tokio_tungstenite::accept_hdr_async(stream, move |req: &Request, mut r: Response| {
        if let Some(protocol) = req
            .headers()
            .get("Sec-WebSocket-Protocol")
            .and_then(|h| h.to_str().ok())
        {
            *header_token.lock().unwrap() = protocol.to_string();
        }
        r.headers_mut()
            .insert("Sec-WebSocket-Protocol", "_aws_wt_session".parse().unwrap());
        Ok(r)
    })
    .await;
    let Ok(ws) = ws else { return };
    let token = token.lock().unwrap().clone();
    seen.joins.lock().unwrap().push(token.clone());
    seen.timeline.lock().unwrap().push(format!("join:{token}"));
    let (index_tx, mut index_rx) = mpsc::unbounded_channel::<Vec<SdkStreamDescriptor>>();
    seen.index.lock().unwrap().push(index_tx);
    let (data_tx, mut data_rx) = mpsc::unbounded_channel::<Vec<SdkDataMessagePayload>>();
    seen.data_out.lock().unwrap().push(data_tx);
    let (mut tx, mut rx) = ws.split();
    loop {
        let msg = tokio::select! {
            m = rx.next() => match m {
                Some(Ok(m)) => m,
                _ => return,
            },
            () = seen.close_normal.notified() => {
                let _ = tx.send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Normal,
                    reason: "".into(),
                }))).await;
                return;
            }
            () = seen.drop_now.notified() => return,
            () = seen.drop_owner.notified(), if !token.ends_with("#content") => return,
            () = seen.close_away.notified() => {
                let _ = tx.send(Message::Close(Some(CloseFrame {
                    code: CloseCode::Away,
                    reason: "".into(),
                }))).await;
                return;
            }
            () = seen.close_other.notified() => {
                let code = seen.close_code.lock().unwrap().take().unwrap_or(CloseCode::Normal);
                let _ = tx.send(Message::Close(Some(CloseFrame {
                    code,
                    reason: "".into(),
                }))).await;
                return;
            }
            () = seen.audio_status_then_drop.notified() => {
                let mut f = frame(Type::AudioStatus);
                f.audio_status = Some(SdkAudioStatusFrame { audio_status: Some(1) });
                let _ = tx.send(bin(&f)).await;
                return;
            }
            () = seen.error_then_drop.notified() => {
                let mut f = frame(Type::Notification);
                f.error = Some(SdkErrorFrame {
                    status: Some(403),
                    description: Some("removed".into()),
                });
                let _ = tx.send(bin(&f)).await;
                return;
            }
            Some(messages) = data_rx.recv() => {
                let mut f = frame(Type::DataMessage);
                f.data_message = Some(SdkDataMessageFrame { messages });
                if tx.send(bin(&f)).await.is_err() {
                    return;
                }
                continue;
            }
            Some(sources) = index_rx.recv() => {
                let mut index = frame(Type::Index);
                index.index = Some(SdkIndexFrame {
                    num_participants: Some(1),
                    sources,
                    ..Default::default()
                });
                if tx.send(bin(&index)).await.is_err() {
                    return;
                }
                continue;
            }
        };
        let Message::Binary(bytes) = msg else {
            continue;
        };
        let Ok(f) = decode(&bytes) else { continue };
        let Ok(ty) = Type::try_from(f.r#type) else {
            continue;
        };
        seen.types.lock().unwrap().push(ty);
        match ty {
            Type::Join => {
                if behaviour == Behaviour::CloseOnJoin {
                    let _ = tx.close().await;
                    return;
                }
                let mut ack = frame(Type::JoinAck);
                ack.joinack = Some(SdkJoinAckFrame::default());
                let _ = tx.send(bin(&ack)).await;
                let mut index = frame(Type::Index);
                index.index = Some(SdkIndexFrame {
                    num_participants: Some(1),
                    ..Default::default()
                });
                let _ = tx.send(bin(&index)).await;
            }
            Type::Subscribe => {
                let sub = f.sub.unwrap_or_default();
                let video = sub
                    .send_streams
                    .iter()
                    .find(|s| s.media_type == Some(SdkStreamMediaType::Video as i32));
                seen.subscribes.lock().unwrap().push(SubscribeSeen {
                    token: token.clone(),
                    duplex: sub.duplex,
                    receive_stream_ids: sub.receive_stream_ids.clone(),
                    video: video.map(|s| {
                        (
                            s.max_bitrate_kbps.unwrap_or(0),
                            s.framerate.unwrap_or(0),
                            s.width.unwrap_or(0),
                            s.height.unwrap_or(0),
                        )
                    }),
                    audio_muted: sub.audio_muted,
                    attendee: sub.send_streams.iter().find_map(|s| s.attendee_id.clone()),
                });
                *seen.subscribe_muted.lock().unwrap() = sub.audio_muted;
                if seen.ignore.load(Ordering::Relaxed) > 0 {
                    seen.ignore.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                if seen.garbage.load(Ordering::Relaxed) > 0 {
                    seen.garbage.fetch_sub(1, Ordering::Relaxed);
                    let mut ack = frame(Type::SubscribeAck);
                    ack.suback = Some(SdkSubscribeAckFrame {
                        sdp_answer: Some("not an SDP answer".into()),
                        ..Default::default()
                    });
                    let _ = tx.send(bin(&ack)).await;
                    continue;
                }
                let Some(host) = host.as_ref() else { continue };
                let offer = sub.sdp_offer.clone().unwrap_or_default();
                let (reply, answer) = oneshot::channel();
                if host
                    .offers
                    .send((offer, sub.receive_stream_ids.clone(), reply))
                    .await
                    .is_err()
                {
                    return;
                }
                let (answer, tracks) = answer.await.unwrap_or_default();
                if answer.is_empty() {
                    continue;
                }
                let mut ack = frame(Type::SubscribeAck);
                ack.suback = Some(SdkSubscribeAckFrame {
                    sdp_answer: Some(answer),
                    tracks,
                    ..Default::default()
                });
                let _ = tx.send(bin(&ack)).await;
                let mut info = frame(Type::AudioStreamIdInfo);
                info.audio_stream_id_info = Some(SdkAudioStreamIdInfoFrame {
                    streams: vec![SdkAudioStreamIdInfo {
                        audio_stream_id: Some(7),
                        attendee_id: Some("att-host".into()),
                        muted: Some(false),
                        external_user_id: Some("ext-host".into()),
                        dropped: Some(false),
                    }],
                });
                let _ = tx.send(bin(&info)).await;
            }
            Type::DataMessage => {
                for m in f.data_message.unwrap_or_default().messages {
                    seen.data
                        .lock()
                        .unwrap()
                        .push((m.topic.unwrap_or_default(), m.data.unwrap_or_default()));
                }
            }
            Type::AudioControl => {
                if let Some(c) = f.audio_control {
                    seen.mutes.lock().unwrap().push(c.muted.unwrap_or(false));
                }
            }
            Type::Leave => {
                seen.leaves.fetch_add(1, Ordering::Relaxed);
                seen.timeline.lock().unwrap().push(format!("leave:{token}"));
                if seen.hold_leave.load(Ordering::Relaxed) > 0 && token.ends_with("#content") {
                    seen.hold_leave.fetch_sub(1, Ordering::Relaxed);
                    // No ack: the child ends on its leave timeout.
                    continue;
                }
                let _ = tx.send(bin(&frame(Type::LeaveAck))).await;
                let _ = tx.close().await;
                return;
            }
            _ => {}
        }
    }
}

/// Serves connections until the test ends; `hosts` are matched to
/// connections in arrival order.
async fn signalling(behaviour: Behaviour, hosts: Vec<AudioHost>) -> SignalServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Seen::default());
    let task_seen = seen.clone();
    tokio::spawn(async move {
        let mut index = 0;
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let host = hosts.get(index).cloned();
            index += 1;
            let seen = task_seen.clone();
            tokio::spawn(serve_connection(stream, host, seen, behaviour));
        }
    });
    SignalServer { addr, seen }
}

fn join_for(signal: SocketAddr, audio: SocketAddr) -> NativeCallJoin {
    NativeCallJoin {
        meeting_id: "meeting".into(),
        attendee_id: "att-self".into(),
        external_user_id: "ext-self".into(),
        join_token: SecretText::new("test-token"),
        signaling_url: format!("ws://{signal}/control").into(),
        audio_host_url: audio.to_string().into(),
        video: MediaCapability::SendReceive,
        content: MediaCapability::SendReceive,
        turn_control_url: None,
        gestures: Some(Arc::new(domain::test_support::FakeGestureCodec)),
    }
}

async fn next(events: &mut CallEvents) -> CallEvent {
    tokio::time::timeout(WAIT, events.next())
        .await
        .expect("an event in time")
        .expect("the stream is open")
}

/// Reads events until one matches.
async fn until(events: &mut CallEvents, mut pick: impl FnMut(&CallEvent) -> bool) -> CallEvent {
    loop {
        let e = next(events).await;
        if pick(&e) {
            return e;
        }
    }
}

async fn wait_for(mut cond: impl FnMut() -> bool) {
    let end = Instant::now() + MEDIA_WAIT;
    while !cond() {
        assert!(Instant::now() < end, "condition not met in time");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

struct Live {
    call: NativeCall,
    events: CallEvents,
    host: AudioHost,
    stats: Arc<HostStats>,
    server: SignalServer,
    seen: Arc<Seen>,
    played: Arc<Mutex<Vec<f32>>>,
    /// Events that arrived before `Live`.
    early: Vec<CallEvent>,
}

async fn live_call() -> Live {
    let host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone()]).await;
    let (devices, played) = devices();
    live_from(host, server, devices, played).await
}

/// The same call with video codecs (no devices beyond the fake ones).
async fn live_video_call() -> Live {
    let host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone()]).await;
    let (devices, played) = devices();
    let mut devices = devices;
    devices.video = Some(Arc::new(FakeCodecs));
    live_from(host, server, devices, played).await
}

async fn live_from(
    host: AudioHost,
    server: SignalServer,
    devices: Devices,
    played: Arc<Mutex<Vec<f32>>>,
) -> Live {
    let (call, mut events) = NativeCall::join(join_for(server.addr, host.addr), devices);
    assert_eq!(next(&mut events).await, CallEvent::Connecting);
    let mut early = Vec::new();
    until(&mut events, |e| {
        early.push(e.clone());
        *e == CallEvent::Live
    })
    .await;
    // The hello goes out once live: let it land, so a test's server close
    // does not race the client's write.
    let hello_seen = server.seen.clone();
    wait_for(|| {
        hello_seen
            .data
            .lock()
            .unwrap()
            .iter()
            .any(|(t, d)| t == "gesture" && d == b"hello")
    })
    .await;
    Live {
        call,
        events,
        stats: host.stats.clone(),
        host,
        seen: server.seen.clone(),
        server,
        played,
        early,
    }
}

fn video_source(stream: u32, attendee: &str, external: &str, kbps: u32) -> SdkStreamDescriptor {
    SdkStreamDescriptor {
        stream_id: Some(stream),
        group_id: Some(1),
        attendee_id: Some(attendee.into()),
        external_user_id: Some(external.into()),
        max_bitrate_kbps: Some(kbps),
        framerate: Some(15),
        media_type: Some(SdkStreamMediaType::Video as i32),
        ..Default::default()
    }
}

fn tile(user: &str, kind: VideoKind) -> TileKey {
    TileKey::new(user, kind)
}

/// The first subscribe at or after `from` that `pick` accepts, with its
/// index.
async fn wait_subscribe(
    server: &SignalServer,
    from: usize,
    mut pick: impl FnMut(&SubscribeSeen) -> bool,
) -> (usize, SubscribeSeen) {
    let end = Instant::now() + MEDIA_WAIT;
    loop {
        let subs = server.subscribes();
        if let Some((index, sub)) = subs
            .iter()
            .enumerate()
            .skip(from)
            .find(|(_, sub)| pick(sub))
        {
            return (index, sub.clone());
        }
        assert!(
            Instant::now() < end,
            "no matching subscribe: {:?}",
            subs.iter()
                .map(|s| (s.duplex, s.receive_stream_ids.clone(), s.video))
                .collect::<Vec<_>>()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Waits for a subscribe carrying exactly `ids`.
async fn wait_ids(server: &SignalServer, from: usize, ids: &[u32]) -> (usize, SubscribeSeen) {
    let expected = ids.to_vec();
    wait_subscribe(server, from, |s| s.receive_stream_ids == expected).await
}

#[tokio::test]
async fn a_tone_travels_both_ways_and_participants_arrive() {
    let Live {
        call,
        mut events,
        stats,
        played,
        early,
        ..
    } = live_call().await;

    // Participants arrive with the subscribe ack, before or after media.
    let people = match early
        .iter()
        .find(|e| matches!(e, CallEvent::Participants(_)))
    {
        Some(e) => e.clone(),
        None => until(&mut events, |e| matches!(e, CallEvent::Participants(_))).await,
    };
    let CallEvent::Participants(people) = people else {
        unreachable!()
    };
    assert_eq!(people.len(), 1);
    assert_eq!(people[0].attendee_id, "att-host");
    assert_eq!(people[0].stream_id, 7);

    host_tone_is_played(&played).await;
    microphone_tone_arrives(&stats).await;
    call.leave();
}

/// The call's own counters see a loss (what it sounds like is measured without
/// a real clock, in `call::unit_tests`).
#[tokio::test]
async fn the_call_counts_the_audio_it_had_to_conceal() {
    let Live { call, stats, .. } = live_call().await;
    stats.lose_one_in.store(5, Ordering::Relaxed);
    wait_for(|| call.audio_stats().concealed > 0).await;
    call.leave();
}

#[tokio::test]
async fn mute_stops_outbound_rtp_and_tells_the_server() {
    let Live {
        call,
        mut events,
        stats,
        seen,
        ..
    } = live_call().await;
    wait_for(|| stats.received.load(Ordering::Relaxed) > 10).await;

    call.mute(true);
    until(&mut events, |e| *e == CallEvent::Muted(true)).await;
    wait_for(|| seen.mutes.lock().unwrap().as_slice() == [true]).await;
    // Let frames already in flight arrive, then nothing more may.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = stats.received.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(stats.received.load(Ordering::Relaxed), before);

    call.mute(false);
    until(&mut events, |e| *e == CallEvent::Muted(false)).await;
    wait_for(|| stats.received.load(Ordering::Relaxed) > before + 10).await;
    assert_eq!(seen.mutes.lock().unwrap().as_slice(), [true, false]);
    call.leave();
}

#[tokio::test]
async fn leave_sends_leave_and_joins_the_threads_within_two_seconds() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    let t = Instant::now();
    // `leave` blocks until the engine and media threads are joined.
    let leaver = tokio::task::spawn_blocking(move || call.leave());
    leaver.await.unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    assert!(seen.types.lock().unwrap().contains(&Type::Leave));
    until(&mut events, |e| *e == CallEvent::Left).await;
    // The stream ends after the final event.
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn dropping_the_handle_leaves() {
    let Live { call, seen, .. } = live_call().await;
    let t = Instant::now();
    tokio::task::spawn_blocking(move || drop(call))
        .await
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    assert!(seen.types.lock().unwrap().contains(&Type::Leave));
}

#[tokio::test]
async fn a_failure_before_media_says_so() {
    let server = signalling(Behaviour::CloseOnJoin, vec![]).await;
    let signal = server.addr;
    let audio: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let (devices, _played) = devices();
    let (call, mut events) = NativeCall::join(join_for(signal, audio), devices);
    assert_eq!(next(&mut events).await, CallEvent::Connecting);
    let failed = until(&mut events, |e| matches!(e, CallEvent::Failed { .. })).await;
    assert!(matches!(
        failed,
        CallEvent::Failed {
            before_media: true,
            ..
        }
    ));
    call.leave();
}

#[tokio::test]
async fn an_unreachable_server_fails_before_media() {
    let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let signal = free.local_addr().unwrap();
    drop(free);
    let (devices, _played) = devices();
    let (call, mut events) =
        NativeCall::join(join_for(signal, "127.0.0.1:9".parse().unwrap()), devices);
    let failed = until(&mut events, |e| matches!(e, CallEvent::Failed { .. })).await;
    assert!(matches!(
        failed,
        CallEvent::Failed {
            before_media: true,
            ..
        }
    ));
    drop(call);
}

#[tokio::test]
async fn leaving_while_connecting_ends_with_left() {
    // A server that accepts the TCP connection and never answers.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let signal = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _held = listener.accept().await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let (devices, _played) = devices();
    let (call, mut events) =
        NativeCall::join(join_for(signal, "127.0.0.1:9".parse().unwrap()), devices);
    assert_eq!(next(&mut events).await, CallEvent::Connecting);
    let t = Instant::now();
    tokio::task::spawn_blocking(move || call.leave())
        .await
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(2));
    until(&mut events, |e| *e == CallEvent::Left).await;
}

/// Devices whose speaker never opens (the factory blocks), as a hung audio
/// stack would.
fn hung_devices() -> (Devices, std::sync::mpsc::Sender<()>) {
    let (release, hold) = std::sync::mpsc::channel::<()>();
    let source: SourceFactory = Box::new(|| Err(PipelineError::Device("no mic".into())));
    let sink: SinkFactory = Box::new(move || {
        let _ = hold.recv_timeout(Duration::from_secs(30));
        Err(PipelineError::Device("late".into()))
    });
    (
        Devices {
            source,
            sink,
            video: None,
        },
        release,
    )
}

#[tokio::test]
async fn a_clean_server_close_while_joined_ends_with_left() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    seen.close_normal.notify_one();
    let last = until(&mut events, |e| {
        matches!(e, CallEvent::Left | CallEvent::Failed { .. })
    })
    .await;
    assert_eq!(last, CallEvent::Left);
    drop(call);
}

#[tokio::test]
async fn a_drop_after_live_is_reported_as_dropped() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    seen.drop_now.notify_one();
    let end = until(&mut events, |e| {
        matches!(
            e,
            CallEvent::Failed { .. } | CallEvent::Dropped { .. } | CallEvent::Left
        )
    })
    .await;
    assert!(matches!(end, CallEvent::Dropped { .. }), "{end:?}");
    drop(call);
}

#[tokio::test]
async fn a_going_away_close_after_live_is_reported_as_dropped() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    seen.close_away.notify_one();
    let end = until(&mut events, |e| {
        matches!(
            e,
            CallEvent::Failed { .. } | CallEvent::Dropped { .. } | CallEvent::Left
        )
    })
    .await;
    assert!(matches!(end, CallEvent::Dropped { .. }), "{end:?}");
    drop(call);
}

#[tokio::test]
async fn a_server_error_before_the_drop_is_a_failure_not_a_drop() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    seen.error_then_drop.notify_one();
    let end = until(&mut events, |e| {
        matches!(
            e,
            CallEvent::Failed { .. } | CallEvent::Dropped { .. } | CallEvent::Left
        )
    })
    .await;
    assert!(
        matches!(
            end,
            CallEvent::Failed {
                before_media: false,
                ..
            }
        ),
        "{end:?}"
    );
    drop(call);
}

/// The call's final event. The real `NativeCall` still holds its own event
/// sender here, so the stream never ends: the owner must act on this event.
async fn the_end(events: &mut CallEvents) -> CallEvent {
    until(events, |e| {
        matches!(
            e,
            CallEvent::Failed { .. } | CallEvent::Dropped { .. } | CallEvent::Left
        )
    })
    .await
}

#[tokio::test]
async fn a_drop_carries_the_wall_clock_time_of_the_last_frame_received() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    seen.drop_now.notify_one();
    let CallEvent::Dropped { last_rx, .. } = the_end(&mut events).await else {
        panic!("not a drop");
    };
    let age = std::time::SystemTime::now()
        .duration_since(last_rx)
        .expect("the last frame is not in the future");
    assert!(age < Duration::from_secs(10), "{age:?}");
    drop(call);
}

#[tokio::test]
async fn the_event_stream_stays_open_after_a_drop_while_the_handle_lives() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    seen.drop_now.notify_one();
    assert!(matches!(
        the_end(&mut events).await,
        CallEvent::Dropped { .. }
    ));
    // The handle's own sender keeps the stream open: an owner that waits for
    // its end instead of reacting to `Dropped` would wait for ever.
    let more = tokio::time::timeout(Duration::from_millis(300), events.next()).await;
    assert!(more.is_err(), "the stream ended or sent more: {more:?}");
    drop(call);
}

#[tokio::test]
async fn only_the_listed_close_codes_are_drops_on_the_wire() {
    for (code, dropped) in [
        (CloseCode::Away, true),
        (CloseCode::Error, true),
        (CloseCode::Restart, true),
        (CloseCode::Again, true),
        (CloseCode::Policy, false),
        (CloseCode::Library(4000), false),
        (CloseCode::Library(4403), false),
    ] {
        let Live {
            call,
            mut events,
            seen,
            ..
        } = live_call().await;
        *seen.close_code.lock().unwrap() = Some(code);
        seen.close_other.notify_one();
        let end = the_end(&mut events).await;
        if dropped {
            assert!(
                matches!(end, CallEvent::Dropped { .. }),
                "{code:?}: {end:?}"
            );
        } else {
            assert!(
                matches!(
                    end,
                    CallEvent::Failed {
                        before_media: false,
                        ..
                    }
                ),
                "{code:?}: {end:?}"
            );
        }
        drop(call);
    }
}

#[tokio::test]
async fn an_audio_status_frame_before_the_drop_is_a_failure_not_a_drop() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    seen.audio_status_then_drop.notify_one();
    let end = the_end(&mut events).await;
    assert!(
        matches!(
            &end,
            CallEvent::Failed {
                before_media: false,
                reason,
            } if reason.contains("audio status")
        ),
        "{end:?}"
    );
    drop(call);
}

#[tokio::test]
async fn an_audio_start_failure_sends_leave_and_fails_before_media() {
    let host = audio_host().await;
    let audio = host.addr;
    let server = signalling(Behaviour::Normal, vec![host]).await;
    let signal = server.addr;
    let seen = server.seen.clone();
    let source: SourceFactory = Box::new(|| Err(PipelineError::Device("no mic".into())));
    let sink: SinkFactory = Box::new(|| Err(PipelineError::Device("no speaker".into())));
    let (call, mut events) = NativeCall::join(
        join_for(signal, audio),
        Devices {
            source,
            sink,
            video: None,
        },
    );
    let failed = until(&mut events, |e| matches!(e, CallEvent::Failed { .. })).await;
    assert!(matches!(
        failed,
        CallEvent::Failed {
            before_media: true,
            ..
        }
    ));
    wait_for(|| seen.types.lock().unwrap().contains(&Type::Leave)).await;
    drop(call);
}

#[tokio::test]
async fn a_hung_device_open_fails_before_media_and_leaves() {
    let host = audio_host().await;
    let audio = host.addr;
    let server = signalling(Behaviour::Normal, vec![host]).await;
    let signal = server.addr;
    let seen = server.seen.clone();
    let (devices, release) = hung_devices();
    let (call, mut events) = NativeCall::join(join_for(signal, audio), devices);
    let failed = until(&mut events, |e| matches!(e, CallEvent::Failed { .. })).await;
    assert!(matches!(
        failed,
        CallEvent::Failed {
            before_media: true,
            ..
        }
    ));
    wait_for(|| seen.types.lock().unwrap().contains(&Type::Leave)).await;
    tokio::task::spawn_blocking(move || drop(call))
        .await
        .unwrap();
    drop(release);
}

#[tokio::test]
async fn the_engine_answers_leave_while_a_device_hangs() {
    let host = audio_host().await;
    let audio = host.addr;
    let server = signalling(Behaviour::Normal, vec![host]).await;
    let signal = server.addr;
    let seen = server.seen.clone();
    let (devices, release) = hung_devices();
    let (call, mut events) = NativeCall::join(join_for(signal, audio), devices);
    // The subscribe went out, so the devices are opening.
    wait_for(|| seen.types.lock().unwrap().contains(&Type::Subscribe)).await;
    let t = Instant::now();
    tokio::task::spawn_blocking(move || call.leave())
        .await
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    until(&mut events, |e| *e == CallEvent::Left).await;
    drop(release);
}

#[tokio::test]
async fn mute_before_the_join_rides_the_subscribe_frame() {
    let host = audio_host().await;
    let audio = host.addr;
    let server = signalling(Behaviour::Normal, vec![host]).await;
    let signal = server.addr;
    let seen = server.seen.clone();
    let (devices, _played) = devices();
    let (call, mut events) = NativeCall::join(join_for(signal, audio), devices);
    call.mute(true);
    until(&mut events, |e| *e == CallEvent::Live).await;
    assert_eq!(*seen.subscribe_muted.lock().unwrap(), Some(true));
    call.leave();
}

#[tokio::test]
async fn leave_detached_returns_at_once_and_the_call_still_leaves() {
    let Live {
        call,
        mut events,
        seen,
        ..
    } = live_call().await;
    let t = Instant::now();
    call.leave_detached();
    assert!(t.elapsed() < Duration::from_millis(100));
    until(&mut events, |e| *e == CallEvent::Left).await;
    assert!(seen.types.lock().unwrap().contains(&Type::Leave));
}

// ---- video ----

/// Reads events until the local `kind` video state arrives.
async fn local_video(events: &mut CallEvents, kind: VideoKind) -> LocalVideoState {
    match until(
        events,
        |e| matches!(e, CallEvent::LocalVideo { kind: k, .. } if *k == kind),
    )
    .await
    {
        CallEvent::LocalVideo { state, .. } => state,
        _ => unreachable!(),
    }
}

fn decode_frame(data: &[u8]) -> crate::video::I420Frame {
    FakeCodecs
        .decoder()
        .unwrap()
        .decode(data)
        .unwrap()
        .expect("a decodable FakeCodecs frame")
}

#[tokio::test]
async fn a_visible_remote_camera_is_subscribed_and_its_frames_arrive() {
    let mut live = live_video_call().await;
    assert!(live.call.video());
    let frames = live.call.frames();
    let alice = tile("att-alice", VideoKind::Camera);
    live.server
        .push_index(vec![video_source(11, "att-alice", "ext-alice", 600)]);
    let streams = until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;
    assert_eq!(
        streams,
        CallEvent::VideoStreams(vec![RemoteVideo {
            key: alice.clone(),
            external_user_id: "ext-alice".into(),
        }])
    );
    assert_eq!(
        live.server.subscribes().len(),
        1,
        "nothing is subscribed before its tile is visible"
    );

    frames.set_visible(&alice, true);
    let (_, sub) = wait_ids(&live.server, 1, &[0, 11]).await;
    assert_eq!(sub.duplex, Some(SdkStreamServiceType::Rx as i32));

    let (width, height) = host_size(11);
    wait_for(|| {
        frames
            .take(&alice)
            .is_some_and(|f| (f.width, f.height) == (width, height))
    })
    .await;
    live.call.leave();
}

#[tokio::test]
async fn hiding_a_stream_frees_its_section_for_another() {
    let mut live = live_video_call().await;
    let frames = live.call.frames();
    let alice = tile("att-alice", VideoKind::Camera);
    let bob = tile("att-bob", VideoKind::Camera);
    let alice_screen = tile("att-alice", VideoKind::Screen);
    live.server.push_index(vec![
        video_source(11, "att-alice", "ext-alice", 600),
        video_source(12, "att-bob", "ext-bob", 400),
        video_source(21, "att-alice#content", "ext-alice", 1200),
    ]);
    let streams = until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;
    assert_eq!(
        streams,
        CallEvent::VideoStreams(vec![
            RemoteVideo {
                key: alice.clone(),
                external_user_id: "ext-alice".into()
            },
            RemoteVideo {
                key: bob.clone(),
                external_user_id: "ext-bob".into()
            },
            RemoteVideo {
                key: alice_screen.clone(),
                external_user_id: "ext-alice".into()
            },
        ])
    );
    for key in [&alice, &bob, &alice_screen] {
        frames.set_visible(key, true);
    }
    wait_ids(&live.server, 1, &[0, 11, 12, 21]).await;
    for (key, id) in [(&alice, 11), (&bob, 12), (&alice_screen, 21)] {
        let (width, height) = host_size(id);
        wait_for(|| {
            frames
                .take(key)
                .is_some_and(|f| (f.width, f.height) == (width, height))
        })
        .await;
    }

    // Hiding one leaves its section inactive, and its frames stop.
    frames.set_visible(&bob, false);
    let (last, _) = wait_ids(&live.server, 1, &[0, 11, 0, 21]).await;

    // A new stream takes the freed section.
    let carol = tile("att-carol", VideoKind::Camera);
    live.server.push_index(vec![
        video_source(11, "att-alice", "ext-alice", 600),
        video_source(12, "att-bob", "ext-bob", 400),
        video_source(21, "att-alice#content", "ext-alice", 1200),
        video_source(13, "att-carol", "ext-carol", 600),
    ]);
    until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;
    frames.set_visible(&carol, true);
    wait_ids(&live.server, last, &[0, 11, 13, 21]).await;
    let (width, height) = host_size(13);
    wait_for(|| {
        frames
            .take(&carol)
            .is_some_and(|f| (f.width, f.height) == (width, height))
    })
    .await;
    live.call.leave();
}

#[tokio::test]
async fn our_own_sources_are_never_listed() {
    let mut live = live_video_call().await;
    live.server.push_index(vec![
        video_source(5, "att-self", "ext-self", 600),
        video_source(6, "att-self#content", "ext-self", 1200),
        video_source(11, "att-alice", "ext-alice", 600),
    ]);
    let streams = until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;
    assert_eq!(
        streams,
        CallEvent::VideoStreams(vec![RemoteVideo {
            key: tile("att-alice", VideoKind::Camera),
            external_user_id: "ext-alice".into(),
        }])
    );
    assert_eq!(live.server.subscribes().len(), 1);
    live.call.leave();
}

#[tokio::test]
async fn the_camera_is_sent_and_can_be_asked_for_a_keyframe() {
    let mut live = live_video_call().await;
    let frames = live.call.frames();
    live.call.set_video(
        VideoKind::Camera,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Camera).await,
        LocalVideoState::On
    );
    let (shown, sub) = wait_subscribe(&live.server, 0, |s| {
        s.duplex == Some(SdkStreamServiceType::Duplex as i32)
    })
    .await;
    assert_eq!(sub.receive_stream_ids, vec![0]);
    assert_eq!(sub.video, Some((crate::video::CAMERA_KBPS, 15, 320, 180)));

    wait_for(|| live.stats.camera.lock().unwrap().len() >= 3).await;
    let first = {
        let received = live.stats.camera.lock().unwrap();
        assert!(received[0].keyframe, "the first frame is a keyframe");
        received[0].data.clone()
    };
    let decoded = decode_frame(&first);
    assert_eq!((decoded.width, decoded.height), (320, 180));

    // The self view lands in the frame slots.
    frames.set_visible(&TileKey::own(), true);
    wait_for(|| {
        frames
            .take(&TileKey::own())
            .is_some_and(|f| (f.width, f.height) == (320, 180))
    })
    .await;

    // A keyframe request from the host yields a keyframe.
    let before = live.stats.camera.lock().unwrap().len();
    live.host.request_keyframe();
    wait_for(|| {
        let received = live.stats.camera.lock().unwrap();
        received.len() > before && received[before..].iter().any(|f| f.keyframe)
    })
    .await;

    // Off: a receive-only subscribe and the host stops receiving.
    live.call.set_video(VideoKind::Camera, None);
    assert_eq!(
        local_video(&mut live.events, VideoKind::Camera).await,
        LocalVideoState::Off
    );
    wait_subscribe(&live.server, shown + 1, |s| {
        s.duplex == Some(SdkStreamServiceType::Rx as i32) && s.receive_stream_ids == [0]
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stopped = live.stats.camera.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        live.stats.camera.lock().unwrap().len(),
        stopped,
        "the host stops receiving"
    );
    live.call.leave();
}

#[tokio::test]
async fn a_failing_camera_reports_denied_or_failed_and_leaves_audio_alone() {
    let mut live = live_video_call().await;
    live.call.set_video(
        VideoKind::Camera,
        Some(VideoInput {
            open: Box::new(|_| Err(VideoError::PermissionDenied("no camera".into()))),
            fps: 15,
            kbps: 600,
        }),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Camera).await,
        LocalVideoState::Denied
    );
    live.call.set_video(
        VideoKind::Camera,
        Some(VideoInput {
            open: Box::new(|_| Err(VideoError::Source("no camera".into()))),
            fps: 15,
            kbps: 600,
        }),
    );
    match local_video(&mut live.events, VideoKind::Camera).await {
        LocalVideoState::Failed(text) => assert!(text.contains("no camera"), "{text}"),
        other => panic!("expected Failed, got {other:?}"),
    }
    let before = live.stats.received.load(Ordering::Relaxed);
    wait_for(|| live.stats.received.load(Ordering::Relaxed) > before + 5).await;
    live.call.leave();
}

#[tokio::test]
async fn a_resubscribe_the_server_never_answers_keeps_the_call_alive() {
    let mut live = live_video_call().await;
    let frames = live.call.frames();
    let alice = tile("att-alice", VideoKind::Camera);
    live.server
        .push_index(vec![video_source(11, "att-alice", "ext-alice", 600)]);
    until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;

    live.server.ignore_next_subscribe();
    frames.set_visible(&alice, true);
    wait_for(|| live.server.subscribes().len() >= 2).await;

    // The call stays live and audio keeps flowing while the 10 s ack timeout
    // runs out.
    let before = live.stats.received.load(Ordering::Relaxed);
    wait_for(|| live.stats.received.load(Ordering::Relaxed) > before + 50).await;

    // A later change (a second stream) negotiates again and succeeds.
    let bob = tile("att-bob", VideoKind::Camera);
    live.server.push_index(vec![
        video_source(11, "att-alice", "ext-alice", 600),
        video_source(12, "att-bob", "ext-bob", 600),
    ]);
    until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;
    frames.set_visible(&alice, false);
    frames.set_visible(&bob, true);
    let (_, sub) = wait_subscribe(&live.server, 2, |s| {
        s.receive_stream_ids == [0, 12] || s.receive_stream_ids == [0, 11, 12]
    })
    .await;
    assert!(sub.receive_stream_ids.contains(&12));

    // The retry produced a real offer, so the new stream's frames arrive.
    let (width, height) = host_size(12);
    wait_for(|| {
        frames
            .take(&bob)
            .is_some_and(|f| (f.width, f.height) == (width, height))
    })
    .await;
    live.call.leave();
}

#[tokio::test]
async fn a_rejected_resubscribe_answer_keeps_audio_and_video_recovers() {
    let mut live = live_video_call().await;
    let frames = live.call.frames();
    let alice = tile("att-alice", VideoKind::Camera);
    let bob = tile("att-bob", VideoKind::Camera);
    live.server
        .push_index(vec![video_source(11, "att-alice", "ext-alice", 600)]);
    until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;

    // The server answers the subscribe with an SDP the peer rejects.
    live.server.reject_next_subscribe();
    frames.set_visible(&alice, true);
    wait_for(|| live.server.subscribes().len() >= 2).await;

    // The call stays up and audio keeps flowing.
    let before = live.stats.received.load(Ordering::Relaxed);
    wait_for(|| live.stats.received.load(Ordering::Relaxed) > before + 50).await;

    // A later change rolls the failed video state back and negotiates again.
    live.server.push_index(vec![
        video_source(11, "att-alice", "ext-alice", 600),
        video_source(12, "att-bob", "ext-bob", 600),
    ]);
    until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;
    frames.set_visible(&bob, true);
    let (_, sub) = wait_subscribe(&live.server, 2, |s| s.receive_stream_ids == [0, 11, 12]).await;
    assert_eq!(sub.receive_stream_ids, [0, 11, 12]);
    let (width, height) = host_size(12);
    wait_for(|| {
        frames
            .take(&bob)
            .is_some_and(|f| (f.width, f.height) == (width, height))
    })
    .await;
    live.call.leave();
}

#[tokio::test]
async fn a_replaced_camera_ignores_the_old_senders_failure() {
    let mut live = live_video_call().await;
    let (release, blocked) = std::sync::mpsc::channel::<()>();
    let first = VideoInput {
        open: Box::new(move |_| {
            let _ = blocked.recv_timeout(Duration::from_secs(30));
            Err(VideoError::Source("the old camera failed".into()))
        }),
        fps: 15,
        kbps: 600,
    };
    live.call.set_video(VideoKind::Camera, Some(first));
    // Leave the first open blocked, then replace it.
    tokio::time::sleep(Duration::from_millis(200)).await;
    live.call.set_video(
        VideoKind::Camera,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Camera).await,
        LocalVideoState::On
    );

    // The old sender's failure must not turn the new camera off.
    release.send(()).unwrap();
    let end = Instant::now() + Duration::from_millis(700);
    while Instant::now() < end {
        match tokio::time::timeout(Duration::from_millis(50), live.events.next()).await {
            Ok(Some(CallEvent::LocalVideo {
                kind: VideoKind::Camera,
                state,
            })) => panic!("the old sender changed the camera: {state:?}"),
            Ok(Some(_)) | Err(_) => {}
            Ok(None) => break,
        }
    }
    let frames = live.call.frames();
    frames.set_visible(&TileKey::own(), true);
    wait_for(|| frames.take(&TileKey::own()).is_some()).await;
    live.call.leave();
}

#[tokio::test]
async fn peer_keyframe_requests_are_rate_limited() {
    let mut live = live_video_call().await;
    live.call.set_video(
        VideoKind::Camera,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Camera).await,
        LocalVideoState::On
    );
    wait_for(|| live.stats.camera.lock().unwrap().len() >= 3).await;

    // The first request yields a keyframe.
    let before = live.stats.camera.lock().unwrap().len();
    live.host.request_keyframe();
    wait_for(|| {
        let received = live.stats.camera.lock().unwrap();
        received.len() > before && received[before..].iter().any(|f| f.keyframe)
    })
    .await;
    let after = live.stats.camera.lock().unwrap().len();

    // A second request within the second is ignored.
    live.host.request_keyframe();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let received = live.stats.camera.lock().unwrap();
    assert!(
        !received[after..].iter().any(|f| f.keyframe),
        "a forced keyframe inside the rate limit"
    );
    drop(received);
    live.call.leave();
}

#[tokio::test]
async fn replacing_a_screen_share_waits_for_the_old_child_to_leave() {
    let host = audio_host().await;
    let first_content = audio_host().await;
    let second_content = audio_host().await;
    let server = signalling(
        Behaviour::Normal,
        vec![host.clone(), first_content, second_content],
    )
    .await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;

    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    wait_for(|| live.server.joins().len() >= 2).await;

    // The old child's leave ack is withheld, so its leave takes the timeout.
    live.server.hold_next_content_leave();
    let started = Instant::now();
    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        live.server.joins().len(),
        2,
        "the new share joined before the old child left"
    );

    wait_for(|| live.server.joins().len() >= 3).await;
    assert!(
        started.elapsed() >= Duration::from_millis(800),
        "the new share joined before the old child's leave finished: {:?}",
        started.elapsed()
    );
    let timeline = live.server.timeline();
    let leave = timeline
        .iter()
        .position(|e| e.starts_with("leave:") && e.ends_with("#content"))
        .unwrap_or_else(|| panic!("no content leave in {timeline:?}"));
    let second_join = timeline
        .iter()
        .enumerate()
        .filter(|(_, e)| e.starts_with("join:") && e.ends_with("#content"))
        .map(|(index, _)| index)
        .nth(1)
        .unwrap_or_else(|| panic!("no second content join in {timeline:?}"));
    assert!(
        leave < second_join,
        "the new share joined before the old left: {timeline:?}"
    );
    live.call.leave();
}

#[tokio::test]
async fn audio_is_undisturbed_while_a_remote_camera_plays() {
    let Live {
        call,
        mut events,
        stats,
        played,
        server,
        ..
    } = live_video_call().await;
    let frames = call.frames();
    let alice = tile("att-alice", VideoKind::Camera);
    server.push_index(vec![video_source(11, "att-alice", "ext-alice", 600)]);
    until(&mut events, |e| matches!(e, CallEvent::VideoStreams(_))).await;
    frames.set_visible(&alice, true);
    wait_ids(&server, 1, &[0, 11]).await;
    wait_for(|| frames.take(&alice).is_some()).await;

    host_tone_is_played(&played).await;
    microphone_tone_arrives(&stats).await;
    call.leave();
}

#[tokio::test]
async fn a_screen_share_runs_on_a_second_connection() {
    let own = TileKey::own_screen();
    let host = audio_host().await;
    let content_host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone(), content_host.clone()]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;
    live.call.frames().set_visible(&own, true);

    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    // The self preview comes from the share's own capture, into this call.
    let frames = live.call.frames();
    wait_for(|| frames.take(&own).is_some()).await;
    wait_for(|| live.server.joins().len() >= 2).await;
    assert!(
        live.server.joins()[1].ends_with("#content"),
        "the share's join token carries #content: {:?}",
        live.server.joins()[1]
    );
    wait_for(|| !content_host.stats.camera.lock().unwrap().is_empty()).await;
    let (_, sub) = wait_subscribe(&live.server, 0, |s| {
        s.token.ends_with("#content") && s.duplex == Some(SdkStreamServiceType::Duplex as i32)
    })
    .await;
    assert_eq!(sub.attendee.as_deref(), Some("att-self#content"));
    assert_eq!(
        sub.video,
        Some((
            crate::video::SCREEN_KBPS,
            crate::video::SCREEN_FPS,
            crate::video::SCREEN_WIDTH,
            crate::video::SCREEN_HEIGHT,
        ))
    );

    // Stopping the share leaves the child connection.
    live.call.set_video(VideoKind::Screen, None);
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::Off
    );
    wait_for(|| live.server.leaves() >= 1).await;

    // Starting it again and leaving the parent ends the child too.
    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    let t = Instant::now();
    tokio::task::spawn_blocking(move || live.call.leave())
        .await
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
    wait_for(|| live.server.leaves() >= 3).await;
}

#[tokio::test]
async fn a_still_shared_region_reaches_the_call_and_late_viewers() {
    let host = audio_host().await;
    let content_host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone(), content_host.clone()]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;

    // The only captured frame is encoded before the share is negotiated.
    live.call.set_video(
        VideoKind::Screen,
        Some(crate::video::source::StillSource::input(666, 434)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    let seen = || content_host.stats.camera.lock().unwrap().len();
    wait_for(|| seen() >= 1).await;
    {
        let received = content_host.stats.camera.lock().unwrap();
        assert!(received[0].keyframe);
        let shown = decode_frame(&received[0].data);
        assert_eq!((shown.width, shown.height), (666, 434));
    }

    // Two viewers ask within the rate limit: the second is answered late,
    // not dropped, since no later frame would bring it a picture.
    content_host.request_keyframe();
    wait_for(|| seen() >= 2).await;
    content_host.request_keyframe();
    wait_for(|| seen() >= 3).await;
    assert!(
        content_host
            .stats
            .camera
            .lock()
            .unwrap()
            .iter()
            .all(|f| f.keyframe)
    );
    live.call.leave();
}

/// The share's keyframe was sent before this viewer subscribed, and its
/// picture is still, so no later frame shows the viewer that one is missing.
#[tokio::test]
async fn a_viewer_asks_for_the_picture_of_a_still_share() {
    let mut live = live_video_call().await;
    live.stats.still.store(true, Ordering::Relaxed);
    let frames = live.call.frames();
    let share = tile("att-alice", VideoKind::Screen);
    live.server
        .push_index(vec![video_source(3, "att-alice#content", "ext-alice", 600)]);
    until(&mut live.events, |e| {
        matches!(e, CallEvent::VideoStreams(_))
    })
    .await;
    frames.set_visible(&share, true);
    wait_ids(&live.server, 1, &[0, 3]).await;
    let (width, height) = host_size(3);
    wait_for(|| {
        frames
            .take(&share)
            .is_some_and(|f| (f.width, f.height) == (width, height))
    })
    .await;
    live.call.leave();
}

/// A window is shared and stopped, then another one, a few times over: each
/// takes over the section of the one before on a new source. The sources
/// start at random sequence numbers, so several rounds are needed for one to
/// start below the one before it.
async fn later_shares_show(still: bool) {
    let mut live = live_video_call().await;
    live.stats.still.store(still, Ordering::Relaxed);
    live.stats.new_sources.store(true, Ordering::Relaxed);
    let frames = live.call.frames();
    let share = tile("att-alice", VideoKind::Screen);
    let mut from = 1;
    for id in [3, 5, 7, 9, 11, 13] {
        live.server.push_index(vec![video_source(
            id,
            "att-alice#content",
            "ext-alice",
            600,
        )]);
        until(
            &mut live.events,
            |e| matches!(e, CallEvent::VideoStreams(v) if !v.is_empty()),
        )
        .await;
        frames.set_visible(&share, true);
        from = wait_ids(&live.server, from, &[0, id]).await.0 + 1;
        let (width, height) = host_size(id);
        wait_for(|| {
            frames
                .take(&share)
                .is_some_and(|f| (f.width, f.height) == (width, height))
        })
        .await;
        live.server.push_index(Vec::new());
        until(
            &mut live.events,
            |e| matches!(e, CallEvent::VideoStreams(v) if v.is_empty()),
        )
        .await;
        frames.set_visible(&share, false);
        from = wait_ids(&live.server, from, &[0, 0]).await.0 + 1;
    }
    live.call.leave();
}

#[tokio::test]
async fn a_viewer_sees_each_moving_share_after_the_one_before_stopped() {
    later_shares_show(false).await;
}

#[tokio::test]
async fn a_viewer_sees_each_still_share_after_the_one_before_stopped() {
    later_shares_show(true).await;
}

/// The media service seats every share of this person as the same attendee,
/// so a share started right after a stop waits for the stopped one to leave.
#[tokio::test]
async fn a_second_share_after_a_stop_waits_for_the_first_to_leave() {
    let host = audio_host().await;
    let first = audio_host().await;
    let second = audio_host().await;
    let server = signalling(
        Behaviour::Normal,
        vec![host.clone(), first.clone(), second.clone()],
    )
    .await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;

    live.call.set_video(
        VideoKind::Screen,
        Some(crate::video::source::StillSource::input(666, 434)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    wait_for(|| !first.stats.camera.lock().unwrap().is_empty()).await;

    // The stopped share's leave takes its timeout; the owner hears Off now.
    live.server.hold_next_content_leave();
    live.call.set_video(VideoKind::Screen, None);
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::Off
    );
    let stopped = Instant::now();
    live.call.set_video(
        VideoKind::Screen,
        Some(crate::video::source::StillSource::input(320, 180)),
    );
    // Nothing of the stopped share is reported in between.
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    assert!(
        stopped.elapsed() >= Duration::from_millis(800),
        "the second share started {:?} after the stop, before the first had left",
        stopped.elapsed()
    );
    wait_for(|| !second.stats.camera.lock().unwrap().is_empty()).await;
    let shown = decode_frame(&second.stats.camera.lock().unwrap()[0].data);
    assert_eq!((shown.width, shown.height), (320, 180));
    live.call.leave();
}

/// A call sharing a moving screen, and what the share's host received. The
/// server never answers the share's LEAVE, so its connection stays up until
/// the leave times out.
async fn sharing_with_a_held_leave() -> (Live, Arc<HostStats>) {
    let host = audio_host().await;
    let content = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone(), content.clone()]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;
    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    wait_for(|| content.stats.camera.lock().unwrap().len() >= 3).await;
    live.server.hold_next_content_leave();
    (live, content.stats)
}

/// Nothing sent from now on reaches the share's host. What was sent before
/// may still be on its way, so it gets a moment to land.
async fn assert_no_more_frames(share: &HostStats) {
    tokio::time::sleep(Duration::from_millis(100)).await;
    let landed = share.camera.lock().unwrap().len();
    tokio::time::sleep(Duration::from_millis(600)).await;
    let later = share.camera.lock().unwrap().len();
    assert_eq!(later - landed, 0, "frames sent after the share was over");
}

#[tokio::test]
async fn a_stopped_share_sends_no_frame_after_off() {
    let (mut live, share) = sharing_with_a_held_leave().await;
    live.call.set_video(VideoKind::Screen, None);
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::Off
    );
    assert_no_more_frames(&share).await;
    live.call.leave();
}

#[tokio::test]
async fn a_share_sends_no_frame_after_the_owner_left() {
    let (live, share) = sharing_with_a_held_leave().await;
    let Live { call, .. } = live;
    tokio::task::spawn_blocking(move || call.leave())
        .await
        .unwrap();
    assert_no_more_frames(&share).await;
}

/// The same when the call ends on its own: its connection is gone, and the
/// share's own one is still up.
#[tokio::test]
async fn a_share_sends_no_frame_after_the_call_dropped() {
    let (mut live, share) = sharing_with_a_held_leave().await;
    live.server.seen.drop_owner.notify_one();
    until(&mut live.events, |e| {
        matches!(
            e,
            CallEvent::Dropped { .. } | CallEvent::Failed { .. } | CallEvent::Left
        )
    })
    .await;
    assert_no_more_frames(&share).await;
}

/// A screen capture that tells when it was closed.
struct ClosingSource {
    inner: crate::video::source::StillSource,
    closed: Arc<AtomicBool>,
}

impl crate::video::source::VideoSource for ClosingSource {
    fn start(&mut self, out: crate::video::FrameTx) -> Result<(), VideoError> {
        self.inner.start(out)
    }
}

impl Drop for ClosingSource {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
    }
}

#[tokio::test]
async fn a_stopped_share_stops_capturing_before_it_has_left() {
    let host = audio_host().await;
    let content = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone(), content]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;
    let closed = Arc::new(AtomicBool::new(false));
    let flag = closed.clone();
    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput {
            open: Box::new(move |_| {
                let inner = crate::video::source::StillSource {
                    width: 320,
                    height: 180,
                    out: None,
                };
                Ok((
                    Box::new(ClosingSource {
                        inner,
                        closed: flag,
                    }),
                    320,
                    180,
                ))
            }),
            fps: 15,
            kbps: 600,
        }),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    live.server.hold_next_content_leave();
    let stopped = Instant::now();
    live.call.set_video(VideoKind::Screen, None);
    wait_for(|| closed.load(Ordering::Relaxed)).await;
    assert!(
        stopped.elapsed() < Duration::from_millis(700),
        "the capture ran on for {:?}, until the share had left",
        stopped.elapsed()
    );
    live.call.leave();
}

/// A stop and the start after it can reach the engine together. Each gets its
/// answer, so the owner can tell a dismissed dialog from the stop before it.
#[tokio::test]
async fn a_stop_and_a_dismissed_start_right_after_it_are_both_answered() {
    let (mut live, _share) = sharing_with_a_held_leave().await;
    live.call.set_video(VideoKind::Screen, None);
    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput {
            open: Box::new(|_| Err(VideoError::Cancelled)),
            fps: 15,
            kbps: 600,
        }),
    );
    for answer in ["the stop", "the dismissed start"] {
        assert_eq!(
            local_video(&mut live.events, VideoKind::Screen).await,
            LocalVideoState::Off,
            "{answer}"
        );
    }
    live.call.leave();
}

#[tokio::test]
async fn a_denied_screen_share_reports_denied() {
    let host = audio_host().await;
    let content_host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone(), content_host]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;

    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput {
            open: Box::new(|_| Err(VideoError::PermissionDenied("no screen recording".into()))),
            fps: 15,
            kbps: 600,
        }),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::Denied
    );
    live.call.leave();
}

#[tokio::test]
async fn a_dismissed_system_share_dialog_reports_off_not_denied() {
    let host = audio_host().await;
    let content_host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone(), content_host]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;

    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput {
            open: Box::new(|_| Err(VideoError::Cancelled)),
            fps: 15,
            kbps: 600,
        }),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::Off
    );
    live.call.leave();
}

#[tokio::test]
async fn a_screen_capture_that_fails_mid_share_reports_failed() {
    let host = audio_host().await;
    let content_host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone(), content_host]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut live = live_from(host, server, devices, played).await;

    live.call.set_video(
        VideoKind::Screen,
        Some(VideoInput {
            open: Box::new(|events| {
                let (width, height) = (320, 180);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(600));
                    events(crate::video::capture::CaptureEvent::Failed(
                        "the display went away".into(),
                    ));
                });
                Ok((
                    Box::new(crate::video::SyntheticSource::new(width, height, 15)),
                    width,
                    height,
                ))
            }),
            fps: 15,
            kbps: 600,
        }),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Screen).await,
        LocalVideoState::On
    );
    match local_video(&mut live.events, VideoKind::Screen).await {
        LocalVideoState::Failed(text) => assert!(text.contains("display"), "{text}"),
        other => panic!("expected Failed, got {other:?}"),
    }
    live.call.leave();
}

#[tokio::test]
async fn a_screen_share_without_a_content_join_fails() {
    let host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone()]).await;
    let (mut devices, played) = devices();
    devices.video = Some(Arc::new(FakeCodecs));
    let mut join = join_for(server.addr, host.addr);
    join.content = MediaCapability::None;
    let (call, mut events) = NativeCall::join(join, devices);
    assert_eq!(next(&mut events).await, CallEvent::Connecting);
    until(&mut events, |e| *e == CallEvent::Live).await;
    call.set_video(
        VideoKind::Screen,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    match local_video(&mut events, VideoKind::Screen).await {
        LocalVideoState::Failed(text) => assert!(!text.is_empty()),
        other => panic!("expected Failed, got {other:?}"),
    }
    let _ = played;
    call.leave();
}

#[tokio::test]
async fn without_codecs_video_is_unavailable() {
    let mut live = live_call().await;
    assert!(!live.call.video());
    live.server
        .push_index(vec![video_source(11, "att-alice", "ext-alice", 600)]);
    let before = live.server.subscribes().len();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        live.server.subscribes().len(),
        before,
        "an index with sources starts no resubscribe"
    );
    while let Ok(Some(event)) =
        tokio::time::timeout(Duration::from_millis(100), live.events.next()).await
    {
        assert!(!matches!(event, CallEvent::VideoStreams(_)), "{event:?}");
    }
    live.call
        .set_video(VideoKind::Camera, Some(VideoInput::test_pattern(64, 36, 5)));
    assert_eq!(
        local_video(&mut live.events, VideoKind::Camera).await,
        LocalVideoState::Failed("video is not available".into())
    );
    live.call.leave();
}

#[tokio::test]
async fn leaving_with_video_running_joins_the_threads() {
    let mut live = live_video_call().await;
    let frames = live.call.frames();
    let alice = tile("att-alice", VideoKind::Camera);
    live.server
        .push_index(vec![video_source(11, "att-alice", "ext-alice", 600)]);
    frames.set_visible(&alice, true);
    live.call.set_video(
        VideoKind::Camera,
        Some(VideoInput::test_pattern(320, 180, 15)),
    );
    assert_eq!(
        local_video(&mut live.events, VideoKind::Camera).await,
        LocalVideoState::On
    );
    wait_for(|| live.server.subscribes().len() >= 2).await;
    wait_for(|| live.stats.camera.lock().unwrap().len() >= 2).await;
    let t = Instant::now();
    tokio::task::spawn_blocking(move || live.call.leave())
        .await
        .unwrap();
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

fn plain_join(content: MediaCapability) -> NativeCallJoin {
    NativeCallJoin {
        meeting_id: "m".into(),
        attendee_id: "a".into(),
        external_user_id: "e".into(),
        join_token: SecretText::new("t0ken-value"),
        signaling_url: "wss://s.example.test/control/m".into(),
        audio_host_url: "a.example.test:443".into(),
        video: MediaCapability::SendReceive,
        content,
        turn_control_url: Some("https://turn.example.test/v2/turn_sessions".into()),
        gestures: Some(Arc::new(domain::test_support::FakeGestureCodec)),
    }
}

#[test]
fn content_join_is_a_second_attendee_of_the_same_meeting() {
    let j = super::call::content_join(&plain_join(MediaCapability::SendReceive))
        .expect("content may be sent");
    assert_eq!(&*j.meeting_id, "m");
    assert_eq!(&*j.attendee_id, "a#content");
    assert_eq!(&*j.external_user_id, "e");
    assert_eq!(j.join_token.expose(), "t0ken-value#content");
    assert_eq!(&*j.signaling_url, "wss://s.example.test/control/m");
    assert_eq!(&*j.audio_host_url, "a.example.test:443");
    assert_eq!(
        j.turn_control_url.as_deref(),
        Some("https://turn.example.test/v2/turn_sessions")
    );
    assert_eq!(j.video, MediaCapability::Send);
    assert_eq!(j.content, MediaCapability::Send);
    // The screen share's attendee never raises a hand or reacts.
    assert!(j.gestures.is_none());
    let d = format!("{j:?}");
    assert!(!d.contains("t0ken-value"), "{d}");
}

#[test]
fn content_join_needs_content_send() {
    for cap in [MediaCapability::None, MediaCapability::Receive] {
        assert!(
            super::call::content_join(&plain_join(cap)).is_none(),
            "{cap:?}"
        );
    }
    for cap in [MediaCapability::Send, MediaCapability::SendReceive] {
        assert!(
            super::call::content_join(&plain_join(cap)).is_some(),
            "{cap:?}"
        );
    }
}

fn gesture(sender: &str, data: &[u8]) -> SdkDataMessagePayload {
    SdkDataMessagePayload {
        topic: Some("gesture".into()),
        data: Some(data.to_vec()),
        sender_attendee_id: Some(sender.into()),
        sender_external_user_id: Some(format!("ext-{sender}")),
        ..Default::default()
    }
}

fn sent_gestures(server: &SignalServer) -> Vec<String> {
    server
        .data()
        .into_iter()
        .filter(|(t, _)| t == "gesture")
        .map(|(_, d)| String::from_utf8_lossy(&d).to_string())
        .collect()
}

#[tokio::test]
async fn going_live_announces_us_with_the_hand_down() {
    let live = live_call().await;
    wait_for(|| sent_gestures(&live.server) == ["hello"]).await;
    live.call.leave();
}

#[tokio::test]
async fn the_hand_and_reactions_are_sent_as_data_messages() {
    let live = live_call().await;
    wait_for(|| sent_gestures(&live.server) == ["hello"]).await;
    live.call.set_hand(true);
    wait_for(|| sent_gestures(&live.server) == ["hello", "hand:up"]).await;
    live.call.send_reaction("heart");
    live.call.set_hand(false);
    // One engine pass sends the hand before the queued reactions, so the
    // last two may come in either order.
    wait_for(|| sent_gestures(&live.server).len() == 4).await;
    let mut sent = sent_gestures(&live.server);
    sent[2..].sort();
    assert_eq!(sent, ["hello", "hand:up", "hand:down", "react:heart"]);
    live.call.leave();
}

#[tokio::test]
async fn a_hand_raised_before_live_is_sent_after_the_hello() {
    let host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone()]).await;
    let (devices, played) = devices();
    let (call, mut events) = NativeCall::join(join_for(server.addr, host.addr), devices);
    call.set_hand(true);
    until(&mut events, |e| *e == CallEvent::Live).await;
    wait_for(|| sent_gestures(&server) == ["hello", "hand:up"]).await;
    drop(played);
    call.leave();
}

#[tokio::test]
async fn other_attendees_hands_and_reactions_become_events_and_our_own_are_ignored() {
    let mut live = live_call().await;
    wait_for(|| sent_gestures(&live.server) == ["hello"]).await;
    live.server.push_data(vec![
        gesture("att-self", b"hand:up"),
        gesture("att-host", b"hand:up"),
        gesture("att-host", b"react:tada"),
        gesture("att-host", &[0xff, 0xfe]),
    ]);
    let e = until(&mut live.events, |e| matches!(e, CallEvent::Hand { .. })).await;
    assert_eq!(
        e,
        CallEvent::Hand {
            attendee_id: "att-host".into(),
            external_user_id: "ext-att-host".into(),
            up: true,
        }
    );
    let e = next(&mut live.events).await;
    assert_eq!(
        e,
        CallEvent::Reaction {
            attendee_id: "att-host".into(),
            external_user_id: "ext-att-host".into(),
            emoji: "tada".into(),
        }
    );
    live.call.leave();
}

#[tokio::test]
async fn a_state_request_is_answered_with_our_current_hand() {
    let live = live_call().await;
    wait_for(|| sent_gestures(&live.server) == ["hello"]).await;
    live.call.set_hand(true);
    wait_for(|| sent_gestures(&live.server) == ["hello", "hand:up"]).await;
    live.server.push_data(vec![gesture("att-host", b"want")]);
    wait_for(|| sent_gestures(&live.server) == ["hello", "hand:up", "hand:up"]).await;
    live.call.leave();
}

#[tokio::test]
async fn pending_reactions_are_bounded() {
    let host = audio_host().await;
    let server = signalling(Behaviour::Normal, vec![host.clone()]).await;
    let (devices, played) = devices();
    let (call, mut events) = NativeCall::join(join_for(server.addr, host.addr), devices);
    for i in 0..100 {
        call.send_reaction(&format!("r{i}"));
    }
    until(&mut events, |e| *e == CallEvent::Live).await;
    wait_for(|| sent_gestures(&server).len() > 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let reactions = sent_gestures(&server).len() - 1;
    assert!(
        reactions <= super::call::MAX_PENDING_REACTIONS,
        "{reactions}"
    );
    drop(played);
    call.leave();
}

//! The composer's clip recorder backend: `calls`' capture behind
//! `components`' [`ClipBackend`].
//!
//! Audio clips are an AAC `.m4a` written by `AudioClip` (macOS only, where
//! the writer exists). Camera and screen clips are an `.mp4` (H.264 and
//! Opus) written by `VideoClip`; the camera exists on macOS, the screen on
//! macOS, Windows and Linux (Linux asks the portal's picker). Each platform
//! offers only what works there; without any kind the composer has no record
//! button.
//!
//! A video clip starts on its own thread: opening it can wait for a
//! permission prompt or the share dialog. The thread then sleeps on its
//! command channel until the clip is stopped, cancelled or ended by itself
//! (the length cap); nothing polls.

use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use calls::clip::video::{ClipSource, VideoClip, VideoClipError, VideoClipOptions};
use calls::clip::{AudioClip, ClipCallbacks, ClipError};
use components::clip_recorder::{
    ClipBackend, ClipCapture, ClipRecorderBackend, ClipRequest, Level, RecordKind, RecordedClip,
    RecorderEvents, RecorderFailure,
};
use gpui::App;

/// What this platform records, the default first.
#[cfg(target_os = "macos")]
const KINDS: &[RecordKind] = &[RecordKind::Audio, RecordKind::Camera, RecordKind::Screen];
#[cfg(target_os = "windows")]
const KINDS: &[RecordKind] = &[RecordKind::Camera, RecordKind::Screen];
#[cfg(target_os = "linux")]
const KINDS: &[RecordKind] = &[RecordKind::Screen];
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
const KINDS: &[RecordKind] = &[];

/// The calls settings a clip reuses: microphone, camera, OpenH264.
struct Devices {
    microphone: Option<String>,
    camera: Option<String>,
    openh264: bool,
}

impl Devices {
    /// The choices of Settings, Calls (the defaults without a settings store).
    fn chosen(cx: &App) -> Self {
        match cx.try_global::<settings::SettingsStore>() {
            Some(s) => {
                let c = &s.current().calls;
                Self {
                    microphone: c.input_device.clone(),
                    camera: c.camera.clone(),
                    openh264: c.openh264,
                }
            }
            None => Self {
                microphone: None,
                camera: None,
                openh264: true,
            },
        }
    }
}

struct CallsBackend;

fn audio_failure(e: ClipError) -> RecorderFailure {
    match e {
        ClipError::Denied => RecorderFailure::Denied,
        ClipError::Device(why) => {
            crate::log::warn(&format!("clip: microphone failed: {why}"));
            RecorderFailure::Device
        }
        ClipError::Write(why) => {
            crate::log::warn(&format!("clip: writing failed: {why}"));
            RecorderFailure::Write
        }
        ClipError::Unsupported => RecorderFailure::Unsupported,
    }
}

/// Maps a video clip error; a refusal names what was refused.
fn video_failure(e: VideoClipError, kind: RecordKind) -> RecorderFailure {
    match e {
        VideoClipError::PermissionDenied => match kind {
            RecordKind::Audio => RecorderFailure::Denied,
            RecordKind::Camera => RecorderFailure::CameraDenied,
            RecordKind::Screen => RecorderFailure::ScreenDenied,
        },
        VideoClipError::NoDevice(why) => {
            crate::log::warn(&format!("clip: capture failed: {why}"));
            RecorderFailure::Device
        }
        VideoClipError::EncoderUnavailable(why) => {
            crate::log::warn(&format!("clip: no encoder: {why}"));
            RecorderFailure::Unsupported
        }
        VideoClipError::Cancelled => RecorderFailure::Cancelled,
        VideoClipError::Io(why) => {
            crate::log::warn(&format!("clip: writing failed: {why}"));
            RecorderFailure::Write
        }
    }
}

type SharedEvents = Arc<Mutex<Option<RecorderEvents>>>;

struct AudioCapture(AudioClip);

impl ClipCapture for AudioCapture {
    fn stop(&mut self) {
        self.0.stop();
    }
    fn cancel(&mut self) {
        self.0.cancel();
    }
}

fn start_audio(request: ClipRequest, events: RecorderEvents, mic: Option<String>) -> AudioCapture {
    let events: SharedEvents = Arc::new(Mutex::new(Some(events)));
    let on_end = events.clone();
    let file = request.path.clone();
    let callbacks = ClipCallbacks {
        on_level: Box::new(move |l| {
            if let Some(e) = events
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_mut()
            {
                e.level(Level {
                    elapsed_ms: l.elapsed_ms,
                    peak: l.level,
                });
            }
        }),
        on_end: Box::new(move |r| {
            let taken = on_end.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(e) = taken {
                e.finish(
                    r.map(|duration_ms| RecordedClip {
                        path: file,
                        duration_ms,
                        kind: RecordKind::Audio,
                    })
                    .map_err(audio_failure),
                );
            }
        }),
    };
    AudioCapture(AudioClip::record(request.path, mic, callbacks))
}

/// What the clip's thread is told.
enum Command {
    Stop,
    Cancel,
}

struct VideoCapture(Sender<Command>);

impl ClipCapture for VideoCapture {
    fn stop(&mut self) {
        let _ = self.0.send(Command::Stop);
    }
    fn cancel(&mut self) {
        let _ = self.0.send(Command::Cancel);
    }
}

impl Drop for VideoCapture {
    /// A capture that goes away without a verdict drops its recording; the
    /// thread would otherwise wait for a command no one sends.
    fn drop(&mut self) {
        let _ = self.0.send(Command::Cancel);
    }
}

fn start_video(request: ClipRequest, events: RecorderEvents, devices: Devices) -> VideoCapture {
    let (tx, rx) = channel::<Command>();
    let ended = tx.clone();
    let kind = request.kind;
    let spawned = std::thread::Builder::new()
        .name("clip-video".into())
        .spawn(move || {
            let events: SharedEvents = Arc::new(Mutex::new(Some(events)));
            let level_events = events.clone();
            let source = match kind {
                RecordKind::Camera => ClipSource::Camera(devices.camera),
                _ => ClipSource::Screen(None),
            };
            let mut opts = VideoClipOptions::new(request.path, source);
            opts.microphone = devices.microphone;
            opts.codec_dir = crate::video_codecs::codec_dir();
            opts.openh264 = devices.openh264;
            opts.on_level = Some(Box::new(move |l| {
                if let Some(e) = level_events
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_mut()
                {
                    e.level(Level {
                        elapsed_ms: l.elapsed_ms,
                        peak: l.level,
                    });
                }
            }));
            opts.on_ended = Some(Box::new(move || {
                let _ = ended.send(Command::Stop);
            }));
            let finish = |r: Result<RecordedClip, RecorderFailure>| {
                let taken = events.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(e) = taken {
                    e.finish(r);
                }
            };
            let clip = match VideoClip::start(opts) {
                Ok(c) => c,
                Err(e) => return finish(Err(video_failure(e, kind))),
            };
            // Sleeps until told; a dropped capture ends the wait and the
            // clip's drop cancels it.
            match rx.recv() {
                Ok(Command::Stop) => finish(
                    clip.stop()
                        .map(|v| RecordedClip {
                            path: v.path,
                            duration_ms: duration_ms(v.duration),
                            kind,
                        })
                        .map_err(|e| video_failure(e, kind)),
                ),
                Ok(Command::Cancel) => clip.cancel(),
                Err(_) => drop(clip),
            }
        });
    if let Err(e) = spawned {
        crate::log::warn(&format!("clip: no capture thread: {e}"));
    }
    VideoCapture(tx)
}

fn duration_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl ClipBackend for CallsBackend {
    fn kinds(&self) -> &[RecordKind] {
        KINDS
    }

    fn device_name(&self, cx: &App) -> Option<String> {
        calls::native::input_device_label(Devices::chosen(cx).microphone.as_deref())
    }

    fn start(
        &self,
        request: ClipRequest,
        events: RecorderEvents,
        cx: &App,
    ) -> Box<dyn ClipCapture> {
        let devices = Devices::chosen(cx);
        match request.kind {
            RecordKind::Audio => Box::new(start_audio(request, events, devices.microphone)),
            RecordKind::Camera | RecordKind::Screen => {
                Box::new(start_video(request, events, devices))
            }
        }
    }
}

/// Gives the composer its record button, when this platform records a kind.
pub fn install(cx: &mut App) {
    if !KINDS.is_empty() {
        cx.set_global(ClipRecorderBackend(Rc::new(CallsBackend)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_names_what_was_refused() {
        let denied = |k| video_failure(VideoClipError::PermissionDenied, k);
        assert_eq!(denied(RecordKind::Audio), RecorderFailure::Denied);
        assert_eq!(denied(RecordKind::Camera), RecorderFailure::CameraDenied);
        assert_eq!(denied(RecordKind::Screen), RecorderFailure::ScreenDenied);
    }

    #[test]
    fn a_dismissed_share_dialog_is_not_a_failure() {
        let k = RecordKind::Screen;
        assert_eq!(
            video_failure(VideoClipError::Cancelled, k),
            RecorderFailure::Cancelled
        );
        assert_eq!(
            video_failure(VideoClipError::Io("x".into()), k),
            RecorderFailure::Write
        );
        assert_eq!(
            video_failure(VideoClipError::NoDevice("x".into()), k),
            RecorderFailure::Device
        );
        assert_eq!(
            video_failure(VideoClipError::EncoderUnavailable("x".into()), k),
            RecorderFailure::Unsupported
        );
    }

    #[test]
    fn the_platform_offers_what_it_can_record() {
        assert_eq!(
            KINDS.contains(&RecordKind::Audio),
            cfg!(target_os = "macos")
        );
        assert_eq!(
            KINDS.contains(&RecordKind::Camera),
            cfg!(any(target_os = "macos", target_os = "windows"))
        );
    }
}

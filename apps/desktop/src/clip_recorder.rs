//! The composer's clip recorder backend: `calls`' microphone and AAC writer
//! behind `components`' [`ClipBackend`]. Installed on macOS only, where the
//! writer exists; elsewhere the composer has no record button.

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

use calls::clip::{AudioClip, ClipCallbacks, ClipError};
use components::clip_recorder::{
    ClipBackend, ClipCapture, ClipRecorderBackend, Level, RecordedClip, RecorderEvents,
    RecorderFailure,
};
use gpui::App;

/// The microphone chosen for calls (Settings › Calls), `None` for the
/// system default.
fn chosen_microphone(cx: &App) -> Option<String> {
    cx.try_global::<settings::SettingsStore>()
        .and_then(|s| s.current().calls.input_device.clone())
}

struct CallsBackend;

struct Capture(AudioClip);

impl ClipCapture for Capture {
    fn stop(&mut self) {
        self.0.stop();
    }
    fn cancel(&mut self) {
        self.0.cancel();
    }
}

fn failure(e: ClipError) -> RecorderFailure {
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

impl ClipBackend for CallsBackend {
    fn device_name(&self, cx: &App) -> Option<String> {
        calls::native::input_device_label(chosen_microphone(cx).as_deref())
    }

    fn start(&self, path: PathBuf, events: RecorderEvents, cx: &App) -> Box<dyn ClipCapture> {
        let events = Arc::new(Mutex::new(Some(events)));
        let on_end = events.clone();
        let file = path.clone();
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
                        })
                        .map_err(failure),
                    );
                }
            }),
        };
        Box::new(Capture(AudioClip::record(
            path,
            chosen_microphone(cx),
            callbacks,
        )))
    }
}

/// Gives the composer its record button (macOS: the AAC writer is there).
pub fn install(cx: &mut App) {
    if cfg!(target_os = "macos") {
        cx.set_global(ClipRecorderBackend(Rc::new(CallsBackend)));
    }
}

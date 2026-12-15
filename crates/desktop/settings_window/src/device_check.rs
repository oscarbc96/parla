//! Settings › Calls device checks: the camera list, the camera preview and
//! the microphone's input level. The app uses `calls` (AVFoundation through
//! the video sender's self-view path, cpal through the clip worker); tests
//! install a fake as the [`DeviceChecks`] global.
//!
//! Nothing here starts on its own: the page calls [`DeviceCheck::preview`]
//! and [`DeviceCheck::level`] only after a press, and dropping what they
//! return stops the device. Dropping may wait for a thread, so the page drops
//! it off the main thread.

use std::sync::{Arc, Mutex, PoisonError};

use calls::clip::{AudioClip, ClipCallbacks, ClipError};
use calls::frames::VideoFrames;
use calls::video::{SenderEvent, VideoError, VideoInput, VideoSender};
use gpui::{App, Global};

/// Why a check ended by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckEnd {
    /// The system refused camera or microphone access.
    Denied,
    /// The device failed or is missing.
    Failed,
    /// The meter reached its time limit.
    Done,
}

/// Called once when a check ends by itself; any thread.
pub type OnEnd = Box<dyn FnOnce(CheckEnd) + Send>;
/// Called with each level (0 to 1); any thread, must not block.
pub type OnLevel = Box<dyn FnMut(f32) + Send>;

/// The device checks the Calls page runs.
pub trait DeviceCheck: Send + Sync {
    /// This system can capture a camera (macOS, Linux): the page shows the camera
    /// select and the preview.
    fn has_camera(&self) -> bool;
    /// The connected cameras' names, the default first (on Linux, the lowest
    /// PipeWire node id first). May block: the page
    /// calls it off the main thread when the select opens.
    fn cameras(&self) -> Vec<String>;
    /// Starts previewing `camera` (the system default for `None`) into
    /// `frames`' own tile; returns at once.
    fn preview(
        &self,
        camera: Option<String>,
        frames: Arc<VideoFrames>,
        on_end: OnEnd,
    ) -> Box<dyn Send>;
    /// Starts measuring `microphone` (the system default for `None`); a level
    /// arrives every 100 ms of audio. Returns at once.
    fn level(&self, microphone: Option<String>, on_level: OnLevel, on_end: OnEnd) -> Box<dyn Send>;
}

/// The installed device checks; the system's when none is installed.
#[derive(Clone)]
pub struct DeviceChecks(pub Arc<dyn DeviceCheck>);

impl Global for DeviceChecks {}

/// The device checks: the installed ones, else the system's.
pub fn device_check(cx: &App) -> Arc<dyn DeviceCheck> {
    match cx.try_global::<DeviceChecks>() {
        Some(c) => c.0.clone(),
        None => Arc::new(SystemChecks),
    }
}

/// Logs a check's failure (no prose: the kind and the system's reason).
fn warn(what: &str, why: &dyn std::fmt::Display) {
    crate::log::warn(&[what, &why.to_string()].join(": "));
}

/// The system's cameras and microphones.
pub struct SystemChecks;

/// Hands `on_end` its answer once, from whichever thread ends first.
fn once(on_end: OnEnd) -> impl Fn(CheckEnd) + Send + Sync + Clone {
    let slot = Arc::new(Mutex::new(Some(on_end)));
    move |end| {
        let taken = slot.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(f) = taken {
            f(end);
        }
    }
}

impl DeviceCheck for SystemChecks {
    fn has_camera(&self) -> bool {
        cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        ))
    }

    fn cameras(&self) -> Vec<String> {
        calls::video::capture::list_cameras()
            .map(|list| list.into_iter().map(|c| c.name).collect())
            .unwrap_or_default()
    }

    fn preview(
        &self,
        camera: Option<String>,
        frames: Arc<VideoFrames>,
        on_end: OnEnd,
    ) -> Box<dyn Send> {
        let end = once(on_end);
        let failed = end.clone();
        let started = VideoSender::preview(
            VideoInput::camera(camera),
            frames,
            Box::new(move |event| {
                if let SenderEvent::Failed(e) = event {
                    if !matches!(e, VideoError::PermissionDenied(_)) {
                        warn("camera-preview", &e);
                    }
                    failed(match e {
                        VideoError::PermissionDenied(_) => CheckEnd::Denied,
                        _ => CheckEnd::Failed,
                    });
                }
            }),
        );
        match started {
            Ok(sender) => Box::new(sender),
            Err(e) => {
                warn("camera-preview", &e);
                end(CheckEnd::Failed);
                Box::new(())
            }
        }
    }

    fn level(&self, microphone: Option<String>, on_level: OnLevel, on_end: OnEnd) -> Box<dyn Send> {
        let mut on_level = on_level;
        let monitor = AudioClip::monitor(
            microphone,
            ClipCallbacks {
                on_level: Box::new(move |l| on_level(l.level)),
                on_end: Box::new(move |r| {
                    on_end(match r {
                        Ok(_) => CheckEnd::Done,
                        Err(ClipError::Denied) => CheckEnd::Denied,
                        Err(e) => {
                            warn("microphone-test", &format_args!("{e:?}"));
                            CheckEnd::Failed
                        }
                    })
                }),
            },
        );
        Box::new(monitor)
    }
}

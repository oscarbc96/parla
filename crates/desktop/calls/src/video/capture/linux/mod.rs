//! Linux capture: the screen through the xdg-desktop-portal ScreenCast
//! session and a PipeWire stream (Wayland and X11 alike). The system shows
//! its own share dialog, so there is nothing to list ([`shareable_content`]
//! is empty) and the share starts with [`ScreenTarget::System`].
//!
//! The camera goes through the xdg-desktop-portal Camera interface (a
//! sandboxed install asks once; an unsandboxed one is let in without a
//! dialog) and the PipeWire remote it grants, where the cameras are the
//! nodes with the role `Camera`. Without a portal the default PipeWire
//! socket is used. There is no V4L2 backend. The microphone is not
//! available here (the unsupported backend's answers).
//!
//! Threading: the share opens on its own thread (the dialog blocks there),
//! which hands the granted PipeWire fd to one `parla-screen-pw` thread per
//! share. That thread runs the PipeWire main loop, converts each frame to
//! I420 into the shared [`FrameSlot`](super::slot::FrameSlot) and closes the
//! portal session when the share ends. A camera works the same way with one
//! `parla-camera-pw` thread.

mod camera;
mod camera_portal;
mod formats;
mod portal;
mod pwutil;
mod stream;

use std::sync::Arc;

use super::slot::FrameSlot;
use super::{
    CameraDevice, CameraRequest, CameraSource, CaptureEvents, OpenCancel, Pending, PendingCamera,
    Permission, ScreenRequest, ScreenSource, ScreenTarget, ShareableContent,
    spawn_open_cancellable,
};
use crate::video::{FrameTx, VideoError};
use stream::Control;

pub use super::unsupported::{microphone_permission, request_microphone_permission};

/// Linux cannot tell before asking: the portal asks when the camera opens
/// (a sandbox only). Without a session bus or a PipeWire socket there is no
/// way to reach a camera.
pub fn camera_permission() -> Permission {
    camera_portal::permission_now()
}

/// Asks the camera portal for access (the prompt shows the first time in a
/// sandbox) and answers granted or denied.
pub async fn request_camera_permission() -> Permission {
    camera_portal::request_access().await
}

/// The cameras PipeWire shows, the lowest node id first (so the "default" is
/// the first; a camera exposed twice is listed once). Never prompts: a
/// sandbox that was not given access yet lists none.
pub fn list_cameras() -> Result<Vec<CameraDevice>, VideoError> {
    match camera_portal::open_remote(camera_portal::Access::Quiet, None)? {
        Some(remote) => camera::list(remote),
        None => Ok(Vec::new()),
    }
}

/// A running camera.
pub struct Camera {
    slot: Arc<FrameSlot>,
    control: pipewire::channel::Sender<camera::Control>,
    size: (u32, u32),
    fps: u32,
}

impl Camera {
    pub fn begin(
        request: CameraRequest,
        events: CaptureEvents,
    ) -> Result<PendingCamera, VideoError> {
        spawn_open_cancellable("parla-camera-open", move |cancel| {
            open_camera(request, events, cancel).map(|inner| CameraSource { inner })
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn fps(&self) -> u32 {
        self.fps
    }

    pub fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        self.slot.attach(out);
        self.control
            .send(camera::Control::Activate)
            .map_err(|_| VideoError::Source("the camera has already ended".into()))
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.slot.detach();
        // Without waiting: the camera thread stops its loop, then closes the
        // stream.
        let _ = self.control.send(camera::Control::Stop);
    }
}

/// Asks for access and starts the stream. Runs on the open thread.
fn open_camera(
    request: CameraRequest,
    events: CaptureEvents,
    cancel: &OpenCancel,
) -> Result<Camera, VideoError> {
    // Registered first, so dropping the pending handle ends the wait for the
    // access prompt (`camera::spawn` replaces it with the stream's stop).
    let (cancel_tx, cancel_rx) = futures::channel::oneshot::channel();
    cancel.on_cancel(move || {
        let _ = cancel_tx.send(());
    });
    let remote = camera_portal::open_remote(camera_portal::Access::Ask, Some(cancel_rx))?
        .ok_or_else(|| VideoError::Source("no camera is connected".into()))?;
    let opened = camera::spawn(remote, request, events, cancel)?;
    Ok(Camera {
        slot: opened.slot,
        control: opened.control,
        size: opened.size,
        fps: opened.fps,
    })
}

/// Linux cannot tell before asking: the portal asks when the share opens.
/// Without a session bus there is no portal to ask.
pub fn screen_permission() -> Permission {
    let address = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let runtime_bus = std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| std::path::Path::new(&dir).join("bus").exists())
        .unwrap_or(false);
    if super::portal::session_bus_present(address.as_deref(), runtime_bus) {
        Permission::NotDetermined
    } else {
        Permission::Unsupported
    }
}

pub fn request_screen_permission() -> Permission {
    screen_permission()
}

/// The system's dialog lists displays and windows; Parla has nothing to show.
pub async fn shareable_content(_include_own: bool) -> Result<ShareableContent, VideoError> {
    Ok(ShareableContent::default())
}

/// A running screen share.
pub struct Screen {
    slot: Arc<FrameSlot>,
    control: pipewire::channel::Sender<Control>,
    size: (u32, u32),
}

impl Screen {
    pub fn begin(
        request: ScreenRequest,
        events: CaptureEvents,
    ) -> Result<Pending<ScreenSource>, VideoError> {
        spawn_open_cancellable("parla-screen-open", move |cancel| {
            open(request, events, cancel).map(|inner| ScreenSource { inner })
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        self.slot.attach(out);
        self.control
            .send(Control::Activate)
            .map_err(|_| VideoError::Source("the screen share has already ended".into()))
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.slot.detach();
        // Without waiting: the stream thread stops its loop, then closes the
        // stream and the portal session.
        let _ = self.control.send(Control::Stop);
    }
}

/// Shows the dialog and starts the stream. Runs on the open thread.
fn open(
    request: ScreenRequest,
    events: CaptureEvents,
    cancel: &OpenCancel,
) -> Result<Screen, VideoError> {
    let pick = match request.target {
        ScreenTarget::System(pick) => pick,
        // Parla's own picker does not exist here: a region is cut from the
        // display the dialog gives.
        ScreenTarget::Region { .. } => super::SystemPick::Display,
        ScreenTarget::Display(_) | ScreenTarget::Window(_) => {
            return Err(VideoError::Unsupported(
                "the screen is chosen in the system's share dialog".into(),
            ));
        }
    };
    // A region needs its display's size and position: found out before the
    // dialog, not after the person has picked.
    super::portal::region_display(&request)?;
    if screen_permission() == Permission::Unsupported {
        return Err(VideoError::Unsupported(
            "no desktop session bus, so no screen share portal".into(),
        ));
    }
    let granted = portal::open(&request, pick)?;
    let opened = stream::spawn(granted, request, events, cancel)?;
    Ok(Screen {
        slot: opened.slot,
        control: opened.control,
        size: opened.output,
    })
}

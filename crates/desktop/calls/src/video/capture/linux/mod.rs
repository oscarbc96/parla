//! Linux capture: the screen through the xdg-desktop-portal ScreenCast
//! session and a PipeWire stream (Wayland and X11 alike). The system shows
//! its own share dialog, so there is nothing to list ([`shareable_content`]
//! is empty) and the share starts with [`ScreenTarget::System`]. Camera and
//! microphone are not available yet (they wait for the H.264 codecs), so
//! they are the unsupported backend's answers.
//!
//! Threading: the share opens on its own thread (the dialog blocks there),
//! which hands the granted PipeWire fd to one `parla-screen-pw` thread per
//! share. That thread runs the PipeWire main loop, converts each frame to
//! I420 into the shared [`FrameSlot`](super::slot::FrameSlot) and closes the
//! portal session when the share ends.

mod portal;
mod stream;

use std::sync::Arc;

use super::slot::FrameSlot;
use super::{
    CaptureEvents, OpenCancel, Pending, Permission, ScreenRequest, ScreenSource, ScreenTarget,
    ShareableContent, spawn_open_cancellable,
};
use crate::video::{FrameTx, VideoError};
use stream::Control;

pub use super::unsupported::{
    Camera, camera_permission, list_cameras, microphone_permission, request_camera_permission,
    request_microphone_permission,
};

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

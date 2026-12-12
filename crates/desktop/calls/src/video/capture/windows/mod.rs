//! Windows capture: the screen through Windows.Graphics.Capture (WGC).
//! Camera and microphone are not available yet (they wait for the H.264
//! codecs), so they are the unsupported backend's answers.
//!
//! Threading: a source is opened on its own thread, then moved to the video
//! thread. The only calls made after that are `StartCapture` and releasing
//! the objects. Frames arrive on the system thread pool (a free-threaded
//! frame pool), go through [`screen`]'s handler and into the shared
//! [`FrameSlot`](super::slot::FrameSlot).

mod enumerate;
mod screen;

pub use super::unsupported::{
    Camera, camera_permission, list_cameras, microphone_permission, request_camera_permission,
    request_microphone_permission,
};
pub use enumerate::{primary_display_id, shareable_content};
pub use screen::{Screen, request_screen_permission, screen_permission};

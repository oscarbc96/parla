//! Windows capture: the screen through Windows.Graphics.Capture (WGC) and
//! the camera through Media Foundation's source reader ([`camera`]). The
//! microphone is not captured here (the unsupported backend's answers).
//!
//! Threading: a source is opened on its own thread, then moved to the video
//! thread. The only calls made after that are `StartCapture` and releasing
//! the objects. Frames arrive on the system thread pool (a free-threaded
//! frame pool), go through [`screen`]'s handler and into the shared
//! [`FrameSlot`](super::slot::FrameSlot).

mod camera;
mod enumerate;
mod own_windows;
#[cfg(test)]
mod own_windows_tests;
mod screen;

pub use super::unsupported::{microphone_permission, request_microphone_permission};
pub use camera::{Camera, camera_permission, list_cameras, request_camera_permission};
pub use enumerate::{primary_display_id, shareable_content};
pub use screen::{Screen, request_screen_permission, screen_permission};

//! Systems without a capture backend: every entry point is Unsupported.
//! Windows reuses the microphone half and Linux the microphone (their screen
//! is real; the cameras are Media Foundation's and the portal's).

#![cfg_attr(any(windows, target_os = "linux"), allow(dead_code, unused_imports))]

use super::{CameraDevice, CameraRequest, CaptureEvents, PendingCamera, Permission};
#[cfg(not(any(windows, target_os = "linux")))]
use super::{PendingScreen, ScreenRequest, ShareableContent};
use crate::video::{FrameTx, VideoError};

fn unsupported() -> VideoError {
    VideoError::Unsupported("video capture is not available on this system".into())
}

pub fn camera_permission() -> Permission {
    Permission::Unsupported
}

pub async fn request_camera_permission() -> Permission {
    Permission::Unsupported
}

pub fn microphone_permission() -> Permission {
    Permission::Unsupported
}

pub async fn request_microphone_permission() -> Permission {
    Permission::Unsupported
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn screen_permission() -> Permission {
    Permission::Unsupported
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn request_screen_permission() -> Permission {
    Permission::Unsupported
}

pub fn list_cameras() -> Result<Vec<CameraDevice>, VideoError> {
    Err(unsupported())
}

#[cfg(not(any(windows, target_os = "linux")))]
pub async fn shareable_content(_include_own: bool) -> Result<ShareableContent, VideoError> {
    Err(unsupported())
}

/// Never constructed.
pub enum Camera {}

impl Camera {
    pub fn begin(_: CameraRequest, _: CaptureEvents) -> Result<PendingCamera, VideoError> {
        Err(unsupported())
    }
    pub fn size(&self) -> (u32, u32) {
        match *self {}
    }
    pub fn fps(&self) -> u32 {
        match *self {}
    }
    pub fn start(&mut self, _: FrameTx) -> Result<(), VideoError> {
        match *self {}
    }
}

/// Never constructed.
#[cfg(not(any(windows, target_os = "linux")))]
pub enum Screen {}

#[cfg(not(any(windows, target_os = "linux")))]
impl Screen {
    pub fn begin(_: ScreenRequest, _: CaptureEvents) -> Result<PendingScreen, VideoError> {
        Err(unsupported())
    }
    pub fn size(&self) -> (u32, u32) {
        match *self {}
    }
    pub fn start(&mut self, _: FrameTx) -> Result<(), VideoError> {
        match *self {}
    }
}

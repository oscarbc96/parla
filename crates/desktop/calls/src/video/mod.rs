//! Call video: frames, H.264, capture, the send and receive threads.
//!
//! Video is H.264 constrained baseline, packetization-mode 1. The WebRTC peer
//! packetizes and depacketizes: this module hands it one whole encoded frame
//! as Annex B (NAL units separated by start codes) and receives whole Annex B
//! frames the same way. Nothing here names a provider or touches the network.
//!
//! - [`h264`]: Annex B and AVCC helpers.
//! - [`codec`](self#reexports): the encoder and decoder traits, and a
//!   deterministic stand-in for tests. The system codecs are VideoToolbox
//!   (`vt`, macOS), Media Foundation (`mf`, Windows) and, on Linux, Cisco's
//!   OpenH264 (`openh264`, downloaded at runtime and opt-out) with a VA-API
//!   encoder on the graphics card when the driver has one (`vaapi`, chosen in
//!   `composite`); elsewhere there
//!   are none and video is not offered.
//! - [`capture`]: camera (AVFoundation) and screen (ScreenCaptureKit)
//!   sources on macOS; every entry point is unsupported elsewhere.
//! - [`VideoSender`] and [`VideoReceiver`]: one thread per sent stream and one
//!   thread for all received streams.

pub mod capture;
pub mod frame;
pub mod h264;
pub mod openh264_fetch;

mod codec;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod composite;
mod recv;
mod send;
pub(crate) mod source;

#[cfg(target_os = "windows")]
mod mf;
#[cfg(target_os = "linux")]
mod openh264;
#[cfg(target_os = "macos")]
mod surface;
#[cfg(target_os = "linux")]
mod vaapi;
#[cfg(target_os = "macos")]
mod vt;

pub use codec::{
    EncodedVideo, EncoderSettings, FakeCodecs, PreviewCodecs, VideoCodecs, VideoDecoder,
    VideoEncoder, system_codecs,
};
pub use frame::{BgraFrame, I420Frame, Painter};
pub use recv::{ReceiverStats, VideoReceiver};
pub use send::{
    FrameTx, KeyframeRequest, SenderEvent, SenderOut, VideoInput, VideoOpen, VideoSender,
};
pub use source::{SyntheticSource, VideoSource, test_pattern};
#[cfg(target_os = "macos")]
pub use surface::PixelSurface;

/// The camera profile: 640x360 at 15 fps.
pub const CAMERA_WIDTH: u32 = 640;
pub const CAMERA_HEIGHT: u32 = 360;
pub const CAMERA_FPS: u32 = 15;
/// The camera profile's bitrate.
pub const CAMERA_KBPS: u32 = 600;

/// The screen profile: up to 720p at 5 fps (level 3.1's 921,600 samples).
pub const SCREEN_WIDTH: u32 = 1280;
pub const SCREEN_HEIGHT: u32 = 720;
pub const SCREEN_FPS: u32 = 5;
/// The screen profile's bitrate.
pub const SCREEN_KBPS: u32 = 1200;

/// A video failure.
#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("frame: {0}")]
    Frame(String),
    #[error("codec: {0}")]
    Codec(String),
    #[error("source: {0}")]
    Source(String),
    #[error("video thread: {0}")]
    Thread(String),
    /// The user or a policy denied a capture permission (camera, screen recording).
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The graphics card's codec failed (a driver or libva call), as opposed to the stream.
    #[error("gpu codec: {0}")]
    Gpu(String),
    /// The system would not leave Parla's own windows out of the share.
    #[error("the system did not hide Parla's own windows from the share")]
    OwnWindows,
    /// The person dismissed the system's share dialog: not a failure.
    #[error("cancelled")]
    Cancelled,
}

//! Camera and screen capture: the [`VideoSource`]s the send thread encodes.
//!
//! macOS: the camera is AVFoundation (`AVCaptureSession` with an
//! `AVCaptureVideoDataOutput`), the screen is ScreenCaptureKit (`SCStream`).
//! Windows: the screen is Windows.Graphics.Capture (displays, windows and
//! regions); the camera and microphone stay unsupported until the H.264
//! codecs land. Linux: the screen is the xdg-desktop-portal ScreenCast
//! dialog and the PipeWire stream it grants (the system picks the display or
//! window; a region is cut from a display stream); camera and microphone are
//! unsupported there too. Elsewhere every entry point returns
//! [`VideoError::Unsupported`].
//!
//! Shape, shared by both sources:
//!
//! - Opening never blocks the caller. [`CameraSource::begin`] and
//!   [`ScreenSource::begin`] return a pending handle at once and open the
//!   device on their own thread (the audio pipeline's begin/pending split): a
//!   hung camera or a slow permission prompt holds only that thread.
//!   Dropping the pending handle abandons the open; whatever finished late is
//!   closed on that thread.
//! - [`VideoSource::start`] only hands the [`FrameTx`] to the capture
//!   callback and asks the device to run; [`Drop`] detaches the callback and
//!   asks it to stop, both without waiting.
//! - Frames arrive on the platform's capture queue, are converted to packed
//!   I420 into one freshly allocated frame buffer (the only allocation per
//!   frame), stamped with the capture clock and handed to the bounded,
//!   drop-oldest [`FrameTx`]. The callback never blocks.
//! - Device loss and runtime failures arrive as [`CaptureEvent`]s.
//! - Permission is queried without prompting ([`camera_permission`],
//!   [`screen_permission`]); a denied permission fails the open with
//!   [`VideoError::PermissionDenied`], distinct from a device failure.
//!
//! [`FrameTx`]: crate::video::FrameTx

pub mod convert;
mod region;
mod slot;
pub use region::{MIN_REGION_POINTS, RegionCrop, RegionRect, region_crop};
pub use slot::FramePacer;
mod portal;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as imp;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use self::windows as imp;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as imp;

#[cfg(not(target_os = "macos"))]
mod unsupported;
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
use unsupported as imp;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use super::source::VideoSource;
use super::{
    CAMERA_FPS, CAMERA_HEIGHT, CAMERA_WIDTH, FrameTx, SCREEN_FPS, SCREEN_HEIGHT, SCREEN_WIDTH,
    VideoError,
};

/// What macOS says about a capture permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Permission {
    Granted,
    /// The user said no (System Settings > Privacy & Security changes it).
    Denied,
    /// A policy (parental controls, MDM) forbids it; the user cannot grant it.
    Restricted,
    /// Never asked; opening the device (or a request) shows the prompt.
    NotDetermined,
    /// This system has no capture backend.
    Unsupported,
}

/// Something happened to a running capture. Delivered on a capture or
/// notification thread: the handler must not block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CaptureEvent {
    /// The device or the shared window or display went away.
    Disconnected,
    /// The capture stopped with an error.
    Failed(String),
}

/// Receives [`CaptureEvent`]s; called from capture threads, so it hands the
/// event on (a bounded channel's `try_send`) and returns.
pub type CaptureEvents = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

/// A camera. `id` is the system's unique id, stable across launches and
/// reconnects of the same device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraDevice {
    pub id: String,
    pub name: String,
}

/// What to open. The device's closest format is used; the frame rate is
/// clamped into what that format supports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraRequest {
    /// `None` opens the system default camera.
    pub device_id: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl Default for CameraRequest {
    fn default() -> Self {
        Self {
            device_id: None,
            width: CAMERA_WIDTH,
            height: CAMERA_HEIGHT,
            fps: CAMERA_FPS,
        }
    }
}

/// A display that can be shared. Size in pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayInfo {
    pub id: u32,
    pub width: u32,
    pub height: u32,
}

/// A window that can be shared. Size in points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub app_name: String,
    pub bundle_id: String,
    pub pid: i32,
    pub width: u32,
    pub height: u32,
}

/// What a screen share can show.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareableContent {
    pub displays: Vec<DisplayInfo>,
    /// On-screen, normal-layer windows with a size.
    pub windows: Vec<WindowInfo>,
}

/// A whole display, one window, or a rectangle of a display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenTarget {
    Display(u32),
    Window(u32),
    /// A rectangle of one display (display-local points).
    Region {
        display: u32,
        rect: RegionRect,
    },
    /// What the system's own dialog lets the person pick (Linux: the
    /// xdg-desktop-portal ScreenCast dialog). Other systems answer
    /// [`VideoError::Unsupported`].
    System(SystemPick),
}

/// What the system dialog offers to pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemPick {
    Display,
    Window,
}

/// What to share and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenRequest {
    pub target: ScreenTarget,
    pub fps: u32,
    /// The output fits inside this box (aspect kept, never scaled up).
    pub max_width: u32,
    pub max_height: u32,
    /// Off by default: a display share leaves Parla's own windows out.
    pub include_own_windows: bool,
    pub show_cursor: bool,
    /// The size in GPUI points of the display a [`ScreenTarget::Region`] was
    /// drawn on, so a system-picked stream can be matched to it. `None` by
    /// default; platforms that pick the display themselves ignore it.
    pub display_points: Option<(u32, u32)>,
}

impl ScreenRequest {
    /// The screen profile: `SCREEN_FPS` fps, up to 720p, own windows excluded.
    pub fn new(target: ScreenTarget) -> Self {
        Self {
            target,
            fps: SCREEN_FPS,
            max_width: SCREEN_WIDTH,
            max_height: SCREEN_HEIGHT,
            include_own_windows: false,
            show_cursor: true,
            display_points: None,
        }
    }
}

/// Camera permission now, without prompting.
pub fn camera_permission() -> Permission {
    imp::camera_permission()
}

/// Asks for camera permission (a prompt the first time only) and resolves
/// with the answer. Never blocks the caller.
pub async fn request_camera_permission() -> Permission {
    imp::request_camera_permission().await
}

/// Microphone permission now, without prompting.
pub fn microphone_permission() -> Permission {
    imp::microphone_permission()
}

/// Asks for microphone permission (a prompt the first time only) and
/// resolves with the answer.
pub async fn request_microphone_permission() -> Permission {
    imp::request_microphone_permission().await
}

/// Screen recording permission now, without prompting. macOS reports only
/// granted or not; "not" is [`Permission::Denied`]. Windows asks for none:
/// it is [`Permission::Granted`] when the system can capture at all. Linux
/// cannot tell before asking: [`Permission::NotDetermined`] (the portal asks
/// when the share opens), or [`Permission::Unsupported`] with no session bus.
pub fn screen_permission() -> Permission {
    imp::screen_permission()
}

/// Asks for screen recording permission. macOS shows its prompt the first
/// time only and applies a grant after the app restarts, so this returns the
/// state now.
pub fn request_screen_permission() -> Permission {
    imp::request_screen_permission()
}

/// The attached cameras, the default one first.
pub fn list_cameras() -> Result<Vec<CameraDevice>, VideoError> {
    imp::list_cameras()
}

/// Displays and windows that can be shared; Parla's own windows are left
/// out unless `include_own_windows`.
pub async fn shareable_content(include_own_windows: bool) -> Result<ShareableContent, VideoError> {
    imp::shareable_content(include_own_windows).await
}

/// True where the system shows its own share dialog (Linux: the portal),
/// so a share is started with [`ScreenTarget::System`] rather than from
/// Parla's own picker.
pub fn system_picker() -> bool {
    cfg!(target_os = "linux")
}

/// The system's main display (the one with the menu bar), when known. Linux
/// has none: the portal dialog picks.
pub fn main_display_id() -> Option<u32> {
    #[cfg(target_os = "macos")]
    {
        Some(objc2_core_graphics::CGMainDisplayID())
    }
    #[cfg(windows)]
    {
        Some(self::windows::primary_display_id())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        None
    }
}

/// Resolves a pending open. Shared by camera and screen.
pub struct Pending<T> {
    ready: Option<tokio::sync::oneshot::Receiver<Result<T, VideoError>>>,
}

impl<T> Pending<T> {
    fn new(ready: tokio::sync::oneshot::Receiver<Result<T, VideoError>>) -> Self {
        Self { ready: Some(ready) }
    }

    /// Resolves when the device is open (or failed). Cancel-safe: awaiting
    /// again after a cancel keeps waiting; after it resolved it errs.
    pub async fn wait(&mut self) -> Result<T, VideoError> {
        let Some(ready) = self.ready.as_mut() else {
            return Err(VideoError::Source("already resolved".into()));
        };
        let result = ready.await;
        self.ready = None;
        match result {
            Ok(r) => r,
            Err(_) => Err(VideoError::Thread(
                "capture open thread exited early".into(),
            )),
        }
    }
}

/// Spawns the open thread for `open`; the result goes to the pending
/// handle, or is dropped (closing the device) on that thread when the
/// handle is gone.
#[cfg_attr(
    not(any(target_os = "macos", windows, target_os = "linux")),
    allow(dead_code)
)]
fn spawn_open<T: Send + 'static>(
    name: &str,
    open: impl FnOnce() -> Result<T, VideoError> + Send + 'static,
) -> Result<Pending<T>, VideoError> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            // An abandoned open drops what it opened here.
            let _ = tx.send(open());
        })
        .map_err(|e| VideoError::Thread(e.to_string()))?;
    Ok(Pending::new(rx))
}

/// A camera opening on its own thread.
pub type PendingCamera = Pending<CameraSource>;
/// A screen share opening on its own thread.
pub type PendingScreen = Pending<ScreenSource>;

/// A camera that feeds the sender. Stops when dropped.
pub struct CameraSource {
    inner: imp::Camera,
}

impl CameraSource {
    /// Starts opening a camera and returns at once.
    pub fn begin(
        request: CameraRequest,
        events: CaptureEvents,
    ) -> Result<PendingCamera, VideoError> {
        imp::Camera::begin(request, events)
    }

    /// The frame size this camera delivers (even); configure the encoder to
    /// it.
    pub fn size(&self) -> (u32, u32) {
        self.inner.size()
    }

    /// The frame rate the device was set to.
    pub fn fps(&self) -> u32 {
        self.inner.fps()
    }
}

impl VideoSource for CameraSource {
    fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        self.inner.start(out)
    }
}

/// A display or window share that feeds the sender. Stops when dropped.
pub struct ScreenSource {
    inner: imp::Screen,
}

impl ScreenSource {
    /// Starts opening a screen share and returns at once.
    pub fn begin(
        request: ScreenRequest,
        events: CaptureEvents,
    ) -> Result<PendingScreen, VideoError> {
        if matches!(request.target, ScreenTarget::System(_)) && !system_picker() {
            return Err(VideoError::Unsupported(
                "this system has no system share dialog".into(),
            ));
        }
        imp::Screen::begin(request, events)
    }

    /// The frame size this share delivers (even, within the request's box);
    /// configure the encoder to it.
    pub fn size(&self) -> (u32, u32) {
        self.inner.size()
    }
}

impl VideoSource for ScreenSource {
    fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        self.inner.start(out)
    }
}

/// A capture clock reading (`value / timescale` seconds, CMTime's shape) in
/// microseconds; `None` for an invalid timescale or a negative time.
pub fn clock_us(value: i64, timescale: i32) -> Option<u64> {
    if timescale <= 0 || value < 0 {
        return None;
    }
    u64::try_from(i128::from(value) * 1_000_000 / i128::from(timescale)).ok()
}

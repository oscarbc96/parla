//! AVFoundation camera: an `AVCaptureSession` with one device input and one
//! `AVCaptureVideoDataOutput` that delivers NV12 at the chosen size to a
//! delegate on its own serial queue.

use std::ptr::NonNull;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
    AVCaptureDeviceFormat, AVCaptureDeviceInput, AVCaptureDevicePosition,
    AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceWasDisconnectedNotification,
    AVCaptureOutput, AVCaptureSession, AVCaptureSessionRuntimeErrorNotification,
    AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate, AVMediaType,
    AVMediaTypeAudio, AVMediaTypeVideo,
};
use objc2_core_media::{CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    kCVPixelBufferHeightKey, kCVPixelBufferPixelFormatTypeKey, kCVPixelBufferWidthKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSNotification, NSNotificationCenter, NSNumber, NSObjectProtocol,
    NSString,
};

use super::super::convert::{FormatCandidate, choose_format, even_size};
use super::super::{
    CameraDevice, CameraRequest, CameraSource, CaptureEvent, CaptureEvents, Pending, Permission,
    spawn_open,
};
use super::{FrameSlot, Sendable, describe};
use crate::video::{FrameTx, VideoError};

/// How long the open thread waits for the user to answer the camera prompt.
const PROMPT_WAIT: Duration = Duration::from_secs(120);

fn video() -> Result<&'static AVMediaType, VideoError> {
    // SAFETY: a framework constant.
    unsafe { AVMediaTypeVideo }.ok_or_else(|| VideoError::Unsupported("no video media type".into()))
}

fn audio() -> Result<&'static AVMediaType, VideoError> {
    // SAFETY: a framework constant.
    unsafe { AVMediaTypeAudio }.ok_or_else(|| VideoError::Unsupported("no audio media type".into()))
}

/// Which capture permission: the camera or the microphone.
#[derive(Clone, Copy)]
pub enum Media {
    Camera,
    Microphone,
}

fn media_type(media: Media) -> Result<&'static AVMediaType, VideoError> {
    match media {
        Media::Camera => video(),
        Media::Microphone => audio(),
    }
}

pub fn permission() -> Permission {
    permission_for(Media::Camera)
}

/// What macOS says about camera or microphone access now, without asking.
pub fn permission_for(media: Media) -> Permission {
    let Ok(kind) = media_type(media) else {
        return Permission::Unsupported;
    };
    // SAFETY: a class method with a media type, as documented.
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(kind) };
    match status {
        AVAuthorizationStatus::Authorized => Permission::Granted,
        AVAuthorizationStatus::Denied => Permission::Denied,
        AVAuthorizationStatus::Restricted => Permission::Restricted,
        _ => Permission::NotDetermined,
    }
}

/// Asks AVFoundation for access; the completion arrives on an arbitrary
/// queue.
fn request_access(
    media: Media,
    done: impl FnOnce(bool) + Send + 'static,
) -> Result<(), VideoError> {
    let kind = media_type(media)?;
    let done = std::sync::Mutex::new(Some(done));
    let block = RcBlock::new(move |granted: Bool| {
        if let Some(done) = done.lock().ok().and_then(|mut d| d.take()) {
            done(granted.as_bool());
        }
    });
    // SAFETY: documented use; the block is copied by the callee.
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(kind, &block) };
    Ok(())
}

pub async fn request_permission() -> Permission {
    request_permission_for(Media::Camera).await
}

/// Asks for camera or microphone access (a prompt the first time only).
pub async fn request_permission_for(media: Media) -> Permission {
    match permission_for(media) {
        Permission::NotDetermined => {}
        known => return known,
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    if request_access(media, move |granted| {
        let _ = tx.send(granted);
    })
    .is_err()
    {
        return Permission::Unsupported;
    }
    match rx.await {
        Ok(true) => Permission::Granted,
        Ok(false) => Permission::Denied,
        Err(_) => permission_for(media),
    }
}

fn devices() -> Result<Retained<NSArray<AVCaptureDevice>>, VideoError> {
    let video = video()?;
    // `AVCaptureDeviceTypeExternal` is macOS 14+ and a strong symbol would
    // stop the app launching on 13; its deprecated alias exists since 10.15.
    #[allow(deprecated)]
    // SAFETY: framework constants.
    let types = unsafe {
        NSArray::from_slice(&[
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            objc2_av_foundation::AVCaptureDeviceTypeExternalUnknown,
        ])
    };
    // SAFETY: documented use.
    let session = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &types,
            Some(video),
            AVCaptureDevicePosition::Unspecified,
        )
    };
    // SAFETY: a property read.
    Ok(unsafe { session.devices() })
}

pub fn list_cameras() -> Result<Vec<CameraDevice>, VideoError> {
    let video = video()?;
    // SAFETY: property reads on live devices.
    let default_id = unsafe { AVCaptureDevice::defaultDeviceWithMediaType(video) }
        .map(|d| unsafe { d.uniqueID() }.to_string());
    let mut list: Vec<CameraDevice> = devices()?
        .iter()
        .map(|d| CameraDevice {
            id: unsafe { d.uniqueID() }.to_string(),
            name: unsafe { d.localizedName() }.to_string(),
        })
        .collect();
    if let Some(default_id) = default_id
        && let Some(i) = list.iter().position(|d| d.id == default_id)
    {
        let d = list.remove(i);
        list.insert(0, d);
    }
    Ok(list)
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "ParlaCameraFrameDelegate"]
    #[ivars = Arc<FrameSlot>]
    struct CameraDelegate;

    unsafe impl NSObjectProtocol for CameraDelegate {}

    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for CameraDelegate {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn did_output(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            self.ivars().deliver(sample);
        }
    }
);

impl CameraDelegate {
    fn new(slot: Arc<FrameSlot>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(slot);
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }
}

/// An open camera session.
pub struct Camera {
    session: Retained<AVCaptureSession>,
    _output: Retained<AVCaptureVideoDataOutput>,
    _delegate: Retained<CameraDelegate>,
    observers: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    slot: Arc<FrameSlot>,
    /// Serial queue for `startRunning`/`stopRunning`, which block.
    control: DispatchRetained<DispatchQueue>,
    /// Keeps the delegate's queue alive as long as the output.
    _frames: DispatchRetained<DispatchQueue>,
    size: (u32, u32),
    fps: u32,
}

// SAFETY: see `Sendable`: after the open thread hands it over, only
// start/stop (on `control`), the observer removal and releases happen.
unsafe impl Send for Camera {}

impl Camera {
    pub fn begin(
        request: CameraRequest,
        events: CaptureEvents,
    ) -> Result<Pending<CameraSource>, VideoError> {
        spawn_open("parla-camera-open", move || {
            open(request, events).map(|inner| CameraSource { inner })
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
        let session = Sendable(self.session.clone());
        let slot = self.slot.clone();
        self.control.exec_async(move || {
            let session = session.get();
            // SAFETY: start/stop are serialised on this queue.
            unsafe { session.startRunning() };
            if !unsafe { session.isRunning() } {
                slot.event(CaptureEvent::Failed("the camera did not start".into()));
            }
        });
        Ok(())
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.slot.detach();
        let center = NSNotificationCenter::defaultCenter();
        for observer in self.observers.drain(..) {
            // SAFETY: tokens returned by `addObserverForName`.
            unsafe { center.removeObserver(observer.as_ref()) };
        }
        // Stopping blocks until the device is released: on the control
        // queue, never on the caller.
        let session = Sendable(self.session.clone());
        self.control.exec_async(move || {
            // SAFETY: as in `start`.
            unsafe { session.get().stopRunning() };
        });
    }
}

/// Opens and configures the camera. Runs on the open thread; may block on
/// the permission prompt or a slow device.
fn open(request: CameraRequest, events: CaptureEvents) -> Result<Camera, VideoError> {
    match permission() {
        Permission::Granted => {}
        Permission::Denied => {
            return Err(VideoError::PermissionDenied(
                "camera access is turned off for Parla in System Settings".into(),
            ));
        }
        Permission::Restricted => {
            return Err(VideoError::PermissionDenied(
                "camera access is restricted on this Mac".into(),
            ));
        }
        Permission::Unsupported => {
            return Err(VideoError::Unsupported("no camera support".into()));
        }
        Permission::NotDetermined => {
            let (tx, rx) = mpsc::sync_channel(1);
            request_access(Media::Camera, move |granted| {
                let _ = tx.try_send(granted);
            })?;
            if !rx.recv_timeout(PROMPT_WAIT).unwrap_or(false) {
                return Err(VideoError::PermissionDenied(
                    "camera access was not granted".into(),
                ));
            }
        }
    }

    let video = video()?;
    let device = match &request.device_id {
        // SAFETY: documented class methods.
        Some(id) => unsafe { AVCaptureDevice::deviceWithUniqueID(&NSString::from_str(id)) },
        None => unsafe { AVCaptureDevice::defaultDeviceWithMediaType(video) },
    }
    .ok_or_else(|| VideoError::Source("camera not found".into()))?;

    // The closest format to the request.
    // SAFETY: property reads on a live device.
    let formats: Vec<Retained<AVCaptureDeviceFormat>> =
        unsafe { device.formats() }.iter().collect();
    let candidates: Vec<FormatCandidate> = formats.iter().map(|f| candidate(f)).collect();
    let index = choose_format(&candidates, request.width, request.height, request.fps)
        .ok_or_else(|| VideoError::Source("the camera offers no video format".into()))?;
    let format = &formats[index];
    let chosen = candidates[index];
    let (width, height) = even_size(chosen.width, chosen.height);
    if width < 2 || height < 2 {
        return Err(VideoError::Source("the camera format has no size".into()));
    }
    let (fps, frame_duration) = frame_duration(format, request.fps.max(1));

    // SAFETY: documented use; fails without exclusive access.
    let input = unsafe { AVCaptureDeviceInput::deviceInputWithDevice_error(&device) }
        .map_err(|e| VideoError::Source(describe(&e)))?;

    let slot = Arc::new(FrameSlot::new(width, height, events.clone()));
    let delegate = CameraDelegate::new(slot.clone());
    let frames = DispatchQueue::new("parla.camera.frames", None);
    let control = DispatchQueue::new("parla.camera.control", None);
    // SAFETY: plain object creation.
    let session = unsafe { AVCaptureSession::new() };
    let output = unsafe { AVCaptureVideoDataOutput::new() };

    let settings = video_settings(width, height);
    let configured = objc2::exception::catch(std::panic::AssertUnwindSafe(|| {
        // SAFETY: the documented configuration sequence; an Objective-C
        // exception (a format the device refuses) is caught here instead of
        // aborting the process.
        unsafe {
            session.beginConfiguration();
            if !session.canAddInput(&input) {
                session.commitConfiguration();
                return Err("the camera input cannot join the session");
            }
            session.addInput(&input);
            output.setVideoSettings(Some(&settings));
            output.setAlwaysDiscardsLateVideoFrames(true);
            output.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*delegate)),
                Some(&frames),
            );
            if !session.canAddOutput(&output) {
                session.commitConfiguration();
                return Err("the video output cannot join the session");
            }
            session.addOutput(&output);
            // The format is set after the input joined: joining applies the
            // session preset, which would replace it.
            if device.lockForConfiguration().is_ok() {
                device.setActiveFormat(format);
                if let Some(d) = frame_duration {
                    device.setActiveVideoMinFrameDuration(d);
                }
                device.unlockForConfiguration();
            }
            session.commitConfiguration();
        }
        Ok(())
    }));
    match configured {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(VideoError::Source(e.into())),
        Err(e) => {
            return Err(VideoError::Source(format!(
                "camera configuration raised {}",
                e.map(|e| format!("{e:?}"))
                    .unwrap_or_else(|| "an exception".into())
            )));
        }
    }

    let observers = observe(&device, &session, &slot);
    Ok(Camera {
        session,
        _output: output,
        _delegate: delegate,
        observers,
        slot,
        control,
        _frames: frames,
        size: (width, height),
        fps,
    })
}

fn candidate(format: &AVCaptureDeviceFormat) -> FormatCandidate {
    // SAFETY: property reads on a live format.
    let description = unsafe { format.formatDescription() };
    let dims = unsafe { CMVideoFormatDescriptionGetDimensions(&description) };
    let ranges = unsafe { format.videoSupportedFrameRateRanges() };
    let (mut min_fps, mut max_fps) = (f64::MAX, 0.0f64);
    for r in ranges.iter() {
        min_fps = min_fps.min(unsafe { r.minFrameRate() });
        max_fps = max_fps.max(unsafe { r.maxFrameRate() });
    }
    FormatCandidate {
        width: dims.width.max(0) as u32,
        height: dims.height.max(0) as u32,
        min_fps: if min_fps == f64::MAX { 0.0 } else { min_fps },
        max_fps,
    }
}

/// The rate to run and the minimum frame duration to set: the request when
/// a range of the format covers it, else the fastest the format does (a
/// duration from the range itself, so the device never rejects it).
fn frame_duration(format: &AVCaptureDeviceFormat, fps: u32) -> (u32, Option<CMTime>) {
    let want = f64::from(fps);
    // SAFETY: property reads on a live format.
    let ranges = unsafe { format.videoSupportedFrameRateRanges() };
    let mut fastest: Option<(f64, CMTime)> = None;
    for r in ranges.iter() {
        let (lo, hi) = unsafe { (r.minFrameRate(), r.maxFrameRate()) };
        if lo <= want && want <= hi {
            // SAFETY: CMTimeMake is a pure constructor.
            return (fps, Some(unsafe { CMTime::new(1, fps as i32) }));
        }
        if fastest.is_none_or(|(f, _)| hi > f) {
            fastest = Some((hi, unsafe { r.minFrameDuration() }));
        }
    }
    match fastest {
        Some((hi, duration)) => ((hi.round() as u32).clamp(1, fps), Some(duration)),
        None => (fps, None),
    }
}

/// NV12 video range at exactly the stream size (the output scales a format
/// that is a pixel off).
fn video_settings(width: u32, height: u32) -> Retained<NSDictionary<NSString, AnyObject>> {
    // SAFETY: CFString constants are toll-free bridged to NSString.
    let key = |k: &'static objc2_core_foundation::CFString| -> &'static NSString {
        unsafe { &*(k as *const objc2_core_foundation::CFString as *const NSString) }
    };
    let format = NSNumber::numberWithUnsignedInt(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
    let w = NSNumber::numberWithUnsignedInt(width);
    let h = NSNumber::numberWithUnsignedInt(height);
    // SAFETY: framework constants.
    let keys = unsafe {
        [
            key(kCVPixelBufferPixelFormatTypeKey),
            key(kCVPixelBufferWidthKey),
            key(kCVPixelBufferHeightKey),
        ]
    };
    let values: [&AnyObject; 3] = [&format, &w, &h];
    NSDictionary::from_slices(&keys, &values)
}

/// Device unplugged and session runtime errors become capture events.
fn observe(
    device: &AVCaptureDevice,
    session: &AVCaptureSession,
    slot: &Arc<FrameSlot>,
) -> Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>> {
    let center = NSNotificationCenter::defaultCenter();
    let gone = slot.clone();
    let on_gone = RcBlock::new(move |_: NonNull<NSNotification>| {
        gone.event(CaptureEvent::Disconnected);
    });
    let failed = slot.clone();
    let on_error = RcBlock::new(move |_: NonNull<NSNotification>| {
        failed.event(CaptureEvent::Failed(
            "the camera session stopped with an error".into(),
        ));
    });
    let device_obj: &AnyObject = device;
    let session_obj: &AnyObject = session;
    // SAFETY: documented use; the tokens are removed in `Camera::drop`.
    unsafe {
        vec![
            center.addObserverForName_object_queue_usingBlock(
                Some(AVCaptureDeviceWasDisconnectedNotification),
                Some(device_obj),
                None,
                &on_gone,
            ),
            center.addObserverForName_object_queue_usingBlock(
                Some(AVCaptureSessionRuntimeErrorNotification),
                Some(session_obj),
                None,
                &on_error,
            ),
        ]
    }
}

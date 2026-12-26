//! ScreenCaptureKit screen share: an `SCStream` over a display (Parla's own
//! windows excluded by default) or one window, scaled by the system into the
//! request's box, delivering BGRA that is converted to BT.601 I420 here (the
//! matrix the rest of the pipeline assumes).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, available, define_class, msg_send};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDisplayCopyDisplayMode, CGDisplayMode,
    CGImage, CGImageAlphaInfo, CGImageByteOrderInfo,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::kCVPixelFormatType_32BGRA;
use objc2_foundation::{NSArray, NSError, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCRunningApplication, SCScreenshotManager, SCShareableContent,
    SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType,
    SCWindow,
};

use super::super::convert::fit_within;
use super::super::{
    CaptureEvent, CaptureEvents, DisplayInfo, Pending, ScreenRequest, ScreenSource, ScreenTarget,
    ShareableContent, ThumbTarget, Thumbnail, WindowInfo, spawn_open,
};
use super::{FrameSlot, Sendable, describe, screen_permission};
use crate::video::capture::Permission;
use crate::video::{FrameTx, VideoError};

/// How long the open thread waits for the shareable content list.
const CONTENT_WAIT: Duration = Duration::from_secs(10);
/// Frames ScreenCaptureKit may hold for us; the minimum it allows is 3.
const QUEUE_DEPTH: isize = 3;
/// Longest wait for one picker thumbnail.
const THUMBNAIL_WAIT: Duration = Duration::from_secs(2);

fn supported() -> Result<(), VideoError> {
    if available!(macos = 12.3) {
        Ok(())
    } else {
        Err(VideoError::Unsupported(
            "screen sharing needs macOS 12.3 or later".into(),
        ))
    }
}

fn own_pid() -> i32 {
    std::process::id() as i32
}

/// Fetches the shareable content; `done` runs on a ScreenCaptureKit queue.
fn fetch(done: impl FnOnce(Result<Retained<SCShareableContent>, VideoError>) + 'static) {
    let done = Mutex::new(Some(done));
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            let Some(done) = done.lock().ok().and_then(|mut d| d.take()) else {
                return;
            };
            // SAFETY: the completion's arguments are valid or null for this call.
            let content = unsafe { Retained::retain(content) };
            let error = unsafe { Retained::retain(error) };
            done(match (content, error) {
                (Some(c), _) => Ok(c),
                (None, _) if screen_permission() != Permission::Granted => {
                    Err(VideoError::PermissionDenied(
                        "screen recording is not allowed for Parla".into(),
                    ))
                }
                (None, Some(e)) => Err(VideoError::Source(describe(&e))),
                (None, None) => Err(VideoError::Source("no shareable content".into())),
            });
        },
    );
    // SAFETY: documented use; the block is copied by the callee.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, true, &block,
        );
    }
}

fn display_pixels(display: &SCDisplay) -> (u32, u32) {
    // SAFETY: property reads on a live display.
    let id = unsafe { display.displayID() };
    let mode = CGDisplayCopyDisplayMode(id);
    let (w, h) = (
        CGDisplayMode::pixel_width(mode.as_deref()),
        CGDisplayMode::pixel_height(mode.as_deref()),
    );
    if w > 0 && h > 0 {
        (w as u32, h as u32)
    } else {
        // Points, when the mode is unavailable.
        unsafe {
            (
                display.width().max(0) as u32,
                display.height().max(0) as u32,
            )
        }
    }
}

fn window_info(window: &SCWindow) -> WindowInfo {
    // SAFETY: property reads on a live window.
    unsafe {
        let app = window.owningApplication();
        let frame = window.frame();
        WindowInfo {
            id: window.windowID(),
            title: window.title().map(|t| t.to_string()).unwrap_or_default(),
            app_name: app
                .as_ref()
                .map(|a| a.applicationName().to_string())
                .unwrap_or_default(),
            bundle_id: app
                .as_ref()
                .map(|a| a.bundleIdentifier().to_string())
                .unwrap_or_default(),
            pid: app.as_ref().map(|a| a.processID()).unwrap_or(-1),
            width: frame.size.width.max(0.0) as u32,
            height: frame.size.height.max(0.0) as u32,
        }
    }
}

/// A window a user would pick: normal layer, on screen, with a size.
fn listable(window: &SCWindow, info: &WindowInfo) -> bool {
    // SAFETY: property reads.
    let normal = unsafe { window.windowLayer() == 0 && window.isOnScreen() };
    normal && info.width > 1 && info.height > 1
}

fn summarise(content: &SCShareableContent, include_own: bool) -> ShareableContent {
    // SAFETY: property reads on live content.
    let displays = unsafe { content.displays() }
        .iter()
        .map(|d| {
            let (width, height) = display_pixels(&d);
            DisplayInfo {
                id: unsafe { d.displayID() },
                width,
                height,
            }
        })
        .collect();
    let windows = unsafe { content.windows() }
        .iter()
        .filter_map(|w| {
            let info = window_info(&w);
            (listable(&w, &info) && (include_own || info.pid != own_pid())).then_some(info)
        })
        .collect();
    ShareableContent { displays, windows }
}

pub async fn shareable_content(include_own: bool) -> Result<ShareableContent, VideoError> {
    supported()?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    fetch(move |r| {
        let _ = tx.send(r.map(|c| summarise(&c, include_own)));
    });
    rx.await
        .unwrap_or_else(|_| Err(VideoError::Source("shareable content never arrived".into())))
}

struct OutputIvars {
    slot: Arc<FrameSlot>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "ParlaScreenFrameOutput"]
    #[ivars = OutputIvars]
    struct ScreenOutput;

    unsafe impl NSObjectProtocol for ScreenOutput {}

    unsafe impl SCStreamOutput for ScreenOutput {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn did_output(
            &self,
            _stream: &SCStream,
            sample: &CMSampleBuffer,
            kind: SCStreamOutputType,
        ) {
            if kind == SCStreamOutputType::Screen {
                self.ivars().slot.deliver(sample);
            }
        }
    }

    unsafe impl SCStreamDelegate for ScreenOutput {
        #[unsafe(method(stream:didStopWithError:))]
        fn did_stop(&self, _stream: &SCStream, error: &NSError) {
            self.ivars()
                .slot
                .event(CaptureEvent::Failed(describe(error)));
        }
    }
);

impl ScreenOutput {
    fn new(slot: Arc<FrameSlot>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(OutputIvars { slot });
        // SAFETY: NSObject's designated initialiser.
        unsafe { msg_send![super(this), init] }
    }
}

/// An open screen stream, not yet capturing.
pub struct Screen {
    stream: Retained<SCStream>,
    _output: Retained<ScreenOutput>,
    _frames: DispatchRetained<DispatchQueue>,
    slot: Arc<FrameSlot>,
    size: (u32, u32),
    started: bool,
}

// SAFETY: see `Sendable`: after the open thread hands it over, only
// start/stop (asynchronous, thread-safe) and releases happen.
unsafe impl Send for Screen {}

impl Screen {
    pub fn begin(
        request: ScreenRequest,
        events: CaptureEvents,
    ) -> Result<Pending<ScreenSource>, VideoError> {
        supported()?;
        spawn_open("parla-screen-open", move || {
            open(request, events).map(|inner| ScreenSource { inner })
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        self.slot.attach(out);
        let slot = self.slot.clone();
        let done = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: valid or null for this call.
            if let Some(e) = unsafe { Retained::retain(error) } {
                slot.event(CaptureEvent::Failed(describe(&e)));
            }
        });
        // SAFETY: documented use; asynchronous.
        unsafe { self.stream.startCaptureWithCompletionHandler(Some(&done)) };
        self.started = true;
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.slot.detach();
        if self.started {
            // The block keeps the stream alive until it has stopped.
            let stream = Sendable(self.stream.clone());
            let done = RcBlock::new(move |_: *mut NSError| {
                let _ = stream.get();
            });
            // SAFETY: documented use; asynchronous.
            unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&done)) };
        }
    }
}

fn find_display(content: &SCShareableContent, id: u32) -> Result<Retained<SCDisplay>, VideoError> {
    // SAFETY: property reads on live content.
    unsafe { content.displays() }
        .iter()
        .find(|d| unsafe { d.displayID() } == id)
        .ok_or_else(|| VideoError::Source(format!("display {id} not found")))
}

/// The display filter: Parla's own windows left out unless asked for.
fn display_filter(
    content: &SCShareableContent,
    display: &SCDisplay,
    include_own: bool,
) -> Retained<SCContentFilter> {
    // SAFETY: documented initialisers and property reads.
    if include_own {
        unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(
                SCContentFilter::alloc(),
                display,
                &NSArray::new(),
            )
        }
    } else {
        let own: Vec<Retained<SCRunningApplication>> = unsafe { content.applications() }
            .iter()
            .filter(|a| unsafe { a.processID() } == own_pid())
            .collect();
        unsafe {
            SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                display,
                &NSArray::from_retained_slice(&own),
                &NSArray::new(),
            )
        }
    }
}

/// The pixel size of a window's content (its frame before macOS 14).
fn window_pixels(filter: &SCContentFilter, info: &WindowInfo) -> (u32, u32) {
    if available!(macos = 14.0) {
        // SAFETY: macOS 14 API, checked above.
        let content_info = unsafe { SCShareableContent::infoForFilter(filter) };
        let rect = unsafe { content_info.contentRect() };
        let scale = f64::from(unsafe { content_info.pointPixelScale() });
        (
            (rect.size.width * scale).max(0.0) as u32,
            (rect.size.height * scale).max(0.0) as u32,
        )
    } else {
        (info.width, info.height)
    }
}

/// The screenshot drawn into packed BGRA (premultiplied).
fn bgra(image: &CGImage) -> Option<Thumbnail> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    if width == 0 || height == 0 {
        return None;
    }
    let mut bytes = vec![0u8; width * height * 4];
    let space = CGColorSpace::new_device_rgb()?;
    // SAFETY: `bytes` holds `height` rows of `width * 4` and outlives the
    // context, which is dropped before it is read.
    let context = unsafe {
        CGBitmapContextCreate(
            bytes.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            CGImageAlphaInfo::PremultipliedFirst.0 | CGImageByteOrderInfo::Order32Little.0,
        )
    }?;
    CGContext::draw_image(
        Some(&context),
        CGRect::new(
            CGPoint::new(0.0, 0.0),
            CGSize::new(width as f64, height as f64),
        ),
        Some(image),
    );
    drop(context);
    Some(Thumbnail {
        width: width as u32,
        height: height as u32,
        bgra: bytes,
    })
}

/// One still of `filter`, fitted into the box.
fn screenshot(
    filter: &SCContentFilter,
    source: (u32, u32),
    max_width: u32,
    max_height: u32,
) -> Option<Thumbnail> {
    let (width, height) = fit_within(source.0, source.1, max_width, max_height);
    // SAFETY: plain configuration of a new object.
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(width as usize);
        config.setHeight(height as usize);
        config.setPixelFormat(kCVPixelFormatType_32BGRA);
        config.setShowsCursor(false);
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let done = RcBlock::new(move |image: *mut CGImage, _: *mut NSError| {
        // SAFETY: valid or null for this call.
        let image = unsafe { image.as_ref() };
        let _ = tx.try_send(image.and_then(bgra));
    });
    // SAFETY: documented use (macOS 14, checked by the caller); the block is
    // copied by the callee.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            filter,
            &config,
            Some(&done),
        )
    };
    rx.recv_timeout(THUMBNAIL_WAIT).ok().flatten()
}

/// Stills of the given displays and windows, Parla's own windows left out.
/// Blocks; empty before macOS 14 or without the screen recording permission.
pub fn thumbnails(
    targets: &[ThumbTarget],
    max_width: u32,
    max_height: u32,
    cancel: &AtomicBool,
) -> Vec<(ThumbTarget, Thumbnail)> {
    if cancel.load(Ordering::Relaxed)
        || !available!(macos = 14.0)
        || screen_permission() != Permission::Granted
    {
        return Vec::new();
    }
    let (tx, rx) = mpsc::sync_channel(1);
    fetch(move |r| {
        let _ = tx.try_send(r.map(Sendable));
    });
    let Ok(Ok(content)) = rx.recv_timeout(CONTENT_WAIT) else {
        return Vec::new();
    };
    let content = content.0;
    targets
        .iter()
        .take_while(|_| !cancel.load(Ordering::Relaxed))
        .filter_map(|&target| {
            let (filter, source) = match target {
                ThumbTarget::Display(id) => {
                    let display = find_display(&content, id).ok()?;
                    (
                        display_filter(&content, &display, false),
                        display_pixels(&display),
                    )
                }
                ThumbTarget::Window(id) => {
                    // SAFETY: property reads and a documented initialiser.
                    let window = unsafe { content.windows() }
                        .iter()
                        .find(|w| unsafe { w.windowID() } == id)?;
                    let info = window_info(&window);
                    if info.pid == own_pid() {
                        return None;
                    }
                    let filter = unsafe {
                        SCContentFilter::initWithDesktopIndependentWindow(
                            SCContentFilter::alloc(),
                            &window,
                        )
                    };
                    let size = window_pixels(&filter, &info);
                    (filter, size)
                }
            };
            screenshot(&filter, source, max_width, max_height).map(|t| (target, t))
        })
        .collect()
}

/// Builds the filter and stream. Runs on the open thread.
fn open(request: ScreenRequest, events: CaptureEvents) -> Result<Screen, VideoError> {
    if screen_permission() != Permission::Granted {
        return Err(VideoError::PermissionDenied(
            "screen recording is not allowed for Parla in System Settings".into(),
        ));
    }
    let (tx, rx) = mpsc::sync_channel(1);
    fetch(move |r| {
        let _ = tx.try_send(r.map(Sendable));
    });
    let content = rx
        .recv_timeout(CONTENT_WAIT)
        .map_err(|_| VideoError::Source("shareable content did not arrive".into()))??
        .0;

    let mut region_rect = None;
    let (filter, source_size) = match request.target {
        ScreenTarget::System(_) => {
            return Err(VideoError::Unsupported(
                "this system has no system share dialog".into(),
            ));
        }
        ScreenTarget::Display(id) => {
            let display = find_display(&content, id)?;
            (
                display_filter(&content, &display, request.include_own_windows),
                display_pixels(&display),
            )
        }
        ScreenTarget::Region { display: id, rect } => {
            let display = find_display(&content, id)?;
            // SAFETY: property reads.
            let points = unsafe {
                (
                    display.width().max(0) as u32,
                    display.height().max(0) as u32,
                )
            };
            let rect = rect.clamp_to(points.0, points.1).ok_or_else(|| {
                VideoError::Source(format!("display {id} is too small to share a region"))
            })?;
            let pixels = display_pixels(&display);
            let scale = f64::from(pixels.0) / f64::from(points.0);
            let (_, _, w, h) = rect.to_pixels(scale, pixels);
            region_rect = Some(CGRect::new(
                CGPoint::new(f64::from(rect.x), f64::from(rect.y)),
                CGSize::new(f64::from(rect.width), f64::from(rect.height)),
            ));
            (
                display_filter(&content, &display, request.include_own_windows),
                (w, h),
            )
        }
        ScreenTarget::Window(id) => {
            // SAFETY: property reads and a documented initialiser.
            let window = unsafe { content.windows() }
                .iter()
                .find(|w| unsafe { w.windowID() } == id)
                .ok_or_else(|| VideoError::Source(format!("window {id} not found")))?;
            let info = window_info(&window);
            if !request.include_own_windows && info.pid == own_pid() {
                return Err(VideoError::Source(
                    "Parla does not share its own window".into(),
                ));
            }
            let filter = unsafe {
                SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
            };
            let size = window_pixels(&filter, &info);
            (filter, size)
        }
    };

    let (width, height) = fit_within(
        source_size.0,
        source_size.1,
        request.max_width,
        request.max_height,
    );
    let fps = request.fps.max(1);
    // SAFETY: plain configuration of a new object.
    let config = unsafe { SCStreamConfiguration::new() };
    unsafe {
        config.setWidth(width as usize);
        config.setHeight(height as usize);
        config.setMinimumFrameInterval(CMTime::new(1, fps as i32));
        config.setPixelFormat(kCVPixelFormatType_32BGRA);
        config.setQueueDepth(QUEUE_DEPTH);
        config.setShowsCursor(request.show_cursor);
        if let Some(rect) = region_rect {
            config.setSourceRect(rect);
        }
        if available!(macos = 14.0) {
            config.setScalesToFit(true);
            config.setPreservesAspectRatio(true);
        }
    }

    let slot = Arc::new(FrameSlot::new(width, height, events));
    let output = ScreenOutput::new(slot.clone());
    let frames = DispatchQueue::new("parla.screen.frames", None);
    // SAFETY: documented initialiser and output registration.
    let stream = unsafe {
        SCStream::initWithFilter_configuration_delegate(
            SCStream::alloc(),
            &filter,
            &config,
            Some(ProtocolObject::from_ref(&*output)),
        )
    };
    unsafe {
        stream.addStreamOutput_type_sampleHandlerQueue_error(
            ProtocolObject::from_ref(&*output),
            SCStreamOutputType::Screen,
            Some(&frames),
        )
    }
    .map_err(|e| VideoError::Source(describe(&e)))?;

    Ok(Screen {
        stream,
        _output: output,
        _frames: frames,
        slot,
        size: (width, height),
        started: false,
    })
}

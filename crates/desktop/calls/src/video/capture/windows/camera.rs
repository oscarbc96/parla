//! The camera through Media Foundation: an `IMFSourceReader` over the
//! device's media source.
//!
//! Opening (on the open thread) enumerates the video capture devices, picks
//! the native type closest to the request ([`pick_candidate`]) and asks the
//! reader for its raw layout (NV12, YUY2 or I420) or, for MJPG and the like,
//! for NV12 (the reader's decoder and video processor produce it).
//!
//! Frames: one capture thread per camera blocks in the synchronous
//! `ReadSample`, converts each sample to packed I420 into one new buffer (the
//! only allocation per frame) and hands it to the shared [`FrameSlot`]. No
//! polling and no timer: the thread waits for [`Camera::start`] on a
//! channel, then lives inside `ReadSample`. Dropping the camera detaches the
//! slot, sets the stop flag and shuts the media source down, which makes a
//! blocked `ReadSample` return; the thread then exits and releases the
//! reader. Dropping never waits.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFMediaBuffer, IMFMediaSource, IMFMediaType, IMFSample,
    IMFSourceReader, MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME, MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
    MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK, MF_MT_DEFAULT_STRIDE,
    MF_MT_FRAME_RATE, MF_MT_FRAME_RATE_RANGE_MAX, MF_MT_FRAME_SIZE, MF_MT_SUBTYPE,
    MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, MF_VERSION, MFCreateAttributes, MFCreateMediaType,
    MFCreateSourceReaderFromMediaSource, MFEnumDeviceSources, MFSTARTUP_FULL, MFShutdown,
    MFStartup,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::core::{GUID, PCWSTR, PWSTR, w};

use super::super::camera_format::{
    CameraCandidate, CameraFault, CameraPixels, chosen_fps, classify_hresult, consent_permission,
    fault_error, mf_output_fourcc, mf_pixels, pack_pair, pick_candidate, ratio_fps, sample_to_i420,
    unpack_pair,
};
use super::super::convert::even_size;
use super::super::slot::{FramePacer, FrameSlot};
use super::super::{
    CameraDevice, CameraRequest, CameraSource, CaptureEvent, CaptureEvents, Pending, Permission,
    spawn_open,
};
use crate::video::{FrameTx, I420Frame, VideoError};

/// `MF_SOURCE_READER_FIRST_VIDEO_STREAM`.
const FIRST_VIDEO_STREAM: u32 = 0xFFFF_FFFC;
/// `MF_SOURCE_READER_FLAG` bits `ReadSample` reports.
const READERF_ERROR: u32 = 0x1;
const READERF_END_OF_STREAM: u32 = 0x2;
const READERF_CURRENT_TYPE_CHANGED: u32 = 0x20;

fn fault(what: &str, e: &windows::core::Error) -> VideoError {
    fault_error(classify_hresult(e.code().0), what, &e.message())
}

fn at(what: &'static str) -> impl Fn(windows::core::Error) -> VideoError {
    move |e| fault(what, &e)
}

/// Keeps Media Foundation started while it lives (the start is counted).
struct MfGuard;

impl MfGuard {
    fn new() -> Result<Self, VideoError> {
        // SAFETY: plain initialisation; a thread already in another COM mode
        // answers an error code that is fine to ignore.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        // SAFETY: paired with `MFShutdown` in `Drop`.
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
            .map_err(at("starting Media Foundation"))?;
        Ok(Self)
    }
}

impl Drop for MfGuard {
    fn drop(&mut self) {
        // SAFETY: balances the `MFStartup` of `new`.
        let _ = unsafe { MFShutdown() };
    }
}

/// A video capture device: its symbolic link (the id), name and activation.
struct Device {
    id: String,
    name: String,
    activate: IMFActivate,
}

fn string_of(activate: &IMFActivate, key: &GUID) -> Option<String> {
    let mut text = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: out slots; the string is CoTaskMem allocated and freed below.
    unsafe { activate.GetAllocatedString(key, &mut text, &mut len) }.ok()?;
    // SAFETY: `text` holds `len` valid UTF-16 units until freed.
    let value = unsafe { text.to_string() }.ok();
    // SAFETY: allocated by `GetAllocatedString`.
    unsafe { CoTaskMemFree(Some(text.0 as *const std::ffi::c_void)) };
    value
}

/// The attached video capture devices, in the system's order.
fn devices(_mf: &MfGuard) -> Result<Vec<Device>, VideoError> {
    let mut attributes: Option<IMFAttributes> = None;
    // SAFETY: an out slot for the new store.
    unsafe { MFCreateAttributes(&mut attributes, 1) }.map_err(at("listing cameras"))?;
    let attributes =
        attributes.ok_or_else(|| VideoError::Source("listing cameras failed".into()))?;
    // SAFETY: live attribute store, constant keys.
    unsafe {
        attributes.SetGUID(
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE,
            &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_GUID,
        )
    }
    .map_err(at("listing cameras"))?;
    let mut array: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    // SAFETY: out slots for a CoTaskMem array of `count` activation objects.
    unsafe { MFEnumDeviceSources(&attributes, &mut array, &mut count) }
        .map_err(at("listing cameras"))?;
    if array.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: `array` holds `count` initialised entries we now own.
    let entries = unsafe { std::slice::from_raw_parts_mut(array, count as usize) };
    let found: Vec<IMFActivate> = entries.iter_mut().filter_map(Option::take).collect();
    // SAFETY: the array itself came from `MFEnumDeviceSources`; its entries
    // were taken above.
    unsafe { CoTaskMemFree(Some(array as *const std::ffi::c_void)) };
    Ok(found
        .into_iter()
        .filter_map(|activate| {
            let id = string_of(
                &activate,
                &MF_DEVSOURCE_ATTRIBUTE_SOURCE_TYPE_VIDCAP_SYMBOLIC_LINK,
            )?;
            let name = string_of(&activate, &MF_DEVSOURCE_ATTRIBUTE_FRIENDLY_NAME)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| id.clone());
            Some(Device { id, name, activate })
        })
        .collect())
}

pub fn list_cameras() -> Result<Vec<CameraDevice>, VideoError> {
    let mf = MfGuard::new()?;
    Ok(devices(&mf)?
        .into_iter()
        .map(|d| CameraDevice {
            id: d.id,
            name: d.name,
        })
        .collect())
}

/// A registry string value, `None` when it is not set.
fn registry_text(root: HKEY, key: PCWSTR) -> Option<String> {
    let mut buf = [0u16; 32];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: `buf` is writable for `bytes` bytes.
    let status = unsafe {
        RegGetValueW(
            root,
            key,
            w!("Value"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (bytes as usize / 2).min(buf.len());
    let text = String::from_utf16_lossy(&buf[..units]);
    Some(text.trim_end_matches('\0').to_owned())
}

/// The camera privacy settings: the all-apps switch and the desktop-apps
/// switch, per user and per machine. Desktop apps are never prompted, so
/// the answer is granted or denied.
pub fn camera_permission() -> Permission {
    let user = |key: PCWSTR| registry_text(HKEY_CURRENT_USER, key);
    let machine = |key: PCWSTR| registry_text(HKEY_LOCAL_MACHINE, key);
    let all = w!(
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam"
    );
    let desktop = w!(
        r"Software\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged"
    );
    let values = [user(all), user(desktop), machine(all), machine(desktop)];
    let refs: Vec<Option<&str>> = values.iter().map(Option::as_deref).collect();
    consent_permission(&refs)
}

pub async fn request_camera_permission() -> Permission {
    camera_permission()
}

/// The camera's `IMFMediaType` for a fourcc: `{fourcc-0000-0010-8000-00AA00389B71}`.
fn subtype_guid(fourcc: u32) -> GUID {
    GUID::from_values(
        fourcc,
        0,
        0x0010,
        [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    )
}

/// One native type of the camera with what [`pick_candidate`] needs.
struct Native {
    media_type: IMFMediaType,
    fourcc: u32,
    candidate: CameraCandidate,
}

fn natives(reader: &IMFSourceReader) -> Vec<Native> {
    let mut found = Vec::new();
    for index in 0.. {
        // SAFETY: a plain query; it fails past the last type.
        let Ok(media_type) = (unsafe { reader.GetNativeMediaType(FIRST_VIDEO_STREAM, index) })
        else {
            break;
        };
        // SAFETY: plain attribute reads of a live type.
        let (subtype, size, max_rate, rate) = unsafe {
            (
                media_type.GetGUID(&MF_MT_SUBTYPE),
                media_type.GetUINT64(&MF_MT_FRAME_SIZE),
                media_type.GetUINT64(&MF_MT_FRAME_RATE_RANGE_MAX),
                media_type.GetUINT64(&MF_MT_FRAME_RATE),
            )
        };
        let (Ok(subtype), Ok(size)) = (subtype, size) else {
            continue;
        };
        let (width, height) = unpack_pair(size);
        let (num, den) = unpack_pair(max_rate.or(rate).unwrap_or(0));
        let fourcc = subtype.data1;
        found.push(Native {
            media_type,
            fourcc,
            candidate: CameraCandidate {
                // What the reader will deliver for this native type.
                pixels: mf_pixels(mf_output_fourcc(fourcc)).unwrap_or(CameraPixels::Nv12),
                width,
                height,
                max_fps: ratio_fps(num, den),
            },
        });
    }
    found
}

/// What the capture thread reads: the reader and the delivered layout.
struct Stream {
    reader: IMFSourceReader,
    pixels: CameraPixels,
    width: u32,
    height: u32,
    stride: i32,
}

// SAFETY: Media Foundation objects are free threaded (the thread joins the
// multithreaded apartment); the reader is used from the capture thread alone
// after the hand-over, apart from the source's `Shutdown` in `Drop`, which
// the system allows from any thread to end a blocked read.
unsafe impl Send for Stream {}

enum Control {
    Activate,
}

/// An open camera, not yet capturing.
pub struct Camera {
    slot: Arc<FrameSlot>,
    control: Option<Sender<Control>>,
    stop: Arc<AtomicBool>,
    source: IMFMediaSource,
    activate: IMFActivate,
    _mf: MfGuard,
    size: (u32, u32),
    fps: u32,
}

// SAFETY: see `Stream`: the source and activation object are free threaded
// and only shut down (from any thread) after the hand-over.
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
        self.control
            .as_ref()
            .and_then(|c| c.send(Control::Activate).ok())
            .ok_or_else(|| VideoError::Source("the camera has already ended".into()))
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.slot.detach();
        self.stop.store(true, Ordering::Release);
        // Wakes the thread when it still waits for `start`.
        self.control.take();
        // Ends a read that is blocked inside the driver; without waiting.
        // SAFETY: both objects are live; shutting down twice is harmless.
        unsafe {
            let _ = self.source.Shutdown();
            let _ = self.activate.ShutdownObject();
        }
    }
}

/// Opens the device and its reader. Runs on the open thread.
fn open(request: CameraRequest, events: CaptureEvents) -> Result<Camera, VideoError> {
    match camera_permission() {
        Permission::Denied | Permission::Restricted => {
            return Err(fault_error(CameraFault::Denied, "opening the camera", ""));
        }
        _ => {}
    }
    let mf = MfGuard::new()?;
    let mut all = devices(&mf)?;
    if all.is_empty() {
        return Err(VideoError::Source("no camera is connected".into()));
    }
    let device = match &request.device_id {
        None => all.swap_remove(0),
        Some(id) => all
            .into_iter()
            .find(|d| &d.id == id)
            .ok_or_else(|| VideoError::Source("that camera is not connected".into()))?,
    };
    // SAFETY: a live activation object; it hands out the media source.
    let source: IMFMediaSource =
        unsafe { device.activate.ActivateObject() }.map_err(at("opening the camera"))?;

    let mut attributes: Option<IMFAttributes> = None;
    // SAFETY: an out slot for the new store.
    unsafe { MFCreateAttributes(&mut attributes, 1) }.map_err(at("opening the camera"))?;
    let attributes =
        attributes.ok_or_else(|| VideoError::Source("opening the camera failed".into()))?;
    // Lets the reader convert (colour space, MJPG decode) to what is asked.
    // SAFETY: live store, constant key.
    unsafe { attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1) }
        .map_err(at("opening the camera"))?;
    // SAFETY: a live source and attribute store.
    let reader = unsafe { MFCreateSourceReaderFromMediaSource(&source, &attributes) }
        .map_err(at("opening the camera"))?;

    let types = natives(&reader);
    let candidates: Vec<CameraCandidate> = types.iter().map(|n| n.candidate).collect();
    let pick = pick_candidate(&candidates, request.width, request.height, request.fps)
        .ok_or_else(|| VideoError::Source("the camera offers no video formats".into()))?;
    let native = &types[pick];
    let fps = chosen_fps(request.fps, native.candidate.max_fps);

    // The native type with the layout and rate we want.
    // SAFETY: plain creation and attribute copies on live objects.
    let wanted = unsafe {
        let wanted = MFCreateMediaType().map_err(at("opening the camera"))?;
        native
            .media_type
            .CopyAllItems(&wanted)
            .map_err(at("opening the camera"))?;
        wanted
            .SetGUID(
                &MF_MT_SUBTYPE,
                &subtype_guid(mf_output_fourcc(native.fourcc)),
            )
            .map_err(at("opening the camera"))?;
        wanted
            .SetUINT64(&MF_MT_FRAME_RATE, pack_pair(fps, 1))
            .map_err(at("opening the camera"))?;
        wanted
    };
    // SAFETY: a live reader and type.
    unsafe {
        reader
            .SetStreamSelection(FIRST_VIDEO_STREAM, true)
            .map_err(at("opening the camera"))?;
        reader
            .SetCurrentMediaType(FIRST_VIDEO_STREAM, None, &wanted)
            .map_err(at("opening the camera"))?;
    }
    let (pixels, width, height, stride) = current_format(&reader)?;
    let size = even_size(width, height);

    let slot = Arc::new(FrameSlot::new(size.0, size.1, events));
    let stop = Arc::new(AtomicBool::new(false));
    let (control, commands) = mpsc::channel();
    let stream = Stream {
        reader,
        pixels,
        width,
        height,
        stride,
    };
    let thread_mf = MfGuard::new()?;
    let (thread_slot, thread_stop) = (slot.clone(), stop.clone());
    std::thread::Builder::new()
        .name("parla-camera".into())
        .spawn(move || capture_loop(stream, commands, thread_slot, thread_stop, fps, thread_mf))
        .map_err(|e| VideoError::Thread(e.to_string()))?;
    Ok(Camera {
        slot,
        control: Some(control),
        stop,
        source,
        activate: device.activate,
        _mf: mf,
        size,
        fps,
    })
}

/// The layout, size and row stride the reader delivers now.
fn current_format(reader: &IMFSourceReader) -> Result<(CameraPixels, u32, u32, i32), VideoError> {
    // SAFETY: plain queries of a live reader and its type.
    let (subtype, size, stride) = unsafe {
        let current = reader
            .GetCurrentMediaType(FIRST_VIDEO_STREAM)
            .map_err(at("reading the camera format"))?;
        (
            current
                .GetGUID(&MF_MT_SUBTYPE)
                .map_err(at("reading the camera format"))?,
            current
                .GetUINT64(&MF_MT_FRAME_SIZE)
                .map_err(at("reading the camera format"))?,
            // Stored as an unsigned value holding a signed stride.
            current.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or(0) as i32,
        )
    };
    let pixels = mf_pixels(subtype.data1)
        .ok_or_else(|| VideoError::Source("the camera gave a format Parla cannot read".into()))?;
    let (width, height) = unpack_pair(size);
    Ok((pixels, width, height, stride))
}

/// The bytes of a sample's buffer, copied into one new I420 frame.
fn convert(sample: &IMFSample, stream: &Stream) -> Result<Vec<u8>, VideoError> {
    // SAFETY: the buffer is locked for the copy and unlocked on every path.
    unsafe {
        let buffer: IMFMediaBuffer = sample
            .ConvertToContiguousBuffer()
            .map_err(at("reading a camera frame"))?;
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        buffer
            .Lock(&mut data, None, Some(&mut len))
            .map_err(at("reading a camera frame"))?;
        let converted = if data.is_null() {
            Err(VideoError::Frame("empty camera sample".into()))
        } else {
            sample_to_i420(
                stream.pixels,
                std::slice::from_raw_parts(data, len as usize),
                stream.width,
                stream.height,
                stream.stride,
            )
        };
        let _ = buffer.Unlock();
        converted
    }
}

/// The capture thread: waits to be started, then lives in `ReadSample`.
fn capture_loop(
    mut stream: Stream,
    commands: Receiver<Control>,
    slot: Arc<FrameSlot>,
    stop: Arc<AtomicBool>,
    fps: u32,
    _mf: MfGuard,
) {
    // Blocks until `start`, or ends when the camera was dropped first.
    if commands.recv().is_err() {
        return;
    }
    let mut pacer = FramePacer::new(fps);
    let report = |event: CaptureEvent| {
        if !stop.load(Ordering::Acquire) {
            slot.event(event);
        }
    };
    while !stop.load(Ordering::Acquire) {
        let mut flags = 0u32;
        let mut time = 0i64;
        let mut sample: Option<IMFSample> = None;
        // SAFETY: out slots that live across the call; it blocks until a
        // sample, a stream event or the source's shutdown.
        let read = unsafe {
            stream.reader.ReadSample(
                FIRST_VIDEO_STREAM,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )
        };
        if let Err(e) = read {
            let lost = classify_hresult(e.code().0) == CameraFault::Lost;
            report(if lost {
                CaptureEvent::Disconnected
            } else {
                CaptureEvent::Failed(fault("reading the camera", &e).to_string())
            });
            return;
        }
        if flags & (READERF_ERROR | READERF_END_OF_STREAM) != 0 {
            report(CaptureEvent::Disconnected);
            return;
        }
        if flags & READERF_CURRENT_TYPE_CHANGED != 0 {
            match current_format(&stream.reader) {
                Ok((pixels, width, height, stride)) => {
                    (stream.pixels, stream.width, stream.height, stream.stride) =
                        (pixels, width, height, stride);
                }
                Err(e) => {
                    report(CaptureEvent::Failed(e.to_string()));
                    return;
                }
            }
        }
        let Some(sample) = sample else { continue };
        let stamp = u64::try_from(time)
            .map(|ticks| ticks / 10)
            .unwrap_or_else(|_| slot.epoch.elapsed().as_micros() as u64);
        if !slot.is_active() || !pacer.admit(stamp) {
            continue;
        }
        let (w, h) = even_size(stream.width, stream.height);
        let frame = convert(&sample, &stream)
            .and_then(|data| I420Frame::new(w, h, stamp, data))
            .ok();
        match frame {
            Some(frame) if (w, h) == (slot.width, slot.height) => slot.send(frame),
            _ => {
                slot.rejected.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

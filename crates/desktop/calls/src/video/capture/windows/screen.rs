//! The screen through Windows.Graphics.Capture: a display, one window or a
//! region of a display.
//!
//! One free-threaded frame pool per share. Its `FrameArrived` handler runs
//! on the system thread pool, never blocks (a busy handler skips the event
//! and the next one drains the pool), drops frames that come sooner than the
//! frame rate asks, copies the newest into a reused CPU staging texture and
//! converts it to I420 into one new buffer: the only allocation per frame.
//! A display or region share that leaves Parla's windows out checks them
//! before each frame it sends ([`super::own_windows`]).

use std::fmt::Display;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, TryLockError};

use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice};
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{IInspectable, Interface};

use super::super::convert::{crop_scale_bgra_to_i420, fit_within, i420_len};
use super::super::slot::{FramePacer, FrameSlot};
use super::super::{
    CaptureEvent, CaptureEvents, Pending, Permission, ScreenRequest, ScreenSource, ScreenTarget,
    region_crop, spawn_open,
};
use super::enumerate::{monitor_from_id, monitor_pixels, window_from_id, window_pid};
use super::own_windows::{Hiding, Refused};
use crate::video::{FrameTx, I420Frame, VideoError};

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
/// One frame in flight and one being filled.
const BUFFERS: i32 = 2;

pub fn screen_permission() -> Permission {
    // Windows asks the user for nothing before a capture (the picker is
    // Parla's own); the only gate is the system supporting the API.
    if GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        Permission::Granted
    } else {
        Permission::Unsupported
    }
}

pub fn request_screen_permission() -> Permission {
    screen_permission()
}

fn source<E: Display>(what: &'static str) -> impl Fn(E) -> VideoError {
    move |e| VideoError::Source(format!("{what}: {e}"))
}

/// What of the frame texture is delivered.
#[derive(Clone, Copy)]
enum Area {
    /// All of the frame's content (a display or a window).
    Content,
    /// A fixed rectangle of the display, in its pixels.
    Region((u32, u32, u32, u32)),
}

/// A readback texture, reused while the frame size stays.
struct Staging {
    texture: ID3D11Texture2D,
    width: u32,
    height: u32,
}

struct State {
    pacer: FramePacer,
    /// The size the frame pool was last created or recreated with.
    pool_size: SizeInt32,
    staging: Option<Staging>,
    /// An error was already reported; the stream is over.
    failed: bool,
}

/// What the frame handler needs. The context is used only under `state`.
struct Shared {
    slot: Arc<FrameSlot>,
    device: IDirect3DDevice,
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    area: Area,
    /// Parla's own windows must not show.
    hides_own: bool,
    state: Mutex<State>,
}

// SAFETY: the Direct3D 11 device and the WinRT device wrapper are free
// threaded, and the immediate context and the staging texture are touched
// only while holding `state`.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

impl Shared {
    /// Runs for every `FrameArrived`; see the module docs.
    fn on_frame(&self, pool: &Direct3D11CaptureFramePool) {
        let mut state = match self.state.try_lock() {
            Ok(state) => state,
            // Another event is converting; it or the next one drains the pool.
            Err(TryLockError::WouldBlock) => return,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
        };
        // Keep only the newest frame: older ones are stale for live video.
        let mut newest = None;
        while let Ok(frame) = pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(frame) {
                let _ = old.Close();
            }
        }
        let Some(frame) = newest else { return };
        let stamp = frame
            .SystemRelativeTime()
            .ok()
            .and_then(|t| u64::try_from(t.duration).ok())
            .map(|ticks| ticks / 10)
            .unwrap_or_else(|| self.slot.epoch.elapsed().as_micros() as u64);
        if !self.slot.is_active() || state.failed || !state.pacer.admit(stamp) {
            let _ = frame.Close();
            return;
        }
        if self.hides_own {
            match Hiding::clean(stamp) {
                Ok(true) => {}
                Ok(false) => {
                    // The next frame shows the same screen without them.
                    state.pacer.restart();
                    let _ = frame.Close();
                    return;
                }
                Err(Refused) => {
                    state.failed = true;
                    let _ = frame.Close();
                    self.slot.event(CaptureEvent::OwnWindows);
                    return;
                }
            }
        }
        let content = frame.ContentSize().unwrap_or(state.pool_size);
        if content.Width > 0
            && content.Height > 0
            && (content.Width, content.Height) != (state.pool_size.Width, state.pool_size.Height)
        {
            // The shared window or display changed size: later frames match.
            if pool
                .Recreate(&self.device, FORMAT, BUFFERS, content)
                .is_ok()
            {
                state.pool_size = content;
            }
        }
        let result = self.convert(&mut state, &frame, content, stamp);
        let _ = frame.Close();
        match result {
            Ok(Some(frame)) => self.slot.send(frame),
            Ok(None) => {
                self.slot.rejected.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                state.failed = true;
                self.slot
                    .event(CaptureEvent::Failed(format!("frame readback: {e}")));
            }
        }
    }

    /// Reads the frame back and converts it. `Ok(None)` for a frame the
    /// converter refused (a size it cannot take); `Err` for a device error.
    fn convert(
        &self,
        state: &mut State,
        frame: &windows::Graphics::Capture::Direct3D11CaptureFrame,
        content: SizeInt32,
        stamp: u64,
    ) -> windows::core::Result<Option<I420Frame>> {
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: the surface of a capture frame is a D3D11 texture.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: a writable descriptor.
        unsafe { texture.GetDesc(&mut desc) };
        if let Area::Region((x, y, w, h)) = self.area
            && (x.saturating_add(w) > desc.Width || y.saturating_add(h) > desc.Height)
        {
            // The display shrank under the region: fail once, not per frame.
            state.failed = true;
            self.slot.event(CaptureEvent::Failed(
                "the shared region no longer fits the display".into(),
            ));
            return Ok(None);
        }
        let staging = match &state.staging {
            Some(s) if (s.width, s.height) == (desc.Width, desc.Height) => s.texture.clone(),
            _ => {
                let wanted = D3D11_TEXTURE2D_DESC {
                    Width: desc.Width,
                    Height: desc.Height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: desc.Format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_STAGING,
                    BindFlags: 0,
                    CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                    MiscFlags: 0,
                };
                let mut created = None;
                // SAFETY: a valid descriptor and an out slot.
                unsafe {
                    self.d3d
                        .CreateTexture2D(&wanted, None, Some(&mut created))?
                };
                let texture = created.ok_or_else(|| {
                    windows::core::Error::from(windows::Win32::Foundation::E_POINTER)
                })?;
                state.staging = Some(Staging {
                    texture: texture.clone(),
                    width: desc.Width,
                    height: desc.Height,
                });
                texture
            }
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: both textures belong to this device and the context is
        // used under `state` only; the map is undone below.
        unsafe {
            self.context.CopyResource(&staging, &texture);
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        }
        let stride = mapped.RowPitch as usize;
        // SAFETY: a mapped texture spans RowPitch bytes per row for Height rows.
        let src = unsafe {
            std::slice::from_raw_parts(mapped.pData as *const u8, stride * desc.Height as usize)
        };
        let crop = match self.area {
            Area::Content => (
                0,
                0,
                (content.Width.max(0) as u32).min(desc.Width),
                (content.Height.max(0) as u32).min(desc.Height),
            ),
            Area::Region(rect) => rect,
        };
        let (width, height) = (self.slot.width, self.slot.height);
        let mut data = vec![0u8; i420_len(width, height)];
        let converted = crop_scale_bgra_to_i420(src, stride, crop, width, height, &mut data);
        // SAFETY: mapped above.
        unsafe { self.context.Unmap(&staging, 0) };
        Ok(converted
            .ok()
            .and_then(|()| I420Frame::new(width, height, stamp, data).ok()))
    }
}

/// An open screen share, not yet capturing.
pub struct Screen {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    slot: Arc<FrameSlot>,
    frame_token: i64,
    closed_token: i64,
    size: (u32, u32),
    /// Dropped after the capture is closed, so no frame sees the windows come
    /// back.
    _hiding: Option<Hiding>,
}

// SAFETY: the capture item, frame pool and session are agile WinRT objects
// (the pool is created free-threaded); after the open thread hands them over,
// the only calls are `StartCapture`, the removals and `Close`, all of which
// the system allows from any thread.
unsafe impl Send for Screen {}

impl Screen {
    pub fn begin(
        request: ScreenRequest,
        events: CaptureEvents,
    ) -> Result<Pending<ScreenSource>, VideoError> {
        spawn_open("parla-screen-open", move || {
            open(request, events).map(|inner| ScreenSource { inner })
        })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn start(&mut self, out: FrameTx) -> Result<(), VideoError> {
        self.slot.attach(out);
        self.session
            .StartCapture()
            .map_err(source("starting the capture"))?;
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.slot.detach();
        // Without waiting: the handlers stop being called, then the session
        // and the pool close.
        let _ = self.pool.RemoveFrameArrived(self.frame_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn create_with(
    driver: D3D_DRIVER_TYPE,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: out slots for the device and its immediate context.
    unsafe {
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    match (device, context) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(windows::Win32::Foundation::E_POINTER.into()),
    }
}

/// A Direct3D 11 device with BGRA support (the software one when there is
/// no GPU) and its WinRT wrapper.
fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice), VideoError> {
    let (d3d, context) = create_with(D3D_DRIVER_TYPE_HARDWARE)
        .or_else(|_| create_with(D3D_DRIVER_TYPE_WARP))
        .map_err(source("creating the Direct3D device"))?;
    let wrap = || -> windows::core::Result<IDirect3DDevice> {
        let dxgi: IDXGIDevice = d3d.cast()?;
        // SAFETY: a live DXGI device.
        unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()
    };
    // The free-threaded frame pool and our immediate context share this
    // device from different threads: serialise access to it.
    if let Ok(multithread) = d3d.cast::<ID3D11Multithread>() {
        // SAFETY: a live device; the call only flips a flag.
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
    }
    let device = wrap().map_err(source("wrapping the Direct3D device"))?;
    Ok((d3d, context, device))
}

/// The pixels per point of a monitor (its DPI over 96).
fn monitor_scale(monitor: HMONITOR) -> f64 {
    let (mut x, mut y) = (0u32, 0u32);
    // SAFETY: writable u32s.
    match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) if x > 0 => f64::from(x) / 96.0,
        _ => 1.0,
    }
}

/// Builds the item, frame pool and session. Runs on the open thread.
fn open(request: ScreenRequest, events: CaptureEvents) -> Result<Screen, VideoError> {
    if screen_permission() != Permission::Granted {
        return Err(VideoError::Unsupported(
            "this version of Windows cannot capture the screen".into(),
        ));
    }
    // Free-threaded WinRT objects: join the multithreaded apartment (a thread
    // already in another mode is fine, the call just says so).
    // SAFETY: plain initialisation of this thread.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(source("capture interop"))?;

    // First, so that every error below puts the windows back.
    let hiding = match request.target {
        ScreenTarget::Display(_) | ScreenTarget::Region { .. } if !request.include_own_windows => {
            Some(Hiding::start().map_err(|Refused| VideoError::OwnWindows)?)
        }
        _ => None,
    };
    let (item, area, output) = match request.target {
        ScreenTarget::System(_) => {
            return Err(VideoError::Unsupported(
                "this system has no system share dialog".into(),
            ));
        }
        ScreenTarget::Display(id) => {
            let monitor = monitor_from_id(id);
            // SAFETY: the interop call validates the handle.
            let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor) }
                .map_err(source("display not available"))?;
            let size = item.Size().map_err(source("display size"))?;
            let output = fit_within(
                size.Width.max(0) as u32,
                size.Height.max(0) as u32,
                request.max_width,
                request.max_height,
            );
            (item, Area::Content, output)
        }
        ScreenTarget::Region { display: id, rect } => {
            let monitor = monitor_from_id(id);
            let pixels = monitor_pixels(monitor)
                .ok_or_else(|| VideoError::Source(format!("display {id} not found")))?;
            let crop = region_crop(
                pixels,
                monitor_scale(monitor),
                rect,
                (request.max_width, request.max_height),
            )
            .ok_or_else(|| {
                VideoError::Source(format!("display {id} is too small to share a region"))
            })?;
            // SAFETY: the interop call validates the handle.
            let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor) }
                .map_err(source("display not available"))?;
            (item, Area::Region(crop.crop), crop.output)
        }
        ScreenTarget::Window(id) => {
            let hwnd = window_from_id(id);
            // SAFETY: a plain query.
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
                return Err(VideoError::Source(format!("window {id} not found")));
            }
            if !request.include_own_windows && window_pid(hwnd) == Some(std::process::id()) {
                return Err(VideoError::Source(
                    "Parla does not share its own window".into(),
                ));
            }
            // SAFETY: the interop call validates the handle.
            let item: GraphicsCaptureItem =
                unsafe { interop.CreateForWindow(hwnd) }.map_err(source("window not available"))?;
            let size = item.Size().map_err(source("window size"))?;
            let output = fit_within(
                size.Width.max(0) as u32,
                size.Height.max(0) as u32,
                request.max_width,
                request.max_height,
            );
            (item, Area::Content, output)
        }
    };

    let (d3d, context, device) = create_device()?;
    let size = item.Size().map_err(source("capture size"))?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, FORMAT, BUFFERS, size)
        .map_err(source("creating the frame pool"))?;
    let session = pool
        .CreateCaptureSession(&item)
        .map_err(source("creating the capture session"))?;
    let fps = request.fps.max(1);
    // Where the system lacks these (older Windows), the defaults stand.
    let _ = session.SetIsCursorCaptureEnabled(request.show_cursor);
    // Unpackaged apps without GraphicsCaptureAccess get an error here; the
    // system's yellow capture border may then show. Not fatal.
    let _ = session.SetIsBorderRequired(false);
    let _ = session.SetMinUpdateInterval(TimeSpan {
        duration: 10_000_000 / i64::from(fps),
    });

    let slot = Arc::new(FrameSlot::new(output.0, output.1, events));
    let shared = Arc::new(Shared {
        slot: slot.clone(),
        device,
        d3d,
        context,
        area,
        hides_own: hiding.is_some(),
        state: Mutex::new(State {
            pacer: FramePacer::new(fps),
            pool_size: size,
            staging: None,
            failed: false,
        }),
    });
    let on_frame =
        TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(move |pool, _| {
            if let Some(pool) = pool.as_ref() {
                shared.on_frame(pool);
            }
            Ok(())
        });
    let frame_token = pool
        .FrameArrived(&on_frame)
        .map_err(source("watching frames"))?;
    let on_closed = {
        let slot = slot.clone();
        TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
            slot.event(CaptureEvent::Disconnected);
            Ok(())
        })
    };
    let closed_token = item
        .Closed(&on_closed)
        .map_err(source("watching the share"))?;

    Ok(Screen {
        item,
        pool,
        session,
        slot,
        frame_token,
        closed_token,
        size: output,
        _hiding: hiding,
    })
}

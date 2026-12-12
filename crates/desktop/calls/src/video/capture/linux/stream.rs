//! The PipeWire side of a share: one thread and one main loop per share.
//!
//! The thread connects to the portal's PipeWire remote with the fd the
//! dialog granted, offers 32-bit RGB formats (shared memory, no DMA-BUF),
//! and converts each frame to I420 into the shared frame slot. It replies
//! to the opener when the first format arrives (the size is known then), and
//! ends when the share is dropped, the stream breaks or the portal ends it.
//! Nothing here polls or sleeps: the loop wakes on PipeWire events and on
//! the control channel.

use std::cell::RefCell;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{SyncSender, sync_channel};

use pipewire as pw;
use pw::context::ContextRc;
use pw::main_loop::{MainLoopRc, MainLoopWeak};
use pw::properties::properties;
use pw::spa;
use pw::spa::param::ParamType;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::serialize::PodSerializer;
use pw::spa::pod::{Pod, Property, Value};
use pw::spa::sys::{SPA_META_Header, SPA_PARAM_META_size, SPA_PARAM_META_type};
use pw::spa::utils::{Direction, SpaTypes};
use pw::stream::{Stream, StreamFlags, StreamRc, StreamState};

use super::super::convert::{PixelOrder, crop_scale_rgb32_to_i420, fit_within, i420_len};
use super::super::portal::{
    RegionMismatch, StreamGeometry, frame_layout, pixel_order, portal_region_crop,
};
use super::super::slot::{FramePacer, FrameSlot};
use super::super::{CaptureEvent, CaptureEvents, RegionRect, ScreenRequest, ScreenTarget};
use super::portal::{self, Granted};
use crate::video::{I420Frame, VideoError};

/// What the owner of the share can ask of its thread.
pub enum Control {
    /// Start delivering frames.
    Activate,
    /// End the share.
    Stop,
}

/// A started share.
pub struct Opened {
    pub slot: Arc<FrameSlot>,
    pub control: pw::channel::Sender<Control>,
    pub output: (u32, u32),
}

/// What the opener waits for.
struct Ready {
    slot: Arc<FrameSlot>,
    output: (u32, u32),
}

/// `spa_chunk.flags` bit: the producer marked the buffer unusable.
const CHUNK_CORRUPTED: i32 = 1;
/// The id of the core proxy, and the error a vanished remote reports.
const CORE_ID: u32 = 0;
const EPIPE: i32 = 32;

/// Starts the stream thread and waits until the first format has arrived (or
/// the stream failed). No timer: a stream that never negotiates keeps the
/// open thread waiting, and the person can still stop the share.
pub fn spawn(
    granted: Granted,
    request: ScreenRequest,
    events: CaptureEvents,
) -> Result<Opened, VideoError> {
    let (reply_tx, reply_rx) = sync_channel(1);
    let (control_tx, control_rx) = pw::channel::channel::<Control>();
    let spawned = std::thread::Builder::new()
        .name("parla-screen-pw".into())
        .spawn(move || run(granted, request, events, control_rx, reply_tx));
    if let Err(e) = spawned {
        return Err(VideoError::Thread(e.to_string()));
    }
    match reply_rx.recv() {
        Ok(Ok(ready)) => Ok(Opened {
            slot: ready.slot,
            control: control_tx,
            output: ready.output,
        }),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(VideoError::Source(
            "the screen share ended before it started".into(),
        )),
    }
}

type Reply = SyncSender<Result<Ready, VideoError>>;

fn source<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> VideoError {
    move |e| VideoError::Source(format!("{what}: {e}"))
}

fn run(
    granted: Granted,
    request: ScreenRequest,
    events: CaptureEvents,
    control: pw::channel::Receiver<Control>,
    reply: Reply,
) {
    let Granted {
        fd,
        node,
        position,
        logical,
        session,
    } = granted;
    let result = pipewire_main(
        fd, node, position, logical, request, events, control, &reply,
    );
    if let Err(e) = result {
        // Before the first format: the opener learns why. After it the
        // buffered reply was already taken and this send is a no-op.
        let _ = reply.try_send(Err(e));
    }
    drop(reply);
    portal::close(session);
}

/// What the converter does with each frame of the stream.
enum Plan {
    /// All of the stream (a display or a window), scaled into the output.
    Content,
    /// A rectangle of the display the dialog gave.
    Region {
        display: (u32, u32),
        rect: RegionRect,
        position: Option<(i32, i32)>,
        logical: Option<(u32, u32)>,
    },
}

struct State {
    plan: Plan,
    max: (u32, u32),
    fps: u32,
    events: CaptureEvents,
    reply: Option<Reply>,
    mainloop: MainLoopWeak,
    slot: Option<Arc<FrameSlot>>,
    order: Option<PixelOrder>,
    /// The negotiated frame size.
    size: (u32, u32),
    /// What is cropped out of the frame.
    crop: (u32, u32, u32, u32),
    /// The delivered size, fixed from the first format on.
    output: (u32, u32),
    pacer: FramePacer,
    /// A failure was already reported; the stream is over.
    ended: bool,
}

#[allow(clippy::too_many_arguments)]
fn pipewire_main(
    fd: std::os::fd::OwnedFd,
    node: u32,
    position: Option<(i32, i32)>,
    logical: Option<(u32, u32)>,
    request: ScreenRequest,
    events: CaptureEvents,
    control: pw::channel::Receiver<Control>,
    reply: &Reply,
) -> Result<(), VideoError> {
    pw::init();
    let mainloop = MainLoopRc::new(None).map_err(source("PipeWire loop"))?;
    let context = ContextRc::new(&mainloop, None).map_err(source("PipeWire context"))?;
    let core = context
        .connect_fd_rc(fd, None)
        .map_err(source("PipeWire connection"))?;
    let stream = StreamRc::new(
        core.clone(),
        "parla-screen",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(source("PipeWire stream"))?;

    let plan = match (request.target, request.display_points) {
        (ScreenTarget::Region { rect, .. }, Some(display)) => Plan::Region {
            display,
            rect,
            position,
            logical,
        },
        (ScreenTarget::Region { .. }, None) => {
            return Err(VideoError::Source(
                "the size of the display the region was drawn on is unknown".into(),
            ));
        }
        _ => Plan::Content,
    };
    let fps = request.fps.max(1);
    let state = Rc::new(RefCell::new(State {
        plan,
        max: (request.max_width, request.max_height),
        fps,
        events,
        reply: None,
        mainloop: mainloop.downgrade(),
        slot: None,
        order: None,
        size: (0, 0),
        crop: (0, 0, 0, 0),
        output: (0, 0),
        pacer: FramePacer::new(fps),
        ended: false,
    }));
    // The callbacks answer the opener through a clone; `run` keeps the
    // original for failures before this point.
    state.borrow_mut().reply = Some(reply.clone());

    // The core: a vanished remote (the portal ended the session) breaks the pipe.
    let core_state = state.clone();
    let _core_listener = core
        .add_listener_local()
        .error(move |id, _seq, res, message| {
            if id == CORE_ID
                && res == -EPIPE
                && let Ok(mut state) = core_state.try_borrow_mut()
            {
                state.end(Some(format!(
                    "the connection to PipeWire closed: {message}"
                )));
            }
        })
        .register();

    let listener = stream
        .add_local_listener_with_user_data(state.clone())
        .state_changed(on_state_changed)
        .param_changed(on_param_changed)
        .process(on_process)
        .register()
        .map_err(source("PipeWire listener"))?;

    let formats = enum_formats(fps)?;
    let meta = header_meta()?;
    let mut params: Vec<&Pod> = Vec::new();
    for bytes in [&formats, &meta] {
        params.push(Pod::from_bytes(bytes).ok_or_else(|| {
            VideoError::Source("PipeWire stream parameters did not serialize".into())
        })?);
    }
    stream
        .connect(
            Direction::Input,
            Some(node),
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::INACTIVE,
            &mut params,
        )
        .map_err(source("connecting the PipeWire stream"))?;

    let loop_weak = mainloop.downgrade();
    let control_stream = stream.clone();
    let attached = control.attach(mainloop.loop_(), move |message| match message {
        Control::Activate => {
            let _ = control_stream.set_active(true);
        }
        Control::Stop => {
            if let Some(main) = loop_weak.upgrade() {
                main.quit();
            }
        }
    });

    mainloop.run();

    // Stop listening first so tearing the stream down raises no event.
    drop(attached);
    drop(listener);
    let _ = stream.disconnect();
    drop(stream);
    Ok(())
}

impl State {
    /// Answers the opener, once.
    fn answer(&mut self, result: Result<Ready, VideoError>) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.try_send(result);
        }
    }

    /// The stream is over: before the first format that is the opener's
    /// error, after it a `Disconnected` for the call. Quits the loop.
    fn end(&mut self, why: Option<String>) {
        if self.ended {
            return;
        }
        self.ended = true;
        match &self.slot {
            Some(slot) => slot.event(CaptureEvent::Disconnected),
            None => self.answer(Err(VideoError::Source(
                why.unwrap_or_else(|| "the screen share stream closed".into()),
            ))),
        }
        if let Some(main) = self.mainloop.upgrade() {
            main.quit();
        }
    }

    /// A problem that stops the share but is not a disconnect.
    fn fail(&mut self, why: String) {
        if self.ended {
            return;
        }
        self.ended = true;
        match &self.slot {
            Some(slot) => slot.event(CaptureEvent::Failed(why)),
            None => self.answer(Err(VideoError::Source(why))),
        }
        if let Some(main) = self.mainloop.upgrade() {
            main.quit();
        }
    }

    /// The crop and output for a frame of `size` pixels.
    fn plan_for(&self, size: (u32, u32)) -> Result<((u32, u32, u32, u32), (u32, u32)), String> {
        match &self.plan {
            Plan::Content => Ok((
                (0, 0, size.0, size.1),
                fit_within(size.0, size.1, self.max.0, self.max.1),
            )),
            Plan::Region {
                display,
                rect,
                position,
                logical,
            } => portal_region_crop(
                *display,
                *rect,
                StreamGeometry {
                    position: *position,
                    logical: *logical,
                    pixels: size,
                },
                self.max,
            )
            .map(|c| (c.crop, c.output))
            .map_err(|mismatch| match mismatch {
                RegionMismatch::NotThisDisplay | RegionMismatch::OutsideStream => {
                    "the screen picked is not the one the region is on".to_string()
                }
                RegionMismatch::TooSmall => {
                    "the screen picked is too small to share a region".to_string()
                }
            }),
        }
    }

    /// A new format was negotiated.
    fn on_format(&mut self, info: VideoInfoRaw) {
        let size = info.size();
        let (width, height) = (size.width, size.height);
        if width == 0 || height == 0 {
            return;
        }
        let Some(order) = pixel_order(info.format().as_raw()) else {
            self.fail("the screen share uses a pixel format Parla cannot read".into());
            return;
        };
        let (crop, output) = match self.plan_for((width, height)) {
            Ok(planned) => planned,
            Err(why) => {
                self.fail(why);
                return;
            }
        };
        self.order = Some(order);
        self.size = (width, height);
        self.crop = crop;
        if self.slot.is_some() {
            // The delivered size stays; the crop followed the new frame size.
            return;
        }
        self.output = output;
        let slot = Arc::new(FrameSlot::new(output.0, output.1, self.events.clone()));
        self.slot = Some(slot.clone());
        self.answer(Ok(Ready { slot, output }));
    }

    /// Converts the newest buffer into the slot.
    ///
    /// # Safety
    /// `buffer` is a buffer just dequeued from the stream and not yet queued
    /// back, so its memory is mapped and unchanged for this call.
    unsafe fn on_buffer(&mut self, buffer: *mut pw::sys::pw_buffer) {
        let (Some(slot), Some(order)) = (self.slot.clone(), self.order) else {
            return;
        };
        if self.ended || !slot.is_active() {
            return;
        }
        // SAFETY: see the function's contract; every pointer is checked.
        unsafe {
            let spa_buffer = (*buffer).buffer;
            if spa_buffer.is_null() || (*spa_buffer).n_datas < 1 || (*spa_buffer).datas.is_null() {
                return;
            }
            let data = &*(*spa_buffer).datas;
            // No mapped memory (DMA-BUF) or no chunk: nothing to read.
            if data.data.is_null() || data.chunk.is_null() {
                return;
            }
            let chunk = &*data.chunk;
            if chunk.flags & CHUNK_CORRUPTED != 0 {
                return;
            }
            let stamp = header_pts_us(spa_buffer)
                .unwrap_or_else(|| slot.epoch.elapsed().as_micros() as u64);
            if !self.pacer.admit(stamp) {
                return;
            }
            let (width, height) = self.size;
            let Some((offset, stride)) = frame_layout(
                chunk.offset,
                chunk.size,
                chunk.stride,
                width,
                height,
                data.maxsize as usize,
            ) else {
                slot.rejected
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                return;
            };
            let mapped = std::slice::from_raw_parts(data.data as *const u8, data.maxsize as usize);
            let (out_w, out_h) = self.output;
            let mut out = vec![0u8; i420_len(out_w, out_h)];
            let converted = crop_scale_rgb32_to_i420(
                &mapped[offset..],
                stride,
                order,
                self.crop,
                out_w,
                out_h,
                &mut out,
            );
            match converted.and_then(|()| I420Frame::new(out_w, out_h, stamp, out)) {
                Ok(frame) => slot.send(frame),
                Err(_) => {
                    slot.rejected
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
            }
        }
    }
}

/// The producer's capture time in microseconds, from the header meta.
///
/// # Safety
/// `buffer` points to a live `spa_buffer`.
unsafe fn header_pts_us(buffer: *mut spa::sys::spa_buffer) -> Option<u64> {
    // SAFETY: the metas array has `n_metas` entries while the buffer lives.
    unsafe {
        for i in 0..(*buffer).n_metas as usize {
            let meta = &*(*buffer).metas.add(i);
            if meta.type_ == SPA_META_Header
                && !meta.data.is_null()
                && meta.size as usize >= std::mem::size_of::<spa::sys::spa_meta_header>()
            {
                let header = &*(meta.data as *const spa::sys::spa_meta_header);
                return u64::try_from(header.pts)
                    .ok()
                    .filter(|&p| p > 0)
                    .map(|p| p / 1000);
            }
        }
    }
    None
}

fn on_state_changed(
    _stream: &Stream,
    state: &mut Rc<RefCell<State>>,
    _old: StreamState,
    new: StreamState,
) {
    let Ok(mut state) = state.try_borrow_mut() else {
        return;
    };
    match new {
        StreamState::Error(message) => state.end(Some(message)),
        StreamState::Unconnected => state.end(None),
        _ => {}
    }
}

fn on_param_changed(
    _stream: &Stream,
    state: &mut Rc<RefCell<State>>,
    id: u32,
    param: Option<&Pod>,
) {
    let Some(param) = param else { return };
    if id != ParamType::Format.as_raw() {
        return;
    }
    let Ok((media_type, media_subtype)) = spa::param::format_utils::parse_format(param) else {
        return;
    };
    if media_type != MediaType::Video || media_subtype != MediaSubtype::Raw {
        return;
    }
    let mut info = VideoInfoRaw::new();
    if info.parse(param).is_err() {
        return;
    }
    if let Ok(mut state) = state.try_borrow_mut() {
        state.on_format(info);
    }
}

fn on_process(stream: &Stream, state: &mut Rc<RefCell<State>>) {
    // SAFETY: buffers come from this stream and each one dequeued is queued
    // back exactly once.
    unsafe {
        // Keep only the newest buffer: older ones are stale for live video.
        let mut newest = std::ptr::null_mut();
        loop {
            let next = stream.dequeue_raw_buffer();
            if next.is_null() {
                break;
            }
            if !newest.is_null() {
                stream.queue_raw_buffer(newest);
            }
            newest = next;
        }
        if newest.is_null() {
            return;
        }
        if let Ok(mut state) = state.try_borrow_mut() {
            state.on_buffer(newest);
        }
        stream.queue_raw_buffer(newest);
    }
}

fn serialize(object: spa::pod::Object) -> Result<Vec<u8>, VideoError> {
    PodSerializer::serialize(Cursor::new(Vec::new()), &Value::Object(object))
        .map(|(cursor, _)| cursor.into_inner())
        .map_err(|e| VideoError::Source(format!("PipeWire stream parameters: {e:?}")))
}

/// The formats and sizes the stream accepts.
fn enum_formats(fps: u32) -> Result<Vec<u8>, VideoError> {
    serialize(spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
        ),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            spa::utils::Rectangle {
                width: 1280,
                height: 720,
            },
            spa::utils::Rectangle {
                width: 1,
                height: 1,
            },
            spa::utils::Rectangle {
                width: 16384,
                height: 16384,
            }
        ),
        spa::pod::property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            spa::utils::Fraction { num: fps, denom: 1 },
            spa::utils::Fraction { num: 0, denom: 1 },
            spa::utils::Fraction {
                num: 1000,
                denom: 1
            }
        ),
    ))
}

/// Asks the producer for the header meta, which carries the capture time.
fn header_meta() -> Result<Vec<u8>, VideoError> {
    serialize(spa::pod::object!(
        SpaTypes::ObjectParamMeta,
        ParamType::Meta,
        Property::new(
            SPA_PARAM_META_type,
            Value::Id(spa::utils::Id(SPA_META_Header))
        ),
        Property::new(
            SPA_PARAM_META_size,
            Value::Int(std::mem::size_of::<spa::sys::spa_meta_header>() as i32)
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spa_video_format_values_match_the_portable_table() {
        // `portal::pixel_order` keys on these numbers.
        assert_eq!(VideoFormat::RGBx.as_raw(), 7);
        assert_eq!(VideoFormat::BGRx.as_raw(), 8);
        assert_eq!(VideoFormat::RGBA.as_raw(), 11);
        assert_eq!(VideoFormat::BGRA.as_raw(), 12);
    }

    #[test]
    fn the_stream_parameters_serialize() {
        let formats = enum_formats(30).unwrap();
        assert!(Pod::from_bytes(&formats).is_some());
        let meta = header_meta().unwrap();
        assert!(Pod::from_bytes(&meta).is_some());
    }
}

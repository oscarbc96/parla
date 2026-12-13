//! The PipeWire side of a camera: listing the camera nodes, reading the
//! formats one offers, and one thread with one main loop per open camera.
//!
//! The thread connects to the camera remote (the portal's fd, or the default
//! socket), finds the node, picks a raw format with
//! [`pick_candidate`], connects an input stream to it with that format fixed,
//! and converts each frame to I420 into the shared frame slot. It replies to
//! the opener when the first format arrives (the size is known then). Nothing
//! polls or sleeps: the loop wakes on PipeWire events, the core's `sync`
//! round trips and the control channel.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};

use pipewire as pw;
use pw::context::ContextRc;
use pw::core::CoreRc;
use pw::main_loop::{MainLoopRc, MainLoopWeak};
use pw::node::Node;
use pw::properties::{PropertiesBox, properties};
use pw::registry::{GlobalObject, RegistryRc};
use pw::spa;
use pw::spa::param::ParamType;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::Pod;
use pw::spa::sys::SPA_META_Header;
use pw::spa::utils::{Direction, SpaTypes};
use pw::stream::{Stream, StreamFlags, StreamRc, StreamState};
use pw::types::ObjectType;

use super::super::camera_format::{
    CameraCandidate, CameraPixels, CameraPlanes, DataChunk, camera_pixels, camera_planes,
    chosen_fps, first_of_each_camera, pick_candidate,
};
use super::super::convert::{Range, even_size, i420_copy, i420_len, nv12_to_i420, yuy2_to_i420};
use super::super::portal::Stamper;
use super::super::slot::{FramePacer, FrameSlot};
use super::super::{CameraDevice, CameraRequest, CaptureEvent, CaptureEvents, OpenCancel};
use super::camera_portal::Remote;
use super::formats::parse_enum_format;
use super::pwutil::{
    CHUNK_CORRUPTED, CORE_ID, EPIPE, header_pts_us, meta_param, serialize, with_newest_buffer,
};
use crate::video::{I420Frame, VideoError};

/// What the owner of the camera can ask of its thread.
pub enum Control {
    /// Start delivering frames.
    Activate,
    /// End the capture.
    Stop,
}

/// A started camera.
pub struct Opened {
    pub slot: Arc<FrameSlot>,
    pub control: pw::channel::Sender<Control>,
    pub size: (u32, u32),
    pub fps: u32,
}

/// What the opener waits for.
struct Ready {
    slot: Arc<FrameSlot>,
    size: (u32, u32),
    fps: u32,
}

type Reply = SyncSender<Result<Ready, VideoError>>;

fn source<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> VideoError {
    move |e| VideoError::Source(format!("{what}: {e}"))
}

/// A camera node of the registry: its stable name, its label and the global
/// it binds from.
struct Found {
    name: String,
    description: String,
    global: GlobalObject<PropertiesBox>,
    /// `object.path` and `device.id`, to tell one camera listed twice.
    path: Option<String>,
    device: Option<String>,
}

/// An output port of the registry and the node it belongs to.
struct PortFound {
    node: u32,
    global: GlobalObject<PropertiesBox>,
}

/// What the registry lists.
struct Scan {
    registry: RegistryRc,
    nodes: Vec<Found>,
    ports: Vec<PortFound>,
}

/// Connects to the remote. The context lives as long as the core.
fn connect(mainloop: &MainLoopRc, remote: Remote) -> Result<CoreRc, VideoError> {
    let context = ContextRc::new(mainloop, None).map_err(source("PipeWire context"))?;
    match remote {
        Remote::Portal(fd) => context.connect_fd_rc(fd, None),
        Remote::Default => context.connect_rc(None),
    }
    .map_err(source("PipeWire connection"))
}

/// Waits for the server to answer everything asked so far (a `sync` and its
/// `done`), running the loop meanwhile. `stopped` is set by whoever quits the
/// loop for another reason; a lost connection is an error.
fn roundtrip(mainloop: &MainLoopRc, core: &CoreRc, stopped: &Cell<bool>) -> Result<(), VideoError> {
    let pending = core.sync(0).map_err(source("PipeWire sync"))?;
    let failure = Rc::new(RefCell::new(None::<String>));
    let (done_loop, error_loop) = (mainloop.clone(), mainloop.clone());
    let failed = failure.clone();
    let _listener = core
        .add_listener_local()
        .done(move |id, seq| {
            if id == CORE_ID && seq == pending {
                done_loop.quit();
            }
        })
        .error(move |id, _seq, res, message| {
            if id == CORE_ID && res == -EPIPE {
                *failed.borrow_mut() = Some(message.to_string());
                error_loop.quit();
            }
        })
        .register();
    mainloop.run();
    if stopped.get() {
        return Err(VideoError::Cancelled);
    }
    match failure.take() {
        Some(message) => Err(VideoError::Source(format!(
            "the connection to PipeWire closed: {message}"
        ))),
        None => Ok(()),
    }
}

/// The camera nodes of the registry, by global id, and the output ports of
/// all nodes (a camera that does not list its formats on the node lists them
/// on its port).
fn scan(mainloop: &MainLoopRc, core: &CoreRc, stopped: &Cell<bool>) -> Result<Scan, VideoError> {
    let registry = core
        .get_registry_rc()
        .map_err(source("PipeWire registry"))?;
    let found = Rc::new(RefCell::new(Vec::<Found>::new()));
    let ports = Rc::new(RefCell::new(Vec::<PortFound>::new()));
    let (sink, port_sink) = (found.clone(), ports.clone());
    let _listener = registry
        .add_listener_local()
        .global(move |global| {
            let Some(props) = global.props else { return };
            if global.type_ == ObjectType::Port {
                let node = props.get("node.id").and_then(|id| id.parse::<u32>().ok());
                if let Some(node) = node
                    && props.get("port.direction") == Some("out")
                {
                    port_sink.borrow_mut().push(PortFound {
                        node,
                        global: global.to_owned(),
                    });
                }
                return;
            }
            if global.type_ != ObjectType::Node {
                return;
            }
            if props.get("media.role") != Some("Camera") {
                return;
            }
            let Some(name) = props.get("node.name") else {
                return;
            };
            let description = props
                .get("node.description")
                .or_else(|| props.get("node.nick"))
                .unwrap_or(name);
            sink.borrow_mut().push(Found {
                name: name.to_string(),
                description: description.to_string(),
                path: props.get("object.path").map(str::to_string),
                device: props.get("device.id").map(str::to_string),
                global: global.to_owned(),
            });
        })
        .register();
    roundtrip(mainloop, core, stopped)?;
    let mut nodes = found.take();
    nodes.sort_by_key(|n| n.global.id);
    let keep = {
        let keys: Vec<_> = nodes
            .iter()
            .map(|n| (n.path.as_deref(), n.device.as_deref()))
            .collect();
        first_of_each_camera(&keys)
    };
    let mut keep = keep.into_iter();
    nodes.retain(|_| keep.next().unwrap_or(true));
    Ok(Scan {
        registry,
        nodes,
        ports: ports.take(),
    })
}

/// The raw formats a camera node offers: its own, or else those of its
/// output ports.
fn read_formats(
    mainloop: &MainLoopRc,
    core: &CoreRc,
    scan: &Scan,
    found: &Found,
    stopped: &Cell<bool>,
) -> Result<Vec<CameraCandidate>, VideoError> {
    let node: Node = scan
        .registry
        .bind(&found.global)
        .map_err(source("binding the camera node"))?;
    let candidates = Rc::new(RefCell::new(Vec::new()));
    let sink = candidates.clone();
    let _listener = node
        .add_listener_local()
        .param(move |_seq, id, _index, _next, param| {
            if id.as_raw() == ParamType::EnumFormat.as_raw()
                && let Some(param) = param
            {
                sink.borrow_mut()
                    .extend(parse_enum_format(param.as_bytes()));
            }
        })
        .register();
    node.enum_params(0, Some(ParamType::EnumFormat), 0, u32::MAX);
    roundtrip(mainloop, core, stopped)?;
    if !candidates.borrow().is_empty() {
        return Ok(candidates.take());
    }
    // Some drivers list the formats on the port only.
    let mut bound = Vec::new();
    for port in scan.ports.iter().filter(|p| p.node == found.global.id) {
        let Ok(proxy) = scan.registry.bind::<pw::port::Port, _>(&port.global) else {
            continue;
        };
        let sink = candidates.clone();
        let listener = proxy
            .add_listener_local()
            .param(move |_seq, id, _index, _next, param| {
                if id.as_raw() == ParamType::EnumFormat.as_raw()
                    && let Some(param) = param
                {
                    sink.borrow_mut()
                        .extend(parse_enum_format(param.as_bytes()));
                }
            })
            .register();
        proxy.enum_params(0, Some(ParamType::EnumFormat), 0, u32::MAX);
        bound.push((proxy, listener));
    }
    if !bound.is_empty() {
        roundtrip(mainloop, core, stopped)?;
    }
    Ok(candidates.take())
}

/// The attached cameras, the lowest node id first. Opens its own short
/// connection and loop on the calling thread.
pub fn list(remote: Remote) -> Result<Vec<CameraDevice>, VideoError> {
    pw::init();
    let mainloop = MainLoopRc::new(None).map_err(source("PipeWire loop"))?;
    let core = connect(&mainloop, remote)?;
    let scan = scan(&mainloop, &core, &Cell::new(false))?;
    Ok(scan
        .nodes
        .into_iter()
        .map(|n| CameraDevice {
            id: n.name,
            name: n.description,
        })
        .collect())
}

/// Starts the camera thread and waits until the first format has arrived (or
/// it failed). No timer. A camera that never negotiates keeps the open
/// thread waiting, but dropping the pending handle runs `cancel`'s hook,
/// which tells the camera thread to stop.
pub fn spawn(
    remote: Remote,
    request: CameraRequest,
    events: CaptureEvents,
    cancel: &OpenCancel,
) -> Result<Opened, VideoError> {
    let (reply_tx, reply_rx) = sync_channel(1);
    let (control_tx, control_rx) = pw::channel::channel::<Control>();
    let stop = control_tx.clone();
    cancel.on_cancel(move || {
        let _ = stop.send(Control::Stop);
    });
    // The remote is moved into the thread through a cell, so a thread that
    // never starts still drops it here.
    let cell = Arc::new(Mutex::new(Some(remote)));
    let for_thread = cell.clone();
    std::thread::Builder::new()
        .name("parla-camera-pw".into())
        .spawn(move || {
            let remote = for_thread.lock().ok().and_then(|mut cell| cell.take());
            if let Some(remote) = remote {
                run(remote, request, events, control_rx, reply_tx);
            }
        })
        .map_err(|e| VideoError::Thread(e.to_string()))?;
    match reply_rx.recv() {
        Ok(Ok(ready)) => Ok(Opened {
            slot: ready.slot,
            control: control_tx,
            size: ready.size,
            fps: ready.fps,
        }),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(VideoError::Source(
            "the camera closed before it started".into(),
        )),
    }
}

fn run(
    remote: Remote,
    request: CameraRequest,
    events: CaptureEvents,
    control: pw::channel::Receiver<Control>,
    reply: Reply,
) {
    if let Err(e) = pipewire_main(remote, request, events, control, &reply) {
        // Before the first format: the opener learns why. After it the
        // buffered reply was already taken and this send is a no-op.
        let _ = reply.try_send(Err(e));
    }
}

struct State {
    events: CaptureEvents,
    reply: Option<Reply>,
    mainloop: MainLoopWeak,
    fps: u32,
    slot: Option<Arc<FrameSlot>>,
    pixels: Option<CameraPixels>,
    /// The negotiated frame size.
    size: (u32, u32),
    /// The delivered (even) size, fixed from the first format on.
    output: (u32, u32),
    pacer: FramePacer,
    stamper: Stamper,
    /// A failure was already reported; the stream is over.
    ended: bool,
}

fn pipewire_main(
    remote: Remote,
    request: CameraRequest,
    events: CaptureEvents,
    control: pw::channel::Receiver<Control>,
    reply: &Reply,
) -> Result<(), VideoError> {
    pw::init();
    let mainloop = MainLoopRc::new(None).map_err(source("PipeWire loop"))?;
    let core = connect(&mainloop, remote)?;

    // The control channel works from the start, so a cancelled open stops
    // even while the camera is still being looked up.
    let stopped = Rc::new(Cell::new(false));
    let stream_cell: Rc<RefCell<Option<StreamRc>>> = Rc::new(RefCell::new(None));
    let state_cell: Rc<RefCell<Option<Rc<RefCell<State>>>>> = Rc::new(RefCell::new(None));
    let (loop_weak, stopped_flag) = (mainloop.downgrade(), stopped.clone());
    let (control_stream, control_state) = (stream_cell.clone(), state_cell.clone());
    let attached = control.attach(mainloop.loop_(), move |message| match message {
        Control::Activate => {
            let activated = control_stream
                .borrow()
                .as_ref()
                .map(|stream| stream.set_active(true));
            if let Some(Err(e)) = activated
                && let Some(state) = control_state.borrow().as_ref()
                && let Ok(mut state) = state.try_borrow_mut()
            {
                state.fail(format!("starting the camera stream: {e}"));
            }
        }
        Control::Stop => {
            stopped_flag.set(true);
            if let Some(main) = loop_weak.upgrade() {
                main.quit();
            }
        }
    });

    let scan = scan(&mainloop, &core, &stopped)?;
    let found = match &request.device_id {
        Some(id) => scan.nodes.iter().find(|n| &n.name == id),
        None => scan.nodes.first(),
    }
    .ok_or_else(|| VideoError::Source("camera not found".into()))?;
    let candidates = read_formats(&mainloop, &core, &scan, found, &stopped)?;
    let index = pick_candidate(&candidates, request.width, request.height, request.fps).ok_or(
        VideoError::Unsupported("this camera offers no format Parla can read".into()),
    )?;
    let chosen = candidates[index];
    let fps = chosen_fps(request.fps, chosen.max_fps);

    let stream = StreamRc::new(
        core.clone(),
        "parla-camera",
        properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Camera",
        },
    )
    .map_err(source("PipeWire stream"))?;
    let state = Rc::new(RefCell::new(State {
        events,
        reply: Some(reply.clone()),
        mainloop: mainloop.downgrade(),
        fps,
        slot: None,
        pixels: None,
        size: (0, 0),
        output: (0, 0),
        pacer: FramePacer::new(fps),
        stamper: Stamper::default(),
        ended: false,
    }));
    *state_cell.borrow_mut() = Some(state.clone());

    // A vanished remote breaks the pipe.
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

    let format = fixed_format(chosen, fps)?;
    let header = meta_param(
        SPA_META_Header,
        std::mem::size_of::<spa::sys::spa_meta_header>(),
    )?;
    let buffers = buffers_param()?;
    let mut params: Vec<&Pod> = Vec::new();
    for bytes in [&format, &buffers, &header] {
        params.push(Pod::from_bytes(bytes).ok_or_else(|| {
            VideoError::Source("PipeWire stream parameters did not serialize".into())
        })?);
    }
    stream
        .connect(
            Direction::Input,
            Some(found.global.id),
            StreamFlags::AUTOCONNECT
                | StreamFlags::MAP_BUFFERS
                | StreamFlags::INACTIVE
                | StreamFlags::DONT_RECONNECT,
            &mut params,
        )
        .map_err(source("connecting the PipeWire stream"))?;
    *stream_cell.borrow_mut() = Some(stream.clone());

    // A stop that arrived while the camera was looked up ends here.
    if !stopped.get() {
        mainloop.run();
    }

    // Stop listening first so tearing the stream down raises no event.
    drop(attached);
    drop(listener);
    let _ = stream.disconnect();
    stream_cell.borrow_mut().take();
    state_cell.borrow_mut().take();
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
                why.unwrap_or_else(|| "the camera stream closed".into()),
            ))),
        }
        if let Some(main) = self.mainloop.upgrade() {
            main.quit();
        }
    }

    /// A problem that stops the camera but is not a disconnect.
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

    /// A format was negotiated.
    fn on_format(&mut self, info: VideoInfoRaw) {
        let size = info.size();
        let (width, height) = (size.width, size.height);
        if width == 0 || height == 0 {
            return;
        }
        let Some(pixels) = camera_pixels(info.format().as_raw()) else {
            self.fail("the camera uses a pixel format Parla cannot read".into());
            return;
        };
        let output = even_size(width, height);
        if output.0 < 2 || output.1 < 2 {
            self.fail("the camera picture is too small".into());
            return;
        }
        if self.slot.is_some() {
            if output != self.output {
                self.fail("the camera changed its picture size".into());
            } else {
                self.pixels = Some(pixels);
                self.size = (width, height);
            }
            return;
        }
        self.pixels = Some(pixels);
        self.size = (width, height);
        self.output = output;
        let slot = Arc::new(FrameSlot::new(output.0, output.1, self.events.clone()));
        self.slot = Some(slot.clone());
        self.answer(Ok(Ready {
            slot,
            size: output,
            fps: self.fps,
        }));
    }

    /// Converts the newest buffer into the slot.
    ///
    /// # Safety
    /// `buffer` is a buffer just dequeued from the stream and not yet queued
    /// back, so its memory is mapped and unchanged for this call.
    unsafe fn on_buffer(&mut self, buffer: *mut pw::sys::pw_buffer) {
        let (Some(slot), Some(pixels)) = (self.slot.clone(), self.pixels) else {
            return;
        };
        if self.ended || !slot.is_active() {
            return;
        }
        let reject = || {
            slot.rejected
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        };
        // SAFETY: see the function's contract; every pointer is checked.
        unsafe {
            let spa_buffer = (*buffer).buffer;
            if spa_buffer.is_null() || (*spa_buffer).n_datas < 1 || (*spa_buffer).datas.is_null() {
                reject();
                return;
            }
            let datas =
                std::slice::from_raw_parts((*spa_buffer).datas, (*spa_buffer).n_datas as usize);
            // No mapped memory (DMA-BUF) or no chunk: nothing to read.
            if datas.iter().any(|d| d.data.is_null() || d.chunk.is_null()) {
                reject();
                return;
            }
            if datas
                .iter()
                .any(|d| (*d.chunk).flags & CHUNK_CORRUPTED != 0)
            {
                return;
            }
            let arrival = slot.epoch.elapsed().as_micros() as u64;
            let Some(stamp) = self.stamper.stamp(header_pts_us(spa_buffer), arrival) else {
                reject();
                return;
            };
            if !self.pacer.admit(stamp) {
                return;
            }
            // Four blocks are more than any layout here uses.
            let mut chunks = [DataChunk {
                offset: 0,
                size: 0,
                stride: 0,
                maxsize: 0,
            }; 4];
            let used = datas.len().min(chunks.len());
            for (chunk, data) in chunks.iter_mut().zip(datas) {
                let c = &*data.chunk;
                *chunk = DataChunk {
                    offset: c.offset,
                    size: c.size,
                    stride: c.stride,
                    maxsize: data.maxsize as usize,
                };
            }
            let (width, height) = self.size;
            let Some(planes) = camera_planes(pixels, width, height, &chunks[..used]) else {
                reject();
                return;
            };
            let (out_w, out_h) = self.output;
            let mut out = vec![0u8; i420_len(out_w, out_h)];
            let plane = |i: usize| {
                let span = planes.spans[i];
                let data = &datas[span.data];
                let mapped =
                    std::slice::from_raw_parts(data.data as *const u8, data.maxsize as usize);
                &mapped[span.offset..]
            };
            let converted = convert(pixels, &planes, plane, out_w, out_h, &mut out);
            match converted.and_then(|()| I420Frame::new(out_w, out_h, stamp, out)) {
                Ok(frame) => slot.send(frame),
                Err(_) => reject(),
            }
        }
    }
}

/// Converts the planes of one frame into packed I420.
fn convert<'a>(
    pixels: CameraPixels,
    planes: &CameraPlanes,
    plane: impl Fn(usize) -> &'a [u8],
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<(), VideoError> {
    let stride = |i: usize| planes.spans[i].stride;
    match pixels {
        CameraPixels::I420 => i420_copy(
            plane(0),
            stride(0),
            plane(1),
            stride(1),
            plane(2),
            stride(2),
            width,
            height,
            out,
        ),
        CameraPixels::Nv12 => nv12_to_i420(
            plane(0),
            stride(0),
            plane(1),
            stride(1),
            width,
            height,
            Range::Video,
            out,
        ),
        CameraPixels::Yuy2 => yuy2_to_i420(plane(0), stride(0), width, height, out),
    }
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
    with_newest_buffer(stream, |newest| {
        if let Ok(mut state) = state.try_borrow_mut() {
            // SAFETY: `newest` was just dequeued and is queued back after.
            unsafe { state.on_buffer(newest) };
        }
    });
}

/// The one format the stream asks for: the chosen layout and size, the
/// frame rate as a range with `fps` as its default (a camera that runs 29.97
/// still matches).
/// Buffers the camera thread can map: plain memory or a memfd, never a
/// DMA-BUF (there is nothing to read from one here).
fn buffers_param() -> Result<Vec<u8>, VideoError> {
    use spa::pod::{Property, Value};
    let mask = (1i32 << spa::sys::SPA_DATA_MemPtr) | (1i32 << spa::sys::SPA_DATA_MemFd);
    serialize(spa::pod::object!(
        SpaTypes::ObjectParamBuffers,
        ParamType::Buffers,
        Property::new(spa::sys::SPA_PARAM_BUFFERS_dataType, Value::Int(mask)),
    ))
}

fn fixed_format(chosen: CameraCandidate, fps: u32) -> Result<Vec<u8>, VideoError> {
    let spa_format = match chosen.pixels {
        CameraPixels::I420 => VideoFormat::I420,
        CameraPixels::Nv12 => VideoFormat::NV12,
        CameraPixels::Yuy2 => VideoFormat::YUY2,
    };
    serialize(spa::pod::object!(
        SpaTypes::ObjectParamFormat,
        ParamType::EnumFormat,
        spa::pod::property!(FormatProperties::MediaType, Id, MediaType::Video),
        spa::pod::property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        spa::pod::property!(FormatProperties::VideoFormat, Id, spa_format),
        spa::pod::property!(
            FormatProperties::VideoSize,
            Rectangle,
            spa::utils::Rectangle {
                width: chosen.width,
                height: chosen.height,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buffers_param_serializes_and_excludes_dma_buf() {
        let bytes = buffers_param().unwrap();
        assert!(Pod::from_bytes(&bytes).is_some());
        let mask = (1i32 << spa::sys::SPA_DATA_MemPtr) | (1i32 << spa::sys::SPA_DATA_MemFd);
        assert_eq!(mask & (1 << spa::sys::SPA_DATA_DmaBuf), 0);
    }

    #[test]
    fn the_fixed_format_serializes_for_every_layout() {
        for pixels in [CameraPixels::I420, CameraPixels::Nv12, CameraPixels::Yuy2] {
            let bytes = fixed_format(
                CameraCandidate {
                    pixels,
                    width: 1280,
                    height: 720,
                    max_fps: 30.0,
                },
                30,
            )
            .unwrap();
            assert!(Pod::from_bytes(&bytes).is_some());
            // It names exactly the one layout and size.
            let parsed = parse_enum_format(&bytes);
            assert_eq!(parsed.len(), 1, "{parsed:?}");
            assert_eq!(parsed[0].pixels, pixels);
            assert_eq!((parsed[0].width, parsed[0].height), (1280, 720));
        }
    }
}

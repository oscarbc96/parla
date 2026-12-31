//! `CallManager`: the one place that joins a live_call. It builds the fallback
//! ladder (`calls.join_with`, the platform, the provider's capabilities and
//! URLs), starts native audio, opens the call window through the
//! `CallController` or hands the URL to the OS, and takes the next rung once
//! when native audio (before media is up) or the window cannot join.
//!
//! Native audio runs in this process (`calls::native::NativeCall`) behind the
//! [`NativeEngine`] seam, so tests need no devices or network. Its events map
//! onto the call bar (connecting, live, muted, who is in it and speaking, a
//! screen share Parla cannot show); a failure after media came up is an
//! error, never a fallback.
//!
//! Devices: a native call opens `calls.input_device` and `calls.output_device`
//! (the system default when unset) and reopens a side when its stream fails,
//! when the default it follows changes (a CoreAudio listener, only while a
//! call runs), when a device is plugged in or out while a named one is
//! chosen, and when the setting changes (the call bar's picker or the file).
//!
//! One call at a time across workspaces. Event driven: it owns no timer (the
//! controller's 30 s load timer and 2 s leave grace are the only ones, and
//! exist only around a call).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use calls::controller::{CallController, CallControllerEvent, HelperSpawner};
use calls::frames::{LocalVideoState, TileKey, VideoFrames, VideoKind};
use calls::native::{
    CallEvent, CallEvents, CpalSink, CpalSource, DeviceChange, DeviceWatcher, Devices, NativeCall,
    OnDeviceChange, Participant, RemoteVideo,
};
use calls::{CallKey, CallPhase, CaptureState, FailReason, JoinRoute, ladder};
use components::{
    CallBarModel, CallBarPhase, CallPerson, DeviceMenu, DevicePanel, MediaState,
    RegionOverlayEvent, ShareChoice, ShareDisplay, ShareList, SharePickerEvent, SharePickerModel,
    ShareRect, ShareSource, ShareThumbnail, ShareWindow, VideoControl, VideoControls, VideoSide,
    VideoStageModel, VideoTileModel,
};
use domain::{
    ChatProvider, Connection, ConversationId, ConversationKind, MediaCapability, NativeCallJoin,
    UserId, WorkspaceState,
};
use futures::StreamExt as _;
use gpui::SharedString;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, Global, PromptLevel, RenderImage, Subscription,
    Task, WindowHandle, size,
};
use i18n::LocalizedText;
use settings::{CallSettings, SettingsStore, WorkspaceKey};

use crate::live_calls::LiveCallOpen;
use crate::notifications::Notifications;

/// Reopens of one device after stream errors, between device changes; a
/// device that keeps failing is then left closed and a notice shown.
pub const MAX_REOPENS: usize = 3;

/// Connections one call may lose: each of the first two gets one rejoin
/// attempt, the third ends the call.
pub const MAX_REJOINS: u8 = 2;

/// A drop is rejoined only while it is younger than this, by the wall clock,
/// counted from the last frame or media packet received. Checked at the
/// drop, when credentials would be fetched and when the join lands, so a
/// sleep in between counts.
pub const REJOIN_WINDOW: std::time::Duration = std::time::Duration::from_secs(30);

/// The wall clock the rejoin window is measured on (tests inject one).
pub type WallClock = Arc<dyn Fn() -> std::time::SystemTime + Send + Sync>;

/// How far a rejoin has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RejoinStage {
    /// The old engine is being stopped. Our own LEAVE (its farewell or the
    /// stop) may take our seat out of the roster now.
    Stopping,
    /// Credentials were asked for; no engine yet.
    Fetching,
    /// The new engine runs and is not live yet. A seat seen leaving now is
    /// not our own LEAVE's doing.
    Installed,
}

/// A credentials request that is cancelled when dropped: dropping the rejoin
/// aborts it, and a late answer is discarded (there is nothing to undo: the
/// provider has no leave for it).
enum Fetch {
    Runtime(tokio::task::JoinHandle<Result<NativeCallJoin, ()>>),
    Local(Task<Result<NativeCallJoin, ()>>),
}

impl Fetch {
    async fn wait(&mut self) -> Result<NativeCallJoin, ()> {
        match self {
            Fetch::Runtime(h) => h.await.unwrap_or(Err(())),
            Fetch::Local(t) => t.await,
        }
    }
}

impl Drop for Fetch {
    fn drop(&mut self) {
        if let Fetch::Runtime(h) = self {
            h.abort();
        }
    }
}

/// The devices a native call uses, by name; `None` is the system default
/// (`calls.input_device`, `calls.output_device`, `calls.camera`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallDevices {
    pub input: Option<String>,
    pub output: Option<String>,
    /// Opened when the camera starts; a change restarts a running camera.
    pub camera: Option<String>,
    /// Linux video through Cisco's OpenH264 (`calls.openh264`); read at join.
    pub openh264: bool,
}

impl CallDevices {
    pub fn from_settings(c: &CallSettings) -> Self {
        Self {
            input: c.input_device.clone(),
            output: c.output_device.clone(),
            camera: c.camera.clone(),
            openh264: c.openh264,
        }
    }
}

fn bar_phase(p: CallPhase) -> CallBarPhase {
    match p {
        CallPhase::Live => CallBarPhase::Live,
        CallPhase::Leaving => CallBarPhase::Leaving,
        CallPhase::Idle | CallPhase::Fetching | CallPhase::Starting | CallPhase::Loading => {
            CallBarPhase::Loading
        }
    }
}

fn media(s: CaptureState) -> MediaState {
    match s {
        CaptureState::Unsupported => MediaState::Unsupported,
        CaptureState::Inactive => MediaState::Inactive,
        CaptureState::Active => MediaState::Active,
        CaptureState::Muted => MediaState::Muted,
    }
}

/// Lists the connected microphones and speakers, by name, for the Settings
/// page's selects. The app uses cpal; tests install a fake as a global.
pub struct DeviceLister(pub Arc<dyn Fn() -> (Vec<String>, Vec<String>) + Send + Sync>);

impl Global for DeviceLister {}

/// The device lister: the installed one, else the system's (cpal).
pub fn device_lister(cx: &App) -> Arc<dyn Fn() -> (Vec<String>, Vec<String>) + Send + Sync> {
    match cx.try_global::<DeviceLister>() {
        Some(l) => l.0.clone(),
        None => Arc::new(|| {
            (
                calls::native::input_device_names(),
                calls::native::output_device_names(),
            )
        }),
    }
}

/// A running native call as the manager drives it (mute, devices, leave).
pub trait NativeHandle: Send {
    fn mute(&self, muted: bool);
    /// Reopens the microphone (`input`), the speaker (`output`) or both on
    /// `devices`. Returns at once.
    fn reopen(&self, devices: &CallDevices, input: bool, output: bool);
    /// Leaves and stops the media thread; may block for about two seconds,
    /// so the manager calls it off the main thread.
    fn leave(self: Box<Self>);
    /// The call can send and receive video: the bar offers the camera and
    /// screen buttons.
    fn video(&self) -> bool {
        false
    }
    /// The camera can be sent (a call with `video()` that has no camera, as
    /// on Linux, still offers the screen). Follows `video()` by default.
    fn camera(&self) -> bool {
        self.video()
    }
    /// The system shows its own share dialog (display or window), so Share
    /// screen starts the share at once instead of opening the in-app picker.
    fn system_share_dialog(&self) -> bool {
        false
    }
    /// The call's frame slots, for the video stage.
    fn frames(&self) -> Option<Arc<VideoFrames>> {
        None
    }
    /// Starts or stops sending the camera (`devices.camera`) or the screen;
    /// returns at once and the engine reports `LocalVideo`.
    fn set_video(&self, _kind: VideoKind, _on: bool, _devices: &CallDevices) {}
    /// Starts sharing the display or window the person chose in the share
    /// picker; the engine reports `LocalVideo` for the screen.
    fn share_screen(&self, _choice: ShareChoice) {
        self.set_video(VideoKind::Screen, true, &CallDevices::default());
    }
    /// Raises (`true`) or lowers this person's hand; only called when the
    /// join had gestures.
    fn set_hand(&self, _up: bool) {}
    /// Sends an emoji reaction (a shortcode of [`domain::CALL_REACTIONS`]);
    /// only called when the join had gestures.
    fn send_reaction(&self, _shortcode: &str) {}
}

/// The box a share picker still is scaled into, in pixels.
const THUMBNAIL_MAX_WIDTH: u32 = 320;
const THUMBNAIL_MAX_HEIGHT: u32 = 180;
/// How often the open share picker takes new stills.
const THUMBNAIL_REFRESH: std::time::Duration = std::time::Duration::from_secs(2);
/// Sources a tab takes stills of; the rest keep their icon.
const MAX_THUMBNAILS: usize = 24;

/// One round of picker stills, being taken.
pub type ThumbnailRound = futures::future::BoxFuture<'static, Vec<(ShareSource, ShareThumbnail)>>;

/// Starts native calls. The app uses [`CpalEngine`]; tests use a fake.
pub trait NativeEngine: Send + Sync {
    /// Starts joining on `devices` and returns at once; progress arrives as
    /// events.
    fn join(
        &self,
        join: NativeCallJoin,
        devices: &CallDevices,
    ) -> (Box<dyn NativeHandle>, CallEvents);
    /// Watches the system's audio devices while a call runs; dropping the
    /// result stops it. `None` where nothing can be watched (tests).
    fn watch_devices(&self, _on_change: OnDeviceChange) -> Option<Box<dyn Send>> {
        None
    }
    /// The connected microphones and speakers, by name, for the picker. May
    /// take a moment: the manager calls it off the main thread.
    fn device_names(&self) -> (Vec<String>, Vec<String>) {
        (Vec::new(), Vec::new())
    }
    /// The connected cameras, by name, for the picker (as `device_names`).
    fn camera_names(&self) -> Vec<String> {
        Vec::new()
    }
    /// The displays and windows a screen share can show, for the share
    /// picker; `None` when the system will not list them. May block (the
    /// system asks the window server): the manager calls it off the main
    /// thread.
    fn share_sources(&self) -> Option<(Vec<ShareDisplay>, Vec<ShareWindow>)> {
        None
    }
    /// A still of each of `sources` for the share picker; a source that
    /// cannot be captured is left out. May block: the manager calls it off
    /// the main thread, only while the picker is open.
    fn share_thumbnails(
        &self,
        _sources: &[ShareSource],
        _cancel: &Arc<AtomicBool>,
    ) -> ThumbnailRound {
        Box::pin(std::future::ready(Vec::new()))
    }
    /// Whether this system can take stills at all; where it cannot, the
    /// picker does not ask again.
    fn has_share_thumbnails(&self) -> bool {
        true
    }
    /// Whether a shared display or region has to be treated as showing Parla's
    /// own windows even with **Hide Parla windows from the share** on: its
    /// own preview is then paused.
    fn display_share_shows_parla(&self) -> bool {
        false
    }
}

/// The real engine: `NativeCall` over cpal devices. `codec_dir` is where
/// downloaded codecs (Cisco's OpenH264 on Linux) live.
pub struct CpalEngine {
    pub codec_dir: std::path::PathBuf,
}

impl NativeHandle for NativeCall {
    fn mute(&self, muted: bool) {
        NativeCall::mute(self, muted);
    }
    fn reopen(&self, devices: &CallDevices, input: bool, output: bool) {
        self.replace_devices(
            input.then(|| CpalSource::factory_for(devices.input.clone())),
            output.then(|| CpalSink::factory_for(devices.output.clone())),
        );
    }
    fn leave(self: Box<Self>) {
        NativeCall::leave(*self);
    }
    fn video(&self) -> bool {
        // The capture backends exist on macOS, Windows and Linux.
        cfg!(any(
            target_os = "macos",
            target_os = "windows",
            target_os = "linux"
        )) && NativeCall::video(self)
    }
    fn camera(&self) -> bool {
        // Linux has no camera capture yet; add the platform here when its
        // camera source lands.
        cfg!(any(target_os = "macos", target_os = "windows")) && NativeCall::video(self)
    }
    fn system_share_dialog(&self) -> bool {
        calls::video::capture::system_picker()
    }
    fn frames(&self) -> Option<Arc<VideoFrames>> {
        Some(NativeCall::frames(self))
    }
    fn set_video(&self, kind: VideoKind, on: bool, devices: &CallDevices) {
        NativeCall::set_video(
            self,
            kind,
            on.then(|| video_input(kind, devices.camera.clone()))
                .flatten(),
        );
    }
    fn share_screen(&self, choice: ShareChoice) {
        NativeCall::set_video(self, VideoKind::Screen, screen_input(choice));
    }
    fn set_hand(&self, up: bool) {
        NativeCall::set_hand(self, up);
    }
    fn send_reaction(&self, shortcode: &str) {
        NativeCall::send_reaction(self, shortcode);
    }
}

/// The display, window or region chosen in the share picker (macOS and
/// Windows; Linux shares what its system dialog gives, so never gets here).
fn screen_input(choice: ShareChoice) -> Option<calls::video::VideoInput> {
    use calls::video::capture::ScreenTarget;
    if !cfg!(any(target_os = "macos", target_os = "windows")) {
        return None;
    }
    let target = match choice.source {
        components::ShareSource::Display(id) => ScreenTarget::Display(id),
        components::ShareSource::Window(id) => ScreenTarget::Window(id),
        components::ShareSource::Region { display, rect } => ScreenTarget::Region {
            display,
            rect: calls::video::capture::RegionRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            },
        },
    };
    Some(calls::video::VideoInput::screen(
        target,
        choice.show_cursor,
        !choice.hide_own,
        None,
        None,
    ))
}

/// What a camera or screen share sends: the chosen camera (the system
/// default for `None`, macOS and Windows), or the main display (Parla's own windows
/// left out) or what the system's share dialog gives.
fn video_input(kind: VideoKind, camera: Option<String>) -> Option<calls::video::VideoInput> {
    match kind {
        VideoKind::Camera if cfg!(any(target_os = "macos", target_os = "windows")) => {
            Some(calls::video::VideoInput::camera(camera))
        }
        VideoKind::Camera => None,
        VideoKind::Screen => Some(calls::video::VideoInput::main_display()),
    }
}

impl NativeEngine for CpalEngine {
    fn join(
        &self,
        join: NativeCallJoin,
        devices: &CallDevices,
    ) -> (Box<dyn NativeHandle>, CallEvents) {
        let (call, events) = NativeCall::join(
            join,
            Devices {
                source: CpalSource::factory_for(devices.input.clone()),
                sink: CpalSink::factory_for(devices.output.clone()),
                video: calls::video::system_codecs(&self.codec_dir, devices.openh264),
            },
        );
        (Box::new(call), events)
    }
    fn watch_devices(&self, on_change: OnDeviceChange) -> Option<Box<dyn Send>> {
        Some(Box::new(DeviceWatcher::start(on_change)))
    }
    fn device_names(&self) -> (Vec<String>, Vec<String>) {
        (
            calls::native::input_device_names(),
            calls::native::output_device_names(),
        )
    }
    fn camera_names(&self) -> Vec<String> {
        // Only where a call sends the camera.
        if !cfg!(any(target_os = "macos", target_os = "windows")) {
            return Vec::new();
        }
        calls::video::capture::list_cameras()
            .inspect_err(|e| crate::log::warn(&format!("cameras: {e}")))
            .map(|c| c.into_iter().map(|c| c.name).collect())
            .unwrap_or_default()
    }
    fn share_thumbnails(
        &self,
        sources: &[ShareSource],
        cancel: &Arc<AtomicBool>,
    ) -> ThumbnailRound {
        let sources = sources.to_vec();
        let cancel = cancel.clone();
        Box::pin(async move {
            use calls::video::capture::{self, ThumbTarget};
            let targets: Vec<ThumbTarget> = sources
                .iter()
                .filter_map(|s| match *s {
                    ShareSource::Display(id) => Some(ThumbTarget::Display(id)),
                    ShareSource::Window(id) => Some(ThumbTarget::Window(id)),
                    ShareSource::Region { .. } => None,
                })
                .collect();
            let (width, height) = (THUMBNAIL_MAX_WIDTH, THUMBNAIL_MAX_HEIGHT);
            capture::thumbnails(&targets, width, height, &cancel)
                .into_iter()
                .map(|(target, t)| {
                    let source = match target {
                        ThumbTarget::Display(id) => ShareSource::Display(id),
                        ThumbTarget::Window(id) => ShareSource::Window(id),
                    };
                    let still = ShareThumbnail {
                        width: t.width,
                        height: t.height,
                        bgra: t.bgra,
                    };
                    (source, still)
                })
                .collect()
        })
    }
    fn has_share_thumbnails(&self) -> bool {
        cfg!(target_os = "macos")
    }
    fn display_share_shows_parla(&self) -> bool {
        // Windows hides Parla's windows from the capture (PAR-349), but the
        // preview stays paused there until that is checked on real machines.
        cfg!(target_os = "windows")
    }
    fn share_sources(&self) -> Option<(Vec<ShareDisplay>, Vec<ShareWindow>)> {
        use calls::video::capture;
        let content = futures::executor::block_on(capture::shareable_content(false))
            .inspect_err(|e| crate::log::warn(&format!("share sources: {e}")))
            .ok()?;
        let main = capture::main_display_id();
        let displays = content
            .displays
            .iter()
            .map(|d| ShareDisplay {
                id: d.id,
                width: d.width,
                height: d.height,
                main: Some(d.id) == main,
            })
            .collect();
        let windows = content
            .windows
            .iter()
            .map(|w| ShareWindow {
                id: w.id,
                app: w.app_name.clone().into(),
                title: w.title.clone().into(),
            })
            .collect();
        Some((displays, windows))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativePhase {
    Connecting,
    Live,
}

/// Why a camera or screen did not come on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refusal {
    /// The source failed, or nothing can be captured.
    Unavailable,
    /// The system refused the camera or screen recording permission.
    Permission,
    /// The system would not leave Parla's windows out of the share.
    OwnWindows,
}

/// This person's camera or screen in a native call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Video {
    #[default]
    Off,
    /// Started; the engine has not reported the source up yet.
    Starting,
    On,
    Refused(Refusal),
}

/// The native call being set up or running.
struct Native {
    key: CallKey,
    provider: Arc<dyn ChatProvider>,
    calls: CallSettings,
    /// The routes left if native cannot join before media is up.
    rest: Vec<JoinRoute>,
    /// This call is a new one being started (it has no fallback rungs; a
    /// failure says it could not start).
    start: bool,
    /// This user showed up in the live_call's participants (so leaving it from
    /// another device ends the call, but a stale list before joining does not).
    seen_self: bool,
    /// The live_call was in the workspace's state at some point during this call
    /// (a live_call being started is not there yet, so absence alone is not an end).
    seen_live_call: bool,
    phase: NativePhase,
    muted: bool,
    /// Connections lost (and rejoins started) in this call.
    drops: u8,
    /// A rejoin is running (until the new engine is live): no fallback to
    /// another route.
    rejoin: Option<RejoinStage>,
    /// When the connection being rejoined last received anything (wall
    /// clock).
    rejoin_from: Option<std::time::SystemTime>,
    /// The meeting of the first join: a rejoin must land in the same one.
    meeting_id: Option<Arc<str>>,
    /// This join's own attendee id (a rejoin gets a new one); empty before
    /// the join answered. Its screen share is this id plus `#content`.
    own_attendee: String,
    /// Users already asked for in this call (bounded by the people count),
    /// so a roster change that names no one new asks for nothing.
    asked: std::collections::HashSet<UserId>,
    /// The attendees present (not dropped), as the call lists them.
    people: Vec<Participant>,
    /// Attendee ids speaking now.
    speaking: Vec<String>,
    /// The join had a gesture codec: the hand and reactions work.
    gestures: bool,
    /// This person's hand is up.
    hand_up: bool,
    /// Attendee ids with a raised hand, in the order they raised it; pruned
    /// when a person leaves, at most [`MAX_RAISED_HANDS`].
    hands: Vec<String>,
    /// The latest reactions, oldest first, at most [`MAX_RECENT_REACTIONS`].
    reactions: std::collections::VecDeque<CallReaction>,
    /// The attendee the call window's speaker view keeps large: sticky, it
    /// moves only when this person is not speaking and someone else starts
    /// (see [`next_focus`]). Never this user while anyone else is present.
    focus: Option<String>,
    /// Someone shares a screen (Parla cannot show it without video).
    sharing: bool,
    /// The devices the call uses now.
    devices: CallDevices,
    /// The microphone and speaker: reopen budget, notice, presence.
    input: Side,
    output: Side,
    /// The picker is open, with the devices listed when it opened.
    /// The open device list, if any.
    menu_open: Option<DevicePanel>,
    device_names: (Vec<String>, Vec<String>),
    camera_names: Vec<String>,
    /// Watches the audio devices while the call runs.
    _watch: Option<Box<dyn Send>>,
    /// The engine sends and receives video: the bar offers the buttons.
    video_ok: bool,
    /// The engine can send a camera (screen shares do not need one).
    camera_ok: bool,
    /// The system's share dialog picks what to share: no in-app picker.
    system_dialog: bool,
    /// What the join allows for cameras and screen shares.
    video_cap: MediaCapability,
    content_cap: MediaCapability,
    camera: Video,
    screen: Video,
    /// A start was asked for after the last stop: the engine's `Off` for that
    /// stop must not cancel it.
    camera_start_pending: bool,
    screen_start_pending: bool,
    /// The camera or screen whose refusal happened last.
    latest_refusal: Option<VideoSide>,
    /// The share picker, open in the call window.
    picker: Option<SharePickerModel>,
    /// What this person shares (or is starting to), by name, for the pill.
    share_name: Option<SharedString>,
    /// A region is being selected: the display and the rect being changed.
    selecting: Option<(u32, Option<ShareRect>)>,
    /// The region shared (or being started), display-local points.
    region: Option<(u32, ShareRect)>,
    /// The picker's cursor and own-windows options, kept for the region.
    region_opts: (bool, bool),
    /// The share (or the one being started) is a display or a region with
    /// "hide Parla" on, or one the system's dialog picks without saying what:
    /// notifications must not show in it.
    share_private: bool,
    /// Such a share was asked to stop and the engine has not said it did.
    share_stopping: bool,
    /// Lists the picker's sources off the main thread.
    _share_list: Option<Task<()>>,
    /// Takes the stills of the picker's current tab while it is open.
    _thumbnails: Option<(CancelOnDrop, Task<()>)>,
    /// The own-share preview is off: the shared source holds the call
    /// window, which would show inside itself.
    preview_off: bool,
    /// Remote cameras and screens on now, in arrival order.
    streams: Vec<RemoteVideo>,
    frames: Option<Arc<VideoFrames>>,
    handle: Option<Box<dyn NativeHandle>>,
    /// Distinguishes this call from one started after it.
    id: u64,
    /// Fetches the join, then reads the call's events.
    _task: Task<()>,
}

/// Tells the thumbnail rounds of one tab to stop when it goes away.
struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl Native {
    /// Closes the share picker: stops its work and releases its stills.
    fn close_picker(&mut self, cx: &mut App) {
        self._share_list = None;
        self._thumbnails = None;
        if let Some(mut p) = self.picker.take() {
            for image in p.take_thumbnails() {
                cx.drop_image(image, None);
            }
        }
    }
}

/// How long a reaction stays on its tile.
pub const REACTION_SHOWN: std::time::Duration = std::time::Duration::from_secs(4);

/// The hands and reactions the stage shows now (see
/// [`CallManager::stage_gestures`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StageGestures {
    /// Tile ids with a hand up.
    pub hands: Vec<SharedString>,
    /// Tile id and the reaction's shortcode, newest per tile.
    pub reactions: Vec<(SharedString, SharedString)>,
    /// Until the first shown reaction leaves; `None` when there is none.
    pub next_expiry: Option<std::time::Duration>,
}

/// Reactions kept for the UI to show; older ones are dropped.
pub const MAX_RECENT_REACTIONS: usize = 8;
/// Raised hands kept at most (a call has far fewer people).
const MAX_RAISED_HANDS: usize = 64;

/// An emoji reaction someone sent in the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallReaction {
    /// Empty for this person's own reaction.
    pub attendee_id: String,
    pub external_user_id: String,
    /// The emoji shortcode (one of [`domain::CALL_REACTIONS`] for this app's
    /// own, anything the other client sends otherwise).
    pub emoji: String,
    /// When it arrived; the UI hides it after a moment (its own one-shot
    /// timer, nothing here expires it).
    pub at: std::time::Instant,
}

/// One audio side (microphone or speaker) of a native call.
#[derive(Default)]
struct Side {
    /// Reopens after stream errors since the device last really changed.
    reopens: usize,
    /// The "unavailable" notice was shown for the spent budget.
    noticed: bool,
    /// Whether the chosen named device was connected at the last listing;
    /// `None` before the first listing or when following the default.
    present: Option<bool>,
    /// The message saying why the device is lost, until it is opened again.
    lost: Option<&'static str>,
}

impl Side {
    /// The device really changed: a fresh budget and notice.
    fn reset(&mut self) {
        self.reopens = 0;
        self.noticed = false;
        // Every reset goes with a reopen. A failure still in flight from the
        // open before it may set this again; the microphone that then opens
        // clears it (`CallEvent::CaptureOpened`).
        self.lost = None;
    }

    /// Takes one reopen from the budget; `Err(true)` when spent and the
    /// notice is due, `Err(false)` when spent and already said.
    fn take(&mut self) -> Result<(), bool> {
        if self.reopens < MAX_REOPENS {
            self.reopens += 1;
            Ok(())
        } else {
            Err(!std::mem::replace(&mut self.noticed, true))
        }
    }
}

/// Why `side`'s device is lost, in the user's language.
fn why_lost(side: &Side, cx: &App) -> Option<SharedString> {
    let text = LocalizedText::new("parla", side.lost?);
    Some(i18n::gpui::localizer(cx).text(&text).into_owned().into())
}

/// The call being set up or running, with the routes left if the window fails.
struct Ctx {
    key: CallKey,
    provider: Arc<dyn ChatProvider>,
    calls: CallSettings,
    rest: Vec<JoinRoute>,
    /// This user showed up in the live_call's participants (so leaving it from
    /// another device ends the call, but a stale list before joining does not).
    seen_self: bool,
}

/// The longest quit waits for the call to be left.
const QUIT_LEAVE_GRACE: std::time::Duration = std::time::Duration::from_millis(150);

pub struct CallManager {
    controller: Option<Entity<CallController>>,
    window_ok: bool,
    current: Option<Ctx>,
    engine: Option<Arc<dyn NativeEngine>>,
    /// Held while a thumbnail round runs, so rounds never overlap.
    thumbnail_gate: Arc<futures::lock::Mutex<()>>,
    rt: Option<tokio::runtime::Handle>,
    /// The wall clock for the rejoin window.
    clock: WallClock,
    native: Option<Native>,
    next_id: u64,
    /// A join asked for while in a call, waiting for the answer.
    incoming: Option<Ctx>,
    /// The answer was "Leave and join": starts when the current call ends.
    then: Option<Ctx>,
    /// The call window that shows a native call's video.
    video_window: Option<WindowHandle<crate::call_window::CallWindow>>,
    video_window_open: bool,
    /// Bumped by every close: a window that finishes opening after its close
    /// (and maybe a reopen) is removed, not adopted.
    video_epoch: u32,
    /// The call window floats above other apps (the header's Keep on top);
    /// kept for the app session.
    keep_on_top: bool,
    /// How the call window lays the cameras out (Speaker view or Grid);
    /// kept for the app session.
    stage_layout: components::StageLayout,
    /// The mini call window: the active speaker, always on top. It and the
    /// call window are never open together.
    mini_window: Option<WindowHandle<crate::call_mini_window::CallMiniWindow>>,
    mini_window_open: bool,
    mini_epoch: u32,
    /// Takes the window level requests instead of the platform (tests).
    level_hook: Option<LevelHook>,
    /// Takes the region windows' requests instead of opening them (tests).
    region_hook: Option<RegionHook>,
    /// The selection overlay window and what it shows.
    overlay_window: Option<gpui::AnyWindowHandle>,
    overlay_shown: Option<(u32, Option<ShareRect>)>,
    /// The border window around the shared region and what it frames.
    border_window: Option<gpui::AnyWindowHandle>,
    border_shown: Option<(u32, ShareRect)>,
    /// Which opening of each region window is the wanted one: one that
    /// finishes opening for an older request is removed, not adopted.
    region_epochs: RegionEpochs,
    /// Engines still leaving while they may film a share that hides
    /// notifications.
    leaving_shares: usize,
    _sub: Subscription,
    _settings: Option<Subscription>,
    /// `calls.openh264` as last seen: a change fetches or removes the codec.
    openh264: bool,
    /// The call whose declines the caller was last told about, and who had
    /// declined then (one call at a time: bounded).
    declines_told: Option<(CallKey, Vec<UserId>)>,
    /// The call the sessions were last told this device is in.
    here_told: Option<(CallKey, components::LiveCallHere)>,
    /// The people this client rang into the running call, from the invite reports
    /// (one call at a time: bounded). Only they are listed as pending and only their
    /// declines are announced.
    rung: Option<(CallKey, Vec<UserId>)>,
}

/// One counter per region window kind (overlay, border), bumped whenever
/// that kind's wanted window changes. A window that finishes opening is kept
/// only when it carries its kind's current count: a stale overlay never
/// replaces a newer one, and an overlay change never touches the border.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RegionEpochs {
    overlay: u32,
    border: u32,
}

impl RegionEpochs {
    fn current(&self, border: bool) -> u32 {
        if border { self.border } else { self.overlay }
    }

    fn bump(&mut self, border: bool) {
        let c = if border {
            &mut self.border
        } else {
            &mut self.overlay
        };
        *c = c.wrapping_add(1);
    }

    /// Whether a window opened under `epoch` is the wanted one.
    fn adopts(&self, border: bool, epoch: u32) -> bool {
        self.current(border) == epoch
    }
}

/// Receives a window level request: the window and whether it floats.
pub type LevelHook = std::rc::Rc<dyn Fn(gpui::WindowId, bool)>;

/// What the manager asks of the region windows (PAR-053): the selection
/// overlay on a display, and the border around the shared region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegionRequest {
    OpenOverlay {
        display: u32,
        rect: Option<ShareRect>,
    },
    CloseOverlay,
    OpenBorder {
        display: u32,
        rect: ShareRect,
    },
    CloseBorder,
}

/// Takes the [`RegionRequest`]s instead of opening windows (tests).
pub type RegionHook = std::rc::Rc<dyn Fn(RegionRequest)>;

/// Where the call's video is shown: in the call window, in the mini window or
/// nowhere (the main window shows the call as a pill, never its video). Only
/// that stage reads the frame slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoPlace {
    /// Neither window is open.
    Closed,
    Window,
    Mini,
}

/// The manager entity in a GPUI global, so sessions, the ringer and actions reach it.
pub struct CallManagerHandle(pub Entity<CallManager>);

impl Global for CallManagerHandle {}

/// The workspace member a call's external user id names. Some providers pass
/// the bare user id, others wrap it with more ids around it
/// (`<a>-<user>-<b>`): an exact match wins, else the first part that is a
/// known member.
fn call_member<'a, V>(
    members: &'a std::collections::HashMap<UserId, V>,
    external: &str,
) -> Option<(UserId, &'a V)> {
    let exact = UserId(external.into());
    if let Some(v) = members.get(&exact) {
        return Some((exact, v));
    }
    external
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty() && *part != external)
        .find_map(|part| {
            let id = UserId(part.into());
            members.get(&id).map(|v| (id, v))
        })
}

/// Ends the attendee id of a screen share (the sharer's id plus this).
const CONTENT_SUFFIX: &str = "#content";

/// The workspace member a call attendee stands for: the provider's own
/// mapping of its external user id first, then [`call_member`].
fn attendee_member<'a, V>(
    provider: &dyn ChatProvider,
    members: &'a std::collections::HashMap<UserId, V>,
    external: &str,
) -> Option<(UserId, &'a V)> {
    if let Some(u) = provider.call_attendee_user(external)
        && let Some(v) = members.get(&u)
    {
        return Some((u, v));
    }
    call_member(members, external)
}

/// The user an attendee stands for, known as a member or not: the provider's
/// mapped user when it is a member or `me`, else the member [`call_member`]
/// finds in a composite id, else the mapped user.
fn attendee_user<V>(
    provider: &dyn ChatProvider,
    members: &std::collections::HashMap<UserId, V>,
    me: Option<&UserId>,
    external: &str,
) -> Option<UserId> {
    let mapped = provider.call_attendee_user(external);
    if let Some(u) = &mapped
        && (members.contains_key(u) || me == Some(u))
    {
        return mapped;
    }
    call_member(members, external).map(|(id, _)| id).or(mapped)
}

/// Whether the attendee is this user: this join's own attendee (or its
/// screen share), or another device of this user.
fn attendee_is_me<V>(
    n: &Native,
    members: Option<&std::collections::HashMap<UserId, V>>,
    me: Option<&UserId>,
    attendee: &str,
    external: &str,
) -> bool {
    let own = n.own_attendee.as_str();
    if !own.is_empty() && (attendee == own || attendee.strip_suffix(CONTENT_SUFFIX) == Some(own)) {
        return true;
    }
    let Some(me) = me else {
        return false;
    };
    let who = match members {
        Some(m) => attendee_user(n.provider.as_ref(), m, Some(me), external),
        None => n.provider.call_attendee_user(external),
    };
    who.as_ref() == Some(me)
}

impl CallManager {
    /// Creates the manager over `spawner`, installs it as a global and ends the
    /// call when the app quits.
    pub fn install(spawner: Box<dyn HelperSpawner>, cx: &mut App) -> Entity<Self> {
        let rt = crate::runtime::handle(cx);
        let controller = cx.new(|cx| {
            let c = CallController::new(spawner, cx).with_title(window_title);
            match rt {
                Some(h) => c.with_runtime(h),
                None => c,
            }
        });
        let mgr = cx.new(|cx| {
            let sub = cx.subscribe(
                &controller,
                |this: &mut Self, _, e: &CallControllerEvent, cx| this.on_event(e.clone(), cx),
            );
            // A changed device setting applies to the running call at once.
            let settings = cx.try_global::<SettingsStore>().is_some().then(|| {
                cx.observe_global::<SettingsStore>(|m: &mut Self, cx| m.settings_changed(cx))
            });
            Self {
                _settings: settings,
                controller: Some(controller),
                window_ok: calls::platform::window_supported(),
                current: None,
                engine: Some(Arc::new(CpalEngine {
                    codec_dir: crate::video_codecs::codec_dir(),
                })),
                rt: crate::runtime::handle(cx),
                clock: Arc::new(|| {
                    std::time::SystemTime::try_from(domain::Now::now(&domain::SystemNow))
                        .unwrap_or(std::time::UNIX_EPOCH)
                }),
                native: None,
                next_id: 0,
                incoming: None,
                then: None,
                video_window: None,
                video_window_open: false,
                video_epoch: 0,
                keep_on_top: false,
                stage_layout: components::StageLayout::Speaker,
                mini_window: None,
                mini_window_open: false,
                mini_epoch: 0,
                level_hook: None,
                thumbnail_gate: Arc::default(),
                region_hook: None,
                overlay_window: None,
                overlay_shown: None,
                border_window: None,
                border_shown: None,
                region_epochs: RegionEpochs::default(),
                leaving_shares: 0,
                _sub: sub,
                openh264: cx
                    .try_global::<SettingsStore>()
                    .is_none_or(|s| s.current().calls.openh264),
                declines_told: None,
                here_told: None,
                rung: None,
            }
        });
        cx.set_global(CallManagerHandle(mgr.clone()));
        cx.observe(&mgr, |mgr, cx| Self::tell_here(&mgr, cx))
            .detach();
        let quit = mgr.clone();
        cx.on_app_quit(move |cx| quit.update(cx, |m, cx| m.quit(cx)))
            .detach();
        mgr
    }

    /// Overrides the platform check (tests).
    pub fn set_window_supported(&mut self, ok: bool) {
        self.window_ok = ok;
    }

    /// Replaces the wall clock the rejoin window is judged on (tests).
    pub fn set_clock(&mut self, clock: WallClock) {
        self.clock = clock;
    }

    /// Replaces the native engine; `None` turns the native rung off (tests).
    pub fn set_native_engine(&mut self, engine: Option<Arc<dyn NativeEngine>>) {
        self.engine = engine;
    }

    /// App quit: drops the controller, which closes the helper's stdin and
    /// kills it, so no helper outlives Parla.
    pub fn shutdown(&mut self) {
        if let Some(h) = self.teardown().0 {
            std::thread::spawn(move || h.leave());
        }
    }

    /// App quit: tears down like `shutdown`, then leaves the call for real.
    /// The returned task runs the engine's leave off the main thread and tells
    /// the provider the user left; it ends after `QUIT_LEAVE_GRACE` at most, so
    /// quit is never held longer than GPUI's own shutdown timeout.
    pub fn quit(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let (handle, provider_leave) = self.teardown();
        let rt = self.rt.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |_, _| {
            let engine = async {
                if let Some(h) = handle {
                    bg.spawn(async move { h.leave() }).await;
                }
            };
            let provider = async {
                if let Some((p, conv)) = provider_leave {
                    let fut = async move { p.leave_live_call(&conv).await };
                    match rt {
                        Some(rt) => {
                            rt.spawn(fut).await.ok();
                        }
                        None => {
                            fut.await.ok();
                        }
                    }
                }
            };
            let both = futures::future::join(engine, provider);
            let limit = bg.timer(QUIT_LEAVE_GRACE);
            futures::pin_mut!(both, limit);
            futures::future::select(both, limit).await;
        })
    }

    /// Drops every call object; returns the native handle still to leave and
    /// the provider leave this call owes.
    #[allow(clippy::type_complexity)]
    fn teardown(
        &mut self,
    ) -> (
        Option<Box<dyn NativeHandle>>,
        Option<(Arc<dyn ChatProvider>, ConversationId)>,
    ) {
        let window = self
            .current
            .take()
            .map(|c| (c.provider, c.key.conversation));
        self.incoming = None;
        self.then = None;
        self.controller = None;
        self.video_window = None;
        self.video_window_open = false;
        self.mini_window = None;
        self.mini_window_open = false;
        let native = self.native.take();
        let leave = native
            .as_ref()
            .map(|n| (n.provider.clone(), n.key.conversation.clone()))
            .or(window);
        // Leaving blocks for up to two seconds: never on the main thread.
        (native.and_then(|n| n.handle), leave)
    }

    /// The running native call can raise a hand and send reactions (its join
    /// had a gesture codec).
    pub fn gestures_supported(&self) -> bool {
        self.native.as_ref().is_some_and(|n| n.gestures)
    }

    /// This person's hand is up in the running native call.
    pub fn hand_up(&self) -> bool {
        self.native.as_ref().is_some_and(|n| n.hand_up)
    }

    /// The attendee ids with a raised hand, earliest first (not this person).
    pub fn raised_hands(&self) -> &[String] {
        self.native.as_ref().map_or(&[], |n| n.hands.as_slice())
    }

    /// The latest reactions, oldest first, each with its arrival time.
    pub fn recent_reactions(&self) -> impl Iterator<Item = &CallReaction> {
        self.native.iter().flat_map(|n| n.reactions.iter())
    }

    /// A call is being set up or running.
    pub fn in_call(&self, cx: &App) -> bool {
        self.native.is_some()
            || self
                .controller
                .as_ref()
                .is_some_and(|c| c.read(cx).state().phase != CallPhase::Idle)
    }

    /// The call this device is in and whether it has a window to raise.
    fn here(&self, cx: &App) -> Option<(CallKey, components::LiveCallHere)> {
        use components::LiveCallHere as H;
        let how = match &self.native {
            Some(n) if !n.video_ok => H::Audio,
            _ => H::Window,
        };
        Some((self.call_key(cx)?, how))
    }

    /// [`Self::here`] for a session of `ws`.
    pub(crate) fn here_in(
        ws: &WorkspaceKey,
        cx: &App,
    ) -> Option<(ConversationId, components::LiveCallHere)> {
        let (key, how) = cx
            .try_global::<CallManagerHandle>()
            .and_then(|h| h.0.read(cx).here(cx))?;
        (key.workspace == *ws).then_some((key.conversation, how))
    }

    /// Tells the sessions when this device enters or leaves a call, so their
    /// call cards follow. The manager notifies for much more (who speaks, the
    /// devices): only a change goes on.
    fn tell_here(mgr: &Entity<Self>, cx: &mut App) {
        let now = mgr.read(cx).here(cx);
        if mgr.read(cx).here_told == now {
            return;
        }
        let before = mgr.update(cx, |m, _| std::mem::replace(&mut m.here_told, now.clone()));
        let mut told = Vec::new();
        for (key, _) in before.iter().chain(now.iter()) {
            if told.contains(&key.workspace) {
                continue;
            }
            told.push(key.workspace.clone());
            let session = cx
                .try_global::<Notifications>()
                .and_then(|h| h.session(&key.workspace));
            if let Some(s) = session {
                let here = Self::here_in(&key.workspace, cx);
                s.update(cx, |s, cx| s.set_call_here(here, cx));
            }
        }
    }

    /// Raises the call of `c` when this device is already in it. `None`: it is
    /// not. Deferred: the asking session is updating, and opening the native
    /// call's window reads it.
    fn focus_call(
        &mut self,
        ws: &WorkspaceKey,
        c: &ConversationId,
        cx: &mut Context<Self>,
    ) -> Option<LiveCallOpen> {
        if !self.in_call_for(ws, c, cx) {
            return None;
        }
        cx.defer(Self::show_window);
        Some(if self.native.is_some() {
            LiveCallOpen::Native
        } else {
            LiveCallOpen::Window
        })
    }

    /// Opens the live_call of `c` through the ladder. A window join starts the
    /// call (it may still fall back later); other rungs open at once.
    pub fn join(
        &mut self,
        ws: &WorkspaceKey,
        c: ConversationId,
        provider: Arc<dyn ChatProvider>,
        calls: &CallSettings,
        cx: &mut Context<Self>,
    ) -> LiveCallOpen {
        if let Some(open) = self.focus_call(ws, &c, cx) {
            return open;
        }
        let caps = provider.capabilities();
        let window_ok = self.window_ok && caps.call_surface;
        let key = CallKey {
            workspace: ws.clone(),
            conversation: c.clone(),
        };
        if self.native.is_some() {
            // Joining another live_call leaves this one first.
            self.end_native(cx);
        }
        let mut native_ok = self.engine.is_some() && caps.native_calls;
        if self.in_call(cx) {
            // A window call is running: its own "Leave and join?" prompt
            // decides, so native stays out of it.
            native_ok = false;
        }
        let mut routes = ladder(
            calls.join_with,
            native_ok,
            window_ok,
            provider.live_call_url(&c),
            provider.app_url(&c),
        );
        if routes.is_empty() {
            return LiveCallOpen::Toast;
        }
        match routes.remove(0) {
            JoinRoute::Native => {
                self.begin_native(key, provider, calls.clone(), routes, false, cx);
                LiveCallOpen::Native
            }
            JoinRoute::Window => {
                self.begin(
                    Ctx {
                        key: CallKey {
                            workspace: ws.clone(),
                            conversation: c,
                        },
                        provider,
                        calls: calls.clone(),
                        rest: routes,
                        seen_self: false,
                    },
                    cx,
                );
                LiveCallOpen::Window
            }
            JoinRoute::Browser(u) => {
                cx.open_url(&u);
                LiveCallOpen::Browser(u)
            }
            JoinRoute::ProviderApp(u) => {
                cx.open_url(&u);
                LiveCallOpen::App(u)
            }
        }
    }

    /// Starts a new live_call in `c` and opens it like a join: native only, no
    /// fallback rungs (the provider's call is not running to open elsewhere).
    /// When native is not possible or the start fails, a notice says so.
    pub fn start(
        &mut self,
        ws: &WorkspaceKey,
        c: ConversationId,
        provider: Arc<dyn ChatProvider>,
        calls: &CallSettings,
        cx: &mut Context<Self>,
    ) -> LiveCallOpen {
        if let Some(open) = self.focus_call(ws, &c, cx) {
            return open;
        }
        let key = CallKey {
            workspace: ws.clone(),
            conversation: c,
        };
        // A window call running decides through its own prompt; native stays out.
        let native_ok =
            self.engine.is_some() && provider.capabilities().native_calls && !self.in_call(cx);
        if !native_ok {
            notice(
                ws,
                LocalizedText::new("parla", "live-call-start-failed"),
                cx,
            );
            return LiveCallOpen::Toast;
        }
        // Starting another call leaves the current native one first.
        self.end_native(cx);
        self.begin_native(key, provider, calls.clone(), Vec::new(), true, cx);
        LiveCallOpen::Native
    }

    /// Starts a native join (or, with `start`, a new call): fetch the join
    /// credentials, then run the call.
    fn begin_native(
        &mut self,
        key: CallKey,
        provider: Arc<dyn ChatProvider>,
        calls: CallSettings,
        rest: Vec<JoinRoute>,
        start: bool,
        cx: &mut Context<Self>,
    ) {
        self.next_id += 1;
        let id = self.next_id;
        let (p, conv, rt) = (provider.clone(), key.conversation.clone(), self.rt.clone());
        let task = cx.spawn(async move |this, cx| {
            let fut = async move {
                if start {
                    p.native_call_start(&conv).await
                } else {
                    p.native_call_join(&conv).await
                }
            };
            let asked = if start { "start" } else { "join" };
            let failed = |e: domain::ProviderError| {
                crate::log::warn(&format!("native call {asked} failed: {}", e.kind()));
            };
            let res = match rt {
                Some(rt) => rt
                    .spawn(fut)
                    .await
                    .map_err(|_| ())
                    .and_then(|r| r.map_err(failed)),
                None => fut.await.map_err(failed),
            };
            let events = match this.update(cx, |m, cx| m.native_joined(id, res, cx)) {
                Ok(Some(e)) => e,
                _ => return,
            };
            let mut events = events;
            loop {
                // Read the engine's events until it reports a lost connection.
                // Its stream does not end by itself (the handle holds a
                // sender too), so `Dropped` is the cue, not the end.
                let mut dropped = false;
                while let Some(e) = events.next().await {
                    let lost = matches!(e, CallEvent::Dropped { .. });
                    if this.update(cx, |m, cx| m.native_event(id, e, cx)).is_err() {
                        return;
                    }
                    if lost {
                        dropped = true;
                        break;
                    }
                }
                // Whatever the old engine still says (a late `Muted`) means
                // nothing now.
                drop(events);
                if !dropped {
                    return;
                }
                let Ok(Some(old)) = this.update(cx, |m, cx| m.take_rejoin(id, cx)) else {
                    return;
                };
                // The old media and tasks are fully stopped before the new
                // call starts. Leaving may block, so it runs off the main
                // thread; it also finishes if this task is cancelled meanwhile.
                if let Some(stopped) = old {
                    let _ = stopped.await;
                }
                let Ok(Some(mut fetch)) = this.update(cx, |m, cx| m.rejoin_fetch(id, cx)) else {
                    return;
                };
                // Dropping this task (the call ended) drops `fetch`, which
                // aborts the request.
                let join = fetch.wait().await;
                drop(fetch);
                let started = match join {
                    Ok(join) => this.update(cx, |m, cx| m.native_rejoined(id, join, cx)),
                    Err(()) => {
                        this.update(cx, |m, cx| m.rejoin_failed(id, cx)).ok();
                        return;
                    }
                };
                match started {
                    Ok(Some(next)) => events = next,
                    _ => return,
                }
            }
        });
        let devices = CallDevices::from_settings(&calls);
        let muted = calls.mute_on_join;
        self.native = Some(Native {
            key,
            provider,
            calls,
            rest,
            start,
            seen_self: false,
            seen_live_call: false,
            phase: NativePhase::Connecting,
            muted,
            drops: 0,
            rejoin: None,
            rejoin_from: None,
            meeting_id: None,
            own_attendee: String::new(),
            asked: std::collections::HashSet::new(),
            people: Vec::new(),
            speaking: Vec::new(),
            gestures: false,
            hand_up: false,
            hands: Vec::new(),
            reactions: std::collections::VecDeque::new(),
            focus: None,
            sharing: false,
            devices,
            input: Side::default(),
            output: Side::default(),
            menu_open: None,
            device_names: (Vec::new(), Vec::new()),
            camera_names: Vec::new(),
            _watch: None,
            video_ok: false,
            camera_ok: false,
            system_dialog: false,
            video_cap: MediaCapability::None,
            content_cap: MediaCapability::None,
            camera: Video::Off,
            screen: Video::Off,
            camera_start_pending: false,
            screen_start_pending: false,
            latest_refusal: None,
            picker: None,
            share_name: None,
            selecting: None,
            region: None,
            region_opts: (true, true),
            share_private: false,
            share_stopping: false,
            _share_list: None,
            _thumbnails: None,
            preview_off: false,
            streams: Vec::new(),
            frames: None,
            handle: None,
            id,
            _task: task,
        });
        // Whether the live_call is already in the state: read once this update
        // (run inside the session's) is over.
        cx.spawn(async move |this, cx| {
            this.update(cx, |m, cx| m.mark_live_call_seen(id, cx)).ok();
        })
        .detach();
        cx.notify();
    }

    /// The join credentials arrived (or not): start the engine, or fall back.
    fn native_joined(
        &mut self,
        id: u64,
        res: Result<NativeCallJoin, ()>,
        cx: &mut Context<Self>,
    ) -> Option<CallEvents> {
        if self.native.as_ref().is_none_or(|n| n.id != id) {
            return None;
        }
        let engine = self.engine.clone();
        let (Ok(join), Some(engine)) = (res, engine) else {
            self.native_fall_back("join-unavailable", cx);
            return None;
        };
        if let Some(n) = self.native.as_mut() {
            n.meeting_id = Some(join.meeting_id.clone());
        }
        self.start_engine(id, join, engine, false, cx)
    }

    /// Starts the engine on `join` with the call's mute state and chosen
    /// devices. `rejoin`: the call keeps its device watcher and presence
    /// baseline, and the camera and screen stay off.
    fn start_engine(
        &mut self,
        id: u64,
        join: NativeCallJoin,
        engine: Arc<dyn NativeEngine>,
        rejoin: bool,
        cx: &mut Context<Self>,
    ) -> Option<CallEvents> {
        let devices = self.native.as_ref()?.devices.clone();
        let (video_cap, content_cap) = (join.video, join.content);
        let gestures = join.gestures.is_some();
        let own_attendee = join.attendee_id.to_string();
        let (handle, events) = engine.join(join, &devices);
        let watch = if rejoin {
            None
        } else {
            self.watch_devices(id, engine.as_ref(), cx)
        };
        let n = self.native.as_mut()?;
        n.own_attendee = own_attendee;
        // Mute may have been toggled while connecting; that choice stands.
        // A rejoin starts muted (`begin_rejoin` set it, and no click can
        // change it before this engine exists): the engine reads the flag
        // long before any audio device opens, which waits for the network.
        handle.mute(n.muted);
        n.video_ok = handle.video();
        n.camera_ok = n.video_ok && handle.camera();
        n.system_dialog = n.video_ok && handle.system_share_dialog();
        n.video_cap = video_cap;
        n.content_cap = content_cap;
        n.gestures = gestures;
        n.frames = handle.frames();
        n.handle = Some(handle);
        if !rejoin {
            n._watch = watch;
            // The first listing is the baseline for a chosen device's presence.
            if n.devices.input.is_some() || n.devices.output.is_some() {
                self.list_devices(cx);
            }
        }
        cx.notify();
        Some(events)
    }

    /// The engine reported a lost connection: stops the old handle and says
    /// when it has left. `None` when no rejoin is waiting for it (the call is
    /// gone or ended).
    fn take_rejoin(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> Option<Option<futures::channel::oneshot::Receiver<()>>> {
        let n = self
            .native
            .as_mut()
            .filter(|n| n.id == id && n.rejoin == Some(RejoinStage::Stopping))?;
        if let Some(f) = n.frames.take() {
            f.clear();
        }
        // `begin_rejoin` left the share as stopping; the old engine's leave
        // is what stops it.
        let private = std::mem::take(&mut n.share_stopping);
        let old = n.handle.take();
        let stopped = old.map(|h| self.leave_off_thread(h, private, cx));
        self.sync_private(cx);
        Some(stopped)
    }

    /// Whether a drop that last heard from the server at `last_rx` may still
    /// be rejoined: young by the wall clock, the workspace session connected
    /// and the live call still started.
    fn rejoin_allowed(&self, key: &CallKey, last_rx: std::time::SystemTime, cx: &App) -> bool {
        let fresh = (self.clock)()
            .duration_since(last_rx)
            .is_ok_and(|age| age <= REJOIN_WINDOW);
        let online = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&key.workspace))
            .is_some_and(|s| s.read(cx).state().connection == Connection::Online);
        fresh && online && self.live_call_started(key, cx).is_some()
    }

    /// The old engine is stopped: asks the provider for fresh join
    /// credentials, unless the rejoin is no longer allowed (the call ends).
    fn rejoin_fetch(&mut self, id: u64, cx: &mut Context<Self>) -> Option<Fetch> {
        let n = self
            .native
            .as_ref()
            .filter(|n| n.id == id && n.rejoin == Some(RejoinStage::Stopping))?;
        let (key, provider, from) = (n.key.clone(), n.provider.clone(), n.rejoin_from?);
        if !self.rejoin_allowed(&key, from, cx) {
            crate::log::warn("native call rejoin no longer allowed; ending the call");
            self.end_after_error(cx);
            return None;
        }
        self.native.as_mut()?.rejoin = Some(RejoinStage::Fetching);
        let conversation = key.conversation;
        let fetch = async move {
            provider
                .native_call_join(&conversation)
                .await
                .map_err(|_| ())
        };
        Some(match self.rt.clone() {
            Some(rt) => Fetch::Runtime(rt.spawn(fetch)),
            None => Fetch::Local(cx.background_executor().spawn(fetch)),
        })
    }

    /// Fresh credentials arrived: start the new engine, once, muted. `None`
    /// when the call is gone, or when it ends here instead: the rejoin is no
    /// longer allowed, the join is for another meeting, or no engine is
    /// installed. Nothing starts and no device opens in those cases.
    fn native_rejoined(
        &mut self,
        id: u64,
        join: NativeCallJoin,
        cx: &mut Context<Self>,
    ) -> Option<CallEvents> {
        let n = self
            .native
            .as_ref()
            .filter(|n| n.id == id && n.rejoin == Some(RejoinStage::Fetching))?;
        let (key, from) = (n.key.clone(), n.rejoin_from?);
        let same_meeting = n.meeting_id.as_ref() == Some(&join.meeting_id);
        let engine = self.engine.clone();
        let allowed = self.rejoin_allowed(&key, from, cx);
        let (Some(engine), true, true) = (engine, allowed, same_meeting) else {
            crate::log::warn("native call rejoin refused; ending the call");
            self.end_after_error(cx);
            return None;
        };
        self.native.as_mut()?.rejoin = Some(RejoinStage::Installed);
        self.start_engine(id, join, engine, true, cx)
    }

    /// The rejoin could not get credentials: the call ends with the error.
    fn rejoin_failed(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.native.as_ref().is_none_or(|n| n.id != id) {
            return;
        }
        crate::log::warn("native call rejoin failed; ending the call");
        self.end_after_error(cx);
        cx.notify();
    }

    /// The connection was lost: mark the call as reconnecting (the bar shows
    /// its connecting state) and let the task stop the old engine and rejoin.
    /// The call is muted now and the new engine starts muted, whatever it
    /// was: only a click after that engine is installed unmutes. The devices
    /// stay; the camera and screen share do not come back by themselves.
    fn begin_rejoin(&mut self, last_rx: std::time::SystemTime, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_mut() else {
            return;
        };
        n.drops += 1;
        n.rejoin = Some(RejoinStage::Stopping);
        n.rejoin_from = Some(last_rx);
        n.phase = NativePhase::Connecting;
        n.muted = true;
        // The provider's own leave (our farewell) must not end the call.
        n.seen_self = false;
        n.people.clear();
        n.speaking.clear();
        // The new engine starts with the hand down and no one else's known.
        n.hand_up = false;
        n.hands.clear();
        n.reactions.clear();
        n.sharing = false;
        n.streams.clear();
        n.video_ok = false;
        n.share_stopping = n.films_private();
        n.camera = Video::Off;
        n.screen = Video::Off;
        n.camera_start_pending = false;
        n.screen_start_pending = false;
        n.latest_refusal = None;
        // The new engine opens the devices anew.
        n.input.lost = None;
        n.output.lost = None;
        n.close_picker(cx);
        n.share_name = None;
        cx.notify();
    }

    /// Media was up and the call ended with an error: leave (telling the
    /// provider) unless the live call is gone, and say so.
    fn end_after_error(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_ref() else {
            return;
        };
        let ws = n.key.workspace.clone();
        let exists = self.live_call_started(&n.key, cx).is_some();
        if exists {
            self.end_native(cx);
        } else {
            self.drop_native(cx);
        }
        notice(&ws, LocalizedText::new("parla", "call-native-failed"), cx);
    }

    fn native_event(&mut self, id: u64, e: CallEvent, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_mut().filter(|n| n.id == id) else {
            return;
        };
        let ws = n.key.workspace.clone();
        let refocus = matches!(e, CallEvent::Speaking(_) | CallEvent::Participants(_));
        let looks_up = matches!(e, CallEvent::Participants(_));
        match e {
            CallEvent::Connecting => {}
            CallEvent::Live => {
                n.phase = NativePhase::Live;
                // A rejoin is over once the new engine is live.
                n.rejoin = None;
            }
            CallEvent::Muted(m) => n.muted = m,
            CallEvent::Participants(list) => {
                n.people = list.into_iter().filter(|p| !p.dropped).collect();
                let present = &n.people;
                n.speaking
                    .retain(|a| present.iter().any(|p| &p.attendee_id == a));
                n.hands
                    .retain(|a| present.iter().any(|p| &p.attendee_id == a));
            }
            CallEvent::Hand {
                attendee_id, up, ..
            } => {
                n.hands.retain(|a| *a != attendee_id);
                if up && n.hands.len() < MAX_RAISED_HANDS {
                    n.hands.push(attendee_id);
                }
            }
            CallEvent::Reaction {
                attendee_id,
                external_user_id,
                emoji,
            } => {
                if n.reactions.len() >= MAX_RECENT_REACTIONS {
                    n.reactions.pop_front();
                }
                n.reactions.push_back(CallReaction {
                    attendee_id,
                    external_user_id,
                    emoji,
                    at: std::time::Instant::now(),
                });
            }
            CallEvent::Speaking(who) => n.speaking = who,
            CallEvent::ScreenShare(on) => n.sharing = on,
            CallEvent::VideoStreams(list) => {
                crate::log::info(&format!(
                    "call video: {} remote streams offered",
                    list.len()
                ));
                n.streams = list
            }
            CallEvent::LocalVideo { kind, state } => {
                if kind == VideoKind::Screen
                    && !matches!(state, LocalVideoState::On | LocalVideoState::Off)
                {
                    n.share_stopping = false;
                }
                match state {
                    // What the engine says is live is authoritative.
                    LocalVideoState::On => {
                        crate::log::info(&format!("call {kind:?} is on"));
                        // The answer to a later start: the stop before it
                        // is over.
                        if kind == VideoKind::Screen && n.screen_start_pending {
                            n.share_stopping = false;
                        }
                        n.set_video_pending(kind, false);
                        *n.video_mut(kind) = Video::On;
                    }
                    LocalVideoState::Off => {
                        // An Off while a later start is pending answers the
                        // stop before it, not the start. With no stop to
                        // answer, the person dismissed the system's dialog.
                        let screen = kind == VideoKind::Screen;
                        let stopped = screen && std::mem::take(&mut n.share_stopping);
                        if screen && n.system_dialog && !stopped {
                            n.set_video_pending(kind, false);
                        }
                        if !n.video_pending(kind) {
                            *n.video_mut(kind) = Video::Off;
                        }
                    }
                    LocalVideoState::Denied => {
                        crate::log::warn(&format!("call {kind:?} was denied by the system"));
                        n.set_video_pending(kind, false);
                        *n.video_mut(kind) = Video::Refused(Refusal::Permission);
                        n.latest_refusal = Some(video_side(kind));
                    }
                    LocalVideoState::OwnWindows => {
                        crate::log::warn("the system did not hide Parla's windows: not shared");
                        n.set_video_pending(kind, false);
                        *n.video_mut(kind) = Video::Refused(Refusal::OwnWindows);
                        n.latest_refusal = Some(video_side(kind));
                    }
                    LocalVideoState::Failed(reason) => {
                        crate::log::warn(&format!("call {kind:?} did not start: {reason}"));
                        n.set_video_pending(kind, false);
                        if kind == VideoKind::Screen
                            && n.region.is_some()
                            && matches!(n.screen, Video::On)
                        {
                            // The display went away or its capture broke
                            // while sharing: the share ends; the border
                            // closes with it. A start that fails is the
                            // usual refusal below.
                            n.region = None;
                            n.share_name = None;
                            n.screen = Video::Off;
                            notice(
                                &ws,
                                LocalizedText::new("parla", "call-share-region-stopped"),
                                cx,
                            );
                        } else {
                            *n.video_mut(kind) = Video::Refused(Refusal::Unavailable);
                            n.latest_refusal = Some(video_side(kind));
                        }
                    }
                }
            }
            CallEvent::CaptureUnavailable(_) => {
                n.input.lost = Some("call-native-no-mic");
                // Non-blocking: the call goes on, receive-only.
                notice(&ws, LocalizedText::new("parla", "call-native-no-mic"), cx);
            }
            CallEvent::CaptureDenied => {
                n.input.lost = Some("call-native-mic-denied");
                // Non-blocking: the call goes on, listen-only.
                notice(
                    &ws,
                    LocalizedText::new("parla", "call-native-mic-denied"),
                    cx,
                );
            }
            CallEvent::CaptureError(reason) => {
                // Reopen the microphone (unplugged, or the device changed
                // under the stream); one that keeps failing is left closed.
                crate::log::warn(&format!("native call capture error: {reason}"));
                match n.input.take() {
                    Ok(()) => {
                        if let Some(h) = &n.handle {
                            h.reopen(&n.devices, true, false);
                        }
                    }
                    Err(due) => {
                        n.input.lost = Some("call-native-no-mic");
                        if due {
                            notice(&ws, LocalizedText::new("parla", "call-native-no-mic"), cx);
                        }
                    }
                }
            }
            CallEvent::CaptureOpened => n.input.lost = None,
            CallEvent::PlaybackError(reason) => {
                crate::log::warn(&format!("native call playback error: {reason}"));
                match n.output.take() {
                    Ok(()) => {
                        if let Some(h) = &n.handle {
                            h.reopen(&n.devices, false, true);
                        }
                    }
                    Err(due) => {
                        n.output.lost = Some("call-native-no-speaker");
                        if due {
                            notice(
                                &ws,
                                LocalizedText::new("parla", "call-native-no-speaker"),
                                cx,
                            );
                        }
                    }
                }
            }
            CallEvent::Failed {
                before_media,
                reason,
            } => {
                crate::log::warn(&format!("native call failed ({before_media}): {reason}"));
                // A rejoin that fails before media ends the call: the other
                // rungs are for a call that never started.
                let rejoining = self.native.as_ref().is_some_and(|n| n.rejoin.is_some());
                if before_media && !rejoining {
                    self.native_fall_back("media-failed", cx);
                } else {
                    // Media was up: an error, no fallback. Tell the provider
                    // the user left, best effort, unless the live call is gone.
                    self.end_after_error(cx);
                }
                cx.notify();
                return;
            }
            CallEvent::Dropped { reason, last_rx } => {
                crate::log::warn(&format!("native call lost its connection: {reason}"));
                let key = n.key.clone();
                // A drop before the last rejoin went live ends the call too.
                let rejoin = n.drops < MAX_REJOINS && n.rejoin.is_none();
                // The live call ending is the server ending the call; a stale
                // drop or a workspace that is not connected cannot be vouched
                // for. None of them rejoins.
                if rejoin && self.rejoin_allowed(&key, last_rx, cx) {
                    self.begin_rejoin(last_rx, cx);
                } else {
                    self.end_after_error(cx);
                }
                cx.notify();
                return;
            }
            CallEvent::Left => self.drop_native(cx),
        }
        if refocus {
            self.refocus(cx);
        }
        if looks_up {
            self.look_up_attendees(cx);
        }
        self.sync_region(cx);
        cx.notify();
    }

    /// Asks the workspace for the attendees it does not know as members, so
    /// their names show once the answer arrives (the directory may hold only
    /// part of the workspace). The domain bounds and dedupes the request.
    fn look_up_attendees(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_ref() else {
            return;
        };
        let Some(session) = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&n.key.workspace))
        else {
            return;
        };
        let state = session.read(cx).state();
        if !state.caps.member_lookup || state.lean {
            return;
        }
        let me = state.self_user.as_ref();
        let mut ids: Vec<UserId> = Vec::new();
        for p in &n.people {
            if attendee_is_me(
                n,
                Some(&state.members),
                me,
                &p.attendee_id,
                &p.external_user_id,
            ) {
                continue;
            }
            if let Some(u) =
                attendee_user(n.provider.as_ref(), &state.members, me, &p.external_user_id)
                && !state.members.contains_key(&u)
                && !n.asked.contains(&u)
                && !ids.contains(&u)
            {
                ids.push(u);
            }
        }
        if ids.is_empty() {
            return;
        }
        if let Some(n) = self.native.as_mut() {
            if n.asked.len() > n.people.len() {
                n.asked.clear();
            }
            n.asked.extend(ids.iter().cloned());
        }
        // Deferred: the session may be updating right now.
        cx.defer(move |cx| {
            session.update(cx, |s, cx| s.apply(domain::Input::LookUpMembers(ids), cx));
        });
    }

    /// Moves the speaker view's focus after the roster or the speakers
    /// changed.
    fn refocus(&mut self, cx: &App) {
        let Some(n) = self.native.as_ref() else {
            return;
        };
        let session = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&n.key.workspace));
        let state = session.as_ref().map(|s| s.read(cx).state());
        let me = state.and_then(|s| s.self_user.as_ref());
        let others: Vec<String> = n
            .people
            .iter()
            .filter(|p| {
                !attendee_is_me(
                    n,
                    state.map(|s| &s.members),
                    me,
                    &p.attendee_id,
                    &p.external_user_id,
                )
            })
            .map(|p| p.attendee_id.clone())
            .collect();
        let others: Vec<&str> = others.iter().map(String::as_str).collect();
        let focus = next_focus(n.focus.as_deref(), &n.speaking, &others);
        if let Some(n) = self.native.as_mut() {
            n.focus = focus;
        }
    }

    /// Native could not join before media: take the next rung, once.
    fn native_fall_back(&mut self, why: &str, cx: &mut Context<Self>) {
        self.close_video_window(cx);
        self.close_mini_window(cx);
        let Some(mut n) = self.native.take() else {
            return;
        };
        n.close_picker(cx);
        self.leave_native(&mut n, cx);
        self.sync_region(cx);
        if let Some(f) = &n.frames {
            f.clear();
        }
        // Whatever rung is next, this device left the native call.
        cx.notify();
        crate::log::warn(&format!("native call ({why}); taking the next rung"));
        let Native {
            key,
            provider,
            calls,
            mut rest,
            start,
            ..
        } = n;
        if rest.is_empty() {
            let id = if start {
                "live-call-start-failed"
            } else {
                "live-call-open-in"
            };
            notice(&key.workspace, LocalizedText::new("parla", id), cx);
            return;
        }
        match rest.remove(0) {
            JoinRoute::Window => self.begin(
                Ctx {
                    key,
                    provider,
                    calls,
                    rest,
                    seen_self: false,
                },
                cx,
            ),
            JoinRoute::Browser(u) => {
                cx.open_url(&u);
                notice(
                    &key.workspace,
                    LocalizedText::new("parla", "call-native-fallback-browser"),
                    cx,
                );
            }
            JoinRoute::ProviderApp(u) => {
                cx.open_url(&u);
                notice(
                    &key.workspace,
                    LocalizedText::new("parla", "call-native-fallback-app"),
                    cx,
                );
            }
            JoinRoute::Native => {}
        }
    }

    /// Leaves the native call now (the call bar's Leave, or a switch).
    fn end_native(&mut self, cx: &mut Context<Self>) {
        self.close_video_window(cx);
        self.close_mini_window(cx);
        let Some(mut n) = self.native.take() else {
            return;
        };
        n.close_picker(cx);
        self.leave_native(&mut n, cx);
        self.sync_region(cx);
        if let Some(f) = &n.frames {
            f.clear();
        }
        let (p, conv) = (n.provider, n.key.conversation);
        let rt = self.rt.clone();
        cx.spawn(async move |_, _| {
            let fut = async move { p.leave_live_call(&conv).await };
            match rt {
                Some(rt) => {
                    rt.spawn(fut).await.ok();
                }
                None => {
                    fut.await.ok();
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// The call is over on its own: drop it, stopping the engine off the
    /// main thread.
    fn drop_native(&mut self, cx: &mut Context<Self>) {
        self.close_video_window(cx);
        self.close_mini_window(cx);
        if let Some(mut n) = self.native.take() {
            n.close_picker(cx);
            if let Some(f) = &n.frames {
                f.clear();
            }
            self.leave_native(&mut n, cx);
            cx.notify();
        }
        self.sync_region(cx);
    }

    /// Stops the engine of a call that is over, off the main thread. Before
    /// [`Self::sync_region`], so a share it may still film stays private.
    fn leave_native(&mut self, n: &mut Native, cx: &mut Context<Self>) {
        if let Some(h) = n.handle.take() {
            let private = n.films_private();
            drop(self.leave_off_thread(h, private, cx));
        }
    }

    /// Leaves off the main thread; the receiver answers once it has left.
    /// With `private`, notifications stay neutral until then.
    fn leave_off_thread(
        &mut self,
        h: Box<dyn NativeHandle>,
        private: bool,
        cx: &mut Context<Self>,
    ) -> futures::channel::oneshot::Receiver<()> {
        let (done, stopped) = futures::channel::oneshot::channel();
        if !private {
            cx.background_spawn(async move {
                h.leave();
                let _ = done.send(());
            })
            .detach();
            return stopped;
        }
        self.leaving_shares += 1;
        let (left, has_left) = futures::channel::oneshot::channel::<()>();
        cx.background_spawn(async move {
            h.leave();
            let _ = left.send(());
        })
        .detach();
        cx.spawn(async move |this, cx| {
            // An error means the leave panicked: it is over all the same.
            let _ = has_left.await;
            this.update(cx, |m, cx| {
                m.leaving_shares -= 1;
                m.sync_private(cx);
            })
            .ok();
            let _ = done.send(());
        })
        .detach();
        stopped
    }

    /// Tells the notifications whether a share may film them now.
    fn sync_private(&self, cx: &mut Context<Self>) {
        let private =
            self.leaving_shares > 0 || self.native.as_ref().is_some_and(Native::films_private);
        if let Some(hub) = cx.try_global::<Notifications>().cloned() {
            hub.set_private(private, cx);
        }
    }

    fn begin(&mut self, ctx: Ctx, cx: &mut Context<Self>) {
        let Some(ctl) = self.controller.clone() else {
            return;
        };
        let (key, provider, calls) = (ctx.key.clone(), ctx.provider.clone(), ctx.calls.clone());
        let st = ctl.read(cx).state();
        let idle = st.phase == CallPhase::Idle;
        let same = st.key.as_ref() == Some(&key);
        if idle {
            self.current = Some(ctx);
        } else if !same {
            self.incoming = Some(ctx);
        }
        ctl.update(cx, |c, cx| {
            if idle {
                c.set_settings(calls);
            }
            c.open(key, provider, cx)
        });
    }

    /// An invite report: `added` were rung into the call `key` from this client.
    pub fn note_rung(&mut self, key: CallKey, added: &[UserId], cx: &mut Context<Self>) {
        crate::call_invite::note_rung(&mut self.rung, &key, added);
        cx.notify();
    }

    /// Who this client rang into the call `key`.
    pub fn rung_for(&self, key: &CallKey) -> &[UserId] {
        crate::call_invite::rung_for(&self.rung, key)
    }

    /// Tells the caller, once each, who declined the running call's ring since
    /// the last update ("Bob declined the call"). Derived from the call's
    /// `declined` list as the provider reports it: no timer, no polling. Only the
    /// people this client rang count: someone else's invite is not this caller's news.
    fn tell_declines(&mut self, ws: &WorkspaceKey, state: &WorkspaceState, cx: &mut Context<Self>) {
        let Some(key) = self.call_key(cx).filter(|k| k.workspace == *ws) else {
            return;
        };
        let Some(call) = state.live_calls.get(&key.conversation) else {
            return;
        };
        let mine = crate::call_invite::declines_of_rung(
            &call.declined,
            crate::call_invite::rung_for(&self.rung, &key),
        );
        let fresh = crate::call_invite::new_declines(&mut self.declines_told, &key, &mine);
        let l = i18n::gpui::localizer(cx);
        for u in fresh {
            let name = components::user_name(state.members.get(&u), &l);
            components::Toasts::push(
                cx,
                components::Toast::new(
                    components::ToastKind::Info,
                    t!(l, "call-declined-toast", name = name).into_owned(),
                ),
            );
        }
    }

    /// The workspace's live_calls changed: a call whose live_call ended, or that this
    /// user left from another device, closes its window.
    pub fn live_calls_changed(
        &mut self,
        ws: &WorkspaceKey,
        state: &WorkspaceState,
        cx: &mut Context<Self>,
    ) {
        self.tell_declines(ws, state, cx);
        if let Some(n) = self.native.as_mut()
            && n.key.workspace == *ws
        {
            let h = state.live_calls.get(&n.key.conversation);
            let me_in = h
                .zip(state.self_user.as_ref())
                .is_some_and(|(h, me)| h.participants.contains(me));
            n.seen_self |= me_in;
            n.seen_live_call |= h.is_some();
            cx.notify();
            // The live call ended (in any phase, so no fallback to a live call that
            // is gone; one not seen yet is still being started), or this user
            // left it from another device.
            let gone = n.seen_live_call && h.is_none();
            let left = n.seen_self && !me_in;
            // While a rejoin stops the old engine or waits for credentials, a
            // seat leaving is our own LEAVE (the old engine's farewell or its
            // stop): expected. Once the new engine is installed, or without a
            // rejoin, it is not, and the call ends.
            let ours = matches!(
                n.rejoin,
                Some(RejoinStage::Stopping | RejoinStage::Fetching)
            );
            if left && ours && !gone {
                n.seen_self = false;
            } else if gone || left {
                self.end_native(cx);
            }
            return;
        }
        let (Some(ctl), Some(ctx)) = (self.controller.clone(), self.current.as_mut()) else {
            return;
        };
        if ctx.key.workspace != *ws {
            return;
        }
        let h = state.live_calls.get(&ctx.key.conversation);
        let me_in = h
            .zip(state.self_user.as_ref())
            .is_some_and(|(h, me)| h.participants.contains(me));
        ctx.seen_self |= me_in;
        // The participant count of the call bar.
        cx.notify();
        let live = ctl.read(cx).state().phase == CallPhase::Live;
        if live && (h.is_none() || (ctx.seen_self && !me_in)) {
            let key = ctx.key.clone();
            ctl.update(cx, |c, cx| c.live_call_ended(key, cx));
        }
    }

    /// The model for the call bar; `None` when there is no call.
    pub fn bar_model(&self, cx: &App) -> Option<CallBarModel> {
        if let Some(n) = &self.native {
            let (started, channel) = self.live_call_meta(&n.key, cx);
            return Some(CallBarModel {
                started,
                channel,
                in_window: false,
                mic_lost: why_lost(&n.input, cx),
                speaker_lost: why_lost(&n.output, cx),
                title: self.title(&n.key, cx).into(),
                phase: match n.phase {
                    NativePhase::Connecting => CallBarPhase::Loading,
                    NativePhase::Live => CallBarPhase::Live,
                },
                mic: if n.muted {
                    MediaState::Muted
                } else {
                    MediaState::Active
                },
                camera: if !n.camera_ok {
                    MediaState::Unsupported
                } else if n.camera == Video::On {
                    MediaState::Active
                } else {
                    MediaState::Inactive
                },
                video: n.video_ok.then(|| VideoControls {
                    camera: if n.camera_ok {
                        video_control(n.camera, VideoKind::Camera, n.video_cap, cx)
                    } else {
                        VideoControl::Unavailable
                    },
                    screen: video_control(n.screen, VideoKind::Screen, n.content_cap, cx),
                    latest: n.latest_refusal,
                }),
                participants: n.people.len() as u32,
                load_slow: false,
                screen_share_unavailable: n.sharing && !n.video_ok,
                show_window: n.video_ok,
                people: self.people(n, cx),
                devices: Some(DeviceMenu {
                    open: n.menu_open,
                    inputs: n.device_names.0.iter().map(|d| d.clone().into()).collect(),
                    outputs: n.device_names.1.iter().map(|d| d.clone().into()).collect(),
                    input: n.devices.input.clone().map(Into::into),
                    output: n.devices.output.clone().map(Into::into),
                    cameras: n.camera_names.iter().map(|d| d.clone().into()).collect(),
                    camera: n.devices.camera.clone().map(Into::into),
                }),
            });
        }
        let st = self.controller.as_ref()?.read(cx).state();
        if st.phase == CallPhase::Idle {
            return None;
        }
        let key = st.key.as_ref()?;
        let session = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&key.workspace));
        let (title, participants) = match session {
            Some(s) => {
                let s = s.read(cx);
                let state = s.state();
                (
                    state
                        .conversations
                        .get(&key.conversation)
                        .map(|c| c.name.to_string())
                        .unwrap_or_default(),
                    state
                        .live_calls
                        .get(&key.conversation)
                        .map_or(0, |h| h.participants.len() as u32),
                )
            }
            None => (String::new(), 0),
        };
        let (started, channel) = self.live_call_meta(key, cx);
        Some(CallBarModel {
            started,
            channel,
            in_window: false,
            mic_lost: None,
            speaker_lost: None,
            title: title.into(),
            phase: bar_phase(st.phase),
            mic: media(st.mic),
            camera: media(st.camera),
            participants,
            load_slow: st.load_slow,
            // The call window shows a share itself.
            screen_share_unavailable: false,
            show_window: true,
            people: Vec::new(),
            devices: None,
            video: None,
        })
    }

    /// The call's people for the bar: everyone but this user, named from the
    /// workspace's members (an attendee's external user id is the provider's
    /// user id, see `domain::NativeCallJoin`).
    fn people(&self, n: &Native, cx: &App) -> Vec<CallPerson> {
        let session = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&n.key.workspace));
        let state = session.as_ref().map(|s| s.read(cx).state());
        let me = state.and_then(|s| s.self_user.as_ref());
        let l = i18n::gpui::localizer(cx);
        let someone = || t!(l, "call-person-unknown").into_owned();
        n.people
            .iter()
            .filter(|p| {
                !attendee_is_me(
                    n,
                    state.map(|s| &s.members),
                    me,
                    &p.attendee_id,
                    &p.external_user_id,
                )
            })
            .map(|p| {
                let name = state
                    .and_then(|s| {
                        attendee_member(n.provider.as_ref(), &s.members, &p.external_user_id)
                    })
                    .and_then(|(_, m)| components::sidebar::best_name(m))
                    .map(|n| n.to_string())
                    .unwrap_or_else(someone);
                CallPerson {
                    id: SharedString::from(p.attendee_id.clone()),
                    name: SharedString::from(name),
                    speaking: n.speaking.contains(&p.attendee_id),
                    muted: p.muted,
                }
            })
            .collect()
    }

    /// This user in the running native call, for the pill's avatars and
    /// people; `None` until the workspace knows who that is.
    pub fn own_person(&self, cx: &App) -> Option<CallPerson> {
        let n = self.native.as_ref()?;
        let session = cx
            .try_global::<Notifications>()?
            .session(&n.key.workspace)?;
        let state = session.read(cx).state();
        let me = state.self_user.as_ref()?;
        let name = state
            .members
            .get(me)
            .and_then(components::sidebar::best_name)?;
        Some(CallPerson {
            id: SharedString::from(me.0.clone()),
            name: SharedString::from(name.to_string()),
            speaking: !n.own_attendee.is_empty() && n.speaking.contains(&n.own_attendee),
            muted: n.muted,
        })
    }

    /// Starts watching the audio devices for call `id`: CoreAudio calls back
    /// on its own thread, the change is folded into one pending value and
    /// one wake-up, and the manager applies it on the main thread.
    fn watch_devices(
        &self,
        id: u64,
        engine: &dyn NativeEngine,
        cx: &mut Context<Self>,
    ) -> Option<Box<dyn Send>> {
        let pending = Arc::new(std::sync::Mutex::new(DeviceChange::default()));
        // One wake-up in flight at most: the flag is set by the callback that
        // sends it and cleared by the receiver before it reads the changes.
        let queued = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let (p, q) = (pending.clone(), queued.clone());
        let watch = engine.watch_devices(Arc::new(move |c: DeviceChange| {
            if let Ok(mut acc) = p.lock() {
                acc.default_input |= c.default_input;
                acc.default_output |= c.default_output;
                acc.list |= c.list;
                acc.cameras |= c.cameras;
            }
            if !q.swap(true, std::sync::atomic::Ordering::AcqRel) {
                let _ = tx.unbounded_send(());
            }
        }))?;
        cx.spawn(async move |this, cx| {
            while rx.next().await.is_some() {
                queued.store(false, std::sync::atomic::Ordering::Release);
                let change = pending
                    .lock()
                    .map(|mut c| std::mem::take(&mut *c))
                    .unwrap_or_default();
                let alive = this.update(cx, |m, cx| {
                    if m.native.as_ref().is_some_and(|n| n.id == id) {
                        m.audio_devices_changed(change, cx);
                        true
                    } else {
                        false
                    }
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
        Some(watch)
    }

    /// The system's audio devices changed. A side that follows the default
    /// reopens, with a fresh budget, when the default moved. A device plugged
    /// in or out lists the devices (off the main thread); a side with a chosen
    /// device reopens, with a fresh budget, only when that device came or
    /// went. Anything else keeps the budget, so a device that keeps failing
    /// is not retried forever because something unrelated was plugged in.
    pub fn audio_devices_changed(&mut self, change: DeviceChange, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_mut() else {
            return;
        };
        let input = n.devices.input.is_none() && change.default_input;
        let output = n.devices.output.is_none() && change.default_output;
        if input {
            n.input.reset();
        }
        if output {
            n.output.reset();
        }
        if (input || output)
            && let Some(h) = &n.handle
        {
            h.reopen(&n.devices, input, output);
        }
        if input || output {
            cx.notify();
        }
        let named = n.devices.input.is_some() || n.devices.output.is_some();
        if (change.list && (named || n.menu_open.is_some()))
            || (change.cameras && n.menu_open.is_some())
        {
            self.list_devices(cx);
        }
    }

    /// A fresh device listing: shows it in the picker and reopens each side
    /// whose chosen device came or went since the last listing.
    fn devices_listed(
        &mut self,
        names: (Vec<String>, Vec<String>),
        cameras: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(n) = self.native.as_mut() else {
            return;
        };
        let moved = |side: &mut Side, chosen: &Option<String>, list: &[String]| {
            let now = chosen.as_ref().map(|c| list.contains(c));
            let changed = matches!((side.present, now), (Some(a), Some(b)) if a != b);
            side.present = now;
            if changed {
                side.reset();
            }
            changed
        };
        let input = moved(&mut n.input, &n.devices.input, &names.0);
        let output = moved(&mut n.output, &n.devices.output, &names.1);
        if (input || output)
            && let Some(h) = &n.handle
        {
            h.reopen(&n.devices, input, output);
        }
        if input || output {
            cx.notify();
        }
        if n.device_names != names || n.camera_names != cameras {
            n.device_names = names;
            n.camera_names = cameras;
            cx.notify();
        }
    }

    /// The settings changed: a new device choice applies to the running call.
    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        let Some(store) = cx.try_global::<SettingsStore>() else {
            return;
        };
        let devices = CallDevices::from_settings(&store.current().calls);
        if devices.openh264 != self.openh264 {
            self.openh264 = devices.openh264;
            // Turned on: fetch Cisco's library now. Turned off: calls stop
            // using it at the next join; the file goes at the next startup so
            // a call in progress keeps its codec.
            match self.rt.as_ref() {
                Some(rt) => crate::video_codecs::apply(devices.openh264, false, rt),
                None => crate::log::warn("no runtime: the OpenH264 change is not applied"),
            }
        }
        self.use_devices(devices, cx);
    }

    /// Switches the running call to `devices`, reopening what changed.
    fn use_devices(&mut self, devices: CallDevices, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_mut() else {
            return;
        };
        // A running (or starting) camera is replaced; otherwise the choice is
        // read when it starts.
        if n.devices.camera != devices.camera {
            n.devices.camera = devices.camera.clone();
            if matches!(n.camera, Video::Starting | Video::On)
                && let Some(h) = &n.handle
            {
                h.set_video(VideoKind::Camera, true, &n.devices);
            }
            cx.notify();
        }
        let input = n.devices.input != devices.input;
        let output = n.devices.output != devices.output;
        if !input && !output {
            return;
        }
        n.devices = devices;
        // A new choice: a fresh budget, and its presence is learned anew.
        if input {
            n.input = Side::default();
        }
        if output {
            n.output = Side::default();
        }
        if let Some(h) = &n.handle {
            h.reopen(&n.devices, input, output);
        }
        if n.devices.input.is_some() || n.devices.output.is_some() {
            self.list_devices(cx);
        }
        cx.notify();
    }

    /// Lists the connected devices off the main thread and shows them in the
    /// picker.
    fn list_devices(&mut self, cx: &mut Context<Self>) {
        let (Some(engine), Some(id)) = (self.engine.clone(), self.native.as_ref().map(|n| n.id))
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let (names, cameras) = cx
                .background_spawn(async move { (engine.device_names(), engine.camera_names()) })
                .await;
            this.update(cx, |m, cx| {
                if m.native.as_ref().is_some_and(|n| n.id == id) {
                    m.devices_listed(names, cameras, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens or closes one of the call bar's device lists
    /// (`CallBarEvent::ToggleDevices`).
    pub fn toggle_devices(panel: DevicePanel, cx: &mut App) {
        Self::native_action(cx, |m, cx| {
            let Some(n) = m.native.as_mut() else {
                return;
            };
            n.menu_open = (n.menu_open != Some(panel)).then_some(panel);
            if n.menu_open.is_some() {
                m.list_devices(cx);
            }
        });
    }

    /// Closes the device picker without a pick (`CallBarEvent::CloseDevices`).
    pub fn close_devices(cx: &mut App) {
        Self::native_action(cx, |m, _| {
            if let Some(n) = m.native.as_mut() {
                n.menu_open = None;
            }
        });
    }

    /// The picker chose a microphone (`None`: the system default).
    pub fn pick_input(device: Option<SharedString>, cx: &mut App) {
        Self::pick(cx, "input_device", device, |d, v| d.input = v);
    }

    /// The picker chose a speaker (`None`: the system default).
    pub fn pick_output(device: Option<SharedString>, cx: &mut App) {
        Self::pick(cx, "output_device", device, |d, v| d.output = v);
    }

    /// The picker chose a camera (`None`: the system default).
    pub fn pick_camera(device: Option<SharedString>, cx: &mut App) {
        Self::pick(cx, "camera", device, |d, v| d.camera = v);
    }

    /// Saves the choice as `calls.<key>`, closes the picker and applies it
    /// at once (the store's reload then finds nothing new to do).
    fn pick(
        cx: &mut App,
        key: &str,
        device: Option<SharedString>,
        set: impl FnOnce(&mut CallDevices, Option<String>),
    ) {
        let value = device.map(|d| d.to_string());
        let json = serde_json::to_string(&value).unwrap_or_else(|_| "null".into());
        let path = crate::app_state::settings_path(cx);
        if let Err(e) = settings::edit_file(&path, &["calls", key], &json) {
            crate::log::error(&format!("settings: cannot write calls.{key}: {e}"));
        }
        Self::native_action(cx, |m, cx| {
            let Some(n) = m.native.as_mut() else {
                return;
            };
            n.menu_open = None;
            let mut devices = n.devices.clone();
            set(&mut devices, value);
            m.use_devices(devices, cx);
        });
    }

    /// Notes that native call `id`'s live_call is in the state now.
    fn mark_live_call_seen(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_ref().filter(|n| n.id == id) else {
            return;
        };
        let seen = self.live_call_started(&n.key, cx).is_some();
        if let Some(n) = self.native.as_mut() {
            n.seen_live_call |= seen;
        }
    }

    /// When the live_call started, `None` once it is gone.
    fn live_call_started(&self, key: &CallKey, cx: &App) -> Option<i64> {
        self.live_call_meta(key, cx).0
    }

    /// The conversation's name for the call bar.
    /// When the call's live_call started (the bar's elapsed time) and whether
    /// it is a channel's ("#general call"), from the workspace's state.
    fn live_call_meta(&self, key: &CallKey, cx: &App) -> (Option<i64>, bool) {
        let Some(s) = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&key.workspace))
        else {
            return (None, false);
        };
        let state = s.read(cx).state();
        (
            state.live_calls.get(&key.conversation).map(|h| h.started),
            state.conversations.get(&key.conversation).is_some_and(|c| {
                matches!(
                    c.kind,
                    ConversationKind::Channel | ConversationKind::PrivateChannel
                )
            }),
        )
    }

    fn title(&self, key: &CallKey, cx: &App) -> String {
        cx.try_global::<Notifications>()
            .and_then(|h| h.session(&key.workspace))
            .and_then(|s| {
                s.read(cx)
                    .state()
                    .conversations
                    .get(&key.conversation)
                    .map(|c| c.name.to_string())
            })
            .unwrap_or_default()
    }

    /// The workspace and conversation of the call in progress; `None` when idle.
    pub fn call_key(&self, cx: &App) -> Option<CallKey> {
        match &self.native {
            Some(n) => Some(n.key.clone()),
            None => self.controller.as_ref().and_then(|ctl| {
                let st = ctl.read(cx).state();
                (st.phase != CallPhase::Idle)
                    .then(|| st.key.clone())
                    .flatten()
            }),
        }
    }

    /// The running call is the live_call of `c` in `ws` (the call bar shows it,
    /// so the conversation offers no Start or Join).
    /// The call in progress (joining or live), with the name of its
    /// conversation; `None` when idle.
    pub fn active(&self, cx: &App) -> Option<(CallKey, String)> {
        let key = self.call_key(cx)?;
        let title = self.title(&key, cx);
        Some((key, title))
    }

    pub fn in_call_for(&self, ws: &WorkspaceKey, c: &ConversationId, cx: &App) -> bool {
        if let Some(n) = &self.native {
            return n.key.workspace == *ws && n.key.conversation == *c;
        }
        self.controller.as_ref().is_some_and(|ctl| {
            let st = ctl.read(cx).state();
            st.phase != CallPhase::Idle
                && st
                    .key
                    .as_ref()
                    .is_some_and(|k| k.workspace == *ws && k.conversation == *c)
        })
    }

    /// Opens the running call's live_call in the default browser
    /// (`CallBarEvent::OpenInBrowser`); nothing without a call or a URL.
    pub fn open_in_browser(cx: &mut App) {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        let m = h.read(cx);
        let url = match &m.native {
            Some(n) => n.provider.live_call_url(&n.key.conversation),
            None => m
                .current
                .as_ref()
                .and_then(|c| c.provider.live_call_url(&c.key.conversation)),
        };
        if let Some(u) = url {
            cx.open_url(&u);
        }
    }

    /// Toggles the microphone of the running call (`call::ToggleMute`).
    pub fn toggle_mute(cx: &mut App) {
        if Self::native_action(cx, |m, _| {
            if let Some(n) = m.native.as_mut() {
                // A rejoin is muted until the new engine exists: a click
                // before that must not unmute it.
                if n.rejoin.is_some() && n.handle.is_none() {
                    return;
                }
                // The engine confirms with a `Muted` event; show it at once.
                n.muted = !n.muted;
                if let Some(h) = &n.handle {
                    h.mute(n.muted);
                }
            }
        }) {
            return;
        }
        Self::drive(cx, |c, cx| c.toggle_mute(cx));
    }

    /// Raises or lowers this person's hand in the running native call. Does
    /// nothing without gestures, or while a rejoin has no engine yet.
    pub fn toggle_hand(cx: &mut App) {
        Self::native_action(cx, |m, _| {
            if let Some(n) = m.native.as_mut()
                && n.gestures
                && let Some(h) = &n.handle
            {
                n.hand_up = !n.hand_up;
                h.set_hand(n.hand_up);
            }
        });
    }

    /// Sends an emoji reaction (one of [`domain::CALL_REACTIONS`]; anything
    /// else is ignored) in the running native call, and shows it on this
    /// person's own tile: the service does not echo it back.
    pub fn send_reaction(shortcode: &str, cx: &mut App) {
        if !domain::CALL_REACTIONS.contains(&shortcode) {
            return;
        }
        Self::native_action(cx, |m, _| {
            if let Some(n) = m.native.as_mut()
                && n.gestures
                && let Some(h) = &n.handle
            {
                h.send_reaction(shortcode);
                if n.reactions.len() >= MAX_RECENT_REACTIONS {
                    n.reactions.pop_front();
                }
                n.reactions.push_back(CallReaction {
                    attendee_id: String::new(),
                    external_user_id: String::new(),
                    emoji: shortcode.to_owned(),
                    at: std::time::Instant::now(),
                });
            }
        });
    }

    /// Turns the camera of the running call on or off
    /// (`CallBarEvent::ToggleCamera`).
    pub fn toggle_camera(cx: &mut App) {
        Self::native_action(cx, |m, cx| m.toggle_video(VideoKind::Camera, cx));
    }

    /// Starts or stops sharing the screen (`CallBarEvent::ToggleScreen`).
    pub fn toggle_screen(cx: &mut App) {
        Self::native_action(cx, |m, cx| m.toggle_video(VideoKind::Screen, cx));
    }

    /// Off or refused: start the engine's source. On: stop it. Starting:
    /// cancel the pending start, so a stalled start never disables the button.
    fn toggle_video(&mut self, kind: VideoKind, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_mut().filter(|n| n.video_ok) else {
            return;
        };
        let allowed = match kind {
            VideoKind::Camera => n.camera_ok && n.video_cap.can_send(),
            VideoKind::Screen => n.content_cap.can_send(),
        };
        if !allowed {
            return;
        }
        let now = *n.video_mut(kind);
        let on = match now {
            Video::Starting | Video::On => false,
            Video::Off | Video::Refused(_) => true,
        };
        if on && kind == VideoKind::Screen && !n.system_dialog {
            // A share starts from the picker: what to share comes first.
            self.open_share_picker(cx);
            return;
        }
        if kind == VideoKind::Screen {
            if on {
                // The system's dialog does not say what was picked.
                n.share_private = true;
            } else {
                n.share_stopping = n.handle.is_some() && n.films_private();
            }
        }
        n.set_video_pending(kind, on);
        *n.video_mut(kind) = if on { Video::Starting } else { Video::Off };
        if kind == VideoKind::Screen {
            n.share_name =
                (on && n.system_dialog).then(|| components::system_share_name(cx).into());
            // The system's dialog does not say what was picked.
            n.preview_off = n.system_dialog;
        }
        if let Some(h) = &n.handle {
            h.set_video(kind, on, &n.devices);
        }
        cx.notify();
    }

    /// Opens the share picker in the call window (opening the window) and
    /// lists the sources off the main thread.
    fn open_share_picker(&mut self, cx: &mut Context<Self>) {
        let Some(n) = self.native.as_mut() else {
            return;
        };
        n.selecting = None;
        if n.picker.is_none() {
            n.picker = Some(SharePickerModel::loading());
            let id = n.id;
            n._share_list = self.engine.clone().map(|engine| {
                cx.spawn(async move |this, cx| {
                    let sources = cx
                        .background_spawn(async move { engine.share_sources() })
                        .await;
                    let _ = this.update(cx, |m, cx| m.share_sources_listed(id, sources, cx));
                })
            });
        }
        self.open_video_window(cx);
        cx.notify();
    }

    fn share_sources_listed(
        &mut self,
        id: u64,
        sources: Option<(Vec<ShareDisplay>, Vec<ShareWindow>)>,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self
            .native
            .as_mut()
            .filter(|n| n.id == id)
            .and_then(|n| n.picker.as_mut())
        else {
            return;
        };
        match sources {
            Some((displays, windows)) => p.set_sources(displays, windows),
            None => p.set_failed(),
        }
        self.refresh_thumbnails(cx);
        cx.notify();
    }

    /// Takes stills of the current tab's sources now and then every
    /// [`THUMBNAIL_REFRESH`], until the picker closes or the tab changes. A
    /// round that is told to stop finishes the still in hand before the next
    /// round starts.
    fn refresh_thumbnails(&mut self, cx: &mut Context<Self>) {
        let gate = self.thumbnail_gate.clone();
        let (Some(n), Some(engine)) = (self.native.as_mut(), self.engine.clone()) else {
            return;
        };
        n._thumbnails = None;
        let Some(mut sources) = n
            .picker
            .as_ref()
            .filter(|p| p.list == ShareList::Ready && engine.has_share_thumbnails())
            .map(SharePickerModel::tab_sources)
        else {
            return;
        };
        sources.truncate(MAX_THUMBNAILS);
        if sources.is_empty() {
            return;
        }
        let id = n.id;
        let cancel = Arc::new(AtomicBool::new(false));
        let guard = CancelOnDrop(cancel.clone());
        let task = cx.spawn(async move |this, cx| {
            loop {
                let (engine, sources) = (engine.clone(), sources.clone());
                let (gate, cancel) = (gate.clone(), cancel.clone());
                let (done, round) = futures::channel::oneshot::channel();
                // Detached: dropping this loop must not let go of the gate
                // while the system is still taking a still.
                cx.background_spawn(async move {
                    let _one_at_a_time = gate.lock().await;
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    let stills: Vec<_> = engine
                        .share_thumbnails(&sources, &cancel)
                        .await
                        .into_iter()
                        .filter_map(|(source, t)| {
                            components::frame_image(t.width, t.height, t.bgra)
                                .map(|image| (source, image))
                        })
                        .collect();
                    let _ = done.send(stills);
                })
                .detach();
                let Ok(stills) = round.await else {
                    break;
                };
                let shown = this.update(cx, |m, cx| m.thumbnails_taken(id, stills, cx));
                if !matches!(shown, Ok(true)) {
                    break;
                }
                cx.background_executor().timer(THUMBNAIL_REFRESH).await;
            }
        });
        n._thumbnails = Some((guard, task));
    }

    /// Shows the new stills and releases the replaced ones; `false` once the
    /// picker is gone.
    fn thumbnails_taken(
        &mut self,
        id: u64,
        stills: Vec<(ShareSource, Arc<RenderImage>)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(p) = self
            .native
            .as_mut()
            .filter(|n| n.id == id)
            .and_then(|n| n.picker.as_mut())
        else {
            return false;
        };
        for image in p.set_thumbnails(stills) {
            cx.drop_image(image, None);
        }
        cx.notify();
        true
    }

    /// The share picker of the running call, while it is open.
    pub fn share_picker(&self) -> Option<&SharePickerModel> {
        self.native.as_ref().and_then(|n| n.picker.as_ref())
    }

    /// What this person shares (or is starting to), for the pill; `None`
    /// while not sharing.
    pub fn sharing(&self) -> Option<SharedString> {
        let n = self.native.as_ref()?;
        matches!(n.screen, Video::Starting | Video::On)
            .then(|| n.share_name.clone())
            .flatten()
    }

    /// Runs something done in the share picker: tabs, choices and options
    /// change it; Share starts the chosen source; Cancel closes it.
    pub fn share_picker_event(e: SharePickerEvent, cx: &mut App) {
        Self::native_action(cx, |m, cx| m.on_share_picker(e, cx));
    }

    fn on_share_picker(&mut self, e: SharePickerEvent, cx: &mut Context<Self>) {
        let films_parla = self
            .engine
            .as_ref()
            .is_some_and(|e| e.display_share_shows_parla());
        let Some(n) = self.native.as_mut() else {
            return;
        };
        match e {
            SharePickerEvent::Cancel => n.close_picker(cx),
            SharePickerEvent::Share => {
                let Some(p) = n.picker.as_ref() else {
                    return;
                };
                let Some(choice) = p.choice() else {
                    return;
                };
                if let Some(display) = p.region_display() {
                    let rect = ShareRect {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    };
                    let name = p.source_name(ShareSource::Region { display, rect }, cx);
                    n.close_picker(cx);
                    n.region_opts = (choice.show_cursor, choice.hide_own);
                    n.share_name = Some(name.into());
                    n.selecting = Some((display, None));
                    self.sync_region(cx);
                    cx.notify();
                    return;
                }
                let name: SharedString = p.source_name(choice.source, cx).into();
                n.close_picker(cx);
                if !n.video_ok || !n.content_cap.can_send() {
                    return;
                }
                n.replace_share(
                    choice.hide_own && !matches!(choice.source, ShareSource::Window(_)),
                );
                n.set_video_pending(VideoKind::Screen, true);
                n.screen = Video::Starting;
                n.share_name = Some(name);
                n.preview_off = !matches!(choice.source, ShareSource::Window(_))
                    && (!choice.hide_own || films_parla);
                if let Some(h) = &n.handle {
                    h.share_screen(choice);
                }
            }
            e => {
                let changed = n.picker.as_mut().is_some_and(|p| p.apply(e));
                if changed && matches!(e, SharePickerEvent::Tab(_)) {
                    self.refresh_thumbnails(cx);
                }
            }
        }
        cx.notify();
    }

    /// The region being selected (display, rect being changed), while the
    /// overlay is open.
    pub fn region_selection(&self) -> Option<(u32, Option<ShareRect>)> {
        self.native.as_ref().and_then(|n| n.selecting)
    }

    /// The region this person shares (or is starting to).
    pub fn region_sharing(&self) -> Option<(u32, ShareRect)> {
        self.native.as_ref().and_then(|n| n.region)
    }

    /// Takes the region windows' requests instead of opening windows (tests).
    pub fn set_region_hook(&mut self, hook: Option<RegionHook>) {
        self.region_hook = hook;
    }

    /// The pill's Change region: the overlay again, seeded with the current
    /// rect.
    pub fn change_region(cx: &mut App) {
        Self::native_action(cx, |m, _| {
            if let Some(n) = m.native.as_mut()
                && let Some((display, rect)) = n.region
            {
                n.selecting = Some((display, Some(rect)));
            }
        });
    }

    /// The overlay's answer: Confirm starts (or moves) the share, Cancel
    /// leaves without changing what is shared.
    pub fn region_event(e: RegionOverlayEvent, cx: &mut App) {
        Self::native_action(cx, |m, _| m.on_region(e));
    }

    fn on_region(&mut self, e: RegionOverlayEvent) {
        let films_parla = self
            .engine
            .as_ref()
            .is_some_and(|e| e.display_share_shows_parla());
        let Some(n) = self.native.as_mut() else {
            return;
        };
        let Some((display, _)) = n.selecting.take() else {
            return;
        };
        match e {
            RegionOverlayEvent::Cancel => {
                if n.region.is_none() {
                    n.share_name = None;
                }
            }
            RegionOverlayEvent::Confirm(rect) => {
                if !n.video_ok || !n.content_cap.can_send() {
                    return;
                }
                let choice = ShareChoice {
                    source: ShareSource::Region { display, rect },
                    show_cursor: n.region_opts.0,
                    hide_own: n.region_opts.1,
                };
                n.replace_share(choice.hide_own);
                n.set_video_pending(VideoKind::Screen, true);
                n.screen = Video::Starting;
                n.region = Some((display, rect));
                n.preview_off = !n.region_opts.1 || films_parla;
                if let Some(h) = &n.handle {
                    h.share_screen(choice);
                }
            }
        }
    }

    /// Brings the region windows and the notifications in line with the call:
    /// the overlay exists while a region is selected, the border while one is
    /// shared, and notifications are neutral while a share may film them. Runs
    /// after every change; opens and closes only when the wanted state differs.
    fn sync_region(&mut self, cx: &mut Context<Self>) {
        self.sync_private(cx);
        let (overlay, border) = match self.native.as_mut() {
            Some(n) => {
                if !matches!(n.screen, Video::Starting | Video::On) {
                    // The share is over: so is a Change region in progress,
                    // or its Confirm would start a share nobody asked for.
                    if n.region.is_some() {
                        n.selecting = None;
                    }
                    n.region = None;
                }
                (n.selecting, n.region)
            }
            None => (None, None),
        };
        if self.overlay_shown != overlay {
            self.region_epochs.bump(false);
            if self.overlay_shown.take().is_some() {
                self.close_region_window(false, cx);
            }
            if let Some((display, rect)) = overlay {
                self.overlay_shown = overlay;
                self.open_overlay(display, rect, cx);
            }
        }
        if self.border_shown != border {
            self.region_epochs.bump(true);
            if self.border_shown.take().is_some() {
                self.close_region_window(true, cx);
            }
            if let Some((display, rect)) = border {
                self.border_shown = border;
                self.open_border(display, rect, cx);
            }
        }
    }

    fn close_region_window(&mut self, border: bool, cx: &mut Context<Self>) {
        if let Some(hook) = &self.region_hook {
            hook(if border {
                RegionRequest::CloseBorder
            } else {
                RegionRequest::CloseOverlay
            });
            return;
        }
        let slot = if border {
            &mut self.border_window
        } else {
            &mut self.overlay_window
        };
        if let Some(h) = slot.take() {
            // The press that closes the overlay runs inside its own update.
            cx.defer(move |cx| {
                let _ = h.update(cx, |_, window, _| window.remove_window());
            });
        }
    }

    /// Opens the selection overlay: a borderless, transparent, always-on-top
    /// window over the whole display, display-local bounds, focused.
    fn open_overlay(&mut self, display: u32, rect: Option<ShareRect>, cx: &mut Context<Self>) {
        if let Some(hook) = &self.region_hook {
            hook(RegionRequest::OpenOverlay { display, rect });
            return;
        }
        let Some(d) = cx.find_display(gpui::DisplayId::new(u64::from(display))) else {
            crate::log::warn("region overlay: the display is gone");
            if let Some(n) = self.native.as_mut() {
                n.selecting = None;
            }
            self.overlay_shown = None;
            return;
        };
        let size = d.bounds().size;
        let points = (
            f32::from(size.width).round() as u32,
            f32::from(size.height).round() as u32,
        );
        let options = crate::window_options::region_overlay(
            Bounds::new(gpui::point(gpui::px(0.0), gpui::px(0.0)), size),
            d.id(),
        );
        let epoch = self.region_epochs.current(false);
        let this = cx.weak_entity();
        components::open_window::open_then(
            cx,
            options,
            move |_, cx| {
                let view = cx.new(|cx| components::RegionOverlay::new(points, rect, cx));
                cx.subscribe(&view, |_, e: &RegionOverlayEvent, cx| {
                    CallManager::region_event(*e, cx)
                })
                .detach();
                view
            },
            move |opened, cx| {
                let _ = this.update(cx, |m, cx| {
                    m.region_window_opened(opened.map(Into::into), epoch, false, cx)
                });
            },
        );
    }

    /// Opens the border: a click-through window just outside the region,
    /// left out of the capture.
    fn open_border(&mut self, display: u32, rect: ShareRect, cx: &mut Context<Self>) {
        if let Some(hook) = &self.region_hook {
            hook(RegionRequest::OpenBorder { display, rect });
            return;
        }
        let Some(d) = cx.find_display(gpui::DisplayId::new(u64::from(display))) else {
            return;
        };
        let display_size = d.bounds().size;
        let frame = calls::video::capture::RegionRect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
        .border_frame(
            themes::metrics::SPACE_1.as_f32() as u32,
            (
                f32::from(display_size.width).round() as u32,
                f32::from(display_size.height).round() as u32,
            ),
        );
        // Display-local, like the rect: GPUI places a window relative to
        // its `display_id`.
        let bounds = Bounds::new(
            gpui::point(gpui::px(frame.x as f32), gpui::px(frame.y as f32)),
            size(gpui::px(frame.width as f32), gpui::px(frame.height as f32)),
        );
        let options = crate::window_options::region_border(bounds, d.id());
        let epoch = self.region_epochs.current(true);
        let this = cx.weak_entity();
        components::open_window::open_then(
            cx,
            options,
            |_, cx| cx.new(|_| crate::region_border::RegionBorder),
            move |opened, cx| {
                let _ = this.update(cx, |m, cx| {
                    m.region_window_opened(opened.map(Into::into), epoch, true, cx)
                });
            },
        );
    }

    fn region_window_opened(
        &mut self,
        opened: Option<gpui::AnyWindowHandle>,
        epoch: u32,
        border: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(h) = opened else {
            crate::log::warn("region window could not open");
            return;
        };
        if !self.region_epochs.adopts(border, epoch) {
            let _ = h.update(cx, |_, window, _| window.remove_window());
            return;
        }
        // The windows are pop-ups, already above the menu bar and the Dock
        // (NSPopUpWindowLevel); a floating level would put them under both.
        let _ = h.update(cx, |view, window, cx| {
            crate::platform::set_window_frameless(window);
            if border {
                crate::platform::set_window_click_through(window);
            } else if let Ok(v) = view.downcast::<components::RegionOverlay>() {
                v.update(cx, |ov, cx| ov.focus(window, cx));
                window.activate_window();
            }
        });
        let slot = if border {
            &mut self.border_window
        } else {
            &mut self.overlay_window
        };
        if let Some(old) = slot.replace(h) {
            let _ = old.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// The running call's frame slots (none without video).
    pub fn frames(&self) -> Option<Arc<VideoFrames>> {
        self.native
            .as_ref()
            .filter(|n| n.video_ok)
            .and_then(|n| n.frames.clone())
    }

    /// Whether the video stage has nothing to show (the call window says so
    /// instead of an empty grid): no video engine, or nobody in the call and
    /// no stream.
    pub fn video_stage_empty(&self) -> bool {
        let Some(n) = self.native.as_ref().filter(|n| n.video_ok) else {
            return true;
        };
        let camera = matches!(n.camera, Video::Starting | Video::On);
        let sharing = matches!(n.screen, Video::Starting | Video::On);
        n.people.is_empty() && n.streams.is_empty() && !camera && !sharing
    }

    /// The mini window has nobody to show (it shows the speaker's initials
    /// instead).
    pub fn mini_stage_empty(&self, cx: &App) -> bool {
        self.video_stage_empty() || self.video_stage(cx).speaker_only().is_empty()
    }

    /// The video stage's tiles: everyone in the call (a camera while it
    /// streams, else their avatar; named from the workspace's members, with
    /// the speaking ring and the mute), the self view last (always, with this
    /// user's avatar while the camera is off), and the first shared screen.
    pub fn video_stage(&self, cx: &App) -> VideoStageModel {
        if self.video_stage_empty() {
            return VideoStageModel::default();
        }
        let Some(n) = self.native.as_ref() else {
            return VideoStageModel::default();
        };
        let session = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&n.key.workspace));
        let state = session.as_ref().map(|s| s.read(cx).state());
        let me = state.and_then(|s| s.self_user.as_ref());
        let l = i18n::gpui::localizer(cx);
        let member = |user: &str| {
            state
                .and_then(|s| attendee_member(n.provider.as_ref(), &s.members, user))
                .map(|(_, m)| m)
        };
        let name = |user: &str| {
            member(user)
                .and_then(components::sidebar::best_name)
                .map(|n| n.to_string())
                .unwrap_or_else(|| t!(l, "call-person-unknown").into_owned())
        };
        let avatar = |user: &str| {
            member(user)
                .and_then(|m| m.avatar_for(themes::metrics::LAYOUT_AVATAR_LG.as_f32()))
                .cloned()
        };
        // The stream list may not say who an attendee is; the roster does.
        let person = |stream: &RemoteVideo| -> String {
            if stream.external_user_id.is_empty() {
                n.people
                    .iter()
                    .find(|p| p.attendee_id == stream.key.user)
                    .map(|p| p.external_user_id.clone())
                    .unwrap_or_default()
            } else {
                stream.external_user_id.clone()
            }
        };
        let tile = |stream: &RemoteVideo| VideoTileModel {
            id: tile_id(&stream.key),
            name: name(&person(stream)).into(),
            speaking: n.speaking.iter().any(|s| s == &stream.key.user),
            own: false,
            // The roster says who is muted; a shared screen has no mute.
            muted: stream.key.kind == VideoKind::Camera
                && n.people
                    .iter()
                    .any(|p| p.attendee_id == stream.key.user && p.muted),
            camera: true,
            avatar: None,
            face_name: None,
        };
        let is_me = |p: &Participant| {
            attendee_is_me(
                n,
                state.map(|s| &s.members),
                me,
                &p.attendee_id,
                &p.external_user_id,
            )
        };
        let camera_stream = |attendee: &str| {
            n.streams
                .iter()
                .find(|s| s.key.kind == VideoKind::Camera && s.key.user == attendee)
        };
        let mut cameras: Vec<VideoTileModel> = Vec::new();
        for p in n.people.iter().filter(|p| !is_me(p)) {
            let speaking = n.speaking.contains(&p.attendee_id);
            cameras.push(match camera_stream(&p.attendee_id) {
                Some(stream) => VideoTileModel {
                    name: name(&p.external_user_id).into(),
                    speaking,
                    muted: p.muted,
                    ..tile(stream)
                },
                None => VideoTileModel {
                    id: format!("avatar:{}", p.attendee_id).into(),
                    name: name(&p.external_user_id).into(),
                    speaking,
                    own: false,
                    muted: p.muted,
                    camera: false,
                    avatar: avatar(&p.external_user_id),
                    face_name: None,
                },
            });
        }
        // Streams of people the roster does not list (yet) still show.
        cameras.extend(
            n.streams
                .iter()
                .filter(|s| {
                    s.key.kind == VideoKind::Camera
                        && !n.people.iter().any(|p| p.attendee_id == s.key.user)
                })
                .map(tile),
        );
        // The self view rings when this user speaks: attendee ids are what
        // the call reports, user ids are what the workspace knows.
        let own_attendee = Some(n.own_attendee.clone()).filter(|a| !a.is_empty());
        cameras.push(VideoTileModel {
            id: OWN_TILE.into(),
            name: t!(l, "call-video-you").into_owned().into(),
            speaking: own_attendee.is_some_and(|a| n.speaking.contains(&a)),
            own: true,
            muted: n.muted,
            camera: matches!(n.camera, Video::Starting | Video::On),
            avatar: me.and_then(|me| avatar(&me.0)),
            // The avatar's initials come from the real name, not "You".
            face_name: me
                .and_then(|me| member(&me.0))
                .and_then(components::sidebar::best_name)
                .map(|n| n.to_string().into()),
        });
        let screen = n
            .streams
            .iter()
            .find(|s| s.key.kind == VideoKind::Screen)
            .map(tile)
            // Nobody else shares: what this person shares, as they see it.
            .or_else(|| {
                matches!(n.screen, Video::Starting | Video::On).then(|| VideoTileModel {
                    id: OWN_SCREEN_TILE.into(),
                    name: n.share_name.clone().unwrap_or_default(),
                    speaking: false,
                    own: true,
                    muted: false,
                    camera: !n.preview_off,
                    avatar: None,
                    face_name: None,
                })
            });
        // The focus as a tile id: the attendee's camera or avatar tile.
        let focus = n.focus.as_ref().and_then(|a| {
            cameras
                .iter()
                .find(|t| tile_attendee(&t.id).is_some_and(|u| u == a.as_str()) && !t.own)
                .map(|t| t.id.clone())
        });
        VideoStageModel {
            cameras,
            screen,
            fill: false,
            focus,
            mode: self.stage_layout,
        }
    }

    /// What the stage's tiles show of hands and reactions at `now`, for the
    /// tiles of `model`: the tile ids with a hand up (this person's included)
    /// and the newest reaction still on screen per tile, with the time until
    /// the first of them leaves ([`REACTION_SHOWN`] after it arrived). The
    /// view arms one timer for that time, so nothing else expires them.
    pub fn stage_gestures(
        &self,
        model: &VideoStageModel,
        now: std::time::Instant,
        cx: &App,
    ) -> StageGestures {
        let mut out = StageGestures::default();
        let Some(n) = self.native.as_ref().filter(|n| n.gestures) else {
            return out;
        };
        let session = cx
            .try_global::<Notifications>()
            .and_then(|h| h.session(&n.key.workspace));
        let state = session.as_ref().map(|s| s.read(cx).state());
        let me = state.and_then(|s| s.self_user.as_ref());
        let is_me = |attendee: &str| {
            let external = n
                .people
                .iter()
                .find(|p| p.attendee_id == attendee)
                .map_or("", |p| p.external_user_id.as_str());
            attendee_is_me(n, state.map(|s| &s.members), me, attendee, external)
        };
        let tile_of = |attendee: &str| -> Option<SharedString> {
            // An empty attendee is this person's own reaction (sent here).
            if attendee.is_empty() || is_me(attendee) {
                return Some(OWN_TILE.into());
            }
            model
                .cameras
                .iter()
                .find(|t| !t.own && tile_attendee(&t.id) == Some(attendee))
                .map(|t| t.id.clone())
        };
        if n.hand_up {
            out.hands.push(OWN_TILE.into());
        }
        for a in &n.hands {
            if let Some(id) = tile_of(a)
                && !out.hands.contains(&id)
            {
                out.hands.push(id);
            }
        }
        for r in &n.reactions {
            let left = REACTION_SHOWN.saturating_sub(now.saturating_duration_since(r.at));
            if left.is_zero() {
                continue;
            }
            out.next_expiry = Some(out.next_expiry.map_or(left, |w| w.min(left)));
            if let Some(id) = tile_of(&r.attendee_id) {
                // Oldest first: a newer reaction replaces the tile's.
                out.reactions.retain(|(t, _)| *t != id);
                out.reactions.push((id, r.emoji.clone().into()));
            }
        }
        out
    }

    /// The layout of the call window's cameras.
    pub fn stage_layout(&self) -> components::StageLayout {
        self.stage_layout
    }

    /// The frame slot a stage tile reads.
    pub fn tile_key(&self, id: &SharedString) -> Option<TileKey> {
        if id.as_ref() == OWN_TILE {
            return Some(TileKey::own());
        }
        if id.as_ref() == OWN_SCREEN_TILE {
            return Some(TileKey::own_screen());
        }
        let (prefix, user) = id.split_once(':')?;
        let kind = match prefix {
            "camera" => VideoKind::Camera,
            "screen" => VideoKind::Screen,
            _ => return None,
        };
        Some(TileKey::new(user, kind))
    }

    /// Whether the video window of a native call is open.
    pub fn video_window_open(&self) -> bool {
        self.video_window_open
    }

    /// Where the call's video is shown now.
    pub fn video_place(&self) -> VideoPlace {
        if self.video_window_open {
            VideoPlace::Window
        } else if self.mini_window_open {
            VideoPlace::Mini
        } else {
            VideoPlace::Closed
        }
    }

    /// With no window to show it, no tile stays wanted: the video threads
    /// convert nothing. Deferred, so a stage that moves from one window to the
    /// other keeps its tiles.
    fn rest_video(&self, cx: &mut Context<Self>) {
        cx.defer(|cx| {
            let Some(h) = cx.try_global::<CallManagerHandle>() else {
                return;
            };
            let m = h.0.read(cx);
            if m.video_place() != VideoPlace::Closed {
                return;
            }
            if let Some(frames) = m.frames() {
                for key in frames.visible() {
                    frames.set_visible(&key, false);
                }
            }
        });
    }

    /// The call window floats above other apps (Keep on top).
    pub fn keep_on_top(&self) -> bool {
        self.keep_on_top
    }

    /// Whether the mini call window is open.
    pub fn mini_window_open(&self) -> bool {
        self.mini_window_open
    }

    /// The mini call window, for tests.
    pub fn mini_window(&self) -> Option<WindowHandle<crate::call_mini_window::CallMiniWindow>> {
        self.mini_window
    }

    /// Takes the window level requests instead of the platform (tests).
    pub fn set_window_level_hook(&mut self, hook: Option<LevelHook>) {
        self.level_hook = hook;
    }

    /// Floats `window` above other apps or returns it to the normal level.
    fn set_level(&self, window: gpui::AnyWindowHandle, on_top: bool, cx: &mut App) {
        if let Some(hook) = &self.level_hook {
            hook(window.window_id(), on_top);
            return;
        }
        let _ = window.update(cx, |_, window, _| {
            crate::platform::set_window_on_top(window, on_top)
        });
    }

    /// The call window of a native call, for tests and the root view.
    pub fn video_window(&self) -> Option<WindowHandle<crate::call_window::CallWindow>> {
        self.video_window
    }

    /// The bar model the call window shows: its control row (larger controls,
    /// no title), without the button that opens this window.
    pub fn call_window_model(&self, cx: &App) -> Option<CallBarModel> {
        let mut m = self.bar_model(cx)?;
        m.show_window = false;
        m.in_window = true;
        Some(m)
    }

    /// Opens the call window of a native call, or raises the one open; nothing
    /// without a native call that carries video.
    fn open_video_window(&mut self, cx: &mut Context<Self>) {
        // The call window replaces the mini window (its Expand).
        self.close_mini_window(cx);
        if let Some(h) = self.video_window {
            if raise_window(h.into(), cx) {
                cx.activate(true);
                return;
            }
            self.video_window = None;
            self.video_window_open = false;
        } else if self.video_window_open {
            // Already opening: a second request would orphan a window.
            return;
        }
        let Some(n) = self.native.as_ref().filter(|n| n.video_ok) else {
            return;
        };
        let title = window_title(cx, &self.title(&n.key, cx));
        let workspace = n.key.workspace.clone();
        let bounds = Bounds::centered(
            None,
            size(
                themes::metrics::LAYOUT_CALL_WINDOW_WIDTH,
                themes::metrics::LAYOUT_CALL_WINDOW_HEIGHT,
            ),
            cx,
        );
        // Set before the window builds its views: they sync once the manager
        // notifies them, and a failed open puts it back.
        self.video_window_open = true;
        let epoch = self.video_epoch;
        let this = cx.weak_entity();
        components::open_window::open_then(
            cx,
            crate::window_options::call(bounds),
            move |window, cx| {
                window.set_window_title(&title);
                let id = window.window_handle().window_id();
                crate::call_window::CallWindow::new(id, &workspace, cx)
            },
            move |opened, cx| {
                let _ = this.update(cx, |m, cx| m.video_window_opened(opened, epoch, cx));
            },
        );
    }

    /// The call window exists (`None`: it could not open).
    fn video_window_opened(
        &mut self,
        opened: Option<gpui::WindowHandle<crate::call_window::CallWindow>>,
        epoch: u32,
        cx: &mut Context<Self>,
    ) {
        let current = epoch == self.video_epoch;
        let Some(handle) = opened else {
            if current {
                self.video_window_open = false;
                self.rest_video(cx);
            }
            crate::log::warn("call window could not open");
            return;
        };
        if !current || !self.video_window_open {
            // Closed while it opened.
            let _ = gpui::AnyWindowHandle::from(handle)
                .update(cx, |_, window, _| window.remove_window());
            return;
        }
        self.video_window = Some(handle);
        if self.keep_on_top {
            self.set_level(handle.into(), true, cx);
        }
        if let Ok(view) = handle.entity(cx) {
            cx.observe_release(&view, |m: &mut Self, _view, cx| {
                m.video_window = None;
                m.video_window_open = false;
                m.rest_video(cx);
                cx.notify();
            })
            .detach();
        }
        cx.activate(true);
        cx.notify();
    }

    /// Closes the video window (the call ended, or the action toggled it).
    /// The removal is deferred: the action may run inside the call window's
    /// own update, where removing it now fails and would leave a blank window
    /// behind with its handle already cleared.
    fn close_video_window(&mut self, cx: &mut Context<Self>) {
        if self.video_window.is_none() && !self.video_window_open {
            return;
        }
        self.video_window_open = false;
        self.video_epoch = self.video_epoch.wrapping_add(1);
        self.rest_video(cx);
        cx.defer(|cx| {
            let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
                return;
            };
            h.update(cx, |m, cx| m.remove_video_window(cx));
        });
        cx.notify();
    }

    /// Removes the window once the update has finished; the handle is cleared
    /// only when it is really gone.
    fn remove_video_window(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.video_window.take() else {
            return;
        };
        let removed = gpui::AnyWindowHandle::from(h)
            .update(cx, |_, window, _| window.remove_window())
            .is_ok();
        if !removed && cx.windows().iter().any(|w| w.window_id() == h.window_id()) {
            // Still there (the removal did not happen): keep it so a later
            // close can try again instead of orphaning it.
            self.video_window = Some(h);
            self.video_window_open = true;
            cx.notify();
            return;
        }
        self.video_window_open = false;
        cx.notify();
    }

    /// Opens the mini call window in the bottom right corner of the screen,
    /// floating above other apps, in place of the call window; raises the one
    /// open. Nothing without a native call.
    fn open_mini_window(&mut self, cx: &mut Context<Self>) {
        if let Some(h) = self.mini_window {
            if raise_window(h.into(), cx) {
                return;
            }
            self.mini_window = None;
            self.mini_window_open = false;
        } else if self.mini_window_open {
            // Already opening: a second request would orphan a window.
            return;
        }
        let Some(n) = self.native.as_ref() else {
            return;
        };
        let title = window_title(cx, &self.title(&n.key, cx));
        let size = size(
            themes::metrics::LAYOUT_CALL_MINI_WIDTH,
            themes::metrics::LAYOUT_CALL_MINI_HEIGHT,
        );
        let margin = themes::metrics::SPACE_8;
        let bounds = match cx.primary_display() {
            Some(d) => {
                let area = d.visible_bounds();
                Bounds::new(
                    gpui::point(
                        area.right() - size.width - margin,
                        area.bottom() - size.height - margin,
                    ),
                    size,
                )
            }
            None => Bounds::centered(None, size, cx),
        };
        self.close_video_window(cx);
        // Set before the window builds its views, like the call window.
        self.mini_window_open = true;
        let epoch = self.mini_epoch;
        let this = cx.weak_entity();
        components::open_window::open_then(
            cx,
            crate::window_options::call_mini(bounds),
            move |window, cx| {
                window.set_window_title(&title);
                crate::call_mini_window::CallMiniWindow::new(cx)
            },
            move |opened, cx| {
                let _ = this.update(cx, |m, cx| m.mini_window_opened(opened, epoch, cx));
            },
        );
    }

    /// The mini window exists (`None`: it could not open).
    fn mini_window_opened(
        &mut self,
        opened: Option<gpui::WindowHandle<crate::call_mini_window::CallMiniWindow>>,
        epoch: u32,
        cx: &mut Context<Self>,
    ) {
        let current = epoch == self.mini_epoch;
        let Some(handle) = opened else {
            if current {
                self.mini_window_open = false;
                self.rest_video(cx);
            }
            crate::log::warn("mini call window could not open");
            cx.notify();
            return;
        };
        if !current || !self.mini_window_open {
            // Closed while it opened.
            let _ = gpui::AnyWindowHandle::from(handle)
                .update(cx, |_, window, _| window.remove_window());
            return;
        }
        self.mini_window = Some(handle);
        self.set_level(handle.into(), true, cx);
        if let Ok(view) = handle.entity(cx) {
            cx.observe_release(&view, |m: &mut Self, _view, cx| {
                m.mini_window = None;
                m.mini_window_open = false;
                m.rest_video(cx);
                cx.notify();
            })
            .detach();
        }
        cx.notify();
    }

    /// Closes the mini window; deferred like the call window's removal (the
    /// press that closes it may run inside the mini window's own update).
    fn close_mini_window(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.mini_window.take() else {
            // Still opening: the window closes when it appears.
            if self.mini_window_open {
                self.mini_window_open = false;
                self.mini_epoch = self.mini_epoch.wrapping_add(1);
                cx.notify();
            }
            return;
        };
        self.mini_window_open = false;
        self.mini_epoch = self.mini_epoch.wrapping_add(1);
        self.rest_video(cx);
        cx.defer(move |cx| {
            let _ =
                gpui::AnyWindowHandle::from(h).update(cx, |_, window, _| window.remove_window());
        });
        cx.notify();
    }

    /// Floats the call window above other apps, or stops
    /// (`call::ToggleKeepOnTop`, the call window's Keep on top). The choice
    /// lasts for the app session.
    pub fn toggle_keep_on_top(cx: &mut App) {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        h.update(cx, |m, cx| {
            m.keep_on_top = !m.keep_on_top;
            if let Some(w) = m.video_window {
                m.set_level(w.into(), m.keep_on_top, cx);
            }
            cx.notify();
        });
    }

    /// Switches the call window between the speaker view and the grid
    /// (`call::ToggleStageLayout`). The choice lasts for the app session.
    pub fn toggle_stage_layout(cx: &mut App) {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        h.update(cx, |m, cx| {
            m.stage_layout = m.stage_layout.toggled();
            cx.notify();
        });
    }

    /// Swaps the call window for the mini window (`call::ShowMiniWindow`).
    pub fn show_mini_window(cx: &mut App) {
        Self::native_action(cx, |m, cx| m.open_mini_window(cx));
    }

    /// Opens or closes the call window (`call::ToggleVideoWindow`).
    pub fn toggle_video_window(cx: &mut App) {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        h.update(cx, |m, cx| {
            if m.video_window_open {
                m.close_video_window(cx);
            } else {
                m.open_video_window(cx);
            }
        });
    }

    /// Leaves the running call (`call::Leave`).
    pub fn leave(cx: &mut App) {
        if Self::native_action(cx, |m, cx| m.end_native(cx)) {
            return;
        }
        Self::drive(cx, |c, cx| c.leave(cx));
    }

    /// Runs `f` on the manager when a native call is running.
    fn native_action(cx: &mut App, f: impl FnOnce(&mut Self, &mut Context<Self>)) -> bool {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return false;
        };
        h.update(cx, |m, cx| {
            if m.native.is_none() {
                return false;
            }
            f(m, cx);
            m.sync_region(cx);
            cx.notify();
            true
        })
    }

    /// Raises the call window (`call::ShowWindow`): a native call's video
    /// window, or the provider's window for a call joined there.
    pub fn show_window(cx: &mut App) {
        if Self::native_action(cx, |m, cx| m.open_video_window(cx)) {
            return;
        }
        Self::drive(cx, |c, cx| c.show(cx));
    }

    /// The running call and its microphone, for the call's Dock icon.
    pub fn dock_call(&self, cx: &App) -> Option<(CallKey, MediaState)> {
        let key = self.call_key(cx)?;
        let mic = match (&self.native, &self.controller) {
            (Some(n), _) if n.muted => MediaState::Muted,
            (Some(_), _) => MediaState::Active,
            (None, Some(ctl)) => media(ctl.read(cx).state().mic),
            (None, None) => MediaState::Unavailable,
        };
        Some((key, mic))
    }

    /// Brings the window the call is in forward, for the call's Dock icon: the
    /// mini window when the call is there, else what [`Self::show_window`]
    /// shows. An audio call has no window of its own, so the main window comes.
    pub fn show_call(cx: &mut App) {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        let m = h.read(cx);
        let mini = m.mini_window_open;
        let audio_only = m.native.as_ref().is_some_and(|n| !n.video_ok);
        if mini {
            Self::show_mini_window(cx);
        } else if audio_only {
            crate::tray::show_window(cx);
        } else {
            Self::show_window(cx);
        }
    }

    /// Runs an event of a call bar (the main window's or the call window's).
    pub fn bar_event(e: components::CallBarEvent, cx: &mut App) {
        use components::CallBarEvent as E;
        match e {
            E::ToggleMute => Self::toggle_mute(cx),
            E::Leave => Self::leave(cx),
            E::ShowWindow => Self::show_window(cx),
            E::OpenInBrowser => Self::open_in_browser(cx),
            E::ToggleDevices(panel) => Self::toggle_devices(panel, cx),
            E::PickCamera(d) => Self::pick_camera(d, cx),
            E::CloseDevices => Self::close_devices(cx),
            E::PickInput(d) => Self::pick_input(d, cx),
            E::PickOutput(d) => Self::pick_output(d, cx),
            E::ToggleCamera => Self::toggle_camera(cx),
            E::ToggleScreen => Self::toggle_screen(cx),
            E::OpenChat => Self::open_chat(cx),
            // The call window's own Add people: its picker lives there.
            E::AddPeople => {}
            E::ToggleHand => Self::toggle_hand(cx),
            E::React(shortcode) => Self::send_reaction(&shortcode, cx),
            // Only the browser app offers a guest link and shows a webinar role.
            E::GuestLink | E::CloseRoleNote | E::ToggleAttendees | E::LeaveStage => {}
        }
    }

    /// The call window's Chat: the live_call's conversation opens in the main
    /// window showing its workspace, which comes forward. A call has no chat
    /// of its own, so its people talk in that conversation.
    pub fn open_chat(cx: &mut App) {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        let key = {
            let m = h.read(cx);
            match &m.native {
                Some(n) => Some(n.key.clone()),
                None => m
                    .controller
                    .as_ref()
                    .and_then(|c| c.read(cx).state().key.clone()),
            }
        };
        let Some(key) = key else { return };
        let workspaces = cx
            .try_global::<crate::workspaces::WorkspacesHandle>()
            .map(|w| w.0.clone());
        if let Some(w) = &workspaces {
            w.update(cx, |w, cx| {
                let opening = crate::workspaces::Opening::Conversation;
                w.activate_for(None, &key.workspace, opening, cx)
            });
        }
        if let Some(session) = cx
            .try_global::<Notifications>()
            .and_then(|n| n.session(&key.workspace))
        {
            session.update(cx, |s, cx| s.open(key.conversation.clone(), cx));
        }
        let main = workspaces.and_then(|w| w.read(cx).window_showing(&key.workspace));
        if let Some(main) = main {
            // The call window may be the one being updated (its own click).
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, _| window.activate_window());
            });
        }
        crate::tray::bring_to_front(cx);
    }

    fn drive(cx: &mut App, f: impl FnOnce(&mut CallController, &mut Context<CallController>)) {
        let Some(h) = cx.try_global::<CallManagerHandle>().map(|h| h.0.clone()) else {
            return;
        };
        h.update(cx, |m, cx| {
            if let Some(ctl) = m.controller.clone()
                && ctl.read(cx).state().phase != CallPhase::Idle
            {
                ctl.update(cx, f);
            }
        });
    }

    fn on_event(&mut self, e: CallControllerEvent, cx: &mut Context<Self>) {
        match e {
            CallControllerEvent::Changed => {
                // The call bar repaints from the new state.
                cx.notify();
                let idle = self
                    .controller
                    .as_ref()
                    .is_some_and(|c| c.read(cx).state().phase == CallPhase::Idle);
                if idle {
                    self.current = None;
                    if let Some(next) = self.then.take() {
                        self.begin(next, cx);
                    }
                }
            }
            CallControllerEvent::Fallback { key, reason } => self.fall_back(key, reason, cx),
            CallControllerEvent::AskSwitch { to, .. } => self.ask_switch(to, cx),
            CallControllerEvent::Toast(id) => {
                let ws = self.current.as_ref().map(|c| c.key.workspace.clone());
                if let Some(ws) = ws {
                    notice(&ws, LocalizedText::new("parla", &id), cx);
                }
            }
        }
    }

    /// The window could not join: takes the next rung, once, and says so.
    fn fall_back(&mut self, key: CallKey, reason: FailReason, cx: &mut Context<Self>) {
        crate::log::warn(&format!(
            "call window could not join ({reason:?}); taking the next rung"
        ));
        let rest = match self.current.take() {
            Some(c) if c.key == key => c.rest,
            other => {
                self.current = other;
                Vec::new()
            }
        };
        let id = match rest.into_iter().next() {
            Some(JoinRoute::Browser(u)) => {
                cx.open_url(&u);
                "call-fallback-browser"
            }
            Some(JoinRoute::ProviderApp(u)) => {
                cx.open_url(&u);
                "call-fallback-app"
            }
            _ => "live-call-open-in",
        };
        notice(&key.workspace, LocalizedText::new("parla", id), cx);
    }

    fn ask_switch(&mut self, _to: CallKey, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let title = t!(l, "call-switch-title").into_owned();
        let leave = t!(l, "call-switch-leave").into_owned();
        let stay = t!(l, "call-switch-stay").into_owned();
        let prompt_window = cx
            .active_window()
            .or_else(|| cx.windows().into_iter().next());
        let rx = prompt_window.and_then(|w| {
            w.update(cx, |_, window, cx| {
                window.prompt(
                    PromptLevel::Info,
                    &title,
                    None,
                    &[leave.as_str(), stay.as_str()],
                    cx,
                )
            })
            .ok()
        });
        let Some(rx) = rx else {
            self.answer_switch(false, cx);
            return;
        };
        cx.spawn(async move |this, cx| {
            let leave = matches!(rx.await, Ok(0));
            this.update(cx, |m, cx| m.answer_switch(leave, cx)).ok();
        })
        .detach();
    }

    /// "Leave and join" ends this call and starts the other once it is over;
    /// "Stay" drops the request.
    fn answer_switch(&mut self, leave: bool, cx: &mut Context<Self>) {
        let incoming = self.incoming.take();
        let Some(ctl) = self.controller.clone() else {
            return;
        };
        if leave && let Some(i) = incoming {
            self.then = Some(i);
            ctl.update(cx, |c, cx| c.leave(cx));
        }
    }
}

/// The stage's id of the self view.
const OWN_TILE: &str = "own";
const OWN_SCREEN_TILE: &str = "own-screen";

/// A stage tile's id: its kind and the attendee id the call reports.
fn tile_id(key: &TileKey) -> SharedString {
    let prefix = match key.kind {
        VideoKind::Camera => "camera",
        VideoKind::Screen => "screen",
    };
    format!("{prefix}:{}", key.user).into()
}

impl Native {
    fn video_mut(&mut self, kind: VideoKind) -> &mut Video {
        match kind {
            VideoKind::Camera => &mut self.camera,
            VideoKind::Screen => &mut self.screen,
        }
    }

    /// A share that hides Parla may be filming the display now: starting,
    /// running, or told to stop and not stopped yet.
    fn films_private(&self) -> bool {
        self.share_stopping
            || (self.share_private && matches!(self.screen, Video::Starting | Video::On))
    }

    /// A share starts, in place of the running one if there is one: the old
    /// one may film until the new one is on.
    fn replace_share(&mut self, private: bool) {
        self.share_stopping = self.films_private();
        self.share_private = private;
    }

    /// Whether a start asked for after the last stop is still unanswered.
    fn video_pending(&self, kind: VideoKind) -> bool {
        match kind {
            VideoKind::Camera => self.camera_start_pending,
            VideoKind::Screen => self.screen_start_pending,
        }
    }

    fn set_video_pending(&mut self, kind: VideoKind, pending: bool) {
        match kind {
            VideoKind::Camera => self.camera_start_pending = pending,
            VideoKind::Screen => self.screen_start_pending = pending,
        }
    }
}

fn video_side(kind: VideoKind) -> VideoSide {
    match kind {
        VideoKind::Camera => VideoSide::Camera,
        VideoKind::Screen => VideoSide::Screen,
    }
}

/// A camera or screen as the bar shows it: a refusal with its reason; a
/// control the join's capability forbids is unavailable, so the bar hides its
/// button and shows no note.
fn video_control(v: Video, kind: VideoKind, cap: MediaCapability, cx: &App) -> VideoControl {
    let l = i18n::gpui::localizer(cx);
    if !cap.can_send() {
        return VideoControl::Unavailable;
    }
    match v {
        Video::Off => VideoControl::Off,
        Video::Starting => VideoControl::Starting,
        Video::On => VideoControl::On,
        Video::Refused(r) => VideoControl::Refused(
            match (r, kind) {
                (Refusal::Unavailable, VideoKind::Camera) => t!(l, "call-video-unavailable"),
                (Refusal::Unavailable, VideoKind::Screen) => t!(l, "call-screen-unavailable"),
                (Refusal::OwnWindows, _) => t!(l, "call-screen-own-windows"),
                (Refusal::Permission, VideoKind::Camera) => t!(l, "call-video-permission"),
                (Refusal::Permission, VideoKind::Screen) => t!(l, "call-screen-permission"),
            }
            .into_owned()
            .into(),
        ),
    }
}

/// The call window title: the provider's conversation name in the app's
/// "Call in {name}" (or plain "Call" when it has no name).
fn window_title(cx: &App, name: &str) -> String {
    if cx.try_global::<i18n::gpui::I18n>().is_none() {
        return name.to_string();
    }
    let l = i18n::gpui::localizer(cx);
    if name.is_empty() {
        return l
            .format("parla", "call-window-title-empty", None)
            .into_owned();
    }
    let mut args = i18n::FluentArgs::new();
    args.set(
        "name".to_string(),
        i18n::Arg::Str(name.to_string().into()).to_value(),
    );
    l.format("parla", "call-window-title", Some(&args))
        .into_owned()
}

/// Shows `text` as the workspace's notice. Deferred: the session may be
/// updating right now (it is what asked to join).
fn notice(ws: &WorkspaceKey, text: LocalizedText, cx: &mut App) {
    let Some(s) = cx.try_global::<Notifications>().and_then(|h| h.session(ws)) else {
        return;
    };
    cx.defer(move |cx| s.update(cx, |s, cx| s.call_notice(text, cx)));
}

/// Raises an open window without leasing its root view: the request may come
/// from that window's own update (a click in its bar reaches the manager
/// through the window's subscriber), where updating the view again panics
/// and, inside an AppKit callback, aborts the app (PAR-032). The raise is
/// deferred until that update ends. `false`: the window is gone.
fn raise_window(h: gpui::AnyWindowHandle, cx: &mut App) -> bool {
    if !cx.windows().iter().any(|w| w.window_id() == h.window_id()) {
        return false;
    }
    cx.defer(move |cx| {
        let _ = h.update(cx, |_, window, _| window.activate_window());
    });
    true
}

/// The speaker view's next focus. Sticky: the focused person stays while they
/// are speaking, or while nobody else is; when they are quiet and someone
/// else speaks, the first of those speakers. Without a focus (or when they
/// left, `others` no longer lists them) a speaker, else the first of
/// `others` (everyone but this user, in the call's order).
fn next_focus(current: Option<&str>, speaking: &[String], others: &[&str]) -> Option<String> {
    let speaks = |a: &str| speaking.iter().any(|s| s == a);
    let first_speaker = || others.iter().copied().find(|a| speaks(a));
    match current.filter(|c| others.contains(c)) {
        Some(c) if speaks(c) => Some(c),
        Some(c) => Some(first_speaker().unwrap_or(c)),
        None => first_speaker().or_else(|| others.first().copied()),
    }
    .map(str::to_string)
}

/// The attendee a camera or avatar tile id names.
fn tile_attendee(id: &str) -> Option<&str> {
    id.split_once(':').map(|(_, a)| a)
}

#[cfg(test)]
mod member_tests {
    use super::*;

    #[test]
    fn a_call_member_is_found_by_its_bare_or_wrapped_id() {
        let mut members = std::collections::HashMap::new();
        members.insert(UserId("U2".into()), "Bob");
        members.insert(UserId("U3".into()), "Cleo");
        let found = |external: &str| {
            call_member(&members, external).map(|(id, name)| (id.0.to_string(), *name))
        };
        assert_eq!(found("U2"), Some(("U2".into(), "Bob")));
        // Wrapped with other ids around it, in any position.
        assert_eq!(found("T1-U3-X9"), Some(("U3".into(), "Cleo")));
        assert_eq!(found("T1_X9_U2"), Some(("U2".into(), "Bob")));
        assert_eq!(found("T1-U9-X9"), None);
        assert_eq!(found(""), None);
    }
}

#[cfg(test)]
mod region_epoch_tests {
    use super::*;

    #[test]
    fn a_stale_window_is_not_adopted_and_the_kinds_are_independent() {
        let mut e = RegionEpochs::default();
        let first = e.current(false);
        assert!(e.adopts(false, first));
        // A newer overlay is wanted: the first one's window is stale.
        e.bump(false);
        assert!(!e.adopts(false, first), "stale overlay");
        assert!(e.adopts(false, e.current(false)));
        // The border's count did not move with the overlay's.
        assert!(e.adopts(true, 0));
        e.bump(true);
        assert!(!e.adopts(true, 0));
        assert!(e.adopts(false, e.current(false)));
    }
}

//! The call bar: a handset tile, the running live call's title ("#general
//! live call"), whether it is connecting or live with the time since the live call
//! started, who is in it (overlapping avatars, the speaker ringed and named),
//! and icon buttons for Mute, the camera and screen share (calls with video),
//! the audio device picker (native calls), Show call window and (when Parla
//! cannot show what is happening) Open in browser, then Leave (boards
//! CallInChannel and CallWindows). In the call window the same view is the
//! control row under the video ([`CallBarModel::in_window`]).
//!
//! It is a plain view over a [`CallBarModel`]; the host maps its call state
//! into the model and acts on [`CallBarEvent`]. It repaints when the model
//! changes, so a speaking change repaints once, never per audio frame. The
//! one timer is the elapsed time's: a one-shot to the next whole second, armed
//! by a paint only while the call is live and has a start time, so the bar
//! repaints at most once a second during a call and never outside one (a
//! hidden window does not paint, so it does not re-arm either).

use std::time::Duration;

use gpui::{
    App, Context, EventEmitter, FocusHandle, FontFeatureTag, FontFeatures, Hsla, IntoElement,
    KeyDownEvent, Render, SharedString, Stateful, Task, Window, div, prelude::*, px,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::badge::initials;
use crate::call_motion::{
    IconFades, Marks, Roster, Toggle, arrive, crossfade, leave, quiet, slide_down,
};
use crate::controls::{focus_style, on_activate};
use crate::icon::{Icon, IconName};
use crate::reactions::tooltip_shared;

/// `on_activate` in method position, for the bar's button chains.
trait Activate: Sized {
    fn pipe_activate(
        self,
        cx: &Context<CallBar>,
        f: impl Fn(&mut CallBar, &mut Window, &mut Context<CallBar>) + 'static,
    ) -> Self;
}

impl Activate for Stateful<gpui::Div> {
    fn pipe_activate(
        self,
        cx: &Context<CallBar>,
        f: impl Fn(&mut CallBar, &mut Window, &mut Context<CallBar>) + 'static,
    ) -> Self {
        on_activate(self, cx, f)
    }
}

/// Most avatars the bar shows before "+N".
pub const MAX_CALL_AVATARS: usize = 5;

/// Where the call is, as the bar needs it (the host maps its own phases).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallBarPhase {
    /// Fetching, starting or loading: "Connecting...".
    Loading,
    Live,
    Leaving,
}

/// A capture device (microphone or camera) of the call window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaState {
    /// The call window cannot report or control it.
    Unsupported,
    Inactive,
    Active,
    Muted,
    /// This person sends none (a webinar's audience): no control and no hint.
    Unavailable,
}

/// What the bar shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallBarModel {
    pub title: SharedString,
    pub phase: CallBarPhase,
    pub mic: MediaState,
    pub camera: MediaState,
    pub participants: u32,
    /// The call window took long to load.
    pub load_slow: bool,
    /// Someone shares their screen and Parla cannot show it (a native call
    /// receives no video): the bar offers Open in browser.
    pub screen_share_unavailable: bool,
    /// There is a call window to show (the native path has none).
    pub show_window: bool,
    /// Who is in the call, in the order the call lists them; empty when the
    /// host only knows the count.
    pub people: Vec<CallPerson>,
    /// The audio device picker; `None` where Parla does not own the devices
    /// (the call window).
    pub devices: Option<DeviceMenu>,
    /// The camera and screen share buttons; `None` where Parla sends no
    /// video (no buttons at all).
    pub video: Option<VideoControls>,
    /// When the live call started (Unix seconds); while live the status starts
    /// with the time since ("06:12"). `None`: no time is shown.
    pub started: Option<i64>,
    /// The call is a channel's live call: the title reads "#general call"
    /// rather than "Call with Bob Reyes".
    pub channel: bool,
    /// The bar is the call window's control row: full width under the video,
    /// larger controls centred, no title (the window's top strip has it).
    pub in_window: bool,
    /// Why the microphone is lost (denied, missing or failing), in the user's
    /// language; `None` while it works.
    pub mic_lost: Option<SharedString>,
    /// Why the speaker is lost, as [`Self::mic_lost`].
    pub speaker_lost: Option<SharedString>,
}

/// A camera or screen share as the host knows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoControl {
    /// The join does not let this user send it: no button and no note.
    Unavailable,
    Off,
    /// Asked for; the provider or the device has not answered yet. A press
    /// cancels it.
    Starting,
    On,
    /// Could not be turned on, with the reason to show (already in the
    /// user's language). It may be tried again.
    Refused(SharedString),
}

/// Which of the two video controls a note belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoSide {
    Camera,
    Screen,
}

/// The bar's video controls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoControls {
    pub camera: VideoControl,
    pub screen: VideoControl,
    /// The refusal that happened last: when both have a note the bar shows
    /// this one.
    pub latest: Option<VideoSide>,
}

/// One video button as painted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoButton {
    pub label: String,
    /// Sending now.
    pub on: bool,
    /// Pressable (not while unavailable).
    pub enabled: bool,
    /// Why the last try was refused.
    pub note: Option<String>,
    /// Not offered at all (the join forbids it).
    pub hidden: bool,
}

/// The camera and screen buttons as painted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoButtons {
    pub camera: VideoButton,
    pub screen: VideoButton,
    /// The refusal that happened last, when both have a note.
    pub latest: Option<VideoSide>,
}

impl VideoButtons {
    /// The refusal to show: the only one there is, else the one that
    /// happened last.
    pub(crate) fn note(&self) -> Option<(VideoSide, &str)> {
        let camera = self.camera.note.as_deref().map(|n| (VideoSide::Camera, n));
        let screen = self.screen.note.as_deref().map(|n| (VideoSide::Screen, n));
        if self.latest == Some(VideoSide::Screen) {
            screen.or(camera)
        } else {
            camera.or(screen)
        }
    }
}

/// One person in the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallPerson {
    /// Stays the same while they are in the call; a name may change or repeat.
    pub id: SharedString,
    pub name: SharedString,
    pub speaking: bool,
    pub muted: bool,
}

/// Someone rung into the call who is not in it: still ringing, or declined.
/// The words ("Ringing", "Declined") say which; colour never does alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallPending {
    pub name: SharedString,
    pub declined: bool,
}

/// The people this client rang into the call who are not in it: those still ringing,
/// then those who declined. `rung` is who this client rang (someone else's invite is
/// not listed). `name` turns a user into the text to show. Anyone who joined is no
/// longer pending, and a declined person is listed once.
pub fn pending_people(
    call: &domain::LiveCall,
    rung: &[domain::UserId],
    name: impl Fn(&domain::UserId) -> String,
) -> Vec<CallPending> {
    let out = |u: &domain::UserId| !call.participants.contains(u) && rung.contains(u);
    let ringing = call
        .invited
        .iter()
        .filter(|u| out(u) && !call.declined.contains(u))
        .map(|u| CallPending {
            name: name(u).into(),
            declined: false,
        });
    let declined = call
        .declined
        .iter()
        .filter(|u| out(u))
        .map(|u| CallPending {
            name: name(u).into(),
            declined: true,
        });
    ringing.chain(declined).collect()
}

/// The room the call window's pending row takes above the controls: the
/// video stage shrinks by it so no tile hides behind the row.
pub fn call_pending_room(has_pending: bool) -> gpui::Pixels {
    if has_pending {
        metrics::LAYOUT_CALL_PENDING_HEIGHT
    } else {
        gpui::px(0.0)
    }
}

/// The mute button for a microphone in this state, for the call bar and the
/// menu of the call's Dock icon.
pub fn mute_control(mic: MediaState, l: &i18n::Localizer) -> MuteControl {
    match mic {
        MediaState::Unsupported => {
            MuteControl::InCallWindow(t!(l, "call-bar-mute-in-window").into_owned())
        }
        MediaState::Unavailable => MuteControl::Hidden,
        MediaState::Muted => MuteControl::Button {
            label: t!(l, "call-bar-unmute").into_owned(),
            muted: true,
        },
        MediaState::Inactive | MediaState::Active => MuteControl::Button {
            label: t!(l, "call-bar-mute").into_owned(),
            muted: false,
        },
    }
}

/// The label that leaves the call, for the same menu.
pub fn leave_label(l: &i18n::Localizer) -> String {
    t!(l, "call-bar-leave").into_owned()
}

/// "Ringing" or "Declined": the word that says where a pending person stands.
fn pending_status(p: &CallPending, cx: &App) -> String {
    let l = i18n::Translate::localizer(cx);
    if p.declined {
        t!(l, "call-bar-declined").into_owned()
    } else {
        t!(l, "call-bar-ringing").into_owned()
    }
}

/// "Bob Reyes: Ringing", the text and accessible name of a pending person.
pub fn pending_label(p: &CallPending, cx: &App) -> String {
    let l = i18n::Translate::localizer(cx);
    t!(
        l,
        "call-bar-pending",
        name = p.name.to_string(),
        status = pending_status(p, cx)
    )
    .into_owned()
}

/// A pending person's row as painted: the strings are built once in `set_pending`, not
/// on every render.
#[derive(Clone, Debug)]
struct PendingRow {
    name: SharedString,
    status: SharedString,
    label: SharedString,
}

/// Which of the two device lists is open: the one under the microphone's
/// chevron or the one under the camera's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DevicePanel {
    /// Microphones and speakers.
    Audio,
    Camera,
}

/// The device picker's state: the connected devices (listed when it opens)
/// and the choices; `None` is the system default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceMenu {
    pub open: Option<DevicePanel>,
    pub inputs: Vec<SharedString>,
    pub outputs: Vec<SharedString>,
    pub input: Option<SharedString>,
    pub output: Option<SharedString>,
    pub cameras: Vec<SharedString>,
    pub camera: Option<SharedString>,
}

/// One avatar as painted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallAvatar {
    /// [`CallPerson::id`].
    pub id: SharedString,
    pub name: SharedString,
    pub initials: SharedString,
    pub speaking: bool,
    pub muted: bool,
    /// The name and, when muted, that it is: the tooltip and the label a
    /// screen reader would use.
    pub label: String,
}

/// One row of the device picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceRow {
    pub label: String,
    /// `None` is the system default.
    pub device: Option<SharedString>,
    pub selected: bool,
}

/// The device picker as painted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceMenuView {
    pub open: Option<DevicePanel>,
    pub inputs: Vec<DeviceRow>,
    pub outputs: Vec<DeviceRow>,
    pub cameras: Vec<DeviceRow>,
}

/// The guest link action a host adds to the bar (a webinar's host), with its
/// words already in the user's language. Without one the bar has neither the
/// button nor a note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestLinkControl {
    pub label: SharedString,
    /// A press does something (not while the link is being made).
    pub enabled: bool,
    /// What came of the last press, in a line under the controls.
    pub note: Option<GuestLinkNote>,
}

/// The line under the bar's controls about the guest link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuestLinkNote {
    pub text: SharedString,
    /// The link could not be made: drawn as an alert in the error colour.
    pub failed: bool,
}

/// The person's part in a webinar, in a line under the bar's controls, with
/// its words already in the user's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallRoleNote {
    pub text: SharedString,
    /// The label of its close button; `None` keeps the line while it holds.
    pub close: Option<SharedString>,
}

/// The webinar buttons a host adds to the bar, with their words already in
/// the user's language; each `None` draws no button.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallBarWebinar {
    /// Raise hand (the audience): its label and whether the hand is up.
    pub hand: Option<(SharedString, bool)>,
    /// Attendees (the stage): its label and whether the panel is open.
    pub attendees: Option<(SharedString, bool)>,
    /// Leave the stage (a panelist).
    pub leave_stage: Option<SharedString>,
    /// A press the server refused, in a line under the controls.
    pub failed: Option<SharedString>,
}

/// What a click on the bar asks the host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallBarEvent {
    /// The guest link button was pressed.
    GuestLink,
    /// The Attendees button was pressed.
    ToggleAttendees,
    /// A panelist steps down to the audience.
    LeaveStage,
    /// The role line's close button was pressed.
    CloseRoleNote,
    ToggleMute,
    Leave,
    ShowWindow,
    OpenInBrowser,
    /// Opens or closes a device list.
    ToggleDevices(DevicePanel),
    /// A microphone was picked; `None` is the system default.
    PickInput(Option<SharedString>),
    /// A speaker was picked; `None` is the system default.
    PickOutput(Option<SharedString>),
    /// A camera was picked; `None` is the system default.
    PickCamera(Option<SharedString>),
    /// Closes the device picker (Escape, or a click outside it).
    CloseDevices,
    /// Turns the camera on or off.
    ToggleCamera,
    /// Starts or stops sharing the screen.
    ToggleScreen,
    /// Opens the live call's conversation in the main window (the call
    /// window's Chat: calls have no chat of their own).
    OpenChat,
    /// Opens the people picker to ring more people into the call (the call
    /// window's Add people, offered only where the provider can ring).
    AddPeople,
    /// Raises or lowers this person's hand (only offered when the call
    /// supports it).
    ToggleHand,
    /// Sends an emoji reaction, by shortcode (one of
    /// [`domain::CALL_REACTIONS`]).
    React(SharedString),
}

/// The glyph a call reaction shortcode shows: the six the bar offers from a
/// fixed table, anything else another client sends from the emoji set.
/// `None` for a shortcode neither knows.
pub fn call_reaction_glyph(shortcode: &str) -> Option<&'static str> {
    match shortcode {
        "clap" => Some("\u{1f44f}"),
        "heart" => Some("\u{2764}\u{fe0f}"),
        "joy" => Some("\u{1f602}"),
        "tada" => Some("\u{1f389}"),
        "+1" => Some("\u{1f44d}"),
        "open_mouth" => Some("\u{1f62e}"),
        other => emojis::get_by_shortcode(other).map(|e| e.as_str()),
    }
}

/// A call action the call window's row names a shortcut for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallShortcutKind {
    Mute,
    Leave,
}

impl CallShortcutKind {
    fn selector(self) -> &'static str {
        match self {
            Self::Mute => "call-bar-shortcut-mute",
            Self::Leave => "call-bar-shortcut-leave",
        }
    }

    /// What the shortcut does, in a word ("mute").
    fn label(self, cx: &App) -> String {
        let l = i18n::Translate::localizer(cx);
        match self {
            Self::Mute => t!(l, "call-shortcut-mute").into_owned(),
            Self::Leave => t!(l, "call-shortcut-leave").into_owned(),
        }
    }
}

/// A bound shortcut the call window's row shows at its right (board LiveCall,
/// the mute hint): the keys as the keymap binds them, drawn as a key cap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallShortcut {
    /// The key caps as text (the modifier symbols on macOS, "Ctrl+Shift+M"
    /// elsewhere); `keycap` draws the symbols as icons.
    pub keys: SharedString,
    pub kind: CallShortcutKind,
}

/// The mute control as it is painted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MuteControl {
    /// A button; `muted` is the current state.
    Button { label: String, muted: bool },
    /// No control: the call window cannot report the microphone.
    InCallWindow(String),
    /// Neither a control nor a hint: this person has no microphone here.
    Hidden,
}

/// The bar's content, for painting and tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallBarLayout {
    /// "#general call", "Call with Bob Reyes" or "Call".
    pub title: String,
    /// The time since the live call started ("06:12", "1:02:03"); only while
    /// live and with a start time.
    pub elapsed: Option<String>,
    /// "Connecting..." until live, then the participant count.
    pub status: String,
    pub mute: MuteControl,
    /// The camera indicator; `None` when unsupported.
    pub camera_on: Option<bool>,
    pub open_in_browser: bool,
    /// Mute, Show call window and Leave are offered (not while leaving).
    pub controls: bool,
    /// Show call window is offered (a call window exists).
    pub show_window: bool,
    /// Up to [`MAX_CALL_AVATARS`] people.
    pub avatars: Vec<CallAvatar>,
    /// People beyond [`MAX_CALL_AVATARS`].
    pub more: usize,
    pub devices: Option<DeviceMenuView>,
    /// The camera and screen buttons; `None`: not offered.
    pub video: Option<VideoButtons>,
}

pub struct CallBar {
    model: CallBarModel,
    /// The list that was open when the mouse went down on a chevron: that
    /// press already closed it (a click outside), so its click must not
    /// reopen it.
    open_at_down: Option<DevicePanel>,
    /// The picker's first row, focused when the picker opens.
    first_row: FocusHandle,
    /// The chevrons (microphone, camera): a pick or Escape hands the focus
    /// back to the one that opened the list.
    chevrons: [FocusHandle; 2],
    /// Move the focus into the picker on the next paint.
    focus_picker: bool,
    /// The one-shot that repaints the elapsed time at the next whole second.
    tick: Option<Task<()>>,
    /// Tabular numerals, so the running time does not jitter (built once).
    tabular: FontFeatures,
    /// How many times the bar has rendered (a test hook).
    renders: usize,
    /// The bound call shortcuts the call window's row hints at.
    shortcuts: Vec<CallShortcut>,
    /// The guest link action and its note, when the host offers one.
    guest_link: Option<GuestLinkControl>,
    /// The webinar role line, when the host has one.
    role_note: Option<CallRoleNote>,
    webinar: CallBarWebinar,
    /// The call window's chat panel: `None` when the call has no known thread
    /// (Chat opens the conversation in the main window), else whether the
    /// panel is open.
    chat: Option<bool>,
    /// Add people is offered (the provider can ring people into a live call).
    invite: bool,
    /// The Add people button's focus: the window gives it back when its picker closes.
    add_people_focus: FocusHandle,
    /// The bar itself, for Open on a call card where there is no call window.
    focus: FocusHandle,
    /// People rung into the call who are not in it, for the window's row.
    pending: Vec<CallPending>,
    /// `pending` as painted (built when it changes, in the language of that moment).
    pending_rows: Vec<PendingRow>,
    /// Raise hand and React: `None` when the call has no gestures (neither
    /// button), else whether this person's hand is up.
    gestures: Option<bool>,
    /// The reaction popover is open.
    react_open: bool,
    /// The popover was open when the mouse went down on React: that press
    /// already closed it, so its click must not reopen it.
    react_open_at_down: bool,
    /// The popover's first reaction, focused when it opens.
    first_reaction: FocusHandle,
    /// Move the focus into the popover on the next paint.
    focus_reaction: bool,
    /// The bar has been painted: only its first paint slides it in.
    shown: bool,
    entrance: Marks<()>,
    /// The bar slid in: it keeps the sliding wrapper.
    slides: bool,
    roster: Roster<CallAvatar>,
    icons: IconFades,
}

/// The ground of a control that is off (the muted microphone), under an icon
/// in the error colour. A control's state, not an alert.
// design: allow a return type, not a colour literal
pub(crate) fn muted_ground(tokens: &themes::ParlaTokens) -> Hsla {
    tokens.danger_soft
}

/// The ring round a person in the call: `signal` while they speak, else `rest`.
pub(crate) fn speaking_ring<E: Styled>(face: E, speaking: bool, signal: Hsla, rest: Hsla) -> E {
    face.border(metrics::BORDER_WIDTH_STRONG)
        .border_color(if speaking { signal } else { rest })
}

/// To the next turn of the second, plus a little so an elapsed label has
/// turned when it paints: one repaint per second, never two.
pub(crate) fn until_next_second(cx: &App) -> Duration {
    let into = crate::now(cx).subsec_millisecond().clamp(0, 999) as u64;
    Duration::from_millis(1000 - into + 10)
}

/// The height of a device picker's row, which grows with its text.
pub(crate) fn device_row_height() -> gpui::Pixels {
    metrics::text_rows(metrics::LAYOUT_MENU_ROW, &[metrics::font_size_sm()])
}

/// A row of a device picker: the device's name and a check when it is the
/// choice. The caller makes it a tab stop and gives it its press.
pub(crate) fn device_row(
    id: (&'static str, usize),
    r: &DeviceRow,
    colors: &themes::ThemeColors,
) -> Stateful<gpui::Div> {
    let colors = *colors;
    div()
        .id(id)
        .debug_selector(move || format!("{}-{}", id.0, id.1))
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(metrics::SPACE_4)
        .h(device_row_height())
        .px(metrics::SPACE_4)
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_sm())
        .text_color(colors.text)
        .cursor_pointer()
        .hover(move |h| h.bg(colors.element_hover))
        .focus_visible(focus_style(&colors))
        .role(gpui::Role::MenuItemRadio)
        .aria_label(r.label.clone())
        .aria_toggled(if r.selected {
            gpui::Toggled::True
        } else {
            gpui::Toggled::False
        })
        .when(r.selected, |d| d.bg(colors.element_selected))
        .child(div().min_w_0().truncate().child(r.label.clone()))
        // A fixed slot, so labels line up whether checked or not.
        .child(
            div()
                .flex_none()
                .size(metrics::ICON_SIZE_MD)
                .when(r.selected, |d| {
                    d.child(
                        Icon::new(IconName::Check)
                            .size(metrics::ICON_SIZE_MD)
                            .color(colors.text),
                    )
                }),
        )
}

/// The time since a call started as the bar shows it: "06:12" under an hour,
/// "1:02:03" from an hour on. A clock skew before the start reads "00:00".
pub fn elapsed_label(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// The call's title: "#general call" for a channel, "Call with Bob Reyes"
/// otherwise, "Call" when the conversation has no name. The call window's
/// top strip shows the same text.
pub fn call_title(model: &CallBarModel, cx: &App) -> String {
    let l = i18n::Translate::localizer(cx);
    if model.title.is_empty() {
        t!(l, "call-bar-title-empty").into_owned()
    } else if model.channel {
        t!(l, "call-bar-title-channel", name = model.title.to_string()).into_owned()
    } else {
        t!(l, "call-bar-title", name = model.title.to_string()).into_owned()
    }
}

/// The call window's top strip: the call's title, centred, over the strip
/// that drags the window (board CallWindows). The host makes it draggable.
/// `tools` (Keep on top, Mini window) sit at its right; the title stays
/// centred while there is room and truncates before them.
pub fn call_title_strip(
    title: SharedString,
    tools: Option<gpui::AnyElement>,
    cx: &App,
) -> gpui::Div {
    let colors = *cx.theme().colors();
    let strip = div()
        .debug_selector(|| "call-window-title".to_string())
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(metrics::LAYOUT_MAC_TOP_INSET)
        .text_size(metrics::font_size_sm())
        .font_weight(metrics::font_weight_semibold())
        .text_color(colors.text);
    let text = div().min_w_0().truncate().child(title);
    match tools {
        // Clear of the traffic lights on both sides, so the title stays centred.
        None => strip
            .justify_center()
            .px(metrics::LAYOUT_TITLEBAR_LIGHTS)
            .child(text),
        // Equal growing sides keep the title centred; the right one is never
        // narrower than the tools, the left one than the traffic lights.
        Some(tools) => strip
            .child(
                div()
                    .flex_1()
                    .flex_basis(gpui::relative(0.))
                    .min_w(metrics::LAYOUT_TITLEBAR_LIGHTS),
            )
            .child(text)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .flex_basis(gpui::relative(0.))
                    .justify_end()
                    .child(tools),
            ),
    }
}

/// The bar's content for `m`: what [`CallBar`] paints, and what the mini
/// call window reuses.
pub fn call_bar_layout(m: &CallBarModel, cx: &App) -> CallBarLayout {
    let l = i18n::Translate::localizer(cx);
    let status = match m.phase {
        CallBarPhase::Loading => t!(l, "call-bar-connecting").into_owned(),
        CallBarPhase::Live => {
            let mut speakers = m.people.iter().filter(|p| p.speaking);
            match (speakers.next(), speakers.count()) {
                (Some(p), 0) => t!(l, "call-bar-speaking", name = p.name.to_string()).into_owned(),
                (Some(p), more) => t!(
                    l,
                    "call-bar-speaking-more",
                    name = p.name.to_string(),
                    count = more
                )
                .into_owned(),
                (None, _) => t!(l, "call-bar-participants", count = m.participants).into_owned(),
            }
        }
        CallBarPhase::Leaving => t!(l, "call-bar-leaving").into_owned(),
    };
    let mute = mute_control(m.mic, l);
    let video_button = |c: &VideoControl, start: String, cancel: String, stop: String| {
        let label = |text: &String| text.clone();
        match c {
            VideoControl::Unavailable => VideoButton {
                label: String::new(),
                on: false,
                enabled: false,
                note: None,
                hidden: true,
            },
            VideoControl::Off => VideoButton {
                label: label(&start),
                on: false,
                enabled: true,
                note: None,
                hidden: false,
            },
            // A press cancels the pending start.
            VideoControl::Starting => VideoButton {
                label: label(&cancel),
                on: false,
                enabled: true,
                note: None,
                hidden: false,
            },
            VideoControl::On => VideoButton {
                label: label(&stop),
                on: true,
                enabled: true,
                note: None,
                hidden: false,
            },
            VideoControl::Refused(why) => VideoButton {
                label: label(&start),
                on: false,
                enabled: true,
                note: Some(why.to_string()),
                hidden: false,
            },
        }
    };
    let video = m.video.as_ref().map(|v| VideoButtons {
        camera: video_button(
            &v.camera,
            t!(l, "call-bar-camera-start").into_owned(),
            t!(l, "call-bar-camera-cancel").into_owned(),
            t!(l, "call-bar-camera-stop").into_owned(),
        ),
        screen: video_button(
            &v.screen,
            t!(l, "call-bar-screen-start").into_owned(),
            t!(l, "call-bar-screen-cancel").into_owned(),
            t!(l, "call-bar-screen-stop").into_owned(),
        ),
        latest: v.latest,
    });
    CallBarLayout {
        title: call_title(m, cx),
        elapsed: m
            .started
            .filter(|_| m.phase == CallBarPhase::Live)
            .map(|start| elapsed_label(crate::now_secs(cx) - start)),
        video,
        status,
        mute,
        // With the video buttons the camera button shows whether it is
        // on; the separate status text would only take its width.
        camera_on: match (m.video.is_some(), m.camera) {
            (true, _) | (false, MediaState::Unsupported | MediaState::Unavailable) => None,
            (false, s) => Some(s == MediaState::Active),
        },
        open_in_browser: m.load_slow || m.screen_share_unavailable,
        controls: m.phase != CallBarPhase::Leaving,
        show_window: m.show_window,
        avatars: m
            .people
            .iter()
            .take(MAX_CALL_AVATARS)
            .map(|p| CallAvatar {
                id: p.id.clone(),
                label: if p.muted {
                    t!(l, "call-bar-person-muted", name = p.name.to_string()).into_owned()
                } else {
                    p.name.to_string()
                },
                name: p.name.clone(),
                initials: initials(&p.name).into(),
                speaking: p.speaking,
                muted: p.muted,
            })
            .collect(),
        more: m.people.len().saturating_sub(MAX_CALL_AVATARS),
        devices: m.devices.as_ref().map(|d| {
            let default = t!(l, "call-bar-device-default").into_owned();
            let rows = |names: &[SharedString], chosen: &Option<SharedString>| {
                std::iter::once(DeviceRow {
                    label: default.clone(),
                    device: None,
                    selected: chosen.is_none(),
                })
                .chain(names.iter().map(|n| DeviceRow {
                    label: n.to_string(),
                    device: Some(n.clone()),
                    selected: chosen.as_ref() == Some(n),
                }))
                .collect()
            };
            DeviceMenuView {
                open: d.open,
                inputs: rows(&d.inputs, &d.input),
                outputs: rows(&d.outputs, &d.output),
                cameras: rows(&d.cameras, &d.camera),
            }
        }),
    }
}

impl EventEmitter<CallBarEvent> for CallBar {}

impl CallBar {
    pub fn new(model: CallBarModel, cx: &mut Context<Self>) -> Self {
        Self {
            model,
            open_at_down: None,
            first_row: cx.focus_handle().tab_stop(true),
            chevrons: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            focus_picker: false,
            tick: None,
            tabular: FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)]),
            renders: 0,
            shortcuts: Vec::new(),
            guest_link: None,
            role_note: None,
            webinar: CallBarWebinar::default(),
            chat: None,
            invite: false,
            add_people_focus: cx.focus_handle().tab_stop(true),
            focus: cx.focus_handle(),
            pending: Vec::new(),
            pending_rows: Vec::new(),
            gestures: None,
            react_open: false,
            react_open_at_down: false,
            first_reaction: cx.focus_handle().tab_stop(true),
            focus_reaction: false,
            shown: false,
            entrance: Marks::default(),
            slides: false,
            roster: Roster::default(),
            icons: IconFades::default(),
        }
    }

    /// Marks what changed since the last paint, so it animates: the bar
    /// appearing, people coming and going, mute and camera.
    fn sync_motion(&mut self, v: &CallBarLayout, window: &Window, cx: &mut Context<Self>) {
        let quiet = quiet(window, cx);
        // The call window's row is part of its window, which just opened.
        if !std::mem::replace(&mut self.shown, true) && !self.model.in_window && !quiet {
            self.slides = true;
            self.entrance.start(
                (),
                (),
                metrics::duration_base(),
                |b: &mut Self| &mut b.entrance,
                cx,
            );
        }
        // Everyone listed here is someone else, so whoever arrives pops.
        self.roster.sync(
            self.model
                .people
                .iter()
                .enumerate()
                .map(|(i, p)| (p.id.clone(), v.avatars.get(i).cloned()))
                .collect(),
            None,
            false,
            quiet,
            |b: &mut Self| &mut b.roster.arrived,
            |b: &mut Self| &mut b.roster.gone,
            cx,
        );
        let muted = match v.mute {
            MuteControl::Button { muted, .. } => Some(muted),
            MuteControl::InCallWindow(_) | MuteControl::Hidden => None,
        };
        let camera = v.video.as_ref().map(|v| v.camera.on);
        self.icons
            .sync(muted, camera, quiet, |b: &mut Self| &mut b.icons.marks, cx);
    }

    /// Whether the call window offers Add people; repaints only on a change.
    pub fn set_invite(&mut self, invite: bool, cx: &mut Context<Self>) {
        if invite != self.invite {
            self.invite = invite;
            cx.notify();
        }
    }

    /// The Add people button's focus handle.
    pub fn add_people_focus(&self) -> &FocusHandle {
        &self.add_people_focus
    }

    /// The bar's own focus handle.
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    /// Add people is offered (tests).
    pub fn invite(&self) -> bool {
        self.invite
    }

    /// The people rung into the call and not in it (ringing, then declined);
    /// repaints only on a change.
    pub fn set_pending(&mut self, pending: Vec<CallPending>, cx: &mut Context<Self>) {
        if pending != self.pending {
            self.pending_rows = pending
                .iter()
                .map(|p| PendingRow {
                    name: p.name.clone(),
                    status: pending_status(p, cx).into(),
                    label: pending_label(p, cx).into(),
                })
                .collect();
            self.pending = pending;
            cx.notify();
        }
    }

    /// The pending people shown (tests).
    pub fn pending(&self) -> &[CallPending] {
        &self.pending
    }

    pub fn add_people(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::AddPeople);
    }

    /// The guest link action the bar shows (`None`: none); repaints only
    /// when it changes.
    pub fn set_guest_link(&mut self, link: Option<GuestLinkControl>, cx: &mut Context<Self>) {
        if self.guest_link != link {
            self.guest_link = link;
            cx.notify();
        }
    }

    /// The webinar role line under the controls (`None`: none); repaints only
    /// when it changes.
    pub fn set_role_note(&mut self, note: Option<CallRoleNote>, cx: &mut Context<Self>) {
        if self.role_note != note {
            self.role_note = note;
            cx.notify();
        }
    }

    /// The webinar buttons (empty: none); repaints only when they change.
    pub fn set_webinar(&mut self, webinar: CallBarWebinar, cx: &mut Context<Self>) {
        if self.webinar != webinar {
            self.webinar = webinar;
            cx.notify();
        }
    }

    /// The webinar role line as shown (tests).
    pub fn role_note(&self) -> Option<&CallRoleNote> {
        self.role_note.as_ref()
    }

    pub fn close_role_note(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::CloseRoleNote);
    }

    /// The guest link action as shown (tests).
    pub fn guest_link(&self) -> Option<&GuestLinkControl> {
        self.guest_link.as_ref()
    }

    pub fn press_guest_link(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::GuestLink);
    }

    /// What the bar shows now.
    pub fn model(&self) -> &CallBarModel {
        &self.model
    }

    /// The elapsed-time timer is armed (tests).
    pub fn timer_armed(&self) -> bool {
        self.tick.is_some()
    }

    /// How many times the bar has rendered (tests).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// Arms the one-shot that repaints the elapsed time at the next whole
    /// second while a live call with a start time is painted; drops it
    /// otherwise (and when motion is frozen, for screenshots).
    fn sync_tick(&mut self, cx: &mut Context<Self>) {
        let counting = self.model.phase == CallBarPhase::Live && self.model.started.is_some();
        if !counting || crate::motion(cx) == crate::Motion::Frozen {
            self.tick = None;
        } else if self.tick.is_none() {
            let wait = until_next_second(cx);
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |b, cx| {
                    // Cleared first: the repaint arms the next one if still live.
                    b.tick = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    pub fn set_model(&mut self, model: CallBarModel, cx: &mut Context<Self>) {
        if self.model != model {
            let was_open = self.open_panel();
            self.model = model;
            let open = self.open_panel();
            self.focus_picker |= open.is_some() && open != was_open;
            cx.notify();
        }
    }

    fn open_panel(&self) -> Option<DevicePanel> {
        self.model.devices.as_ref().and_then(|d| d.open)
    }

    pub fn layout(&self, cx: &App) -> CallBarLayout {
        call_bar_layout(&self.model, cx)
    }

    pub fn toggle_devices(&mut self, panel: DevicePanel, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ToggleDevices(panel));
    }

    pub fn close_devices(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::CloseDevices);
    }

    pub fn pick_input(&mut self, device: Option<SharedString>, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::PickInput(device));
    }

    pub fn pick_output(&mut self, device: Option<SharedString>, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::PickOutput(device));
    }

    pub fn pick_camera(&mut self, device: Option<SharedString>, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::PickCamera(device));
    }

    pub fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ToggleMute);
    }

    pub fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ToggleCamera);
    }

    pub fn toggle_screen(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ToggleScreen);
    }

    /// The shortcuts the call window's row hints at (the host reads them
    /// from the keymap); repaints only when they change.
    pub fn set_shortcuts(&mut self, shortcuts: Vec<CallShortcut>, cx: &mut Context<Self>) {
        if shortcuts != self.shortcuts {
            self.shortcuts = shortcuts;
            cx.notify();
        }
    }

    /// The call window's chat panel state (`None`: the call has no known
    /// thread; `Some(open)`: Show or Hide, pressed while open); repaints only
    /// when it changes.
    pub fn set_chat(&mut self, chat: Option<bool>, cx: &mut Context<Self>) {
        if chat != self.chat {
            self.chat = chat;
            cx.notify();
        }
    }

    /// The chat panel state the bar shows (tests).
    pub fn chat(&self) -> Option<bool> {
        self.chat
    }

    pub fn open_chat(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::OpenChat);
    }

    /// The call's gestures (`None`: the call has none, no Raise hand and no
    /// React; `Some(up)`: this person's hand is up); repaints only when it
    /// changes. Losing them closes the reaction popover.
    pub fn set_gestures(&mut self, gestures: Option<bool>, cx: &mut Context<Self>) {
        if gestures != self.gestures {
            self.gestures = gestures;
            if gestures.is_none() {
                self.react_open = false;
            }
            cx.notify();
        }
    }

    /// The gesture state the bar shows (tests).
    pub fn gestures(&self) -> Option<bool> {
        self.gestures
    }

    /// The reaction popover is open (tests).
    pub fn reactions_open(&self) -> bool {
        self.react_open
    }

    /// Opens or closes the reaction popover without moving the focus (the
    /// visual scenarios draw it open).
    pub fn set_reactions_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if open != self.react_open && (!open || self.gestures.is_some()) {
            self.react_open = open;
            cx.notify();
        }
    }

    pub fn toggle_hand(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ToggleHand);
    }

    /// Opens or closes the reaction popover.
    pub fn toggle_reactions(&mut self, cx: &mut Context<Self>) {
        if self.gestures.is_none() {
            return;
        }
        self.react_open = !self.react_open;
        self.focus_reaction = self.react_open;
        cx.notify();
    }

    pub fn close_reactions(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.react_open) {
            cx.notify();
        }
    }

    /// Sends a reaction and closes the popover.
    pub fn react(&mut self, shortcode: SharedString, cx: &mut Context<Self>) {
        self.react_open = false;
        cx.emit(CallBarEvent::React(shortcode));
        cx.notify();
    }

    pub fn leave(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::Leave);
    }

    pub fn show_window(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::ShowWindow);
    }

    pub fn open_in_browser(&mut self, cx: &mut Context<Self>) {
        cx.emit(CallBarEvent::OpenInBrowser);
    }
}

impl CallBar {
    /// The open device list, under its chevron: microphones then speakers, or
    /// the cameras.
    /// Every row is a tab stop with the focus ring and picks on click, Enter
    /// or Space; Escape or a press outside closes it.
    fn device_menu(
        &self,
        panel: DevicePanel,
        menu: &DeviceMenuView,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let l = i18n::Translate::localizer(&**cx);
        let heading = |text: String| {
            div()
                .px(metrics::SPACE_4)
                .pt(metrics::SPACE_3)
                .pb(metrics::SPACE_2)
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text_muted)
                .child(text)
        };
        // The call window's row sits at the window's foot: the picker opens
        // above its button there.
        let above = self.model.in_window;
        let first = self.first_row.clone();
        let chevron = self.chevrons[panel as usize].clone();
        let row = |id: (&'static str, usize), r: &DeviceRow| {
            let el = device_row(id, r, &colors);
            if id.1 == 0 && id.0 != "call-bar-output" {
                el.track_focus(&first)
            } else {
                el.tab_stop(true).focusable()
            }
        };
        let mut list = div()
            .id("call-bar-device-menu")
            .debug_selector(|| "call-bar-device-menu".to_string())
            .role(gpui::Role::Menu)
            .aria_label(match panel {
                DevicePanel::Audio => t!(l, "call-bar-mic-devices").into_owned(),
                DevicePanel::Camera => t!(l, "call-bar-camera-devices").into_owned(),
            })
            .flex()
            .flex_col()
            .w(metrics::LAYOUT_POPOVER_SM)
            .when(above, |d| d.mb(metrics::SPACE_2))
            .when(!above, |d| d.mt(metrics::SPACE_2))
            .p(metrics::SPACE_2)
            .rounded(metrics::radius_md())
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_devices(cx)))
            .on_key_down(cx.listener({
                let chevron = chevron.clone();
                move |this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        window.focus(&chevron, cx);
                        this.close_devices(cx);
                        cx.stop_propagation();
                    }
                }
            }));
        match panel {
            DevicePanel::Audio => {
                list = list.child(heading(t!(l, "call-bar-device-input").into_owned()));
                for (i, r) in menu.inputs.iter().enumerate() {
                    let device = r.device.clone();
                    list = list.child(on_activate(row(("call-bar-input", i), r), cx, {
                        let chevron = chevron.clone();
                        move |this, window, cx| {
                            window.focus(&chevron, cx);
                            this.pick_input(device.clone(), cx)
                        }
                    }));
                }
                list = list.child(heading(t!(l, "call-bar-device-output").into_owned()));
                for (i, r) in menu.outputs.iter().enumerate() {
                    let device = r.device.clone();
                    list = list.child(on_activate(row(("call-bar-output", i), r), cx, {
                        let chevron = chevron.clone();
                        move |this, window, cx| {
                            window.focus(&chevron, cx);
                            this.pick_output(device.clone(), cx)
                        }
                    }));
                }
            }
            DevicePanel::Camera => {
                list = list.child(heading(t!(l, "call-bar-device-camera").into_owned()));
                for (i, r) in menu.cameras.iter().enumerate() {
                    let device = r.device.clone();
                    list = list.child(on_activate(row(("call-bar-video-input", i), r), cx, {
                        let chevron = chevron.clone();
                        move |this, window, cx| {
                            window.focus(&chevron, cx);
                            this.pick_camera(device.clone(), cx)
                        }
                    }));
                }
            }
        }
        // Under its split button, painted above the views around the bar:
        // right-aligned in the bar (its controls sit at the right edge), and
        // above and left-aligned in the call window (controls centred).
        let anchor = div().absolute();
        let anchor = if above {
            anchor.bottom_full().left_0()
        } else {
            anchor.top_full().right_0()
        };
        gpui::deferred(anchor.child(list))
    }
}

impl CallBar {
    /// The reaction popover, above its button: the six reactions in a row.
    /// Each is a tab stop with the focus ring and sends on click, Enter or
    /// Space; Escape or a press outside closes it.
    fn reaction_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let l = i18n::Translate::localizer(&**cx);
        let label = |code: &str| match code {
            "clap" => t!(l, "call-reaction-clap").into_owned(),
            "heart" => t!(l, "call-reaction-heart").into_owned(),
            "joy" => t!(l, "call-reaction-joy").into_owned(),
            "tada" => t!(l, "call-reaction-tada").into_owned(),
            "+1" => t!(l, "call-reaction-plus-one").into_owned(),
            _ => t!(l, "call-reaction-open-mouth").into_owned(),
        };
        let mut list = div()
            .id("call-bar-reaction-menu")
            .debug_selector(|| "call-bar-reaction-menu".to_string())
            .role(gpui::Role::Group)
            .aria_label(t!(l, "call-bar-react").into_owned())
            .flex()
            .flex_none()
            .flex_row()
            .gap(metrics::SPACE_2)
            .mb(metrics::SPACE_2)
            .p(metrics::SPACE_2)
            .rounded(metrics::radius_md())
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            // Its own text colour: the bar's is for its dark ground.
            .text_color(colors.text)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_reactions(cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    this.close_reactions(cx);
                    cx.stop_propagation();
                }
            }));
        for (i, code) in domain::CALL_REACTIONS.iter().enumerate() {
            let name = label(code);
            let glyph = call_reaction_glyph(code).unwrap_or_default();
            let el = div()
                .id(("call-bar-reaction", i))
                .debug_selector(move || format!("call-bar-reaction-{i}"))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::text_rows(
                    metrics::LAYOUT_CALL_BUTTON,
                    &[metrics::font_size_2xl()],
                ))
                .rounded(metrics::radius_md())
                .text_size(metrics::font_size_2xl())
                .cursor_pointer()
                .hover(|h| h.bg(colors.element_hover))
                .focus_visible(focus_style(&colors))
                .tooltip(tooltip_shared(name.clone().into()))
                .role(gpui::Role::Button)
                .aria_label(name)
                .child(glyph);
            let el = if i == 0 {
                el.track_focus(&self.first_reaction)
            } else {
                el.tab_stop(true).focusable()
            };
            let code: SharedString = (*code).into();
            list = list.child(on_activate(el, cx, move |this, _, cx| {
                this.react(code.clone(), cx)
            }));
        }
        // Above the React button (the call window's row sits at the window's
        // foot), right-aligned with it, painted above the views around the
        // bar. The anchor sizes to the row: a narrower one would shrink it
        // and leave the reactions outside its press-outside bounds.
        gpui::deferred(div().absolute().bottom_full().right_0().child(list))
    }
}

/// How a call bar button is filled.
#[derive(Clone, Copy)]
enum Look {
    /// The bar's raised ground (`sidebar.hover`); `sidebar.active` when on.
    Neutral,
    /// Muted state: error tint with the error colour.
    Soft,
}

/// A control and its chevron side by side, the open list anchored to both.
pub(crate) fn split_button(
    main: Stateful<gpui::Div>,
    chevron: Stateful<gpui::Div>,
    menu: Option<(DevicePanel, gpui::AnyElement)>,
) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .flex()
        .gap(metrics::SPACE_1)
        // The main part squares the side that joins the chevron.
        .child(main.rounded_r(px(0.)))
        .child(chevron)
        .children(menu.map(|m| m.1))
}

impl Render for CallBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        self.sync_tick(cx);
        let v = self.layout(cx);
        self.sync_motion(&v, window, cx);
        if std::mem::take(&mut self.focus_picker) && self.open_panel().is_some() {
            window.focus(&self.first_row, cx);
        }
        if std::mem::take(&mut self.focus_reaction) && self.react_open {
            window.focus(&self.first_reaction, cx);
        }
        let mut device_menu = v.devices.as_ref().and_then(|m| {
            m.open
                .map(|p| (p, self.device_menu(p, m, cx).into_any_element()))
        });
        // Built before the localizer borrows `cx`.
        let reaction_menu = self
            .react_open
            .then(|| self.reaction_menu(cx).into_any_element());
        let in_window = self.model.in_window;
        let tabular = self.tabular.clone();
        let theme = cx.theme().clone();
        let tokens = parla_tokens(&theme);
        let error = theme.status().error;
        let theme_colors = *theme.colors();
        let l = i18n::Translate::localizer(&**cx);
        // The tile is green once live, the away colour while connecting (the
        // status line says which in words).
        let mark = if self.model.phase == CallBarPhase::Live {
            tokens.presence_active
        } else {
            tokens.presence_away
        };
        // The call window's controls are larger (board CallWindows `.cw-ctl`),
        // the bar's are the board CallInChannel `.hb-btn`.
        let (control, radius, icon_size) = if in_window {
            (
                metrics::LAYOUT_CALL_CONTROL,
                metrics::radius_lg(),
                metrics::ICON_SIZE_XL,
            )
        } else {
            (
                metrics::LAYOUT_CALL_BUTTON,
                metrics::radius_md(),
                metrics::ICON_SIZE_LG,
            )
        };
        // A refused camera or screen says why where the status goes. When both
        // have a note, the one that was refused last wins.
        let note = v.video.as_ref().and_then(|video| {
            video.note().map(|(side, text)| {
                let id = match side {
                    VideoSide::Camera => "call-bar-camera-note",
                    VideoSide::Screen => "call-bar-screen-note",
                };
                (id, text.to_string())
            })
        });
        // "06:12 · Bob Reyes is speaking": the time first, while live.
        let status = match &v.elapsed {
            Some(e) => format!("{e} \u{b7} {}", v.status),
            None => v.status.clone(),
        };
        // Every control is an icon button, so the bar keeps room for the title
        // at narrow widths. The icon carries the state, the tooltip and the
        // accessible name the words.
        let control_colors = |look: Look, toggled: Option<bool>| match look {
            Look::Soft => (muted_ground(&tokens), error),
            Look::Neutral if toggled == Some(true) => {
                (tokens.sidebar_active, tokens.sidebar_text_strong)
            }
            Look::Neutral => (tokens.sidebar_hover, tokens.sidebar_text_strong),
        };
        // The button without its icon: mute and camera crossfade theirs.
        let control_frame = |id: &'static str, label: String, toggled: Option<bool>, look: Look| {
            let colors = theme_colors;
            let (bg, _) = control_colors(look, toggled);
            div()
                .id(id)
                .debug_selector(|| id.to_string())
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(control)
                .rounded(radius)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(focus_style(&colors))
                .tooltip(tooltip_shared(label.clone().into()))
                .role(gpui::Role::Button)
                .aria_label(label)
                .when_some(toggled, |d, on| {
                    d.aria_toggled(if on {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    })
                })
                .bg(bg)
                .hover(move |s| match look {
                    Look::Soft => s.bg(tokens.danger_soft_hover),
                    Look::Neutral => s.bg(tokens.sidebar_active),
                })
        };
        let icon_control =
            |id: &'static str, icon: IconName, label: String, toggled: Option<bool>, look: Look| {
                let (_, fg) = control_colors(look, toggled);
                control_frame(id, label, toggled, look)
                    .child(Icon::new(icon).size(icon_size).color(fg))
            };
        // The narrow second segment of a split button: opens the device list
        // of the control beside it.
        let open_panel = self.open_panel();
        let chevrons = self.chevrons.clone();
        let chevron_control =
            |id: &'static str, label: String, panel: DevicePanel, cx: &Context<Self>| {
                let colors = theme_colors;
                let open = open_panel == Some(panel);
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(metrics::SPACE_7)
                    .h(control)
                    .rounded_r(radius)
                    .cursor_pointer()
                    .track_focus(&chevrons[panel as usize])
                    .focus_visible(focus_style(&colors))
                    .tooltip(tooltip_shared(label.clone().into()))
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .aria_expanded(open)
                    .bg(if open {
                        tokens.sidebar_active
                    } else {
                        tokens.sidebar_hover
                    })
                    .hover(move |s| s.bg(tokens.sidebar_active))
                    .child(
                        Icon::new(IconName::ChevDown)
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.sidebar_text_strong),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, _| this.open_at_down = this.open_panel()),
                    )
                    .on_click(cx.listener(move |this, ev, _, cx| {
                        if !crate::controls::is_key_release(ev)
                            && std::mem::take(&mut this.open_at_down) != Some(panel)
                        {
                            this.toggle_devices(panel, cx);
                        }
                    }))
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                        let k = &e.keystroke;
                        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
                            return;
                        }
                        match k.key.as_str() {
                            "enter" | "space" => {
                                if !e.is_held {
                                    this.toggle_devices(panel, cx);
                                }
                                cx.stop_propagation();
                            }
                            "escape" if this.open_panel().is_some() => {
                                this.close_devices(cx);
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    }))
            };
        // The status line: the time and who speaks, or a refused video's
        // reason (in the error colour, so the bar keeps its width).
        let status_line = match &note {
            Some((id, text)) => {
                let id = *id;
                div()
                    .debug_selector(move || id.to_string())
                    .truncate()
                    .text_size(metrics::font_size_xs())
                    .text_color(error)
                    .child(text.clone())
            }
            None => div()
                .debug_selector(|| "call-bar-status".to_string())
                .truncate()
                .text_size(metrics::font_size_xs())
                .text_color(tokens.sidebar_muted)
                .font_features(tabular)
                .child(status.clone()),
        };
        let heading = div()
            .id("call-bar-title")
            .debug_selector(|| "call-bar-title".to_string())
            .flex()
            .flex_col()
            .min_w_0()
            .overflow_hidden()
            // The status may be cut short; the tooltip has all of it.
            .tooltip(tooltip_shared(
                format!(
                    "{} \u{b7} {}",
                    v.title,
                    note.as_ref().map_or(&status, |n| &n.1)
                )
                .into(),
            ))
            // The call window's top strip has the title already.
            .when(!in_window, |d| {
                d.child(
                    div()
                        .truncate()
                        .font_weight(metrics::font_weight_bold())
                        .text_color(tokens.sidebar_text_strong)
                        .child(v.title.clone()),
                )
            })
            .child(status_line);
        // The leading tile (board `.hb`): a handset on a tint of the phase
        // colour. The call window's row has none.
        let tile = (!in_window).then(|| {
            div()
                .debug_selector(|| "call-bar-tile".to_string())
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .size(metrics::LAYOUT_CALL_TILE)
                .rounded(metrics::radius_md())
                .bg(tokens.call_mark(mark))
                .child(
                    Icon::new(IconName::Phone)
                        .size(metrics::ICON_SIZE_LG)
                        .color(mark),
                )
        });
        let mut lead = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .min_w_0()
            .children(tile);
        lead = if in_window {
            // The status takes what the centred controls leave.
            lead.flex_1().child(heading)
        } else {
            // The title never disappears: it keeps this much and truncates, so
            // Leave, which is fixed, stays visible.
            lead.child(heading.min_w(metrics::LAYOUT_CALL_TITLE_MIN))
        };
        if !v.avatars.is_empty() || !self.roster.gone.is_empty() {
            // Avatars overlap (board `.stack`), each ringed in the bar's
            // ground; the speaker's ring is signal. The status line names the
            // speaker and each avatar's tooltip says who and whether muted,
            // so the ring is never the only cue.
            let mut stack = div()
                .debug_selector(|| "call-bar-people".to_string())
                .flex()
                .flex_none()
                .items_center()
                .ml(metrics::SPACE_4);
            // The settled avatar; the arriving and leaving ones wrap it.
            let face = |selector: String, i: usize, a: &CallAvatar| {
                let muted_selector = selector.clone();
                let muted = a.muted.then(|| {
                    div()
                        .debug_selector(move || format!("{muted_selector}-muted"))
                        .absolute()
                        .right(-metrics::SPACE_2)
                        .bottom(-metrics::SPACE_2)
                        .size(metrics::ICON_SIZE_MD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(metrics::radius_full())
                        .bg(tokens.sidebar_background)
                        .child(
                            Icon::new(IconName::MicOff)
                                .size(metrics::ICON_SIZE_SM)
                                .color(error),
                        )
                });
                div()
                    .id(("call-bar-avatar", i))
                    .debug_selector(move || selector)
                    .tooltip(tooltip_shared(a.label.clone().into()))
                    .relative()
                    .size(metrics::LAYOUT_AVATAR_SM)
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(metrics::radius_sm())
                    .map(|d| speaking_ring(d, a.speaking, tokens.signal, tokens.sidebar_background))
                    .bg(tokens.sidebar_active)
                    .text_color(tokens.sidebar_text_strong)
                    .text_size(metrics::font_size_3xs())
                    .font_weight(metrics::font_weight_semibold())
                    .child(a.initials.clone())
                    .children(muted)
            };
            let overlap = |i: usize| {
                if i > 0 {
                    -metrics::SPACE_3
                } else {
                    metrics::SPACE_0
                }
            };
            for (i, a) in v.avatars.iter().enumerate() {
                stack = stack.child(arrive(
                    face(format!("call-bar-avatar-{i}"), i, a),
                    self.roster.arrived.get(&a.id),
                    overlap(i),
                    format!("call-bar-avatar-{i}-fading"),
                ));
            }
            for (j, (epoch, a)) in self.roster.gone.iter().enumerate() {
                let i = v.avatars.len() + j;
                stack = stack.child(leave(
                    face(format!("call-bar-avatar-leaving-{j}"), i, a),
                    epoch,
                    overlap(i),
                ));
            }
            if v.more > 0 {
                stack = stack.child(
                    div()
                        .ml(metrics::SPACE_2)
                        .text_size(metrics::font_size_xs())
                        .text_color(tokens.sidebar_muted)
                        .child(t!(l, "call-bar-more", count = v.more).into_owned()),
                );
            }
            lead = lead.child(stack);
        }
        let mut controls = div()
            .debug_selector(|| "call-bar-controls".to_string())
            .flex()
            .flex_none()
            .items_center()
            .gap(if in_window {
                metrics::SPACE_4
            } else {
                metrics::SPACE_3
            });
        // Passive words where the call window owns the devices: they shrink
        // and truncate before the title does.
        let mut hints = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .min_w_0()
            .overflow_hidden()
            .text_size(metrics::font_size_xs())
            .text_color(tokens.sidebar_muted);
        let mut has_hints = false;
        if let Some(on) = v.camera_on {
            has_hints = true;
            hints = hints.child(
                div()
                    .debug_selector(|| "call-bar-camera".to_string())
                    .min_w_0()
                    .truncate()
                    .child(if on {
                        t!(l, "call-bar-camera-on").into_owned()
                    } else {
                        t!(l, "call-bar-camera-off").into_owned()
                    }),
            );
        }
        if v.controls {
            match v.mute.clone() {
                MuteControl::Button { label, muted } => {
                    let look = if muted { Look::Soft } else { Look::Neutral };
                    let (to, from) = if muted {
                        (IconName::MicOff, IconName::Mic)
                    } else {
                        (IconName::Mic, IconName::MicOff)
                    };
                    let icon = crossfade(
                        "call-bar-mute-fading",
                        self.icons.epoch(Toggle::Mute),
                        from,
                        to,
                        icon_size,
                        control_colors(look, None).1,
                    );
                    let mute = control_frame("call-bar-mute", label, None, look)
                        .child(icon)
                        .pipe_activate(cx, |this, _, cx| this.toggle_mute(cx));
                    controls = controls.child(if v.devices.is_some() {
                        split_button(
                            mute,
                            chevron_control(
                                "call-bar-mic-devices",
                                t!(l, "call-bar-mic-devices").into_owned(),
                                DevicePanel::Audio,
                                cx,
                            ),
                            device_menu.take_if(|m| m.0 == DevicePanel::Audio),
                        )
                        .into_any_element()
                    } else {
                        mute.into_any_element()
                    })
                }
                MuteControl::InCallWindow(text) => {
                    has_hints = true;
                    hints = hints.child(
                        div()
                            .debug_selector(|| "call-bar-mute-hint".to_string())
                            .min_w_0()
                            .truncate()
                            .child(text),
                    );
                }
                MuteControl::Hidden => {}
            }
            if let Some(video) = &v.video {
                for (id, b, camera) in [
                    ("call-bar-camera-toggle", &video.camera, true),
                    ("call-bar-screen-toggle", &video.screen, false),
                ] {
                    // The join forbids it: no button (and no note).
                    if b.hidden {
                        continue;
                    }
                    let icon = match (camera, b.on) {
                        (true, false) => IconName::VideoOff,
                        (true, true) => IconName::Video,
                        (false, false) => IconName::Monitor,
                        (false, true) => IconName::Screen,
                    };
                    let el = if camera {
                        let from = if b.on {
                            IconName::VideoOff
                        } else {
                            IconName::Video
                        };
                        control_frame(id, b.label.clone(), Some(b.on), Look::Neutral).child(
                            crossfade(
                                "call-bar-camera-toggle-fading",
                                self.icons.epoch(Toggle::Camera),
                                from,
                                icon,
                                icon_size,
                                control_colors(Look::Neutral, Some(b.on)).1,
                            ),
                        )
                    } else {
                        icon_control(id, icon, b.label.clone(), Some(b.on), Look::Neutral)
                    };
                    let el = el
                        .when_some(b.note.clone(), |d, n| d.aria_description(n))
                        .pipe_activate(cx, move |this, _, cx| {
                            if camera {
                                this.toggle_camera(cx)
                            } else {
                                this.toggle_screen(cx)
                            }
                        });
                    controls = controls.child(if camera && v.devices.is_some() {
                        split_button(
                            el,
                            chevron_control(
                                "call-bar-camera-devices",
                                t!(l, "call-bar-camera-devices").into_owned(),
                                DevicePanel::Camera,
                                cx,
                            ),
                            device_menu.take_if(|m| m.0 == DevicePanel::Camera),
                        )
                        .into_any_element()
                    } else {
                        el.into_any_element()
                    });
                }
            }
            if v.show_window {
                controls = controls.child(
                    icon_control(
                        "call-bar-show",
                        IconName::External,
                        t!(l, "call-bar-show-window").into_owned(),
                        None,
                        Look::Neutral,
                    )
                    .pipe_activate(cx, |this, _, cx| this.show_window(cx)),
                );
            }
            if v.open_in_browser {
                controls = controls.child(
                    icon_control(
                        "call-bar-browser",
                        IconName::Globe,
                        t!(l, "call-bar-open-in-browser").into_owned(),
                        None,
                        Look::Neutral,
                    )
                    .pipe_activate(cx, |this, _, cx| this.open_in_browser(cx)),
                );
            }
            // Raise hand and React, when the call has gestures: the hand is a
            // toggle (pressed while up), React opens the popover of reactions.
            if let (true, Some(up)) = (in_window, self.gestures) {
                let hand_label = if up {
                    t!(l, "call-bar-hand-lower").into_owned()
                } else {
                    t!(l, "call-bar-hand-raise").into_owned()
                };
                controls = controls.child(
                    icon_control(
                        "call-bar-hand",
                        IconName::Hand,
                        hand_label,
                        Some(up),
                        Look::Neutral,
                    )
                    .pipe_activate(cx, |this, _, cx| this.toggle_hand(cx)),
                );
                // A press while the popover is open already closed it (a press
                // outside): its click must not open it again.
                let react = icon_control(
                    "call-bar-react",
                    IconName::Smile,
                    t!(l, "call-bar-react").into_owned(),
                    Some(self.react_open),
                    Look::Neutral,
                )
                // Capture phase: the popover's press-outside close also runs
                // in capture, after this one (the popover paints later).
                .capture_any_mouse_down(
                    cx.listener(|this, _, _, _| this.react_open_at_down = this.react_open),
                )
                .on_click(cx.listener(|this, ev, _, cx| {
                    if !crate::controls::is_key_release(ev)
                        && !std::mem::take(&mut this.react_open_at_down)
                    {
                        this.toggle_reactions(cx);
                    }
                }))
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    let k = &e.keystroke;
                    if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
                        return;
                    }
                    match k.key.as_str() {
                        "enter" | "space" => {
                            if !e.is_held {
                                this.toggle_reactions(cx);
                            }
                            cx.stop_propagation();
                        }
                        "escape" if this.react_open => {
                            this.close_reactions(cx);
                            cx.stop_propagation();
                        }
                        _ => {}
                    }
                }));
                let mut wrap = div().relative().flex_none().child(react);
                if let Some(menu) = reaction_menu {
                    wrap = wrap.child(menu);
                }
                controls = controls.child(wrap);
            }
            // Add people, in the call window only and when the provider can ring
            // people into a live call.
            if in_window && self.invite {
                controls = controls.child(
                    icon_control(
                        "call-bar-add-people",
                        IconName::Users,
                        t!(l, "call-bar-add-people").into_owned(),
                        None,
                        Look::Neutral,
                    )
                    .track_focus(&self.add_people_focus)
                    .pipe_activate(cx, |this, _, cx| this.add_people(cx)),
                );
            }
            // The call window's Chat (board LiveCall footer): with a known
            // thread it shows or hides the window's chat panel (pressed while
            // open); otherwise it opens the live call's conversation in the
            // main window.
            if in_window {
                let chat_label = match self.chat {
                    None => t!(l, "call-bar-chat").into_owned(),
                    Some(false) => t!(l, "call-bar-chat-show").into_owned(),
                    Some(true) => t!(l, "call-bar-chat-hide").into_owned(),
                };
                controls = controls.child(
                    icon_control(
                        "call-bar-chat",
                        IconName::Message,
                        chat_label,
                        self.chat,
                        Look::Neutral,
                    )
                    .pipe_activate(cx, |this, _, cx| this.open_chat(cx)),
                );
            }
            // The webinar's buttons: neutral, with their words.
            if !in_window {
                let w = self.webinar.clone();
                let buttons = [
                    ("call-bar-hand", w.hand.map(|(l, up)| (l, Some(up)))),
                    (
                        "call-bar-attendees",
                        w.attendees.map(|(l, on)| (l, Some(on))),
                    ),
                    ("call-bar-step-down", w.leave_stage.map(|l| (l, None))),
                ];
                for (id, b) in buttons {
                    let Some((label, toggled)) = b else { continue };
                    let el = div()
                        .id(id)
                        .debug_selector(move || id.to_string())
                        .role(gpui::Role::Button)
                        .aria_label(label.clone())
                        .when_some(toggled, |d, on| {
                            d.aria_toggled(if on {
                                gpui::Toggled::True
                            } else {
                                gpui::Toggled::False
                            })
                        })
                        .flex_none()
                        .flex()
                        .items_center()
                        .h(control)
                        .px(metrics::SPACE_5)
                        .rounded(radius)
                        .text_size(metrics::font_size_sm())
                        .font_weight(metrics::font_weight_semibold())
                        .bg(if toggled == Some(true) {
                            tokens.sidebar_active
                        } else {
                            tokens.sidebar_hover
                        })
                        .text_color(tokens.sidebar_text_strong)
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(focus_style(&theme_colors))
                        .hover(move |s| s.bg(tokens.sidebar_active))
                        .child(label);
                    controls = controls.child(el.pipe_activate(cx, move |_, _, cx| {
                        cx.emit(match id {
                            "call-bar-hand" => CallBarEvent::ToggleHand,
                            "call-bar-attendees" => CallBarEvent::ToggleAttendees,
                            _ => CallBarEvent::LeaveStage,
                        })
                    }));
                }
            }
            // The webinar host's guest link: a neutral text button, like the
            // icon controls but with its words.
            if let Some(g) = self.guest_link.as_ref().filter(|_| !in_window) {
                let label = g.label.clone();
                let enabled = g.enabled;
                let el = div()
                    .id("call-bar-guest-link")
                    .debug_selector(|| "call-bar-guest-link".to_string())
                    .role(gpui::Role::Button)
                    .aria_label(label.clone())
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(control)
                    .px(metrics::SPACE_5)
                    .rounded(radius)
                    .text_size(metrics::font_size_sm())
                    .font_weight(metrics::font_weight_semibold())
                    .bg(tokens.sidebar_hover)
                    .when(enabled, |d| {
                        d.text_color(tokens.sidebar_text_strong)
                            .cursor_pointer()
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(focus_style(&theme_colors))
                            .hover(move |s| s.bg(tokens.sidebar_active))
                    })
                    .when(!enabled, |d| d.text_color(tokens.sidebar_muted))
                    .child(label);
                controls = controls.child(if enabled {
                    el.pipe_activate(cx, |this, _, cx| this.press_guest_link(cx))
                } else {
                    el
                });
            }
            // Leave: the danger button with the hang-up icon and its word
            // (board `btn-danger`), as tall as the controls.
            let leave_label: gpui::SharedString = leave_label(l).into();
            controls = controls.child(
                div()
                    .id("call-bar-leave")
                    .debug_selector(|| "call-bar-leave".to_string())
                    .role(gpui::Role::Button)
                    .aria_label(leave_label.clone())
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .h(control)
                    .px(if in_window {
                        metrics::SPACE_6
                    } else {
                        metrics::SPACE_5
                    })
                    .rounded(radius)
                    .font_weight(metrics::font_weight_semibold())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(focus_style(&theme_colors))
                    .bg(error)
                    .text_color(tokens.danger_text)
                    .hover(move |s| s.bg(tokens.danger_hover))
                    .child(
                        Icon::new(IconName::PhoneOff)
                            .size(metrics::ICON_SIZE_BASE)
                            .color(tokens.danger_text),
                    )
                    .child(leave_label)
                    .pipe_activate(cx, |this, _, cx| this.leave(cx)),
            );
        }
        let bar = div()
            .id("call-bar")
            .debug_selector(|| "call-bar".to_string())
            // Focused only by Open on a call card: a press on the bar must
            // not blur the composer. Its buttons take their focus first.
            .track_focus(&self.focus)
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .focus_visible(focus_style(&theme_colors))
            .role(gpui::Role::Group)
            .aria_label(self.model.title.clone())
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .text_size(metrics::font_size_sm())
            .text_color(tokens.sidebar_text)
            .bg(tokens.sidebar_background);
        if in_window {
            // The bound shortcuts, at the right (board LiveCall footer): the
            // key cap and what it does.
            // A narrow window leaves the room to the controls.
            let wide = crate::call_mini::call_window_wide(window);
            let shortcuts = (wide && !self.shortcuts.is_empty()).then(|| {
                div()
                    .debug_selector(|| "call-bar-shortcuts".to_string())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .min_w_0()
                    .overflow_hidden()
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.sidebar_muted)
                    .children(self.shortcuts.iter().map(|s| {
                        let selector = s.kind.selector();
                        div()
                            .debug_selector(move || selector.to_string())
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .child(crate::keycap::kbd(
                                s.keys.clone(),
                                tokens.sidebar_border,
                                tokens.sidebar_muted,
                                cx,
                            ))
                            .child(s.kind.label(cx))
                    }))
            });
            // Who the call rang and has not answered: one row over the controls,
            // each with its word. One fixed line (the stage reserves it with
            // `call_pending_room`); more people scroll sideways.
            let pending = (!self.pending.is_empty()).then(|| {
                div()
                    .id("call-bar-pending")
                    .debug_selector(|| "call-bar-pending".to_string())
                    .role(gpui::Role::List)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .px(metrics::SPACE_5)
                    .h(metrics::LAYOUT_CALL_PENDING_HEIGHT)
                    .overflow_x_scroll()
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.sidebar_muted)
                    .bg(tokens.sidebar_background)
                    .children(self.pending_rows.iter().enumerate().map(|(i, p)| {
                        div()
                            .id(("call-bar-pending-person", i))
                            .role(gpui::Role::ListItem)
                            .aria_label(p.label.clone())
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(metrics::font_weight_semibold())
                                    .text_color(tokens.sidebar_text_strong)
                                    .child(p.name.clone()),
                            )
                            .child(div().flex_none().child(p.status.clone()))
                    }))
            });
            // The call window's control row: the status at the left, the
            // controls centred, the same space at the right.
            let bar = bar
                .flex_none()
                .w_full()
                .h(metrics::LAYOUT_CALL_BAR_HEIGHT)
                .px(metrics::SPACE_5)
                .border_t_1()
                .border_color(tokens.sidebar_border)
                // The status and its hints share the left half, so the
                // controls stay centred whatever the hints take.
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(metrics::SPACE_5)
                        .child(lead)
                        .when(has_hints, |d| d.child(hints)),
                )
                .child(controls)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .justify_end()
                        .children(shortcuts),
                );
            return div()
                .flex()
                .flex_none()
                .flex_col()
                .w_full()
                .children(pending)
                .child(bar)
                .into_any_element();
        }
        let bar = bar
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .child(lead)
            .child(div().flex_1())
            .when(has_hints, |d| d.child(hints))
            .child(controls);
        // What came of the guest link, in a line inside the bar's own box, in
        // the error colour (an alert) when it failed, else a status.
        let error_colour = cx.theme().status().error;
        let note = self
            .guest_link
            .as_ref()
            .and_then(|g| g.note.as_ref())
            .map(|n| {
                div()
                    .id("call-bar-guest-link-status")
                    .debug_selector(|| "call-bar-guest-link-status".to_string())
                    .role(if n.failed {
                        gpui::Role::Alert
                    } else {
                        gpui::Role::Status
                    })
                    .aria_label(n.text.clone())
                    .px(metrics::SPACE_5)
                    .pb(metrics::SPACE_4)
                    .rounded_b(metrics::radius_lg())
                    .bg(tokens.sidebar_background)
                    .text_size(metrics::font_size_xs())
                    .text_color(if n.failed {
                        guest_link_failure_color(&tokens, error_colour)
                    } else {
                        tokens.sidebar_muted
                    })
                    .child(n.text.clone())
            });
        // A refused hand or leave of the stage: an alert under the role line.
        let failed = self.webinar.failed.clone().map(|text| {
            div()
                .id("call-bar-webinar-failed")
                .debug_selector(|| "call-bar-webinar-failed".to_string())
                .role(gpui::Role::Alert)
                .aria_label(text.clone())
                .px(metrics::SPACE_5)
                .pb(metrics::SPACE_4)
                .when(note.is_none(), |d| d.rounded_b(metrics::radius_lg()))
                .bg(tokens.sidebar_background)
                .text_size(metrics::font_size_xs())
                .text_color(guest_link_failure_color(&tokens, error_colour))
                .child(text)
        });
        // The webinar role: a status line, above the guest link's.
        let role = self.role_note.as_ref().map(|n| {
            div()
                .id("call-bar-role")
                .debug_selector(|| "call-bar-role".to_string())
                .role(gpui::Role::Status)
                .aria_label(n.text.clone())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .px(metrics::SPACE_5)
                .pb(metrics::SPACE_4)
                .when(failed.is_none() && note.is_none(), |d| {
                    d.rounded_b(metrics::radius_lg())
                })
                .bg(tokens.sidebar_background)
                .text_size(metrics::font_size_xs())
                .text_color(tokens.sidebar_text)
                .child(div().min_w_0().child(n.text.clone()))
                .children(n.close.clone().map(|label| {
                    div()
                        .id("call-bar-role-close")
                        .debug_selector(|| "call-bar-role-close".to_string())
                        .role(gpui::Role::Button)
                        .aria_label(label.clone())
                        .flex_none()
                        .px(metrics::SPACE_3)
                        .rounded(metrics::radius_sm())
                        .font_weight(metrics::font_weight_semibold())
                        .text_color(tokens.sidebar_text_strong)
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(focus_style(&theme_colors))
                        .hover(move |s| s.bg(tokens.sidebar_hover))
                        .child(label)
                        .pipe_activate(cx, |this, _, cx| this.close_role_note(cx))
                }))
        });
        let bar = match (role, failed, note) {
            (None, None, None) => bar
                .rounded(metrics::radius_lg())
                .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
                .into_any_element(),
            // The bar's ground and corners go to a column holding the bar's row
            // and the notes, so the notes sit inside the same box.
            (role, failed, note) => div()
                .debug_selector(|| "call-bar-box".to_string())
                .flex()
                .flex_col()
                .rounded(metrics::radius_lg())
                .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
                .child(bar.rounded_t(metrics::radius_lg()))
                .children(role)
                .children(failed)
                .children(note)
                .into_any_element(),
        };
        let root = div()
            .flex()
            .flex_none()
            .flex_col()
            .w_full()
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_3)
            .child(bar);
        if self.slides {
            slide_down(root, !self.entrance.is_empty())
        } else {
            root.into_any_element()
        }
    }
}

/// Text colour of the guest-link failure note, drawn on `sidebar_background`:
/// the error colour when it reads there (contrast >= 4.5), else the strong
/// sidebar text.
#[doc(hidden)]
// design: allow return type, not a colour literal
pub fn guest_link_failure_color(tokens: &themes::ParlaTokens, error: gpui::Hsla) -> gpui::Hsla {
    if themes::contrast(error, tokens.sidebar_background) >= 4.5 {
        error
    } else {
        tokens.sidebar_text_strong
    }
}

//! The running call's pill (board CallTopPill): a live dot, the time since the
//! call started and who is in it, then Mute and Leave. A press on the pill
//! opens a panel under it with the people, the rest of the controls and a
//! full-width Leave. Nothing else of a call is drawn in the main window: its
//! video lives in the call window and the mini window.
//!
//! [`CALL_PILL_PLACE`] is the one place that says where the pill sits: the
//! title bar where Parla draws one, else the right end of the centre pane's
//! header row.
//!
//! Like [`crate::CallBar`] it is a plain view over a [`CallBarModel`], emits
//! [`CallBarEvent`] and repaints on a model change or, while the call is live,
//! at most once a second through a one-shot timer.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, FontFeatureTag, FontFeatures,
    Global, IntoElement, KeyDownEvent, MouseButton, Pixels, Render, ScrollHandle, SharedString,
    Task, WeakEntity, Window, WindowId, div, prelude::*,
};
use themes::{ActiveTheme, metrics, parla_tokens};

use crate::badge::initials_shared;
use crate::call_bar::{
    CallBarEvent, CallBarLayout, CallBarModel, CallBarPhase, CallPerson, DeviceMenuView,
    DevicePanel, DeviceRow, MuteControl, VideoButton, VideoControl, call_bar_layout, device_row,
    device_row_height, muted_ground, speaking_ring, split_button, until_next_second,
};
use crate::call_card::live_pill;
use crate::call_motion::{
    IconFades, Marks, Roster, Toggle, arrive, crossfade, leave, once, quiet, resize,
};
use crate::controls::{floating, focus_style, on_activate};
use crate::icon::{Icon, IconName};
use crate::message_row::avatar_decorative;
use crate::motion;
use crate::reactions::tooltip_shared;

/// Most avatars the pill shows before "+N".
const MAX_PILL_AVATARS: usize = 3;

/// Avatars the pill keeps in a title bar short of room: this user and one more.
const FEW_PILL_AVATARS: usize = 2;

/// Rows of people the panel shows before it scrolls.
const PANEL_ROWS: usize = 5;

/// Where the pill sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallPillPlace {
    /// In the title bar Parla draws, before the bell.
    Titlebar,
    /// At the right end of the centre pane's header row.
    Header,
}

/// The pill's place on this platform. Windows and Linux keep the system's
/// title bar, so the pill takes the header row there.
pub const CALL_PILL_PLACE: CallPillPlace = if cfg!(target_os = "macos") {
    CallPillPlace::Titlebar
} else {
    CallPillPlace::Header
};

/// The pill of each window that shows it in its header row.
#[derive(Default)]
struct HeaderPills(Vec<(WindowId, WeakEntity<CallPill>)>);

impl Global for HeaderPills {}

/// Puts `pill` at the right end of the header row in `window` (`None`: no
/// call). The caller repaints the window.
pub fn set_header_call_pill(window: WindowId, pill: Option<&Entity<CallPill>>, cx: &mut App) {
    let pills = &mut cx.default_global::<HeaderPills>().0;
    pills.retain(|(w, p)| *w != window && p.upgrade().is_some());
    if let Some(p) = pill {
        pills.push((window, p.downgrade()));
    }
}

/// The pill a header row in `window` ends with; `None` without a call, and
/// always where the pill sits in the title bar.
pub fn header_call_pill(window: &Window, cx: &App) -> Option<Entity<CallPill>> {
    let id = window.window_handle().window_id();
    cx.try_global::<HeaderPills>()?
        .0
        .iter()
        .find(|(w, _)| *w == id)
        .and_then(|(_, p)| p.upgrade())
}

/// A header row `width` wide has no room for the pill beside everything else:
/// the pill hides its avatars and the row what says the call again.
pub(crate) fn header_is_narrow(width: Pixels) -> bool {
    width < metrics::LAYOUT_CALL_PILL_ROW_NARROW
}

/// A header row `width` wide has no room for its people, star and other
/// buttons beside the pill either.
pub(crate) fn header_is_tight(width: Pixels) -> bool {
    width < metrics::LAYOUT_CALL_PILL_TIGHT
}

/// A header row `width` wide, beside a side panel, is under the centre pane's
/// minimum: the pill's chevron goes too, before it paints over Mute.
pub(crate) fn header_is_bare(width: Pixels) -> bool {
    width < metrics::LAYOUT_CENTER_MIN
}

/// What the pill shows beside the call's state, Mute and Leave.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PillFit {
    /// Most avatars before "+N"; none hides them all.
    faces: usize,
    chevron: bool,
}

impl PillFit {
    const FULL: Self = Self {
        faces: MAX_PILL_AVATARS,
        chevron: true,
    };

    /// In a header row `width` wide.
    fn in_row(width: Pixels) -> Self {
        Self {
            faces: if header_is_narrow(width) {
                0
            } else {
                MAX_PILL_AVATARS
            },
            chevron: !header_is_bare(width),
        }
    }

    /// In a title bar with `room` for the pill.
    fn in_room(room: Pixels) -> Self {
        Self {
            faces: if room >= metrics::LAYOUT_CALL_PILL_MAX {
                MAX_PILL_AVATARS
            } else if room >= metrics::LAYOUT_CALL_PILL_FEW {
                FEW_PILL_AVATARS
            } else {
                0
            },
            chevron: room >= metrics::LAYOUT_CALL_PILL_COMPACT,
        }
    }
}

/// How many times faster than the text beside it the pill gives way in a
/// conversation's header row: its words go before the name is cut.
const PILL_GIVES_FIRST: f32 = 1000.0;

/// The pill's place in a conversation's header row. It gives way first, down
/// to its mark, chevron (unless the row is bare), Mute and Leave.
pub(crate) fn header_row_slot(
    pill: gpui::Entity<CallPill>,
    chevron: bool,
    two_marks: bool,
) -> gpui::Div {
    // The pill's hairlines and padding, then the main button's.
    let mut least = metrics::LAYOUT_CALL_PILL_BUTTON * 2.0
        + metrics::SPACE_1 * 3.0
        + metrics::SPACE_2 * 2.0
        + metrics::SPACE_4 * 2.0
        + metrics::SPACE_3
        + metrics::ICON_SIZE_SM;
    if chevron {
        least += metrics::SPACE_4 + metrics::ICON_SIZE_SM;
    }
    if two_marks {
        least += metrics::SPACE_4 + metrics::ICON_SIZE_SM;
    }
    let mut slot = div().flex().min_w(least).child(pill);
    slot.style().flex_shrink = Some(PILL_GIVES_FIRST);
    slot
}

/// The pill's height: its label's line and the border, when they outgrow the
/// design's.
fn pill_height() -> Pixels {
    metrics::ruled_rows(
        metrics::LAYOUT_CALL_PILL_HEIGHT,
        &[metrics::font_size_xs()],
        2,
    )
}

/// A person's row in the panel, which grows with the name's line.
fn person_row_height() -> Pixels {
    metrics::text_rows(metrics::LAYOUT_CALL_PILL_ROW, &[metrics::font_size_sm()])
}

/// The bottom of a pill centred in its row at the window's top, until a paint
/// tells the real one.
fn resting_bottom() -> Pixels {
    let row = match CALL_PILL_PLACE {
        CallPillPlace::Titlebar => metrics::layout_titlebar(),
        CallPillPlace::Header => metrics::LAYOUT_HEADER,
    };
    ((row + pill_height()) / 2.0).ceil()
}

/// The rows of each group of the picker: microphones, speakers, cameras.
fn device_counts(menu: &DeviceMenuView, panel: DevicePanel) -> [usize; 3] {
    match panel {
        DevicePanel::Audio => [menu.inputs.len(), menu.outputs.len(), 0],
        DevicePanel::Camera => [0, 0, menu.cameras.len()],
    }
}

/// The group and the place in it of the picker's row `row`.
fn device_place(counts: [usize; 3], mut row: usize) -> Option<(usize, usize)> {
    for (group, n) in counts.into_iter().enumerate() {
        if row < n {
            return Some((group, row));
        }
        row -= n;
    }
    None
}

/// The ground of a panel control and its ground under the pointer. A pressed
/// toggle (`on`) stays pressed under it.
fn control_grounds(
    on: Option<bool>,
    alert: bool,
    colors: &themes::ThemeColors,
    tokens: &themes::ParlaTokens,
) -> (gpui::Hsla, gpui::Hsla) {
    if alert {
        (muted_ground(tokens), tokens.danger_soft_hover)
    } else if on == Some(true) {
        (colors.element_selected, colors.element_selected)
    } else {
        (tokens.bg_sunken, colors.element_hover)
    }
}

/// The pill's panel opened or closed (a host with native views hides them
/// while it is open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallPillEvent {
    Panel(bool),
}

pub struct CallPill {
    model: CallBarModel,
    /// This user, when the host knows who that is: the last avatar and row.
    me: Option<CallPerson>,
    open: bool,
    /// The panel was open when the mouse went down on the pill: that press
    /// already closed it (a press outside), so its click must not reopen it.
    open_at_down: bool,
    /// The main button.
    focus: FocusHandle,
    /// The picker's rows in order, microphones first. The first is focused
    /// when the picker opens.
    device_focus: Vec<FocusHandle>,
    devices_scroll: ScrollHandle,
    /// The row that had the focus at the last paint: a change scrolls to it.
    device_shown: Option<usize>,
    /// The chevrons (microphone, camera): a pick or Escape hands the focus
    /// back to the one that opened the list.
    chevrons: [FocusHandle; 2],
    /// The panel's mute button: where the focus of a list that went goes
    /// when there is no microphone arrow.
    mute_focus: FocusHandle,
    /// Move the focus into the picker on the next paint.
    focus_picker: bool,
    /// The people list, a tab stop only while it scrolls.
    people_focus: FocusHandle,
    people_scroll: ScrollHandle,
    /// Where the pill sits, for the ground its text is on.
    place: CallPillPlace,
    /// What it has room for, from a host that knows its room.
    fit: PillFit,
    /// Where the pill ends in the window, as last painted: the panel under it
    /// has the rest of the height.
    bottom: Rc<Cell<Pixels>>,
    /// The one-shot that repaints the time at the next whole second.
    tick: Option<Task<()>>,
    /// Tabular numerals, so the running time does not jitter (built once).
    tabular: FontFeatures,
    /// How many times the pill has rendered (a test hook).
    renders: usize,
    /// The pill has been painted: only its first paint fades it in.
    shown: bool,
    entrance: Marks<()>,
    /// The pill faded in: it keeps the fading wrapper.
    fades: bool,
    roster: Roster<CallPerson>,
    icons: IconFades,
}

impl EventEmitter<CallBarEvent> for CallPill {}
impl EventEmitter<CallPillEvent> for CallPill {}

impl CallPill {
    pub fn new(model: CallBarModel, me: Option<CallPerson>, cx: &mut Context<Self>) -> Self {
        Self {
            model,
            me,
            open: false,
            open_at_down: false,
            focus: cx.focus_handle().tab_stop(true),
            device_focus: Vec::new(),
            devices_scroll: ScrollHandle::new(),
            device_shown: None,
            chevrons: [
                cx.focus_handle().tab_stop(true),
                cx.focus_handle().tab_stop(true),
            ],
            mute_focus: cx.focus_handle().tab_stop(true),
            focus_picker: false,
            people_focus: cx.focus_handle().tab_stop(true),
            people_scroll: ScrollHandle::new(),
            place: CALL_PILL_PLACE,
            fit: PillFit::FULL,
            bottom: Rc::new(Cell::new(resting_bottom())),
            tick: None,
            tabular: FontFeatures::new([(FontFeatureTag::expect_valid(*b"tnum"), 1)]),
            renders: 0,
            shown: false,
            entrance: Marks::default(),
            fades: false,
            roster: Roster::default(),
            icons: IconFades::default(),
        }
    }

    /// Takes the call's state; repaints only when it differs.
    pub fn set_call(
        &mut self,
        model: CallBarModel,
        me: Option<CallPerson>,
        cx: &mut Context<Self>,
    ) {
        if self.model != model || self.me != me {
            let asked = |m: &CallBarModel| m.devices.as_ref().and_then(|d| d.open);
            let was_open = asked(&self.model);
            self.model = model;
            self.me = me;
            let open = asked(&self.model);
            self.focus_picker |= self.open && open.is_some() && open != was_open;
            cx.notify();
        }
    }

    /// Takes the width of the header row the pill sits in; repaints only when
    /// that changes what the pill shows.
    pub fn set_row(&mut self, width: Pixels, cx: &mut Context<Self>) {
        self.set_fit(CallPillPlace::Header, PillFit::in_row(width), cx);
    }

    /// Takes the most width a title bar gives the pill; repaints only when
    /// that changes what the pill shows.
    pub fn set_room(&mut self, room: Pixels, cx: &mut Context<Self>) {
        self.set_fit(CallPillPlace::Titlebar, PillFit::in_room(room), cx);
    }

    fn set_fit(&mut self, place: CallPillPlace, fit: PillFit, cx: &mut Context<Self>) {
        if (self.place, self.fit) != (place, fit) {
            (self.place, self.fit) = (place, fit);
            cx.notify();
        }
    }

    /// The panel is open.
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// How many times the pill has rendered (tests).
    pub fn renders(&self) -> usize {
        self.renders
    }

    /// The elapsed-time timer is armed (tests).
    pub fn timer_armed(&self) -> bool {
        self.tick.is_some()
    }

    /// Opens or closes the panel. Closing it closes the device picker in it.
    pub fn set_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.open == open {
            return;
        }
        self.open = open;
        if !open && self.picking() {
            cx.emit(CallBarEvent::CloseDevices);
        }
        cx.emit(CallPillEvent::Panel(open));
        cx.notify();
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.set_open(!self.open, cx);
    }

    /// The list the panel shows. A camera list whose camera button went with
    /// the call's video counts as closed.
    fn open_panel(&self) -> Option<DevicePanel> {
        let camera_button = self.model.phase != CallBarPhase::Leaving
            && (self.model.video.as_ref()).is_some_and(|v| v.camera != VideoControl::Unavailable);
        (self.model.devices.as_ref().and_then(|d| d.open))
            .filter(|p| *p != DevicePanel::Camera || camera_button)
    }

    /// The device picker is open.
    fn picking(&self) -> bool {
        self.open_panel().is_some()
    }

    /// The pill's accessible name: the call, its time or phase, how many
    /// people, and what a press does.
    pub fn label(&self, cx: &App) -> String {
        let v = call_bar_layout(&self.model, cx);
        let l = i18n::Translate::localizer(cx);
        let status = match &v.elapsed {
            Some(e) => format!("{e}, {}", self.count(cx)),
            None if self.model.phase == CallBarPhase::Live => self.count(cx),
            None => v.status,
        };
        let status = self.lost().fold(status, |status, why| {
            format!("{status}, {}", why.trim_end_matches('.'))
        });
        t!(l, "call-pill-label", title = v.title, status = status).into_owned()
    }

    /// A lost device while the call still connects: the pill shows both marks.
    pub fn two_marks(&self) -> bool {
        self.model.phase != CallBarPhase::Live && self.lost().next().is_some()
    }

    /// Why the microphone and the speaker are lost, for those that are.
    fn lost(&self) -> impl Iterator<Item = &SharedString> {
        self.model.mic_lost.iter().chain(&self.model.speaker_lost)
    }

    fn count(&self, cx: &App) -> String {
        let l = i18n::Translate::localizer(cx);
        t!(l, "call-bar-participants", count = self.model.participants).into_owned()
    }

    fn sync_tick(&mut self, cx: &mut Context<Self>) {
        let counting = self.model.phase == CallBarPhase::Live && self.model.started.is_some();
        if !counting || crate::motion(cx) == crate::Motion::Frozen {
            self.tick = None;
        } else if self.tick.is_none() {
            let wait = until_next_second(cx);
            self.tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |p, cx| {
                    // Cleared first: the repaint arms the next one if still live.
                    p.tick = None;
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    /// Scrolls the people list for a key; false for a key it does not take.
    fn scroll_people(&self, key: &str) -> bool {
        let max = self.people_scroll.max_offset().y;
        let mut offset = self.people_scroll.offset();
        offset.y = match key {
            "up" => offset.y + person_row_height(),
            "down" => offset.y - person_row_height(),
            "home" => gpui::Pixels::ZERO,
            "end" => -max,
            _ => return false,
        }
        .min(gpui::Pixels::ZERO)
        .max(-max);
        self.people_scroll.set_offset(offset);
        true
    }

    /// Gives each row of the picker its focus handle, moves the focus into a
    /// picker that just opened and scrolls to a row the keyboard focused. A
    /// focused row that went hands the focus to something still drawn.
    fn sync_devices(&mut self, v: &CallBarLayout, window: &mut Window, cx: &mut Context<Self>) {
        let opened = std::mem::take(&mut self.focus_picker);
        let inside = self.device_focus.iter().position(|f| f.is_focused(window));
        let shown = self.open_panel().filter(|_| self.open);
        let Some((menu, panel)) = v.devices.as_ref().zip(shown) else {
            self.device_shown = None;
            if self.open && inside.is_some() {
                let to = match v.mute {
                    MuteControl::Button { .. } if v.controls && v.devices.is_some() => {
                        &self.chevrons[DevicePanel::Audio as usize]
                    }
                    MuteControl::Button { .. } if v.controls => &self.mute_focus,
                    _ => &self.focus,
                };
                window.focus(to, cx);
            }
            return;
        };
        let counts = device_counts(menu, panel);
        self.device_focus
            .resize_with(counts.iter().sum(), || cx.focus_handle().tab_stop(true));
        if opened && let Some(first) = self.device_focus.first() {
            self.devices_scroll.set_offset(Default::default());
            window.focus(first, cx);
        } else if inside.is_some_and(|row| row >= self.device_focus.len()) {
            let arrow = &self.chevrons[panel as usize];
            window.focus(self.device_focus.last().unwrap_or(arrow), cx);
        }
        let focused = self.device_focus.iter().position(|f| f.is_focused(window));
        if focused != self.device_shown {
            self.device_shown = focused;
            // Not under a press, whose release would land on another row.
            if let Some(row) = focused.filter(|_| window.last_input_was_keyboard()) {
                self.scroll_to_device(panel, counts, row);
            }
        }
    }

    /// Scrolls the picker by the least that shows its row `row`, a group's
    /// first one with its heading.
    fn scroll_to_device(&self, panel: DevicePanel, counts: [usize; 3], row: usize) {
        let list = &self.devices_scroll;
        let Some((group, i)) = device_place(counts, row) else {
            return;
        };
        // The camera list's one group is its first child, not the third.
        let shown_group = if panel == DevicePanel::Camera {
            0
        } else {
            group
        };
        let Some(b) = list.bounds_for_item(shown_group) else {
            return;
        };
        // A group is its heading, then its rows.
        let below = counts[group] - 1 - i;
        let bottom = b.bottom() - device_row_height() * below as f32;
        let top = if i == 0 {
            b.top()
        } else {
            bottom - device_row_height()
        };
        let (view, mut offset) = (list.bounds(), list.offset());
        if top + offset.y < view.top() {
            offset.y = view.top() - top;
        } else if bottom + offset.y > view.bottom() {
            offset.y = view.bottom() - bottom;
        }
        list.set_offset(offset);
    }

    /// Moves the focus in the picker for a key; false for a key it does not
    /// take.
    fn move_in_devices(&self, key: &str, window: &mut Window, cx: &mut App) -> bool {
        let Some(at) = self.device_focus.iter().position(|f| f.is_focused(window)) else {
            return false;
        };
        let last = self.device_focus.len() - 1;
        let to = match key {
            "up" => at.saturating_sub(1),
            "down" => (at + 1).min(last),
            "home" => 0,
            "end" => last,
            _ => return false,
        };
        window.focus(&self.device_focus[to], cx);
        true
    }

    /// How many of the others get an avatar; this user keeps the last one.
    fn others_shown(&self) -> usize {
        self.fit
            .faces
            .saturating_sub(usize::from(self.me.is_some()))
    }

    /// Marks the pill's first paint, who came or went among its avatars, and
    /// the mute and camera toggles.
    fn sync_motion(&mut self, v: &CallBarLayout, window: &Window, cx: &mut Context<Self>) {
        let quiet = quiet(window, cx);
        if !std::mem::replace(&mut self.shown, true) && !quiet {
            self.fades = true;
            self.entrance.start(
                (),
                (),
                metrics::duration_base(),
                |p: &mut Self| &mut p.entrance,
                cx,
            );
        }
        let (others, any) = (self.others_shown(), self.fit.faces > 0);
        let people = self
            .model
            .people
            .iter()
            .enumerate()
            .map(|(i, p)| (p.id.clone(), (i < others).then(|| p.clone())))
            .chain(
                self.me
                    .iter()
                    .map(|p| (p.id.clone(), any.then(|| p.clone()))),
            )
            .collect();
        let own = self.me.as_ref().map(|p| p.id.clone());
        self.roster.sync(
            people,
            own.as_ref(),
            false,
            quiet,
            |p: &mut Self| &mut p.roster.arrived,
            |p: &mut Self| &mut p.roster.gone,
            cx,
        );
        let muted = match v.mute {
            // A lost microphone draws muted: the fade follows what is drawn.
            MuteControl::Button { muted, .. } => Some(muted || self.model.mic_lost.is_some()),
            MuteControl::InCallWindow(_) | MuteControl::Hidden => None,
        };
        let camera = v.video.as_ref().map(|v| v.camera.on);
        self.icons
            .sync(muted, camera, quiet, |p: &mut Self| &mut p.icons.marks, cx);
    }

    /// The people of the panel: those in the call, then this user.
    fn people_rows(&self, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let error = theme.status().error;
        let l = i18n::Translate::localizer(&**cx);
        // The lines of a lost device take height from the list too.
        let scrolls = self.model.people.len() + usize::from(self.me.is_some()) > PANEL_ROWS
            || self.lost().next().is_some();
        let you: SharedString = t!(l, "call-pill-you").into_owned().into();
        let mut list = div()
            .id("call-pill-people")
            .debug_selector(|| "call-pill-people".to_string())
            .role(gpui::Role::List)
            .aria_label(t!(l, "call-pill-people").into_owned())
            .flex()
            .flex_col()
            .max_h(person_row_height() * PANEL_ROWS as f32)
            .overflow_y_scroll()
            .track_scroll(&self.people_scroll)
            // The keyboard reaches the people under the fold.
            .when(scrolls, |d| {
                d.track_focus(&self.people_focus)
                    .rounded(metrics::radius_sm())
                    .focus_visible(focus_style(colors))
                    .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                        if this.scroll_people(&e.keystroke.key) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    }))
            });
        // A lost microphone shows this user muted, as the button does.
        let rows = self
            .model
            .people
            .iter()
            .map(|p| (p, p.name.clone(), p.muted))
            .chain(
                self.me
                    .iter()
                    .map(|p| (p, you.clone(), p.muted || self.model.mic_lost.is_some())),
            );
        for (i, (p, name, muted)) in rows.enumerate() {
            let state = if muted {
                Some((t!(l, "call-pill-muted").into_owned(), error))
            } else if p.speaking {
                Some((t!(l, "call-pill-speaking").into_owned(), colors.text_muted))
            } else {
                None
            };
            list = list.child(
                div()
                    .id(("call-pill-person", i))
                    .debug_selector(move || format!("call-pill-person-{i}"))
                    .role(gpui::Role::ListItem)
                    .aria_label(match &state {
                        Some((s, _)) => [name.as_ref(), s.as_str()].join(", "),
                        None => name.to_string(),
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .h(person_row_height())
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    // The speaker's ring, a gap off the avatar; the word beside
                    // it says it too.
                    .child(
                        div()
                            .flex_none()
                            .p(metrics::SPACE_1)
                            .rounded(metrics::radius_floating())
                            .map(|d| {
                                speaking_ring(
                                    d,
                                    p.speaking,
                                    tokens.signal,
                                    gpui::transparent_black(),
                                )
                            })
                            .child(avatar_decorative(
                                p.name.clone(),
                                initials_shared(&p.name),
                                theme,
                                metrics::LAYOUT_AVATAR_MD,
                                None,
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(metrics::font_weight_semibold())
                            .child(name),
                    )
                    .children(state.map(|(text, color)| {
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(metrics::SPACE_2)
                            .text_size(metrics::font_size_xs())
                            .text_color(color)
                            .when(muted, |d| {
                                d.child(
                                    Icon::new(IconName::MicOff)
                                        .size(metrics::ICON_SIZE_SM)
                                        .color(color),
                                )
                            })
                            .child(text)
                    })),
            );
        }
        list.into_any_element()
    }

    /// The device picker, in the place of the people: microphones and
    /// speakers, or cameras, according to the arrow that opened it.
    fn device_rows(
        &self,
        menu: &DeviceMenuView,
        panel: DevicePanel,
        cx: &Context<Self>,
    ) -> AnyElement {
        let colors = *cx.theme().colors();
        let l = i18n::Translate::localizer(&**cx);
        let heading = |text: String| {
            div()
                .flex_none()
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_2)
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text_muted)
                .child(text)
        };
        let speakers = menu.inputs.len();
        let group = |id: &'static str,
                     label: String,
                     first: usize,
                     rows: &[DeviceRow],
                     pick: fn(Option<SharedString>) -> CallBarEvent| {
            let mut group = div()
                .id(id)
                .role(gpui::Role::Group)
                .aria_label(label.clone())
                .flex()
                .flex_col()
                .flex_none()
                .child(heading(label));
            for (i, r) in rows.iter().enumerate() {
                let device = r.device.clone();
                let row = device_row((id, i), r, &colors);
                let row = match self.device_focus.get(first + i) {
                    Some(focus) => row.track_focus(focus),
                    None => row,
                };
                group = group.child(on_activate(row, cx, move |this, window, cx| {
                    // The pick closes the picker and its rows go: the focus
                    // returns to the arrow that opened it.
                    window.focus(&this.chevrons[panel as usize], cx);
                    cx.emit(pick(device.clone()));
                }));
            }
            group
        };
        let list = div()
            .id("call-pill-devices-list")
            .debug_selector(|| "call-pill-devices-list".to_string())
            .flex()
            .flex_col()
            // The one part of the panel that gives way in a short window.
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.devices_scroll)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if this.move_in_devices(&e.keystroke.key, window, cx) {
                    cx.stop_propagation();
                }
            }));
        match panel {
            DevicePanel::Audio => list
                .child(group(
                    "call-pill-input",
                    t!(l, "call-bar-device-input").into_owned(),
                    0,
                    &menu.inputs,
                    CallBarEvent::PickInput,
                ))
                .child(group(
                    "call-pill-output",
                    t!(l, "call-bar-device-output").into_owned(),
                    speakers,
                    &menu.outputs,
                    CallBarEvent::PickOutput,
                )),
            DevicePanel::Camera => list.child(group(
                "call-pill-video-input",
                t!(l, "call-bar-device-camera").into_owned(),
                0,
                &menu.cameras,
                CallBarEvent::PickCamera,
            )),
        }
        .into_any_element()
    }

    /// The controls of the panel in a row of equal buttons.
    fn panel_controls(&self, v: &CallBarLayout, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let colors = *theme.colors();
        let tokens = parla_tokens(theme);
        let error = theme.status().error;
        let l = i18n::Translate::localizer(&**cx);
        // `alert`: muted, in the error tint. `on`: a toggle that is pressed.
        // `fade`: the icon crossfades from the given one while marked.
        let control = |id: &'static str,
                       icon: IconName,
                       fade: Option<(&'static str, Toggle, IconName)>,
                       label: String,
                       on: Option<bool>,
                       alert: bool,
                       event: CallBarEvent,
                       closes: bool| {
            let (bg, over) = control_grounds(on, alert, &colors, &tokens);
            let fg = if alert { error } else { colors.text };
            on_activate(
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .h(metrics::LAYOUT_CALL_PILL_CONTROL)
                    .rounded(metrics::radius_floating())
                    .bg(bg)
                    .hover(move |s| s.bg(over))
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(focus_style(&colors))
                    .tooltip(tooltip_shared(label.clone().into()))
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .when_some(on, |d, on| {
                        d.aria_toggled(if on {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                    })
                    .child(match fade {
                        Some((selector, toggle, from)) => crossfade(
                            selector,
                            self.icons.epoch(toggle),
                            from,
                            icon,
                            metrics::ICON_SIZE_LG,
                            fg,
                        ),
                        None => Icon::new(icon)
                            .size(metrics::ICON_SIZE_LG)
                            .color(fg)
                            .into_any_element(),
                    }),
                cx,
                move |this, window, cx| {
                    cx.emit(event.clone());
                    if closes {
                        // This button goes with the panel.
                        window.focus(&this.focus, cx);
                        this.set_open(false, cx);
                    }
                },
            )
        };
        let open_panel = v.devices.as_ref().and_then(|d| d.open);
        let chevron = |id: &'static str, label: String, panel: DevicePanel| {
            let open = open_panel == Some(panel);
            let (bg, over) = control_grounds(Some(open), false, &colors, &tokens);
            on_activate(
                div()
                    .id(id)
                    .debug_selector(move || id.to_string())
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(metrics::SPACE_7)
                    .h(metrics::LAYOUT_CALL_PILL_CONTROL)
                    .rounded_r(metrics::radius_floating())
                    .bg(bg)
                    .hover(move |s| s.bg(over))
                    .cursor_pointer()
                    .track_focus(&self.chevrons[panel as usize])
                    .focus_visible(focus_style(&colors))
                    .tooltip(tooltip_shared(label.clone().into()))
                    .role(gpui::Role::Button)
                    .aria_label(label)
                    .aria_expanded(open)
                    .child(
                        Icon::new(IconName::ChevDown)
                            .size(metrics::ICON_SIZE_SM)
                            .color(colors.text),
                    ),
                cx,
                move |_, _, cx| cx.emit(CallBarEvent::ToggleDevices(panel)),
            )
        };
        let mut row = div()
            .debug_selector(|| "call-pill-controls".to_string())
            .flex()
            .flex_none()
            .gap(metrics::SPACE_3);
        if let MuteControl::Button { label, muted } = &v.mute {
            let (label, muted) = mute_look(label, *muted, self.model.mic_lost.as_ref(), cx);
            let (icon, from) = if muted {
                (IconName::MicOff, IconName::Mic)
            } else {
                (IconName::Mic, IconName::MicOff)
            };
            let mute = control(
                "call-pill-panel-mute",
                icon,
                Some(("call-pill-panel-mute-fading", Toggle::Mute, from)),
                label,
                None,
                muted,
                CallBarEvent::ToggleMute,
                false,
            )
            .track_focus(&self.mute_focus);
            row = row.child(if v.devices.is_some() {
                split_button(
                    mute,
                    chevron(
                        "call-pill-mic-devices",
                        t!(l, "call-bar-mic-devices").into_owned(),
                        DevicePanel::Audio,
                    ),
                    None,
                )
                .flex_1()
                .into_any_element()
            } else {
                mute.into_any_element()
            });
        }
        if let Some(video) = &v.video {
            let button = |id, b: &VideoButton, icon, fade, event| {
                (!b.hidden).then(|| {
                    control(
                        id,
                        icon,
                        fade,
                        b.label.clone(),
                        Some(b.on),
                        false,
                        event,
                        false,
                    )
                })
            };
            if let Some(camera) = button(
                "call-pill-camera",
                &video.camera,
                if video.camera.on {
                    IconName::Video
                } else {
                    IconName::VideoOff
                },
                Some((
                    "call-pill-camera-fading",
                    Toggle::Camera,
                    if video.camera.on {
                        IconName::VideoOff
                    } else {
                        IconName::Video
                    },
                )),
                CallBarEvent::ToggleCamera,
            ) {
                row = row.child(if v.devices.is_some() {
                    split_button(
                        camera,
                        chevron(
                            "call-pill-camera-devices",
                            t!(l, "call-bar-camera-devices").into_owned(),
                            DevicePanel::Camera,
                        ),
                        None,
                    )
                    .flex_1()
                    .into_any_element()
                } else {
                    camera.into_any_element()
                });
            }
            row = row.children(button(
                "call-pill-screen",
                &video.screen,
                IconName::Screen,
                None,
                CallBarEvent::ToggleScreen,
            ));
        }
        if v.show_window {
            row = row.child(control(
                "call-pill-window",
                IconName::External,
                None,
                t!(l, "call-bar-show-window").into_owned(),
                None,
                false,
                CallBarEvent::ShowWindow,
                true,
            ));
        }
        if v.open_in_browser {
            row = row.child(control(
                "call-pill-browser",
                IconName::Globe,
                None,
                t!(l, "call-bar-open-in-browser").into_owned(),
                None,
                false,
                CallBarEvent::OpenInBrowser,
                true,
            ));
        }
        row.into_any_element()
    }

    /// The panel under the pill, no taller than the window under it.
    fn panel(&self, v: &CallBarLayout, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let room =
            window.viewport_size().height - self.bottom.get() - metrics::SPACE_3 - metrics::SPACE_4;
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let (error, success) = (theme.status().error, theme.status().success);
        let live = self.model.phase == CallBarPhase::Live;
        let l = i18n::Translate::localizer(&**cx);
        let status = match &v.elapsed {
            Some(e) => format!("{e} \u{b7} {}", self.count(cx)),
            None if live => self.count(cx),
            None => v.status.clone(),
        };
        let head = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .debug_selector(|| "call-pill-title".to_string())
                            .truncate()
                            .text_size(metrics::font_size_lg())
                            .font_weight(metrics::font_weight_bold())
                            .child(v.title.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(|| "call-pill-status".to_string())
                            .truncate()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .font_features(self.tabular.clone())
                            .child(status),
                    ),
            )
            .when(live, |d| {
                d.child(
                    live_pill(
                        t!(l, "live-call-card-live").to_uppercase(),
                        success,
                        tokens.success_soft,
                    )
                    .debug_selector(|| "call-pill-live".to_string()),
                )
            });
        let middle = match v.devices.as_ref().zip(self.open_panel()) {
            Some((menu, panel)) => Some(self.device_rows(menu, panel, cx)),
            None if self.model.people.is_empty() && self.me.is_none() => None,
            None => Some(self.people_rows(cx)),
        };
        // A refused camera or screen says why; a call window that owns the
        // microphone says where to mute.
        let note = v
            .video
            .as_ref()
            .and_then(|video| video.note())
            .map(|(_, text)| (text.to_string(), error))
            .or(match &v.mute {
                MuteControl::InCallWindow(text) => Some((text.clone(), colors.text_muted)),
                MuteControl::Button { .. } | MuteControl::Hidden => None,
            });
        // What is lost, written out: the panel may cover the toast that said so.
        let lost = [
            ("call-pill-mic-lost", IconName::MicOff, &self.model.mic_lost),
            (
                "call-pill-speaker-lost",
                IconName::Alert,
                &self.model.speaker_lost,
            ),
        ]
        .into_iter()
        .filter_map(|(id, icon, why)| why.clone().map(|why| (id, icon, why)))
        .map(|(id, icon, why)| {
            div()
                .debug_selector(move || id.to_string())
                .flex()
                .flex_none()
                .items_start()
                .gap(metrics::SPACE_3)
                .text_size(metrics::font_size_xs())
                .text_color(error)
                .child(
                    div()
                        .flex_none()
                        .child(Icon::new(icon).size(metrics::ICON_SIZE_SM).color(error)),
                )
                .child(div().flex_1().min_w_0().child(why))
        });
        let leave_label = t!(l, "call-bar-leave").into_owned();
        let leave = v.controls.then(|| {
            on_activate(
                div()
                    .id("call-pill-panel-leave")
                    .debug_selector(|| "call-pill-panel-leave".to_string())
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(metrics::SPACE_3)
                    .flex_none()
                    .w_full()
                    .h(metrics::text_rows(
                        metrics::LAYOUT_CALL_PILL_CONTROL,
                        &[metrics::font_size_sm()],
                    ))
                    .rounded(metrics::radius_floating())
                    .bg(error)
                    .hover(move |s| s.bg(tokens.danger_hover))
                    .text_color(tokens.danger_text)
                    .text_size(metrics::font_size_sm())
                    .font_weight(metrics::font_weight_semibold())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(focus_style(&colors))
                    .role(gpui::Role::Button)
                    .aria_label(leave_label.clone())
                    .child(
                        Icon::new(IconName::PhoneOff)
                            .size(metrics::ICON_SIZE_MD)
                            .color(tokens.danger_text),
                    )
                    .child(leave_label),
                cx,
                |_, _, cx| cx.emit(CallBarEvent::Leave),
            )
        });
        let panel = div()
            .id("call-pill-panel")
            .debug_selector(|| "call-pill-panel".to_string())
            .role(gpui::Role::Group)
            .aria_label(v.title.clone())
            .occlude()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .w(metrics::LAYOUT_CALL_PILL_PANEL)
            .max_h(room)
            .mt(metrics::SPACE_3)
            .p(metrics::LAYOUT_COMPACT_PAD)
            .rounded(metrics::radius_lg())
            .border_1()
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .map(floating)
            .text_color(colors.text)
            // Not the pill's semibold.
            .font_weight(metrics::font_weight_regular())
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.set_open(false, cx)))
            .child(head)
            .children(middle)
            .children(lost)
            .children(note.map(|(text, color)| {
                div()
                    .debug_selector(|| "call-pill-note".to_string())
                    .flex_none()
                    .text_size(metrics::font_size_xs())
                    .text_color(color)
                    .child(text)
            }))
            .when(v.controls, |d| d.child(self.panel_controls(v, cx)))
            .children(leave);
        // Under the pill, right-aligned with it, painted above everything.
        gpui::deferred(div().absolute().top_full().right_0().child(panel)).into_any_element()
    }
}

/// The mute control of a lost microphone looks muted, whatever the mute
/// state, and its name ends with why.
fn mute_look(label: &str, muted: bool, lost: Option<&SharedString>, cx: &App) -> (String, bool) {
    match lost {
        Some(why) => {
            let l = i18n::Translate::localizer(cx);
            let name = t!(l, "call-pill-muted-lost", label = label, why = why.as_ref());
            (name.into_owned(), true)
        }
        None => (label.to_string(), muted),
    }
}

impl Render for CallPill {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        self.sync_tick(cx);
        let v = call_bar_layout(&self.model, cx);
        self.sync_devices(&v, window, cx);
        self.sync_motion(&v, window, cx);
        let panel = self.open.then(|| self.panel(&v, window, cx));
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let error = theme.status().error;
        let live = self.model.phase == CallBarPhase::Live;
        // Green once live, the away colour while connecting (the words beside
        // it say which).
        let mark = if live {
            tokens.presence_active
        } else {
            tokens.presence_away
        };
        // The title bar is on the sidebar's dark ground, a header row is not.
        let (text, hover) = match self.place {
            CallPillPlace::Titlebar => (tokens.sidebar_text_strong, tokens.sidebar_hover),
            CallPillPlace::Header => (colors.text, colors.element_hover),
        };
        let l = i18n::Translate::localizer(&**cx);
        let time = match (&v.elapsed, live) {
            (Some(e), _) => e.clone(),
            (None, true) => t!(l, "live-call-card-live").into_owned(),
            (None, false) => v.status.clone(),
        };
        // This user keeps the last avatar, whoever else is hidden.
        let total = self.model.people.len() + usize::from(self.me.is_some());
        let PillFit { faces, chevron } = self.fit;
        // The words of a call that is not live yet are longer than a time: in a
        // title bar without room for avatars they take the chevron's place.
        let chevron = chevron && (live || faces > 0 || self.place == CallPillPlace::Header);
        // Without avatars the second mark takes the chevron's place: the name
        // beside the pill keeps its room.
        let chevron = chevron && !(faces == 0 && self.two_marks());
        let others = self.others_shown();
        let (bottom, pill) = (self.bottom.clone(), cx.entity_id());
        let leaving = !self.roster.gone.is_empty();
        let avatars = ((total > 0 || leaving) && faces > 0).then(|| {
            // Never more avatars than places, so the pill keeps its width: one
            // coming in from the "+N" waits for the one leaving.
            let places = faces
                .saturating_sub(self.roster.gone.iter().count() + usize::from(self.me.is_some()));
            let shown = self
                .model
                .people
                .iter()
                .take(others.min(places))
                .chain(&self.me);
            let more = total.saturating_sub(faces);
            let size = metrics::LAYOUT_AVATAR_2XS;
            // The frame of one avatar, and how it is drawn in it at any size.
            let face = |selector: String, i: usize| {
                div()
                    .id(("call-pill-avatar", i))
                    .debug_selector(move || selector)
                    .flex_none()
            };
            let drawn = |p: &CallPerson| {
                let (theme, name) = (theme.clone(), p.name.clone());
                move |el: gpui::Stateful<gpui::Div>, size: Pixels| {
                    let initials = initials_shared(&name);
                    resize(el, size).child(avatar_decorative(
                        name.clone(),
                        initials,
                        &theme,
                        size,
                        None,
                    ))
                }
            };
            let mut row = div()
                .debug_selector(|| "call-pill-avatars".to_string())
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_2);
            let mut n = 0;
            for (i, p) in shown.enumerate() {
                n = i + 1;
                row = row.child(arrive(
                    face(format!("call-pill-avatar-{i}"), i),
                    self.roster.arrived.get(&p.id),
                    size,
                    metrics::SPACE_0,
                    format!("call-pill-avatar-{i}-fading"),
                    drawn(p),
                ));
            }
            for (j, (epoch, p)) in self
                .roster
                .gone
                .iter()
                .take(faces.saturating_sub(n))
                .enumerate()
            {
                let el = drawn(p)(face(format!("call-pill-avatar-leaving-{j}"), n + j), size);
                row = row.child(leave(el, epoch, metrics::SPACE_0));
            }
            row.when(more > 0, |d| {
                d.child(t!(l, "call-bar-more", count = more).into_owned())
            })
        });
        let label = self.label(cx);
        let lost = self.lost().next().is_some();
        let main = div()
            .id("call-pill-main")
            .debug_selector(|| "call-pill-main".to_string())
            .track_focus(&self.focus)
            .flex()
            // The label shortens before anything else clips: how long it is
            // depends on the call's state and the language.
            .flex_shrink_1()
            .min_w_0()
            .items_center()
            .gap(metrics::SPACE_4)
            .h(metrics::text_rows(
                metrics::LAYOUT_CALL_PILL_BUTTON,
                &[metrics::font_size_xs()],
            ))
            .pl(metrics::SPACE_4)
            .pr(metrics::SPACE_3)
            .rounded(metrics::radius_full())
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .when(self.open, |d| d.bg(hover))
            .focus_visible(focus_style(&colors))
            .role(gpui::Role::Button)
            .aria_label(label.clone())
            // Under the closed panel only: it says the same and more.
            .when(!self.open, |d| d.tooltip(tooltip_shared(label.into())))
            .aria_expanded(self.open)
            // A lost device takes the live dot's place: no width to spare in a
            // narrow title bar. Connecting is a shape of its own, so colour is
            // not all that says it when the words do not fit.
            .children(lost.then(|| {
                div()
                    .debug_selector(|| "call-pill-lost".to_string())
                    .flex_none()
                    .child(
                        Icon::new(IconName::Alert)
                            .size(metrics::ICON_SIZE_SM)
                            .color(error),
                    )
            }))
            .children((live && !lost).then(|| {
                div()
                    .flex_none()
                    .size(metrics::SPACE_4)
                    .rounded(metrics::radius_full())
                    .bg(mark)
            }))
            .children((!live).then(|| {
                div()
                    .debug_selector(|| "call-pill-connecting".to_string())
                    .flex_none()
                    .child(
                        Icon::new(IconName::Clock)
                            .size(metrics::ICON_SIZE_SM)
                            .color(mark),
                    )
            }))
            // Whole words or none, never a cut one: beside the empty first
            // item, what does not fit wraps below the one line that shows.
            // The accessible name and the tooltip still say it.
            .child(
                div()
                    .debug_selector(|| "call-pill-words".to_string())
                    .flex()
                    .flex_wrap()
                    .flex_shrink_1()
                    .min_w_0()
                    .h(metrics::LAYOUT_CALL_PILL_BUTTON)
                    .overflow_hidden()
                    .child(div().flex_none().h(metrics::LAYOUT_CALL_PILL_BUTTON))
                    .child(
                        div()
                            .debug_selector(|| "call-pill-time".to_string())
                            .flex()
                            .flex_none()
                            .items_center()
                            .h(metrics::LAYOUT_CALL_PILL_BUTTON)
                            .whitespace_nowrap()
                            .font_features(self.tabular.clone())
                            .child(time),
                    ),
            )
            .children(avatars)
            .when(chevron, |d| {
                d.child(
                    div()
                        .debug_selector(|| "call-pill-chevron".to_string())
                        .flex_none()
                        .child(
                            Icon::new(IconName::ChevDown)
                                .size(metrics::ICON_SIZE_SM)
                                .color(text),
                        ),
                )
            })
            // Capture phase: the panel's press-outside close also runs in
            // capture, after this one (the panel paints later).
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.open_at_down = this.open))
            // A press released elsewhere sends no click to use the mark up: it
            // must not swallow a later Enter or Space.
            .capture_key_down(cx.listener(|this, _, _, _| this.open_at_down = false));
        let main = on_activate(main, cx, |this, _, cx| {
            if !std::mem::take(&mut this.open_at_down) {
                this.toggle(cx);
            }
        });
        let round = |id: &'static str,
                     icon: AnyElement,
                     label: String,
                     bg: gpui::Hsla,
                     over: gpui::Hsla,
                     edge: gpui::Hsla| {
            div()
                .id(id)
                .debug_selector(move || id.to_string())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::LAYOUT_CALL_PILL_BUTTON)
                .rounded(metrics::radius_full())
                .bg(bg)
                .border_1()
                .border_color(gpui::transparent_black())
                .hover(move |s| s.bg(over).border_color(edge))
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(focus_style(&colors))
                .tooltip(tooltip_shared(label.clone().into()))
                .role(gpui::Role::Button)
                .aria_label(label)
                .child(icon)
        };
        let glyph = |name: IconName, color: gpui::Hsla| {
            Icon::new(name)
                .size(metrics::ICON_SIZE_BASE)
                .color(color)
                .into_any_element()
        };
        let mute = match &v.mute {
            MuteControl::Button { label, muted } if v.controls => {
                let (label, muted) = mute_look(label, *muted, self.model.mic_lost.as_ref(), cx);
                let (icon, bg, fg, over, edge) = if muted {
                    (
                        IconName::MicOff,
                        muted_ground(&tokens),
                        error,
                        // The soft ground stays under the icon (a tint of the
                        // error colour has no contrast on the dark title bar):
                        // an edge shows the hover.
                        muted_ground(&tokens),
                        error,
                    )
                } else {
                    (
                        IconName::Mic,
                        gpui::transparent_black(),
                        text,
                        hover,
                        gpui::transparent_black(),
                    )
                };
                let from = if muted {
                    IconName::Mic
                } else {
                    IconName::MicOff
                };
                let icon = crossfade(
                    "call-pill-mute-fading",
                    self.icons.epoch(Toggle::Mute),
                    from,
                    icon,
                    metrics::ICON_SIZE_BASE,
                    fg,
                );
                Some(on_activate(
                    round("call-pill-mute", icon, label, bg, over, edge),
                    cx,
                    |_, _, cx| cx.emit(CallBarEvent::ToggleMute),
                ))
            }
            _ => None,
        };
        let leave = v.controls.then(|| {
            on_activate(
                round(
                    "call-pill-leave",
                    glyph(IconName::PhoneOff, tokens.danger_text),
                    t!(l, "call-bar-leave").into_owned(),
                    error,
                    tokens.danger_hover,
                    gpui::transparent_black(),
                ),
                cx,
                |_, _, cx| cx.emit(CallBarEvent::Leave),
            )
        });
        let root = div()
            .id("call-pill")
            .debug_selector(|| "call-pill".to_string())
            .role(gpui::Role::Group)
            .aria_label(t!(l, "call-pill-group").into_owned())
            .relative()
            .flex()
            .flex_shrink_1()
            .min_w_0()
            .items_center()
            .gap(metrics::SPACE_2)
            .h(pill_height())
            .px(metrics::SPACE_1)
            .rounded(metrics::radius_full())
            .border_1()
            .border_color(tokens.call_mark(mark))
            .bg(tokens.call_mark(mark))
            .text_size(metrics::font_size_xs())
            .font_weight(metrics::font_weight_semibold())
            .text_color(text)
            // The ground around it may drag the window.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Escape closes the picker, then the panel, wherever the focus is
            // in the pill.
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key != "escape" || !this.open {
                    return;
                }
                if let Some(panel) = this.open_panel() {
                    cx.emit(CallBarEvent::CloseDevices);
                    window.focus(&this.chevrons[panel as usize], cx);
                } else {
                    this.set_open(false, cx);
                    window.focus(&this.focus, cx);
                }
                cx.stop_propagation();
            }))
            .child(
                gpui::canvas(
                    |_, _, _| (),
                    // A row's border and pixel snapping move the pill by one:
                    // only a real move, such as a banner over the row, sizes the
                    // panel again.
                    move |bounds, _, _, cx| {
                        let now = bounds.bottom().ceil();
                        if (now - bottom.get()).abs() > metrics::SPACE_1 {
                            bottom.set(now);
                            cx.defer(move |cx| cx.notify(pill));
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(main)
            .children(mute)
            .children(leave)
            .children(panel);
        let fading = !self.entrance.is_empty();
        let root = root.when(fading, |d| {
            d.child(
                div()
                    .debug_selector(|| "call-pill-fading".to_string())
                    .absolute()
                    .size_0(),
            )
        });
        if self.fades {
            once(root, "call-pill-in", fading, motion::enter(), |el, t| {
                el.opacity(t)
            })
        } else {
            root.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_pressed_toggle_stays_pressed_under_the_pointer(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            themes::init_default(cx);
            let theme = cx.theme();
            let (colors, tokens) = (theme.colors(), parla_tokens(theme));
            let grounds = |on, alert| control_grounds(on, alert, colors, &tokens);
            let (rest, over) = grounds(Some(true), false);
            assert_eq!(
                (rest, over),
                (colors.element_selected, colors.element_selected)
            );
            let (rest, over) = grounds(Some(false), false);
            assert_eq!((rest, over), (tokens.bg_sunken, colors.element_hover));
            assert_eq!(grounds(None, true).1, tokens.danger_soft_hover);
        });
    }

    #[test]
    fn a_row_of_the_picker_is_found_in_its_group() {
        let counts = [2, 1, 3];
        assert_eq!(device_place(counts, 0), Some((0, 0)));
        assert_eq!(device_place(counts, 2), Some((1, 0)));
        assert_eq!(device_place(counts, 5), Some((2, 2)));
        assert_eq!(device_place(counts, 6), None);
        // A call without cameras.
        assert_eq!(device_place([1, 1, 0], 2), None);
    }
}

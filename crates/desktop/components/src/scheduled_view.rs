//! The per-workspace Scheduled view: provider-side and local schedules,
//! grouped by day (the Scheduled and InlineEditors boards). It fills the
//! centre column like a page: a full-width header over a scrolling content
//! column of at most `LAYOUT_COLLECTION_COLUMN`.

use crate::controls::{
    ButtonKind, button as ui_button, button_frame, focus_style, no_focus_on_click, on_activate,
};
use crate::format_toolbar::{Format, format_edit};
use crate::icon::{Icon, IconName};
use domain::{
    ConversationId, LocalSchedule, LocalScheduleState, RemindPreset, ScheduleId, ScheduledMessage,
};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, HighlightStyle, IntoElement,
    KeyDownEvent, Render, Stateful, StyledText, Subscription, Window, div, prelude::*,
};
use i18n::Translate as _;
use themes::ActiveTheme;
use themes::metrics::{
    ICON_SIZE_BASE, ICON_SIZE_LG, ICON_SIZE_MD, ICON_SIZE_SM, LAYOUT_DIALOG_LG, LAYOUT_DIALOG_TOP,
    LAYOUT_EDIT_BORDER, LAYOUT_ICON_BUTTON_SM, LAYOUT_POPOVER_SM, LAYOUT_SCHEDULED_TIME,
    LAYOUT_TIME_FIELD_WIDTH, LAYOUT_TITLEBAR_BUTTON, SPACE_0, SPACE_1, SPACE_2, SPACE_3, SPACE_4,
    SPACE_5, SPACE_6, SPACE_7, font_size_2xs, font_size_lg, font_size_md, font_size_sm,
    font_size_xl, font_size_xs, font_weight_bold, font_weight_semibold, layout_row_compact,
    radius_full, radius_lg, radius_md, radius_sm, radius_tile,
};

use crate::datetime_picker::{CustomCheck, check_custom};
use crate::send_later::SendLaterConfig;
use crate::text_input::TextInput;

/// Key context of the view.
pub const KEY_CONTEXT: &str = "ScheduledView";

/// The quick times of the editor's time picker.
const EDIT_PRESETS: [RemindPreset; 3] = [
    RemindPreset::In1Hour,
    RemindPreset::Tomorrow,
    RemindPreset::NextWeek,
];

/// The editor's formatting toolbar, in order.
const EDIT_TOOLS: [(Format, IconName); 4] = [
    (Format::Bold, IconName::Bold),
    (Format::Italic, IconName::Italic),
    (Format::BulletList, IconName::List),
    (Format::Code, IconName::Code),
];

/// What the view needs from the session, so `components` does not depend on `parla`.
pub trait ScheduledSource {
    fn scheduled(&self) -> &[ScheduledMessage];
    fn local(&self) -> &[LocalSchedule];
    /// Replaces the text and time of a provider-side item (one action).
    fn reschedule(&mut self, item: ScheduledMessage, text: String, post_at: i64, cx: &mut App);
    fn delete(&mut self, id: ScheduleId, cx: &mut App);
    fn send_now(&mut self, id: ScheduleId, cx: &mut App);
    /// Sends a failed local item again.
    fn retry(&mut self, _id: ScheduleId, _cx: &mut App) {}
    fn conversation_label(&self, c: &ConversationId, _cx: &App) -> String {
        c.0.to_string()
    }
    fn send_later_config(&self, cx: &App) -> SendLaterConfig;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScheduledRow {
    pub id: ScheduleId,
    pub local: bool,
    /// The conversation as the sidebar names it ("#general", "Ana Reyes").
    pub conversation: String,
    /// The conversation's name without the channel "#" (shown after an icon).
    pub recipient: String,
    /// The conversation is a channel (a "#" name).
    pub channel: bool,
    /// A reply in a thread.
    pub thread: bool,
    pub text: String,
    pub time: String,
    /// How soon it sends ("in 3 h") when that is within a day; read when the
    /// view renders.
    pub relative: Option<String>,
    /// "Local", "sending", or the failure.
    pub tag: Option<String>,
    pub failed: bool,
    /// A local item is being sent right now.
    pub sending: bool,
    pub post_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DayGroup {
    /// "Today · Friday, November 20", or the weekday and date.
    pub label: String,
    pub rows: Vec<ScheduledRow>,
}

/// Which items the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScheduledFilter {
    #[default]
    All,
    /// Only local items that could not be sent.
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScheduledEvent {
    Close,
}

/// An item being edited in place: text, date and time, saved as one reschedule.
struct EditState {
    item: ScheduledMessage,
    text: Entity<TextInput>,
    date: Entity<TextInput>,
    time: Entity<TextInput>,
    invalid: bool,
    /// The "Change send time" dialog is open.
    picker_open: bool,
    /// The month its calendar shows.
    view: (i16, i8),
    chip_focus: FocusHandle,
    /// One per [`EDIT_PRESETS`].
    preset_focus: Vec<FocusHandle>,
    /// One per [`EDIT_TOOLS`].
    tool_focus: Vec<FocusHandle>,
    cancel_focus: FocusHandle,
    send_focus: FocusHandle,
    save_focus: FocusHandle,
    _subs: Vec<Subscription>,
}

pub struct ScheduledView<S: ScheduledSource + 'static> {
    session: Entity<S>,
    edit: Option<EditState>,
    filter: ScheduledFilter,
    focus: FocusHandle,
    _observe: Subscription,
}

impl<S: ScheduledSource + 'static> EventEmitter<ScheduledEvent> for ScheduledView<S> {}

/// "in 25 min" or "in 3 h" for a send within a day, else `None`.
fn relative_label(post_at: i64, now: i64, l: &i18n::Localizer) -> Option<String> {
    let d = post_at - now;
    match d {
        1..3600 => Some(t!(l, "scheduled-in-minutes", count = (d + 59) / 60).into_owned()),
        3600..86_400 => Some(t!(l, "scheduled-in-hours", count = (d + 1800) / 3600).into_owned()),
        _ => None,
    }
}

impl<S: ScheduledSource + 'static> ScheduledView<S> {
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |_, _, cx| cx.notify());
        Self {
            session,
            edit: None,
            filter: ScheduledFilter::All,
            focus: cx.focus_handle(),
            _observe: observe,
        }
    }

    pub fn filter(&self) -> ScheduledFilter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: ScheduledFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        cx.notify();
    }

    /// Every item by time, provider-side and local.
    fn rows(&self, cx: &App) -> Vec<ScheduledRow> {
        let s = self.session.read(cx);
        let cfg = s.send_later_config(cx);
        let hc = crate::message_row::hour_cycle(cfg.clock);
        let l = cx.localizer();
        let now = crate::now_secs(cx);
        let mut all: Vec<ScheduledRow> = Vec::new();
        let stamp = |at: i64| jiff::Timestamp::from_second(at).ok();
        let names = |c: &ConversationId| {
            let label = s.conversation_label(c, cx);
            let (recipient, channel) = match label.strip_prefix('#') {
                Some(name) => (name.to_string(), true),
                None => (label.clone(), false),
            };
            (label, recipient, channel)
        };
        for m in s.scheduled() {
            let Some(t) = stamp(m.post_at) else { continue };
            let (conversation, recipient, channel) = names(&m.conversation);
            all.push(ScheduledRow {
                id: m.id.clone(),
                local: false,
                conversation,
                recipient,
                channel,
                thread: m.thread.is_some(),
                text: m.text.to_string(),
                time: l.time(t, &cfg.zone, hc),
                relative: relative_label(m.post_at, now, l),
                tag: None,
                failed: false,
                sending: false,
                post_at: m.post_at,
            });
        }
        for m in s.local() {
            let Some(t) = stamp(m.post_at) else { continue };
            let (tag, failed) = match &m.state {
                LocalScheduleState::Pending => (t!(l, "scheduled-local-label").into_owned(), false),
                LocalScheduleState::Sending => (t!(l, "scheduled-sending").into_owned(), false),
                LocalScheduleState::Failed(why) => (
                    t!(l, "scheduled-failed", reason = why.as_str()).into_owned(),
                    true,
                ),
            };
            let (conversation, recipient, channel) = names(&m.conversation);
            all.push(ScheduledRow {
                id: m.id.clone(),
                local: true,
                conversation,
                recipient,
                channel,
                thread: m.thread.is_some(),
                text: m.text.to_string(),
                time: l.time(t, &cfg.zone, hc),
                relative: (!failed)
                    .then(|| relative_label(m.post_at, now, l))
                    .flatten(),
                tag: Some(tag),
                failed,
                sending: m.state == LocalScheduleState::Sending,
                post_at: m.post_at,
            });
        }
        all.sort_by_key(|r| r.post_at);
        all
    }

    /// How many items there are, and how many of them failed.
    pub fn counts(&self, cx: &App) -> (usize, usize) {
        let s = self.session.read(cx);
        let failed = s
            .local()
            .iter()
            .filter(|m| matches!(m.state, LocalScheduleState::Failed(_)))
            .count();
        (s.scheduled().len() + s.local().len(), failed)
    }

    /// The items the filter shows, by time, grouped by day in the schedule
    /// zone: "Today · Friday, November 20", "Tomorrow · ...", then the
    /// weekday and date.
    pub fn groups(&self, cx: &App) -> Vec<DayGroup> {
        let cfg = self.session.read(cx).send_later_config(cx);
        let l = cx.localizer();
        let today = crate::now(cx).to_zoned_datetime(cfg.zone.clone()).date();
        let tomorrow = today.tomorrow().ok();
        let failed_only = self.filter == ScheduledFilter::Failed;
        let mut out: Vec<(jiff::civil::Date, DayGroup)> = Vec::new();
        for r in self.rows(cx) {
            if failed_only && !r.failed {
                continue;
            }
            let Ok(t) = jiff::Timestamp::from_second(r.post_at) else {
                continue;
            };
            let day = t.to_zoned_datetime(cfg.zone.clone()).date();
            match out.last_mut() {
                Some((d, g)) if *d == day => g.rows.push(r),
                _ => {
                    let date = l.weekday_date(t, &cfg.zone);
                    let label = if day == today {
                        t!(l, "scheduled-day-today", date = date).into_owned()
                    } else if Some(day) == tomorrow {
                        t!(l, "scheduled-day-tomorrow", date = date).into_owned()
                    } else {
                        date
                    };
                    out.push((
                        day,
                        DayGroup {
                            label,
                            rows: vec![r],
                        },
                    ))
                }
            }
        }
        out.into_iter().map(|(_, g)| g).collect()
    }

    /// Opens the edit form of a provider-side item.
    pub fn begin_edit(&mut self, id: ScheduleId, window: &mut Window, cx: &mut Context<Self>) {
        let s = self.session.read(cx);
        let Some(item) = s.scheduled().iter().find(|m| m.id == id).cloned() else {
            return;
        };
        let cfg = s.send_later_config(cx);
        let at = jiff::Timestamp::from_second(item.post_at)
            .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
            .to_zoned_datetime(cfg.zone);
        let date = at.date().to_string();
        let time = format!("{:02}:{:02}", at.hour(), at.minute());
        let (text, d, t) = (
            cx.new(TextInput::new),
            cx.new(TextInput::new),
            cx.new(TextInput::new),
        );
        text.update(cx, |i, cx| i.set_text(&item.text, cx));
        d.update(cx, |i, cx| i.set_text(&date, cx));
        t.update(cx, |i, cx| i.set_text(&time, cx));
        let subs = vec![
            cx.observe(&text, |_, _, cx| cx.notify()),
            cx.observe(&d, |_, _, cx| cx.notify()),
            cx.observe(&t, |_, _, cx| cx.notify()),
        ];
        let focus = text.read(cx).focus_handle(cx);
        let stop = |cx: &mut Context<Self>| cx.focus_handle().tab_stop(true);
        self.edit = Some(EditState {
            item,
            text,
            date: d,
            time: t,
            invalid: false,
            picker_open: false,
            view: (at.year(), at.month()),
            chip_focus: stop(cx),
            preset_focus: EDIT_PRESETS.iter().map(|_| stop(cx)).collect(),
            tool_focus: EDIT_TOOLS.iter().map(|_| stop(cx)).collect(),
            cancel_focus: stop(cx),
            send_focus: stop(cx),
            save_focus: stop(cx),
            _subs: subs,
        });
        window.focus(&focus, cx);
        cx.notify();
    }

    /// Replaces the edit form's fields.
    pub fn set_edit(&mut self, text: &str, date: &str, time: &str, cx: &mut Context<Self>) {
        if let Some(e) = &self.edit {
            e.text.update(cx, |i, cx| i.set_text(text, cx));
            e.date.update(cx, |i, cx| i.set_text(date, cx));
            e.time.update(cx, |i, cx| i.set_text(time, cx));
        }
    }

    /// The editor's text, while one is open.
    pub fn edit_text(&self, cx: &App) -> Option<String> {
        self.edit
            .as_ref()
            .map(|e| e.text.read(cx).text().to_string())
    }

    /// The editor's date and time fields, while one is open.
    pub fn edit_when(&self, cx: &App) -> Option<(String, String)> {
        self.edit.as_ref().map(|e| {
            (
                e.date.read(cx).text().to_string(),
                e.time.read(cx).text().to_string(),
            )
        })
    }

    /// Whether the time picker of the editor is open.
    pub fn picker_open(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| e.picker_open)
    }

    /// Opens or closes the time picker under the editor's time chip.
    pub fn toggle_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.edit {
            e.picker_open = !e.picker_open;
            cx.notify();
        }
    }

    /// Puts `date` in the date field (a click in the dialog's calendar).
    pub fn pick_date(&mut self, date: jiff::civil::Date, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.edit {
            e.date.update(cx, |i, cx| i.set_text(&date.to_string(), cx));
            e.view = (date.year(), date.month());
            e.invalid = false;
            cx.notify();
        }
    }

    /// Moves the dialog's calendar by `delta` months.
    pub fn shift_month(&mut self, delta: i8, cx: &mut Context<Self>) {
        if let Some(e) = &mut self.edit {
            e.view = crate::datetime_picker::shift_month(e.view.0, e.view.1, delta);
            cx.notify();
        }
    }

    /// Fills the date and time fields with `preset` from now.
    pub fn pick_preset(&mut self, preset: RemindPreset, cx: &mut Context<Self>) {
        let Some(e) = &self.edit else { return };
        let cfg = self.session.read(cx).send_later_config(cx);
        let Some(at) = crate::reminders_view::preset_at(preset, &cfg, cx)
            .and_then(|at| jiff::Timestamp::from_second(at).ok())
        else {
            return;
        };
        let z = at.to_zoned_datetime(cfg.zone);
        let (date, time) = (
            z.date().to_string(),
            format!("{:02}:{:02}", z.hour(), z.minute()),
        );
        let (d, t) = (e.date.clone(), e.time.clone());
        d.update(cx, |i, cx| i.set_text(&date, cx));
        t.update(cx, |i, cx| i.set_text(&time, cx));
        if let Some(e) = &mut self.edit {
            e.invalid = false;
        }
        cx.notify();
    }

    /// Applies a formatting command of the toolbar to the editor's selection
    /// (or the caret).
    pub fn format_edit_text(&mut self, f: Format, cx: &mut Context<Self>) {
        let Some(input) = self.edit.as_ref().map(|e| e.text.clone()) else {
            return;
        };
        let edit = {
            let i = input.read(cx);
            if i.is_composing() {
                return;
            }
            format_edit(f, i.text(), i.selection().range())
        };
        input.update(cx, |i, cx| i.edit_ranges(&edit.edits, edit.select, cx));
        cx.notify();
    }

    /// Send now in the editor: offered while the text is the scheduled one
    /// (an edit is saved first, then sent from the row).
    fn edit_send_enabled(&self, cx: &App) -> bool {
        self.edit
            .as_ref()
            .is_some_and(|e| e.text.read(cx).text().trim() == e.item.text.trim())
    }

    /// Sends the edited item now, closing the editor; nothing while its text
    /// was changed.
    pub fn send_edit_now(&mut self, cx: &mut Context<Self>) {
        if !self.edit_send_enabled(cx) {
            return;
        }
        let Some(e) = self.edit.take() else { return };
        self.session
            .update(cx, |s, cx| s.send_now(e.item.id.clone(), cx));
        cx.notify();
    }

    /// Saves the form as one reschedule; a blank text or a time that is not
    /// allowed keeps the form open, with the time picker shown.
    pub fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Some(e) = &mut self.edit else { return };
        let cfg = self.session.read(cx).send_later_config(cx);
        let now = crate::now(cx).to_zoned_datetime(cfg.zone);
        let text = e.text.read(cx).text().trim().to_string();
        let ok = match check_custom(e.date.read(cx).text(), e.time.read(cx).text(), &now) {
            CustomCheck::Ok(at) if !text.is_empty() => Some(at),
            _ => None,
        };
        let Some(at) = ok else {
            e.invalid = true;
            e.picker_open = true;
            cx.notify();
            return;
        };
        let item = e.item.clone();
        self.edit = None;
        self.session
            .update(cx, |s, cx| s.reschedule(item, text, at, cx));
        cx.notify();
    }

    fn cancel_edit(&mut self, cx: &mut Context<Self>) {
        self.edit = None;
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        if m.platform || m.control || m.alt {
            return;
        }
        match ev.keystroke.key.as_str() {
            "tab" if self.edit.is_some() => self.tab_in_edit(m.shift, window, cx),
            "escape" if self.picker_open() => {
                self.toggle_picker(cx);
                if let Some(e) = &self.edit {
                    window.focus(&e.chip_focus, cx);
                }
            }
            "escape" if self.edit.is_some() => {
                self.cancel_edit(cx);
                window.focus(&self.focus, cx);
            }
            "escape" => cx.emit(ScheduledEvent::Close),
            "enter" if self.edit.is_some() && !m.shift => {
                self.save_edit(cx);
                if self.edit.is_none() {
                    window.focus(&self.focus, cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Tab order of the inline editor, as drawn: the time chip, the picker
    /// (presets, date, time) while open, the toolbar, the text, then
    /// Cancel, Send now (while offered) and Save, wrapping.
    fn tab_in_edit(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let send = self.edit_send_enabled(cx);
        let Some(e) = &self.edit else { return };
        let mut order = vec![e.chip_focus.clone()];
        if e.picker_open {
            order.extend(e.preset_focus.iter().cloned());
            order.push(e.date.read(cx).focus_handle(cx));
            order.push(e.time.read(cx).focus_handle(cx));
        }
        order.extend(e.tool_focus.iter().cloned());
        order.push(e.text.read(cx).focus_handle(cx));
        order.push(e.cancel_focus.clone());
        if send {
            order.push(e.send_focus.clone());
        }
        order.push(e.save_focus.clone());
        let n = order.len();
        let next = match order.iter().position(|h| h.is_focused(window)) {
            Some(i) if back => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if back => n - 1,
            None => 0,
        };
        window.focus(&order[next], cx);
    }
}

impl<S: ScheduledSource + 'static> Focusable for ScheduledView<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A small button (board `btn-sm`): 28pt high, XS type.
fn small(b: Stateful<gpui::Div>) -> Stateful<gpui::Div> {
    b.min_h(LAYOUT_TITLEBAR_BUTTON)
        .px(SPACE_5)
        .py(SPACE_0)
        .gap(SPACE_2)
        .rounded(radius_sm())
        .text_size(font_size_xs())
}

/// A row's tag: Server (info), Local or sending (warning), or the failure
/// (danger), each with its icon.
fn tag(r: &ScheduledRow, theme: &themes::Theme, l: &i18n::Localizer) -> gpui::Div {
    let tokens = themes::parla_tokens(theme);
    let (label, icon, bg, fg) = match (&r.tag, r.failed) {
        (Some(t), true) => (
            t.clone(),
            IconName::Alert,
            tokens.danger_soft,
            theme.status().error,
        ),
        (Some(t), false) => (
            t.clone(),
            IconName::Monitor,
            tokens.warning_soft,
            theme.status().warning,
        ),
        (None, _) => (
            t!(l, "scheduled-server-tag").into_owned(),
            IconName::Server,
            tokens.info_soft,
            tokens.info,
        ),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(SPACE_2)
        .min_w_0()
        .max_w_full()
        .h(themes::metrics::text_rows(
            SPACE_7,
            &[themes::metrics::font_size_2xs()],
        ))
        .px(SPACE_3)
        .rounded(radius_full())
        .bg(bg)
        .text_color(fg)
        .text_size(font_size_2xs())
        .font_weight(font_weight_semibold())
        .child(Icon::new(icon).size(ICON_SIZE_SM).color(fg))
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .child(label),
        )
}

/// The recipient line: a "#" icon and the channel, or a person icon and the
/// name, then "in thread" for a reply.
fn recipient(r: &ScheduledRow, theme: &themes::Theme, l: &i18n::Localizer) -> gpui::Div {
    let colors = theme.colors();
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(SPACE_4)
        .gap_y(SPACE_1)
        .child(
            Icon::new(if r.channel {
                IconName::Hash
            } else {
                IconName::User
            })
            .size(ICON_SIZE_SM)
            .color(colors.text_muted),
        )
        .child(
            div()
                .min_w_0()
                .text_size(font_size_sm())
                .font_weight(font_weight_bold())
                .child(r.recipient.clone()),
        )
        .when(r.thread, |d| {
            d.child(
                div()
                    .text_size(font_size_xs())
                    .text_color(themes::parla_tokens(theme).text_subtle)
                    .child(t!(l, "scheduled-in-thread").into_owned()),
            )
        })
        .child(tag(r, theme, l))
}

type Handler = Box<dyn Fn(&mut Window, &mut App)>;

impl<S: ScheduledSource + 'static> ScheduledView<S> {
    /// The inline editor of row `r` (the InlineEditors board): recipient and
    /// time chip, the time picker while open, the formatting toolbar, the
    /// text on the sunken ground, then the hint and Cancel, Send now, Save.
    fn edit_card(
        &self,
        r: &ScheduledRow,
        n: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let e = self.edit.as_ref()?;
        let (text, date, time) = (e.text.clone(), e.date.clone(), e.time.clone());
        let (invalid, picker_open) = (e.invalid, e.picker_open);
        let chip_focus = e.chip_focus.clone();
        let preset_focus = e.preset_focus.clone();
        let tool_focus = e.tool_focus.clone();
        let (cancel_focus, send_focus, save_focus) = (
            e.cancel_focus.clone(),
            e.send_focus.clone(),
            e.save_focus.clone(),
        );
        let send_enabled = self.edit_send_enabled(cx);
        let cfg = self.session.read(cx).send_later_config(cx);
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        // The chip names the time the fields read as.
        let now = crate::now(cx).to_zoned_datetime(cfg.zone.clone());
        let (d_text, t_text) = (
            date.read(cx).text().to_string(),
            time.read(cx).text().to_string(),
        );
        let chip_label = match check_custom(&d_text, &t_text, &now) {
            CustomCheck::Ok(at) => jiff::Timestamp::from_second(at)
                .map(|t| {
                    let hc = crate::message_row::hour_cycle(cfg.clock);
                    t!(
                        l,
                        "reminders-when",
                        date = l.date(t, &cfg.zone),
                        time = l.time(t, &cfg.zone, hc)
                    )
                    .into_owned()
                })
                .unwrap_or_default(),
            _ => t!(
                l,
                "reminders-when",
                date = d_text.clone(),
                time = t_text.clone()
            )
            .into_owned(),
        };
        let chip = on_activate(
            div()
                .id(("scheduled-edit-when", n))
                .debug_selector(|| "scheduled-edit-when".to_string())
                .track_focus(&chip_focus)
                .flex()
                .flex_none()
                .items_center()
                .gap(SPACE_3)
                .h(themes::metrics::text_rows(
                    layout_row_compact(),
                    &[themes::metrics::font_size_xs()],
                ))
                .px(SPACE_5)
                .rounded(radius_full())
                .bg(colors.accent_soft)
                .text_color(tokens.accent_soft_text)
                .text_size(font_size_xs())
                .font_weight(font_weight_semibold())
                .cursor_pointer()
                .focus_visible(focus_style(colors))
                .child(
                    Icon::new(IconName::Calendar)
                        .size(ICON_SIZE_SM)
                        .color(tokens.accent_soft_text),
                )
                .child(chip_label)
                .child(
                    Icon::new(IconName::ChevDown)
                        .size(ICON_SIZE_SM)
                        .color(tokens.accent_soft_text),
                ),
            cx,
            |this, _, cx| this.toggle_picker(cx),
        );
        let field = |input: Entity<TextInput>, id: &'static str, cx: &App| {
            let focus = input.read(cx).focus_handle(cx);
            crate::controls::field_frame(focus.is_focused(window), colors, tokens.border_control)
                .id((id, n))
                .cursor_text()
                .on_click(move |_, window, cx| window.focus(&focus, cx))
                .child(input)
        };
        // The board's "Change send time" dialog: a calendar, quick picks,
        // the time and its zone, over a scrim; Save time saves the edit.
        let view = e.view;
        let picker = picker_open.then(|| {
            let mut presets = div().flex().flex_col().gap(SPACE_2);
            for (i, p) in EDIT_PRESETS.into_iter().enumerate() {
                let label = crate::reminders_view::preset_label(p, &cfg.zone, cfg.clock, cx);
                presets = presets.child(on_activate(
                    crate::settings_controls::chip(
                        format!("scheduled-edit-preset-{i}"),
                        label,
                        false,
                        colors,
                        tokens.accent_soft_text,
                    )
                    .track_focus(&preset_focus[i]),
                    cx,
                    move |this, _, cx| this.pick_preset(p, cx),
                ));
            }
            let zone = cfg.zone.iana_name().unwrap_or("UTC").to_string();
            let selected = crate::datetime_picker::parse_date(&d_text);
            let today = now.date();
            let month = crate::datetime_picker::month_name(view.1, &l);
            let heading = t!(
                l,
                "send-later-month",
                month = month,
                year = view.0.to_string()
            )
            .into_owned();
            let nav = |id: &'static str, icon: IconName, delta: i8, cx: &mut Context<Self>| {
                on_activate(
                    div()
                        .id(id)
                        .debug_selector(move || id.to_string())
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(LAYOUT_ICON_BUTTON_SM)
                        .rounded(radius_sm())
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(focus_style(colors))
                        .child(Icon::new(icon).size(ICON_SIZE_SM).color(tokens.text_subtle)),
                    cx,
                    move |this, _, cx| this.shift_month(delta, cx),
                )
            };
            let calendar = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .px(SPACE_4)
                        .pb(SPACE_3)
                        .child(nav("scheduled-edit-prev-month", IconName::ChevLeft, -1, cx))
                        .child(
                            div()
                                .flex_1()
                                .text_center()
                                .text_size(font_size_sm())
                                .font_weight(font_weight_semibold())
                                .child(heading),
                        )
                        .child(nav("scheduled-edit-next-month", IconName::ChevRight, 1, cx)),
                )
                .child(crate::datetime_picker::weekday_head(
                    "scheduled-edit",
                    &tokens,
                    &l,
                ))
                .child(crate::datetime_picker::calendar_grid(
                    "scheduled-edit",
                    view,
                    selected,
                    today,
                    None,
                    colors,
                    &tokens,
                    cx,
                    |this: &mut Self, date, cx| this.pick_date(date, cx),
                ));
            let label = |text: String| {
                div()
                    .text_size(font_size_2xs())
                    .font_weight(font_weight_semibold())
                    .text_color(colors.text_muted)
                    .child(text)
            };
            let side = div()
                .flex()
                .flex_col()
                .gap(SPACE_4)
                .w(LAYOUT_POPOVER_SM)
                .child(label(t!(l, "scheduled-edit-quick").into_owned()))
                .child(presets)
                .child(label(t!(l, "scheduled-edit-time-label").into_owned()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .child(field(date.clone(), "scheduled-edit-date", cx).flex_1())
                        .child(
                            field(time.clone(), "scheduled-edit-time", cx)
                                .w(LAYOUT_TIME_FIELD_WIDTH),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(SPACE_3)
                        .text_size(font_size_xs())
                        .text_color(colors.text_muted)
                        .child(
                            Icon::new(IconName::Globe)
                                .size(ICON_SIZE_SM)
                                .color(tokens.text_subtle),
                        )
                        .child(zone),
                )
                .when(invalid, |d| {
                    d.child(
                        div()
                            .text_size(font_size_xs())
                            .text_color(theme.status().error)
                            .child(t!(l, "scheduled-edit-error").into_owned()),
                    )
                });
            let card = div()
                .id(("scheduled-edit-picker", n))
                .debug_selector(|| "scheduled-edit-picker".to_string())
                .role(gpui::Role::Dialog)
                .occlude()
                .w_full()
                .max_w(LAYOUT_DIALOG_LG)
                .flex()
                .flex_col()
                .gap(SPACE_6)
                .p(SPACE_7)
                .rounded(radius_tile())
                .border(themes::metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.elevated_surface_background)
                .text_color(colors.text)
                .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
                .child(
                    div()
                        .text_size(font_size_xl())
                        .font_weight(font_weight_bold())
                        .child(t!(l, "scheduled-edit-change-time").into_owned()),
                )
                .child(div().flex().gap(SPACE_6).child(calendar).child(side))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(SPACE_4)
                        .child(on_activate(
                            crate::controls::button(
                                "scheduled-edit-picker-cancel",
                                t!(l, "scheduled-cancel").into_owned(),
                                crate::controls::ButtonKind::Secondary,
                                true,
                                colors,
                            )
                            .debug_selector(|| "scheduled-edit-picker-cancel".into()),
                            cx,
                            |this, _, cx| this.toggle_picker(cx),
                        ))
                        .child(on_activate(
                            crate::controls::button(
                                "scheduled-edit-save-time",
                                t!(l, "scheduled-edit-save-time").into_owned(),
                                crate::controls::ButtonKind::Primary,
                                true,
                                colors,
                            )
                            .debug_selector(|| "scheduled-edit-save-time".into()),
                            cx,
                            |this, _, cx| this.save_edit(cx),
                        )),
                );
            let viewport = window.viewport_size();
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(gpui::px(0.0), gpui::px(0.0)))
                    .child(
                        div()
                            .id("scheduled-edit-scrim")
                            .w(viewport.width)
                            .h(viewport.height)
                            .flex()
                            .justify_center()
                            .items_start()
                            .px(SPACE_6)
                            .pt(LAYOUT_DIALOG_TOP)
                            .bg(tokens.bg_overlay)
                            .occlude()
                            .child(card),
                    ),
            )
            .priority(1)
        });
        let mut toolbar = div()
            .id(("scheduled-edit-toolbar", n))
            .role(gpui::Role::Toolbar)
            .aria_label(t!(l, "scheduled-edit-toolbar").into_owned())
            .flex()
            .gap(SPACE_1);
        for (i, (f, icon)) in EDIT_TOOLS.into_iter().enumerate() {
            let label = match f {
                Format::Bold => t!(l, "format-bold"),
                Format::Italic => t!(l, "format-italic"),
                Format::BulletList => t!(l, "format-bullet-list"),
                _ => t!(l, "format-code"),
            }
            .into_owned();
            let hover = colors.element_hover;
            let text_focus = text.read(cx).focus_handle(cx);
            toolbar = toolbar.child(on_activate(
                no_focus_on_click(
                    div()
                        .id(("scheduled-edit-tool", n * 8 + i))
                        .debug_selector(move || format!("scheduled-edit-tool-{i}"))
                        .track_focus(&tool_focus[i])
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(LAYOUT_TITLEBAR_BUTTON)
                        .rounded(radius_sm())
                        .cursor_pointer()
                        .hover(move |d| d.bg(hover))
                        .focus_visible(focus_style(colors))
                        .tooltip(crate::reactions::tooltip_view(label))
                        .child(
                            Icon::new(icon)
                                .size(ICON_SIZE_BASE)
                                .color(tokens.text_subtle),
                        ),
                ),
                cx,
                move |this, w, cx| {
                    this.format_edit_text(f, cx);
                    w.focus(&text_focus, cx);
                },
            ));
        }
        let body = {
            let focus = text.read(cx).focus_handle(cx);
            let focused = focus.is_focused(window);
            div()
                .id(("scheduled-edit-text", n))
                .w_full()
                .px(SPACE_5)
                .py(SPACE_4)
                .rounded(radius_md())
                .border(themes::metrics::border_width_hairline())
                .border_color(gpui::transparent_black())
                .bg(tokens.bg_sunken)
                .text_size(font_size_md())
                .cursor_text()
                .when(focused, |d| d.shadow(crate::controls::ring(colors)))
                .on_click(move |_, window, cx| window.focus(&focus, cx))
                .child(text.clone())
        };
        let footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(SPACE_4)
            .child(
                div()
                    .text_size(font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "scheduled-edit-hint").into_owned()),
            )
            .child(div().flex_1())
            .child(on_activate(
                small(
                    ui_button(
                        ("scheduled-cancel", n),
                        t!(l, "scheduled-cancel").into_owned(),
                        ButtonKind::Secondary,
                        true,
                        colors,
                    )
                    .track_focus(&cancel_focus),
                ),
                cx,
                |this, window, cx| {
                    this.cancel_edit(cx);
                    window.focus(&this.focus, cx);
                },
            ))
            .child(on_activate(
                small(
                    button_frame(
                        ("scheduled-edit-send-now", n),
                        ButtonKind::Secondary,
                        send_enabled,
                        colors,
                    )
                    .debug_selector(|| "scheduled-edit-send-now".to_string())
                    .when(send_enabled, |d| d.track_focus(&send_focus))
                    .child(
                        Icon::new(IconName::Send)
                            .size(ICON_SIZE_SM)
                            .color(colors.text_muted),
                    )
                    .child(t!(l, "scheduled-send-now").into_owned()),
                ),
                cx,
                |this, window, cx| {
                    this.send_edit_now(cx);
                    if this.edit.is_none() {
                        window.focus(&this.focus, cx);
                    }
                },
            ))
            .child(on_activate(
                small(
                    ui_button(
                        ("scheduled-save", n),
                        t!(l, "scheduled-save").into_owned(),
                        ButtonKind::Primary,
                        true,
                        colors,
                    )
                    .track_focus(&save_focus),
                ),
                cx,
                |this, window, cx| {
                    this.save_edit(cx);
                    if this.edit.is_none() {
                        window.focus(&this.focus, cx);
                    }
                },
            ));
        let card = div()
            .id(("scheduled-row", n))
            .debug_selector({
                let id = r.id.0.to_string();
                move || format!("scheduled-row-{id}")
            })
            .mb(SPACE_4)
            .px(SPACE_6)
            .py(SPACE_5)
            .flex()
            .flex_col()
            .gap(SPACE_4)
            .rounded(radius_lg())
            .border(LAYOUT_EDIT_BORDER)
            .border_color(colors.border_focused)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Md))
            .bg(colors.surface_background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .child(div().flex_1().min_w_0().child(recipient(r, &theme, &l)))
                    .child(chip),
            )
            .when_some(picker, |d, p| d.child(p))
            .child(toolbar)
            .child(body)
            .child(footer);
        Some(card.into_any_element())
    }
}

impl<S: ScheduledSource + 'static> Render for ScheduledView<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let groups = self.groups(cx);
        let (total, failed_count) = self.counts(cx);
        let this = cx.entity();
        let l = i18n::gpui::localizer(cx);
        // The column of days; the full-width scroll area around it keeps the
        // wheel working anywhere in the page.
        let mut body = div()
            .id("scheduled-column")
            .flex()
            .flex_col()
            .flex_1()
            .w_full()
            .max_w(themes::metrics::LAYOUT_COLLECTION_COLUMN)
            .mx_auto()
            .px(SPACE_6)
            .pb(SPACE_6);
        if total == 0 {
            body = body.child(
                crate::controls::empty_state(
                    t!(l, "scheduled-empty").into_owned(),
                    t!(l, "scheduled-empty-hint").into_owned(),
                    colors,
                )
                .id("scheduled-empty"),
            );
        } else if groups.is_empty() {
            body = body.child(
                crate::controls::empty_state(
                    t!(l, "scheduled-failed-empty").into_owned(),
                    t!(l, "scheduled-failed-empty-hint").into_owned(),
                    colors,
                )
                .id("scheduled-failed-empty"),
            );
        } else if self.filter == ScheduledFilter::All {
            // "Server" and "Local" in bold, on the info ground.
            let (server, local) = (
                t!(l, "scheduled-server-tag").into_owned(),
                t!(l, "scheduled-local-label").into_owned(),
            );
            let text = t!(
                l,
                "scheduled-explainer",
                server = server.as_str(),
                local = local.as_str()
            )
            .into_owned();
            let bold = HighlightStyle {
                font_weight: Some(font_weight_bold()),
                ..Default::default()
            };
            let mut ranges = Vec::new();
            let mut from = 0;
            for term in [&server, &local] {
                if let Some(at) = text[from..].find(term.as_str()) {
                    let start = from + at;
                    ranges.push((start..start + term.len(), bold));
                    from = start + term.len();
                }
            }
            body = body.child(
                div()
                    .id("scheduled-explainer")
                    .mt(SPACE_6)
                    .px(SPACE_5)
                    .py(SPACE_4)
                    .flex()
                    .items_start()
                    .gap(SPACE_4)
                    .rounded(radius_md())
                    .bg(tokens.info_soft)
                    .text_size(font_size_sm())
                    .text_color(colors.text)
                    .child(
                        div().flex_none().pt(SPACE_1).child(
                            Icon::new(IconName::Info)
                                .size(ICON_SIZE_MD)
                                .color(tokens.info),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(StyledText::new(text).with_highlights(ranges)),
                    ),
            );
        }
        let editing = self.edit.as_ref().map(|e| e.item.id.clone());
        let mut n = 0usize;
        for g in groups {
            body = body.child(
                div()
                    .mt(SPACE_7)
                    .mb(SPACE_4)
                    .text_size(font_size_2xs())
                    .font_weight(font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(g.label.to_uppercase()),
            );
            for r in g.rows {
                n += 1;
                if editing.as_ref() == Some(&r.id)
                    && let Some(card) = self.edit_card(&r, n, window, cx)
                {
                    body = body.child(card);
                    continue;
                }
                // The actions, icon buttons on the right (board `.sc-acts`).
                let id = r.id.clone();
                let src = self.session.clone();
                let mut actions = div().flex().flex_none().items_center().gap(SPACE_1);
                let mut add = |key: &'static str, icon: IconName, label: String, f: Handler| {
                    actions = std::mem::replace(&mut actions, div()).child(
                        crate::controls::icon_button((key, n), icon, label, colors, f)
                            .debug_selector(move || format!("{key}-{n}")),
                    );
                };
                if r.failed {
                    let (s1, s2, i1, i2) = (src.clone(), src, id.clone(), id);
                    add(
                        "scheduled-retry",
                        IconName::Refresh,
                        t!(l, "scheduled-retry").into_owned(),
                        Box::new(move |_, cx| s1.update(cx, |s, cx| s.retry(i1.clone(), cx))),
                    );
                    add(
                        "scheduled-discard",
                        IconName::Trash,
                        t!(l, "scheduled-discard").into_owned(),
                        Box::new(move |_, cx| s2.update(cx, |s, cx| s.delete(i2.clone(), cx))),
                    );
                } else if !r.sending {
                    if !r.local {
                        let (v, i) = (this.clone(), id.clone());
                        add(
                            "scheduled-edit",
                            IconName::Calendar,
                            t!(l, "scheduled-edit").into_owned(),
                            Box::new(move |w, cx| {
                                v.update(cx, |v, cx| v.begin_edit(i.clone(), w, cx))
                            }),
                        );
                    }
                    let (s1, s2, i1, i2) = (src.clone(), src, id.clone(), id);
                    add(
                        "scheduled-send-now",
                        IconName::Send,
                        t!(l, "scheduled-send-now").into_owned(),
                        Box::new(move |_, cx| s1.update(cx, |s, cx| s.send_now(i1.clone(), cx))),
                    );
                    add(
                        "scheduled-delete",
                        IconName::Trash,
                        t!(l, "scheduled-delete").into_owned(),
                        Box::new(move |_, cx| s2.update(cx, |s, cx| s.delete(i2.clone(), cx))),
                    );
                }
                // The time column (board `.sc-time`): the time over how soon.
                let time = div()
                    .flex_none()
                    .w(LAYOUT_SCHEDULED_TIME)
                    .flex()
                    .flex_col()
                    .gap(SPACE_1)
                    .child(
                        div()
                            .text_size(font_size_lg())
                            .font_weight(font_weight_bold())
                            .child(r.time.clone()),
                    )
                    .when_some(r.relative.clone(), |d, rel| {
                        d.child(
                            div()
                                .text_size(font_size_xs())
                                .text_color(tokens.text_subtle)
                                .child(rel),
                        )
                    });
                let row = div()
                    .id(("scheduled-row", n))
                    .debug_selector({
                        let id = r.id.0.to_string();
                        move || format!("scheduled-row-{id}")
                    })
                    .mb(SPACE_4)
                    .px(SPACE_6)
                    .py(SPACE_5)
                    .flex()
                    .items_start()
                    .gap(SPACE_5)
                    .rounded(radius_lg())
                    .border(themes::metrics::border_width_hairline())
                    .border_color(if r.failed {
                        theme.status().error
                    } else {
                        colors.border
                    })
                    .bg(colors.surface_background)
                    .child(time)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(SPACE_2)
                            .child(recipient(&r, &theme, &l))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(font_size_md())
                                    .child(r.text.clone()),
                            ),
                    )
                    .child(actions);
                body = body.child(row);
            }
        }
        // The filter (board `.seg`): every item, or the failed ones.
        let filter = self.filter;
        let segment =
            |id: &'static str, label: String, value: ScheduledFilter, cx: &mut Context<Self>| {
                on_activate(
                    crate::settings_controls::segment(id, label, filter == value, colors),
                    cx,
                    move |this, _, cx| this.set_filter(value, cx),
                )
            };
        let seg = crate::settings_controls::segmented_group(
            "scheduled-filter",
            t!(l, "scheduled-filter-label").into_owned(),
            [
                segment(
                    "scheduled-filter-all",
                    t!(l, "scheduled-filter-all", count = total).into_owned(),
                    ScheduledFilter::All,
                    cx,
                ),
                segment(
                    "scheduled-filter-failed",
                    t!(l, "scheduled-filter-failed", count = failed_count).into_owned(),
                    ScheduledFilter::Failed,
                    cx,
                ),
            ],
            colors,
        );
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.editor_background)
            .text_color(colors.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(SPACE_4)
                    .px(SPACE_6)
                    .py(SPACE_5)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .bg(colors.surface_background)
                    .child(
                        Icon::new(IconName::Clock)
                            .size(ICON_SIZE_LG)
                            .color(colors.text_muted),
                    )
                    .child(crate::pane_workspace::titled(
                        div()
                            .debug_selector(|| "scheduled-title".into())
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(font_size_xl())
                            .font_weight(font_weight_bold())
                            .child(t!(l, "scheduled-title").into_owned()),
                        crate::pane_workspace::name(cx.entity_id(), cx),
                        cx,
                    ))
                    .children(crate::header_call_pill(window, cx))
                    .child(crate::controls::icon_button(
                        "scheduled-close",
                        IconName::X,
                        t!(l, "close-label").into_owned(),
                        colors,
                        {
                            let this = cx.entity();
                            move |_, cx| this.update(cx, |_, cx| cx.emit(ScheduledEvent::Close))
                        },
                    )),
            )
            // The All / Failed tabs get their own row: beside the title they
            // cut "Scheduled messages" (and longer translations) short.
            .when(total > 0, |d| {
                d.child(
                    div()
                        .flex()
                        .px(SPACE_6)
                        .py(SPACE_3)
                        .border_b(themes::metrics::border_width_hairline())
                        .border_color(tokens.border_subtle)
                        .bg(colors.surface_background)
                        .child(
                            div()
                                .flex()
                                .w_full()
                                .max_w(themes::metrics::LAYOUT_COLLECTION_COLUMN)
                                .mx_auto()
                                .child(seg),
                        ),
                )
            })
            .child(
                div()
                    .id("scheduled-list")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}

//! The per-workspace "Later" view (saved items), plus what the four
//! collection views (pins, bookmarks, Later, Threads) need from the session.

use std::cell::RefCell;
use std::num::NonZeroUsize;
use std::sync::Arc;

use domain::{
    Bookmark, ContentParser, ConversationId, InboxThread, Input, Member, Message, MessageId,
    MessageTs, Page, Pin, PlainParser, SavedChange, SavedFilter, SavedItem, UserId,
};
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    ScrollHandle, SharedString, Subscription, Window, div, prelude::*, px,
};
use i18n::Translate as _;
use lru::LruCache;
use themes::{ActiveTheme, parla_tokens};

use crate::message_row::{author_name, format_date_time};
use crate::send_later::SendLaterConfig;
use crate::text_input::TextInput;

/// Key context of the collection views.
pub const KEY_CONTEXT: &str = "CollectionView";

/// Longest preview of a message, in characters.
const PREVIEW_CHARS: usize = 160;

/// What the collection views need from the session, so `components` does not
/// depend on `parla`.
pub trait CollectionsSource {
    /// `None` while the list loads (or the provider has none).
    fn pins(&self, c: &ConversationId) -> Option<&[Pin]>;
    fn bookmarks(&self, c: &ConversationId) -> Option<&[Bookmark]>;
    fn saved(&self) -> Option<&Page<SavedItem>>;
    fn thread_inbox(&self) -> Option<&Page<InboxThread>>;
    /// Saved items can be marked done and given a due date
    /// (`Capabilities::saved_manage`): the tabs and row actions show.
    fn saved_manage(&self) -> bool {
        false
    }
    /// Saved items can be archived (`Capabilities::saved_archive`).
    fn saved_archive(&self) -> bool {
        false
    }
    /// The tab the Later list shows.
    fn saved_filter(&self) -> SavedFilter {
        SavedFilter::default()
    }
    /// A message fetched for one of the lists (or held by a window).
    fn referenced(&self, id: &MessageId) -> Option<&Message>;
    fn member(&self, u: &UserId) -> Option<&Member>;
    /// The conversation's name as the sidebar shows it.
    fn conversation_label(&self, _c: &ConversationId, _cx: &App) -> String {
        String::new()
    }
    fn content(&self) -> Arc<dyn ContentParser> {
        Arc::new(PlainParser)
    }
    /// Zone and clock the times are shown in.
    fn time_config(&self, cx: &App) -> SendLaterConfig;
    /// Sends a domain input (`OpenSaved`, `SetPinned`, ...) to the session.
    fn dispatch(&mut self, input: Input, cx: &mut App);
    /// Opens a link outside the app. The caller has checked it is safe.
    fn open_external(&mut self, url: &str, cx: &mut App) {
        cx.open_url(url);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CollectionEvent {
    Close,
    /// Show the message in its conversation.
    OpenMessage(MessageId),
    /// Show the thread panel under the root.
    OpenThread(MessageId),
}

/// A message as a list row shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub message: MessageId,
    pub author: SharedString,
    pub text: String,
    pub time: String,
    /// The message is still being fetched.
    pub loading: bool,
}

/// Parsed, truncated preview text per `(message, edited)`, bounded like
/// `RenderCache`, so a list re-render does not re-parse every row.
type PreviewKey = (MessageId, Option<MessageTs>);

pub struct PreviewCache {
    text: RefCell<LruCache<PreviewKey, Arc<str>>>,
}

impl Default for PreviewCache {
    fn default() -> Self {
        Self {
            text: RefCell::new(LruCache::new(
                NonZeroUsize::new(crate::render_cache::CAPACITY).expect("non-zero"),
            )),
        }
    }
}

/// The preview of `id`; a placeholder while the message is not held.
pub fn preview<S: CollectionsSource + ?Sized>(
    s: &S,
    id: &MessageId,
    cache: &PreviewCache,
    cx: &App,
) -> Preview {
    let l = cx.localizer();
    let cfg = s.time_config(cx);
    let time = format_date_time(&id.ts, cfg.clock, &cfg.zone, l);
    match s.referenced(id) {
        Some(m) => {
            let key = (id.clone(), m.edited.clone());
            let cached = cache.text.borrow_mut().get(&key).cloned();
            let text = cached.unwrap_or_else(|| {
                let plain = s.content().parse_text(&m.text).plain_text();
                let mut text: String = plain.chars().take(PREVIEW_CHARS).collect();
                if plain.chars().count() > PREVIEW_CHARS {
                    text.push('\u{2026}');
                }
                let text: Arc<str> = text.into();
                cache.text.borrow_mut().put(key, text.clone());
                text
            });
            Preview {
                message: id.clone(),
                author: author_name(m.author.as_ref().and_then(|u| s.member(u)), l),
                text: text.to_string(),
                time,
                loading: false,
            }
        }
        None => Preview {
            message: id.clone(),
            author: SharedString::default(),
            text: t!(l, "collections-loading-message").into_owned(),
            time,
            loading: true,
        },
    }
}

/// One saved item as the Later view shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedRow {
    pub preview: Preview,
    pub conversation: String,
    /// The formatted due date, when the item has one.
    pub due: Option<String>,
    /// The due time has passed and the item is not done: its pill is on the
    /// danger ground.
    pub overdue: bool,
    pub done: bool,
    pub archived: bool,
}

/// The due pill of a saved item and whether it is overdue (past due and
/// not done). Board Later: "Overdue · 09:00" (the time when it was due
/// today, else the date), "Due Nov 17".
pub(crate) fn due_label(
    due: Option<i64>,
    done: bool,
    now: i64,
    today: jiff::civil::Date,
    cfg: &SendLaterConfig,
    l: &i18n::Localizer,
) -> (Option<String>, bool) {
    let overdue = !done && due.is_some_and(|d| d < now);
    let hc = crate::message_row::hour_cycle(cfg.clock);
    let text = due
        .and_then(|d| jiff::Timestamp::from_second(d).ok())
        .map(|t| {
            let when = if t.to_zoned_datetime(cfg.zone.clone()).date() == today {
                l.time(t, &cfg.zone, hc)
            } else {
                l.date(t, &cfg.zone)
            };
            if overdue {
                t!(l, "saved-overdue", when = when).into_owned()
            } else {
                t!(l, "saved-due", date = when).into_owned()
            }
        });
    (text, overdue)
}

/// What a row of the due date menu does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DueChoice {
    /// Due at this time (unix seconds).
    At(i64),
    /// Open the custom date and time fields.
    Custom,
    /// Remove the due date.
    Clear,
}

/// One row of the due date menu: the send-later presets, "Custom...", and
/// "Clear" when the item has a due date.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DueRow {
    pub label: String,
    pub icon: crate::icon::IconName,
    /// The date or time at the right of a preset.
    pub detail: Option<String>,
    pub choice: DueChoice,
}

/// The open due date menu of one item.
struct DueMenu {
    id: MessageId,
    has_due: bool,
    custom: Option<DueCustom>,
}

/// The custom date and time fields of the due date menu.
struct DueCustom {
    date: Entity<TextInput>,
    time: Entity<TextInput>,
    /// The month the calendar draws.
    view: (i16, i8),
    _subs: Vec<Subscription>,
}

pub struct SavedView<S: CollectionsSource + 'static> {
    session: Entity<S>,
    due_menu: Option<DueMenu>,
    /// The first row of the open due date menu: it takes the focus on open.
    due_first: FocusHandle,
    /// The menu of this item was closed by the press now going on, so the
    /// clock button of the same item must not reopen it.
    due_just_closed: crate::menu_toggle::JustClosed<MessageId>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    previews: PreviewCache,
    _observe: Subscription,
    _release: Subscription,
}

impl<S: CollectionsSource + 'static> EventEmitter<CollectionEvent> for SavedView<S> {}

impl<S: CollectionsSource + 'static> SavedView<S> {
    pub fn new(session: Entity<S>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&session, |_, _, cx| cx.notify());
        // The tabs read one filter at a time; the aggregate views count what
        // is open and done, so the view hands the filter back when it goes.
        session.update(cx, |s, cx| {
            if s.saved_manage() {
                s.dispatch(Input::SavedFilter(SavedFilter::InProgress), cx);
            }
            s.dispatch(Input::OpenSaved, cx)
        });
        let release = cx.on_release(|this, cx| {
            this.session.update(cx, |s, cx| {
                s.dispatch(Input::SavedFilter(SavedFilter::Active), cx)
            });
        });
        Self {
            session,
            due_menu: None,
            due_first: cx.focus_handle().tab_stop(true),
            due_just_closed: Default::default(),
            _release: release,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            previews: PreviewCache::default(),
            _observe: observe,
        }
    }

    /// Open items first (newest save first), then done ones; `None` while loading.
    pub fn rows(&self, cx: &App) -> Option<Vec<SavedRow>> {
        let s = self.session.read(cx);
        let page = s.saved()?;
        let cfg = s.time_config(cx);
        let l = cx.localizer();
        let now = crate::now_secs(cx);
        let today = crate::now(cx).to_zoned_datetime(cfg.zone.clone()).date();
        let mut rows: Vec<(i64, SavedRow)> = page
            .items
            .iter()
            .map(|i| {
                let (due, overdue) = due_label(i.due, i.done, now, today, &cfg, l);
                (
                    i.saved_at,
                    SavedRow {
                        preview: preview(s, &i.message, &self.previews, cx),
                        conversation: s.conversation_label(&i.message.conversation, cx),
                        due,
                        overdue,
                        done: i.done,
                        archived: i.archived,
                    },
                )
            })
            .collect();
        rows.sort_by_key(|(at, r)| (r.done, std::cmp::Reverse(*at)));
        Some(rows.into_iter().map(|(_, r)| r).collect())
    }

    /// More items exist beyond the loaded pages.
    pub fn has_more(&self, cx: &App) -> bool {
        self.session
            .read(cx)
            .saved()
            .is_some_and(|p| p.next.is_some())
    }

    /// Loads the next page, when there is one.
    pub fn more(&mut self, cx: &mut Context<Self>) {
        if self.has_more(cx) {
            self.session
                .update(cx, |s, cx| s.dispatch(Input::MoreSaved, cx));
        }
    }

    /// Takes the message off the saved list.
    pub fn remove(&mut self, id: MessageId, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.dispatch(Input::SetSaved { id, saved: false }, cx)
        });
    }

    /// The tabs over the list, in order; none when the provider cannot manage
    /// saved items. Archived shows only where items can be archived.
    pub fn tabs(&self, cx: &App) -> Vec<SavedFilter> {
        let s = self.session.read(cx);
        if !s.saved_manage() {
            return Vec::new();
        }
        let mut tabs = vec![SavedFilter::InProgress, SavedFilter::Completed];
        if s.saved_archive() {
            tabs.push(SavedFilter::Archived);
        }
        tabs
    }

    /// Shows another tab; the tab already shown asks for nothing.
    pub fn select_filter(&mut self, f: SavedFilter, cx: &mut Context<Self>) {
        if self.session.read(cx).saved_filter() == f {
            return;
        }
        self.due_menu = None;
        self.session
            .update(cx, |s, cx| s.dispatch(Input::SavedFilter(f), cx));
    }

    /// The line shown when the tab holds nothing.
    pub fn empty_text(&self, cx: &App) -> String {
        let s = self.session.read(cx);
        match s.saved_filter() {
            SavedFilter::Active | SavedFilter::InProgress => t!(cx, "saved-empty"),
            SavedFilter::Completed => t!(cx, "saved-empty-completed"),
            SavedFilter::Archived => t!(cx, "saved-empty-archived"),
        }
        .into_owned()
    }

    fn update(&mut self, id: MessageId, change: SavedChange, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.dispatch(Input::UpdateSaved { id, change }, cx)
        });
    }

    /// Marks the item done or not done.
    pub fn set_done(&mut self, id: MessageId, done: bool, cx: &mut Context<Self>) {
        self.update(
            id,
            SavedChange {
                done: Some(done),
                ..Default::default()
            },
            cx,
        );
    }

    /// Archives or unarchives the item.
    pub fn set_archived(&mut self, id: MessageId, archived: bool, cx: &mut Context<Self>) {
        self.update(
            id,
            SavedChange {
                archived: Some(archived),
                ..Default::default()
            },
            cx,
        );
    }

    /// Opens the due date menu of the item; a second call closes it.
    pub fn open_due_menu(&mut self, id: MessageId, cx: &mut Context<Self>) {
        if self.due_menu.as_ref().is_some_and(|m| m.id == id) {
            self.due_menu = None;
        } else {
            let has_due = self
                .session
                .read(cx)
                .saved()
                .and_then(|p| p.items.iter().find(|i| i.message == id))
                .is_some_and(|i| i.due.is_some());
            self.due_menu = Some(DueMenu {
                id,
                has_due,
                custom: None,
            });
        }
        cx.notify();
    }

    /// The clock button: opens the menu with the first row focused, or
    /// closes it.
    fn toggle_due_menu(&mut self, id: MessageId, window: &mut Window, cx: &mut Context<Self>) {
        self.open_due_menu(id, cx);
        if self.due_menu.is_some() {
            window.focus(&self.due_first, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    pub fn close_due_menu(&mut self, cx: &mut Context<Self>) -> bool {
        let was = self.due_menu.take().is_some();
        if was {
            cx.notify();
        }
        was
    }

    /// The rows of the open due date menu: the send-later presets with their
    /// times, "Custom...", and "Clear" when the item has a due date.
    pub fn due_rows(&self, cx: &App) -> Option<Vec<DueRow>> {
        let menu = self.due_menu.as_ref()?;
        let cfg = self.session.read(cx).time_config(cx);
        let now = crate::now(cx).to_zoned_datetime(cfg.zone.clone());
        let l = cx.localizer();
        let mut rows: Vec<DueRow> = crate::send_later::preset_choices(&cfg.presets, &now)
            .into_iter()
            .map(|c| DueRow {
                label: crate::send_later::preset_label(&c.preset, c.at, &cfg, l),
                icon: crate::send_later::preset_icon(&c.preset),
                detail: if crate::send_later::preset_names_time(&c.preset) {
                    crate::send_later::date_label(c.at, &cfg, l)
                } else {
                    Some(crate::send_later::time_label(c.at, &cfg, l))
                },
                choice: DueChoice::At(c.at),
            })
            .collect();
        rows.push(DueRow {
            label: t!(l, "send-later-custom").into_owned(),
            icon: crate::icon::IconName::Calendar,
            detail: None,
            choice: DueChoice::Custom,
        });
        if menu.has_due {
            rows.push(DueRow {
                label: t!(l, "saved-due-clear").into_owned(),
                icon: crate::icon::IconName::X,
                detail: None,
                choice: DueChoice::Clear,
            });
        }
        Some(rows)
    }

    fn set_due(&mut self, at: Option<i64>, cx: &mut Context<Self>) {
        if let Some(menu) = self.due_menu.take() {
            self.update(
                menu.id,
                SavedChange {
                    due: Some(at),
                    ..Default::default()
                },
                cx,
            );
            cx.notify();
        }
    }

    /// Acts on row `ix` of the due date menu: sets a preset, opens the custom
    /// fields, or clears the date.
    pub fn choose_due(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.due_rows(cx).and_then(|r| r.into_iter().nth(ix)) else {
            return;
        };
        match row.choice {
            DueChoice::At(at) => self.set_due(Some(at), cx),
            DueChoice::Clear => self.set_due(None, cx),
            DueChoice::Custom => self.begin_due_custom(window, cx),
        }
    }

    fn begin_due_custom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.session.read(cx).time_config(cx);
        let now = crate::now(cx).to_zoned_datetime(cfg.zone);
        let (d, t) = crate::datetime_picker::default_fields(&now);
        let date = cx.new(TextInput::new);
        let time = cx.new(TextInput::new);
        date.update(cx, |i, cx| i.set_text(&d, cx));
        time.update(cx, |i, cx| i.set_text(&t, cx));
        let view = crate::datetime_picker::view_month(&d, now.date());
        let subs = vec![
            cx.observe(&date, |_, _, cx| cx.notify()),
            cx.observe(&time, |_, _, cx| cx.notify()),
        ];
        let l = cx.localizer();
        let (dp, tp) = (
            t!(l, "send-later-date-placeholder").into_owned(),
            t!(l, "send-later-time-placeholder").into_owned(),
        );
        date.update(cx, |i, _| i.set_placeholder(dp));
        time.update(cx, |i, _| i.set_placeholder(tp));
        let focus = time.read(cx).focus_handle(cx);
        if let Some(menu) = &mut self.due_menu {
            menu.custom = Some(DueCustom {
                date,
                time,
                view,
                _subs: subs,
            });
        }
        window.focus(&focus, cx);
        cx.notify();
    }

    /// What the custom fields say, while they are open.
    pub fn due_custom_check(&self, cx: &App) -> Option<crate::CustomCheck> {
        let c = self.due_menu.as_ref()?.custom.as_ref()?;
        let cfg = self.session.read(cx).time_config(cx);
        let now = crate::now(cx).to_zoned_datetime(cfg.zone);
        Some(crate::check_custom(
            c.date.read(cx).text(),
            c.time.read(cx).text(),
            &now,
        ))
    }

    /// Replaces the custom date and time fields.
    pub fn set_due_custom(&mut self, date: &str, time: &str, cx: &mut Context<Self>) {
        let view = crate::datetime_picker::parse_date(date).map(|d| (d.year(), d.month()));
        if let Some(c) = self.due_menu.as_mut().and_then(|m| m.custom.as_mut()) {
            c.date.update(cx, |i, cx| i.set_text(date, cx));
            c.time.update(cx, |i, cx| i.set_text(time, cx));
            if let Some(v) = view {
                c.view = v;
            }
        }
    }

    /// Sets the custom time when it is valid; otherwise the fields stay open
    /// with the reason shown.
    pub fn submit_due_custom(&mut self, cx: &mut Context<Self>) {
        if let Some(crate::CustomCheck::Ok(at)) = self.due_custom_check(cx) {
            self.set_due(Some(at), cx);
        }
    }

    fn pick_due_day(&mut self, date: jiff::civil::Date, cx: &mut Context<Self>) {
        if let Some(c) = self.due_menu.as_mut().and_then(|m| m.custom.as_mut()) {
            c.date.update(cx, |i, cx| i.set_text(&date.to_string(), cx));
            c.view = (date.year(), date.month());
            cx.notify();
        }
    }

    fn shift_due_calendar(&mut self, delta: i8, cx: &mut Context<Self>) {
        if let Some(c) = self.due_menu.as_mut().and_then(|m| m.custom.as_mut()) {
            c.view = crate::datetime_picker::shift_month(c.view.0, c.view.1, delta);
            cx.notify();
        }
    }

    pub fn open(&mut self, id: MessageId, cx: &mut Context<Self>) {
        cx.emit(CollectionEvent::OpenMessage(id));
    }

    fn near_bottom(&self) -> bool {
        let max = self.scroll.max_offset().y;
        // design: allow scroll distance that loads more: behaviour, not chrome
        max > px(0.0) && self.scroll.offset().y <= -(max - px(48.0))
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" && !self.close_due_menu(cx) {
            cx.emit(CollectionEvent::Close);
        }
    }
}

impl<S: CollectionsSource + 'static> Focusable for SavedView<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The title strip with a close button, shared by Later and Threads: the
/// board's 56 px header on the surface ground. `call` is the running call's
/// pill, where it sits in the header row.
#[allow(clippy::too_many_arguments)]
pub(crate) fn title_bar(
    id: &'static str,
    title: String,
    close_label: String,
    theme: &themes::Theme,
    call: Option<gpui::Entity<crate::CallPill>>,
    workspace: Option<gpui::SharedString>,
    cx: &App,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> gpui::Div {
    let colors = theme.colors();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(themes::metrics::SPACE_4)
        .h(themes::metrics::LAYOUT_HEADER)
        .px(themes::metrics::SPACE_7)
        .bg(colors.surface_background)
        .border_b(themes::metrics::border_width_hairline())
        .border_color(parla_tokens(theme).border_subtle)
        .child(crate::pane_workspace::titled(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(themes::metrics::font_size_xl())
                .font_weight(themes::metrics::font_weight_bold())
                .child(title),
            workspace,
            cx,
        ))
        .children(call)
        .child(
            crate::controls::icon_button(
                id,
                crate::icon::IconName::X,
                close_label,
                colors,
                on_close,
            )
            .debug_selector(move || id.to_string()),
        )
}

/// The ground of a list under a [`title_bar`]: the app background, with the
/// row cards on it.
pub(crate) fn list_ground(
    id: &'static str,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .pb(themes::metrics::SPACE_5)
        .bg(colors.background)
}

/// One row card of a list: surface fill, hairline border, large radius, the
/// hover fill on pointer.
pub(crate) fn row_card(
    id: impl Into<gpui::ElementId>,
    theme: &themes::Theme,
) -> gpui::Stateful<gpui::Div> {
    let colors = theme.colors();
    let hover = colors.element_hover;
    div()
        .id(id)
        .flex()
        .gap(themes::metrics::SPACE_4)
        .justify_between()
        .mx(themes::metrics::SPACE_7)
        .mt(themes::metrics::SPACE_5)
        .px(themes::metrics::SPACE_6)
        .py(themes::metrics::SPACE_5)
        .rounded(themes::metrics::radius_lg())
        .border(themes::metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.surface_background)
        .cursor_pointer()
        .hover(move |d| d.bg(hover))
}

/// A list's empty or loading line, centred on the ground.
pub(crate) fn list_note(text: String, colors: &themes::ThemeColors) -> gpui::Div {
    div()
        .flex()
        .justify_center()
        .px(themes::metrics::SPACE_7)
        .py(themes::metrics::SPACE_9)
        .text_size(themes::metrics::font_size_sm())
        .text_color(colors.text_muted)
        .child(text)
}

/// A row: the author and time, then the text, with the muted `meta` line.
pub(crate) fn row_shell(
    p: &Preview,
    meta: Option<String>,
    colors: &themes::ThemeColors,
    subtle: gpui::Hsla,
) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(themes::metrics::SPACE_1)
        .child(
            div()
                .flex()
                .gap(themes::metrics::SPACE_4)
                .items_baseline()
                .child(
                    div()
                        .text_size(themes::metrics::font_size_sm())
                        .font_weight(themes::metrics::font_weight_bold())
                        .child(p.author.clone()),
                )
                .child(
                    div()
                        .text_size(themes::metrics::font_size_xs())
                        .text_color(subtle)
                        .child(p.time.clone()),
                ),
        )
        .child(
            div()
                .text_size(themes::metrics::font_size_sm())
                .text_color(if p.loading {
                    colors.text_muted
                } else {
                    colors.text
                })
                .child(p.text.clone()),
        )
        .children(meta.map(|m| {
            div()
                .text_size(themes::metrics::font_size_xs())
                .text_color(colors.text_muted)
                .child(m)
        }))
}

impl<S: CollectionsSource + 'static> Render for SavedView<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let subtle = parla_tokens(&theme).text_subtle;
        let rows = self.rows(cx);
        let has_more = self.has_more(cx);
        let manage = self.session.read(cx).saved_manage();
        let archive = self.session.read(cx).saved_archive();
        let filter = self.session.read(cx).saved_filter();
        let tabs = self.tabs(cx);
        let open_due = self.due_menu.as_ref().map(|m| m.id.clone());
        let this = cx.entity();
        let mut body = list_ground("saved-list", colors)
            .debug_selector(|| "saved-list".into())
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _, _, cx| {
                if this.near_bottom() {
                    this.more(cx);
                }
            }));
        match rows {
            None => {
                body = body.child(list_note(
                    t!(cx, "collections-loading").into_owned(),
                    colors,
                ));
            }
            Some(rows) if rows.is_empty() => {
                body = body.child(crate::motion::hello(
                    "saved-hello",
                    list_note(self.empty_text(cx), colors).debug_selector(|| "saved-empty".into()),
                    cx,
                ));
                // A client-filtered page can be empty with more behind it.
                if has_more {
                    body = body.child(self.render_more(colors, cx));
                }
            }
            Some(rows) => {
                for (ix, r) in rows.into_iter().enumerate() {
                    let id = r.preview.message.clone();
                    let remove_id = id.clone();
                    let remove_label = t!(cx, "saved-remove").into_owned();
                    let (done, archived) = (r.done, r.archived);
                    let meta = r.conversation.clone();
                    // The due date as the board's pill: danger-soft when
                    // overdue, the sunken ground otherwise.
                    let due_pill = r.due.clone().map(|text| {
                        let tokens = parla_tokens(&theme);
                        let (ground, fg) = if r.overdue {
                            (tokens.danger_soft, theme.status().error)
                        } else {
                            (tokens.bg_sunken, colors.text_muted)
                        };
                        div().flex().child(
                            div()
                                .debug_selector(move || format!("saved-due-{ix}"))
                                .flex()
                                .items_center()
                                .gap(themes::metrics::SPACE_2)
                                .mt(themes::metrics::SPACE_3)
                                .px(themes::metrics::SPACE_4)
                                .py(themes::metrics::SPACE_1)
                                .rounded(themes::metrics::radius_full())
                                .bg(ground)
                                .text_size(themes::metrics::font_size_xs())
                                .font_weight(themes::metrics::font_weight_semibold())
                                .text_color(fg)
                                .child(
                                    crate::icon::Icon::new(crate::icon::IconName::Clock)
                                        .size(themes::metrics::ICON_SIZE_SM)
                                        .color(fg),
                                )
                                .child(text),
                        )
                    });
                    body = body.child(
                        row_card(("saved-row", ix), &theme)
                            .debug_selector(move || format!("saved-row-{ix}"))
                            .when(r.done, |d| {
                                d.opacity(theme.colors().opacity.done.unwrap_or(0.6))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(row_shell(
                                        &r.preview,
                                        Some(meta).filter(|m| !m.is_empty()),
                                        colors,
                                        subtle,
                                    ))
                                    .children(due_pill),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_start()
                                    .gap(themes::metrics::SPACE_2)
                                    .when(manage, |d| {
                                        let (done_id, due_id, arch_id) =
                                            (id.clone(), id.clone(), id.clone());
                                        let (t_done, t_arch) = (this.clone(), this.clone());
                                        let t_due = this.clone();
                                        let done_label = if done {
                                            t!(cx, "saved-mark-not-done")
                                        } else {
                                            t!(cx, "saved-mark-done")
                                        }
                                        .into_owned();
                                        let arch_label = if archived {
                                            t!(cx, "saved-unarchive")
                                        } else {
                                            t!(cx, "saved-archive")
                                        }
                                        .into_owned();
                                        let menu_open = open_due.as_ref() == Some(&due_id);
                                        d.child(
                                            crate::controls::icon_button_styled(
                                                ("saved-done", ix),
                                                crate::icon::IconName::CheckCircle,
                                                done_label.clone(),
                                                crate::controls::IconButtonSize::Large,
                                                done.then_some(colors.text_accent),
                                                done,
                                                colors,
                                                move |_, cx| {
                                                    cx.stop_propagation();
                                                    let id = done_id.clone();
                                                    t_done.update(cx, |v, cx| {
                                                        v.set_done(id, !done, cx)
                                                    });
                                                },
                                            )
                                            .debug_selector(move || format!("saved-done-{ix}"))
                                            .aria_label(done_label),
                                        )
                                        .child(
                                            div()
                                                .relative()
                                                .child(
                                                    crate::controls::icon_button_styled(
                                                        ("saved-due-menu", ix),
                                                        crate::icon::IconName::Clock,
                                                        t!(cx, "saved-due-menu").into_owned(),
                                                        crate::controls::IconButtonSize::Large,
                                                        None,
                                                        menu_open,
                                                        colors,
                                                        move |w, cx| {
                                                            cx.stop_propagation();
                                                            let id = due_id.clone();
                                                            t_due.update(cx, |v, cx| {
                                                                // This press just closed the menu: leave it closed.
                                                                if !v.due_just_closed.take(&id) {
                                                                    v.toggle_due_menu(id, w, cx)
                                                                }
                                                            });
                                                        },
                                                    )
                                                    .debug_selector(move || {
                                                        format!("saved-due-menu-{ix}")
                                                    })
                                                    .aria_label(
                                                        t!(cx, "saved-due-menu").into_owned(),
                                                    ),
                                                )
                                                .when(menu_open, |d| {
                                                    d.child(self.render_due_menu(&theme, cx))
                                                }),
                                        )
                                        .when(
                                            archive,
                                            |d| {
                                                let a = crate::controls::icon_button_styled(
                                                    ("saved-archive", ix),
                                                    crate::icon::IconName::Archive,
                                                    arch_label.clone(),
                                                    crate::controls::IconButtonSize::Large,
                                                    archived.then_some(colors.text_accent),
                                                    archived,
                                                    colors,
                                                    move |_, cx| {
                                                        cx.stop_propagation();
                                                        let id = arch_id.clone();
                                                        t_arch.update(cx, |v, cx| {
                                                            v.set_archived(id, !archived, cx)
                                                        });
                                                    },
                                                )
                                                .debug_selector(move || {
                                                    format!("saved-archive-{ix}")
                                                })
                                                .aria_label(arch_label);
                                                d.child(a)
                                            },
                                        )
                                    })
                                    .child(crate::controls::on_activate(
                                        div()
                                            .id(("saved-remove", ix))
                                            .debug_selector(move || format!("saved-remove-{ix}"))
                                            .flex_none()
                                            .text_size(themes::metrics::text_xs())
                                            .text_color(colors.text_accent)
                                            .cursor_pointer()
                                            .tab_stop(true)
                                            .focusable()
                                            .focus_visible(crate::controls::focus_style(colors))
                                            .role(gpui::Role::Button)
                                            .aria_label(remove_label.clone())
                                            .child(remove_label),
                                        cx,
                                        move |this, _, cx| {
                                            cx.stop_propagation();
                                            this.remove(remove_id.clone(), cx)
                                        },
                                    )),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.open(id.clone(), cx))),
                    );
                }
                if has_more {
                    body = body.child(self.render_more(colors, cx));
                }
            }
        }
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            // Runs before the due menu's press-outside (crate::menu_toggle).
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.due_just_closed.clear();
            }))
            .size_full()
            .flex()
            .flex_col()
            .text_color(colors.text)
            .child(title_bar(
                "saved-close",
                t!(cx, "saved-title").into_owned(),
                t!(cx, "close-label").into_owned(),
                &theme,
                crate::header_call_pill(window, cx),
                crate::pane_workspace::name(cx.entity_id(), cx),
                cx,
                {
                    let this = cx.entity();
                    move |_, cx| this.update(cx, |_, cx| cx.emit(CollectionEvent::Close))
                },
            ))
            .when(!tabs.is_empty(), |d| {
                d.child(self.render_tabs(&tabs, filter, &theme, cx))
            })
            .child(body)
    }
}

impl<S: CollectionsSource + 'static> SavedView<S> {
    /// The "more" control under the list.
    fn render_more(&self, colors: &themes::ThemeColors, cx: &mut Context<Self>) -> gpui::Div {
        let label = t!(cx, "collections-more").into_owned();
        div().child(crate::controls::on_activate(
            div()
                .id("saved-more")
                .debug_selector(|| "saved-more".into())
                .mx(themes::metrics::SPACE_7)
                .mt(themes::metrics::SPACE_5)
                .text_size(themes::metrics::font_size_sm())
                .font_weight(themes::metrics::font_weight_semibold())
                .text_color(colors.text_accent)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .role(gpui::Role::Button)
                .aria_label(label.clone())
                .child(label),
            cx,
            |this, _, cx| this.more(cx),
        ))
    }

    /// The In progress, Completed and Archived tabs over the list.
    fn render_tabs(
        &self,
        tabs: &[SavedFilter],
        current: SavedFilter,
        theme: &themes::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = theme.colors();
        let segments: Vec<_> = tabs
            .iter()
            .map(|&f| {
                let (id, label) = match f {
                    SavedFilter::Active | SavedFilter::InProgress => (
                        "saved-tab-in-progress",
                        t!(cx, "saved-tab-in-progress").into_owned(),
                    ),
                    SavedFilter::Completed => (
                        "saved-tab-completed",
                        t!(cx, "saved-tab-completed").into_owned(),
                    ),
                    SavedFilter::Archived => (
                        "saved-tab-archived",
                        t!(cx, "saved-tab-archived").into_owned(),
                    ),
                };
                crate::controls::on_activate(
                    crate::settings_controls::segment(id, label.clone(), f == current, colors)
                        .debug_selector(move || id.to_string())
                        .role(gpui::Role::RadioButton)
                        .aria_label(label),
                    cx,
                    move |this, _, cx| this.select_filter(f, cx),
                )
            })
            .collect();
        div()
            .flex()
            .flex_none()
            .px(themes::metrics::SPACE_7)
            .pt(themes::metrics::SPACE_5)
            .bg(colors.background)
            .child(crate::settings_controls::segmented_group(
                "saved-tabs",
                t!(cx, "saved-tabs-label").into_owned(),
                segments,
                colors,
            ))
    }

    /// The due date menu under the row's clock button: presets, Custom (a
    /// calendar and a time), Clear.
    fn render_due_menu(&self, theme: &themes::Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let l = cx.localizer();
        let menu_id = self.due_menu.as_ref().map(|m| m.id.clone());
        let frame = div()
            .id("saved-due-menu-frame")
            .role(gpui::Role::Menu)
            .aria_label(t!(l, "saved-due-menu").into_owned())
            .debug_selector(|| "saved-due-menu".into())
            .flex()
            .flex_col()
            .w(themes::metrics::LAYOUT_POPOVER_SEND_LATER)
            .py(themes::metrics::SPACE_2)
            .rounded(themes::metrics::radius_lg())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .occlude()
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                // Kept until the clock button's click: the view root clears
                // it at the start of every press.
                if this.close_due_menu(cx)
                    && let Some(id) = &menu_id
                {
                    this.due_just_closed.closed(id.clone());
                }
            }));
        let menu = if let Some(c) = self.due_menu.as_ref().and_then(|m| m.custom.as_ref()) {
            let cfg = self.session.read(cx).time_config(cx);
            let check = self.due_custom_check(cx);
            let l = cx.localizer();
            let today = crate::now(cx).to_zoned_datetime(cfg.zone.clone()).date();
            let selected = c.date.read(cx).text().parse::<jiff::civil::Date>().ok();
            let (vy, vm) = c.view;
            let message = match check {
                Some(crate::CustomCheck::Past) => Some(t!(l, "send-later-past").into_owned()),
                Some(crate::CustomCheck::TooFar) => {
                    Some(t!(l, "send-later-too-far", days = domain::MAX_AHEAD_DAYS).into_owned())
                }
                Some(crate::CustomCheck::Invalid) => Some(t!(l, "send-later-invalid").into_owned()),
                _ => None,
            };
            let weekdays = crate::datetime_picker::weekday_head("saved-due", &tokens, l);
            let (prev_label, next_label) = (
                t!(l, "send-later-prev-month").into_owned(),
                t!(l, "send-later-next-month").into_owned(),
            );
            let heading = t!(
                l,
                "send-later-month",
                month = crate::datetime_picker::month_name(vm, l),
                year = vy.to_string()
            )
            .into_owned();
            let nav = |id: &'static str, icon, label: String, delta: i8, cx: &mut Context<Self>| {
                crate::controls::on_activate(
                    div()
                        .id(id)
                        .debug_selector(move || id.to_string())
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(themes::metrics::LAYOUT_ICON_BUTTON_SM)
                        .rounded(themes::metrics::radius_sm())
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(colors))
                        .role(gpui::Role::Button)
                        .aria_label(label)
                        .child(
                            crate::icon::Icon::new(icon)
                                .size(themes::metrics::ICON_SIZE_BASE)
                                .color(tokens.text_subtle),
                        ),
                    cx,
                    move |this, _, cx| this.shift_due_calendar(delta, cx),
                )
            };
            frame.child(
                div()
                    .flex()
                    .flex_col()
                    .py(themes::metrics::SPACE_3)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(themes::metrics::SPACE_4)
                            .child(nav(
                                "saved-due-prev-month",
                                crate::icon::IconName::ChevLeft,
                                prev_label,
                                -1,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_center()
                                    .text_size(themes::metrics::font_size_sm())
                                    .font_weight(themes::metrics::font_weight_semibold())
                                    .child(heading),
                            )
                            .child(nav(
                                "saved-due-next-month",
                                crate::icon::IconName::ChevRight,
                                next_label,
                                1,
                                cx,
                            )),
                    )
                    .child(weekdays)
                    .child(crate::datetime_picker::calendar_grid(
                        "saved-due",
                        (vy, vm),
                        selected,
                        today,
                        None,
                        colors,
                        &tokens,
                        cx,
                        |this: &mut Self, date, cx| this.pick_due_day(date, cx),
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(themes::metrics::SPACE_3)
                            .px(themes::metrics::SPACE_4)
                            .pt(themes::metrics::SPACE_3)
                            .child(
                                div()
                                    .id("saved-due-time")
                                    .debug_selector(|| "saved-due-time".into())
                                    .flex()
                                    .flex_1()
                                    .min_w_0()
                                    .items_center()
                                    .gap(themes::metrics::SPACE_2)
                                    .h(themes::metrics::ruled_rows(
                                        themes::metrics::LAYOUT_INPUT_MIN,
                                        &[themes::metrics::font_size_md()],
                                        themes::metrics::border_width_hairline() * 2.0,
                                    ))
                                    .px(themes::metrics::SPACE_4)
                                    .rounded(themes::metrics::radius_md())
                                    .border(themes::metrics::border_width_hairline())
                                    .border_color(tokens.border_control)
                                    .bg(colors.surface_background)
                                    .child(
                                        crate::icon::Icon::new(crate::icon::IconName::Clock)
                                            .size(themes::metrics::ICON_SIZE_SM)
                                            .color(tokens.text_subtle),
                                    )
                                    .child(div().flex_1().min_w_0().child(c.time.clone())),
                            )
                            .child(crate::controls::on_activate(
                                crate::controls::button(
                                    "saved-due-set",
                                    t!(cx, "saved-due-set").into_owned(),
                                    crate::controls::ButtonKind::Primary,
                                    matches!(check, Some(crate::CustomCheck::Ok(_))),
                                    colors,
                                )
                                .debug_selector(|| "saved-due-set".into())
                                .flex_none()
                                .min_h(themes::metrics::LAYOUT_INPUT_MIN)
                                .px(themes::metrics::SPACE_5)
                                .text_size(themes::metrics::font_size_sm()),
                                cx,
                                |this, _, cx| this.submit_due_custom(cx),
                            )),
                    )
                    .when_some(message, |d, m| {
                        d.child(
                            div()
                                .debug_selector(|| "saved-due-error".into())
                                .px(themes::metrics::SPACE_4)
                                .pt(themes::metrics::SPACE_2)
                                .text_color(theme.status().error)
                                .text_size(themes::metrics::font_size_2xs())
                                .child(m),
                        )
                    }),
            )
        } else {
            let mut list = frame.child(
                div()
                    .px(themes::metrics::SPACE_5)
                    .pb(themes::metrics::SPACE_2)
                    .text_size(themes::metrics::font_size_2xs())
                    .font_weight(themes::metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "saved-due-menu").into_owned().to_uppercase()),
            );
            for (i, r) in self
                .due_rows(cx)
                .unwrap_or_default()
                .into_iter()
                .enumerate()
            {
                list = list.child(crate::controls::on_activate(
                    div()
                        .id(("saved-due-row", i))
                        .when(i == 0, |d| d.track_focus(&self.due_first))
                        .debug_selector(move || format!("saved-due-row-{i}"))
                        .flex()
                        .items_center()
                        .gap(themes::metrics::SPACE_3)
                        .mx(themes::metrics::SPACE_2)
                        .px(themes::metrics::SPACE_4)
                        .h(themes::metrics::SPACE_9)
                        .rounded(themes::metrics::radius_sm())
                        .text_size(themes::metrics::font_size_sm())
                        .text_color(colors.text)
                        .cursor_pointer()
                        .hover(move |d| d.bg(colors.element_hover))
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(colors))
                        .role(gpui::Role::MenuItem)
                        .aria_label(r.label.clone())
                        .child(
                            crate::icon::Icon::new(r.icon)
                                .size(themes::metrics::ICON_SIZE_MD)
                                .color(tokens.text_subtle),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(r.label))
                        .when_some(r.detail, |d, detail| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(themes::metrics::font_size_xs())
                                    .text_color(tokens.text_subtle)
                                    .child(detail),
                            )
                        }),
                    cx,
                    move |this, w, cx| this.choose_due(i, w, cx),
                ));
            }
            list
        };
        gpui::deferred(
            div()
                .absolute()
                .top_full()
                .right_0()
                .mt(themes::metrics::SPACE_2)
                .child(menu),
        )
        .into_any_element()
    }
}

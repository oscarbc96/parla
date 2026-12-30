//! A list document, read-only: a table of typed columns and rows you can
//! scroll, sort (click a column heading) and filter (a text box), with Open in
//! browser when the provider gives a link to edit it there. Used by the list
//! viewer window. The list is read once when the view opens (and again on
//! Retry); nothing is cached beyond the view. The shown rows are worked out
//! when the list, the sort or the filter changes, never while drawing.

use std::ops::Range;
use std::sync::Arc;

use domain::{
    ChoiceTone, ColumnKind, ColumnRole, ConversationKind, FileId, ImageRef, ListCell, ListDoc,
    MAX_LIST_ROWS, SortDir, UserId,
};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable as _, IntoElement, Pixels, Render,
    ScrollHandle, SharedString, Subscription, UniformListScrollHandle, Window, div, prelude::*,
    uniform_list,
};
use i18n::Localizer;
use jiff::civil::Date;
use themes::metrics::{
    ICON_SIZE_BASE, ICON_SIZE_SM, LAYOUT_AVATAR_THREAD, LAYOUT_LIST_COLUMN_W, LAYOUT_LIST_FILTER_W,
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6, font_size_lg, font_size_sm, font_size_xs,
    font_weight_semibold, radius_full,
};
use themes::{ActiveTheme, parla_tokens};

use crate::icon::{Icon, IconName};
use crate::rich_text::{OpenUrl, open_link_external};
use crate::text_input::{TextInput, TextInputEvent};
use crate::timeline::TimelineSource;

/// Answers a list read: the list, or why it failed. Runs on the main thread.
pub type ListDone = Box<dyn FnOnce(Result<ListDoc, ListError>, &mut App)>;

/// Why a list read failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListError {
    /// The list is over the provider's cap; a retry would fail the same way.
    TooLarge,
    /// Anything else (offline, expired, gone): worth a retry.
    Failed,
}

/// What a list view needs from the session, beyond names of people.
pub trait ListSource: TimelineSource + 'static {
    /// Reads list `id`, then calls `done` (not inside this call).
    fn load_list(&mut self, id: FileId, done: ListDone, cx: &mut App);
}

/// Where the list is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListLoad {
    Loading,
    Failed,
    /// Over the size cap: shown as such, with no Retry.
    TooLarge,
    Ready,
}

/// A link of a cell: the address and its screen reader label.
struct LinkCell {
    url: SharedString,
    label: SharedString,
}

/// One cell as drawn, built when the list lands.
enum Cell {
    Empty,
    Text(SharedString),
    Number(SharedString),
    Check(bool),
    Date(DateCell),
    People {
        faces: Vec<Face>,
        names: SharedString,
    },
    Choices(Vec<(SharedString, ChoiceTone)>),
    Links(Vec<LinkCell>),
}

/// The most avatars a people cell draws; the names still list everyone.
const MAX_FACES: usize = 3;

/// One person of a people cell.
struct Face {
    name: SharedString,
    initials: SharedString,
    image: Option<ImageRef>,
}

/// A date as drawn, against the day the cells were built.
struct DateCell {
    text: SharedString,
    /// "Overdue: ..." when it is a due date in the past on an open row.
    overdue: Option<SharedString>,
    selector: &'static str,
}

/// The texts of the view, built when they change (the list, the sort, the
/// filter, the locale), not per frame.
#[derive(Default)]
struct Labels {
    title: SharedString,
    /// "in #channel", when the list is shared in one we know.
    channel: Option<SharedString>,
    open: Option<SharedString>,
    count: SharedString,
    truncated: SharedString,
    check_on: SharedString,
    check_off: SharedString,
    loading: String,
    too_large_title: String,
    too_large_hint: String,
    error_title: String,
    error_hint: String,
    retry: String,
    no_rows_title: String,
    no_match_title: String,
    no_match_hint: String,
    /// One per column: "Name, sorted ascending".
    columns: Vec<SharedString>,
}

pub struct ListView<S: ListSource> {
    session: Entity<S>,
    id: FileId,
    load: ListLoad,
    list: Option<ListDoc>,
    /// `cells[row][column]`, parallel to `list.rows`.
    cells: Vec<Vec<Cell>>,
    /// The column names as drawn, parallel to `list.columns`.
    names: Vec<SharedString>,
    sort: Option<(usize, SortDir)>,
    query: String,
    /// Row indices shown, in order.
    shown: Vec<usize>,
    /// Width of the whole table: one column width per column.
    table_w: Pixels,
    labels: Labels,
    /// Bumped on each load so an answer for an older one is dropped.
    generation: u64,
    open_url: Option<OpenUrl>,
    input: Entity<TextInput>,
    scroll: UniformListScrollHandle,
    hscroll: ScrollHandle,
    focus: FocusHandle,
    _input_sub: Subscription,
    _locale_sub: Subscription,
}

fn member_name<S: ListSource>(s: &S) -> impl Fn(&UserId) -> Option<Arc<str>> + '_ {
    move |u| {
        s.member(u).and_then(|m| {
            [&m.display_name, &m.real_name]
                .into_iter()
                .find(|n| !n.is_empty())
                .cloned()
        })
    }
}

/// A `YYYY-MM-DD` value as drawn: the days around `today` as words, others
/// in the active language; `due` marks a due date of a row not yet done.
fn date_cell(iso: &str, today: Date, due: bool, l: &Localizer) -> DateCell {
    let date = crate::datetime_picker::parse_date(iso);
    let (text, selector) = match date {
        Some(d) if d == today => (t!(l, "list-date-today").into_owned(), "list-date-today"),
        Some(d) if Some(d) == today.tomorrow().ok() => (
            t!(l, "list-date-tomorrow").into_owned(),
            "list-date-tomorrow",
        ),
        Some(d) if Some(d) == today.yesterday().ok() => (
            t!(l, "list-date-yesterday").into_owned(),
            "list-date-yesterday",
        ),
        _ => (crate::datetime_picker::date_text(iso, l), "list-date"),
    };
    let overdue = (due && date.is_some_and(|d| d < today))
        .then(|| SharedString::from(t!(l, "list-date-overdue", date = text.clone()).into_owned()));
    DateCell {
        selector: if overdue.is_some() {
            "list-date-overdue"
        } else {
            selector
        },
        text: text.into(),
        overdue,
    }
}

/// The cells of `list` as drawn.
fn build_cells<S: ListSource>(
    list: &ListDoc,
    source: &S,
    today: Date,
    l: &Localizer,
) -> Vec<Vec<Cell>> {
    let name = member_name(source);
    let empty = ListCell::Empty;
    list.rows
        .iter()
        .map(|row| {
            let done = list.columns.iter().enumerate().any(|(c, col)| {
                col.role == ColumnRole::Done && row.cells.get(c) == Some(&ListCell::Check(true))
            });
            list.columns
                .iter()
                .enumerate()
                .map(|(c, column)| match row.cells.get(c).unwrap_or(&empty) {
                    ListCell::Empty => Cell::Empty,
                    ListCell::Check(b) => Cell::Check(*b),
                    ListCell::Number(_) => Cell::Number(row.cells[c].display(&name).into()),
                    ListCell::Date(d) => Cell::Date(date_cell(
                        d,
                        today,
                        column.role == ColumnRole::Due && !done,
                        l,
                    )),
                    ListCell::People(p) if !p.is_empty() => Cell::People {
                        faces: p
                            .iter()
                            .take(MAX_FACES)
                            .map(|u| {
                                let n = name(u).unwrap_or_else(|| u.0.clone());
                                Face {
                                    initials: crate::badge::initials_shared(&n),
                                    image: source
                                        .member(u)
                                        .and_then(|m| m.avatar_for(f32::from(LAYOUT_AVATAR_THREAD)))
                                        .cloned(),
                                    name: SharedString::from(n.to_string()),
                                }
                            })
                            .collect(),
                        names: row.cells[c].display(&name).into(),
                    },
                    ListCell::Choices(v) => Cell::Choices(
                        v.iter()
                            .map(|s| {
                                let tone = column
                                    .tones
                                    .iter()
                                    .find(|(label, _)| label == s)
                                    .map_or(ChoiceTone::Neutral, |(_, t)| *t);
                                (SharedString::from(s.to_string()), tone)
                            })
                            .collect(),
                    ),
                    ListCell::Links(v) => Cell::Links(
                        v.iter()
                            .map(|u| LinkCell {
                                url: SharedString::from(u.to_string()),
                                label: SharedString::from(
                                    t!(l, "list-link-open", url = u.to_string()).into_owned(),
                                ),
                            })
                            .collect(),
                    ),
                    other => {
                        let text = other.display(&name);
                        if text.is_empty() {
                            Cell::Empty
                        } else {
                            Cell::Text(text.into())
                        }
                    }
                })
                .collect()
        })
        .collect()
}

impl<S: ListSource> ListView<S> {
    /// A view that reads list `id` now. Links open through `open_url` (the
    /// app's link opener), else the platform's.
    pub fn new(
        session: Entity<S>,
        id: FileId,
        open_url: Option<OpenUrl>,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = t!(cx, "list-filter-placeholder").into_owned();
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            i.set_placeholder(placeholder);
            i
        });
        let input_sub = cx.subscribe(&input, |this, input, _: &TextInputEvent, cx| {
            let text = input.read(cx).text().to_string();
            if text != this.query {
                this.query = text;
                this.refresh(cx);
            }
        });
        let locale_sub = cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            let placeholder = t!(cx, "list-filter-placeholder").into_owned();
            this.input.update(cx, |i, _| i.set_placeholder(placeholder));
            this.rebuild_cells(cx);
            // The filter matches the text as drawn, which just changed.
            this.refresh(cx);
        });
        let mut this = Self {
            session,
            id,
            load: ListLoad::Loading,
            list: None,
            cells: Vec::new(),
            names: Vec::new(),
            sort: None,
            query: String::new(),
            shown: Vec::new(),
            table_w: Pixels::ZERO,
            labels: Labels::default(),
            generation: 0,
            open_url,
            input,
            scroll: UniformListScrollHandle::new(),
            hscroll: ScrollHandle::new(),
            focus: cx.focus_handle().tab_stop(true),
            _input_sub: input_sub,
            _locale_sub: locale_sub,
        };
        this.relabel(cx);
        this.reload(cx);
        this
    }

    pub fn load(&self) -> ListLoad {
        self.load
    }

    /// The list shown, once read.
    pub fn list(&self) -> Option<&ListDoc> {
        self.list.as_ref()
    }

    /// The row indices shown, in order (after sort and filter).
    pub fn shown_rows(&self) -> &[usize] {
        &self.shown
    }

    /// The column sorted and its direction, if any.
    pub fn sort(&self) -> Option<(usize, SortDir)> {
        self.sort
    }

    /// The list title, once it is read (the window title follows it).
    pub fn title(&self) -> Option<&SharedString> {
        (self.load == ListLoad::Ready).then_some(&self.labels.title)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// The filter box.
    pub fn filter_input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// Reads the list again (on open, or Retry).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.load = ListLoad::Loading;
        let this = cx.weak_entity();
        // The host may answer while it is itself being updated; take the
        // answer on the next cycle.
        let done: ListDone = Box::new(move |r, cx| {
            cx.defer(move |cx| {
                this.update(cx, |v, cx| v.answered(generation, r, cx)).ok();
            });
        });
        let id = self.id.clone();
        self.session.update(cx, |s, cx| s.load_list(id, done, cx));
        cx.notify();
    }

    fn answered(&mut self, generation: u64, r: Result<ListDoc, ListError>, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        match r {
            Ok(list) => {
                let names = list
                    .columns
                    .iter()
                    .map(|c| SharedString::from(c.name.to_string()))
                    .collect();
                self.table_w = LAYOUT_LIST_COLUMN_W * list.columns.len() as f32;
                self.names = names;
                self.sort = None;
                self.list = Some(list);
                self.rebuild_cells(cx);
                self.load = ListLoad::Ready;
                self.refresh(cx);
            }
            Err(e) => {
                self.list = None;
                self.cells = Vec::new();
                self.shown = Vec::new();
                self.load = match e {
                    ListError::TooLarge => ListLoad::TooLarge,
                    ListError::Failed => ListLoad::Failed,
                };
                cx.notify();
            }
        }
    }

    /// Builds the drawn cells (on a new list or locale). Dates read against
    /// today as of now: the window is short-lived, so no timer at midnight.
    fn rebuild_cells(&mut self, cx: &mut Context<Self>) {
        let Some(list) = &self.list else {
            return;
        };
        let today = crate::now(cx)
            .to_zoned_datetime(crate::time_zone(cx))
            .date();
        let l = i18n::gpui::localizer(cx);
        self.cells = build_cells(list, self.session.read(cx), today, &l);
    }

    /// Works out the rows shown for the sort and the filter, and the texts
    /// that depend on them. Called when one of them (or the list) changes.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(list) = &self.list {
            let s = self.session.read(cx);
            let name = member_name(s);
            // Dates are drawn unlike they are stored.
            let drawn = |r: usize, c: usize| match self.cells.get(r)?.get(c)? {
                Cell::Date(d) => Some(Arc::from(&*d.text)),
                _ => None,
            };
            self.shown = list.visible_rows(self.sort, &self.query, &name, &drawn);
            if !self.shown.is_empty() {
                self.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
            }
        }
        self.relabel(cx);
        cx.notify();
    }

    /// Rebuilds the texts shown (on a new list, sort, filter or locale).
    fn relabel(&mut self, cx: &mut Context<Self>) {
        let l = &mut self.labels;
        l.loading = t!(cx, "list-loading").into_owned();
        l.too_large_title = t!(cx, "list-too-large-title").into_owned();
        l.too_large_hint = t!(cx, "list-too-large-hint").into_owned();
        l.error_title = t!(cx, "list-load-error-title").into_owned();
        l.error_hint = t!(cx, "list-load-error-hint").into_owned();
        l.retry = t!(cx, "load-retry").into_owned();
        l.no_rows_title = t!(cx, "list-no-rows-title").into_owned();
        l.no_match_title = t!(cx, "list-no-match-title").into_owned();
        l.no_match_hint = t!(cx, "list-no-match-hint").into_owned();
        let Some(list) = &self.list else {
            return;
        };
        let total = list.rows.len();
        let shown = self.shown.len();
        self.labels.title = if list.title.is_empty() {
            SharedString::from(t!(cx, "list-untitled").into_owned())
        } else {
            SharedString::from(list.title.to_string())
        };
        let channel = list.channels.iter().find_map(|id| {
            let c = self.session.read(cx).conversation(id)?;
            matches!(
                c.kind,
                ConversationKind::Channel | ConversationKind::PrivateChannel
            )
            .then(|| c.name.to_string())
        });
        self.labels.channel = channel
            .map(|c| SharedString::from(t!(cx, "list-in-channel", channel = c).into_owned()));
        self.labels.open = list
            .web_url
            .is_some()
            .then(|| SharedString::from(t!(cx, "list-open-browser").into_owned()));
        let filtering = !self.query.trim().is_empty();
        self.labels.count = if filtering {
            SharedString::from(
                t!(cx, "list-rows-filtered", shown = shown, total = total).into_owned(),
            )
        } else {
            SharedString::from(t!(cx, "list-rows", count = total).into_owned())
        };
        self.labels.truncated = if list.truncated {
            SharedString::from(t!(cx, "list-truncated", count = MAX_LIST_ROWS).into_owned())
        } else {
            SharedString::default()
        };
        self.labels.check_on = SharedString::from(t!(cx, "list-check-on").into_owned());
        self.labels.check_off = SharedString::from(t!(cx, "list-check-off").into_owned());
        let sort = self.sort;
        let columns: Vec<SharedString> = self
            .names
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let state = match sort {
                    Some((c, SortDir::Asc)) if c == i => t!(cx, "list-sort-asc"),
                    Some((c, SortDir::Desc)) if c == i => t!(cx, "list-sort-desc"),
                    _ => t!(cx, "list-sort-none"),
                }
                .into_owned();
                SharedString::from(
                    t!(
                        cx,
                        "list-column-label",
                        column = n.to_string(),
                        state = state
                    )
                    .into_owned(),
                )
            })
            .collect();
        self.labels.columns = columns;
    }

    /// A heading was activated: its column sorts ascending, then descending,
    /// then not at all.
    pub fn toggle_sort(&mut self, column: usize, cx: &mut Context<Self>) {
        let ncols = self.list.as_ref().map_or(0, |l| l.columns.len());
        if column >= ncols {
            return;
        }
        self.sort = match self.sort {
            Some((c, SortDir::Asc)) if c == column => Some((column, SortDir::Desc)),
            Some((c, SortDir::Desc)) if c == column => None,
            _ => Some((column, SortDir::Asc)),
        };
        self.refresh(cx);
    }

    fn open_in_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(url) = self.list.as_ref().and_then(|l| l.web_url.clone()) else {
            return;
        };
        open_link_external(&url, &self.open_url, window, cx);
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let row_h = crate::density::small_row_height(crate::density::current(cx));
        let ncols = self.names.len();
        range
            .filter_map(|ix| {
                let r = *self.shown.get(ix)?;
                let cells = self.cells.get(r)?;
                let mut row = div()
                    .id(("list-row", ix))
                    .debug_selector(move || format!("list-row-{ix}"))
                    .role(gpui::Role::Row)
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(row_h)
                    .w_full()
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .hover(|s| s.bg(colors.element_hover));
                for (c, cell) in cells.iter().enumerate().take(ncols) {
                    let kind = self
                        .list
                        .as_ref()
                        .map_or(ColumnKind::Text, |l| l.columns[c].kind);
                    let frame = div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(SPACE_3)
                        .w(LAYOUT_LIST_COLUMN_W)
                        .min_w_0()
                        .px(SPACE_5)
                        .overflow_hidden()
                        .text_size(font_size_sm())
                        .text_color(colors.text);
                    let frame = if kind == ColumnKind::Number {
                        frame.justify_end()
                    } else {
                        frame
                    };
                    row = row.child(match cell {
                        Cell::Empty => frame,
                        Cell::Text(t) => frame.child(div().truncate().child(t.clone())),
                        Cell::Number(t) => frame.child(div().truncate().child(t.clone())),
                        Cell::Date(d) => match &d.overdue {
                            None => frame.child(
                                div()
                                    .debug_selector({
                                        let key = d.selector;
                                        move || key.into()
                                    })
                                    .truncate()
                                    .child(d.text.clone()),
                            ),
                            // An icon too: colour alone says nothing.
                            Some(label) => frame.child(
                                div()
                                    .id(gpui::ElementId::named_usize("list-date", r * ncols + c))
                                    .debug_selector({
                                        let key = d.selector;
                                        move || key.into()
                                    })
                                    .role(gpui::Role::Label)
                                    .aria_label(label.clone())
                                    .flex()
                                    .items_center()
                                    .gap(SPACE_2)
                                    .min_w_0()
                                    .text_color(theme.status().error)
                                    .child(
                                        Icon::new(IconName::Alert)
                                            .size(ICON_SIZE_SM)
                                            .color(theme.status().error),
                                    )
                                    .child(div().truncate().child(d.text.clone())),
                            ),
                        },
                        Cell::People { faces, names } => frame
                            .children(faces.iter().map(|f| {
                                div()
                                    .debug_selector(|| "list-person".into())
                                    .flex_none()
                                    .child(crate::message_row::avatar_decorative(
                                        f.name.clone(),
                                        f.initials.clone(),
                                        &theme,
                                        LAYOUT_AVATAR_THREAD,
                                        f.image.as_ref(),
                                    ))
                            }))
                            .child(div().min_w_0().truncate().child(names.clone())),
                        Cell::Check(on) => {
                            let label = if *on {
                                self.labels.check_on.clone()
                            } else {
                                self.labels.check_off.clone()
                            };
                            frame.child(
                                div()
                                    .id(gpui::ElementId::named_usize("list-check", r * ncols + c))
                                    .debug_selector({
                                        let key = if *on {
                                            "list-check-on"
                                        } else {
                                            "list-check-off"
                                        };
                                        move || key.into()
                                    })
                                    .role(gpui::Role::Image)
                                    .aria_label(label)
                                    .child(crate::controls::check_box_small(
                                        ("list-check-mark", r * ncols + c),
                                        *on,
                                        &colors,
                                        tokens.border_control,
                                    )),
                            )
                        }
                        Cell::Choices(v) => frame.children(v.iter().map(|(s, tone)| {
                            div()
                                .flex_none()
                                .max_w_full()
                                .truncate()
                                .px(SPACE_4)
                                .py(SPACE_1)
                                .rounded(radius_full())
                                .border(themes::metrics::border_width_hairline())
                                .border_color(tokens.border_subtle)
                                .bg(match tone {
                                    ChoiceTone::Neutral => tokens.bg_sunken,
                                    ChoiceTone::Success => tokens.success_soft,
                                    ChoiceTone::Warning => tokens.warning_soft,
                                    ChoiceTone::Danger => tokens.danger_soft,
                                    ChoiceTone::Info => tokens.info_soft,
                                })
                                .text_size(font_size_xs())
                                .text_color(colors.text)
                                .child(s.clone())
                        })),
                        Cell::Links(v) => frame.children(v.iter().enumerate().map(|(k, l)| {
                            let url = l.url.clone();
                            div()
                                .id(gpui::ElementId::NamedChild(
                                    Arc::new(gpui::ElementId::named_usize(
                                        "list-link",
                                        r * ncols + c,
                                    )),
                                    SharedString::from(k.to_string()),
                                ))
                                .role(gpui::Role::Link)
                                .aria_label(l.label.clone())
                                .tab_stop(true)
                                .focusable()
                                .focus_visible(crate::controls::focus_style(&colors))
                                .cursor_pointer()
                                .truncate()
                                .text_color(colors.text_accent)
                                .hover(|s| s.underline())
                                .child(l.url.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    open_link_external(&url, &this.open_url, window, cx);
                                }))
                        })),
                    });
                }
                Some(row.into_any_element())
            })
            .collect()
    }

    fn header_cell(&self, c: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let kind = self
            .list
            .as_ref()
            .map_or(ColumnKind::Text, |l| l.columns[c].kind);
        let arrow = match self.sort {
            Some((s, SortDir::Asc)) if s == c => Some(IconName::ArrowUp),
            Some((s, SortDir::Desc)) if s == c => Some(IconName::ArrowDown),
            _ => None,
        };
        let cell = div()
            .id(("list-col", c))
            .debug_selector(move || format!("list-col-{c}"))
            .role(gpui::Role::ColumnHeader)
            .aria_label(self.labels.columns.get(c).cloned().unwrap_or_default())
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(&colors))
            .flex()
            .flex_none()
            .items_center()
            .gap(SPACE_2)
            .w(LAYOUT_LIST_COLUMN_W)
            .h_full()
            .px(SPACE_5)
            .cursor_pointer()
            .text_size(font_size_xs())
            .font_weight(font_weight_semibold())
            .text_color(tokens.text_subtle)
            .hover(|s| s.bg(colors.element_hover))
            .hover_fade(crate::motion::feedback())
            .when(kind == ColumnKind::Number, |d| d.justify_end())
            .child(
                div()
                    .truncate()
                    .child(self.names.get(c).cloned().unwrap_or_default()),
            )
            .children(arrow.map(|a| {
                Icon::new(a)
                    .size(ICON_SIZE_SM)
                    .color(colors.text)
                    .into_any_element()
            }));
        crate::controls::on_activate(cell, cx, move |this: &mut Self, _, cx| {
            this.toggle_sort(c, cx)
        })
        .into_any_element()
    }
}

impl<S: ListSource> gpui::Focusable for ListView<S> {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// A pane that cannot show its content and a retry would not help: an alert
/// with a title and a hint.
fn notice<T: 'static>(
    key: &'static str,
    title: String,
    hint: String,
    cx: &mut Context<T>,
) -> AnyElement {
    let colors = *cx.theme().colors();
    let name = SharedString::from(title.clone());
    let description = SharedString::from(hint.clone());
    crate::controls::empty_state(title, hint, &colors)
        .id(key)
        .debug_selector(move || key.into())
        .role(crate::load_state::LOAD_ERROR_ROLE)
        .aria_label(name)
        .aria_description(description)
        .a11y_synthetic_children(crate::a11y::assertive_live_region)
        .size_full()
        .justify_center()
        .py_0()
        .into_any_element()
}

impl<S: ListSource> Render for ListView<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = crate::motion::handoff(
            "list-view-handoff",
            matches!(self.load, ListLoad::Loading),
            window,
            cx,
        );
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let root = div()
            .id("list-view")
            .debug_selector(|| "list-view".into())
            .track_focus(&self.focus)
            .key_context("ListView")
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.editor_background);
        match (self.load, &self.list) {
            (ListLoad::Loading, _) => root.child(crate::load_state::skeleton(
                "list-loading",
                3,
                self.labels.loading.clone(),
                cx,
            )),
            (ListLoad::TooLarge, _) => root.child(notice(
                "list-too-large",
                self.labels.too_large_title.clone(),
                self.labels.too_large_hint.clone(),
                cx,
            )),
            (ListLoad::Failed, _) | (ListLoad::Ready, None) => {
                root.child(crate::load_state::load_error(
                    "list-error",
                    "list-retry",
                    self.labels.error_title.clone(),
                    self.labels.error_hint.clone(),
                    self.labels.retry.clone(),
                    cx,
                    |this: &mut Self, _, cx| this.reload(cx),
                ))
            }
            (ListLoad::Ready, Some(list)) => {
                let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
                let open = self.labels.open.clone().map(|label| {
                    crate::controls::on_activate_app(
                        crate::controls::small_button_with_icon(
                            "list-open-browser",
                            IconName::External,
                            label,
                            crate::controls::ButtonKind::Secondary,
                            &colors,
                        )
                        .flex_none()
                        .debug_selector(|| "list-open-browser".into()),
                        {
                            let this = cx.entity();
                            move |window, cx| this.update(cx, |v, cx| v.open_in_browser(window, cx))
                        },
                    )
                });
                let head = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(SPACE_5)
                    .px(SPACE_6)
                    .py(SPACE_5)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .child(
                        Icon::new(IconName::Grid)
                            .size(ICON_SIZE_BASE)
                            .color(tokens.text_subtle),
                    )
                    .child(
                        div()
                            .debug_selector(|| "list-title".into())
                            .min_w_0()
                            .truncate()
                            .text_size(font_size_lg())
                            .font_weight(font_weight_semibold())
                            .text_color(colors.text)
                            .child(self.labels.title.clone()),
                    )
                    .children(self.labels.channel.clone().map(|c| {
                        div()
                            .debug_selector(|| "list-channel".into())
                            .min_w_0()
                            .truncate()
                            .text_size(font_size_sm())
                            .text_color(tokens.text_subtle)
                            .child(c)
                    }))
                    .child(
                        div()
                            .debug_selector(|| "list-count".into())
                            .flex_none()
                            .text_size(font_size_sm())
                            .text_color(tokens.text_subtle)
                            .child(self.labels.count.clone()),
                    )
                    .child(div().flex_1())
                    .child(
                        crate::controls::field_frame(focused, &colors, tokens.border_control)
                            .id("list-filter")
                            .debug_selector(|| "list-filter".into())
                            .flex_none()
                            .w(LAYOUT_LIST_FILTER_W)
                            .gap(SPACE_4)
                            .child(
                                Icon::new(IconName::Search)
                                    .size(ICON_SIZE_BASE)
                                    .color(tokens.text_subtle),
                            )
                            .child(div().flex_1().min_w_0().child(self.input.clone())),
                    )
                    .children(open);
                let body: AnyElement = if self.shown.is_empty() {
                    let (key, title, hint) = if list.rows.is_empty() {
                        (
                            "list-empty",
                            self.labels.no_rows_title.clone(),
                            String::new(),
                        )
                    } else {
                        (
                            "list-no-match",
                            self.labels.no_match_title.clone(),
                            self.labels.no_match_hint.clone(),
                        )
                    };
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(notice(key, title, hint, cx))
                        .into_any_element()
                } else {
                    let header = div()
                        .id("list-header")
                        .role(gpui::Role::Row)
                        .flex()
                        .flex_none()
                        .h(crate::density::small_row_height(crate::density::current(
                            cx,
                        )))
                        .w_full()
                        .bg(tokens.bg_sunken)
                        .border_b(themes::metrics::border_width_hairline())
                        .border_color(tokens.border_subtle)
                        .children((0..self.names.len()).map(|c| self.header_cell(c, cx)));
                    div()
                        .id("list-scroll")
                        .role(gpui::Role::Table)
                        .track_scroll(&self.hscroll)
                        .overflow_x_scroll()
                        .flex_1()
                        .min_h_0()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .h_full()
                                .w(self.table_w)
                                .min_w_full()
                                .child(header)
                                .child(
                                    uniform_list(
                                        "list-rows",
                                        self.shown.len(),
                                        cx.processor(Self::render_rows),
                                    )
                                    .track_scroll(&self.scroll)
                                    .w_full()
                                    .flex_1()
                                    .min_h_0(),
                                ),
                        )
                        .into_any_element()
                };
                let truncated = list.truncated.then(|| {
                    div()
                        .debug_selector(|| "list-truncated".into())
                        .flex_none()
                        .px(SPACE_6)
                        .py(SPACE_4)
                        .border_t(themes::metrics::border_width_hairline())
                        .border_color(tokens.border_subtle)
                        .text_size(font_size_xs())
                        .text_color(tokens.text_subtle)
                        .child(self.labels.truncated.clone())
                });
                if shown >= 1.0 {
                    root.child(head).child(body).children(truncated)
                } else {
                    // The page fades in over the skeleton, which stays still.
                    let skeleton = crate::load_state::skeleton(
                        "list-loading",
                        3,
                        self.labels.loading.clone(),
                        cx,
                    );
                    root.relative()
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .child(skeleton),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .size_full()
                                // On the pane's ground, to cover the skeleton.
                                .bg(colors.editor_background)
                                .opacity(shown)
                                .child(head)
                                .child(body)
                                .children(truncated),
                        )
                }
            }
        }
    }
}

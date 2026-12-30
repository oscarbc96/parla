//! The Later aside beside All unreads (board Activity): every workspace's
//! saved items, grouped by workspace, with In progress / Done chips.

use domain::MessageId;
use gpui::{App, Context, Pixels, SharedString, div, prelude::*};
use i18n::Translate as _;
use settings::WorkspaceKey;
use themes::parla_tokens;

use super::{AggregateEvent, AggregateSource, AggregateTarget, AggregateView, WorkspaceTag, chip};
use crate::saved_view::{Preview, due_label, list_note};

/// Rows the aside draws at most (all groups together).
const LATER_ROWS: usize = super::PAGE;

/// A saved item of some workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct LaterItem {
    pub workspace: WorkspaceTag,
    /// Author, text and message (the item opens it).
    pub preview: Preview,
    /// The conversation's name as the sidebar shows it.
    pub conversation: SharedString,
    /// Unix seconds.
    pub saved_at: i64,
    pub due: Option<i64>,
    pub done: bool,
}

/// One item as the aside draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct LaterRow {
    pub item: LaterItem,
    /// The due pill's text, when the item has a due date.
    pub due: Option<String>,
    /// Past due and not done: the pill is on the danger ground.
    pub overdue: bool,
}

/// One workspace's items, under its name.
#[derive(Clone, Debug, PartialEq)]
pub struct LaterGroup {
    pub workspace: WorkspaceTag,
    pub rows: Vec<LaterRow>,
}

/// Groups `items` by workspace (in the order the workspaces first appear)
/// and orders each group: items with a due date first, soonest (most
/// overdue) first, then the rest, newest save first.
pub fn later_groups(items: Vec<LaterItem>) -> Vec<(WorkspaceTag, Vec<LaterItem>)> {
    let mut groups: Vec<(WorkspaceTag, Vec<LaterItem>)> = Vec::new();
    for i in items {
        match groups.iter_mut().find(|(w, _)| w.key == i.workspace.key) {
            Some((_, list)) => list.push(i),
            None => groups.push((i.workspace.clone(), vec![i])),
        }
    }
    for (_, list) in &mut groups {
        list.sort_by_key(|i| match i.due {
            Some(d) => (0, d, std::cmp::Reverse(0)),
            None => (1, 0, std::cmp::Reverse(i.saved_at)),
        });
    }
    groups
}

/// The window is wide enough for the aside beside the unreads: the rail,
/// the sidebar as shown now (0 when closed), the narrowest timeline and the
/// aside itself. With the default sidebar, below 1032 px the aside is not
/// drawn.
pub fn later_aside_fits(window_width: Pixels, sidebar_width: Pixels) -> bool {
    use themes::metrics as m;
    window_width
        >= m::layout_rail() + sidebar_width + m::LAYOUT_TIMELINE_MIN + m::LAYOUT_LATER_ASIDE
}

impl<S: AggregateSource + 'static> AggregateView<S> {
    /// The aside's groups, done items included (All unreads only).
    pub(super) fn read_later(&self, cx: &App) -> Vec<LaterGroup> {
        if self.kind != super::AggregateKind::Unreads {
            return Vec::new();
        }
        let s = self.session.read(cx);
        let items = s.later(cx);
        if items.is_empty() {
            return Vec::new();
        }
        let cfg = s.config(cx);
        let l = cx.localizer();
        let now = crate::now_secs(cx);
        let today = crate::now(cx).to_zoned_datetime(cfg.zone.clone()).date();
        later_groups(items)
            .into_iter()
            .map(|(workspace, items)| LaterGroup {
                workspace,
                rows: items
                    .into_iter()
                    .map(|item| {
                        let (due, overdue) = due_label(item.due, item.done, now, today, &cfg, l);
                        LaterRow { item, due, overdue }
                    })
                    .collect(),
            })
            .collect()
    }

    /// The groups the chips keep: in progress or done items, empty groups dropped.
    pub fn later_shown(&self) -> Vec<LaterGroup> {
        let done = self.later_done;
        self.later
            .iter()
            .filter_map(|g| {
                let rows: Vec<LaterRow> = g
                    .rows
                    .iter()
                    .filter(|r| r.item.done == done)
                    .cloned()
                    .collect();
                (!rows.is_empty()).then(|| LaterGroup {
                    workspace: g.workspace.clone(),
                    rows,
                })
            })
            .collect()
    }

    /// The Done chip is on.
    pub fn later_done(&self) -> bool {
        self.later_done
    }

    /// Shows the done items (`true`) or the ones in progress.
    pub fn set_later_done(&mut self, done: bool, cx: &mut Context<Self>) {
        if self.later_done != done {
            self.later_done = done;
            cx.notify();
        }
    }

    /// Asks the host to show the saved message in its workspace.
    pub fn open_later(
        &mut self,
        workspace: WorkspaceKey,
        message: MessageId,
        cx: &mut Context<Self>,
    ) {
        cx.emit(AggregateEvent::Open {
            workspace,
            target: AggregateTarget::Message(message),
        });
    }

    /// The 380 px aside: a header with the chips, then the groups.
    pub(super) fn later_aside(
        &self,
        theme: &themes::Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use themes::metrics as m;
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let done = self.later_done;
        let chips = [(false, "later-chip-progress"), (true, "later-chip-done")].map(|(d, id)| {
            let label = if d {
                t!(cx, "later-aside-done")
            } else {
                t!(cx, "later-aside-in-progress")
            };
            let c = chip(id, d == done, None, label.into_owned().into(), None, theme)
                .aria_selected(d == done);
            crate::controls::on_activate(c, cx, move |this, _, cx| this.set_later_done(d, cx))
        });
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(m::SPACE_4)
            .h(m::LAYOUT_SIDEBAR_HEADER)
            .px(m::SPACE_6)
            .border_b(themes::metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                crate::icon::Icon::new(crate::icon::IconName::Bookmark)
                    .size(m::ICON_SIZE_LG)
                    .color(tokens.signal),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(m::font_size_lg())
                    .font_weight(m::font_weight_bold())
                    .child(t!(cx, "saved-title").into_owned()),
            )
            .children(chips);
        let mut list = div()
            .id("later-aside-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll();
        let groups = self.later_shown();
        if groups.is_empty() {
            let empty = if done {
                t!(cx, "later-aside-none-done")
            } else {
                t!(cx, "saved-empty")
            };
            let empty =
                list_note(empty.into_owned(), colors).debug_selector(|| "later-empty".into());
            list = list.child(crate::motion::hello("later-hello", empty, cx));
        }
        let mut left = LATER_ROWS;
        for (g, group) in groups.into_iter().enumerate() {
            if left == 0 {
                break;
            }
            let accent = group.workspace.accent.unwrap_or(colors.text_accent);
            list = list.child(
                div()
                    .debug_selector(move || format!("later-group-{g}"))
                    .flex()
                    .items_center()
                    .gap(m::SPACE_3)
                    .px(m::SPACE_6)
                    .pt(m::SPACE_5)
                    .pb(m::SPACE_2)
                    .text_size(m::font_size_xs())
                    .font_weight(m::font_weight_semibold())
                    .text_color(colors.text_muted)
                    .child(
                        div()
                            .flex_none()
                            .size(m::SPACE_4)
                            .rounded(m::radius_full())
                            .bg(accent),
                    )
                    .child(div().truncate().child(group.workspace.name.clone())),
            );
            for (i, r) in group.rows.into_iter().take(left).enumerate() {
                left -= 1;
                let ws = group.workspace.key.clone();
                let id = r.item.preview.message.clone();
                let due_pill = r.due.map(|text| {
                    let (ground, fg) = if r.overdue {
                        (tokens.danger_soft, theme.status().error)
                    } else {
                        (tokens.bg_sunken, colors.text_muted)
                    };
                    div().flex().mt(m::SPACE_4).child(
                        div()
                            .debug_selector(move || format!("later-due-{g}-{i}"))
                            .flex()
                            .items_center()
                            .gap(m::SPACE_2)
                            .px(m::SPACE_4)
                            .py(m::SPACE_1)
                            .rounded(m::radius_full())
                            .bg(ground)
                            .text_size(m::font_size_xs())
                            .font_weight(m::font_weight_semibold())
                            .text_color(fg)
                            .child(
                                crate::icon::Icon::new(crate::icon::IconName::Clock)
                                    .size(m::ICON_SIZE_SM)
                                    .color(fg),
                            )
                            .child(text),
                    )
                });
                let p = &r.item.preview;
                let author: SharedString = p.author.clone();
                let row = div()
                    .id(("later-row", g * LATER_ROWS + i))
                    .debug_selector(move || format!("later-row-{g}-{i}"))
                    .flex()
                    .gap(m::SPACE_5)
                    .px(m::SPACE_6)
                    .py(m::SPACE_5)
                    .border_b(themes::metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .cursor_pointer()
                    .hover(|d| d.bg(colors.element_hover))
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors))
                    .role(gpui::Role::Button)
                    .when(r.item.done, |d| {
                        d.opacity(theme.colors().opacity.done.unwrap_or(0.6))
                    })
                    .child(crate::message_row::avatar_sized(
                        &author,
                        theme,
                        m::LAYOUT_AVATAR_MD,
                        None,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(m::SPACE_4)
                                    .child(
                                        div()
                                            .flex_none()
                                            .text_size(m::font_size_sm())
                                            .font_weight(m::font_weight_semibold())
                                            .child(author),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(m::font_size_xs())
                                            .text_color(tokens.text_subtle)
                                            .child(r.item.conversation.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .mt(m::SPACE_1)
                                    .text_size(m::font_size_sm())
                                    .text_color(if p.loading {
                                        colors.text_muted
                                    } else {
                                        colors.text
                                    })
                                    .child(p.text.clone()),
                            )
                            .children(due_pill),
                    );
                list = list.child(crate::controls::on_activate(row, cx, move |this, _, cx| {
                    this.open_later(ws.clone(), id.clone(), cx)
                }));
            }
        }
        div()
            .id("later-aside")
            .debug_selector(|| "later-aside".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(m::LAYOUT_LATER_ASIDE)
            .h_full()
            .border_l(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .role(gpui::Role::Complementary)
            .aria_label(t!(cx, "later-aside-label").into_owned())
            .child(header)
            .child(list)
    }
}

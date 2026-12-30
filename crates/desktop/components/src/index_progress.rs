//! The search index progress card (board ErrorStates f, "Search index
//! building"): shown by Ask while semantic search indexes the workspaces.
//! One bar per workspace, Pause (or Resume) and Ask anyway.

use gpui::{App, Div, SharedString, Window, div, prelude::*, relative};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{ButtonKind, button, compact, on_activate_app};
use crate::icon::{Icon, IconName};

/// Where one workspace's index is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IndexRowState {
    Done,
    /// Percent done.
    Indexing(u8),
    Waiting,
    Paused(u8),
    Failed,
}

/// One workspace's bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexRow {
    pub name: SharedString,
    pub state: IndexRowState,
    /// Messages indexed (shown once done).
    pub indexed: usize,
}

/// What the card shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexProgress {
    /// The embeddings model (`nomic-embed-text`).
    pub model: SharedString,
    /// The company the texts go to; `None` for a server on this computer
    /// or one the user runs.
    pub company: Option<SharedString>,
    pub rows: Vec<IndexRow>,
    /// Every unfinished workspace is paused: the button resumes.
    pub paused: bool,
}

/// What the card's buttons do.
pub type CardAction = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// The percentage `indexed` of `total` is, 0 to 100 (100 for nothing to do).
pub fn percent(indexed: usize, total: usize) -> u8 {
    if total == 0 {
        return 100;
    }
    ((indexed.min(total) * 100) / total) as u8
}

fn status_text(row: &IndexRow, l: &i18n::Localizer) -> String {
    match row.state {
        IndexRowState::Done => t!(l, "index-done", count = row.indexed).into_owned(),
        IndexRowState::Indexing(p) => t!(l, "index-percent", percent = p as usize).into_owned(),
        IndexRowState::Waiting => t!(l, "index-waiting").into_owned(),
        IndexRowState::Paused(p) => t!(l, "index-paused", percent = p as usize).into_owned(),
        IndexRowState::Failed => t!(l, "index-failed").into_owned(),
    }
}

/// A thin progress bar, `fraction` 0 to 1 filled.
pub fn index_bar(fraction: f32, done: bool, cx: &App) -> Div {
    let colors = *cx.theme().colors();
    let tokens = parla_tokens(cx.theme());
    let status = *cx.theme().status();
    div()
        .w_full()
        .h(metrics::SPACE_2)
        .rounded(metrics::radius_full())
        .bg(colors.border)
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(fraction.clamp(0.0, 1.0)))
                .rounded(metrics::radius_full())
                .bg(if done { status.success } else { tokens.signal }),
        )
}

pub fn index_progress_card(
    id: &str,
    p: &IndexProgress,
    pause: CardAction,
    ask_anyway: CardAction,
    cx: &App,
) -> Div {
    let l = i18n::gpui::localizer(cx);
    let theme = cx.theme();
    let colors = *theme.colors();
    let tokens = parla_tokens(theme);
    let status = *theme.status();
    let body = match &p.company {
        None => t!(l, "index-card-body-local", model = p.model.to_string()),
        Some(c) => t!(
            l,
            "index-card-body-cloud",
            model = p.model.to_string(),
            company = c.to_string()
        ),
    };
    let rows = p.rows.iter().enumerate().map(|(i, r)| {
        let (fraction, done) = match r.state {
            IndexRowState::Done => (1.0, true),
            IndexRowState::Indexing(x) | IndexRowState::Paused(x) => (f32::from(x) / 100.0, false),
            IndexRowState::Waiting | IndexRowState::Failed => (0.0, false),
        };
        let selector = format!("{id}-row-{i}");
        div()
            .debug_selector(move || selector.clone())
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .gap(metrics::SPACE_4)
                    .text_size(metrics::font_size_xs())
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(metrics::font_weight_semibold())
                            .text_color(colors.text)
                            .child(r.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(if r.state == IndexRowState::Failed {
                                status.error
                            } else {
                                tokens.text_subtle
                            })
                            .child(status_text(r, &l)),
                    ),
            )
            .child(index_bar(fraction, done, cx))
    });
    let action = |suffix: &str, label: String, kind: ButtonKind, f: CardAction| {
        let selector = format!("{id}-{suffix}");
        on_activate_app(
            compact(button(
                SharedString::from(selector.clone()),
                label,
                kind,
                true,
                &colors,
            ))
            .debug_selector(move || selector.clone()),
            move |window, cx| f(window, cx),
        )
    };
    let pause_label = if p.paused {
        t!(l, "index-resume")
    } else {
        t!(l, "index-pause")
    };
    let card_selector = format!("{id}-card");
    div()
        .debug_selector(move || card_selector.clone())
        .flex()
        .flex_col()
        .w_full()
        .max_w(metrics::LAYOUT_DIALOG_SM)
        .px(metrics::SPACE_6)
        .py(metrics::SPACE_5)
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .child(
            div()
                .flex()
                .gap(metrics::SPACE_5)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .size(metrics::LAYOUT_ICON_TILE)
                        .rounded(metrics::radius_md())
                        .bg(status.info_soft)
                        .child(
                            Icon::new(IconName::Layers)
                                .size(metrics::ICON_SIZE_MD)
                                .color(status.info),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .text_size(metrics::font_size_sm())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(colors.text)
                                .child(t!(l, "index-card-title").into_owned()),
                        )
                        .child(
                            div()
                                .text_size(metrics::font_size_xs())
                                .text_color(colors.text_muted)
                                .child(body.into_owned()),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_5)
                .mt(metrics::SPACE_6)
                .children(rows),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .gap(metrics::SPACE_3)
                .mt(metrics::SPACE_6)
                .child(action(
                    "pause",
                    pause_label.into_owned(),
                    ButtonKind::Secondary,
                    pause,
                ))
                .child(action(
                    "ask-anyway",
                    t!(l, "index-ask-anyway").into_owned(),
                    ButtonKind::Primary,
                    ask_anyway,
                )),
        )
}

//! The All tab of Activity: the provider's activity feed (reactions to the
//! user's messages, mentions, invitations, thread and direct message items).

use std::sync::Arc;

use domain::ActivityKind;
use gpui::SharedString;

use super::{AggregateTarget, WorkspaceTag};
use crate::send_later::SendLaterConfig;

/// One feed item of some workspace, as the source reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityRow {
    pub workspace: WorkspaceTag,
    /// The provider's id of the item (marks it read).
    pub key: Arc<str>,
    pub kind: ActivityKind,
    pub unread: bool,
    /// Unix seconds; the view lists rows newest first.
    pub at: i64,
    /// The conversation's name as the sidebar shows it.
    pub conversation: SharedString,
    /// Who mentioned, reacted or invited.
    pub actor: Option<SharedString>,
    /// The emoji name of a reaction.
    pub reaction: Option<SharedString>,
    /// The held message's text, when the message is held.
    pub text: Option<SharedString>,
    /// Unread messages bundled in the item (0 when not a bundle).
    pub count: u32,
    /// The message when there is one, else the conversation.
    pub target: AggregateTarget,
}

/// One feed row's display strings, built when the rows change (never per frame).
#[derive(Clone, Debug, PartialEq)]
pub struct ActivityCard {
    pub key: Arc<str>,
    pub kind: ActivityKind,
    /// The actor, or the conversation when there is none.
    pub heading: SharedString,
    /// What happened, by kind.
    pub summary: SharedString,
    /// "conversation · time".
    pub place: SharedString,
    pub text: Option<SharedString>,
    /// What a screen reader says for the row (starts with "Unread" when unread).
    pub label: SharedString,
}

/// The emoji glyph of a reaction name, else `:name:`. A `::skin-tone-N`
/// suffix (the provider's way to tint one) is dropped before the lookup.
pub(crate) fn emoji_text(name: &str) -> String {
    let base = name.split_once("::skin-tone-").map_or(name, |(b, _)| b);
    emojis::get_by_shortcode(base)
        .map(|e| e.as_str().to_string())
        .unwrap_or_else(|| format!(":{name}:"))
}

/// Builds the display strings of `row`.
pub fn activity_card(
    row: &ActivityRow,
    l: &i18n::Localizer,
    cfg: &SendLaterConfig,
) -> ActivityCard {
    let summary: String = match row.kind {
        ActivityKind::Reaction => match &row.reaction {
            Some(r) => t!(l, "aggregate-activity-reaction", emoji = emoji_text(r)).into_owned(),
            None => t!(l, "aggregate-activity-reaction-plain").into_owned(),
        },
        ActivityKind::Mention => t!(l, "aggregate-activity-mention").into_owned(),
        ActivityKind::Invite => t!(
            l,
            "aggregate-activity-invite",
            conversation = row.conversation.to_string()
        )
        .into_owned(),
        ActivityKind::Thread => t!(l, "aggregate-activity-thread", count = row.count).into_owned(),
        ActivityKind::DirectMessage => {
            t!(l, "aggregate-activity-direct", count = row.count).into_owned()
        }
        ActivityKind::Channel => {
            t!(l, "aggregate-activity-channel", count = row.count).into_owned()
        }
        ActivityKind::App => t!(l, "aggregate-activity-app").into_owned(),
        ActivityKind::Reminder => t!(l, "aggregate-activity-reminder").into_owned(),
        ActivityKind::Other => t!(l, "aggregate-activity-other").into_owned(),
    };
    let (date, time) = jiff::Timestamp::from_second(row.at)
        .map(|t| {
            let hc = crate::message_row::hour_cycle(cfg.clock);
            (l.date(t, &cfg.zone), l.time(t, &cfg.zone, hc))
        })
        .unwrap_or_default();
    let place: String = t!(
        l,
        "aggregate-activity-place",
        conversation = row.conversation.to_string(),
        date = date,
        time = time
    )
    .into_owned();
    let heading: SharedString = row
        .actor
        .clone()
        .unwrap_or_else(|| row.conversation.clone());
    let label: String = if row.unread {
        t!(
            l,
            "aggregate-activity-label-unread",
            heading = heading.to_string(),
            summary = summary.clone(),
            place = place.clone(),
            workspace = row.workspace.name.to_string()
        )
        .into_owned()
    } else {
        t!(
            l,
            "aggregate-activity-label",
            heading = heading.to_string(),
            summary = summary.clone(),
            place = place.clone(),
            workspace = row.workspace.name.to_string()
        )
        .into_owned()
    };
    ActivityCard {
        key: row.key.clone(),
        kind: row.kind,
        heading,
        summary: summary.into(),
        place: place.into(),
        text: row.text.clone(),
        label: label.into(),
    }
}

impl<S: super::AggregateSource + 'static> super::AggregateView<S> {
    /// One feed row: an unread dot (unread rows are also bolder and their
    /// accessible label starts with "Unread"), who and what, where and when,
    /// and the message text when held. Opens on click, Enter or Space.
    pub(super) fn activity_row(
        &self,
        i: usize,
        e: &super::AggregateEntry,
        card: ActivityCard,
        theme: &themes::Theme,
        cx: &mut gpui::Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        use gpui::{Role, div, prelude::*};
        use themes::metrics as m;
        let colors = theme.colors();
        let tokens = themes::parla_tokens(theme);
        let hover = colors.element_hover;
        let unread = e.unread;
        let (ws, target, key) = (e.workspace.key.clone(), e.target.clone(), card.key.clone());
        let weight = if unread {
            m::font_weight_bold()
        } else {
            m::font_weight_medium()
        };
        let dot = div()
            .flex_none()
            .mt(m::SPACE_3)
            .size(m::SPACE_4)
            .when(unread, |d| {
                d.debug_selector(move || format!("aggregate-activity-dot-{i}"))
                    .rounded(m::radius_full())
                    .bg(tokens.signal)
            });
        let row = div()
            .id(("aggregate-row", i))
            .debug_selector(move || format!("aggregate-row-{i}"))
            .flex()
            .items_start()
            .gap(m::SPACE_5)
            .mx(m::SPACE_7)
            .mt(m::SPACE_5)
            .px(m::SPACE_5)
            .py(m::SPACE_4)
            .rounded(m::radius_lg())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .overflow_hidden()
            .cursor_pointer()
            .hover(move |d| d.bg(hover))
            .tab_stop(true)
            .focusable()
            .focus_visible(crate::controls::focus_style(colors))
            .role(Role::Button)
            .aria_label(card.label.clone())
            .child(dot)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(m::SPACE_1)
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(m::SPACE_4)
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(m::font_size_md())
                                    .font_weight(weight)
                                    .child(card.heading),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(m::font_size_xs())
                                    .text_color(tokens.text_subtle)
                                    .child(e.workspace.name.clone()),
                            ),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(m::font_size_sm())
                            .text_color(colors.text)
                            .font_weight(if unread {
                                m::font_weight_semibold()
                            } else {
                                m::font_weight_regular()
                            })
                            .child(card.summary),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(m::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(card.place),
                    )
                    .when_some(card.text, |d, text| {
                        d.child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(m::font_size_sm())
                                .text_color(colors.text_muted)
                                .child(text),
                        )
                    }),
            );
        crate::controls::on_activate(row, cx, move |this, _, cx| {
            this.open_activity(ws.clone(), target.clone(), key.clone(), unread, cx)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::emoji_text;

    #[test]
    fn a_skin_tone_suffix_is_dropped_before_the_lookup() {
        let plain = emoji_text("thumbsup");
        assert_ne!(plain, ":thumbsup:", "the base shortcode resolves");
        assert_eq!(emoji_text("thumbsup::skin-tone-2"), plain);
        assert_eq!(emoji_text("no_such_emoji"), ":no_such_emoji:");
    }
}

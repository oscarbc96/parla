//! Live call and third-party call cards inside messages. A live call card joins
//! through the session; a third-party call opens its own link outside the app
//! (only safe schemes, see [`open_link`]); Parla never carries call media.

use domain::{CallCard, CallKind, ConversationId, ConversationKind};
use gpui::{AnyElement, Div, Hsla, InteractiveElement as _, IntoElement as _, div, prelude::*};
use themes::metrics;

use crate::icon::{Icon, IconName};
use crate::links::{LinkAction, open_link};
use crate::rich_text::{RichColors, RichTextCx, mention_name};
use crate::sidebar::best_name;

/// Most avatars a card shows before "+N".
pub const MAX_CARD_AVATARS: usize = 3;

/// Where this device stands in a conversation's live call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LiveCallHere {
    /// Not in it (another of the user's devices may be).
    #[default]
    Out,
    /// In it with nothing to raise: a call without video lives in the call bar.
    Audio,
    /// In it, with a call window to open or raise.
    Window,
}

/// What a card's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallAction {
    /// Join the conversation's live call (the session opens it per
    /// `calls.join_with`).
    JoinLiveCall(ConversationId),
    /// Raise the window of the live call this device is in.
    OpenLiveCall(ConversationId),
    /// Open a third-party call's link in the default browser.
    OpenUrl(String),
}

/// A call card resolved against the session.
#[derive(Clone, Debug, PartialEq)]
pub struct CallNode {
    /// "Call in #general", "Call ended", or a third-party call's title.
    pub heading: String,
    /// The uppercase pill beside a live call's heading: "LIVE", or "IN CALL"
    /// when this device is in it.
    pub pill: Option<String>,
    /// The line under the heading: "Started by Ada · 3 here", "Lasted 15 min
    /// · 2 people joined", or a third-party call's provider. Empty: no line.
    pub detail: String,
    /// Everyone in the call; the first [`MAX_CARD_AVATARS`] are drawn.
    pub people: Vec<String>,
    /// "+N" for the people past [`MAX_CARD_AVATARS`].
    pub more: Option<String>,
    /// A live call (it gets the call tile), not a third-party call.
    pub live_call: bool,
    pub live: bool,
    /// Button label and action; `None` when there is nothing to join.
    pub join: Option<(String, CallAction)>,
}

/// Joins the parts of a card's detail line with " · ".
fn detail(parts: impl IntoIterator<Item = Option<String>>) -> String {
    parts
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
}

/// Resolves `card` (shown in the message `cx.message`).
pub fn call_node(card: &CallCard, cx: &RichTextCx) -> CallNode {
    let l = &cx.localizer;
    let people: Vec<String> = card
        .participants
        .iter()
        .map(|u| mention_name(cx, u, None))
        .collect();
    let count = people.len();
    let more = (count > MAX_CARD_AVATARS)
        .then(|| t!(l, "live-call-card-more", count = count - MAX_CARD_AVATARS).into_owned());
    let join_label = t!(l, "call-card-join").into_owned();
    match &card.kind {
        CallKind::Live => {
            let conversation = cx.message.as_ref().map(|m| m.conversation.clone());
            let live = card.ended.is_none()
                && conversation
                    .as_ref()
                    .is_some_and(|c| cx.source.has_live_call(c));
            let here = match &conversation {
                Some(c) if live => cx.source.live_call_here(c),
                _ => LiveCallHere::Out,
            };
            let (heading, line) = if live {
                // "Call in #name" for a channel; a direct message's live call
                // is just "Call" (the conversation says who).
                let channel = conversation
                    .as_ref()
                    .and_then(|c| cx.source.conversation(c))
                    .filter(|c| {
                        matches!(
                            c.kind,
                            ConversationKind::Channel | ConversationKind::PrivateChannel
                        ) && !c.name.is_empty()
                    })
                    .map(|c| c.name.to_string());
                let heading = match channel {
                    Some(name) => t!(l, "live-call-card-heading-in", name = name).into_owned(),
                    None => t!(l, "live-call-card-heading").into_owned(),
                };
                // The room's creator, never the message's sender (often a bot).
                let starter = card
                    .created_by
                    .as_ref()
                    .and_then(|u| cx.source.member(u).and_then(best_name))
                    .map(|n| t!(l, "live-call-card-started-by", name = n.as_ref()).into_owned());
                let here =
                    (count > 0).then(|| t!(l, "live-call-card-here", count = count).into_owned());
                (heading, detail([starter, here]))
            } else {
                let lasted = match (card.started, card.ended) {
                    (Some(s), Some(e)) if e - s >= 60 => {
                        Some(t!(l, "live-call-card-lasted", minutes = (e - s) / 60).into_owned())
                    }
                    _ => None,
                };
                let joined =
                    (count > 0).then(|| t!(l, "live-call-card-joined", count = count).into_owned());
                (
                    t!(l, "live-call-card-heading-ended").into_owned(),
                    detail([lasted, joined]),
                )
            };
            // The call bar and window show who is there; without the avatars
            // the wider pill and button leave the heading its room.
            let (people, more) = match here {
                LiveCallHere::Out => (people, more),
                _ => (Vec::new(), None),
            };
            CallNode {
                heading,
                pill: live.then(|| match here {
                    LiveCallHere::Out => t!(l, "live-call-card-live").to_uppercase(),
                    _ => t!(l, "live-call-card-in-call").to_uppercase(),
                }),
                detail: line,
                people,
                more,
                live_call: true,
                live,
                join: conversation.filter(|_| live).and_then(|c| match here {
                    LiveCallHere::Out => Some((join_label, CallAction::JoinLiveCall(c))),
                    LiveCallHere::Audio => None,
                    LiveCallHere::Window => Some((
                        t!(l, "call-card-open").into_owned(),
                        CallAction::OpenLiveCall(c),
                    )),
                }),
            }
        }
        CallKind::External { provider } => {
            let heading = card
                .title
                .as_deref()
                .filter(|t| !t.is_empty())
                .unwrap_or(provider)
                .to_string();
            let join = card
                .join_url
                .as_deref()
                .and_then(|u| match open_link(u) {
                    LinkAction::OpenExternal(u) => Some(u),
                    LinkAction::Refuse => None,
                })
                .map(|u| (join_label, CallAction::OpenUrl(u)));
            CallNode {
                heading,
                pill: None,
                detail: provider.to_string(),
                people,
                more,
                live_call: false,
                live: card.ended.is_none(),
                join,
            }
        }
    }
}

/// The uppercase live pill (a dot and the text on the soft success ground):
/// a live call card's "LIVE" and the header's "LIVE CALL".
pub(crate) fn live_pill(text: String, success: Hsla, soft: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(metrics::SPACE_3)
        .h(metrics::text_rows(
            metrics::SPACE_7,
            &[metrics::font_size_2xs()],
        ))
        .px(metrics::SPACE_4)
        .rounded(metrics::radius_full())
        .bg(soft)
        .text_color(success)
        .text_size(metrics::font_size_2xs())
        .font_weight(metrics::font_weight_bold())
        .child(
            div()
                .flex_none()
                .size(metrics::SPACE_3)
                .rounded(metrics::radius_full())
                .bg(success),
        )
        .child(text)
}

/// The framed card on the surface ground: a handset tile for a live call
/// (success tint while live, sunken once ended), the heading with the LIVE
/// pill, the detail line, an overlapping avatar stack and Join. A live call
/// takes the success border with a soft success glow and a success Join
/// button; the call this device is in has an outlined Open and no avatars
/// instead. `id` gives the button its element id.
pub(crate) fn render_call(
    n: &CallNode,
    c: RichColors,
    id: (&'static str, usize),
    on_join: impl Fn(CallAction, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let live_call = n.live_call && n.live;
    // Only a live call still to join gets the success Join; Open and a
    // third-party call keep the link colour of the outlined button.
    let live_call_join = n.live && matches!(n.join, Some((_, CallAction::JoinLiveCall(_))));
    let mut heading = div()
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .min_w_0()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(metrics::font_weight_semibold())
                .child(n.heading.clone()),
        );
    if let Some(p) = &n.pill {
        heading = heading.child(
            live_pill(p.clone(), c.success, c.success_soft)
                .debug_selector(|| "call-card-live".to_string()),
        );
    }
    let mut text = div()
        .flex()
        .flex_col()
        .gap(metrics::SPACE_1)
        .flex_1()
        .min_w_0()
        .child(heading);
    if !n.detail.is_empty() {
        text = text.child(
            div()
                .debug_selector(|| "call-card-detail".to_string())
                .truncate()
                .text_size(themes::metrics::text_xs())
                .text_color(c.subtle)
                .child(n.detail.clone()),
        );
    }
    let mut row = div()
        .debug_selector(|| "call-card".to_string())
        .flex()
        .items_center()
        .gap(metrics::SPACE_5)
        .max_w(metrics::LAYOUT_CALL_CARD_MAX)
        .p(metrics::SPACE_5)
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(if live_call { c.success } else { c.border })
        .bg(c.raised)
        .when(live_call, |d| {
            d.shadow(vec![crate::controls::ring_band(
                c.success_soft,
                metrics::SPACE_1,
                false,
            )])
        });
    if n.live_call {
        row = row.child(
            div()
                .debug_selector(|| "call-card-icon".to_string())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(metrics::SPACE_10)
                .rounded(metrics::radius_md())
                .bg(if live_call { c.success_soft } else { c.code_bg })
                .child(
                    Icon::new(IconName::Phone)
                        .size(metrics::ICON_SIZE_XL)
                        .color(if live_call { c.success } else { c.muted }),
                ),
        );
    }
    row = row.child(text);
    if !n.people.is_empty() {
        // Overlapping avatars, each ringed in the card's ground; the names
        // are in the message's text and the count in the detail line.
        let ringed = |i: usize, face: AnyElement| {
            div()
                .flex_none()
                .when(i > 0, |d| d.ml(-metrics::SPACE_3))
                .rounded(metrics::radius_sm())
                .border(metrics::border_width_strong())
                .border_color(c.raised)
                .child(face)
        };
        let mut stack = div()
            .debug_selector(|| "call-card-people".to_string())
            .flex()
            .flex_none()
            .items_center()
            .text_size(metrics::font_size_3xs());
        for (i, name) in n.people.iter().take(MAX_CARD_AVATARS).enumerate() {
            stack = stack.child(ringed(
                i,
                crate::badge::workspace_badge_sized(
                    name,
                    None,
                    metrics::LAYOUT_AVATAR_XS,
                    metrics::radius_xs(),
                ),
            ));
        }
        if let Some(more) = &n.more {
            stack = stack.child(ringed(
                MAX_CARD_AVATARS,
                div()
                    .debug_selector(|| "call-card-more".to_string())
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(metrics::LAYOUT_AVATAR_XS)
                    .rounded(metrics::radius_xs())
                    .bg(c.code_bg)
                    .text_color(c.muted)
                    .font_weight(metrics::font_weight_bold())
                    .child(more.clone())
                    .into_any_element(),
            ));
        }
        row = row.child(stack);
    }
    if let Some((label, action)) = n.join.clone() {
        row = row.child(
            div()
                .id(id)
                .debug_selector(|| "call-card-join".to_string())
                .flex_none()
                .px(metrics::SPACE_6)
                .py(metrics::SPACE_2)
                .rounded(metrics::radius_md())
                .border(metrics::border_width_hairline())
                .border_color(if live_call_join { c.success } else { c.link })
                .bg(if live_call_join { c.success } else { c.raised })
                .text_color(if live_call_join { c.on_success } else { c.link })
                .font_weight(metrics::font_weight_medium())
                .cursor_pointer()
                // A colour change, not element opacity: GPUI Fast multiplies
                // opacity into each paint, so a border the colour of the fill
                // drew as a darker outline over the faded fill on hover.
                .hover(|s| {
                    let (fill, border, text) = join_hover(live_call_join, &c);
                    s.bg(fill).border_color(border).text_color(text)
                })
                .child(label)
                .on_click(move |_, w, app| on_join(action.clone(), w, app)),
        );
    }
    row.into_any_element()
}

/// The Join button's hover look, as `(fill, border, text)`. Main faded the
/// whole button to 0.9 as one image; GPUI Fast multiplies opacity into each
/// paint, so the fill and the border that sits on it must be the same opaque
/// colour or the border draws as a darker ring.
fn join_hover(has_live_call: bool, c: &RichColors) -> (Hsla, Hsla, Hsla) {
    // Main drew the whole button at 0.9 as one image. Each colour is
    // composited once over the card's raised ground instead: GPUI Fast would
    // multiply the opacity into the border paint, which sits on the faded
    // fill, and draw a darker ring. A colour the theme chose is drawn as is.
    let strength = |custom: Option<Hsla>| {
        if custom.is_some() {
            1.0
        } else {
            themes::HOVER_FADE
        }
    };
    let over = |colour: Hsla, strength: f32| themes::color::faded(colour, c.raised, strength);
    if has_live_call {
        let fill = over(
            c.success_hover.unwrap_or(c.success),
            strength(c.success_hover),
        );
        let text = over(c.on_success, strength(c.success_hover));
        (fill, fill, text)
    } else {
        let fg = over(c.link_hover.unwrap_or(c.link), strength(c.link_hover));
        (c.raised, fg, fg)
    }
}

#[cfg(test)]
mod tests {
    use super::join_hover;
    use crate::rich_text::RichColors;
    use gpui::{Hsla, TestAppContext};

    fn opaque(c: Hsla) -> bool {
        (themes::color::hsla_to_rgba(c).a - 1.0).abs() < 0.001
    }

    #[gpui::test]
    fn a_live_join_button_hovers_as_one_opaque_faded_fill(cx: &mut TestAppContext) {
        cx.update(|cx| {
            themes::init_default(cx);
            let reg = themes::ThemeRegistry::global(cx);
            for name in [themes::DEFAULT_LIGHT, themes::DEFAULT_DARK] {
                let theme = reg.get(name).unwrap();
                let c = RichColors::from_theme(&theme);
                let (fill, border, text) = join_hover(true, &c);
                let want = themes::color::faded(c.success, c.raised, 0.9);
                assert_eq!(
                    fill, border,
                    "{name}: the border must not ring the fill darker"
                );
                assert_eq!(fill, want, "{name}: in main the whole button faded to 0.9");
                assert_ne!(
                    fill, c.success,
                    "{name}: the fill is faded, not full success"
                );
                assert_eq!(text, themes::color::faded(c.on_success, c.raised, 0.9));
                for (label, colour) in [("fill", fill), ("border", border), ("text", text)] {
                    assert!(opaque(colour), "{name}: {label} must be opaque: {colour:?}");
                }
            }
        });
    }

    #[gpui::test]
    fn an_external_join_button_hovers_without_an_off_token_tint(cx: &mut TestAppContext) {
        cx.update(|cx| {
            themes::init_default(cx);
            let reg = themes::ThemeRegistry::global(cx);
            for name in [themes::DEFAULT_LIGHT, themes::DEFAULT_DARK] {
                let theme = reg.get(name).unwrap();
                let c = RichColors::from_theme(&theme);
                let (fill, border, text) = join_hover(false, &c);
                let want = themes::color::faded(c.link, c.raised, 0.9);
                assert_eq!(fill, c.raised, "{name}: the card's ground stays");
                assert_eq!(border, want, "{name}: main faded the border to 0.9");
                assert_eq!(text, want, "{name}: main faded the label to 0.9");
                assert_ne!(border, c.link, "{name}: not the full-strength link colour");
                assert!(
                    opaque(border) && opaque(text),
                    "{name}: opaque hover colours"
                );
            }
        });
    }
}

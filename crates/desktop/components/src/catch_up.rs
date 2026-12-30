//! The single-workspace catch-up (board CatchupWorkspace): what happened in
//! the unread conversations of one workspace, summarised by the model the
//! user chose in Settings › AI. This view only draws what it is given; the
//! app gathers the messages, asks the model and streams the answers in
//! through [`CatchUpView::update_data`]. Nothing here talks to a model.

use std::collections::HashSet;

use domain::{ConversationId, ConversationKind, MessageTs};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    ScrollHandle, SharedString, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::ai_problem::{AiProblem, AiProblemActions, ai_problem_card};
use crate::controls::{ButtonKind, button_small, icon_button, on_activate_app};
use crate::icon::{Icon, IconName};

gpui::actions!(workspace, [CatchUp]);

/// Key context of the view.
pub const KEY_CONTEXT: &str = "CatchUpView";

/// How far the summary of one conversation has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryState {
    /// Queued behind the conversations above it.
    Waiting,
    /// The model is writing; the bullets so far are shown.
    Writing,
    /// Finished. No bullets: nothing to summarise.
    Done,
    /// Not summarised: AI is off or the provider failed (the card above
    /// says why).
    Skipped,
}

/// One unread conversation and its summary.
#[derive(Clone, Debug, PartialEq)]
pub struct CatchUpChannel {
    pub conversation: ConversationId,
    pub label: SharedString,
    pub kind: ConversationKind,
    /// Unread messages read for the summary (bounded), 0 until known.
    pub messages: u32,
    pub mentions: u32,
    /// The newest message, to mark the conversation read up to it.
    pub latest: Option<MessageTs>,
    pub state: SummaryState,
    pub bullets: Vec<SharedString>,
}

/// Someone who mentioned the user or wrote to them directly.
#[derive(Clone, Debug, PartialEq)]
pub struct CatchUpPerson {
    pub name: SharedString,
    pub initials: SharedString,
    /// "2 mentions · #design", "Direct message".
    pub detail: SharedString,
    pub conversation: ConversationId,
}

/// The "Top topics" row.
#[derive(Clone, Debug, PartialEq)]
pub enum CatchUpTopics {
    /// Asked for once the summaries are in.
    Pending,
    Ready(Vec<(SharedString, u32)>),
    /// Not asked (fewer than two summaries) or the answer was unusable.
    Omitted,
}

/// Where the whole run stands.
#[derive(Clone, Debug, PartialEq)]
pub enum CatchUpStatus {
    Generating,
    Ready,
    /// AI is off, no model is chosen or the provider failed.
    Problem(AiProblem),
}

/// Everything the view draws.
#[derive(Clone, Debug, PartialEq)]
pub struct CatchUpData {
    pub workspace: SharedString,
    /// The chat model as Settings › AI names it.
    pub model: Option<SharedString>,
    /// The endpoint is on this computer.
    pub local: bool,
    /// The company a cloud provider sends the messages to ("Anthropic");
    /// the chip names it instead of "Remote".
    pub company: Option<SharedString>,
    pub channels: Vec<CatchUpChannel>,
    pub people: Vec<CatchUpPerson>,
    pub topics: CatchUpTopics,
    pub status: CatchUpStatus,
}

impl CatchUpData {
    pub fn new(workspace: impl Into<SharedString>) -> Self {
        Self {
            workspace: workspace.into(),
            model: None,
            local: true,
            company: None,
            channels: Vec::new(),
            people: Vec::new(),
            topics: CatchUpTopics::Omitted,
            status: CatchUpStatus::Generating,
        }
    }

    /// Unread messages read across the conversations.
    pub fn total_messages(&self) -> u32 {
        self.channels.iter().map(|c| c.messages).sum()
    }
}

/// The line under a person's name: "2 mentions · #design" (`conversation`
/// is the label with its sigil), or "Direct message" when `mentions` is 0.
pub fn person_detail(l: &i18n::Localizer, mentions: u32, conversation: &str) -> SharedString {
    if mentions == 0 {
        t!(l, "catch-up-person-direct").into_owned().into()
    } else {
        t!(
            l,
            "catch-up-person-mentions",
            count = mentions,
            conversation = conversation.to_string()
        )
        .into_owned()
        .into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatchUpEvent {
    Close,
    OpenChannel(ConversationId),
    /// Mark the conversation read at `latest`; its card is gone already.
    MarkRead {
        conversation: ConversationId,
        latest: MessageTs,
    },
    /// Mark every listed conversation read; the cards are gone already.
    MarkAllRead(Vec<(ConversationId, MessageTs)>),
    /// Ask the model again (Regenerate, Retry).
    Regenerate,
    OpenSettings,
}

pub struct CatchUpView {
    data: CatchUpData,
    /// Cards the user folded.
    collapsed: HashSet<ConversationId>,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<CatchUpEvent> for CatchUpView {}

impl CatchUpView {
    pub fn new(data: CatchUpData, cx: &mut Context<Self>) -> Self {
        Self {
            data,
            collapsed: HashSet::new(),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    pub fn data(&self) -> &CatchUpData {
        &self.data
    }

    /// Changes what the view shows and redraws it.
    pub fn update_data(&mut self, f: impl FnOnce(&mut CatchUpData), cx: &mut Context<Self>) {
        f(&mut self.data);
        cx.notify();
    }

    pub fn open_channel(&mut self, c: ConversationId, cx: &mut Context<Self>) {
        cx.emit(CatchUpEvent::OpenChannel(c));
    }

    /// Takes the card away and asks for the conversation to be marked read.
    pub fn mark_read(&mut self, c: &ConversationId, cx: &mut Context<Self>) {
        let Some(ix) = self.data.channels.iter().position(|x| x.conversation == *c) else {
            return;
        };
        let ch = self.data.channels.remove(ix);
        self.data.people.retain(|p| p.conversation != *c);
        if let Some(latest) = ch.latest {
            cx.emit(CatchUpEvent::MarkRead {
                conversation: ch.conversation,
                latest,
            });
        }
        cx.notify();
    }

    /// Takes every card away and asks for all of them to be marked read.
    pub fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        let marks = self
            .data
            .channels
            .drain(..)
            .filter_map(|c| Some((c.conversation, c.latest?)))
            .collect();
        self.data.people.clear();
        cx.emit(CatchUpEvent::MarkAllRead(marks));
        cx.notify();
    }

    pub fn regenerate(&mut self, cx: &mut Context<Self>) {
        cx.emit(CatchUpEvent::Regenerate);
    }

    pub fn toggle_collapsed(&mut self, c: &ConversationId, cx: &mut Context<Self>) {
        if !self.collapsed.remove(c) {
            self.collapsed.insert(c.clone());
        }
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(CatchUpEvent::Close);
        }
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let total = self.data.total_messages();
        let subtitle = t!(
            l,
            "catch-up-subtitle",
            messages = total,
            channels = self.data.channels.len()
        )
        .into_owned();
        let chip = self
            .data
            .model
            .as_ref()
            .map(|model| model_chip(model, self.data.local, self.data.company.as_ref(), cx));
        let busy = matches!(self.data.status, CatchUpStatus::Generating);
        let regenerate = on_activate_app(
            ghost(
                button_small(
                    "catch-up-regenerate",
                    t!(l, "catch-up-regenerate").into_owned(),
                    ButtonKind::Secondary,
                    &colors,
                ),
                &colors,
            )
            .debug_selector(|| "catch-up-regenerate".into())
            .when(busy, |d| d.opacity(colors.opacity.disabled.unwrap_or(0.5))),
            {
                let this = cx.entity().downgrade();
                move |_, cx| {
                    this.update(cx, |v, cx| {
                        if !matches!(v.data.status, CatchUpStatus::Generating) {
                            v.regenerate(cx)
                        }
                    })
                    .ok();
                }
            },
        );
        let mark_all = on_activate_app(
            crate::controls::small_button_with_icon(
                "catch-up-mark-all",
                IconName::Check,
                t!(l, "catch-up-mark-all-read").into_owned(),
                ButtonKind::Secondary,
                &colors,
            )
            .debug_selector(|| "catch-up-mark-all".into()),
            {
                let this = cx.entity().downgrade();
                move |_, cx| {
                    this.update(cx, |v, cx| v.mark_all_read(cx)).ok();
                }
            },
        );
        let close = icon_button(
            "catch-up-close",
            IconName::X,
            t!(l, "close-label").into_owned(),
            &colors,
            {
                let this = cx.entity().downgrade();
                move |_, cx| {
                    this.update(cx, |_, cx| cx.emit(CatchUpEvent::Close)).ok();
                }
            },
        )
        .debug_selector(|| "catch-up-close".into());
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_5)
            .px(metrics::SPACE_8)
            .py(metrics::SPACE_5)
            .bg(colors.surface_background)
            .border_b(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                Icon::new(IconName::Zap)
                    .size(metrics::ICON_SIZE_LG)
                    .color(tokens.signal),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .debug_selector(|| "catch-up-title".into())
                            .text_size(metrics::font_size_xl())
                            .font_weight(metrics::font_weight_bold())
                            .child(
                                t!(
                                    l,
                                    "catch-up-title",
                                    workspace = self.data.workspace.to_string()
                                )
                                .into_owned(),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "catch-up-subtitle".into())
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(subtitle),
                    ),
            )
            .children(chip)
            .child(regenerate)
            .child(mark_all)
            .children(crate::header_call_pill(window, cx))
            .child(close)
    }

    fn topics(&self, cx: &App) -> Option<gpui::Div> {
        let theme = cx.theme();
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let label = div()
            .mr(metrics::SPACE_2)
            .text_size(metrics::font_size_2xs())
            .font_weight(metrics::font_weight_semibold())
            .text_color(tokens.text_subtle)
            .child(t!(l, "catch-up-topics").into_owned().to_uppercase());
        let row = div()
            .debug_selector(|| "catch-up-topics".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(label);
        match &self.data.topics {
            CatchUpTopics::Omitted => None,
            CatchUpTopics::Pending => Some(
                row.child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(t!(l, "catch-up-topics-pending").into_owned()),
                ),
            ),
            CatchUpTopics::Ready(topics) => Some(row.children(topics.iter().enumerate().map(
                |(ix, (name, count))| {
                    div()
                        .debug_selector(move || format!("catch-up-topic-{ix}"))
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_4)
                        .h(metrics::ruled_rows(
                            metrics::LAYOUT_HEADER_ACTION,
                            &[metrics::font_size_2xs().max(metrics::font_size_sm())],
                            metrics::border_width_hairline() * 2.0,
                        ))
                        .px(metrics::SPACE_5)
                        .rounded(metrics::radius_full())
                        .border(metrics::border_width_hairline())
                        .border_color(colors.border)
                        .bg(colors.surface_background)
                        .text_size(metrics::font_size_sm())
                        .font_weight(metrics::font_weight_medium())
                        .child(name.clone())
                        .child(
                            div()
                                .text_size(metrics::font_size_2xs())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(tokens.text_subtle)
                                .child(count.to_string()),
                        )
                },
            ))),
        }
    }

    fn card(
        &self,
        ix: usize,
        ch: &CatchUpChannel,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let collapsed = self.collapsed.contains(&ch.conversation);
        let icon = match ch.kind {
            ConversationKind::PrivateChannel => IconName::Lock,
            ConversationKind::Channel => IconName::Hash,
            ConversationKind::Direct | ConversationKind::Group => IconName::Message,
        };
        let open = {
            let c = ch.conversation.clone();
            let this = cx.entity().downgrade();
            on_activate_app(
                ghost(
                    button_small(
                        ("catch-up-open", ix),
                        t!(l, "catch-up-open-channel").into_owned(),
                        ButtonKind::Secondary,
                        &colors,
                    ),
                    &colors,
                )
                .debug_selector(move || format!("catch-up-open-{ix}")),
                move |_, cx| {
                    this.update(cx, |v, cx| v.open_channel(c.clone(), cx)).ok();
                },
            )
        };
        let mark = {
            let c = ch.conversation.clone();
            let this = cx.entity().downgrade();
            on_activate_app(
                ghost(
                    button_small(
                        ("catch-up-mark", ix),
                        t!(l, "catch-up-mark-read").into_owned(),
                        ButtonKind::Secondary,
                        &colors,
                    ),
                    &colors,
                )
                .debug_selector(move || format!("catch-up-mark-{ix}")),
                move |_, cx| {
                    this.update(cx, |v, cx| v.mark_read(&c, cx)).ok();
                },
            )
        };
        let fold = {
            let c = ch.conversation.clone();
            let this = cx.entity().downgrade();
            icon_button(
                ("catch-up-fold", ix),
                if collapsed {
                    IconName::ChevDown
                } else {
                    IconName::ChevUp
                },
                if collapsed {
                    t!(l, "catch-up-expand").into_owned()
                } else {
                    t!(l, "catch-up-collapse").into_owned()
                },
                &colors,
                move |_, cx| {
                    this.update(cx, |v, cx| v.toggle_collapsed(&c, cx)).ok();
                },
            )
        };
        let badge = (ch.messages > 0).then(|| {
            div()
                .flex_none()
                .px(metrics::SPACE_3)
                .rounded(metrics::radius_full())
                .bg(if ch.mentions > 0 {
                    tokens.signal_soft
                } else {
                    tokens.bg_sunken
                })
                .text_color(if ch.mentions > 0 {
                    tokens.signal_text
                } else {
                    colors.text_muted
                })
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .child(ch.messages.to_string())
        });
        let head = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .text_size(metrics::font_size_md())
                    .font_weight(metrics::font_weight_bold())
                    .child(Icon::new(icon).size(metrics::ICON_SIZE_BASE))
                    .child(div().truncate().child(ch.label.clone()))
                    .children(badge),
            )
            .child(open)
            .child(mark)
            .child(fold);
        let note = |text: String| {
            div()
                .mt(metrics::SPACE_3)
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_muted)
                .child(text)
        };
        let body: Option<gpui::AnyElement> = if collapsed {
            None
        } else {
            let bullets = ch.bullets.iter().enumerate().map(|(b, text)| {
                div()
                    .debug_selector(move || format!("catch-up-bullet-{ix}-{b}"))
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_5)
                    .mt(metrics::SPACE_3)
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(
                        div()
                            .flex_none()
                            .mt(metrics::SPACE_4)
                            .size(metrics::SPACE_2)
                            .rounded(metrics::radius_full())
                            .bg(tokens.signal),
                    )
                    .child(div().flex_1().min_w_0().child(text.clone()))
            });
            match ch.state {
                SummaryState::Waiting => {
                    Some(note(t!(l, "catch-up-waiting").into_owned()).into_any_element())
                }
                SummaryState::Writing if ch.bullets.is_empty() => {
                    Some(note(t!(l, "catch-up-writing").into_owned()).into_any_element())
                }
                SummaryState::Done if ch.bullets.is_empty() => {
                    Some(note(t!(l, "catch-up-nothing").into_owned()).into_any_element())
                }
                SummaryState::Skipped => None,
                _ => Some(div().children(bullets).into_any_element()),
            }
        };
        div()
            .id(("catch-up-card", ix))
            .debug_selector(move || format!("catch-up-card-{ix}"))
            .flex()
            .flex_col()
            .px(metrics::SPACE_6)
            .py(metrics::SPACE_5)
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .child(head)
            .children(body)
    }

    fn people(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.data.people.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let rows = self.data.people.iter().enumerate().map(|(ix, p)| {
            let c = p.conversation.clone();
            let this = cx.entity().downgrade();
            let row = div()
                .id(("catch-up-person", ix))
                .debug_selector(move || format!("catch-up-person-{ix}"))
                .flex()
                .items_center()
                .gap(metrics::SPACE_5)
                .py(metrics::SPACE_3)
                .rounded(metrics::radius_sm())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .role(gpui::Role::Button)
                .aria_label(p.name.clone())
                .focus_visible(crate::controls::focus_style(&colors))
                .child(crate::message_row::avatar_sized_with(
                    p.name.clone(),
                    p.initials.clone(),
                    &theme,
                    metrics::LAYOUT_AVATAR_MD,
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
                                .truncate()
                                .text_size(metrics::font_size_sm())
                                .font_weight(metrics::font_weight_semibold())
                                .child(p.name.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(metrics::font_size_xs())
                                .text_color(tokens.text_subtle)
                                .child(p.detail.clone()),
                        ),
                );
            on_activate_app(row, move |_, cx| {
                this.update(cx, |v, cx| v.open_channel(c.clone(), cx)).ok();
            })
        });
        Some(
            div()
                .debug_selector(|| "catch-up-people".into())
                .flex()
                .flex_col()
                .flex_none()
                .w(metrics::LAYOUT_FIELD_MD)
                .p(metrics::SPACE_6)
                .rounded(metrics::radius_lg())
                .border(metrics::border_width_hairline())
                .border_color(colors.border)
                .bg(colors.surface_background)
                .child(
                    div()
                        .mb(metrics::SPACE_2)
                        .text_size(metrics::font_size_2xs())
                        .font_weight(metrics::font_weight_semibold())
                        .text_color(tokens.text_subtle)
                        .child(t!(l, "catch-up-mentioned-you").into_owned().to_uppercase()),
                )
                .children(rows),
        )
    }
}

/// The model chip: "llama3.1 · Local" on the success ground, or "· Remote"
/// on the warning ground for an endpoint on another machine; a cloud
/// provider's chip names its company ("claude-haiku-4-5 · Anthropic") on the
/// same Remote ground.
pub(crate) fn model_chip(
    model: &SharedString,
    local: bool,
    company: Option<&SharedString>,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    let tokens = parla_tokens(theme);
    let l = i18n::gpui::localizer(cx);
    let (ground, fg, icon, text) = if local {
        (
            tokens.success_soft,
            theme.status().success,
            IconName::Lock,
            t!(l, "catch-up-model-local", model = model.to_string()),
        )
    } else {
        let text = match company {
            Some(company) => t!(
                l,
                "catch-up-model-cloud",
                model = model.to_string(),
                company = company.to_string()
            ),
            None => t!(l, "catch-up-model-remote", model = model.to_string()),
        };
        (
            tokens.warning_soft,
            tokens.warning_text,
            IconName::Globe,
            text,
        )
    };
    div()
        .debug_selector(|| "catch-up-model".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(metrics::SPACE_2)
        .px(metrics::SPACE_4)
        .py(metrics::SPACE_1)
        .rounded(metrics::radius_full())
        .bg(ground)
        .text_color(fg)
        .text_size(metrics::font_size_2xs())
        .font_weight(metrics::font_weight_medium())
        .child(Icon::new(icon).size(metrics::ICON_SIZE_SM).color(fg))
        .child(text.into_owned())
}

/// A small outlined button drawn without its frame (the board's `btn-ghost`):
/// the hover ground shows where it is.
pub(crate) fn ghost(
    el: gpui::Stateful<gpui::Div>,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    let hover = colors.element_hover;
    el.bg(gpui::transparent_black())
        .border_color(gpui::transparent_black())
        .hover(move |d| d.bg(hover))
}

impl Focusable for CatchUpView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CatchUpView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let l = i18n::gpui::localizer(cx);
        let problem = match &self.data.status {
            CatchUpStatus::Problem(p) => Some(p.clone()),
            _ => None,
        };
        let problem = problem.map(|p| {
            let this = cx.entity().downgrade();
            let settings: crate::ai_problem::AiAction = {
                let this = this.clone();
                std::rc::Rc::new(move |_, cx| {
                    this.update(cx, |_, cx| cx.emit(CatchUpEvent::OpenSettings))
                        .ok();
                })
            };
            let retry: crate::ai_problem::AiAction = std::rc::Rc::new(move |_, cx| {
                this.update(cx, |v, cx| v.regenerate(cx)).ok();
            });
            let fixable_here = !matches!(
                p,
                AiProblem::Off | AiProblem::NotOptedIn | AiProblem::NoModel
            );
            ai_problem_card(
                "catch-up",
                &p,
                AiProblemActions {
                    open_settings: Some(settings.clone()),
                    retry: fixable_here.then_some(retry),
                    other_model: Some(settings),
                    // No key field here: a refused key offers AI settings.
                    check_key: None,
                },
                cx,
            )
        });
        let topics = self.topics(cx);
        let cards: Vec<_> = self
            .data
            .channels
            .iter()
            .enumerate()
            .map(|(ix, ch)| self.card(ix, ch, cx))
            .collect();
        let empty = cards.is_empty().then(|| {
            let note = div()
                .debug_selector(|| "catch-up-empty".into())
                .flex()
                .justify_center()
                .py(metrics::SPACE_9)
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_muted)
                .child(t!(l, "catch-up-empty").into_owned());
            crate::motion::hello("catch-up-empty-hello", note, cx)
        });
        let people = self.people(cx);
        let header = self.header(window, cx);
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .debug_selector(|| "catch-up".into())
            .size_full()
            .flex()
            .flex_col()
            .text_color(colors.text)
            .child(header)
            .child(
                div()
                    .id("catch-up-body")
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(metrics::SPACE_5)
                    .px(metrics::SPACE_8)
                    .py(metrics::SPACE_7)
                    .bg(colors.background)
                    .children(problem)
                    .children(topics)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(metrics::SPACE_6)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(metrics::SPACE_5)
                                    .children(cards)
                                    .children(empty),
                            )
                            .children(people),
                    ),
            )
    }
}

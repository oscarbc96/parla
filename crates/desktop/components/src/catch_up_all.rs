//! The cross-workspace catch-up (board CatchupAll): for a chosen period,
//! one card per workspace summarising its unread conversations, then who is
//! waiting on a reply, the action items the model found and the followed
//! threads with new replies. Like [`crate::catch_up`], this view only draws
//! what it is given; the app gathers the messages, asks the model and
//! streams the answers in through [`CatchUpAllView::update_data`].

use domain::{ConversationId, MessageId};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, Hsla, IntoElement, KeyDownEvent, Render,
    ScrollHandle, SharedString, Window, div, prelude::*,
};
use settings::WorkspaceKey;
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::ai_problem::{AiProblem, AiProblemActions, ai_problem_card};
use crate::catch_up::{CatchUpStatus, SummaryState, ghost, model_chip};
use crate::controls::{ButtonKind, button_small, icon_button, on_activate_app};
use crate::icon::{Icon, IconName};

gpui::actions!(workspace, [CatchUpAll]);

/// Key context of the view.
pub const KEY_CONTEXT: &str = "CatchUpAllView";

/// Which unread messages are summarised: those sent in this period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CatchUpPeriod {
    /// Since midnight, in the user's time zone.
    Today,
    /// The last 24 hours.
    #[default]
    Day,
    /// The last 7 days.
    Week,
}

impl CatchUpPeriod {
    pub const ALL: [CatchUpPeriod; 3] = [Self::Today, Self::Day, Self::Week];

    /// The oldest message time (Unix seconds) the period takes in, at `now`
    /// in `tz`.
    pub fn cutoff(self, now: jiff::Timestamp, tz: &jiff::tz::TimeZone) -> i64 {
        const DAY: i64 = 24 * 60 * 60;
        match self {
            Self::Today => now
                .to_zoned_datetime(tz.clone())
                .start_of_day()
                .map_or(now.as_second() - DAY, |z| z.timestamp().as_second()),
            Self::Day => now.as_second() - DAY,
            Self::Week => now.as_second() - 7 * DAY,
        }
    }

    fn label(self, l: &i18n::Localizer) -> String {
        match self {
            Self::Today => t!(l, "catch-up-all-period-today").into_owned(),
            Self::Day => t!(l, "catch-up-all-period-day").into_owned(),
            Self::Week => t!(l, "catch-up-all-period-week").into_owned(),
        }
    }

    fn subtitle(self, l: &i18n::Localizer) -> String {
        match self {
            Self::Today => t!(l, "catch-up-all-since-today").into_owned(),
            Self::Day => t!(l, "catch-up-all-since-day").into_owned(),
            Self::Week => t!(l, "catch-up-all-since-week").into_owned(),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Day => "day",
            Self::Week => "week",
        }
    }
}

/// The chip beside a workspace's name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceChip {
    /// Not known yet (the summary is still coming).
    None,
    /// "@2 to reply": mentions and direct messages awaiting the user.
    Reply(u32),
    /// The model marked a decision in a summary.
    Decision,
    /// Nothing for the user and few messages: "Quiet · 6 messages".
    Quiet(u32),
}

/// One summary line and the conversation it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct CatchUpBullet {
    pub text: SharedString,
    /// The conversation's name with its sigil ("#design").
    pub source: SharedString,
    pub conversation: ConversationId,
}

/// One workspace's card.
#[derive(Clone, Debug, PartialEq)]
pub struct CatchUpWorkspace {
    pub key: WorkspaceKey,
    pub name: SharedString,
    pub initials: SharedString,
    /// Unread messages read for the summary (bounded), 0 until known.
    pub messages: u32,
    /// Conversations picked for the summary (bounded).
    pub conversations: u32,
    pub state: SummaryState,
    pub bullets: Vec<CatchUpBullet>,
    pub chip: WorkspaceChip,
    pub accent: Option<Hsla>,
}

/// A mention or direct message the user has not answered.
#[derive(Clone, Debug, PartialEq)]
pub struct NeedsReply {
    pub key: WorkspaceKey,
    pub workspace: SharedString,
    pub conversation: ConversationId,
    pub author: SharedString,
    pub initials: SharedString,
    /// The newest such message, one line.
    pub text: SharedString,
    /// "#design · Northwind" or "Direct message · Northwind".
    pub detail: SharedString,
}

/// A followed thread with new replies.
#[derive(Clone, Debug, PartialEq)]
pub struct FollowedThread {
    pub key: WorkspaceKey,
    pub root: MessageId,
    /// The root message's text, one line.
    pub title: SharedString,
    pub replies: u32,
    pub workspace: SharedString,
}

/// The "Your action items" list.
#[derive(Clone, Debug, PartialEq)]
pub enum ActionItems {
    /// Asked for once the summaries are in.
    Pending,
    Ready(Vec<SharedString>),
    /// Not asked (no summary) or nothing usable came back.
    Omitted,
}

/// Everything the view draws.
#[derive(Clone, Debug, PartialEq)]
pub struct CatchUpAllData {
    pub period: CatchUpPeriod,
    pub model: Option<SharedString>,
    pub local: bool,
    /// The company of a cloud provider, named by the model chip.
    pub company: Option<SharedString>,
    pub workspaces: Vec<CatchUpWorkspace>,
    pub replies: Vec<NeedsReply>,
    pub actions: ActionItems,
    pub threads: Vec<FollowedThread>,
    pub status: CatchUpStatus,
}

impl CatchUpAllData {
    pub fn new(period: CatchUpPeriod) -> Self {
        Self {
            period,
            model: None,
            local: true,
            company: None,
            workspaces: Vec::new(),
            replies: Vec::new(),
            actions: ActionItems::Omitted,
            threads: Vec::new(),
            status: CatchUpStatus::Generating,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CatchUpAllEvent {
    Close,
    /// Open a conversation in its workspace.
    Open {
        workspace: WorkspaceKey,
        conversation: ConversationId,
    },
    /// Open a followed thread in its workspace.
    OpenThread {
        workspace: WorkspaceKey,
        root: MessageId,
    },
    /// Summarise again for this period (a segment was picked).
    Period(CatchUpPeriod),
    /// Ask the model again (Regenerate, Retry).
    Regenerate,
    OpenSettings,
}

pub struct CatchUpAllView {
    data: CatchUpAllData,
    focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<CatchUpAllEvent> for CatchUpAllView {}

impl CatchUpAllView {
    pub fn new(data: CatchUpAllData, cx: &mut Context<Self>) -> Self {
        Self {
            data,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    pub fn data(&self) -> &CatchUpAllData {
        &self.data
    }

    /// Changes what the view shows and redraws it.
    pub fn update_data(&mut self, f: impl FnOnce(&mut CatchUpAllData), cx: &mut Context<Self>) {
        f(&mut self.data);
        cx.notify();
    }

    /// Picks the period; a new one asks for the summaries again.
    pub fn set_period(&mut self, period: CatchUpPeriod, cx: &mut Context<Self>) {
        if self.data.period == period {
            return;
        }
        self.data.period = period;
        cx.emit(CatchUpAllEvent::Period(period));
        cx.notify();
    }

    pub fn regenerate(&mut self, cx: &mut Context<Self>) {
        cx.emit(CatchUpAllEvent::Regenerate);
    }

    pub fn open(&mut self, workspace: WorkspaceKey, c: ConversationId, cx: &mut Context<Self>) {
        cx.emit(CatchUpAllEvent::Open {
            workspace,
            conversation: c,
        });
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if ev.keystroke.key == "escape" {
            cx.stop_propagation();
            cx.emit(CatchUpAllEvent::Close);
        }
    }

    fn header(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let subtitle = t!(
            l,
            "catch-up-all-subtitle",
            period = self.data.period.subtitle(&l)
        )
        .into_owned();
        let segments = CatchUpPeriod::ALL.map(|p| {
            let this = cx.entity().downgrade();
            let key = p.key();
            on_activate_app(
                crate::settings_controls::segment(
                    SharedString::from(["catch-up-all-period-", key].concat()),
                    p.label(&l),
                    p == self.data.period,
                    &colors,
                )
                .debug_selector(move || ["catch-up-all-period-", key].concat()),
                move |_, cx| {
                    this.update(cx, |v, cx| v.set_period(p, cx)).ok();
                },
            )
        });
        let segments = crate::settings_controls::segmented_group(
            "catch-up-all-periods",
            t!(l, "catch-up-all-period").into_owned(),
            segments,
            &colors,
        );
        let chip = self
            .data
            .model
            .as_ref()
            .map(|model| model_chip(model, self.data.local, self.data.company.as_ref(), cx));
        let busy = matches!(self.data.status, CatchUpStatus::Generating);
        let regenerate = on_activate_app(
            ghost(
                button_small(
                    "catch-up-all-regenerate",
                    t!(l, "catch-up-regenerate").into_owned(),
                    ButtonKind::Secondary,
                    &colors,
                ),
                &colors,
            )
            .debug_selector(|| "catch-up-all-regenerate".into())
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
        let close = icon_button(
            "catch-up-all-close",
            IconName::X,
            t!(l, "close-label").into_owned(),
            &colors,
            {
                let this = cx.entity().downgrade();
                move |_, cx| {
                    this.update(cx, |_, cx| cx.emit(CatchUpAllEvent::Close))
                        .ok();
                }
            },
        )
        .debug_selector(|| "catch-up-all-close".into());
        div()
            .flex()
            .flex_none()
            .flex_wrap()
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
                            .debug_selector(|| "catch-up-all-title".into())
                            .text_size(metrics::font_size_xl())
                            .font_weight(metrics::font_weight_bold())
                            .child(t!(l, "catch-up-all-title").into_owned()),
                    )
                    .child(
                        div()
                            .debug_selector(|| "catch-up-all-subtitle".into())
                            .truncate()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(subtitle),
                    ),
            )
            .child(segments)
            .children(chip)
            .child(regenerate)
            .children(crate::header_call_pill(window, cx))
            .child(close)
    }

    /// "While you were away" and its counts.
    fn totals(&self, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let tokens = parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let messages: u32 = self.data.workspaces.iter().map(|w| w.messages).sum();
        let conversations: u32 = self.data.workspaces.iter().map(|w| w.conversations).sum();
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .text_size(metrics::font_size_lg())
                    .font_weight(metrics::font_weight_bold())
                    .child(t!(l, "catch-up-all-away").into_owned()),
            )
            .child(
                div()
                    .debug_selector(|| "catch-up-all-totals".into())
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(
                        t!(
                            l,
                            "catch-up-all-totals",
                            messages = messages,
                            channels = conversations,
                            threads = self.data.threads.len()
                        )
                        .into_owned(),
                    ),
            )
    }

    fn chip(&self, chip: WorkspaceChip, cx: &App) -> Option<gpui::Div> {
        let theme = cx.theme();
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        let l = i18n::gpui::localizer(cx);
        let (ground, fg, text) = match chip {
            WorkspaceChip::None => return None,
            WorkspaceChip::Reply(n) => (
                tokens.signal_soft,
                tokens.signal_text,
                t!(l, "catch-up-all-chip-reply", count = n),
            ),
            WorkspaceChip::Decision => (
                tokens.success_soft,
                theme.status().success,
                t!(l, "catch-up-all-chip-decision"),
            ),
            WorkspaceChip::Quiet(n) => (
                tokens.bg_sunken,
                colors.text_muted,
                t!(l, "catch-up-all-chip-quiet", count = n),
            ),
        };
        Some(
            div()
                .flex_none()
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_1)
                .rounded(metrics::radius_full())
                .bg(ground)
                .text_color(fg)
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .child(text.into_owned()),
        )
    }

    fn card(&self, ix: usize, w: &CatchUpWorkspace, cx: &mut Context<Self>) -> gpui::Div {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let head = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(crate::message_row::avatar_sized_with(
                w.name.clone(),
                w.initials.clone(),
                &theme,
                metrics::LAYOUT_AVATAR_XS,
                None,
            ))
            .child(
                div()
                    .truncate()
                    .min_w_0()
                    .text_size(metrics::font_size_md())
                    .font_weight(metrics::font_weight_bold())
                    .child(w.name.clone()),
            )
            .children(
                self.chip(w.chip, cx)
                    .map(|c| c.debug_selector(move || format!("catch-up-all-chip-{ix}"))),
            );
        let note = |text: String| {
            div()
                .mt(metrics::SPACE_3)
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_muted)
                .child(text)
        };
        let bullets = w.bullets.iter().enumerate().map(|(b, bullet)| {
            let this = cx.entity().downgrade();
            let (key, c) = (w.key.clone(), bullet.conversation.clone());
            let source = on_activate_app(
                div()
                    .id(SharedString::from(format!("catch-up-all-source-{ix}-{b}")))
                    .flex_none()
                    .px(metrics::SPACE_3)
                    .rounded(metrics::radius_full())
                    .border(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .bg(tokens.bg_sunken)
                    .text_color(colors.text_muted)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_medium())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .role(gpui::Role::Link)
                    .aria_label(bullet.source.clone())
                    .focus_visible(crate::controls::focus_style(&colors))
                    .hover(|d| d.text_color(colors.text))
                    .child(bullet.source.clone()),
                move |_, cx| {
                    this.update(cx, |v, cx| v.open(key.clone(), c.clone(), cx))
                        .ok();
                },
            );
            div()
                .debug_selector(move || format!("catch-up-all-bullet-{ix}-{b}"))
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
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .child(bullet.text.clone())
                        .child(source),
                )
        });
        let body: Option<gpui::AnyElement> = match w.state {
            SummaryState::Waiting => {
                Some(note(t!(l, "catch-up-waiting").into_owned()).into_any_element())
            }
            SummaryState::Writing if w.bullets.is_empty() => {
                Some(note(t!(l, "catch-up-writing").into_owned()).into_any_element())
            }
            SummaryState::Done if w.bullets.is_empty() && w.messages == 0 => {
                Some(note(t!(l, "catch-up-all-nothing").into_owned()).into_any_element())
            }
            SummaryState::Skipped => None,
            _ => Some(div().children(bullets).into_any_element()),
        };
        div()
            .debug_selector(move || format!("catch-up-all-card-{ix}"))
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

    /// A titled block below the cards.
    fn section(
        &self,
        selector: &'static str,
        title: String,
        rows: Vec<gpui::AnyElement>,
        cx: &App,
    ) -> gpui::Div {
        let theme = cx.theme();
        let colors = theme.colors();
        let tokens = parla_tokens(theme);
        div()
            .debug_selector(move || selector.into())
            .flex()
            .flex_col()
            .px(metrics::SPACE_6)
            .py(metrics::SPACE_5)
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
                    .child(title.to_uppercase()),
            )
            .children(rows)
    }

    fn replies(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.data.replies.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let rows = self
            .data
            .replies
            .iter()
            .enumerate()
            .map(|(ix, r)| {
                let this = cx.entity().downgrade();
                let (key, c) = (r.key.clone(), r.conversation.clone());
                let row = div()
                    .id(("catch-up-all-reply", ix))
                    .debug_selector(move || format!("catch-up-all-reply-{ix}"))
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_5)
                    .py(metrics::SPACE_3)
                    .rounded(metrics::radius_sm())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .role(gpui::Role::Button)
                    .aria_label(r.author.clone())
                    .focus_visible(crate::controls::focus_style(&colors))
                    .hover(|d| d.bg(colors.element_hover))
                    .child(crate::message_row::avatar_sized_with(
                        r.author.clone(),
                        r.initials.clone(),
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
                                    .child(r.text.clone()),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .text_size(metrics::font_size_xs())
                                    .text_color(tokens.text_subtle)
                                    .child(r.detail.clone()),
                            ),
                    );
                on_activate_app(row, move |_, cx| {
                    this.update(cx, |v, cx| v.open(key.clone(), c.clone(), cx))
                        .ok();
                })
                .into_any_element()
            })
            .collect();
        Some(self.section(
            "catch-up-all-replies",
            t!(l, "catch-up-all-needs-reply").into_owned(),
            rows,
            cx,
        ))
    }

    fn actions(&self, cx: &App) -> Option<gpui::Div> {
        let colors = cx.theme().colors();
        let signal = parla_tokens(cx.theme()).signal;
        let l = i18n::gpui::localizer(cx);
        let rows: Vec<gpui::AnyElement> = match &self.data.actions {
            ActionItems::Omitted => return None,
            ActionItems::Pending => vec![
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(t!(l, "catch-up-all-actions-pending").into_owned())
                    .into_any_element(),
            ],
            ActionItems::Ready(items) => items
                .iter()
                .enumerate()
                .map(|(ix, text)| {
                    div()
                        .debug_selector(move || format!("catch-up-all-action-{ix}"))
                        .flex()
                        .items_start()
                        .gap(metrics::SPACE_5)
                        .py(metrics::SPACE_2)
                        .text_size(metrics::font_size_sm())
                        .child(
                            div()
                                .flex_none()
                                .mt(metrics::SPACE_4)
                                .size(metrics::SPACE_2)
                                .rounded(metrics::radius_full())
                                .bg(signal),
                        )
                        .child(div().flex_1().min_w_0().child(text.clone()))
                        .into_any_element()
                })
                .collect(),
        };
        Some(self.section(
            "catch-up-all-actions",
            t!(l, "catch-up-all-action-items").into_owned(),
            rows,
            cx,
        ))
    }

    fn threads(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if self.data.threads.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let rows = self
            .data
            .threads
            .iter()
            .enumerate()
            .map(|(ix, t)| {
                let this = cx.entity().downgrade();
                let (key, root) = (t.key.clone(), t.root.clone());
                let row = div()
                    .id(("catch-up-all-thread", ix))
                    .debug_selector(move || format!("catch-up-all-thread-{ix}"))
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .py(metrics::SPACE_2)
                    .rounded(metrics::radius_sm())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .role(gpui::Role::Button)
                    .aria_label(t.title.clone())
                    .focus_visible(crate::controls::focus_style(&colors))
                    .hover(|d| d.bg(colors.element_hover))
                    .text_size(metrics::font_size_sm())
                    .child(
                        Icon::new(IconName::Message)
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.text_subtle),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(t.title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(
                                t!(
                                    l,
                                    "catch-up-all-thread-replies",
                                    count = t.replies,
                                    workspace = t.workspace.to_string()
                                )
                                .into_owned(),
                            ),
                    );
                on_activate_app(row, move |_, cx| {
                    let (workspace, root) = (key.clone(), root.clone());
                    this.update(cx, |_, cx| {
                        cx.emit(CatchUpAllEvent::OpenThread { workspace, root })
                    })
                    .ok();
                })
                .into_any_element()
            })
            .collect();
        Some(self.section(
            "catch-up-all-threads",
            t!(l, "catch-up-all-threads").into_owned(),
            rows,
            cx,
        ))
    }
}

impl Focusable for CatchUpAllView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for CatchUpAllView {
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
                    this.update(cx, |_, cx| cx.emit(CatchUpAllEvent::OpenSettings))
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
                "catch-up-all",
                &p,
                AiProblemActions {
                    open_settings: Some(settings.clone()),
                    retry: fixable_here.then_some(retry),
                    other_model: Some(settings),
                    check_key: None,
                },
                cx,
            )
        });
        let cards: Vec<_> = self
            .data
            .workspaces
            .iter()
            .enumerate()
            .map(|(ix, w)| self.card(ix, w, cx))
            .collect();
        let empty = cards.is_empty().then(|| {
            let note = div()
                .debug_selector(|| "catch-up-all-empty".into())
                .flex()
                .justify_center()
                .py(metrics::SPACE_9)
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_muted)
                .child(t!(l, "catch-up-empty").into_owned());
            crate::motion::hello("catch-up-all-empty-hello", note, cx)
        });
        let replies = self.replies(cx);
        let actions = self.actions(cx);
        let threads = self.threads(cx);
        let totals = self.totals(cx);
        let header = self.header(window, cx);
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .debug_selector(|| "catch-up-all".into())
            .size_full()
            .flex()
            .flex_col()
            .text_color(colors.text)
            .child(header)
            .child(
                div()
                    .id("catch-up-all-body")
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
                    .child(totals)
                    .children(cards)
                    .children(empty)
                    .children(replies)
                    .children(actions)
                    .children(threads),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_cut_at_midnight_a_day_and_a_week_back() {
        let tz = jiff::tz::TimeZone::UTC;
        // 2023-11-14 22:13:20 UTC.
        let now = jiff::Timestamp::from_second(1_700_000_000).unwrap();
        assert_eq!(CatchUpPeriod::Today.cutoff(now, &tz), 1_699_920_000);
        assert_eq!(CatchUpPeriod::Day.cutoff(now, &tz), 1_700_000_000 - 86_400);
        assert_eq!(
            CatchUpPeriod::Week.cutoff(now, &tz),
            1_700_000_000 - 7 * 86_400
        );
    }
}

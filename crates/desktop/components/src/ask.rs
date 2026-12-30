//! The Ask window (board AskAssistant): a question about the user's own
//! conversations, answered by the local model with read-only tools. Left,
//! the questions asked this session (Today / This week); right, the model
//! chip, each question with its tool call trace (collapsible), the streamed
//! answer and the messages it cites, and the question box.
//!
//! The view draws an [`AskState`] the app hands it and reports what the user
//! does as [`AskEvent`]s; the app runs the model. Nothing here is stored.

use std::collections::HashSet;

use gpui::{
    App, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollHandle,
    SharedString, Stateful, Subscription, WeakEntity, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, ThemeColors, metrics, parla_tokens};

use crate::ai_problem::{AiAction, AiProblem, AiProblemActions, ai_problem_card};
use crate::controls::{ButtonKind, IconButtonSize, button, compact, icon_button_sized};
use crate::icon::{Icon, IconName};
use crate::text_input::{TextInput, TextInputEvent};

const KEY_CONTEXT: &str = "AskView";

/// Where a write tool call is with the user's confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AskWrite {
    /// Checked against the write policy; the user is not asked yet.
    Pending,
    /// The confirmation window is open.
    Waiting,
    Confirmed,
    Denied,
    /// Refused before the user was asked (writes off, rate limit, bad
    /// arguments), or failed after the yes.
    NotRun,
}

/// One tool call of an answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskTraceRow {
    /// The tool's name (`search_messages`).
    pub name: SharedString,
    /// Its arguments, shortened (`query="theme format"`).
    pub args: SharedString,
    /// What came back (`2.1 KB`, or a failure).
    pub result: SharedString,
    pub ok: bool,
    /// `Some` for a write tool (tagged Write instead of Read).
    pub write: Option<AskWrite>,
}

impl AskTurn {
    /// A write in this answer waits for the user's confirmation.
    pub fn waiting_for_confirmation(&self) -> bool {
        self.trace
            .iter()
            .any(|r| r.write == Some(AskWrite::Waiting))
    }
}

/// A message the answer cites, by its label number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskSourceChip {
    pub number: usize,
    /// Where and when (`#design · 09:12`).
    pub label: SharedString,
}

/// Where an answer is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskPhase {
    /// Waiting for the model or a tool; nothing written yet.
    Thinking,
    /// The answer is streaming in.
    Answering,
    Done,
    /// The user stopped it.
    Stopped,
    /// The model server failed.
    Failed(AiProblem),
}

/// One question and its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskTurn {
    pub question: SharedString,
    pub trace: Vec<AskTraceRow>,
    /// `Used 3 tools · 1.8 s`; empty while nothing ran.
    pub trace_summary: SharedString,
    /// The tool-call cap was reached.
    pub limit_reached: bool,
    pub answer: SharedString,
    pub sources: Vec<AskSourceChip>,
    pub phase: AskPhase,
}

/// A question asked this session, in the history column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskHistoryEntry {
    pub id: u64,
    pub title: SharedString,
    /// Asked before today.
    pub earlier: bool,
}

/// The model the answers come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskModelInfo {
    /// `llama3.1 · Ollama`.
    pub label: SharedString,
    /// The server is on this computer.
    pub local: bool,
}

/// Everything the view draws.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AskState {
    pub model: Option<AskModelInfo>,
    pub turns: Vec<AskTurn>,
    /// Newest first.
    pub history: Vec<AskHistoryEntry>,
    pub selected: Option<u64>,
    /// An answer is in progress: the box offers Stop.
    pub running: bool,
    /// AI is off or not set up: shown instead of the question box.
    pub blocked: Option<AiProblem>,
    /// Semantic search is still indexing: the progress card is shown
    /// instead of the question box until Ask anyway.
    pub indexing: Option<crate::index_progress::IndexProgress>,
}

/// What the user did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AskEvent {
    /// Ask this (a follow-up when the conversation has turns).
    Submit(String),
    /// Stop the answer in progress.
    Cancel,
    /// Open the message labelled `number` in answer `turn`.
    OpenSource {
        turn: usize,
        number: usize,
    },
    OpenSettings,
    /// Ask the last question again.
    Retry,
    /// Start a new conversation.
    NewChat,
    /// Show an earlier conversation.
    Select(u64),
    /// Pause (true) or resume (false) indexing.
    PauseIndexing(bool),
    /// Answer with the keyword tools while indexing goes on.
    AskAnyway,
}

pub struct AskView {
    state: AskState,
    input: Entity<TextInput>,
    /// Answers whose trace the user folded.
    folded: HashSet<usize>,
    scroll: ScrollHandle,
    _input_sub: Subscription,
}

impl EventEmitter<AskEvent> for AskView {}

impl AskView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            i
        });
        let _input_sub = cx.subscribe(&input, |_, _, _: &TextInputEvent, cx| cx.notify());
        let mut v = Self {
            state: AskState::default(),
            input,
            folded: HashSet::new(),
            scroll: ScrollHandle::new(),
            _input_sub,
        };
        v.sync_placeholder(cx);
        v
    }

    pub fn state(&self) -> &AskState {
        &self.state
    }

    /// Shows `state`; a new answer or more of one scrolls to the end.
    pub fn set_state(&mut self, state: AskState, cx: &mut Context<Self>) {
        if state == self.state {
            return;
        }
        let grew = state.turns.len() != self.state.turns.len()
            || state.turns.last().map(|t| t.answer.len())
                != self.state.turns.last().map(|t| t.answer.len());
        if state.selected != self.state.selected {
            self.folded.clear();
        }
        self.state = state;
        if grew {
            self.scroll.scroll_to_bottom();
        }
        self.sync_placeholder(cx);
        cx.notify();
    }

    /// The question box's text.
    pub fn input_text(&self, cx: &App) -> String {
        self.input.read(cx).text().to_owned()
    }

    /// Whether answer `turn`'s trace is shown.
    pub fn trace_open(&self, turn: usize) -> bool {
        !self.folded.contains(&turn)
    }

    pub fn toggle_trace(&mut self, turn: usize, cx: &mut Context<Self>) {
        if !self.folded.remove(&turn) {
            self.folded.insert(turn);
        }
        cx.notify();
    }

    fn sync_placeholder(&mut self, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let text = if self.state.turns.is_empty() {
            t!(l, "ask-placeholder").into_owned()
        } else {
            t!(l, "ask-placeholder-follow-up").into_owned()
        };
        self.input.update(cx, |i, _| i.set_placeholder(text));
    }

    /// Sends the question in the box, if any, and clears it.
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        if self.state.running || self.state.blocked.is_some() || self.state.indexing.is_some() {
            return;
        }
        let text = self.input.read(cx).text().trim().to_owned();
        if text.is_empty() {
            return;
        }
        self.input.update(cx, |i, cx| i.set_text("", cx));
        cx.emit(AskEvent::Submit(text));
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        if m.platform || m.control || m.alt || m.shift || self.input.read(cx).is_composing() {
            return;
        }
        match k.key.as_str() {
            "enter" => self.submit(cx),
            "escape" if self.state.running => cx.emit(AskEvent::Cancel),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn history(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Div {
        let l = i18n::gpui::localizer(cx);
        let tokens = parla_tokens(cx.theme());
        let weak = cx.entity().downgrade();
        let new_chat = icon_button_sized(
            "ask-new",
            IconName::Plus,
            t!(l, "ask-new").into_owned(),
            IconButtonSize::Large,
            colors,
            emit_app(&weak, AskEvent::NewChat),
        )
        .debug_selector(|| "ask-new".to_owned());
        let mut list = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_1)
            .px(metrics::SPACE_4);
        for (earlier, heading) in [
            (false, t!(l, "ask-history-today").into_owned()),
            (true, t!(l, "ask-history-week").into_owned()),
        ] {
            let rows: Vec<&AskHistoryEntry> = self
                .state
                .history
                .iter()
                .filter(|h| h.earlier == earlier)
                .collect();
            if rows.is_empty() {
                continue;
            }
            list = list.child(
                div()
                    .px(metrics::SPACE_4)
                    .pt(metrics::SPACE_5)
                    .pb(metrics::SPACE_2)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(tokens.text_subtle)
                    .child(heading),
            );
            for h in rows {
                let on = self.state.selected == Some(h.id);
                let id = h.id;
                let selector = format!("ask-history-{id}");
                let row = div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(crate::controls::focus_style(colors))
                    .px(metrics::SPACE_4)
                    .py(metrics::SPACE_3)
                    .rounded(metrics::radius_sm())
                    .text_size(metrics::font_size_sm())
                    .truncate()
                    .cursor_pointer()
                    .when(on, |d| {
                        d.bg(colors.element_selected)
                            .text_color(colors.text)
                            .font_weight(metrics::font_weight_semibold())
                    })
                    .when(!on, |d| {
                        d.text_color(colors.text_muted)
                            .hover(|s| s.bg(colors.element_hover))
                    })
                    .child(h.title.clone());
                list = list.child(crate::controls::on_activate(row, cx, move |_, _, cx| {
                    cx.emit(AskEvent::Select(id))
                }));
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_ASK_HISTORY)
            .h_full()
            .border_r(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(tokens.bg_sunken)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .pt(metrics::LAYOUT_MAC_TOP_INSET)
                    .px(metrics::SPACE_6)
                    .pb(metrics::SPACE_3)
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::font_size_md())
                            .font_weight(metrics::font_weight_bold())
                            .child(t!(l, "ask-title").into_owned()),
                    )
                    .child(new_chat),
            )
            .child(
                div()
                    .id("ask-history")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(
                div()
                    .px(metrics::SPACE_6)
                    .py(metrics::SPACE_5)
                    .border_t(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .text_size(metrics::font_size_2xs())
                    .text_color(colors.text_muted)
                    .child(t!(l, "ask-history-note").into_owned()),
            )
    }

    fn header(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Div {
        let l = i18n::gpui::localizer(cx);
        let tokens = parla_tokens(cx.theme());
        let status = *cx.theme().status();
        let title = self
            .state
            .turns
            .first()
            .map(|t| t.question.to_string())
            .unwrap_or_else(|| t!(l, "ask-new-title").into_owned());
        let model = self.state.model.as_ref().map(|m| {
            let (fg, bg, where_) = if m.local {
                (
                    status.success,
                    tokens.success_soft,
                    t!(l, "ask-runs-locally"),
                )
            } else {
                (
                    status.warning,
                    tokens.warning_soft,
                    t!(l, "ask-runs-remote"),
                )
            };
            div()
                .flex()
                .items_center()
                .gap(metrics::SPACE_3)
                .child(
                    div()
                        .debug_selector(|| "ask-model".to_owned())
                        .px(metrics::SPACE_4)
                        .py(metrics::SPACE_1)
                        .rounded(metrics::radius_full())
                        .border(metrics::border_width_hairline())
                        .border_color(colors.border)
                        .bg(colors.surface_background)
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_medium())
                        .text_color(colors.text_muted)
                        .child(m.label.clone()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .px(metrics::SPACE_4)
                        .py(metrics::SPACE_1)
                        .rounded(metrics::radius_full())
                        .bg(bg)
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_medium())
                        .text_color(fg)
                        // Shape as well as colour: a dot.
                        .child(
                            div()
                                .size(metrics::SPACE_4)
                                .rounded(metrics::radius_full())
                                .bg(fg),
                        )
                        .child(where_.into_owned()),
                )
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_5)
            .h(metrics::LAYOUT_HEADER)
            .px(metrics::SPACE_8)
            .border_b(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .bg(colors.surface_background)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(metrics::font_size_lg())
                    .font_weight(metrics::font_weight_bold())
                    .child(title),
            )
            .children(model)
    }

    fn turn(
        &self,
        index: usize,
        turn: &AskTurn,
        colors: &ThemeColors,
        cx: &mut Context<Self>,
    ) -> Div {
        let l = i18n::gpui::localizer(cx);
        let tokens = parla_tokens(cx.theme());
        let question = div().flex().justify_end().child(
            div()
                .max_w(metrics::LAYOUT_ASK_COLUMN)
                .px(metrics::SPACE_6)
                .py(metrics::SPACE_4)
                .rounded(metrics::radius_lg())
                .bg(colors.accent_soft)
                .text_color(tokens.accent_soft_text)
                .text_size(metrics::font_size_md())
                .child(turn.question.clone()),
        );

        let trace = (!turn.trace.is_empty()).then(|| {
            let open = self.trace_open(index);
            let selector = format!("ask-trace-toggle-{index}");
            let toggle = div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(colors))
                .flex()
                .items_center()
                .gap(metrics::SPACE_3)
                .cursor_pointer()
                .text_size(metrics::font_size_sm())
                .font_weight(metrics::font_weight_semibold())
                .text_color(colors.text_muted)
                .role(gpui::Role::Button)
                .aria_label(turn.trace_summary.clone())
                .child(
                    Icon::new(if open {
                        IconName::ChevDown
                    } else {
                        IconName::ChevRight
                    })
                    .size(metrics::ICON_SIZE_SM)
                    .color(colors.text_muted),
                )
                .child(turn.trace_summary.clone());
            let toggle =
                crate::controls::on_activate(toggle, cx, move |v, _, cx| v.toggle_trace(index, cx));
            let rows = open.then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_3)
                    .children(turn.trace.iter().map(|r| trace_row(r, colors, cx)))
                    .when(turn.limit_reached, |d| {
                        d.child(
                            div()
                                .text_size(metrics::font_size_xs())
                                .text_color(colors.text_muted)
                                .child(t!(l, "ask-trace-limit").into_owned()),
                        )
                    })
            });
            div()
                .debug_selector(move || format!("ask-trace-{index}"))
                .flex()
                .flex_col()
                .gap(metrics::SPACE_3)
                .child(toggle)
                .children(rows)
        });

        let answer_text = (!turn.answer.is_empty()).then(|| {
            div()
                .debug_selector(move || format!("ask-answer-{index}"))
                .flex()
                .flex_col()
                .gap(metrics::SPACE_3)
                .text_size(metrics::font_size_md())
                .text_color(colors.text)
                .children(
                    turn.answer
                        .split('\n')
                        .filter(|p| !p.trim().is_empty())
                        .map(|p| div().child(SharedString::from(p.to_owned()))),
                )
        });

        let phase_note = match &turn.phase {
            AskPhase::Thinking if turn.waiting_for_confirmation() => {
                Some(t!(l, "ask-write-waiting").into_owned())
            }
            AskPhase::Thinking => Some(t!(l, "ask-thinking").into_owned()),
            AskPhase::Stopped => Some(t!(l, "ask-stopped").into_owned()),
            _ => None,
        }
        .map(|text| {
            div()
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_muted)
                .child(text)
        });

        let sources = (!turn.sources.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(metrics::SPACE_3)
                .child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(colors.text_muted)
                        .child(t!(l, "ask-sources").into_owned()),
                )
                .children(turn.sources.iter().map(|s| {
                    let number = s.number;
                    let selector = format!("ask-source-{index}-{number}");
                    let chip = div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(colors))
                        .role(gpui::Role::Link)
                        .aria_label(s.label.clone())
                        .flex()
                        .items_center()
                        .gap(metrics::SPACE_2)
                        .px(metrics::SPACE_4)
                        .py(metrics::SPACE_1)
                        .rounded(metrics::radius_full())
                        .border(metrics::border_width_hairline())
                        .border_color(colors.border)
                        .bg(tokens.bg_sunken)
                        .cursor_pointer()
                        .hover(|st| st.bg(colors.element_hover))
                        .text_size(metrics::font_size_2xs())
                        .font_weight(metrics::font_weight_medium())
                        .text_color(colors.text_muted)
                        .child(
                            div()
                                .text_color(colors.text_accent)
                                .child(SharedString::from(format!("[{number}]"))),
                        )
                        .child(s.label.clone());
                    crate::controls::on_activate(chip, cx, move |_, _, cx| {
                        cx.emit(AskEvent::OpenSource {
                            turn: index,
                            number,
                        })
                    })
                }))
        });

        let problem = match &turn.phase {
            AskPhase::Failed(p) => {
                let weak = cx.entity().downgrade();
                Some(ai_problem_card(
                    &format!("ask-{index}"),
                    p,
                    AiProblemActions {
                        open_settings: Some(emit_action(&weak, AskEvent::OpenSettings)),
                        retry: Some(emit_action(&weak, AskEvent::Retry)),
                        other_model: Some(emit_action(&weak, AskEvent::OpenSettings)),
                        check_key: Some(emit_action(&weak, AskEvent::OpenSettings)),
                    },
                    cx,
                ))
            }
            _ => None,
        };

        let assistant = div()
            .flex()
            .gap(metrics::SPACE_5)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(metrics::LAYOUT_AVATAR_MD)
                    .rounded(metrics::radius_md())
                    .bg(tokens.signal_soft)
                    .child(
                        Icon::new(IconName::Zap)
                            .size(metrics::ICON_SIZE_SM)
                            .color(tokens.signal_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .max_w(metrics::LAYOUT_ASK_COLUMN)
                    .gap(metrics::SPACE_5)
                    .children(trace)
                    .children(answer_text)
                    .children(phase_note)
                    .children(sources)
                    .children(problem),
            );
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_6)
            .child(question)
            .child(assistant)
    }

    fn composer(&self, colors: &ThemeColors, cx: &mut Context<Self>) -> Div {
        let l = i18n::gpui::localizer(cx);
        let tokens = parla_tokens(cx.theme());
        let empty = self.input.read(cx).text().trim().is_empty();
        let action = if self.state.running {
            crate::controls::on_activate(
                compact(button(
                    "ask-stop",
                    t!(l, "ask-stop").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    colors,
                ))
                .debug_selector(|| "ask-stop".to_owned()),
                cx,
                |_, _, cx| cx.emit(AskEvent::Cancel),
            )
        } else {
            crate::controls::on_activate(
                compact(button(
                    "ask-send",
                    t!(l, "ask-send").into_owned(),
                    ButtonKind::Primary,
                    !empty,
                    colors,
                ))
                .debug_selector(|| "ask-send".to_owned()),
                cx,
                |v, _, cx| v.submit(cx),
            )
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(metrics::SPACE_3)
            .px(metrics::SPACE_9)
            .pt(metrics::SPACE_4)
            .pb(metrics::SPACE_6)
            .child(
                div()
                    .debug_selector(|| "ask-box".to_owned())
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .pl(metrics::SPACE_6)
                    .pr(metrics::SPACE_4)
                    .py(metrics::SPACE_4)
                    .rounded(metrics::radius_lg())
                    .border(metrics::border_width_hairline())
                    .border_color(tokens.border_control)
                    .bg(colors.surface_background)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::font_size_md())
                            .child(self.input.clone()),
                    )
                    .child(action),
            )
            .child(
                div()
                    .text_size(metrics::font_size_2xs())
                    .text_color(colors.text_muted)
                    .child(t!(l, "ask-writes-note").into_owned()),
            )
    }
}

/// One row of the tool call trace: the tool, its arguments, what came back,
/// and whether it reads or writes. A write waiting for the user's yes has a
/// warning border.
fn trace_row(r: &AskTraceRow, colors: &ThemeColors, cx: &App) -> Div {
    let l = i18n::gpui::localizer(cx);
    let theme = cx.theme();
    let status = *theme.status();
    let tokens = parla_tokens(theme);
    let waiting = r.write == Some(AskWrite::Waiting);
    let (tag, tag_fg, tag_bg) = if r.write.is_some() {
        (
            t!(l, "ask-trace-write"),
            status.warning,
            tokens.warning_soft,
        )
    } else {
        (t!(l, "ask-trace-read"), status.info, status.info_soft)
    };
    div()
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_3)
        .rounded(metrics::radius_md())
        .border(metrics::border_width_hairline())
        .border_color(if waiting {
            status.warning
        } else {
            colors.border
        })
        .bg(colors.surface_background)
        .text_size(metrics::font_size_xs())
        .text_color(colors.text_muted)
        .child(
            div()
                .flex_none()
                .font_family(crate::live_settings::code_font(cx))
                .font_weight(metrics::font_weight_medium())
                .text_color(colors.text)
                .child(r.name.clone()),
        )
        .child(div().flex_1().min_w_0().truncate().child(r.args.clone()))
        .child(
            div()
                .flex_none()
                .when(!r.ok, |d| d.text_color(status.error))
                .when(waiting, |d| d.text_color(colors.text))
                .child(r.result.clone()),
        )
        .child(
            div()
                .flex_none()
                .px(metrics::SPACE_2)
                .rounded(metrics::radius_xs())
                .bg(tag_bg)
                .text_color(tag_fg)
                .text_size(metrics::font_size_3xs())
                .font_weight(metrics::font_weight_semibold())
                .child(tag.into_owned()),
        )
}

fn emit_app(weak: &WeakEntity<AskView>, ev: AskEvent) -> impl Fn(&mut Window, &mut App) + 'static {
    let weak = weak.clone();
    move |_, cx| {
        let ev = ev.clone();
        let _ = weak.update(cx, |_, cx| cx.emit(ev));
    }
}

fn emit_action(weak: &WeakEntity<AskView>, ev: AskEvent) -> AiAction {
    std::rc::Rc::new(emit_app(weak, ev))
}

impl Focusable for AskView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl Render for AskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = *cx.theme().colors();
        let l = i18n::gpui::localizer(cx);
        let history = self.history(&colors, cx);
        let header = self.header(&colors, cx);

        let body: Stateful<Div> = if let Some(p) = &self.state.blocked {
            let weak = cx.entity().downgrade();
            div()
                .id("ask-body")
                .flex_1()
                .min_h_0()
                .p(metrics::SPACE_9)
                .child(ai_problem_card(
                    "ask-blocked",
                    p,
                    AiProblemActions {
                        open_settings: Some(emit_action(&weak, AskEvent::OpenSettings)),
                        retry: None,
                        other_model: Some(emit_action(&weak, AskEvent::OpenSettings)),
                        check_key: Some(emit_action(&weak, AskEvent::OpenSettings)),
                    },
                    cx,
                ))
        } else if let Some(p) = &self.state.indexing {
            let weak = cx.entity().downgrade();
            div()
                .id("ask-body")
                .flex_1()
                .min_h_0()
                .p(metrics::SPACE_9)
                .child(crate::index_progress::index_progress_card(
                    "ask-indexing",
                    p,
                    std::rc::Rc::new(emit_app(&weak, AskEvent::PauseIndexing(!p.paused))),
                    std::rc::Rc::new(emit_app(&weak, AskEvent::AskAnyway)),
                    cx,
                ))
        } else if self.state.turns.is_empty() {
            div()
                .id("ask-body")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .items_center()
                .justify_center()
                .gap(metrics::SPACE_3)
                .p(metrics::SPACE_9)
                .child(
                    div()
                        .text_size(metrics::font_size_xl())
                        .font_weight(metrics::font_weight_semibold())
                        .child(t!(l, "ask-empty-title").into_owned()),
                )
                .child(
                    div()
                        .max_w(metrics::LAYOUT_DIALOG_SM)
                        .text_center()
                        .text_size(metrics::font_size_sm())
                        .text_color(colors.text_muted)
                        .child(t!(l, "ask-empty-body").into_owned()),
                )
        } else {
            let turns: Vec<Div> = self
                .state
                .turns
                .iter()
                .enumerate()
                .map(|(i, t)| self.turn(i, t, &colors, cx))
                .collect();
            div()
                .id("ask-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(metrics::SPACE_8)
                        .px(metrics::SPACE_9)
                        .py(metrics::SPACE_7)
                        .children(turns),
                )
        };

        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(header)
            .child(body)
            .when(
                self.state.blocked.is_none() && self.state.indexing.is_none(),
                |d| d.child(self.composer(&colors, cx)),
            );

        div()
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .size_full()
            .bg(colors.background)
            .text_color(colors.text)
            .child(history)
            .child(main)
    }
}

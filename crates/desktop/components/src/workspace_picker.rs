//! The native workspace list shown after a sign-in that found several
//! workspaces: one row per workspace, a tick per workspace to add, and the
//! per-row progress while they are added. Provider-neutral: a provider maps
//! its own workspace data into [`WorkspaceChoice`] and supplies a
//! [`WorkspaceAdder`] for the selected ids.

use std::cell::RefCell;
use std::rc::Rc;

use crate::truncate::Ellipsize as _;
use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use futures::stream::{Stream, StreamExt as _};
use gpui::{
    Context, EventEmitter, FocusHandle, IntoElement, KeyDownEvent, Render, Task, Window, div,
    prelude::*,
};
use settings::WorkspaceKey;
use themes::{ActiveTheme, metrics};

use crate::badge::{workspace_badge_dimmed_sized, workspace_badge_sized};
use crate::controls::{ButtonKind, button_frame, check_box, error_banner, on_activate};
use crate::icon::{Icon, IconName};
use crate::sign_in::{Candidate, SignInError, SignInText};
pub use sign_in_api::{
    AddState, AddStep, RefreshOutcome, RefreshStep, WorkspaceAdder, WorkspaceChoice,
};

pub use sign_in_api::picker::{Phase, PickerRow, WorkspacePickerModel};

/// What the picker reports to its host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkspacePickerEvent {
    /// These workspaces were added (at least one).
    Added(Vec<WorkspaceKey>),
    Cancelled,
}

/// The steps of a run, shared by the task that applies them and the list, which
/// takes the last ones when it ends.
struct Steps<T>(Rc<RefCell<UnboundedReceiver<T>>>);

impl<T: 'static> Steps<T> {
    fn new(rx: UnboundedReceiver<T>) -> Self {
        Self(Rc::new(RefCell::new(rx)))
    }

    fn stream(&self) -> impl Stream<Item = T> + Unpin + use<T> {
        let rx = self.0.clone();
        futures::stream::poll_fn(move |cx| rx.borrow_mut().poll_next_unpin(cx))
    }

    fn stop(&self) -> Vec<T> {
        sign_in_api::stop_steps(&mut self.0.borrow_mut())
    }
}

/// The list view. It owns the model and the add task, so the host only has to
/// place it and listen for [`WorkspacePickerEvent`].
pub struct WorkspacePicker {
    model: WorkspacePickerModel,
    adder: Rc<dyn WorkspaceAdder>,
    running: Option<Task<()>>,
    refresh_running: Option<Task<()>>,
    /// The provider's background refresh; dropping it stops the refresh.
    refresh_work: Option<Task<()>>,
    pending_refresh: Option<Vec<String>>,
    refresh_steps: Option<Steps<RefreshStep>>,
    add_steps: Option<Steps<AddStep>>,
    error: Option<SignInText>,
    /// Added workspaces held back while failed rows stay visible; reported on
    /// Close.
    pending: Option<Vec<WorkspaceKey>>,
    /// Already-added workspaces refreshed by this sign-in, or signed in again by
    /// the add; always reported.
    refreshed: Vec<WorkspaceKey>,
    /// The workspace the user is signing in to again: once it is refreshed and
    /// the background refresh ended, the list closes by itself.
    reauth: Option<WorkspaceKey>,
    /// Receives Escape; focused on the first render.
    focus: FocusHandle,
    focus_pending: bool,
}

impl EventEmitter<WorkspacePickerEvent> for WorkspacePicker {}

impl WorkspacePicker {
    pub fn new(
        model: WorkspacePickerModel,
        adder: Rc<dyn WorkspaceAdder>,
        refreshed: Vec<WorkspaceKey>,
        refresh_ids: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            model,
            adder,
            running: None,
            refresh_running: None,
            refresh_work: None,
            pending_refresh: (!refresh_ids.is_empty()).then_some(refresh_ids),
            refresh_steps: None,
            add_steps: None,
            error: None,
            pending: None,
            refreshed,
            reauth: None,
            focus: cx.focus_handle(),
            focus_pending: true,
        }
    }

    /// The list belongs to a sign-in again to `key`: nothing has to be chosen,
    /// so it closes when that workspace is refreshed.
    pub fn for_reauth(mut self, key: Option<WorkspaceKey>) -> Self {
        self.reauth = key;
        self
    }

    /// Every workspace saved so far (refreshed, or added and held back by a
    /// partial add), for a host that ends the list without an event. It ends
    /// the list's work like [`cancel`](Self::cancel).
    pub fn saved(&mut self) -> Vec<WorkspaceKey> {
        self.stop();
        self.with_refreshed(self.pending.clone().unwrap_or_default())
    }

    /// Ends the refresh and the add. Steps already reported count, and no more
    /// are taken: what the provider stores from now on is undone (the rule of
    /// [`WorkspaceAdder`]).
    fn stop(&mut self) {
        let refresh = self.refresh_steps.take().map(|s| s.stop());
        for step in refresh.unwrap_or_default() {
            self.apply_refresh(step);
        }
        let add = self.add_steps.take().map(|s| s.stop());
        for step in add.unwrap_or_default() {
            self.apply_add(step);
        }
        self.running = None;
        self.refresh_running = None;
        self.refresh_work = None;
    }

    fn ensure_refresh_started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ids) = self.pending_refresh.take() else {
            return;
        };
        let (tx, rx) = unbounded();
        let work = {
            let host = sign_in_api::GpuiHost::new(window, cx);
            self.adder.refresh(ids, tx, &host)
        };
        let steps = Steps::new(rx);
        let mut rx = steps.stream();
        self.refresh_steps = Some(steps);
        self.refresh_work = Some(cx.spawn(async move |_, _| work.await));
        self.refresh_running = Some(cx.spawn(async move |this, cx| {
            while let Some(step) = rx.next().await {
                this.update(cx, |this, cx| this.refresh_progress(step, cx))
                    .ok();
            }
            this.update(cx, |this, cx| this.refresh_ended(cx)).ok();
        }));
    }

    fn refresh_progress(&mut self, step: RefreshStep, cx: &mut Context<Self>) {
        self.apply_refresh(step);
        cx.notify();
    }

    fn apply_refresh(&mut self, step: RefreshStep) {
        match step.outcome {
            RefreshOutcome::Updated(key) => {
                self.model.refresh_updated(&step.id);
                self.add_refreshed(key);
            }
            RefreshOutcome::NeedsUser => self.model.refresh_needs_user(&step.id),
            RefreshOutcome::Failed => self.model.refresh_failed(&step.id),
        }
    }

    fn add_refreshed(&mut self, key: WorkspaceKey) {
        if !self.refreshed.contains(&key) {
            self.refreshed.push(key);
        }
    }

    /// The background refresh is over. A sign-in again that got its workspace
    /// back is done, unless the user started adding others meanwhile.
    fn refresh_ended(&mut self, cx: &mut Context<Self>) {
        let done = self
            .reauth
            .as_ref()
            .is_some_and(|key| self.refreshed.contains(key));
        if done && self.running.is_none() && self.pending.is_none() {
            cx.emit(WorkspacePickerEvent::Added(self.refreshed.clone()));
        }
    }

    pub fn model(&self) -> &WorkspacePickerModel {
        &self.model
    }

    pub fn error(&self) -> Option<&SignInText> {
        self.error.as_ref()
    }

    /// Ticks or unticks a row while choosing. Added workspaces do nothing.
    pub fn choose(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.model.phase() != Phase::Choosing {
            return;
        }
        self.model.toggle(id);
        cx.notify();
    }

    /// Adds the ticked workspaces. Does nothing with none ticked or while a
    /// run is in flight.
    pub fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.running.is_some() {
            return;
        }
        let ids = self.model.begin_add();
        if ids.is_empty() {
            cx.notify();
            return;
        }
        self.error = None;
        let (tx, rx) = unbounded();
        let work = {
            let host = sign_in_api::GpuiHost::new(window, cx);
            self.adder.add(ids, tx, &host)
        };
        let steps = Steps::new(rx);
        let rx = steps.stream();
        self.add_steps = Some(steps);
        let task = cx.spawn(async move |_, _| work.await);
        self.running = Some(crate::pump::pump(
            task,
            rx,
            cx,
            |this, step, cx| this.progress(step, cx),
            |this, result, cx| this.finished(result, cx),
        ));
        cx.notify();
    }

    /// Skips the workspace that waits for the user and goes on.
    pub fn skip(&mut self, cx: &mut Context<Self>) {
        if self.model.skip_waiting() {
            self.adder.skip();
        }
        cx.notify();
    }

    /// Closes the list after a partial success and reports what was added.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(keys) = self.pending.take() {
            self.stop();
            cx.emit(WorkspacePickerEvent::Added(self.with_refreshed(keys)));
        }
        cx.notify();
    }

    /// Refreshed workspaces first, so the newly added one opens last. Each is
    /// there once.
    fn with_refreshed(&self, keys: Vec<WorkspaceKey>) -> Vec<WorkspaceKey> {
        let mut all = self.refreshed.clone();
        all.retain(|k| !keys.contains(k));
        all.extend(keys);
        all
    }

    /// Leaves the list. The workspaces refreshed so far are reported, also one
    /// refreshed a moment ago; a save still running does not count, so the
    /// provider stores nothing or puts the old sign-in back.
    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.model.skip_waiting() {
            self.adder.skip();
        }
        self.stop();
        if self.refreshed.is_empty() {
            cx.emit(WorkspacePickerEvent::Cancelled);
        } else {
            // The sign-in ends, but the refreshed workspaces still restart.
            cx.emit(WorkspacePickerEvent::Added(self.refreshed.clone()));
        }
        cx.notify();
    }

    fn progress(&mut self, step: AddStep, cx: &mut Context<Self>) {
        self.apply_add(step);
        cx.notify();
    }

    fn apply_add(&mut self, step: AddStep) {
        self.model.progress(&step.id, step.state);
        // A workspace already in the app was signed in again: a cancel reports
        // it like a refreshed one, so its session restarts.
        let mut rows = self.model.workspaces().iter();
        let known = rows.any(|w| w.id == step.id && w.added);
        if let Some(key) = step.saved.filter(|_| known) {
            self.add_refreshed(key);
        }
    }

    fn finished(&mut self, result: Result<Vec<Candidate>, SignInError>, cx: &mut Context<Self>) {
        self.running = None;
        self.add_steps = None;
        match result {
            Ok(candidates) => {
                let keys: Vec<WorkspaceKey> = candidates
                    .into_iter()
                    .filter(|c| c.ready)
                    .map(|c| c.key)
                    .collect();
                let ids: Vec<String> = keys.iter().map(|k| k.id.0.to_string()).collect();
                self.model.finish_add(&ids);
                if keys.is_empty() {
                    self.error = Some(
                        sign_in_api::picker::nothing_added_text(&i18n::gpui::localizer(cx)).into(),
                    );
                } else if self.model.has_unfinished() {
                    // Keep the failed rows in view; Close reports the rest.
                    self.pending = Some(keys);
                } else {
                    self.stop();
                    cx.emit(WorkspacePickerEvent::Added(self.with_refreshed(keys)));
                }
            }
            Err(e) => {
                self.model.finish_add(&[]);
                self.error = Some(match e {
                    SignInError::Failed(text) => text,
                    SignInError::SwitchTo { reason, .. } => reason,
                });
            }
        }
        cx.notify();
    }
}

fn chip(label: String, colors: &themes::ThemeColors) -> impl IntoElement {
    div()
        .px(themes::metrics::SPACE_4)
        .py(themes::metrics::SPACE_1)
        .rounded_full()
        .border_1()
        .border_color(colors.border)
        .text_color(colors.text_muted)
        .text_size(themes::metrics::font_size_xs())
        .child(label)
}

impl Render for WorkspacePicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.ensure_refresh_started(window, cx);
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus, cx);
        }
        let colors = *cx.theme().colors();
        let error_colour = cx.theme().status().error;
        let loc = i18n::gpui::localizer(cx);
        let adding = self.model.phase() == Phase::Adding;
        let selected = self.model.selected_ids().len();

        let mut rows = Vec::new();
        for w in self.model.workspaces() {
            let id = w.id.clone();
            let id2 = id.clone();
            let ticked = self.model.is_selected(&id);
            let state = self.model.state(&id).unwrap_or_default();
            let selectable = self.model.selectable(&id);
            let mut marks = Vec::new();
            if w.sso {
                marks.push(
                    chip(
                        sign_in_api::picker::text(&loc, "signin-picker-sso"),
                        &colors,
                    )
                    .into_any_element(),
                );
            }
            if w.two_factor {
                marks.push(
                    chip(
                        sign_in_api::picker::text(&loc, "signin-picker-2fa"),
                        &colors,
                    )
                    .into_any_element(),
                );
            }
            if w.signed_out {
                marks.push(
                    chip(
                        sign_in_api::picker::text(&loc, "signin-picker-signed-out"),
                        &colors,
                    )
                    .into_any_element(),
                );
            }
            let status = self.model.row_status(&id, &loc);
            // An added workspace is dimmed, but its status text stays at full
            // contrast. Dim each colour, not the row: GPUI Fast multiplies
            // element opacity into every paint, so the badge's initials faded
            // over the already-faded fill (main faded the badge as one image
            // and kept the initials white on the pale fill).
            const DIM: f32 = 0.62;
            let dimmed = w.added && !w.needs_sign_in;
            let alpha = if dimmed { DIM } else { 1.0 };
            let tokens = themes::parla_tokens(cx.theme());
            let control_border = tokens.border_control;
            let ground = colors.surface_background;
            let mut row = div()
                .id(gpui::SharedString::from(format!("workspace-picker-{id}")))
                .debug_selector({
                    let id = id.clone();
                    move || format!("workspace-picker-row-{id}")
                })
                .flex()
                .items_center()
                .gap(metrics::LAYOUT_INLINE_GAP)
                .px(metrics::SPACE_6)
                .py(metrics::LAYOUT_COMPACT_PAD)
                .rounded(metrics::RADIUS_LG)
                .border_1()
                .border_color(if ticked {
                    colors.element_background
                } else {
                    colors.border
                })
                .bg(ground)
                .when(ticked, |d| {
                    // The selected row's soft accent halo (board .wsrow.on).
                    d.shadow(vec![gpui::BoxShadow {
                        color: colors.accent_soft,
                        offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
                        blur_radius: gpui::px(0.0),
                        spread_radius: metrics::LAYOUT_SELECTION_HALO,
                        inset: false,
                    }])
                })
                .when(selectable && !adding, |d| d.cursor_pointer())
                .tab_stop(true)
                .focusable()
                .focus_visible(crate::controls::focus_style(&colors))
                .child(
                    check_box(ticked, &colors, control_border)
                        .when(dimmed, |d| {
                            let fill = if ticked {
                                colors.element_background
                            } else {
                                colors.surface_background
                            };
                            // A ticked box's border is its fill: drop it, so
                            // the dimmed fill is not outlined. The tick keeps
                            // its own colour, close to main's (the row ground
                            // sits behind it in both themes).
                            d.bg(themes::color::faded(fill, ground, DIM))
                                .border_color(if ticked {
                                    gpui::transparent_black()
                                } else {
                                    themes::color::faded(control_border, ground, DIM)
                                })
                        })
                        .into_any_element(),
                )
                .child(div().flex_none().child(if dimmed {
                    workspace_badge_dimmed_sized(
                        &w.name,
                        w.icon.clone(),
                        metrics::LAYOUT_WORKSPACE_LOGO,
                        metrics::RADIUS_LG,
                        DIM,
                        ground,
                    )
                } else {
                    workspace_badge_sized(
                        &w.name,
                        w.icon.clone(),
                        metrics::LAYOUT_WORKSPACE_LOGO,
                        metrics::RADIUS_LG,
                    )
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("workspace-picker-name-{id}")
                                })
                                .text_size(metrics::font_size_lg())
                                .font_weight(metrics::font_weight_semibold())
                                .text_color(colors.text.opacity(alpha))
                                .ellipsize()
                                .child(w.name.clone()),
                        )
                        .child(
                            // Board `.t-xs .t-subtle`: "host · members"; the
                            // member count needs a per-workspace fetch the
                            // picker does not make (see the deviations table).
                            div()
                                .text_size(metrics::font_size_xs())
                                .text_color(tokens.text_subtle.opacity(alpha))
                                .ellipsize()
                                .child(w.domain.clone()),
                        ),
                )
                .children(marks);
            if let Some(status) = status {
                let error = state == AddState::Failed || (!adding && w.update_error);
                row = row.child(
                    div()
                        .text_size(metrics::font_size_xs())
                        .text_color(if error {
                            error_colour
                        } else {
                            colors.text_muted
                        })
                        .child(status),
                );
            }
            if dimmed {
                let success = cx.theme().status().success;
                row = row.child(
                    div()
                        .debug_selector(|| "workspace-picker-added-chip".into())
                        .flex()
                        .flex_none()
                        .items_center()
                        // Board `.chip` in success-soft: 26px high, 10px
                        // sides, 6px between the check and the label.
                        .gap(metrics::SPACE_3)
                        .px(metrics::LAYOUT_TIGHT_GAP)
                        .py(metrics::SPACE_2)
                        .rounded_full()
                        .bg(themes::color::faded(tokens.success_soft, ground, DIM))
                        .text_color(themes::color::faded(success, ground, DIM))
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_medium())
                        .child(
                            Icon::new(IconName::Check)
                                .size(metrics::ICON_SIZE_SM)
                                .color(themes::color::faded(success, ground, DIM)),
                        )
                        .child(sign_in_api::picker::added_text(&loc)),
                );
            }
            rows.push(on_activate(row, cx, move |this, _, cx| {
                this.choose(&id2, cx)
            }));
        }

        // A button with an optional arrow, its own id and debug selector.
        let arrow = |id: &'static str,
                     label: String,
                     kind: ButtonKind,
                     enabled: bool,
                     glyph: Option<(IconName, bool)>|
         -> gpui::Stateful<gpui::Div> {
            let colour = match kind {
                ButtonKind::Primary => colors.text_on_accent,
                ButtonKind::Secondary => colors.text,
            };
            // Board `.btn`: 8px between the label and its arrow; a leading
            // arrow is 15px, a trailing one 16px.
            let frame = button_frame(
                gpui::SharedString::from(format!("workspace-picker-{id}")),
                kind,
                enabled,
                &colors,
            )
            .debug_selector(move || format!("workspace-picker-{id}"))
            .gap(metrics::SPACE_4)
            .aria_label(label.clone());
            match glyph {
                Some((icon, true)) => frame
                    .child(Icon::new(icon).size(metrics::ICON_SIZE_BASE).color(colour))
                    .child(label),
                Some((icon, false)) => frame
                    .child(label)
                    .child(Icon::new(icon).size(metrics::ICON_SIZE_MD).color(colour)),
                None => frame.child(label),
            }
        };

        if let Some(name) = self.model.needs_user() {
            // The sign-in page covers everything below this strip.
            return div()
                .debug_selector(|| "workspace-picker-needs-user".into())
                .flex()
                .flex_col()
                .size_full()
                .bg(colors.background)
                .text_color(colors.text)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_3()
                        .h(crate::sign_in::OVERLAY_TOP)
                        .child(
                            div().flex_1().child(
                                t!(cx, "workspace-picker-needs-you", name = name.to_string())
                                    .into_owned(),
                            ),
                        )
                        .child(on_activate(
                            arrow(
                                "skip",
                                sign_in_api::picker::skip_label(&loc),
                                ButtonKind::Secondary,
                                true,
                                None,
                            ),
                            cx,
                            |this, _, cx| this.skip(cx),
                        ))
                        .child(on_activate(
                            arrow(
                                "cancel",
                                sign_in_api::picker::cancel_label(&loc),
                                ButtonKind::Secondary,
                                true,
                                None,
                            ),
                            cx,
                            |this, _, cx| this.cancel(cx),
                        )),
                )
                .into_any_element();
        }
        let closing = self.pending.is_some();
        let (hover, text) = (colors.element_hover, colors.text);
        let add_label = self.model.confirm_label(&loc);
        // Board footer: Back, "Use another account" as a link, then the count
        // and the primary Add with a trailing arrow at the right. When a
        // translation or a narrow window leaves no room for one row, Add goes
        // alone on top at full width: `wrap_reverse` puts the wrapped item
        // above, and the left group's far larger grow factor leaves Add at its
        // own width while the two share a line.
        const LEFT_GROW: f32 = 10_000.0;
        let mut footer = div()
            .flex()
            .flex_wrap_reverse()
            .items_center()
            .justify_end()
            .gap(metrics::SPACE_4)
            .mt(metrics::SPACE_2);
        if closing {
            footer = footer.child(on_activate(
                arrow(
                    "close",
                    sign_in_api::picker::close_label(&loc),
                    ButtonKind::Primary,
                    true,
                    None,
                ),
                cx,
                |this, _, cx| this.close(cx),
            ));
        } else {
            let left = div()
                .flex()
                .items_center()
                .flex_grow(LEFT_GROW)
                .min_w_0()
                .gap(metrics::SPACE_4)
                .child(on_activate(
                    arrow(
                        "back",
                        t!(cx, "workspace-picker-back").into_owned(),
                        ButtonKind::Secondary,
                        true,
                        Some((IconName::ArrowLeft, true)),
                    ),
                    cx,
                    |this, _, cx| this.cancel(cx),
                ))
                .child(on_activate(
                    // The provider window is hidden once it lists the
                    // workspaces: either way out restarts the sign-in.
                    arrow(
                        "another-account",
                        t!(cx, "workspace-picker-another-account").into_owned(),
                        ButtonKind::Secondary,
                        true,
                        None,
                    )
                    // A link: no border, fill or button padding, muted
                    // label; the hover fill and full-strength label. It alone
                    // gives way (ellipsis) if the row is still too narrow.
                    .ellipsize()
                    .px(metrics::SPACE_1)
                    .text_size(metrics::font_size_sm())
                    .border_color(gpui::transparent_black())
                    .bg(gpui::transparent_black())
                    .text_color(colors.text_muted)
                    .hover(move |d| d.bg(hover).text_color(text)),
                    cx,
                    |this, _, cx| this.cancel(cx),
                ))
                .child(
                    div()
                        .debug_selector(|| "workspace-picker-selected".into())
                        .ml_auto()
                        .flex_none()
                        .text_size(metrics::font_size_xs())
                        .text_color(themes::parla_tokens(cx.theme()).text_subtle)
                        .child(t!(cx, "workspace-picker-selected", count = selected).into_owned()),
                );
            footer = footer.child(left);
            if selected > 0 {
                footer = footer.child(
                    on_activate(
                        arrow(
                            "add",
                            add_label,
                            ButtonKind::Primary,
                            !adding,
                            Some((IconName::ArrowRight, false)),
                        ),
                        cx,
                        |this, window, cx| this.add(window, cx),
                    )
                    .flex_grow(1.0),
                );
            }
        }

        let mut col = div()
            .key_context("WorkspacePicker")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                let m = &k.modifiers;
                if m.platform || m.control || m.alt {
                    return;
                }
                match k.key.as_str() {
                    // After a partial add Close is the only way out: Escape must
                    // not drop the workspaces that were added.
                    "escape" if this.pending.is_some() => this.close(cx),
                    "escape" => this.cancel(cx),
                    "tab" if m.shift => window.focus_prev(cx),
                    "tab" => window.focus_next(cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .flex()
            .flex_col()
            .w_full()
            .gap(metrics::SPACE_7)
            .p(metrics::SPACE_9)
            // Board WorkspacePicker: top-aligned, 40px from the top.
            .pt(metrics::SPACE_10)
            .max_w(metrics::LAYOUT_SIGN_IN_CONTENT_MAX)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_3)
                    .child(
                        div()
                            .text_size(metrics::font_size_3xl())
                            .font_weight(metrics::font_weight_bold())
                            .child(sign_in_api::picker::text(
                                &i18n::gpui::localizer(cx),
                                "signin-picker-title",
                            )),
                    )
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .text_color(colors.text_muted)
                            .child(
                                t!(
                                    cx,
                                    "workspace-picker-subtitle",
                                    total = self.model.workspaces().len()
                                )
                                .into_owned(),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::LAYOUT_TIGHT_GAP)
                    .children(rows),
            );
        if let Some(e) = &self.error {
            col = col.child(error_banner(e.resolve(&loc), error_colour, &colors));
        }
        col = col.child(footer);

        // Scrolls when many workspaces make the card taller than the window;
        // the column sits 40px below the header and grows downwards.
        div()
            .id("workspace-picker-scroll")
            .debug_selector(|| "workspace-picker".into())
            .flex()
            .flex_col()
            .size_full()
            .items_center()
            .overflow_y_scroll()
            .bg(colors.background)
            .text_color(colors.text)
            .child(col.flex_none())
            .into_any_element()
    }
}

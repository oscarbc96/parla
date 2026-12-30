//! The toast stack (board States, "Toast stack"): short messages at the bottom
//! right of the conversation pane, above the composer, growing upward, each
//! with optional actions (View scheduled, Undo) and a close button. Bounded: at most [`MAX_VISIBLE_TOASTS`] show, up to
//! [`MAX_QUEUED_TOASTS`] more wait. Each shown toast owns one timer that ends
//! with it and is dropped while the pointer or the keyboard focus is on the
//! toast; nothing runs while the stack is empty. Every window that hosts a
//! stack draws its own, and a toast shows in the window that pushed it.
//!
//! Motion: a toast slides up as it enters and drops as it leaves
//! ([`crate::motion::presence`]), and the others glide to their new place.
//! Under [`crate::motion::still`] all of it happens at once. A dismissed toast
//! is gone for the app at once; only its picture stays until it has left.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Element, ElementId, Entity, FocusHandle, Global,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels, Render, SharedString,
    Subscription, Task, Window, WindowId, div, point, prelude::*,
};
use gpui_base::motion::{PresenceSample, Transition, transition};
use themes::{ActiveTheme, metrics};

use crate::controls;
use crate::icon::{Icon, IconName};

/// Toasts on screen at once.
pub const MAX_VISIBLE_TOASTS: usize = 4;
/// Toasts waiting for a free slot; past this the oldest waiting one is dropped.
pub const MAX_QUEUED_TOASTS: usize = 8;
/// How long a success or info toast stays.
pub const TOAST_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an error toast stays (long enough to read and act on).
pub const TOAST_ERROR_TIMEOUT: Duration = Duration::from_secs(10);
/// The least a toast with an action stays, whatever its timeout: time to reach it.
pub const TOAST_ACTION_MIN: Duration = Duration::from_secs(10);

/// What a toast reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Info,
    Error,
    /// An update waiting for its restart: the download icon in the signal
    /// colour and an optional progress bar.
    Update,
}

/// Identifies a toast, for [`ToastStack::dismiss`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToastId(u64);

type ActionFn = Rc<dyn Fn(&mut App)>;

/// One button of a toast.
#[derive(Clone)]
struct Action {
    label: SharedString,
    run: ActionFn,
    /// The element's debug selector, when the caller names it.
    selector: Option<&'static str>,
    /// Filled, not link-style.
    primary: bool,
    /// Running it leaves the toast up: the owner of the state removes it.
    sticky: bool,
}

/// A toast to show. Text is already localised by the caller.
#[derive(Clone)]
pub struct Toast {
    kind: ToastKind,
    title: SharedString,
    detail: Option<SharedString>,
    /// The buttons, in order.
    actions: Vec<Action>,
    /// Replaces the kind's icon (a copied link shows `Link`).
    icon: Option<IconName>,
    timeout: Option<Duration>,
    /// 0 to 1, drawn under the detail as a progress bar.
    progress: Option<f32>,
    /// Pushing a toast with the key of one already there replaces it.
    key: Option<SharedString>,
    persistent: bool,
    /// The toast's debug selector, when the caller names it.
    selector: Option<&'static str>,
    closable: bool,
    /// Runs when the close button is pressed (not on a timeout).
    on_close: Option<ActionFn>,
    close_selector: Option<&'static str>,
    progress_selector: Option<&'static str>,
}

impl Toast {
    pub fn new(kind: ToastKind, title: impl Into<SharedString>) -> Self {
        Self {
            kind,
            title: title.into(),
            detail: None,
            actions: Vec::new(),
            icon: None,
            timeout: None,
            progress: None,
            key: None,
            persistent: false,
            selector: None,
            closable: true,
            on_close: None,
            close_selector: None,
            progress_selector: None,
        }
    }

    /// Names what the toast is about: a second push with the same key replaces
    /// the first instead of stacking.
    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// No timer: it stays until closed or removed.
    pub fn persistent(mut self) -> Self {
        self.persistent = true;
        self
    }

    /// Names the toast's element for tests.
    pub fn selector(mut self, selector: &'static str) -> Self {
        self.selector = Some(selector);
        self
    }

    /// Drops the close button (a step that cannot be left).
    pub fn unclosable(mut self) -> Self {
        self.closable = false;
        self
    }

    /// Runs `run` when the close button (named `selector`) is pressed.
    pub fn on_close(mut self, selector: &'static str, run: impl Fn(&mut App) + 'static) -> Self {
        self.close_selector = Some(selector);
        self.on_close = Some(Rc::new(run));
        self
    }

    /// A second, muted line under the title.
    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// A link-style button (such as Undo), after any added before. Running one
    /// dismisses the toast.
    pub fn action(
        mut self,
        label: impl Into<SharedString>,
        run: impl Fn(&mut App) + 'static,
    ) -> Self {
        self.actions.push(Action {
            label: label.into(),
            run: Rc::new(run),
            selector: None,
            primary: false,
            sticky: false,
        });
        self
    }

    /// A button named `selector` that leaves the toast up: whatever it changes
    /// replaces or removes the toast.
    pub fn sticky_action(
        mut self,
        selector: &'static str,
        label: impl Into<SharedString>,
        run: impl Fn(&mut App) + 'static,
    ) -> Self {
        self.actions.push(Action {
            label: label.into(),
            run: Rc::new(run),
            selector: Some(selector),
            primary: false,
            sticky: true,
        });
        self
    }

    /// Like [`Self::sticky_action`], filled: the toast's main button.
    pub fn primary_action(
        mut self,
        selector: &'static str,
        label: impl Into<SharedString>,
        run: impl Fn(&mut App) + 'static,
    ) -> Self {
        self = self.sticky_action(selector, label, run);
        if let Some(a) = self.actions.last_mut() {
            a.primary = true;
        }
        self
    }

    /// Shows `icon` instead of the kind's own (its colour stays the kind's).
    pub fn icon(mut self, icon: IconName) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Overrides the default stay ([`TOAST_TIMEOUT`], longer for errors); a toast
    /// with an action stays at least [`TOAST_ACTION_MIN`].
    pub fn timeout(mut self, after: Duration) -> Self {
        self.timeout = Some(after);
        self
    }

    /// A progress bar under the detail, from 0 to 1 (clamped when drawn).
    pub fn progress(mut self, fraction: f32) -> Self {
        self.progress = Some(fraction.clamp(0.0, 1.0));
        self
    }

    /// Names the progress bar's element for tests.
    pub fn progress_selector(mut self, selector: &'static str) -> Self {
        self.progress_selector = Some(selector);
        self
    }

    fn stay(&self) -> Duration {
        let base = self.timeout.unwrap_or(match self.kind {
            ToastKind::Error => TOAST_ERROR_TIMEOUT,
            _ => TOAST_TIMEOUT,
        });
        if !self.actions.is_empty() {
            base.max(TOAST_ACTION_MIN)
        } else {
            base
        }
    }

    /// The same words and no action: pushing it again only restarts the timer.
    fn same_as(&self, other: &Toast) -> bool {
        self.kind == other.kind
            && self.title == other.title
            && self.detail == other.detail
            && self.progress == other.progress
            && self.icon == other.icon
            && self.actions.is_empty()
            && other.actions.is_empty()
            && self.key == other.key
    }
}

fn label_of(toast: &Toast) -> SharedString {
    match &toast.detail {
        Some(d) => format!("{}. {}", toast.title, d).into(),
        None => toast.title.clone(),
    }
}

/// A toast on screen.
pub struct Shown {
    pub id: ToastId,
    pub kind: ToastKind,
    pub title: SharedString,
    pub detail: Option<SharedString>,
    /// 0 to 1, drawn under the detail as a progress bar.
    pub progress: Option<f32>,
    /// The key it was pushed with, if any.
    pub key: Option<SharedString>,
    /// Title and detail as one accessible label, built once.
    label: SharedString,
    toast: Toast,
    /// Ends the toast when it fires; dropped (cancelled) with the toast and
    /// while it is held.
    timer: Option<Task<()>>,
    focus: FocusHandle,
    hovered: bool,
    focused: bool,
    subs: Vec<Subscription>,
    /// How far in it is (0 gone, 1 in place), sampled on each draw.
    presence: f32,
}

#[derive(Clone, Copy)]
enum Hold {
    Hover,
    Focus,
}

/// The stack: what shows, what waits.
pub struct ToastStack {
    shown: Vec<Shown>,
    /// Dismissed toasts still on their way out: drawn, nothing else.
    leaving: Vec<Shown>,
    waiting: VecDeque<(ToastId, Toast)>,
    next: u64,
    /// The close button's label; rebuilt after a language change.
    dismiss_label: Option<SharedString>,
    _locale: Subscription,
}

impl ToastStack {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let _locale = cx.observe_global::<i18n::gpui::I18n>(|this, _| this.dismiss_label = None);
        Self {
            shown: Vec::new(),
            leaving: Vec::new(),
            waiting: VecDeque::new(),
            next: 0,
            dismiss_label: None,
            _locale,
        }
    }

    /// Adds `toast`: shown now when there is room, else queued. Returns its id.
    pub fn push(&mut self, toast: Toast, cx: &mut Context<Self>) -> ToastId {
        if let Some(key) = toast.key.clone() {
            if let Some(i) = self.position_of(&key) {
                return self.replace(i, toast, cx);
            }
            if let Some(w) = self
                .waiting
                .iter_mut()
                .find(|(_, t)| t.key.as_ref() == Some(&key))
            {
                w.1 = toast;
                return w.0;
            }
        }
        if let Some(i) = self.shown.iter().position(|s| s.toast.same_as(&toast)) {
            let id = self.shown[i].id;
            if !(self.shown[i].hovered || self.shown[i].focused) {
                self.arm(i, cx);
            }
            return id;
        }
        if let Some((id, _)) = self.waiting.iter().find(|(_, t)| t.same_as(&toast)) {
            return *id;
        }
        let id = ToastId(self.next);
        self.next += 1;
        if self.shown.len() < MAX_VISIBLE_TOASTS {
            self.show(id, toast, cx);
        } else {
            if self.waiting.len() >= MAX_QUEUED_TOASTS {
                // Keep a toast the user can act on over a plain notice.
                let drop = self
                    .waiting
                    .iter()
                    .position(|(_, t)| t.actions.is_empty())
                    .unwrap_or(0);
                self.waiting.remove(drop);
            }
            self.waiting.push_back((id, toast));
        }
        cx.notify();
        id
    }

    fn position_of(&self, key: &str) -> Option<usize> {
        self.shown
            .iter()
            .position(|s| s.toast.key.as_ref().is_some_and(|k| k.as_ref() == key))
    }

    /// Whether a toast with `key` is shown or waiting.
    pub fn has_key(&self, key: &str) -> bool {
        self.position_of(key).is_some()
            || self
                .waiting
                .iter()
                .any(|(_, t)| t.key.as_ref().is_some_and(|k| k.as_ref() == key))
    }

    /// Puts `toast` where the one at `index` is, keeping its id and focus.
    fn replace(&mut self, index: usize, toast: Toast, cx: &mut Context<Self>) -> ToastId {
        let s = &mut self.shown[index];
        s.kind = toast.kind;
        s.title = toast.title.clone();
        s.detail = toast.detail.clone();
        s.progress = toast.progress;
        s.label = label_of(&toast);
        s.key = toast.key.clone();
        s.toast = toast;
        let id = s.id;
        if !(s.hovered || s.focused) {
            self.arm(index, cx);
        }
        cx.notify();
        id
    }

    /// Removes the toast with `key`, shown or waiting.
    pub fn dismiss_key(&mut self, key: &str, cx: &mut Context<Self>) {
        self.waiting
            .retain(|(_, t)| t.key.as_ref().is_none_or(|k| k.as_ref() != key));
        if let Some(i) = self.position_of(key) {
            let id = self.shown[i].id;
            self.dismiss(id, cx);
        }
    }

    /// Removes a toast (shown or waiting); the next waiting one takes the slot.
    pub fn dismiss(&mut self, id: ToastId, cx: &mut Context<Self>) {
        self.waiting.retain(|(w, _)| *w != id);
        if let Some(i) = self.shown.iter().position(|s| s.id == id) {
            let mut gone = self.shown.remove(i);
            if !crate::motion::still(cx) {
                gone.timer = None;
                if self.leaving.len() == MAX_VISIBLE_TOASTS {
                    self.leaving.remove(0);
                }
                self.leaving.push(gone);
            }
            if let Some((next, toast)) = self.waiting.pop_front() {
                self.show(next, toast, cx);
            }
            cx.notify();
        }
    }

    /// The toasts on screen, oldest first (the newest is lowest).
    pub fn visible(&self) -> &[Shown] {
        &self.shown
    }

    /// Whether toast `id` is still shown or waiting (not yet dismissed).
    pub fn contains(&self, id: ToastId) -> bool {
        self.shown.iter().any(|s| s.id == id) || self.waiting.iter().any(|(w, _)| *w == id)
    }

    /// How many toasts wait for a slot.
    pub fn queued(&self) -> usize {
        self.waiting.len()
    }

    /// How many timers are armed (one per shown toast that is not held).
    pub fn timers(&self) -> usize {
        self.shown.iter().filter(|s| s.timer.is_some()).count()
    }

    fn show(&mut self, id: ToastId, toast: Toast, cx: &mut Context<Self>) {
        let label = label_of(&toast);
        self.shown.push(Shown {
            id,
            kind: toast.kind,
            title: toast.title.clone(),
            detail: toast.detail.clone(),
            progress: toast.progress,
            key: toast.key.clone(),
            label,
            toast,
            timer: None,
            focus: cx.focus_handle(),
            hovered: false,
            focused: false,
            subs: Vec::new(),
            presence: 0.0,
        });
        let last = self.shown.len() - 1;
        self.arm(last, cx);
    }

    /// (Re)starts the timer of the shown toast at `index`; replacing it cancels the old one.
    fn arm(&mut self, index: usize, cx: &mut Context<Self>) {
        let id = self.shown[index].id;
        if self.shown[index].toast.persistent {
            self.shown[index].timer = None;
            return;
        }
        let stay = self.shown[index].toast.stay();
        self.shown[index].timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(stay).await;
            this.update(cx, |s, cx| s.dismiss(id, cx)).ok();
        }));
    }

    /// The pointer or the focus came to (or left) a toast: while either is on
    /// it the timer is gone, and when both have left it starts again in full.
    fn set_hold(&mut self, id: ToastId, hold: Hold, on: bool, cx: &mut Context<Self>) {
        let Some(i) = self.shown.iter().position(|s| s.id == id) else {
            return;
        };
        let s = &mut self.shown[i];
        let flag = match hold {
            Hold::Hover => &mut s.hovered,
            Hold::Focus => &mut s.focused,
        };
        if *flag == on {
            return;
        }
        *flag = on;
        if s.hovered || s.focused {
            s.timer = None;
        } else {
            self.arm(i, cx);
        }
    }

    /// The close button: dismisses and tells the toast's owner.
    fn close(&mut self, id: ToastId, cx: &mut Context<Self>) {
        let on_close = self
            .shown
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.toast.on_close.clone());
        self.dismiss(id, cx);
        if let Some(run) = on_close {
            cx.defer(move |cx| run(cx));
        }
    }

    fn run_action(&mut self, id: ToastId, index: usize, cx: &mut Context<Self>) {
        let Some((run, sticky)) = self
            .shown
            .iter()
            .find(|s| s.id == id)
            .and_then(|s| s.toast.actions.get(index))
            .map(|a| (a.run.clone(), a.sticky))
        else {
            return;
        };
        if !sticky {
            self.dismiss(id, cx);
        }
        // Later, outside this update: the action may push or dismiss a toast.
        cx.defer(move |cx| run(cx));
    }
}

impl Render for ToastStack {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut col = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .w(metrics::LAYOUT_TOAST_WIDTH)
            .max_w_full();
        if self.shown.is_empty() && self.leaving.is_empty() {
            return col.into_any_element();
        }
        for s in &mut self.shown {
            s.presence = sample(s.id, true, window, cx).progress;
        }
        self.leaving.retain_mut(|s| {
            let now = sample(s.id, false, window, cx);
            s.presence = now.progress;
            now.should_render()
        });
        for i in 0..self.shown.len() {
            if self.shown[i].subs.is_empty() {
                let (id, handle) = (self.shown[i].id, self.shown[i].focus.clone());
                let a = cx.on_focus_in(&handle, window, move |this, _, cx| {
                    this.set_hold(id, Hold::Focus, true, cx)
                });
                let b = cx.on_focus_out(&handle, window, move |this, _, _, cx| {
                    this.set_hold(id, Hold::Focus, false, cx)
                });
                self.shown[i].subs = vec![a, b];
            }
        }
        let theme = cx.theme().clone();
        let colors = theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let dismiss_label = match &self.dismiss_label {
            Some(l) => l.clone(),
            None => {
                let l = i18n::gpui::localizer(cx);
                let label: SharedString = t!(l, "toast-dismiss").into_owned().into();
                self.dismiss_label = Some(label.clone());
                label
            }
        };
        // Where the stack ends, for each toast to glide from.
        let floor = Rc::new(Cell::new(Pixels::ZERO));
        // Ids grow with time, so this keeps a leaving toast in its place.
        let mut drawn: Vec<(&Shown, bool)> = self
            .shown
            .iter()
            .map(|s| (s, true))
            .chain(self.leaving.iter().map(|s| (s, false)))
            .collect();
        drawn.sort_unstable_by_key(|(s, _)| s.id.0);
        for (s, live) in drawn {
            let id = s.id;
            let n = id.0;
            let (icon, tint, role) = match s.kind {
                ToastKind::Success => (
                    IconName::CheckCircle,
                    theme.status().success,
                    gpui::Role::Status,
                ),
                ToastKind::Info => (IconName::Info, theme.status().info, gpui::Role::Status),
                ToastKind::Error => (IconName::Alert, theme.status().error, gpui::Role::Alert),
                ToastKind::Update => (IconName::Download, tokens.signal, gpui::Role::Status),
            };
            let icon = s.toast.icon.unwrap_or(icon);
            let mut body = div().flex().flex_col().flex_1().min_w_0().child(
                div()
                    .font_weight(metrics::font_weight_bold())
                    .child(s.title.clone()),
            );
            if let Some(d) = &s.detail {
                body = body.child(div().text_color(colors.text_muted).child(d.clone()));
            }
            if let Some(p) = s.progress {
                let name = s.toast.progress_selector;
                body = body.child(
                    div()
                        .id(("toast-progress", n as usize))
                        .debug_selector(move || {
                            name.map_or_else(|| format!("toast-progress-{n}"), Into::into)
                        })
                        .role(gpui::Role::ProgressIndicator)
                        .aria_label(s.title.clone())
                        .aria_min_numeric_value(0.0)
                        .aria_max_numeric_value(100.0)
                        .aria_numeric_value(f64::from((p * 100.0).round()))
                        .mt(metrics::SPACE_4)
                        .h(metrics::SPACE_2)
                        .rounded(metrics::radius_sm())
                        .bg(tokens.bg_sunken)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(p.clamp(0.0, 1.0)))
                                .rounded(metrics::radius_sm())
                                .bg(tokens.signal),
                        ),
                );
            }
            if !s.toast.actions.is_empty() {
                let hover = colors.element_hover;
                let mut row = div()
                    .id(("toast-actions", n as usize))
                    .flex()
                    .flex_wrap()
                    // No gap: each label's padding keeps them 12px apart. The
                    // negative margin lines every wrapped line up with the
                    // title; the padding is hit area.
                    .ml(-metrics::SPACE_3)
                    .mt(metrics::SPACE_3);
                for (i, action) in s.toast.actions.iter().enumerate() {
                    let label = action.label.clone();
                    let name = action.selector;
                    let primary = action.primary;
                    let button = if primary {
                        controls::compact(controls::button(
                            ("toast-action", i),
                            label.to_string(),
                            controls::ButtonKind::Primary,
                            true,
                            colors,
                        ))
                        .mx(metrics::SPACE_3)
                    } else {
                        div()
                            .id(("toast-action", i))
                            .role(gpui::Role::Button)
                            .aria_label(label.clone())
                            .tab_stop(true)
                            .focusable()
                            .focus_visible(controls::focus_style(colors))
                            .flex()
                            .items_center()
                            .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
                            .px(metrics::SPACE_3)
                            .rounded(metrics::radius_sm())
                            .cursor_pointer()
                            .hover(move |d| d.bg(hover))
                            .font_weight(metrics::font_weight_semibold())
                            .text_color(colors.text_accent)
                            .child(label)
                    };
                    row = row.child(
                        button
                            .debug_selector(move || match (name, i) {
                                (Some(name), _) => name.into(),
                                (None, 0) => format!("toast-action-{n}"),
                                (None, _) => format!("toast-action-{n}-{i}"),
                            })
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.run_action(id, i, cx)),
                            ),
                    );
                }
                body = body.child(row);
            }
            let close = controls::icon_button_sized(
                ("toast-close", n as usize),
                IconName::X,
                dismiss_label.clone(),
                controls::IconButtonSize::Small,
                colors,
                {
                    let me = cx.entity().downgrade();
                    move |_, cx| {
                        me.update(cx, |this, cx| this.close(id, cx)).ok();
                    }
                },
            );
            let close_name = s.toast.close_selector;
            let close = close.debug_selector(move || {
                close_name.map_or_else(|| format!("toast-dismiss-{n}"), Into::into)
            });
            let name = s.toast.selector;
            let card = div()
                .id(("toast", n as usize))
                .debug_selector(move || name.map_or_else(|| format!("toast-{n}"), Into::into))
                .opacity(s.presence)
                .when(live, |d| {
                    d.track_focus(&s.focus)
                        .role(role)
                        .aria_label(s.label.clone())
                        .occlude()
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            this.set_hold(id, Hold::Hover, *hovered, cx)
                        }))
                });
            // Up into place as it enters, a shorter way down as it leaves.
            let travel = if live {
                metrics::SPACE_4
            } else {
                metrics::SPACE_2
            };
            col = col.child(Glide {
                n,
                floor: floor.clone(),
                offset: travel * (1.0 - s.presence),
                child: card
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_5)
                    .py(metrics::SPACE_5)
                    .pl(metrics::SPACE_5)
                    .pr(metrics::SPACE_4)
                    .rounded(metrics::radius_lg())
                    .bg(colors.elevated_surface_background)
                    .border(metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text)
                    .child(
                        div()
                            .flex_none()
                            .mt(metrics::SPACE_1)
                            .child(Icon::new(icon).size(metrics::ICON_SIZE_LG).color(tint)),
                    )
                    .child(body)
                    .when(s.toast.closable, |d| d.child(close))
                    .into_any_element(),
            });
        }
        let stack = Floor {
            at: floor,
            child: col.into_any_element(),
        };
        // The call panel is deferred and drawn earlier in the window, so a
        // deferred stack paints over it. A press outside closes the panel, so
        // no picker or dialog opens under the toasts that way.
        if Toasts::call_panel(window, cx) {
            gpui::deferred(stack).into_any_element()
        } else {
            stack.into_any_element()
        }
    }
}

/// The presence of toast `id`, entering (`open`) or leaving.
fn sample(id: ToastId, open: bool, window: &mut Window, cx: &mut App) -> PresenceSample {
    let key = ElementId::from(("toast-presence", id.0 as usize));
    crate::motion::presence(key, open, cx).sample(window, cx)
}

/// Records where the bottom of the column is before its toasts are placed.
struct Floor {
    at: Rc<Cell<Pixels>>,
    child: AnyElement,
}

/// One toast, drawn `offset` below its layout place, and gliding there when its
/// height above the [`Floor`] changes.
struct Glide {
    n: u64,
    floor: Rc<Cell<Pixels>>,
    offset: Pixels,
    child: AnyElement,
}

impl Element for Floor {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.at.set(bounds.bottom());
        self.child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let height = f32::from(self.floor.get() - bounds.bottom());
        let duration = if crate::motion::still(cx) {
            Duration::ZERO
        } else {
            metrics::duration_base()
        };
        let at = transition(
            ElementId::from(("toast-glide", self.n as usize)),
            height,
            Transition::new(duration)
                .ease(|t| metrics::cubic_bezier(metrics::easing_standard(), t)),
            window,
            cx,
        );
        let down = self.offset + gpui::px(height - at);
        window.with_element_offset(point(Pixels::ZERO, down), |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// The stacks of the app, one per window that hosts one (plus a loose one
/// that the first host adopts), in a global.
#[derive(Default)]
struct Registry {
    stacks: Vec<(Option<WindowId>, Entity<ToastStack>)>,
    /// Where each window's floating card was last drawn (the update-ready
    /// card): that window's toasts stack above it.
    cards: Vec<(WindowId, Bounds<Pixels>)>,
    /// The windows whose call panel is open: their toasts paint over it.
    call_panels: Vec<WindowId>,
}

impl Global for Registry {}

fn registry(cx: &mut App) -> &mut Registry {
    if !cx.has_global::<Registry>() {
        cx.set_global(Registry::default());
    }
    cx.global_mut::<Registry>()
}

/// Draws `child` where layout puts it, moved up as far as it takes to clear
/// `card` when the two would overlap.
struct Lift {
    card: Bounds<Pixels>,
    child: AnyElement,
}

impl Element for Lift {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let overlaps = bounds.right() > self.card.left();
        let limit = self.card.top() - metrics::SPACE_4;
        let up = if overlaps && bounds.bottom() > limit {
            bounds.bottom() - limit
        } else {
            Pixels::ZERO
        };
        window.with_element_offset(point(Pixels::ZERO, -up), |window| {
            self.child.prepaint(window, cx)
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// Entry points for showing a toast from anywhere.
pub struct Toasts;

impl Toasts {
    /// Puts `url` on the clipboard and says so ("Link copied"): every Copy
    /// link (a message's, a conversation's) goes through here.
    pub fn copy_link(url: String, cx: &mut App) {
        let l = i18n::gpui::localizer(cx);
        let title = t!(l, "toast-link-copied").into_owned();
        Self::copy_address(url, title, cx);
    }

    /// [`Self::copy_link`] for the address of an email link, which says
    /// "Email address copied".
    pub(crate) fn copy_email(address: String, cx: &mut App) {
        let l = i18n::gpui::localizer(cx);
        let title = t!(l, "toast-email-copied").into_owned();
        Self::copy_address(address, title, cx);
    }

    fn copy_address(address: String, title: String, cx: &mut App) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(address));
        Self::push(cx, Toast::new(ToastKind::Info, title).icon(IconName::Link));
    }

    /// Puts the text of a message on the clipboard and says so ("Text
    /// copied"): the Copy text entry of its menu.
    pub fn copy_text(text: String, cx: &mut App) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        let l = i18n::gpui::localizer(cx);
        Self::push(
            cx,
            Toast::new(ToastKind::Info, t!(l, "toast-text-copied").into_owned())
                .icon(IconName::Copy),
        );
    }

    /// The stack that `window` draws (created on its first call, or adopted
    /// from a toast pushed before any window drew). Windows that closed lose
    /// theirs.
    pub fn host(window: &Window, cx: &mut App) -> Entity<ToastStack> {
        let wid = window.window_handle().window_id();
        // Every redraw comes through here, and allocations are budgeted: with
        // only this window's stack there is nothing to prune, so do not list
        // the windows.
        // Read only: taking the global mutably while drawing makes the next
        // frame rebuild the views that read it.
        if let Some([(Some(k), e)]) = cx.try_global::<Registry>().map(|r| r.stacks.as_slice())
            && *k == wid
        {
            return e.clone();
        }
        let live: Vec<WindowId> = cx.windows().iter().map(|w| w.window_id()).collect();
        let reg = registry(cx);
        reg.stacks
            .retain(|(k, _)| k.is_none_or(|k| k == wid || live.contains(&k)));
        if let Some((_, e)) = reg.stacks.iter().find(|(k, _)| *k == Some(wid)) {
            return e.clone();
        }
        if let Some(slot) = reg.stacks.iter_mut().find(|(k, _)| k.is_none()) {
            slot.0 = Some(wid);
            return slot.1.clone();
        }
        let e = cx.new(ToastStack::new);
        registry(cx).stacks.push((Some(wid), e.clone()));
        e
    }

    /// Drops the stack and card of the window `wid`, which closed: a toast
    /// keyed there no longer counts as shown.
    pub fn forget(cx: &mut App, wid: WindowId) {
        if cx.has_global::<Registry>() {
            let reg = registry(cx);
            reg.stacks.retain(|(k, _)| *k != Some(wid));
            reg.cards.retain(|(k, _)| *k != wid);
            reg.call_panels.retain(|k| *k != wid);
        }
    }

    /// Where the card floating over `window`'s bottom right corner is, or
    /// `None` without one. The window redraws when it moves, so call it on
    /// every frame that has or drops the card.
    pub fn set_floating_card(window: &Window, card: Option<Bounds<Pixels>>, cx: &mut App) {
        let wid = window.window_handle().window_id();
        if card == Self::floating_card(window, cx) {
            return;
        }
        let cards = &mut registry(cx).cards;
        cards.retain(|(k, _)| *k != wid);
        cards.extend(card.map(|c| (wid, c)));
        cx.defer(|cx| cx.refresh_windows());
    }

    /// Whether `window`'s call panel is open, told on every frame. While it
    /// is, the toasts are deferred so they paint over it; otherwise they are
    /// not, and pickers, menus and dialogs paint over them.
    pub fn set_call_panel(window: &Window, open: bool, cx: &mut App) {
        if open == Self::call_panel(window, cx) {
            return;
        }
        let wid = window.window_handle().window_id();
        let panels = &mut registry(cx).call_panels;
        panels.retain(|k| *k != wid);
        panels.extend(open.then_some(wid));
        cx.defer(|cx| cx.refresh_windows());
    }

    fn call_panel(window: &Window, cx: &App) -> bool {
        let wid = window.window_handle().window_id();
        cx.try_global::<Registry>()
            .is_some_and(|r| r.call_panels.contains(&wid))
    }

    fn floating_card(window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
        let wid = window.window_handle().window_id();
        let cards = &cx.try_global::<Registry>()?.cards;
        cards.iter().find(|(k, _)| *k == wid).map(|(_, c)| *c)
    }

    /// The host, lifted over the floating card when there is one.
    fn lifted(window: &Window, cx: &mut App) -> AnyElement {
        let host = Self::host(window, cx);
        match Self::floating_card(window, cx) {
            Some(card) => Lift {
                card,
                child: host.into_any_element(),
            }
            .into_any_element(),
            None => host.into_any_element(),
        }
    }

    /// The bottom-right overlay of a pane with no composer: draw it last in the
    /// pane (which must be `relative`) so it paints over the content.
    pub fn overlay(window: &Window, cx: &mut App) -> gpui::Div {
        div()
            .absolute()
            .bottom(metrics::SPACE_6)
            .left(metrics::SPACE_6)
            .right(metrics::SPACE_6)
            .flex()
            .justify_end()
            .child(Self::lifted(window, cx))
    }

    /// The stack above a composer: put it in the pane's column just before the
    /// composer. It takes no height, so the toasts grow upward over what is
    /// above and follow the composer as it grows. A window draws either this or
    /// [`Self::overlay`], never both.
    pub fn dock(window: &Window, cx: &mut App) -> gpui::Div {
        // One element, not a wrapper around `overlay`: it is in every redraw
        // of a conversation, and those allocations are budgeted.
        div()
            .relative()
            .bottom(metrics::SPACE_6)
            .flex()
            .flex_none()
            .w_full()
            .h_0()
            .px(metrics::SPACE_6)
            .items_end()
            .justify_end()
            .child(Self::lifted(window, cx))
    }

    /// The stack a push would use now: the active window's, else the first
    /// window's, else the loose one. `None` until something created one.
    pub fn target(cx: &App) -> Option<Entity<ToastStack>> {
        let reg = cx.try_global::<Registry>()?;
        let active = cx.active_window().map(|w| w.window_id());
        reg.stacks
            .iter()
            .find(|(k, _)| k.is_some() && *k == active)
            .or_else(|| reg.stacks.iter().find(|(k, _)| k.is_some()))
            .or_else(|| reg.stacks.first())
            .map(|(_, e)| e.clone())
    }

    /// Every window's stack.
    pub fn stacks(cx: &App) -> Vec<Entity<ToastStack>> {
        cx.try_global::<Registry>()
            .map(|r| r.stacks.iter().map(|(_, e)| e.clone()).collect())
            .unwrap_or_default()
    }

    /// Shows a keyed `toast`: replacing it in the window that already has that
    /// key, else pushing it to the active one.
    pub fn upsert(cx: &mut App, toast: Toast) {
        let key = toast.key.clone();
        let holder = key.and_then(|k| {
            Self::stacks(cx)
                .into_iter()
                .find(|s| s.read(cx).has_key(&k))
        });
        match holder {
            Some(s) => {
                s.update(cx, |s, cx| s.push(toast, cx));
            }
            None => {
                Self::push(cx, toast);
            }
        }
    }

    /// Removes the toast with `key` from every window.
    pub fn remove(cx: &mut App, key: &str) {
        for s in Self::stacks(cx) {
            if s.read(cx).has_key(key) {
                s.update(cx, |s, cx| s.dismiss_key(key, cx));
            }
        }
    }

    /// Shows `toast` in the window that is active (the one the user acted in).
    pub fn push(cx: &mut App, toast: Toast) -> ToastId {
        let stack = match Self::target(cx) {
            Some(s) => s,
            None => {
                let e = cx.new(ToastStack::new);
                registry(cx).stacks.push((None, e.clone()));
                e
            }
        };
        stack.update(cx, |s, cx| s.push(toast, cx))
    }
}

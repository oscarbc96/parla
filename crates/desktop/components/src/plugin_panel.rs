//! Right-hand panel that shows one plugin view: host chrome the plugin
//! cannot change (the plugin's icon and name, the title, Refresh, Pop out
//! and Close, the footer line) around the plugin's view tree. The same
//! entity draws the view after the user popped it out into a window of its
//! own ([`PluginPanel::set_window_chrome`]): the header then names the
//! workspace, drags the window and leaves closing to the window.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use client_plugin_view::{ViewEvent, ViewId, ViewTree};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, Task, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{self, ButtonKind};
use crate::icon::{Icon, IconName};
use crate::plugin_header;
use crate::plugin_view::{OnViewEvent, ViewUi, plugin_tag, render_tree, skeleton};
use crate::plugin_web::WebBody;
use crate::rich_text::OpenUrl;
use crate::spinner::Spinner;
use crate::thread_panel::{ClosePanel, KEY_CONTEXT};

/// The pop-out button's icon: a window, unlike the `external` arrow a plugin
/// uses for "open in browser" in the same header.
pub const POP_OUT_ICON: IconName = IconName::AppWindow;

/// How long a step may last before the row says the plugin is slow and
/// offers Cancel.
pub const SLOW_AFTER: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginPanelEvent {
    /// The panel was closed; the host removes it and tells the plugin.
    Close,
    /// The user asked for the view in a window of its own; the host moves
    /// it there.
    PopOut,
    /// The user asked what the plugin may do; the host shows its permissions
    /// (Settings, Plugins).
    Permissions,
    /// What the user did in the view (a click, a tab, Refresh from the header).
    View(ViewEvent),
    /// The user gave up waiting: the host cancels the plugin's requests in
    /// flight. The panel has already cleared its progress row.
    Cancel,
}

pub struct PluginPanel {
    view: ViewId,
    /// The plugin's display name, shown in the tag.
    plugin: SharedString,
    title: SharedString,
    /// The line beside the tag (what the view is about).
    subtitle: SharedString,
    /// `None` until the plugin's first tree arrives: a skeleton shows.
    tree: Option<Arc<ViewTree>>,
    ui: ViewUi,
    /// Set while the view is in a window of its own.
    window: Option<WindowChrome>,
    /// The header's More menu starts open (scenarios and screenshots).
    menu_open: bool,
    /// The step the plugin reported (`ui.progress`), shown above the content.
    progress: Option<SharedString>,
    /// The step has lasted [`SLOW_AFTER`]: the row says so and offers Cancel.
    slow: bool,
    /// The one-shot timer behind `slow`; dropping it cancels it.
    slow_timer: Option<Task<()>>,
    /// The last tracked action (a click, a submit, Refresh, Load more): Retry
    /// sends it again. Typing, tabs and selections are not tracked.
    last_event: Option<ViewEvent>,
    /// Counts the tracked actions; only the latest one's `done` updates the
    /// panel.
    seq: u64,
    /// The ticket of the event sent last (`None` when it was not tracked).
    ticket: Option<u64>,
    /// The last call failed: the chrome shows the error with Retry.
    failed: bool,
    /// What the host said went wrong (trimmed, capped); may be empty.
    failed_error: String,
    /// "{plugin} is slow to answer", built when the row turns slow.
    slow_text: Option<SharedString>,
    /// The error line, built when the call fails.
    failed_text: Option<SharedString>,
    /// Set when the body is a web page instead of the plugin's view tree.
    web: Option<WebBody>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// What the header needs when the view fills a window of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowChrome {
    /// The workspace the view belongs to; empty shows none.
    pub workspace: SharedString,
    /// Whether the window's own buttons sit in the header's left corner
    /// (macOS): the header keeps clear of them and drags the window.
    pub lights: bool,
}

impl EventEmitter<PluginPanelEvent> for PluginPanel {}

impl PluginPanel {
    pub fn new(
        view: ViewId,
        plugin: SharedString,
        title: SharedString,
        cx: &mut Context<Self>,
    ) -> Self {
        let ui = ViewUi::new();
        ui.set_view(&view);
        let this = cx.entity().downgrade();
        // A picked tab or an opened list is this panel's state: draw again.
        ui.set_on_change(move |_, cx| {
            this.update(cx, |_, cx| cx.notify()).ok();
        });
        // A language switch changes the chrome's strings.
        let subs = vec![cx.observe_global::<i18n::gpui::I18n>(|this, cx| {
            this.ui.clear_busy_name();
            this.refresh_texts(cx);
            cx.notify();
        })];
        Self {
            view,
            plugin,
            title,
            subtitle: SharedString::default(),
            tree: None,
            ui,
            window: None,
            menu_open: false,
            progress: None,
            slow: false,
            slow_timer: None,
            last_event: None,
            seq: 0,
            ticket: None,
            failed: false,
            failed_error: String::new(),
            slow_text: None,
            failed_text: None,
            web: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The host-assigned id of the view this panel shows.
    pub fn view_id(&self) -> &ViewId {
        &self.view
    }

    pub fn title(&self) -> &SharedString {
        &self.title
    }

    pub fn tree(&self) -> Option<&Arc<ViewTree>> {
        self.tree.as_ref()
    }

    /// The host-kept state of the view (the selected tabs).
    pub fn ui(&self) -> &ViewUi {
        &self.ui
    }

    /// The step the plugin reports, if any.
    pub fn progress(&self) -> Option<&SharedString> {
        self.progress.as_ref()
    }

    /// Whether the step has lasted [`SLOW_AFTER`].
    pub fn is_slow(&self) -> bool {
        self.slow
    }

    /// The node whose button is drawn busy.
    pub fn pending(&self) -> Option<String> {
        self.ui.pending()
    }

    /// Whether the error with Retry is shown.
    pub fn has_failed(&self) -> bool {
        self.failed
    }

    /// Shows the step the plugin reports above the content (`None` removes
    /// it). The first step arms one one-shot timer that keeps running across
    /// step changes; when it fires the row says the plugin is slow and offers
    /// Cancel. Clearing the step drops the timer.
    pub fn set_progress(&mut self, step: Option<SharedString>, cx: &mut Context<Self>) {
        if self.progress == step {
            return;
        }
        match (&step, self.progress.is_some()) {
            (None, _) => {
                self.slow = false;
                self.slow_text = None;
                self.slow_timer = None;
            }
            (Some(_), false) => {
                self.slow = false;
                self.slow_text = None;
                self.slow_timer = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(SLOW_AFTER).await;
                    this.update(cx, |this, cx| {
                        this.slow = true;
                        this.refresh_texts(cx);
                        cx.notify();
                    })
                    .ok();
                }));
            }
            // A later step of the same run: the timer keeps counting.
            (Some(_), true) => {}
        }
        if step.is_some() {
            // A new attempt hides the last error.
            self.clear_failure();
        }
        self.progress = step;
        cx.notify();
    }

    fn clear_failure(&mut self) {
        self.failed = false;
        self.failed_error.clear();
        self.failed_text = None;
    }

    /// Rebuilds the strings that depend on the language or on a state change,
    /// so `render` allocates none.
    fn refresh_texts(&mut self, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let plugin = self.plugin.to_string();
        self.slow_text = self.slow.then(|| {
            t!(l, "plugin-panel-slow", plugin = plugin.clone())
                .into_owned()
                .into()
        });
        self.failed_text = self.failed.then(|| {
            if self.failed_error.is_empty() {
                t!(l, "plugin-panel-failed-unknown", plugin = plugin)
                    .into_owned()
                    .into()
            } else {
                t!(
                    l,
                    "plugin-panel-failed",
                    plugin = plugin,
                    error = self.failed_error.clone()
                )
                .into_owned()
                .into()
            }
        });
    }

    /// A seam for the visual scenarios: the state once the step lasted
    /// [`SLOW_AFTER`], without waiting for the timer.
    #[doc(hidden)]
    pub fn show_slow(&mut self, cx: &mut Context<Self>) {
        self.slow_timer = None;
        self.slow = self.progress.is_some();
        self.refresh_texts(cx);
        cx.notify();
    }

    /// A seam for the visual scenarios: the error state with Retry.
    #[doc(hidden)]
    pub fn show_failed(&mut self, cx: &mut Context<Self>) {
        self.finish_event(Err(String::new()), cx);
    }

    /// The call for the latest tracked action finished. An error shows the
    /// error with Retry (also before the first tree arrived); either way the
    /// busy button is released. The step row is the host's: it clears it when
    /// the call returns.
    pub fn finish_event(&mut self, result: Result<(), String>, cx: &mut Context<Self>) {
        self.finish_event_for(Some(self.seq), result, cx);
    }

    /// The call of the event with `ticket` (see [`Self::event_ticket`])
    /// finished. A call that was not a tracked action (`None`) or was
    /// superseded by a later one changes nothing.
    pub fn finish_event_for(
        &mut self,
        ticket: Option<u64>,
        result: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        if ticket != Some(self.seq) {
            return;
        }
        self.ui.set_pending(None);
        match result {
            Ok(()) => self.clear_failure(),
            Err(error) => {
                self.failed = true;
                self.failed_error = error_line(&error);
            }
        }
        self.refresh_texts(cx);
        cx.notify();
    }

    /// The ticket of the event the panel emitted last: `Some` for a tracked
    /// action (click, submit, Refresh, Load more), `None` for typing, tabs and
    /// selections. Hand it back to [`Self::finish_event_for`].
    pub fn event_ticket(&self) -> Option<u64> {
        self.ticket
    }

    /// The error line while the last tracked call failed.
    #[doc(hidden)]
    pub fn failed_text(&self) -> Option<&SharedString> {
        self.failed_text.as_ref()
    }

    /// Emits `event` as if the user did it in the view.
    #[doc(hidden)]
    pub fn send_event(&mut self, event: ViewEvent, cx: &mut Context<Self>) {
        self.send(event, cx);
    }

    /// Sends the latest tracked action again (a Refresh when there was none).
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let event = self.last_event.clone().unwrap_or(ViewEvent::Refresh);
        self.send(event, cx);
        // The Retry button is gone: keep the keyboard in the panel.
        window.focus(&self.focus, cx);
    }

    /// Emits what the user did in the view. Clicks, submits, Refresh and Load
    /// more are tracked: the button is busy and the error hidden until that
    /// call finishes. Anything else (typing, tabs, selections) passes through
    /// without touching that state.
    fn send(&mut self, event: ViewEvent, cx: &mut Context<Self>) {
        let (pressed, tracked) = match &event {
            ViewEvent::Click(node) => (Some(node.clone()), true),
            // The pressed button of a form is the last value.
            ViewEvent::Submit { values, .. } => (values.last().map(|(node, _)| node.clone()), true),
            ViewEvent::Refresh | ViewEvent::LoadMore(_) => (None, true),
            _ => (None, false),
        };
        if tracked {
            self.seq += 1;
            self.ticket = Some(self.seq);
            self.clear_failure();
            self.last_event = Some(event.clone());
            self.ui.set_pending(pressed);
        } else {
            self.ticket = None;
        }
        cx.emit(PluginPanelEvent::View(event));
        cx.notify();
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_progress(None, cx);
        cx.emit(PluginPanelEvent::Cancel);
        // The Cancel button is gone: keep the keyboard in the panel.
        window.focus(&self.focus, cx);
    }

    /// Shows `tree` (the plugin's first tree, or an update of it).
    pub fn set_tree(&mut self, tree: Arc<ViewTree>, cx: &mut Context<Self>) {
        self.ui.retain(&tree);
        self.tree = Some(tree);
        cx.notify();
    }

    pub fn set_title(&mut self, title: SharedString, cx: &mut Context<Self>) {
        if self.title != title {
            self.title = title;
            cx.notify();
        }
    }

    /// The line beside the plugin's tag; empty shows none.
    pub fn set_subtitle(&mut self, subtitle: SharedString, cx: &mut Context<Self>) {
        if self.subtitle != subtitle {
            self.subtitle = subtitle;
            cx.notify();
        }
    }

    /// Draws the view as the content of a window of its own (`Some`), or as
    /// the right-hand panel again (`None`).
    pub fn set_window_chrome(&mut self, chrome: Option<WindowChrome>, cx: &mut Context<Self>) {
        if self.window != chrome {
            // A page belongs to the window it was made in. Going to a window
            // of its own, the body holds until that window binds it (the
            // docked copy of the panel must not draw a new page meanwhile);
            // coming back to the right column, the next window to draw it
            // makes its own.
            if let Some(web) = &self.web {
                if chrome.is_some() {
                    web.hold();
                } else {
                    web.unhold();
                }
                web.set_shown(true);
            }
            self.window = chrome;
            cx.notify();
        }
    }

    /// Draws the header's More menu open the first time it is shown, for
    /// scenarios and screenshots; the user opens it with its button.
    pub fn show_header_menu(&mut self, cx: &mut Context<Self>) {
        self.menu_open = true;
        cx.notify();
    }

    /// The chrome of the window the view is drawn in, if any.
    pub fn window_chrome(&self) -> Option<&WindowChrome> {
        self.window.as_ref()
    }

    /// Whether the view is drawn as a window's content.
    pub fn is_windowed(&self) -> bool {
        self.window.is_some()
    }

    /// The plugin's display name.
    pub fn plugin(&self) -> &SharedString {
        &self.plugin
    }

    /// Makes the body a web page (the header still comes from the tree).
    pub fn set_web(&mut self, web: Option<WebBody>, cx: &mut Context<Self>) {
        // A `Popover` opening or closing in the window shows or hides the page
        // above it (other overlays are not counted): repaint so the page learns at paint.
        if web.is_some() && self.web.is_none() {
            self._subs
                .push(cx.observe_global::<crate::popover::OpenPopovers>(|_, cx| cx.notify()));
        }
        self.web = web;
        cx.notify();
    }

    /// The web page the body shows, if any.
    pub fn web(&self) -> Option<&WebBody> {
        self.web.as_ref()
    }

    /// Where a link clicked in the view goes; the system browser when unset.
    pub fn set_open_url(&mut self, open_url: Option<OpenUrl>) {
        self.ui.set_open_url(open_url);
    }

    /// The links the view may open (what its plugin was granted); none
    /// until this is set.
    pub fn set_link_gate(&mut self, gate: crate::plugin_view::LinkGate) {
        self.ui.set_link_gate(gate);
    }

    fn close(&mut self, _: &ClosePanel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PluginPanelEvent::Close);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.send(ViewEvent::Refresh, cx);
    }

    fn pop_out(&mut self, cx: &mut Context<Self>) {
        cx.emit(PluginPanelEvent::PopOut);
    }
}

impl Focusable for PluginPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for PluginPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let this = cx.entity();
        let windowed = self.window.is_some();
        let lights = self.window.as_ref().is_some_and(|w| w.lights);
        let workspace = self
            .window
            .as_ref()
            .map(|w| w.workspace.clone())
            .filter(|name| !name.is_empty());
        let web = self.web.clone();
        let on_event: OnViewEvent = {
            let this = this.downgrade();
            Rc::new(move |event, _, cx| {
                this.update(cx, |this, cx| this.send(event, cx)).ok();
            })
        };
        let tree = self.tree.clone();
        let spec = tree.as_ref().and_then(|t| t.header.as_ref());
        let under = spec
            .filter(|spec| plugin_header::has_under_title(spec))
            .map(|spec| plugin_header::under_title(spec, &theme));
        let extras = tree
            .as_ref()
            .map(|tree| {
                plugin_header::actions(
                    tree,
                    &theme,
                    &l,
                    t!(l, "plugin-header-more").into_owned().into(),
                    &on_event,
                    self.menu_open,
                )
            })
            .unwrap_or_default();
        // A plugin's pop out override sends its click instead of moving the view.
        let pop_out_click = spec.and_then(|spec| spec.pop_out.clone());
        let header = div()
            .debug_selector(|| "plugin-panel-header".into())
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_4)
            .min_h(metrics::LAYOUT_HEADER)
            .when(under.is_some(), |d| d.py(metrics::SPACE_3))
            // In a window on macOS the header is the title bar: it keeps
            // clear of the window's buttons and drags the window.
            .pl(if lights {
                metrics::LAYOUT_TITLEBAR_LIGHTS
            } else {
                metrics::SPACE_6
            })
            .when(lights, |d| {
                d.window_control_area(gpui::WindowControlArea::Drag)
                    .on_mouse_down(gpui::MouseButton::Left, |ev, window, _| {
                        if ev.click_count >= 2 {
                            window.titlebar_double_click();
                        } else {
                            window.start_window_move();
                        }
                    })
            })
            .pr(metrics::SPACE_5)
            .border_b(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .child(
                // Wraps by itself: the plugin's actions drop to a line of
                // their own when they do not fit beside the title's half, so
                // a labelled action is never cut, in a window or docked.
                div()
                    .flex()
                    .flex_1()
                    .flex_wrap()
                    .min_w_0()
                    .items_center()
                    .gap_x(metrics::SPACE_4)
                    .child(
                        div()
                            .flex()
                            .flex_grow(1.0)
                            .flex_shrink_1()
                            .flex_basis(gpui::relative(0.5))
                            .min_w_0()
                            .items_center()
                            .gap(metrics::SPACE_4)
                            .child(
                                Icon::new(IconName::Plug)
                                    .size(metrics::ICON_SIZE_LG)
                                    .color(colors.text_muted),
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
                                            .debug_selector(|| "plugin-panel-title".into())
                                            .truncate()
                                            .text_size(metrics::font_size_md())
                                            .font_weight(metrics::font_weight_bold())
                                            .child(self.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(metrics::SPACE_3)
                                            .text_size(metrics::font_size_xs())
                                            .text_color(tokens.text_subtle)
                                            .child(plugin_tag(&self.plugin, &theme, &l))
                                            .when_some(workspace, |d, name| {
                                                d.child(
                                                    div()
                                                        .debug_selector(|| {
                                                            "plugin-panel-workspace".into()
                                                        })
                                                        .flex_none()
                                                        .max_w_full()
                                                        .truncate()
                                                        .child(name),
                                                )
                                            })
                                            .when(!self.subtitle.is_empty(), |d| {
                                                d.child(
                                                    div()
                                                        .debug_selector(|| {
                                                            "plugin-panel-subtitle".into()
                                                        })
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .font_family(
                                                            crate::live_settings::code_font(cx),
                                                        )
                                                        .child(self.subtitle.clone()),
                                                )
                                            }),
                                    )
                                    .when_some(under, |d, row| d.child(row)),
                            )
                            .child(
                                crate::controls::icon_button(
                                    "plugin-panel-permissions",
                                    IconName::Shield,
                                    t!(l, "plugin-panel-permissions").into_owned(),
                                    &colors,
                                    {
                                        let this = this.clone();
                                        move |_, cx| {
                                            this.update(cx, |_, cx| {
                                                cx.emit(PluginPanelEvent::Permissions)
                                            })
                                        }
                                    },
                                )
                                .debug_selector(|| "plugin-panel-permissions".into())
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                }),
                            )
                            .child(
                                crate::controls::icon_button(
                                    "plugin-panel-refresh",
                                    IconName::Refresh,
                                    t!(l, "plugin-panel-refresh").into_owned(),
                                    &colors,
                                    {
                                        let this = this.clone();
                                        move |_, cx| this.update(cx, |this, cx| this.refresh(cx))
                                    },
                                )
                                .debug_selector(|| "plugin-panel-refresh".into())
                                // The header drags the window; its buttons must not.
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                }),
                            ),
                    )
                    // The header drags the window; the actions must not.
                    .when(!extras.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_none()
                                .flex_wrap()
                                .max_w_full()
                                .ml_auto()
                                .justify_end()
                                .items_center()
                                .gap(metrics::SPACE_3)
                                .py(metrics::SPACE_3)
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                })
                                .children(extras),
                        )
                    }),
            )
            // A window is closed by the window itself, and cannot be popped
            // out of itself.
            .when(!windowed, |d| {
                d.child(
                    crate::controls::icon_button(
                        "plugin-panel-pop-out",
                        POP_OUT_ICON,
                        t!(l, "plugin-panel-pop-out").into_owned(),
                        &colors,
                        {
                            let this = this.clone();
                            let on_event = on_event.clone();
                            move |window, cx| match &pop_out_click {
                                Some(id) => on_event(ViewEvent::Click(id.clone()), window, cx),
                                None => this.update(cx, |this, cx| this.pop_out(cx)),
                            }
                        },
                    )
                    .debug_selector(|| "plugin-panel-pop-out".into()),
                )
                .child(
                    crate::controls::icon_button(
                        "plugin-panel-close",
                        IconName::X,
                        t!(l, "close-label").into_owned(),
                        &colors,
                        {
                            let this = this.clone();
                            move |w, cx| this.update(cx, |this, cx| this.close(&ClosePanel, w, cx))
                        },
                    )
                    .debug_selector(|| "plugin-panel-close".into()),
                )
            });
        let content = match &self.tree {
            _ if self.web.is_some() => div().into_any_element(),
            Some(tree) => render_tree(tree, &self.ui, on_event, window, cx),
            // The plugin failed before it drew anything: say so, with Retry,
            // instead of a skeleton that never fills.
            None if self.failed => div().into_any_element(),
            None => div()
                .id("plugin-panel-loading")
                .debug_selector(|| "plugin-panel-loading".into())
                .role(gpui::Role::ProgressIndicator)
                .aria_label(t!(l, "plugin-view-loading").into_owned())
                .child(skeleton(themes::parla_tokens(cx.theme()).bg_skeleton))
                .into_any_element(),
        };
        let progress_row = self.progress.clone().map(|step| {
            let text: SharedString = match (&self.slow_text, self.slow) {
                (Some(slow), true) => slow.clone(),
                _ => step,
            };
            div()
                .id("plugin-panel-progress")
                .debug_selector(|| "plugin-panel-progress".into())
                .role(gpui::Role::Status)
                .aria_label(text.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_4)
                .px(metrics::SPACE_5)
                // One height with or without Cancel.
                .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
                .py(metrics::SPACE_2)
                .border_b(metrics::border_width_hairline())
                .border_color(tokens.border_subtle)
                .text_size(metrics::font_size_sm())
                .text_color(colors.text_muted)
                .child(
                    Spinner::new(
                        "plugin-panel-progress-spinner",
                        t!(l, "plugin-view-loading").into_owned(),
                        metrics::ICON_SIZE_MD,
                    )
                    .color(colors.text_muted)
                    // The row is the Status node and says the step.
                    .decorative(),
                )
                .child(div().flex_1().min_w_0().truncate().child(text))
                .when(self.slow, |d| {
                    let this = this.clone();
                    d.child(controls::on_activate_app(
                        controls::button_small(
                            "plugin-panel-cancel",
                            t!(l, "plugin-panel-cancel").into_owned(),
                            ButtonKind::Secondary,
                            &colors,
                        )
                        .debug_selector(|| "plugin-panel-cancel".into())
                        .flex_none(),
                        move |window, cx| this.update(cx, |this, cx| this.cancel(window, cx)),
                    ))
                })
        });
        let error = self
            .failed_text
            .clone()
            .filter(|_| self.failed)
            .map(|text| {
                div()
                    .id("plugin-panel-error")
                    .debug_selector(|| "plugin-panel-error".into())
                    .role(gpui::Role::Alert)
                    .aria_label(text.clone())
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap(metrics::SPACE_4)
                    .mx(metrics::SPACE_5)
                    .mt(metrics::SPACE_4)
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_4)
                    .rounded(metrics::radius_md())
                    .bg(tokens.danger_soft)
                    .text_size(metrics::font_size_sm())
                    .text_color(theme.status().error)
                    .child(
                        div().flex_none().pt(metrics::SPACE_1).child(
                            Icon::new(IconName::Alert)
                                .size(metrics::ICON_SIZE_MD)
                                .color(theme.status().error),
                        ),
                    )
                    .child(div().flex_1().min_w_0().child(text))
                    .child(controls::on_activate_app(
                        controls::button_small(
                            "plugin-panel-retry",
                            t!(l, "plugin-panel-retry").into_owned(),
                            ButtonKind::Secondary,
                            &colors,
                        )
                        .debug_selector(|| "plugin-panel-retry".into())
                        .flex_none(),
                        {
                            let this = this.clone();
                            move |window, cx| this.update(cx, |this, cx| this.retry(window, cx))
                        },
                    ))
            });
        let body = match web {
            // The page is a native surface that follows this region.
            Some(web) => div()
                .id("plugin-panel-web")
                .debug_selector(|| "plugin-panel-web".into())
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| web.paint(bounds, window, cx),
                    )
                    .absolute()
                    .size_full(),
                ),
            None => div()
                .id("plugin-panel-body")
                .debug_selector(|| "plugin-panel-body".into())
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_5)
                .child(content),
        };
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.surface_background)
            .text_color(colors.text)
            .child(header)
            .when_some(progress_row, |d, row| d.child(row))
            .children(error)
            .child(body)
            .child(
                div()
                    .debug_selector(|| "plugin-panel-footer".into())
                    .flex_none()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_4)
                    .border_t(metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "plugin-panel-footer").into_owned()),
            )
    }
}

/// The host's error text as one short line: trimmed and capped.
fn error_line(error: &str) -> String {
    const MAX_CHARS: usize = 200;
    let error = error.trim();
    match error.char_indices().nth(MAX_CHARS) {
        Some((end, _)) => format!("{}…", error[..end].trim_end()),
        None => error.to_owned(),
    }
}

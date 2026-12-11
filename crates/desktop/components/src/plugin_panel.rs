//! Right-hand panel that shows one plugin view: host chrome the plugin
//! cannot change (the plugin's icon and name, the title, Refresh, Pop out
//! and Close, the footer line) around the plugin's view tree. The same
//! entity draws the view after the user popped it out into a window of its
//! own ([`PluginPanel::set_window_chrome`]): the header then names the
//! workspace, drags the window and leaves closing to the window.

use std::rc::Rc;
use std::sync::Arc;

use client_plugin_view::{ViewEvent, ViewId, ViewTree};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::icon::{Icon, IconName};
use crate::plugin_header;
use crate::plugin_view::{OnViewEvent, ViewUi, plugin_tag, render_tree, skeleton};
use crate::rich_text::OpenUrl;
use crate::thread_panel::{ClosePanel, KEY_CONTEXT};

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
        let this = cx.entity().downgrade();
        // A picked tab or an opened list is this panel's state: draw again.
        ui.set_on_change(move |_, cx| {
            this.update(cx, |_, cx| cx.notify()).ok();
        });
        // A language switch changes the chrome's strings.
        let subs = vec![cx.observe_global::<i18n::gpui::I18n>(|_, cx| cx.notify())];
        Self {
            view,
            plugin,
            title,
            subtitle: SharedString::default(),
            tree: None,
            ui,
            window: None,
            menu_open: false,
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
        cx.emit(PluginPanelEvent::View(ViewEvent::Refresh));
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
        let on_event: OnViewEvent = {
            let this = this.downgrade();
            Rc::new(move |event, _, cx| {
                this.update(cx, |_, cx| cx.emit(PluginPanelEvent::View(event)))
                    .ok();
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
            .border_b_1()
            .border_color(tokens.border_subtle)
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
                            .text_size(metrics::FONT_SIZE_MD)
                            .font_weight(metrics::FONT_WEIGHT_BOLD)
                            .child(self.title.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(metrics::SPACE_3)
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.text_subtle)
                            .child(plugin_tag(&self.plugin, &theme, &l))
                            .when_some(workspace, |d, name| {
                                d.child(
                                    div()
                                        .debug_selector(|| "plugin-panel-workspace".into())
                                        .flex_none()
                                        .max_w_full()
                                        .truncate()
                                        .child(name),
                                )
                            })
                            .when(!self.subtitle.is_empty(), |d| {
                                d.child(
                                    div()
                                        .debug_selector(|| "plugin-panel-subtitle".into())
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .font_family(crate::live_settings::code_font(cx))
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
                        move |_, cx| this.update(cx, |_, cx| cx.emit(PluginPanelEvent::Permissions))
                    },
                )
                .debug_selector(|| "plugin-panel-permissions".into())
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()),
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
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            )
            // The plugin's actions and menu. The header drags the window; they must not.
            .when(!extras.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        // At most a third of the header, so the title keeps room;
                        // labelled actions truncate inside this.
                        .flex_shrink_1()
                        .min_w_0()
                        .max_w(gpui::relative(0.3))
                        .items_center()
                        .gap(metrics::SPACE_3)
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(extras),
                )
            })
            // A window is closed by the window itself, and cannot be popped
            // out of itself.
            .when(!windowed, |d| {
                d.child(
                    crate::controls::icon_button(
                        "plugin-panel-pop-out",
                        IconName::External,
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
            Some(tree) => render_tree(tree, &self.ui, on_event, window, cx),
            None => div()
                .id("plugin-panel-loading")
                .debug_selector(|| "plugin-panel-loading".into())
                .role(gpui::Role::ProgressIndicator)
                .aria_label(t!(l, "plugin-view-loading").into_owned())
                .child(skeleton(&colors))
                .into_any_element(),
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
            .child(
                div()
                    .id("plugin-panel-body")
                    .debug_selector(|| "plugin-panel-body".into())
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_5)
                    .child(content),
            )
            .child(
                div()
                    .debug_selector(|| "plugin-panel-footer".into())
                    .flex_none()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_4)
                    .border_t_1()
                    .border_color(tokens.border_subtle)
                    .text_size(metrics::FONT_SIZE_XS)
                    .text_color(tokens.text_subtle)
                    .child(t!(l, "plugin-panel-footer").into_owned()),
            )
    }
}

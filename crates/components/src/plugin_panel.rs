//! Right-hand panel that shows one plugin view: host chrome the plugin
//! cannot change (the plugin's icon and name, the title, Refresh and Close,
//! the footer line) around the plugin's view tree.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, Window, div, prelude::*,
};
use plugin_view::{ViewEvent, ViewId, ViewTree};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::icon::{Icon, IconName};
use crate::plugin_view::{OnViewEvent, ViewUi, plugin_tag, render_tree, skeleton};
use crate::rich_text::OpenUrl;
use crate::thread_panel::{ClosePanel, KEY_CONTEXT};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginPanelEvent {
    /// The panel was closed; the host removes it and tells the plugin.
    Close,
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
    focus: FocusHandle,
    _subs: Vec<Subscription>,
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

    /// Where a link clicked in the view goes; the system browser when unset.
    pub fn set_open_url(&mut self, open_url: Option<OpenUrl>) {
        self.ui.set_open_url(open_url);
    }

    fn close(&mut self, _: &ClosePanel, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(PluginPanelEvent::Close);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        cx.emit(PluginPanelEvent::View(ViewEvent::Refresh));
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
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(metrics::SPACE_4)
            .h(metrics::LAYOUT_HEADER)
            .pl(metrics::SPACE_6)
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
                    ),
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
                .debug_selector(|| "plugin-panel-refresh".into()),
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
            );
        let on_event: OnViewEvent = {
            let this = this.downgrade();
            Rc::new(move |event, _, cx| {
                this.update(cx, |_, cx| cx.emit(PluginPanelEvent::View(event)))
                    .ok();
            })
        };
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

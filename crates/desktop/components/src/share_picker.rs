//! Sharing a screen in a call (board ScreenShare): the picker that opens from
//! the call bar's Share screen, and the pill shown while you share.
//!
//! The picker lists what the capture layer can share: the displays (Entire
//! screen) and the windows (Window), each by name, with the two options the
//! capture layer honours, leaving Parla's own windows out of a display share
//! and drawing the cursor. It holds no state of its own: the host keeps a
//! [`SharePickerModel`], applies each [`SharePickerEvent`] to it and starts
//! the share on [`SharePickerEvent::Share`]. The board's Region tab, system
//! audio and Optimise for options are left out: the capture layer cannot crop
//! a display, capture sound or change its profile, and the board's thumbnails
//! are drawn as icons (taking a screenshot of every source costs more than
//! the picker is worth).

use std::rc::Rc;

use gpui::{
    App, Div, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div, prelude::*,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{
    ButtonKind, button, button_frame, focus_style, icon_button, on_activate_app,
};
use crate::icon::{Icon, IconName};
use crate::settings_controls::{segment_icon, segmented_group, switch};

/// The picker's tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareTab {
    /// A whole display.
    #[default]
    Screen,
    /// One window.
    Window,
}

/// What to share: a display or a window, by the system's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareSource {
    Display(u32),
    Window(u32),
}

/// A display that can be shared; size in pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareDisplay {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    /// The display with the menu bar: listed first.
    pub main: bool,
}

/// A window that can be shared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareWindow {
    pub id: u32,
    /// The application that owns it.
    pub app: SharedString,
    /// Its title; may be empty.
    pub title: SharedString,
}

/// What the person chose, with the options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareChoice {
    pub source: ShareSource,
    pub show_cursor: bool,
    /// Leave Parla's own windows out of a display share.
    pub hide_own: bool,
}

/// Whether the sources are listed yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShareList {
    #[default]
    Loading,
    Ready,
    /// The system would not list them (no screen recording permission, or
    /// no capture backend).
    Failed,
}

/// Something the person did in the picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharePickerEvent {
    Tab(ShareTab),
    Select(ShareSource),
    ToggleHideOwn,
    ToggleCursor,
    Share,
    Cancel,
}

/// The picker's state, kept by the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharePickerModel {
    pub list: ShareList,
    pub displays: Vec<ShareDisplay>,
    pub windows: Vec<ShareWindow>,
    pub tab: ShareTab,
    pub selected: Option<ShareSource>,
    pub hide_own: bool,
    pub show_cursor: bool,
}

impl Default for SharePickerModel {
    fn default() -> Self {
        Self::loading()
    }
}

impl SharePickerModel {
    /// Opened, waiting for the list; both options on.
    pub fn loading() -> Self {
        Self {
            list: ShareList::Loading,
            displays: Vec::new(),
            windows: Vec::new(),
            tab: ShareTab::Screen,
            selected: None,
            hide_own: true,
            show_cursor: true,
        }
    }

    /// The listed sources arrived: the main display first, and the first
    /// display chosen unless the choice is still listed.
    pub fn set_sources(&mut self, mut displays: Vec<ShareDisplay>, windows: Vec<ShareWindow>) {
        displays.sort_by_key(|d| !d.main);
        self.displays = displays;
        self.windows = windows;
        self.list = ShareList::Ready;
        if !self.selected.is_some_and(|s| self.listed(s)) {
            self.selected = self.first_in(self.tab);
        }
    }

    /// The sources could not be listed.
    pub fn set_failed(&mut self) {
        self.list = ShareList::Failed;
        self.selected = None;
    }

    fn listed(&self, s: ShareSource) -> bool {
        match s {
            ShareSource::Display(id) => self.displays.iter().any(|d| d.id == id),
            ShareSource::Window(id) => self.windows.iter().any(|w| w.id == id),
        }
    }

    fn first_in(&self, tab: ShareTab) -> Option<ShareSource> {
        match tab {
            ShareTab::Screen => self.displays.first().map(|d| ShareSource::Display(d.id)),
            ShareTab::Window => self.windows.first().map(|w| ShareSource::Window(w.id)),
        }
    }

    /// Applies a tab, selection or option change; true when something
    /// changed. Share and Cancel are the host's.
    pub fn apply(&mut self, e: SharePickerEvent) -> bool {
        let before = self.clone();
        match e {
            SharePickerEvent::Tab(tab) => {
                if self.tab != tab {
                    self.tab = tab;
                    self.selected = self.first_in(tab);
                }
            }
            SharePickerEvent::Select(s) => {
                if self.listed(s) {
                    self.selected = Some(s);
                }
            }
            SharePickerEvent::ToggleHideOwn => self.hide_own = !self.hide_own,
            SharePickerEvent::ToggleCursor => self.show_cursor = !self.show_cursor,
            SharePickerEvent::Share | SharePickerEvent::Cancel => {}
        }
        *self != before
    }

    /// What Share starts; `None` while nothing is chosen.
    pub fn choice(&self) -> Option<ShareChoice> {
        let source = self.selected.filter(|s| self.listed(*s))?;
        Some(ShareChoice {
            source,
            show_cursor: self.show_cursor,
            hide_own: self.hide_own,
        })
    }

    /// The source's name as the picker and the sharing pill say it: "Display
    /// 1" (in listed order), or the window's application and title.
    pub fn source_name(&self, s: ShareSource, cx: &App) -> String {
        let l = i18n::Translate::localizer(cx);
        match s {
            ShareSource::Display(id) => {
                let n = self
                    .displays
                    .iter()
                    .position(|d| d.id == id)
                    .map_or(1, |i| i + 1);
                t!(l, "share-display", number = n).into_owned()
            }
            ShareSource::Window(id) => self
                .windows
                .iter()
                .find(|w| w.id == id)
                .map(|w| window_name(w, cx))
                .unwrap_or_default(),
        }
    }
}

/// "App · Title", or the application alone for an untitled window.
fn window_name(w: &ShareWindow, cx: &App) -> String {
    if w.title.is_empty() {
        return w.app.to_string();
    }
    if w.app.is_empty() {
        return w.title.to_string();
    }
    let l = i18n::Translate::localizer(cx);
    t!(
        l,
        "share-window-name",
        app = w.app.to_string(),
        title = w.title.to_string()
    )
    .into_owned()
}

type OnPicker = Rc<dyn Fn(SharePickerEvent, &mut Window, &mut App)>;

/// The picker over a dimmed call window: a centred panel with the tabs, the
/// sources, the options and Cancel / Share. `focus` takes the keys (Escape
/// cancels). Fills its parent: the host puts it last in a relative box.
pub fn share_picker(
    model: &SharePickerModel,
    focus: &FocusHandle,
    on: impl Fn(SharePickerEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let on: OnPicker = Rc::new(on);
    let theme = cx.theme();
    let tokens = parla_tokens(theme);
    let colors = *theme.colors();
    let l = i18n::Translate::localizer(cx);
    let title = t!(l, "share-title").into_owned();

    let fire = |e: SharePickerEvent| {
        let on = on.clone();
        move |window: &mut Window, cx: &mut App| on(e, window, cx)
    };

    let header = div()
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .child(
            div()
                .flex_1()
                .text_size(metrics::FONT_SIZE_LG)
                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                .child(title.clone()),
        )
        .child(
            icon_button(
                "share-close",
                IconName::X,
                t!(l, "share-cancel").into_owned(),
                &colors,
                fire(SharePickerEvent::Cancel),
            )
            .debug_selector(|| "share-close".to_string()),
        );

    let tab = |id: &'static str, icon: IconName, label: String, t: ShareTab| {
        on_activate_app(
            segment_icon(id, icon, label, model.tab == t, &colors)
                .role(gpui::Role::RadioButton)
                .aria_toggled(if model.tab == t {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                }),
            fire(SharePickerEvent::Tab(t)),
        )
    };
    let tabs = div().flex().child(segmented_group(
        "share-tabs",
        title.clone(),
        [
            tab(
                "share-tab-screen",
                IconName::Monitor,
                t!(l, "share-tab-screen").into_owned(),
                ShareTab::Screen,
            ),
            tab(
                "share-tab-window",
                IconName::Layers,
                t!(l, "share-tab-window").into_owned(),
                ShareTab::Window,
            ),
        ],
        &colors,
    ));

    // One source: an icon in a sunken frame, its name and detail, and the
    // check while chosen.
    let card = |i: usize,
                source: ShareSource,
                icon: IconName,
                name: String,
                detail: Option<String>,
                tall: bool| {
        let chosen = model.selected == Some(source);
        let id = match source {
            ShareSource::Display(_) => SharedString::from(format!("share-display-{i}")),
            ShareSource::Window(_) => SharedString::from(format!("share-window-{i}")),
        };
        let selector = id.to_string();
        let thumb = div()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(if tall {
                metrics::SPACE_12
            } else {
                metrics::SPACE_10
            })
            .rounded(metrics::RADIUS_SM)
            .border_1()
            .border_color(tokens.border_subtle)
            .bg(tokens.bg_sunken)
            .child(
                Icon::new(icon)
                    .size(if tall {
                        metrics::ICON_SIZE_2XL
                    } else {
                        metrics::ICON_SIZE_XL
                    })
                    .color(colors.text_muted),
            );
        let label = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_3)
            .min_w_0()
            .text_size(if tall {
                metrics::FONT_SIZE_MD
            } else {
                metrics::FONT_SIZE_XS
            })
            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
            .child(div().min_w_0().truncate().child(name.clone()))
            .children(detail.map(|d| {
                div()
                    .flex_none()
                    .text_size(metrics::FONT_SIZE_XS)
                    .font_weight(metrics::FONT_WEIGHT_MEDIUM)
                    .text_color(tokens.text_subtle)
                    .child(d)
            }))
            .child(div().flex_1())
            .children(chosen.then(|| {
                Icon::new(IconName::CheckCircle)
                    .size(metrics::ICON_SIZE_MD)
                    .color(colors.text_accent)
            }));
        on_activate_app(
            div()
                .id(id)
                .debug_selector(move || selector.clone())
                .role(gpui::Role::RadioButton)
                .aria_label(name)
                .aria_toggled(if chosen {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .min_w_0()
                .p(if tall {
                    metrics::SPACE_4
                } else {
                    metrics::SPACE_3
                })
                .rounded(metrics::RADIUS_LG)
                .border_1()
                .border_color(if chosen {
                    colors.text_accent
                } else {
                    colors.border
                })
                .bg(colors.surface_background)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(focus_style(&colors))
                .when(!chosen, |d| d.hover(|s| s.bg(colors.element_hover)))
                .child(thumb)
                .child(label),
            fire(SharePickerEvent::Select(source)),
        )
    };

    let note = |text: String| {
        div()
            .py(metrics::SPACE_8)
            .text_size(metrics::FONT_SIZE_SM)
            .text_color(colors.text_muted)
            .child(text)
    };
    let sources: gpui::AnyElement = match (model.list, model.tab) {
        (ShareList::Loading, _) => note(t!(l, "share-loading").into_owned()).into_any_element(),
        (ShareList::Failed, _) => note(t!(l, "share-failed").into_owned()).into_any_element(),
        (ShareList::Ready, ShareTab::Screen) if model.displays.is_empty() => {
            note(t!(l, "share-no-displays").into_owned()).into_any_element()
        }
        (ShareList::Ready, ShareTab::Window) if model.windows.is_empty() => {
            note(t!(l, "share-no-windows").into_owned()).into_any_element()
        }
        (ShareList::Ready, ShareTab::Screen) => div()
            .grid()
            .grid_cols(2)
            .gap(metrics::SPACE_5)
            .children(model.displays.iter().enumerate().map(|(i, d)| {
                let source = ShareSource::Display(d.id);
                let detail = if d.main {
                    t!(
                        l,
                        "share-display-main-size",
                        width = d.width,
                        height = d.height
                    )
                } else {
                    t!(l, "share-display-size", width = d.width, height = d.height)
                };
                card(
                    i,
                    source,
                    IconName::Monitor,
                    model.source_name(source, cx),
                    Some(detail.into_owned()),
                    true,
                )
            }))
            .into_any_element(),
        (ShareList::Ready, ShareTab::Window) => div()
            .grid()
            .grid_cols(3)
            .gap(metrics::SPACE_4)
            .children(model.windows.iter().enumerate().map(|(i, w)| {
                card(
                    i,
                    ShareSource::Window(w.id),
                    IconName::Layers,
                    window_name(w, cx),
                    None,
                    false,
                )
            }))
            .into_any_element(),
    };

    let option = |id: &'static str, label: String, hint: Option<String>, on_: bool, e| {
        div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(metrics::FONT_SIZE_SM)
                            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                            .child(label.clone()),
                    )
                    .children(hint.map(|h| {
                        div()
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(colors.text_muted)
                            .child(h)
                    })),
            )
            .child(on_activate_app(
                switch(id, on_, &colors, tokens.switch_thumb)
                    .role(gpui::Role::Switch)
                    .aria_label(label)
                    .aria_toggled(if on_ {
                        gpui::Toggled::True
                    } else {
                        gpui::Toggled::False
                    }),
                fire(e),
            ))
    };
    let options = div()
        .flex()
        .flex_col()
        .px(metrics::SPACE_5)
        .rounded(metrics::RADIUS_LG)
        .border_1()
        .border_color(tokens.border_subtle)
        .bg(tokens.bg_sunken)
        // Only a display share can hold Parla's own windows.
        .when(model.tab == ShareTab::Screen, |d| {
            d.child(option(
                "share-hide-own",
                t!(l, "share-hide-own").into_owned(),
                Some(t!(l, "share-hide-own-hint").into_owned()),
                model.hide_own,
                SharePickerEvent::ToggleHideOwn,
            ))
        })
        .child(option(
            "share-cursor",
            t!(l, "share-cursor").into_owned(),
            None,
            model.show_cursor,
            SharePickerEvent::ToggleCursor,
        ));

    let choice = model.choice();
    let share_label = match choice {
        Some(c) => t!(l, "share-start", name = model.source_name(c.source, cx)).into_owned(),
        None => t!(l, "share-start-none").into_owned(),
    };
    let share = button_frame(
        "share-start",
        ButtonKind::Primary,
        choice.is_some(),
        &colors,
    )
    .debug_selector(|| "share-start".to_string())
    // A long source name truncates here instead of squeezing the
    // permission note beside it to one letter per line (PAR-050): Share
    // takes at most half the footer (a fraction, not a size), the note
    // keeps the rest and wraps readably.
    .min_w_0()
    .max_w(gpui::relative(0.5))
    .aria_label(share_label.clone())
    .gap(metrics::SPACE_3)
    .child(
        Icon::new(IconName::Screen)
            .size(metrics::ICON_SIZE_BASE)
            .color(colors.text_on_accent),
    )
    .child(div().min_w_0().truncate().child(share_label));
    let share = if choice.is_some() {
        on_activate_app(share, fire(SharePickerEvent::Share))
    } else {
        share
    };
    let footer = div()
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
                .text_size(metrics::FONT_SIZE_XS)
                .text_color(tokens.text_subtle)
                .child(
                    Icon::new(IconName::Shield)
                        .size(metrics::ICON_SIZE_SM)
                        .color(tokens.text_subtle),
                )
                .child(
                    div()
                        .debug_selector(|| "share-permission".to_string())
                        .min_w_0()
                        .child(t!(l, "share-permission").into_owned()),
                ),
        )
        .child(on_activate_app(
            button(
                "share-cancel",
                t!(l, "share-cancel").into_owned(),
                ButtonKind::Secondary,
                true,
                &colors,
            )
            .debug_selector(|| "share-cancel".to_string()),
            fire(SharePickerEvent::Cancel),
        ))
        .child(share);

    let escape = on.clone();
    let panel = div()
        .id("share-picker")
        .debug_selector(|| "share-picker".to_string())
        .track_focus(focus)
        .role(gpui::Role::Dialog)
        .aria_label(title)
        .on_key_down(move |e: &KeyDownEvent, window, cx| {
            if e.keystroke.key == "escape" {
                escape(SharePickerEvent::Cancel, window, cx);
                cx.stop_propagation();
            }
        })
        // A press inside the panel stays there; one on the dim closes it.
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .flex()
        .flex_col()
        .gap(metrics::SPACE_6)
        .w(metrics::LAYOUT_DIALOG_LG)
        .max_w_full()
        .max_h_full()
        .p(metrics::SPACE_8)
        .rounded(metrics::RADIUS_XL)
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow_lg()
        .child(header.flex_none())
        .child(tabs.flex_none())
        // The sources and the options scroll together between the fixed tabs
        // and footer: in a short call window the area keeps room for a row of
        // cards (the cards come first) instead of shrinking to nothing
        // (PAR-051).
        .child(
            div()
                .id("share-sources")
                .debug_selector(|| "share-sources".to_string())
                .flex()
                .flex_col()
                .gap(metrics::SPACE_6)
                .min_h(metrics::SPACE_12)
                .overflow_y_scroll()
                .child(div().flex_none().child(sources))
                .child(options.flex_none()),
        )
        .child(footer.flex_none());

    let dim = on.clone();
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(metrics::SPACE_6)
        .bg(tokens.bg_overlay)
        .on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| {
            dim(SharePickerEvent::Cancel, window, cx)
        })
        .child(panel)
}

/// The pill shown while you share: a signal dot, "You are sharing Display 1"
/// and Stop. The host places it.
pub fn share_pill(
    name: &str,
    on_stop: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let tokens = parla_tokens(theme);
    let colors = *theme.colors();
    let l = i18n::Translate::localizer(cx);
    let text = t!(l, "share-pill", name = name.to_string()).into_owned();
    let stop = t!(l, "share-stop").into_owned();
    div()
        .id("share-pill")
        .debug_selector(|| "share-pill".to_string())
        .role(gpui::Role::Toolbar)
        .aria_label(text.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap(metrics::SPACE_4)
        .max_w_full()
        .py(metrics::SPACE_2)
        .pl(metrics::SPACE_5)
        .pr(metrics::SPACE_2)
        .rounded(metrics::RADIUS_FULL)
        .border_1()
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow_lg()
        .child(
            div()
                .flex_none()
                .size(metrics::SPACE_4)
                .rounded(metrics::RADIUS_FULL)
                .bg(tokens.signal),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(metrics::FONT_SIZE_XS)
                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                .child(text),
        )
        .child(on_activate_app(
            crate::controls::danger_button_small("share-stop", stop, true, theme)
                .debug_selector(|| "share-stop".to_string())
                .rounded(metrics::RADIUS_FULL),
            on_stop,
        ))
}

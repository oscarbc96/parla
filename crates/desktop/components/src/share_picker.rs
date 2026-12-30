//! Sharing a screen in a call (board ScreenShare): the picker that opens from
//! the call bar's Share screen, and the pill shown while you share.
//!
//! The picker lists what the capture layer can share: the displays (Entire
//! screen), the windows (Window) and a region of a display (Region), each by
//! name, with the two options the capture layer honours, leaving Parla's own
//! windows out of a display share and drawing the cursor. It holds no state
//! of its own: the host keeps a [`SharePickerModel`], applies each
//! [`SharePickerEvent`] to it and starts the share on
//! [`SharePickerEvent::Share`]. On the Region tab the cards are the displays
//! and Share reads "Select region": the host checks
//! [`SharePickerModel::region_display`] and opens the
//! [`crate::RegionOverlay`] on that display (PAR-053). The board's system
//! audio and Optimise for options are left out: the capture layer cannot
//! capture sound or change its profile. Each card shows a still of its source
//! where the host can take one (macOS 14+, refreshed at a low rate while the
//! picker is open), and an icon otherwise.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Div, FocusHandle, InteractiveElement as _, IntoElement, KeyDownEvent, ObjectFit,
    ParentElement as _, RenderImage, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window, div, img, prelude::*,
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
    /// A part of a display, picked on an overlay.
    Region,
}

/// A region of a display in points, display-local ((0, 0) is its top left).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// What to share: a display, a window or a region of a display, by the
/// system's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShareSource {
    Display(u32),
    Window(u32),
    Region { display: u32, rect: ShareRect },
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

/// A still of a source, taken by the host: packed BGRA,
/// `width * height * 4` bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShareThumbnail {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// The stills the cards show; equal when they are the same images.
#[derive(Clone, Default)]
struct Thumbnails(Vec<(ShareSource, Arc<RenderImage>)>);

impl PartialEq for Thumbnails {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self
                .0
                .iter()
                .zip(&other.0)
                .all(|(a, b)| a.0 == b.0 && a.1.id == b.1.id)
    }
}

impl Eq for Thumbnails {}

impl std::fmt::Debug for Thumbnails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(s, _)| s))
            .finish()
    }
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
    thumbnails: Thumbnails,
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
            thumbnails: Thumbnails::default(),
        }
    }

    /// The still shown for `source`, when one was taken.
    pub fn thumbnail(&self, source: ShareSource) -> Option<&Arc<RenderImage>> {
        self.thumbnails
            .0
            .iter()
            .find(|(s, _)| *s == source)
            .map(|(_, i)| i)
    }

    /// Stores new stills and hands back the ones they replace, for the host
    /// to release.
    pub fn set_thumbnails(
        &mut self,
        stills: Vec<(ShareSource, Arc<RenderImage>)>,
    ) -> Vec<Arc<RenderImage>> {
        let mut replaced = Vec::new();
        for (source, image) in stills {
            match self.thumbnails.0.iter_mut().find(|(s, _)| *s == source) {
                Some(slot) => replaced.push(std::mem::replace(&mut slot.1, image)),
                None => self.thumbnails.0.push((source, image)),
            }
        }
        replaced
    }

    /// Removes every still, for the host to release.
    pub fn take_thumbnails(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.thumbnails.0)
            .into_iter()
            .map(|(_, i)| i)
            .collect()
    }

    /// The sources the current tab lists, in listed order.
    pub fn tab_sources(&self) -> Vec<ShareSource> {
        match self.tab {
            ShareTab::Screen | ShareTab::Region => self
                .displays
                .iter()
                .map(|d| ShareSource::Display(d.id))
                .collect(),
            ShareTab::Window => self
                .windows
                .iter()
                .map(|w| ShareSource::Window(w.id))
                .collect(),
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
            ShareSource::Region { display, .. } => self.displays.iter().any(|d| d.id == display),
        }
    }

    fn first_in(&self, tab: ShareTab) -> Option<ShareSource> {
        match tab {
            ShareTab::Screen | ShareTab::Region => {
                self.displays.first().map(|d| ShareSource::Display(d.id))
            }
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
                    // Screen and Region both pick a display: keep the one
                    // already chosen.
                    let keep = matches!(tab, ShareTab::Screen | ShareTab::Region)
                        && matches!(self.tab, ShareTab::Screen | ShareTab::Region)
                        && matches!(self.selected, Some(ShareSource::Display(_)));
                    self.tab = tab;
                    if !keep {
                        self.selected = self.first_in(tab);
                    }
                }
            }
            SharePickerEvent::Select(s) => {
                // The Region tab picks among displays; a window or a ready
                // region is not a choice there.
                let fits = match self.tab {
                    ShareTab::Screen => !matches!(s, ShareSource::Region { .. }),
                    ShareTab::Window => matches!(s, ShareSource::Window(_)),
                    ShareTab::Region => matches!(s, ShareSource::Display(_)),
                };
                if fits && self.listed(s) {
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

    /// The display to select a region on: `Some` on the Region tab while a
    /// listed display is chosen. Share there means "open the overlay".
    pub fn region_display(&self) -> Option<u32> {
        match (self.tab, self.selected) {
            (ShareTab::Region, Some(ShareSource::Display(id)))
                if self.listed(ShareSource::Display(id)) =>
            {
                Some(id)
            }
            _ => None,
        }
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
            ShareSource::Region { display, .. } => {
                let n = self
                    .displays
                    .iter()
                    .position(|d| d.id == display)
                    .map_or(1, |i| i + 1);
                t!(l, "share-region-name", number = n).into_owned()
            }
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
                .text_size(metrics::font_size_lg())
                .font_weight(metrics::font_weight_semibold())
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
            tab(
                "share-tab-region",
                IconName::Crop,
                t!(l, "share-tab-region").into_owned(),
                ShareTab::Region,
            ),
        ],
        &colors,
    ));

    // One source: its still (or an icon) in a sunken frame, its name and detail, and the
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
            ShareSource::Region { .. } => SharedString::from(format!("share-region-{i}")),
        };
        let selector = id.to_string();
        let still = model.thumbnail(source);
        let thumb = div()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .overflow_hidden()
            .h(if tall || still.is_some() {
                metrics::SPACE_12
            } else {
                metrics::SPACE_10
            })
            .rounded(metrics::radius_sm())
            .border(metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .bg(tokens.bg_sunken);
        let thumb = match still {
            Some(image) => {
                let selector = format!("{selector}-thumbnail");
                thumb.child(
                    div()
                        .debug_selector(move || selector.clone())
                        .size_full()
                        .child(
                            img(image.clone())
                                .size_full()
                                .object_fit(ObjectFit::Contain),
                        ),
                )
            }
            None => thumb.child(
                Icon::new(icon)
                    .size(if tall {
                        metrics::ICON_SIZE_2XL
                    } else {
                        metrics::ICON_SIZE_XL
                    })
                    .color(colors.text_muted),
            ),
        };
        let label = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_3)
            .min_w_0()
            .text_size(if tall {
                metrics::font_size_md()
            } else {
                metrics::font_size_xs()
            })
            .font_weight(metrics::font_weight_semibold())
            .child(div().min_w_0().truncate().child(name.clone()))
            .children(detail.map(|d| {
                div()
                    .flex_none()
                    .text_size(metrics::font_size_xs())
                    .font_weight(metrics::font_weight_medium())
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
                .rounded(metrics::radius_lg())
                .border(metrics::border_width_hairline())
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
            .text_size(metrics::font_size_sm())
            .text_color(colors.text_muted)
            .child(text)
    };
    let sources: gpui::AnyElement = match (model.list, model.tab) {
        (ShareList::Loading, _) => note(t!(l, "share-loading").into_owned()).into_any_element(),
        (ShareList::Failed, _) => note(t!(l, "share-failed").into_owned()).into_any_element(),
        (ShareList::Ready, ShareTab::Screen | ShareTab::Region) if model.displays.is_empty() => {
            note(t!(l, "share-no-displays").into_owned()).into_any_element()
        }
        (ShareList::Ready, ShareTab::Window) if model.windows.is_empty() => {
            note(t!(l, "share-no-windows").into_owned()).into_any_element()
        }
        (ShareList::Ready, ShareTab::Screen | ShareTab::Region) => div()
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
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(label.clone()),
                    )
                    .children(hint.map(|h| {
                        div()
                            .text_size(metrics::font_size_xs())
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
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(tokens.border_subtle)
        .bg(tokens.bg_sunken)
        // Only a display share can hold Parla's own windows.
        .when(model.tab != ShareTab::Window, |d| {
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
    let region_tab = model.tab == ShareTab::Region;
    let share_label = match choice {
        _ if region_tab => t!(l, "share-select-region").into_owned(),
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
                .text_size(metrics::font_size_xs())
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
        .rounded(metrics::radius_xl())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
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

/// What the pill calls a share the system's own dialog picked ("your
/// screen"): the display or window is not known to Parla.
pub fn system_share_name(cx: &App) -> String {
    let l = i18n::Translate::localizer(cx);
    t!(l, "share-system-name").into_owned()
}

/// The pill shown while you share: a signal dot, "You are sharing Display 1"
/// and Stop. The host places it.
pub fn share_pill(
    name: &str,
    on_stop: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    pill(name, None, on_stop, cx)
}

/// [`share_pill`] for a region share: a "Change region" button before Stop
/// reopens the selection overlay.
pub fn share_pill_region(
    name: &str,
    on_change: impl Fn(&mut Window, &mut App) + 'static,
    on_stop: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    pill(name, Some(Box::new(on_change)), on_stop, cx)
}

type OnChange = Box<dyn Fn(&mut Window, &mut App)>;

fn pill(
    name: &str,
    on_change: Option<OnChange>,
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
        .rounded(metrics::radius_full())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.elevated_surface_background)
        .text_color(colors.text)
        .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
        .child(
            div()
                .flex_none()
                .size(metrics::SPACE_4)
                .rounded(metrics::radius_full())
                .bg(tokens.signal),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_semibold())
                .child(text),
        )
        .children(on_change.map(|f| {
            on_activate_app(
                button(
                    "share-change-region",
                    t!(l, "share-change-region").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                )
                .debug_selector(|| "share-change-region".to_string())
                .min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_0)
                .text_size(metrics::font_size_xs())
                .rounded(metrics::radius_full()),
                f,
            )
        }))
        .child(on_activate_app(
            crate::controls::danger_button_small("share-stop", stop, true, theme)
                .debug_selector(|| "share-stop".to_string())
                .rounded(metrics::radius_full()),
            on_stop,
        ))
}

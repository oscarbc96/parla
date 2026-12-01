//! The plugin browser (board PluginRegistry), opened from Settings › Plugins
//! with Browse plugins: Discover, Installed and Updates over the official
//! catalog, a category list with counts, a search field and one card per
//! plugin with its capability chips and Install, Installed or Update.
//!
//! It is a view over the Plugins page, like the theme editor over
//! Appearance, so the page keeps its per-plugin cards in reach and the
//! browser gets the width for a category column and two card columns.
//! Install and Update run the page's install consent flow.

use components::controls::{ButtonKind, button, compact};
use components::icon::{Icon, IconName};
use components::settings_controls::tag;
use components::text_input::{TextInput, TextInputEvent};
use gpui::{Context, Entity, Focusable as _, Subscription, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics};

use super::SettingsView;
use super::gif_page::{GithubExecState, InstallCard, PinnedCatalogPackaged};
use crate::plugins::PluginManager;
use crate::plugins::browser::{
    self, Action, Chip, Listing, Tab, category_counts, shown, tab_count,
};
use crate::plugins::exec::ExecResolver;
use crate::plugins::official::{self, OfficialKind};

const GH_PLUGIN: &str = "github-previewer";
const GH_PROGRAM: &str = "gh";

/// The browser's state while it is open.
#[derive(Default)]
pub(super) struct BrowserUi {
    tab: Tab,
    category: Option<OfficialKind>,
    /// The search field, made on first render.
    search: Option<Entity<TextInput>>,
    /// Why the last Install or Update failed, in the active language.
    pub(super) error: Option<String>,
    _subs: Vec<Subscription>,
}

/// The one-line description of official plugin `id`, in the active language.
fn about(id: &str, l: &i18n::Localizer) -> String {
    match id {
        "giphy" => t!(l, "plugin-browser-about-giphy").into_owned(),
        "klipy" => t!(l, "plugin-browser-about-klipy").into_owned(),
        GH_PLUGIN => t!(l, "plugin-browser-about-github-previewer").into_owned(),
        _ => String::new(),
    }
}

fn category_label(kind: OfficialKind, l: &i18n::Localizer) -> String {
    match kind {
        OfficialKind::Media => t!(l, "plugin-browser-category-media").into_owned(),
        OfficialKind::Renderer => t!(l, "plugin-browser-category-renderer").into_owned(),
    }
}

fn tab_label(tab: Tab, l: &i18n::Localizer) -> String {
    match tab {
        Tab::Discover => t!(l, "plugin-browser-tab-discover").into_owned(),
        Tab::Installed => t!(l, "plugin-browser-tab-installed").into_owned(),
        Tab::Updates => t!(l, "plugin-browser-tab-updates").into_owned(),
    }
}

fn chip_label(chip: &Chip, l: &i18n::Localizer) -> String {
    match chip {
        Chip::Network { hosts } => {
            t!(l, "plugin-browser-chip-network", count = *hosts).into_owned()
        }
        Chip::Reads(n) => t!(l, "plugin-browser-chip-reads", count = *n).into_owned(),
        Chip::Writes(n) => t!(l, "plugin-browser-chip-writes", count = *n).into_owned(),
        Chip::Exec { program, .. } => {
            t!(l, "plugin-browser-chip-exec", program = program.clone()).into_owned()
        }
        Chip::Panel => t!(l, "plugin-browser-chip-panel").into_owned(),
        Chip::Windows => t!(l, "plugin-browser-chip-windows").into_owned(),
        Chip::Storage => t!(l, "plugin-browser-chip-storage").into_owned(),
        Chip::Notifications => t!(l, "plugin-browser-chip-notifications").into_owned(),
        Chip::Clipboard => t!(l, "plugin-browser-chip-clipboard").into_owned(),
    }
}

/// The catalog as listings: installed versions from the manager (or a
/// pinned GitHub previewer state), chips from the installed manifest, else
/// the catalog's copy.
pub(super) fn listings(
    settings_file: &std::path::Path,
    l: &i18n::Localizer,
    cx: &gpui::App,
) -> Vec<Listing> {
    let manager = cx.try_global::<PluginManager>();
    let pinned = cx.try_global::<GithubExecState>();
    let packaged = cx.has_global::<PinnedCatalogPackaged>();
    official::all()
        .map(|o| {
            let latest = o
                .package
                .and_then(|p| semver::Version::parse(p.version).ok())
                .filter(|_| !packaged)
                .or_else(|| official::manifest(o.id).map(|m| m.version.clone()));
            let installed_manifest = manager.and_then(|m| m.installed_manifest(o.id));
            let installed = match (&installed_manifest, pinned) {
                (Some(m), _) => Some(m.version.clone()),
                (None, Some(p)) if o.id == GH_PLUGIN && p.installed => latest.clone(),
                _ => None,
            };
            let manifest = installed_manifest.or_else(|| official::manifest(o.id));
            Listing {
                id: o.id,
                title: o.title.to_owned(),
                description: about(o.id, l),
                kind: o.kind,
                available: o.package.is_some() || packaged,
                installed,
                latest,
                chips: manifest.map(|m| browser::chips(&m)).unwrap_or_default(),
                missing_programs: missing_programs(o.id, o.kind, settings_file, pinned),
            }
        })
        .collect()
}

/// The programs renderer plugin `id` declares (in the catalog's manifest)
/// that do not resolve: the same check the page's own card and
/// `PluginManager::prepare_install` make. A pinned GitHub previewer state
/// answers for `gh` instead of the machine's `PATH`.
fn missing_programs(
    id: &str,
    kind: OfficialKind,
    settings_file: &std::path::Path,
    pinned: Option<&GithubExecState>,
) -> Vec<String> {
    if kind != OfficialKind::Renderer {
        return Vec::new();
    }
    let Some(manifest) = official::manifest(id) else {
        return Vec::new();
    };
    let resolver = ExecResolver::new(settings_file);
    manifest
        .capabilities
        .exec
        .iter()
        .map(|rule| rule.program.clone())
        .filter(|program| match pinned {
            Some(p) if id == GH_PLUGIN && program == GH_PROGRAM => p.detected.is_none(),
            _ => resolver.resolve(id, program).is_none(),
        })
        .collect()
}

/// One capability chip (the browser's and the Plugins page's cards): the
/// danger colours when it acts as the user.
pub(super) fn capability_chip(chip: &Chip, l: &i18n::Localizer, cx: &gpui::App) -> gpui::Div {
    let theme = cx.theme();
    let colors = theme.colors();
    let tokens = themes::parla_tokens(theme);
    let (bg, fg) = if chip.writes() {
        (tokens.danger_soft, theme.status().error)
    } else {
        (tokens.bg_sunken, colors.text_muted)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(metrics::SPACE_7)
        .px(metrics::SPACE_3)
        .rounded(metrics::RADIUS_2XS)
        .bg(bg)
        .text_color(fg)
        .font_family(components::live_settings::code_font(cx))
        .text_size(metrics::FONT_SIZE_2XS)
        .font_weight(metrics::FONT_WEIGHT_MEDIUM)
        .child(chip_label(chip, l))
}

impl SettingsView {
    /// Whether the plugin browser is open (over the Plugins page).
    pub fn plugin_browser_open(&self) -> bool {
        self.plugin_browser.is_some()
    }

    /// Opens the browser on Discover (the visual tests open it this way).
    pub fn with_plugin_browser(mut self) -> Self {
        self.plugin_browser = Some(BrowserUi::default());
        self
    }

    pub(super) fn open_plugin_browser(&mut self, cx: &mut Context<Self>) {
        self.plugin_browser = Some(BrowserUi::default());
        cx.notify();
    }

    fn close_plugin_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.plugin_browser = None;
        if let Some(focus) = self.focus.clone() {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// The search field, made once per opening.
    fn browser_search(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> Entity<TextInput> {
        if let Some(search) = self.plugin_browser.as_ref().and_then(|b| b.search.clone()) {
            return search;
        }
        let search = cx.new(TextInput::new);
        let placeholder = t!(l, "plugin-browser-search").into_owned();
        search.update(cx, |t, _| {
            t.set_single_line(true);
            t.set_placeholder(placeholder);
        });
        let sub = cx.subscribe(&search, |_, _, _: &TextInputEvent, cx| cx.notify());
        let ui = self.plugin_browser.get_or_insert_with(BrowserUi::default);
        ui.search = Some(search.clone());
        ui._subs.push(sub);
        search
    }

    /// Replaces the browser's search text (tests).
    pub fn set_plugin_search(&mut self, q: &str, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        let search = self.browser_search(&l, cx);
        search.update(cx, |t, cx| t.set_text(q, cx));
        cx.notify();
    }

    fn browser_install(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if cx.try_global::<PluginManager>().is_none() {
            let l = i18n::gpui::localizer(cx);
            let ui = self.plugin_browser.get_or_insert_with(BrowserUi::default);
            ui.error = Some(t!(l, "plugin-browser-install-failed").into_owned());
            cx.notify();
            return;
        }
        self.ask_install(id.to_owned(), InstallCard::Browser, window, cx);
    }

    pub(super) fn plugin_browser_page(
        &mut self,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        // Installed plugins from an earlier session: load them once.
        self.prime_gif_keys(cx);
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let danger = cx.theme().status().error;
        let subtle = tokens.text_subtle;
        let search = self.browser_search(l, cx);
        let (tab, category, error) = self
            .plugin_browser
            .as_ref()
            .map(|b| (b.tab, b.category, b.error.clone()))
            .unwrap_or_default();
        let query = search.read(cx).text().to_string();
        let all = listings(&self.path, l, cx);

        // The nav: the three tabs, then the categories, then the source line.
        let row = |id: String, label: String, count: usize, on: bool| {
            let selector = id.clone();
            div()
                .id(gpui::SharedString::from(id))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap(metrics::SPACE_4)
                .h(metrics::SPACE_9)
                .px(metrics::LAYOUT_SETTINGS_INSET)
                .rounded(metrics::RADIUS_CHROME)
                .text_size(metrics::FONT_SIZE_SM)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(move |s| {
                    s.border_color(gpui::transparent_black())
                        .shadow(components::controls::ring(&colors))
                })
                .role(gpui::Role::Tab)
                .aria_selected(on)
                .when(on, |d| {
                    d.bg(colors.accent_soft)
                        .text_color(tokens.accent_soft_text)
                        .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                })
                .when(!on, |d| {
                    d.text_color(colors.text_muted)
                        .hover(|h| h.bg(colors.element_hover))
                })
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(
                    div()
                        .flex_none()
                        .text_size(metrics::FONT_SIZE_XS)
                        .text_color(subtle)
                        .child(count.to_string()),
                )
        };
        let mut nav = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_PLUGIN_BROWSER_NAV)
            .gap(metrics::SPACE_1);
        for t in Tab::ALL {
            let el = row(
                format!("plugin-browser-tab-{}", t.id()),
                tab_label(t, l),
                tab_count(&all, t),
                t == tab,
            );
            nav = nav.child(self.wire(el, cx, move |v, _, cx| {
                if let Some(b) = v.plugin_browser.as_mut() {
                    b.tab = t;
                }
                cx.notify();
            }));
        }
        nav = nav.child(
            div()
                .pt(metrics::SPACE_6)
                .pb(metrics::SPACE_3)
                .px(metrics::LAYOUT_SETTINGS_INSET)
                .text_size(metrics::FONT_SIZE_2XS)
                .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                .text_color(subtle)
                .child(t!(l, "plugin-browser-categories").into_owned()),
        );
        for (kind, count) in category_counts(&all, tab, &query) {
            let el = row(
                format!("plugin-browser-category-{}", browser::category_id(kind)),
                category_label(kind, l),
                count,
                category == Some(kind),
            );
            // A second click on the selected category shows them all again.
            nav = nav.child(self.wire(el, cx, move |v, _, cx| {
                if let Some(b) = v.plugin_browser.as_mut() {
                    b.category = (b.category != Some(kind)).then_some(kind);
                }
                cx.notify();
            }));
        }
        nav = nav.child(
            div()
                .pt(metrics::SPACE_6)
                .px(metrics::LAYOUT_SETTINGS_INSET)
                .text_size(metrics::FONT_SIZE_XS)
                .text_color(subtle)
                .child(t!(l, "plugin-browser-source").into_owned()),
        );

        // The search field.
        let focused = search.read(cx).focus_handle(cx).is_focused(window);
        let field = div()
            .debug_selector(|| "plugin-browser-search".into())
            .flex()
            .items_center()
            .gap(metrics::SPACE_3)
            .h(metrics::LAYOUT_INPUT_MIN)
            .px(metrics::SPACE_4)
            .rounded(metrics::RADIUS_MD)
            .border_1()
            .border_color(tokens.border_control)
            .bg(colors.surface_background)
            .text_size(metrics::FONT_SIZE_SM)
            .when(focused, |d| {
                d.border_color(gpui::transparent_black())
                    .shadow(components::controls::ring(&colors))
            })
            .child(
                Icon::new(IconName::Search)
                    .size(metrics::ICON_SIZE_BASE)
                    .color(subtle),
            )
            .child(div().flex_1().min_w_0().child(search));

        // The cards, two to a row.
        let list = shown(&all, tab, category, &query);
        let body: gpui::AnyElement = if list.is_empty() {
            let (title, hint) = if !query.trim().is_empty() || category.is_some() {
                (
                    t!(l, "plugin-browser-empty-title"),
                    t!(l, "plugin-browser-empty-hint"),
                )
            } else if tab == Tab::Updates {
                (
                    t!(l, "plugin-browser-updates-empty-title"),
                    t!(l, "plugin-browser-updates-empty-hint"),
                )
            } else {
                (
                    t!(l, "plugin-browser-installed-empty-title"),
                    t!(l, "plugin-browser-installed-empty-hint"),
                )
            };
            components::controls::empty_state(title.into_owned(), hint.into_owned(), &colors)
                .debug_selector(|| "plugin-browser-empty".into())
                .into_any_element()
        } else {
            let mut grid = div().grid().grid_cols(2).gap(metrics::SPACE_5);
            for listing in list {
                grid = grid.child(self.browser_card(listing, l, cx));
            }
            grid.into_any_element()
        };

        let back = Self::ghost_button(
            "plugin-browser-back",
            Some(IconName::ArrowLeft),
            t!(l, "plugin-browser-back").into_owned(),
            &colors,
        );
        let back = self.wire(back, cx, |v, window, cx| v.close_plugin_browser(window, cx));

        div()
            .debug_selector(|| "plugin-browser".into())
            .flex()
            .flex_col()
            .gap(metrics::SPACE_6)
            .pb(metrics::SPACE_8)
            .child(div().flex().child(back))
            .child(Self::page_header(
                t!(l, "plugin-browser-title").into_owned(),
                Some(t!(l, "plugin-browser-subtitle").into_owned()),
                &colors,
            ))
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_8)
                    .child(nav)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(metrics::SPACE_6)
                            .child(field)
                            .children(error.map(|e| {
                                div()
                                    .debug_selector(|| "plugin-browser-error".into())
                                    .text_size(metrics::FONT_SIZE_SM)
                                    .text_color(danger)
                                    .child(e)
                            }))
                            .child(body),
                    ),
            )
    }

    /// One plugin's card: icon tile, name, Official, description, chips and
    /// its button.
    fn browser_card(
        &self,
        listing: &Listing,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = themes::parla_tokens(&theme);
        let id = listing.id;
        let (icon, tile, ink) = match listing.kind {
            OfficialKind::Media => (IconName::Gif, colors.accent_soft, tokens.accent_soft_text),
            OfficialKind::Renderer => (IconName::Link, tokens.info_soft, tokens.info),
        };
        let action: gpui::AnyElement = match listing.action() {
            Action::Install | Action::Update => {
                let label = if listing.action() == Action::Update {
                    let version = listing
                        .latest
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    t!(l, "plugin-browser-update", version = version).into_owned()
                } else {
                    t!(l, "plugin-browser-install").into_owned()
                };
                self.wire(
                    compact(button(
                        format!("plugin-browser-{id}-install"),
                        label,
                        ButtonKind::Primary,
                        true,
                        &colors,
                    ))
                    .debug_selector(move || format!("plugin-browser-{id}-install")),
                    cx,
                    move |v, window, cx| v.browser_install(id, window, cx),
                )
                .into_any_element()
            }
            Action::MissingProgram => {
                let label = if listing.installed.is_some() {
                    let version = listing
                        .latest
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    t!(l, "plugin-browser-update", version = version).into_owned()
                } else {
                    t!(l, "plugin-browser-install").into_owned()
                };
                // Disabled like the page card's Install until the program
                // resolves; the selector names the state for tests.
                compact(button(
                    format!("plugin-browser-{id}-install"),
                    label,
                    ButtonKind::Primary,
                    false,
                    &colors,
                ))
                .debug_selector(move || format!("plugin-browser-{id}-install-disabled"))
                .into_any_element()
            }
            Action::Installed => compact(button(
                format!("plugin-browser-{id}-installed"),
                t!(l, "plugin-browser-installed").into_owned(),
                ButtonKind::Secondary,
                false,
                &colors,
            ))
            .debug_selector(move || format!("plugin-browser-{id}-installed"))
            .into_any_element(),
            Action::Unavailable => tag(
                t!(l, "plugin-browser-unavailable").into_owned(),
                tokens.warning_soft,
                colors.text,
            )
            .into_any_element(),
        };
        let chips = listing
            .chips
            .iter()
            .map(|chip| capability_chip(chip, l, cx));
        div()
            .debug_selector(move || format!("plugin-browser-card-{id}"))
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .p(metrics::SPACE_6)
            .rounded(metrics::RADIUS_LG)
            .border_1()
            .border_color(colors.border)
            .bg(colors.surface_background)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_5)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(metrics::LAYOUT_ICON_TILE)
                            .rounded(metrics::RADIUS_MD)
                            .bg(tile)
                            .child(Icon::new(icon).size(metrics::ICON_SIZE_MD).color(ink)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap(metrics::SPACE_2)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(metrics::SPACE_3)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(metrics::FONT_SIZE_MD)
                                            .font_weight(metrics::FONT_WEIGHT_SEMIBOLD)
                                            .child(listing.title.clone()),
                                    )
                                    .child(tag(
                                        t!(l, "plugin-browser-official").into_owned(),
                                        tokens.info_soft,
                                        colors.text,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(metrics::FONT_SIZE_XS)
                                    .text_color(colors.text_muted)
                                    .child(listing.description.clone()),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(metrics::SPACE_2)
                    .children(chips),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(metrics::SPACE_4)
                    .child(
                        div()
                            .text_size(metrics::FONT_SIZE_XS)
                            .text_color(tokens.text_subtle)
                            .child(category_label(listing.kind, l)),
                    )
                    .child(action),
            )
            .children((listing.action() == Action::MissingProgram).then(|| {
                div()
                    .debug_selector(move || format!("plugin-browser-{id}-missing"))
                    .text_size(metrics::FONT_SIZE_XS)
                    .text_color(colors.text_muted)
                    .child(
                        t!(
                            l,
                            "plugin-browser-program-missing",
                            program = listing.missing_programs.join(", ")
                        )
                        .into_owned(),
                    )
            }))
    }
}

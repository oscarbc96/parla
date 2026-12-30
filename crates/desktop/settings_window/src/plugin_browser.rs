//! The plugin store (board PluginRegistry), opened from Settings › Plugins
//! with Browse plugins: a full-height column with Discover, Installed and
//! Updates over the official catalog and the categories with counts, then a
//! toolbar (search, Install from file…) over a grid of cards, each with its
//! glyph, byline, capability chips, category and Install, Installed or
//! Update.
//!
//! It fills the Settings content pane like the theme editor over
//! Appearance; Back (or the Settings nav's Plugins) returns to the page.
//! Install and Update run the page's install consent flow, Install from
//! file… the page's own file flow.

use components::a11y::Named as _;
use components::controls::{ButtonKind, button, button_frame, compact};
use components::icon::{Icon, IconName};
use components::settings_controls::tag;
use components::text_input::{TextInput, TextInputEvent};
use gpui::{Context, Entity, Focusable as _, Subscription, Window, div, prelude::*};
use themes::{ActiveTheme as _, metrics};

use super::SettingsView;
use super::gif_page::{
    GithubExecState, InstallCard, InstallState, PinnedCatalogPackaged, PinnedPackagedVersion,
    install_button,
};
use crate::plugins::PluginManager;
use crate::plugins::browser::{
    self, Action, Chip, Listing, Tab, category_counts, shown, tab_count,
};
use crate::plugins::exec::ExecResolver;
use crate::plugins::official::{self, OfficialKind};

const GH_PLUGIN: &str = "github";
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
    /// The plugin index is being fetched (it was missing when the browser
    /// opened): the cards wait behind a spinner.
    index_loading: bool,
    _subs: Vec<Subscription>,
}

/// The one-line description of official plugin `id`, from the plugin's own
/// catalog, in the active language.
fn about(id: &str, l: &i18n::Localizer) -> String {
    client_plugin_host::i18n::text(l, id, "about")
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
        Chip::NetworkWildcard { domains } => {
            t!(l, "plugin-browser-chip-network-wildcard", count = *domains).into_owned()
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
/// pinned GitHub state), chips from the installed manifest, else
/// the catalog's copy.
pub(super) fn listings(
    settings_file: &std::path::Path,
    l: &i18n::Localizer,
    cx: &gpui::App,
) -> Vec<Listing> {
    let manager = cx.try_global::<PluginManager>();
    let pinned = cx.try_global::<GithubExecState>();
    let packaged = cx.has_global::<PinnedCatalogPackaged>();
    let pinned_version = cx.try_global::<PinnedPackagedVersion>();
    let plugins = cx
        .try_global::<settings::SettingsStore>()
        .map(|s| s.current().plugins.clone())
        .unwrap_or_default();
    official::all()
        .map(|o| {
            let package = manager.and_then(|m| m.package(o.id, &plugins));
            let entry = plugins.entry(o.id).cloned().unwrap_or_default();
            let available = package.is_some() || packaged;
            let latest = package
                .map(|p| p.version)
                .filter(|_| !packaged)
                .or_else(|| match pinned_version {
                    Some(pin) => Some(pin.0.clone()),
                    None => official::manifest(o.id).map(|m| m.version.clone()),
                });
            let installed_manifest = manager.and_then(|m| m.installed_manifest(o.id));
            let installed = match (&installed_manifest, pinned) {
                (Some(m), _) => Some(m.version.clone()),
                (None, Some(p)) if o.id == GH_PLUGIN && p.installed => latest.clone(),
                _ => None,
            };
            let manifest = installed_manifest.or_else(|| official::manifest(o.id));
            let author = manifest
                .as_ref()
                .filter(|m| !m.authors.is_empty())
                .map(|m| m.authors.join(", "));
            Listing {
                id: o.id,
                title: o.title.to_owned(),
                description: about(o.id, l),
                kind: o.kind,
                available,
                installed,
                latest,
                newest: super::plugin_versions::channel_versions(o.id, &plugins, cx)
                    .into_iter()
                    .next(),
                chips: manifest.map(|m| browser::chips(&m)).unwrap_or_default(),
                author,
                glyph: o.glyph,
                pinned: entry.pin.as_deref().and_then(|p| p.parse().ok()),
                channel: entry.channel,
                missing_programs: missing_programs(o.id, o.kind, settings_file, pinned),
            }
        })
        .collect()
}

/// The programs renderer plugin `id` declares (in the catalog's manifest)
/// that do not resolve: the same check the page's own card and
/// `PluginManager::prepare_install` make. A pinned GitHub state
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
        .h(metrics::text_rows(
            metrics::SPACE_7,
            &[metrics::font_size_2xs()],
        ))
        .px(metrics::SPACE_3)
        .rounded(metrics::radius_2xs())
        .bg(bg)
        .text_color(fg)
        .font_family(components::live_settings::code_font(cx))
        .text_size(metrics::font_size_2xs())
        .font_weight(metrics::font_weight_medium())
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

    /// Marks official plugin `id` as installing, so its Install button spins
    /// and the others wait (the visual tests draw this frame).
    pub fn with_installing_plugin(mut self, id: &str) -> Self {
        self.install_busy = Some(super::gif_page::InstallBusy::Plugin(id.to_owned()));
        self
    }

    pub(super) fn open_plugin_browser(&mut self, cx: &mut Context<Self>) {
        self.plugin_browser = Some(BrowserUi::default());
        self.fetch_missing_index(cx);
        cx.notify();
    }

    /// Fetches the plugin index once when the browser opens without one
    /// (offline at launch with nothing cached), so the cards list what the
    /// catalog offers. One task, no retry: it ends the spinner whether or not
    /// an index came.
    fn fetch_missing_index(&mut self, cx: &mut Context<Self>) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        if !manager.index_expected_but_missing() {
            return;
        }
        if let Some(ui) = self.plugin_browser.as_mut() {
            ui.index_loading = true;
        }
        let handle = crate::runtime::handle(cx);
        cx.spawn(async move |this, cx| {
            let future = {
                let manager = manager.clone();
                async move { manager.refresh_index().await }
            };
            match handle {
                Some(handle) => {
                    handle.spawn(future).await.ok();
                }
                None => future.await,
            }
            this.update(cx, |v, cx| {
                if let Some(ui) = v.plugin_browser.as_mut() {
                    ui.index_loading = false;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
        self.ask_install(id.to_owned(), InstallCard::Browser, None, window, cx);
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
        let (tab, category, error, index_loading) = self
            .plugin_browser
            .as_ref()
            .map(|b| (b.tab, b.category, b.error.clone(), b.index_loading))
            .unwrap_or_default();
        // An expired signed index stops installs and updates; say so once
        // at the top (checked now, no timer).
        let expired = cx
            .try_global::<PluginManager>()
            .is_some_and(|m| m.index_expired());
        let error = error
            .or_else(|| self.plugin_file_error())
            .or_else(|| expired.then(|| t!(l, "plugin-install-error-index-expired").into_owned()));
        let query = search.read(cx).text().to_string();
        let all = listings(&self.path, l, cx);

        // The store column: the heading with the way back, the three tabs,
        // the categories, then the source line at the bottom.
        let a11y = self.a11y;
        let row = |id: String, icon: IconName, label: String, count: usize, on: bool| {
            let selector = id.clone();
            let ink = if on {
                tokens.accent_soft_text
            } else {
                colors.text_muted
            };
            div()
                .id(gpui::SharedString::from(id))
                .debug_selector(move || selector.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_5)
                .h(metrics::SPACE_9)
                .px(metrics::LAYOUT_SETTINGS_INSET)
                .rounded(metrics::radius_chrome())
                .text_size(metrics::font_size_sm())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(move |s| {
                    s.border_color(gpui::transparent_black())
                        .shadow(components::controls::ring(&colors))
                })
                .role(gpui::Role::Tab)
                .aria_selected(on)
                .when(a11y, |el| el.aria_label(label.clone()))
                .text_color(ink)
                .when(on, |d| {
                    d.bg(colors.accent_soft)
                        .font_weight(metrics::font_weight_semibold())
                })
                .when(!on, |d| d.hover(|h| h.bg(colors.element_hover)))
                .child(Icon::new(icon).size(metrics::ICON_SIZE_MD).color(ink))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .child(
                    div()
                        .flex_none()
                        .text_size(metrics::font_size_xs())
                        .font_weight(metrics::font_weight_regular())
                        .text_color(subtle)
                        .child(count.to_string()),
                )
        };
        let this = cx.entity();
        let back = components::controls::icon_button(
            "plugin-browser-back",
            IconName::ArrowLeft,
            t!(l, "plugin-browser-back").into_owned(),
            &colors,
            move |window, cx| this.update(cx, |v, cx| v.close_plugin_browser(window, cx)),
        )
        .debug_selector(|| "plugin-browser-back".into());
        let mut nav = div()
            .id("plugin-browser-nav")
            .debug_selector(|| "plugin-browser-nav".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_PLUGIN_BROWSER_NAV)
            .h_full()
            .overflow_y_scroll()
            .gap(metrics::SPACE_1)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_7)
            .bg(colors.surface_background)
            .border_r(metrics::border_width_hairline())
            .border_color(colors.border)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::SPACE_2)
                    .pb(metrics::SPACE_5)
                    .child(back)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(metrics::font_size_2xl())
                            .font_weight(metrics::font_weight_semibold())
                            .text_color(colors.text)
                            .child(t!(l, "plugin-browser-title").into_owned()),
                    ),
            );
        for t in Tab::ALL {
            let el = row(
                format!("plugin-browser-tab-{}", t.id()),
                t.icon(),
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
                .flex_none()
                .pt(metrics::SPACE_6)
                .pb(metrics::SPACE_3)
                .px(metrics::LAYOUT_SETTINGS_INSET)
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_semibold())
                .text_color(subtle)
                .child(
                    t!(l, "plugin-browser-categories")
                        .into_owned()
                        .to_uppercase(),
                ),
        );
        for (kind, count) in category_counts(&all, tab, &query) {
            let el = row(
                format!("plugin-browser-category-{}", browser::category_id(kind)),
                browser::category_icon(kind),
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
        nav = nav.child(div().flex_1()).child(
            div()
                .debug_selector(|| "plugin-browser-source".into())
                .flex_none()
                .pt(metrics::SPACE_6)
                .px(metrics::LAYOUT_SETTINGS_INSET)
                .text_size(metrics::font_size_xs())
                .text_color(subtle)
                .child(t!(l, "plugin-browser-source").into_owned()),
        );

        // The toolbar: the search field and Install from file.
        let focused = search.read(cx).focus_handle(cx).is_focused(window);
        let field = div()
            .debug_selector(|| "plugin-browser-search".into())
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(metrics::SPACE_3)
            .h(metrics::LAYOUT_INPUT_MIN)
            .px(metrics::SPACE_4)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(tokens.border_control)
            .bg(colors.surface_background)
            .text_size(metrics::font_size_sm())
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
        // The Plugins page's own Install from file flow (an unverified file).
        let file_state = self.file_install_state();
        // Same size as before: only the folder glyph turns into the spinner.
        let file_glyph: gpui::AnyElement = if file_state == InstallState::Busy {
            components::Spinner::new(
                "plugin-browser-install-file-spinner",
                t!(l, "plugin-install-working").into_owned(),
                metrics::ICON_SIZE_BASE,
            )
            .color(colors.text)
            .into_any_element()
        } else {
            Icon::new(IconName::Folder)
                .size(metrics::ICON_SIZE_BASE)
                .color(colors.text)
                .into_any_element()
        };
        let from_file = button_frame(
            "plugin-browser-install-file",
            ButtonKind::Secondary,
            file_state == InstallState::Idle,
            &colors,
        )
        .debug_selector(|| "plugin-browser-install-file".into())
        .when(self.a11y, |el| {
            el.a11y_button(true, || t!(l, "settings-plugins-install-file").into_owned())
        })
        .flex_none()
        .gap(metrics::SPACE_3)
        .text_size(metrics::font_size_sm())
        .child(file_glyph)
        .child(t!(l, "settings-plugins-install-file").into_owned());
        let from_file = if file_state == InstallState::Idle {
            self.wire(from_file, cx, |v, window, cx| {
                v.pick_plugin_file(window, cx)
            })
        } else {
            from_file
        };

        // The cards: two to a row at the default size, three when wide.
        let list = shown(&all, tab, category, &query);
        let body: gpui::AnyElement = if index_loading {
            div()
                .debug_selector(|| "plugin-browser-index-loading".into())
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .py(metrics::SPACE_9)
                .child(
                    components::Spinner::new(
                        "plugin-browser-index-spinner",
                        t!(l, "plugin-browser-loading").into_owned(),
                        metrics::ICON_SIZE_XL,
                    )
                    .color(colors.text_muted),
                )
                .into_any_element()
        } else if list.is_empty() {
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
            let columns = browser::grid_columns(f32::from(window.viewport_size().width));
            let mut grid = div()
                .grid()
                .grid_cols(columns)
                .gap(metrics::LAYOUT_INLINE_GAP);
            for listing in list {
                grid = grid.child(self.browser_card(listing, l, cx));
            }
            grid.into_any_element()
        };

        div()
            .debug_selector(|| "plugin-browser".into())
            .flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(nav)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .gap(metrics::SPACE_6)
                    .pt(metrics::SPACE_7)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(metrics::LAYOUT_TIGHT_GAP)
                            .px(metrics::SPACE_8)
                            .child(field)
                            .child(from_file),
                    )
                    .children(error.map(|e| {
                        div()
                            .debug_selector(|| "plugin-browser-error".into())
                            .flex_none()
                            .px(metrics::SPACE_8)
                            .text_size(metrics::font_size_sm())
                            .text_color(danger)
                            .child(e)
                    }))
                    .child(
                        div()
                            .id("plugin-browser-cards")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .px(metrics::SPACE_8)
                            .pb(metrics::SPACE_8)
                            .child(body),
                    ),
            )
    }

    /// One plugin's card (board PluginRegistry `.pc`): its glyph tile, name
    /// and byline, description, capability chips, then the category chip
    /// and its button.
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
        let action: gpui::AnyElement = match listing.action() {
            Action::Install | Action::Update => {
                let label = match listing.update_to() {
                    Some(version) => {
                        t!(l, "plugin-browser-update", version = version.to_string()).into_owned()
                    }
                    None => t!(l, "plugin-browser-install").into_owned(),
                };
                let state = self.install_state(id);
                let button = install_button(
                    format!("plugin-browser-{id}-install"),
                    label,
                    ButtonKind::Primary,
                    true,
                    state,
                    "",
                    l,
                    &colors,
                );
                if state == InstallState::Idle {
                    self.wire(button, cx, move |v, window, cx| {
                        v.browser_install(id, window, cx)
                    })
                    .into_any_element()
                } else {
                    button.into_any_element()
                }
            }
            Action::MissingProgram => {
                let label = match listing.update_to() {
                    Some(version) => {
                        t!(l, "plugin-browser-update", version = version.to_string()).into_owned()
                    }
                    None => t!(l, "plugin-browser-install").into_owned(),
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
            // Disabled, with a check (board: `btn-sm` disabled).
            Action::Installed => compact(button_frame(
                format!("plugin-browser-{id}-installed"),
                ButtonKind::Secondary,
                false,
                &colors,
            ))
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "plugin-browser-installed").into_owned())
            })
            .debug_selector(move || format!("plugin-browser-{id}-installed"))
            .gap(metrics::SPACE_2)
            .child(
                Icon::new(IconName::Check)
                    .size(metrics::ICON_SIZE_SM)
                    .color(colors.text_muted),
            )
            .child(t!(l, "plugin-browser-installed").into_owned())
            .into_any_element(),
            Action::Unavailable => tag(
                t!(l, "plugin-browser-unavailable").into_owned(),
                tokens.warning_soft,
                colors.text,
            )
            .into_any_element(),
        };
        // The installed version and channel, read-only: the controls live
        // on the Settings plugin cards.
        let installed_line = listing.installed.as_ref().map(|version| {
            let channel = match listing.channel {
                settings::PluginChannel::Stable => t!(l, "plugin-browser-channel-stable"),
                settings::PluginChannel::Beta => t!(l, "plugin-browser-channel-beta"),
            }
            .into_owned();
            let version_text = version.to_string();
            let text = if listing.pinned.as_ref() == Some(version) {
                t!(
                    l,
                    "plugin-browser-version-line-pinned",
                    version = version_text,
                    channel = channel
                )
            } else {
                t!(
                    l,
                    "plugin-browser-version-line",
                    version = version_text,
                    channel = channel
                )
            }
            .into_owned();
            div()
                .text_size(metrics::font_size_xs())
                .text_color(tokens.text_subtle)
                .debug_selector(move || format!("plugin-browser-{id}-version"))
                .child(text)
        });
        let byline = match &listing.author {
            Some(author) => t!(l, "plugin-browser-byline", author = author.clone()).into_owned(),
            None => t!(l, "plugin-browser-official").into_owned(),
        };
        let chips = listing
            .chips
            .iter()
            .map(|chip| capability_chip(chip, l, cx));
        // The category as a neutral bordered chip (board `.chip`).
        let category = div()
            .debug_selector(move || format!("plugin-browser-{id}-category"))
            .flex()
            .flex_none()
            .items_center()
            .h(metrics::ruled_rows(
                metrics::LAYOUT_ICON_BUTTON_SM,
                &[metrics::font_size_xs()],
                metrics::border_width_hairline() * 2.0,
            ))
            .px(metrics::SPACE_5)
            .rounded(metrics::radius_full())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(tokens.bg_sunken)
            .text_color(colors.text_muted)
            .text_size(metrics::font_size_xs())
            .font_weight(metrics::font_weight_medium())
            .child(category_label(listing.kind, l));
        div()
            .debug_selector(move || format!("plugin-browser-card-{id}"))
            .flex()
            .flex_col()
            .h_full()
            .gap(metrics::LAYOUT_TIGHT_GAP)
            .p(metrics::SPACE_6)
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap(metrics::SPACE_5)
                    .child(
                        // A solid tile with the plugin's own glyph.
                        div()
                            .debug_selector(move || format!("plugin-browser-{id}-tile"))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(metrics::LAYOUT_PLUGIN_CARD_TILE)
                            .rounded(metrics::radius_control_lg())
                            .bg(colors.element_background)
                            .child(
                                Icon::new(listing.glyph)
                                    .size(metrics::ICON_SIZE_XL)
                                    .color(colors.text_on_accent),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(metrics::font_size_md())
                                    .font_weight(metrics::font_weight_semibold())
                                    .child(listing.title.clone()),
                            )
                            .child(
                                div()
                                    .debug_selector(move || format!("plugin-browser-{id}-byline"))
                                    .truncate()
                                    .text_size(metrics::font_size_xs())
                                    .text_color(tokens.text_subtle)
                                    .child(byline),
                            ),
                    ),
            )
            .child(
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(listing.description.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(metrics::SPACE_2)
                    .children(chips),
            )
            .children(installed_line)
            .child(
                // Pinned to the card's bottom, so the footers of a row line
                // up (the grid stretches every card to the row's height).
                div()
                    .flex()
                    .flex_none()
                    .mt_auto()
                    .items_center()
                    .justify_between()
                    .gap(metrics::SPACE_4)
                    .child(category)
                    .child(div().flex_none().child(action)),
            )
            .children((listing.action() == Action::MissingProgram).then(|| {
                div()
                    .debug_selector(move || format!("plugin-browser-{id}-missing"))
                    .text_size(metrics::font_size_xs())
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

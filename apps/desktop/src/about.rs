//! About window: version, licence, the non-affiliation notice and links.

use std::path::PathBuf;

use gpui::{App, Bounds, Context, IntoElement, Render, Window, div, prelude::*, size};
use themes::ActiveTheme;

pub const WEBSITE_URL: &str = "https://justparla.com/";
pub const DOCS_URL: &str = "https://justparla.com/docs/";
pub const SOURCE_URL: &str = "https://github.com/oscarbc96/parla";
/// GitHub Releases, where release-please writes each version's notes.
pub const RELEASES_URL: &str = "https://github.com/oscarbc96/parla/releases";
pub const NOTICE_URL: &str = "https://github.com/oscarbc96/parla/blob/main/NOTICE";
pub const PRIVACY_URL: &str = "https://justparla.com/docs/privacy/";
pub const TERMS_URL: &str = "https://justparla.com/docs/terms/";
pub const SECURITY_URL: &str = "https://github.com/oscarbc96/parla/blob/main/SECURITY.md";
pub const LICENCE_URL: &str = "https://github.com/oscarbc96/parla/blob/main/LICENSE";

/// The build this binary came from: "commit · commit date · target triple"
/// (`build.rs`); a part the build could not tell is left out.
pub fn build_info() -> String {
    [
        env!("PARLA_BUILD_COMMIT"),
        env!("PARLA_BUILD_DATE"),
        env!("PARLA_BUILD_TARGET"),
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
    .collect::<Vec<_>>()
    .join(" \u{b7} ")
}

/// URL for third-party licences: the bundled NOTICE file if present, else the
/// repository NOTICE.
pub fn licences_url() -> String {
    if let Some(path) = bundled_notice_path() {
        return format!("file://{}", path.display());
    }
    NOTICE_URL.to_string()
}

fn bundled_notice_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for candidate in [
        dir.join("NOTICE"),
        dir.join("../Resources/NOTICE"),
        dir.join("../../Resources/NOTICE"),
    ] {
        if candidate.is_file() {
            return candidate.canonicalize().ok().or(Some(candidate));
        }
    }
    None
}

#[derive(Clone)]
pub struct Link {
    pub label: String,
    pub url: String,
}

/// The labelled links shown in the About window, in the board's order.
pub fn about_links(l: &i18n::Localizer) -> Vec<Link> {
    vec![
        Link {
            label: t!(l, "about-website").into_owned(),
            url: WEBSITE_URL.to_string(),
        },
        Link {
            label: t!(l, "about-docs").into_owned(),
            url: DOCS_URL.to_string(),
        },
        Link {
            label: t!(l, "about-source").into_owned(),
            url: SOURCE_URL.to_string(),
        },
        Link {
            label: t!(l, "about-release-notes").into_owned(),
            url: RELEASES_URL.to_string(),
        },
        Link {
            label: t!(l, "about-licences").into_owned(),
            url: licences_url(),
        },
    ]
}

/// The quieter second row under [`about_links`]: privacy, terms and where
/// to report a security issue.
pub fn about_legal_links(l: &i18n::Localizer) -> Vec<Link> {
    vec![
        Link {
            label: t!(l, "about-privacy").into_owned(),
            url: PRIVACY_URL.to_string(),
        },
        Link {
            label: t!(l, "about-terms").into_owned(),
            url: TERMS_URL.to_string(),
        },
        Link {
            label: t!(l, "about-security").into_owned(),
            url: SECURITY_URL.to_string(),
        },
    ]
}

/// The version as About shows it: the Beta channel adds its name
/// (`0.0.9-beta.2 (Beta)`); Stable shows the bare version.
pub fn version_label(
    l: &i18n::Localizer,
    version: &str,
    channel: settings::UpdateChannel,
) -> String {
    match channel {
        settings::UpdateChannel::Stable => version.to_string(),
        settings::UpdateChannel::Beta => {
            t!(l, "about-version-beta", version = version).into_owned()
        }
    }
}

/// Plain text shown in the About window: version, licence, links and, for
/// each registered provider catalog, its unofficial notice.
pub fn about_text(
    l: &i18n::Localizer,
    catalogs: &[&'static i18n::Catalog],
    version: &str,
) -> String {
    let mut lines = vec![
        t!(l, "about-version", version = version).into_owned(),
        t!(l, "about-licence").into_owned(),
    ];
    lines.extend(catalogs.iter().map(|c| {
        l.format(c.namespace(), "unofficial-notice", None)
            .into_owned()
    }));
    for link in about_links(l).into_iter().chain(about_legal_links(l)) {
        lines.push(format!("{}: {}", link.label, link.url));
    }
    lines.join("\n")
}

/// The copy button's key in `components::copy_feedback`.
const ABOUT_COPY_KEY: &str = "about-copy";

pub struct About {
    catalogs: Vec<&'static i18n::Catalog>,
    /// Version shown in the details card (the crate version, fixed in visual tests).
    version: &'static str,
    /// Focus of the copy button, made on first render.
    copy_focus: Option<gpui::FocusHandle>,
    /// The Build row's value (fixed in visual tests).
    build: gpui::SharedString,
    /// Repaints the Updates row when the update manager changes.
    _updates: Option<gpui::Subscription>,
}

/// The Updates row's value: what the last check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdatesRow {
    /// No check has finished this run (or there is no update manager).
    Unknown,
    Checking,
    UpToDate,
    Available(String),
    Failed,
}

/// The Updates row for the app's update manager, if one is installed.
pub fn updates_row(cx: &App) -> UpdatesRow {
    use crate::updates::CheckOutcome;
    let Some(h) = cx.try_global::<crate::updates::UpdateManagerHandle>() else {
        return UpdatesRow::Unknown;
    };
    let m = h.0.read(cx);
    if m.checking() {
        return UpdatesRow::Checking;
    }
    match m.outcome() {
        None => UpdatesRow::Unknown,
        Some(CheckOutcome::UpToDate) => UpdatesRow::UpToDate,
        Some(CheckOutcome::Available(v)) => UpdatesRow::Available(v.clone()),
        Some(CheckOutcome::Failed) => UpdatesRow::Failed,
    }
}

/// A text link: a tab stop with the focus ring that opens `url`.
fn link(
    id: gpui::SharedString,
    label: String,
    url: String,
    colors: &themes::ThemeColors,
) -> gpui::Stateful<gpui::Div> {
    link_coloured(id, label, url, colors, colors.text_accent)
}

/// [`link`] in `colour` (the quieter legal row uses the subtle text colour).
fn link_coloured(
    id: gpui::SharedString,
    label: String,
    url: String,
    colors: &themes::ThemeColors,
    colour: gpui::Hsla,
) -> gpui::Stateful<gpui::Div> {
    use themes::metrics::{SPACE_1, radius_sm};
    let colors = *colors;
    div()
        .id(id)
        .cursor_pointer()
        .tab_stop(true)
        .focusable()
        .rounded(radius_sm())
        .px(SPACE_1)
        .text_color(colour)
        .hover(|s| s.underline())
        .focus_visible(move |s| s.underline().shadow(components::controls::ring(&colors)))
        .child(label)
        .on_click(move |_, _, cx| cx.open_url(&url))
}

/// The brand signature under the tagline: the three logo accents in a row.
fn signature(cx: &App) -> gpui::Div {
    let logo = themes::parla_tokens(cx.theme()).logo;
    div()
        .flex()
        .flex_none()
        // As wide as the logo mark (the board's 72 px signature).
        .w(themes::metrics::LAYOUT_LOGO_MARK)
        .h(themes::metrics::LAYOUT_SIGNATURE_BAR)
        .child(div().flex_1().bg(logo.accent_1))
        .child(div().flex_1().bg(logo.accent_2))
        .child(div().flex_1().bg(logo.accent_3))
}

/// One label and value row of the details card; rows after the first get a
/// hairline above.
fn row(
    label: String,
    value: impl IntoElement,
    first: bool,
    colors: &themes::ThemeColors,
    subtle: gpui::Hsla,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(themes::metrics::SPACE_5)
        .h(themes::metrics::LAYOUT_INPUT_MIN)
        .text_size(themes::metrics::font_size_sm())
        .when(!first, |d| {
            d.border_t(themes::metrics::border_width_hairline())
                .border_color(subtle)
        })
        .child(div().text_color(colors.text_muted).child(label))
        .child(value)
}

impl Render for About {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use components::controls::{ButtonKind, button_frame, on_activate_app};
        use components::icon::{Icon, IconName};
        use themes::metrics::{
            ICON_SIZE_BASE, SPACE_2, SPACE_3, SPACE_4, SPACE_6, SPACE_7, SPACE_8, SPACE_10,
            SPACE_11, font_size_sm, font_size_xs, radius_lg,
        };
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let success = cx.theme().status().success;
        let l = i18n::gpui::localizer(cx);
        let mark =
            components::logo::logo(themes::metrics::LAYOUT_LOGO_ABOUT, cx).into_any_element();

        let channel = cx
            .try_global::<settings::SettingsStore>()
            .map(|s| s.current().updates.channel)
            .unwrap_or_default();
        let version_text = version_label(&l, self.version, channel);
        let updates = updates_row(cx);
        let updates_value = {
            let (text, colour, done) = match &updates {
                UpdatesRow::Unknown => (t!(l, "about-update-unknown"), colors.text_muted, false),
                UpdatesRow::Checking => (t!(l, "about-update-checking"), colors.text_muted, false),
                UpdatesRow::UpToDate => (t!(l, "about-up-to-date"), success, true),
                UpdatesRow::Available(v) => (
                    t!(l, "about-update-available", version = v.as_str()),
                    colors.text_accent,
                    false,
                ),
                UpdatesRow::Failed => (t!(l, "about-update-failed"), colors.text_muted, false),
            };
            div()
                .debug_selector(|| "about-updates".into())
                .flex()
                .items_center()
                .gap(SPACE_3)
                .text_color(colour)
                .when(
                    !matches!(updates, UpdatesRow::Unknown | UpdatesRow::Checking),
                    |d| d.font_weight(themes::metrics::font_weight_semibold()),
                )
                .when(done, |d| {
                    d.child(
                        Icon::new(IconName::CheckCircle)
                            .size(ICON_SIZE_BASE)
                            .color(success),
                    )
                })
                .child(text.into_owned())
        };

        let card = div()
            .flex()
            .flex_col()
            .w_full()
            .px(SPACE_6)
            .py(SPACE_2)
            .rounded(radius_lg())
            .border(themes::metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.background)
            .child(row(
                t!(l, "about-version-label").into_owned(),
                div()
                    .font_weight(themes::metrics::font_weight_semibold())
                    .child(version_text.clone()),
                true,
                &colors,
                tokens.border_subtle,
            ))
            .child(row(
                t!(l, "about-build-label").into_owned(),
                div()
                    .debug_selector(|| "about-build".into())
                    .min_w_0()
                    .truncate()
                    .font_family(components::live_settings::code_font(cx))
                    .text_size(font_size_sm())
                    .child(self.build.clone()),
                false,
                &colors,
                tokens.border_subtle,
            ))
            .child(row(
                t!(l, "about-updates-label").into_owned(),
                updates_value,
                false,
                &colors,
                tokens.border_subtle,
            ))
            .child(row(
                t!(l, "about-licence-label").into_owned(),
                link(
                    "about-licence-link".into(),
                    "MPL-2.0".to_string(),
                    LICENCE_URL.to_string(),
                    &colors,
                )
                .debug_selector(|| "about-licence-link".into()),
                false,
                &colors,
                tokens.border_subtle,
            ));

        // Check for updates: the primary action; it runs the menu's check.
        let checking = updates == UpdatesRow::Checking;
        let check = on_activate_app(
            button_frame("about-check", ButtonKind::Primary, !checking, &colors)
                .debug_selector(|| "about-check".into())
                .gap(SPACE_3)
                .child(
                    Icon::new(IconName::Refresh)
                        .size(ICON_SIZE_BASE)
                        .color(colors.text_on_accent),
                )
                .child(t!(l, "about-check-updates").into_owned()),
            |window, cx| window.dispatch_action(Box::new(crate::actions::CheckForUpdates), cx),
        );

        let text = about_text(&l, &self.catalogs, &version_text);
        let copy_focus = self
            .copy_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        let copy_label = components::copy_feedback::label(
            ABOUT_COPY_KEY,
            t!(l, "about-copy-version").into_owned(),
            cx,
        );
        let copy = button_frame("about-copy", ButtonKind::Secondary, true, &colors)
            .gap(SPACE_3)
            .child(components::copy_feedback::glyph(
                ABOUT_COPY_KEY,
                IconName::Copy,
                ICON_SIZE_BASE,
                colors.text,
                success,
                cx,
            ))
            .child(copy_label)
            .children(components::copy_feedback::live_region(ABOUT_COPY_KEY, cx))
            .debug_selector(|| "about-copy".into())
            .hover(move |s| s.bg(colors.element_hover))
            .track_focus(&copy_focus)
            .on_click(cx.listener({
                let text = text.clone();
                move |this, ev, _, cx| {
                    if !components::controls::is_key_release(ev) {
                        this.copy(&text, cx);
                    }
                }
            }))
            .on_key_down(cx.listener(move |this, ev: &gpui::KeyDownEvent, _, cx| {
                if matches!(ev.keystroke.key.as_str(), "enter" | "space") {
                    if !ev.is_held {
                        this.copy(&text, cx);
                    }
                    cx.stop_propagation();
                }
            }));

        let mut links = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap_x(SPACE_6)
            .gap_y(SPACE_2)
            .mt(SPACE_7)
            .text_size(font_size_sm());
        for entry in about_links(&l) {
            links = links.child(link(
                gpui::SharedString::from(format!("about-link-{}", entry.label)),
                entry.label,
                entry.url,
                &colors,
            ));
        }
        // Privacy, terms and security: a quieter row under the board's five.
        let mut legal = div()
            .debug_selector(|| "about-legal".into())
            .flex()
            .flex_wrap()
            .justify_center()
            .gap_x(SPACE_6)
            .gap_y(SPACE_2)
            .mt(SPACE_3)
            .text_size(font_size_xs());
        for entry in about_legal_links(&l) {
            legal = legal.child(link_coloured(
                gpui::SharedString::from(format!("about-link-{}", entry.label)),
                entry.label,
                entry.url,
                &colors,
                tokens.text_subtle,
            ));
        }

        // The independence line: the provider's exact notice when one is
        // registered, else the neutral sentence the sign-in screen uses.
        let mut footer = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(SPACE_2)
            .px(SPACE_10)
            .pt(SPACE_6)
            .pb(SPACE_7)
            .border_t(themes::metrics::border_width_hairline())
            .border_color(tokens.border_subtle)
            .text_size(font_size_xs())
            .text_color(tokens.text_subtle)
            .text_center()
            .child(t!(l, "about-made-by").into_owned());
        if self.catalogs.is_empty() {
            footer = footer.child(
                l.format("components", "sign-in-independent", None)
                    .into_owned(),
            );
        }
        for c in &self.catalogs {
            footer = footer.child(
                l.format(c.namespace(), "unofficial-notice", None)
                    .into_owned(),
            );
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(colors.surface_background)
            .text_color(colors.text)
            .font_family(components::live_settings::ui_font(cx).0)
            .child(crate::titlebar::strip())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .px(SPACE_11)
                    .pt(SPACE_4)
                    .text_center()
                    .child(mark)
                    .child(
                        div()
                            .mt(SPACE_6)
                            .text_size(themes::metrics::font_size_title())
                            .font_weight(themes::metrics::font_weight_bold())
                            .child(t!(l, "about-name").into_owned()),
                    )
                    .child(
                        div()
                            .mt(SPACE_2)
                            .text_size(themes::metrics::font_size_md())
                            .text_color(colors.text_muted)
                            .child(t!(l, "about-tagline").into_owned()),
                    )
                    .child(
                        div()
                            .debug_selector(|| "about-signature".into())
                            .mt(SPACE_6)
                            .child(signature(cx)),
                    )
                    .child(div().mt(SPACE_8).w_full().child(card))
                    .child(
                        div()
                            .flex()
                            .gap(SPACE_4)
                            .mt(SPACE_6)
                            .child(check)
                            .child(copy),
                    )
                    .child(links)
                    .child(legal),
            )
            .child(footer)
    }
}

impl About {
    fn copy(&mut self, text: &str, cx: &mut Context<Self>) {
        components::copy_feedback::copy(
            ABOUT_COPY_KEY,
            gpui::ClipboardItem::new_string(text.to_string()),
            cx,
        );
    }

    /// Focuses the copy button (a test hook).
    pub fn focus_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = &self.copy_focus {
            window.focus(h, cx);
        }
    }
}

/// The About view, for the window and for visual tests.
pub fn view(catalogs: Vec<&'static i18n::Catalog>, version: &'static str) -> About {
    view_with_build(catalogs, version, build_info())
}

/// [`view`] with a fixed Build row, for visual tests.
pub fn view_with_build(
    catalogs: Vec<&'static i18n::Catalog>,
    version: &'static str,
    build: impl Into<gpui::SharedString>,
) -> About {
    About {
        catalogs,
        version,
        copy_focus: None,
        build: build.into(),
        _updates: None,
    }
}

impl About {
    /// Repaints when the update manager's state changes (the Updates row).
    pub fn watch_updates(&mut self, cx: &mut Context<Self>) {
        let manager = cx
            .try_global::<crate::updates::UpdateManagerHandle>()
            .map(|h| h.0.clone());
        self._updates = manager.map(|m| cx.observe(&m, |_, _, cx| cx.notify()));
    }
}

/// Opens the About window; `catalogs` are the registered providers' catalogs.
pub fn open(cx: &mut App, catalogs: Vec<&'static i18n::Catalog>) {
    let bounds = Bounds::centered(
        None,
        size(
            themes::metrics::LAYOUT_WINDOW_ABOUT_WIDTH,
            themes::metrics::LAYOUT_WINDOW_ABOUT_HEIGHT,
        ),
        cx,
    );
    components::open_window::open_then(
        cx,
        crate::window_options::about(bounds),
        |_window, cx| {
            cx.new(|cx| {
                let mut v = view(catalogs, env!("CARGO_PKG_VERSION"));
                v.watch_updates(cx);
                v
            })
        },
        |_, _| {},
    );
}

//! The plugin install consent dialog (board PluginInstall): the plugin's name,
//! version and authors, where it comes from, what it will be able to do (one
//! row per capability with its risk), the sandbox note, and the read-only
//! `plugin.toml` beside it. Pure view: the host owns the staged package and
//! turns the emitted [`PluginInstallEvent`] into a commit or a drop.
//!
//! Escape, Cancel and Enter on the focused Cancel button (where the focus
//! starts, as in every confirmation) decline; Install accepts. The manifest card shows only when the
//! window is wide enough for both cards side by side.

use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent, Render,
    SharedString, Window, div, prelude::*, px,
};
use themes::{ActiveTheme as _, metrics, parla_tokens};

use crate::controls::{ButtonKind, button, no_focus_on_click, on_activate};
use crate::icon::{Icon, IconName};

/// Key context of the dialog.
pub const KEY_CONTEXT: &str = "PluginInstall";

/// How much a capability lets the plugin do (the plugin host's risk levels).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapabilityRisk {
    Low,
    Medium,
    /// Acts as the user or runs programs: drawn in the danger colour.
    Writes,
}

/// One row of "This plugin will be able to", already in the user's language.
#[derive(Clone, Debug, PartialEq)]
pub struct CapabilityRow {
    pub icon: IconName,
    pub title: SharedString,
    /// A second, muted line.
    pub detail: Option<SharedString>,
    /// The manifest key and its values, in the code font.
    pub code: SharedString,
    pub risk: CapabilityRisk,
}

/// Whether the package was checked against the plugin index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageCheck {
    /// "Checksum verified" (an index or official package).
    Verified,
    /// "Unverified file" (installed from a file).
    Unverified,
}

/// What the dialog shows.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginInstallInfo {
    pub name: SharedString,
    pub version: SharedString,
    /// The authors, joined; `None` when the manifest names nobody.
    pub authors: Option<SharedString>,
    pub repository: Option<SharedString>,
    /// The manifest's `repository` URL (https, checked by the manifest
    /// parser), which View source opens; `None` hides View source.
    pub source_url: Option<SharedString>,
    /// The plugin's own glyph on the header tile (the plug for a plugin
    /// Parla does not know).
    pub glyph: IconName,
    /// One of Parla's own plugins.
    pub official: bool,
    pub check: PackageCheck,
    pub rows: Vec<CapabilityRow>,
    /// Themes or icons only: no code runs.
    pub data_only: bool,
    /// The sandbox's memory cap.
    pub memory_mb: u32,
    /// Data kept from an earlier install is reused.
    pub reuses_data: bool,
    /// The package's `plugin.toml`, verbatim.
    pub toml: SharedString,
}

/// The user's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginInstallEvent {
    Install,
    Cancel,
}

/// How a `plugin.toml` line is coloured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TomlKind {
    Plain,
    Comment,
    Header,
    /// `key = value`: the key (up to the byte index) in the link colour.
    Key(usize),
}

/// One line of the manifest card.
struct TomlLine {
    text: SharedString,
    kind: TomlKind,
}

fn toml_lines(toml: &str) -> Vec<TomlLine> {
    toml.lines()
        .map(|line| {
            let trimmed = line.trim_start();
            let kind = if trimmed.starts_with('#') {
                TomlKind::Comment
            } else if trimmed.starts_with('[') && !line.starts_with(' ') {
                TomlKind::Header
            } else {
                match line.find('=') {
                    Some(eq)
                        if !line.starts_with(' ')
                            && line[..eq]
                                .trim()
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
                            && !line[..eq].trim().is_empty() =>
                    {
                        TomlKind::Key(line[..eq].trim_end().len())
                    }
                    _ => TomlKind::Plain,
                }
            };
            TomlLine {
                // An empty line keeps its height.
                text: if line.is_empty() {
                    " ".into()
                } else {
                    line.to_owned().into()
                },
                kind,
            }
        })
        .collect()
}

/// The install consent dialog. Built once per install; the host drops it when
/// the user answers.
pub struct PluginInstallDialog {
    info: PluginInstallInfo,
    lines: Vec<TomlLine>,
    cancel_focus: FocusHandle,
    install_focus: FocusHandle,
}

impl EventEmitter<PluginInstallEvent> for PluginInstallDialog {}

impl Focusable for PluginInstallDialog {
    /// The dialog opens on Install, the primary button: Enter installs,
    /// Escape cancels.
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.cancel_focus.clone()
    }
}

impl PluginInstallDialog {
    pub fn new(info: PluginInstallInfo, cx: &mut Context<Self>) -> Self {
        let lines = toml_lines(&info.toml);
        Self {
            info,
            lines,
            cancel_focus: cx.focus_handle().tab_stop(true),
            install_focus: cx.focus_handle().tab_stop(true),
        }
    }

    pub fn info(&self) -> &PluginInstallInfo {
        &self.info
    }

    /// The Cancel button's focus handle.
    pub fn cancel_focus(&self) -> FocusHandle {
        self.cancel_focus.clone()
    }

    fn header(&self, l: &i18n::Localizer, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let info = &self.info;
        let byline = match &info.authors {
            Some(authors) => t!(
                l,
                "plugin-install-version-by",
                version = info.version.to_string(),
                authors = authors.to_string()
            ),
            None => t!(
                l,
                "plugin-install-version",
                version = info.version.to_string()
            ),
        };
        let chip = |sel: &'static str, icon: IconName, label: SharedString, ground, text, code| {
            div()
                .debug_selector(move || sel.into())
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_2)
                .h(metrics::text_rows(
                    metrics::LAYOUT_ICON_BUTTON_SM,
                    &[metrics::font_size_xs()],
                ))
                .px(metrics::SPACE_4)
                .rounded(metrics::radius_full())
                .bg(ground)
                .text_color(text)
                .text_size(metrics::font_size_xs())
                .font_weight(metrics::font_weight_medium())
                .when(code, |d| {
                    d.font_family(crate::live_settings::code_font(cx))
                        .font_weight(metrics::font_weight_regular())
                })
                .child(Icon::new(icon).size(metrics::ICON_SIZE_SM).color(text))
                .child(label)
        };
        let mut chips = div()
            .flex()
            .flex_wrap()
            .gap(metrics::SPACE_3)
            .mt(metrics::SPACE_4);
        if let Some(repo) = &info.repository {
            chips = chips.child(chip(
                "plugin-install-repository",
                IconName::Code,
                repo.clone(),
                tokens.bg_sunken,
                colors.text_muted,
                true,
            ));
        }
        if info.official {
            chips = chips.child(chip(
                "plugin-install-official",
                IconName::Shield,
                t!(l, "plugin-install-official").into_owned().into(),
                colors.accent_soft,
                tokens.accent_soft_text,
                false,
            ));
        }
        chips = match info.check {
            PackageCheck::Verified => chips.child(chip(
                "plugin-install-verified",
                IconName::CheckCircle,
                t!(l, "plugin-install-verified").into_owned().into(),
                tokens.success_soft,
                theme.status().success,
                false,
            )),
            PackageCheck::Unverified => chips.child(chip(
                "plugin-install-unverified",
                IconName::Alert,
                t!(l, "plugin-install-unverified").into_owned().into(),
                tokens.warning_soft,
                theme.status().warning,
                false,
            )),
        };
        let close = crate::controls::icon_button(
            "plugin-install-close",
            IconName::X,
            t!(l, "plugin-install-close").into_owned(),
            &colors,
            {
                let this = cx.entity().downgrade();
                move |_, cx| {
                    this.update(cx, |_, cx| cx.emit(PluginInstallEvent::Cancel))
                        .ok();
                }
            },
        )
        .debug_selector(|| "plugin-install-close".into());
        div()
            .flex()
            .flex_none()
            .gap(metrics::SPACE_5)
            .px(metrics::SPACE_8)
            .pt(metrics::SPACE_7)
            .pb(metrics::SPACE_6)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(metrics::LAYOUT_PLUGIN_INSTALL_ICON)
                    .rounded(metrics::radius_tile())
                    .bg(colors.element_background)
                    .child(
                        Icon::new(info.glyph)
                            .size(metrics::ICON_SIZE_2XL)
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
                            .text_size(metrics::font_size_2xl())
                            .font_weight(metrics::font_weight_bold())
                            .child(SharedString::from(
                                t!(l, "plugin-install-title", name = info.name.to_string())
                                    .into_owned(),
                            )),
                    )
                    .child(
                        div()
                            .mt(metrics::SPACE_1)
                            .text_size(metrics::font_size_sm())
                            .text_color(colors.text_muted)
                            .child(SharedString::from(byline.into_owned())),
                    )
                    .child(chips),
            )
            .child(div().flex_none().child(close))
    }

    fn row(
        &self,
        i: usize,
        row: &CapabilityRow,
        last: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let (tile, glyph) = match row.risk {
            CapabilityRisk::Writes => (tokens.danger_soft, theme.status().error),
            _ => (tokens.bg_sunken, colors.text_muted),
        };
        let (ground, text, label) = match row.risk {
            CapabilityRisk::Low => (
                tokens.success_soft,
                theme.status().success,
                t!(l, "plugin-install-risk-low"),
            ),
            CapabilityRisk::Medium => (
                tokens.warning_soft,
                theme.status().warning,
                t!(l, "plugin-install-risk-medium"),
            ),
            CapabilityRisk::Writes => (
                tokens.danger_soft,
                theme.status().error,
                t!(l, "plugin-install-risk-writes"),
            ),
        };
        div()
            .debug_selector(move || format!("plugin-install-cap-{i}"))
            .flex()
            .items_start()
            .gap(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .when(!last, |d| {
                d.border_b(metrics::border_width_hairline())
                    .border_color(tokens.border_subtle)
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(metrics::SPACE_9)
                    .rounded(metrics::radius_md())
                    .bg(tile)
                    .child(Icon::new(row.icon).size(metrics::ICON_SIZE_MD).color(glyph)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(row.title.clone()),
                    )
                    .children(row.detail.clone().map(|d| {
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(colors.text_muted)
                            .child(d)
                    }))
                    .child(
                        div()
                            .font_family(crate::live_settings::code_font(cx))
                            .text_size(metrics::font_size_2xs())
                            .text_color(tokens.text_subtle)
                            .child(row.code.clone()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(metrics::text_rows(
                        metrics::SPACE_7,
                        &[metrics::font_size_2xs()],
                    ))
                    .px(metrics::SPACE_4)
                    .rounded(metrics::radius_full())
                    .bg(ground)
                    .text_color(text)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_semibold())
                    .child(SharedString::from(label.into_owned())),
            )
    }

    fn manifest(&self, l: &i18n::Localizer, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let code_font = crate::live_settings::code_font(cx);
        // Long lines soft-wrap inside the card (no clipped right edge); the
        // card scrolls vertically.
        let lines = self.lines.iter().map(|line| {
            let el = div().min_w_0();
            match line.kind {
                TomlKind::Plain => el.child(line.text.clone()),
                TomlKind::Comment => el
                    .text_color(tokens.text_subtle)
                    .italic()
                    .child(line.text.clone()),
                TomlKind::Header => el
                    .text_color(tokens.signal_text)
                    .font_weight(metrics::font_weight_semibold())
                    .child(line.text.clone()),
                TomlKind::Key(end) => {
                    el.child(gpui::StyledText::new(line.text.clone()).with_highlights([(
                        0..end,
                        gpui::HighlightStyle {
                            color: Some(colors.text_accent),
                            ..Default::default()
                        },
                    )]))
                }
            }
        });
        div()
            .debug_selector(|| "plugin-install-manifest".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_PLUGIN_MANIFEST)
            .overflow_hidden()
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .rounded(metrics::radius_lg())
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .px(metrics::SPACE_6)
                    .py(metrics::SPACE_5)
                    .border_b(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .child(
                        Icon::new(IconName::File)
                            .size(metrics::ICON_SIZE_BASE)
                            .color(colors.text_muted),
                    )
                    .child(
                        div()
                            .font_family(code_font.clone())
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_medium())
                            .child("plugin.toml"),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(tokens.text_subtle)
                            .child(SharedString::from(
                                t!(l, "plugin-install-read-only").into_owned(),
                            )),
                    ),
            )
            .child(
                div()
                    .id("plugin-install-toml")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .flex_basis(px(0.))
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(metrics::SPACE_6)
                    .py(metrics::SPACE_5)
                    .bg(colors.editor_background)
                    .font_family(code_font)
                    .text_size(metrics::font_size_xs())
                    .text_color(colors.text)
                    .children(lines),
            )
            // A rule above the note, like the one under the header, so the
            // scrolling code area reads as framed rather than cut off.
            .child(
                div()
                    .flex_none()
                    .px(metrics::SPACE_6)
                    .pt(metrics::SPACE_4)
                    .pb(metrics::SPACE_5)
                    .border_t(metrics::border_width_hairline())
                    .border_color(colors.border)
                    .text_size(metrics::font_size_xs())
                    .text_color(tokens.text_subtle)
                    .child(SharedString::from(
                        t!(l, "plugin-install-manifest-note").into_owned(),
                    )),
            )
    }
}

/// The narrowest window that shows both cards side by side.
fn wide_enough(window: &Window) -> bool {
    window.viewport_size().width
        >= metrics::LAYOUT_DIALOG_PLUGIN_INSTALL
            + metrics::LAYOUT_PLUGIN_MANIFEST
            + metrics::SPACE_8
            + metrics::SPACE_10 * 2.
}

impl Render for PluginInstallDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colors = *theme.colors();
        let tokens = parla_tokens(&theme);
        let l = i18n::gpui::localizer(cx);
        let info = &self.info;
        let count = info.rows.len();
        let rows: Vec<_> = info
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| self.row(i, row, i + 1 == count, cx).into_any_element())
            .collect();
        let capabilities = div()
            .id("plugin-install-caps")
            .flex()
            .flex_col()
            .flex_shrink(1.)
            .min_h_0()
            .overflow_y_scroll()
            .px(metrics::SPACE_8)
            .pt(metrics::SPACE_5)
            .pb(metrics::SPACE_3)
            .child(
                div()
                    .mb(metrics::SPACE_2)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(colors.text_muted)
                    .child(SharedString::from(
                        t!(l, "plugin-install-heading").into_owned().to_uppercase(),
                    )),
            )
            .when(info.data_only, |d| {
                d.child(
                    div()
                        .py(metrics::SPACE_4)
                        .text_size(metrics::font_size_sm())
                        .text_color(colors.text_muted)
                        .child(SharedString::from(
                            t!(l, "plugin-install-no-code").into_owned(),
                        )),
                )
            })
            .children(rows);
        let mut note = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_1)
            .child(
                div()
                    .text_color(colors.text)
                    .font_weight(metrics::font_weight_semibold())
                    .child(SharedString::from(
                        t!(l, "plugin-install-sandbox-title").into_owned(),
                    )),
            )
            .child(SharedString::from(
                t!(l, "plugin-install-sandbox", mb = info.memory_mb).into_owned(),
            ));
        if info.reuses_data {
            note = note.child(SharedString::from(
                t!(l, "plugin-install-reuses-data").into_owned(),
            ));
        }
        let sandbox = div()
            .debug_selector(|| "plugin-install-sandbox".into())
            .flex()
            .flex_none()
            .gap(metrics::SPACE_4)
            .mx(metrics::SPACE_8)
            .mt(metrics::SPACE_4)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_5)
            .rounded(metrics::radius_control_lg())
            .bg(tokens.info_soft)
            .text_size(metrics::font_size_xs())
            .text_color(colors.text_muted)
            .child(
                Icon::new(IconName::Shield)
                    .size(metrics::ICON_SIZE_LG)
                    .color(tokens.info),
            )
            .child(div().flex_1().min_w_0().child(note));
        let cancel = on_activate(
            no_focus_on_click(
                button(
                    "plugin-install-cancel",
                    t!(l, "plugin-install-cancel").into_owned(),
                    ButtonKind::Secondary,
                    true,
                    &colors,
                )
                .debug_selector(|| "plugin-install-cancel".into()),
            )
            .track_focus(&self.cancel_focus),
            cx,
            |_, _, cx| cx.emit(PluginInstallEvent::Cancel),
        );
        let install = on_activate(
            no_focus_on_click(
                button(
                    "plugin-install-confirm",
                    t!(l, "plugin-install-confirm").into_owned(),
                    ButtonKind::Primary,
                    true,
                    &colors,
                )
                .debug_selector(|| "plugin-install-confirm".into()),
            )
            .track_focus(&self.install_focus),
            cx,
            |_, _, cx| cx.emit(PluginInstallEvent::Install),
        );
        // View source (board PluginInstall): the manifest's https repository,
        // opened in the browser; the dialog stays open.
        let view_source = info
            .source_url
            .clone()
            .filter(|url| url.starts_with("https://"))
            .map(|url| {
                crate::controls::on_activate_app(
                    div()
                        .id("plugin-install-view-source")
                        .debug_selector(|| "plugin-install-view-source".into())
                        .flex_none()
                        .cursor_pointer()
                        .role(gpui::Role::Link)
                        .text_size(metrics::font_size_sm())
                        .text_color(colors.text_accent)
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(crate::controls::focus_style(&colors))
                        .hover(|d| d.underline())
                        .child(SharedString::from(
                            t!(l, "plugin-install-view-source").into_owned(),
                        )),
                    move |_, cx| cx.open_url(&url),
                )
            });
        let dialog = div()
            .id("plugin-install-dialog")
            .debug_selector(|| "plugin-install-dialog".into())
            .role(gpui::Role::Dialog)
            .aria_label(SharedString::from(
                t!(l, "plugin-install-title", name = info.name.to_string()).into_owned(),
            ))
            .flex()
            .flex_col()
            .flex_none()
            .w(metrics::LAYOUT_DIALOG_PLUGIN_INSTALL)
            .max_h_full()
            .overflow_hidden()
            .bg(colors.elevated_surface_background)
            .text_color(colors.text)
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .rounded(metrics::radius_lg())
            .shadow(crate::controls::shadow(crate::controls::Shadow::Lg))
            .child(self.header(&l, cx))
            .child(
                div()
                    .flex_none()
                    .h(themes::metrics::border_width_hairline())
                    .bg(colors.border),
            )
            .child(capabilities)
            .child(sandbox)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .px(metrics::SPACE_8)
                    .pt(metrics::SPACE_6)
                    .pb(metrics::SPACE_7)
                    .children(view_source)
                    .child(div().flex_1())
                    .child(cancel)
                    .child(install),
            );
        let manifest = wide_enough(window).then(|| self.manifest(&l, cx).into_any_element());
        div()
            .key_context(KEY_CONTEXT)
            .on_key_down(cx.listener(|_, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" {
                    cx.emit(PluginInstallEvent::Cancel);
                    cx.stop_propagation();
                }
            }))
            .flex()
            .max_h_full()
            .gap(metrics::SPACE_8)
            .child(dialog)
            .children(manifest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_lines_colour_keys_headers_and_comments() {
        let lines = toml_lines("id = \"x\"\n# note\n\n[capabilities]\n  \"api.example.com\",\n");
        let kinds: Vec<_> = lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [
                TomlKind::Key(2),
                TomlKind::Comment,
                TomlKind::Plain,
                TomlKind::Header,
                TomlKind::Plain,
            ]
        );
    }
}

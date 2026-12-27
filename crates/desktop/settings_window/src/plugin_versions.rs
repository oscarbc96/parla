//! The channel and version controls on an installed official plugin's card
//! (Settings › Plugins): a Stable or Beta switch, a version select and
//! Unpin. Changing the channel or picking a version runs the install
//! consent flow for that version; the manager writes the pin after the
//! install. Unpin only clears the pin. The plugin browser and the local
//! file cards show the version without these controls.

use components::a11y::Named as _;
use components::a11y::disabled_label;
use components::controls::{ButtonKind, button, compact};
use components::settings_controls::{
    segment_enabled, segmented_group, select, select_option, select_trigger_enabled, settings_row,
};
use gpui::{Context, Window, div, prelude::*};
use semver::Version;
use settings::PluginChannel;
use themes::{ActiveTheme as _, metrics};

use super::SettingsView;
use super::gif_page::{InstallCard, InstallState};
use crate::plugins::PluginManager;
use crate::plugins::browser::Listing;

/// The versions of plugin `id` on its channel in `plugins`, newest first:
/// the signed index's, or a scenario's pinned list. Empty offline.
pub(crate) fn channel_versions(
    id: &str,
    plugins: &settings::PluginsSettings,
    cx: &gpui::App,
) -> Vec<Version> {
    if let Some(pinned) = cx.try_global::<super::gif_page::PinnedPluginVersions>() {
        return pinned.0.clone();
    }
    cx.try_global::<PluginManager>()
        .map(|m| m.versions(id, plugins))
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.version)
        .collect()
}

/// What a version row says about its version.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Marks {
    /// The newest version on the channel.
    pub latest: bool,
    pub beta: bool,
    pub installed: bool,
}

impl Marks {
    pub(crate) fn of(version: &Version, newest: Option<&Version>, installed: &Version) -> Self {
        Self {
            latest: newest == Some(version),
            beta: !version.pre.is_empty(),
            installed: version == installed,
        }
    }
}

/// The versions the select lists, newest first: the index's candidates on
/// the channel, plus the installed one when the index lacks it (an offline
/// start lists only that).
pub(crate) fn choices(candidates: &[Version], installed: &Version) -> Vec<Version> {
    let mut all = candidates.to_vec();
    if !all.contains(installed) {
        all.push(installed.clone());
        all.sort_by(|a, b| b.cmp(a));
    }
    all
}

fn label(l: &i18n::Localizer, version: &Version, marks: Marks) -> String {
    let mut words: Vec<String> = Vec::new();
    if marks.latest {
        words.push(t!(l, "settings-plugin-mark-latest").into_owned());
    }
    if marks.beta {
        words.push(t!(l, "settings-plugin-mark-beta").into_owned());
    }
    if marks.installed {
        words.push(t!(l, "settings-plugin-mark-installed").into_owned());
    }
    if words.is_empty() {
        return version.to_string();
    }
    t!(
        l,
        "settings-plugin-version-marked",
        version = version.to_string(),
        marks = words.join(", ")
    )
    .into_owned()
}

impl SettingsView {
    /// The Channel and Version rows of installed plugin `listing`'s card,
    /// `None` when it is not installed. They wait (dimmed, no tab stop, no
    /// pointer, same size) while any install runs.
    pub(super) fn version_controls(
        &mut self,
        listing: Option<&Listing>,
        card: InstallCard,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let listing = listing?;
        let installed = listing.installed.clone()?;
        let id = listing.id;
        let prefix = card_prefix(card);
        let colors = *cx.theme().colors();
        let subtle = themes::parla_tokens(cx.theme()).text_subtle;
        let idle = self.install_state(id) == InstallState::Idle;

        let segment_for = |this: &Self,
                           cx: &mut Context<Self>,
                           channel: PluginChannel,
                           key: &str,
                           text: String| {
            let selected = listing.channel == channel;
            let el = segment_enabled(
                format!("{prefix}-{id}-channel-{key}"),
                text.clone(),
                selected,
                idle,
                &colors,
            )
            .when(this.a11y, |el| {
                el.a11y_radio(true, || text.clone(), selected)
            });
            if !idle {
                el.aria_label(disabled_label(text, true, l))
            } else if !selected {
                this.wire(el, cx, move |v, window, cx| {
                    v.choose_channel(id, card, channel, window, cx)
                })
            } else {
                el
            }
        };
        let channel = segmented_group(
            format!("{prefix}-{id}-channel"),
            t!(l, "settings-plugin-channel").into_owned(),
            [
                segment_for(
                    self,
                    cx,
                    PluginChannel::Stable,
                    "stable",
                    t!(l, "settings-plugin-channel-stable").into_owned(),
                ),
                segment_for(
                    self,
                    cx,
                    PluginChannel::Beta,
                    "beta",
                    t!(l, "settings-plugin-channel-beta").into_owned(),
                ),
            ],
            &colors,
        );

        let open = idle && self.plugin_version_open.as_deref() == Some(id);
        // The closed select needs only the installed version's marks; the
        // index's versions on the channel (newest first, empty without a
        // signed index) are read once the menu opens.
        let candidates: Vec<Version> = if open {
            let plugins = self.settings(cx).plugins;
            channel_versions(id, &plugins, cx)
        } else {
            Vec::new()
        };
        let offline = open && candidates.is_empty();
        let newest = if open {
            candidates.first().cloned()
        } else {
            listing.newest.clone()
        };
        let shown = label(
            l,
            &installed,
            Marks::of(&installed, newest.as_ref(), &installed),
        );
        let aria = t!(l, "settings-plugin-version").into_owned();
        let mut trigger = select_trigger_enabled(
            format!("{prefix}-{id}-version-select"),
            shown,
            open,
            idle,
            &colors,
        )
        .role(gpui::Role::ComboBox)
        .aria_label(disabled_label(aria, !idle, l));
        if idle {
            trigger = self.wire(trigger, cx, move |v, _, cx| {
                v.plugin_version_note = None;
                v.plugin_version_open = if v.plugin_version_open.as_deref() == Some(id) {
                    None
                } else {
                    Some(id.to_owned())
                };
                cx.notify();
            });
        }
        let options = open.then(|| {
            choices(&candidates, &installed)
                .into_iter()
                .map(|version| {
                    let marks = Marks::of(&version, newest.as_ref(), &installed);
                    let el = select_option(
                        format!("{prefix}-{id}-version-option-{version}"),
                        label(l, &version, marks),
                        marks.installed,
                        &colors,
                    )
                    .when(self.a11y, |el| {
                        el.a11y_option(true, || label(l, &version, marks), marks.installed)
                    });
                    self.wire(el, cx, move |v, window, cx| {
                        v.choose_version(id, card, version.clone(), window, cx)
                    })
                })
                .collect::<Vec<_>>()
        });
        let this = cx.entity();
        let picker = select(
            format!("{prefix}-{id}-version-menu"),
            trigger,
            options,
            &colors,
            move |_, cx| {
                this.update(cx, |v, cx| {
                    v.plugin_version_open = None;
                    cx.notify();
                })
            },
            window,
            cx,
        );
        let unpin = listing.pinned.as_ref().map(|pinned| {
            let el = compact(button(
                format!("{prefix}-{id}-unpin"),
                t!(l, "settings-plugin-unpin").into_owned(),
                ButtonKind::Secondary,
                idle,
                &colors,
            ))
            .debug_selector({
                let selector = format!("{prefix}-{id}-unpin");
                move || selector.clone()
            })
            .aria_label(disabled_label(
                t!(
                    l,
                    "settings-plugin-unpin-label",
                    title = listing.title.clone(),
                    version = pinned.to_string()
                )
                .into_owned(),
                !idle,
                l,
            ));
            if idle {
                self.wire(el, cx, move |v, _, cx| v.unpin(id, card, cx))
            } else {
                el
            }
        });
        let note = (offline || self.plugin_version_note.as_deref() == Some(id)).then(|| {
            let selector = format!("{prefix}-{id}-version-offline");
            div()
                .debug_selector(move || selector.clone())
                .text_size(metrics::font_size_xs())
                .text_color(subtle)
                .child(t!(l, "settings-plugin-version-offline").into_owned())
        });
        let version_control = div()
            .flex()
            .flex_col()
            .items_end()
            .gap(metrics::SPACE_2)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(metrics::SPACE_3)
                    .child(picker)
                    .children(unpin),
            )
            .children(note);
        Some(
            div()
                .flex()
                .flex_col()
                .gap(metrics::SPACE_3)
                .child(settings_row(
                    t!(l, "settings-plugin-channel").into_owned(),
                    None,
                    channel,
                    &colors,
                    subtle,
                ))
                .child(settings_row(
                    t!(l, "settings-plugin-version").into_owned(),
                    None,
                    version_control,
                    &colors,
                    subtle,
                )),
        )
    }

    /// Saves `channel`, then asks to install the channel's newest version
    /// when it is not the installed one (also a downgrade). The channel
    /// goes back to its old value when that install is cancelled or fails.
    /// With no version to switch to (no signed index, or none on the
    /// channel) nothing is saved or unpinned and the offline line shows.
    fn choose_channel(
        &mut self,
        id: &'static str,
        card: InstallCard,
        channel: PluginChannel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        if self.install_busy.is_some() || self.plugin_install.is_some() {
            return;
        }
        self.plugin_version_open = None;
        self.plugin_version_note = None;
        let mut plugins = self.settings(cx).plugins;
        let previous = plugins
            .entry(id)
            .map_or_else(Default::default, |e| e.channel);
        plugins.entries.entry(id.to_owned()).or_default().channel = channel;
        let Some(pick) = manager.versions(id, &plugins).into_iter().next() else {
            self.plugin_version_note = Some(id.to_owned());
            cx.notify();
            return;
        };
        if manager.set_channel(id, channel).is_err() {
            self.save_failed(card, cx);
            return;
        }
        Self::reload_store(cx);
        let installed = manager.installed_manifest(id).map(|m| m.version.clone());
        if installed.as_ref() == Some(&pick.version) {
            // Already on the channel's newest: the pin, if any, is moot.
            self.unpin(id, card, cx);
        } else {
            self.channel_revert = Some((id.to_owned(), previous));
            self.ask_install(id.to_owned(), card, None, window, cx);
        }
        cx.notify();
    }

    /// The consent step for a channel switch ended: `keep` it (the install
    /// went ahead) or put the channel back to what it was.
    pub(super) fn settle_channel(
        &mut self,
        id: &str,
        card: InstallCard,
        keep: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((target, previous)) = self.channel_revert.take() else {
            return;
        };
        if keep || target != id {
            return;
        }
        let Some(manager) = cx.try_global::<PluginManager>().cloned() else {
            return;
        };
        if manager.set_channel(id, previous).is_err() {
            self.save_failed(card, cx);
        }
        Self::reload_store(cx);
        cx.notify();
    }

    /// Runs the consent flow for `version` of `id`; nothing happens for the
    /// installed one.
    fn choose_version(
        &mut self,
        id: &str,
        card: InstallCard,
        version: Version,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.plugin_version_open = None;
        let installed = cx
            .try_global::<PluginManager>()
            .and_then(|m| m.installed_manifest(id))
            .map(|m| m.version.clone());
        if installed.as_ref() == Some(&version) {
            cx.notify();
            return;
        }
        self.ask_install(id.to_owned(), card, Some(version), window, cx);
        cx.notify();
    }

    /// Clears `plugins.<id>.pin`. The installed version stays; the normal
    /// Update offer returns when a newer one exists.
    fn unpin(&mut self, id: &str, card: InstallCard, cx: &mut Context<Self>) {
        if settings::remove_key_in_file(&self.path, &["plugins", id, "pin"]).is_err() {
            self.save_failed(card, cx);
        }
        Self::reload_store(cx);
        cx.notify();
    }

    /// The closed Version select's text for plugin `id`, for a test.
    #[doc(hidden)]
    pub fn version_select_text(&self, id: &str, cx: &gpui::App) -> Option<String> {
        let l = i18n::gpui::localizer(cx);
        let listing = super::plugin_browser::listings(&self.path, &l, cx)
            .into_iter()
            .find(|x| x.id == id)?;
        let installed = listing.installed.clone()?;
        let marks = Marks::of(&installed, listing.newest.as_ref(), &installed);
        Some(label(&l, &installed, marks))
    }

    /// Opens the Version menu of plugin `id`, for a visual scenario.
    #[doc(hidden)]
    pub fn open_version_menu(&mut self, id: &str, cx: &mut Context<Self>) {
        self.plugin_version_open = Some(id.to_owned());
        cx.notify();
    }

    /// A channel or pin edit could not be written.
    fn save_failed(&mut self, card: InstallCard, cx: &mut Context<Self>) {
        let l = i18n::gpui::localizer(cx);
        self.set_card_error(card, t!(l, "settings-plugin-save-failed").into_owned());
        cx.notify();
    }

    fn reload_store(cx: &mut Context<Self>) {
        if cx.has_global::<settings::SettingsStore>() {
            cx.global_mut::<settings::SettingsStore>().reload();
        }
    }
}

/// The selector prefix of the card that holds the controls.
fn card_prefix(card: InstallCard) -> &'static str {
    match card {
        InstallCard::Github => "settings-plugin",
        _ => "settings-gif",
    }
}

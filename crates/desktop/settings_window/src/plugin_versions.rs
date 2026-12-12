//! The channel and version controls on an installed official plugin's card
//! (Settings › Plugins): a Stable or Beta switch, a version select and
//! Unpin. Changing the channel or picking a version runs the install
//! consent flow for that version; the manager writes the pin after the
//! install. Unpin only clears the pin. The plugin browser and the local
//! file cards show the version without these controls.

use components::controls::{ButtonKind, button, compact};
use components::settings_controls::{
    segment, segmented_group, select, select_option, select_trigger, settings_row,
};
use gpui::{Context, Window, div, prelude::*};
use semver::Version;
use settings::PluginChannel;
use themes::{ActiveTheme as _, metrics};

use super::SettingsView;
use super::gif_page::{InstallCard, InstallState};
use crate::plugins::PluginManager;
use crate::plugins::browser::Listing;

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
    /// The Channel and Version rows of installed plugin `id`'s card, `None`
    /// when it is not installed. `prefix` is the card's selector prefix
    /// (`settings-gif`, `settings-plugin`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn version_controls(
        &mut self,
        id: &str,
        title: &str,
        listing: Option<&Listing>,
        card: InstallCard,
        prefix: &'static str,
        window: &mut Window,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let listing = listing?;
        let installed = listing.installed.clone()?;
        let colors = *cx.theme().colors();
        let subtle = themes::parla_tokens(cx.theme()).text_subtle;
        let idle = self.install_state(id) == InstallState::Idle;

        let segment_for = |this: &Self,
                           cx: &mut Context<Self>,
                           channel: PluginChannel,
                           key: &str,
                           text: String| {
            let selected = listing.channel == channel;
            let el = segment(
                format!("{prefix}-{id}-channel-{key}"),
                text,
                selected,
                &colors,
            );
            if idle && !selected {
                let target = id.to_owned();
                this.wire(el, cx, move |v, window, cx| {
                    v.choose_channel(&target, card, channel, window, cx)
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

        // The index's versions on the channel, newest first; empty without
        // a signed index.
        let plugins = self.settings(cx).plugins;
        let candidates: Vec<Version> = cx
            .try_global::<PluginManager>()
            .map(|m| m.versions(id, &plugins))
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.version)
            .collect();
        let offline = candidates.is_empty();
        let newest = candidates.first().cloned();
        let open = self.plugin_version_open.as_deref() == Some(id);
        let shown = label(
            l,
            &installed,
            Marks::of(&installed, newest.as_ref(), &installed),
        );
        let mut trigger = select_trigger(
            format!("{prefix}-{id}-version-select"),
            shown,
            open,
            &colors,
        )
        .role(gpui::Role::ComboBox)
        .aria_label(t!(l, "settings-plugin-version").into_owned());
        if idle {
            let target = id.to_owned();
            trigger = self.wire(trigger, cx, move |v, _, cx| {
                v.plugin_version_open = if v.plugin_version_open.as_deref() == Some(&target) {
                    None
                } else {
                    Some(target.clone())
                };
                cx.notify();
            });
        }
        let options = (open && idle).then(|| {
            choices(&candidates, &installed)
                .into_iter()
                .map(|version| {
                    let marks = Marks::of(&version, newest.as_ref(), &installed);
                    let el = select_option(
                        format!("{prefix}-{id}-version-option-{version}"),
                        label(l, &version, marks),
                        marks.installed,
                        &colors,
                    );
                    let target = id.to_owned();
                    self.wire(el, cx, move |v, window, cx| {
                        v.choose_version(&target, card, version.clone(), window, cx)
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
            let target = id.to_owned();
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
            .aria_label(
                t!(
                    l,
                    "settings-plugin-unpin-label",
                    title = title.to_owned(),
                    version = pinned.to_string()
                )
                .into_owned(),
            );
            if idle {
                self.wire(el, cx, move |v, _, cx| v.unpin(&target, cx))
            } else {
                el
            }
        });
        let note = (open && offline).then(|| {
            let selector = format!("{prefix}-{id}-version-offline");
            div()
                .debug_selector(move || selector.clone())
                .text_size(metrics::FONT_SIZE_XS)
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
    /// when it is not the installed one (also a downgrade).
    fn choose_channel(
        &mut self,
        id: &str,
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
        if manager.set_channel(id, channel).is_err() {
            let l = i18n::gpui::localizer(cx);
            self.error = Some(t!(l, "settings-gif-install-failed").into_owned());
            cx.notify();
            return;
        }
        Self::reload_store(cx);
        let mut plugins = self.settings(cx).plugins;
        plugins.entries.entry(id.to_owned()).or_default().channel = channel;
        let pick = manager.versions(id, &plugins).into_iter().next();
        let installed = manager.installed_manifest(id).map(|m| m.version.clone());
        match pick {
            Some(pick) if installed.as_ref() != Some(&pick.version) => {
                self.ask_install(id.to_owned(), card, None, window, cx);
            }
            _ => {
                // Already on the channel's newest: the pin, if any, is moot.
                self.unpin(id, cx);
            }
        }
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
    fn unpin(&mut self, id: &str, cx: &mut Context<Self>) {
        if settings::remove_key_in_file(&self.path, &["plugins", id, "pin"]).is_err() {
            let l = i18n::gpui::localizer(cx);
            self.error = Some(t!(l, "settings-gif-install-failed").into_owned());
        }
        Self::reload_store(cx);
        cx.notify();
    }

    fn reload_store(cx: &mut Context<Self>) {
        if cx.has_global::<settings::SettingsStore>() {
            cx.global_mut::<settings::SettingsStore>().reload();
        }
    }
}

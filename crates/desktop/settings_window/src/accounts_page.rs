//! The Workspaces and privacy page of the Settings window (the
//! SettingsAccounts board): the signed-in workspaces in one card, then the
//! local store and the credentials next to each other; Delete all data stays
//! in a danger strip below. Each workspace has its state, Sign in again and
//! Sign out. Sign out, Clear cache and Delete all data ask first. The store
//! limits are read when Parla starts, so they say so. Lock store when idle
//! and the crash report mode apply at once.

use components::a11y::Named as _;
use components::controls::{ButtonKind, small_button_with_icon};
use components::settings_controls::{segment, segmented_group, settings_row, status_pill};
use gpui::{Context, div, prelude::*};
use settings::CrashReports;
use themes::{ActiveTheme as _, metrics};

use super::{AccountStatus, SettingChange, SettingsView, StoreStatus, json_text, owned};

/// Steps of the cache limit, in MB.
pub const CACHE_MB_STEPS: &[u32] = &[4, 8, 16, 32, 64, 128];
/// Steps of how long messages are kept, in days.
pub const RETENTION_STEPS: &[u32] = &[7, 30, 90, 180, 365];

/// One edit a store control makes.
#[derive(Clone, Debug, PartialEq)]
pub enum StorageChange {
    CacheMb(u32),
    RetentionDays(u32),
}

impl StorageChange {
    pub fn key_path(&self) -> Vec<String> {
        owned(match self {
            Self::CacheMb(_) => &["storage", "cache_mb"],
            Self::RetentionDays(_) => &["storage", "retention_days"],
        })
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::CacheMb(v) | Self::RetentionDays(v) => json_text(v),
        }
    }
}

impl SettingChange for StorageChange {
    fn path(&self) -> Vec<String> {
        self.key_path()
    }
    fn raw_json(&self) -> String {
        StorageChange::raw_json(self)
    }
}

/// One edit a Privacy control makes.
#[derive(Clone, Debug, PartialEq)]
pub enum PrivacyChange {
    LockAfterMinutes(u32),
    CrashReports(CrashReports),
}

impl PrivacyChange {
    pub fn key_path(&self) -> Vec<String> {
        owned(match self {
            Self::LockAfterMinutes(_) => &["storage", "lock_after_minutes"],
            Self::CrashReports(_) => &["crash_reports"],
        })
    }

    pub fn raw_json(&self) -> String {
        match self {
            Self::LockAfterMinutes(v) => json_text(v),
            Self::CrashReports(v) => json_text(v),
        }
    }
}

impl SettingChange for PrivacyChange {
    fn path(&self) -> Vec<String> {
        self.key_path()
    }
    fn raw_json(&self) -> String {
        PrivacyChange::raw_json(self)
    }
}

/// Where the saved sign-ins live on this build and platform.
fn credentials_location(l: &i18n::Localizer) -> String {
    if cfg!(debug_assertions) {
        t!(l, "settings-accounts-credentials-dev").into_owned()
    } else if cfg!(target_os = "macos") {
        t!(l, "settings-accounts-credentials-macos").into_owned()
    } else {
        t!(l, "settings-accounts-credentials-system").into_owned()
    }
}

impl SettingsView {
    pub(super) fn accounts_page(
        &mut self,
        l: &i18n::Localizer,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let colors = *cx.theme().colors();
        let tokens = themes::parla_tokens(cx.theme());
        let subtle = tokens.text_subtle;
        let status_colors = *cx.theme().status();
        let (success, warning, error) = (
            status_colors.success,
            status_colors.warning,
            status_colors.error,
        );
        let s = self.settings(cx);

        // One card of workspace rows, as on the board.
        let mut rows = div().flex().flex_col();
        let accounts = super::accounts(cx);
        // "Encrypted" only while every running workspace's cache is open: a
        // closed one runs from memory and keeps nothing on disk (PAR-148).
        let store_open = accounts.iter().all(|a| a.store == StoreStatus::Open);
        if accounts.is_empty() {
            rows = rows.child(
                div()
                    .p(metrics::SPACE_5)
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(t!(l, "settings-accounts-none").into_owned()),
            );
        }
        for (i, row) in accounts.into_iter().enumerate() {
            let (account, state, user) = (row.info, row.status, row.user);
            let (label, soft, text) = match state {
                AccountStatus::Connected => (
                    t!(l, "settings-accounts-connected").into_owned(),
                    tokens.success_soft,
                    success,
                ),
                AccountStatus::Expired => (
                    t!(l, "settings-accounts-expired").into_owned(),
                    tokens.warning_soft,
                    warning,
                ),
                AccountStatus::Stopped => (
                    t!(l, "settings-accounts-stopped").into_owned(),
                    tokens.bg_sunken,
                    colors.text_muted,
                ),
            };
            let mut actions = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_3);
            if state != AccountStatus::Connected {
                let key = account.key.clone();
                let id = format!("settings-account-{i}-signin");
                let sel = id.clone();
                let el = small_button_with_icon(
                    id,
                    components::icon::IconName::Refresh,
                    t!(l, "settings-accounts-sign-in").into_owned(),
                    ButtonKind::Primary,
                    &colors,
                )
                .when(self.a11y, |el| {
                    el.a11y_button(true, || t!(l, "settings-accounts-sign-in").into_owned())
                })
                .debug_selector(move || sel.clone());
                actions = actions.child(self.wire(el, cx, move |_, _, cx| {
                    let key = key.clone();
                    super::host(cx).sign_in_again(&key, cx);
                }));
            }
            let key = account.key.clone();
            let name = account.name.to_string();
            let id = format!("settings-account-{i}-signout");
            let sel = id.clone();
            let el = small_button_with_icon(
                id,
                components::icon::IconName::Logout,
                t!(l, "settings-accounts-sign-out").into_owned(),
                ButtonKind::Secondary,
                &colors,
            )
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "settings-accounts-sign-out").into_owned())
            })
            .debug_selector(move || sel.clone());
            actions = actions.child(self.wire(el, cx, move |v, window, cx| {
                let l = i18n::gpui::localizer(cx);
                let key = key.clone();
                v.confirm(
                    t!(l, "settings-accounts-sign-out-title", name = name.clone()).into_owned(),
                    t!(l, "settings-accounts-sign-out-detail").into_owned(),
                    t!(l, "settings-accounts-sign-out").into_owned(),
                    false,
                    Some(components::icon::IconName::Logout),
                    Default::default(),
                    window,
                    cx,
                    move |_, _, cx| {
                        super::host(cx).sign_out(key, cx);
                    },
                );
            }));

            // `organisation · person`, from what is known; the session age and
            // the cached message count are not exposed to this window.
            let org = account.org.as_ref().map(|o| o.name.to_string());
            let meta = match (org, user) {
                (Some(org), Some(user)) => {
                    Some(t!(l, "settings-accounts-meta", org = org, user = user).into_owned())
                }
                (org, user) => org.or(user),
            };
            // In a narrow window the buttons wrap below, so the name stays whole.
            let row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(metrics::SPACE_5)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_5)
                .when(i > 0, |d| {
                    d.border_t(metrics::border_width_hairline())
                        .border_color(tokens.border_subtle)
                })
                .child(components::workspace_badge_sized(
                    &account.name,
                    account.icon.clone(),
                    metrics::SPACE_10,
                    metrics::radius_lg(),
                ))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w(metrics::LAYOUT_SETTINGS_LABEL)
                        .flex_col()
                        .gap(metrics::SPACE_1)
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(metrics::SPACE_4)
                                .child(
                                    div()
                                        .text_size(metrics::font_size_md())
                                        .font_weight(metrics::font_weight_bold())
                                        .debug_selector(move || {
                                            format!("settings-account-{i}-name")
                                        })
                                        .child(account.name.to_string()),
                                )
                                .child({
                                    let sel = format!(
                                        "settings-account-{i}-{}",
                                        match state {
                                            AccountStatus::Connected => "connected",
                                            AccountStatus::Expired => "expired",
                                            AccountStatus::Stopped => "stopped",
                                        }
                                    );
                                    status_pill(label, soft, text)
                                        .debug_selector(move || sel.clone())
                                }),
                        )
                        .children(meta.map(|meta| {
                            div()
                                .truncate()
                                .text_size(metrics::font_size_xs())
                                .text_color(subtle)
                                .child(meta)
                        })),
                )
                .child(actions);
            rows = rows.child(row);
        }

        let workspaces_card = div()
            .flex()
            .flex_col()
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .overflow_hidden()
            .child(
                div()
                    .px(metrics::SPACE_5)
                    .py(metrics::SPACE_4)
                    .text_size(metrics::font_size_2xs())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(subtle)
                    .child(
                        t!(l, "settings-accounts-list-title")
                            .into_owned()
                            .to_uppercase(),
                    ),
            )
            .child(rows);

        let cache = self.stepper_control(
            cx,
            "settings-cache-mb",
            s.storage.cache_mb,
            t!(l, "settings-unit-mb").into_owned(),
            (
                t!(l, "settings-step-cache-dec").into_owned(),
                t!(l, "settings-step-cache-inc").into_owned(),
            ),
            CACHE_MB_STEPS,
            |s| s.storage.cache_mb,
            StorageChange::CacheMb,
        );
        let retention = self.stepper_control(
            cx,
            "settings-retention",
            s.storage.retention_days,
            t!(l, "settings-unit-days").into_owned(),
            (
                t!(l, "settings-step-retention-dec").into_owned(),
                t!(l, "settings-step-retention-inc").into_owned(),
            ),
            RETENTION_STEPS,
            |s| s.storage.retention_days,
            StorageChange::RetentionDays,
        );
        let clear = self.wire(
            components::controls::danger_small_button_with_icon(
                "settings-clear-cache",
                components::icon::IconName::Trash,
                t!(l, "settings-store-clear").into_owned(),
                &colors,
                cx.theme().status().error,
            )
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "settings-store-clear").into_owned())
            })
            .debug_selector(|| "settings-clear-cache".into()),
            cx,
            |v, window, cx| {
                let l = i18n::gpui::localizer(cx);
                v.confirm(
                    t!(l, "settings-store-clear-title").into_owned(),
                    t!(l, "settings-store-clear-detail").into_owned(),
                    t!(l, "settings-store-clear").into_owned(),
                    true,
                    Some(components::icon::IconName::Trash),
                    Default::default(),
                    window,
                    cx,
                    |_, _, cx| super::host(cx).clear_cache(cx),
                );
            },
        );
        let restart = Some(t!(l, "settings-applies-on-restart").into_owned().into());
        let store_body = div()
            .flex()
            .flex_col()
            .child(settings_row(
                t!(l, "settings-store-cache").into_owned(),
                restart.clone(),
                cache,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-store-retention").into_owned(),
                restart,
                retention,
                &colors,
                subtle,
            ))
            .child(settings_row(
                t!(l, "settings-store-clear-label").into_owned(),
                Some(t!(l, "settings-store-clear-help").into_owned().into()),
                clear,
                &colors,
                subtle,
            ));
        let store_card = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_col()
            .gap(metrics::SPACE_4)
            .p(metrics::SPACE_5)
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .child(
                        components::icon::Icon::new(components::icon::IconName::Shield)
                            .size(metrics::ICON_SIZE_LG)
                            .color(if store_open { success } else { warning }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(metrics::font_size_md())
                            .font_weight(metrics::font_weight_semibold())
                            .child(t!(l, "settings-store-title").into_owned()),
                    )
                    .child(if store_open {
                        status_pill(
                            t!(l, "settings-accounts-encrypted").into_owned(),
                            tokens.success_soft,
                            success,
                        )
                        .debug_selector(|| "settings-store-encrypted".into())
                    } else {
                        status_pill(
                            t!(l, "settings-store-not-open").into_owned(),
                            tokens.warning_soft,
                            warning,
                        )
                        .debug_selector(|| "settings-store-not-open".into())
                    }),
            )
            .child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(subtle)
                    .child(t!(l, "settings-store-desc").into_owned()),
            )
            .child(store_body);

        let privacy_body = self.privacy_body(l, cx);
        let export = self.wire(
            small_button_with_icon(
                "settings-accounts-export",
                components::icon::IconName::Download,
                t!(l, "settings-accounts-export").into_owned(),
                ButtonKind::Secondary,
                &colors,
            )
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "settings-accounts-export").into_owned())
            })
            .debug_selector(|| "settings-accounts-export".into()),
            cx,
            |v, _, cx| v.export_diagnostics(cx),
        );
        let export_box = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .p(metrics::SPACE_5)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_dashed()
            .border_color(colors.border_strong)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .flex_col()
                    .gap(metrics::SPACE_1)
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .font_weight(metrics::font_weight_semibold())
                            .child(t!(l, "settings-accounts-export-title").into_owned()),
                    )
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(subtle)
                            .child(t!(l, "settings-accounts-export-help").into_owned()),
                    ),
            )
            .child(export);
        let credentials_card = div()
            .flex()
            .flex_1()
            .min_w_0()
            .flex_col()
            .gap(metrics::SPACE_4)
            .p(metrics::SPACE_5)
            .rounded(metrics::radius_lg())
            .border(metrics::border_width_hairline())
            .border_color(colors.border)
            .bg(colors.surface_background)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .child(
                        components::icon::Icon::new(components::icon::IconName::Key)
                            .size(metrics::ICON_SIZE_LG)
                            .color(tokens.accent_soft_text),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::font_size_md())
                            .font_weight(metrics::font_weight_semibold())
                            .child(t!(l, "settings-accounts-credentials-title").into_owned()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(metrics::SPACE_4)
                    .p(metrics::SPACE_5)
                    .rounded(metrics::radius_md())
                    .bg(status_colors.info_soft)
                    .child(
                        div().flex_none().mt(metrics::SPACE_1).child(
                            components::icon::Icon::new(components::icon::IconName::Info)
                                .size(metrics::ICON_SIZE_BASE)
                                .color(status_colors.info),
                        ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(metrics::font_size_xs())
                            .text_color(colors.text)
                            .child(t!(l, "settings-accounts-credentials-banner").into_owned()),
                    ),
            )
            .child(settings_row(
                t!(l, "settings-accounts-credentials-in").into_owned(),
                None,
                div()
                    .text_size(metrics::font_size_sm())
                    .text_color(colors.text_muted)
                    .child(credentials_location(l)),
                &colors,
                subtle,
            ))
            .child(privacy_body)
            .child(export_box);

        let cards = div()
            .flex()
            .items_stretch()
            .gap(metrics::SPACE_6)
            .child(store_card)
            .child(credentials_card);

        let delete = self.delete_all_button("settings-delete-all", l, cx);
        let danger = div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_4)
            .child(
                div()
                    .text_size(metrics::font_size_sm())
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(error)
                    .child(t!(l, "settings-danger-title").into_owned()),
            )
            .child(
                div()
                    .p(metrics::SPACE_5)
                    .rounded(metrics::radius_md())
                    .border(metrics::border_width_hairline())
                    .border_color(error)
                    .child(settings_row(
                        t!(l, "settings-danger-delete").into_owned(),
                        Some(t!(l, "settings-danger-delete-help").into_owned().into()),
                        delete,
                        &colors,
                        subtle,
                    )),
            );

        let add = self.wire(
            small_button_with_icon(
                "settings-add-workspace",
                components::icon::IconName::Plus,
                t!(l, "settings-accounts-add").into_owned(),
                ButtonKind::Primary,
                &colors,
            )
            .when(self.a11y, |el| {
                el.a11y_button(true, || t!(l, "settings-accounts-add").into_owned())
            })
            .debug_selector(|| "settings-add-workspace".into()),
            cx,
            |_, _, cx| {
                super::host(cx).add_workspace(cx);
            },
        );

        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(metrics::SPACE_5)
                    .child(div().flex_1().min_w_0().child(Self::page_header(
                        t!(l, "settings-accounts-title").into_owned(),
                        Some(t!(l, "settings-accounts-subtitle").into_owned()),
                        &colors,
                    )))
                    .child(div().flex_none().child(add)),
            )
            .child(workspaces_card)
            .child(cards)
            .child(danger)
            .pb(metrics::SPACE_8)
    }

    /// Lock store when idle and Crash reports, as segmented choices.
    fn privacy_body(&mut self, l: &i18n::Localizer, cx: &mut Context<Self>) -> gpui::Div {
        let colors = *cx.theme().colors();
        let subtle = themes::parla_tokens(cx.theme()).text_subtle;
        let s = self.settings(cx);
        let mut lock_segments = Vec::with_capacity(settings::LOCK_AFTER_STEPS.len());
        for &m in settings::LOCK_AFTER_STEPS {
            let (id, label) = match m {
                0 => (
                    "settings-lock-off".to_string(),
                    t!(l, "settings-lock-off").into_owned(),
                ),
                60 => (
                    "settings-lock-60".to_string(),
                    t!(l, "settings-lock-hour").into_owned(),
                ),
                n => (
                    format!("settings-lock-{n}"),
                    t!(l, "settings-lock-minutes", n = n).into_owned(),
                ),
            };
            let on = s.storage.lock_after_minutes == m;
            let el = segment(id, label.clone(), on, &colors)
                .when(self.a11y, |el| el.a11y_radio(true, || label, on));
            lock_segments.push(self.wire(el, cx, move |v, _, cx| {
                v.apply(PrivacyChange::LockAfterMinutes(m), cx)
            }));
        }
        let mut crash_segments = Vec::with_capacity(3);
        for (mode, id, label) in [
            (
                CrashReports::Off,
                "settings-crash-off",
                t!(l, "settings-crash-off").into_owned(),
            ),
            (
                CrashReports::Ask,
                "settings-crash-ask",
                t!(l, "settings-crash-ask").into_owned(),
            ),
            (
                CrashReports::Local,
                "settings-crash-local",
                t!(l, "settings-crash-local").into_owned(),
            ),
        ] {
            let on = s.crash_reports == mode;
            let el = segment(id, label.clone(), on, &colors)
                .when(self.a11y, |el| el.a11y_radio(true, || label, on));
            crash_segments.push(self.wire(el, cx, move |v, _, cx| {
                v.apply(PrivacyChange::CrashReports(mode), cx)
            }));
        }
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .text_color(colors.text)
                            .child(t!(l, "settings-lock-idle").into_owned()),
                    )
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(subtle)
                            .child(t!(l, "settings-lock-idle-help").into_owned()),
                    )
                    .child(
                        segmented_group(
                            "settings-lock-group",
                            t!(l, "settings-lock-idle").into_owned(),
                            lock_segments,
                            &colors,
                        )
                        .self_start(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(metrics::SPACE_2)
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .text_color(colors.text)
                            .child(t!(l, "settings-crash").into_owned()),
                    )
                    .child(
                        div()
                            .text_size(metrics::font_size_xs())
                            .text_color(subtle)
                            .child(t!(l, "settings-crash-help").into_owned()),
                    )
                    .child(
                        segmented_group(
                            "settings-crash-group",
                            t!(l, "settings-crash").into_owned(),
                            crash_segments,
                            &colors,
                        )
                        .self_start(),
                    ),
            )
    }
}

//! The pinned-version notice: when an automatic install (reinstall for a new
//! plugin API, rename migration, the picker's install) cannot keep a plugin's
//! pin, it installs the channel's newest version and a toast names both
//! versions, "<Plugin> <pinned> is no longer available; installed <new>.",
//! with **Review** opening Settings > Plugins.
//!
//! The same toast style reports automatic updates at launch: "<Plugin> updated
//! to <version>." when a newer version that asks for no new permissions was
//! installed, and "<Plugin> <version> asks for new permissions." with
//! **Review** when one waits for the Update chip and the install dialog.
//!
//! The manager keeps at most one notice of each kind per plugin until the app
//! drains them with [`show_pending`], so nothing grows while no window is
//! open.

use components::icon::IconName;
use components::{Toast, ToastKind, Toasts};
use gpui::{App, SharedString};

use crate::manager::{PinDropped, PluginManager, UpdateNotice, UpdateNoticeKind};
use crate::official;

/// The toast for `n`, in the active language.
pub fn toast(n: &PinDropped, cx: &App) -> Toast {
    let name = official::get(&n.id)
        .map_or(n.id.as_str(), |o| o.title)
        .to_owned();
    let text = SharedString::from(
        t!(
            cx,
            "plugin-pin-dropped",
            name = name,
            pinned = n.pinned.clone(),
            installed = n.installed.clone()
        )
        .into_owned(),
    );
    with_review(Toast::new(ToastKind::Info, text).icon(IconName::Shield), cx)
}

/// The toast for an automatic update's outcome.
pub fn update_toast(n: &UpdateNotice, cx: &App) -> Toast {
    let name = official::get(&n.id)
        .map_or(n.id.as_str(), |o| o.title)
        .to_owned();
    match n.kind {
        UpdateNoticeKind::Updated => {
            let text = SharedString::from(
                t!(
                    cx,
                    "plugin-auto-updated",
                    name = name,
                    version = n.version.clone()
                )
                .into_owned(),
            );
            Toast::new(ToastKind::Info, text).icon(IconName::Shield)
        }
        UpdateNoticeKind::NeedsConsent => {
            let text = SharedString::from(
                t!(
                    cx,
                    "plugin-update-needs-consent",
                    name = name,
                    version = n.version.clone()
                )
                .into_owned(),
            );
            with_review(Toast::new(ToastKind::Info, text).icon(IconName::Shield), cx)
        }
    }
}

/// `toast` with the **Review** action, which opens Settings > Plugins.
fn with_review(toast: Toast, cx: &App) -> Toast {
    let review = t!(cx, "plugin-denied-review").into_owned();
    toast.action(review, |cx| {
        if let Some(host) = cx.try_global::<crate::HostHooks>().copied() {
            (host.open_plugin_settings)(cx);
        } else {
            app_core::log::warn("plugin toast: host hooks missing, Review does nothing");
        }
    })
}

/// Shows a toast for every notice `manager` holds, and forgets them.
pub fn show_pending(manager: &PluginManager, cx: &mut App) {
    for notice in manager.take_pin_notices() {
        let toast = toast(&notice, cx);
        Toasts::push(cx, toast);
    }
    for notice in manager.take_update_notices() {
        let toast = update_toast(&notice, cx);
        Toasts::push(cx, toast);
    }
}

//! The pinned-version notice: when an automatic install (reinstall for a new
//! plugin API, rename migration, the picker's install) cannot keep a plugin's
//! pin, it installs the channel's newest version and a toast names both
//! versions, "<Plugin> <pinned> is no longer available; installed <new>.",
//! with **Review** opening Settings > Plugins.
//!
//! The manager keeps at most one notice per plugin until the app drains them
//! with [`show_pending`], so nothing grows while no window is open.

use components::icon::IconName;
use components::{Toast, ToastKind, Toasts};
use gpui::{App, SharedString};

use crate::manager::{PinDropped, PluginManager};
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
    let review = t!(cx, "plugin-denied-review").into_owned();
    Toast::new(ToastKind::Info, text)
        .icon(IconName::Shield)
        .action(review, |cx| {
            if let Some(host) = cx.try_global::<crate::HostHooks>().copied() {
                (host.open_plugin_settings)(cx);
            } else {
                app_core::log::warn("plugin pin toast: host hooks missing, Review does nothing");
            }
        })
}

/// Shows a toast for every notice `manager` holds, and forgets them.
pub fn show_pending(manager: &PluginManager, cx: &mut App) {
    for notice in manager.take_pin_notices() {
        let toast = toast(&notice, cx);
        Toasts::push(cx, toast);
    }
}

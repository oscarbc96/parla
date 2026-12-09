//! The permission notice (board ErrorStates, "Plugin crashed, permission
//! denied"): when the host refuses a plugin's call, a toast in the active
//! window says what it tried, "<Plugin> tried to use network: <host> (not
//! allowed)", with **Review** opening Settings › Plugins.
//!
//! At most one toast per plugin and capability is on screen or waiting: a
//! plugin that keeps trying shows nothing new until the user dismisses it
//! (or it times out). The map holds only live toasts, so it stays bounded by
//! the toast stack's own cap.

use std::collections::HashMap;

use components::icon::IconName;
use components::{Toast, ToastId, ToastKind, ToastStack, Toasts};
use gpui::{App, Entity, Global, SharedString};

use crate::official;

/// The live permission toasts, keyed by plugin and capability.
#[derive(Default)]
struct DeniedToasts {
    live: HashMap<(String, String), (Entity<ToastStack>, ToastId)>,
}

impl Global for DeniedToasts {}

/// The plugin's name as the user knows it: the catalog title, else its id.
fn plugin_name(plugin: &str) -> &str {
    official::get(plugin).map_or(plugin, |o| o.title)
}

/// Splits a denial text (`network: api.example.com`) into the capability and
/// what it named; a bare capability has no detail.
pub fn parse(what: &str) -> (&str, Option<&str>) {
    match what.split_once(": ") {
        Some((capability, detail)) if !detail.trim().is_empty() => {
            (capability.trim(), Some(detail.trim()))
        }
        _ => (what.trim().trim_end_matches(':'), None),
    }
}

/// The toast's text for `plugin` refused `what`, in the active language.
pub fn message(plugin: &str, what: &str, cx: &App) -> String {
    let name = plugin_name(plugin).to_owned();
    match parse(what) {
        (capability, Some(detail)) => t!(
            cx,
            "plugin-denied",
            name = name,
            capability = capability.to_owned(),
            detail = detail.to_owned()
        )
        .into_owned(),
        (capability, None) => t!(
            cx,
            "plugin-denied-bare",
            name = name,
            capability = capability.to_owned()
        )
        .into_owned(),
    }
}

/// The permission toast: the shield, the message and **Review**, which opens
/// Settings › Plugins.
pub fn toast(plugin: &str, what: &str, cx: &App) -> Toast {
    let text = SharedString::from(message(plugin, what, cx));
    let review = t!(cx, "plugin-denied-review").into_owned();
    Toast::new(ToastKind::Error, text)
        .icon(IconName::Shield)
        .action(review, |cx| {
            if let Some(host) = cx.try_global::<crate::HostHooks>().copied() {
                (host.open_plugin_settings)(cx);
            } else {
                app_core::log::warn(
                    "plugin permission toast: host hooks missing, Review does nothing",
                );
            }
        })
}

/// Shows the permission toast for `plugin` refused `what`, unless one for
/// the same plugin and capability is still up.
pub fn notify(plugin: &str, what: &str, cx: &mut App) {
    let key = (plugin.to_owned(), parse(what).0.to_owned());
    if !cx.has_global::<DeniedToasts>() {
        cx.set_global(DeniedToasts::default());
    }
    let live = std::mem::take(&mut cx.global_mut::<DeniedToasts>().live);
    let live: HashMap<_, _> = live
        .into_iter()
        .filter(|(_, (stack, id))| stack.read(cx).contains(*id))
        .collect();
    let up = live.contains_key(&key);
    cx.global_mut::<DeniedToasts>().live = live;
    if up {
        return;
    }
    let id = Toasts::push(cx, toast(plugin, what, cx));
    if let Some(stack) = Toasts::target(cx) {
        cx.global_mut::<DeniedToasts>()
            .live
            .insert(key, (stack, id));
    }
}

#[cfg(test)]
mod tests {
    use super::parse;

    #[test]
    fn a_denial_splits_into_capability_and_detail() {
        assert_eq!(
            parse("network: api.example.com"),
            ("network", Some("api.example.com"))
        );
        assert_eq!(parse("network"), ("network", None));
        assert_eq!(parse("network: "), ("network", None));
    }
}

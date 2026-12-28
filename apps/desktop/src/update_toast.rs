//! The "update available" toast: **Update**, progress and the failure states,
//! each with the download link as the fallback. It never times out, and an
//! installed update is announced by the card instead ([`crate::update_banner`]).

use components::{Toast, ToastKind, Toasts};
use gpui::{App, WindowId};

use crate::toast::ConfigBanner;
use crate::updates::{UpdateNotice, UpdatePhase};

/// The toast's key: one update toast, ever.
const KEY: &str = "update";

/// Makes the toast match the notice in [`ConfigBanner`]: shown, replaced or
/// removed. Runs whenever the banner changes and when a window closes.
pub fn sync(cx: &mut App) {
    let notice = cx
        .try_global::<ConfigBanner>()
        .and_then(|b| b.update.clone())
        .filter(|n| n.phase != UpdatePhase::Ready);
    match notice {
        Some(n) => {
            let toast = toast(cx, &n);
            Toasts::upsert(cx, toast);
        }
        None => Toasts::remove(cx, KEY),
    }
}

/// A window closed, maybe the one showing the toast: shows it in another.
pub fn window_closed(cx: &mut App, wid: WindowId) {
    Toasts::forget(cx, wid);
    sync(cx);
}

fn toast(cx: &App, notice: &UpdateNotice) -> Toast {
    let failed = matches!(notice.phase, UpdatePhase::Failed(_));
    let offered = matches!(notice.phase, UpdatePhase::Offer);
    let kind = if failed {
        ToastKind::Error
    } else {
        ToastKind::Update
    };
    let mut toast = Toast::new(kind, notice.text.clone())
        .key(KEY)
        .persistent()
        .selector("update-banner")
        .progress_selector("update-progress");
    // Why only Download is offered (a build that cannot replace itself).
    if let Some(hint) = &notice.hint {
        toast = toast.detail(hint.clone());
    }
    if let UpdatePhase::Downloading { percent } = notice.phase {
        toast = toast.progress(f32::from(percent) / 100.0);
    }
    // When macOS blocked the install, allowing it comes first; Try again follows.
    if let Some(label) = &notice.settings_label {
        toast = toast.primary_action("update-open-settings", label.clone(), |cx| {
            cx.open_url(crate::updates::APP_MANAGEMENT_SETTINGS);
        });
    }
    if let Some(label) = &notice.install_label {
        let run = |cx: &mut App| crate::updates::start_install(cx);
        toast = if notice.settings_label.is_none() {
            toast.primary_action("update-install", label.clone(), run)
        } else {
            toast.sticky_action("update-install", label.clone(), run)
        };
    }
    if offered {
        let url = notice.url.clone();
        let label = i18n::gpui::localizer(cx);
        toast = toast.sticky_action(
            "update-release-notes",
            t!(label, "update-release-notes").into_owned(),
            move |cx| cx.open_url(&url),
        );
    }
    if offered || failed {
        let url = notice.url.clone();
        let run = move |cx: &mut App| cx.open_url(&url);
        // Filled when it is the only way in (no in-app Update).
        toast = if notice.install_label.is_none() {
            toast.primary_action("update-download", notice.download_label.clone(), run)
        } else {
            toast.sticky_action("update-download", notice.download_label.clone(), run)
        };
        let tag = notice.tag.clone();
        if offered {
            toast = toast.sticky_action("update-skip", notice.skip_label.clone(), move |cx| {
                crate::updates::skip_version(&tag, cx)
            });
        }
        toast = toast.on_close("update-dismiss", crate::updates::dismiss_offer);
    } else {
        toast = toast.unclosable();
    }
    toast
}

use std::sync::Arc;

use domain::ProviderFactory;
use domain::links::{self, LinkWorkspaces};
pub use domain::links::{ParlaLink, PermalinkResolution, ResolvedLink, parse_parla_url};
use gpui::App;
use settings::{ProviderId, WorkspaceKey};

use crate::workspaces::WorkspacesHandle;

/// The workspaces seen through GPUI state. One without a session (signed out,
/// or it could not start) counts once no start is awaited: its pane says so.
struct Host<'a> {
    workspaces: &'a crate::workspaces::Workspaces,
    cx: &'a App,
}

impl LinkWorkspaces for Host<'_> {
    fn factories(&self) -> &[Arc<dyn ProviderFactory>] {
        self.workspaces.registry().factories()
    }

    fn match_workspace(&self, provider: &ProviderId, hint: &str) -> Option<WorkspaceKey> {
        let w = self.workspaces;
        for account in w.accounts() {
            // A link in the provider's own scheme names the workspace by id.
            if account.key.provider == *provider
                && account.key.id.0 == hint
                && self.is_signed_in(&account.key)
            {
                return Some(account.key.clone());
            }
            let Some(session) = w.session(&account.key) else {
                continue;
            };
            let origin = session.read(self.cx).web_origin();
            let Some(origin) = origin else { continue };
            if links::origin_matches_hint(&origin, hint) {
                return Some(account.key.clone());
            }
        }
        None
    }

    fn is_signed_in(&self, ws: &WorkspaceKey) -> bool {
        let w = self.workspaces;
        w.session(ws).is_some() || (!w.is_starting() && w.accounts().iter().any(|a| a.key == *ws))
    }
}

pub fn resolve_url(url: &str, cx: &App) -> ResolvedLink {
    let workspaces = cx.try_global::<WorkspacesHandle>().map(|h| h.0.read(cx));
    resolve_url_with(url, workspaces, cx)
}

/// Resolves `url` using the provided workspaces state when available.
pub(crate) fn resolve_url_with(
    url: &str,
    workspaces: Option<&crate::workspaces::Workspaces>,
    cx: &App,
) -> ResolvedLink {
    let host = workspaces.map(|workspaces| Host { workspaces, cx });
    links::resolve_url(url, host.as_ref().map(|h| h as &dyn LinkWorkspaces))
}

/// True when `url` was recognized as a provider permalink but could not be
/// matched to a signed-in workspace yet, so resolving it may need to wait for
/// workspace starts to finish.
pub fn should_queue_while_starting(url: &str, cx: &App) -> bool {
    let workspaces = cx.try_global::<WorkspacesHandle>().map(|h| h.0.read(cx));
    let host = workspaces.map(|workspaces| Host { workspaces, cx });
    links::should_queue_while_starting(url, host.as_ref().map(|h| h as &dyn LinkWorkspaces))
}

/// Handles an OS-opened URL: shows the window, then opens the link in it or
/// queues it until the workspace session it needs is ready.
pub fn handle_open_url(
    url: String,
    show: &dyn Fn(&mut App),
    window: Option<gpui::WindowHandle<crate::root_view::RootView>>,
    cx: &mut App,
) {
    show(cx);
    if let Some(handle) = window {
        handle
            .update(cx, |root, window, cx| root.open_link_url(url, window, cx))
            .ok();
    } else if let Some(w) = cx.try_global::<WorkspacesHandle>().map(|h| h.0.clone()) {
        w.update(cx, |w, cx| w.queue_link(url, cx));
    }
}

/// Opens `url` in the frontmost main window (a message or thread link that a
/// pop-out or viewer window cannot show itself), bringing the app forward.
/// `false` when there is no main window.
pub fn open_in_main_window(url: String, cx: &mut App) -> bool {
    let front = cx
        .try_global::<WorkspacesHandle>()
        .and_then(|h| h.0.read(cx).front_window())
        .and_then(|w| w.downcast::<crate::root_view::RootView>());
    let Some(handle) = front else {
        return false;
    };
    let opened = handle
        .update(cx, |root, window, cx| root.open_link_url(url, window, cx))
        .is_ok();
    if opened {
        cx.activate(true);
    }
    opened
}

/// The trimmed URL to intercept from a quick-switcher paste, when it is a lone
/// `<scheme>://` link (`parla://`, `https://`, a provider's own app link) and
/// not text that merely contains a URL.
pub fn lone_pasted_link(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return None;
    }
    let (scheme, _) = trimmed.split_once("://")?;
    let mut chars = scheme.chars();
    let starts_with_letter = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    (starts_with_letter && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
        .then_some(trimmed)
}

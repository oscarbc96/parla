//! The GPUI side of the sign-in contract. The contract itself ([`SignIn`],
//! [`WorkspaceAdder`] and their data types) lives in the GPUI-free `sign_in`
//! crate, so providers never compile the UI toolkit; this crate re-exports it
//! and adapts a GPUI window and app to the neutral host interface
//! ([`GpuiHost`]). Values typed into fields are never logged or echoed.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Window};
use sign_in::LocalizerSource;

pub use sign_in::{
    AddState, AddStep, Candidate, Capability, HostConfirm, HostTask, HostWindow, Keychain,
    KeychainError, Proceed, ProviderLogo, RefreshOutcome, RefreshStep, SignIn, SignInError,
    SignInField, SignInFieldKind, SignInHost, SignInInsets, SignInOption, SignInResult, SignInText,
    WorkspaceAdder, WorkspaceChoice, WorkspacePickerSession, host_ready, overlay_top, picker,
    provider_initials, ready_candidates, stop_steps,
};

/// Height of the browser bar kept above a provider window (lock, waiting state,
/// private-window chip and Cancel), while the provider covers the rest.
pub const OVERLAY_TOP: gpui::Pixels = themes::metrics::LAYOUT_SIGN_IN_TOP;

/// A GPUI window as a [`HostWindow`].
pub struct GpuiWindow<'a>(pub &'a Window);

impl raw_window_handle::HasWindowHandle for GpuiWindow<'_> {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        raw_window_handle::HasWindowHandle::window_handle(self.0)
    }
}

impl HostWindow for GpuiWindow<'_> {
    fn size(&self) -> (f32, f32) {
        let s = self.0.viewport_size();
        (s.width.as_f32(), s.height.as_f32())
    }
}

/// The host a GPUI window and app give a sign-in call. Built per call from the
/// window and app the caller holds.
pub struct GpuiHost<'a> {
    window: GpuiWindow<'a>,
    localizer: Arc<i18n::Localizer>,
    opener: Rc<dyn Fn(&str)>,
}

impl<'a> GpuiHost<'a> {
    pub fn new(window: &'a Window, cx: &App) -> Self {
        let app = cx.to_async();
        Self {
            window: GpuiWindow(window),
            localizer: i18n::gpui::localizer(cx),
            opener: Rc::new(move |url| app.update(|cx| cx.open_url(url))),
        }
    }
}

impl LocalizerSource for GpuiHost<'_> {
    fn localizer(&self) -> Arc<i18n::Localizer> {
        self.localizer.clone()
    }
}

impl SignInHost for GpuiHost<'_> {
    fn window(&self) -> &dyn HostWindow {
        &self.window
    }

    fn url_opener(&self) -> Rc<dyn Fn(&str)> {
        self.opener.clone()
    }
}

/// GPUI's credentials API as the neutral [`sign_in::Keychain`].
#[derive(Clone)]
pub struct GpuiKeychain(pub gpui::AsyncApp);

impl sign_in::Keychain for GpuiKeychain {
    async fn read(&self, url: &str) -> Result<Option<(String, Vec<u8>)>, sign_in::KeychainError> {
        self.0
            .update(|cx| cx.read_credentials(url))
            .await
            .map_err(|e| sign_in::KeychainError::Failed(e.to_string()))
    }

    async fn write(
        &self,
        url: &str,
        account: &str,
        secret: &[u8],
    ) -> Result<(), sign_in::KeychainError> {
        self.0
            .update(|cx| cx.write_credentials(url, account, secret))
            .await
            .map_err(|e| sign_in::KeychainError::Failed(e.to_string()))
    }

    async fn delete(&self, url: &str) -> Result<(), sign_in::KeychainError> {
        self.0
            .update(|cx| cx.delete_credentials(url))
            .await
            .map_err(|e| sign_in::KeychainError::Failed(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_overlay_bar_matches_its_layout_metric() {
        assert_eq!(super::OVERLAY_TOP.as_f32(), sign_in::OVERLAY_BAR_HEIGHT);
    }
}

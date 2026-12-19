//! `parla:client-plugin/ui`: panels, view updates, toasts, the clipboard and links
//! (spec 9.8). The host only checks; the app's backend draws.
//!
//! Checked here, before the backend is called:
//! - `open-panel` needs the `panel` capability and a panel id the manifest
//!   declares;
//! - `update`, `patch`, `close` and `refresh-after` only work on a view the
//!   instance owns: one the host handed to `render` or sent an event for,
//!   or a panel it opened;
//! - every tree is converted and validated (`invalid`, or `limit` for its
//!   size) for the plugin's grant;
//! - `refresh-after` is at least 5 s;
//! - `progress` is at most 120 bytes of plain text (blank is none); the host
//!   clears it when the guest call that set it returns;
//! - `toast` is at most 200 bytes, and only while handling a user action or
//!   with a view open;
//! - `copy` needs `clipboard_write`, is at most 1 MB, and only works while
//!   handling a user action;
//! - `open-url` is https only and only works while handling a user action.
//!
//! `update` and `patch` on a web view (see `web`) are `unsupported`; `close`
//! closes it.
//!
//! `set-image` needs the owner of a view that is not a web page, a key of 1 to
//! 32 bytes of `[a-z0-9-]`, at most 256 KiB of bytes and at most 8 images
//! per view (a key already set is replaced); the app decodes the bytes.
//!
//! `notify` and `open-conversation` are not built yet.

use std::sync::Arc;

use client_plugin_view::ViewTree;
use domain::Capabilities;
use url::Url;

use super::parla::client_plugin::types::{
    ConversationId, Error, MessageId, NodeId, ViewId, WorkspaceId,
};
use super::parla::client_plugin::ui;
use crate::backend::{ApiError, ImageFormat, MAX_IMAGE_BYTES, ToastKind, UiReply, UiRequest};
use crate::caps::{self, CallContext, Denied, HostCall, Origin};
use crate::linker::{Handling, MAX_VIEW_IMAGES, MAX_WINDOWS, PluginState};
use crate::view;

/// Longest window title.
pub const MAX_WINDOW_TITLE_BYTES: usize = 100;
/// Longest toast text.
pub const MAX_TOAST_BYTES: usize = 200;
/// Longest text `copy` takes.
pub const MAX_COPY_BYTES: usize = 1 << 20;
/// Shortest `refresh-after`, in seconds; shorter requests are raised to it.
pub const MIN_REFRESH_SECONDS: u32 = 5;
/// Longest progress step, in bytes.
pub const MAX_PROGRESS_BYTES: usize = 120;
/// Longest URL `open-url` takes.
pub const MAX_URL_BYTES: usize = 8 * 1024;

pub(super) fn denied(e: Denied) -> ApiError {
    match e {
        Denied::Missing(need) => ApiError::Denied(need.to_string()),
        Denied::NotHttps => ApiError::Invalid("only https URLs are allowed".to_owned()),
        Denied::InvalidUrl => ApiError::Invalid(e.to_string()),
        other => ApiError::Denied(other.to_string()),
    }
}

impl PluginState {
    /// Checks a `ui` call that has no view against the grant and what the
    /// instance is handling.
    pub(super) fn check_ui(&self, call: &HostCall) -> Result<(), ApiError> {
        let provider = Capabilities::default();
        // The checker knows views by number; whether any is open is all the
        // toast rule needs.
        let open = [caps::ViewId(0)];
        let cx = CallContext {
            provider: &provider,
            conversation: None,
            message: None,
            origin: match self.handling() {
                Handling::Background => Origin::Other,
                Handling::Refresh => Origin::View,
                Handling::UserAction => Origin::UserAction { composer: false },
            },
            views: if self.owned_views().next().is_some() {
                &open
            } else {
                &[]
            },
            workspaces: None,
        };
        caps::check(self.grant(), call, &cx).map_err(denied)
    }

    /// `view` must be one the instance owns.
    pub(super) fn check_owner(&self, view: &str) -> Result<(), ApiError> {
        if self.owns_view(view) {
            Ok(())
        } else {
            Err(denied(Denied::NotOwner))
        }
    }

    /// A guest's tree, converted and validated for the grant.
    fn check_tree(&self, tree: ui::ViewTree) -> Result<ViewTree, ApiError> {
        view::checked_tree(tree, self.grant()).map_err(view::api_error)
    }

    /// Hands one checked call to the app. The future owns what it needs,
    /// so no borrow of the store data spans an await.
    fn forward(
        &self,
        request: UiRequest,
    ) -> impl Future<Output = Result<UiReply, ApiError>> + Send + use<> {
        let backend: Arc<dyn crate::backend::HostBackend> = self.context().backend.clone();
        let plugin = self.plugin_id().clone();
        async move { backend.ui(&plugin, request).await }
    }

    /// Ends the guest call in progress as far as `progress` is concerned:
    /// each view whose step the call left set is cleared in the app. The
    /// future owns what it needs, so it can run after the store is borrowed
    /// again.
    pub(crate) fn clear_progress(&mut self) -> impl Future<Output = ()> + Send + use<> {
        let views = self.take_progress();
        let calls: Vec<_> = views
            .into_iter()
            .map(|view| self.forward(UiRequest::Progress { view, step: None }))
            .collect();
        async move {
            for call in calls {
                // The view may be gone already; nothing to report.
                let _ = call.await;
            }
        }
    }

    fn forward_done(
        &self,
        request: UiRequest,
    ) -> impl Future<Output = Result<(), Error>> + Send + use<> {
        let call = self.forward(request);
        async move {
            call.await?;
            Ok(())
        }
    }
}

impl ui::Host for PluginState {
    async fn open_panel(&mut self, panel_id: String, tree: ui::ViewTree) -> Result<ViewId, Error> {
        self.check_ui(&HostCall::Panel)?;
        let declared = &self.manifest().contributions.panels;
        if !declared.iter().any(|p| p.id == panel_id) {
            return Err(ApiError::Invalid(
                "the manifest declares no panel with this id".to_owned(),
            )
            .into());
        }
        let tree = self.check_tree(tree)?;
        match self
            .forward(UiRequest::OpenPanel { panel_id, tree })
            .await?
        {
            UiReply::View(view) => {
                self.own_view(&view);
                Ok(view)
            }
            UiReply::Done => Err(ApiError::Failed("the panel has no view".to_owned()).into()),
        }
    }

    async fn open_window(
        &mut self,
        spec: ui::WindowSpec,
        tree: ui::ViewTree,
    ) -> Result<ViewId, Error> {
        self.check_ui(&HostCall::Window)?;
        if spec.title.len() > MAX_WINDOW_TITLE_BYTES {
            return Err(ApiError::Limit("window title".to_owned()).into());
        }
        if self.windows_open() >= MAX_WINDOWS {
            return Err(
                ApiError::Limit(format!("windows: at most {MAX_WINDOWS} per plugin")).into(),
            );
        }
        let tree = self.check_tree(tree)?;
        match self
            .forward(UiRequest::OpenWindow {
                title: spec.title,
                width: spec.width,
                height: spec.height,
                tree,
            })
            .await?
        {
            UiReply::View(view) => {
                self.own_window(&view);
                Ok(view)
            }
            UiReply::Done => Err(ApiError::Failed("the window has no view".to_owned()).into()),
        }
    }

    async fn update(&mut self, view: ViewId, tree: ui::ViewTree) -> Result<(), Error> {
        self.check_owner(&view)?;
        // A web page has no tree to replace.
        if self.is_web_view(&view) {
            return Err(Error::Unsupported);
        }
        let tree = self.check_tree(tree)?;
        self.forward_done(UiRequest::Update { view, tree }).await
    }

    async fn patch(&mut self, view: ViewId, node: NodeId, tree: ui::ViewTree) -> Result<(), Error> {
        self.check_owner(&view)?;
        if self.is_web_view(&view) {
            return Err(Error::Unsupported);
        }
        // The patch alone; the app checks the patched view as a whole.
        let tree = self.check_tree(tree)?;
        self.forward_done(UiRequest::Patch { view, node, tree })
            .await
    }

    async fn set_image(
        &mut self,
        view: ViewId,
        key: String,
        format: ui::ImageFormat,
        bytes: Vec<u8>,
    ) -> Result<(), Error> {
        self.check_owner(&view)?;
        // A web page has no image nodes.
        if self.is_web_view(&view) {
            return Err(Error::Unsupported);
        }
        if !client_plugin_view::valid_image_key(&key) {
            return Err(
                ApiError::Invalid("image key: 1 to 32 bytes of a-z, 0-9 and -".to_owned()).into(),
            );
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(ApiError::Limit("image: at most 256 KiB".to_owned()).into());
        }
        if !self.image_fits(&view, &key) {
            return Err(
                ApiError::Limit(format!("images: at most {MAX_VIEW_IMAGES} per view")).into(),
            );
        }
        let format = match format {
            ui::ImageFormat::Png => ImageFormat::Png,
            ui::ImageFormat::Svg => ImageFormat::Svg,
        };
        self.forward_done(UiRequest::SetImage {
            view: view.clone(),
            key: key.clone(),
            format,
            bytes,
        })
        .await?;
        self.note_image(&view, &key);
        Ok(())
    }

    async fn close(&mut self, view: ViewId) -> Result<(), Error> {
        self.check_owner(&view)?;
        self.forward_done(UiRequest::Close { view: view.clone() })
            .await?;
        self.forget_view(&view);
        Ok(())
    }

    async fn refresh_after(&mut self, view: ViewId, seconds: u32) -> Result<(), Error> {
        self.check_owner(&view)?;
        let seconds = seconds.max(MIN_REFRESH_SECONDS);
        self.forward_done(UiRequest::RefreshAfter { view, seconds })
            .await
    }

    async fn progress(&mut self, view: ViewId, step: Option<String>) -> Result<(), Error> {
        self.check_owner(&view)?;
        if step.as_ref().is_some_and(|s| s.len() > MAX_PROGRESS_BYTES) {
            return Err(ApiError::Invalid("progress step is too long".to_owned()).into());
        }
        let step = step.filter(|s| !s.trim().is_empty());
        self.forward_done(UiRequest::Progress {
            view: view.clone(),
            step: step.clone(),
        })
        .await?;
        self.note_progress(&view, step.is_some());
        Ok(())
    }

    async fn toast(&mut self, text: String, kind: ui::ToastKind) -> Result<(), Error> {
        if text.len() > MAX_TOAST_BYTES {
            return Err(ApiError::Limit("toast text".to_owned()).into());
        }
        self.check_ui(&HostCall::Toast)?;
        let kind = match kind {
            ui::ToastKind::Info => ToastKind::Info,
            ui::ToastKind::Success => ToastKind::Success,
            ui::ToastKind::Warning => ToastKind::Warning,
            ui::ToastKind::Error => ToastKind::Error,
        };
        self.forward_done(UiRequest::Toast { text, kind }).await
    }

    async fn notify(
        &mut self,
        _title: String,
        _body: String,
        _target: ui::NotifyTarget,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }

    async fn copy(&mut self, text: String) -> Result<(), Error> {
        self.check_ui(&HostCall::Copy)?;
        if text.len() > MAX_COPY_BYTES {
            return Err(ApiError::Limit("copy text".to_owned()).into());
        }
        self.forward_done(UiRequest::Copy { text }).await
    }

    async fn open_url(&mut self, url: String) -> Result<(), Error> {
        if url.len() > MAX_URL_BYTES {
            return Err(ApiError::Invalid("url is too long".to_owned()).into());
        }
        let parsed = Url::parse(&url).map_err(|_| ApiError::Invalid("url".to_owned()))?;
        self.check_ui(&HostCall::OpenUrl { url: parsed })?;
        self.forward_done(UiRequest::OpenUrl { url }).await
    }

    async fn open_conversation(
        &mut self,
        _ws: WorkspaceId,
        _conversation: ConversationId,
        _message: Option<MessageId>,
    ) -> Result<(), Error> {
        Err(Error::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::MemoryBackend;
    use crate::context::PluginContext;
    use ui::Host;

    fn state(backend: &Arc<MemoryBackend>) -> PluginState {
        let mut state = PluginState::with_context(PluginContext {
            backend: backend.clone(),
            ..PluginContext::default()
        });
        state.own_view("v1");
        state.own_view("v2");
        state
    }

    fn rt() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    fn progress(state: &mut PluginState, view: &str, step: Option<&str>) -> Result<(), Error> {
        rt().block_on(state.progress(view.to_owned(), step.map(str::to_owned)))
    }

    fn progress_requests(backend: &MemoryBackend) -> Vec<(String, Option<String>)> {
        backend
            .ui_requests()
            .into_iter()
            .filter_map(|r| match r {
                UiRequest::Progress { view, step } => Some((view, step)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn progress_is_forwarded_for_an_owned_view() {
        let backend = Arc::new(MemoryBackend::new());
        let mut s = state(&backend);
        progress(&mut s, "v1", Some("Loading pull requests")).unwrap();
        assert_eq!(
            progress_requests(&backend),
            [("v1".to_owned(), Some("Loading pull requests".to_owned()))]
        );
    }

    #[test]
    fn progress_needs_the_owner() {
        let backend = Arc::new(MemoryBackend::new());
        let mut s = state(&backend);
        let err = progress(&mut s, "other", Some("x")).unwrap_err();
        assert!(matches!(err, Error::Denied(_)), "{err:?}");
        assert!(progress_requests(&backend).is_empty());
    }

    #[test]
    fn progress_step_is_at_most_120_bytes() {
        let backend = Arc::new(MemoryBackend::new());
        let mut s = state(&backend);
        progress(&mut s, "v1", Some(&"x".repeat(120))).unwrap();
        let err = progress(&mut s, "v1", Some(&"x".repeat(121))).unwrap_err();
        assert!(matches!(err, Error::Invalid(_)), "{err:?}");
        assert_eq!(progress_requests(&backend).len(), 1);
    }

    #[test]
    fn a_blank_step_counts_as_none() {
        let backend = Arc::new(MemoryBackend::new());
        let mut s = state(&backend);
        progress(&mut s, "v1", Some("  \n")).unwrap();
        assert_eq!(progress_requests(&backend), [("v1".to_owned(), None)]);
    }

    #[test]
    fn a_step_a_call_left_set_is_cleared_when_it_returns() {
        let backend = Arc::new(MemoryBackend::new());
        let mut s = state(&backend);
        progress(&mut s, "v1", Some("one")).unwrap();
        progress(&mut s, "v2", Some("two")).unwrap();
        // The guest cleared v2 itself: nothing is left to clear for it.
        progress(&mut s, "v2", None).unwrap();
        let before = progress_requests(&backend).len();
        rt().block_on(s.clear_progress());
        let all = progress_requests(&backend);
        assert_eq!(&all[before..], [("v1".to_owned(), None)]);
        // A second end of call has nothing to clear.
        rt().block_on(s.clear_progress());
        assert_eq!(progress_requests(&backend).len(), all.len());
    }

    #[test]
    fn a_closed_view_is_not_cleared() {
        let backend = Arc::new(MemoryBackend::new());
        let mut s = state(&backend);
        progress(&mut s, "v1", Some("one")).unwrap();
        rt().block_on(s.close("v1".to_owned())).unwrap();
        let before = progress_requests(&backend).len();
        rt().block_on(s.clear_progress());
        assert_eq!(progress_requests(&backend).len(), before);
    }
}

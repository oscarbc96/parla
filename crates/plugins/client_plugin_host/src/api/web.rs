//! `parla:client-plugin/web`: web pages in a host-drawn panel or window.
//! The host only checks; the app draws the page inside its own chrome and
//! the plugin never sees its content.
//!
//! Checked here, before the backend is called:
//! - the URL is at most 8 KB, https, on a host of the `web` grant, with no
//!   port, user info or IP address (`invalid` for the form, `denied` for the
//!   grant);
//! - `open-panel` also needs the `panel` capability and a panel id the
//!   manifest declares; `open-window` the `windows` capability and a place
//!   among the 2 windows;
//! - `title` is at most 100 bytes and the header follows the view rules;
//! - `navigate` only works on a web view the instance opened.
//!
//! `available` needs no capability. Where it is false the backend answers
//! the open and navigate calls with `unsupported`.

use std::sync::Arc;

use url::Url;

use super::parla::client_plugin::types::{Error, ViewId};
use super::parla::client_plugin::{ui, web};
use super::ui::denied;
use crate::backend::{ApiError, HostBackend, WebPage, WebWindow};
use crate::caps::{Denied, HostCall};
use crate::linker::{MAX_WINDOWS, PluginState};
use crate::view;

/// Longest page title.
pub const MAX_PAGE_TITLE_BYTES: usize = 100;
/// Longest URL a page or `navigate` takes.
pub const MAX_PAGE_URL_BYTES: usize = 8 * 1024;

impl PluginState {
    /// `raw` as a URL the plugin may open: the form, then the `web` grant.
    fn check_page_url(&self, raw: &str) -> Result<(), ApiError> {
        if raw.len() > MAX_PAGE_URL_BYTES {
            return Err(ApiError::Invalid("url is too long".to_owned()));
        }
        let url = Url::parse(raw).map_err(|_| ApiError::Invalid("url".to_owned()))?;
        self.check_ui(&HostCall::Web { url })
    }

    /// The page as plain data, checked for the grant.
    fn check_page(&self, page: web::Page) -> Result<WebPage, ApiError> {
        self.check_page_url(&page.url)?;
        if page.title.len() > MAX_PAGE_TITLE_BYTES {
            return Err(ApiError::Limit("page title".to_owned()));
        }
        let header = page
            .header
            .map(|h| view::checked_header(h, self.grant()))
            .transpose()
            .map_err(view::api_error)?;
        Ok(WebPage {
            url: page.url,
            title: page.title,
            header,
        })
    }

    fn backend(&self) -> Arc<dyn HostBackend> {
        self.context().backend.clone()
    }
}

impl web::Host for PluginState {
    async fn available(&mut self) -> bool {
        self.backend().web_available()
    }

    async fn open_panel(&mut self, panel_id: String, page: web::Page) -> Result<ViewId, Error> {
        let page = self.check_page(page)?;
        self.check_ui(&HostCall::Panel)?;
        let declared = &self.manifest().contributions.panels;
        if !declared.iter().any(|p| p.id == panel_id) {
            return Err(ApiError::Invalid(
                "the manifest declares no panel with this id".to_owned(),
            )
            .into());
        }
        let backend = self.backend();
        let plugin = self.plugin_id().clone();
        let view = backend.web_open_panel(&plugin, panel_id, page).await?;
        self.own_web_view(&view);
        Ok(view)
    }

    async fn open_window(
        &mut self,
        spec: ui::WindowSpec,
        page: web::Page,
    ) -> Result<ViewId, Error> {
        let page = self.check_page(page)?;
        self.check_ui(&HostCall::Window)?;
        if spec.title.len() > super::ui::MAX_WINDOW_TITLE_BYTES {
            return Err(ApiError::Limit("window title".to_owned()).into());
        }
        if self.windows_open() >= MAX_WINDOWS {
            return Err(
                ApiError::Limit(format!("windows: at most {MAX_WINDOWS} per plugin")).into(),
            );
        }
        let window = WebWindow {
            title: spec.title,
            width: spec.width,
            height: spec.height,
        };
        let backend = self.backend();
        let plugin = self.plugin_id().clone();
        let view = backend.web_open_window(&plugin, window, page).await?;
        self.own_window(&view);
        self.own_web_view(&view);
        Ok(view)
    }

    async fn navigate(&mut self, view: ViewId, url: String) -> Result<(), Error> {
        self.check_owner(&view)?;
        // A view of another kind is not one this call may drive.
        if !self.is_web_view(&view) {
            return Err(denied(Denied::NotOwner).into());
        }
        self.check_page_url(&url)?;
        let backend = self.backend();
        let plugin = self.plugin_id().clone();
        backend.web_navigate(&plugin, view, url).await?;
        Ok(())
    }
}

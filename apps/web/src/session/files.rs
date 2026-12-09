//! Files: thumbnails and the viewer's images through the provider, and
//! downloads handed to the browser.
//!
//! File actions are offered only when the provider has the `files` capability.
//! The image cache is installed for `files` or `custom_emoji` (emoji pictures
//! load through it too); without either no cache is installed.
//! A download is fetched through the provider with a size cap (the declared
//! size is checked first, the cap is enforced on the response too) and kept
//! nowhere: the bytes go to the [`Downloader`] and are dropped. One download
//! of a file runs at a time.

use std::path::PathBuf;
use std::rc::Rc;

use components::FileNotice;
use components::media::{ImageCache, ImageCaches, MediaError, MediaFetcher};
use components::media_viewer::Gallery;
use domain::{FileId, FileRef, ImageRef, ProviderError};
use futures::future::BoxFuture;
use gpui::BorrowAppContext as _;
use settings::WorkspaceKey;

use super::*;
use crate::download::{Downloader, default_downloader, safe_file_name};

/// The largest file a download fetches (50 MiB). The browser holds the whole
/// body in memory before the cap is checked on it, so the declared size is
/// what keeps a large file from being fetched at all.
pub const FILE_LIMIT: u64 = 50 * 1024 * 1024;

/// Downloads that may run at once. A body sits whole in memory, more than once
/// at the end (the browser's buffer, our copy, the blob), so one download at a
/// time bounds the peak at a few times [`FILE_LIMIT`]; a second waits for it
/// to end and is told so.
pub const MAX_DOWNLOADS: usize = 1;

/// Decoded bytes the thumbnails may hold (the desktop default).
const IMAGE_BUDGET: usize = 32 * 1024 * 1024;

/// What the session keeps about files.
pub(super) struct Files {
    downloader: Rc<dyn Downloader>,
    pub(super) limit: u64,
    /// Downloads under way, one per file.
    inflight: HashSet<FileId>,
    /// The last download failure, shown under the timeline, or inside the
    /// viewer when the download started there (`notice_in_viewer`).
    notice: Option<FileNotice>,
    notice_in_viewer: bool,
    /// The viewer is open: a download that ends now reports in it.
    viewer_open: bool,
    /// A click on an image asked for the viewer; the shell takes it on its
    /// next draw (it needs the window to open one).
    request: Option<Gallery>,
}

impl Files {
    pub(super) fn new() -> Self {
        Self {
            downloader: default_downloader(),
            limit: FILE_LIMIT,
            inflight: HashSet::new(),
            notice: None,
            notice_in_viewer: false,
            viewer_open: false,
            request: None,
        }
    }
}

/// Loads images through the provider. Only the provider's own urls are
/// fetched: the browser app has no credential-free client for others.
pub(super) struct ProviderFetcher(pub(super) Arc<dyn ChatProvider>);

fn media_error(e: ProviderError) -> MediaError {
    match e {
        ProviderError::NotAllowed(_) => MediaError::Refused,
        ProviderError::TooLarge => MediaError::TooLarge,
        e => MediaError::Network(e.to_string()),
    }
}

impl MediaFetcher for ProviderFetcher {
    fn fetch(
        &self,
        src: &ImageRef,
        max_bytes: u64,
    ) -> BoxFuture<'static, Result<Vec<u8>, MediaError>> {
        match src {
            ImageRef::Provider(u) => {
                let (p, u) = (self.0.clone(), u.clone());
                Box::pin(async move { p.fetch(&u, max_bytes).await.map_err(media_error) })
            }
            ImageRef::Web(_) | ImageRef::Local(_) => Box::pin(async { Err(MediaError::Refused) }),
        }
    }
}

/// Installs the thumbnail cache of this workspace and removes it when the
/// session goes (sign-out), so nothing of one account stays for the next.
pub(super) fn install_cache(
    provider: &Arc<dyn ChatProvider>,
    key: &WorkspaceKey,
    cx: &mut Context<WebSession>,
) {
    // No folder: the browser app keeps images in memory only.
    let cache = ImageCache::new(
        Arc::new(ProviderFetcher(provider.clone())),
        PathBuf::new(),
        IMAGE_BUDGET,
    )
    .with_failure_hook(Arc::new(|e| log::debug!("image not loaded: {}", e.kind())));
    if !cx.has_global::<ImageCaches>() {
        cx.set_global(ImageCaches::new(IMAGE_BUDGET));
    }
    cx.update_global::<ImageCaches, _>(|r, _| {
        r.insert(key.clone(), cache);
        r.set_active(Some(key.clone()));
    });
    let key = key.clone();
    cx.on_release(move |_, cx| {
        if cx.has_global::<ImageCaches>() {
            cx.update_global::<ImageCaches, _>(|r, _| {
                r.remove(&key);
                if r.active() == Some(&key) {
                    r.set_active(None);
                }
            });
        }
    })
    .detach();
}

impl WebSession {
    /// Where downloads go (the page's own, unless a test brings one).
    pub fn set_downloader(&mut self, downloader: Rc<dyn Downloader>) {
        self.files.downloader = downloader;
    }

    /// The largest download fetched (default [`FILE_LIMIT`]).
    pub fn set_file_limit(&mut self, bytes: u64) {
        self.files.limit = bytes;
    }

    /// Loads viewer images through the provider.
    pub(crate) fn media_fetcher(&self) -> Arc<dyn MediaFetcher> {
        Arc::new(ProviderFetcher(self.provider.clone()))
    }

    /// Fetches `f` through the provider and hands it to the browser under its
    /// name. Too large (declared, or found on the response), busy and failures
    /// show the notice under the timeline.
    pub fn save_file(&mut self, f: &FileRef, cx: &mut Context<Self>) {
        self.save(f, false, cx);
    }

    /// [`Self::save_file`] for a download the viewer started: its notice shows
    /// inside the viewer, which covers the timeline.
    pub fn save_file_in_viewer(&mut self, f: &FileRef, cx: &mut Context<Self>) {
        self.save(f, true, cx);
    }

    fn save(&mut self, f: &FileRef, in_viewer: bool, cx: &mut Context<Self>) {
        if !self.caps.files || f.tombstone {
            return;
        }
        let Some(url) = f.download.clone() else {
            return self.fail_file(
                FileNotice::Error(i18n::LocalizedText::new("web", "file-no-download")),
                in_viewer,
                cx,
            );
        };
        if f.size > self.files.limit {
            return self.fail_file(
                FileNotice::Error(i18n::LocalizedText::new("web", "file-too-large")),
                in_viewer,
                cx,
            );
        }
        if self.files.inflight.contains(&f.id) {
            return;
        }
        if self.files.inflight.len() >= MAX_DOWNLOADS {
            return self.fail_file(
                FileNotice::Error(i18n::LocalizedText::new("web", "file-busy")),
                in_viewer,
                cx,
            );
        }
        self.files.inflight.insert(f.id.clone());
        // A new try starts clean; its own failure shows when it comes.
        self.files.notice = None;
        self.files.notice_in_viewer = false;
        let fallback = i18n::gpui::localizer(cx)
            .text(&i18n::LocalizedText::new("web", "file-fallback-name"))
            .into_owned();
        let (p, limit) = (self.provider.clone(), self.files.limit);
        let (id, name) = (f.id.clone(), safe_file_name(&f.name, &fallback));
        cx.spawn(async move |this, cx| {
            let got = p.fetch(&url, limit).await;
            this.update(cx, |s, cx| {
                s.files.inflight.remove(&id);
                let failed = match got {
                    Ok(bytes) => match s.files.downloader.save(&name, bytes) {
                        Ok(()) => None,
                        Err(e) => {
                            log::warn!("the browser did not take the file: {e}");
                            Some(i18n::LocalizedText::new("web", "file-failed"))
                        }
                    },
                    Err(ProviderError::TooLarge) => {
                        Some(i18n::LocalizedText::new("web", "file-too-large"))
                    }
                    Err(e) => {
                        log::warn!("file fetch failed: {e}");
                        Some(i18n::LocalizedText::new("web", "file-failed"))
                    }
                };
                match failed {
                    Some(t) => s.fail_file(FileNotice::Error(t), in_viewer, cx),
                    None => cx.notify(),
                }
            })
            .ok();
        })
        .detach();
    }

    /// Shows `notice`, in the viewer if the download started there and the
    /// viewer is still open.
    pub(super) fn fail_file(
        &mut self,
        notice: FileNotice,
        in_viewer: bool,
        cx: &mut Context<Self>,
    ) {
        self.files.notice = Some(notice);
        self.files.notice_in_viewer = in_viewer && self.files.viewer_open;
        cx.notify();
    }

    /// The viewer opened or closed. A notice that belonged to it goes with it.
    pub(crate) fn set_viewer_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.files.viewer_open = open;
        if !open && self.files.notice_in_viewer {
            self.files.notice_in_viewer = false;
            // A refusal of an attach is not about the viewer: it moves to the
            // timeline. A download's failure belonged to the viewer.
            if !self.attach_notice_is(self.files.notice.as_ref()) {
                self.files.notice = None;
            }
            cx.notify();
        }
    }

    /// A click on an image asked for the viewer.
    pub(super) fn request_media(&mut self, gallery: Gallery, cx: &mut Context<Self>) {
        if !self.caps.files {
            return;
        }
        self.files.request = Some(gallery);
        cx.notify();
    }

    /// Whether a viewer is asked for and not opened yet.
    pub(crate) fn media_requested(&self) -> bool {
        self.files.request.is_some()
    }

    /// Takes the viewer request.
    pub(crate) fn take_media_request(&mut self) -> Option<Gallery> {
        self.files.request.take()
    }

    /// The failure of a download started in the viewer, for the viewer.
    pub fn viewer_notice(&self) -> Option<FileNotice> {
        self.files
            .notice
            .clone()
            .filter(|_| self.files.notice_in_viewer)
    }

    /// The failure shown under the timeline (not the viewer's own).
    pub(super) fn file_notice(&self) -> Option<FileNotice> {
        self.files
            .notice
            .clone()
            .filter(|_| !self.files.notice_in_viewer)
    }

    pub(super) fn dismiss_notice(&mut self, cx: &mut Context<Self>) {
        if self.files.notice.take().is_some() {
            self.files.notice_in_viewer = false;
            cx.notify();
        }
    }

    /// `n` is the notice on show (in the timeline or the viewer).
    pub(super) fn notice_is(&self, n: &FileNotice) -> bool {
        self.files.notice.as_ref() == Some(n)
    }

    /// Dismisses the viewer's own notice.
    pub fn dismiss_viewer_notice(&mut self, cx: &mut Context<Self>) {
        if self.files.notice_in_viewer {
            self.dismiss_notice(cx);
        }
    }
}

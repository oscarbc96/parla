//! Downloads an official plugin package from its release asset.
//!
//! https only, redirects only to https (a GitHub release download redirects
//! to another host), a 5 MB cap, a 15 s timeout and no cookies. Failures name
//! a status or a kind, never the URL.

use std::time::Duration;

use futures::future::BoxFuture;
use reqwest::redirect::Policy;

/// Largest package accepted from the network (the package format's limit).
pub const MAX_BYTES: usize = 5 * 1024 * 1024;
/// How long the whole exchange may take.
pub const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DownloadError {
    #[error("offline")]
    Offline,
    #[error("status {0}")]
    Status(u16),
    #[error("too_large")]
    TooLarge,
    #[error("invalid_response")]
    Invalid,
}

/// Fetches a package URL. A small trait so tests script the bytes.
pub trait Downloader: Send + Sync + 'static {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>>;
}

/// The real downloader: one shared client.
pub struct HttpDownloader {
    client: reqwest::Client,
}

impl HttpDownloader {
    pub fn new() -> Self {
        let client = reqwest::Client::builder()
            .https_only(true)
            .timeout(TIMEOUT)
            // GitHub redirects a release download to another https host; any
            // other scheme is refused. Cookies are off (their store is not
            // enabled).
            .redirect(Policy::custom(|attempt| {
                if attempt.url().scheme() != "https" || attempt.previous().len() >= 10 {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .expect("static download client configuration is valid");
        Self { client }
    }
}

impl Default for HttpDownloader {
    fn default() -> Self {
        Self::new()
    }
}

impl Downloader for HttpDownloader {
    fn fetch<'a>(&'a self, url: &'a str) -> BoxFuture<'a, Result<Vec<u8>, DownloadError>> {
        Box::pin(async move {
            let parsed = url::Url::parse(url).map_err(|_| DownloadError::Invalid)?;
            if parsed.scheme() != "https" {
                return Err(DownloadError::Invalid);
            }
            let response = self.client.get(parsed).send().await.map_err(|e| {
                if e.is_timeout() || e.is_connect() || e.is_dns() {
                    DownloadError::Offline
                } else {
                    DownloadError::Invalid
                }
            })?;
            if !response.status().is_success() {
                return Err(DownloadError::Status(response.status().as_u16()));
            }
            if response
                .content_length()
                .is_some_and(|len| len > MAX_BYTES as u64)
            {
                return Err(DownloadError::TooLarge);
            }
            let mut body = Vec::new();
            let mut response = response;
            while let Some(chunk) = response.chunk().await.map_err(|_| DownloadError::Invalid)? {
                if body.len() + chunk.len() > MAX_BYTES {
                    return Err(DownloadError::TooLarge);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(body)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_https_is_refused_without_a_connection() {
        let result =
            futures::executor::block_on(HttpDownloader::new().fetch("http://example.test/a"));
        assert_eq!(result, Err(DownloadError::Invalid));
    }
}

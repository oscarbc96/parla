//! Cisco's OpenH264 for call video on Linux: the codec directory, the one
//! background download, and removal when the user opts out.
//!
//! Parla never bundles the library: Cisco covers H.264 royalties only for
//! the binary it distributes, fetched onto the user's computer. The pure
//! parts (which build, checksums, atomic install) are `calls::video::
//! openh264_fetch`; this is the HTTP client and the triggers: once at
//! startup and again when `calls.openh264` is turned on, one attempt each,
//! logged on failure, never retried on a timer. Turning the setting off
//! deletes the library. Other platforms use their system codec: nothing
//! here does anything for them.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use calls::video::openh264_fetch::{self, Blob};
use reqwest::redirect::Policy;

use crate::log;

/// The most we read from Cisco: the real download is about 0.6 MB.
const MAX_DOWNLOAD_BYTES: usize = 4 * 1024 * 1024;

/// Whether the setting is on; checked when a download finishes so an
/// opt-out during the fetch still ends with no library on disk.
static ENABLED: AtomicBool = AtomicBool::new(false);
/// A download is running.
static FETCHING: AtomicBool = AtomicBool::new(false);

/// `<data_dir>/codecs`, where downloaded codecs live.
pub fn codec_dir() -> PathBuf {
    settings::paths::data_dir().join("codecs")
}

/// What to do about the library for a setting value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Nothing,
    Fetch,
    Delete,
}

/// On and missing or damaged: fetch. Off: delete. Otherwise nothing.
pub fn plan(enabled: bool, installed: bool) -> Plan {
    match (enabled, installed) {
        (true, false) => Plan::Fetch,
        (false, _) => Plan::Delete,
        (true, true) => Plan::Nothing,
    }
}

/// Brings the codec directory in line with the setting. Call at startup and
/// whenever `calls.openh264` changes. Does nothing off Linux.
pub fn apply(enabled: bool, rt: Option<&tokio::runtime::Handle>) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some(blob) = openh264_fetch::blob_for_host() else {
        return;
    };
    let dir = codec_dir();
    ENABLED.store(enabled, Ordering::SeqCst);
    match plan(enabled, openh264_fetch::is_installed(blob, &dir)) {
        Plan::Nothing => {}
        Plan::Delete => openh264_fetch::remove(blob, &dir),
        Plan::Fetch => {
            let Some(rt) = rt else {
                return;
            };
            if FETCHING.swap(true, Ordering::SeqCst) {
                return;
            }
            rt.spawn(async move {
                fetch(blob, &dir).await;
                FETCHING.store(false, Ordering::SeqCst);
            });
        }
    }
}

async fn fetch(blob: &'static Blob, dir: &Path) {
    log::info("downloading Cisco OpenH264 for call video");
    match openh264_fetch::ensure(blob, dir, get).await {
        Ok(_) => {
            if ENABLED.load(Ordering::SeqCst) {
                log::info("Cisco OpenH264 installed; the next call can use video");
            } else {
                openh264_fetch::remove(blob, dir);
            }
        }
        Err(e) => log::warn(&format!("Cisco OpenH264 download failed: {e}")),
    }
}

/// Fetches `url` over HTTPS, at most [`MAX_DOWNLOAD_BYTES`].
async fn get(url: String) -> Result<Vec<u8>, String> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("Parla/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(30))
        .read_timeout(Duration::from_secs(60))
        .redirect(Policy::custom(|attempt| {
            if attempt.url().scheme() != "https" || attempt.previous().len() >= 3 {
                attempt.stop()
            } else {
                attempt.follow()
            }
        }))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if bytes.len() + chunk.len() > MAX_DOWNLOAD_BYTES {
            return Err("the download is larger than expected".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_and_missing_fetches_off_deletes_and_on_and_present_does_nothing() {
        assert_eq!(plan(true, false), Plan::Fetch);
        assert_eq!(plan(false, true), Plan::Delete);
        assert_eq!(plan(false, false), Plan::Delete);
        assert_eq!(plan(true, true), Plan::Nothing);
    }
}

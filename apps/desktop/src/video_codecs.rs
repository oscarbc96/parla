//! Cisco's OpenH264 for call video on Linux: the codec directory, the one
//! background download, and removal when the user opts out.
//!
//! Parla never bundles the library: Cisco covers H.264 royalties only for
//! the binary it distributes, fetched onto the user's computer. The pure
//! parts (which build, checksums, atomic install) are `calls::video::
//! openh264_fetch`; this is the HTTP client and the triggers: once at
//! startup and again when `calls.openh264` is turned on, one attempt each,
//! logged on failure, never retried on a timer. Turning the setting off
//! stops calls using the library at once but deletes it only at the next
//! startup, so a call in progress keeps its codec. Other platforms use their
//! system codec: nothing here does anything for them.
//!
//! Nothing here hashes or reads the library on the calling thread: that is
//! the background task's job.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use calls::video::openh264_fetch::{self, Blob};
use reqwest::redirect::Policy;

use crate::log;

/// The most we read from Cisco: the real download is about 0.6 MB.
const MAX_DOWNLOAD_BYTES: usize = 4 * 1024 * 1024;

/// `<data_dir>/codecs`, where downloaded codecs live.
pub fn codec_dir() -> PathBuf {
    settings::paths::data_dir().join("codecs")
}

/// What the triggers have asked for so far.
#[derive(Debug, Default)]
struct State {
    /// The latest value of the setting.
    enabled: bool,
    /// A download task is running.
    fetching: bool,
    /// A fetch was asked for while one was running: run again when it ends.
    again: bool,
}

static STATE: Mutex<State> = Mutex::new(State {
    enabled: false,
    fetching: false,
    again: false,
});

/// What to do about the library for a setting value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Nothing,
    /// Start the background task (it downloads only when needed).
    Fetch,
    /// Delete the library (the setting is off at startup).
    Delete,
}

/// Records a trigger and says what to do. On: fetch (or note that one more
/// pass is wanted when a fetch is running). Off: nothing now, delete at startup.
fn decide(state: &mut State, enabled: bool, startup: bool) -> Action {
    state.enabled = enabled;
    match (enabled, startup) {
        (true, _) if state.fetching => {
            state.again = true;
            Action::Nothing
        }
        (true, _) => {
            state.fetching = true;
            Action::Fetch
        }
        (false, true) => Action::Delete,
        (false, false) => Action::Nothing,
    }
}

/// Called by the fetch task when a pass ends: `true` to run another pass
/// because a trigger arrived meanwhile and the setting is still on.
fn finish(state: &mut State) -> bool {
    if std::mem::take(&mut state.again) && state.enabled {
        true
    } else {
        state.fetching = false;
        false
    }
}

/// Brings the codec directory in line with the setting. Call at startup
/// (`startup`) and whenever `calls.openh264` changes. Does nothing off Linux.
/// It needs the runtime by construction, so a fetch can never be dropped for
/// want of one.
pub fn apply(enabled: bool, startup: bool, rt: &tokio::runtime::Handle) {
    if !cfg!(target_os = "linux") {
        return;
    }
    let Some(blob) = openh264_fetch::blob_for_host() else {
        return;
    };
    let dir = codec_dir();
    let action = decide(
        &mut STATE.lock().unwrap_or_else(|e| e.into_inner()),
        enabled,
        startup,
    );
    match action {
        Action::Nothing => {}
        Action::Delete => {
            rt.spawn_blocking(move || openh264_fetch::remove(blob, &dir));
        }
        Action::Fetch => {
            rt.spawn(async move {
                loop {
                    fetch(blob, &dir).await;
                    if !finish(&mut STATE.lock().unwrap_or_else(|e| e.into_inner())) {
                        break;
                    }
                }
            });
        }
    }
}

async fn fetch(blob: &'static Blob, dir: &Path) {
    // The checksum of an installed library is read here, off the UI thread.
    log::info("checking Cisco OpenH264 for call video");
    match openh264_fetch::ensure(blob, dir, get).await {
        Ok(_) => log::info("Cisco OpenH264 is installed; the next call can use video"),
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
            return Err("download_too_large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_fetches_and_off_deletes_only_at_startup() {
        let mut st = State::default();
        assert_eq!(decide(&mut st, true, true), Action::Fetch);
        let mut st = State::default();
        assert_eq!(decide(&mut st, false, true), Action::Delete);
        // Turned off mid-session (maybe mid-call): the file stays.
        let mut st = State::default();
        assert_eq!(decide(&mut st, false, false), Action::Nothing);
        assert!(!st.enabled);
    }

    #[test]
    fn a_fetch_asked_for_during_a_fetch_runs_once_more_and_is_not_lost() {
        let mut st = State::default();
        assert_eq!(decide(&mut st, true, true), Action::Fetch);
        // Off then on again while the first pass is still running.
        assert_eq!(decide(&mut st, false, false), Action::Nothing);
        assert_eq!(decide(&mut st, true, false), Action::Nothing);
        assert!(finish(&mut st), "one more pass");
        assert!(!finish(&mut st), "and then done");
        assert!(!st.fetching);
        // A later trigger starts a fresh task.
        assert_eq!(decide(&mut st, true, false), Action::Fetch);
    }

    #[test]
    fn no_extra_pass_when_the_setting_ended_up_off() {
        let mut st = State::default();
        assert_eq!(decide(&mut st, true, true), Action::Fetch);
        assert_eq!(decide(&mut st, true, false), Action::Nothing);
        assert_eq!(decide(&mut st, false, false), Action::Nothing);
        assert!(!finish(&mut st));
        assert!(!st.fetching);
    }
}

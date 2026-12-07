//! Whether this browser can hold a call through the upstream library. The
//! page detects features, never the user agent: Chrome, Edge and Brave have
//! everything on the page itself, Safari has the track processor only in
//! workers (the polyfill uses it there), and Firefox has it nowhere.

use crate::strings::Text;

/// What the page found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Support {
    pub webassembly: bool,
    pub websocket: bool,
    /// `navigator.mediaDevices.getUserMedia` (needs a secure context).
    pub get_user_media: bool,
    pub video_encoder: bool,
    pub video_decoder: bool,
    pub audio_worklet: bool,
    /// `MediaStreamTrackProcessor` on the page.
    pub track_processor_window: bool,
    /// `MediaStreamTrackProcessor` in a dedicated worker.
    pub track_processor_worker: bool,
    /// Optional: without it the media goes over WebSocket.
    pub webtransport: bool,
}

/// A missing feature that stops a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    WebAssembly,
    WebSocket,
    Media,
    WebCodecs,
    AudioWorklet,
    TrackProcessor,
}

impl Missing {
    pub fn text(self) -> Text {
        match self {
            Missing::WebAssembly => Text::MissingWebAssembly,
            Missing::WebSocket => Text::MissingWebSocket,
            Missing::Media => Text::MissingMedia,
            Missing::WebCodecs => Text::MissingWebCodecs,
            Missing::AudioWorklet => Text::MissingAudioWorklet,
            Missing::TrackProcessor => Text::MissingTrackProcessor,
        }
    }
}

/// `Ok` when a call can work, otherwise what is missing, in a fixed order.
pub fn verdict(s: &Support) -> Result<(), Vec<Missing>> {
    let mut missing = vec![];
    if !s.webassembly {
        missing.push(Missing::WebAssembly);
    }
    if !s.websocket {
        missing.push(Missing::WebSocket);
    }
    if !s.get_user_media {
        missing.push(Missing::Media);
    }
    if !(s.video_encoder && s.video_decoder) {
        missing.push(Missing::WebCodecs);
    }
    if !s.audio_worklet {
        missing.push(Missing::AudioWorklet);
    }
    if !(s.track_processor_window || s.track_processor_worker) {
        missing.push(Missing::TrackProcessor);
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing)
    }
}

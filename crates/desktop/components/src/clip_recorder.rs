//! The composer's clip recorder (boards ComposerExtras "Clip recorder" and
//! VideoClip review): a pure state machine ([`step`]), the capture backend
//! it drives ([`ClipBackend`], wired by the app, faked in tests) and the
//! level waveform.
//!
//! Nothing here keeps a timer: the backend reports a level for every
//! [`LEVEL_STEP_MS`] of captured audio, and that report carries the clock,
//! so the recorder repaints only while audio arrives.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;

use futures::channel::{mpsc, oneshot};

/// Longest clip (the board's "max 5:00"). The recorder stops itself here.
pub const MAX_CLIP_MS: u64 = 5 * 60 * 1000;

/// Bars in the level waveform.
pub const WAVE_BARS: usize = 40;

/// Captured audio between two level reports.
pub const LEVEL_STEP_MS: u64 = 100;

/// Level reports that may wait for the UI; more are dropped (the next one
/// carries the clock again).
pub const LEVEL_QUEUE: usize = 8;

/// One level report: the audio captured so far and the loudest sample of
/// the last step, 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Level {
    pub elapsed_ms: u64,
    pub peak: f32,
}

/// What a clip records. Audio is a `.m4a`; the others are an `.mp4` with
/// the microphone as its sound.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RecordKind {
    #[default]
    Audio,
    Camera,
    Screen,
}

impl RecordKind {
    /// The recorded file's extension.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Audio => "m4a",
            Self::Camera | Self::Screen => "mp4",
        }
    }
}

/// What a capture is asked to record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipRequest {
    /// The file to write; its extension is [`RecordKind::extension`].
    pub path: PathBuf,
    pub kind: RecordKind,
}

/// A finished recording on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordedClip {
    pub path: PathBuf,
    pub duration_ms: u64,
    pub kind: RecordKind,
}

/// Why a recording did not start or did not finish. Rendered through the
/// catalog (`clip-recorder-error-*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecorderFailure {
    /// The user (or a policy) refused microphone access.
    Denied,
    /// Camera access was refused.
    CameraDenied,
    /// Screen recording access was refused.
    ScreenDenied,
    /// The person dismissed the system's share dialog: the recorder just
    /// closes, nothing is shown.
    Cancelled,
    /// No microphone, camera or screen, or it could not be opened.
    Device,
    /// The encoder or the file failed.
    Write,
    /// This system cannot record clips.
    Unsupported,
}

/// How a running capture reports back. Owned by the backend; levels may be
/// dropped when the UI is behind, the end never is.
pub struct RecorderEvents {
    level: mpsc::Sender<Level>,
    done: oneshot::Sender<Result<RecordedClip, RecorderFailure>>,
}

/// The UI's ends of [`RecorderEvents`].
pub struct RecorderReceivers {
    pub level: mpsc::Receiver<Level>,
    pub done: oneshot::Receiver<Result<RecordedClip, RecorderFailure>>,
}

/// A connected pair of [`RecorderEvents`] and [`RecorderReceivers`].
pub fn recorder_channel() -> (RecorderEvents, RecorderReceivers) {
    let (level, level_rx) = mpsc::channel(LEVEL_QUEUE);
    let (done, done_rx) = oneshot::channel();
    (
        RecorderEvents { level, done },
        RecorderReceivers {
            level: level_rx,
            done: done_rx,
        },
    )
}

impl RecorderEvents {
    /// Reports a level; dropped when the UI has not caught up.
    pub fn level(&mut self, level: Level) {
        let _ = self.level.try_send(level);
    }

    /// Reports the end: the finished file, or why there is none.
    pub fn finish(self, result: Result<RecordedClip, RecorderFailure>) {
        let _ = self.done.send(result);
    }
}

/// A running capture.
pub trait ClipCapture {
    /// Stops and finishes the file; the result arrives on the events.
    fn stop(&mut self);
    /// Stops and deletes what was recorded; nothing more is reported.
    fn cancel(&mut self);
}

/// Records clips. The app installs the platform's backend as the
/// [`ClipRecorderBackend`] global; without it the composer has no record
/// button.
pub trait ClipBackend {
    /// What this system can record, first the default. The composer offers
    /// a choice only when there is more than one.
    fn kinds(&self) -> &[RecordKind];
    /// The microphone a clip records from, for the recorder's label.
    fn device_name(&self, cx: &gpui::App) -> Option<String>;
    /// Starts recording `request` (the kind's file type), asking for access
    /// first when it was never asked. Levels and the end arrive on `events`;
    /// a refusal ends it with the kind's denial.
    fn start(
        &self,
        request: ClipRequest,
        events: RecorderEvents,
        cx: &gpui::App,
    ) -> Box<dyn ClipCapture>;
}

/// The clip backend the composer records with.
#[derive(Clone)]
pub struct ClipRecorderBackend(pub Rc<dyn ClipBackend>);

impl gpui::Global for ClipRecorderBackend {}

/// The last [`WAVE_BARS`] levels, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wave {
    bars: VecDeque<f32>,
}

impl Wave {
    pub fn push(&mut self, peak: f32) {
        if self.bars.len() == WAVE_BARS {
            self.bars.pop_front();
        }
        self.bars.push_back(peak.clamp(0.0, 1.0));
    }

    pub fn bars(&self) -> impl Iterator<Item = f32> + '_ {
        self.bars.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.bars.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bars.is_empty()
    }
}

/// Where the recorder is.
#[derive(Clone, Debug, PartialEq)]
pub enum RecorderState {
    /// Closed: the composer shows its input.
    Idle,
    /// Asking for the microphone and opening it.
    Starting,
    Recording {
        elapsed_ms: u64,
        wave: Wave,
    },
    /// Stop (or Send) was pressed; the file is being finished.
    Finishing {
        elapsed_ms: u64,
        wave: Wave,
        /// Send as soon as the file is finished, without the review.
        send: bool,
    },
    /// The finished clip, with playback, a caption and Send.
    Review(RecordedClip),
    Failed(RecorderFailure),
}

#[derive(Clone, Debug, PartialEq)]
pub enum RecorderInput {
    /// The record button.
    Open,
    Level(Level),
    Stop,
    /// Send clip while recording: stop and send without the review.
    SendNow,
    /// Discard (or Close on a failure).
    Discard,
    Finished(Result<RecordedClip, RecorderFailure>),
    Retake,
    /// Send clip on the review.
    Send,
    /// Record again as another kind: drops the running capture and starts a
    /// new one (the composer has set the kind).
    Restart,
}

/// What the composer must do after a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecorderEffect {
    /// Start a capture into a new file.
    Start,
    /// Finish the running capture.
    Stop,
    /// Stop the running capture and drop its file.
    Cancel,
    /// Send the file; `caption` takes the review's caption as its text.
    Upload { clip: RecordedClip, caption: bool },
    /// Delete a finished file that will not be sent.
    Delete(PathBuf),
}

/// The transition table.
pub fn step(state: RecorderState, input: RecorderInput) -> (RecorderState, Vec<RecorderEffect>) {
    use RecorderEffect as E;
    use RecorderInput as I;
    use RecorderState as S;
    match (state, input) {
        (S::Idle | S::Failed(_), I::Open) => (S::Starting, vec![E::Start]),
        (S::Starting, I::Level(l)) => {
            let mut wave = Wave::default();
            wave.push(l.peak);
            level_reached(l.elapsed_ms, wave)
        }
        (S::Recording { mut wave, .. }, I::Level(l)) => {
            wave.push(l.peak);
            level_reached(l.elapsed_ms, wave)
        }
        (S::Starting, I::Stop) => finishing(0, Wave::default(), false),
        (S::Starting, I::SendNow) => finishing(0, Wave::default(), true),
        (S::Recording { elapsed_ms, wave }, I::Stop) => finishing(elapsed_ms, wave, false),
        (S::Recording { elapsed_ms, wave }, I::SendNow) => finishing(elapsed_ms, wave, true),
        (
            S::Finishing {
                elapsed_ms, wave, ..
            },
            I::SendNow,
        ) => (
            S::Finishing {
                elapsed_ms,
                wave,
                send: true,
            },
            vec![],
        ),
        (S::Starting | S::Recording { .. } | S::Finishing { .. }, I::Discard) => {
            (S::Idle, vec![E::Cancel])
        }
        (S::Finishing { send: true, .. }, I::Finished(Ok(clip))) => (
            S::Idle,
            vec![E::Upload {
                clip,
                caption: false,
            }],
        ),
        (S::Starting | S::Recording { .. } | S::Finishing { .. }, I::Finished(Ok(clip))) => {
            (S::Review(clip), vec![])
        }
        (
            S::Starting | S::Recording { .. } | S::Finishing { .. },
            I::Finished(Err(RecorderFailure::Cancelled)),
        ) => (S::Idle, vec![]),
        (S::Starting | S::Recording { .. }, I::Restart) => {
            (S::Starting, vec![E::Cancel, E::Start])
        }
        (S::Starting | S::Recording { .. } | S::Finishing { .. }, I::Finished(Err(why))) => {
            (S::Failed(why), vec![])
        }
        (S::Review(clip), I::Retake) => (S::Starting, vec![E::Delete(clip.path), E::Start]),
        (S::Review(clip), I::Discard) => (S::Idle, vec![E::Delete(clip.path)]),
        (S::Review(clip), I::Send) => (
            S::Idle,
            vec![E::Upload {
                clip,
                caption: true,
            }],
        ),
        (S::Failed(_), I::Discard) => (S::Idle, vec![]),
        (s, _) => (s, vec![]),
    }
}

fn level_reached(elapsed_ms: u64, wave: Wave) -> (RecorderState, Vec<RecorderEffect>) {
    if elapsed_ms >= MAX_CLIP_MS {
        return finishing(MAX_CLIP_MS, wave, false);
    }
    (RecorderState::Recording { elapsed_ms, wave }, vec![])
}

fn finishing(elapsed_ms: u64, wave: Wave, send: bool) -> (RecorderState, Vec<RecorderEffect>) {
    (
        RecorderState::Finishing {
            elapsed_ms,
            wave,
            send,
        },
        vec![RecorderEffect::Stop],
    )
}

impl RecorderState {
    /// The recorder card shows (anything but closed).
    pub fn is_open(&self) -> bool {
        *self != Self::Idle
    }

    /// Audio recorded so far, while recording or finishing.
    pub fn elapsed_ms(&self) -> Option<u64> {
        match self {
            Self::Starting => Some(0),
            Self::Recording { elapsed_ms, .. } | Self::Finishing { elapsed_ms, .. } => {
                Some(*elapsed_ms)
            }
            _ => None,
        }
    }

    pub fn wave(&self) -> Option<&Wave> {
        match self {
            Self::Recording { wave, .. } | Self::Finishing { wave, .. } => Some(wave),
            _ => None,
        }
    }
}

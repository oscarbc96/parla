//! Calls in the session: the port the call module implements, and the state
//! the views draw. The session asks the provider for the relay join and hands
//! it to the port; the port reports back through a [`CallReporter`]. Nothing
//! here runs while idle: the ring has one one-shot deadline and the call bar
//! its own second timer, both only while they apply.

use std::rc::Rc;

use domain::{CallRole, ConversationId, RelayCallJoin};
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedSender;
use gpui::{App, Context, WeakEntity};

use crate::session::WebSession;

/// One call of the session. Each join gets a new id, and a report names the
/// call it is about, so a late report of an old call cannot touch a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallId(pub(crate) u64);

impl CallId {
    /// An id for a port's own bookkeeping and tests; the session hands out the
    /// real ones.
    pub const fn new(n: u64) -> Self {
        Self(n)
    }
}

/// Where the guest link of the user's call is: nothing asked, on its way,
/// made and held for the copy click, copied to the clipboard, or refused.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GuestLink {
    #[default]
    Idle,
    Creating,
    Ready,
    Copied,
    Failed,
}

/// What the call module does for the session. It runs in the page, so it is
/// not `Send`.
pub trait CallPort {
    /// Called once when the port is installed: where to report the call's
    /// progress.
    fn bind(&self, reporter: CallReporter);
    /// Joins the call of `conversation` with the join the provider issued.
    /// The port reports [`CallReport::Connected`] (with `call`) when media
    /// flows.
    fn join(&self, conversation: &ConversationId, join: RelayCallJoin, call: CallId);
    /// Leaves the call of `conversation`.
    fn leave(&self, conversation: &ConversationId);
    fn set_mic(&self, on: bool);
    fn set_camera(&self, on: bool);
    /// The server gave this person another role in the webinar: an attendee
    /// stops sending at once; brought on stage, the microphone and camera are
    /// allowed again and stay off until asked for.
    fn set_role(&self, _role: CallRole) {}
    /// Where the app reserved room for the call's video, in window pixels
    /// (`None`: no room, show nothing). The page puts the video there.
    fn place_stage(&self, _rect: Option<StageRect>) {}
    /// What the video is called for assistive technology: the stage, and
    /// each tile by its id (`self` or a peer's, as in [`VideoTile`]).
    fn describe_stage(&self, _stage: &str, _tiles: &[(String, String)]) {}
}

/// The room the app reserves for the call's video, in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// One video on the stage: this device's own (`id` is `self`) or a peer's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTile {
    pub id: String,
    /// The person behind a peer's device, when the module knows it.
    pub user: Option<String>,
}

/// The shared handle to a port.
pub type SharedPort = Rc<dyn CallPort>;

/// What the port tells the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallReport {
    /// Media flows: the call is up.
    Connected,
    /// The call ended on the port's side (the relay closed it for good).
    Ended,
    /// The person's microphone or camera is not what the session thinks: the
    /// module turned one off itself (permission refused, device gone).
    Media { mic: bool, camera: bool },
    /// This person's role in the webinar, as a new join of it says (a role
    /// change the event socket missed).
    Role(CallRole),
    /// The tiles on the stage changed (none: nothing to show).
    Video(Vec<VideoTile>),
    /// The in-page call cannot run here (the module did not load, or the
    /// browser lacks what it needs): the session tries the provider's own
    /// live_call page before it fails.
    Unavailable,
    /// The call could not start or broke. The text is for the port's own
    /// logs; the session shows a fixed message.
    Failed(String),
}

/// A port's way back into the session.
#[derive(Clone)]
pub struct CallReporter {
    session: WeakEntity<WebSession>,
    tx: UnboundedSender<(CallId, CallReport)>,
}

impl CallReporter {
    /// The reporter of `cx`'s session. The session reads what `post` sends
    /// from one task that waits on the channel (no timer).
    pub(crate) fn new(cx: &mut Context<WebSession>) -> Self {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<(CallId, CallReport)>();
        cx.spawn(async move |this, cx| {
            while let Some((call, report)) = rx.next().await {
                if this
                    .update(cx, |s, cx| s.call_reported(call, report, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Self {
            session: cx.weak_entity(),
            tx,
        }
    }

    /// Reports on `call`; a report of a call that is over is ignored.
    pub fn report(&self, call: CallId, report: CallReport, cx: &mut App) {
        self.session
            .update(cx, |s, cx| s.call_reported(call, report, cx))
            .ok();
    }

    /// Reports from where there is no app handle (a browser callback). It is
    /// queued and read on the session's next turn, so it is safe to call from
    /// inside a call into the port.
    pub fn post(&self, call: CallId, report: CallReport) {
        // A closed channel is a session that is gone.
        let _ = self.tx.unbounded_send((call, report));
    }
}

/// Where the user's call is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallState {
    Idle,
    /// Someone rings in `conversation`.
    Ringing {
        conversation: ConversationId,
    },
    /// The join is being asked for and the port is connecting.
    Joining {
        conversation: ConversationId,
    },
    InCall {
        conversation: ConversationId,
        /// Unix seconds when media started.
        since: i64,
        mic: bool,
        camera: bool,
    },
    /// The join or the call failed; the bar offers to dismiss it.
    Failed {
        conversation: ConversationId,
        /// The call was up and broke (not a join that never started).
        interrupted: bool,
    },
}

impl CallState {
    /// The conversation of a call that is joining or running.
    pub fn active(&self) -> Option<&ConversationId> {
        match self {
            Self::Joining { conversation } | Self::InCall { conversation, .. } => {
                Some(conversation)
            }
            _ => None,
        }
    }
}

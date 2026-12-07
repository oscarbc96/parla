//! Calls in the session: the port the call module implements, and the state
//! the views draw. The session asks the provider for the relay join and hands
//! it to the port; the port reports back through a [`CallReporter`]. Nothing
//! here runs while idle: the ring has one one-shot deadline and the call bar
//! its own second timer, both only while they apply.

use std::rc::Rc;

use domain::{ConversationId, RelayCallJoin};
use gpui::{App, WeakEntity};

use crate::session::WebSession;

/// One call of the session. Each join gets a new id, and a report names the
/// call it is about, so a late report of an old call cannot touch a new one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CallId(pub(crate) u64);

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
    /// The call could not start or broke. The text is for the port's own
    /// logs; the session shows a fixed message.
    Failed(String),
}

/// A port's way back into the session.
#[derive(Clone)]
pub struct CallReporter(pub(crate) WeakEntity<WebSession>);

impl CallReporter {
    /// Reports on `call`; a report of a call that is over is ignored.
    pub fn report(&self, call: CallId, report: CallReport, cx: &mut App) {
        self.0
            .update(cx, |s, cx| s.call_reported(call, report, cx))
            .ok();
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

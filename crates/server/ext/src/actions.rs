//! The action record: who did what to which thing, written with the change it
//! describes and read back by cursor. Records hold ids and short identifiers,
//! never message text, file names, secrets or email addresses.

use std::collections::BTreeMap;
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use protocol::Id;

use crate::BoxFuture;

/// Longest action name, id or map value, in bytes.
const MAX_LEN: usize = 128;
/// Most entries in [`NewAction::ids`].
const MAX_IDS: usize = 8;

/// Who did it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Actor {
    User(Id),
    App(Id),
    /// The server itself, for example a job.
    System,
    /// Someone at the command line of the host.
    Operator,
}

/// What it was done to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub kind: String,
    pub id: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Ok,
    Denied,
    Failed,
}

/// A record to write. [`validate`](Self::validate) keeps content out of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewAction {
    pub workspace: Option<Id>,
    /// Lower-case dotted name, for example `ext.backup.started`.
    pub action: String,
    pub actor: Actor,
    pub target: Target,
    /// Not stored when the operator turns source addresses off.
    pub source_ip: Option<IpAddr>,
    pub device: Option<Id>,
    pub outcome: Outcome,
    /// Further identifiers, at most eight.
    pub ids: BTreeMap<String, String>,
}

impl NewAction {
    pub fn new(
        action: impl Into<String>,
        actor: Actor,
        kind: impl Into<String>,
        id: impl Into<String>,
    ) -> Self {
        Self {
            workspace: None,
            action: action.into(),
            actor,
            target: Target {
                kind: kind.into(),
                id: id.into(),
            },
            source_ip: None,
            device: None,
            outcome: Outcome::Ok,
            ids: BTreeMap::new(),
        }
    }

    /// Refuses anything that is not a short identifier: no spaces, `@` or
    /// slashes, so text, file names, addresses and URLs do not fit. The error
    /// names the field and never repeats its value.
    pub fn validate(&self) -> Result<(), ActionError> {
        fn name(s: &str) -> bool {
            !s.is_empty()
                && s.len() <= MAX_LEN
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.".contains(&b))
        }
        fn id(s: &str) -> bool {
            !s.is_empty()
                && s.len() <= MAX_LEN
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
        }
        let bad = |field: &str| Err(ActionError::Invalid(field.to_owned()));
        if !name(&self.action) {
            return bad("action");
        }
        if !name(&self.target.kind) {
            return bad("target kind");
        }
        if !id(&self.target.id) {
            return bad("target id");
        }
        if let Actor::User(a) | Actor::App(a) = &self.actor
            && !id(a)
        {
            return bad("actor id");
        }
        if self.workspace.as_deref().is_some_and(|w| !id(w)) {
            return bad("workspace");
        }
        if self.device.as_deref().is_some_and(|d| !id(d)) {
            return bad("device");
        }
        if self.ids.len() > MAX_IDS || !self.ids.iter().all(|(k, v)| name(k) && id(v)) {
            return bad("ids");
        }
        Ok(())
    }
}

/// A position in an organisation's records. Store it as text
/// ([`Display`](fmt::Display), [`FromStr`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionCursor {
    /// The log epoch: it changes after a restore or an import.
    pub epoch: String,
    pub seq: u64,
}

impl fmt::Display for ActionCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.epoch, self.seq)
    }
}

impl FromStr for ActionCursor {
    type Err = ActionError;

    fn from_str(s: &str) -> Result<Self, ActionError> {
        s.rsplit_once(':')
            .and_then(|(epoch, seq)| {
                Some(Self {
                    epoch: epoch.to_owned(),
                    seq: seq.parse().ok()?,
                })
            })
            .ok_or(ActionError::UnknownCursor)
    }
}

/// A committed record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionRecord {
    /// Stable: a repeated delivery carries the same id.
    pub id: Id,
    /// The position after this record.
    pub cursor: ActionCursor,
    pub org: Id,
    /// Microseconds since the Unix epoch.
    pub time: u64,
    pub action: NewAction,
}

/// One page of records, in commit order.
#[derive(Clone, Debug)]
pub struct ActionPage {
    pub records: Vec<ActionRecord>,
    /// Where to read on from.
    pub cursor: ActionCursor,
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ActionError {
    /// Records after the cursor were trimmed; `oldest` is the first one left.
    #[error("records before {oldest} were trimmed")]
    Trimmed { oldest: u64 },
    /// The cursor is not from this log (restore, import or bad text).
    #[error("the cursor is not from this record log")]
    UnknownCursor,
    #[error("invalid action record: {0}")]
    Invalid(String),
    #[error("the record log is unavailable: {0}")]
    Unavailable(String),
}

/// Writes and reads action records. The server hands one to the observers,
/// route extensions and job sources when it is built.
pub trait ActionLog: Send + Sync + 'static {
    /// Writes a record in its own transaction. Extensions may only use names
    /// starting `ext.`; a route extension only `ext.{its name}.`.
    fn record<'a>(
        &'a self,
        org: &'a str,
        action: NewAction,
    ) -> BoxFuture<'a, Result<ActionRecord, ActionError>>;

    /// Records after `after` (`None`: from the oldest kept), at most `limit`.
    fn read<'a>(
        &'a self,
        org: &'a str,
        after: Option<&'a ActionCursor>,
        limit: u32,
    ) -> BoxFuture<'a, Result<ActionPage, ActionError>>;
}

//! The action record: who did what to which thing, written with the change it
//! describes and read back by cursor. Records hold ids and short identifiers,
//! never message text, file names, secrets or email addresses.
//! [`NewAction::validate`] says what the server can check; the rest is the
//! duty of whoever writes a record.

use std::collections::BTreeMap;
use std::fmt;
use std::net::IpAddr;
use std::str::FromStr;

use protocol::Id;

use crate::BoxFuture;

/// Longest action name, target kind or map key, in bytes.
const MAX_LEN: usize = 128;
/// Longest enum word in place of an id.
const MAX_WORD: usize = 32;
/// Longest prefix of an id, without its `_`.
const MAX_PREFIX: usize = 8;
/// Most entries in [`NewAction::ids`], and in [`NewAction::counts`].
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
    /// How many of what, for example `messages` removed: at most eight.
    pub counts: BTreeMap<String, u64>,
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
            counts: BTreeMap::new(),
        }
    }

    /// Checks the record's shape. The error names the field and never
    /// repeats its value.
    ///
    /// `target.id`, the actor id, `workspace`, `device` and each value of
    /// `ids` must be one of:
    ///
    /// - an id in the server's form: a prefix of one to eight lower-case
    ///   letters and `_` (twice for `dev_u_`), then 32 lower-case hex digits;
    /// - the id of an app made by an earlier server: `ic_`, then 16 letters,
    ///   digits, `_` or `-`;
    /// - an enum word: lower-case letters in groups joined by `_`, at most 32
    ///   bytes.
    ///
    /// So anything else with a `.`, `-`, `:`, `/`, `@`, a space, an upper-case
    /// letter or other digits is refused: file names, IP and email addresses,
    /// URLs, tokens and sentences. `action` is a lower-case name of letters,
    /// digits, `_` and `.` (and `-` in the extension name of `ext.{name}.`),
    /// never an IP address. `target.kind` and the keys of `ids` and `counts`
    /// are names of lower-case letters, digits and `_`. `ids` and `counts`
    /// each hold at most eight entries.
    ///
    /// Nothing more can be checked: a single lower-case word, or content
    /// shaped like an id or a name, passes. Keeping content out is the duty
    /// of whoever writes the record.
    pub fn validate(&self) -> Result<(), ActionError> {
        fn chars(s: &str, extra: &[u8]) -> bool {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || extra.contains(&b))
        }
        fn name(s: &str) -> bool {
            s.len() <= MAX_LEN && chars(s, b"_.") && s.parse::<IpAddr>().is_err()
        }
        // Target kinds and map keys: no dot, so no file name or address.
        fn key(s: &str) -> bool {
            s.len() <= MAX_LEN && chars(s, b"_")
        }
        fn action_name(s: &str) -> bool {
            // The extension name holds dots itself, so it ends at the last one.
            match s.strip_prefix("ext.").and_then(|r| r.rsplit_once('.')) {
                Some((ext, last)) => {
                    s.len() <= MAX_LEN
                        && ext.split('.').all(|l| chars(l, b"_-"))
                        && name(last)
                        // No address after any `.`.
                        && !s
                            .match_indices('.')
                            .any(|(i, _)| s[i + 1..].parse::<IpAddr>().is_ok())
                }
                None => name(s),
            }
        }
        fn word(s: &str) -> bool {
            s.len() <= MAX_WORD
                && s.split('_')
                    .all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()))
        }
        fn server_id(s: &str) -> bool {
            let Some((prefixes, hex)) = s.rsplit_once('_') else {
                return false;
            };
            hex.len() == 32
                && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                && prefixes.split('_').count() <= 2
                && prefixes.split('_').all(|p| {
                    (1..=MAX_PREFIX).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_lowercase())
                })
        }
        // Apps made before their ids had the server's form.
        fn old_app_id(s: &str) -> bool {
            s.strip_prefix("ic_").is_some_and(|r| {
                r.len() == 16
                    && r.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            })
        }
        fn id(s: &str) -> bool {
            server_id(s) || word(s) || old_app_id(s)
        }
        let bad = |field: &str| Err(ActionError::Invalid(field.to_owned()));
        if !action_name(&self.action) {
            return bad("action");
        }
        if !key(&self.target.kind) {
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
        if self.ids.len() > MAX_IDS || !self.ids.iter().all(|(k, v)| key(k) && id(v)) {
            return bad("ids");
        }
        if self.counts.len() > MAX_IDS || !self.counts.keys().all(|k| key(k)) {
            return bad("counts");
        }
        Ok(())
    }
}

/// A position in an organisation's records: just after one record, which it
/// names, so a log that was restored from a backup and written again cannot be
/// read on from a cursor that no longer matches it. Store it as text
/// ([`Display`](fmt::Display), [`FromStr`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionCursor {
    /// The log epoch: it changes after a restore or an import.
    pub epoch: String,
    pub seq: u64,
    /// The id of the record at `seq`; `None` before the first record.
    pub id: Option<Id>,
}

impl fmt::Display for ActionCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.epoch, self.seq)?;
        match &self.id {
            Some(id) => write!(f, ":{id}"),
            None => Ok(()),
        }
    }
}

impl FromStr for ActionCursor {
    type Err = ActionError;

    fn from_str(s: &str) -> Result<Self, ActionError> {
        let mut parts = s.splitn(3, ':');
        match (parts.next(), parts.next().map(str::parse)) {
            (Some(epoch), Some(Ok(seq))) => Ok(Self {
                epoch: epoch.to_owned(),
                seq,
                id: parts.next().map(str::to_owned),
            }),
            _ => Err(ActionError::UnknownCursor),
        }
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
    /// The cursor does not match this log (restore, import or bad text).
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

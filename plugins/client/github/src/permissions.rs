//! Which actions a pull request offers: its state, who the viewer is to it
//! and what the viewer may do in its repository. GitHub says the last two
//! ([`Viewer`]); without an answer only what anyone may try is offered.

use serde_json::Value;

use crate::cards::s;
use crate::ids::MenuAction;

/// What GitHub says about the signed-in user and one pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewer {
    pub did_author: bool,
    pub can_close: bool,
    pub can_reopen: bool,
    /// Write access or more to the repository.
    pub writes: bool,
    /// The repository is archived: nothing in it can change.
    pub archived: bool,
}

impl Viewer {
    /// The GraphQL `PullRequest` node; `None` when it says nothing.
    pub fn from_node(node: &Value) -> Option<Self> {
        let flag = |key: &str| node.get(key).and_then(Value::as_bool);
        let permission = node
            .pointer("/repository/viewerPermission")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Some(Self {
            did_author: flag("viewerDidAuthor")?,
            can_close: flag("viewerCanClose").unwrap_or(false),
            can_reopen: flag("viewerCanReopen").unwrap_or(false),
            writes: matches!(permission, "ADMIN" | "MAINTAIN" | "WRITE"),
            archived: node
                .pointer("/repository/isArchived")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

/// The actions to offer. Reading ones (open, copy, pop out) are not here:
/// they are always offered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Allowed {
    pub merge: bool,
    pub draft: bool,
    /// Re-run failed checks and Re-run job.
    pub rerun: bool,
    pub close: bool,
    pub reopen: bool,
    /// Approve and Request changes.
    pub review: bool,
    pub comment: bool,
}

impl Allowed {
    pub fn menu(&self, item: MenuAction) -> bool {
        match item {
            MenuAction::Merge => self.merge,
            MenuAction::ConvertToDraft => self.draft,
            MenuAction::RerunFailed => self.rerun,
            MenuAction::Close => self.close,
            MenuAction::Reopen => self.reopen,
            MenuAction::CopyBranch => true,
        }
    }
}

pub fn allowed(pr: &Value, viewer: Option<&Viewer>) -> Allowed {
    let locked = pr.get("locked").and_then(Value::as_bool) == Some(true);
    let Some(viewer) = viewer else {
        return Allowed {
            comment: !locked,
            ..Allowed::default()
        };
    };
    if viewer.archived {
        return Allowed::default();
    }
    let open = s(pr, "state") == "OPEN";
    let draft = pr.get("isDraft").and_then(Value::as_bool) == Some(true);
    // A locked conversation takes posts only from those with write access.
    let may_post = !locked || viewer.writes;
    Allowed {
        merge: open && !draft && viewer.writes,
        draft: open && !draft && (viewer.writes || viewer.did_author),
        rerun: viewer.writes,
        close: open && viewer.can_close,
        reopen: s(pr, "state") == "CLOSED" && viewer.can_reopen,
        review: open && !viewer.did_author && may_post,
        comment: may_post,
    }
}

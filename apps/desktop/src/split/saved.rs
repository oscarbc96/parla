//! The panes of a split window as `main_window.json` keeps them: ids only, no
//! names or text.

use std::collections::BTreeMap;

use components::SidebarView;
use domain::{ConversationId, MessageTs};
use serde_json::{Value, json};
use settings::WorkspaceKey;

use super::{PaneId, Tree};

/// One saved pane: its workspace and what it shows.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SavedPane {
    pub(crate) ws: WorkspaceKey,
    pub(crate) shows: Shows,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shows {
    Conversation(ConversationId),
    Thread {
        conversation: ConversationId,
        root: MessageTs,
    },
    Screen(SidebarView),
    /// Also what a kind a newer version wrote restores as.
    Empty,
}

pub(crate) type SavedPanes = (Tree, BTreeMap<PaneId, SavedPane>);

const SCREENS: [(SidebarView, &str); 7] = [
    (SidebarView::Threads, "threads"),
    (SidebarView::Later, "later"),
    (SidebarView::Scheduled, "scheduled"),
    (SidebarView::Reminders, "reminders"),
    (SidebarView::Drafts, "drafts"),
    (SidebarView::People, "people"),
    (SidebarView::Files, "files"),
];

impl SavedPane {
    fn to_json(&self) -> Value {
        let ws = self.ws.to_string();
        match &self.shows {
            Shows::Conversation(c) => json!({ "ws": ws, "kind": "conversation", "id": &*c.0 }),
            Shows::Thread { conversation, root } => json!({
                "ws": ws,
                "kind": "thread",
                "conversation": &*conversation.0,
                "root": &*root.0,
            }),
            Shows::Screen(view) => {
                let screen = SCREENS.iter().find(|(v, _)| v == view).map(|(_, n)| *n);
                json!({ "ws": ws, "kind": "screen", "screen": screen })
            }
            Shows::Empty => json!({ "ws": ws, "kind": "empty" }),
        }
    }

    /// `None` without a readable workspace.
    fn from_json(v: &Value) -> Option<Self> {
        let ws = v["ws"].as_str()?.parse().ok()?;
        let text = |key: &str| v[key].as_str();
        let id = |key: &str| Some(ConversationId(text(key)?.into()));
        let shows = match text("kind") {
            Some("conversation") => id("id").map(Shows::Conversation),
            Some("thread") => id("conversation").and_then(|conversation| {
                Some(Shows::Thread {
                    conversation,
                    root: MessageTs(text("root")?.into()),
                })
            }),
            Some("screen") => SCREENS
                .iter()
                .find(|(_, n)| text("screen") == Some(*n))
                .map(|(v, _)| Shows::Screen(*v)),
            _ => None,
        };
        Some(Self {
            ws,
            shows: shows.unwrap_or(Shows::Empty),
        })
    }
}

pub(crate) fn to_json((tree, panes): &SavedPanes) -> Option<Value> {
    let contents: serde_json::Map<String, Value> = panes
        .iter()
        .map(|(id, p)| (id.number().to_string(), p.to_json()))
        .collect();
    Some(json!({ "tree": serde_json::to_value(tree).ok()?, "contents": contents }))
}

/// `None` when the tree cannot be read: the window then has one pane. A pane
/// whose entry cannot be read is left out of the map.
pub(crate) fn from_json(v: &Value) -> Option<SavedPanes> {
    let tree = Tree::restore(v.get("tree")?.clone())?;
    let panes = tree
        .leaves()
        .filter_map(|id| {
            let entry = v["contents"].get(id.number().to_string())?;
            Some((id, SavedPane::from_json(entry)?))
        })
        .collect();
    Some((tree, panes))
}

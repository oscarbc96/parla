//! What a tap on a link, a mention or a conversation name does, and what an
//! incoming `parla://` or provider app link opens. The rules are the core's
//! (`domain::links`, the same ones the desktop app follows); the apps only
//! carry out the answer.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

use domain::links::{self, LinkAction, LinkWorkspaces, ResolvedLink};
use domain::{ProviderFactory, UserId};
use settings::{ProviderId, WorkspaceKey};

use crate::session::{Workspaces, locked};
use crate::timeline::RunTarget;

/// What the app does for a tap.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TapAction {
    /// Hand `url` to the system (it is a safe `https`, `http` or `mailto`
    /// link, never a scheme the app handles itself).
    OpenUrl { url: String },
    /// Show `conversation` of `workspace` (a workspace key), scrolled to
    /// `message` (a ts) when there is one (`Session.focus_message`).
    OpenConversation {
        workspace: String,
        conversation: String,
        message: Option<String>,
    },
    /// Open the thread whose root message is `root` (a ts) in `conversation`
    /// of `workspace`, showing `reply` (a ts) when the link names one.
    OpenThread {
        workspace: String,
        conversation: String,
        root: String,
        reply: Option<String>,
    },
    /// Show the profile of `user` of `workspace`.
    ShowPerson { workspace: String, user: String },
    /// Nothing to do.
    None,
}

/// The workspaces opened in this run, seen by the link rules.
struct OpenWorkspaces {
    factories: Vec<Arc<dyn ProviderFactory>>,
    open: Vec<WorkspaceKey>,
    origins: HashMap<String, String>,
}

impl LinkWorkspaces for OpenWorkspaces {
    fn factories(&self) -> &[Arc<dyn ProviderFactory>] {
        &self.factories
    }

    fn match_workspace(&self, provider: &ProviderId, hint: &str) -> Option<WorkspaceKey> {
        self.open
            .iter()
            .find(|k| {
                k.provider == *provider
                    && (k.id.0 == hint
                        || self
                            .origins
                            .get(&k.to_string())
                            .is_some_and(|o| links::origin_matches_hint(o, hint)))
            })
            .cloned()
    }

    fn is_signed_in(&self, ws: &WorkspaceKey) -> bool {
        self.open.contains(ws)
    }
}

/// The key as the sessions store it, or `key` itself when it is malformed.
fn canonical_key(key: &str) -> String {
    WorkspaceKey::from_str(key).map_or_else(|_| key.to_string(), |k| k.to_string())
}

impl Workspaces {
    fn resolve_link(&self, url: &str) -> TapAction {
        let world = OpenWorkspaces {
            factories: self.providers.registry.factories().to_vec(),
            open: locked(&self.current)
                .keys()
                .filter_map(|k| WorkspaceKey::from_str(k).ok())
                .collect(),
            origins: locked(&self.origins)
                .iter()
                .map(|(k, (_, o))| (k.clone(), o.clone()))
                .collect(),
        };
        match links::resolve_url(url, Some(&world)) {
            ResolvedLink::Jump {
                ws,
                conversation,
                message,
            } => TapAction::OpenConversation {
                workspace: ws.to_string(),
                conversation: conversation.0.to_string(),
                message: message.map(|m| m.ts.0.to_string()),
            },
            ResolvedLink::OpenThread { ws, root, reply } => TapAction::OpenThread {
                workspace: ws.to_string(),
                conversation: root.conversation.0.to_string(),
                root: root.ts.0.to_string(),
                reply: reply.map(|m| m.ts.0.to_string()),
            },
            ResolvedLink::OpenBrowser(url) => match links::open_link(&url) {
                LinkAction::OpenExternal(url) => TapAction::OpenUrl { url },
                LinkAction::Refuse => TapAction::None,
            },
            ResolvedLink::Ignored => TapAction::None,
        }
    }

    /// Whether `user` is a member the session of `key` knows.
    fn knows_member(&self, key: &str, user: &str) -> bool {
        let Some(state) = locked(&self.states).get(&canonical_key(key)).cloned() else {
            return false;
        };
        locked(&state)
            .members
            .contains_key(&UserId(Arc::from(user)))
    }
}

#[uniffi::export]
impl Workspaces {
    /// What a tap on a run with `target` does in the workspace `key`. A link
    /// to a conversation or message of any workspace opened in this run opens
    /// in the app; any other `https`, `http` or `mailto` link goes to the
    /// system; the rest does nothing. A person opens their profile (a user
    /// group only when it names a member), a conversation name opens the
    /// conversation, `@here` and the like do nothing. Cheap and synchronous:
    /// it reads memory only, so it may run on the main thread.
    pub fn tap(&self, key: String, target: RunTarget) -> TapAction {
        let key = canonical_key(&key);
        match target {
            RunTarget::Link { url } => self.resolve_link(&url),
            RunTarget::User { id, .. } => TapAction::ShowPerson {
                workspace: key,
                user: id,
            },
            RunTarget::Group { id, .. } if self.knows_member(&key, &id) => TapAction::ShowPerson {
                workspace: key,
                user: id,
            },
            RunTarget::Group { .. } | RunTarget::Broadcast => TapAction::None,
            RunTarget::Conversation { id } => TapAction::OpenConversation {
                workspace: key,
                conversation: id,
                message: None,
            },
        }
    }

    /// What an incoming `parla://` link or provider app link opens, by the
    /// same rules as a tap on a link. Only workspaces opened in this run
    /// count, so call it once the sessions are open; an unknown workspace
    /// gives `None`.
    pub fn open_link(&self, url: String) -> TapAction {
        self.resolve_link(&url)
    }
}

//! Link rules shared by every client: the scheme allowlist, `parla://` links
//! and provider permalinks resolved over the signed-in workspaces. GPUI-free;
//! a client supplies the workspaces through [`LinkWorkspaces`] and adapts the
//! [`ResolvedLink`] it gets back.

use std::sync::Arc;

use settings::{ProviderId, WorkspaceKey};
use url::Url;

use crate::{ConversationId, MessageId, MessageTs, ProviderFactory};

/// What to do with a link the user clicked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkAction {
    OpenExternal(String),
    Refuse,
}

/// Allows `https`, `http` and `mailto` (case-insensitive scheme); everything else is refused.
pub fn open_link(url: &str) -> LinkAction {
    let url = url.trim();
    let Some((scheme, rest)) = url.split_once(':') else {
        return LinkAction::Refuse;
    };
    let ok = match scheme.to_ascii_lowercase().as_str() {
        "https" | "http" => rest.starts_with("//") && rest.len() > 2,
        "mailto" => !rest.is_empty(),
        _ => false,
    };
    if ok {
        LinkAction::OpenExternal(url.to_string())
    } else {
        LinkAction::Refuse
    }
}

/// What "Copy" on a link in a message puts on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CopyTarget {
    /// The address of the link, as it opens.
    Link(String),
    /// The address of a `mailto:` link alone, percent-decoded.
    EmailAddress(String),
}

/// The copy rule: a `mailto:` link gives its address without the scheme,
/// query or fragment; any other link gives itself.
pub fn copy_target(url: &str) -> CopyTarget {
    let url = url.trim();
    match url.split_once(':') {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("mailto") => {
            let address = rest.split(['?', '#']).next().unwrap_or_default();
            CopyTarget::EmailAddress(percent_decode(address))
        }
        _ => CopyTarget::Link(url.to_string()),
    }
}

/// Decodes `%XX` escapes; an incomplete one stays as it is.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let hex = |b: u8| (b as char).to_digit(16);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some((h, l)) = bytes.get(i + 1).zip(bytes.get(i + 2))
            && let Some((h, l)) = hex(*h).zip(hex(*l))
        {
            out.push((h * 16 + l) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The signed-in workspaces a link is resolved against.
pub trait LinkWorkspaces {
    /// Every registered provider factory, in registration order.
    fn factories(&self) -> &[Arc<dyn ProviderFactory>];
    /// The signed-in workspace of `provider` that a permalink's hint names
    /// (its id, web host or origin).
    fn match_workspace(&self, provider: &ProviderId, hint: &str) -> Option<WorkspaceKey>;
    /// Whether `ws` is signed in.
    fn is_signed_in(&self, ws: &WorkspaceKey) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParlaLink {
    Open {
        url: Url,
    },
    Conversation {
        ws: WorkspaceKey,
        id: ConversationId,
        ts: Option<MessageTs>,
    },
    Thread {
        ws: WorkspaceKey,
        conversation: ConversationId,
        root: MessageTs,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolvedLink {
    Jump {
        ws: WorkspaceKey,
        conversation: ConversationId,
        message: Option<MessageId>,
    },
    OpenThread {
        ws: WorkspaceKey,
        root: MessageId,
        reply: Option<MessageId>,
    },
    OpenBrowser(String),
    Ignored,
}

pub fn parse_parla_url(s: &str) -> Option<ParlaLink> {
    let url = Url::parse(s).ok()?;
    if url.scheme() != "parla" {
        return None;
    }
    match url.host_str() {
        Some("open") => parse_open(&url),
        _ => parse_workspace_link(&url),
    }
}

fn parse_open(url: &Url) -> Option<ParlaLink> {
    if url.path() != "" && url.path() != "/" {
        return None;
    }
    let raw = url
        .query_pairs()
        .find_map(|(k, v)| (k == "url").then(|| v.into_owned()))?;
    let target = Url::parse(&raw).ok()?;
    if target.scheme() != "https" {
        return None;
    }
    Some(ParlaLink::Open { url: target })
}

fn parse_workspace_link(url: &Url) -> Option<ParlaLink> {
    let provider = url.host_str()?.to_string();
    if provider.is_empty() || provider == "open" {
        return None;
    }
    let segs: Vec<_> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let workspace_id = segs.first()?.to_string();
    if workspace_id.is_empty() {
        return None;
    }
    let ws = WorkspaceKey::new(provider, workspace_id);
    match segs.as_slice() {
        [_, "conversation", c] if !c.is_empty() => {
            let ts = url
                .query_pairs()
                .find_map(|(k, v)| (k == "ts").then(|| v.into_owned()))
                .filter(|v| !v.is_empty())
                .map(|v| MessageTs(std::sync::Arc::from(v)));
            Some(ParlaLink::Conversation {
                ws,
                id: ConversationId(std::sync::Arc::from(*c)),
                ts,
            })
        }
        [_, "thread", c, root] if !c.is_empty() && !root.is_empty() => Some(ParlaLink::Thread {
            ws,
            conversation: ConversationId(std::sync::Arc::from(*c)),
            root: MessageTs(std::sync::Arc::from(*root)),
        }),
        _ => None,
    }
}

/// What an input URL is, before any workspace looks at it.
pub enum Link {
    /// A `parla://` link.
    Parla(ParlaLink),
    /// An http(s) URL: a provider permalink or a web page.
    Web(Url),
    /// `mailto:`: opened outside.
    External(String),
    /// Any other scheme: a provider's own app link when a provider parses
    /// it, otherwise nothing. Never handed to the OS, which may send a scheme
    /// Parla handles straight back.
    Scheme(Url),
    /// Nothing the app can open.
    Ignored,
}

pub fn classify(url: &str) -> Link {
    if let Some(link) = parse_parla_url(url) {
        return Link::Parla(link);
    }
    let Ok(parsed) = Url::parse(url) else {
        return Link::Ignored;
    };
    match parsed.scheme() {
        "https" | "http" => Link::Web(parsed),
        "mailto" => Link::External(url.to_string()),
        _ => Link::Scheme(parsed),
    }
}

/// Resolves `url` against `workspaces` (none: nothing is signed in).
pub fn resolve_url(url: &str, workspaces: Option<&dyn LinkWorkspaces>) -> ResolvedLink {
    match classify(url) {
        Link::Parla(link) => resolve_parla_link(link, workspaces),
        Link::Web(parsed) => {
            if let Some(w) = workspaces
                && let PermalinkResolution::Resolved(jump) = resolve_permalink(&parsed, w)
            {
                return jump;
            }
            ResolvedLink::OpenBrowser(url.to_string())
        }
        Link::Scheme(parsed) => match workspaces.map(|w| resolve_permalink(&parsed, w)) {
            Some(PermalinkResolution::Resolved(jump)) => jump,
            _ => ResolvedLink::Ignored,
        },
        Link::External(url) => ResolvedLink::OpenBrowser(url),
        Link::Ignored => ResolvedLink::Ignored,
    }
}

fn resolve_parla_link(link: ParlaLink, workspaces: Option<&dyn LinkWorkspaces>) -> ResolvedLink {
    match link {
        ParlaLink::Open { url } => {
            let s = url.to_string();
            if let Some(w) = workspaces {
                match resolve_permalink(&url, w) {
                    PermalinkResolution::Resolved(jump) => return jump,
                    PermalinkResolution::Unmatched | PermalinkResolution::NotPermalink => {}
                }
            }
            ResolvedLink::OpenBrowser(s)
        }
        ParlaLink::Conversation { ws, id, ts } => {
            if workspace_signed_in(&ws, workspaces) {
                let message = ts.map(|ts| MessageId {
                    conversation: id.clone(),
                    ts,
                });
                ResolvedLink::Jump {
                    ws,
                    conversation: id,
                    message,
                }
            } else {
                ResolvedLink::Ignored
            }
        }
        ParlaLink::Thread {
            ws,
            conversation,
            root,
        } => {
            if workspace_signed_in(&ws, workspaces) {
                ResolvedLink::OpenThread {
                    ws,
                    root: MessageId {
                        conversation,
                        ts: root,
                    },
                    reply: None,
                }
            } else {
                ResolvedLink::Ignored
            }
        }
    }
}

fn workspace_signed_in(ws: &WorkspaceKey, workspaces: Option<&dyn LinkWorkspaces>) -> bool {
    workspaces.is_some_and(|w| w.is_signed_in(ws))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PermalinkResolution {
    /// A provider recognized the URL as a permalink for a signed-in workspace.
    Resolved(ResolvedLink),
    /// A provider recognized the URL as a permalink, but no signed-in workspace
    /// matched it yet. It may match once workspace starts finish.
    Unmatched,
    /// No provider recognized the URL as a permalink.
    NotPermalink,
}

pub fn resolve_permalink(url: &Url, workspaces: &dyn LinkWorkspaces) -> PermalinkResolution {
    let mut unmatched = false;
    for factory in workspaces.factories() {
        let Some(parsed) = factory.parse_permalink(url) else {
            continue;
        };
        let Some(ws) = workspaces.match_workspace(factory.id(), &parsed.workspace_hint) else {
            unmatched = true;
            continue;
        };
        if let Some(thread_ts) = parsed.thread {
            let root = MessageId {
                conversation: parsed.conversation.clone(),
                ts: thread_ts.clone(),
            };
            let reply = parsed.ts.and_then(|ts| {
                if ts == thread_ts {
                    None
                } else {
                    Some(MessageId {
                        conversation: parsed.conversation.clone(),
                        ts,
                    })
                }
            });
            return PermalinkResolution::Resolved(ResolvedLink::OpenThread { ws, root, reply });
        }
        let message = parsed.ts.map(|ts| MessageId {
            conversation: parsed.conversation.clone(),
            ts,
        });
        return PermalinkResolution::Resolved(ResolvedLink::Jump {
            ws,
            conversation: parsed.conversation,
            message,
        });
    }
    if unmatched {
        PermalinkResolution::Unmatched
    } else {
        PermalinkResolution::NotPermalink
    }
}

/// True when `url` was recognized as a provider permalink but could not be
/// matched to a signed-in workspace yet, so resolving it may need to wait for
/// workspace starts to finish.
pub fn should_queue_while_starting(url: &str, workspaces: Option<&dyn LinkWorkspaces>) -> bool {
    let unmatched = |url: &Url| {
        workspaces
            .is_some_and(|w| matches!(resolve_permalink(url, w), PermalinkResolution::Unmatched))
    };
    match classify(url) {
        Link::Parla(ParlaLink::Open { url }) => unmatched(&url),
        Link::Parla(ParlaLink::Conversation { .. } | ParlaLink::Thread { .. }) => true,
        Link::Web(parsed) | Link::Scheme(parsed) => unmatched(&parsed),
        Link::External(_) | Link::Ignored => false,
    }
}

/// Whether a workspace web `origin` is what a permalink's `hint` names.
pub fn origin_matches_hint(origin: &str, hint: &str) -> bool {
    if origin == hint {
        return true;
    }
    if let Ok(u) = Url::parse(origin) {
        if u.host_str() == Some(hint) {
            return true;
        }
        if u.as_str().trim_end_matches('/') == hint.trim_end_matches('/') {
            return true;
        }
    }
    false
}

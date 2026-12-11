//! Parla's own sidebar sections: per workspace, kept under
//! `sidebar.sections` in the workspace's settings file. The edits the
//! sidebar, its organise mode and the conversation menu make, as one pure
//! function the host applies before it writes the file. For a provider that
//! keeps sections too (`Capabilities::sidebar_sections`) a section carries
//! the provider's id (`CustomSection::remote`); this module also holds the
//! pure rules that merge the provider's sections in, apply one live change,
//! and turn an edit into the provider calls that mirror it.

use domain::{RemoteSection, SectionChange};
use settings::CustomSection;

/// The longest section name kept (longer names are cut).
pub const SECTION_NAME_MAX: usize = 80;

/// One edit of the custom sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionOp {
    /// A new, empty section at the end.
    Create {
        name: String,
    },
    Rename {
        id: u32,
        name: String,
    },
    /// Removes the section; its conversations go back to their own sections.
    Delete {
        id: u32,
    },
    /// Moves the section to position `to` among the custom sections.
    Reorder {
        id: u32,
        to: usize,
    },
    /// Puts the conversation in section `to`, or back in its own section
    /// (Channels or Direct messages) for `None`.
    MoveConversation {
        conversation: String,
        to: Option<u32>,
    },
}

/// A name as kept: trimmed, at most [`SECTION_NAME_MAX`] characters; `None`
/// when nothing is left.
fn clean_name(name: &str) -> Option<String> {
    let name: String = name.trim().chars().take(SECTION_NAME_MAX).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// Applies `op` to `sections`. False when nothing changed (an empty name, an
/// unknown section, a move to where it already is), so the host writes
/// nothing.
pub fn apply_section_op(sections: &mut Vec<CustomSection>, op: SectionOp) -> bool {
    match op {
        SectionOp::Create { name } => {
            let Some(name) = clean_name(&name) else {
                return false;
            };
            let id = sections.iter().map(|s| s.id).max().unwrap_or(0) + 1;
            sections.push(CustomSection {
                id,
                name,
                conversations: Vec::new(),
                remote: None,
            });
            true
        }
        SectionOp::Rename { id, name } => {
            let Some(name) = clean_name(&name) else {
                return false;
            };
            match sections.iter_mut().find(|s| s.id == id) {
                Some(s) if s.name != name => {
                    s.name = name;
                    true
                }
                _ => false,
            }
        }
        SectionOp::Delete { id } => {
            let before = sections.len();
            sections.retain(|s| s.id != id);
            sections.len() != before
        }
        SectionOp::Reorder { id, to } => {
            let Some(from) = sections.iter().position(|s| s.id == id) else {
                return false;
            };
            let to = to.min(sections.len() - 1);
            if from == to {
                return false;
            }
            let s = sections.remove(from);
            sections.insert(to, s);
            true
        }
        SectionOp::MoveConversation { conversation, to } => {
            if to.is_some_and(|t| !sections.iter().any(|s| s.id == t)) {
                return false;
            }
            let mut changed = false;
            for s in sections.iter_mut() {
                if Some(s.id) == to {
                    continue;
                }
                let before = s.conversations.len();
                s.conversations.retain(|c| *c != conversation);
                changed |= s.conversations.len() != before;
            }
            if let Some(s) = to.and_then(|t| sections.iter_mut().find(|s| s.id == t))
                && !s.conversations.contains(&conversation)
            {
                s.conversations.push(conversation);
                changed = true;
            }
            changed
        }
    }
}

/// The custom section holding `conversation`, if any (the first one wins).
pub fn section_of(sections: &[CustomSection], conversation: &str) -> Option<u32> {
    sections
        .iter()
        .find(|s| s.conversations.iter().any(|c| c == conversation))
        .map(|s| s.id)
}

/// A local section the provider does not know yet: create it there (last,
/// after the sections it already has), then put `conversations` in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionPush {
    /// The local section's id; the provider's id is written back to it.
    pub local: u32,
    pub name: String,
    pub conversations: Vec<String>,
}

/// What [`merge_remote_sections`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionMerge {
    /// The new local list: the provider's sections in its order, then the
    /// local ones the provider lacks (unlinked, to be pushed).
    pub sections: Vec<CustomSection>,
    pub pushes: Vec<SectionPush>,
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn next_id(sections: &[CustomSection]) -> u32 {
    sections.iter().map(|s| s.id).max().unwrap_or(0) + 1
}

/// Merges the provider's sections into the local ones; the provider wins.
/// Sections linked by `remote` take the provider's name, order and
/// conversations; a linked section the provider no longer has is dropped; an
/// unlinked provider section adopts an unlinked local one of the same name
/// (trimmed, case-insensitive) or becomes a new local section; the unlinked
/// local sections left over are kept after the provider's and returned as
/// pushes, so nothing made here is lost. A conversation the provider files in
/// a section stays there, not in a left-over local one.
pub fn merge_remote_sections(local: &[CustomSection], remote: &[RemoteSection]) -> SectionMerge {
    let mut used = vec![false; local.len()];
    let mut next = next_id(local);
    let mut sections = Vec::with_capacity(remote.len());
    for r in remote {
        let linked = local
            .iter()
            .position(|s| s.remote.as_deref() == Some(r.id.0.as_str()));
        let found = linked.filter(|&i| !used[i]).or_else(|| {
            local
                .iter()
                .enumerate()
                .position(|(i, s)| !used[i] && s.remote.is_none() && same_name(&s.name, &r.name))
        });
        let id = match found {
            Some(i) => {
                used[i] = true;
                local[i].id
            }
            None => {
                next += 1;
                next - 1
            }
        };
        sections.push(CustomSection {
            id,
            name: r.name.clone(),
            conversations: r.conversations.iter().map(|c| c.0.to_string()).collect(),
            remote: Some(r.id.0.clone()),
        });
    }
    // Left over: the provider's linked sections that vanished are dropped, the
    // unlinked local ones kept and pushed.
    let held: std::collections::HashSet<String> = sections
        .iter()
        .flat_map(|s| s.conversations.iter().cloned())
        .collect();
    let mut pushes = Vec::new();
    for (i, s) in local.iter().enumerate() {
        if used[i] || s.remote.is_some() {
            continue;
        }
        let conversations: Vec<String> = s
            .conversations
            .iter()
            .filter(|c| !held.contains(*c))
            .cloned()
            .collect();
        pushes.push(SectionPush {
            local: s.id,
            name: s.name.clone(),
            conversations: conversations.clone(),
        });
        sections.push(CustomSection {
            conversations,
            ..s.clone()
        });
    }
    SectionMerge { sections, pushes }
}

/// Where a section the provider put above `before` (`None`: last) goes in the
/// local list.
fn position_before(sections: &[CustomSection], before: Option<&domain::RemoteSectionId>) -> usize {
    before
        .and_then(|b| {
            sections
                .iter()
                .position(|s| s.remote.as_deref() == Some(b.0.as_str()))
        })
        .unwrap_or(sections.len())
}

/// Applies one live change from the provider to the local sections, through
/// the `remote` link. False when nothing changed (an echo of our own edit, an
/// unknown section). An upsert of an unknown section adds it, or links the
/// unlinked local one of the same name (the echo of a section just created
/// here, before its id is written back).
pub fn apply_section_change(sections: &mut Vec<CustomSection>, change: &SectionChange) -> bool {
    let linked = |sections: &[CustomSection], id: &domain::RemoteSectionId| {
        sections
            .iter()
            .position(|s| s.remote.as_deref() == Some(id.0.as_str()))
    };
    match change {
        SectionChange::Upserted { id, name, before } => {
            let Some(name) = clean_name(name) else {
                return false;
            };
            let mut changed = false;
            let at = match linked(sections, id) {
                Some(i) => i,
                None => {
                    let adopt = sections
                        .iter()
                        .position(|s| s.remote.is_none() && same_name(&s.name, &name));
                    match adopt {
                        Some(i) => {
                            sections[i].remote = Some(id.0.clone());
                            changed = true;
                            i
                        }
                        None => {
                            let at = position_before(sections, before.as_ref());
                            let new = CustomSection {
                                id: next_id(sections),
                                name,
                                conversations: Vec::new(),
                                remote: Some(id.0.clone()),
                            };
                            sections.insert(at, new);
                            return true;
                        }
                    }
                }
            };
            if sections[at].name != name {
                sections[at].name = name;
                changed = true;
            }
            // Order: only when `before` is known and the section is not
            // already right above it.
            if let Some(b) = before.as_ref().and_then(|b| linked(sections, b)) {
                if b != at && b != at + 1 {
                    let s = sections.remove(at);
                    let b = if b > at { b - 1 } else { b };
                    sections.insert(b, s);
                    changed = true;
                }
            } else if before.is_none() && at + 1 != sections.len() {
                let s = sections.remove(at);
                sections.push(s);
                changed = true;
            }
            changed
        }
        SectionChange::Deleted { id } => match linked(sections, id) {
            Some(i) => {
                sections.remove(i);
                true
            }
            None => false,
        },
        SectionChange::ConversationsAdded { id, conversations } => {
            let Some(i) = linked(sections, id) else {
                return false;
            };
            let mut changed = false;
            for c in conversations {
                let c = c.0.to_string();
                for (j, s) in sections.iter_mut().enumerate() {
                    if j != i {
                        let n = s.conversations.len();
                        s.conversations.retain(|x| *x != c);
                        changed |= s.conversations.len() != n;
                    }
                }
                if !sections[i].conversations.contains(&c) {
                    sections[i].conversations.push(c);
                    changed = true;
                }
            }
            changed
        }
        SectionChange::ConversationsRemoved { id, conversations } => {
            let Some(i) = linked(sections, id) else {
                return false;
            };
            let n = sections[i].conversations.len();
            sections[i]
                .conversations
                .retain(|x| !conversations.iter().any(|c| *c.0 == **x));
            sections[i].conversations.len() != n
        }
    }
}

/// One provider call that mirrors a local edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteCall {
    /// Creates the section (above the linked `before`, last for `None`); its
    /// id is written back to local section `local`.
    Create {
        local: u32,
        name: String,
        before: Option<String>,
    },
    Rename {
        id: String,
        name: String,
    },
    Move {
        id: String,
        before: Option<String>,
    },
    Delete {
        id: String,
    },
    MoveConversation {
        conversation: String,
        from: Option<String>,
        to: Option<String>,
    },
}

/// The first linked section at or after `from` in `sections`.
fn next_linked(sections: &[CustomSection], from: usize) -> Option<String> {
    sections.iter().skip(from).find_map(|s| s.remote.clone())
}

/// The provider calls that mirror `op`, which turned `before` into `after`
/// (as [`apply_section_op`] left them). A section or conversation that is
/// only local makes no call.
pub fn remote_calls(
    before: &[CustomSection],
    after: &[CustomSection],
    op: &SectionOp,
) -> Vec<RemoteCall> {
    match op {
        SectionOp::Create { .. } => after
            .last()
            .filter(|_| after.len() > before.len())
            .map(|s| RemoteCall::Create {
                local: s.id,
                name: s.name.clone(),
                before: None,
            })
            .into_iter()
            .collect(),
        SectionOp::Rename { id, .. } => after
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| {
                s.remote.clone().map(|r| RemoteCall::Rename {
                    id: r,
                    name: s.name.clone(),
                })
            })
            .into_iter()
            .collect(),
        SectionOp::Delete { id } => before
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| s.remote.clone())
            .map(|id| RemoteCall::Delete { id })
            .into_iter()
            .collect(),
        SectionOp::Reorder { id, .. } => after
            .iter()
            .position(|s| s.id == *id)
            .and_then(|i| {
                after[i].remote.clone().map(|r| RemoteCall::Move {
                    id: r,
                    before: next_linked(after, i + 1),
                })
            })
            .into_iter()
            .collect(),
        SectionOp::MoveConversation { conversation, to } => {
            let from = section_of(before, conversation)
                .and_then(|id| before.iter().find(|s| s.id == id))
                .and_then(|s| s.remote.clone());
            let to = to
                .and_then(|t| after.iter().find(|s| s.id == t))
                .and_then(|s| s.remote.clone());
            if from.is_none() && to.is_none() {
                return Vec::new();
            }
            vec![RemoteCall::MoveConversation {
                conversation: conversation.clone(),
                from,
                to,
            }]
        }
    }
}

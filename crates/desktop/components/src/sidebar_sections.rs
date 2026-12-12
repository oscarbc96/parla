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
/// nothing. A new section's id may reuse a deleted one's; the host uses
/// [`apply_section_op_with`] to keep ids unique.
pub fn apply_section_op(sections: &mut Vec<CustomSection>, op: SectionOp) -> bool {
    apply_section_op_with(sections, op, &mut 0)
}

/// [`apply_section_op`] with the high-water mark of ids ever handed out
/// (`SidebarSettings::next_section_id`): a new section takes the larger of
/// the mark and the highest id in use plus one, and the mark moves past it,
/// so an id is never reused, not even after its section was deleted while a
/// provider call about it is still queued or in flight.
pub fn apply_section_op_with(
    sections: &mut Vec<CustomSection>,
    op: SectionOp,
    next_id: &mut u32,
) -> bool {
    match op {
        SectionOp::Create { name } => {
            let Some(name) = clean_name(&name) else {
                return false;
            };
            let id = fresh_id(sections, *next_id);
            *next_id = id.wrapping_add(1);
            sections.push(CustomSection {
                id,
                name,
                conversations: Vec::new(),
                remote: None,
                dirty: false,
                edit_gen: 0,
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

/// The calls that send a linked section edited here (`dirty`) to the
/// provider; once they all succeeded the section is clean again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirtyPush {
    pub local: u32,
    pub calls: Vec<RemoteCall>,
}

/// What [`merge_remote_sections_with`] decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionMerge {
    /// The new local list: the provider's sections in its order, then the
    /// local ones the provider lacks (unlinked, to be pushed).
    pub sections: Vec<CustomSection>,
    pub pushes: Vec<SectionPush>,
    /// Linked sections edited here that the provider has not seen yet.
    pub dirty_pushes: Vec<DirtyPush>,
    /// Provider ids of sections deleted here that the provider still has.
    pub deletes: Vec<String>,
    /// The deleted-section ids to keep: those whose delete is still to send.
    pub deleted: Vec<String>,
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// The id a new section takes: past every id in use and past `mark`, the
/// high-water mark of ids handed out.
fn fresh_id(sections: &[CustomSection], mark: u32) -> u32 {
    (sections.iter().map(|s| s.id).max().unwrap_or(0) + 1).max(mark)
}

/// The high-water mark that covers `sections`: the id after the highest in
/// use, or `mark` when that is higher.
pub fn next_section_id(sections: &[CustomSection], mark: u32) -> u32 {
    fresh_id(sections, mark)
}

/// Merges the provider's sections into the local ones; the provider wins,
/// except for what was edited here and not sent yet. Sections linked by
/// `remote` take the provider's name, order and conversations; a linked
/// section edited here (`dirty`) keeps its own name, conversations and place
/// and is returned in `dirty_pushes` to be sent; a linked section the
/// provider no longer has is dropped; one the user deleted here
/// (`deleted`, provider ids) is not brought back and its delete is returned
/// in `deletes`. An unlinked provider section adopts an unlinked local one of
/// the same name (trimmed, case-insensitive) or becomes a new local section;
/// the unlinked local sections left over are kept after the provider's and
/// returned as pushes, so nothing made here is lost. A conversation the
/// provider files in a section stays there, not in a left-over local one.
/// An empty answer is a list like any other (a failed read never reaches this
/// function): linked sections missing from it are dropped, edited or not, and
/// the unlinked ones are pushed.
pub fn merge_remote_sections_with(
    local: &[CustomSection],
    remote: &[RemoteSection],
    deleted: &[String],
) -> SectionMerge {
    merge_remote_sections_from(local, remote, deleted, 0)
}

/// [`merge_remote_sections_with`] where new sections take ids from `mark` up
/// (`SidebarSettings::next_section_id`), so no id is reused.
pub fn merge_remote_sections_from(
    local: &[CustomSection],
    remote: &[RemoteSection],
    deleted: &[String],
    mark: u32,
) -> SectionMerge {
    let is_deleted = |id: &str| deleted.iter().any(|d| d == id);
    let push_of = |s: &CustomSection, held: &std::collections::HashSet<String>| SectionPush {
        local: s.id,
        name: s.name.clone(),
        conversations: s
            .conversations
            .iter()
            .filter(|c| !held.contains(*c))
            .cloned()
            .collect(),
    };
    let live: Vec<&RemoteSection> = remote.iter().filter(|r| !is_deleted(&r.id.0)).collect();
    let deletes: Vec<String> = remote
        .iter()
        .filter(|r| is_deleted(&r.id.0))
        .map(|r| r.id.0.clone())
        .collect();
    let mut used = vec![false; local.len()];
    let mut next = fresh_id(local, mark);
    let mut sections = Vec::with_capacity(live.len());
    for r in &live {
        let linked = local
            .iter()
            .position(|s| s.remote.as_deref() == Some(r.id.0.as_str()));
        let found = linked.filter(|&i| !used[i]).or_else(|| {
            local
                .iter()
                .enumerate()
                .position(|(i, s)| !used[i] && s.remote.is_none() && same_name(&s.name, &r.name))
        });
        let dirty = found.is_some_and(|i| local[i].remote.is_some() && local[i].dirty);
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
        let mine = found.filter(|_| dirty).map(|i| &local[i]);
        sections.push(CustomSection {
            id,
            name: mine.map_or_else(|| r.name.clone(), |m| m.name.clone()),
            conversations: match mine {
                Some(m) => m.conversations.clone(),
                None => r.conversations.iter().map(|c| c.0.to_string()).collect(),
            },
            remote: Some(r.id.0.clone()),
            dirty,
            edit_gen: found.map_or(0, |i| local[i].edit_gen),
        });
    }
    // A conversation a dirty section holds is not also in a clean one.
    let mine: std::collections::HashSet<String> = sections
        .iter()
        .filter(|s| s.dirty)
        .flat_map(|s| s.conversations.iter().cloned())
        .collect();
    for s in sections.iter_mut().filter(|s| !s.dirty) {
        s.conversations.retain(|c| !mine.contains(c));
    }
    // A dirty section keeps its place after the linked section that came
    // before it here.
    for (i, l) in local.iter().enumerate() {
        let (true, Some(rid)) = (l.dirty, l.remote.as_deref()) else {
            continue;
        };
        let Some(cur) = sections
            .iter()
            .position(|s| s.remote.as_deref() == Some(rid))
        else {
            continue;
        };
        let entry = sections.remove(cur);
        let pred = local[..i].iter().rev().find_map(|p| {
            let r = p.remote.as_deref()?;
            sections.iter().position(|s| s.remote.as_deref() == Some(r))
        });
        sections.insert(pred.map_or(0, |p| p + 1), entry);
    }
    // What to send for each dirty section.
    let remote_holder = |c: &str| {
        live.iter()
            .find(|r| r.conversations.iter().any(|x| &*x.0 == c))
            .map(|r| r.id.0.clone())
    };
    let mut dirty_pushes = Vec::new();
    for (i, s) in sections.iter().enumerate().filter(|(_, s)| s.dirty) {
        let rid = s.remote.clone().unwrap_or_default();
        let Some(r) = live.iter().find(|r| r.id.0 == rid) else {
            continue;
        };
        let mut calls = Vec::new();
        if r.name != s.name {
            calls.push(RemoteCall::Rename {
                id: rid.clone(),
                name: s.name.clone(),
            });
        }
        let was = live
            .iter()
            .position(|x| x.id.0 == rid)
            .and_then(|p| live.get(p + 1))
            .map(|x| x.id.0.clone());
        let now = next_linked(&sections, i + 1);
        if was != now {
            calls.push(RemoteCall::Move {
                id: rid.clone(),
                before: now,
            });
        }
        for c in &s.conversations {
            if !r.conversations.iter().any(|x| &*x.0 == c) {
                calls.push(RemoteCall::MoveConversation {
                    conversation: c.clone(),
                    from: remote_holder(c),
                    to: Some(rid.clone()),
                });
            }
        }
        for c in &r.conversations {
            let c = c.0.to_string();
            if !s.conversations.contains(&c) && !mine.contains(&c) {
                calls.push(RemoteCall::MoveConversation {
                    conversation: c,
                    from: Some(rid.clone()),
                    to: None,
                });
            }
        }
        if !calls.is_empty() {
            dirty_pushes.push(DirtyPush { local: s.id, calls });
        }
    }
    // A dirty section that already matches the provider has nothing to send.
    for s in sections.iter_mut().filter(|s| s.dirty) {
        if !dirty_pushes.iter().any(|d| d.local == s.id) {
            s.dirty = false;
        }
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
        let push = push_of(s, &held);
        sections.push(CustomSection {
            conversations: push.conversations.clone(),
            ..s.clone()
        });
        pushes.push(push);
    }
    debug_assert!(
        {
            let mut ids: Vec<&str> = sections
                .iter()
                .filter_map(|s| s.remote.as_deref())
                .collect();
            ids.sort_unstable();
            ids.windows(2).all(|w| w[0] != w[1])
        },
        "two local sections share one provider id"
    );
    SectionMerge {
        sections,
        pushes,
        dirty_pushes,
        deletes: deletes.clone(),
        deleted: deletes,
    }
}

/// What the host knows besides the sections when a live change arrives.
#[derive(Clone, Copy, Debug, Default)]
pub struct ChangeContext<'a> {
    /// Provider ids of sections deleted here whose delete is not confirmed:
    /// a change naming one is an echo and ignored.
    pub deleted: &'a [String],
    /// The names of the sections whose create is in flight: an upsert of an
    /// unknown section with one of these names is that create's echo, which
    /// the answer links, so it adds nothing. Any other unknown upsert is
    /// another client's section and is added.
    pub pending_creates: &'a [String],
    /// The high-water mark of section ids (`SidebarSettings::next_section_id`):
    /// a section the change adds takes an id from here up.
    pub next_id: u32,
}

/// What [`apply_section_change_flagged`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SectionApplied {
    /// The sections changed: the host writes them.
    pub changed: bool,
    /// Part of the change was ignored because a section it is about was
    /// edited here and not yet accepted (`dirty`, or a job queued for it): the
    /// host asks for one sync, which runs once the queue is empty, so the
    /// change is not lost.
    pub refetch: bool,
}

/// Where a new section the provider put above `before` (`None`: last) goes
/// in the local list: directly above that linked section, else after the last
/// linked one, so unlinked sections keep their place.
fn position_before(sections: &[CustomSection], before: Option<&domain::RemoteSectionId>) -> usize {
    before
        .and_then(|b| {
            sections
                .iter()
                .position(|s| s.remote.as_deref() == Some(b.0.as_str()))
        })
        .unwrap_or_else(|| {
            sections
                .iter()
                .rposition(|s| s.remote.is_some())
                .map_or(sections.len(), |i| i + 1)
        })
}

/// Moves the linked section at `at` directly above the linked section
/// `before` (last for `None`), ordering only against the other linked
/// sections: unlinked ones keep their slots. False when it is already there.
fn place_among_linked(
    sections: &mut [CustomSection],
    at: usize,
    before: Option<&domain::RemoteSectionId>,
) -> bool {
    let slots: Vec<usize> = (0..sections.len())
        .filter(|&i| sections[i].remote.is_some())
        .collect();
    let Some(me) = slots.iter().position(|&i| i == at) else {
        return false;
    };
    let mut linked: Vec<CustomSection> = slots.iter().map(|&i| sections[i].clone()).collect();
    let target = match before {
        Some(b) => match linked
            .iter()
            .position(|s| s.remote.as_deref() == Some(b.0.as_str()))
        {
            Some(t) => Some(t),
            None => return false,
        },
        None => None,
    };
    // Already right above it (or last).
    if target.is_some_and(|t| t == me || t == me + 1)
        || (target.is_none() && me + 1 == linked.len())
    {
        return false;
    }
    let s = linked.remove(me);
    let to = target.map_or(linked.len(), |t| if t > me { t - 1 } else { t });
    linked.insert(to, s);
    for (slot, s) in slots.into_iter().zip(linked) {
        sections[slot] = s;
    }
    true
}

/// Applies one live change from the provider to the local sections, through
/// the `remote` link. False when nothing changed (an echo of our own edit, an
/// unknown section), so the host writes nothing. A section edited here and
/// not yet accepted (`dirty`) ignores the provider's upserts and conversation
/// changes: what is pending here wins and the next sync reconciles; only the
/// provider's delete still applies (as in the merge). An upsert of an unknown
/// section adds it, or links the unlinked local one of the same name; one
/// named like a create in flight (`ctx`) adds nothing, the create's answer
/// links the section; an upsert of a section deleted here is ignored. Order
/// is kept relative to the linked sections only.
pub fn apply_section_change_with(
    sections: &mut Vec<CustomSection>,
    change: &SectionChange,
    ctx: ChangeContext<'_>,
) -> bool {
    apply_section_change_flagged(sections, change, ctx).changed
}

/// [`apply_section_change_with`] that also says whether a change was ignored
/// for a section edited here ([`SectionApplied::refetch`]).
pub fn apply_section_change_flagged(
    sections: &mut Vec<CustomSection>,
    change: &SectionChange,
    ctx: ChangeContext<'_>,
) -> SectionApplied {
    let linked = |sections: &[CustomSection], id: &domain::RemoteSectionId| {
        sections
            .iter()
            .position(|s| s.remote.as_deref() == Some(id.0.as_str()))
    };
    let done = |changed| SectionApplied {
        changed,
        refetch: false,
    };
    let ignored = SectionApplied {
        changed: false,
        refetch: true,
    };
    match change {
        SectionChange::Upserted { id, name, before } => {
            if ctx.deleted.contains(&id.0) {
                return done(false);
            }
            let Some(name) = clean_name(name) else {
                return done(false);
            };
            let mut changed = false;
            let mut adopted = false;
            let at = match linked(sections, id) {
                Some(i) if sections[i].dirty => return ignored,
                Some(i) => i,
                None => {
                    if ctx.pending_creates.iter().any(|n| same_name(n, &name)) {
                        return done(false);
                    }
                    let adopt = sections
                        .iter()
                        .position(|s| s.remote.is_none() && same_name(&s.name, &name));
                    match adopt {
                        Some(i) => {
                            // The provider's section is the one now: what it
                            // holds comes with the refetch, as at a merge.
                            sections[i].remote = Some(id.0.clone());
                            sections[i].dirty = false;
                            changed = true;
                            adopted = true;
                            i
                        }
                        None => {
                            let at = position_before(sections, before.as_ref());
                            let new = CustomSection {
                                id: fresh_id(sections, ctx.next_id),
                                name,
                                conversations: Vec::new(),
                                remote: Some(id.0.clone()),
                                dirty: false,
                                edit_gen: 0,
                            };
                            sections.insert(at, new);
                            return done(true);
                        }
                    }
                }
            };
            if sections[at].name != name {
                sections[at].name = name;
                changed = true;
            }
            changed |= place_among_linked(sections, at, before.as_ref());
            SectionApplied {
                changed,
                refetch: adopted,
            }
        }
        SectionChange::Deleted { id } => match linked(sections, id) {
            Some(i) => {
                sections.remove(i);
                done(true)
            }
            None => done(false),
        },
        SectionChange::ConversationsAdded { id, conversations } => {
            let Some(i) = linked(sections, id) else {
                return done(false);
            };
            if sections[i].dirty {
                return ignored;
            }
            let mut changed = false;
            let mut refetch = false;
            for c in conversations {
                let c = c.0.to_string();
                // What a section edited here holds stays there; the sync
                // that follows reconciles it with the provider.
                if sections
                    .iter()
                    .enumerate()
                    .any(|(j, s)| j != i && s.dirty && s.conversations.contains(&c))
                {
                    refetch = true;
                    continue;
                }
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
            SectionApplied { changed, refetch }
        }
        SectionChange::ConversationsRemoved { id, conversations } => {
            let Some(i) = linked(sections, id) else {
                return done(false);
            };
            if sections[i].dirty {
                return ignored;
            }
            let n = sections[i].conversations.len();
            sections[i]
                .conversations
                .retain(|x| !conversations.iter().any(|c| *c.0 == **x));
            done(sections[i].conversations.len() != n)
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

/// One queued provider call, naming local sections: the provider's ids are
/// looked up when it runs ([`resolve_job`]), so an edit made while a create is
/// still in flight is sent once the create has linked its section.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionJob {
    Create {
        local: u32,
    },
    Rename {
        local: u32,
    },
    Move {
        local: u32,
    },
    /// The section is gone locally, so its provider id travels with the job.
    Delete {
        remote: String,
    },
    MoveConversation {
        conversation: String,
        from: Option<u32>,
        to: Option<u32>,
    },
}

impl SectionJob {
    /// The local sections the job is about.
    pub fn locals(&self) -> Vec<u32> {
        match self {
            SectionJob::Create { local }
            | SectionJob::Rename { local }
            | SectionJob::Move { local } => vec![*local],
            SectionJob::Delete { .. } => Vec::new(),
            SectionJob::MoveConversation { from, to, .. } => {
                from.iter().chain(to.iter()).copied().collect()
            }
        }
    }

    /// Whether the job is about local section `local`.
    pub fn touches(&self, local: u32) -> bool {
        match self {
            SectionJob::Create { local: l }
            | SectionJob::Rename { local: l }
            | SectionJob::Move { local: l } => *l == local,
            SectionJob::Delete { .. } => false,
            SectionJob::MoveConversation { from, to, .. } => {
                *from == Some(local) || *to == Some(local)
            }
        }
    }
}

/// The jobs that mirror `op`, which turned `before` into `after` (as
/// [`apply_section_op`] left them).
pub fn section_jobs(
    before: &[CustomSection],
    after: &[CustomSection],
    op: &SectionOp,
) -> Vec<SectionJob> {
    match op {
        SectionOp::Create { .. } => after
            .last()
            .filter(|_| after.len() > before.len())
            .map(|s| SectionJob::Create { local: s.id })
            .into_iter()
            .collect(),
        SectionOp::Rename { id, .. } => after
            .iter()
            .any(|s| s.id == *id)
            .then_some(SectionJob::Rename { local: *id })
            .into_iter()
            .collect(),
        SectionOp::Delete { id } => before
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| s.remote.clone())
            .map(|remote| SectionJob::Delete { remote })
            .into_iter()
            .collect(),
        SectionOp::Reorder { id, .. } => after
            .iter()
            .any(|s| s.id == *id)
            .then_some(SectionJob::Move { local: *id })
            .into_iter()
            .collect(),
        SectionOp::MoveConversation { conversation, to } => {
            let from = section_of(before, conversation);
            if from.is_none() && to.is_none() {
                return Vec::new();
            }
            vec![SectionJob::MoveConversation {
                conversation: conversation.clone(),
                from,
                to: *to,
            }]
        }
    }
}

/// The provider call for `job` as `sections` stand now; `None` when there is
/// nothing to send (the section is gone, or not linked: it is created, or
/// pushed on the next connect).
pub fn resolve_job(sections: &[CustomSection], job: &SectionJob) -> Option<RemoteCall> {
    let by_local = |local: u32| sections.iter().position(|s| s.id == local);
    let remote_of = |local: Option<u32>| {
        local
            .and_then(by_local)
            .and_then(|i| sections[i].remote.clone())
    };
    match job {
        SectionJob::Create { local } => {
            let s = sections.iter().find(|s| s.id == *local)?;
            s.remote.is_none().then(|| RemoteCall::Create {
                local: *local,
                name: s.name.clone(),
                before: None,
            })
        }
        SectionJob::Rename { local } => {
            let s = sections.iter().find(|s| s.id == *local)?;
            Some(RemoteCall::Rename {
                id: s.remote.clone()?,
                name: s.name.clone(),
            })
        }
        SectionJob::Move { local } => {
            let i = by_local(*local)?;
            Some(RemoteCall::Move {
                id: sections[i].remote.clone()?,
                before: next_linked(sections, i + 1),
            })
        }
        SectionJob::Delete { remote } => Some(RemoteCall::Delete { id: remote.clone() }),
        SectionJob::MoveConversation {
            conversation,
            from,
            to,
        } => {
            let (from, to) = (remote_of(*from), remote_of(*to));
            if from.is_none() && to.is_none() {
                return None;
            }
            Some(RemoteCall::MoveConversation {
                conversation: conversation.clone(),
                from,
                to,
            })
        }
    }
}

/// Marks the sections `op` edited, linked or not, as `dirty` and counts the
/// edit in their `edit_gen`: a send that started before this edit cannot
/// clear the mark (see `CustomSection::edit_gen`), and a failure never does.
pub fn mark_dirty(before: &[CustomSection], after: &mut [CustomSection], op: &SectionOp) {
    let touched: Vec<u32> = match op {
        SectionOp::Rename { id, .. } | SectionOp::Reorder { id, .. } => vec![*id],
        SectionOp::MoveConversation { conversation, to } => before
            .iter()
            .filter(|s| s.conversations.contains(conversation))
            .map(|s| s.id)
            .chain(*to)
            .collect(),
        SectionOp::Create { .. } => after
            .iter()
            .map(|s| s.id)
            .filter(|id| !before.iter().any(|b| b.id == *id))
            .collect(),
        SectionOp::Delete { .. } => Vec::new(),
    };
    for s in after.iter_mut().filter(|s| touched.contains(&s.id)) {
        s.dirty = true;
        s.edit_gen = s.edit_gen.wrapping_add(1);
    }
}

/// The provider id of the linked section `op` deletes: the id to keep until
/// the provider accepted the delete.
pub fn deleted_remote(before: &[CustomSection], op: &SectionOp) -> Option<String> {
    match op {
        SectionOp::Delete { id } => before
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| s.remote.clone()),
        _ => None,
    }
}

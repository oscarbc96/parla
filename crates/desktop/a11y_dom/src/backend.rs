//! Running [`Op`]s against a page. The browser applier and the host tests'
//! fake page both implement [`Backend`]; [`Table`] is the id bookkeeping they
//! share.

use std::collections::HashMap;

use crate::mirror::Op;
use crate::view::{Id, Rect, Tag};

/// A page the operations run against.
pub trait Backend {
    fn root(&mut self, id: Id);
    /// See [`Op::Create`].
    fn create(&mut self, id: Id, tag: Tag);
    fn role(&mut self, id: Id, role: Option<&'static str>);
    fn attr(&mut self, id: Id, name: &'static str, value: Option<&str>);
    fn text(&mut self, id: Id, text: Option<&str>);
    /// `None`: the node lost its bounds, so it goes back to the flow.
    fn rect(&mut self, id: Id, rect: Option<Rect>);
    fn children(&mut self, id: Id, children: &[Id]);
    fn remove(&mut self, id: Id);
    fn announce(&mut self, assertive: bool, text: &str);
    /// Gives DOM focus to the element of `id`, or to the hidden text input.
    /// `false`: there is no element to focus (the hidden text input has focus
    /// instead).
    fn focus(&mut self, id: Option<Id>) -> bool;
    /// Names the hidden text input (see [`Op::SetInput`]). `extra` is what
    /// else it says; the attributes of [`INPUT_ATTRS`] not in it are cleared.
    fn input(
        &mut self,
        name: &str,
        placeholder: Option<&str>,
        multiline: bool,
        extra: &[(&'static str, String)],
    );
    /// Blurs the hidden text input and focuses it again.
    fn refocus(&mut self);
}

/// Runs `ops` in order. Returns the control the page could not focus, if any.
pub fn apply<B: Backend + ?Sized>(ops: &[Op], backend: &mut B) -> Option<Id> {
    let mut failed = None;
    for op in ops {
        match op {
            Op::SetRoot { id } => backend.root(*id),
            Op::Create { id, tag } => backend.create(*id, *tag),
            Op::SetRole { id, role } => backend.role(*id, *role),
            Op::SetAttr { id, name, value } => backend.attr(*id, name, value.as_deref()),
            Op::SetText { id, text } => backend.text(*id, text.as_deref()),
            Op::SetRect { id, rect } => backend.rect(*id, *rect),
            Op::SetChildren { id, children } => backend.children(*id, children),
            Op::Remove { id } => backend.remove(*id),
            Op::Announce { assertive, text } => backend.announce(*assertive, text),
            Op::Focus { id } => {
                if !backend.focus(*id) {
                    failed = *id;
                }
            }
            Op::SetInput {
                name,
                placeholder,
                multiline,
                extra,
            } => backend.input(name, placeholder.as_deref(), *multiline, extra),
            Op::Refocus => backend.refocus(),
        }
    }
    failed
}

struct Entry<T> {
    item: T,
    parent: Option<Id>,
    children: Vec<Id>,
}

/// The page's elements by id, with the tree shape, so a removed subtree can be
/// forgotten from its root alone.
pub struct Table<T> {
    entries: HashMap<Id, Entry<T>>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<T> Table<T> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores `item` under `id`, returning the element it replaces. The
    /// children of the replaced entry carry over.
    pub fn insert(&mut self, id: Id, item: T) -> Option<T> {
        let (parent, children) = match self.entries.get(&id) {
            Some(e) => (e.parent, e.children.clone()),
            None => (None, Vec::new()),
        };
        self.entries
            .insert(
                id,
                Entry {
                    item,
                    parent,
                    children,
                },
            )
            .map(|e| e.item)
    }

    pub fn get(&self, id: Id) -> Option<&T> {
        self.entries.get(&id).map(|e| &e.item)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The children last set for `id`.
    pub fn children_of(&self, id: Id) -> &[Id] {
        self.entries.get(&id).map_or(&[], |e| e.children.as_slice())
    }

    /// Records `children` under `id`; returns the old children that are no
    /// longer under it.
    pub fn set_children(&mut self, id: Id, children: &[Id]) -> Vec<Id> {
        let old = match self.entries.get_mut(&id) {
            Some(e) => std::mem::replace(&mut e.children, children.to_vec()),
            None => return Vec::new(),
        };
        for c in children {
            if let Some(e) = self.entries.get_mut(c) {
                e.parent = Some(id);
            }
        }
        old.into_iter().filter(|c| !children.contains(c)).collect()
    }

    /// Forgets `id` and everything still under it; returns their elements.
    pub fn remove_subtree(&mut self, id: Id) -> Vec<T> {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(next) = stack.pop() {
            let Some(e) = self.entries.remove(&next) else {
                continue;
            };
            // A child moved elsewhere is no longer this node's.
            for c in &e.children {
                if self
                    .entries
                    .get(c)
                    .is_some_and(|ce| ce.parent == Some(next))
                {
                    stack.push(*c);
                }
            }
            out.push(e.item);
        }
        out
    }
}

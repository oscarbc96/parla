//! The diff core: each AccessKit [`TreeUpdate`] in, a list of DOM [`Op`]s out.
//!
//! GPUI sends the whole tree every active frame, so the core keeps the
//! previous nodes and compares them with `==`. A frame where nothing changed
//! yields no operations; a changed frame yields operations proportional to
//! what changed (a scrolled list: the rows entering and leaving, plus one
//! position write per visible row). No timers: it runs inside the frame that
//! produced the update.

use std::collections::{HashMap, HashSet};
use std::fmt;

use accesskit::{Node, TreeUpdate};

use crate::view::{self, Announce, Context, Id, Rect, Tag, View};

/// One DOM operation, in the order the applier must run them.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// The element of `id` is the mirror root.
    SetRoot {
        id: Id,
    },
    /// Makes the element. On an id that already has one (its tag changed) the
    /// new element takes the old one's place and children.
    Create {
        id: Id,
        tag: Tag,
    },
    SetRole {
        id: Id,
        role: Option<&'static str>,
    },
    /// Sets an attribute; `None` removes it.
    SetAttr {
        id: Id,
        name: &'static str,
        value: Option<String>,
    },
    /// Replaces the element's own text; `None` clears it.
    SetText {
        id: Id,
        text: Option<String>,
    },
    /// Positions the element relative to its parent.
    SetRect {
        id: Id,
        rect: Option<Rect>,
    },
    /// The element's children, in order. Elements not listed are detached.
    SetChildren {
        id: Id,
        children: Vec<Id>,
    },
    /// The element and the subtree under it are gone.
    Remove {
        id: Id,
    },
    /// Say `text` in the polite or assertive live region.
    Announce {
        assertive: bool,
        text: String,
    },
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Op::SetRoot { id } => write!(f, "root {id}"),
            Op::Create { id, tag } => write!(f, "create {id} {}", tag.name()),
            Op::SetRole { id, role: Some(r) } => write!(f, "role {id} {r}"),
            Op::SetRole { id, role: None } => write!(f, "role {id} -"),
            Op::SetAttr {
                id,
                name,
                value: Some(v),
            } => write!(f, "attr {id} {name}={v:?}"),
            Op::SetAttr {
                id,
                name,
                value: None,
            } => write!(f, "unattr {id} {name}"),
            Op::SetText { id, text: Some(t) } => write!(f, "text {id} {t:?}"),
            Op::SetText { id, text: None } => write!(f, "text {id} -"),
            Op::SetRect {
                id,
                rect: Some(rect),
            } => {
                write!(f, "rect {id} {} {} {} {}", rect.x, rect.y, rect.w, rect.h)
            }
            Op::SetRect { id, rect: None } => write!(f, "rect {id} -"),
            Op::SetChildren { id, children } => {
                let list: Vec<String> = children.iter().map(u64::to_string).collect();
                write!(f, "children {id} [{}]", list.join(" "))
            }
            Op::Remove { id } => write!(f, "remove {id}"),
            Op::Announce { assertive, text } => {
                let how = if *assertive { "assertive" } else { "polite" };
                write!(f, "announce {how} {text:?}")
            }
        }
    }
}

/// The previous tree and what is on the page for it.
#[derive(Default)]
pub struct Mirror {
    nodes: HashMap<Id, Node>,
    root: Option<Id>,
    views: HashMap<Id, View>,
    scale: f64,
}

impl Mirror {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the next tree and says what changes on the page. `scale` is the
    /// window's device pixels per CSS pixel.
    pub fn update(&mut self, update: TreeUpdate, scale: f64) -> Vec<Op> {
        let mut changed = (scale - self.scale).abs() > f64::EPSILON;
        for (id, node) in update.nodes {
            if self.nodes.get(&id.0) != Some(&node) {
                self.nodes.insert(id.0, node);
                changed = true;
            }
        }
        if let Some(tree) = update.tree
            && self.root != Some(tree.root.0)
        {
            self.root = Some(tree.root.0);
            changed = true;
        }
        if !changed {
            return Vec::new();
        }
        self.scale = scale;
        let Some(root) = self.root else {
            return Vec::new();
        };

        let (order, new_views) = self.build_views(root);
        // What the tree does not reach is gone from the store too.
        self.nodes.retain(|id, _| new_views.contains_key(id));

        let first = self.views.is_empty();
        let mut ops = Vec::new();
        // Text that is set goes after the child lists: writing a child list
        // drops a text node, and writing text drops the children. Text that is
        // cleared stays in the first pass, before the child lists.
        let mut texts = Vec::new();
        for id in &order {
            let new = &new_views[id];
            match self.views.get(id).filter(|old| old.tag == new.tag) {
                None => {
                    ops.push(Op::Create {
                        id: *id,
                        tag: new.tag,
                    });
                    if new.role.is_some() {
                        ops.push(Op::SetRole {
                            id: *id,
                            role: new.role,
                        });
                    }
                    for (name, value) in &new.attrs {
                        ops.push(Op::SetAttr {
                            id: *id,
                            name,
                            value: Some(value.clone()),
                        });
                    }
                    if new.text.is_some() {
                        texts.push(Op::SetText {
                            id: *id,
                            text: new.text.clone(),
                        });
                    }
                    if let Some(rect) = new.rect {
                        ops.push(Op::SetRect {
                            id: *id,
                            rect: Some(rect),
                        });
                    }
                }
                Some(old) => diff_props(*id, old, new, &mut ops, &mut texts),
            }
        }
        if !self.views.contains_key(&root) {
            ops.push(Op::SetRoot { id: root });
        }
        for id in &order {
            let new = &new_views[id];
            let old_children = self.views.get(id).map(|v| v.children.as_slice());
            if old_children.unwrap_or(&[]) != new.children.as_slice() {
                ops.push(Op::SetChildren {
                    id: *id,
                    children: new.children.clone(),
                });
            }
        }
        ops.extend(texts);
        self.removals(&new_views, &mut ops);
        if !first {
            for id in &order {
                let new = &new_views[id];
                let Some(Announce { assertive, text }) = &new.announce else {
                    continue;
                };
                let same = self
                    .views
                    .get(id)
                    .and_then(|v| v.announce.as_ref())
                    .is_some_and(|a| a.text == *text && a.assertive == *assertive);
                if !same {
                    ops.push(Op::Announce {
                        assertive: *assertive,
                        text: text.clone(),
                    });
                }
            }
        }
        self.views = new_views;
        ops
    }

    /// Roots of the removed subtrees: gone from the tree, and not under another
    /// removed node.
    fn removals(&self, new_views: &HashMap<Id, View>, ops: &mut Vec<Op>) {
        let removed: Vec<Id> = self
            .views
            .keys()
            .copied()
            .filter(|id| !new_views.contains_key(id))
            .collect();
        let covered: HashSet<Id> = removed
            .iter()
            .flat_map(|id| self.views[id].children.iter().copied())
            .collect();
        let mut roots: Vec<Id> = removed
            .into_iter()
            .filter(|id| !covered.contains(id))
            .collect();
        roots.sort_unstable();
        ops.extend(roots.into_iter().map(|id| Op::Remove { id }));
    }

    /// The views of every node the root reaches, parents before children. A
    /// node listed by two parents belongs to the one the walk (depth first, in
    /// child order) reaches first; the other drops it.
    fn build_views(&self, root: Id) -> (Vec<Id>, HashMap<Id, View>) {
        let raw = |id: Id| -> Vec<Id> {
            self.nodes.get(&id).map_or_else(Vec::new, |node| {
                node.children()
                    .iter()
                    .map(|c| view::id_of(*c))
                    .filter(|c| self.nodes.contains_key(c))
                    .collect()
            })
        };
        let mut order = Vec::new();
        let mut owner: HashMap<Id, Option<Id>> = HashMap::new();
        let mut stack = vec![(root, None)];
        while let Some((id, parent)) = stack.pop() {
            if owner.contains_key(&id) || !self.nodes.contains_key(&id) {
                continue;
            }
            owner.insert(id, parent);
            order.push(id);
            for c in raw(id).into_iter().rev() {
                stack.push((c, Some(id)));
            }
        }
        let mut views = HashMap::new();
        let mut ctxs = HashMap::new();
        ctxs.insert(
            root,
            Context {
                parent_role: None,
                origin: (0, 0),
                scale: self.scale,
            },
        );
        for id in &order {
            let mut seen = HashSet::new();
            let children: Vec<Id> = raw(*id)
                .into_iter()
                .filter(|c| owner.get(c) == Some(&Some(*id)) && seen.insert(*c))
                .collect();
            let ctx = ctxs[id];
            let (v, child_ctx) =
                view::build(&self.nodes, *id, &self.nodes[id], children.clone(), &ctx);
            for c in children {
                ctxs.insert(c, child_ctx);
            }
            views.insert(*id, v);
        }
        (order, views)
    }
}

fn diff_props(id: Id, old: &View, new: &View, ops: &mut Vec<Op>, texts: &mut Vec<Op>) {
    if old.role != new.role {
        ops.push(Op::SetRole { id, role: new.role });
    }
    for (name, value) in &new.attrs {
        if !old.attrs.iter().any(|(n, v)| n == name && v == value) {
            ops.push(Op::SetAttr {
                id,
                name,
                value: Some(value.clone()),
            });
        }
    }
    for (name, _) in &old.attrs {
        if !new.attrs.iter().any(|(n, _)| n == name) {
            ops.push(Op::SetAttr {
                id,
                name,
                value: None,
            });
        }
    }
    if old.text != new.text {
        let op = Op::SetText {
            id,
            text: new.text.clone(),
        };
        if new.text.is_some() {
            texts.push(op);
        } else {
            ops.push(op);
        }
    }
    if old.rect != new.rect {
        ops.push(Op::SetRect { id, rect: new.rect });
    }
}

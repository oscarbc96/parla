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

use crate::roles;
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
    /// Gives DOM focus to the element of `id` (the tree's focus moved to a
    /// control), or back to the hidden text input with `None` (the tree's
    /// focus is on a text field, or on nothing a screen reader can land on).
    Focus {
        id: Option<Id>,
    },
    /// Names the hidden text input: the focused text field's label, else its
    /// placeholder, else (a name is always there) the window title. An empty
    /// `name` means the window has no title; the page uses its own.
    SetInput {
        name: String,
        placeholder: Option<String>,
        multiline: bool,
        /// What else the focused field says about itself, by attribute name
        /// (`role` for a search box or combobox, `aria-expanded`, ...). The
        /// names in [`INPUT_ATTRS`] that are not here are cleared.
        extra: Vec<(&'static str, String)>,
    },
    /// Hands DOM focus to the hidden text input again (blur, then focus): the
    /// tree's focus moved to another text field, and a screen reader only
    /// reads the new name when focus lands on the input anew.
    Refocus,
}

/// The attributes the hidden text input takes from the focused field (the
/// `extra` of [`Op::SetInput`]); every other one is cleared.
pub const INPUT_ATTRS: [&str; 6] = [
    "role",
    "aria-expanded",
    "aria-description",
    "aria-required",
    "aria-invalid",
    "aria-readonly",
];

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
            Op::Focus { id: Some(id) } => write!(f, "focus {id}"),
            Op::Focus { id: None } => write!(f, "focus -"),
            Op::SetInput {
                name,
                placeholder,
                multiline,
                extra,
            } => {
                let how = if *multiline { "multi" } else { "single" };
                match placeholder {
                    Some(p) => write!(f, "input {name:?} {p:?} {how}")?,
                    None => write!(f, "input {name:?} - {how}")?,
                }
                for (n, v) in extra {
                    write!(f, " {n}={v:?}")?;
                }
                Ok(())
            }
            Op::Refocus => write!(f, "refocus"),
        }
    }
}

/// Where the tree's keyboard focus is, as far as the page cares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Focus {
    /// On the window or on a node a screen reader cannot land on.
    #[default]
    Nowhere,
    /// On a control that has a mirror element to hold DOM focus.
    Control(Id),
    /// On a text field: DOM focus stays on the hidden text input.
    Text(Id),
}

/// What the hidden text input is called.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Input {
    name: String,
    placeholder: Option<String>,
    multiline: bool,
    extra: Vec<(&'static str, String)>,
}

/// The previous tree and what is on the page for it.
#[derive(Default)]
pub struct Mirror {
    nodes: HashMap<Id, Node>,
    root: Option<Id>,
    views: HashMap<Id, View>,
    scale: f64,
    /// The node the tree focuses.
    focus_node: Option<Id>,
    focus: Focus,
    input: Option<Input>,
    /// The page's focus is not where `focus` says: compute it again even if
    /// the tree did not change.
    resync: bool,
    /// A control the page could not focus (its element is missing); skipped
    /// until the tree changes.
    blocked: Option<Id>,
}

impl Mirror {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the next tree and says what changes on the page. `scale` is the
    /// window's device pixels per CSS pixel.
    pub fn update(&mut self, update: TreeUpdate, scale: f64) -> Vec<Op> {
        let mut changed = (scale - self.scale).abs() > f64::EPSILON;
        changed |= std::mem::take(&mut self.resync);
        if self.focus_node != Some(update.focus.0) {
            self.focus_node = Some(update.focus.0);
            self.blocked = None;
            changed = true;
        }
        for (id, node) in update.nodes {
            if self.nodes.get(&id.0) != Some(&node) {
                self.nodes.insert(id.0, node);
                self.blocked = None;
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

        let (order, mut new_views) = self.build_views(root);
        let (focus, input) = self.focus_state(root, &mut new_views);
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
        if self.input.as_ref() != Some(&input) {
            ops.push(Op::SetInput {
                name: input.name.clone(),
                placeholder: input.placeholder.clone(),
                multiline: input.multiline,
                extra: input.extra.clone(),
            });
            self.input = Some(input);
        }
        if focus != self.focus {
            match (self.focus, focus) {
                // The hidden input has DOM focus already.
                (Focus::Text(_), Focus::Nowhere) => {}
                // Another field: focus the input anew so it is read again.
                (Focus::Text(_), Focus::Text(_)) => ops.push(Op::Refocus),
                (_, Focus::Control(id)) => ops.push(Op::Focus { id: Some(id) }),
                (_, _) => ops.push(Op::Focus { id: None }),
            }
            self.focus = focus;
        }
        self.views = new_views;
        ops
    }

    /// Whether `id` is a field whose text is typed in the hidden text input
    /// (a combobox that is not editable is a control, not a field).
    pub fn is_text_field(&self, id: Id) -> bool {
        match (self.views.get(&id), self.nodes.get(&id)) {
            (Some(view), Some(node)) => is_field(view, node),
            _ => false,
        }
    }

    /// DOM focus left the mirror by a move the page did not make (a pointer
    /// press on the canvas): the next frame sets it again.
    pub fn focus_lost(&mut self) {
        self.focus = Focus::Nowhere;
        self.resync = true;
    }

    /// The page had no element for the control it was asked to focus (and put
    /// the focus on the text input). It is skipped until the tree changes.
    pub fn focus_failed(&mut self, id: Id) {
        if self.focus == Focus::Control(id) {
            self.focus = Focus::Nowhere;
        }
        self.blocked = Some(id);
    }

    /// Whether `target` or an ancestor is hidden.
    fn hidden_at(views: &HashMap<Id, View>, root: Id, target: Id) -> bool {
        let is_hidden = |v: &View| v.attrs.iter().any(|(n, _)| *n == "aria-hidden");
        let mut stack = vec![(root, false)];
        while let Some((id, above)) = stack.pop() {
            let Some(v) = views.get(&id) else { continue };
            let hidden = above || is_hidden(v);
            if id == target {
                return hidden;
            }
            stack.extend(v.children.iter().map(|c| (*c, hidden)));
        }
        false
    }

    /// Where the focus is and what the hidden text input is called. A focused
    /// text field hides its own mirror element (the text input speaks for it).
    fn focus_state(&self, root: Id, views: &mut HashMap<Id, View>) -> (Focus, Input) {
        let title = self
            .nodes
            .get(&root)
            .and_then(|n| n.label())
            .unwrap_or_default()
            .to_owned();
        let idle = Input {
            name: title.clone(),
            placeholder: None,
            multiline: false,
            extra: Vec::new(),
        };
        let Some(id) = self.focus_node else {
            return (Focus::Nowhere, idle);
        };
        if !views.contains_key(&id) {
            return (Focus::Nowhere, idle);
        }
        // A hidden node is not on the page for a screen reader: never focus it.
        if Self::hidden_at(views, root, id) || self.blocked == Some(id) {
            return (Focus::Nowhere, idle);
        }
        let (Some(view), Some(node)) = (views.get_mut(&id), self.nodes.get(&id)) else {
            return (Focus::Nowhere, idle);
        };
        if is_field(view, node) {
            let extra: Vec<(&'static str, String)> = view
                .role
                .filter(|r| *r != "textbox")
                .map(|r| ("role", r.to_owned()))
                .into_iter()
                .chain(
                    view.attrs
                        .iter()
                        .filter(|(n, _)| INPUT_ATTRS.contains(n))
                        .cloned(),
                )
                .collect();
            view.attrs.push(("aria-hidden", "true".to_owned()));
            view.attrs.sort_by(|a, b| a.0.cmp(b.0));
            let label = node.label().filter(|s| !s.is_empty());
            let placeholder = node.placeholder().filter(|s| !s.is_empty());
            let input = Input {
                name: label.or(placeholder).map_or(title, str::to_owned),
                placeholder: placeholder.map(str::to_owned),
                multiline: node.role() == accesskit::Role::MultilineTextInput,
                extra,
            };
            return (Focus::Text(id), input);
        }
        if node.supports_action(accesskit::Action::Focus) {
            return (Focus::Control(id), idle);
        }
        (Focus::Nowhere, idle)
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

/// A field typed in through the hidden text input.
fn is_field(view: &View, node: &Node) -> bool {
    view.role.is_some_and(roles::is_text_field) && node.role() != accesskit::Role::ComboBox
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

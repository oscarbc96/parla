//! Shared helpers: a tree builder and a fake page that runs the operations the
//! way the browser does (including moving an element out of its old parent).

use std::collections::{BTreeMap, HashMap};

use a11y_dom::{Backend, Id, Rect, Table, Tag};
use accesskit::{Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};

/// A node under construction.
pub struct N {
    id: u64,
    node: Node,
}

pub fn n(id: u64, role: Role) -> N {
    N {
        id,
        node: Node::new(role),
    }
}

impl N {
    pub fn label(mut self, s: &str) -> Self {
        self.node.set_label(s);
        self
    }
    pub fn value(mut self, s: &str) -> Self {
        self.node.set_value(s);
        self
    }
    pub fn kids(mut self, ids: &[u64]) -> Self {
        self.node
            .set_children(ids.iter().map(|i| NodeId(*i)).collect::<Vec<_>>());
        self
    }
    /// Bounds in device pixels.
    pub fn bounds(mut self, x0: f64, y0: f64, x1: f64, y1: f64) -> Self {
        self.node.set_bounds(accesskit::Rect { x0, y0, x1, y1 });
        self
    }
    pub fn with(mut self, f: impl FnOnce(&mut Node)) -> Self {
        f(&mut self.node);
        self
    }
}

/// A full tree (root `root`), as GPUI sends it every frame.
pub fn tree(root: u64, nodes: Vec<N>) -> TreeUpdate {
    TreeUpdate {
        nodes: nodes.into_iter().map(|n| (NodeId(n.id), n.node)).collect(),
        tree: Some(TreeInfo::new(NodeId(root))),
        tree_id: TreeId::ROOT,
        focus: NodeId(root),
    }
}

/// A full tree whose keyboard focus is on node `focus`.
pub fn tree_focused(root: u64, focus: u64, nodes: Vec<N>) -> TreeUpdate {
    TreeUpdate {
        focus: NodeId(focus),
        ..tree(root, nodes)
    }
}

/// What the page's hidden text input was told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Input {
    pub name: String,
    pub placeholder: Option<String>,
    pub multiline: bool,
}

/// One element of the fake page.
#[derive(Clone, Debug, Default)]
pub struct El {
    pub span: bool,
    pub role: Option<&'static str>,
    pub attrs: BTreeMap<&'static str, String>,
    pub text: Option<String>,
    pub rect: Option<Rect>,
    pub children: Vec<Id>,
    pub parent: Option<Id>,
}

/// A page that applies operations like the DOM does.
#[derive(Default)]
pub struct FakeDom {
    pub els: HashMap<Id, El>,
    table: Table<Id>,
    pub root: Option<Id>,
    pub polite: Vec<String>,
    pub assertive: Vec<String>,
    /// The mirror element with DOM focus; `None`: the text input has it.
    pub focus: Option<Id>,
    pub input: Option<Input>,
    /// What else the text input says, as `name=value`.
    pub input_extra: Vec<(&'static str, String)>,
    /// Counts of `refocus` operations.
    pub refocused: usize,
}

impl FakeDom {
    /// The attached tree as text: the shape and content, not the ids.
    pub fn render(&self) -> String {
        let mut out = String::new();
        if let Some(root) = self.root {
            self.render_el(root, 0, &mut out);
        }
        out
    }

    fn render_el(&self, id: Id, depth: usize, out: &mut String) {
        let Some(e) = self.els.get(&id) else { return };
        let attrs: Vec<String> = e.attrs.iter().map(|(k, v)| format!("{k}={v:?}")).collect();
        let rect = e
            .rect
            .map(|r| format!(" @{},{} {}x{}", r.x, r.y, r.w, r.h))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}{}[{}]{}{}{}\n",
            "  ".repeat(depth),
            if e.span { "span" } else { "div" },
            e.role.unwrap_or("-"),
            if attrs.is_empty() {
                String::new()
            } else {
                format!(" {}", attrs.join(" "))
            },
            rect,
            e.text
                .as_ref()
                .map(|t| format!(" text={t:?}"))
                .unwrap_or_default(),
        ));
        for c in &e.children {
            self.render_el(*c, depth + 1, out);
        }
    }

    /// How many elements the page remembers (a leak shows as a larger count).
    pub fn known(&self) -> usize {
        self.table.len()
    }

    fn detach(&mut self, id: Id) {
        let Some(parent) = self.els.get(&id).and_then(|e| e.parent) else {
            return;
        };
        if let Some(p) = self.els.get_mut(&parent) {
            p.children.retain(|c| *c != id);
        }
        if let Some(e) = self.els.get_mut(&id) {
            e.parent = None;
        }
    }
}

impl Backend for FakeDom {
    fn root(&mut self, id: Id) {
        self.root = Some(id);
    }

    fn create(&mut self, id: Id, tag: Tag) {
        let mut el = El {
            span: tag == Tag::Span,
            ..El::default()
        };
        if let Some(old) = self.els.get(&id) {
            el.children = old.children.clone();
            el.parent = old.parent;
        }
        self.els.insert(id, el);
        self.table.insert(id, id);
    }

    fn role(&mut self, id: Id, role: Option<&'static str>) {
        self.els.get_mut(&id).unwrap().role = role;
    }

    fn attr(&mut self, id: Id, name: &'static str, value: Option<&str>) {
        let e = self.els.get_mut(&id).unwrap();
        match value {
            Some(v) => e.attrs.insert(name, v.to_owned()),
            None => e.attrs.remove(name),
        };
    }

    fn text(&mut self, id: Id, text: Option<&str>) {
        let e = self.els.get_mut(&id).unwrap();
        e.text = text.map(str::to_owned);
        // Setting textContent (a string, null or empty) drops every child.
        for c in std::mem::take(&mut e.children) {
            self.els.get_mut(&c).unwrap().parent = None;
        }
    }

    fn rect(&mut self, id: Id, rect: Option<Rect>) {
        self.els.get_mut(&id).unwrap().rect = rect;
    }

    fn children(&mut self, id: Id, children: &[Id]) {
        let gone = self.table.set_children(id, children);
        for g in gone {
            if self.els.get(&g).and_then(|e| e.parent) == Some(id) {
                self.detach(g);
            }
        }
        for c in children {
            self.detach(*c);
            self.els.get_mut(c).unwrap().parent = Some(id);
        }
        let e = self.els.get_mut(&id).unwrap();
        e.children = children.to_vec();
        // The wanted order is the whole child list: a text node is a stray
        // and goes, even for an empty list.
        e.text = None;
    }

    fn remove(&mut self, id: Id) {
        self.detach(id);
        for gone in self.table.remove_subtree(id) {
            self.els.remove(&gone);
        }
    }

    fn focus(&mut self, id: Option<Id>) -> bool {
        if id.is_some_and(|i| !self.els.contains_key(&i)) {
            self.focus = None;
            return false;
        }
        self.focus = id;
        true
    }

    fn refocus(&mut self) {
        self.refocused += 1;
    }

    fn input(
        &mut self,
        name: &str,
        placeholder: Option<&str>,
        multiline: bool,
        extra: &[(&'static str, String)],
    ) {
        self.input_extra = extra.to_vec();
        self.input = Some(Input {
            name: name.to_owned(),
            placeholder: placeholder.map(str::to_owned),
            multiline,
        });
    }

    fn announce(&mut self, assertive: bool, text: &str) {
        let list = if assertive {
            &mut self.assertive
        } else {
            &mut self.polite
        };
        list.push(text.to_owned());
    }
}

/// The operations as one line each.
pub fn lines(ops: &[a11y_dom::Op]) -> Vec<String> {
    ops.iter().map(ToString::to_string).collect()
}

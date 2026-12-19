//! The view-tree rules of `crates/plugins/parla_client_plugin_api/wit/view.wit`, checked in
//! their order: [`validate`], the measure of rule 8 ([`measure`]) and
//! `ui.patch` ([`apply_patch`]). The guest SDK has the same logic
//! (`plugins/client/sdk-rust/src/view.rs`); both are tested against the shared
//! vectors in `crates/plugins/parla_client_plugin_api/tests/fixtures/view-trees/`.
//!
//! Rule 10 is checked here only as far as the tree alone can tell (a bundled
//! `assets/` path or an `https://` URL); whether the URL's host is granted is
//! the plugin host's check.

use std::collections::HashSet;
use std::fmt;

use crate::{
    HeaderSpec, MAX_BYTES, MAX_HEADER_ACTIONS, MAX_HEADER_MENU, MAX_IMAGE_KEY_BYTES, MAX_NODES,
    Node, NodeKind, SelectInput, TextInput, ViewTree,
};

/// Bytes every node counts (rule 8).
const NODE_BYTES: usize = 16;
/// Bytes every element of a list inside a node kind counts (rule 8).
const ELEMENT_BYTES: usize = 4;

/// Why a tree is refused. The text is `rule <n>: <why>`, naming the first
/// broken rule of `view.wit`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ViewError {
    /// A structure rule (1 to 7, 9, 10) is broken, or `ui.patch` names a
    /// node the view does not have.
    Invalid(String),
    /// A size rule (8) is broken.
    Limit(String),
}

impl ViewError {
    /// The text without the verdict.
    pub fn message(&self) -> &str {
        match self {
            Self::Invalid(why) | Self::Limit(why) => why,
        }
    }
}

impl fmt::Display for ViewError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(why) => write!(f, "invalid: {why}"),
            Self::Limit(why) => write!(f, "limit: {why}"),
        }
    }
}

impl std::error::Error for ViewError {}

fn fail(rule: u8, why: String) -> Result<(), ViewError> {
    let why = format!("rule {rule}: {why}");
    Err(if rule == 8 {
        ViewError::Limit(why)
    } else {
        ViewError::Invalid(why)
    })
}

/// The WIT name of a node kind.
pub fn kind_name(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Column => "column",
        NodeKind::Row => "row",
        NodeKind::Grid(_) => "grid",
        NodeKind::Card => "card",
        NodeKind::Divider => "divider",
        NodeKind::Spacer => "spacer",
        NodeKind::Tabs(_) => "tabs",
        NodeKind::Split(_) => "split",
        NodeKind::Heading(_) => "heading",
        NodeKind::Text(_) => "text",
        NodeKind::Label(_) => "label",
        NodeKind::Caption(_) => "caption",
        NodeKind::Code(_) => "code",
        NodeKind::Diff(_) => "diff",
        NodeKind::Table(_) => "table",
        NodeKind::List(_) => "list",
        NodeKind::Tree(_) => "tree",
        NodeKind::Stat(_) => "stat",
        NodeKind::Progress(_) => "progress",
        NodeKind::Badge(_) => "badge",
        NodeKind::Chip(_) => "chip",
        NodeKind::Avatar(_) => "avatar",
        NodeKind::Image(_) => "image",
        NodeKind::Icon(_) => "icon",
        NodeKind::Input(_) => "input",
        NodeKind::Textarea(_) => "textarea",
        NodeKind::Select(_) => "select",
        NodeKind::Checkbox(_) => "checkbox",
        NodeKind::Switch(_) => "switch",
        NodeKind::Segmented(_) => "segmented",
        NodeKind::Button(_) => "button",
        NodeKind::Form => "form",
        NodeKind::ConversationPicker(_) => "conversation-picker",
        NodeKind::UserPicker(_) => "user-picker",
        NodeKind::Callout(_) => "callout",
        NodeKind::Empty(_) => "empty",
        NodeKind::Spinner => "spinner",
        NodeKind::Skeleton => "skeleton",
    }
}

/// Rule 5: the kinds that may have children.
fn is_container(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Column
            | NodeKind::Row
            | NodeKind::Grid(_)
            | NodeKind::Card
            | NodeKind::Tabs(_)
            | NodeKind::Split(_)
            | NodeKind::Form
            | NodeKind::List(_)
    )
}

/// Rule 4: the kinds that send events and so need an id.
fn needs_id(kind: &NodeKind) -> bool {
    match kind {
        NodeKind::Input(_)
        | NodeKind::Textarea(_)
        | NodeKind::Select(_)
        | NodeKind::Checkbox(_)
        | NodeKind::Switch(_)
        | NodeKind::Segmented(_)
        | NodeKind::Button(_)
        | NodeKind::Form
        | NodeKind::ConversationPicker(_)
        | NodeKind::UserPicker(_)
        | NodeKind::Tabs(_)
        | NodeKind::Tree(_) => true,
        NodeKind::Table(t) => t.selectable || t.load_more,
        NodeKind::List(l) => l.selectable || l.load_more,
        NodeKind::Diff(d) => d.viewed.is_some(),
        NodeKind::Split(s) => s.resizable,
        _ => false,
    }
}

/// Rule 9: the accessible name an input, button or icon must have.
fn accessible_label(kind: &NodeKind) -> Option<&str> {
    Some(match kind {
        NodeKind::Input(t) | NodeKind::Textarea(t) => &t.label,
        NodeKind::Select(s) | NodeKind::Segmented(s) => &s.label,
        NodeKind::Checkbox(t) | NodeKind::Switch(t) => &t.label,
        NodeKind::ConversationPicker(p) | NodeKind::UserPicker(p) => &p.label,
        NodeKind::Button(b) => &b.label,
        NodeKind::Icon(i) => &i.label,
        _ => return None,
    })
}

/// Whether `key` names an image the plugin set with `ui.set-image`: 1 to
/// [`MAX_IMAGE_KEY_BYTES`] bytes of `[a-z0-9-]`.
pub fn valid_image_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= MAX_IMAGE_KEY_BYTES
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Rule 10 without the grant: a bundled `assets/` path with no `.` or `..`
/// segment, an `https://` URL, or `view:<key>` with a valid key.
fn image_source_ok(src: &str) -> bool {
    if let Some(key) = src.strip_prefix("view:") {
        return valid_image_key(key);
    }
    if let Some(rest) = src.strip_prefix("https://") {
        return !rest.is_empty();
    }
    match src.strip_prefix("assets/") {
        Some(path) => {
            !path.is_empty()
                && path
                    .split('/')
                    .all(|seg| !seg.is_empty() && seg != ".." && seg != ".")
        }
        None => false,
    }
}

fn opt(s: &Option<String>) -> usize {
    s.as_ref().map_or(0, String::len)
}

/// A list element: 4 bytes plus its content.
fn el(content: usize) -> usize {
    ELEMENT_BYTES + content
}

fn text_input_size(t: &TextInput) -> usize {
    t.label.len() + t.value.len() + opt(&t.placeholder)
}

fn select_size(s: &SelectInput) -> usize {
    s.label.len()
        + opt(&s.value)
        + s.options
            .iter()
            .map(|c| el(c.value.len() + c.label.len()))
            .sum::<usize>()
}

/// One node's size by rule 8: 16, the id, every string, 4 per list element.
fn node_size(n: &Node) -> usize {
    let kind = match &n.kind {
        NodeKind::Column
        | NodeKind::Row
        | NodeKind::Grid(_)
        | NodeKind::Card
        | NodeKind::Divider
        | NodeKind::Spacer
        | NodeKind::Split(_)
        | NodeKind::Form
        | NodeKind::List(_)
        | NodeKind::Spinner
        | NodeKind::Skeleton => 0,
        NodeKind::Tabs(labels) => labels.iter().map(|l| el(l.len())).sum(),
        NodeKind::Heading(s) | NodeKind::Label(s) | NodeKind::Caption(s) | NodeKind::Chip(s) => {
            s.len()
        }
        NodeKind::Text(spans) => spans.iter().map(|s| el(s.text.len() + opt(&s.link))).sum(),
        NodeKind::Code(c) => c.text.len() + opt(&c.language),
        NodeKind::Diff(d) => {
            opt(&d.title)
                + d.hunks
                    .iter()
                    .map(|h| {
                        el(h.header.len()
                            + h.lines.iter().map(|l| el(l.text.len())).sum::<usize>()
                            + h.notes
                                .iter()
                                .map(|n| el(n.author.len() + n.body.len() + n.when.len()))
                                .sum::<usize>())
                    })
                    .sum::<usize>()
        }
        NodeKind::Table(t) => {
            t.columns.iter().map(|c| el(c.len())).sum::<usize>()
                + t.rows
                    .iter()
                    .map(|r| el(r.iter().map(|c| el(c.len())).sum()))
                    .sum::<usize>()
        }
        NodeKind::Tree(t) => {
            opt(&t.filter)
                + t.entries
                    .iter()
                    .map(|e| el(e.label.len() + opt(&e.note)))
                    .sum::<usize>()
        }
        NodeKind::Stat(s) => s.label.len() + s.value.len() + opt(&s.note),
        NodeKind::Progress(p) => opt(&p.label),
        NodeKind::Badge(b) => b.text.len(),
        NodeKind::Avatar(a) => a.name.len() + opt(&a.url),
        NodeKind::Image(i) => i.src.len() + i.alt.len(),
        NodeKind::Icon(i) => i.name.len() + i.label.len(),
        NodeKind::Input(t) | NodeKind::Textarea(t) => text_input_size(t),
        NodeKind::Select(s) | NodeKind::Segmented(s) => select_size(s),
        NodeKind::Checkbox(t) | NodeKind::Switch(t) => t.label.len(),
        NodeKind::Button(b) => b.label.len(),
        NodeKind::ConversationPicker(p) | NodeKind::UserPicker(p) => p.label.len(),
        NodeKind::Callout(c) => opt(&c.title) + c.text.len(),
        NodeKind::Empty(e) => e.title.len() + opt(&e.text),
    };
    NODE_BYTES + opt(&n.id) + kind
}

/// The header's size by rule 8: every string, 4 per list element.
fn header_size(h: &HeaderSpec) -> usize {
    h.badge.as_ref().map_or(0, |b| b.text.len())
        + h.subtitle
            .iter()
            .map(|s| el(s.text.len() + opt(&s.link)))
            .sum::<usize>()
        + h.actions
            .iter()
            .map(|a| el(a.id.len() + a.label.len() + opt(&a.icon)))
            .sum::<usize>()
        + h.menu
            .iter()
            .map(|m| el(m.id.len() + m.label.len() + opt(&m.icon) + opt(&m.note)))
            .sum::<usize>()
        + opt(&h.pop_out)
}

/// A tree's size in bytes by the measure of rule 8: measured, not encoded.
pub fn measure(tree: &ViewTree) -> usize {
    tree.nodes.iter().map(node_size).sum::<usize>() + tree.header.as_ref().map_or(0, header_size)
}

/// Checks `tree` against the rules of `view.wit` in their order and reports
/// the first broken one as `rule <n>: <why>`: [`ViewError::Limit`] for rule
/// 8, [`ViewError::Invalid`] for the rest. It does not know the plugin's
/// grant, so the image host half of rule 10 is the plugin host's.
pub fn validate(tree: &ViewTree) -> Result<(), ViewError> {
    let nodes = &tree.nodes;
    // 1. Root.
    if nodes.is_empty() {
        return fail(1, "an empty tree has no root node".into());
    }
    if nodes[0].parent.is_some() {
        return fail(1, "node 0 is the root and has no parent".into());
    }
    if let Some(i) = nodes.iter().skip(1).position(|n| n.parent.is_none()) {
        return fail(
            1,
            format!("node {} has no parent; only node 0 is the root", i + 1),
        );
    }
    // 2. Order.
    for (i, n) in nodes.iter().enumerate().skip(1) {
        let p = n.parent.unwrap_or(0);
        if p as usize >= i {
            return fail(
                2,
                format!("node {i} has parent {p}; a parent must come before its child"),
            );
        }
    }
    // 3. Ids.
    let mut ids = HashSet::new();
    for n in nodes {
        if let Some(id) = &n.id
            && !ids.insert(id.as_str())
        {
            return fail(3, format!("node ids must be unique: `{id}` repeats"));
        }
    }
    if let Some(h) = &tree.header {
        for id in h
            .actions
            .iter()
            .map(|a| &a.id)
            .chain(h.menu.iter().map(|m| &m.id))
        {
            if !ids.insert(id.as_str()) {
                return fail(3, format!("node ids must be unique: `{id}` repeats"));
            }
        }
    }
    // 4. Interactive.
    for (i, n) in nodes.iter().enumerate() {
        if n.id.is_none() && needs_id(&n.kind) {
            return fail(4, format!("node {i} ({}) needs an id", kind_name(&n.kind)));
        }
    }
    // 5. Leaves.
    let mut children = vec![0usize; nodes.len()];
    for n in nodes.iter().skip(1) {
        let p = n.parent.unwrap_or(0) as usize;
        if !is_container(&nodes[p].kind) {
            return fail(
                5,
                format!(
                    "node {p} ({}) cannot have children",
                    kind_name(&nodes[p].kind)
                ),
            );
        }
        children[p] += 1;
    }
    // 6. Tabs.
    for (i, n) in nodes.iter().enumerate() {
        if let NodeKind::Tabs(labels) = &n.kind
            && (labels.is_empty()
                || (children[i] != labels.len() && children[i] != labels.len() + 1))
        {
            return fail(
                6,
                format!(
                    "tabs node {i} has {} children for {} labels (at least one label; one more child is allowed)",
                    children[i],
                    labels.len()
                ),
            );
        }
    }
    // 7. Split.
    for (i, n) in nodes.iter().enumerate() {
        if matches!(n.kind, NodeKind::Split(_)) && children[i] != 2 {
            return fail(
                7,
                format!("split node {i} has {} children, needs 2", children[i]),
            );
        }
    }
    // 8. Size.
    if nodes.len() > MAX_NODES {
        return fail(
            8,
            format!("view tree has {} nodes, over {MAX_NODES}", nodes.len()),
        );
    }
    if let Some(h) = &tree.header {
        if h.actions.len() > MAX_HEADER_ACTIONS {
            return fail(
                8,
                format!(
                    "header has {} actions, over {MAX_HEADER_ACTIONS}",
                    h.actions.len()
                ),
            );
        }
        if h.menu.len() > MAX_HEADER_MENU {
            return fail(
                8,
                format!(
                    "header has {} menu items, over {MAX_HEADER_MENU}",
                    h.menu.len()
                ),
            );
        }
    }
    let bytes = measure(tree);
    if bytes > MAX_BYTES {
        return fail(8, format!("view tree is {bytes} bytes, over {MAX_BYTES}"));
    }
    // 9. Labels.
    for (i, n) in nodes.iter().enumerate() {
        if accessible_label(&n.kind).is_some_and(|l| l.trim().is_empty()) {
            return fail(
                9,
                format!("node {i} ({}) needs a label", kind_name(&n.kind)),
            );
        }
    }
    if let Some(h) = &tree.header {
        let blank = h.actions.iter().any(|a| a.label.trim().is_empty())
            || h.menu.iter().any(|m| m.label.trim().is_empty());
        if blank {
            return fail(9, "a header action or menu item needs a label".into());
        }
    }
    // 10. Images, as far as the tree alone can tell.
    for (i, n) in nodes.iter().enumerate() {
        if let NodeKind::Image(img) = &n.kind
            && !image_source_ok(&img.src)
        {
            return fail(
                10,
                format!("node {i} image is not an assets/ path, https URL or view:<key>"),
            );
        }
    }
    Ok(())
}

/// `ui.patch`: replaces the subtree rooted at the node with id `node` by
/// `patch`, whose node 0 takes its place, then checks the whole result (so
/// ids stay unique across the view). On any error `view` is left as it was;
/// a `node` the view does not have is [`ViewError::Invalid`].
pub fn apply_patch(view: &mut ViewTree, node: &str, patch: ViewTree) -> Result<(), ViewError> {
    validate(&patch)?;
    let Some(target) = view
        .nodes
        .iter()
        .position(|n| n.id.as_deref() == Some(node))
    else {
        return Err(ViewError::Invalid(format!(
            "the view has no node with id `{node}`"
        )));
    };
    let mut patched = replace_subtree(view, target, patch);
    patched.header = view.header.clone();
    validate(&patched)?;
    *view = patched;
    Ok(())
}

/// The children of every node, in list order. Parents that do not come
/// before their child (a tree that was never validated) are ignored, so
/// this cannot loop.
fn children_of(tree: &ViewTree) -> Vec<Vec<usize>> {
    let mut children = vec![Vec::new(); tree.nodes.len()];
    for (i, n) in tree.nodes.iter().enumerate().skip(1) {
        if let Some(p) = n.parent
            && (p as usize) < i
        {
            children[p as usize].push(i);
        }
    }
    children
}

/// `tree` in document order (each parent before its children, siblings in
/// their order), appended to `out` with its root under `parent`. `swap`
/// names a node of `tree` whose subtree is replaced by another tree.
fn emit(
    tree: ViewTree,
    parent: Option<u32>,
    mut swap: Option<(usize, ViewTree)>,
    out: &mut Vec<Node>,
) {
    if tree.nodes.is_empty() {
        return;
    }
    let children = children_of(&tree);
    let mut nodes: Vec<Option<Node>> = tree.nodes.into_iter().map(Some).collect();
    // (index in `tree`, index of its parent in `out`), last in first out.
    let mut stack = vec![(0usize, parent)];
    while let Some((i, parent)) = stack.pop() {
        if swap.as_ref().is_some_and(|(target, _)| *target == i)
            && let Some((_, replacement)) = swap.take()
        {
            emit(replacement, parent, None, out);
            continue;
        }
        let Some(mut node) = nodes[i].take() else {
            continue;
        };
        node.parent = parent;
        let at = out.len() as u32;
        out.push(node);
        for &c in children[i].iter().rev() {
            stack.push((c, Some(at)));
        }
    }
}

fn replace_subtree(view: &ViewTree, target: usize, patch: ViewTree) -> ViewTree {
    let mut nodes = Vec::with_capacity(view.nodes.len() + patch.nodes.len());
    emit(view.clone(), None, Some((target, patch)), &mut nodes);
    ViewTree {
        nodes,
        header: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ButtonBlock, ButtonLook};

    fn node(id: Option<&str>, parent: Option<u32>, kind: NodeKind) -> Node {
        Node {
            id: id.map(str::to_owned),
            parent,
            kind,
        }
    }

    fn button(id: &str, parent: u32) -> Node {
        node(
            Some(id),
            Some(parent),
            NodeKind::Button(ButtonBlock {
                label: id.to_owned(),
                look: ButtonLook::Default,
                disabled: false,
            }),
        )
    }

    /// column > [card#a > [heading, button#go], caption]
    fn base() -> ViewTree {
        ViewTree {
            nodes: vec![
                node(None, None, NodeKind::Column),
                node(Some("a"), Some(0), NodeKind::Card),
                node(None, Some(1), NodeKind::Heading("Old".into())),
                button("go", 1),
                node(None, Some(0), NodeKind::Caption("after".into())),
            ],
            header: None,
        }
    }

    #[test]
    fn a_patch_replaces_the_subtree_in_place() {
        let mut view = base();
        let patch = ViewTree {
            nodes: vec![
                node(Some("a"), None, NodeKind::Row),
                node(None, Some(0), NodeKind::Heading("New".into())),
            ],
            header: None,
        };
        apply_patch(&mut view, "a", patch).unwrap();
        assert_eq!(
            view.nodes,
            vec![
                node(None, None, NodeKind::Column),
                node(Some("a"), Some(0), NodeKind::Row),
                node(None, Some(1), NodeKind::Heading("New".into())),
                node(None, Some(0), NodeKind::Caption("after".into())),
            ]
        );
    }

    #[test]
    fn a_patch_can_replace_the_root() {
        let mut view = base();
        let patch = ViewTree {
            nodes: vec![node(None, None, NodeKind::Spinner)],
            header: None,
        };
        // The root has no id here; give it one.
        view.nodes[0].id = Some("root".into());
        apply_patch(&mut view, "root", patch.clone()).unwrap();
        assert_eq!(view, patch);
    }

    #[test]
    fn a_missing_node_is_invalid_and_changes_nothing() {
        let mut view = base();
        let patch = ViewTree {
            nodes: vec![node(None, None, NodeKind::Spinner)],
            header: None,
        };
        let err = apply_patch(&mut view, "nope", patch).unwrap_err();
        assert!(matches!(err, ViewError::Invalid(_)), "{err:?}");
        assert_eq!(view, base());
    }

    #[test]
    fn a_patch_that_repeats_an_id_of_the_view_is_refused() {
        let mut view = base();
        view.nodes.push(button("other", 0));
        // Replacing `a` (which holds `go`) with a tree that reuses `other`.
        let patch = ViewTree {
            nodes: vec![node(None, None, NodeKind::Row), button("other", 0)],
            header: None,
        };
        let before = view.clone();
        let err = apply_patch(&mut view, "a", patch).unwrap_err();
        assert!(
            matches!(&err, ViewError::Invalid(why) if why.starts_with("rule 3:")),
            "{err:?}"
        );
        assert_eq!(view, before);
        // Reusing an id that lived only in the replaced subtree is fine.
        let patch = ViewTree {
            nodes: vec![node(None, None, NodeKind::Row), button("go", 0)],
            header: None,
        };
        apply_patch(&mut view, "a", patch).unwrap();
    }

    #[test]
    fn an_invalid_patch_is_refused() {
        let mut view = base();
        let err = apply_patch(&mut view, "a", ViewTree::default()).unwrap_err();
        assert!(
            matches!(&err, ViewError::Invalid(why) if why.starts_with("rule 1:")),
            "{err:?}"
        );
        assert_eq!(view, base());
    }

    #[test]
    fn a_patch_that_makes_the_view_too_big_is_refused() {
        let mut view = ViewTree {
            nodes: vec![
                node(None, None, NodeKind::Column),
                node(Some("h"), Some(0), NodeKind::Heading("x".into())),
            ],
            header: None,
        };
        let mut big = vec![node(None, None, NodeKind::Column)];
        big.extend((0..MAX_NODES).map(|_| node(None, Some(0), NodeKind::Divider)));
        let patch = ViewTree {
            nodes: big,
            header: None,
        };
        let err = apply_patch(&mut view, "h", patch).unwrap_err();
        assert!(matches!(err, ViewError::Limit(_)), "{err:?}");
    }

    #[test]
    fn a_patch_keeps_document_order_for_a_list_that_is_not_preorder() {
        // column > [row#r, caption], with the row's child listed last.
        let mut view = ViewTree {
            nodes: vec![
                node(None, None, NodeKind::Column),
                node(Some("r"), Some(0), NodeKind::Row),
                node(Some("c"), Some(0), NodeKind::Caption("c".into())),
                node(None, Some(1), NodeKind::Heading("in row".into())),
            ],
            header: None,
        };
        let patch = ViewTree {
            nodes: vec![node(Some("c"), None, NodeKind::Caption("new".into()))],
            header: None,
        };
        apply_patch(&mut view, "c", patch).unwrap();
        assert_eq!(
            view.nodes,
            vec![
                node(None, None, NodeKind::Column),
                node(Some("r"), Some(0), NodeKind::Row),
                node(None, Some(1), NodeKind::Heading("in row".into())),
                node(Some("c"), Some(0), NodeKind::Caption("new".into())),
            ]
        );
    }

    fn tabs_with(children: usize) -> ViewTree {
        let mut nodes = vec![node(
            Some("t"),
            None,
            NodeKind::Tabs(vec!["One".into(), "Two".into()]),
        )];
        nodes.extend((0..children).map(|_| node(None, Some(0), NodeKind::Card)));
        ViewTree {
            nodes,
            header: None,
        }
    }

    fn rule(tree: &ViewTree) -> String {
        validate(tree).unwrap_err().message().to_owned()
    }

    #[test]
    fn tabs_allows_trailing_child() {
        validate(&tabs_with(2)).unwrap();
        validate(&tabs_with(3)).unwrap();
        assert!(rule(&tabs_with(4)).starts_with("rule 6:"));
        assert!(rule(&tabs_with(1)).starts_with("rule 6:"));
    }

    fn with_header(header: crate::HeaderSpec) -> ViewTree {
        let mut tree = base();
        tree.header = Some(header);
        tree
    }

    fn action(id: &str) -> crate::HeaderAction {
        crate::HeaderAction {
            id: id.into(),
            label: id.into(),
            icon: None,
            look: ButtonLook::Default,
            disabled: false,
            icon_only: false,
        }
    }

    fn menu_item(id: &str) -> crate::MenuItem {
        crate::MenuItem {
            id: id.into(),
            label: id.into(),
            icon: None,
            danger: false,
            disabled: false,
            note: None,
            separator_before: false,
        }
    }

    #[test]
    fn header_ids_must_be_unique() {
        // `go` is a node id of `base()`.
        let tree = with_header(crate::HeaderSpec {
            actions: vec![action("go")],
            ..Default::default()
        });
        assert!(rule(&tree).starts_with("rule 3:"));
        let tree = with_header(crate::HeaderSpec {
            actions: vec![action("x")],
            menu: vec![menu_item("x")],
            ..Default::default()
        });
        assert!(rule(&tree).starts_with("rule 3:"));
        let tree = with_header(crate::HeaderSpec {
            actions: vec![action("x")],
            menu: vec![menu_item("y")],
            ..Default::default()
        });
        validate(&tree).unwrap();
    }

    #[test]
    fn header_limits() {
        let actions = |n: usize| crate::HeaderSpec {
            actions: (0..n).map(|i| action(&format!("a{i}"))).collect(),
            ..Default::default()
        };
        let menu = |n: usize| crate::HeaderSpec {
            menu: (0..n).map(|i| menu_item(&format!("m{i}"))).collect(),
            ..Default::default()
        };
        validate(&with_header(actions(6))).unwrap();
        validate(&with_header(menu(12))).unwrap();
        for header in [actions(7), menu(13)] {
            let err = validate(&with_header(header)).unwrap_err();
            assert!(
                matches!(&err, ViewError::Limit(why) if why.starts_with("rule 8:")),
                "{err:?}"
            );
        }
    }
}

//! One AccessKit node as the DOM element it becomes: a [`View`]. Pure data, so
//! the diff compares views and the host tests need no browser.

use std::collections::{HashMap, HashSet};

use accesskit::{Live, Node, NodeId, Orientation, Role, Toggled};

use crate::roles::{self, Mapping};

/// A node id (AccessKit's `NodeId` content).
pub type Id = u64;

/// The element kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tag {
    Div,
    Span,
}

impl Tag {
    /// The tag name.
    pub fn name(self) -> &'static str {
        match self {
            Tag::Div => "div",
            Tag::Span => "span",
        }
    }
}

/// A box in CSS pixels, relative to the parent element's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// What the live-region announcer should say about a node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Announce {
    pub assertive: bool,
    pub text: String,
}

/// The element a node becomes.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub tag: Tag,
    pub role: Option<&'static str>,
    /// ARIA attributes, sorted by name.
    pub attrs: Vec<(&'static str, String)>,
    pub text: Option<String>,
    pub rect: Option<Rect>,
    pub children: Vec<Id>,
    pub announce: Option<Announce>,
}

/// What a node inherits from its ancestors.
#[derive(Clone, Copy, Debug)]
pub struct Context {
    /// The role of the nearest ancestor that has one.
    pub parent_role: Option<&'static str>,
    /// The absolute origin (CSS px, rounded) of the parent element.
    pub origin: (i32, i32),
    /// Device pixels per CSS pixel.
    pub scale: f64,
}

fn push(attrs: &mut Vec<(&'static str, String)>, name: &'static str, value: impl Into<String>) {
    attrs.push((name, value.into()));
}

fn number(n: f64) -> String {
    format!("{n}")
}

fn nonempty(s: Option<&str>) -> Option<&str> {
    s.filter(|s| !s.is_empty())
}

/// The text a node says: its label, else value, else the text of its
/// descendants, in order.
pub fn node_text(nodes: &HashMap<Id, Node>, id: Id) -> String {
    fn walk(nodes: &HashMap<Id, Node>, id: Id, seen: &mut HashSet<Id>, out: &mut Vec<String>) {
        if !seen.insert(id) {
            return;
        }
        let Some(node) = nodes.get(&id) else { return };
        if let Some(text) = nonempty(node.label()).or(nonempty(node.value())) {
            out.push(text.to_owned());
            return;
        }
        for child in node.children() {
            walk(nodes, child.0, seen, out);
        }
    }
    let mut out = Vec::new();
    walk(nodes, id, &mut HashSet::new(), &mut out);
    out.join(" ")
}

fn rect_of(node: &Node, ctx: &Context) -> Option<(Rect, (i32, i32))> {
    let b = node.bounds()?;
    let scale = if ctx.scale > 0.0 { ctx.scale } else { 1.0 };
    let x0 = (b.x0 / scale).round() as i32;
    let y0 = (b.y0 / scale).round() as i32;
    let x1 = (b.x1 / scale).round() as i32;
    let y1 = (b.y1 / scale).round() as i32;
    let rect = Rect {
        x: x0 - ctx.origin.0,
        y: y0 - ctx.origin.1,
        w: (x1 - x0).max(0),
        h: (y1 - y0).max(0),
    };
    Some((rect, (x0, y0)))
}

/// Builds the view of `node` and the context its children inherit.
/// `children` are the child ids that exist.
pub fn build(
    nodes: &HashMap<Id, Node>,
    id: Id,
    node: &Node,
    children: Vec<Id>,
    ctx: &Context,
) -> (View, Context) {
    let mut mapping = roles::mapping(node.role());
    let mut role = match mapping {
        Mapping::Aria(r) => Some(r),
        _ => None,
    };

    // A role whose required parent is missing degrades to generic.
    if let Some(r) = role {
        let need = roles::required_parents(r);
        if !need.is_empty() && !ctx.parent_role.is_some_and(|p| need.contains(&p)) {
            role = None;
            mapping = Mapping::Generic;
        }
    }
    let label = nonempty(node.label()).or_else(|| nonempty(node.tooltip()));
    // An image without a name says nothing: hide it.
    let mut hidden = node.is_hidden();
    if role == Some("img") && label.is_none() {
        role = None;
        mapping = Mapping::Generic;
        hidden = true;
    }
    // A generic element with a name and children becomes a named group.
    if role.is_none()
        && matches!(mapping, Mapping::Generic)
        && label.is_some()
        && !children.is_empty()
    {
        role = Some("group");
        mapping = Mapping::Aria("group");
    }

    let mut attrs: Vec<(&'static str, String)> = Vec::new();
    let mut text = None;
    if roles::names_from_text(mapping) {
        if children.is_empty() {
            text = if node.role() == Role::TextRun {
                nonempty(node.value()).or(label)
            } else {
                label
            }
            .map(str::to_owned);
        }
    } else if let Some(label) = label {
        push(&mut attrs, "aria-label", label);
    }
    if let Some(r) = role {
        if let Some(d) = nonempty(node.description()) {
            push(&mut attrs, "aria-description", d);
        }
        aria_attrs(node, r, &mut attrs);
        if roles::is_text_field(r) && node.role() != Role::PasswordInput && children.is_empty() {
            text = nonempty(node.value()).map(str::to_owned);
        }
    }
    if hidden {
        push(&mut attrs, "aria-hidden", "true");
    }
    // A node GPUI can focus can hold DOM focus too, so a screen reader can
    // land on it; it stays out of the tab order (the page's keys go to GPUI).
    if node.supports_action(accesskit::Action::Focus) {
        push(&mut attrs, "tabindex", "-1");
    }
    if node.is_busy() {
        push(&mut attrs, "aria-busy", "true");
    }
    let announce = live_announce(nodes, id, node, role);
    if announce.is_some() || node.live().is_some() {
        // The announcer speaks it; the element itself stays quiet.
        push(&mut attrs, "aria-live", "off");
    }
    attrs.sort_by(|a, b| a.0.cmp(b.0));

    let (rect, origin) = match rect_of(node, ctx) {
        Some((r, o)) => (Some(r), o),
        None => (None, ctx.origin),
    };
    let tag = if matches!(mapping, Mapping::Inline) {
        Tag::Span
    } else {
        Tag::Div
    };
    let child_ctx = Context {
        parent_role: role.or(ctx.parent_role),
        origin,
        scale: ctx.scale,
    };
    (
        View {
            tag,
            role,
            attrs,
            text,
            rect,
            children,
            announce,
        },
        child_ctx,
    )
}

fn live_announce(
    nodes: &HashMap<Id, Node>,
    id: Id,
    node: &Node,
    role: Option<&'static str>,
) -> Option<Announce> {
    let assertive = match (role.and_then(roles::is_live_role), node.live()) {
        (Some(a), _) => a,
        (None, Some(Live::Assertive)) => true,
        (None, Some(Live::Polite)) => false,
        _ => return None,
    };
    let text = node_text(nodes, id);
    (!text.is_empty()).then_some(Announce { assertive, text })
}

fn aria_attrs(node: &Node, r: &'static str, attrs: &mut Vec<(&'static str, String)>) {
    if roles::takes_checked(r) {
        let v = match node.toggled() {
            Some(Toggled::True) => "true",
            Some(Toggled::Mixed) => "mixed",
            _ => "false",
        };
        push(attrs, "aria-checked", v);
    } else if r == "button"
        && let Some(t) = node.toggled()
    {
        let v = match t {
            Toggled::True => "true",
            Toggled::Mixed => "mixed",
            Toggled::False => "false",
        };
        push(attrs, "aria-pressed", v);
    }
    if roles::takes_selected(r)
        && let Some(s) = node.is_selected()
    {
        push(attrs, "aria-selected", s.to_string());
    }
    if roles::takes_expanded(r) {
        match node.is_expanded() {
            Some(e) => push(attrs, "aria-expanded", e.to_string()),
            // A combobox always states it (ARIA 1.2 requires it).
            None if r == "combobox" => push(attrs, "aria-expanded", "false"),
            None => {}
        }
    }
    if node.is_disabled() && roles::takes_disabled(r) {
        push(attrs, "aria-disabled", "true");
    }
    if r == "heading" {
        let level = node.level().unwrap_or(2).clamp(1, 6);
        push(attrs, "aria-level", level.to_string());
    } else if roles::takes_level(r)
        && let Some(l) = node.level()
    {
        push(attrs, "aria-level", l.to_string());
    }
    if roles::takes_set(r) {
        if let Some(n) = node.size_of_set() {
            push(attrs, "aria-setsize", n.to_string());
        }
        if let Some(n) = node.position_in_set() {
            push(attrs, "aria-posinset", n.to_string());
        }
    }
    if roles::takes_orientation(r)
        && let Some(o) = node.orientation()
    {
        push(
            attrs,
            "aria-orientation",
            match o {
                Orientation::Horizontal => "horizontal",
                Orientation::Vertical => "vertical",
            },
        );
    }
    if roles::takes_popup(r)
        && let Some(p) = node.has_popup()
    {
        use accesskit::HasPopup;
        push(
            attrs,
            "aria-haspopup",
            match p {
                HasPopup::Menu => "menu",
                HasPopup::Listbox => "listbox",
                HasPopup::Tree => "tree",
                HasPopup::Grid => "grid",
                HasPopup::Dialog => "dialog",
            },
        );
    }
    if roles::takes_range(r) {
        let min = node.min_numeric_value();
        let max = node.max_numeric_value();
        let now = node.numeric_value();
        if let Some(v) = min {
            push(attrs, "aria-valuemin", number(v));
        }
        if let Some(v) = max {
            push(attrs, "aria-valuemax", number(v));
        }
        match now {
            Some(v) => push(attrs, "aria-valuenow", number(v)),
            // A slider and a meter always state a value.
            None if roles::needs_value_now(r) => {
                push(attrs, "aria-valuenow", number(min.unwrap_or(0.0)));
            }
            None => {}
        }
        if let Some(t) = nonempty(node.value()) {
            push(attrs, "aria-valuetext", t);
        }
    }
    if roles::is_text_field(r) || r == "spinbutton" {
        if let Some(p) = nonempty(node.placeholder()) {
            push(attrs, "aria-placeholder", p);
        }
        if node.role() == Role::MultilineTextInput {
            push(attrs, "aria-multiline", "true");
        }
    }
    if roles::takes_readonly(r) && node.is_read_only() {
        push(attrs, "aria-readonly", "true");
    }
    if roles::takes_form_state(r) {
        if node.is_required() {
            push(attrs, "aria-required", "true");
        }
        if node.invalid().is_some() {
            push(attrs, "aria-invalid", "true");
        }
    }
    if matches!(r, "dialog" | "alertdialog") && node.is_modal() {
        push(attrs, "aria-modal", "true");
    }
}

/// The id of an AccessKit node id.
pub fn id_of(id: NodeId) -> Id {
    id.0
}

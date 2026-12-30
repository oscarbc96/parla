//! Draws a plugin's view tree (`client_plugin_view::ViewTree`) with the app's own
//! components, so plugin UI follows the theme, the density and the code font.
//!
//! The tree is plain data: a flat node list in document order where every
//! node but the first names its parent. [`render_tree`] turns it into
//! elements and reports what the user does as `ViewEvent`s. What the host
//! keeps between frames for one view (the selected tab of each `tabs` node,
//! a toggle or choice the plugin has not answered yet, the text inputs)
//! lives in a [`ViewUi`].
//!
//! The host validates trees before they get here; this module is defensive
//! all the same: an empty tree, or one whose parents are inconsistent, draws
//! nothing and never panics.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use client_plugin_view::{
    BadgeBlock, ButtonBlock, ButtonLook, CalloutBlock, CodeBlock, DiffBlock, DiffLineKind,
    DiffNote, EmptyBlock, FieldValue, IconBlock, ImageBlock, ListBlock, Node, NodeId, NodeKind,
    Picker, ProgressBlock, SelectInput, Span, SplitBlock, StatBlock, TableBlock,
    TextInput as TextField, ToggleInput, Tone, TreeBlock, ViewEvent, ViewTree,
};
use gpui::{
    AnyElement, App, AppContext as _, Div, ElementId, Entity, FocusHandle, FontStyle,
    HighlightStyle, Hsla, InteractiveText, IntoElement, Pixels, Role, SharedString, Stateful,
    StyledText, Subscription, UnderlineStyle, Window, div, prelude::*, px, relative,
};
use themes::{ActiveTheme as _, ParlaTokens, Theme, ThemeColors, metrics, parla_tokens};

use crate::controls::{self, ButtonKind, on_activate_app};
use crate::diff_rows::{DiffCell, DiffRow, split_rows, unified_rows};
use crate::icon::{Icon, IconName};
use crate::resize_handle::ResizeHandle;
use crate::rich_text::OpenUrl;
use crate::settings_controls;
use crate::spinner::Spinner;
use crate::text_input::{TextInput, TextInputEvent};
use crate::tree_filter::{clamp_pane, entry_path, visible_entries};

/// Receives what the user did in a drawn tree.
pub type OnViewEvent = Rc<dyn Fn(ViewEvent, &mut Window, &mut App)>;

/// A link preview card's "Open in code viewer".
pub type OnOpenCode = Rc<dyn Fn(&mut Window, &mut App)>;

/// Which link URLs of a plugin's view may be opened. The host builds one per
/// plugin from what that plugin was granted; a view without one opens
/// nothing, so a link span is never a way around the grant.
#[derive(Clone)]
pub struct LinkGate(Arc<dyn Fn(&str) -> bool + Send + Sync>);

impl LinkGate {
    pub fn new(allows: impl Fn(&str) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(allows))
    }

    /// Refuses every link (the default).
    pub fn deny_all() -> Self {
        Self::new(|_| false)
    }

    pub fn allows(&self, url: &str) -> bool {
        (self.0)(url)
    }
}

impl Default for LinkGate {
    fn default() -> Self {
        Self::deny_all()
    }
}

impl std::fmt::Debug for LinkGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(std::any::type_name::<Self>())
    }
}

/// Called when host-kept state of a view changed, so its owner draws again.
pub type OnUiChange = Rc<dyn Fn(&mut Window, &mut App)>;

/// A colour taken from the active theme (never a literal).
type ThemeColor = Hsla;

/// Nodes nested deeper than this are not drawn (a valid tree never is).
const MAX_DEPTH: usize = 48;

/// A text field of the view: the input and the tree value it was last given.
struct InputSlot {
    input: Entity<TextInput>,
    /// The value the tree carried when the text was last set from it.
    seen: String,
    _sub: Subscription,
}

/// The filter field of a `tree` node.
struct FilterSlot {
    input: Entity<TextInput>,
    _sub: Subscription,
}

#[derive(Default)]
struct UiState {
    /// Selected tab of each `tabs` node, by node id.
    tabs: HashMap<NodeId, usize>,
    /// A toggle or choice the user changed: the tree's value at that moment
    /// and the new one. It holds until the plugin sends another value.
    values: HashMap<NodeId, (FieldValue, FieldValue)>,
    /// The `select` whose list is open.
    open_select: Option<NodeId>,
    inputs: HashMap<NodeId, InputSlot>,
    /// The host-side filter field of each `tree` node.
    tree_filter: HashMap<NodeId, FilterSlot>,
    /// Folders the user collapsed in each `tree` node, by label path (see
    /// `tree_filter::entry_path`). Shared, so a frame borrows it for free.
    tree_collapsed: HashMap<NodeId, Rc<HashSet<String>>>,
    /// The width the user gave the side pane of each `split` node.
    pane_width: HashMap<NodeId, Pixels>,
    /// The width each `split` node was laid out in, by node index: a split
    /// stacks when its own container is narrow, not only the window.
    split_width: HashMap<usize, Pixels>,
    on_change: Option<OnUiChange>,
    on_event: Option<OnViewEvent>,
    /// The id of the view drawn: where its `view:<key>` pictures live.
    view: Option<SharedString>,
    open_url: Option<OpenUrl>,
    links: LinkGate,
    /// Opens the menu of a right-clicked link; views without one have none.
    on_link_menu: Option<crate::link_menu::OnLinkMenu>,
    /// The button the user pressed whose call has not finished: drawn busy.
    pending: Option<NodeId>,
    /// A link preview card's own focus, and its buttons' by node id, so
    /// focus survives a tree that moves or replaces the focused button.
    /// Empty for panels and windows.
    card_focus: Option<FocusHandle>,
    button_focus: Vec<(NodeId, FocusHandle)>,
    /// The busy button's accessible name, built when it turns busy.
    busy_name: Option<(String, SharedString)>,
}

/// The host-kept state of one drawn view. Cloning shares the state.
#[derive(Clone, Default)]
pub struct ViewUi(Rc<RefCell<UiState>>);

impl ViewUi {
    pub fn new() -> Self {
        Self::default()
    }

    /// The id of the view this state draws. An `image` node whose `src` is
    /// `view:<key>` shows the picture the plugin set under `key` for it.
    pub fn set_view(&self, view: &str) {
        self.0.borrow_mut().view = Some(SharedString::from(view.to_owned()));
    }

    fn view(&self) -> Option<SharedString> {
        self.0.borrow().view.clone()
    }

    /// The view drew a text field, which may hold the user's text.
    pub(crate) fn holds_input(&self) -> bool {
        !self.0.borrow().inputs.is_empty()
    }

    /// `f` runs after the state changed (a tab was picked, a list opened):
    /// the owner notifies itself there, and re-measures when it must.
    pub fn set_on_change(&self, f: impl Fn(&mut Window, &mut App) + 'static) {
        self.0.borrow_mut().on_change = Some(Rc::new(f));
    }

    /// Where a clicked link goes once the view's [`LinkGate`] and
    /// [`crate::links::open_link`] allowed it; the system browser when unset.
    pub fn set_open_url(&self, f: Option<OpenUrl>) {
        self.0.borrow_mut().open_url = f;
    }

    /// What a right click (or Shift+F10) on a link the view may open does.
    pub fn set_on_link_menu(&self, f: crate::link_menu::OnLinkMenu) {
        self.0.borrow_mut().on_link_menu = Some(f);
    }

    /// The links this view may open. Until one is set no link opens and
    /// link spans draw as plain text.
    pub fn set_link_gate(&self, gate: LinkGate) {
        self.0.borrow_mut().links = gate;
    }

    /// Marks the button `node` busy (its call is in flight), or none.
    /// Answers whether this changed what is drawn.
    pub fn set_pending(&self, node: Option<NodeId>) -> bool {
        let mut state = self.0.borrow_mut();
        if state.pending == node {
            return false;
        }
        state.pending = node;
        state.busy_name = None;
        true
    }

    /// The focus of the button `node` of a link preview card.
    fn button_focus(&self, node: &str) -> Option<FocusHandle> {
        let state = self.0.borrow();
        let found = state.button_focus.iter().find(|(id, _)| id == node);
        found.map(|(_, focus)| focus.clone())
    }

    /// Carries the focus of a link preview card's buttons over to `tree` and
    /// returns the card's. A button keeps its handle by node id, else takes
    /// the one of the button that stood at its place; when the focused one
    /// has no successor the card takes the focus.
    fn preview_focus(
        &self,
        tree: Option<&ViewTree>,
        window: &mut Window,
        cx: &mut App,
    ) -> FocusHandle {
        // No allocation while the buttons are the same: this runs per frame.
        let buttons = || {
            tree.into_iter()
                .flat_map(|t| &t.nodes)
                .filter(|n| matches!(n.kind, NodeKind::Button(_)))
                .filter_map(|n| n.id.as_ref())
        };
        let mut state = self.0.borrow_mut();
        let card = state
            .card_focus
            .get_or_insert_with(|| cx.focus_handle())
            .clone();
        if state.button_focus.iter().map(|(id, _)| id).eq(buttons()) {
            return card;
        }
        let ids: Vec<&NodeId> = buttons().collect();
        let old = std::mem::take(&mut state.button_focus);
        for (ix, id) in ids.iter().enumerate() {
            let focus = old
                .iter()
                .find(|(was, _)| was == *id)
                .or_else(|| old.get(ix).filter(|(was, _)| !ids.contains(&was)))
                .map_or_else(
                    || cx.focus_handle().tab_stop(true),
                    |(_, focus)| focus.clone(),
                );
            state.button_focus.push(((*id).clone(), focus));
        }
        let lost = old.iter().any(|(_, was)| {
            was.is_focused(window) && !state.button_focus.iter().any(|(_, f)| f == was)
        });
        drop(state);
        if lost {
            window.focus(&card, cx);
        }
        card
    }

    /// Forgets the busy button's accessible name (the language changed).
    pub fn clear_busy_name(&self) {
        self.0.borrow_mut().busy_name = None;
    }

    /// The accessible name of the busy button labelled `label`: built once
    /// per busy spell, not per frame.
    fn busy_name(&self, label: &str, l: &i18n::Localizer) -> SharedString {
        let mut state = self.0.borrow_mut();
        if let Some((cached, name)) = &state.busy_name
            && cached == label
        {
            return name.clone();
        }
        let name: SharedString = t!(l, "plugin-view-button-busy", label = label.to_owned())
            .into_owned()
            .into();
        state.busy_name = Some((label.to_owned(), name.clone()));
        name
    }

    /// The button drawn busy, if any.
    pub fn pending(&self) -> Option<NodeId> {
        self.0.borrow().pending.clone()
    }

    /// The selected tab of the `tabs` node `node` (the first by default).
    pub fn selected_tab(&self, node: &str) -> usize {
        self.0.borrow().tabs.get(node).copied().unwrap_or(0)
    }

    /// Selects a tab without telling the plugin (a host restoring a view).
    pub fn select_tab(&self, node: impl Into<NodeId>, index: usize) {
        self.0.borrow_mut().tabs.insert(node.into(), index);
    }

    /// Entries kept (for tests: the state stays bounded by the tree).
    pub fn len(&self) -> usize {
        let s = self.0.borrow();
        s.tabs.len()
            + s.values.len()
            + s.inputs.len()
            + s.tree_filter.len()
            + s.tree_collapsed.len()
            + s.pane_width.len()
            + s.split_width.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops the state of nodes `tree` no longer has.
    pub fn retain(&self, tree: &ViewTree) {
        if self.is_empty() && self.0.borrow().open_select.is_none() {
            return;
        }
        let ids: HashSet<&str> = tree.nodes.iter().filter_map(|n| n.id.as_deref()).collect();
        let mut s = self.0.borrow_mut();
        s.tabs.retain(|k, _| ids.contains(k.as_str()));
        s.values.retain(|k, _| ids.contains(k.as_str()));
        s.inputs.retain(|k, _| ids.contains(k.as_str()));
        s.tree_filter.retain(|k, _| ids.contains(k.as_str()));
        s.tree_collapsed.retain(|k, _| ids.contains(k.as_str()));
        s.pane_width.retain(|k, _| ids.contains(k.as_str()));
        s.split_width.retain(|k, _| *k < tree.nodes.len());
        if s.open_select
            .as_ref()
            .is_some_and(|k| !ids.contains(k.as_str()))
        {
            s.open_select = None;
        }
    }

    fn changed(&self, window: &mut Window, cx: &mut App) {
        let f = self.0.borrow().on_change.clone();
        if let Some(f) = f {
            f(window, cx);
        }
    }

    /// The value of a toggle or choice: the user's while the plugin still
    /// sends the value it had then, else the tree's.
    fn value(&self, node: &str, tree: &FieldValue) -> FieldValue {
        match self.0.borrow().values.get(node) {
            Some((seen, now)) if seen == tree => now.clone(),
            _ => tree.clone(),
        }
    }

    fn set_value(&self, node: &str, tree: FieldValue, now: FieldValue) {
        self.0
            .borrow_mut()
            .values
            .insert(node.to_string(), (tree, now));
    }

    fn open_select(&self) -> Option<NodeId> {
        self.0.borrow().open_select.clone()
    }

    fn set_open_select(&self, node: Option<NodeId>) {
        self.0.borrow_mut().open_select = node;
    }

    /// The input of the text field `node`, made on first use and given the
    /// tree's value whenever the plugin sends another one.
    fn input(
        &self,
        node: &str,
        field: &TextField,
        single_line: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TextInput> {
        if let Some(slot) = self.0.borrow_mut().inputs.get_mut(node) {
            let input = slot.input.clone();
            if slot.seen != field.value {
                slot.seen.clone_from(&field.value);
                let value = field.value.clone();
                input.update(cx, |i, cx| i.set_text(&value, cx));
            }
            return input;
        }
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(single_line);
            if let Some(p) = &field.placeholder {
                i.set_placeholder_str(p);
            }
            i.set_text(&field.value, cx);
            i
        });
        let (ui, id, handle) = (
            Rc::downgrade(&self.0),
            node.to_string(),
            window.window_handle(),
        );
        let sub = cx.subscribe(&input, move |input, _: &TextInputEvent, cx| {
            // A value set from the tree is not the user's change.
            if !input.read(cx).user_edit() {
                return;
            }
            let Some(on_event) = latest_on_event(&ui) else {
                return;
            };
            let event = ViewEvent::Change {
                node: id.clone(),
                value: FieldValue::Text(input.read(cx).text().to_string()),
            };
            handle
                .update(cx, |_, window, cx| on_event(event, window, cx))
                .ok();
        });
        self.0.borrow_mut().inputs.insert(
            node.to_string(),
            InputSlot {
                input: input.clone(),
                seen: field.value.clone(),
                _sub: sub,
            },
        );
        input
    }

    /// The filter field of the tree `node`, made on first use. Typing in it
    /// draws the view again; the plugin is not told.
    fn filter_input(
        &self,
        node: &str,
        placeholder: &str,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<TextInput> {
        if let Some(slot) = self.0.borrow().tree_filter.get(node) {
            return slot.input.clone();
        }
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx);
            i.set_single_line(true);
            i.set_placeholder_str(placeholder);
            i
        });
        let (ui, handle) = (Rc::downgrade(&self.0), window.window_handle());
        let sub = cx.subscribe(&input, move |_, _: &TextInputEvent, cx| {
            let Some(ui) = ui.upgrade().map(ViewUi) else {
                return;
            };
            handle
                .update(cx, |_, window, cx| ui.changed(window, cx))
                .ok();
        });
        self.0.borrow_mut().tree_filter.insert(
            node.to_string(),
            FilterSlot {
                input: input.clone(),
                _sub: sub,
            },
        );
        input
    }

    /// The folders of the tree `node` the user collapsed.
    fn collapsed(&self, node: &str) -> Rc<HashSet<String>> {
        self.0
            .borrow()
            .tree_collapsed
            .get(node)
            .cloned()
            .unwrap_or_default()
    }

    fn toggle_collapsed(&self, node: &str, path: String) {
        let mut s = self.0.borrow_mut();
        let set = Rc::make_mut(s.tree_collapsed.entry(node.to_string()).or_default());
        if !set.remove(&path) {
            set.insert(path);
        }
    }

    /// The width of the side pane of the split `node`.
    fn pane_width(&self, node: &str) -> Pixels {
        let w = self.0.borrow().pane_width.get(node).copied();
        clamp_pane(w.unwrap_or(metrics::LAYOUT_PANE_DEFAULT))
    }

    /// Notes the width the split at `ix` was laid out in; true when that
    /// changes whether it stacks.
    fn record_split_width(&self, ix: usize, width: Pixels) -> bool {
        let mut s = self.0.borrow_mut();
        let was = s.split_width.insert(ix, width);
        was.is_some_and(|w| {
            (w < metrics::LAYOUT_PANE_STACK) != (width < metrics::LAYOUT_PANE_STACK)
        })
    }

    fn set_pane_width(&self, node: &str, width: Pixels) {
        self.0
            .borrow_mut()
            .pane_width
            .insert(node.to_string(), clamp_pane(width));
    }

    fn input_text(&self, node: &str, cx: &App) -> Option<String> {
        let input = self.0.borrow().inputs.get(node)?.input.clone();
        Some(input.read(cx).text().to_string())
    }
}

fn latest_on_event(ui: &Weak<RefCell<UiState>>) -> Option<OnViewEvent> {
    ui.upgrade()?.borrow().on_event.clone()
}

/// The children of every node, or `None` when the tree is empty or a parent
/// index breaks the rules (node 0 alone has no parent; every other parent
/// comes before its child).
fn children(tree: &ViewTree) -> Option<Vec<Vec<usize>>> {
    let first = tree.nodes.first()?;
    if first.parent.is_some() {
        return None;
    }
    let mut kids = vec![Vec::new(); tree.nodes.len()];
    for (ix, node) in tree.nodes.iter().enumerate().skip(1) {
        let parent = node.parent? as usize;
        if parent >= ix {
            return None;
        }
        kids[parent].push(ix);
    }
    Some(kids)
}

/// Whether `tree` can be drawn at all (see [`render_tree`]).
pub fn is_drawable(tree: &ViewTree) -> bool {
    children(tree).is_some()
}

/// The icon a plugin names, or the generic plugin icon for a name the app
/// does not have.
pub fn icon_named(name: &str) -> IconName {
    match name {
        "pull-request" | "git-pull-request" | "git-merge" | "merge" | "branch" | "layers" => {
            IconName::Layers
        }
        "file" | "file-text" => IconName::File,
        "folder" => IconName::Folder,
        "code" => IconName::Code,
        "check" => IconName::Check,
        "check-circle" | "success" => IconName::CheckCircle,
        "alert" | "warning" | "error" | "x-circle" => IconName::Alert,
        "eye" | "review" => IconName::Eye,
        "refresh" | "running" | "sync" => IconName::Refresh,
        "copy" => IconName::Copy,
        "external" | "open" => IconName::External,
        "key" => IconName::Key,
        "panel-right" => IconName::PanelRight,
        "zap" | "actions" | "workflow" => IconName::Zap,
        "info" | "issue" => IconName::Info,
        "clock" => IconName::Clock,
        "message" | "comment" => IconName::Message,
        "link" => IconName::Link,
        "lock" => IconName::Lock,
        "globe" => IconName::Globe,
        "download" => IconName::Download,
        "search" => IconName::Search,
        "star" => IconName::Star,
        "arrow-right" => IconName::ArrowRight,
        _ => IconName::Plug,
    }
}

/// Draws `tree`. `ui` holds the view's host-kept state; `on_event` gets
/// every `ViewEvent` the user causes. A tree that is empty or malformed
/// draws nothing.
pub fn render_tree(
    tree: &ViewTree,
    ui: &ViewUi,
    on_event: OnViewEvent,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    render(tree, None, ui, on_event, window, cx)
}

/// [`render_tree`], drawing the list at node `framed` as plain rows: the frame
/// around the tree selects it.
fn render(
    tree: &ViewTree,
    framed: Option<usize>,
    ui: &ViewUi,
    on_event: OnViewEvent,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(kids) = children(tree) else {
        return div().into_any_element();
    };
    ui.retain(tree);
    ui.0.borrow_mut().on_event = Some(on_event.clone());
    let theme = cx.theme().clone();
    let r = Renderer {
        tree,
        kids,
        ui,
        on_event,
        colors: *theme.colors(),
        tokens: parla_tokens(&theme),
        code_font: crate::live_settings::code_font(cx),
        l: i18n::gpui::localizer(cx),
        theme,
        framed,
    };
    let root = r
        .node(0, 0, Place::Column, None, window, cx)
        .unwrap_or_else(|| div().into_any_element());
    div()
        .debug_selector(|| "plugin-view".into())
        .w_full()
        .min_w_0()
        .text_size(metrics::font_size_sm())
        .text_color(r.colors.text)
        .child(root)
        .into_any_element()
}

/// Where a node sits, which decides how it shares its parent's space.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Column,
    Row,
}

struct Renderer<'a> {
    tree: &'a ViewTree,
    kids: Vec<Vec<usize>>,
    ui: &'a ViewUi,
    on_event: OnViewEvent,
    theme: std::sync::Arc<Theme>,
    colors: ThemeColors,
    tokens: ParlaTokens,
    code_font: SharedString,
    l: std::sync::Arc<i18n::Localizer>,
    /// The list whose one row the surrounding frame selects.
    framed: Option<usize>,
}

/// [`on_activate_app`] whose click stops here, so a control inside a
/// clickable link preview card does not also open the card.
fn activate(el: Stateful<Div>, f: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    on_activate_app(el, move |window, cx| {
        cx.stop_propagation();
        f(window, cx)
    })
}

/// The text drawn under node `ix`, in order, for a row's accessible name.
fn row_text<'t>(
    tree: &'t ViewTree,
    kids: &[Vec<usize>],
    ix: usize,
    depth: usize,
    out: &mut Vec<&'t str>,
) {
    let Some(node) = tree.nodes.get(ix).filter(|_| depth <= MAX_DEPTH) else {
        return;
    };
    match &node.kind {
        NodeKind::Heading(s) | NodeKind::Label(s) | NodeKind::Caption(s) | NodeKind::Chip(s) => {
            out.push(s)
        }
        NodeKind::Badge(b) => out.push(&b.text),
        NodeKind::Text(spans) => out.extend(spans.iter().map(|s| s.text.as_str())),
        _ => {}
    }
    for &k in &kids[ix] {
        row_text(tree, kids, k, depth + 1, out);
    }
}

/// The debug selector of the node `id`: `pv-<id>`.
fn selector(id: &str) -> impl Fn() -> String + 'static {
    let s = format!("pv-{id}");
    move || s.clone()
}

impl Renderer<'_> {
    fn send(&self, event: ViewEvent) -> impl Fn(&mut Window, &mut App) + 'static {
        let on_event = self.on_event.clone();
        move |window, cx| on_event(event.clone(), window, cx)
    }

    /// The soft ground and the text that reads on it, for a tone.
    fn tone_soft(&self, tone: Tone) -> (Hsla, Hsla) {
        let status = self.theme.status();
        match tone {
            Tone::Accent | Tone::Info => (self.colors.accent_soft, self.tokens.accent_soft_text),
            Tone::Success => (self.tokens.success_soft, status.success),
            Tone::Warning => (self.tokens.warning_soft, status.warning),
            Tone::Danger => (self.tokens.danger_soft, status.error),
            Tone::Muted => (self.tokens.bg_sunken, self.colors.text_muted),
        }
    }

    /// A tone as a glyph colour on the surface.
    fn tone_text(&self, tone: Tone) -> ThemeColor {
        let status = self.theme.status();
        match tone {
            Tone::Accent | Tone::Info => self.colors.text_accent,
            Tone::Success => status.success,
            Tone::Warning => status.warning,
            Tone::Danger => status.error,
            Tone::Muted => self.colors.text_muted,
        }
    }

    fn children_of(
        &self,
        ix: usize,
        depth: usize,
        place: Place,
        form: Option<&NodeId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.kids[ix]
            .iter()
            .filter_map(|&k| self.node(k, depth + 1, place, form, window, cx))
            .collect()
    }

    fn node(
        &self,
        ix: usize,
        depth: usize,
        place: Place,
        form: Option<&NodeId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        if depth > MAX_DEPTH {
            return None;
        }
        let node: &Node = self.tree.nodes.get(ix)?;
        let id = node.id.as_ref();
        // A block shares a row's line; anything else keeps its own width.
        // Under a wrapper (a node with an id) the wrapper takes that place.
        let block = |d: Div| match place {
            Place::Row if id.is_none() => d.flex_1().min_w(metrics::LAYOUT_FIELD_XS),
            _ => d.w_full().min_w_0(),
        };
        let el = match &node.kind {
            NodeKind::Column => block(div())
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .children(self.children_of(ix, depth, Place::Column, form, window, cx))
                .into_any_element(),
            NodeKind::Row => block(div())
                .flex()
                .flex_wrap()
                .items_center()
                .gap(metrics::SPACE_4)
                .children(self.children_of(ix, depth, Place::Row, form, window, cx))
                .into_any_element(),
            NodeKind::Grid(n) => block(div())
                .grid()
                .grid_cols(u16::from((*n).clamp(1, 12)))
                .gap(metrics::SPACE_4)
                .children(self.children_of(ix, depth, Place::Column, form, window, cx))
                .into_any_element(),
            NodeKind::Card => block(div())
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .px(metrics::SPACE_5)
                .py(metrics::SPACE_4)
                .rounded(metrics::radius_md())
                .border(metrics::border_width_hairline())
                .border_color(self.colors.border)
                .bg(self.colors.elevated_surface_background)
                .children(self.children_of(ix, depth, Place::Column, form, window, cx))
                .into_any_element(),
            NodeKind::Divider => block(div())
                .h(themes::metrics::border_width_hairline())
                .flex_none()
                .bg(self.tokens.border_subtle)
                .into_any_element(),
            NodeKind::Spacer => match place {
                Place::Row => div().flex_1().into_any_element(),
                Place::Column => div().h(metrics::SPACE_4).into_any_element(),
            },
            NodeKind::Tabs(labels) => {
                block(self.tabs(depth, id?, labels, form, window, cx)).into_any_element()
            }
            NodeKind::Split(split) => {
                block(self.split(ix, id, split, depth, form, window, cx)).into_any_element()
            }
            NodeKind::Heading(text) => self
                .inline(place)
                .text_size(metrics::font_size_lg())
                .font_weight(metrics::font_weight_semibold())
                .child(SharedString::from(text.clone()))
                .into_any_element(),
            NodeKind::Text(spans) => self
                .inline(place)
                .child(self.text(ix, spans))
                .into_any_element(),
            NodeKind::Label(text) => self
                .inline(place)
                .font_weight(metrics::font_weight_medium())
                .child(SharedString::from(text.clone()))
                .into_any_element(),
            NodeKind::Caption(text) => self
                .inline(place)
                .text_size(metrics::font_size_xs())
                .text_color(self.colors.text_muted)
                .child(SharedString::from(text.clone()))
                .into_any_element(),
            NodeKind::Code(code) => block(self.code(ix, code)).into_any_element(),
            NodeKind::Diff(diff) => block(self.diff(ix, id, diff)).into_any_element(),
            NodeKind::Table(table) => block(self.table(ix, id, table)).into_any_element(),
            NodeKind::List(list) => {
                // Each row with its node, so a row the host drops keeps the
                // names of the others right.
                let rows = self.kids[ix]
                    .iter()
                    .filter_map(|&k| {
                        let row = self.node(k, depth + 1, Place::Column, form, window, cx)?;
                        Some((k, row))
                    })
                    .collect();
                block(self.list(ix, id, list, rows)).into_any_element()
            }
            NodeKind::Tree(tree) => {
                block(self.file_tree(ix, id, tree, window, cx)).into_any_element()
            }
            NodeKind::Stat(stat) => self.stat(stat).into_any_element(),
            NodeKind::Progress(p) => block(self.progress(ix, p)).into_any_element(),
            NodeKind::Badge(b) => self.badge(b).into_any_element(),
            NodeKind::Chip(text) => div()
                .flex()
                .flex_none()
                .items_center()
                .h(metrics::ruled_rows(
                    metrics::SPACE_7,
                    &[metrics::font_size_2xs()],
                    metrics::border_width_hairline() * 2.0,
                ))
                .px(metrics::SPACE_4)
                .rounded(metrics::radius_full())
                .border(metrics::border_width_hairline())
                .border_color(self.colors.border)
                .text_size(metrics::font_size_2xs())
                .font_weight(metrics::font_weight_medium())
                .text_color(self.colors.text_muted)
                .child(SharedString::from(text.clone()))
                .into_any_element(),
            NodeKind::Avatar(a) => div()
                .id(("pv-avatar", ix))
                .flex_none()
                .role(Role::Image)
                .aria_label(SharedString::from(a.name.clone()))
                .child(crate::message_row::avatar_sized(
                    &a.name,
                    &self.theme,
                    metrics::LAYOUT_AVATAR_2XS,
                    None,
                ))
                .into_any_element(),
            NodeKind::Image(image) => self.image(ix, image, window, cx).into_any_element(),
            NodeKind::Icon(icon) => self.icon(ix, icon).into_any_element(),
            NodeKind::Input(field) => {
                block(self.field(ix, id?, field, true, window, cx)).into_any_element()
            }
            NodeKind::Textarea(field) => {
                block(self.field(ix, id?, field, false, window, cx)).into_any_element()
            }
            NodeKind::Select(select) => self.select(ix, id?, select, window, cx).into_any_element(),
            NodeKind::Checkbox(toggle) => self.toggle(ix, id?, toggle, false).into_any_element(),
            NodeKind::Switch(toggle) => self.toggle(ix, id?, toggle, true).into_any_element(),
            NodeKind::Segmented(select) => self.segmented(ix, id?, select).into_any_element(),
            NodeKind::Button(button) => self.button(ix, id, button, form).into_any_element(),
            NodeKind::Form => block(div())
                .flex()
                .flex_col()
                .gap(metrics::SPACE_4)
                .children(self.children_of(ix, depth, Place::Column, id.or(form), window, cx))
                .into_any_element(),
            NodeKind::ConversationPicker(p) | NodeKind::UserPicker(p) => {
                block(self.picker(ix, p)).into_any_element()
            }
            NodeKind::Callout(c) => block(self.callout(c)).into_any_element(),
            NodeKind::Empty(e) => block(self.empty(e)).into_any_element(),
            NodeKind::Spinner => Spinner::new(
                ("pv-spinner", ix),
                t!(self.l, "plugin-view-loading").into_owned(),
                metrics::ICON_SIZE_MD,
            )
            .color(self.colors.text_muted)
            .into_any_element(),
            NodeKind::Skeleton => block(skeleton(self.tokens.bg_skeleton)).into_any_element(),
        };
        // A control or a pill keeps to its content; blocks and text take the line.
        let hug = !is_block(&node.kind) && !is_text(&node.kind);
        let el = match id {
            Some(id) => div()
                .debug_selector(selector(id))
                .map(|d| match place {
                    Place::Column if hug => d.flex_none().max_w_full(),
                    Place::Column => d.w_full().min_w_0(),
                    Place::Row if is_block(&node.kind) => {
                        d.flex_1().min_w(metrics::LAYOUT_FIELD_XS)
                    }
                    Place::Row if matches!(node.kind, NodeKind::Spacer) => d.flex_1(),
                    Place::Row => d.flex_none().max_w_full(),
                })
                .child(el)
                .into_any_element(),
            None => el,
        };
        Some(if place == Place::Column && hug {
            div().flex().child(el).into_any_element()
        } else {
            el
        })
    }

    /// The frame of a text node: it wraps inside a column and keeps to its
    /// content, at most the line, inside a row.
    fn inline(&self, place: Place) -> Div {
        match place {
            Place::Column => div().w_full().min_w_0(),
            Place::Row => div().flex_none().max_w_full().min_w_0(),
        }
    }

    fn tabs(
        &self,
        depth: usize,
        id: &NodeId,
        labels: &[String],
        form: Option<&NodeId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        // The id is unique in a valid tree; it gives the tab strip stable
        // element keys without carrying the node index through every caller.
        let ix = self
            .tree
            .nodes
            .iter()
            .position(|n| n.id.as_ref() == Some(id))
            .unwrap_or(0);
        let selected = self.ui.selected_tab(id).min(labels.len().saturating_sub(1));
        let tab_id = SharedString::from(format!("pv-tab-{ix}"));
        let mut strip = div()
            .id(("pv-tabs", ix))
            .role(Role::TabList)
            .flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap(metrics::SPACE_6);
        for (i, label) in labels.iter().enumerate() {
            let on = i == selected;
            let (ui, on_event, node) = (self.ui.clone(), self.on_event.clone(), id.clone());
            let sel = format!("pv-{id}-tab-{i}");
            let tab = div()
                .id((tab_id.clone(), i))
                .debug_selector(move || sel.clone())
                .flex()
                .items_center()
                .h(metrics::LAYOUT_TAB_HEIGHT)
                .px(metrics::SPACE_1)
                .border_b(metrics::border_width_strong())
                .border_color(if on {
                    self.tokens.signal
                } else {
                    gpui::transparent_black()
                })
                .text_size(metrics::font_size_sm())
                .font_weight(if on {
                    metrics::font_weight_semibold()
                } else {
                    metrics::font_weight_medium()
                })
                .text_color(if on {
                    self.colors.text
                } else {
                    self.colors.text_muted
                })
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(controls::focus_style(&self.colors))
                .role(Role::Tab)
                .aria_selected(on)
                .child(SharedString::from(label.clone()));
            strip = strip.child(activate(tab, move |window, cx| {
                ui.select_tab(node.clone(), i);
                ui.changed(window, cx);
                on_event(
                    ViewEvent::Tab {
                        node: node.clone(),
                        index: i as u32,
                    },
                    window,
                    cx,
                );
            }));
        }
        // Only the selected body is built: child i is the body of tab i. A
        // child past the labels is a control drawn at the right end of the
        // tab row; it is not a body.
        let body = self.kids[ix]
            .get(selected)
            .filter(|_| selected < labels.len())
            .and_then(|&k| self.node(k, depth + 1, Place::Column, form, window, cx));
        let trailing = self.kids[ix]
            .get(labels.len())
            .and_then(|&k| self.node(k, depth + 1, Place::Row, form, window, cx));
        let row = div()
            .flex()
            .items_center()
            .gap(metrics::SPACE_5)
            .border_b(metrics::border_width_hairline())
            .border_color(self.tokens.border_subtle)
            .child(strip)
            .children(trailing.map(|t| div().flex_none().child(t)));
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_5)
            .child(row)
            .children(body)
    }

    fn text(&self, ix: usize, spans: &[Span]) -> AnyElement {
        let mut text = String::new();
        let mut highlights = Vec::new();
        let mut code = Vec::new();
        let mut ranges = Vec::new();
        let mut urls = Vec::new();
        let gate = self.ui.0.borrow().links.clone();
        for span in spans.iter().filter(|s| !s.text.is_empty()) {
            let start = text.len();
            text.push_str(&span.text);
            let range = start..text.len();
            let mut h = HighlightStyle::default();
            if span.bold {
                h.font_weight = Some(themes::metrics::font_weight_bold());
            }
            if span.italic {
                h.font_style = Some(FontStyle::Italic);
            }
            if span.code {
                h.background_color = Some(self.colors.editor_background);
                code.push((range.clone(), self.code_font.clone()));
            }
            // A link the plugin may not open is drawn as the text it is.
            if let Some(url) = span.link.as_ref().filter(|url| gate.allows(url)) {
                h.color = Some(self.colors.text_accent);
                h.underline = Some(UnderlineStyle {
                    thickness: px(1.0),
                    color: Some(self.colors.text_accent),
                    wavy: false,
                });
                ranges.push(range.clone());
                urls.push(url.clone());
            }
            highlights.push((range, h));
        }
        if text.is_empty() {
            return div().into_any_element();
        }
        let (on_menu, open) = {
            let s = self.ui.0.borrow();
            (s.on_link_menu.clone(), s.open_url.clone())
        };
        let spots: Vec<_> = match on_menu {
            Some(_) => (ranges.iter().zip(&urls))
                .enumerate()
                .filter(|(_, (_, url))| crate::link_menu::has_menu(url))
                .map(|(n, (range, url))| crate::link_menu::LinkSpot {
                    range: range.clone(),
                    url: url.clone().into(),
                    label: text[range.clone()].to_owned().into(),
                    id: SharedString::from(format!("pv-link-{ix}-{n}")).into(),
                })
                .collect(),
            None => Vec::new(),
        };
        let whole = (!spots.is_empty()).then(|| SharedString::from(text.clone()));
        let styled = StyledText::new(text)
            .with_highlights(highlights)
            .with_font_family_overrides(code);
        if ranges.is_empty() {
            return styled.into_any_element();
        }
        let ui = self.ui.clone();
        let layout = styled.layout().clone();
        let body = InteractiveText::new(("pv-text", ix), styled)
            .on_click(ranges, move |i, window, cx| {
                cx.stop_propagation();
                // The gate may have changed since this text was drawn.
                let (handler, gate) = {
                    let s = ui.0.borrow();
                    (s.open_url.clone(), s.links.clone())
                };
                if gate.allows(&urls[i]) {
                    crate::rich_text::open_link_external(&urls[i], &handler, window, cx);
                }
            })
            .into_any_element();
        match (on_menu, whole) {
            (Some(on_menu), Some(whole)) => crate::link_menu::LinkArea {
                child: body,
                text: Some((whole, layout)),
                links: spots,
                on_menu,
                open,
            }
            .into_any_element(),
            _ => body,
        }
    }

    fn code(&self, ix: usize, code: &CodeBlock) -> Div {
        let language = code.language.as_deref().and_then(|name| {
            crate::snippet::fence_language(name)
                .or_else(|| crate::snippet::language_for_name(&format!("x.{name}")))
        });
        let lit = |n: u32| code.highlight.is_some_and(|(a, b)| a <= n && n <= b);
        let rows = code.text.lines().enumerate().map(|(i, line)| {
            let n = i as u32 + 1;
            let on = lit(n);
            let spans = language
                .map(|l| crate::snippet_highlight::highlight(l, line))
                .unwrap_or_default();
            div()
                .flex()
                .when(on, |d| d.bg(self.tokens.message_mention_background))
                .when(code.line_numbers, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .min_w(metrics::LAYOUT_CODE_GUTTER)
                            .pr(metrics::SPACE_5)
                            .text_right()
                            .border_l(metrics::border_width_strong())
                            .border_color(if on {
                                self.tokens.signal
                            } else {
                                gpui::transparent_black()
                            })
                            .text_color(if on {
                                self.tokens.signal_text
                            } else {
                                self.tokens.text_subtle
                            })
                            .child(n.to_string()),
                    )
                })
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .when(!code.line_numbers, |d| d.pl(metrics::SPACE_5))
                        .pr(metrics::SPACE_5)
                        .child(crate::snippet::code_line(line, &spans, &self.tokens)),
                )
        });
        // Long lines scroll sideways inside the frame, as in the app's own
        // code snippets; they are never wrapped and the view never scrolls
        // sideways.
        div()
            .debug_selector(|| "pv-code".into())
            .overflow_hidden()
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(self.tokens.code_border)
            .bg(self.colors.editor_background)
            .child(
                div()
                    .id(("pv-code-scroll", ix))
                    .debug_selector(|| "pv-code-scroll".into())
                    .overflow_x_scroll()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_none()
                            .min_w_full()
                            .py(metrics::SPACE_3)
                            .font_family(self.code_font.clone())
                            .text_size(metrics::font_size_xs())
                            .text_color(self.colors.text)
                            .children(rows),
                    ),
            )
    }

    /// A diff: an optional file head (path and Viewed box), then the hunks
    /// as unified rows or, with `split`, as an old and a new column.
    fn diff(&self, ix: usize, id: Option<&NodeId>, diff: &DiffBlock) -> Div {
        let name = id.map_or_else(|| format!("pv-diff{ix}"), |id| format!("pv-{id}"));
        let viewed = match (id, diff.viewed) {
            (Some(id), Some(v)) => matches!(
                self.ui.value(id, &FieldValue::Toggle(v)),
                FieldValue::Toggle(true)
            ),
            _ => false,
        };
        let mut frame = div()
            .debug_selector(|| "pv-diff".into())
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(self.tokens.code_border)
            .bg(self.colors.surface_background)
            .text_size(metrics::font_size_2xs())
            .text_color(self.colors.text);
        if let Some(title) = &diff.title {
            frame = frame.child(self.diff_head(ix, id, title, diff.viewed.map(|_| viewed), &name));
        }
        if viewed {
            return frame;
        }
        let hunks_sel = format!("{name}-hunks");
        let mut body = div()
            .debug_selector(move || hunks_sel.clone())
            .flex()
            .flex_col();
        let mut first_line = true;
        let lit = crate::snippet::DiffHighlighter::new(diff.title.as_deref());
        // Unified rows show an old and a new number; each split column one.
        let gutters = if diff.split { 1 } else { 2 };
        for hunk in &diff.hunks {
            let rows = if diff.split {
                split_rows(hunk)
            } else {
                unified_rows(hunk)
            };
            for row in rows {
                body = body.child(match row {
                    DiffRow::Hunk(header) => self.diff_hunk_row(&header, gutters),
                    DiffRow::Hidden(count) => self.diff_hidden_row(count, gutters),
                    DiffRow::Note(note) => self.diff_note(note),
                    DiffRow::Line { old, new } if diff.split => {
                        let marks = first_line.then(|| name.clone());
                        first_line = false;
                        self.diff_split_row(old, new, marks, lit.row())
                    }
                    DiffRow::Line { old, new } => self.diff_unified_row(old, new, lit.row()),
                });
            }
        }
        if diff.split {
            let sel = format!("{name}-split");
            body = body.debug_selector(move || sel.clone());
        }
        frame.child(body)
    }

    /// The per-file head: the path in the code font, a Viewed box on the right.
    fn diff_head(
        &self,
        ix: usize,
        id: Option<&NodeId>,
        title: &str,
        viewed: Option<bool>,
        name: &str,
    ) -> Div {
        let head_sel = format!("{name}-head");
        let mut head = div()
            .debug_selector(move || head_sel.clone())
            .flex()
            .items_center()
            .justify_between()
            .gap(metrics::SPACE_4)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_3)
            .bg(self.tokens.bg_sunken)
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .font_family(self.code_font.clone())
                    .text_size(metrics::font_size_xs())
                    .font_weight(metrics::font_weight_medium())
                    .child(SharedString::from(title.to_string())),
            );
        if let (Some(on), Some(id)) = (viewed, id) {
            let label = SharedString::from(t!(self.l, "plugin-diff-viewed").into_owned());
            let (ui, on_event, node) = (self.ui.clone(), self.on_event.clone(), id.clone());
            let tree = FieldValue::Toggle(on);
            let flip = move |window: &mut Window, cx: &mut App| {
                ui.set_value(&node, tree.clone(), FieldValue::Toggle(!on));
                ui.changed(window, cx);
                on_event(
                    ViewEvent::Change {
                        node: node.clone(),
                        value: FieldValue::Toggle(!on),
                    },
                    window,
                    cx,
                );
            };
            let sel = format!("{name}-viewed");
            let toggled = if on {
                gpui::accesskit::Toggled::True
            } else {
                gpui::accesskit::Toggled::False
            };
            let control = div()
                .id(("pv-diff-viewed", ix))
                .debug_selector(move || sel.clone())
                .flex()
                .flex_none()
                .items_center()
                .gap(metrics::SPACE_3)
                .text_size(metrics::font_size_xs())
                .text_color(self.colors.text_muted)
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(controls::focus_style(&self.colors))
                .role(Role::CheckBox)
                .aria_label(label.clone())
                .aria_toggled(toggled)
                .child(controls::check_box_small(
                    "check",
                    on,
                    &self.colors,
                    self.tokens.border_control,
                ))
                .child(label);
            head = head.child(activate(control, flip));
        }
        head
    }

    fn diff_number(&self, n: Option<u32>) -> Div {
        div()
            .flex_none()
            .w(metrics::SPACE_9)
            .pr(metrics::SPACE_3)
            .text_right()
            .text_color(self.tokens.text_subtle)
            .children(n.map(|n| n.to_string()))
    }

    fn diff_hunk_row(&self, header: &str, gutters: usize) -> Div {
        let (soft, text) = self.tone_soft(Tone::Info);
        div()
            .flex()
            .font_family(self.code_font.clone())
            .bg(soft)
            .text_color(text)
            .py(metrics::SPACE_1)
            .children((0..gutters).map(|_| self.diff_number(None)))
            .child(div().flex_none().w(metrics::SPACE_6))
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .child(SharedString::from(header.to_string())),
            )
    }

    fn diff_hidden_row(&self, count: u32, gutters: usize) -> Div {
        div()
            .flex()
            .bg(self.tokens.bg_sunken)
            .text_color(self.colors.text_muted)
            .py(metrics::SPACE_1)
            .children((0..gutters).map(|_| self.diff_number(None)))
            .child(div().flex_none().w(metrics::SPACE_6))
            .child(SharedString::from(
                t!(self.l, "plugin-diff-hidden-lines", count = count).into_owned(),
            ))
    }

    /// One side of a line: number, mark and text on the kind's soft ground.
    fn diff_cell(&self, cell: Option<DiffCell<'_>>, lit: crate::snippet::DiffRowColors) -> Div {
        let numbers = [cell.and_then(|c| c.number)];
        self.diff_cell_numbered(cell, &numbers, lit)
    }

    /// [`Self::diff_cell`] with its own number gutters (unified rows: old
    /// and new).
    fn diff_cell_numbered(
        &self,
        cell: Option<DiffCell<'_>>,
        numbers: &[Option<u32>],
        lit: crate::snippet::DiffRowColors,
    ) -> Div {
        let status = self.theme.status();
        let Some(cell) = cell else {
            return div().flex().flex_1().min_w_0();
        };
        let (mark, ground, mark_color) = match cell.kind {
            DiffLineKind::Context => (" ", None, self.tokens.text_subtle),
            DiffLineKind::Added => ("+", Some(self.tokens.success_soft), status.success),
            DiffLineKind::Removed => ("\u{2212}", Some(self.tokens.danger_soft), status.error),
        };
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .font_family(self.code_font.clone())
            .when_some(ground, |d, g| d.bg(g))
            .children(numbers.iter().map(|n| self.diff_number(*n)))
            .child(
                div()
                    .flex_none()
                    .w(metrics::SPACE_6)
                    .text_center()
                    .text_color(mark_color)
                    .child(mark),
            )
            .child(
                div()
                    .min_w_0()
                    .whitespace_nowrap()
                    .pr(metrics::SPACE_4)
                    .child(crate::snippet::code_line(
                        cell.text,
                        &lit.spans(cell.text),
                        &self.tokens,
                    )),
            )
    }

    fn diff_unified_row(
        &self,
        old: Option<DiffCell<'_>>,
        new: Option<DiffCell<'_>>,
        lit: crate::snippet::DiffRowColors,
    ) -> Div {
        let numbers = [old.and_then(|c| c.number), new.and_then(|c| c.number)];
        div()
            .flex()
            .child(self.diff_cell_numbered(old.or(new), &numbers, lit))
    }

    /// An old and a new column. `marks` names the column selectors (the
    /// first line row carries them, so a test can measure the columns).
    fn diff_split_row(
        &self,
        old: Option<DiffCell<'_>>,
        new: Option<DiffCell<'_>>,
        marks: Option<String>,
        lit: crate::snippet::DiffRowColors,
    ) -> Div {
        let (mut left, mut right) = (self.diff_cell(old, lit), self.diff_cell(new, lit));
        if let Some(name) = marks {
            let (a, b) = (format!("{name}-split-old"), format!("{name}-split-new"));
            left = left.debug_selector(move || a.clone());
            right = right.debug_selector(move || b.clone());
        }
        div().flex().child(left).child(right)
    }

    /// A review note: a card on the sunken ground, in the UI font.
    fn diff_note(&self, note: &DiffNote) -> Div {
        div()
            .flex()
            .items_start()
            .gap(metrics::SPACE_4)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .bg(self.tokens.bg_sunken)
            .text_size(metrics::font_size_sm())
            .child(crate::message_row::avatar_sized(
                &note.author,
                &self.theme,
                metrics::LAYOUT_AVATAR_2XS,
                None,
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(metrics::SPACE_1)
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(metrics::SPACE_3)
                            .child(
                                div()
                                    .font_weight(metrics::font_weight_semibold())
                                    .child(SharedString::from(note.author.clone())),
                            )
                            .child(
                                div()
                                    .text_size(metrics::font_size_xs())
                                    .text_color(self.colors.text_muted)
                                    .child(SharedString::from(note.when.clone())),
                            ),
                    )
                    .child(SharedString::from(note.body.clone())),
            )
    }

    /// A "load more" row for a table or list that asked for one.
    fn load_more(&self, ix: usize, id: Option<&NodeId>) -> Option<Stateful<Div>> {
        let id = id?;
        let button = small(controls::button(
            ("pv-more", ix),
            t!(self.l, "plugin-view-load-more").into_owned(),
            ButtonKind::Secondary,
            true,
            &self.colors,
        ))
        .debug_selector({
            let s = format!("pv-{id}-more");
            move || s.clone()
        });
        Some(activate(button, self.send(ViewEvent::LoadMore(id.clone()))))
    }

    /// A row of a selectable table or list: a tab stop that sends `Select`,
    /// a button named `name` to assistive technology.
    fn selectable(
        &self,
        key: ElementId,
        id: &NodeId,
        index: usize,
        row: Div,
        name: String,
    ) -> Stateful<Div> {
        let hover = self.colors.element_hover;
        let sel = format!("pv-{id}-row-{index}");
        activate(
            row.id(key)
                .debug_selector(move || sel.clone())
                .cursor_pointer()
                .tab_stop(true)
                .focusable()
                .focus_visible(controls::focus_style(&self.colors))
                .hover(move |d| d.bg(hover))
                .role(Role::Button)
                .aria_label(SharedString::from(name)),
            self.send(ViewEvent::Select {
                node: id.clone(),
                index: index as u32,
            }),
        )
    }

    fn table(&self, ix: usize, id: Option<&NodeId>, table: &TableBlock) -> Div {
        // A cell wraps: a table of prose (a description's) stays readable
        // in a narrow panel.
        let cell = |text: &str| {
            div()
                .flex_1()
                .min_w_0()
                .child(SharedString::from(text.to_string()))
        };
        let line = || {
            div()
                .flex()
                .gap(metrics::SPACE_4)
                .px(metrics::SPACE_4)
                .py(metrics::SPACE_3)
        };
        let mut frame = div()
            .flex()
            .flex_col()
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(self.colors.border)
            .overflow_hidden()
            .text_size(metrics::font_size_xs());
        if !table.columns.is_empty() {
            frame = frame.child(
                line()
                    .bg(self.tokens.bg_sunken)
                    .font_weight(metrics::font_weight_semibold())
                    .text_color(self.colors.text_muted)
                    .children(table.columns.iter().map(|c| cell(c))),
            );
        }
        // One name per node and the row as its index: ids cannot collide.
        let rows_id = SharedString::from(format!("pv-row-{ix}"));
        for (i, cells) in table.rows.iter().enumerate() {
            let row = line()
                .border_t(metrics::border_width_hairline())
                .border_color(self.tokens.border_subtle)
                .children(cells.iter().map(|c| cell(c)));
            frame = match id.filter(|_| table.selectable) {
                Some(id) => {
                    let key = (rows_id.clone(), i).into();
                    frame.child(self.selectable(key, id, i, row, cells.join(", ")))
                }
                None => frame.child(row),
            };
        }
        if table.load_more {
            frame = frame.children(self.load_more(ix, id).map(|b| {
                div()
                    .flex()
                    .justify_center()
                    .py(metrics::SPACE_3)
                    .border_t(metrics::border_width_hairline())
                    .border_color(self.tokens.border_subtle)
                    .child(b)
            }));
        }
        frame
    }

    fn list(
        &self,
        ix: usize,
        id: Option<&NodeId>,
        list: &ListBlock,
        rows: Vec<(usize, AnyElement)>,
    ) -> Div {
        let mut frame = div().flex().flex_col();
        let rows_id = SharedString::from(format!("pv-row-{ix}"));
        for (i, (node, row)) in rows.into_iter().enumerate() {
            let line = div()
                .py(metrics::SPACE_3)
                .when(i > 0, |d| {
                    d.border_t(metrics::border_width_hairline())
                        .border_color(self.tokens.border_subtle)
                })
                .child(row);
            let selectable = list.selectable && self.framed != Some(ix);
            frame = match id.filter(|_| selectable) {
                Some(id) => {
                    let mut text = Vec::new();
                    row_text(self.tree, &self.kids, node, 0, &mut text);
                    let key = (rows_id.clone(), i).into();
                    frame.child(self.selectable(key, id, i, line, text.join(", ")))
                }
                None => frame.child(line),
            };
        }
        if list.load_more {
            frame = frame.children(
                self.load_more(ix, id)
                    .map(|b| div().flex().justify_center().py(metrics::SPACE_3).child(b)),
            );
        }
        frame
    }

    /// Main and side pane. The side pane sits at the end unless `side_start`,
    /// holds the width the user dragged it to when `resizable`, and stacks
    /// with the main pane (above it when `side_start`, under it otherwise)
    /// when the split is narrower than `LAYOUT_PANE_STACK`.
    #[allow(clippy::too_many_arguments)]
    fn split(
        &self,
        ix: usize,
        id: Option<&NodeId>,
        split: &SplitBlock,
        depth: usize,
        form: Option<&NodeId>,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let mut kids = self
            .children_of(ix, depth, Place::Column, form, window, cx)
            .into_iter();
        let (main, side) = (kids.next(), kids.next());
        // The split's own width (measured last frame), the window's before.
        let own = self.ui.0.borrow().split_width.get(&ix).copied();
        let stacked = own.unwrap_or(window.viewport_size().width) < metrics::LAYOUT_PANE_STACK;
        let resize = id.filter(|_| split.resizable && !stacked);
        let main = main.map(|m| {
            div()
                .when(stacked, |d| d.w_full())
                .when(!stacked, |d| {
                    d.flex_1().min_w(metrics::LAYOUT_PANE_MAIN_MIN)
                })
                .child(m)
        });
        let width = resize.map_or(metrics::LAYOUT_PANE_DEFAULT, |id| self.ui.pane_width(id));
        let side = side.map(|s| {
            div()
                .when(stacked, |d| d.w_full())
                .when(!stacked, |d| d.flex_none().w(width))
                .child(s)
        });
        let handle = resize
            .filter(|_| main.is_some() && side.is_some())
            .map(|id| {
                let (ui, node, start) = (self.ui.clone(), id.clone(), split.side_start);
                let reset = (ui.clone(), node.clone());
                ResizeHandle::new(
                    format!("pv-{id}"),
                    t!(self.l, "plugin-pane-resize").into_owned(),
                    move |delta, window, cx| {
                        let now = ui.pane_width(&node);
                        ui.set_pane_width(&node, if start { now + delta } else { now - delta });
                        ui.changed(window, cx);
                    },
                )
                .value(width, metrics::LAYOUT_PANE_MIN, metrics::LAYOUT_PANE_MAX)
                .on_reset(move |window, cx| {
                    reset
                        .0
                        .set_pane_width(&reset.1, metrics::LAYOUT_PANE_DEFAULT);
                    reset.0.changed(window, cx);
                })
            });
        // Measures the container: the stacked layout follows its width.
        let ui = self.ui.clone();
        let measure = gpui::canvas(
            move |bounds, window, cx| {
                if ui.record_split_width(ix, bounds.size.width) {
                    let ui = ui.clone();
                    window.on_next_frame(move |window, cx| ui.changed(window, cx));
                }
                let _ = cx;
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let frame = div().relative().flex().gap(metrics::SPACE_5).child(measure);
        if stacked {
            let frame = frame.flex_col();
            return if split.side_start {
                frame.children(side).children(main)
            } else {
                frame.children(main).children(side)
            };
        }
        let frame = if resize.is_some() {
            frame.items_stretch()
        } else {
            frame.flex_wrap().items_start()
        };
        if split.side_start {
            frame.children(side).children(handle).children(main)
        } else {
            frame.children(main).children(handle).children(side)
        }
    }

    /// A file list: one row per entry, indented by its depth. A folder
    /// collapses on the host's side; one that is `expandable` and not yet
    /// `expanded` sends `Expand`. A file sends `Select`, a check box `Check`.
    /// `filter` shows a field that narrows the rows to matching files.
    fn file_tree(
        &self,
        ix: usize,
        id: Option<&NodeId>,
        tree: &TreeBlock,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let entries = &tree.entries;
        let field = id
            .zip(tree.filter.as_deref())
            .map(|(id, placeholder)| (id, self.ui.filter_input(id, placeholder, window, cx)));
        let filter = field
            .as_ref()
            .map(|(_, input)| input.read(cx).text().to_string())
            .unwrap_or_default();
        let collapsed = id.map(|id| self.ui.collapsed(id)).unwrap_or_default();
        let placeholder = tree.filter.as_deref().unwrap_or_default();
        let filtering = !filter.trim().is_empty();
        let mut frame = div()
            .flex()
            .flex_col()
            .p(metrics::SPACE_2)
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(self.colors.border)
            .font_family(self.code_font.clone())
            .text_size(metrics::font_size_xs());
        if let Some((id, input)) = field {
            frame = frame.child(self.tree_filter_field(
                ix,
                id,
                &input,
                placeholder,
                filtering,
                window,
                cx,
            ));
        }
        let entry_id = SharedString::from(format!("pv-entry-{ix}"));
        let check_id = SharedString::from(format!("pv-tree-check-{ix}"));
        for i in visible_entries(entries, &filter, &collapsed) {
            let i = i as usize;
            let Some(entry) = entries.get(i) else {
                continue;
            };
            let folder = entry.expandable;
            let path = if folder {
                entry_path(entries, i)
            } else {
                String::new()
            };
            let closed = folder && !filtering && collapsed.contains(&path);
            let indent = metrics::SPACE_6 * f32::from(entry.depth.min(16));
            let hover = self.colors.element_hover;
            let main = div()
                .flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .gap(metrics::SPACE_4)
                .pl(metrics::SPACE_4 + indent)
                .when(folder, |d| {
                    d.child(
                        Icon::new(if closed || (!entry.expanded && !filtering) {
                            IconName::ChevRight
                        } else {
                            IconName::ChevDown
                        })
                        .size(metrics::ICON_SIZE_SM)
                        .color(self.colors.text_muted),
                    )
                })
                .child(
                    Icon::new(if folder {
                        IconName::Folder
                    } else {
                        IconName::File
                    })
                    .size(metrics::ICON_SIZE_SM)
                    .color(self.colors.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(SharedString::from(entry.label.clone())),
                )
                .children(entry.note.as_ref().map(|note| {
                    div()
                        .flex_none()
                        .text_color(self.colors.text_muted)
                        .child(SharedString::from(note.clone()))
                }));
            let main = match id {
                Some(id) => {
                    let sel = format!("pv-{id}-entry-{i}");
                    let main = main
                        .id((entry_id.clone(), i))
                        .debug_selector(move || sel.clone())
                        .cursor_pointer()
                        .tab_stop(true)
                        .focusable()
                        .focus_visible(controls::focus_style(&self.colors))
                        .hover(move |d| d.bg(hover))
                        .role(Role::TreeItem);
                    if folder {
                        let (ui, on_event, node) =
                            (self.ui.clone(), self.on_event.clone(), id.clone());
                        let expand = !entry.expanded;
                        activate(main.aria_expanded(!closed && !expand), move |window, cx| {
                            if expand {
                                on_event(
                                    ViewEvent::Expand {
                                        node: node.clone(),
                                        index: i as u32,
                                    },
                                    window,
                                    cx,
                                );
                            } else {
                                ui.toggle_collapsed(&node, path.clone());
                                ui.changed(window, cx);
                            }
                        })
                        .into_any_element()
                    } else {
                        activate(
                            main,
                            self.send(ViewEvent::Select {
                                node: id.clone(),
                                index: i as u32,
                            }),
                        )
                        .into_any_element()
                    }
                }
                None => main.into_any_element(),
            };
            let check = entry.checked.zip(id).map(|(on, id)| {
                let sel = format!("pv-{id}-check-{i}");
                let toggled = if on {
                    gpui::accesskit::Toggled::True
                } else {
                    gpui::accesskit::Toggled::False
                };
                activate(
                    controls::check_box(
                        (check_id.clone(), i),
                        on,
                        &self.colors,
                        self.tokens.border_control,
                    )
                    .id((check_id.clone(), i))
                    .debug_selector(move || sel.clone())
                    .cursor_pointer()
                    .tab_stop(true)
                    .focusable()
                    .focus_visible(controls::focus_style(&self.colors))
                    .role(Role::CheckBox)
                    .aria_label(SharedString::from(entry.label.clone()))
                    .aria_toggled(toggled),
                    self.send(ViewEvent::Check {
                        node: id.clone(),
                        index: i as u32,
                        checked: !on,
                    }),
                )
            });
            frame = frame.child(
                div()
                    .flex()
                    .items_center()
                    .gap(metrics::SPACE_4)
                    .h(metrics::text_rows(
                        metrics::layout_row_compact(),
                        &[metrics::font_size_xs()],
                    ))
                    .debug_selector(move || format!("pv-tree-row-{i}"))
                    .pr(metrics::SPACE_4)
                    .rounded(metrics::radius_sm())
                    .when(entry.selected, |d| d.bg(self.colors.element_selected))
                    .child(main)
                    .children(check),
            );
        }
        frame
    }

    /// The filter field of a tree, with a button that clears it while it
    /// holds text.
    #[allow(clippy::too_many_arguments)]
    fn tree_filter_field(
        &self,
        ix: usize,
        id: &NodeId,
        input: &Entity<TextInput>,
        placeholder: &str,
        filtering: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let focus = gpui::Focusable::focus_handle(input.read(cx), cx);
        let focused = focus.is_focused(window);
        let label = SharedString::from(t!(self.l, "plugin-tree-filter-clear").into_owned());
        let clear = filtering.then(|| {
            let input = input.clone();
            let sel = format!("pv-{id}-filter-clear");
            controls::icon_button_sized(
                ("pv-tree-clear", ix),
                IconName::X,
                label,
                controls::IconButtonSize::Small,
                &self.colors,
                move |_, cx| input.update(cx, |i, cx| i.set_text("", cx)),
            )
            .debug_selector(move || sel.clone())
            .rounded(metrics::radius_sm())
        });
        div().pb(metrics::SPACE_2).child(
            div()
                .id(("pv-tree-filter", ix))
                .track_focus(&focus.clone().tab_stop(true))
                .role(Role::TextInput)
                .aria_label(SharedString::from(placeholder.to_string()))
                .child(
                    controls::field_frame(focused, &self.colors, self.tokens.border_control)
                        .child(input.clone())
                        .children(clear),
                ),
        )
    }

    fn stat(&self, stat: &StatBlock) -> Div {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(metrics::SPACE_1)
            .child(
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(self.colors.text_muted)
                    .child(SharedString::from(stat.label.clone())),
            )
            .child(
                div()
                    .text_size(metrics::font_size_xl())
                    .font_weight(metrics::font_weight_semibold())
                    .child(SharedString::from(stat.value.clone())),
            )
            .children(stat.note.as_ref().map(|note| {
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(self.tokens.text_subtle)
                    .child(SharedString::from(note.clone()))
            }))
    }

    fn progress(&self, ix: usize, p: &ProgressBlock) -> Div {
        let value = p.value.filter(|v| v.is_finite()).map(|v| v.clamp(0.0, 1.0));
        let label: SharedString = match &p.label {
            Some(l) => l.clone().into(),
            None => t!(self.l, "plugin-view-progress").into_owned().into(),
        };
        let track = div()
            .id(("pv-progress", ix))
            .role(Role::ProgressIndicator)
            .aria_label(label)
            .when_some(value, |d, v| {
                d.aria_numeric_value(f64::from(v) * 100.0)
                    .aria_min_numeric_value(0.0)
                    .aria_max_numeric_value(100.0)
            })
            .h(metrics::SPACE_2)
            .w_full()
            .rounded(metrics::radius_full())
            .bg(self.colors.element_selected)
            .overflow_hidden()
            .child(match value {
                Some(v) => div()
                    .h_full()
                    .w(relative(v))
                    .rounded(metrics::radius_full())
                    .bg(self.colors.element_background),
                // Indeterminate: the whole track in the soft accent.
                None => div().size_full().bg(self.colors.accent_soft),
            });
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2)
            .children(p.label.as_ref().map(|l| {
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(self.colors.text_muted)
                    .child(SharedString::from(l.clone()))
            }))
            .child(track)
    }

    fn badge(&self, badge: &BadgeBlock) -> Div {
        let (soft, text) = self.tone_soft(badge.tone);
        settings_controls::tag(SharedString::from(badge.text.clone()), soft, text)
            .debug_selector(|| "pv-badge".into())
    }

    /// The picture the plugin set for a `view:<key>` source; the alt text in a
    /// placeholder box otherwise (bundled and https pictures are not loaded).
    fn image(&self, ix: usize, image: &ImageBlock, window: &Window, cx: &App) -> Stateful<Div> {
        let picture = image
            .src
            .strip_prefix("view:")
            .zip(self.ui.view())
            .and_then(|(key, view)| crate::plugin_images::get(cx, &view, key));
        if let Some(picture) = picture {
            // The pixels of the picture over the display's scale: its own size
            // in layout pixels.
            let scale = window.scale_factor().max(1.0);
            // design: allow the picture's own size in pixels, kept inside the media box
            let (w, h) = crate::plugin_images::picture_size(
                image.width,
                image.height,
                (picture.width as f32 / scale, picture.height as f32 / scale),
                (
                    metrics::LAYOUT_MEDIA_WIDTH.as_f32(),
                    metrics::LAYOUT_MEDIA_HEIGHT.as_f32(),
                ),
                metrics::SPACE_8.as_f32(),
            );
            return div()
                .id(("pv-image", ix))
                .role(Role::Image)
                .aria_label(SharedString::from(image.alt.clone()))
                .flex_none()
                .max_w_full()
                // design: allow the picture's own size in pixels, kept inside the media box
                .w(px(w))
                // design: allow the picture's own size in pixels, kept inside the media box
                .h(px(h))
                .rounded(metrics::radius_md())
                .overflow_hidden()
                .child(
                    gpui::img(gpui::ImageSource::Render(picture.image))
                        .debug_selector(|| "pv-image-picture".to_string())
                        .size_full()
                        .object_fit(gpui::ObjectFit::Contain),
                );
        }
        let side = |v: Option<u32>, max: gpui::Pixels| {
            v.map(|v| (v as f32).clamp(metrics::SPACE_8.as_f32(), max.as_f32()))
        };
        div()
            .id(("pv-image", ix))
            .debug_selector(|| "pv-image-placeholder".to_string())
            .role(Role::Image)
            .aria_label(SharedString::from(image.alt.clone()))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(metrics::SPACE_3)
            .max_w_full()
            .min_h(metrics::SPACE_10)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            // design: allow the picture's own size in pixels, kept inside the media box
            .when_some(side(image.width, metrics::LAYOUT_MEDIA_WIDTH), |d, w| {
                d.w(px(w))
            })
            // design: allow the picture's own size in pixels, kept inside the media box
            .when_some(side(image.height, metrics::LAYOUT_MEDIA_HEIGHT), |d, h| {
                d.h(px(h))
            })
            .rounded(metrics::radius_md())
            .border(metrics::border_width_hairline())
            .border_color(self.colors.border)
            .bg(self.tokens.bg_sunken)
            .text_size(metrics::font_size_xs())
            .text_color(self.colors.text_muted)
            .overflow_hidden()
            .child(
                Icon::new(IconName::Image)
                    .size(metrics::ICON_SIZE_SM)
                    .color(self.colors.text_muted),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(image.alt.clone())),
            )
    }

    fn icon(&self, ix: usize, icon: &IconBlock) -> Stateful<Div> {
        div()
            .id(("pv-icon", ix))
            .flex()
            .flex_none()
            .role(Role::Image)
            .aria_label(SharedString::from(icon.label.clone()))
            .child(
                Icon::new(icon_named(&icon.name))
                    .size(metrics::ICON_SIZE_SM)
                    .color(
                        icon.tone
                            .map_or(self.colors.text_muted, |t| self.tone_text(t)),
                    ),
            )
    }

    fn field_label(&self, label: &str) -> Div {
        div()
            .text_size(metrics::font_size_xs())
            .font_weight(metrics::font_weight_medium())
            .text_color(self.colors.text_muted)
            .child(SharedString::from(label.to_string()))
    }

    fn field(
        &self,
        ix: usize,
        id: &NodeId,
        field: &TextField,
        single_line: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        let input = self.ui.input(id, field, single_line, window, cx);
        let focus = gpui::Focusable::focus_handle(input.read(cx), cx);
        let focused = focus.is_focused(window);
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2)
            .child(self.field_label(&field.label))
            .child(
                // The same focus as the input, as a tab stop: Tab reaches the
                // field and the input takes the keys.
                div()
                    .id(("pv-field", ix))
                    .track_focus(&focus.clone().tab_stop(true))
                    .role(Role::TextInput)
                    .aria_label(SharedString::from(field.label.clone()))
                    .child(
                        controls::field_frame(focused, &self.colors, self.tokens.border_control)
                            .when(!single_line, |d| {
                                d.items_start().min_h(metrics::LAYOUT_TEXT_AREA_MIN)
                            })
                            .child(input),
                    ),
            )
    }

    fn choice(&self, id: &NodeId, select: &SelectInput) -> Option<String> {
        let tree = FieldValue::Choice(select.value.clone().unwrap_or_default());
        match self.ui.value(id, &tree) {
            FieldValue::Choice(v) if select.options.iter().any(|o| o.value == v) => Some(v),
            _ => None,
        }
    }

    /// What picking `value` does: the host shows it at once and the plugin
    /// is told.
    fn pick(
        &self,
        id: &NodeId,
        select: &SelectInput,
        value: &str,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let (ui, on_event, node) = (self.ui.clone(), self.on_event.clone(), id.clone());
        let tree = FieldValue::Choice(select.value.clone().unwrap_or_default());
        let value = value.to_string();
        move |window, cx| {
            ui.set_value(&node, tree.clone(), FieldValue::Choice(value.clone()));
            ui.set_open_select(None);
            ui.changed(window, cx);
            on_event(
                ViewEvent::Change {
                    node: node.clone(),
                    value: FieldValue::Choice(value.clone()),
                },
                window,
                cx,
            );
        }
    }

    fn select(
        &self,
        ix: usize,
        id: &NodeId,
        select: &SelectInput,
        window: &mut Window,
        cx: &mut App,
    ) -> Stateful<Div> {
        let current = self.choice(id, select);
        let shown: SharedString = select
            .options
            .iter()
            .find(|o| Some(&o.value) == current.as_ref())
            .map(|o| o.label.clone().into())
            .unwrap_or_default();
        let open = self.ui.open_select().as_ref() == Some(id);
        let key = SharedString::from(format!("pv-{id}-trigger"));
        let toggle = {
            let (ui, node) = (self.ui.clone(), id.clone());
            move |window: &mut Window, cx: &mut App| {
                let open = ui.open_select().as_ref() == Some(&node);
                ui.set_open_select((!open).then(|| node.clone()));
                ui.changed(window, cx);
            }
        };
        let trigger = activate(
            settings_controls::select_trigger(key.clone(), shown, open, &self.colors)
                .role(Role::ComboBox)
                .aria_label(SharedString::from(select.label.clone()))
                .aria_expanded(open),
            toggle,
        );
        let options = open.then(|| {
            select
                .options
                .iter()
                .enumerate()
                .map(|(i, o)| {
                    activate(
                        settings_controls::select_option(
                            SharedString::from(format!("pv-{id}-option-{i}")),
                            SharedString::from(o.label.clone()),
                            Some(&o.value) == current.as_ref(),
                            &self.colors,
                        ),
                        self.pick(id, select, &o.value),
                    )
                })
                .collect::<Vec<_>>()
        });
        let dismiss = {
            let ui = self.ui.clone();
            move |window: &mut Window, cx: &mut App| {
                ui.set_open_select(None);
                ui.changed(window, cx);
            }
        };
        div()
            .id(("pv-select", ix))
            .flex()
            .flex_col()
            .flex_none()
            .gap(metrics::SPACE_2)
            .child(self.field_label(&select.label))
            .child(settings_controls::select(
                key,
                trigger,
                options,
                &self.colors,
                dismiss,
                window,
                cx,
            ))
    }

    fn segmented(&self, ix: usize, id: &NodeId, select: &SelectInput) -> Stateful<Div> {
        let current = self.choice(id, select);
        let segments = select.options.iter().enumerate().map(|(i, o)| {
            activate(
                settings_controls::segment(
                    SharedString::from(format!("pv-{id}-segment-{i}")),
                    SharedString::from(o.label.clone()),
                    Some(&o.value) == current.as_ref(),
                    &self.colors,
                ),
                self.pick(id, select, &o.value),
            )
        });
        settings_controls::segmented_group(
            SharedString::from(format!("pv-segmented-{ix}")),
            SharedString::from(select.label.clone()),
            segments.collect::<Vec<_>>(),
            &self.colors,
        )
    }

    fn toggle(&self, ix: usize, id: &NodeId, toggle: &ToggleInput, switch: bool) -> Stateful<Div> {
        let tree = FieldValue::Toggle(toggle.checked);
        let on = matches!(self.ui.value(id, &tree), FieldValue::Toggle(true));
        let (ui, on_event, node) = (self.ui.clone(), self.on_event.clone(), id.clone());
        let flip = move |window: &mut Window, cx: &mut App| {
            ui.set_value(&node, tree.clone(), FieldValue::Toggle(!on));
            ui.changed(window, cx);
            on_event(
                ViewEvent::Change {
                    node: node.clone(),
                    value: FieldValue::Toggle(!on),
                },
                window,
                cx,
            );
        };
        let toggled = if on {
            gpui::accesskit::Toggled::True
        } else {
            gpui::accesskit::Toggled::False
        };
        let label = SharedString::from(toggle.label.clone());
        let control = if switch {
            settings_controls::switch(
                format!("pv-{id}-control"),
                on,
                &self.colors,
                self.tokens.switch_thumb,
            )
            .role(Role::Switch)
            .aria_label(label.clone())
            .aria_toggled(toggled)
        } else {
            controls::check_box(
                ("pv-check-mark", ix),
                on,
                &self.colors,
                self.tokens.border_control,
            )
            .id(("pv-check", ix))
            .cursor_pointer()
            .tab_stop(true)
            .focusable()
            .focus_visible(controls::focus_style(&self.colors))
            .role(Role::CheckBox)
            .aria_label(label.clone())
            .aria_toggled(toggled)
        };
        div()
            .id(("pv-toggle", ix))
            .flex()
            .flex_none()
            .max_w_full()
            .items_center()
            .gap(metrics::SPACE_4)
            .child(activate(control, flip))
            .child(div().min_w_0().child(label))
    }

    fn button(
        &self,
        ix: usize,
        id: Option<&NodeId>,
        button: &ButtonBlock,
        form: Option<&NodeId>,
    ) -> Stateful<Div> {
        // A button without an id cannot say what was clicked.
        let busy = id.is_some_and(|id| self.ui.0.borrow().pending.as_ref() == Some(id));
        // A busy button stays focusable (the keyboard keeps its place) but
        // does nothing until the call finished.
        let enabled = !button.disabled && id.is_some();
        let active = enabled && !busy;
        let label = SharedString::from(button.label.clone());
        let key = ("pv-button", ix);
        let (frame, spin) = match button.look {
            ButtonLook::Primary => (
                controls::button(key, label, ButtonKind::Primary, enabled, &self.colors),
                self.colors.text_on_accent,
            ),
            ButtonLook::Default => (
                controls::button(key, label, ButtonKind::Secondary, enabled, &self.colors),
                self.colors.text_muted,
            ),
            ButtonLook::Danger => (
                controls::danger_button(key, label, enabled, &self.theme),
                self.tokens.danger_text,
            ),
            ButtonLook::Ghost => {
                // A clickable card is tinted with `element_hover` under the
                // pointer, so its ghost buttons hover one step stronger.
                let hover = if self.framed.is_some() {
                    self.colors.element_selected
                } else {
                    self.colors.element_hover
                };
                (
                    controls::button(key, label, ButtonKind::Secondary, enabled, &self.colors)
                        .bg(gpui::transparent_black())
                        .border_color(gpui::transparent_black())
                        .text_color(if enabled {
                            self.colors.text_muted
                        } else {
                            controls::dimmed(self.colors.text_muted, self.colors.opacity)
                        })
                        .when(active, |d| d.hover(move |d| d.bg(hover))),
                    self.colors.text_muted,
                )
            }
        };
        let name: SharedString = if busy {
            self.ui.busy_name(&button.label, &self.l)
        } else {
            crate::a11y::disabled_label(button.label.clone(), !enabled, &self.l)
        };
        let frame = small(frame)
            .flex_none()
            .role(Role::Button)
            .aria_label(name)
            // The spinner takes the label's place: the label stays laid out
            // (invisible) so the button keeps its width.
            .when(busy, |d| {
                d.relative()
                    .cursor_default()
                    .text_color(gpui::transparent_black())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                Spinner::new(
                                    ("pv-busy-spinner", ix),
                                    t!(self.l, "plugin-view-loading").into_owned(),
                                    metrics::ICON_SIZE_MD,
                                )
                                .color(spin)
                                // The button's own label says it is busy.
                                .decorative(),
                            ),
                    )
            });
        let frame = match id.and_then(|id| self.ui.button_focus(id)) {
            Some(focus) if enabled => frame.track_focus(&focus),
            _ => frame,
        };
        let Some(id) = id.filter(|_| active) else {
            return frame;
        };
        match form {
            Some(form) => {
                let (ui, on_event, form) = (self.ui.clone(), self.on_event.clone(), form.clone());
                let fields = self.form_fields(&form);
                let pressed = id.clone();
                activate(frame, move |window, cx| {
                    let mut values: Vec<(NodeId, FieldValue)> = fields
                        .iter()
                        .filter_map(|(node, tree)| {
                            let value = match tree {
                                FieldValue::Text(_) => {
                                    FieldValue::Text(ui.input_text(node, cx).unwrap_or_default())
                                }
                                other => ui.value(node, other),
                            };
                            // An unpicked choice has no value to send.
                            (!matches!(&value, FieldValue::Choice(v) if v.is_empty()))
                                .then(|| (node.clone(), value))
                        })
                        .collect();
                    // Last, after the fields: which button submitted. A form
                    // with several buttons tells them apart by it.
                    values.push((pressed.clone(), FieldValue::Toggle(true)));
                    on_event(
                        ViewEvent::Submit {
                            form: form.clone(),
                            values,
                        },
                        window,
                        cx,
                    );
                })
            }
            None => activate(frame, self.send(ViewEvent::Click(id.clone()))),
        }
    }

    /// The fields under the form `form`, each with the value the tree gives it.
    fn form_fields(&self, form: &NodeId) -> Vec<(NodeId, FieldValue)> {
        let Some(root) = self
            .tree
            .nodes
            .iter()
            .position(|n| n.id.as_ref() == Some(form) && matches!(n.kind, NodeKind::Form))
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut stack = vec![root];
        while let Some(ix) = stack.pop() {
            stack.extend(self.kids[ix].iter().rev());
            let node = &self.tree.nodes[ix];
            let Some(id) = &node.id else { continue };
            let value = match &node.kind {
                NodeKind::Input(f) | NodeKind::Textarea(f) => FieldValue::Text(f.value.clone()),
                NodeKind::Checkbox(t) | NodeKind::Switch(t) => FieldValue::Toggle(t.checked),
                NodeKind::Select(s) | NodeKind::Segmented(s) => {
                    FieldValue::Choice(s.value.clone().unwrap_or_default())
                }
                _ => continue,
            };
            out.push((id.clone(), value));
        }
        out
    }

    /// A conversation or person picker: not supported yet, so a disabled
    /// field that says what it would ask for.
    fn picker(&self, ix: usize, picker: &Picker) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(metrics::SPACE_2)
            .child(self.field_label(&picker.label))
            .child(
                controls::field_frame(
                    false,
                    &self.colors,
                    controls::dimmed(self.tokens.border_control, self.colors.opacity),
                )
                .id(("pv-picker", ix))
                .role(Role::ComboBox)
                .aria_label(crate::a11y::disabled_label(
                    picker.label.clone(),
                    true,
                    &self.l,
                ))
                .bg(self.tokens.bg_sunken)
                .text_size(metrics::font_size_sm())
                .text_color(self.tokens.text_subtle)
                .child(t!(self.l, "plugin-view-picker-unsupported").into_owned()),
            )
    }

    fn callout(&self, callout: &CalloutBlock) -> Div {
        let (soft, text) = self.tone_soft(callout.tone);
        let icon = match callout.tone {
            Tone::Success => IconName::CheckCircle,
            Tone::Warning | Tone::Danger => IconName::Alert,
            Tone::Accent | Tone::Info | Tone::Muted => IconName::Info,
        };
        div()
            .debug_selector(|| "pv-callout".into())
            .flex()
            .items_start()
            .gap(metrics::SPACE_4)
            .px(metrics::SPACE_5)
            .py(metrics::SPACE_4)
            .rounded(metrics::radius_md())
            .bg(soft)
            .child(
                div()
                    .flex_none()
                    .pt(metrics::SPACE_1)
                    .child(Icon::new(icon).size(metrics::ICON_SIZE_MD).color(text)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(metrics::SPACE_1)
                    .children(callout.title.as_ref().map(|title| {
                        div()
                            .font_weight(metrics::font_weight_semibold())
                            .child(SharedString::from(title.clone()))
                    }))
                    .child(
                        div()
                            .text_size(metrics::font_size_sm())
                            .child(SharedString::from(callout.text.clone())),
                    ),
            )
    }

    fn empty(&self, empty: &EmptyBlock) -> Div {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(metrics::SPACE_2)
            .py(metrics::SPACE_8)
            .child(
                div()
                    .font_weight(metrics::font_weight_semibold())
                    .child(SharedString::from(empty.title.clone())),
            )
            .children(empty.text.as_ref().map(|text| {
                div()
                    .text_size(metrics::font_size_xs())
                    .text_color(self.colors.text_muted)
                    .child(SharedString::from(text.clone()))
            }))
    }
}

/// Text nodes: a line of their own in a column, their content's width in a row.
fn is_text(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Heading(_) | NodeKind::Text(_) | NodeKind::Label(_) | NodeKind::Caption(_)
    )
}

/// The small tag that names the plugin behind a card or a panel.
pub(crate) fn plugin_tag(name: &SharedString, theme: &Theme, l: &i18n::Localizer) -> Stateful<Div> {
    let label: SharedString = t!(l, "plugin-tag-label", name = name.to_string())
        .into_owned()
        .into();
    div()
        .id("plugin-tag")
        .debug_selector(|| "plugin-tag".into())
        .flex()
        .flex_none()
        .items_center()
        .max_w_full()
        .px(metrics::SPACE_3)
        .py(px(1.0))
        .rounded(metrics::radius_2xs())
        .bg(theme.colors().accent_soft)
        .text_color(parla_tokens(theme).accent_soft_text)
        .text_size(metrics::font_size_3xs())
        .font_weight(metrics::font_weight_semibold())
        .role(Role::Label)
        .aria_label(label.clone())
        .tooltip(crate::reactions::tooltip_shared(label))
        .child(div().min_w_0().truncate().child(name.clone()))
}

/// A link as a card header shows it: host and path, without the scheme,
/// a leading `www.` or a trailing slash.
pub fn display_url(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let rest = rest.strip_prefix("www.").unwrap_or(rest);
    rest.trim_end_matches('/').to_string()
}

/// The lines a file link's preview shows, for the code viewer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviewCode {
    /// The file's name, from the link: the viewer's title and language.
    pub name: String,
    pub text: String,
    /// The file's number for the first line.
    pub first_line: usize,
}

/// The file a link names, when its last path segment has a code language's
/// extension (`.../src/theme.rs#L9-L11` names `theme.rs`). Allocates nothing.
fn linked_file(url: &str) -> Option<&str> {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.split(['#', '?']).next()?;
    let (_, name) = path.rsplit_once('/')?;
    crate::snippet::language_for_name(name).map(|_| name)
}

/// A line written as `<number>  <code>` (right-aligned number, two spaces).
fn numbered(line: &str) -> Option<(usize, &str)> {
    let t = line.trim_start();
    let digits = t.len() - t.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let n: usize = t[..digits].parse().ok()?;
    let body = t[digits..].strip_prefix("  ")?;
    Some((n, body))
}

/// The first code block of `tree`.
fn first_code(tree: &ViewTree) -> Option<&CodeBlock> {
    tree.nodes.iter().find_map(|n| match &n.kind {
        NodeKind::Code(code) => Some(code),
        _ => None,
    })
}

/// Whether a card for `url` drawing `tree` offers the code viewer: the link
/// names a code file and the card shows its code. Allocates nothing.
pub fn offers_code(url: &str, tree: &ViewTree) -> bool {
    linked_file(url).is_some() && first_code(tree).is_some()
}

/// What "Open in code viewer" opens for a card of `url` drawing `tree`.
/// A block without its own numbers whose every line starts with a number
/// in order (a selection past line 1 written that way) loses them, and the
/// first one becomes the viewer's first line number.
pub fn preview_code(url: &str, tree: &ViewTree) -> Option<PreviewCode> {
    let name = linked_file(url)?;
    let code = first_code(tree)?;
    let stripped = (!code.line_numbers)
        .then(|| {
            let lines: Vec<(usize, &str)> =
                code.text.lines().map(numbered).collect::<Option<_>>()?;
            let first = lines.first()?.0;
            lines
                .iter()
                .enumerate()
                .all(|(i, (n, _))| *n == first + i)
                .then(|| {
                    let body: Vec<&str> = lines.iter().map(|(_, b)| *b).collect();
                    (body.join("\n"), first)
                })
        })
        .flatten();
    let (text, first_line) = stripped.unwrap_or_else(|| (code.text.clone(), 1));
    Some(PreviewCode {
        name: name.to_string(),
        text,
        first_line,
    })
}

/// Widest a link preview card gets (the board draws 620).
const PREVIEW_MAX_W: gpui::Pixels = metrics::LAYOUT_SWITCHER_WIDTH;

/// The list a whole preview card acts for: a selectable list of one row that
/// is the first thing in the tree. Gives its node, its id and the row's name.
fn card_row(tree: &ViewTree) -> Option<(usize, &NodeId, String)> {
    let kids = children(tree)?;
    let &list = kids[0].first()?;
    let node = &tree.nodes[list];
    let NodeKind::List(block) = &node.kind else {
        return None;
    };
    let &[row] = kids[list].as_slice() else {
        return None;
    };
    let id = node.id.as_ref().filter(|_| block.selectable)?;
    let mut text = Vec::new();
    row_text(tree, &kids, row, 0, &mut text);
    Some((list, id, text.join(", ")))
}

/// A plugin with nothing to show for a link answers a lone empty column:
/// no card is drawn for it.
pub(crate) fn draws_nothing(state: &crate::timeline::LinkPreviewState) -> bool {
    matches!(state, crate::timeline::LinkPreviewState::Ready(tree)
        if tree.header.is_none()
            && matches!(tree.nodes.as_slice(), [node] if node.kind == NodeKind::Column))
}

/// A link preview under a message: the frame with the link and the
/// plugin's tag, then the plugin's tree, a skeleton of fixed height while
/// it loads, or one muted line when it failed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn link_preview_card(
    preview: &crate::timeline::LinkPreview,
    ui: &ViewUi,
    on_event: OnViewEvent,
    on_open_code: Option<OnOpenCode>,
    theme: &Theme,
    l: &i18n::Localizer,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    use crate::timeline::LinkPreviewState;
    let colors = theme.colors();
    let tokens = parla_tokens(theme);
    let head = div()
        .flex()
        .items_center()
        .gap(metrics::SPACE_4)
        .px(metrics::SPACE_5)
        .pt(metrics::SPACE_4)
        .text_size(metrics::font_size_xs())
        .text_color(tokens.text_subtle)
        .child(
            Icon::new(IconName::Link)
                .size(metrics::ICON_SIZE_SM)
                .color(tokens.text_subtle),
        )
        .child(
            div()
                .debug_selector(|| "link-preview-url".into())
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(crate::live_settings::code_font(cx))
                .child(display_url(&preview.url)),
        )
        .child(plugin_tag(&preview.plugin, theme, l));
    let body = div()
        .px(metrics::SPACE_5)
        .pt(metrics::SPACE_3)
        .pb(metrics::SPACE_5);
    let row = match &preview.state {
        LinkPreviewState::Ready(tree) => card_row(tree),
        _ => None,
    };
    let framed = row.as_ref().map(|(list, ..)| *list);
    let focus = ui.preview_focus(
        match &preview.state {
            LinkPreviewState::Ready(tree) => Some(tree),
            _ => None,
        },
        window,
        cx,
    );
    let select = row.map(|(_, id, name)| {
        let event = ViewEvent::Select {
            node: id.clone(),
            index: 0,
        };
        (event, on_event.clone(), SharedString::from(name))
    });
    let body = match &preview.state {
        LinkPreviewState::Ready(tree) => body
            .child(render(tree, framed, ui, on_event, window, cx))
            .children(on_open_code.map(|open| open_code_button(open, colors, l))),
        LinkPreviewState::Loading => body.child(
            div()
                .id("link-preview-loading")
                .debug_selector(|| "link-preview-loading".into())
                .flex()
                .items_start()
                .gap(metrics::SPACE_3)
                .h(metrics::SPACE_12)
                .overflow_hidden()
                .child(
                    Spinner::new(
                        "link-preview-spinner",
                        t!(l, "plugin-preview-loading").into_owned(),
                        metrics::ICON_SIZE_SM,
                    )
                    .color(colors.text_muted),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(skeleton(parla_tokens(theme).bg_skeleton)),
                ),
        ),
        LinkPreviewState::Failed(why) => body.child(
            div()
                .debug_selector(|| "link-preview-failed".into())
                .truncate()
                .text_size(metrics::font_size_xs())
                .text_color(colors.text_muted)
                .child(if why.is_empty() {
                    SharedString::from(t!(l, "plugin-preview-failed").into_owned())
                } else {
                    why.clone()
                }),
        ),
    };
    let sel = format!("link-preview-{}", preview.view);
    let card = div()
        .id(SharedString::from(sel.clone()))
        .debug_selector(move || sel.clone())
        .flex()
        .flex_col()
        .mt(metrics::SPACE_2)
        .w_full()
        .max_w(PREVIEW_MAX_W)
        .overflow_hidden()
        .rounded(metrics::radius_lg())
        .border(metrics::border_width_hairline())
        .border_color(colors.border)
        .bg(colors.surface_background)
        .child(head)
        .child(body);
    let Some((event, on_event, name)) = select else {
        return card
            .track_focus(&focus)
            .focus_visible(controls::focus_style(colors));
    };
    let hover = colors.element_hover;
    activate(
        card.cursor_pointer()
            .track_focus(&focus.tab_stop(true))
            .focus_visible(controls::focus_style(colors))
            .hover(move |d| d.bg(hover))
            .role(Role::Button)
            .aria_label(name),
        move |window, cx| on_event(event.clone(), window, cx),
    )
}

/// "Open in code viewer" under a file link's card (board GithubPreview).
fn open_code_button(open: OnOpenCode, colors: &ThemeColors, l: &i18n::Localizer) -> Div {
    let label = SharedString::from(t!(l, "plugin-preview-open-code").into_owned());
    let frame = small(controls::button_frame(
        "link-preview-open-code",
        ButtonKind::Secondary,
        true,
        colors,
    ))
    .debug_selector(|| "link-preview-open-code".into())
    .flex_none()
    .flex()
    .items_center()
    .gap(metrics::SPACE_2)
    .role(Role::Button)
    .aria_label(label.clone())
    .child(
        Icon::new(IconName::Code)
            .size(metrics::ICON_SIZE_SM)
            .color(colors.text_muted),
    )
    .child(label);
    div()
        .flex()
        .pt(metrics::SPACE_3)
        .child(activate(frame, move |window, cx| open(window, cx)))
}

/// Node kinds that take a share of a row's line instead of their own width.
fn is_block(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Column
            | NodeKind::Row
            | NodeKind::Grid(_)
            | NodeKind::Card
            | NodeKind::Divider
            | NodeKind::Tabs(_)
            | NodeKind::Split(_)
            | NodeKind::Code(_)
            | NodeKind::Diff(_)
            | NodeKind::Table(_)
            | NodeKind::List(_)
            | NodeKind::Tree(_)
            | NodeKind::Progress(_)
            | NodeKind::Input(_)
            | NodeKind::Textarea(_)
            | NodeKind::Form
            | NodeKind::ConversationPicker(_)
            | NodeKind::UserPicker(_)
            | NodeKind::Callout(_)
            | NodeKind::Empty(_)
            | NodeKind::Skeleton
    )
}

/// The small button size (the board's `btn-sm`).
fn small(el: Stateful<Div>) -> Stateful<Div> {
    el.min_h(metrics::LAYOUT_TITLEBAR_BUTTON)
        .px(metrics::SPACE_5)
        .py(metrics::SPACE_0)
        .rounded(metrics::radius_sm())
        .text_size(metrics::font_size_xs())
}

/// Placeholder bars for content that is on its way.
/// The bars are the loading skeleton's (`load_state`), in `bg.skeleton`.
pub(crate) fn skeleton(fill: gpui::Hsla) -> Div {
    let bar = |width: f32| crate::load_state::bar(width, metrics::SPACE_5, fill);
    div()
        .debug_selector(|| "pv-skeleton".into())
        .flex()
        .flex_col()
        .gap(metrics::SPACE_4)
        .child(bar(0.6))
        .child(bar(0.85))
        .child(bar(0.4))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(parent: Option<u32>, kind: NodeKind) -> Node {
        Node {
            id: None,
            parent,
            kind,
        }
    }

    #[test]
    fn children_follow_the_parent_indexes() {
        let tree = ViewTree {
            nodes: vec![
                node(None, NodeKind::Column),
                node(Some(0), NodeKind::Row),
                node(Some(1), NodeKind::Spinner),
                node(Some(0), NodeKind::Divider),
            ],
            header: None,
        };
        assert_eq!(
            children(&tree),
            Some(vec![vec![1, 3], vec![2], vec![], vec![]])
        );
    }

    #[test]
    fn a_tree_with_bad_parents_is_not_drawable() {
        assert!(!is_drawable(&ViewTree::default()));
        // The root names a parent.
        assert!(!is_drawable(&ViewTree {
            nodes: vec![node(Some(0), NodeKind::Column)],
            header: None,
        }));
        // A second node without a parent.
        assert!(!is_drawable(&ViewTree {
            nodes: vec![node(None, NodeKind::Column), node(None, NodeKind::Row)],
            header: None,
        }));
        // A parent that comes after its child, or is the node itself.
        assert!(!is_drawable(&ViewTree {
            nodes: vec![node(None, NodeKind::Column), node(Some(1), NodeKind::Row)],
            header: None,
        }));
        assert!(!is_drawable(&ViewTree {
            nodes: vec![node(None, NodeKind::Column), node(Some(7), NodeKind::Row)],
            header: None,
        }));
    }

    #[test]
    fn unknown_icon_names_draw_the_plugin_icon() {
        assert_eq!(icon_named("pull-request"), IconName::Layers);
        assert_eq!(icon_named("panel-right"), IconName::PanelRight);
        assert_eq!(icon_named("no-such-icon"), IconName::Plug);
    }
}

# Split view: panes in one window

Status: approved by the owner (PAR-159). No product code yet; implementation follows the plan below.

Parla's main window shows one thing in its centre: a conversation, or a
screen such as Threads or Reminders, with an optional right panel. This
design turns the centre into a **tree of panes**, like a terminal with split
panes: ⌘D splits the focused pane to the right, ⌘⇧D splits it down, ⌘W closes
it, ⌘⌥ and an arrow move focus, and dividers drag to resize. Each pane holds a
conversation, a thread, a screen, or any of those from another workspace.

With one pane (the default, and what every existing user has) the window
looks and costs exactly what it does today.

## Goals

- Read and write in two or more conversations side by side without pop-out
  windows: a channel and a DM, a channel and one of its threads, two
  workspaces.
- Every action that opens something (sidebar, ⌘K, links, notifications,
  history) has one obvious target: the focused pane.
- Keyboard first: split, close, move focus and resize without a mouse; screen
  readers know which pane they are in.
- No new idle work and a hard cap on panes, so memory stays inside the
  budgets in `apps/desktop/tests/perf_budget.toml`.

## Non-goals

- Tabs inside a pane, or dragging panes between main windows. A pane moves to
  a window of its own and back with Pop Out and Move Back (see "Pop a pane
  out and back").
- Splitting the sidebar or the rail. They stay window chrome.
- The same conversation in two panes of one window (see "Opening something
  already shown").
- Web and mobile clients. The tree model is GPUI-free and could be reused,
  but only the desktop is in scope.

## How the window works today

| Piece | Where | What it assumes |
|---|---|---|
| `RootView` | `apps/desktop/src/root_view.rs` (`struct RootView`, about 8,200 lines) | one `Ready` per window |
| `Ready` | same file | one session, one sidebar, one `chat: Option<Chat>`, one `right: Option<RightPanel>`, one `collection`, one `pins` |
| `Chat` | same file; the pop-out builds the same parts through `root_view/chat_pane.rs` (`ChatPane::new`) | timeline, composer, bookmarks bar, live call bar, Files and Canvas tabs |
| `RightPanel` | same file | one of Search, Profile, Group, Details, Thread (`ThreadPanel`), Plugin; opening one replaces the other |
| focus cycle | `RootView::focus_cycle`, `Pane` enum (Rail, Sidebar, Timeline, Composer, RightPanel), F6 / ⇧F6 | one timeline, one composer |
| what is open | `WorkspaceSession::selected` and `open`, domain `WorkspaceState::opened`, `main_marker` and `popout_markers` | one open conversation in the main view per workspace |
| read state | timeline reports `session.focus(conversation, at_bottom, window_active)` (`components/src/timeline.rs`), domain `unread::focus` | one focused conversation per workspace |
| pop-outs | `apps/desktop/src/popout.rs`, `session.open_unfocused` | already show a second conversation of a workspace without moving its selection |
| workspace per window | `Workspaces::shown_in(window_id)`, `RootView::window_for(ws)` forwards navigation to the window that shows `ws` | one workspace per main window |
| lean mode | `Workspaces::popouts` keeps a workspace awake while a pop-out holds it | holders are windows |
| persistence | `window_state.rs` (`main.json`: workspace, bounds, sidebar; `PopOutTarget` for pop-outs), `last_open.rs` (last conversation per workspace in its store) | one centre per window |
| sidebar resize | `components/src/sidebar_handle.rs` | a splitter with role, keyboard resize, double-click reset: the model for pane dividers |

The pop-out path is the proof that the rest of the app copes with a
conversation shown outside the session's selection: `ChatPane` plus
`open_unfocused` already work. Split panes generalise that inside one window.

## Model

### The tree

A window's centre is a binary tree. Leaves are panes; inner nodes split their
area in two along one axis, with a ratio.

```rust
// apps/desktop/src/split/tree.rs (new, GPUI-free, unit tested)
pub struct PaneId(u32);              // unique in the window, never reused

pub enum Axis { Row, Column }       // Row: side by side (⌘D). Column: stacked (⌘⇧D).

pub enum Node {
    Leaf(PaneId),
    Split { axis: Axis, ratio: f32, first: Box<Node>, second: Box<Node> },
}

pub struct Tree {
    root: Node,
    focused: PaneId,
    zoomed: Option<PaneId>,         // ⌘⌥Enter: one pane fills the centre
    next_id: u32,
}

impl Tree {
    pub fn split(&mut self, axis: Axis) -> Result<PaneId, Full>;   // splits `focused`, focuses the new pane
    pub fn close(&mut self, id: PaneId) -> Closed;                 // sibling takes the space; LastPane when one is left
    pub fn neighbour(&self, from: PaneId, dir: Dir, rects: &Rects) -> Option<PaneId>;
    pub fn resize(&mut self, divider: DividerId, ratio: f32, area: Size, min: Size) -> Option<f32>; // clamps to the minimum sizes
    pub fn equalize(&mut self);
    pub fn leaves(&self) -> impl Iterator<Item = PaneId>;          // reading order: left to right, top to bottom
}
```

Why binary and not n-ary: splitting and closing are local (replace a leaf
with a split, replace a split with its other child), resize moves one ratio,
and equalize is a single walk. Terminal split panes use the same shape.

`neighbour` is geometric: from the focused pane's rectangle, the pane whose
facing edge touches it and whose centre is nearest along the other axis. Ties
go to the pane focused most recently, so ⌘⌥→ then ⌘⌥← returns where you were.

### What a pane holds

```rust
pub enum PaneContent {
    Empty,                                                // a fresh split, before anything is picked
    Conversation { ws: WorkspaceKey, id: ConversationId },
    Thread { ws: WorkspaceKey, root: MessageId },
    Screen { ws: WorkspaceKey, screen: Screen },          // Threads, Later, Scheduled, Reminders, Drafts,
                                                          // People, Files, Catch up, All unreads ...
}
```

This extends `PopOutTarget` (which has `Conversation` and `Thread`) with
`Screen` and `Empty`; both enums share the serde helpers in
`window_state.rs`. Every pane carries its own workspace key, which is what
lets one window show two workspaces.

The view side is a GPUI entity per pane:

```rust
// apps/desktop/src/split/pane.rs
pub(crate) struct PaneView {
    id: PaneId,
    content: PaneContent,
    session: Option<Entity<WorkspaceSession>>,
    chat: Option<Chat>,                   // moved out of `Ready`
    collection: Option<CollectionPane>,   // moved out of `Ready`
    pins: Option<PinsPane>,               // moved out of `Ready`
    right: Option<RightPanel>,            // moved out of `Ready`: each pane has its own right panel
    focus: FocusHandle,                   // the pane's own handle, contains timeline, composer, right panel
}
```

`Ready` keeps what is window chrome: the sidebar, the session the sidebar
shows, the window-level overlays (switcher, command palette, menus, dialogs)
and the call pill. `RootView` gains `tree: Tree` and
`panes: HashMap<PaneId, Entity<PaneView>>`.

### The focused pane is the window's "current"

Everything that today reads "the window's conversation" reads "the focused
pane's content":

- **Sidebar and rail** show the focused pane's workspace and highlight its
  conversation. Moving focus to a pane of another workspace switches the
  sidebar (the sidebar entity per session is cached, as today on a rail
  switch, so this is a swap, not a rebuild).
- **`WorkspaceSession::selected`** is the conversation of the focused pane
  of that workspace. The conversations of the other panes are held, not
  opened: `Input::ShowInPanes` lists them after every split, focus move and
  close, and their windows stay loaded until the next list. A pop-out keeps
  its own hold (`open_unfocused`, `close_unfocused`), so either can go first.
- **Titlebar** shows the focused pane's conversation name.
- **History** (⌘[ / ⌘]): one history per pane. Back in a pane goes back in
  that pane. A window-level history would jump focus between panes, which is
  surprising. So Back and Forward skip a conversation that a pane already
  shows, this one included, and the entry stays for later.

## Keys and menus

Defaults per platform (`assets/keymaps/default-{macos,linux,windows}.json`).
Actions live in the `pane` namespace, so users can rebind them.

| Action | macOS | Linux / Windows | Notes |
|---|---|---|---|
| `pane::SplitRight` | ⌘D | Ctrl+Alt+D | free today on every platform (macOS `ctrl-d` is the composer's emacs delete and stays) |
| `pane::SplitDown` | ⌘⇧D | Ctrl+Alt+Shift+D | on macOS, `workspace::PauseNotifications` moves from ⌘⇧D to ⌘⌥⇧D (decision 1) |
| `pane::Close` | ⌘W | Ctrl+W | closes the focused pane; with one pane left, closes the window (today's `app::CloseWindow`) |
| `pane::FocusLeft/Right/Up/Down` | ⌘⌥ ←→↑↓ | Ctrl+Alt arrows | not bound today; checked against the `TextInput` and `Composer` contexts |
| `pane::ResizeLeft/Right/Up/Down` | ⌘⌥⇧ ←→↑↓ | Ctrl+Alt+Shift arrows | moves the nearest divider by one step (`SPACE_32`) |
| `pane::Equalize` | ⌘⌥= | Ctrl+Alt+= | all ratios to 0.5 |
| `pane::ToggleZoom` | ⌘⌥Enter | Ctrl+Alt+Enter | the focused pane fills the centre; the others are not drawn. Not ⌘⇧Enter, which is Send later in the composer; moving the focus to another pane ends the zoom |
| `pane::PopOut` / `window::MoveToMainWindow` | ⌘⇧O | Ctrl+Shift+O | ⌘⇧O already pops out a conversation (`PopOutConversation`, `PopOutThread`); in a split it pops out the focused pane; in a pop-out it moves the window back as a pane |
| `picker::ConfirmInSplit` | ⌘Enter in ⌘K | Ctrl+Enter | opens the pick in a new pane to the right |
| F6 / ⇧F6 | unchanged | unchanged | cycle becomes rail, sidebar, then each pane in reading order (timeline, composer, right panel inside it) |

Linux and Windows cannot use Ctrl+D (it would shadow common text-field
habits in a chat app), hence Ctrl+Alt. The keymap docs page lists all of them.

A **View** menu (macOS menu bar, and the command palette everywhere) gets:
Split Right, Split Down, Close Pane, Zoom Pane, Equalize Panes, Focus Next
Pane. The conversation context menu in the sidebar and the timeline's message
actions get **Open in Split** (right of the focused pane).

Mouse: ⌥-click a sidebar row or a search hit opens it in a new split to the
right; a middle click does the same on Linux and Windows.

## Opening things: routing

One rule: **opening targets the focused pane** of the window the action came
from. The cases:

| Source | Today | With panes |
|---|---|---|
| Sidebar row, ⌘K Enter, Threads/Later row, search hit | `session.open(c)` in the window | the focused pane shows it |
| ⌥-click, ⌘K ⌘Enter, "Open in Split" | n/a | split right of the focused pane, then open there |
| Thread from a message (`TimelineEvent::OpenThread`) | right panel | the right panel of **that pane** (not the focused one: the click was in it) |
| "Open thread in split" (message menu) | pop-out only | split right of that pane with `PaneContent::Thread` |
| Notification, `parla://` link, permalink (`navigate`, `navigate_thread`) | `window_for(ws)` then the window's centre | a pane already showing the target, in any window, is focused; else the focused pane of the front main window. A listed workspace without a session: the pane waits for it and says so. A web permalink of such a workspace opens in the browser, since only a session knows its address |
| New direct message | n/a | a pane already showing the person's workspace is focused and shows it (as for a rail click, an empty pane does not count); else the focused pane switches to that workspace before the message opens |
| Rail click | switches the window's workspace | a pane already showing that workspace is focused; else the **focused pane** switches to that workspace's last conversation; the other panes stay |
| ⌘1..⌘9 | same as rail | same as rail |

**Opening something already shown.** If the target is already in another
pane of the same window, focus moves to that pane instead of opening a second
copy. Two copies of one conversation would mean two composers writing the
same draft (`DraftKey` is per conversation) and two read markers fighting
over the main view's one marker. The check is in `RootView::sync_chat`, which
every way to open a conversation ends in. The pop-out keeps its own rule (it may show a
conversation the main window also shows), unchanged.

**Empty pane.** ⌘D and ⌘⇧D create an `Empty` pane and open the ⌘K
destination switcher (PAR-157) targeted at it. It is the same switcher, not a
second picker: one index of destinations (conversations, threads, screens,
Settings pages, plugin panels, workspaces, people, and "Search messages for
..."). So anything ⌘K can reach can open in a pane: a pick that is a
conversation, thread or screen becomes the pane's `PaneContent`. The few
destinations that are not pane content (Settings, which has its own window,
and a workspace switch) behave as they do from ⌘K today, and the pane stays
empty. Escape leaves the pane empty; it shows the switcher's recent items (the
empty-query list PAR-157 defines) to click, and "Press ⌘K to open anything".
⌘W closes it. Until PAR-157 lands, the switcher lists conversations only; the
pane needs no change when it does, because the switcher's pick type is what
`PaneContent` is built from.

## Pop a pane out and back

Any pane can leave the window and become an independent window, and come
back:

- **Pop Out** (`pane::PopOut`, ⌘⇧O; the pane header menu; the command
  palette). The focused pane's content opens in a pop-out window and the pane
  closes, its sibling taking the space as with ⌘W. With one pane left, Pop
  Out opens the window and leaves the main window's pane on the
  conversation, which is today's pop-out behaviour. An `Empty` pane cannot pop
  out (the action is disabled).
- **Move Back** (`window::MoveToMainWindow`, ⌘⇧O in a pop-out; its title
  menu; the command palette). The pop-out closes and its content opens in a
  new pane split to the right of the focused pane of a main window: the one
  that already shows the workspace, else the front one. At the cap (4), or
  when the focused pane is too narrow to split, the content replaces the
  focused pane's content instead, with a notice saying which, so the action
  never fails for lack of room. A new pane ends a zoom, and a zoomed pane is
  judged by the width it has unzoomed. With no main window open, one opens. Unsent
  text in both a pane and the pop-out is joined: the pane's, a blank line,
  the pop-out's. Pop Out onto an open pop-out of the same content joins them
  the same way.
- **Independent window.** A popped-out pane is a pop-out window like the ones
  today, with its own size, position and persistence (`PopOutTarget` in
  `window_state.rs`). Pop-outs today hold a conversation or a thread; this
  adds `PopOutTarget::Screen`, so a screen pane pops out too. `PaneContent`
  and `PopOutTarget` share one enum (minus `Empty`), so moving content either
  way is a plain value copy.
- **What moves with it.** Unsent text moves through the draft store
  (`save_drafts` before, `restore_draft` after; the same path a workspace
  switch uses). The scroll position moves as the top visible message's id
  (`pending_reveal`), so the timeline reopens where it was. Views are rebuilt
  in the new window, not moved: GPUI views subscribe per window
  (`subscribe_in`), and rebuilding keeps that rule simple.
- **Read state.** A pop-out window reports focus for its conversation while
  it is the active window, as today. Moving back hands focus to the new pane.
- **Same conversation twice.** Moving back a conversation that a pane already
  shows focuses that pane and closes the pop-out (draft kept), following
  "Opening something already shown".

## Unread and read state

The domain keeps **one focused conversation per workspace**
(`unread::focus`), which is right: the user reads one thing at a time.

- Only the **focused pane's** timeline reports `session.focus(..)`, and only
  while the window is active. Today the timeline reports whenever it renders
  and scrolls; with panes it also needs to know whether its pane is focused.
  The pane passes `is_focused_pane` to the timeline when focus changes (one
  notify, no polling).
- A pane that is visible but not focused does **not** mark messages read.
  New messages there show the existing "N new messages" pill and the sidebar
  keeps the conversation bold. Focusing the pane at the bottom marks it read,
  the same rule as switching windows today: its timeline reports it, the focus
  move itself reads nothing, nor does a split or a close. A conversation the
  user marked unread stays so while a pane shows it, also when its pane gets
  the focus again; opening it (sidebar, ⌘K) reads it. This is the conservative choice:
  a split showing a busy channel must not silently clear it.
- A timeline whose pane loses the focus reports once with the window inactive,
  so nothing is read there while the focused pane is empty or has a thread or
  a screen alone. The session knows its selected conversation is not in the
  focused pane then (`set_selected_beside`), so its messages still notify.
- The new-messages marker is kept per holder (domain ticket T1 below, done):
  `main_marker` for the main view, taken afresh when it arrives from another
  conversation, and `popout_markers`, one per conversation held unfocused
  until `CloseUnfocused`, and `pane_markers`, one per pane without the focus
  until `ShowInPanes` lists others. `opened_marker` answers with the main
  view's, else the unfocused one, else the pane's; a pop-out reads
  `popout_marker`.
- Escape (`workspace::MarkConversationRead`) acts on the focused pane.
- The pane header shows an unread dot (shape, not colour alone: a filled
  circle plus the count) when its conversation has unread messages and it is
  not focused.

## Resizing

Dividers reuse the sidebar handle (`components::sidebar_handle`), generalised
to either orientation:

- A 1 px line in `border.default`; the hit strip is `SPACE_8` wide and sits
  centred over the line, cursor col-resize or row-resize.
- Hover and focus draw the line in `border.focus`.
- Drag moves the ratio; the panes never get smaller than the minimum
  (below). A drag past the minimum stops; it never collapses a pane (closing
  is ⌘W, explicit).
- Keyboard: the divider is a tab stop with role `Splitter`,
  `aria_orientation`, and a numeric value (the first pane's share in percent).
  Arrows move it by `SPACE_32`, Home and End go to the minimum and maximum,
  a double click or Enter resets it to 0.5. The `pane::Resize*` keys do the
  same from inside a pane.
- Ratios, not pixels, are stored: a window resize keeps proportions; the
  minimums still clamp.

Minimum sizes: width `LAYOUT_TIMELINE_MIN` (320) for a conversation, thread
or screen pane; height a new token `layout.split-min-height` (240, enough for
the header, three cozy rows and `LAYOUT_COMPOSER_MIN`). A split that cannot
fit two minimums in the focused pane is refused with a short notice ("Not
enough room to split") instead of producing panes too small to use.

## Right panel inside a pane

Each pane keeps its own right panel (thread, details, profile, search,
plugin), as the window does today, so a thread opens next to the message it
came from. When the pane is narrower than
`LAYOUT_CENTER_MIN + layout_detail_panel()` (800), the panel covers the pane's
timeline instead of squeezing it, with its existing close button and Escape
to return. One rule, no magic: wide panes show side by side, narrow ones
stack.

What is covered is not on screen: nothing in it is marked read, also when one
of its threads is what is opened, and it takes no keyboard focus: a panel that
comes over the focused composer (the window shrinks, an all-workspaces view
closes) takes the keyboard. Its new messages notify as in a conversation that
is not on screen. The thread that fills the focused pane, over its conversation
or alone in it, is on screen: its replies do not notify, unless they are also
sent to the channel (`set_thread_on_screen`). Opening the covered conversation closes the panel, so the
conversation is what is drawn. A screen (Threads, Later, a catch-up) keeps an
open thread beside it in a wide pane and closes it in a narrow one. A
conversation under a screen, the Files or canvas tab, or an all-workspaces view
is not marked read either, split or not.

Plugin panels host a native web view (`sync_plugin_web`); the platform view
is one per window today. At most one pane per window shows a plugin panel;
opening a second moves it (the first pane's panel closes). Revisit if users
ask.

## Close and merge

- ⌘W in a pane closes it; its sibling subtree takes the parent's whole area
  (the split node is replaced by the sibling). Focus goes to the pane that
  took the space (the nearest one, by the same geometric rule as `neighbour`).
- Closing a pane keeps unsent text: drafts are already saved per conversation
  (`save_drafts`, `DraftKey`); the pane calls `release_draft` as a
  workspace switch does today. No confirmation dialog.
- A conversation left, archived or deleted leaves every pane that shows it:
  the focused one moves to the next conversation, as without a split, and the
  others become empty. A message being edited there is dropped and the draft
  behind it kept, as on a switch of conversation.
- ⌘W and the focus keys do nothing while All unreads or a similar view hides
  the panes.
- The last pane is never closed by `pane::Close`; ⌘W then closes the window,
  which is exactly today's behaviour.
- Closing a split main window releases every conversation its panes hold and
  clears the selected-beside flag. Main windows are one per workspace, so this
  cannot release another main window's holds.
- "Merge" is closing: there are no tabs to merge into. Dragging the empty part
  of a pane's conversation header onto another pane swaps the two (T12);
  Escape cancels.

## Persistence

- `main.json` gains, per main window, an optional `panes` field: the tree
  (axis, ratio, children) with each leaf's `PaneContent` and the focused
  pane. Missing or unreadable means one pane, today's layout. Older versions
  ignore the unknown field (serde default), so a downgrade keeps working and
  just loses the split.
- An unknown `PaneContent` kind (a newer version wrote it) or a target that
  no longer exists (left channel, removed workspace) restores as `Empty`.
- `last_open` per workspace keeps meaning "the conversation of the focused
  pane of that workspace", so a single-pane restore is unchanged.
- Restore is lazy: the tree and every pane's header are built at launch,
  but a pane's timeline and composer are created only when it is first
  drawn (zoomed-away panes wait until unzoomed). Each restored pane's
  conversation is held with `ShowInPanes` except the focused one, which is
  opened.
- A pane whose workspace has no session (failed, signed out, still starting)
  keeps that workspace's key, says so whether focused or not, and fills when
  the session arrives. The quick switcher opens from it while any workspace
  has a session.
- Signing in again replaces a workspace's session. Each pane of it takes the
  new session (`RootView::kept`): a conversation stays, a thread alone is
  opened again, an empty pane stays empty. Screens and the panels beside a
  conversation close; a pane with a screen alone shows the selected
  conversation, or is empty when another pane shows it or the focused one is
  about to. Unsent text goes along (`carry_drafts`). The focus stays in a
  focused pane of that workspace; else it goes to another pane of it, and with
  none the focused pane switches to the workspace.
- Removing a workspace closes its panes in every window (as it closes its
  pop-outs today, `PopoutRegistry` `close_workspace`).

## Performance and memory

Hard rules from `CLAUDE.md` and `gpui-pitfalls`:

- **Cap: 4 panes per window** (`split::MAX_PANES`). Four conversations of
  `LAYOUT_TIMELINE_MIN` fit a 1,440 px wide screen with the sidebar; more
  would be too narrow to read. ⌘D at the cap shows "Pane limit reached (4)".
  The cap is a constant, tested, and changes only by a reviewed edit.
- **Only visible panes render.** A zoomed pane is the only one in the element
  tree; the others keep their entities (cheap) but draw nothing and observe
  nothing they do not need.
- **One entity per pane, narrow observers.** A live message in pane A's
  conversation notifies pane A's timeline only. The sidebar keeps its own
  observer. Test like `sidebar.rs`
  `unrelated_session_notification_does_not_repaint_the_sidebar`: a message in
  pane A does not re-render pane B.
- **No idle work.** No per-pane timers. Timeline clock text already arms one
  timer per timeline for its next status change (`arm_status_wake`); with
  panes that is at most four one-shot timers, re-armed only by data. A shared
  window-level earliest-deadline timer is a possible follow-up, not required.
- **Memory.** A pane adds what a pop-out adds today: a timeline (render cache
  up to 512 rows), a composer, and the conversation's message window (200
  messages, already held per open conversation). Budget proposal: a new
  `mem.split` row, "+N MB per extra pane", measured by a new `split4` perf
  scenario (idle with four panes of the fixture). N is set from the first
  measurement in T9 and reviewed like any budget change. `mem.idle1` and
  `mem.idle3` (one pane) must not move.
- **Lean mode.** A workspace shown in any pane is not lean, the same as a
  workspace with a pop-out. `Workspaces::popouts` becomes a count of holders
  (pop-outs plus panes) per workspace. On waking, every conversation shown in
  a pane reloads once, focused or not.

## Accessibility

- Each pane is a `Role::Group` with an accessible label: "Pane 2 of 3,
  #general" (localised; the conversation, thread or screen name). The tree's
  container is unlabelled.
- While the panes show two or more workspaces, each pane header names its
  workspace, muted, after the title, and the name is part of the pane's and the
  header's accessible names. It is cut before the title is, and left out
  when under `SPACE_11` of room is left; the accessible names keep it.
- The focused pane draws a `border.focus` ring on its edge
  (`LAYOUT_SELECTION_RING`); unfocused panes are not dimmed (dimming breaks
  AA contrast). Focus is also shown by shape: the focused pane's header title
  is semibold and gets a leading marker, so colour is not the only signal.
- Moving focus between panes announces the new pane's label (live region,
  the way the sidebar handle announces collapse today with
  `sidebar_announce`).
- Every action has a key, a menu item and a command palette entry; dividers
  are keyboard resizable (above).
- F6 order follows reading order of the panes.
- The `en-XA` pseudo-locale must fit in the pane header at
  `LAYOUT_TIMELINE_MIN`; the title truncates with an ellipsis, the full name
  stays in the accessible label.

## i18n

New strings, all through Fluent in English, Spanish and Catalan in the same
change (`mise run i18n:check`):

- `apps/desktop/i18n/*.actions.ftl`: the `pane::*` action titles.
- `*.menu.ftl`: View menu items, "Open in Split", "Open thread in split".
- `*.shortcuts.ftl`: the shortcuts sheet group "Panes".
- `*.window.ftl`: pane accessible label ("Pane { $index } of { $count }, { $name }"),
  empty pane hint, "Not enough room to split", "Pane limit reached ({ $max })",
  divider label ("Resize panes").
- Site docs: a "Split view" section on `site/content/docs/(desktop)/messaging.mdx`
  and the new keys on `keymap.mdx`, each with `.es.mdx` and `.ca.mdx`.

## Design tokens

One new token: `layout.split-min-height` (240) in
`docs/design/parla.tokens.json`, `themes::metrics::LAYOUT_SPLIT_MIN_HEIGHT`,
and `tokens.css`. Everything else reuses existing tokens:
`LAYOUT_TIMELINE_MIN`, `LAYOUT_CENTER_MIN`, `layout_detail_panel()`,
`LAYOUT_HEADER`, `LAYOUT_SELECTION_RING`, `SPACE_8` (divider hit),
`SPACE_32` (keyboard step), colours `border.default` and `border.focus`.
The existing `layout.pane-*` tokens belong to plugin views
(`plugin_view.rs`, `tree_filter.rs`); the new names say `split` to avoid a
clash, and Rust code uses the module name `split`.

## Mockups

Token sketches; widths at a 1,440 px window. `R` rail (`layout_rail()` 68),
`S` sidebar (`layout_sidebar()` 264), `│` and `─` dividers (`border.default`,
1 px), `┃` the focused pane's ring (`border.focus`).

**1. One pane (today, unchanged).**

```
┌──┬──────────────┬──────────────────────────────────────────────────────┐
│R │ S            │ # general                          [details] [pins]  │  LAYOUT_HEADER 56
│  │ ● # general  ├──────────────────────────────────────────────────────┤
│  │   # random   │ ana    10:02  shipping today                         │
│  │   @ bea      │ bea    10:04  👍                                      │
│  │              │                                                      │
│  │              ├──────────────────────────────────────────────────────┤
│  │              │ [ Message #general                                 ] │  LAYOUT_COMPOSER_MIN 96
└──┴──────────────┴──────────────────────────────────────────────────────┘
```

**2. ⌘D: two conversations side by side, right pane focused.**

```
┌──┬──────────────┬──────────────────────────┬┏━━━━━━━━━━━━━━━━━━━━━━━━━━┓
│R │ S            │ # general           ● 3  │┃ ▸ @ bea                   ┃
│  │   # general  ├──────────────────────────┤┣━━━━━━━━━━━━━━━━━━━━━━━━━━┫
│  │ ● @ bea      │ ana   shipping today     │┃ bea   can you review?     ┃
│  │              │ ┄┄┄┄┄ 3 new messages ┄┄  │┃ me    on it               ┃
│  │              │                          │┃                           ┃
│  │              ├──────────────────────────┤┣━━━━━━━━━━━━━━━━━━━━━━━━━━┫
│  │              │ [ Message #general     ] │┃ [ Message bea           ] ┃
└──┴──────────────┴──────────────────────────┴┗━━━━━━━━━━━━━━━━━━━━━━━━━━┛
                   ratio 0.5, each ≥ LAYOUT_TIMELINE_MIN (320)
```

The left pane is not focused: its new messages stay unread (`● 3` in its
header, bold in the sidebar). The sidebar highlights the focused pane's
conversation.

**3. Three panes, two workspaces, a thread in a split.**

```
┌──┬──────────────┬──────────────────────────┬───────────────────────────┐
│R │ S (ws B)     │ # general       (ws A)   │ Thread in # general       │
│A │              ├──────────────────────────┤ ana: shipping today       │
│B●│ ● # deploys  │ ana   shipping today  💬3 │   bea  which build?       │
│  │   # alerts   │                          │   ana  1.4.2              │
│  │              ├──────────────────────────┤ [ Reply…                ] │
│  │              │ [ Message #general     ] ├━━━━━━━━━━━━━━━━━━━━━━━━━━━┫
│  │              │                          ┃ ▸ # deploys       (ws B)  ┃
│  │              │                          ┃ ci    deploy 1.4.2 ok     ┃
│  │              │                          ┃ [ Message #deploys     ] ┃
└──┴──────────────┴──────────────────────────┴━━━━━━━━━━━━━━━━━━━━━━━━━━━┛
```

The focused pane (bottom right) is workspace B, so the rail marks B and the
sidebar shows B's channels. Each pane header names its workspace when the
window holds more than one.

**4. Empty pane right after ⌘D.**

```
┌────────────────────────────┐
│ ▸ New pane                 │
├────────────────────────────┤
│  Press ⌘K to open a        │
│  conversation              │
│                            │
│  Recent                    │
│   # general                │
│   @ bea                    │
│   Threads                  │
└────────────────────────────┘
```

**5. Narrow pane with a thread: the panel covers the pane.**

```
┌───────────────────┬┏━━━━━━━━━━━━━━━━━━━┓
│ # general         │┃ ← Thread  # random ┃   pane < 800: panel stacks
│ ...               │┃ ...                ┃
└───────────────────┴┗━━━━━━━━━━━━━━━━━━━┛
```

FakeProvider shots come with the implementation: T3 adds a `split_two`
`ui_testing` scenario (mockup 2) and T7 adds `split_thread` (mockup 3), light
and dark, so the visual baselines become the reference for these sketches.

## Implementation plan

Each ticket is one PR, test first, with its docs and translations in the same
PR. The feature stays dark (no keys bound, no menu items) until T4, so main
is shippable after every merge.

| # | Ticket | Change | Failing test first | Depends |
|---|---|---|---|---|
| T1 | `open_marker` per conversation | domain: key `open_marker` by conversation, bounded by open holders; `OpenUnfocused` keeps its own marker | `domain/tests/open_marker.rs`: two conversations opened (one unfocused) both keep a marker | none |
| T2 | Split tree model | `apps/desktop/src/split/tree.rs`: `Tree`, `Node`, `split`, `close`, `neighbour`, `resize` (clamped), `equalize`, `MAX_PANES`, serde | unit tests: split at cap fails, close collapses to sibling, neighbour picks the facing pane, resize clamps at minimums, round trip through JSON | none |
| T3 | Extract the pane from `Ready` | move `chat`, `collection`, `pins`, `right` into `PaneView`; `RootView` renders a one-leaf tree. Behaviour unchanged | existing root_view and visual tests stay green; new test: `RootView` has one pane and its focus handle contains the composer | T2 |
| T4 | Split, close, focus (same workspace) | `pane::*` actions, keymaps (Pause notifications to ⌘⌥⇧D on macOS), View menu, command palette, F6 order, Empty pane with the PAR-157 ⌘K switcher, cap and "no room" notices, i18n, site docs; `split_two` scenario | gpui tests: ⌘D gives two panes and focuses the new one; ⌘W closes it and focus returns; ⌘W on the last pane closes the window; ⌘⌥← moves focus; a fifth split is refused | T3 |
| T5 | Routing and read state | sidebar, ⌘K (Enter, ⌘Enter), search, Threads rows target the focused pane; unfocused panes hold theirs with `ShowInPanes`; only the focused pane reports `session.focus`; already-shown target focuses its pane; per-pane history | tests: sidebar click opens in the focused pane only; a message in an unfocused pane stays unread; opening a conversation shown in pane 1 from pane 2 focuses pane 1 | T1, T4 |
| T6 | Resize | generalise `sidebar_handle` to a divider (both axes), drag, keyboard, double-click reset, `pane::Resize*`, `pane::Equalize`, token `layout.split-min-height` | tests: drag changes the ratio and clamps at the minimum; arrow on a focused divider moves it `SPACE_32`; layout does not jump on window resize | T4 |
| T7 | Threads and screens in panes | `PaneContent::Thread` and `Screen`; "Open in Split" and "Open thread in split"; per-pane right panel with the narrow-pane cover rule; one plugin panel per window; `split_thread` scenario | tests: thread opened from a message opens in that pane's panel; narrow pane covers; "Open thread in split" adds a Thread pane | T5 |
| T8 | Cross-workspace panes | pane workspace key; sidebar and rail follow the focused pane; rail click switches only the focused pane; `Workspaces` holder count (lean mode); `navigate` / `navigate_thread` routing across windows and panes | tests: focusing a pane of workspace B swaps the sidebar to B; a workspace shown only in an unfocused pane does not go lean; a notification for a shown conversation focuses its pane | T5 |
| T9 | Persistence | `main.json` `panes`; lazy restore; unknown kinds as Empty; workspace removal closes its panes | tests: save and restore a three-pane tree; old file without `panes` gives one pane; unknown kind restores Empty | T7, T8 |
| T10 | Perf scenario and budget | `split4` perf scenario; measured `mem.split` row in `perf_budget.toml` (reviewed); render isolation test (a message in pane A does not re-render pane B) | the isolation test and the scenario | T8 |
| T11 | Pop a pane out and back | `pane::PopOut`, `window::MoveToMainWindow`, `PopOutTarget::Screen`, shared content enum, draft and scroll hand-over, cap fallback (replace focused pane), menus, i18n, docs | tests: Pop Out closes the pane and opens a pop-out on the same content with its draft; Move Back adds a pane right of the focused one; at the cap it replaces the focused pane; an Empty pane cannot pop out | T7, T9 |
| T12 | Optional: zoom and drag to swap | `pane::ToggleZoom` (only the zoomed pane renders); drag a pane header onto another to swap | tests: zoom draws one pane; unzoom restores ratios | T9 |

T1 and T2 are independent and can run in parallel. T3 is the risky
refactor and deserves a reviewer before anything builds on it.

## Risks

| Risk | Why | Mitigation |
|---|---|---|
| `root_view.rs` refactor (T3) | 8,200 lines with `ready.chat` / `ready.right` read in many places (`mark_shown_read`, `focus_cycle`, `pane_focus_handle`, `sync_plugin_web`, header actions) | a pure move first with no behaviour change, behind the existing tests and visual baselines; one accessor `focused_pane()` replaces direct reads, so the later tickets touch one place |
| Single-slot assumptions in the session | `selected`, `opened`, `main_marker`, `focus`, the last-open record, the reconnect refetch (`opened` only) | T1 fixes the marker; `opened` stays the focused one (refetch after reconnect for unfocused panes uses the existing per-window live path, verify in T5); audit `selected()` callers in T5 |
| Keymap change | ⌘⇧D was Pause notifications on macOS | decision 1: it moves to ⌘⌥⇧D in T4, noted in the keymap docs and release note |
| Memory budget | each pane costs a pop-out's worth | cap of 4, lazy creation, `mem.split` budget measured in T10 |
| Focus bugs | many focus handles per pane; overlays (switcher, palette, dialogs) return focus to "previous focus" | overlays stay window-level and already store `previous_focus`; add a test per overlay that focus returns to the pane it came from |
| Window-level things inside panes | plugin web view, call pill, pins popover anchored to the header | plugin: one per window; call pill: stays window-level; pins: per pane, anchored to its header |
| User confusion about where things open | the focused pane is a new concept | the ring and header marker, the announcement on focus change, and "Open in Split" as the only way to add a pane from a click |

## Decisions

The owner approved this design with these decisions (PAR-159):

1. **⌘⇧D splits down.** On macOS, Pause notifications moves from ⌘⇧D to
   ⌘⌥⇧D, in the same PR as the split keys (T4), with the keymap docs and the
   release note. Linux and Windows keep Ctrl+Shift+D for Pause notifications;
   split down there is Ctrl+Alt+Shift+D, so nothing moves. Users who rebound
   either action keep their bindings.
2. **Cap of 4 panes per window** (`split::MAX_PANES`). It changes only by a
   reviewed edit after T10 measures the per-pane cost.
3. **Visible but unfocused panes do not mark read.** Only the focused pane of
   the active window reports `session.focus`.
4. **A new or empty pane's picker is the ⌘K destination switcher (PAR-157),**
   so any destination can open in a pane (see "Empty pane").
5. **Any pane pops out into its own independent window, and moves back**
   (see "Pop a pane out and back").
